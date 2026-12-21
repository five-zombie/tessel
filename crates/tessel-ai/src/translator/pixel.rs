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
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    target_group: Option<&tessel_core::GroupPath>,
) -> Result<Value, AiError> {
    match name {
        "pixel_create_canvas" => {
            let max_dim = u64::from(tessel_core::MAX_PIXEL_CANVAS_DIM);
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Pixel Sprite")
                .to_string();
            let width = match args.get("width") {
                None | Some(Value::Null) => 32,
                Some(v) => v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "'width' must be a positive integer in 1..={max_dim}"
                    ))
                })?,
            };
            let height = match args.get("height") {
                None | Some(Value::Null) => 32,
                Some(v) => v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "'height' must be a positive integer in 1..={max_dim}"
                    ))
                })?,
            };
            if width == 0 || height == 0 || width > max_dim || height > max_dim {
                return Err(AiError::InvalidArguments(format!(
                    "pixel canvas dimensions must be 1..={max_dim}"
                )));
            }
            super::guards::execute_node_creation(
                history,
                scene,
                Command::CreatePixelCanvas {
                    name,
                    width: width as u32,
                    height: height as u32,
                },
                target_group,
                None,
            )?;
            let node_id = scene
                .active_pixel_node()
                .ok_or_else(|| AiError::InvalidArguments("failed to create pixel canvas".into()))?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("failed to create pixel canvas".into()))?;
            let frame = canvas
                .current_frame()
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas has no frames".into()))?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "width": canvas.width,
                "height": canvas.height,
                "active_frame": canvas.active_frame,
                "layers": pixel_frame_summary(frame),
            }))
        }
        "pixel_resize_canvas" => {
            let max_dim = u64::from(tessel_core::MAX_PIXEL_CANVAS_DIM);
            let node_id = match args.get("node_id") {
                None | Some(Value::Null) => scene.active_pixel_node().ok_or_else(|| {
                    AiError::InvalidArguments("no pixel canvas found in scene".into())
                })?,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'node_id' must be a positive integer".into())
                    })?;
                    let id = NodeId(raw);
                    if !scene.pixel_canvases.contains_key(&id) {
                        return Err(AiError::InvalidArguments(format!(
                            "pixel canvas node {raw} not found"
                        )));
                    }
                    id
                }
            };
            let width = args
                .get("width")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'width'".into()))?;
            let height = args
                .get("height")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'height'".into()))?;
            if width == 0 || height == 0 || width > max_dim || height > max_dim {
                return Err(AiError::InvalidArguments(format!(
                    "pixel canvas dimensions must be 1..={max_dim}"
                )));
            }
            let (previous_width, previous_height) = scene
                .pixel_canvases
                .get(&node_id)
                .map(|c| (c.width, c.height))
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            if (width as u32, height as u32) != (previous_width, previous_height) {
                history.execute(
                    scene,
                    Command::ResizePixelCanvas {
                        node_id,
                        width: width as u32,
                        height: height as u32,
                    },
                )?;
            }
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "width": width,
                "height": height,
                "previous_width": previous_width,
                "previous_height": previous_height,
            }))
        }
        "pixel_add_layer" => {
            let node_id = resolve_pixel_node(args, scene, history, target_group)?;
            let (frame_count, active_frame) = {
                let canvas = scene
                    .pixel_canvases
                    .get(&node_id)
                    .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
                (canvas.frames.len(), canvas.active_frame)
            };
            let frame_idx = resolve_pixel_frame(args, frame_count, active_frame)?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Layer")
                .to_string();
            history.execute(
                scene,
                Command::AddPixelLayer {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    name,
                },
            )?;
            let layer_id = scene
                .pixel_canvases
                .get(&node_id)
                .and_then(|c| c.frame(FrameIndex(frame_idx)))
                .and_then(|f| f.layers.last())
                .map(|l| l.id.0)
                .ok_or_else(|| AiError::InvalidArguments("pixel layer not found".into()))?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "layer_id": layer_id,
            }))
        }
        "pixel_draw" => {
            const MAX_PIXEL_EDITS: usize = 16_384;
            let node_id = resolve_pixel_node(args, scene, history, target_group)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let (width, height) = (u64::from(canvas.width), u64::from(canvas.height));
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let frame = canvas
                .frame(FrameIndex(frame_idx))
                .ok_or_else(|| AiError::InvalidArguments("pixel frame not found".into()))?;
            let layer_id = match args.get("layer_id").and_then(Value::as_u64) {
                Some(raw) => LayerId(
                    u32::try_from(raw)
                        .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
                ),
                None => frame
                    .active_layer_id()
                    .ok_or_else(|| AiError::InvalidArguments("pixel frame has no layers".into()))?,
            };
            if frame.layer(layer_id).is_none() {
                return Err(AiError::InvalidArguments(format!(
                    "pixel layer {} not found in frame {frame_idx}",
                    layer_id.0
                )));
            }
            let raw_pixels = args
                .get("pixels")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'pixels' array".into()))?;
            if raw_pixels.is_empty() || raw_pixels.len() > MAX_PIXEL_EDITS {
                return Err(AiError::InvalidArguments(format!(
                    "pixel_draw needs 1..={MAX_PIXEL_EDITS} pixels"
                )));
            }
            let sym = parse_symmetry_2d(args)?;
            let mut edits = Vec::with_capacity(raw_pixels.len());
            for (i, item) in raw_pixels.iter().enumerate() {
                let x = item
                    .get("x")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| AiError::InvalidArguments(format!("pixels[{i}].x missing")))?;
                let y = item
                    .get("y")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| AiError::InvalidArguments(format!("pixels[{i}].y missing")))?;
                if x >= width || y >= height {
                    return Err(AiError::InvalidArguments(format!(
                        "pixels[{i}] ({x},{y}) outside {width}x{height} canvas"
                    )));
                }
                let color = parse_opt_palette_index(item, None)?;
                let pts = tessel_core::pixel::ops::expand_symmetry(
                    PixelCoord::new(x as u32, y as u32),
                    width as u32,
                    height as u32,
                    sym,
                );
                for coord in pts {
                    if edits.len() >= MAX_PIXEL_EDITS {
                        return Err(AiError::InvalidArguments(format!(
                            "pixel_draw exceeds {MAX_PIXEL_EDITS} pixel edits after symmetry"
                        )));
                    }
                    edits.push(PixelEdit { coord, color });
                }
            }
            let painted = edits.len();
            history.execute(
                scene,
                Command::DrawPixels {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    layer_id,
                    edits,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "layer_id": layer_id.0,
                "pixels_painted": painted,
            }))
        }
        "pixel_set_layer" => {
            let node_id = find_pixel_node(args, scene)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let raw_lid = args
                .get("layer_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'layer_id'".into()))?;
            let layer_id = LayerId(
                u32::try_from(raw_lid)
                    .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
            );
            let mut cmds = Vec::new();
            if let Some(vis) = args.get("visible").and_then(Value::as_bool) {
                cmds.push(Command::SetPixelLayerVisible {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    layer_id,
                    visible: vis,
                });
            }
            if let Some(op_val) = args.get("opacity") {
                let op = op_val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'opacity' must be a finite number 0.0..=1.0".into())
                })? as f32;
                if !op.is_finite() {
                    return Err(AiError::InvalidArguments(
                        "'opacity' must be a finite number 0.0..=1.0".into(),
                    ));
                }
                cmds.push(Command::SetPixelLayerOpacity {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    layer_id,
                    opacity: op.clamp(0.0, 1.0),
                });
            }
            if cmds.is_empty() {
                return Err(AiError::InvalidArguments(
                    "pixel_set_layer requires 'visible' and/or 'opacity'".into(),
                ));
            }
            if cmds.len() == 1 {
                if let Some(c) = cmds.into_iter().next() {
                    history.execute(scene, c)?;
                }
            } else {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "layer_id": layer_id.0
            }))
        }
        "pixel_delete_layer" => {
            let node_id = find_pixel_node(args, scene)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let raw_lid = args
                .get("layer_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'layer_id'".into()))?;
            let layer_id = LayerId(
                u32::try_from(raw_lid)
                    .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
            );
            history.execute(
                scene,
                Command::DeletePixelLayer {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    layer_id,
                },
            )?;
            let layers = scene
                .pixel_canvases
                .get(&node_id)
                .and_then(|c| c.frame(FrameIndex(frame_idx)))
                .map(pixel_frame_summary)
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "deleted_layer_id": layer_id.0,
                "layers": layers
            }))
        }
        "pixel_rename_layer" => {
            let node_id = find_pixel_node(args, scene)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let raw_lid = args
                .get("layer_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'layer_id'".into()))?;
            let layer_id = LayerId(
                u32::try_from(raw_lid)
                    .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
            );
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 64)
                .ok_or_else(|| {
                    AiError::InvalidArguments(
                        "'name' must be a non-empty string (<= 64 chars)".into(),
                    )
                })?
                .to_string();
            history.execute(
                scene,
                Command::RenamePixelLayer {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    layer_id,
                    name: name.clone(),
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "layer_id": layer_id.0,
                "name": name
            }))
        }
        "pixel_reorder_layer" => {
            let node_id = find_pixel_node(args, scene)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let layer_count = canvas
                .frame(FrameIndex(frame_idx))
                .map(|f| f.layers.len())
                .unwrap_or(0);
            let from_index = args
                .get("from_index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| AiError::InvalidArguments("missing 'from_index'".into()))?;
            let to_index = args
                .get("to_index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| AiError::InvalidArguments("missing 'to_index'".into()))?;
            if from_index >= layer_count || to_index >= layer_count {
                return Err(AiError::InvalidArguments(format!(
                    "layer index out of range (0..{layer_count})"
                )));
            }
            history.execute(
                scene,
                Command::ReorderPixelLayer {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    from_index,
                    to_index,
                },
            )?;
            let layers = scene
                .pixel_canvases
                .get(&node_id)
                .and_then(|c| c.frame(FrameIndex(frame_idx)))
                .map(pixel_frame_summary)
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "from_index": from_index,
                "to_index": to_index,
                "layers": layers
            }))
        }
        "pixel_merge_layer_down" => {
            let node_id = find_pixel_node(args, scene)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let raw_lid = args
                .get("layer_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'layer_id'".into()))?;
            let layer_id = LayerId(
                u32::try_from(raw_lid)
                    .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
            );
            history.execute(
                scene,
                Command::MergePixelLayerDown {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    layer_id,
                },
            )?;
            let layers = scene
                .pixel_canvases
                .get(&node_id)
                .and_then(|c| c.frame(FrameIndex(frame_idx)))
                .map(pixel_frame_summary)
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "merged_layer_id": layer_id.0,
                "layers": layers
            }))
        }
        "pixel_set_onion_skin" => {
            let node_id = find_pixel_node(args, scene)?;
            let (cur_enabled, cur_settings) = scene
                .pixel_canvases
                .get(&node_id)
                .map(|c| (c.onion_skin, c.onion_skin_settings))
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let enabled = match args.get("enabled") {
                None | Some(Value::Null) => cur_enabled,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'enabled' must be a boolean".into(),
                    ));
                }
            };
            let mut settings = cur_settings;
            let parse_rgb_u8 = |key: &str| -> Result<Option<[u8; 3]>, AiError> {
                let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
                    return Ok(None);
                };
                let arr = val.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(format!("'{key}' must be [r, g, b] in 0..=255"))
                })?;
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' must have 3 integers [r, g, b]"
                    )));
                }
                let mut out = [0u8; 3];
                for (i, item) in arr.iter().enumerate() {
                    let v = item.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'{key}[{i}]' must be an integer 0..=255"
                        ))
                    })?;
                    out[i] = u8::try_from(v).map_err(|_| {
                        AiError::InvalidArguments(format!("'{key}[{i}]' out of range 0..=255"))
                    })?;
                }
                Ok(Some(out))
            };
            if let Some(c) = parse_rgb_u8("prev_color")? {
                settings.prev_color = c;
            }
            if let Some(c) = parse_rgb_u8("next_color")? {
                settings.next_color = c;
            }
            if let Some(val) = args.get("opacity").filter(|v| !v.is_null()) {
                let op = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'opacity' must be a finite number".into())
                })? as f32;
                if !op.is_finite() || !(0.05..=0.95).contains(&op) {
                    return Err(AiError::InvalidArguments(
                        "'opacity' must be a finite number in 0.05..=0.95".into(),
                    ));
                }
                settings.opacity = op;
            }
            if let Some(val) = args.get("prev_frames").filter(|v| !v.is_null()) {
                let n = val.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'prev_frames' must be an integer 0..=4".into())
                })?;
                if n > 4 {
                    return Err(AiError::InvalidArguments(
                        "'prev_frames' must be in 0..=4".into(),
                    ));
                }
                settings.prev_frames = n as u8;
            }
            if let Some(val) = args.get("next_frames").filter(|v| !v.is_null()) {
                let n = val.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'next_frames' must be an integer 0..=4".into())
                })?;
                if n > 4 {
                    return Err(AiError::InvalidArguments(
                        "'next_frames' must be in 0..=4".into(),
                    ));
                }
                settings.next_frames = n as u8;
            }
            let any_extra = args.get("prev_color").is_some_and(|v| !v.is_null())
                || args.get("next_color").is_some_and(|v| !v.is_null())
                || args.get("opacity").is_some_and(|v| !v.is_null())
                || args.get("prev_frames").is_some_and(|v| !v.is_null())
                || args.get("next_frames").is_some_and(|v| !v.is_null());
            if !any_extra && args.get("enabled").is_none_or(Value::is_null) {
                return Err(AiError::InvalidArguments(
                    "pixel_set_onion_skin requires 'enabled' or an onion-skin option".into(),
                ));
            }
            history.execute(
                scene,
                Command::SetPixelOnionSkinSettings {
                    node_id,
                    enabled,
                    settings,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "onion_skin": enabled,
                "settings": settings
            }))
        }
        "pixel_flood_fill" => {
            let node_id = find_pixel_node(args, scene)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let frame = canvas
                .frame(FrameIndex(frame_idx))
                .ok_or_else(|| AiError::InvalidArguments("pixel frame not found".into()))?;
            let layer_id = match args.get("layer_id").and_then(Value::as_u64) {
                Some(raw) => LayerId(
                    u32::try_from(raw)
                        .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
                ),
                None => frame
                    .active_layer_id()
                    .ok_or_else(|| AiError::InvalidArguments("pixel frame has no layers".into()))?,
            };
            let layer = frame
                .layer(layer_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel layer not found".into()))?;
            let x = args
                .get("x")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'x'".into()))?;
            let y = args
                .get("y")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'y'".into()))?;
            if x >= u64::from(canvas.width) || y >= u64::from(canvas.height) {
                return Err(AiError::InvalidArguments(
                    "flood fill coordinate outside canvas".into(),
                ));
            }
            let color = parse_opt_palette_index(args, None)?;
            let global = match args.get("global") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'global' must be a boolean".into(),
                    ));
                }
            };
            let start = PixelCoord::new(x as u32, y as u32);
            let filled = if layer.get(start) == color {
                0
            } else {
                let before_count = layer.pixels().iter().filter(|&&c| c == color).count();
                history.execute(
                    scene,
                    Command::FloodFillPixels {
                        node_id,
                        frame: FrameIndex(frame_idx),
                        layer_id,
                        start,
                        color,
                        global,
                    },
                )?;
                let after_count = scene
                    .pixel_canvases
                    .get(&node_id)
                    .and_then(|c| c.frame(FrameIndex(frame_idx)))
                    .and_then(|f| f.layer(layer_id))
                    .map(|l| l.pixels().iter().filter(|&&c| c == color).count())
                    .unwrap_or(before_count);
                after_count.saturating_sub(before_count)
            };
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "layer_id": layer_id.0,
                "global": global,
                "pixels_filled": filled
            }))
        }
        "pixel_draw_line" => {
            let node_id = resolve_pixel_node(args, scene, history, target_group)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let (width, height) = (canvas.width, canvas.height);
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let frame = canvas
                .frame(FrameIndex(frame_idx))
                .ok_or_else(|| AiError::InvalidArguments("pixel frame not found".into()))?;
            let layer_id = match args.get("layer_id").and_then(Value::as_u64) {
                Some(raw) => LayerId(
                    u32::try_from(raw)
                        .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
                ),
                None => frame
                    .active_layer_id()
                    .ok_or_else(|| AiError::InvalidArguments("pixel frame has no layers".into()))?,
            };
            let parse_pt = |key: &str| -> Result<PixelCoord, AiError> {
                let arr = args
                    .get(key)
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 2)
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}' must be [x, y]")))?;
                let px = arr[0]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[0]' must be int")))?;
                let py = arr[1]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[1]' must be int")))?;
                if px >= u64::from(width) || py >= u64::from(height) {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' ({px},{py}) outside {width}x{height} canvas"
                    )));
                }
                Ok(PixelCoord::new(px as u32, py as u32))
            };
            let start = parse_pt("start")?;
            let end = parse_pt("end")?;
            let color = parse_opt_palette_index(args, None)?;
            let sym = parse_symmetry_2d(args)?;
            let mut edits = Vec::new();
            for pt in tessel_core::pixel::ops::line_points(start, end) {
                for mc in tessel_core::pixel::ops::expand_symmetry(pt, width, height, sym) {
                    edits.push(PixelEdit { coord: mc, color });
                }
            }
            let painted = edits.len();
            history.execute(
                scene,
                Command::DrawPixels {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    layer_id,
                    edits,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "layer_id": layer_id.0,
                "pixels_painted": painted
            }))
        }
        "pixel_draw_rect" => {
            let node_id = resolve_pixel_node(args, scene, history, target_group)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let (width, height) = (canvas.width, canvas.height);
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let frame = canvas
                .frame(FrameIndex(frame_idx))
                .ok_or_else(|| AiError::InvalidArguments("pixel frame not found".into()))?;
            let layer_id = match args.get("layer_id").and_then(Value::as_u64) {
                Some(raw) => LayerId(
                    u32::try_from(raw)
                        .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
                ),
                None => frame
                    .active_layer_id()
                    .ok_or_else(|| AiError::InvalidArguments("pixel frame has no layers".into()))?,
            };
            let parse_pt = |key: &str| -> Result<PixelCoord, AiError> {
                let arr = args
                    .get(key)
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 2)
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}' must be [x, y]")))?;
                let px = arr[0]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[0]' must be int")))?;
                let py = arr[1]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[1]' must be int")))?;
                if px >= u64::from(width) || py >= u64::from(height) {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' ({px},{py}) outside {width}x{height} canvas"
                    )));
                }
                Ok(PixelCoord::new(px as u32, py as u32))
            };
            let p0 = parse_pt("min")?;
            let p1 = parse_pt("max")?;
            let filled = args.get("filled").and_then(Value::as_bool).unwrap_or(false);
            let color = parse_opt_palette_index(args, None)?;
            let sym = parse_symmetry_2d(args)?;
            const MAX_RECT_PIXEL_EDITS: usize = 16_384;
            let pts: Vec<PixelCoord> = if filled {
                let (x0, x1) = (p0.x.min(p1.x), p0.x.max(p1.x));
                let (y0, y1) = (p0.y.min(p1.y), p0.y.max(p1.y));
                let rect_w = x1.saturating_sub(x0) as usize + 1;
                let rect_h = y1.saturating_sub(y0) as usize + 1;
                if rect_w.saturating_mul(rect_h) > MAX_RECT_PIXEL_EDITS {
                    return Err(AiError::InvalidArguments(format!(
                        "pixel_draw_rect exceeds {MAX_RECT_PIXEL_EDITS} pixels"
                    )));
                }
                let mut v = Vec::with_capacity(rect_w * rect_h);
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        v.push(PixelCoord::new(x, y));
                    }
                }
                v
            } else {
                tessel_core::pixel::ops::rect_outline_points(p0, p1)
            };
            let mut edits = Vec::with_capacity(pts.len());
            for pt in pts {
                for mc in tessel_core::pixel::ops::expand_symmetry(pt, width, height, sym) {
                    if edits.len() >= MAX_RECT_PIXEL_EDITS {
                        return Err(AiError::InvalidArguments(format!(
                            "pixel_draw_rect exceeds {MAX_RECT_PIXEL_EDITS} pixels"
                        )));
                    }
                    edits.push(PixelEdit { coord: mc, color });
                }
            }
            let painted = edits.len();
            history.execute(
                scene,
                Command::DrawPixels {
                    node_id,
                    frame: FrameIndex(frame_idx),
                    layer_id,
                    edits,
                },
            )?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "layer_id": layer_id.0,
                "pixels_painted": painted
            }))
        }
        "pixel_draw_circle" | "pixel_draw_ellipse" => {
            const MAX_ELLIPSE_PIXEL_EDITS: usize = 16_384;
            let node_id = resolve_pixel_node(args, scene, history, target_group)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let (width, height) = (canvas.width, canvas.height);
            let frame_idx = resolve_pixel_frame(args, canvas.frames.len(), canvas.active_frame)?;
            let frame = canvas
                .frame(FrameIndex(frame_idx))
                .ok_or_else(|| AiError::InvalidArguments("pixel frame not found".into()))?;
            let layer_id = match args.get("layer_id").and_then(Value::as_u64) {
                Some(raw) => LayerId(
                    u32::try_from(raw)
                        .map_err(|_| AiError::InvalidArguments("layer_id out of range".into()))?,
                ),
                None => frame
                    .active_layer_id()
                    .ok_or_else(|| AiError::InvalidArguments("pixel frame has no layers".into()))?,
            };
            if frame.layer(layer_id).is_none() {
                return Err(AiError::InvalidArguments(format!(
                    "pixel layer {} not found in frame {frame_idx}",
                    layer_id.0
                )));
            }
            let parse_pt = |key: &str| -> Result<(i64, i64), AiError> {
                let arr = args
                    .get(key)
                    .and_then(Value::as_array)
                    .filter(|a| a.len() == 2)
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}' must be [x, y]")))?;
                let px = arr[0]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[0]' must be int")))?;
                let py = arr[1]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[1]' must be int")))?;
                if px >= u64::from(width) || py >= u64::from(height) {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' ({px},{py}) outside {width}x{height} canvas"
                    )));
                }
                Ok((px as i64, py as i64))
            };
            let (bx0, by0, bx1, by1): (i64, i64, i64, i64) = if args
                .get("min")
                .is_some_and(|v| !v.is_null())
                || args.get("max").is_some_and(|v| !v.is_null())
            {
                let (x0, y0) = parse_pt("min")?;
                let (x1, y1) = parse_pt("max")?;
                (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1))
            } else if args.get("center").is_some_and(|v| !v.is_null()) {
                let (cx, cy) = parse_pt("center")?;
                let (rx, ry) = if name == "pixel_draw_circle" {
                    let r = args.get("radius").and_then(Value::as_u64).ok_or_else(|| {
                        AiError::InvalidArguments(
                            "pixel_draw_circle requires 'center'+'radius' or 'min'+'max'".into(),
                        )
                    })?;
                    if r > 2048 {
                        return Err(AiError::InvalidArguments(
                            "'radius' must be in 0..=2048".into(),
                        ));
                    }
                    (r as i64, r as i64)
                } else {
                    let rx = args
                        .get("radius_x")
                        .or_else(|| args.get("radius"))
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(
                                "pixel_draw_ellipse requires 'min'+'max' or 'center'+'radius_x'+'radius_y'"
                                    .into(),
                            )
                        })?;
                    let ry = args
                        .get("radius_y")
                        .or_else(|| args.get("radius"))
                        .and_then(Value::as_u64)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(
                                "pixel_draw_ellipse requires 'radius_y'".into(),
                            )
                        })?;
                    if rx > 2048 || ry > 2048 {
                        return Err(AiError::InvalidArguments(
                            "'radius_x'/'radius_y' must be in 0..=2048".into(),
                        ));
                    }
                    (rx as i64, ry as i64)
                };
                (cx - rx, cy - ry, cx + rx, cy + ry)
            } else {
                return Err(AiError::InvalidArguments(format!(
                    "{name} requires 'center'+'radius' or 'min'+'max'"
                )));
            };

            let filled = args.get("filled").and_then(Value::as_bool).unwrap_or(false);
            let color = parse_opt_palette_index(args, None)?;
            let sym = parse_symmetry_2d(args)?;

            let box_w = (bx1 - bx0 + 1) as u64;
            let box_h = (by1 - by0 + 1) as u64;
            if filled
                && box_w.saturating_mul(box_h) > (MAX_ELLIPSE_PIXEL_EDITS as u64).saturating_mul(2)
            {
                return Err(AiError::InvalidArguments(format!(
                    "{name} exceeds {MAX_ELLIPSE_PIXEL_EDITS} pixels"
                )));
            }
            // Shift negative coordinates to non-negative space so exact curvature is preserved before canvas clipping.
            let shift_x = (-bx0).max(0);
            let shift_y = (-by0).max(0);
            let raw_pts = tessel_core::pixel::ops::ellipse_points(
                PixelCoord::new((bx0 + shift_x) as u32, (by0 + shift_y) as u32),
                PixelCoord::new((bx1 + shift_x) as u32, (by1 + shift_y) as u32),
                filled,
            );
            let mut unique_coords = std::collections::BTreeSet::new();
            for pt in raw_pts {
                let real_x = i64::from(pt.x) - shift_x;
                let real_y = i64::from(pt.y) - shift_y;
                if real_x < 0
                    || real_y < 0
                    || real_x >= i64::from(width)
                    || real_y >= i64::from(height)
                {
                    continue;
                }
                for mc in tessel_core::pixel::ops::expand_symmetry(
                    PixelCoord::new(real_x as u32, real_y as u32),
                    width,
                    height,
                    sym,
                ) {
                    if unique_coords.len() >= MAX_ELLIPSE_PIXEL_EDITS
                        && !unique_coords.contains(&mc)
                    {
                        return Err(AiError::InvalidArguments(format!(
                            "{name} exceeds {MAX_ELLIPSE_PIXEL_EDITS} pixels"
                        )));
                    }
                    unique_coords.insert(mc);
                }
            }
            let edits: Vec<PixelEdit> = unique_coords
                .into_iter()
                .map(|coord| PixelEdit { coord, color })
                .collect();
            let painted = edits.len();
            if !edits.is_empty() {
                history.execute(
                    scene,
                    Command::DrawPixels {
                        node_id,
                        frame: FrameIndex(frame_idx),
                        layer_id,
                        edits,
                    },
                )?;
            }
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": frame_idx,
                "layer_id": layer_id.0,
                "filled": filled,
                "pixels_painted": painted
            }))
        }
        "pixel_convert_to_voxel" => {
            let pixel_node_id = find_pixel_node(args, scene)?;
            let depth = args
                .get("depth")
                .and_then(Value::as_u64)
                .map(|d| (d.min(32) as u32).max(1))
                .unwrap_or(4);
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Converted Voxel")
                .to_string();
            super::guards::execute_studio_conversion(
                history,
                scene,
                Command::ConvertPixelToVoxel {
                    pixel_node_id,
                    depth,
                    name,
                },
                target_group,
                "converted_voxel",
                tessel_core::GroupTypeFile::Voxel,
            )?;
            Ok(json!({ "ok": true, "new_node_id": scene.selected_node.map(|n| n.0) }))
        }
        "pixel_add_frame" => {
            let node_id = resolve_pixel_node(args, scene, history, target_group)?;
            history.execute(scene, Command::AddPixelFrame { node_id })?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let frame = canvas
                .current_frame()
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas has no frames".into()))?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "frame": canvas.active_frame,
                "layers": pixel_frame_summary(frame),
            }))
        }
        "pixel_set_active_frame" => {
            let node_id = find_pixel_node(args, scene)?;
            let frame_count = scene
                .pixel_canvases
                .get(&node_id)
                .map(|c| c.frames.len())
                .unwrap_or(0);
            let raw_frame = args
                .get("frame")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'frame'".into()))?;
            let frame = usize::try_from(raw_frame)
                .map_err(|_| AiError::InvalidArguments("frame overflow".into()))?;
            if frame >= frame_count {
                return Err(AiError::InvalidArguments(format!(
                    "pixel frame {frame} out of range (0..{frame_count})"
                )));
            }
            history.execute(
                scene,
                Command::SetActivePixelFrame {
                    node_id,
                    frame: FrameIndex(frame),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "frame": frame }))
        }
        "pixel_delete_frame" => {
            let node_id = find_pixel_node(args, scene)?;
            let frame_count = scene
                .pixel_canvases
                .get(&node_id)
                .map(|c| c.frames.len())
                .unwrap_or(0);
            let raw_frame = args
                .get("frame")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'frame'".into()))?;
            let frame = usize::try_from(raw_frame)
                .map_err(|_| AiError::InvalidArguments("frame overflow".into()))?;
            if frame >= frame_count {
                return Err(AiError::InvalidArguments(format!(
                    "pixel frame {frame} out of range (0..{frame_count})"
                )));
            }
            history.execute(
                scene,
                Command::DeletePixelFrame {
                    node_id,
                    frame: FrameIndex(frame),
                },
            )?;
            let (active_frame, remaining) = scene
                .pixel_canvases
                .get(&node_id)
                .map(|c| (c.active_frame, c.frames.len()))
                .unwrap_or((0, 0));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "deleted_frame": frame,
                "active_frame": active_frame,
                "frame_count": remaining
            }))
        }
        "pixel_duplicate_frame" => {
            let node_id = find_pixel_node(args, scene)?;
            let (frame_count, active_frame) = scene
                .pixel_canvases
                .get(&node_id)
                .map(|c| (c.frames.len(), c.active_frame))
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let source_frame = resolve_pixel_frame(args, frame_count, active_frame)?;
            history.execute(
                scene,
                Command::DuplicatePixelFrame {
                    node_id,
                    frame: FrameIndex(source_frame),
                },
            )?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let new_frame = canvas.active_frame;
            let layers = canvas
                .frame(FrameIndex(new_frame))
                .map(pixel_frame_summary)
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "source_frame": source_frame,
                "new_frame": new_frame,
                "frame_count": canvas.frames.len(),
                "layers": layers
            }))
        }
        "pixel_reorder_frame" => {
            let node_id = find_pixel_node(args, scene)?;
            let frame_count = scene
                .pixel_canvases
                .get(&node_id)
                .map(|c| c.frames.len())
                .unwrap_or(0);
            let from_index = args
                .get("from_index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| AiError::InvalidArguments("missing 'from_index'".into()))?;
            let to_index = args
                .get("to_index")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| AiError::InvalidArguments("missing 'to_index'".into()))?;
            if from_index >= frame_count || to_index >= frame_count {
                return Err(AiError::InvalidArguments(format!(
                    "pixel frame index out of range (0..{frame_count})"
                )));
            }
            history.execute(
                scene,
                Command::ReorderPixelFrame {
                    node_id,
                    from_index,
                    to_index,
                },
            )?;
            let (active_frame, count) = scene
                .pixel_canvases
                .get(&node_id)
                .map(|c| (c.active_frame, c.frames.len()))
                .unwrap_or((0, 0));
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "from_index": from_index,
                "to_index": to_index,
                "active_frame": active_frame,
                "frame_count": count
            }))
        }
        "pixel_set_fps" => {
            let node_id = find_pixel_node(args, scene)?;
            let fps = args
                .get("fps")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'fps'".into()))?;
            if fps == 0 || fps > 60 {
                return Err(AiError::InvalidArguments("fps must be 1..=60".into()));
            }
            history.execute(
                scene,
                Command::SetPixelFps {
                    node_id,
                    fps: fps as u16,
                },
            )?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "fps": fps }))
        }
        "pixel_inspect" => {
            const DEFAULT_INSPECT_PIXEL_LIMIT: usize = 4_096;
            const MAX_INSPECT_PIXEL_LIMIT: usize = 16_384;
            let node_id = find_pixel_node(args, scene)?;
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let only_frame = match args.get("frame").filter(|v| !v.is_null()) {
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'frame' must be a non-negative integer".into())
                    })?;
                    let idx = usize::try_from(raw)
                        .map_err(|_| AiError::InvalidArguments("frame overflow".into()))?;
                    if idx >= canvas.frames.len() {
                        return Err(AiError::InvalidArguments(format!(
                            "pixel frame {idx} out of range (0..{})",
                            canvas.frames.len()
                        )));
                    }
                    Some(idx)
                }
                None => None,
            };
            let only_layer_id = match args.get("layer_id").filter(|v| !v.is_null()) {
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'layer_id' must be a positive integer".into())
                    })?;
                    Some(LayerId(u32::try_from(raw).map_err(|_| {
                        AiError::InvalidArguments("layer_id out of range".into())
                    })?))
                }
                None => None,
            };
            let parse_opt_pt = |key: &str| -> Result<Option<(u32, u32)>, AiError> {
                let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
                    return Ok(None);
                };
                let arr = val
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}' must be [x, y]")))?;
                let px = arr[0]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[0]' must be int")))?;
                let py = arr[1]
                    .as_u64()
                    .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[1]' must be int")))?;
                if px >= u64::from(canvas.width) || py >= u64::from(canvas.height) {
                    return Err(AiError::InvalidArguments(format!(
                        "'{key}' ({px},{py}) outside {}x{} canvas",
                        canvas.width, canvas.height
                    )));
                }
                Ok(Some((px as u32, py as u32)))
            };
            let crop_min = parse_opt_pt("min")?;
            let crop_max = parse_opt_pt("max")?;
            let has_crop = crop_min.is_some() || crop_max.is_some();
            let include_pixels = match args.get("include_pixels").filter(|v| !v.is_null()) {
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'include_pixels' must be a boolean".into(),
                    ))
                }
                None => has_crop,
            };
            let limit = match args.get("limit").filter(|v| !v.is_null()) {
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'limit' must be an integer 1..={MAX_INSPECT_PIXEL_LIMIT}"
                        ))
                    })?;
                    if raw == 0 || raw > MAX_INSPECT_PIXEL_LIMIT as u64 {
                        return Err(AiError::InvalidArguments(format!(
                            "'limit' must be in 1..={MAX_INSPECT_PIXEL_LIMIT}"
                        )));
                    }
                    raw as usize
                }
                None => DEFAULT_INSPECT_PIXEL_LIMIT,
            };
            let (x0, y0, x1, y1) = if include_pixels {
                let p0 = crop_min.unwrap_or((0, 0));
                let p1 = crop_max.unwrap_or((
                    canvas.width.saturating_sub(1),
                    canvas.height.saturating_sub(1),
                ));
                (
                    p0.0.min(p1.0),
                    p0.1.min(p1.1),
                    p0.0.max(p1.0),
                    p0.1.max(p1.1),
                )
            } else {
                (0, 0, 0, 0)
            };
            let mut frames = Vec::with_capacity(canvas.frames.len());
            let mut total_emitted_pixels: usize = 0;
            let mut any_pixels_truncated = false;
            for (idx, frame) in canvas.frames.iter().enumerate() {
                if only_frame.is_some_and(|f| f != idx) {
                    continue;
                }
                let layers_val = if include_pixels {
                    let mut out_layers = Vec::with_capacity(frame.layers.len());
                    for (layer_idx, layer) in frame.layers.iter().enumerate() {
                        if only_layer_id.is_some_and(|lid| lid != layer.id) {
                            continue;
                        }
                        let painted = layer.pixels().iter().filter(|p| p.is_some()).count();
                        let mut sparse = Vec::new();
                        let mut truncated = false;
                        'scan: for y in y0..=y1 {
                            for x in x0..=x1 {
                                if let Some(col) = layer.get(PixelCoord::new(x, y)) {
                                    if total_emitted_pixels >= limit {
                                        truncated = true;
                                        any_pixels_truncated = true;
                                        break 'scan;
                                    }
                                    total_emitted_pixels += 1;
                                    sparse.push(json!({
                                        "x": x,
                                        "y": y,
                                        "palette_index": col.get()
                                    }));
                                }
                            }
                        }
                        out_layers.push(json!({
                            "id": layer.id.0,
                            "name": layer.name,
                            "visible": layer.visible,
                            "opacity": layer.opacity,
                            "active": layer_idx == frame.active_layer,
                            "painted_pixels": painted,
                            "pixels": sparse,
                            "pixels_truncated": truncated,
                        }));
                    }
                    out_layers
                } else {
                    let mut summary = pixel_frame_summary(frame);
                    if let Some(lid) = only_layer_id {
                        summary.retain(|l| {
                            l.get("id").and_then(Value::as_u64) == Some(u64::from(lid.0))
                        });
                    }
                    summary
                };
                frames.push(json!({
                    "index": idx,
                    "layers": layers_val,
                }));
            }
            if frames.is_empty() {
                return Err(AiError::InvalidArguments("pixel frame not found".into()));
            }
            let mut resp = json!({
                "ok": true,
                "node_id": node_id.0,
                "width": canvas.width,
                "height": canvas.height,
                "fps": canvas.fps,
                "onion_skin": canvas.onion_skin,
                "onion_skin_settings": canvas.onion_skin_settings,
                "active_frame": canvas.active_frame,
                "frame_count": canvas.frames.len(),
                "pixels_truncated": any_pixels_truncated,
                "frames": frames,
            });
            if include_pixels {
                resp["crop"] = json!({ "min": [x0, y0], "max": [x1, y1] });
            }
            Ok(resp)
        }
        "pixel_export_sprite_sheet" => {
            let node_id = find_pixel_node(args, scene)?;
            let filename = match args.get("filename") {
                None | Some(Value::Null) => "sprite_sheet.png",
                Some(Value::String(s)) => s.as_str(),
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'filename' must be a string".into(),
                    ))
                }
            };
            let padding_px = match args.get("padding_px") {
                None | Some(Value::Null) => 0u32,
                Some(v) => {
                    let p = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'padding_px' must be an integer 0..=64".into())
                    })?;
                    if p > 64 {
                        return Err(AiError::InvalidArguments(
                            "'padding_px' must be in 0..=64".into(),
                        ));
                    }
                    p as u32
                }
            };
            let columns = match args.get("columns") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let c = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'columns' must be an integer 1..=128".into())
                    })?;
                    if c == 0 || c > 128 {
                        return Err(AiError::InvalidArguments(
                            "'columns' must be in 1..=128".into(),
                        ));
                    }
                    Some(c as u32)
                }
            };
            let canvas = scene
                .pixel_canvases
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments("pixel canvas not found".into()))?;
            let (bytes, meta) = tessel_io::export_sprite_sheet_bytes_with_options(
                canvas,
                &scene.palette,
                tessel_io::SpriteSheetOptions {
                    padding_px,
                    columns,
                },
            )?;
            let is_ws = active_workspace.is_some();
            let target = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            tessel_io::write_sandbox_bytes_atomic(allowed_export_dir, &target, &bytes, is_ws)?;
            let out_path = match active_workspace {
                Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, &target),
                None => target.display().to_string(),
            };
            Ok(json!({
                "ok": true,
                "output_path": out_path,
                "file_size_bytes": bytes.len(),
                "sheet_width": meta.sheet_width,
                "sheet_height": meta.sheet_height,
                "fps": meta.fps,
                "frames": meta.frames,
            }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
