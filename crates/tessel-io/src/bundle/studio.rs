use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use tessel_core::{
    AnimationClip, GroupLoadState, GroupPath, GroupTypeFile, NodeId, NodeKind, SceneNode,
    SceneState, STUDIO_GROUPS_PREFIX,
};

use crate::error::IoError;
use crate::project::validate_loaded_scene;
use crate::write_file_bytes_atomic;

use super::codec::{
    allocate_entry_filename, compress_zstd, decode_msgpack_zstd, decode_msgpack_zstd_with_budgets,
    encode_msgpack_named, ensure_real_dir_inside_bundle, fnv1a_64, is_regular_non_symlink_file,
    read_regular_file_bounded, validate_single_entry_file, BUNDLE_SCHEMA_VERSION,
    MAX_COMPRESSED_FILE_BYTES, MAX_ITEM_BYTES, MAX_META_BYTES, MAX_THUMBNAIL_BYTES,
    MAX_TYPE_FILE_BYTES, STUDIO_FORMAT_ID,
};
use super::manifest::{
    build_studio_canonical_manifest, encode_studio_manifest_json, STUDIO_MANIFEST_FILENAME,
};
use super::schema::{
    AnimRefRecord, BundleItemPayload, ItemRefRecord, RigSkeletonPayload, SceneSettingsSnapshot,
    StudioConfigFile, StudioGroupRefRecord, StudioRefFile,
};
use super::{BundleKind, BundleSaveReport, LoadedBundle, SaveBundleOptions};

fn is_valid_studio_group_path(gp: &GroupPath) -> bool {
    gp.as_str().starts_with(STUDIO_GROUPS_PREFIX)
        && gp.as_str().as_bytes().get(STUDIO_GROUPS_PREFIX.len()) == Some(&b'/')
        && gp.depth() >= 2
}

fn group_dir_path(bundle_dir: &Path, gp: &GroupPath) -> PathBuf {
    let mut path = bundle_dir.to_path_buf();
    for seg in gp.segments() {
        path.push(seg);
    }
    path
}

fn try_read_existing_studio_ref(bundle_dir: &Path) -> Option<StudioRefFile> {
    let ref_path = bundle_dir.join("studio").join("ref");
    let compressed = read_regular_file_bounded(&ref_path, MAX_COMPRESSED_FILE_BYTES).ok()?;
    let ref_file: StudioRefFile = decode_msgpack_zstd(&compressed, MAX_META_BYTES).ok()?;
    if ref_file.format == STUDIO_FORMAT_ID && ref_file.schema_version == BUNDLE_SCHEMA_VERSION {
        Some(ref_file)
    } else {
        None
    }
}

fn resolve_rig_owner_group(
    scene: &SceneState,
    node_groups: &BTreeMap<NodeId, GroupPath>,
) -> Result<Option<GroupPath>, IoError> {
    let Some(rig) = &scene.character_rig else {
        return Ok(None);
    };
    // 1. Prefer any explicit `NodeKind::RigRoot` node's owning group.
    let mut candidate: Option<GroupPath> = None;
    for (&nid, node) in &scene.nodes {
        if node.kind == NodeKind::RigRoot {
            if let Some(gp) = node_groups.get(&nid) {
                if let Some(existing) = &candidate {
                    if existing != gp {
                        return Err(IoError::InvalidBundleLayout(
                            "rig cannot span multiple groups; keep RigRoot inside one group-scene or child-group".into(),
                        ));
                    }
                } else {
                    candidate = Some(gp.clone());
                }
            }
        }
    }
    // 2. Otherwise inspect bound mesh/voxel nodes.
    if candidate.is_none() {
        for binding in &rig.bindings {
            if let Some(gp) = node_groups.get(&binding.node_id) {
                if let Some(existing) = &candidate {
                    if existing != gp {
                        return Err(IoError::InvalidBundleLayout(format!(
                            "character rig bindings span multiple groups ('{}' vs '{}'); rig must remain in one group",
                            existing.as_str(),
                            gp.as_str()
                        )));
                    }
                } else {
                    candidate = Some(gp.clone());
                }
            }
        }
    }
    // 3. Fallback: first registered group whose type_file permits a rig.
    if candidate.is_none() {
        candidate = scene
            .render_refs
            .iter()
            .find(|(_, entry)| entry.type_file.allows_node_kind(NodeKind::RigRoot))
            .map(|(gp, _)| gp.clone());
    }
    let Some(owner) = candidate else {
        return Err(IoError::InvalidBundleLayout(
            "scene contains a CharacterRig but no compatible 3D group-scene/child-group exists to host it".into(),
        ));
    };
    let entry = scene.render_refs.get(&owner).ok_or_else(|| {
        IoError::InvalidBundleLayout(format!("missing render_ref for rig owner '{}'", owner))
    })?;
    if !entry.type_file.allows_node_kind(NodeKind::RigRoot) {
        return Err(IoError::GroupTypeViolation {
            group_path: owner.to_string(),
            type_file: entry.type_file.to_string(),
            detail: "character rig cannot be stored inside this group's type_file".into(),
        });
    }
    Ok(Some(owner))
}

fn build_group_node_stubs(
    scene: &SceneState,
    group_nodes: &BTreeSet<NodeId>,
) -> BTreeMap<NodeId, SceneNode> {
    let mut stubs = BTreeMap::new();
    for &nid in group_nodes {
        if let Some(node) = scene.nodes.get(&nid) {
            stubs.insert(nid, node.clone());
        }
    }
    stubs
}

