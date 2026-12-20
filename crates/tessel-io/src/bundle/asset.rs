use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use tessel_core::{
    AnimationClip, AppMode, GroupPath, GroupTypeFile, NodeId, NodeKind, RenderRefEntry, SceneState,
    SINGLE_ASSET_GROUP_PATH,
};

use crate::error::IoError;
use crate::project::validate_loaded_scene;
use crate::write_file_bytes_atomic;

use super::codec::{
    allocate_entry_filename, compress_zstd, decode_msgpack_zstd, decode_msgpack_zstd_with_budgets,
    encode_msgpack_named, ensure_real_dir_inside_bundle, fnv1a_64, is_regular_non_symlink_file,
    read_regular_file_bounded, validate_single_entry_file, ASSET_FORMAT_ID, BUNDLE_SCHEMA_VERSION,
    MAX_COMPRESSED_FILE_BYTES, MAX_ITEM_BYTES, MAX_META_BYTES, MAX_THUMBNAIL_BYTES,
    MAX_TYPE_FILE_BYTES,
};
use super::schema::{
    AnimRefRecord, AssetMetaFile, BundleItemPayload, ItemRefRecord, RigSkeletonPayload,
    SceneSettingsSnapshot,
};
use super::{BundleKind, BundleSaveReport, LoadedBundle, SaveBundleOptions};

