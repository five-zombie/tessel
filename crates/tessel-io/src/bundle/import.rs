use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tessel_core::scene::{validate_node_name, MAX_NODE_NAME_LEN};
use tessel_core::{
    remap_prefab_node_palette, Command, GroupPath, GroupTypeFile, HistoryStack, NodeId, NodeKind,
    PaletteIndex, PrefabSubtreeNode, SceneState, Transform, SINGLE_ASSET_GROUP_PATH,
};

use crate::error::IoError;
use crate::mesh_io::{import_glb_module_bytes, import_obj_parts_str};

use super::asset::load_asset_bundle;
use super::codec::{detect_legacy_zip_archive, read_regular_file_bounded};
use super::{inspect_bundle_kind, BundleKind};

/// Upper triangle threshold enforced on modular `.glb`/`.obj` imports to uphold Tessel's
/// non-goal against million-polygon high-poly assets (`§3`, `§6.2`).
pub const MAX_MODULAR_POLY_TRIANGLES: usize = 250_000;

const MAX_EXTERNAL_MODULE_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Target workspace container kind receiving a contextual module import (`MF3`, `§6.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleImportTarget {
    /// Target is a `.tesselstudio` assembly (`group-scenes/<name>` or `group-scenes/<parent>/<name>`).
    #[default]
    Studio,
    /// Target is a standalone `.tessel` asset (appends directly into `group-scene`, no child-groups).
    StandaloneAsset,
}

/// Group placement policy inside a `.tesselstudio` workspace (`MF3`, `SO1`, `§6.2`).
///
/// `.tesselstudio` enforces a strict 3-level hierarchy: `MainGroup -> ChildGroup -> Object`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextualGroupPlacement {
    /// Automatic contextual placement: resolves to the currently selected node's enclosing
    /// studio Main Group (`group-scenes/<main>`) to create a new Child Group beneath it;
    /// otherwise creates a new Main Group (`group-scenes/<name>`) with a Child Group inside it.
    #[default]
    Auto,
    /// Opsi 1: Forces creation of a new top-level studio Main Group (`group-scenes/<main>`)
    /// with a Child Group (`group-scenes/<main>/<child>`) wrapping all imported objects.
    MainGroup,
    /// Opsi 2: Forces creation of a nested Child Group (`group-scenes/<main>/<child>`) beneath
    /// an existing top-level studio Main Group (`group-scenes/<main>`).
    ChildOf(GroupPath),
}

/// Source format classified during contextual module import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportedSourceKind {
    TesselAsset,
    Glb,
    Obj,
}

/// Configuration options for contextual module import (`MF3`, `SO1`, `§6.2`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModuleImportOptions {
    #[serde(default)]
    pub target: ModuleImportTarget,
    #[serde(default)]
    pub placement: ContextualGroupPlacement,
    /// Optional explicit directory/label name override:
    /// - In `Studio` Opsi 1 (new Main Group): names the new Main Group (`group-scenes/<main>`).
    /// - In `Studio` Opsi 2 (existing Main Group): fallback name for the new Child Group when
    ///   `child_group_name_override` is not set.
    #[serde(default)]
    pub group_name_override: Option<String>,
    /// Optional explicit directory/label name override for the created studio Child Group
    /// (`group-scenes/<main>/<child>`). Defaults to the imported file/project stem in Opsi 1,
    /// or `group_name_override` / file stem in Opsi 2.
    #[serde(default)]
    pub child_group_name_override: Option<String>,
    /// Optional explicit `GroupTypeFile` override (must be a poly tier for `.glb`/`.obj`, and must
    /// permit every node kind in the imported module).
    #[serde(default)]
    pub type_file_override: Option<GroupTypeFile>,
    /// Optional transform applied to the imported module's root node (the new Main Group in
    /// Opsi 1, the new Child Group in Opsi 2, or root node(s) in standalone `.tessel`).
    #[serde(default)]
    pub root_transform: Option<Transform>,
    /// When `true`, an imported `.glb`/`.tessel` rig may replace an existing `SceneState::character_rig`.
    #[serde(default)]
    pub replace_existing_rig: bool,
}

/// Pure import plan produced by [`prepare_module_import`], ready to execute on the Single Command Bus.
#[derive(Debug, Clone)]
pub struct PreparedModuleImport {
    pub command: Command,
    pub source_kind: ImportedSourceKind,
    /// Top-level studio Main Group path (`group-scenes/<main>`) for `Studio` imports, or `None`
    /// for standalone `.tessel` (`group-scene`).
    pub main_group_path: Option<GroupPath>,
    /// `true` when this import creates a brand-new studio Main Group (Opsi 1).
    pub created_main_group: bool,
    /// Target group path owning the imported objects (`group-scenes/<main>/<child>` in `Studio`,
    /// or `"group-scene"` in `StandaloneAsset`).
    pub target_group_path: GroupPath,
    pub is_child_group: bool,
    pub type_file: GroupTypeFile,
    pub palette_remap: BTreeMap<PaletteIndex, PaletteIndex>,
    pub added_palette_slots: usize,
    pub imported_node_count: usize,
    pub has_rig: bool,
    pub animation_count: usize,
}

/// Summary returned after applying a contextual module import into a [`SceneState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleImportReport {
    pub source_kind: ImportedSourceKind,
    pub main_group_path: Option<GroupPath>,
    pub created_main_group: bool,
    pub group_path: GroupPath,
    pub is_child_group: bool,
    pub type_file: GroupTypeFile,
    pub main_group_node_id: Option<NodeId>,
    pub root_node_id: Option<NodeId>,
    pub allocated_node_ids: Vec<NodeId>,
    pub palette_remap: BTreeMap<PaletteIndex, PaletteIndex>,
    pub added_palette_slots: usize,
    pub imported_rig: bool,
    pub animation_count: usize,
}

fn sanitize_group_segment(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len().min(64));
    let mut last_underscore = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' {
            slug.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !slug.is_empty() {
            slug.push('_');
            last_underscore = true;
        }
        if slug.len() >= 64 {
            break;
        }
    }
    while slug.ends_with('_') || slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty()
        || slug == "."
        || slug == ".."
        || matches!(
            slug.as_str(),
            "type_file" | "rig" | "animations" | "meta" | "studio" | "config" | "ref"
        )
    {
        return "imported_module".to_string();
    }
    slug
}

