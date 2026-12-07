use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tessel_core::scene::{validate_node_name, MAX_NODE_NAME_LEN};
use tessel_core::{
    remap_prefab_node_palette, Command, GroupPath, GroupTypeFile, HistoryStack, NodeId, NodeKind,
    PaletteIndex, PrefabSubtreeNode, SceneState, Transform, SINGLE_ASSET_GROUP_PATH,
    STUDIO_GROUPS_PREFIX,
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

/// Group placement policy inside a `.tesselstudio` workspace (`MF3`, `§6.2`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextualGroupPlacement {
    /// Automatic contextual placement: imports as a `child-group` under the currently selected
    /// node's `group-scenes/...` group when one is active; otherwise creates a new top-level
    /// main `group-scene` under `group-scenes/<name>`.
    #[default]
    Auto,
    /// Forces creation of a new top-level main `group-scene` at `group-scenes/<name>`.
    MainGroup,
    /// Forces creation of a nested `child-group` beneath the specified parent [`GroupPath`].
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

/// Configuration options for contextual module import (`MF3`, `§6.2`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModuleImportOptions {
    #[serde(default)]
    pub target: ModuleImportTarget,
    #[serde(default)]
    pub placement: ContextualGroupPlacement,
    /// Optional explicit directory segment name for the created `group-scene` / `child-group`.
    #[serde(default)]
    pub group_name_override: Option<String>,
    /// Optional explicit `GroupTypeFile` override (must be a poly tier for `.glb`/`.obj`, and must
    /// permit every node kind in the imported module).
    #[serde(default)]
    pub type_file_override: Option<GroupTypeFile>,
    /// Optional transform applied to the imported module's root node(s).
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
    pub group_path: GroupPath,
    pub is_child_group: bool,
    pub type_file: GroupTypeFile,
    pub root_node_id: Option<NodeId>,
    pub allocated_node_ids: Vec<NodeId>,
    pub palette_remap: BTreeMap<PaletteIndex, PaletteIndex>,
    pub added_palette_slots: usize,
    pub imported_rig: bool,
    pub animation_count: usize,
}

