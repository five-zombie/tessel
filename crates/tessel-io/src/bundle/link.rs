//! Linked external `.tessel` (v3) modules & non-destructive per-instance overrides (`TS3`, Issue #23).
//!
//! Single Responsibility:
//! - Mount external `.tessel` (v3) asset bundles into `.tesselstudio` ChildGroups as live links
//!   (`link_module_into_scene`) without mutating the source `.tessel` bundle.
//! - Reload modified external `.tessel` modules (`reload_linked_modules_in_scene`) while preserving
//!   local non-destructive overrides (transform, visibility, color tint/shading, variant).
//! - Detach/localize linked ChildGroups into independent local studio objects (`localize_linked_module_in_scene`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tessel_core::{
    remap_prefab_node_palette, Command, CoreError, GroupPath, GroupTypeFile, HistoryStack,
    LinkedModuleOverride, LinkedModuleRef, NodeId, NodeKind, PaletteIndex, SceneState,
};

use crate::error::IoError;
use crate::workspace::resolve_sandbox_file_path;

use super::asset::load_asset_bundle;
use super::codec::{
    decode_msgpack_zstd, fnv1a_64, read_regular_file_bounded, MAX_COMPRESSED_FILE_BYTES,
    MAX_META_BYTES,
};
use super::import::{
    extract_scene_nodes_topological, prepare_module_import, wrap_nodes_in_child_group_for_studio,
    ModuleImportOptions, ModuleImportTarget,
};
use super::schema::AssetMetaFile;
use super::{inspect_bundle_kind, BundleKind};

/// Options for linking an external `.tessel` (v3) bundle into a `.tesselstudio` ChildGroup (`TS3`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LinkModuleOptions {
    pub import: ModuleImportOptions,
    /// Safe relative POSIX path stored inside `RenderRefEntry::linked_module.source_path`.
    pub relative_source_path: String,
    /// Non-destructive per-instance overrides applied on mount and preserved on every reload.
    pub overrides: LinkedModuleOverride,
}

/// Telemetry returned after linking an external `.tessel` module into a `.tesselstudio` scene.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkModuleReport {
    pub source_path: String,
    pub source_hash: String,
    pub source_commit_seq: u64,
    pub main_group_path: Option<String>,
    pub created_main_group: bool,
    pub group_path: String,
    pub type_file: GroupTypeFile,
    pub root_node_id: Option<u64>,
    pub node_ids: Vec<u64>,
    pub added_palette_slots: usize,
    pub imported_rig: bool,
    pub variant: Option<String>,
}

/// Per-group reload outcome reported by [`reload_linked_modules_in_scene`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReloadedLinkedGroupEntry {
    pub group_path: String,
    pub source_path: String,
    pub status: String,
    pub previous_hash: String,
    pub current_hash: String,
    pub node_count: usize,
}

/// Aggregate report returned by [`reload_linked_modules_in_scene`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReloadLinkedModulesReport {
    pub total_linked: usize,
    pub reloaded_count: usize,
    pub unchanged_count: usize,
    pub groups: Vec<ReloadedLinkedGroupEntry>,
}

/// Report returned by [`localize_linked_module_in_scene`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizeModuleReport {
    pub group_path: String,
    pub previous_source_path: String,
    pub node_count: usize,
}