fn sanitize_node_label(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NODE_NAME_LEN)
        .collect();
    if validate_node_name(&cleaned).is_ok() {
        cleaned
    } else {
        fallback.to_string()
    }
}

fn allocate_unique_studio_group_path(
    scene: &SceneState,
    parent: Option<&GroupPath>,
    base_segment: &str,
) -> Result<GroupPath, IoError> {
    let make_path = |seg: &str| -> Result<GroupPath, IoError> {
        match parent {
            Some(p) => p
                .join(seg)
                .map_err(|e| IoError::InvalidBundleLayout(e.to_string())),
            None => GroupPath::studio_group(seg)
                .map_err(|e| IoError::InvalidBundleLayout(e.to_string())),
        }
    };
    let first = make_path(base_segment)?;
    if !scene.render_refs.contains_key(&first) {
        return Ok(first);
    }
    for suffix in 2u32..10_000 {
        let candidate = make_path(&format!("{base_segment}_{suffix}"))?;
        if !scene.render_refs.contains_key(&candidate) {
            return Ok(candidate);
        }
    }
    Err(IoError::InvalidBundleLayout(format!(
        "could not allocate unique group path for '{base_segment}'"
    )))
}

struct ResolvedImportPlacement {
    main_group_path: Option<GroupPath>,
    target_group_path: GroupPath,
    root_parent: Option<NodeId>,
    create_main_group: Option<String>,
    created_main_group: bool,
    child_group_label: String,
}