fn is_studio_group_path(gp: &GroupPath) -> bool {
    gp.as_str().starts_with(STUDIO_GROUPS_PREFIX)
        && gp.as_str().as_bytes().get(STUDIO_GROUPS_PREFIX.len()) == Some(&b'/')
        && gp.depth() >= 2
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

fn resolve_target_group_placement(
    scene: &SceneState,
    asset_slug: &str,
    options: &ModuleImportOptions,
) -> Result<(GroupPath, Option<NodeId>), IoError> {
    match options.target {
        ModuleImportTarget::StandaloneAsset => {
            if matches!(options.placement, ContextualGroupPlacement::ChildOf(_)) {
                return Err(IoError::InvalidBundleLayout(
                    "standalone .tessel asset cannot contain child-groups; import into group-scene instead".into(),
                ));
            }
            Ok((GroupPath::single_asset_root(), None))
        }
        ModuleImportTarget::Studio => {
            let parent_group: Option<GroupPath> = match &options.placement {
                ContextualGroupPlacement::MainGroup => None,
                ContextualGroupPlacement::ChildOf(parent) => {
                    if !is_studio_group_path(parent) || !scene.render_refs.contains_key(parent) {
                        return Err(IoError::InvalidBundleLayout(format!(
                            "parent group '{}' does not exist in target .tesselstudio workspace",
                            parent.as_str()
                        )));
                    }
                    Some(parent.clone())
                }
                ContextualGroupPlacement::Auto => scene
                    .selected_node
                    .and_then(|sel| scene.group_path_for_node(sel))
                    .filter(|gp| is_studio_group_path(gp))
                    .cloned(),
            };
            let target_path =
                allocate_unique_studio_group_path(scene, parent_group.as_ref(), asset_slug)?;
            let root_parent = parent_group
                .as_ref()
                .and_then(|pg| scene.render_refs.get(pg))
                .and_then(|entry| entry.root_node_id)
                .filter(|rid| {
                    scene
                        .nodes
                        .get(rid)
                        .is_some_and(|n| n.kind == NodeKind::Group)
                });
            Ok((target_path, root_parent))
        }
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
        || scene
            .nodes
            .values()
            .any(|n| n.kind == NodeKind::LowPolyMesh);
    match (has_pixel, has_voxel, has_mesh) {
        (true, false, false) => Some(GroupTypeFile::Pixel),
        (false, true, false) => Some(GroupTypeFile::Voxel),
        (false, false, true) => Some(GroupTypeFile::LowPoly),
        _ => None,
    }
}

fn extract_scene_nodes_topological(src: &SceneState) -> Vec<PrefabSubtreeNode> {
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

fn ensure_single_group_anchor_for_studio(nodes: &mut Vec<PrefabSubtreeNode>, group_label: &str) {
    let root_count = nodes.iter().filter(|n| n.parent_local_id.is_none()).count();
    let single_group_root = root_count == 1
        && nodes
            .iter()
            .find(|n| n.parent_local_id.is_none())
            .is_some_and(|n| n.kind == NodeKind::Group);
    if single_group_root {
        return;
    }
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
            name: sanitize_node_label(group_label, "ImportedGroup"),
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
    let group_name_src = options
        .group_name_override
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(raw_stem);
    let asset_slug = sanitize_group_segment(group_name_src);
    let group_label = sanitize_node_label(group_name_src, "ImportedModule");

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

                let (target_group_path, root_parent) =
                    resolve_target_group_placement(scene, &asset_slug, options)?;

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
                            group_path: target_group_path.to_string(),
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
                let mut used_palette = BTreeSet::new();
                for &nid in loaded.scene.nodes.keys() {
                    loaded
                        .scene
                        .collect_node_palette_indices(nid, &mut used_palette);
                }
                let (palette_remap, new_palette_entries) = scene
                    .palette
                    .plan_merge_from(&loaded.scene.palette, &used_palette);
                for node in &mut nodes {
                    remap_prefab_node_palette(node, &palette_remap);
                }

                if options.target == ModuleImportTarget::Studio {
                    ensure_single_group_anchor_for_studio(&mut nodes, &group_label);
                }

                let animation_count = loaded
                    .scene
                    .character_rig
                    .as_ref()
                    .map_or(0, |r| r.animations.len());
                let has_rig = loaded.scene.character_rig.is_some();
                let imported_node_count = nodes.len();
                let added_palette_slots = new_palette_entries.len();
                let is_child_group = target_group_path.is_child_group();

                let command = Command::ImportModuleGroup {
                    group_path: target_group_path.clone(),
                    type_file: final_type,
                    nodes,
                    palette_entries: new_palette_entries,
                    root_parent,
                    root_transform: options.root_transform,
                    rig: loaded.scene.character_rig.map(Box::new),
                    replace_existing_rig: options.replace_existing_rig,
                    render_ref_template: source_ref.map(Box::new),
                };

                return Ok(PreparedModuleImport {
                    command,
                    source_kind: ImportedSourceKind::TesselAsset,
                    target_group_path,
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

    let (target_group_path, root_parent) =
        resolve_target_group_placement(scene, &asset_slug, options)?;

    let desired_poly_type = match options.type_file_override {
        Some(tf) if tf.is_poly() => tf,
        Some(other) => {
            return Err(IoError::GroupTypeViolation {
                group_path: target_group_path.to_string(),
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
                    kind: NodeKind::LowPolyMesh,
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
                    group_label.clone()
                } else {
                    part_name
                };
                part_nodes.push(PrefabSubtreeNode {
                    local_id: (idx as u64) + 1,
                    name: sanitize_node_label(&label, &format!("ObjPart_{idx}")),
                    kind: NodeKind::LowPolyMesh,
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
        ensure_single_group_anchor_for_studio(&mut nodes, &group_label);
    }

    let animation_count = rig.as_ref().map_or(0, |r| r.animations.len());
    let has_rig = rig.is_some();
    let imported_node_count = nodes.len();
    let is_child_group = target_group_path.is_child_group();

    let command = Command::ImportModuleGroup {
        group_path: target_group_path.clone(),
        type_file: desired_poly_type,
        nodes,
        palette_entries: Vec::new(),
        root_parent,
        root_transform: options.root_transform,
        rig: rig.map(Box::new),
        replace_existing_rig: options.replace_existing_rig,
        render_ref_template: None,
    };

    Ok(PreparedModuleImport {
        command,
        source_kind,
        target_group_path,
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
    let root_node_id = scene
        .render_refs
        .get(&prepared.target_group_path)
        .and_then(|r| r.root_node_id)
        .or_else(|| allocated_node_ids.first().copied());
    let imported_rig = prepared.has_rig && (!had_rig_before || options.replace_existing_rig);

    Ok(ModuleImportReport {
        source_kind: prepared.source_kind,
        group_path: prepared.target_group_path,
        is_child_group: prepared.is_child_group,
        type_file: prepared.type_file,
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