/// Computes a deterministic `(content_hash, commit_seq)` fingerprint for a standalone `.tessel` (v3)
/// bundle without decoding all geometry items (O(1) meta inspection).
pub fn compute_asset_bundle_fingerprint(source_path: &Path) -> Result<(u64, u64), IoError> {
    let meta_stat = fs::symlink_metadata(source_path)?;
    if meta_stat.file_type().is_symlink() {
        return Err(IoError::InvalidBundleLayout(
            "symlinks cannot be linked as external .tessel modules".into(),
        ));
    }
    match inspect_bundle_kind(source_path)? {
        BundleKind::Studio => Err(IoError::UnsupportedNestedStudioImport(
            source_path.display().to_string(),
        )),
        BundleKind::Asset => {
            let meta_bytes =
                read_regular_file_bounded(&source_path.join("meta"), MAX_COMPRESSED_FILE_BYTES)?;
            let meta: AssetMetaFile = decode_msgpack_zstd(&meta_bytes, MAX_META_BYTES)?;
            let mut acc = Vec::with_capacity(64 + meta.items.len() * 16);
            acc.extend_from_slice(meta.type_file.as_str().as_bytes());
            acc.extend_from_slice(&meta.commit_seq.to_le_bytes());
            acc.extend_from_slice(&meta.revision.to_le_bytes());
            for (nid, rec) in &meta.items {
                acc.extend_from_slice(&nid.0.to_le_bytes());
                acc.extend_from_slice(rec.file_name.as_bytes());
                acc.extend_from_slice(&rec.content_hash.to_le_bytes());
            }
            if let Some(rh) = meta.rig_hash {
                acc.extend_from_slice(&rh.to_le_bytes());
            }
            for anim in &meta.animations {
                acc.extend_from_slice(anim.file_name.as_bytes());
                acc.extend_from_slice(&anim.content_hash.to_le_bytes());
            }
            Ok((fnv1a_64(&acc), meta.commit_seq))
        }
    }
}

/// Mounts an external `.tessel` (v3) asset bundle as a linked ChildGroup in a `.tesselstudio` scene
/// in one atomic Undo/Redo transaction, applying non-destructive overrides without mutating the source.
pub fn link_module_into_scene(
    scene: &mut SceneState,
    history: Option<&mut HistoryStack>,
    source_path: &Path,
    options: &LinkModuleOptions,
) -> Result<LinkModuleReport, IoError> {
    options
        .overrides
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid linked module overrides: {e}")))?;

    let (source_hash, source_commit_seq) = compute_asset_bundle_fingerprint(source_path)?;

    let mut import_opts = options.import.clone();
    import_opts.target = ModuleImportTarget::Studio;
    if import_opts.root_transform.is_none() {
        import_opts.root_transform = options.overrides.transform;
    }

    let prepared = prepare_module_import(scene, source_path, &import_opts)?;
    if prepared.source_kind != super::import::ImportedSourceKind::TesselAsset {
        return Err(IoError::InvalidFormat(
            "link_module only supports external modular .tessel (v3) asset bundles".into(),
        ));
    }

    let link_ref = LinkedModuleRef {
        source_path: options.relative_source_path.trim().to_string(),
        source_hash,
        source_commit_seq,
        overrides: options.overrides.clone(),
    };
    link_ref
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid linked_module metadata: {e}")))?;

    let existing_ids: BTreeSet<NodeId> = scene.nodes.keys().copied().collect();
    let had_rig_before = scene.character_rig.is_some();

    let tx = Command::Transaction(vec![
        prepared.command,
        Command::SetLinkedModule {
            group_path: prepared.target_group_path.clone(),
            linked_module: Some(link_ref.clone()),
        },
    ]);
    match history {
        Some(hist) => {
            hist.execute(scene, tx)?;
        }
        None => {
            tx.apply(scene)?;
        }
    }

    let node_ids: Vec<u64> = scene
        .nodes
        .keys()
        .copied()
        .filter(|id| !existing_ids.contains(id))
        .map(|id| id.0)
        .collect();
    let root_node_id = scene
        .render_refs
        .get(&prepared.target_group_path)
        .and_then(|r| r.root_node_id)
        .map(|id| id.0);
    let imported_rig = prepared.has_rig && (!had_rig_before || import_opts.replace_existing_rig);

    Ok(LinkModuleReport {
        source_path: link_ref.source_path,
        source_hash: format!("{source_hash:016x}"),
        source_commit_seq,
        main_group_path: prepared.main_group_path.map(|g| g.to_string()),
        created_main_group: prepared.created_main_group,
        group_path: prepared.target_group_path.to_string(),
        type_file: prepared.type_file,
        root_node_id,
        node_ids,
        added_palette_slots: prepared.added_palette_slots,
        imported_rig,
        variant: link_ref.overrides.variant,
    })
}

