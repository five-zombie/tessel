#![allow(unused_imports, unused_variables)]

use std::path::Path;

use serde_json::{json, Value};
use tessel_core::voxel::ops as voxel_ops;
use tessel_core::{
    apply_primitive_anchor, bake_mesh_maps, generate_smart_material_texture, AppMode, BakeMapKind,
    BakeParams, BoneId, Command, FrameIndex, HistoryStack, Keyframe, LayerId, NodeId, PaletteEntry,
    PaletteIndex, PixelCoord, PixelEdit, PrimitiveAnchor, PrimitiveKind, Rgba8, SceneState,
    SmartMaterialParams, VoxelCoord,
};
use tessel_io::{
    export_mesh_texture_png_bytes, export_scene_to_dir, export_sprite_sheet_bytes,
    import_mesh_from_path, import_mesh_texture_from_path, load_tessel_project,
    resolve_safe_export_path, save_tessel_project_atomic, ExportFormat, ExportPreset,
};

use super::helpers::*;
use super::{execute_tool_call, palette_summary_json, scene_summary_json};
use crate::error::AiError;

pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
) -> Result<Value, AiError> {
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
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
            let target = resolve_safe_export_path(allowed_export_dir, filename)?;
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(tessel_io::IoError::from)?;
            }
            save_tessel_project_atomic(&target, scene)?;
            let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
            Ok(json!({
                "ok": true,
                "output_path": target.display().to_string(),
                "file_size_bytes": size
            }))
        }
        "project_open" => {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
            let target = resolve_safe_export_path(allowed_export_dir, filename)?;
            let mut loaded = load_tessel_project(&target)?;
            loaded.mark_modified();
            let node_count = loaded.nodes.len();
            let has_rig = loaded.character_rig.is_some();
            *scene = loaded;
            *history = HistoryStack::new();
            history.record_diff_snapshot(scene);
            Ok(json!({
                "ok": true,
                "path": target.display().to_string(),
                "node_count": node_count,
                "has_character_rig": has_rig
            }))
        }
        "project_export" => {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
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
            let report = tessel_io::export_scene_to_dir_with_options(
                scene,
                allowed_export_dir,
                filename,
                format,
                opts,
            )?;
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
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
