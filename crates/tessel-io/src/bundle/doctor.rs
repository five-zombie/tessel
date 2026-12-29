//! On-disk `.tesselstudio` bundle diagnostics and atomic auto-repair (`TS2`, Issue #23).
//!
//! Single Responsibility:
//! - Inspect `studio/config`, `studio/ref`, `studio/manifest.json`, per-group `type_file`s,
//!   item file presence & content hashes, rig/animation files, and external reference links.
//! - Tolerantly salvage surviving scene items, run `diagnose_studio_scene` / `repair_studio_scene`,
//!   and commit repaired bundles atomically via `save_studio_bundle_and_mark_clean`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use tessel_core::{
    diagnose_studio_scene, repair_studio_scene, AnimationClip, GroupPath, GroupTypeFile, NodeId,
    SceneState, StudioDoctorIssue, StudioDoctorIssueKind, StudioDoctorRepair, StudioDoctorReport,
    StudioDoctorSeverity,
};

use crate::error::IoError;

use super::codec::{
    decode_msgpack_zstd, decode_msgpack_zstd_with_budgets, encode_msgpack_named, fnv1a_64,
    is_regular_non_symlink_file, read_regular_file_bounded, validate_single_entry_file,
    BUNDLE_SCHEMA_VERSION, MAX_COMPRESSED_FILE_BYTES, MAX_ITEM_BYTES, MAX_META_BYTES,
    MAX_TYPE_FILE_BYTES, STUDIO_FORMAT_ID,
};
use super::manifest::{
    build_studio_canonical_manifest, decode_studio_manifest_json, STUDIO_MANIFEST_FILENAME,
};
use super::schema::{
    is_safe_reference_plane_path, BundleItemPayload, RigSkeletonPayload, StudioConfigFile,
    StudioRefFile,
};
use super::studio::save_studio_bundle_and_mark_clean;
use super::{BundleSaveReport, SaveBundleOptions};

fn group_dir_path(bundle_dir: &Path, gp: &GroupPath) -> PathBuf {
    let mut path = bundle_dir.to_path_buf();
    for seg in gp.segments() {
        path.push(seg);
    }
    path
}

/// Checks external `reference_planes` file paths in `scene` against `search_roots`, appending
/// `MissingExternalLink` warnings for any path not found on disk.
pub fn check_external_links_in_scene(
    scene: &SceneState,
    search_roots: &[&Path],
    report: &mut StudioDoctorReport,
) {
    for plane in &scene.reference_planes {
        if !is_safe_reference_plane_path(&plane.path) {
            continue; // Already reported by `diagnose_studio_scene`.
        }
        let exists = search_roots.iter().any(|root| {
            let candidate = root.join(plane.path.trim());
            is_regular_non_symlink_file(&candidate)
        });
        if !exists {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Warning,
                kind: StudioDoctorIssueKind::MissingExternalLink,
                group_path: None,
                node_id: None,
                path: Some(plane.path.clone()),
                message: format!(
                    "reference plane '{}' points to missing external file '{}'",
                    plane.name, plane.path
                ),
                repairable: false,
            });
        }
    }

    // Check external `.tessel` linked modules (`TS3`).
    for (gp, entry) in &scene.render_refs {
        let Some(lm) = &entry.linked_module else {
            continue;
        };
        let exists = search_roots.iter().any(|root| {
            let cand = root.join(lm.source_path.trim());
            fs::symlink_metadata(&cand).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
                && is_regular_non_symlink_file(&cand.join("meta"))
        });
        if !exists {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Warning,
                kind: StudioDoctorIssueKind::MissingExternalLink,
                group_path: Some(gp.to_string()),
                node_id: entry.root_node_id.map(|id| id.0),
                path: Some(lm.source_path.clone()),
                message: format!(
                    "linked module group '{}' points to missing external .tessel bundle '{}'",
                    gp.as_str(),
                    lm.source_path
                ),
                repairable: false,
            });
        }
    }
}

struct TolerantBundleLoad {
    scene: SceneState,
    disk_issues: Vec<StudioDoctorIssue>,
    needs_resave: bool,
}