/// Reloads one or all linked external `.tessel` ChildGroups inside `scene` atomically, preserving
/// local placement, visibility, material overrides, and variant tags (`TS3`).
pub fn reload_linked_modules_in_scene(
    scene: &mut SceneState,
    history: Option<&mut HistoryStack>,
    sandbox_root: &Path,
    is_workspace: bool,
    filter_group: Option<&GroupPath>,
    force: bool,
) -> Result<ReloadLinkedModulesReport, IoError> {
    if let Some(gp) = filter_group {
        let entry = scene
            .render_refs
            .get(gp)
            .ok_or_else(|| IoError::Core(CoreError::RenderRefNotFound(gp.to_string())))?;
        if entry.linked_module.is_none() {
            return Err(IoError::InvalidBundleLayout(format!(
                "studio group '{}' is not a linked external .tessel module",
                gp.as_str()
            )));
        }
    }

    let targets: Vec<(GroupPath, LinkedModuleRef, GroupTypeFile)> = scene
        .render_refs
        .iter()
        .filter_map(|(gp, entry)| {
            if let Some(filter) = filter_group {
                if gp != filter {
                    return None;
                }
            }
            entry
                .linked_module
                .as_ref()
                .map(|lm| (gp.clone(), lm.clone(), entry.type_file))
        })
        .collect();

    let mut report = ReloadLinkedModulesReport {
        total_linked: targets.len(),
        ..Default::default()
    };
    if targets.is_empty() {
        return Ok(report);
    }

    let mut reload_cmds: Vec<Command> = Vec::new();
    let mut pending_entries: Vec<(GroupPath, String, u64, u64)> = Vec::new();

    for (gp, lm, existing_tf) in targets {
        if scene.is_group_effectively_locked(&gp) {
            return Err(IoError::Core(CoreError::LockedNodeOrGroup(format!(
                "linked studio group '{}' is locked and cannot be reloaded",
                gp.as_str()
            ))));
        }

        let resolved_src = resolve_sandbox_file_path(sandbox_root, &lm.source_path, is_workspace)?;
        let (new_hash, new_commit_seq) = compute_asset_bundle_fingerprint(&resolved_src)?;

        if !force && new_hash == lm.source_hash && lm.source_hash != 0 {
            report.unchanged_count += 1;
            let node_count = scene
                .render_refs
                .get(&gp)
                .map_or(0, |e| e.member_node_ids.len());
            report.groups.push(ReloadedLinkedGroupEntry {
                group_path: gp.to_string(),
                source_path: lm.source_path,
                status: "unchanged".into(),
                previous_hash: format!("{:016x}", lm.source_hash),
                current_hash: format!("{new_hash:016x}"),
                node_count,
            });
            continue;
        }

        let loaded = load_asset_bundle(&resolved_src)?;
        let src_root = GroupPath::single_asset_root();
        let resolved_tf = loaded
            .scene
            .render_refs
            .get(&src_root)
            .map(|r| r.type_file)
            .unwrap_or(existing_tf);

        let mut nodes = extract_scene_nodes_topological(&loaded.scene);
        if nodes.is_empty() {
            return Err(IoError::EmptyCanvas);
        }
        for n in &nodes {
            if !resolved_tf.allows_node_kind(n.kind) {
                return Err(IoError::GroupTypeViolation {
                    group_path: gp.to_string(),
                    type_file: resolved_tf.to_string(),
                    detail: format!(
                        "reloaded node '{}' ({:?}) violates type_file '{}'",
                        n.name,
                        n.kind,
                        resolved_tf.as_str()
                    ),
                });
            }
        }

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

        let child_label = scene
            .render_refs
            .get(&gp)
            .and_then(|e| e.root_node_id)
            .and_then(|rid| scene.nodes.get(&rid))
            .map(|n| n.name.clone())
            .unwrap_or_else(|| gp.leaf().to_string());
        wrap_nodes_in_child_group_for_studio(&mut nodes, &child_label);

        // Preserve any live uniform material override edited in the studio if not already recorded.
        let mut updated_lm = lm.clone();
        updated_lm.source_hash = new_hash;
        updated_lm.source_commit_seq = new_commit_seq;
        if updated_lm.overrides.material_override.is_none() {
            if let Some(entry) = scene.render_refs.get(&gp) {
                let mut distinct_ovs = Vec::new();
                for &mid in &entry.member_node_ids {
                    if Some(mid) != entry.root_node_id
                        && scene
                            .nodes
                            .get(&mid)
                            .is_some_and(|n| n.kind != NodeKind::Group)
                    {
                        if let Some(ov) = scene.node_material_overrides.get(&mid).copied() {
                            if !distinct_ovs.contains(&ov) {
                                distinct_ovs.push(ov);
                            }
                        }
                    }
                }
                if distinct_ovs.len() == 1 {
                    updated_lm.overrides.material_override = Some(distinct_ovs[0]);
                }
            }
        }

        pending_entries.push((gp.clone(), lm.source_path, lm.source_hash, new_hash));
        reload_cmds.push(Command::ReloadLinkedModuleGroup {
            group_path: gp,
            type_file: resolved_tf,
            nodes,
            palette_entries: new_palette_entries,
            rig: loaded.scene.character_rig.map(Box::new),
            replace_existing_rig: false,
            linked_module: updated_lm,
        });
    }

    if !reload_cmds.is_empty() {
        let tx = if reload_cmds.len() == 1 {
            reload_cmds.remove(0)
        } else {
            Command::Transaction(reload_cmds)
        };
        match history {
            Some(hist) => {
                hist.execute(scene, tx)?;
            }
            None => {
                tx.apply(scene)?;
            }
        }
        for (gp, src_path, prev_hash, cur_hash) in pending_entries {
            let node_count = scene
                .render_refs
                .get(&gp)
                .map_or(0, |e| e.member_node_ids.len());
            report.reloaded_count += 1;
            report.groups.push(ReloadedLinkedGroupEntry {
                group_path: gp.to_string(),
                source_path: src_path,
                status: "reloaded".into(),
                previous_hash: format!("{prev_hash:016x}"),
                current_hash: format!("{cur_hash:016x}"),
                node_count,
            });
        }
    }

    report
        .groups
        .sort_by(|a, b| a.group_path.cmp(&b.group_path));
    Ok(report)
}