fn infer_asset_type_file(
    scene: &SceneState,
    override_type: Option<GroupTypeFile>,
) -> Result<GroupTypeFile, IoError> {
    if let Some(tf) = override_type {
        return Ok(tf);
    }
    let root_path = GroupPath::single_asset_root();
    if let Some(entry) = scene.render_refs.get(&root_path) {
        return Ok(entry.type_file);
    }
    if scene.render_refs.len() == 1 {
        if let Some((gp, entry)) = scene.render_refs.iter().next() {
            if gp.is_child_group() {
                return Err(IoError::InvalidBundleLayout(format!(
                    "standalone .tessel asset cannot host child-group '{}'",
                    gp.as_str()
                )));
            }
            return Ok(entry.type_file);
        }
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
    let medium_count = usize::from(has_pixel) + usize::from(has_voxel) + usize::from(has_mesh);
    if medium_count > 1 {
        return Err(IoError::InvalidBundleLayout(
            "standalone .tessel asset cannot mix multiple mediums (pixel/voxel/poly); use .tesselstudio instead".into(),
        ));
    }
    if has_pixel {
        return Ok(GroupTypeFile::Pixel);
    }
    if has_voxel {
        return Ok(GroupTypeFile::Voxel);
    }
    if has_mesh {
        return Ok(GroupTypeFile::LowPoly);
    }
    Ok(match scene.active_mode {
        AppMode::Pixel => GroupTypeFile::Pixel,
        AppMode::Voxel => GroupTypeFile::Voxel,
        AppMode::LowPoly | AppMode::Character => GroupTypeFile::LowPoly,
    })
}

fn validate_asset_scene_constraints(
    scene: &SceneState,
    type_file: GroupTypeFile,
) -> Result<(), IoError> {
    if scene.render_refs.len() > 1 {
        return Err(IoError::InvalidBundleLayout(format!(
            "standalone .tessel bundle allows at most 1 group-scene, found {} groups",
            scene.render_refs.len()
        )));
    }
    for gp in scene.render_refs.keys() {
        if gp.is_child_group() || !gp.is_single_asset_root() {
            return Err(IoError::InvalidBundleLayout(format!(
                "standalone .tessel bundle requires '{}' without child-groups, found '{}'",
                SINGLE_ASSET_GROUP_PATH,
                gp.as_str()
            )));
        }
    }
    for node in scene.nodes.values() {
        if !type_file.allows_node_kind(node.kind) {
            return Err(IoError::GroupTypeViolation {
                group_path: SINGLE_ASSET_GROUP_PATH.to_string(),
                type_file: type_file.to_string(),
                detail: format!(
                    "node {} ('{}') has kind {:?} which is incompatible with '{}'",
                    node.id.0,
                    node.name,
                    node.kind,
                    type_file.as_str()
                ),
            });
        }
    }
    if scene.character_rig.is_some() && !type_file.allows_node_kind(NodeKind::RigRoot) {
        return Err(IoError::GroupTypeViolation {
            group_path: SINGLE_ASSET_GROUP_PATH.to_string(),
            type_file: type_file.to_string(),
            detail: "character rig is not permitted in this type_file".into(),
        });
    }
    Ok(())
}

fn try_read_existing_asset_meta(bundle_dir: &Path) -> Option<AssetMetaFile> {
    let meta_path = bundle_dir.join("meta");
    let compressed = read_regular_file_bounded(&meta_path, MAX_COMPRESSED_FILE_BYTES).ok()?;
    let meta: AssetMetaFile = decode_msgpack_zstd(&compressed, MAX_META_BYTES).ok()?;
    if meta.format == ASSET_FORMAT_ID && meta.schema_version == BUNDLE_SCHEMA_VERSION {
        Some(meta)
    } else {
        None
    }
}

/// Saves `scene` into a standalone `.tessel` directory bundle (`meta` + `group-scene/`).
///
/// Enforces exactly 1 `group-scene` with zero `child-group`s, locks a single `GroupTypeFile`,
/// uses named MessagePack + Zstd with write-only-dirty item diffing, and commits `meta` last via
/// atomic rename.
pub fn save_asset_bundle(
    bundle_dir: &Path,
    scene: &SceneState,
    options: &SaveBundleOptions,
) -> Result<BundleSaveReport, IoError> {
    let type_file = infer_asset_type_file(scene, options.asset_type_file)?;
    validate_asset_scene_constraints(scene, type_file)?;

    let group_dir = bundle_dir.join(SINGLE_ASSET_GROUP_PATH);
    ensure_real_dir_inside_bundle(bundle_dir, &group_dir)?;

    let prev_meta = try_read_existing_asset_meta(bundle_dir);
    let mut report = BundleSaveReport {
        kind: BundleKind::Asset,
        ..Default::default()
    };

    // 1. Write `group-scene/type_file` only if missing or changed.
    let type_file_path = group_dir.join("type_file");
    let type_file_bytes = format!("{}\n", type_file.as_str()).into_bytes();
    let type_file_unchanged = prev_meta.as_ref().is_some_and(|m| m.type_file == type_file)
        && read_regular_file_bounded(&type_file_path, MAX_TYPE_FILE_BYTES)
            .ok()
            .as_deref()
            == Some(type_file_bytes.as_slice());
    if !type_file_unchanged {
        write_file_bytes_atomic(&type_file_path, &type_file_bytes)?;
        report.total_bytes_written = report
            .total_bytes_written
            .saturating_add(type_file_bytes.len());
    }

    // 2. Assign deterministic item filenames (reusing prior filenames for existing NodeIds).
    let mut used_names = BTreeSet::new();
    let mut node_filenames: Vec<(NodeId, String)> = Vec::with_capacity(scene.nodes.len());
    if let Some(prev) = &prev_meta {
        for (&nid, rec) in &prev.items {
            if scene.nodes.contains_key(&nid)
                && validate_single_entry_file(&group_dir, &rec.file_name, false).is_ok()
                && used_names.insert(rec.file_name.clone())
            {
                node_filenames.push((nid, rec.file_name.clone()));
            }
        }
    }
    let assigned_ids: BTreeSet<NodeId> = node_filenames.iter().map(|(id, _)| *id).collect();
    for (&nid, node) in &scene.nodes {
        if !assigned_ids.contains(&nid) {
            let fname = allocate_entry_filename(&node.name, "item", nid.0, &mut used_names);
            node_filenames.push((nid, fname));
        }
    }
    node_filenames.sort_by_key(|(id, _)| *id);

    // 3. Serialize & hash items in parallel; skip Zstd compression & disk write for unchanged items.
    let zstd_level = options.zstd_level;
    struct PreparedItemWrite {
        node_id: NodeId,
        file_name: String,
        content_hash: u64,
        compressed: Option<Vec<u8>>,
    }

    let prepared_items: Vec<PreparedItemWrite> = node_filenames
        .par_iter()
        .map(|(nid, fname)| -> Result<PreparedItemWrite, IoError> {
            let payload = BundleItemPayload::extract_from_scene(scene, *nid).ok_or_else(|| {
                IoError::InvalidBundleLayout(format!("missing scene node {}", nid.0))
            })?;
            let raw = encode_msgpack_named(&payload)?;
            let content_hash = fnv1a_64(&raw);
            let target_path = validate_single_entry_file(&group_dir, fname, false)?;
            let unchanged = prev_meta.as_ref().is_some_and(|m| {
                m.items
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
    let mut group_had_writes = !type_file_unchanged;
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

    // 4. Write optional `rig` and `animations/<clip>` co-located in `group-scene/`.
    let mut new_rig_hash = None;
    let mut new_animations = Vec::new();
    if let Some(rig) = &scene.character_rig {
        let rig_payload = RigSkeletonPayload::from_rig(rig);
        let raw_rig = encode_msgpack_named(&rig_payload)?;
        let rig_hash = fnv1a_64(&raw_rig);
        let rig_path = group_dir.join("rig");
        let rig_unchanged = prev_meta
            .as_ref()
            .and_then(|m| m.rig_hash)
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
                    let clip = &rig.animations[*idx];
                    let raw = encode_msgpack_named(clip)?;
                    let content_hash = fnv1a_64(&raw);
                    let target_path = validate_single_entry_file(&anim_dir, fname, true)?;
                    let unchanged = prev_meta.as_ref().is_some_and(|m| {
                        m.animations
                            .iter()
                            .any(|a| a.file_name == *fname && a.content_hash == content_hash)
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
                    let target_path = validate_single_entry_file(&anim_dir, &anim.file_name, true)?;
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

    if group_had_writes {
        report.written_groups = 1;
    } else {
        report.skipped_groups = 1;
    }

    // 5. Write optional `thumbnail.png`.
    if let Some(png) = options.thumbnail_png.as_deref() {
        let thumb_path = bundle_dir.join("thumbnail.png");
        write_file_bytes_atomic(&thumb_path, png)?;
        report.total_bytes_written = report.total_bytes_written.saturating_add(png.len());
    }

    // 6. ATOMIC COMMIT POINT: write `meta` last.
    let commit_seq = prev_meta
        .as_ref()
        .map_or(1, |m| m.commit_seq.saturating_add(1));
    let single_root = GroupPath::single_asset_root();
    let render_ref = scene.render_refs.get(&single_root).cloned().map(|mut r| {
        r.type_file = type_file;
        r.dirty = false;
        r
    });
    let new_meta = AssetMetaFile {
        format: ASSET_FORMAT_ID.to_string(),
        schema_version: BUNDLE_SCHEMA_VERSION,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        commit_seq,
        type_file,
        settings: SceneSettingsSnapshot::from_scene(scene),
        selected_node: scene.selected_node,
        selected_face: scene.selected_face,
        selected_bone: scene.selected_bone,
        next_node_id: scene.next_node_id(),
        revision: scene.revision,
        items: new_items.clone(),
        rig_hash: new_rig_hash,
        animations: new_animations.clone(),
        render_ref,
    };
    let meta_bytes = compress_zstd(&encode_msgpack_named(&new_meta)?, zstd_level)?;
    write_file_bytes_atomic(&bundle_dir.join("meta"), &meta_bytes)?;
    report.total_bytes_written = report.total_bytes_written.saturating_add(meta_bytes.len());
    report.commit_seq = commit_seq;

    // 7. Post-commit cleanup of stale tracked files from previous commit.
    if let Some(prev) = prev_meta {
        let live_item_files: BTreeSet<&str> =
            new_items.values().map(|r| r.file_name.as_str()).collect();
        for old_rec in prev.items.values() {
            if !live_item_files.contains(old_rec.file_name.as_str()) {
                if let Ok(old_path) =
                    validate_single_entry_file(&group_dir, &old_rec.file_name, false)
                {
                    if is_regular_non_symlink_file(&old_path) && fs::remove_file(&old_path).is_ok()
                    {
                        report.removed_files += 1;
                    }
                }
            }
        }
        if prev.rig_hash.is_some() && new_rig_hash.is_none() {
            let old_rig = group_dir.join("rig");
            if is_regular_non_symlink_file(&old_rig) && fs::remove_file(&old_rig).is_ok() {
                report.removed_files += 1;
            }
        }
        let anim_dir = group_dir.join("animations");
        let live_anim_files: BTreeSet<&str> = new_animations
            .iter()
            .map(|a| a.file_name.as_str())
            .collect();
        for old_anim in &prev.animations {
            if !live_anim_files.contains(old_anim.file_name.as_str()) {
                if let Ok(old_path) =
                    validate_single_entry_file(&anim_dir, &old_anim.file_name, true)
                {
                    if is_regular_non_symlink_file(&old_path) && fs::remove_file(&old_path).is_ok()
                    {
                        report.removed_files += 1;
                    }
                }
            }
        }
        if new_animations.is_empty() && anim_dir.is_dir() {
            let _ = fs::remove_dir(&anim_dir);
        }
    }

    Ok(report)
}

/// Loads a standalone `.tessel` directory bundle into memory using parallel item/animation decode.
pub fn load_asset_bundle(bundle_dir: &Path) -> Result<LoadedBundle, IoError> {
    let root_meta = fs::symlink_metadata(bundle_dir)?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(IoError::InvalidBundleLayout(
            "expected a standalone .tessel bundle directory".into(),
        ));
    }

    let meta_path = bundle_dir.join("meta");
    let meta_compressed = read_regular_file_bounded(&meta_path, MAX_COMPRESSED_FILE_BYTES)?;
    let meta: AssetMetaFile = decode_msgpack_zstd(&meta_compressed, MAX_META_BYTES)?;
    if meta.format != ASSET_FORMAT_ID {
        return Err(IoError::InvalidFormat(format!(
            "unexpected asset bundle format '{}' (expected '{ASSET_FORMAT_ID}')",
            meta.format
        )));
    }
    if meta.schema_version != BUNDLE_SCHEMA_VERSION {
        return Err(IoError::UnsupportedSchemaVersion(meta.schema_version));
    }

    let group_dir = bundle_dir.join(SINGLE_ASSET_GROUP_PATH);
    let group_meta = fs::symlink_metadata(&group_dir)?;
    if group_meta.file_type().is_symlink() || !group_meta.is_dir() {
        return Err(IoError::InvalidBundleLayout(
            "standalone .tessel bundle is missing 'group-scene/' directory".into(),
        ));
    }

    // Reject ANY child-group subdirectory or symlink inside `group-scene/`.
    for entry_res in fs::read_dir(&group_dir)? {
        let entry = entry_res?;
        let entry_path = entry.path();
        let emeta = fs::symlink_metadata(&entry_path)?;
        if emeta.file_type().is_symlink() {
            return Err(IoError::InvalidBundleLayout(format!(
                "symlinks are forbidden inside group-scene: '{}'",
                entry.file_name().to_string_lossy()
            )));
        }
        if emeta.is_dir() && entry.file_name() != "animations" {
            return Err(IoError::InvalidBundleLayout(format!(
                "standalone .tessel bundle cannot contain child-group directory '{}'",
                entry.file_name().to_string_lossy()
            )));
        }
    }

    // Read & cross-check `group-scene/type_file`.
    let tf_bytes = read_regular_file_bounded(&group_dir.join("type_file"), MAX_TYPE_FILE_BYTES)?;
    let tf_str = std::str::from_utf8(&tf_bytes)
        .map_err(|_| IoError::InvalidFormat("group-scene/type_file must be valid UTF-8".into()))?;
    let tf_line = tf_str.trim_end_matches('\n').trim_end_matches('\r');
    let on_disk_tf = GroupTypeFile::parse(tf_line)
        .map_err(|e| IoError::InvalidFormat(format!("invalid group-scene/type_file: {e}")))?;
    if on_disk_tf != meta.type_file {
        return Err(IoError::InvalidBundleLayout(format!(
            "group-scene/type_file ('{}') disagrees with meta.type_file ('{}')",
            on_disk_tf.as_str(),
            meta.type_file.as_str()
        )));
    }

    // Parallel decode all scene items.
    let item_tasks: Vec<(NodeId, PathBuf)> = meta
        .items
        .iter()
        .map(|(&nid, rec)| -> Result<(NodeId, PathBuf), IoError> {
            let p = validate_single_entry_file(&group_dir, &rec.file_name, false)?;
            Ok((nid, p))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let decoded_items: Vec<(NodeId, BundleItemPayload)> = item_tasks
        .par_iter()
        .map(
            |(nid, path)| -> Result<(NodeId, BundleItemPayload), IoError> {
                let compressed = read_regular_file_bounded(path, MAX_COMPRESSED_FILE_BYTES)?;
                let payload: BundleItemPayload =
                    decode_msgpack_zstd_with_budgets(&compressed, MAX_ITEM_BYTES)?;
                Ok((*nid, payload))
            },
        )
        .collect::<Result<Vec<_>, _>>()?;

    // Decode optional `rig` and parallel-decode `animations/*`.
    let decoded_rig = if meta.rig_hash.is_some() {
        if !on_disk_tf.allows_node_kind(NodeKind::RigRoot) {
            return Err(IoError::GroupTypeViolation {
                group_path: SINGLE_ASSET_GROUP_PATH.to_string(),
                type_file: on_disk_tf.to_string(),
                detail: "rig file is not permitted for this type_file".into(),
            });
        }
        let rig_bytes =
            read_regular_file_bounded(&group_dir.join("rig"), MAX_COMPRESSED_FILE_BYTES)?;
        let skel: RigSkeletonPayload = decode_msgpack_zstd(&rig_bytes, MAX_ITEM_BYTES)?;
        let anim_dir = group_dir.join("animations");
        let anim_paths: Vec<PathBuf> = meta
            .animations
            .iter()
            .map(|a| validate_single_entry_file(&anim_dir, &a.file_name, true))
            .collect::<Result<Vec<_>, _>>()?;
        let clips: Vec<AnimationClip> = anim_paths
            .par_iter()
            .map(|p| -> Result<AnimationClip, IoError> {
                let bytes = read_regular_file_bounded(p, MAX_COMPRESSED_FILE_BYTES)?;
                decode_msgpack_zstd(&bytes, MAX_ITEM_BYTES)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Some(skel.into_rig(clips))
    } else {
        None
    };

    // Assemble SceneState deterministically.
    let mut scene = SceneState::new();
    meta.settings.apply_to_scene(&mut scene);
    scene.selected_node = meta.selected_node;
    scene.selected_face = meta.selected_face;
    scene.selected_bone = meta.selected_bone;
    scene.revision = meta.revision;
    scene.character_rig = decoded_rig;

    for (expected_id, payload) in decoded_items {
        if payload.node.id != expected_id {
            return Err(IoError::InvalidBundleLayout(format!(
                "item payload node id {} does not match meta index {}",
                payload.node.id.0, expected_id.0
            )));
        }
        if !on_disk_tf.allows_node_kind(payload.node.kind) {
            return Err(IoError::GroupTypeViolation {
                group_path: SINGLE_ASSET_GROUP_PATH.to_string(),
                type_file: on_disk_tf.to_string(),
                detail: format!(
                    "node {} ('{}') kind {:?} violates type_file",
                    payload.node.id.0, payload.node.name, payload.node.kind
                ),
            });
        }
        payload.insert_into_scene(&mut scene);
    }

    let single_root = GroupPath::single_asset_root();
    let mut ref_entry = meta
        .render_ref
        .unwrap_or_else(|| RenderRefEntry::new(single_root.clone(), on_disk_tf));
    ref_entry.group_path = single_root.clone();
    ref_entry.type_file = on_disk_tf;
    if ref_entry.member_node_ids.is_empty() && !scene.nodes.is_empty() {
        ref_entry.member_node_ids = scene.nodes.keys().copied().collect();
    }
    ref_entry.dirty = false;
    scene.render_refs.insert(single_root, ref_entry);
    scene.sync_next_node_id(meta.next_node_id);

    validate_loaded_scene(&mut scene)?;

    let thumb_path = bundle_dir.join("thumbnail.png");
    let thumbnail_png = if is_regular_non_symlink_file(&thumb_path) {
        Some(read_regular_file_bounded(&thumb_path, MAX_THUMBNAIL_BYTES)?)
    } else {
        None
    };

    Ok(LoadedBundle {
        kind: BundleKind::Asset,
        scene,
        thumbnail_png,
        commit_seq: meta.commit_seq,
    })
}
