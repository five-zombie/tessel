use std::path::Path;

use serde_json::{json, Value};
use tessel_core::{AppMode, Command, HistoryStack, SceneState};
use tessel_io::{
    encode_tessel_project, export_scene_to_dir_in_sandbox, load_tessel_project,
    resolve_sandbox_file_path, resolve_workspace_path, write_sandbox_bytes_atomic, ExportFormat,
    ExportPreset, WorkspaceEntry,
};

use super::helpers::parse_opt_str;
use crate::error::AiError;
use crate::mcp::workspace::rel_display;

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

pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    active_workspace: Option<&WorkspaceEntry>,
) -> Result<Value, AiError> {
    let is_ws = active_workspace.is_some();
    match name {
        "project_new" => {
            let mode = match args.get("mode") {
                None | Some(Value::Null) => AppMode::Voxel,
                Some(Value::String(s)) => match s.as_str() {
                    "pixel" => AppMode::Pixel,
                    "voxel" => AppMode::Voxel,
                    "lowpoly" => AppMode::LowPoly,
                    "character" => AppMode::Character,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown mode '{other}'; expected pixel|voxel|lowpoly|character"
                        )));
                    }
                },
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'mode' must be a string (pixel|voxel|lowpoly|character)".into(),
                    ));
                }
            };
            let mut fresh = SceneState::new();
            fresh.active_mode = mode;
            fresh.mark_modified();
            *scene = fresh;
            *history = HistoryStack::new();
            history.record_diff_snapshot(scene);
            Ok(json!({
                "ok": true,
                "active_mode": scene.active_mode.label(),
                "node_count": scene.nodes.len()
            }))
        }
        "project_save" => {
            let filename = parse_required_filename(args)?;
            let target = resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let bytes = encode_tessel_project(scene)?;
            write_sandbox_bytes_atomic(allowed_export_dir, &target, &bytes, is_ws)?;
            Ok(json!({
                "ok": true,
                "output_path": display_sandbox_path(&target, active_workspace),
                "file_size_bytes": bytes.len()
            }))
        }
        "project_open" => {
            let filename = parse_required_filename(args)?;
            let target = resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let mut loaded = load_tessel_project(&target)?;
            loaded.mark_modified();
            let node_count = loaded.nodes.len();
            let has_rig = loaded.character_rig.is_some();
            *scene = loaded;
            *history = HistoryStack::new();
            history.record_diff_snapshot(scene);
            Ok(json!({
                "ok": true,
                "path": display_sandbox_path(&target, active_workspace),
                "node_count": node_count,
                "has_character_rig": has_rig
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
            let mut report = export_scene_to_dir_in_sandbox(
                scene,
                allowed_export_dir,
                filename,
                format,
                opts,
                is_ws,
            )?;
            if let Some(ws) = active_workspace {
                report.output_path =
                    rel_display(&ws.root_dir, std::path::Path::new(&report.output_path));
            }
            Ok(serde_json::to_value(report)?)
        }
        "project_checkpoint" => {
            let action = parse_opt_str(args, "action")?.unwrap_or("save");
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
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(tessel_core::NodeId)
                .or(scene.selected_node)
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing 'node_id' (or select a node)".into())
                })?;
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
            let prefab = tessel_io::load_prefab(&target)
                .map_err(|e| AiError::InvalidArguments(e.to_string()))?;
            let overwrite_palette = args
                .get("overwrite_palette")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let parse_opt_vec3 = |key: &str| -> Result<Option<glam::Vec3>, AiError> {
                let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
                    return Ok(None);
                };
                let arr = val.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}' must be [x, y, z]"))
                })?;
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' must have 3 numbers"
                    )));
                }
                let x = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}[0]' must be a number"))
                })? as f32;
                let y = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}[1]' must be a number"))
                })? as f32;
                let z = arr[2].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}[2]' must be a number"))
                })? as f32;
                if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' values must be finite"
                    )));
                }
                Ok(Some(glam::Vec3::new(x, y, z)))
            };
            let pos = parse_opt_vec3("position")?;
            let rot_deg = parse_opt_vec3("rotation_deg")?;
            let scale = parse_opt_vec3("scale")?;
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
            let before_ids: std::collections::BTreeSet<tessel_core::NodeId> =
                scene.nodes.keys().copied().collect();
            let palette_entries: Vec<(tessel_core::PaletteIndex, tessel_core::PaletteEntry)> =
                prefab.palette_entries.into_iter().collect();
            history.execute(
                scene,
                Command::InsertPrefabSubtree {
                    nodes: prefab.nodes,
                    palette_entries,
                    root_transform,
                    overwrite_palette,
                },
            )?;
            let inserted_ids: Vec<u64> = scene
                .nodes
                .keys()
                .filter(|id| !before_ids.contains(id))
                .map(|id| id.0)
                .collect();
            Ok(json!({
                "ok": true,
                "name": prefab.name,
                "root_node_id": scene.selected_node.map(|n| n.0),
                "node_ids": inserted_ids,
                "node_count": inserted_ids.len()
            }))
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