fn load_studio_bundle_tolerant(
    bundle_dir: &Path,
    sandbox_root: Option<&Path>,
) -> Result<TolerantBundleLoad, IoError> {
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

    let mut disk_issues: Vec<StudioDoctorIssue> = Vec::new();
    let mut needs_resave = false;

    let mut scene = SceneState::new();
    config.settings.apply_to_scene(&mut scene);
    scene.selected_node = ref_file.selected_node;
    scene.selected_face = ref_file.selected_face;
    scene.selected_bone = ref_file.selected_bone;
    scene.revision = ref_file.revision;
    scene.studio_workspace = true;

    let mut seen_node_ids: BTreeSet<NodeId> = BTreeSet::new();
    let mut decoded_rigs: Vec<(GroupPath, tessel_core::CharacterRig)> = Vec::new();

    for (gp, grecord) in &ref_file.groups {
        let mut entry = grecord.render_ref.clone();
        entry.dirty = false;
        scene.render_refs.insert(gp.clone(), entry);

        let group_dir = group_dir_path(bundle_dir, gp);
        let dir_ok = fs::symlink_metadata(&group_dir)
            .is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir());
        if !dir_ok {
            needs_resave = true;
            disk_issues.push(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::CorruptBundleFile,
                group_path: Some(gp.to_string()),
                node_id: None,
                path: Some(gp.to_string()),
                message: format!("missing group directory '{}' on disk", gp.as_str()),
                repairable: true,
            });
            continue;
        }

        // Check `type_file` presence & agreement with `studio/ref`.
        let tf_path = group_dir.join("type_file");
        match read_regular_file_bounded(&tf_path, MAX_TYPE_FILE_BYTES) {
            Ok(tf_bytes) => {
                let parsed = std::str::from_utf8(&tf_bytes)
                    .ok()
                    .and_then(|s| GroupTypeFile::parse(s.trim_end_matches(['\n', '\r'])).ok());
                match parsed {
                    Some(on_disk_tf) if on_disk_tf == grecord.render_ref.type_file => {}
                    Some(on_disk_tf) => {
                        needs_resave = true;
                        disk_issues.push(StudioDoctorIssue {
                            severity: StudioDoctorSeverity::Error,
                            kind: StudioDoctorIssueKind::GroupTypeMismatch,
                            group_path: Some(gp.to_string()),
                            node_id: None,
                            path: Some(format!("{}/type_file", gp.as_str())),
                            message: format!(
                                "{}/type_file ('{}') disagrees with studio/ref ('{}')",
                                gp.as_str(),
                                on_disk_tf.as_str(),
                                grecord.render_ref.type_file.as_str()
                            ),
                            repairable: true,
                        });
                    }
                    None => {
                        needs_resave = true;
                        disk_issues.push(StudioDoctorIssue {
                            severity: StudioDoctorSeverity::Error,
                            kind: StudioDoctorIssueKind::CorruptBundleFile,
                            group_path: Some(gp.to_string()),
                            node_id: None,
                            path: Some(format!("{}/type_file", gp.as_str())),
                            message: format!("{}/type_file is unreadable or invalid", gp.as_str()),
                            repairable: true,
                        });
                    }
                }
            }
            Err(_) => {
                needs_resave = true;
                disk_issues.push(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::CorruptBundleFile,
                    group_path: Some(gp.to_string()),
                    node_id: None,
                    path: Some(format!("{}/type_file", gp.as_str())),
                    message: format!("missing {}/type_file", gp.as_str()),
                    repairable: true,
                });
            }
        }

        // Check & decode items.
        for (&nid, rec) in &grecord.items {
            if !seen_node_ids.insert(nid) {
                needs_resave = true;
                disk_issues.push(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                    group_path: Some(gp.to_string()),
                    node_id: Some(nid.0),
                    path: Some(format!("{}/{}", gp.as_str(), rec.file_name)),
                    message: format!("duplicate NodeId {} across studio/ref groups", nid.0),
                    repairable: true,
                });
                continue;
            }
            let item_path = match validate_single_entry_file(&group_dir, &rec.file_name, false) {
                Ok(p) => p,
                Err(_) => {
                    needs_resave = true;
                    disk_issues.push(StudioDoctorIssue {
                        severity: StudioDoctorSeverity::Error,
                        kind: StudioDoctorIssueKind::CorruptBundleFile,
                        group_path: Some(gp.to_string()),
                        node_id: Some(nid.0),
                        path: Some(format!("{}/{}", gp.as_str(), rec.file_name)),
                        message: format!(
                            "invalid item filename '{}' in group '{}'",
                            rec.file_name,
                            gp.as_str()
                        ),
                        repairable: true,
                    });
                    continue;
                }
            };
            let Ok(compressed) = read_regular_file_bounded(&item_path, MAX_COMPRESSED_FILE_BYTES)
            else {
                needs_resave = true;
                disk_issues.push(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::CorruptBundleFile,
                    group_path: Some(gp.to_string()),
                    node_id: Some(nid.0),
                    path: Some(format!("{}/{}", gp.as_str(), rec.file_name)),
                    message: format!(
                        "missing or unreadable item file '{}/{}' for node {}",
                        gp.as_str(),
                        rec.file_name,
                        nid.0
                    ),
                    repairable: true,
                });
                continue;
            };
            let Ok(payload) =
                decode_msgpack_zstd_with_budgets::<BundleItemPayload>(&compressed, MAX_ITEM_BYTES)
            else {
                needs_resave = true;
                disk_issues.push(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::CorruptBundleFile,
                    group_path: Some(gp.to_string()),
                    node_id: Some(nid.0),
                    path: Some(format!("{}/{}", gp.as_str(), rec.file_name)),
                    message: format!(
                        "corrupt MsgPack/Zstd item file '{}/{}' for node {}",
                        gp.as_str(),
                        rec.file_name,
                        nid.0
                    ),
                    repairable: true,
                });
                continue;
            };
            if let Ok(raw_reencoded) = encode_msgpack_named(&payload) {
                let actual_hash = fnv1a_64(&raw_reencoded);
                if actual_hash != rec.content_hash {
                    needs_resave = true;
                    disk_issues.push(StudioDoctorIssue {
                        severity: StudioDoctorSeverity::Warning,
                        kind: StudioDoctorIssueKind::CorruptBundleFile,
                        group_path: Some(gp.to_string()),
                        node_id: Some(nid.0),
                        path: Some(format!("{}/{}", gp.as_str(), rec.file_name)),
                        message: format!(
                            "item '{}/{}' hash mismatch (expected {:016x}, got {:016x})",
                            gp.as_str(),
                            rec.file_name,
                            rec.content_hash,
                            actual_hash
                        ),
                        repairable: true,
                    });
                }
            }
            payload.insert_into_scene(&mut scene);
        }

        // Check & decode optional rig + animation clips.
        if grecord.rig_hash.is_some() {
            let rig_path = group_dir.join("rig");
            match read_regular_file_bounded(&rig_path, MAX_COMPRESSED_FILE_BYTES)
                .and_then(|b| decode_msgpack_zstd::<RigSkeletonPayload>(&b, MAX_ITEM_BYTES))
            {
                Ok(skel) => {
                    let anim_dir = group_dir.join("animations");
                    let mut clips = Vec::new();
                    for anim in &grecord.animations {
                        match validate_single_entry_file(&anim_dir, &anim.file_name, true)
                            .and_then(|p| read_regular_file_bounded(&p, MAX_COMPRESSED_FILE_BYTES))
                            .and_then(|b| decode_msgpack_zstd::<AnimationClip>(&b, MAX_ITEM_BYTES))
                        {
                            Ok(clip) => clips.push(clip),
                            Err(_) => {
                                needs_resave = true;
                                disk_issues.push(StudioDoctorIssue {
                                    severity: StudioDoctorSeverity::Error,
                                    kind: StudioDoctorIssueKind::CorruptBundleFile,
                                    group_path: Some(gp.to_string()),
                                    node_id: None,
                                    path: Some(format!(
                                        "{}/animations/{}",
                                        gp.as_str(),
                                        anim.file_name
                                    )),
                                    message: format!(
                                        "missing or corrupt animation clip '{}/animations/{}'",
                                        gp.as_str(),
                                        anim.file_name
                                    ),
                                    repairable: true,
                                });
                            }
                        }
                    }
                    decoded_rigs.push((gp.clone(), skel.into_rig(clips)));
                }
                Err(_) => {
                    needs_resave = true;
                    disk_issues.push(StudioDoctorIssue {
                        severity: StudioDoctorSeverity::Error,
                        kind: StudioDoctorIssueKind::CorruptBundleFile,
                        group_path: Some(gp.to_string()),
                        node_id: None,
                        path: Some(format!("{}/rig", gp.as_str())),
                        message: format!("missing or corrupt rig file '{}/rig'", gp.as_str()),
                        repairable: true,
                    });
                }
            }
        }
    }

    if let Some((_, rig)) = decoded_rigs.into_iter().next() {
        scene.character_rig = Some(rig);
    }
    scene.sync_next_node_id(ref_file.next_node_id);

    // Verify canonical Git-friendly manifest (`studio/manifest.json`) parity against `studio/ref`.
    let manifest_path = studio_dir.join(STUDIO_MANIFEST_FILENAME);
    let expected_manifest = build_studio_canonical_manifest(&scene, &ref_file);
    match read_regular_file_bounded(&manifest_path, MAX_META_BYTES) {
        Ok(bytes) => match decode_studio_manifest_json(&bytes) {
            Ok(on_disk_manifest) => {
                if on_disk_manifest != expected_manifest {
                    needs_resave = true;
                    disk_issues.push(StudioDoctorIssue {
                        severity: StudioDoctorSeverity::Warning,
                        kind: StudioDoctorIssueKind::ManifestDrift,
                        group_path: None,
                        node_id: None,
                        path: Some(format!("studio/{STUDIO_MANIFEST_FILENAME}")),
                        message: "studio/manifest.json is out of sync with studio/ref".into(),
                        repairable: true,
                    });
                }
            }
            Err(err) => {
                needs_resave = true;
                disk_issues.push(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Warning,
                    kind: StudioDoctorIssueKind::ManifestDrift,
                    group_path: None,
                    node_id: None,
                    path: Some(format!("studio/{STUDIO_MANIFEST_FILENAME}")),
                    message: format!("studio/manifest.json failed to parse: {err}"),
                    repairable: true,
                });
            }
        },
        Err(_) => {
            needs_resave = true;
            disk_issues.push(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Warning,
                kind: StudioDoctorIssueKind::ManifestDrift,
                group_path: None,
                node_id: None,
                path: Some(format!("studio/{STUDIO_MANIFEST_FILENAME}")),
                message: "studio/manifest.json is missing; run studio_doctor(repair=true) or save to regenerate".into(),
                repairable: true,
            });
        }
    }

    // Check external links relative to bundle_dir and optional sandbox_root.
    let mut temp_report = StudioDoctorReport::new(true);
    let mut roots: Vec<&Path> = vec![bundle_dir];
    if let Some(sb) = sandbox_root {
        roots.push(sb);
    }
    check_external_links_in_scene(&scene, &roots, &mut temp_report);
    disk_issues.extend(temp_report.issues);

    Ok(TolerantBundleLoad {
        scene,
        disk_issues,
        needs_resave,
    })
}