fn non_empty_override(opt: &Option<String>) -> Option<&str> {
    opt.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn plan_new_studio_main_and_child(
    scene: &SceneState,
    raw_stem: &str,
    options: &ModuleImportOptions,
) -> Result<ResolvedImportPlacement, IoError> {
    let main_raw = non_empty_override(&options.group_name_override).unwrap_or(raw_stem);
    let main_slug = sanitize_group_segment(main_raw);
    let main_label = sanitize_node_label(main_raw, "ImportedGroup");
    let main_gp = allocate_unique_studio_group_path(scene, None, &main_slug)?;

    let child_raw = non_empty_override(&options.child_group_name_override).unwrap_or(raw_stem);
    let child_slug = sanitize_group_segment(child_raw);
    let child_label = sanitize_node_label(child_raw, "ImportedModule");
    let child_gp = allocate_unique_studio_group_path(scene, Some(&main_gp), &child_slug)?;

    Ok(ResolvedImportPlacement {
        main_group_path: Some(main_gp),
        target_group_path: child_gp,
        root_parent: None,
        create_main_group: Some(main_label),
        created_main_group: true,
        child_group_label: child_label,
    })
}

fn plan_child_under_existing_studio_main(
    scene: &SceneState,
    parent_main: &GroupPath,
    raw_stem: &str,
    options: &ModuleImportOptions,
) -> Result<ResolvedImportPlacement, IoError> {
    if !parent_main.is_studio_main_group() {
        return Err(IoError::InvalidBundleLayout(format!(
            "parent group '{}' must be a top-level studio Main Group ('group-scenes/<name>'); TesselStudio enforces strict MainGroup -> ChildGroup -> Object hierarchy",
            parent_main.as_str()
        )));
    }
    let main_entry = scene.render_refs.get(parent_main).ok_or_else(|| {
        IoError::InvalidBundleLayout(format!(
            "parent Main Group '{}' does not exist in target .tesselstudio workspace",
            parent_main.as_str()
        ))
    })?;

    let child_raw = non_empty_override(&options.child_group_name_override)
        .or_else(|| non_empty_override(&options.group_name_override))
        .unwrap_or(raw_stem);
    let child_slug = sanitize_group_segment(child_raw);
    let child_label = sanitize_node_label(child_raw, "ImportedModule");
    let child_gp = allocate_unique_studio_group_path(scene, Some(parent_main), &child_slug)?;

    let (root_parent, create_main_group) = match main_entry.root_node_id {
        Some(rid) => {
            let valid_anchor = scene
                .nodes
                .get(&rid)
                .is_some_and(|n| n.kind == NodeKind::Group && n.parent.is_none());
            if !valid_anchor {
                return Err(IoError::InvalidBundleLayout(format!(
                    "parent Main Group '{}' root node must be a top-level Group node",
                    parent_main.as_str()
                )));
            }
            (Some(rid), None)
        }
        None => (
            None,
            Some(sanitize_node_label(parent_main.leaf(), "MainGroup")),
        ),
    };

    Ok(ResolvedImportPlacement {
        main_group_path: Some(parent_main.clone()),
        target_group_path: child_gp,
        root_parent,
        create_main_group,
        created_main_group: false,
        child_group_label: child_label,
    })
}

fn resolve_target_group_placement(
    scene: &SceneState,
    raw_stem: &str,
    options: &ModuleImportOptions,
) -> Result<ResolvedImportPlacement, IoError> {
    match options.target {
        ModuleImportTarget::StandaloneAsset => {
            if matches!(options.placement, ContextualGroupPlacement::ChildOf(_)) {
                return Err(IoError::InvalidBundleLayout(
                    "standalone .tessel asset cannot contain child-groups; import into group-scene instead".into(),
                ));
            }
            let fallback_raw = non_empty_override(&options.group_name_override).unwrap_or(raw_stem);
            Ok(ResolvedImportPlacement {
                main_group_path: None,
                target_group_path: GroupPath::single_asset_root(),
                root_parent: None,
                create_main_group: None,
                created_main_group: false,
                child_group_label: sanitize_node_label(fallback_raw, "ImportedModule"),
            })
        }
        ModuleImportTarget::Studio => match &options.placement {
            ContextualGroupPlacement::MainGroup => {
                plan_new_studio_main_and_child(scene, raw_stem, options)
            }
            ContextualGroupPlacement::ChildOf(parent) => {
                plan_child_under_existing_studio_main(scene, parent, raw_stem, options)
            }
            ContextualGroupPlacement::Auto => {
                let selected_main = scene
                    .selected_node
                    .and_then(|sel| scene.group_path_for_node(sel))
                    .and_then(GroupPath::studio_main_group)
                    .filter(|mgp| scene.render_refs.contains_key(mgp));
                match selected_main {
                    Some(parent_main) => plan_child_under_existing_studio_main(
                        scene,
                        &parent_main,
                        raw_stem,
                        options,
                    ),
                    None => plan_new_studio_main_and_child(scene, raw_stem, options),
                }
            }
        },
    }
}

fn infer_standalone_existing_type_file(scene: &SceneState) -> Option<GroupTypeFile> {
    let root = GroupPath::single_asset_root();
    if let Some(entry) = scene.render_refs.get(&root) {
        return Some(entry.type_file);
    }
    let has_pixel = !scene.pixel_canvases.is_empty()
        || scene
            .nodes
            .values()
            .any(|n| n.kind == NodeKind::PixelCanvas);
    let has_voxel = !scene.voxel_volumes.is_empty()
        || scene
            .nodes
            .values()
            .any(|n| n.kind == NodeKind::VoxelVolume);
    let has_mesh = !scene.lowpoly_meshes.is_empty()
        || scene.nodes.values().any(|n| n.kind == NodeKind::PolyMesh);
    match (has_pixel, has_voxel, has_mesh) {
        (true, false, false) => Some(GroupTypeFile::Pixel),
        (false, true, false) => Some(GroupTypeFile::Voxel),
        (false, false, true) => Some(GroupTypeFile::LowPoly),
        _ => None,
    }
}

pub(crate) fn extract_scene_nodes_topological(src: &SceneState) -> Vec<PrefabSubtreeNode> {
    // Emit parents before children deterministically in BTreeMap NodeId order.
    let mut visited = BTreeSet::new();
    let mut ordered_ids = Vec::with_capacity(src.nodes.len());

    fn visit(
        src: &SceneState,
        nid: NodeId,
        depth: usize,
        visited: &mut BTreeSet<NodeId>,
        out: &mut Vec<NodeId>,
    ) {
        if depth >= tessel_core::MAX_NODE_HIERARCHY_DEPTH || visited.contains(&nid) {
            return;
        }
        if let Some(pid) = src.nodes.get(&nid).and_then(|n| n.parent) {
            if src.nodes.contains_key(&pid) && !visited.contains(&pid) {
                visit(src, pid, depth + 1, visited, out);
            }
        }
        if visited.insert(nid) {
            out.push(nid);
        }
    }

    for &nid in src.nodes.keys() {
        visit(src, nid, 0, &mut visited, &mut ordered_ids);
    }

    let mut out = Vec::with_capacity(ordered_ids.len());
    for nid in ordered_ids {
        let Some(node) = src.nodes.get(&nid) else {
            continue;
        };
        let parent_local_id = node
            .parent
            .filter(|pid| src.nodes.contains_key(pid))
            .map(|pid| pid.0);
        out.push(PrefabSubtreeNode {
            local_id: nid.0,
            name: node.name.clone(),
            kind: node.kind,
            visible: node.visible,
            parent_local_id,
            transform: node.transform,
            lowpoly_mesh: src.lowpoly_meshes.get(&nid).map(|m| (**m).clone()),
            voxel_volume: src.voxel_volumes.get(&nid).cloned(),
            pixel_canvas: src.pixel_canvases.get(&nid).cloned(),
            material_override: src.node_material_overrides.get(&nid).copied(),
            extras: src.node_extras.get(&nid).cloned(),
            collision_hull: src.collision_hulls.get(&nid).cloned(),
            mesh_instances: src.mesh_instances.get(&nid).cloned(),
            scene_light: src.scene_lights.get(&nid).copied(),
            decal: src.decals.get(&nid).cloned(),
        });
    }
    out
}

/// Unconditionally wraps every imported top-level node (objects and/or internal groups) under a
/// fresh `Child Group` anchor (`NodeKind::Group`) so `.tesselstudio` strictly obeys
/// `MainGroup -> ChildGroup -> Object` regardless of the imported file's internal structure (`SO1`).
pub(crate) fn wrap_nodes_in_child_group_for_studio(
    nodes: &mut Vec<PrefabSubtreeNode>,
    child_group_label: &str,
) {
    let anchor_local_id = nodes
        .iter()
        .map(|n| n.local_id)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    for node in nodes.iter_mut() {
        if node.parent_local_id.is_none() {
            node.parent_local_id = Some(anchor_local_id);
        }
    }
    nodes.insert(
        0,
        PrefabSubtreeNode {
            local_id: anchor_local_id,
            name: sanitize_node_label(child_group_label, "ImportedChildGroup"),
            kind: NodeKind::Group,
            visible: true,
            parent_local_id: None,
            transform: Transform::default(),
            lowpoly_mesh: None,
            voxel_volume: None,
            pixel_canvas: None,
            material_override: None,
            extras: None,
            collision_hull: None,
            mesh_instances: None,
            scene_light: None,
            decal: None,
        },
    );
}

/// Parses and validates a `.tessel` (v3), `.glb`, or `.obj` module from disk and builds a
/// deterministic, undoable [`Command::ImportModuleGroup`] targeting either a `.tesselstudio`
/// main `group-scene` / `child-group` or a standalone `.tessel` `group-scene` (`MF3`, `§6.2`).
///
/// Explicitly rejects nested `.tesselstudio` bundles with [`IoError::UnsupportedNestedStudioImport`]
/// and legacy v1/v2 `.tessel` ZIP+JSON archives with [`IoError::LegacyFormatRequiresConverter`].
pub fn prepare_module_import(
    scene: &SceneState,
    source_path: &Path,
    options: &ModuleImportOptions,
) -> Result<PreparedModuleImport, IoError> {
    let meta = fs::symlink_metadata(source_path)?;
    if meta.file_type().is_symlink() {
        return Err(IoError::InvalidBundleLayout(
            "symlinks cannot be imported as modules".into(),
        ));
    }

    let raw_stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("imported_module");

    let ext = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if ext == "tesselstudio" {
        return Err(IoError::UnsupportedNestedStudioImport(
            source_path.display().to_string(),
        ));
    }

    if meta.is_dir() {
        match inspect_bundle_kind(source_path)? {
            BundleKind::Studio => {
                return Err(IoError::UnsupportedNestedStudioImport(
                    source_path.display().to_string(),
                ));
            }
            BundleKind::Asset => {
                let loaded = load_asset_bundle(source_path)?;
                let src_root = GroupPath::single_asset_root();
                let source_ref = loaded.scene.render_refs.get(&src_root).cloned();
                let source_type = source_ref
                    .as_ref()
                    .map(|r| r.type_file)
                    .unwrap_or(GroupTypeFile::LowPoly);
                let resolved_type = options.type_file_override.unwrap_or(source_type);

                let placement = resolve_target_group_placement(scene, raw_stem, options)?;

                let final_type = if options.target == ModuleImportTarget::StandaloneAsset {
                    if let Some(existing_tf) = infer_standalone_existing_type_file(scene) {
                        if existing_tf != resolved_type {
                            return Err(IoError::GroupTypeViolation {
                                group_path: SINGLE_ASSET_GROUP_PATH.to_string(),
                                type_file: existing_tf.to_string(),
                                detail: format!(
                                    "imported .tessel module has type_file '{}' which conflicts with existing '{}'",
                                    resolved_type.as_str(),
                                    existing_tf.as_str()
                                ),
                            });
                        }
                        existing_tf
                    } else {
                        resolved_type
                    }
                } else {
                    resolved_type
                };

                let mut nodes = extract_scene_nodes_topological(&loaded.scene);
                if nodes.is_empty() {
                    return Err(IoError::EmptyCanvas);
                }
                for n in &nodes {
                    if !final_type.allows_node_kind(n.kind) {
                        return Err(IoError::GroupTypeViolation {
                            group_path: placement.target_group_path.to_string(),
                            type_file: final_type.to_string(),
                            detail: format!(
                                "node '{}' ({:?}) is incompatible with '{}'",
                                n.name,
                                n.kind,
                                final_type.as_str()
                            ),
                        });
                    }
                }

                // Compute non-destructive palette merge & remap every incoming node payload.
                // When targeting a studio MainGroup that already owns a dedicated palette namespace
                // OR when the global 255-slot palette cannot fit all incoming distinct colors losslessly,
                // allocate into the MainGroup's namespaced palette (`TS4`) so zero colors collide or degrade!
                let mut used_palette = BTreeSet::new();
                for &nid in loaded.scene.nodes.keys() {
                    loaded
                        .scene
                        .collect_node_palette_indices(nid, &mut used_palette);
                }

                let mut namespaced_group_palette: Option<(GroupPath, tessel_core::Palette)> = None;
                let (palette_remap, new_palette_entries) =
                    if options.target == ModuleImportTarget::Studio {
                        let main_gp_opt = placement.main_group_path.clone();
                        let global_unmatched_count = used_palette
                            .iter()
                            .filter(|&&src_idx| {
                                let entry =
                                    loaded.scene.palette.get(src_idx).cloned().unwrap_or_else(
                                        || {
                                            tessel_core::PaletteEntry::matte(
                                                format!("Imported #{}", src_idx.get()),
                                                tessel_core::Rgba8::rgb(200, 200, 200),
                                            )
                                        },
                                    );
                                scene.palette.find_matching_entry(&entry).is_none()
                            })
                            .count();
                        let global_free_slots = 255usize.saturating_sub(scene.palette.len());
                        let use_group_namespace = main_gp_opt.as_ref().is_some_and(|mg| {
                            scene.group_palettes.contains_key(mg)
                                || global_unmatched_count > global_free_slots
                        });
                        if use_group_namespace {
                            if let Some(mg) = main_gp_opt {
                                let mut base_gp_pal = scene
                                    .group_palettes
                                    .get(&mg)
                                    .cloned()
                                    .unwrap_or_else(tessel_core::Palette::new);
                                let (remap, added) = base_gp_pal
                                    .plan_merge_from(&loaded.scene.palette, &used_palette);
                                for (slot, entry) in &added {
                                    base_gp_pal.set(*slot, entry.clone());
                                }
                                namespaced_group_palette = Some((mg, base_gp_pal));
                                (remap, added)
                            } else {
                                scene
                                    .palette
                                    .plan_merge_from(&loaded.scene.palette, &used_palette)
                            }
                        } else {
                            scene
                                .palette
                                .plan_merge_from(&loaded.scene.palette, &used_palette)
                        }
                    } else {
                        scene
                            .palette
                            .plan_merge_from(&loaded.scene.palette, &used_palette)
                    };
                for node in &mut nodes {
                    remap_prefab_node_palette(node, &palette_remap);
                }

                if options.target == ModuleImportTarget::Studio {
                    wrap_nodes_in_child_group_for_studio(&mut nodes, &placement.child_group_label);
                }

                let animation_count = loaded
                    .scene
                    .character_rig
                    .as_ref()
                    .map_or(0, |r| r.animations.len());
                let has_rig = loaded.scene.character_rig.is_some();
                let imported_node_count =
                    nodes.len() + usize::from(placement.create_main_group.is_some());
                let added_palette_slots = new_palette_entries.len();
                let is_child_group = placement.target_group_path.is_child_group();

                let global_palette_entries = if namespaced_group_palette.is_some() {
                    Vec::new()
                } else {
                    new_palette_entries
                };
                let import_cmd = Command::ImportModuleGroup {
                    group_path: placement.target_group_path.clone(),
                    type_file: final_type,
                    nodes,
                    palette_entries: global_palette_entries,
                    root_parent: placement.root_parent,
                    root_transform: options.root_transform,
                    rig: loaded.scene.character_rig.map(Box::new),
                    replace_existing_rig: options.replace_existing_rig,
                    render_ref_template: source_ref.map(Box::new),
                    create_main_group: placement.create_main_group,
                };
                let command = if let Some((mg, gpal)) = namespaced_group_palette {
                    Command::Transaction(vec![
                        import_cmd,
                        Command::SetGroupPalette {
                            group_path: mg,
                            palette: Some(gpal),
                        },
                    ])
                } else {
                    import_cmd
                };

                return Ok(PreparedModuleImport {
                    command,
                    source_kind: ImportedSourceKind::TesselAsset,
                    main_group_path: placement.main_group_path,
                    created_main_group: placement.created_main_group,
                    target_group_path: placement.target_group_path,
                    is_child_group,
                    type_file: final_type,
                    palette_remap,
                    added_palette_slots,
                    imported_node_count,
                    has_rig,
                    animation_count,
                });
            }
        }
    }

    if !meta.is_file() {
        return Err(IoError::InvalidFormat(format!(
            "'{}' is neither a regular file nor a modular bundle directory",
            source_path.display()
        )));
    }

    if let Some(schema_version) = detect_legacy_zip_archive(source_path)? {
        return Err(IoError::LegacyFormatRequiresConverter { schema_version });
    }

    let placement = resolve_target_group_placement(scene, raw_stem, options)?;

    let desired_poly_type = match options.type_file_override {
        Some(tf) if tf.is_poly() => tf,
        Some(other) => {
            return Err(IoError::GroupTypeViolation {
                group_path: placement.target_group_path.to_string(),
                type_file: other.to_string(),
                detail: format!(
                    ".{ext} mesh import requires a polygon tier (low-poly..mid-high-poly), not '{}'",
                    other.as_str()
                ),
            });
        }
        None => {
            if options.target == ModuleImportTarget::StandaloneAsset {
                match infer_standalone_existing_type_file(scene) {
                    Some(existing) if existing.is_poly() => existing,
                    Some(existing) => {
                        return Err(IoError::GroupTypeViolation {
                            group_path: SINGLE_ASSET_GROUP_PATH.to_string(),
                            type_file: existing.to_string(),
                            detail: format!(
                                "cannot import .{ext} mesh into standalone .tessel locked to '{}'",
                                existing.as_str()
                            ),
                        });
                    }
                    None => GroupTypeFile::LowPoly,
                }
            } else {
                GroupTypeFile::LowPoly
            }
        }
    };

    if options.target == ModuleImportTarget::StandaloneAsset {
        if let Some(existing) = infer_standalone_existing_type_file(scene) {
            if existing != desired_poly_type {
                return Err(IoError::GroupTypeViolation {
                    group_path: SINGLE_ASSET_GROUP_PATH.to_string(),
                    type_file: existing.to_string(),
                    detail: format!(
                        "standalone .tessel is locked to '{}' and cannot accept '{}'",
                        existing.as_str(),
                        desired_poly_type.as_str()
                    ),
                });
            }
        }
    }

    let (source_kind, mut nodes, rig) = match ext.as_str() {
        "glb" => {
            let bytes = read_regular_file_bounded(source_path, MAX_EXTERNAL_MODULE_FILE_BYTES)?;
            let module = import_glb_module_bytes(&bytes, scene.active_color)?;
            if module.total_triangles > MAX_MODULAR_POLY_TRIANGLES {
                return Err(IoError::PayloadTooLarge(format!(
                    "GLB triangle count {} exceeds Tessel mid-high-poly limit ({MAX_MODULAR_POLY_TRIANGLES}; high-poly is a non-goal)",
                    module.total_triangles
                )));
            }
            let mut part_nodes = Vec::with_capacity(module.parts.len());
            for (idx, part) in module.parts.into_iter().enumerate() {
                part_nodes.push(PrefabSubtreeNode {
                    local_id: (idx as u64) + 1,
                    name: part.name,
                    kind: NodeKind::PolyMesh,
                    visible: true,
                    parent_local_id: None,
                    transform: part.transform,
                    lowpoly_mesh: Some(part.mesh),
                    voxel_volume: None,
                    pixel_canvas: None,
                    material_override: None,
                    extras: None,
                    collision_hull: None,
                    mesh_instances: None,
                    scene_light: None,
                    decal: None,
                });
            }
            (ImportedSourceKind::Glb, part_nodes, module.rig)
        }
        "obj" => {
            let bytes = read_regular_file_bounded(source_path, MAX_EXTERNAL_MODULE_FILE_BYTES)?;
            let text = String::from_utf8(bytes)
                .map_err(|_| IoError::InvalidFormat("OBJ file must be valid UTF-8".into()))?;
            let parts = import_obj_parts_str(&text, scene.active_color)?;
            let total_tris: usize = parts
                .iter()
                .map(|(_, m)| {
                    m.faces
                        .iter()
                        .map(|f| f.vertices.len().saturating_sub(2))
                        .sum::<usize>()
                })
                .sum();
            if total_tris > MAX_MODULAR_POLY_TRIANGLES {
                return Err(IoError::PayloadTooLarge(format!(
                    "OBJ triangle count {total_tris} exceeds Tessel mid-high-poly limit ({MAX_MODULAR_POLY_TRIANGLES}; high-poly is a non-goal)"
                )));
            }
            let mut part_nodes = Vec::with_capacity(parts.len());
            for (idx, (part_name, mesh)) in parts.into_iter().enumerate() {
                let label = if part_name == "Mesh" && idx == 0 {
                    placement.child_group_label.clone()
                } else {
                    part_name
                };
                part_nodes.push(PrefabSubtreeNode {
                    local_id: (idx as u64) + 1,
                    name: sanitize_node_label(&label, &format!("ObjPart_{idx}")),
                    kind: NodeKind::PolyMesh,
                    visible: true,
                    parent_local_id: None,
                    transform: Transform::default(),
                    lowpoly_mesh: Some(mesh),
                    voxel_volume: None,
                    pixel_canvas: None,
                    material_override: None,
                    extras: None,
                    collision_hull: None,
                    mesh_instances: None,
                    scene_light: None,
                    decal: None,
                });
            }
            (ImportedSourceKind::Obj, part_nodes, None)
        }
        other => {
            return Err(IoError::InvalidFormat(format!(
                "unsupported module format '.{other}' (expected .tessel, .glb, or .obj)"
            )));
        }
    };

    if options.target == ModuleImportTarget::Studio {
        wrap_nodes_in_child_group_for_studio(&mut nodes, &placement.child_group_label);
    }

    let animation_count = rig.as_ref().map_or(0, |r| r.animations.len());
    let has_rig = rig.is_some();
    let imported_node_count = nodes.len() + usize::from(placement.create_main_group.is_some());
    let is_child_group = placement.target_group_path.is_child_group();

    let command = Command::ImportModuleGroup {
        group_path: placement.target_group_path.clone(),
        type_file: desired_poly_type,
        nodes,
        palette_entries: Vec::new(),
        root_parent: placement.root_parent,
        root_transform: options.root_transform,
        rig: rig.map(Box::new),
        replace_existing_rig: options.replace_existing_rig,
        render_ref_template: None,
        create_main_group: placement.create_main_group,
    };

    Ok(PreparedModuleImport {
        command,
        source_kind,
        main_group_path: placement.main_group_path,
        created_main_group: placement.created_main_group,
        target_group_path: placement.target_group_path,
        is_child_group,
        type_file: desired_poly_type,
        palette_remap: BTreeMap::new(),
        added_palette_slots: 0,
        imported_node_count,
        has_rig,
        animation_count,
    })
}

/// Imports a `.tessel` (v3), `.glb`, or `.obj` module directly into `scene` via the Single Command
/// Bus (`Command::ImportModuleGroup`), optionally recording the turn on `history` for full Undo/Redo.
pub fn import_module_into_scene(
    scene: &mut SceneState,
    history: Option<&mut HistoryStack>,
    source_path: &Path,
    options: &ModuleImportOptions,
) -> Result<ModuleImportReport, IoError> {
    let prepared = prepare_module_import(scene, source_path, options)?;
    let existing_ids: BTreeSet<NodeId> = scene.nodes.keys().copied().collect();
    let had_rig_before = scene.character_rig.is_some();

    match history {
        Some(hist) => {
            hist.execute(scene, prepared.command)?;
        }
        None => {
            prepared.command.apply(scene)?;
        }
    }

    let allocated_node_ids: Vec<NodeId> = scene
        .nodes
        .keys()
        .copied()
        .filter(|id| !existing_ids.contains(id))
        .collect();
    let main_group_node_id = prepared
        .main_group_path
        .as_ref()
        .and_then(|mgp| scene.render_refs.get(mgp))
        .and_then(|r| r.root_node_id);
    let root_node_id = scene
        .render_refs
        .get(&prepared.target_group_path)
        .and_then(|r| r.root_node_id)
        .or_else(|| allocated_node_ids.first().copied());
    let imported_rig = prepared.has_rig && (!had_rig_before || options.replace_existing_rig);

    Ok(ModuleImportReport {
        source_kind: prepared.source_kind,
        main_group_path: prepared.main_group_path,
        created_main_group: prepared.created_main_group,
        group_path: prepared.target_group_path,
        is_child_group: prepared.is_child_group,
        type_file: prepared.type_file,
        main_group_node_id,
        root_node_id,
        allocated_node_ids,
        palette_remap: prepared.palette_remap,
        added_palette_slots: prepared.added_palette_slots,
        imported_rig,
        animation_count: if imported_rig {
            prepared.animation_count
        } else {
            0
        },
    })
}
