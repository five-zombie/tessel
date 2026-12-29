use std::path::Path;
use std::sync::mpsc;

use serde_json::{json, Value};
use tessel_core::{AppMode, Command, GroupPath, GroupTypeFile, HistoryStack, SceneState};
use tessel_io::{
    check_external_links_in_scene, convert_legacy_tessel, diagnose_studio_bundle_on_disk,
    export_scene_to_dir_in_sandbox_with_glb_options, import_module_into_scene,
    link_module_into_scene, load_modular_bundle, load_tessel_project,
    localize_linked_module_in_scene, reload_linked_modules_in_scene, repair_studio_bundle_on_disk,
    resolve_sandbox_file_path, resolve_workspace_path, save_modular_bundle,
    save_studio_bundle_and_mark_clean, write_sandbox_bytes_atomic, BundleKind,
    ContextualGroupPlacement, ExportFormat, ExportPreset, GlbExportOptions,
    LegacyConversionOptions, LinkModuleOptions, ModuleImportOptions, ModuleImportTarget,
    SaveBundleOptions, WorkspaceEntry, STUDIO_MANIFEST_FILENAME,
};

use super::helpers::{
    parse_opt_bool_default, parse_opt_bool_opt, parse_opt_str, parse_opt_vec3,
    resolve_single_node_id,
};
use crate::error::AiError;
use crate::mcp::workspace::rel_display;
use crate::mcp::McpProgressUpdate;

fn emit_progress(
    progress_tx: Option<&mpsc::SyncSender<McpProgressUpdate>>,
    progress: usize,
    total: usize,
    message: impl Into<String>,
) {
    if let Some(tx) = progress_tx {
        let _ = tx.try_send(McpProgressUpdate {
            progress: progress as f64,
            total: Some(total as f64),
            message: Some(message.into()),
        });
    }
}

fn parse_required_filename(args: &Value) -> Result<&str, AiError> {
    match args.get("filename") {
        None | Some(Value::Null) => Err(AiError::InvalidArguments("missing 'filename'".into())),
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(_) => Err(AiError::InvalidArguments(
            "'filename' must be a string".into(),
        )),
    }
}