/// Diagnoses an on-disk `.tesselstudio` directory bundle without mutating any files (`TS2`).
pub fn diagnose_studio_bundle_on_disk(
    bundle_dir: &Path,
    sandbox_root: Option<&Path>,
) -> Result<StudioDoctorReport, IoError> {
    let loaded = load_studio_bundle_tolerant(bundle_dir, sandbox_root)?;
    let mut report = diagnose_studio_scene(&loaded.scene);
    for issue in loaded.disk_issues {
        report.push_issue(issue);
    }
    report.recompute_counts();
    Ok(report)
}

/// Diagnoses and deterministically auto-repairs an on-disk `.tesselstudio` bundle, rewriting
/// damaged groups and regenerating `studio/manifest.json` + `studio/ref` atomically (`TS2`).
pub fn repair_studio_bundle_on_disk(
    bundle_dir: &Path,
    sandbox_root: Option<&Path>,
) -> Result<(StudioDoctorReport, Option<BundleSaveReport>), IoError> {
    let mut loaded = load_studio_bundle_tolerant(bundle_dir, sandbox_root)?;
    let pre_disk_issues = loaded.disk_issues;
    let mut report = repair_studio_scene(&mut loaded.scene)
        .map_err(|e| IoError::InvalidBundleLayout(e.to_string()))?;

    let mut save_report = None;
    let should_resave = loaded.needs_resave || report.repaired_count > 0;
    if should_resave {
        // Mark groups with on-disk file/type_file damage dirty so atomic save rewrites them.
        let damaged_groups: BTreeMap<String, StudioDoctorIssueKind> = pre_disk_issues
            .iter()
            .filter_map(|i| {
                i.group_path
                    .as_ref()
                    .filter(|_| {
                        matches!(
                            i.kind,
                            StudioDoctorIssueKind::CorruptBundleFile
                                | StudioDoctorIssueKind::GroupTypeMismatch
                        )
                    })
                    .map(|gp| (gp.clone(), i.kind))
            })
            .collect();
        for (gp, entry) in &mut loaded.scene.render_refs {
            if damaged_groups.contains_key(gp.as_str()) {
                entry.dirty = true;
            }
        }
        let saved = save_studio_bundle_and_mark_clean(
            bundle_dir,
            &mut loaded.scene,
            &SaveBundleOptions::incremental_dirty_only(),
        )?;
        for issue in pre_disk_issues {
            if issue.repairable {
                report.push_repair(StudioDoctorRepair {
                    kind: issue.kind,
                    target: issue
                        .path
                        .or(issue.group_path)
                        .unwrap_or_else(|| "studio".into()),
                    detail: format!("repaired on-disk issue: {}", issue.message),
                });
            } else {
                report.push_issue(issue);
            }
        }
        save_report = Some(saved);
    } else {
        for issue in pre_disk_issues {
            report.push_issue(issue);
        }
    }

    report.recompute_counts();
    Ok((report, save_report))
}