/// Converts a linked external `.tessel` ChildGroup into independent local editable studio nodes
/// by detaching its external link metadata while keeping all current geometry and overrides (`TS3`).
pub fn localize_linked_module_in_scene(
    scene: &mut SceneState,
    history: Option<&mut HistoryStack>,
    group_path: &GroupPath,
) -> Result<LocalizeModuleReport, IoError> {
    let entry = scene
        .render_refs
        .get(group_path)
        .ok_or_else(|| IoError::Core(CoreError::RenderRefNotFound(group_path.to_string())))?;
    let Some(prev_link) = entry.linked_module.clone() else {
        return Err(IoError::InvalidBundleLayout(format!(
            "studio group '{}' is already local (no external .tessel link attached)",
            group_path.as_str()
        )));
    };
    let node_count = entry.member_node_ids.len();

    let cmd = Command::SetLinkedModule {
        group_path: group_path.clone(),
        linked_module: None,
    };
    match history {
        Some(hist) => {
            hist.execute(scene, cmd)?;
        }
        None => {
            cmd.apply(scene)?;
        }
    }

    Ok(LocalizeModuleReport {
        group_path: group_path.to_string(),
        previous_source_path: prev_link.source_path,
        node_count,
    })
}

/// Helper to merge a `BTreeMap` of palette remappings (kept unused-warning free).
#[allow(dead_code)]
fn _palette_remap_placeholder(_m: &BTreeMap<PaletteIndex, PaletteIndex>) {}