fn display_sandbox_path(target: &Path, active_workspace: Option<&WorkspaceEntry>) -> String {
    match active_workspace {
        Some(ws) => rel_display(&ws.root_dir, target),
        None => target.display().to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    active_workspace: Option<&WorkspaceEntry>,
    progress_tx: Option<&mpsc::SyncSender<McpProgressUpdate>>,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let is_ws = active_workspace.is_some();
    match name {
        "project_describe_tiers" => {
            let filter_tier = match parse_opt_str(args, "type_file")? {
                None => None,
                Some(raw) => Some(GroupTypeFile::parse(raw)?),
            };
            let wk = if scene.is_studio_workspace() {
                "tesselstudio"
            } else {
                "tessel"
            };
            Ok(crate::tools::schema_registry::describe_tiers_json(
                Some(scene.active_type_file()),
                Some(wk),
                filter_tier,
            ))
        }
        "project_new" => {
            let workspace_kind = match parse_opt_str(args, "workspace_kind")? {
                None => "tessel",
                Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
                    "tessel" => "tessel",
                    "tesselstudio" => "tesselstudio",
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown workspace_kind '{other}'; expected tessel|tesselstudio"
                        )));
                    }
                },
            };
            let explicit_type_file = match parse_opt_str(args, "type_file")? {
                None => None,
                Some(raw) => Some(GroupTypeFile::parse(raw)?),
            };
            let mode = match args.get("mode") {
                None | Some(Value::Null) => match explicit_type_file {
                    Some(GroupTypeFile::Pixel) => AppMode::Pixel,
                    Some(GroupTypeFile::Voxel) => AppMode::Voxel,
                    Some(tf) if tf.is_poly() => AppMode::Poly,
                    _ if workspace_kind == "tesselstudio" => AppMode::Poly,
                    _ => AppMode::Voxel,
                },
                Some(Value::String(s)) => match s.as_str() {
                    "pixel" => AppMode::Pixel,
                    "voxel" => AppMode::Voxel,
                    "poly" | "lowpoly" => AppMode::Poly,
                    "character" => AppMode::Character,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown mode '{other}'; expected pixel|voxel|poly|character"
                        )));
                    }
                },
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'mode' must be a string (pixel|voxel|poly|character)".into(),
                    ));
                }
            };
            let group_name = parse_opt_str(args, "group_name")?
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let child_group_name = parse_opt_str(args, "child_group_name")?
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if workspace_kind == "tessel" && (group_name.is_some() || child_group_name.is_some()) {
                return Err(AiError::InvalidArguments(
                    "'group_name' and 'child_group_name' are only valid when workspace_kind is 'tesselstudio'".into(),
                ));
            }
            if child_group_name.is_some() && group_name.is_none() {
                return Err(AiError::InvalidArguments(
                    "'group_name' is required when 'child_group_name' is provided".into(),
                ));
            }

            let mut fresh = SceneState::new();
            let mut init_history = HistoryStack::new();
            if workspace_kind == "tessel" {
                let resolved_type_file = explicit_type_file
                    .unwrap_or_else(|| tessel_core::default_type_file_for_mode(mode));
                let init_cmd = tessel_core::build_standalone_project_init_command(
                    mode,
                    Some(resolved_type_file),
                )?;
                init_history.execute(&mut fresh, init_cmd)?;
                fresh.mark_modified();
                *scene = fresh;
                *history = HistoryStack::new();
                history.record_diff_snapshot(scene);
                Ok(json!({
                    "ok": true,
                    "workspace_kind": "tessel",
                    "active_mode": scene.active_mode_label(),
                    "type_file": resolved_type_file.as_str(),
                    "group_path": tessel_core::SINGLE_ASSET_GROUP_PATH,
                    "max_triangles_per_mesh": resolved_type_file.max_triangles_per_mesh(),
                    "node_count": scene.nodes.len()
                }))
            } else {
                let init_cmd = tessel_core::build_studio_project_init_command(mode);
                init_history.execute(&mut fresh, init_cmd)?;

                let (created_type_file, main_group_path, child_group_path) =
                    if let Some(main_name) = group_name {
                        let resolved_tf = explicit_type_file
                            .unwrap_or_else(|| tessel_core::default_type_file_for_mode(mode));
                        let group_cmds = tessel_core::build_studio_group_init_commands(
                            main_name,
                            child_group_name,
                            resolved_tf,
                        )?;
                        init_history.execute(&mut fresh, Command::Transaction(group_cmds))?;
                        let main_gp = GroupPath::studio_group(main_name)?;
                        let child_gp = child_group_name.map(|c| main_gp.join(c)).transpose()?;
                        (Some(resolved_tf), Some(main_gp), child_gp)
                    } else if let Some(tf) = explicit_type_file {
                        let group_cmds = tessel_core::build_studio_group_init_commands(
                            "main",
                            Some("default"),
                            tf,
                        )?;
                        init_history.execute(&mut fresh, Command::Transaction(group_cmds))?;
                        let main_gp = GroupPath::studio_group("main")?;
                        let child_gp = main_gp.join("default")?;
                        (Some(tf), Some(main_gp), Some(child_gp))
                    } else {
                        (None, None, None)
                    };

                fresh.mark_modified();
                *scene = fresh;
                *history = HistoryStack::new();
                history.record_diff_snapshot(scene);
                let resolved_type_file =
                    created_type_file.unwrap_or_else(|| scene.active_type_file());
                let primary_group_path = child_group_path
                    .as_ref()
                    .or(main_group_path.as_ref())
                    .map(|g| g.as_str());
                Ok(json!({
                    "ok": true,
                    "workspace_kind": "tesselstudio",
                    "active_mode": scene.active_mode_label(),
                    "type_file": resolved_type_file.as_str(),
                    "group_path": primary_group_path,
                    "main_group_path": main_group_path.as_ref().map(|g| g.as_str()),
                    "child_group_path": child_group_path.as_ref().map(|g| g.as_str()),
                    "max_triangles_per_mesh": resolved_type_file.max_triangles_per_mesh(),
                    "node_count": scene.nodes.len()
                }))
            }
        }
        "project_save" => {
            let filename = parse_required_filename(args)?;
            let full_rewrite = parse_opt_bool_default(args, "full_rewrite", false)?;
            let target = resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let kind = if scene.is_studio_workspace()
                || target
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("tesselstudio"))
            {
                BundleKind::Studio
            } else {
                BundleKind::Asset
            };
            let report = if kind == BundleKind::Studio {
                let save_opts = if full_rewrite {
                    SaveBundleOptions::default()
                } else {
                    SaveBundleOptions::incremental_dirty_only()
                };
                save_studio_bundle_and_mark_clean(&target, scene, &save_opts)?
            } else {
                save_modular_bundle(&target, kind, scene, &SaveBundleOptions::default())?
            };
            let mut resp = json!({
                "ok": true,
                "output_path": display_sandbox_path(&target, active_workspace),
                "file_size_bytes": report.total_bytes_written,
                "format": "modular_v3",
                "bundle_kind": match report.kind {
                    BundleKind::Asset => "asset",
                    BundleKind::Studio => "studio",
                },
                "written_groups": report.written_groups,
                "skipped_groups": report.skipped_groups,
                "written_items": report.written_items,
                "skipped_items": report.skipped_items,
                "written_animations": report.written_animations,
                "skipped_animations": report.skipped_animations,
                "removed_files": report.removed_files,
                "commit_seq": report.commit_seq,
                "manifest_written": report.manifest_written
            });
            if kind == BundleKind::Studio {
                let manifest_target = target.join("studio").join(STUDIO_MANIFEST_FILENAME);
                resp["manifest_path"] =
                    json!(display_sandbox_path(&manifest_target, active_workspace));
            }
            Ok(resp)
        }
        "project_studio_doctor" => {
            let repair = parse_opt_bool_default(args, "repair", false)?;
            let filename = parse_opt_str(args, "filename")?
                .map(str::trim)
                .filter(|s| !s.is_empty());

            if let Some(fname) = filename {
                let target = resolve_sandbox_file_path(allowed_export_dir, fname, is_ws)?;
                let sandbox_root = active_workspace
                    .map(|ws| ws.root_dir.as_path())
                    .unwrap_or(allowed_export_dir);
                if repair {
                    let (report, save_report) =
                        repair_studio_bundle_on_disk(&target, Some(sandbox_root))?;
                    let mut val = serde_json::to_value(&report)?;
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("ok".into(), Value::Bool(true));
                        obj.insert("target".into(), json!("bundle"));
                        obj.insert("repair".into(), Value::Bool(true));
                        obj.insert(
                            "path".into(),
                            json!(display_sandbox_path(&target, active_workspace)),
                        );
                        if let Some(sr) = save_report {
                            obj.insert("commit_seq".into(), json!(sr.commit_seq));
                            obj.insert("written_groups".into(), json!(sr.written_groups));
                            obj.insert("skipped_groups".into(), json!(sr.skipped_groups));
                            obj.insert("manifest_written".into(), json!(sr.manifest_written));
                        }
                    }
                    Ok(val)
                } else {
                    let report = diagnose_studio_bundle_on_disk(&target, Some(sandbox_root))?;
                    let mut val = serde_json::to_value(&report)?;
                    if let Some(obj) = val.as_object_mut() {
                        obj.insert("ok".into(), Value::Bool(true));
                        obj.insert("target".into(), json!("bundle"));
                        obj.insert("repair".into(), Value::Bool(false));
                        obj.insert(
                            "path".into(),
                            json!(display_sandbox_path(&target, active_workspace)),
                        );
                    }
                    Ok(val)
                }
            } else {
                let search_root = active_workspace
                    .map(|ws| ws.root_dir.as_path())
                    .unwrap_or(allowed_export_dir);
                let mut report = if repair {
                    let mut preview = scene.clone();
                    let preview_report = tessel_core::repair_studio_scene(&mut preview)?;
                    if preview_report.repaired_count > 0 {
                        history.execute(scene, Command::RepairStudioScene)?;
                    }
                    preview_report
                } else {
                    tessel_core::diagnose_studio_scene(scene)
                };
                check_external_links_in_scene(scene, &[search_root], &mut report);
                report.recompute_counts();
                let mut val = serde_json::to_value(&report)?;
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("ok".into(), Value::Bool(true));
                    obj.insert("target".into(), json!("active_scene"));
                    obj.insert("repair".into(), Value::Bool(repair));
                }
                Ok(val)
            }
        }
        "project_open" => {
            let filename = parse_required_filename(args)?;
            let target = resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let is_legacy_file = !target.is_dir();
            let mut loaded = if target.is_dir() {
                load_modular_bundle(&target)?.scene
            } else {
                load_tessel_project(&target)?
            };
            loaded.mark_modified();
            let node_count = loaded.nodes.len();
            let has_rig = loaded.character_rig.is_some();
            let group_count = loaded.render_refs.len();
            *scene = loaded;
            *history = HistoryStack::new();
            history.record_diff_snapshot(scene);
            let active_tf = if is_legacy_file
                && scene.render_refs.is_empty()
                && !scene.lowpoly_meshes.is_empty()
            {
                let max_mesh_tris = scene
                    .lowpoly_meshes
                    .values()
                    .map(|m| m.triangle_count())
                    .max()
                    .unwrap_or(0);
                if max_mesh_tris <= GroupTypeFile::LowPoly.max_triangles_per_mesh() {
                    GroupTypeFile::LowPoly
                } else if max_mesh_tris <= GroupTypeFile::LowMidPoly.max_triangles_per_mesh() {
                    GroupTypeFile::LowMidPoly
                } else if max_mesh_tris <= GroupTypeFile::MidPoly.max_triangles_per_mesh() {
                    GroupTypeFile::MidPoly
                } else {
                    GroupTypeFile::MidHighPoly
                }
            } else {
                scene.active_type_file()
            };
            let mut resp = json!({
                "ok": true,
                "path": display_sandbox_path(&target, active_workspace),
                "active_mode": scene.active_mode_label(),
                "type_file": active_tf.as_str(),
                "max_triangles_per_mesh": active_tf.max_triangles_per_mesh(),
                "node_count": node_count,
                "group_count": group_count,
                "has_character_rig": has_rig
            });
            if is_legacy_file {
                resp["legacy_format"] = json!(true);
                resp["recommended_action"] = json!("project_convert_legacy");
            }
            Ok(resp)
        }
        "project_import_module" => {
            let filename = parse_required_filename(args)?;
            let source_path = resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let target = match parse_opt_str(args, "target")? {
                None => {
                    if scene.standalone_asset_type_file_lock().is_some() {
                        ModuleImportTarget::StandaloneAsset
                    } else {
                        ModuleImportTarget::Studio
                    }
                }
                Some("studio") => ModuleImportTarget::Studio,
                Some("standalone_asset") => ModuleImportTarget::StandaloneAsset,
                Some(other) => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported 'target' '{other}'; expected 'studio' or 'standalone_asset'"
                    )));
                }
            };
            let parent_group_opt = match parse_opt_str(args, "parent_group_path")? {
                None => None,
                Some(raw) => Some(GroupPath::new(raw.trim())?),
            };
            let placement = match parse_opt_str(args, "placement")? {
                None => match parent_group_opt {
                    Some(parent) => ContextualGroupPlacement::ChildOf(parent),
                    None => ContextualGroupPlacement::Auto,
                },
                Some("auto") => ContextualGroupPlacement::Auto,
                Some("main_group") => ContextualGroupPlacement::MainGroup,
                Some("child_of") => {
                    let parent = parent_group_opt.ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'parent_group_path' is required when placement is 'child_of'".into(),
                        )
                    })?;
                    ContextualGroupPlacement::ChildOf(parent)
                }
                Some(other) => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported 'placement' '{other}'; expected 'auto', 'main_group', or 'child_of'"
                    )));
                }
            };
            let group_name_override = parse_opt_str(args, "group_name")?.map(str::to_string);
            let child_group_name_override =
                parse_opt_str(args, "child_group_name")?.map(str::to_string);
            let type_file_override = match parse_opt_str(args, "type_file")? {
                None => None,
                Some(raw) => Some(GroupTypeFile::parse(raw)?),
            };
            let pos = parse_opt_vec3(args, "position")?;
            let rot_deg = parse_opt_vec3(args, "rotation_deg")?;
            let scale = parse_opt_vec3(args, "scale")?;
            let root_transform = if pos.is_some() || rot_deg.is_some() || scale.is_some() {
                let mut tr = tessel_core::Transform::default();
                if let Some(p) = pos {
                    tr.translation = p;
                }
                if let Some(r) = rot_deg {
                    tr.rotation = glam::Quat::from_euler(
                        glam::EulerRot::XYZ,
                        r.x.to_radians(),
                        r.y.to_radians(),
                        r.z.to_radians(),
                    );
                }
                if let Some(s) = scale {
                    tr.scale = s;
                }
                Some(tr)
            } else {
                None
            };
            let replace_existing_rig =
                parse_opt_bool_opt(args, "replace_existing_rig")?.unwrap_or(false);
            let options = ModuleImportOptions {
                target,
                placement,
                group_name_override,
                child_group_name_override,
                type_file_override,
                root_transform,
                replace_existing_rig,
            };
            let report = import_module_into_scene(scene, Some(history), &source_path, &options)?;
            let node_ids: Vec<u64> = report.allocated_node_ids.iter().map(|id| id.0).collect();
            Ok(json!({
                "ok": true,
                "source_kind": report.source_kind,
                "main_group_path": report.main_group_path.as_ref().map(|g| g.as_str()),
                "created_main_group": report.created_main_group,
                "group_path": report.group_path.as_str(),
                "is_child_group": report.is_child_group,
                "type_file": report.type_file.as_str(),
                "main_group_node_id": report.main_group_node_id.map(|id| id.0),
                "root_node_id": report.root_node_id.map(|id| id.0),
                "node_ids": node_ids,
                "node_count": report.allocated_node_ids.len(),
                "added_palette_slots": report.added_palette_slots,
                "imported_rig": report.imported_rig,
                "animation_count": report.animation_count
            }))
        }
        "project_link_module" => {
            let filename = parse_required_filename(args)?;
            let source_path = resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let parent_group_opt = match parse_opt_str(args, "parent_group_path")? {
                None => None,
                Some(raw) => Some(GroupPath::new(raw.trim())?),
            };
            let placement = match parse_opt_str(args, "placement")? {
                None => match parent_group_opt {
                    Some(parent) => ContextualGroupPlacement::ChildOf(parent),
                    None => ContextualGroupPlacement::Auto,
                },
                Some("auto") => ContextualGroupPlacement::Auto,
                Some("main_group") => ContextualGroupPlacement::MainGroup,
                Some("child_of") => {
                    let parent = parent_group_opt.ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'parent_group_path' is required when placement is 'child_of'".into(),
                        )
                    })?;
                    ContextualGroupPlacement::ChildOf(parent)
                }
                Some(other) => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported 'placement' '{other}'; expected 'auto', 'main_group', or 'child_of'"
                    )));
                }
            };
            let group_name_override = parse_opt_str(args, "group_name")?.map(str::to_string);
            let child_group_name_override =
                parse_opt_str(args, "child_group_name")?.map(str::to_string);
            let type_file_override = match parse_opt_str(args, "type_file")? {
                None => None,
                Some(raw) => Some(GroupTypeFile::parse(raw)?),
            };
            let pos = parse_opt_vec3(args, "position")?;
            let rot_deg = parse_opt_vec3(args, "rotation_deg")?;
            let scale = parse_opt_vec3(args, "scale")?;
            let transform_override = if pos.is_some() || rot_deg.is_some() || scale.is_some() {
                let mut tr = tessel_core::Transform::default();
                if let Some(p) = pos {
                    tr.translation = p;
                }
                if let Some(r) = rot_deg {
                    tr.rotation = glam::Quat::from_euler(
                        glam::EulerRot::XYZ,
                        r.x.to_radians(),
                        r.y.to_radians(),
                        r.z.to_radians(),
                    );
                }
                if let Some(s) = scale {
                    tr.scale = s;
                }
                Some(tr)
            } else {
                None
            };
            let visible = parse_opt_bool_opt(args, "visible")?;
            let variant = parse_opt_str(args, "variant")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let color_tint = parse_opt_vec3(args, "color_tint")?;
            let roughness_offset = match args.get("roughness_offset") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let f = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'roughness_offset' must be a finite number".into(),
                        )
                    })? as f32;
                    if !f.is_finite() || !(-1.0..=1.0).contains(&f) {
                        return Err(AiError::InvalidArguments(
                            "'roughness_offset' must be in -1.0..=1.0".into(),
                        ));
                    }
                    Some(f)
                }
            };
            let wrap_sss_strength = match args.get("wrap_sss_strength") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let f = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'wrap_sss_strength' must be a finite number".into(),
                        )
                    })? as f32;
                    if !f.is_finite() || !(0.0..=1.0).contains(&f) {
                        return Err(AiError::InvalidArguments(
                            "'wrap_sss_strength' must be in 0.0..=1.0".into(),
                        ));
                    }
                    Some(f)
                }
            };
            let material_override = if color_tint.is_some()
                || roughness_offset.is_some()
                || wrap_sss_strength.is_some()
            {
                let mut ov = tessel_core::NodeMaterialOverride::default();
                if let Some(ct) = color_tint {
                    ov.color_tint = ct.to_array();
                }
                if let Some(ro) = roughness_offset {
                    ov.roughness_offset = ro;
                }
                if let Some(sss) = wrap_sss_strength {
                    ov.wrap_sss_strength = sss;
                }
                Some(ov.validated()?)
            } else {
                None
            };
            let replace_existing_rig =
                parse_opt_bool_opt(args, "replace_existing_rig")?.unwrap_or(false);
            let rel_source_path = rel_display(allowed_export_dir, &source_path);
            let link_opts = LinkModuleOptions {
                import: ModuleImportOptions {
                    target: ModuleImportTarget::Studio,
                    placement,
                    group_name_override,
                    child_group_name_override,
                    type_file_override,
                    root_transform: transform_override,
                    replace_existing_rig,
                },
                relative_source_path: rel_source_path,
                overrides: tessel_core::LinkedModuleOverride {
                    transform: transform_override,
                    visible,
                    material_override,
                    variant,
                },
            };
            let report = link_module_into_scene(scene, Some(history), &source_path, &link_opts)?;
            let mut val = serde_json::to_value(&report)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("ok".into(), Value::Bool(true));
                obj.insert("linked".into(), Value::Bool(true));
            }
            Ok(val)
        }
        "project_reload_linked_modules" => {
            let filter_group = match parse_opt_str(args, "group_path")? {
                None => None,
                Some(raw) => Some(GroupPath::new(raw.trim())?),
            };
            let force = parse_opt_bool_default(args, "force", false)?;
            let report = reload_linked_modules_in_scene(
                scene,
                Some(history),
                allowed_export_dir,
                is_ws,
                filter_group.as_ref(),
                force,
            )?;
            let mut val = serde_json::to_value(&report)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("ok".into(), Value::Bool(true));
            }
            Ok(val)
        }
        "project_localize_module" => {
            let raw_gp = parse_opt_str(args, "group_path")?.ok_or_else(|| {
                AiError::InvalidArguments("missing 'group_path' for project_localize_module".into())
            })?;
            let gp = GroupPath::new(raw_gp.trim())?;
            let report = localize_linked_module_in_scene(scene, Some(history), &gp)?;
            let mut val = serde_json::to_value(&report)?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("ok".into(), Value::Bool(true));
                obj.insert("localized".into(), Value::Bool(true));
            }
            Ok(val)
        }
        "project_convert_legacy" => {
            let filename = parse_required_filename(args)?;
            let source_path = resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let output_path = match parse_opt_str(args, "output_filename")? {
                None => None,
                Some(out_name) => Some(resolve_sandbox_file_path(
                    allowed_export_dir,
                    out_name,
                    is_ws,
                )?),
            };
            let create_backup = parse_opt_bool_default(args, "create_backup", true)?;
            let cleanup_palette = parse_opt_bool_default(args, "cleanup_palette", true)?;
            let replace_in_place = parse_opt_bool_default(args, "replace_in_place", true)?;
            let open_after = parse_opt_bool_default(args, "open_after", false)?;
            let asset_type_file = match parse_opt_str(args, "type_file")? {
                None => None,
                Some(raw) => Some(GroupTypeFile::parse(raw)?),
            };
            let zstd_level = match args.get("zstd_level") {
                None | Some(Value::Null) => tessel_io::DEFAULT_ZSTD_LEVEL,
                Some(v) => {
                    let lvl = v.as_i64().ok_or_else(|| {
                        AiError::InvalidArguments("'zstd_level' must be an integer 1..=22".into())
                    })?;
                    if !(1..=22).contains(&lvl) {
                        return Err(AiError::InvalidArguments(
                            "'zstd_level' must be in 1..=22".into(),
                        ));
                    }
                    lvl as i32
                }
            };
            let total_steps = if open_after { 4 } else { 3 };
            emit_progress(
                progress_tx,
                0,
                total_steps,
                format!("Validating legacy archive '{filename}'..."),
            );
            let opts = LegacyConversionOptions {
                create_backup,
                zstd_level,
                asset_type_file,
                cleanup_palette,
                replace_in_place,
            };
            emit_progress(
                progress_tx,
                1,
                total_steps,
                format!("Converting legacy v1/v2 archive '{filename}' into modular bundle..."),
            );
            let report = convert_legacy_tessel(&source_path, output_path.as_deref(), &opts)?;
            emit_progress(
                progress_tx,
                2,
                total_steps,
                format!(
                    "Wrote {} modular group(s) ({} bytes)",
                    report.save_report.written_groups, report.save_report.total_bytes_written
                ),
            );
            if open_after {
                emit_progress(
                    progress_tx,
                    3,
                    total_steps,
                    "Loading converted modular bundle into active scene...",
                );
                let mut loaded = load_modular_bundle(&report.output_path)?.scene;
                loaded.mark_modified();
                *scene = loaded;
                *history = HistoryStack::new();
                history.record_diff_snapshot(scene);
            }
            emit_progress(
                progress_tx,
                total_steps,
                total_steps,
                format!(
                    "Legacy conversion complete ({})",
                    display_sandbox_path(&report.output_path, active_workspace)
                ),
            );
            let groups: Vec<Value> = report
                .assigned_groups
                .iter()
                .map(|(gp, tf)| {
                    json!({
                        "group_path": gp.as_str(),
                        "type_file": tf.as_str()
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "source_path": display_sandbox_path(&report.source_path, active_workspace),
                "output_path": display_sandbox_path(&report.output_path, active_workspace),
                "backup_path": report
                    .backup_path
                    .as_deref()
                    .map(|p| display_sandbox_path(p, active_workspace)),
                "source_schema_version": report.source_schema_version,
                "target_kind": report.target_kind,
                "assigned_groups": groups,
                "pruned_palette_entries": report.pruned_palette_entries,
                "repaired_palette_entries": report.repaired_palette_entries,
                "written_groups": report.save_report.written_groups,
                "written_items": report.save_report.written_items,
                "total_bytes_written": report.save_report.total_bytes_written,
                "opened": open_after
            }))
        }
        "project_export" => {
            let filename = parse_required_filename(args)?;
            let format: ExportFormat = serde_json::from_value(
                args.get("format")
                    .cloned()
                    .unwrap_or_else(|| Value::String("glb".into())),
            )
            .map_err(|e| AiError::InvalidArguments(format!("invalid 'format': {e}")))?;
            let preset: ExportPreset = match args.get("preset") {
                None | Some(Value::Null) => ExportPreset::Godot4,
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| AiError::InvalidArguments(format!("invalid 'preset': {e}")))?,
            };
            let custom_scale = match args.get("custom_scale") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let s = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'custom_scale' must be a finite number".into())
                    })? as f32;
                    if !s.is_finite() || !(0.001..=10_000.0).contains(&s) {
                        return Err(AiError::InvalidArguments(
                            "'custom_scale' must be in 0.001..=10000.0".into(),
                        ));
                    }
                    Some(s)
                }
            };
            let up_axis: tessel_io::ExportUpAxis = match args.get("up_axis") {
                None | Some(Value::Null) => tessel_io::ExportUpAxis::YUp,
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| AiError::InvalidArguments(format!("invalid 'up_axis': {e}")))?,
            };
            let pivot: tessel_io::ExportPivot = match args.get("pivot") {
                None | Some(Value::Null) => tessel_io::ExportPivot::Keep,
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| AiError::InvalidArguments(format!("invalid 'pivot': {e}")))?,
            };
            let selected_only = match args.get("selected_only") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'selected_only' must be a boolean".into(),
                    ));
                }
            };
            let gif_quality = match args.get("gif_quality") {
                None | Some(Value::Null) => tessel_io::GifExportOptions::default().quality,
                Some(v) => {
                    let q = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'gif_quality' must be an integer 1..=100".into())
                    })?;
                    if q == 0 || q > 100 {
                        return Err(AiError::InvalidArguments(
                            "'gif_quality' must be in 1..=100".into(),
                        ));
                    }
                    q as u8
                }
            };
            let gif_loop_count = match args.get("gif_loop_count") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let n = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'gif_loop_count' must be an integer 0..=65535 or null".into(),
                        )
                    })?;
                    let c = u16::try_from(n).map_err(|_| {
                        AiError::InvalidArguments("'gif_loop_count' out of range 0..=65535".into())
                    })?;
                    if c == 0 {
                        None
                    } else {
                        Some(c)
                    }
                }
            };
            let generate_lods: Vec<f32> = match args.get("generate_lods") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'generate_lods' must be an array of 1..=6 numbers in 0.05..=1.0"
                                .into(),
                        )
                    })?;
                    let mut raw = Vec::with_capacity(arr.len());
                    for entry in arr {
                        let r = entry.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'generate_lods' entries must be finite numbers in 0.05..=1.0"
                                    .into(),
                            )
                        })? as f32;
                        raw.push(r);
                    }
                    tessel_core::normalize_lod_ratios(&raw).map_err(|_| {
                        AiError::InvalidArguments(
                            "'generate_lods' must contain 1..=6 finite ratios in 0.05..=1.0".into(),
                        )
                    })?
                }
            };
            let merge_texture_atlas = parse_opt_bool_default(args, "merge_texture_atlas", false)?;
            let atlas_max_size = match args.get("atlas_max_size") {
                None | Some(Value::Null) => tessel_core::DEFAULT_ATLAS_MAX_SIZE,
                Some(v) => {
                    let n = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'atlas_max_size' must be an integer 128..=4096".into(),
                        )
                    })?;
                    if !(u64::from(tessel_core::MIN_ATLAS_SIZE)
                        ..=u64::from(tessel_core::MAX_ATLAS_SIZE))
                        .contains(&n)
                    {
                        return Err(AiError::InvalidArguments(
                            "'atlas_max_size' must be in 128..=4096".into(),
                        ));
                    }
                    n as u32
                }
            };
            let atlas_padding = match args.get("atlas_padding") {
                None | Some(Value::Null) => tessel_core::DEFAULT_ATLAS_PADDING_PX,
                Some(v) => {
                    let n = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'atlas_padding' must be an integer 0..=16".into(),
                        )
                    })?;
                    if n > u64::from(tessel_core::MAX_ATLAS_PADDING_PX) {
                        return Err(AiError::InvalidArguments(
                            "'atlas_padding' must be in 0..=16".into(),
                        ));
                    }
                    n as u32
                }
            };
            let preserve_instances = parse_opt_bool_default(args, "preserve_instances", true)?;
            let split_palette_materials =
                parse_opt_bool_default(args, "split_palette_materials", true)?;
            let deduplicate_vertices = parse_opt_bool_default(args, "deduplicate_vertices", true)?;
            let quantize_mesh = parse_opt_bool_default(args, "quantize_mesh", false)?;
            let rebake_lod_normals = parse_opt_bool_default(args, "rebake_lod_normals", false)?;
            let lod_normal_resolution =
                match args.get("lod_normal_resolution").filter(|v| !v.is_null()) {
                    None => 256u32,
                    Some(v) => {
                        let res = v.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'lod_normal_resolution' must be an integer".into(),
                            )
                        })?;
                        if !(32..=1024).contains(&res) {
                            return Err(AiError::InvalidArguments(
                                "'lod_normal_resolution' must be in 32..=1024".into(),
                            ));
                        }
                        res as u32
                    }
                };

            let opts = tessel_io::ExportOptions {
                preset,
                custom_scale,
                up_axis,
                pivot,
                selected_only,
                sprite_sheet: tessel_io::SpriteSheetOptions::default(),
                gif: tessel_io::GifExportOptions {
                    quality: gif_quality,
                    loop_count: gif_loop_count,
                },
            };
            let glb_opts = GlbExportOptions {
                base: opts,
                deduplicate_vertices,
                quantize_mesh,
                generate_lods,
                merge_texture_atlas,
                atlas_options: tessel_core::AtlasOptions {
                    max_size: atlas_max_size,
                    padding_px: atlas_padding,
                },
                preserve_instances,
                split_palette_materials,
                rebake_lod_normals,
                lod_normal_resolution,
            };
            let total_steps = 3usize;
            emit_progress(
                progress_tx,
                0,
                total_steps,
                format!("Preparing {format:?} export for '{filename}'..."),
            );
            let lod_note = if glb_opts.generate_lods.is_empty() {
                String::new()
            } else {
                format!(" with {} LOD level(s)", glb_opts.generate_lods.len())
            };
            emit_progress(
                progress_tx,
                1,
                total_steps,
                format!(
                    "Building {format:?} geometry & textures ({} node(s){lod_note})...",
                    scene.nodes.len()
                ),
            );
            let mut report = export_scene_to_dir_in_sandbox_with_glb_options(
                scene,
                allowed_export_dir,
                filename,
                format,
                glb_opts,
                is_ws,
            )?;
            emit_progress(
                progress_tx,
                2,
                total_steps,
                format!(
                    "Finalizing export metadata ({} bytes written)...",
                    report.file_size_bytes
                ),
            );
            if let Some(ws) = active_workspace {
                report.output_path =
                    rel_display(&ws.root_dir, std::path::Path::new(&report.output_path));
                for lod in &mut report.lod_outputs {
                    lod.output_path =
                        rel_display(&ws.root_dir, std::path::Path::new(&lod.output_path));
                }
            }
            emit_progress(
                progress_tx,
                total_steps,
                total_steps,
                format!(
                    "Export complete: {} ({} bytes)",
                    report.output_path, report.file_size_bytes
                ),
            );
            let mut report_json = serde_json::to_value(report)?;
            if let Some(obj) = report_json.as_object_mut() {
                obj.insert("ok".into(), Value::Bool(true));
            }
            Ok(report_json)
        }
        "project_checkpoint" => {
            let explicit_action = parse_opt_str(args, "action")?
                .or(parse_opt_str(args, "checkpoint_action")?)
                .or(parse_opt_str(args, "sub_action")?);
            if explicit_action.is_none() {
                if let Some(bad_key) = args.as_object().and_then(|map| {
                    map.iter()
                        .find(|(k, v)| k.ends_with("_action") && !v.is_null())
                        .map(|(k, _)| k.as_str())
                }) {
                    return Err(AiError::InvalidArguments(format!(
                        "unrecognized action key '{bad_key}' for project_checkpoint; use 'action' (or 'checkpoint_action') with save|list|delete"
                    )));
                }
            }
            let action = explicit_action.unwrap_or("save");
            match action {
                "save" => {
                    let raw_name = parse_opt_str(args, "name")?.ok_or_else(|| {
                        AiError::InvalidArguments(
                            "missing string 'name' for project_checkpoint save".into(),
                        )
                    })?;
                    let meta = history.save_checkpoint(raw_name, scene).map_err(|_| {
                        AiError::InvalidArguments(format!(
                            "'name' must be non-empty and at most {} characters",
                            tessel_core::MAX_CHECKPOINT_NAME_LEN
                        ))
                    })?;
                    Ok(json!({
                        "ok": true,
                        "action": "save",
                        "checkpoint": meta,
                        "total_checkpoints": history.list_checkpoints().len()
                    }))
                }
                "list" => {
                    let list = history.list_checkpoints();
                    Ok(json!({
                        "ok": true,
                        "action": "list",
                        "count": list.len(),
                        "checkpoints": list
                    }))
                }
                "delete" => {
                    let raw_name = parse_opt_str(args, "name")?.ok_or_else(|| {
                        AiError::InvalidArguments(
                            "missing string 'name' for project_checkpoint delete".into(),
                        )
                    })?;
                    let deleted = history.delete_checkpoint(raw_name);
                    Ok(json!({
                        "ok": true,
                        "action": "delete",
                        "name": raw_name.trim(),
                        "deleted": deleted,
                        "total_checkpoints": history.list_checkpoints().len()
                    }))
                }
                other => Err(AiError::InvalidArguments(format!(
                    "unsupported project_checkpoint action '{other}'; use save|list|delete"
                ))),
            }
        }
        "project_restore" => {
            let raw_name = parse_opt_str(args, "name")?.ok_or_else(|| {
                AiError::InvalidArguments("missing string 'name' for project_restore".into())
            })?;
            let cp = history.get_checkpoint(raw_name).cloned().ok_or_else(|| {
                let avail: Vec<String> = history
                    .list_checkpoints()
                    .into_iter()
                    .map(|c| c.name)
                    .collect();
                AiError::InvalidArguments(format!(
                    "checkpoint '{}' not found; available checkpoints: [{}]",
                    raw_name.trim(),
                    avail.join(", ")
                ))
            })?;
            history.execute(
                scene,
                Command::ReplaceSceneState(std::sync::Arc::clone(&cp.snapshot)),
            )?;
            Ok(json!({
                "ok": true,
                "restored_checkpoint": cp.name,
                "checkpoint_revision": cp.revision,
                "revision": scene.revision,
                "node_count": scene.nodes.len(),
                "undoable": true
            }))
        }
        "project_prefab_save" => {
            let raw_name = parse_opt_str(args, "name")?.ok_or_else(|| {
                AiError::InvalidArguments("missing string 'name' for project_prefab_save".into())
            })?;
            let trimmed = raw_name.trim();
            if trimmed.is_empty()
                || trimmed.contains('/')
                || trimmed.contains('\\')
                || trimmed.contains("..")
            {
                return Err(AiError::InvalidArguments(
                    "'name' must be a plain prefab name without path separators or '..'".into(),
                ));
            }
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
            let rel = if trimmed.ends_with(tessel_io::PREFAB_FILE_SUFFIX) {
                format!("prefabs/{trimmed}")
            } else {
                format!("prefabs/{trimmed}{}", tessel_io::PREFAB_FILE_SUFFIX)
            };
            let target = resolve_sandbox_file_path(allowed_export_dir, &rel, is_ws)?;
            let prefab = tessel_io::extract_prefab_from_scene(scene, node_id, trimmed)
                .map_err(|e| AiError::InvalidArguments(e.to_string()))?;
            let node_count = prefab.nodes.len();
            let palette_count = prefab.palette_entries.len();
            let bytes = tessel_io::encode_prefab_json(&prefab)?;
            write_sandbox_bytes_atomic(allowed_export_dir, &target, &bytes, is_ws)?;
            Ok(json!({
                "ok": true,
                "name": prefab.name,
                "path": display_sandbox_path(&target, active_workspace),
                "node_count": node_count,
                "palette_count": palette_count
            }))
        }
        "project_prefab_load" => {
            let raw_name = parse_opt_str(args, "name")?.ok_or_else(|| {
                AiError::InvalidArguments("missing string 'name' for project_prefab_load".into())
            })?;
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                return Err(AiError::InvalidArguments("'name' must not be empty".into()));
            }
            let rel = if trimmed.contains('/') || trimmed.contains('\\') {
                if !trimmed.ends_with(tessel_io::PREFAB_FILE_SUFFIX) {
                    return Err(AiError::InvalidArguments(format!(
                        "prefab path must end with '{}'",
                        tessel_io::PREFAB_FILE_SUFFIX
                    )));
                }
                trimmed.to_string()
            } else if trimmed.ends_with(tessel_io::PREFAB_FILE_SUFFIX) {
                format!("prefabs/{trimmed}")
            } else {
                format!("prefabs/{trimmed}{}", tessel_io::PREFAB_FILE_SUFFIX)
            };
            let target = resolve_sandbox_file_path(allowed_export_dir, &rel, is_ws)?;
            let mut prefab = tessel_io::load_prefab(&target)
                .map_err(|e| AiError::InvalidArguments(e.to_string()))?;
            let explicit_group_path = match parse_opt_str(args, "group_path")? {
                Some(raw) => Some(GroupPath::new(raw.trim())?),
                None => None,
            };
            let overwrite_palette = args
                .get("overwrite_palette")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let pos = parse_opt_vec3(args, "position")?;
            let rot_deg = parse_opt_vec3(args, "rotation_deg")?;
            let scale = parse_opt_vec3(args, "scale")?;
            let root_transform = if pos.is_some() || rot_deg.is_some() || scale.is_some() {
                let mut tr = prefab
                    .nodes
                    .iter()
                    .find(|n| n.parent_local_id.is_none())
                    .map(|n| n.transform)
                    .unwrap_or_default();
                if let Some(p) = pos {
                    tr.translation = p;
                }
                if let Some(r) = rot_deg {
                    tr.rotation = glam::Quat::from_euler(
                        glam::EulerRot::XYZ,
                        r.x.to_radians(),
                        r.y.to_radians(),
                        r.z.to_radians(),
                    );
                }
                if let Some(s) = scale {
                    tr.scale = s;
                }
                Some(tr)
            } else {
                None
            };

            let studio_child_group: Option<GroupPath> = if scene.is_studio_workspace() {
                let gp = if let Some(explicit) = explicit_group_path {
                    if !explicit.is_studio_direct_child_group() {
                        return Err(AiError::Core(
                            tessel_core::CoreError::StudioHierarchyViolation(format!(
                                "project_prefab_load 'group_path' must be a Child Group ('group-scenes/<main>/<child>'), got '{}'",
                                explicit.as_str()
                            )),
                        ));
                    }
                    if !scene.render_refs.contains_key(&explicit) {
                        return Err(AiError::Core(tessel_core::CoreError::RenderRefNotFound(
                            explicit.to_string(),
                        )));
                    }
                    explicit
                } else if let Some(tg) = target_group {
                    if !tg.is_studio_direct_child_group() {
                        return Err(AiError::Core(
                            tessel_core::CoreError::StudioHierarchyViolation(format!(
                                "project_prefab_load requires a Child Group ('group-scenes/<main>/<child>'), got '{}'",
                                tg.as_str()
                            )),
                        ));
                    }
                    if !scene.render_refs.contains_key(tg) {
                        return Err(AiError::Core(tessel_core::CoreError::RenderRefNotFound(
                            tg.to_string(),
                        )));
                    }
                    tg.clone()
                } else if let Some(sel_gp) = scene
                    .selected_node
                    .and_then(|nid| tessel_core::resolve_studio_child_group_for_node(scene, nid))
                {
                    sel_gp
                } else {
                    return Err(AiError::Core(
                        tessel_core::CoreError::StudioHierarchyViolation(
                            "TesselStudio requires loading prefabs into a registered Child Group ('group-scenes/<main>/<child>'); select a Child Group or pass 'group_path'".into(),
                        ),
                    ));
                };
                Some(gp)
            } else {
                None
            };

            // Deduplicate colliding node names against existing scene nodes so preflight remains clean.
            let mut taken_names: std::collections::BTreeSet<String> =
                scene.nodes.values().map(|n| n.name.clone()).collect();
            for node in &mut prefab.nodes {
                if taken_names.contains(&node.name) {
                    let base = node.name.trim().to_string();
                    let mut suffix = 2usize;
                    let deduped = loop {
                        let tail = format!("_{suffix}");
                        let max_base =
                            tessel_core::scene::MAX_NODE_NAME_LEN.saturating_sub(tail.len());
                        let prefix: String = base.chars().take(max_base).collect();
                        let cand = format!("{prefix}{tail}");
                        if !taken_names.contains(&cand) {
                            break cand;
                        }
                        suffix += 1;
                    };
                    node.name = deduped;
                }
                taken_names.insert(node.name.clone());
            }

            let before_ids: std::collections::BTreeSet<tessel_core::NodeId> =
                scene.nodes.keys().copied().collect();
            let palette_entries: Vec<(tessel_core::PaletteIndex, tessel_core::PaletteEntry)> =
                prefab.palette_entries.into_iter().collect();
            let insert_cmd = Command::InsertPrefabSubtree {
                nodes: prefab.nodes,
                palette_entries,
                root_transform,
                overwrite_palette,
            };
            if let Some(ref child_gp) = studio_child_group {
                history.execute(
                    scene,
                    Command::CreateInStudioChildGroup {
                        child_group_path: child_gp.clone(),
                        parent_node: None,
                        command: Box::new(insert_cmd),
                    },
                )?;
            } else {
                if let Some(locked_tf) = scene.standalone_asset_type_file_lock() {
                    if let Command::InsertPrefabSubtree { ref nodes, .. } = insert_cmd {
                        for entry in nodes {
                            if !locked_tf.allows_node_kind(entry.kind) {
                                return Err(AiError::Core(
                                    tessel_core::CoreError::GroupTypeMismatch {
                                        group_path: GroupPath::single_asset_root().to_string(),
                                        expected: locked_tf.to_string(),
                                        kind: entry.kind,
                                    },
                                ));
                            }
                        }
                    }
                }
                history.execute(scene, insert_cmd)?;
                let root_gp = GroupPath::single_asset_root();
                if let Some(entry) = scene.render_refs.get_mut(&root_gp) {
                    for &nid in scene.nodes.keys() {
                        if !before_ids.contains(&nid) {
                            entry.member_node_ids.insert(nid);
                            entry.dirty = true;
                        }
                    }
                    let _ = scene.recompute_render_ref_bounds(&root_gp);
                }
            }
            let inserted_ids: Vec<u64> = scene
                .nodes
                .keys()
                .filter(|id| !before_ids.contains(id))
                .map(|id| id.0)
                .collect();
            let mut resp = json!({
                "ok": true,
                "name": prefab.name,
                "root_node_id": scene.selected_node.map(|n| n.0),
                "node_ids": inserted_ids,
                "node_count": inserted_ids.len()
            });
            if let Some(child_gp) = studio_child_group {
                resp["group_path"] = json!(child_gp.as_str());
            }
            Ok(resp)
        }
        "project_prefab_list" => {
            let prefabs_dir = if let Some(ws) = active_workspace {
                resolve_workspace_path(&ws.root_dir, "prefabs")?
            } else {
                allowed_export_dir.join("prefabs")
            };
            let files = tessel_io::list_prefabs_in_dir(&prefabs_dir).map_err(|e| match e {
                tessel_io::IoError::ExportPathDenied(msg) if is_ws => {
                    AiError::Io(tessel_io::IoError::WorkspaceAccessDenied(msg))
                }
                other => AiError::Io(other),
            })?;
            let names: Vec<String> = files
                .iter()
                .map(|f| {
                    f.strip_suffix(tessel_io::PREFAB_FILE_SUFFIX)
                        .unwrap_or(f)
                        .to_string()
                })
                .collect();
            Ok(json!({
                "ok": true,
                "prefabs": names,
                "files": files,
                "count": names.len()
            }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