fn can_preserve_evicted_group_on_disk(
    scene: &SceneState,
    gp: &GroupPath,
    group_dir: &Path,
    type_file: GroupTypeFile,
    group_nodes: &BTreeSet<NodeId>,
    prev: &StudioGroupRefRecord,
) -> bool {
    if scene.effective_group_load_state(gp).is_loaded() || !scene.group_has_evicted_payloads(gp) {
        return false;
    }
    if prev.render_ref.type_file != type_file
        || prev.items.len() != group_nodes.len()
        || !group_nodes.iter().all(|id| prev.items.contains_key(id))
    {
        return false;
    }
    for rec in prev.items.values() {
        let Ok(p) = validate_single_entry_file(group_dir, &rec.file_name, false) else {
            return false;
        };
        if !is_regular_non_symlink_file(&p) {
            return false;
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn can_skip_clean_group(
    group_dir: &Path,
    type_file: GroupTypeFile,
    type_file_hash: u64,
    group_nodes: &BTreeSet<NodeId>,
    has_rig: bool,
    rig_id: Option<&str>,
    rig_anim_count: usize,
    prev: &StudioGroupRefRecord,
) -> bool {
    if prev.render_ref.type_file != type_file || prev.type_file_hash != type_file_hash {
        return false;
    }
    if prev.items.len() != group_nodes.len()
        || !group_nodes.iter().all(|id| prev.items.contains_key(id))
    {
        return false;
    }
    if prev.rig_hash.is_some() != has_rig || prev.rig_id.as_deref() != rig_id {
        return false;
    }
    if has_rig && prev.animations.len() != rig_anim_count {
        return false;
    }
    let tf_bytes_ok = read_regular_file_bounded(&group_dir.join("type_file"), MAX_TYPE_FILE_BYTES)
        .ok()
        .is_some_and(|b| fnv1a_64(&b) == type_file_hash);
    if !tf_bytes_ok {
        return false;
    }
    for rec in prev.items.values() {
        let Ok(p) = validate_single_entry_file(group_dir, &rec.file_name, false) else {
            return false;
        };
        if !is_regular_non_symlink_file(&p) {
            return false;
        }
    }
    if has_rig {
        if !is_regular_non_symlink_file(&group_dir.join("rig")) {
            return false;
        }
        let anim_dir = group_dir.join("animations");
        for anim in &prev.animations {
            let Ok(p) = validate_single_entry_file(&anim_dir, &anim.file_name, true) else {
                return false;
            };
            if !is_regular_non_symlink_file(&p) {
                return false;
            }
        }
    }
    true
}

/// Saves `scene` into a modular `.tesselstudio` directory bundle (`studio/config`, `studio/ref`,
/// and `group-scenes/` with arbitrarily nested `child-group`s).
///
/// Writes only dirty/changed items via named MessagePack + Zstd, commits `studio/ref` LAST using
/// atomic temp-file + `sync_all` + `rename`, and garbage-collects stale files post-commit.
pub fn save_studio_bundle(
    bundle_dir: &Path,
    scene: &SceneState,
    options: &SaveBundleOptions,
) -> Result<BundleSaveReport, IoError> {
    // 1. Validate all studio group paths, strict 3-level hierarchy, and render_ref metadata before touching disk.
    scene
        .studio_render_config
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid studio_render_config: {e}")))?;
    tessel_core::validate_studio_hierarchy(scene).map_err(|e| match e {
        tessel_core::CoreError::GroupTypeMismatch {
            group_path,
            expected,
            kind,
        } => IoError::GroupTypeViolation {
            group_path,
            type_file: expected,
            detail: format!("node kind {kind:?} violates group type_file"),
        },
        other => IoError::InvalidBundleLayout(other.to_string()),
    })?;
    for (gp, entry) in &scene.render_refs {
        if !is_valid_studio_group_path(gp) {
            return Err(IoError::InvalidBundleLayout(format!(
                "studio group path '{}' must reside under '{STUDIO_GROUPS_PREFIX}/<group>'",
                gp.as_str()
            )));
        }
        if &entry.group_path != gp {
            return Err(IoError::InvalidBundleLayout(format!(
                "render_ref key '{}' does not match entry.group_path '{}'",
                gp.as_str(),
                entry.group_path.as_str()
            )));
        }
        entry.validated().map_err(|e| {
            IoError::InvalidFormat(format!("invalid render_ref '{}': {e}", gp.as_str()))
        })?;
    }

    // 2. Partition all scene nodes deterministically into their owning group & enforce `type_file`.
    let mut node_groups: BTreeMap<NodeId, GroupPath> = BTreeMap::new();
    let mut nodes_by_group: BTreeMap<GroupPath, BTreeSet<NodeId>> = scene
        .render_refs
        .keys()
        .map(|gp| (gp.clone(), BTreeSet::new()))
        .collect();

    for (&nid, node) in &scene.nodes {
        let gp = scene.group_path_for_node(nid).cloned().ok_or_else(|| {
            IoError::InvalidBundleLayout(format!(
                "node {} ('{}') is not assigned to any '{STUDIO_GROUPS_PREFIX}/*' RenderRefEntry",
                nid.0, node.name
            ))
        })?;
        let entry = scene.render_refs.get(&gp).ok_or_else(|| {
            IoError::InvalidBundleLayout(format!(
                "node {} references unregistered group '{}'",
                nid.0,
                gp.as_str()
            ))
        })?;
        if !entry.type_file.allows_node_kind(node.kind) {
            return Err(IoError::GroupTypeViolation {
                group_path: gp.to_string(),
                type_file: entry.type_file.to_string(),
                detail: format!(
                    "node {} ('{}') has kind {:?} which is incompatible with '{}'",
                    nid.0,
                    node.name,
                    node.kind,
                    entry.type_file.as_str()
                ),
            });
        }
        node_groups.insert(nid, gp.clone());
        nodes_by_group.entry(gp).or_default().insert(nid);
    }

    let mut rig_by_group: BTreeMap<GroupPath, (Option<String>, &tessel_core::CharacterRig)> =
        BTreeMap::new();
    for (rig_id, scoped) in &scene.scoped_rigs {
        let entry = scene.render_refs.get(&scoped.group_path).ok_or_else(|| {
            IoError::InvalidBundleLayout(format!(
                "scoped rig '{}' references unregistered group '{}'",
                rig_id,
                scoped.group_path.as_str()
            ))
        })?;
        if !entry.type_file.allows_node_kind(NodeKind::RigRoot) {
            return Err(IoError::GroupTypeViolation {
                group_path: scoped.group_path.to_string(),
                type_file: entry.type_file.to_string(),
                detail: format!(
                    "scoped rig '{}' cannot be stored inside this group's type_file",
                    rig_id
                ),
            });
        }
        if rig_by_group
            .insert(
                scoped.group_path.clone(),
                (Some(rig_id.clone()), &scoped.rig),
            )
            .is_some()
        {
            return Err(IoError::InvalidBundleLayout(format!(
                "multiple scoped rigs target the same group '{}'",
                scoped.group_path.as_str()
            )));
        }
    }
    if let (Some(owner), Some(legacy_rig)) = (
        resolve_rig_owner_group(scene, &node_groups)?,
        scene.character_rig.as_ref(),
    ) {
        if rig_by_group.contains_key(&owner) {
            return Err(IoError::InvalidBundleLayout(format!(
                "legacy global character_rig collides with scoped rig on group '{}'",
                owner.as_str()
            )));
        }
        rig_by_group.insert(owner, (None, legacy_rig));
    }

    // 3. Collect immediate child-group directory names per parent so item filenames never collide
    //    with nested `child-group/` subdirectories.
    let mut child_dir_names_by_parent: BTreeMap<GroupPath, BTreeSet<String>> = BTreeMap::new();
    for gp in scene.render_refs.keys() {
        if let Some(parent) = gp.parent() {
            if is_valid_studio_group_path(&parent) {
                child_dir_names_by_parent
                    .entry(parent)
                    .or_default()
                    .insert(gp.leaf().to_string());
            }
        }
    }

    // 4. Create base directories cleanly (rejecting symlinks).
    let studio_dir = bundle_dir.join("studio");
    let groups_root_dir = bundle_dir.join(STUDIO_GROUPS_PREFIX);
    ensure_real_dir_inside_bundle(bundle_dir, &studio_dir)?;
    ensure_real_dir_inside_bundle(bundle_dir, &groups_root_dir)?;

    let prev_ref = try_read_existing_studio_ref(bundle_dir);
    let mut report = BundleSaveReport {
        kind: BundleKind::Studio,
        ..Default::default()
    };
    let zstd_level = options.zstd_level;

    // 5. Write `studio/config` atomically (skip if identical to on-disk file).
    let config_file = StudioConfigFile {
        format: STUDIO_FORMAT_ID.to_string(),
        schema_version: BUNDLE_SCHEMA_VERSION,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        settings: SceneSettingsSnapshot::from_scene(scene),
    };
    let config_raw = encode_msgpack_named(&config_file)?;
    let config_compressed = compress_zstd(&config_raw, zstd_level)?;
    let config_path = studio_dir.join("config");
    let config_unchanged = read_regular_file_bounded(&config_path, MAX_COMPRESSED_FILE_BYTES)
        .ok()
        .as_deref()
        == Some(config_compressed.as_slice());
    if !config_unchanged {
        write_file_bytes_atomic(&config_path, &config_compressed)?;
        report.total_bytes_written = report
            .total_bytes_written
            .saturating_add(config_compressed.len());
    }

    // 6. Process each group (clean-group O(1) skip or parallel item-level write-only-dirty).
    let mut new_groups: BTreeMap<GroupPath, StudioGroupRefRecord> = BTreeMap::new();

    for (gp, entry) in &scene.render_refs {
        let group_dir = group_dir_path(bundle_dir, gp);
        ensure_real_dir_inside_bundle(bundle_dir, &group_dir)?;

        let group_nodes = nodes_by_group.get(gp).cloned().unwrap_or_default();
        let group_rig = rig_by_group.get(gp);
        let has_rig = group_rig.is_some();
        let rig_id_opt = group_rig.and_then(|(id, _)| id.as_deref());
        let rig_anim_count = group_rig.map_or(0, |(_, r)| r.animations.len());
        let type_file_bytes = format!("{}\n", entry.type_file.as_str()).into_bytes();
        let type_file_hash = fnv1a_64(&type_file_bytes);

        let prev_group = prev_ref.as_ref().and_then(|r| r.groups.get(gp));
        let group_node_stubs = build_group_node_stubs(scene, &group_nodes);

        // TS6: Preserve untouched on-disk item files for evicted ProxyBbox/Unloaded groups so
        // incremental saves of other Loaded groups never overwrite evicted payloads with empty data.
        if let Some(pg) = prev_group {
            if can_preserve_evicted_group_on_disk(
                scene,
                gp,
                &group_dir,
                entry.type_file,
                &group_nodes,
                pg,
            ) {
                report.skipped_groups += 1;
                report.skipped_items += pg.items.len();
                report.skipped_animations += pg.animations.len();
                let mut carried_ref = entry.clone();
                carried_ref.dirty = false;
                new_groups.insert(
                    gp.clone(),
                    StudioGroupRefRecord {
                        render_ref: carried_ref,
                        type_file_hash: pg.type_file_hash,
                        items: pg.items.clone(),
                        node_stubs: if group_node_stubs.is_empty() {
                            pg.node_stubs.clone()
                        } else {
                            group_node_stubs
                        },
                        rig_hash: pg.rig_hash,
                        rig_id: pg.rig_id.clone(),
                        animations: pg.animations.clone(),
                    },
                );
                continue;
            }
        }

        // O(1) clean-group fast path when caller maintains `RenderRefEntry::dirty`.
        if options.trust_dirty_flags && !entry.dirty {
            if let Some(pg) = prev_group {
                if can_skip_clean_group(
                    &group_dir,
                    entry.type_file,
                    type_file_hash,
                    &group_nodes,
                    has_rig,
                    rig_id_opt,
                    rig_anim_count,
                    pg,
                ) {
                    report.skipped_groups += 1;
                    report.skipped_items += pg.items.len();
                    report.skipped_animations += pg.animations.len();
                    let mut carried_ref = entry.clone();
                    carried_ref.dirty = false;
                    new_groups.insert(
                        gp.clone(),
                        StudioGroupRefRecord {
                            render_ref: carried_ref,
                            type_file_hash,
                            items: pg.items.clone(),
                            node_stubs: group_node_stubs,
                            rig_hash: pg.rig_hash,
                            rig_id: pg.rig_id.clone(),
                            animations: pg.animations.clone(),
                        },
                    );
                    continue;
                }
            }
        }

        let mut group_had_writes = false;

        // Write `type_file` if missing or on-disk bytes differ (defeats external file tampering).
        let tf_path = group_dir.join("type_file");
        let tf_unchanged = prev_group.is_some_and(|pg| pg.type_file_hash == type_file_hash)
            && read_regular_file_bounded(&tf_path, MAX_TYPE_FILE_BYTES)
                .ok()
                .as_deref()
                == Some(type_file_bytes.as_slice());
        if !tf_unchanged {
            write_file_bytes_atomic(&tf_path, &type_file_bytes)?;
            report.total_bytes_written = report
                .total_bytes_written
                .saturating_add(type_file_bytes.len());
            group_had_writes = true;
        }

        // Reserve child-group directory names so items never collide with subdirectories.
        let mut used_names: BTreeSet<String> = child_dir_names_by_parent
            .get(gp)
            .cloned()
            .unwrap_or_default();
        let mut node_filenames: Vec<(NodeId, String)> = Vec::with_capacity(group_nodes.len());
        if let Some(pg) = prev_group {
            for (&nid, rec) in &pg.items {
                if group_nodes.contains(&nid)
                    && validate_single_entry_file(&group_dir, &rec.file_name, false).is_ok()
                    && used_names.insert(rec.file_name.clone())
                {
                    node_filenames.push((nid, rec.file_name.clone()));
                }
            }
        }
        let assigned_ids: BTreeSet<NodeId> = node_filenames.iter().map(|(id, _)| *id).collect();
        for &nid in &group_nodes {
            if !assigned_ids.contains(&nid) {
                let raw_name = scene.nodes.get(&nid).map_or("item", |n| n.name.as_str());
                let fname = allocate_entry_filename(raw_name, "item", nid.0, &mut used_names);
                node_filenames.push((nid, fname));
            }
        }
        node_filenames.sort_by_key(|(id, _)| *id);

        struct PreparedItemWrite {
            node_id: NodeId,
            file_name: String,
            content_hash: u64,
            compressed: Option<Vec<u8>>,
        }

        let prepared_items: Vec<PreparedItemWrite> = node_filenames
            .par_iter()
            .map(|(nid, fname)| -> Result<PreparedItemWrite, IoError> {
                let payload =
                    BundleItemPayload::extract_from_scene(scene, *nid).ok_or_else(|| {
                        IoError::InvalidBundleLayout(format!("missing scene node {}", nid.0))
                    })?;
                let raw = encode_msgpack_named(&payload)?;
                let content_hash = fnv1a_64(&raw);
                let target_path = validate_single_entry_file(&group_dir, fname, false)?;
                let unchanged = prev_group.is_some_and(|pg| {
                    pg.items
                        .get(nid)
                        .is_some_and(|r| r.file_name == *fname && r.content_hash == content_hash)
                }) && is_regular_non_symlink_file(&target_path);

                let compressed = if unchanged {
                    None
                } else {
                    Some(compress_zstd(&raw, zstd_level)?)
                };
                Ok(PreparedItemWrite {
                    node_id: *nid,
                    file_name: fname.clone(),
                    content_hash,
                    compressed,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        let mut new_items = BTreeMap::new();
        for item in prepared_items {
            if let Some(bytes) = item.compressed {
                let target_path = validate_single_entry_file(&group_dir, &item.file_name, false)?;
                write_file_bytes_atomic(&target_path, &bytes)?;
                report.written_items += 1;
                report.total_bytes_written = report.total_bytes_written.saturating_add(bytes.len());
                group_had_writes = true;
            } else {
                report.skipped_items += 1;
            }
            new_items.insert(
                item.node_id,
                ItemRefRecord {
                    file_name: item.file_name,
                    content_hash: item.content_hash,
                },
            );
        }

        // Write co-located `rig` and `animations/*` if this group owns a character rig (scoped or legacy).
        let mut new_rig_hash = None;
        let mut new_rig_id = None;
        let mut new_animations = Vec::new();
        if let Some((opt_id, rig)) = group_rig {
            new_rig_id = opt_id.clone();
            let rig = *rig;
            {
                let raw_rig = encode_msgpack_named(&RigSkeletonPayload::from_rig(rig))?;
                let rig_hash = fnv1a_64(&raw_rig);
                let rig_path = group_dir.join("rig");
                let rig_unchanged = prev_group
                    .and_then(|pg| pg.rig_hash)
                    .is_some_and(|h| h == rig_hash)
                    && is_regular_non_symlink_file(&rig_path);
                if !rig_unchanged {
                    let compressed = compress_zstd(&raw_rig, zstd_level)?;
                    write_file_bytes_atomic(&rig_path, &compressed)?;
                    report.total_bytes_written =
                        report.total_bytes_written.saturating_add(compressed.len());
                    group_had_writes = true;
                }
                new_rig_hash = Some(rig_hash);

                if !rig.animations.is_empty() {
                    let anim_dir = group_dir.join("animations");
                    ensure_real_dir_inside_bundle(bundle_dir, &anim_dir)?;
                    let mut used_anim_names = BTreeSet::new();
                    let anim_targets: Vec<(usize, String)> = rig
                        .animations
                        .iter()
                        .enumerate()
                        .map(|(idx, clip)| {
                            let fname = allocate_entry_filename(
                                &format!("{idx:03}_{}", clip.name),
                                "anim",
                                idx as u64,
                                &mut used_anim_names,
                            );
                            (idx, fname)
                        })
                        .collect();

                    struct PreparedAnimWrite {
                        file_name: String,
                        content_hash: u64,
                        compressed: Option<Vec<u8>>,
                    }

                    let prepared_anims: Vec<PreparedAnimWrite> = anim_targets
                        .par_iter()
                        .map(|(idx, fname)| -> Result<PreparedAnimWrite, IoError> {
                            let raw = encode_msgpack_named(&rig.animations[*idx])?;
                            let content_hash = fnv1a_64(&raw);
                            let target_path = validate_single_entry_file(&anim_dir, fname, true)?;
                            let unchanged = prev_group.is_some_and(|pg| {
                                pg.animations.iter().any(|a| {
                                    a.file_name == *fname && a.content_hash == content_hash
                                })
                            }) && is_regular_non_symlink_file(&target_path);
                            let compressed = if unchanged {
                                None
                            } else {
                                Some(compress_zstd(&raw, zstd_level)?)
                            };
                            Ok(PreparedAnimWrite {
                                file_name: fname.clone(),
                                content_hash,
                                compressed,
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?;

                    for anim in prepared_anims {
                        if let Some(bytes) = anim.compressed {
                            let target_path =
                                validate_single_entry_file(&anim_dir, &anim.file_name, true)?;
                            write_file_bytes_atomic(&target_path, &bytes)?;
                            report.written_animations += 1;
                            report.total_bytes_written =
                                report.total_bytes_written.saturating_add(bytes.len());
                            group_had_writes = true;
                        } else {
                            report.skipped_animations += 1;
                        }
                        new_animations.push(AnimRefRecord {
                            file_name: anim.file_name,
                            content_hash: anim.content_hash,
                        });
                    }
                }
            }
        }

        if group_had_writes {
            report.written_groups += 1;
        } else {
            report.skipped_groups += 1;
        }

        let mut clean_ref = entry.clone();
        clean_ref.dirty = false;
        new_groups.insert(
            gp.clone(),
            StudioGroupRefRecord {
                render_ref: clean_ref,
                type_file_hash,
                items: new_items,
                node_stubs: group_node_stubs,
                rig_hash: new_rig_hash,
                rig_id: new_rig_id,
                animations: new_animations,
            },
        );
    }

    // 7. Write optional `thumbnail.png`.
    if let Some(png) = options.thumbnail_png.as_deref() {
        write_file_bytes_atomic(&bundle_dir.join("thumbnail.png"), png)?;
        report.total_bytes_written = report.total_bytes_written.saturating_add(png.len());
    }

    // 8. Write Git-friendly deterministic canonical JSON manifest (`studio/manifest.json`)
    //    and ATOMIC COMMIT POINT `studio/ref` LAST via temp-file + `sync_all` + `rename`.
    let commit_seq = prev_ref
        .as_ref()
        .map_or(1, |r| r.commit_seq.saturating_add(1));
    let new_ref = StudioRefFile {
        format: STUDIO_FORMAT_ID.to_string(),
        schema_version: BUNDLE_SCHEMA_VERSION,
        commit_seq,
        selected_node: scene.selected_node,
        selected_face: scene.selected_face,
        selected_bone: scene.selected_bone,
        next_node_id: scene.next_node_id(),
        revision: scene.revision,
        groups: new_groups.clone(),
    };
    let canonical_manifest = build_studio_canonical_manifest(scene, &new_ref);
    let manifest_bytes = encode_studio_manifest_json(&canonical_manifest)?;
    let manifest_path = studio_dir.join(STUDIO_MANIFEST_FILENAME);
    let manifest_unchanged = read_regular_file_bounded(&manifest_path, MAX_META_BYTES)
        .ok()
        .as_deref()
        == Some(manifest_bytes.as_slice());
    if !manifest_unchanged {
        write_file_bytes_atomic(&manifest_path, &manifest_bytes)?;
        report.total_bytes_written = report
            .total_bytes_written
            .saturating_add(manifest_bytes.len());
        report.manifest_written = true;
    }

    let ref_bytes = compress_zstd(&encode_msgpack_named(&new_ref)?, zstd_level)?;
    write_file_bytes_atomic(&studio_dir.join("ref"), &ref_bytes)?;
    report.total_bytes_written = report.total_bytes_written.saturating_add(ref_bytes.len());
    report.commit_seq = commit_seq;

    // 9. Post-commit cleanup of stale tracked files & removed group directories (deepest first).
    if let Some(prev) = prev_ref {
        let mut stale_group_paths: Vec<GroupPath> = Vec::new();
        for (gp, old_group) in &prev.groups {
            let group_dir = group_dir_path(bundle_dir, gp);
            match new_groups.get(gp) {
                Some(live_group) => {
                    let live_items: BTreeSet<&str> = live_group
                        .items
                        .values()
                        .map(|r| r.file_name.as_str())
                        .collect();
                    for old_rec in old_group.items.values() {
                        if !live_items.contains(old_rec.file_name.as_str()) {
                            if let Ok(old_p) =
                                validate_single_entry_file(&group_dir, &old_rec.file_name, false)
                            {
                                if is_regular_non_symlink_file(&old_p)
                                    && fs::remove_file(&old_p).is_ok()
                                {
                                    report.removed_files += 1;
                                }
                            }
                        }
                    }
                    if old_group.rig_hash.is_some() && live_group.rig_hash.is_none() {
                        let old_rig = group_dir.join("rig");
                        if is_regular_non_symlink_file(&old_rig)
                            && fs::remove_file(&old_rig).is_ok()
                        {
                            report.removed_files += 1;
                        }
                    }
                    let anim_dir = group_dir.join("animations");
                    let live_anims: BTreeSet<&str> = live_group
                        .animations
                        .iter()
                        .map(|a| a.file_name.as_str())
                        .collect();
                    for old_anim in &old_group.animations {
                        if !live_anims.contains(old_anim.file_name.as_str()) {
                            if let Ok(old_p) =
                                validate_single_entry_file(&anim_dir, &old_anim.file_name, true)
                            {
                                if is_regular_non_symlink_file(&old_p)
                                    && fs::remove_file(&old_p).is_ok()
                                {
                                    report.removed_files += 1;
                                }
                            }
                        }
                    }
                    if live_group.animations.is_empty() && anim_dir.is_dir() {
                        let _ = fs::remove_dir(&anim_dir);
                    }
                }
                None => {
                    for old_rec in old_group.items.values() {
                        if let Ok(old_p) =
                            validate_single_entry_file(&group_dir, &old_rec.file_name, false)
                        {
                            if is_regular_non_symlink_file(&old_p)
                                && fs::remove_file(&old_p).is_ok()
                            {
                                report.removed_files += 1;
                            }
                        }
                    }
                    let old_rig = group_dir.join("rig");
                    if old_group.rig_hash.is_some()
                        && is_regular_non_symlink_file(&old_rig)
                        && fs::remove_file(&old_rig).is_ok()
                    {
                        report.removed_files += 1;
                    }
                    let anim_dir = group_dir.join("animations");
                    for old_anim in &old_group.animations {
                        if let Ok(old_p) =
                            validate_single_entry_file(&anim_dir, &old_anim.file_name, true)
                        {
                            if is_regular_non_symlink_file(&old_p)
                                && fs::remove_file(&old_p).is_ok()
                            {
                                report.removed_files += 1;
                            }
                        }
                    }
                    let _ = fs::remove_dir(&anim_dir);
                    let tf_path = group_dir.join("type_file");
                    if is_regular_non_symlink_file(&tf_path) && fs::remove_file(&tf_path).is_ok() {
                        report.removed_files += 1;
                    }
                    stale_group_paths.push(gp.clone());
                }
            }
        }
        // Remove empty stale directories deepest-first.
        stale_group_paths.sort_by(|a, b| b.depth().cmp(&a.depth()).then_with(|| a.cmp(b)));
        for gp in stale_group_paths {
            let _ = fs::remove_dir(group_dir_path(bundle_dir, &gp));
        }
    }

    Ok(report)
}

/// Saves `scene` into a `.tesselstudio` bundle and clears `RenderRefEntry::dirty = false` on all
/// committed groups so subsequent incremental saves skip clean groups in O(1).
pub fn save_studio_bundle_and_mark_clean(
    bundle_dir: &Path,
    scene: &mut SceneState,
    options: &SaveBundleOptions,
) -> Result<BundleSaveReport, IoError> {
    let report = save_studio_bundle(bundle_dir, scene, options)?;
    for entry in scene.render_refs.values_mut() {
        entry.dirty = false;
    }
    Ok(report)
}

/// Loads a modular `.tesselstudio` directory bundle into a single in-memory `SceneState` using
/// parallel multi-threaded Zstd + MessagePack decoding across all groups and items.
pub fn load_studio_bundle(bundle_dir: &Path) -> Result<LoadedBundle, IoError> {
    load_studio_bundle_inner(bundle_dir, false)
}

/// Streaming loader for large `.tesselstudio` assemblies (`TS6`, Issue #23).
///
/// Groups whose effective [`GroupLoadState`] is `Loaded` decode their full geometry, voxel, pixel,
/// and rig payloads into RAM; groups in `ProxyBbox` or `Unloaded` retain their `RenderRefEntry`
/// (`world_aabb`, `load_state`, `locked`, `member_node_ids`) and lightweight `SceneNode` stubs
/// without reading or allocating heavy geometry buffers in RAM.
pub fn load_studio_bundle_streaming(bundle_dir: &Path) -> Result<LoadedBundle, IoError> {
    load_studio_bundle_inner(bundle_dir, true)
}

fn effective_ref_load_state(ref_file: &StudioRefFile, gp: &GroupPath) -> GroupLoadState {
    let own = ref_file
        .groups
        .get(gp)
        .map(|g| g.render_ref.load_state)
        .unwrap_or_default();
    let parent_state = gp
        .studio_main_group()
        .filter(|main_gp| main_gp != gp)
        .and_then(|main_gp| ref_file.groups.get(&main_gp))
        .map(|g| g.render_ref.load_state)
        .unwrap_or_default();
    GroupLoadState::combine_effective(parent_state, own)
}

fn load_studio_bundle_inner(
    bundle_dir: &Path,
    stream_by_load_state: bool,
) -> Result<LoadedBundle, IoError> {
    let root_meta = fs::symlink_metadata(bundle_dir)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(IoError::InvalidBundleLayout(
            "expected a modular .tesselstudio bundle directory".into(),
        ));
    }

    let studio_dir = bundle_dir.join("studio");
    let studio_meta = fs::symlink_metadata(&studio_dir)?;
    if studio_meta.file_type().is_symlink() || !studio_meta.is_dir() {
        return Err(IoError::InvalidBundleLayout(
            "modular .tesselstudio bundle is missing 'studio/' directory".into(),
        ));
    }

    let config_bytes =
        read_regular_file_bounded(&studio_dir.join("config"), MAX_COMPRESSED_FILE_BYTES)?;
    let config: StudioConfigFile = decode_msgpack_zstd(&config_bytes, MAX_META_BYTES)?;
    if config.format != STUDIO_FORMAT_ID {
        return Err(IoError::InvalidFormat(format!(
            "unexpected studio config format '{}' (expected '{STUDIO_FORMAT_ID}')",
            config.format
        )));
    }
    if config.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(IoError::UnsupportedSchemaVersion(config.schema_version));
    }

    let ref_bytes = read_regular_file_bounded(&studio_dir.join("ref"), MAX_COMPRESSED_FILE_BYTES)?;
    let ref_file: StudioRefFile = decode_msgpack_zstd(&ref_bytes, MAX_META_BYTES)?;
    if ref_file.format != STUDIO_FORMAT_ID {
        return Err(IoError::InvalidFormat(format!(
            "unexpected studio ref format '{}' (expected '{STUDIO_FORMAT_ID}')",
            ref_file.format
        )));
    }
    if ref_file.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(IoError::UnsupportedSchemaVersion(ref_file.schema_version));
    }

    // Validate group paths, `type_file`s on disk, unique NodeIds, and single-group rig invariant.
    struct ItemDecodeTask {
        group_path: GroupPath,
        type_file: GroupTypeFile,
        node_id: NodeId,
        file_path: PathBuf,
        metadata_only: bool,
    }
    struct RigDecodeTask {
        group_path: GroupPath,
        rig_id: Option<String>,
        rig_path: PathBuf,
        anim_paths: Vec<PathBuf>,
    }
    let mut item_tasks: Vec<ItemDecodeTask> = Vec::new();
    let mut stub_nodes_to_insert: Vec<(GroupPath, GroupTypeFile, SceneNode)> = Vec::new();
    let mut seen_node_ids: BTreeSet<NodeId> = BTreeSet::new();
    let mut rig_tasks: Vec<RigDecodeTask> = Vec::new();
    let mut seen_legacy_rig = false;
    let mut seen_rig_ids: BTreeSet<String> = BTreeSet::new();

    for (gp, grecord) in &ref_file.groups {
        if !is_valid_studio_group_path(gp) {
            return Err(IoError::InvalidBundleLayout(format!(
                "studio/ref contains invalid group path '{}'",
                gp.as_str()
            )));
        }
        if &grecord.render_ref.group_path != gp {
            return Err(IoError::InvalidBundleLayout(format!(
                "studio/ref key '{}' does not match render_ref.group_path '{}'",
                gp.as_str(),
                grecord.render_ref.group_path.as_str()
            )));
        }
        grecord.render_ref.validated().map_err(|e| {
            IoError::InvalidFormat(format!("invalid render_ref '{}': {e}", gp.as_str()))
        })?;

        let group_dir = group_dir_path(bundle_dir, gp);
        let gmeta = fs::symlink_metadata(&group_dir)?;
        if gmeta.file_type().is_symlink() || !gmeta.is_dir() {
            return Err(IoError::InvalidBundleLayout(format!(
                "missing group directory '{}'",
                gp.as_str()
            )));
        }

        let tf_bytes =
            read_regular_file_bounded(&group_dir.join("type_file"), MAX_TYPE_FILE_BYTES)?;
        let tf_str = std::str::from_utf8(&tf_bytes).map_err(|_| {
            IoError::InvalidFormat(format!("{}/type_file must be valid UTF-8", gp.as_str()))
        })?;
        let tf_line = tf_str.trim_end_matches('\n').trim_end_matches('\r');
        let on_disk_tf = GroupTypeFile::parse(tf_line).map_err(|e| {
            IoError::InvalidFormat(format!("invalid {}/type_file: {e}", gp.as_str()))
        })?;
        if on_disk_tf != grecord.render_ref.type_file {
            return Err(IoError::InvalidBundleLayout(format!(
                "{}/type_file ('{}') disagrees with studio/ref ('{}')",
                gp.as_str(),
                on_disk_tf.as_str(),
                grecord.render_ref.type_file.as_str()
            )));
        }

        let skip_heavy_payload =
            stream_by_load_state && !effective_ref_load_state(&ref_file, gp).is_loaded();

        for (&nid, rec) in &grecord.items {
            if !seen_node_ids.insert(nid) {
                return Err(IoError::InvalidBundleLayout(format!(
                    "duplicate NodeId {} across multiple groups in studio/ref",
                    nid.0
                )));
            }
            let file_path = validate_single_entry_file(&group_dir, &rec.file_name, false)?;
            if skip_heavy_payload {
                if let Some(stub) = grecord.node_stubs.get(&nid) {
                    if stub.id != nid {
                        return Err(IoError::InvalidBundleLayout(format!(
                            "node_stubs entry {} has mismatched id {} in '{}'",
                            nid.0,
                            stub.id.0,
                            gp.as_str()
                        )));
                    }
                    stub_nodes_to_insert.push((gp.clone(), on_disk_tf, stub.clone()));
                    continue;
                }
            }
            item_tasks.push(ItemDecodeTask {
                group_path: gp.clone(),
                type_file: on_disk_tf,
                node_id: nid,
                file_path,
                metadata_only: skip_heavy_payload,
            });
        }

        if grecord.rig_hash.is_some() {
            if !on_disk_tf.allows_node_kind(NodeKind::RigRoot) {
                return Err(IoError::GroupTypeViolation {
                    group_path: gp.to_string(),
                    type_file: on_disk_tf.to_string(),
                    detail: "rig file is not permitted for this group's type_file".into(),
                });
            }
            if let Some(ref rid) = grecord.rig_id {
                let valid = tessel_core::validate_rig_id(rid)
                    .map_err(|e| IoError::InvalidBundleLayout(e.to_string()))?;
                if !seen_rig_ids.insert(valid) {
                    return Err(IoError::InvalidBundleLayout(format!(
                        "duplicate scoped rig_id '{}' across multiple groups",
                        rid
                    )));
                }
            } else if seen_legacy_rig {
                return Err(IoError::InvalidBundleLayout(
                    "multiple groups declare an un-scoped legacy character rig; assign distinct rig_id per group".into(),
                ));
            } else {
                seen_legacy_rig = true;
            }
            if !skip_heavy_payload {
                let anim_dir = group_dir.join("animations");
                let anim_paths: Vec<PathBuf> = grecord
                    .animations
                    .iter()
                    .map(|a| validate_single_entry_file(&anim_dir, &a.file_name, true))
                    .collect::<Result<Vec<_>, _>>()?;
                rig_tasks.push(RigDecodeTask {
                    group_path: gp.clone(),
                    rig_id: grecord.rig_id.clone(),
                    rig_path: group_dir.join("rig"),
                    anim_paths,
                });
            }
        }
    }

    // Parallel decode all scheduled items across groups.
    let decoded_items: Vec<(GroupPath, GroupTypeFile, NodeId, bool, BundleItemPayload)> =
        item_tasks
            .par_iter()
            .map(|task| -> Result<_, IoError> {
                let compressed =
                    read_regular_file_bounded(&task.file_path, MAX_COMPRESSED_FILE_BYTES)?;
                let mut payload: BundleItemPayload =
                    decode_msgpack_zstd_with_budgets(&compressed, MAX_ITEM_BYTES)?;
                if task.metadata_only {
                    payload.pixel_canvas = None;
                    payload.voxel_volume = None;
                    payload.voxel_flipbook = None;
                    payload.lowpoly_mesh = None;
                }
                Ok((
                    task.group_path.clone(),
                    task.type_file,
                    task.node_id,
                    task.metadata_only,
                    payload,
                ))
            })
            .collect::<Result<Vec<_>, _>>()?;

    // Decode all scheduled rigs (scoped + optional legacy global) & parallel-decode their animation clips.
    let mut decoded_legacy_rig = None;
    let mut decoded_scoped_rigs: BTreeMap<String, tessel_core::ScopedRig> = BTreeMap::new();
    for RigDecodeTask {
        group_path: gp,
        rig_id: rig_id_opt,
        rig_path,
        anim_paths,
    } in rig_tasks
    {
        let rig_bytes = read_regular_file_bounded(&rig_path, MAX_COMPRESSED_FILE_BYTES)?;
        let skel: RigSkeletonPayload = decode_msgpack_zstd(&rig_bytes, MAX_ITEM_BYTES)?;
        let clips: Vec<AnimationClip> = anim_paths
            .par_iter()
            .map(|p| -> Result<AnimationClip, IoError> {
                let bytes = read_regular_file_bounded(p, MAX_COMPRESSED_FILE_BYTES)?;
                decode_msgpack_zstd(&bytes, MAX_ITEM_BYTES)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let rig = skel.into_rig(clips);
        if let Some(rig_id) = rig_id_opt {
            let scoped = tessel_core::ScopedRig::new(rig_id.clone(), gp, rig).map_err(|e| {
                IoError::InvalidFormat(format!("invalid scoped rig '{rig_id}': {e}"))
            })?;
            decoded_scoped_rigs.insert(scoped.rig_id.clone(), scoped);
        } else {
            decoded_legacy_rig = Some(rig);
        }
    }

    // Deterministically assemble the in-memory `SceneState`.
    let mut scene = SceneState::new();
    config.settings.apply_to_scene(&mut scene);
    scene.selected_node = ref_file.selected_node;
    scene.selected_face = ref_file.selected_face;
    scene.selected_bone = ref_file.selected_bone;
    scene.revision = ref_file.revision;
    scene.character_rig = decoded_legacy_rig;
    scene.scoped_rigs = decoded_scoped_rigs;

    for (gp, grecord) in &ref_file.groups {
        let mut clean_entry = grecord.render_ref.clone();
        clean_entry.dirty = false;
        scene.render_refs.insert(gp.clone(), clean_entry);
    }

    for (gp, tf, stub) in stub_nodes_to_insert {
        if !tf.allows_node_kind(stub.kind) {
            return Err(IoError::GroupTypeViolation {
                group_path: gp.to_string(),
                type_file: tf.to_string(),
                detail: format!(
                    "stub node {} ('{}') kind {:?} violates group type_file",
                    stub.id.0, stub.name, stub.kind
                ),
            });
        }
        scene.nodes.insert(stub.id, stub);
    }

    for (gp, tf, expected_id, _metadata_only, payload) in decoded_items {
        if payload.node.id != expected_id {
            return Err(IoError::InvalidBundleLayout(format!(
                "item payload node id {} does not match studio/ref index {} in '{}'",
                payload.node.id.0,
                expected_id.0,
                gp.as_str()
            )));
        }
        if !tf.allows_node_kind(payload.node.kind) {
            return Err(IoError::GroupTypeViolation {
                group_path: gp.to_string(),
                type_file: tf.to_string(),
                detail: format!(
                    "node {} ('{}') kind {:?} violates group type_file",
                    payload.node.id.0, payload.node.name, payload.node.kind
                ),
            });
        }
        payload.insert_into_scene(&mut scene);
    }

    scene.studio_workspace = true;
    scene.sync_next_node_id(ref_file.next_node_id);
    validate_loaded_scene(&mut scene)?;
    tessel_core::validate_studio_hierarchy(&scene).map_err(|e| match e {
        tessel_core::CoreError::GroupTypeMismatch {
            group_path,
            expected,
            kind,
        } => IoError::GroupTypeViolation {
            group_path,
            type_file: expected,
            detail: format!("node kind {kind:?} violates group type_file"),
        },
        other => IoError::InvalidBundleLayout(other.to_string()),
    })?;

    let thumb_path = bundle_dir.join("thumbnail.png");
    let thumbnail_png = if is_regular_non_symlink_file(&thumb_path) {
        Some(read_regular_file_bounded(&thumb_path, MAX_THUMBNAIL_BYTES)?)
    } else {
        None
    };

    Ok(LoadedBundle {
        kind: BundleKind::Studio,
        scene,
        thumbnail_png,
        commit_seq: ref_file.commit_seq,
    })
}

/// Streams full on-disk geometry, voxel, pixel, and rig payloads for `group_path` (and its
/// direct `ChildGroup`s when `group_path` is a `MainGroup`) back into an already-loaded
/// `SceneState` when transitioning back to [`GroupLoadState::Loaded`] (`TS6`).
pub fn stream_reload_studio_group(
    bundle_dir: &Path,
    scene: &mut SceneState,
    group_path: &GroupPath,
) -> Result<usize, IoError> {
    let root_meta = fs::symlink_metadata(bundle_dir)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(IoError::InvalidBundleLayout(
            "expected a modular .tesselstudio bundle directory".into(),
        ));
    }
    let studio_dir = bundle_dir.join("studio");
    let ref_bytes = read_regular_file_bounded(&studio_dir.join("ref"), MAX_COMPRESSED_FILE_BYTES)?;
    let ref_file: StudioRefFile = decode_msgpack_zstd(&ref_bytes, MAX_META_BYTES)?;
    if ref_file.format != STUDIO_FORMAT_ID || ref_file.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(IoError::InvalidFormat(
            "unsupported studio/ref format or schema version".into(),
        ));
    }

    let target_groups: Vec<GroupPath> = ref_file
        .groups
        .keys()
        .filter(|gp| {
            *gp == group_path
                || (group_path.is_studio_main_group()
                    && gp.studio_main_group().as_ref() == Some(group_path))
        })
        .cloned()
        .collect();
    if target_groups.is_empty() {
        return Err(IoError::InvalidBundleLayout(format!(
            "group '{}' not found in studio/ref",
            group_path.as_str()
        )));
    }

    struct StreamTask {
        group_path: GroupPath,
        type_file: GroupTypeFile,
        node_id: NodeId,
        file_path: PathBuf,
    }
    let mut item_tasks: Vec<StreamTask> = Vec::new();
    let mut rig_tasks: Vec<(GroupPath, Option<String>, PathBuf, Vec<PathBuf>)> = Vec::new();

    for gp in &target_groups {
        let Some(grecord) = ref_file.groups.get(gp) else {
            continue;
        };
        let group_dir = group_dir_path(bundle_dir, gp);
        let gmeta = fs::symlink_metadata(&group_dir)?;
        if gmeta.file_type().is_symlink() || !gmeta.is_dir() {
            return Err(IoError::InvalidBundleLayout(format!(
                "missing group directory '{}'",
                gp.as_str()
            )));
        }
        for (&nid, rec) in &grecord.items {
            let file_path = validate_single_entry_file(&group_dir, &rec.file_name, false)?;
            item_tasks.push(StreamTask {
                group_path: gp.clone(),
                type_file: grecord.render_ref.type_file,
                node_id: nid,
                file_path,
            });
        }
        if grecord.rig_hash.is_some() {
            let anim_dir = group_dir.join("animations");
            let anim_paths: Vec<PathBuf> = grecord
                .animations
                .iter()
                .map(|a| validate_single_entry_file(&anim_dir, &a.file_name, true))
                .collect::<Result<Vec<_>, _>>()?;
            rig_tasks.push((
                gp.clone(),
                grecord.rig_id.clone(),
                group_dir.join("rig"),
                anim_paths,
            ));
        }
    }

    let decoded_items: Vec<(GroupPath, GroupTypeFile, NodeId, BundleItemPayload)> = item_tasks
        .par_iter()
        .map(|task| -> Result<_, IoError> {
            let compressed = read_regular_file_bounded(&task.file_path, MAX_COMPRESSED_FILE_BYTES)?;
            let payload: BundleItemPayload =
                decode_msgpack_zstd_with_budgets(&compressed, MAX_ITEM_BYTES)?;
            Ok((
                task.group_path.clone(),
                task.type_file,
                task.node_id,
                payload,
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut restored_count = 0usize;
    for (gp, tf, expected_id, payload) in decoded_items {
        if payload.node.id != expected_id {
            return Err(IoError::InvalidBundleLayout(format!(
                "streamed item node id {} does not match studio/ref index {} in '{}'",
                payload.node.id.0,
                expected_id.0,
                gp.as_str()
            )));
        }
        if !tf.allows_node_kind(payload.node.kind) {
            return Err(IoError::GroupTypeViolation {
                group_path: gp.to_string(),
                type_file: tf.to_string(),
                detail: format!(
                    "streamed node {} ('{}') kind {:?} violates group type_file",
                    payload.node.id.0, payload.node.name, payload.node.kind
                ),
            });
        }
        let has_payload = payload.lowpoly_mesh.is_some()
            || payload.voxel_volume.is_some()
            || payload.pixel_canvas.is_some();
        payload.insert_into_scene(scene);
        if has_payload {
            restored_count += 1;
        }
    }

    for (gp, rig_id_opt, rig_path, anim_paths) in rig_tasks {
        let rig_bytes = read_regular_file_bounded(&rig_path, MAX_COMPRESSED_FILE_BYTES)?;
        let skel: RigSkeletonPayload = decode_msgpack_zstd(&rig_bytes, MAX_ITEM_BYTES)?;
        let clips: Vec<AnimationClip> = anim_paths
            .par_iter()
            .map(|p| -> Result<AnimationClip, IoError> {
                let bytes = read_regular_file_bounded(p, MAX_COMPRESSED_FILE_BYTES)?;
                decode_msgpack_zstd(&bytes, MAX_ITEM_BYTES)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let rig = skel.into_rig(clips);
        if let Some(rig_id) = rig_id_opt {
            let scoped = tessel_core::ScopedRig::new(rig_id.clone(), gp, rig).map_err(|e| {
                IoError::InvalidFormat(format!("invalid streamed scoped rig '{rig_id}': {e}"))
            })?;
            scene.scoped_rigs.insert(scoped.rig_id.clone(), scoped);
        } else if scene.character_rig.is_none() {
            scene.character_rig = Some(rig);
        }
    }

    scene.mark_modified();
    validate_loaded_scene(scene)?;
    tessel_core::validate_studio_hierarchy(scene)
        .map_err(|e| IoError::InvalidBundleLayout(e.to_string()))?;
    Ok(restored_count)
}
