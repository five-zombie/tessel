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
        "scene_set_mode" => {
            let mode_str = args
                .get("mode")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'mode'".into()))?;
            let normalized: String = mode_str
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            let mode = match normalized.as_str() {
                "pixel" => AppMode::Pixel,
                "voxel" => AppMode::Voxel,
                "lowpoly" => AppMode::LowPoly,
                "character" => AppMode::Character,
                _ => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported mode '{mode_str}'"
                    )));
                }
            };
            history.execute(scene, Command::SetMode(mode))?;
            Ok(json!({ "ok": true, "active_mode": mode.label() }))
        }
        "scene_inspect" | "scene_list_nodes" => Ok(json!({
            "ok": true,
            "export_dir": canonical_export_dir_string(allowed_export_dir),
            "scene": scene_summary_json(scene),
            "palette": palette_summary_json(scene)["colors"]
        })),
        "palette_set_color" => {
            let index = parse_palette_index(args, 0)?;
            let mut color = if let Some(arr) = args.get("rgb").and_then(Value::as_array) {
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(
                        "'rgb' must have 3 integers [r, g, b]".into(),
                    ));
                }
                let parse_ch = |i: usize| -> Result<u8, AiError> {
                    let v = arr[i].as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("'rgb[{i}]' must be an integer 0..=255"))
                    })?;
                    u8::try_from(v).map_err(|_| {
                        AiError::InvalidArguments(format!("'rgb[{i}]' out of range 0..=255"))
                    })
                };
                let (r, g, b) = (parse_ch(0)?, parse_ch(1)?, parse_ch(2)?);
                Rgba8::rgb(r, g, b)
            } else if let Some(hex_raw) = args.get("hex").and_then(Value::as_str) {
                let hex = hex_raw.trim().trim_start_matches('#');
                if hex.len() != 6 && hex.len() != 8 {
                    return Err(AiError::InvalidArguments(
                        "'hex' must be 6 or 8 hex digits '#RRGGBB' or '#RRGGBBAA'".into(),
                    ));
                }
                let r = u8::from_str_radix(&hex[0..2], 16)
                    .map_err(|_| AiError::InvalidArguments("invalid hex red".into()))?;
                let g = u8::from_str_radix(&hex[2..4], 16)
                    .map_err(|_| AiError::InvalidArguments("invalid hex green".into()))?;
                let b = u8::from_str_radix(&hex[4..6], 16)
                    .map_err(|_| AiError::InvalidArguments("invalid hex blue".into()))?;
                let a = if hex.len() == 8 {
                    u8::from_str_radix(&hex[6..8], 16)
                        .map_err(|_| AiError::InvalidArguments("invalid hex alpha".into()))?
                } else {
                    255
                };
                Rgba8::rgba(r, g, b, a)
            } else {
                return Err(AiError::InvalidArguments(
                    "provide either 'rgb': [r,g,b] or 'hex': '#RRGGBB'".into(),
                ));
            };
            if let Some(a_val) = args.get("alpha").and_then(Value::as_u64) {
                color.a = u8::try_from(a_val)
                    .map_err(|_| AiError::InvalidArguments("'alpha' must be 0..=255".into()))?;
            }
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("Color {}", index.get()));
            let mut entry = PaletteEntry::matte(name.clone(), color);
            if let Some(r) = args.get("roughness").and_then(Value::as_f64) {
                let rf = r as f32;
                if rf.is_finite() {
                    entry.roughness = rf.clamp(0.05, 1.0);
                }
            }
            if let Some(m) = args.get("metallic").and_then(Value::as_f64) {
                let mf = m as f32;
                if mf.is_finite() {
                    entry.metallic = mf.clamp(0.0, 1.0);
                }
            }
            if let Some(val) = args.get("emissive").filter(|v| !v.is_null()) {
                let ef = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'emissive' must be a finite number".into())
                })? as f32;
                if !ef.is_finite() || !(0.0..=20.0).contains(&ef) {
                    return Err(AiError::InvalidArguments(
                        "'emissive' must be a finite number in 0.0..=20.0".into(),
                    ));
                }
                entry.emissive = ef;
            }
            if let Some(val) = args.get("transmission").filter(|v| !v.is_null()) {
                let tf = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'transmission' must be a finite number".into())
                })? as f32;
                if !tf.is_finite() || !(0.0..=1.0).contains(&tf) {
                    return Err(AiError::InvalidArguments(
                        "'transmission' must be a finite number in 0.0..=1.0".into(),
                    ));
                }
                entry.transmission = tf;
            }
            if let Some(val) = args.get("ior").filter(|v| !v.is_null()) {
                let ior = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'ior' must be a finite number".into())
                })? as f32;
                if !ior.is_finite() || !(1.0..=2.5).contains(&ior) {
                    return Err(AiError::InvalidArguments(
                        "'ior' must be a finite number in 1.0..=2.5".into(),
                    ));
                }
                entry.ior = ior;
            }
            let out_rough = entry.roughness;
            let out_metal = entry.metallic;
            let out_emissive = entry.emissive;
            let out_trans = entry.transmission;
            let out_ior = entry.ior;
            history.execute(scene, Command::SetPaletteEntry { index, entry })?;
            Ok(json!({
                "ok": true,
                "palette_index": index.get(),
                "name": name,
                "alpha": color.a,
                "hex": format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b),
                "roughness": out_rough,
                "metallic": out_metal,
                "emissive": out_emissive,
                "transmission": out_trans,
                "ior": out_ior
            }))
        }
        "scene_select_node" => {
            let target = match args.get("node_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'node_id' must be integer or null".into())
                    })?;
                    let id = NodeId(raw);
                    if !scene.nodes.contains_key(&id) {
                        return Err(AiError::InvalidArguments(format!(
                            "node {} not found",
                            id.0
                        )));
                    }
                    Some(id)
                }
            };
            history.execute(scene, Command::SelectNode(target))?;
            Ok(json!({ "ok": true, "selected_node_id": target.map(|n| n.0) }))
        }
        "scene_delete_node" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let node_id = NodeId(raw_id);
            history.execute(scene, Command::DeleteNode(node_id))?;
            Ok(json!({ "ok": true, "deleted_node_id": raw_id }))
        }
        "scene_rename_node" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                .trim()
                .to_string();
            if name.is_empty() {
                return Err(AiError::InvalidArguments("'name' cannot be empty".into()));
            }
            history.execute(
                scene,
                Command::RenameNode {
                    node_id: NodeId(raw_id),
                    name: name.clone(),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": raw_id, "name": name }))
        }
        "scene_clear" => {
            let removed = scene.nodes.len();
            history.execute(scene, Command::ClearScene)?;
            Ok(json!({ "ok": true, "removed_nodes": removed }))
        }
        "scene_batch" => {
            const MAX_BATCH_CALLS: usize = 512;
            let calls = args
                .get("calls")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'calls' array".into()))?;
            if calls.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'calls' must contain at least 1 tool call".into(),
                ));
            }
            if calls.len() > MAX_BATCH_CALLS {
                return Err(AiError::BatchLimitExceeded);
            }
            let prev_scene = scene.clone();
            let prev_history = history.clone();
            let mut results = Vec::with_capacity(calls.len());
            let mut disk_side_effects: Vec<String> = Vec::new();
            for (idx, item) in calls.iter().enumerate() {
                let Some(sub_name) = item.get("name").and_then(Value::as_str) else {
                    *scene = prev_scene;
                    *history = prev_history;
                    return Err(AiError::InvalidArguments(format!(
                        "calls[{idx}] missing 'name'"
                    )));
                };
                if sub_name == "scene_batch" {
                    *scene = prev_scene;
                    *history = prev_history;
                    return Err(AiError::InvalidArguments(
                        "nested 'scene_batch' is not allowed".into(),
                    ));
                }
                let raw_args = item.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let sub_args = match resolve_batch_refs(&raw_args, &results) {
                    Ok(v) => v,
                    Err(err) => {
                        *scene = prev_scene;
                        *history = prev_history;
                        let note = if disk_side_effects.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "; note: in-memory scene was rolled back, but prior disk-write calls already committed files: [{}]",
                                disk_side_effects.join(", ")
                            )
                        };
                        return Err(AiError::InvalidArguments(format!(
                            "batch aborted at calls[{idx}] ({sub_name}): {err}{note}"
                        )));
                    }
                };
                match execute_tool_call(sub_name, &sub_args, scene, history, allowed_export_dir) {
                    Ok(val) => {
                        if is_disk_write_tool(sub_name) {
                            if sub_name == "mesh_bake_maps" {
                                if let Some(files) = val.get("files").and_then(Value::as_object) {
                                    for p in files.values().filter_map(Value::as_str) {
                                        disk_side_effects.push(format!("{sub_name}({p})"));
                                    }
                                }
                            } else {
                                let target = val
                                    .get("path")
                                    .or_else(|| val.get("output_path"))
                                    .and_then(Value::as_str)
                                    .unwrap_or(sub_name);
                                disk_side_effects.push(format!("{sub_name}({target})"));
                            }
                        }
                        results.push(val);
                    }
                    Err(err) => {
                        *scene = prev_scene;
                        *history = prev_history;
                        let note = if disk_side_effects.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "; note: in-memory scene was rolled back, but prior disk-write calls already committed files: [{}]",
                                disk_side_effects.join(", ")
                            )
                        };
                        return Err(AiError::InvalidArguments(format!(
                            "batch aborted at calls[{idx}] ({sub_name}): {err}{note}"
                        )));
                    }
                }
            }
            Ok(json!({
                "ok": true,
                "count": results.len(),
                "results": results
            }))
        }
        "scene_create_group" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Group")
                .to_string();
            let mut transform = tessel_core::Transform::default();
            if let Some(pos) = parse_opt_vec3(args, "position")? {
                transform.translation = pos;
            }
            if args.get("rotation_deg").is_some() {
                transform.rotation = parse_rotation_deg(args)?;
            }
            if let Some(sc) = parse_opt_vec3(args, "scale")? {
                transform.scale = sc;
            }
            let parent = args
                .get("parent_node_id")
                .and_then(Value::as_u64)
                .map(NodeId);
            history.execute(
                scene,
                Command::CreateGroupNode {
                    name: name.clone(),
                    transform,
                    parent,
                },
            )?;
            let id = scene.selected_node.ok_or_else(|| {
                AiError::InvalidArguments("group creation produced no node".into())
            })?;
            Ok(json!({
                "ok": true,
                "node_id": id.0,
                "name": name,
                "parent_node_id": parent.map(|p| p.0)
            }))
        }
        "scene_set_node_keyframe" => {
            let parse_entry = |obj: &Value| -> Result<(NodeId, Keyframe), AiError> {
                let node_id = obj
                    .get("node_id")
                    .and_then(Value::as_u64)
                    .map(NodeId)
                    .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
                let time_secs = obj
                    .get("time_secs")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| AiError::InvalidArguments("missing 'time_secs'".into()))?
                    as f32;
                if !time_secs.is_finite() || !(0.0..=600.0).contains(&time_secs) {
                    return Err(AiError::InvalidArguments(
                        "'time_secs' must be finite in 0.0..=600.0".into(),
                    ));
                }
                let rotation = if obj.get("rotation_deg").is_some_and(|v| !v.is_null()) {
                    parse_rotation_deg(obj)?
                } else {
                    glam::Quat::IDENTITY
                };
                let translation = parse_opt_vec3(obj, "translation")?.unwrap_or(glam::Vec3::ZERO);
                let scale = parse_opt_vec3(obj, "scale")?.unwrap_or(glam::Vec3::ONE);
                let interpolation = parse_interpolation_strict(obj)?;
                Ok((
                    node_id,
                    Keyframe {
                        time_secs,
                        translation,
                        rotation,
                        scale,
                        interpolation,
                    },
                ))
            };

            let bulk_entries: Option<Vec<(NodeId, Keyframe)>> =
                if let Some(arr) = args.get("keyframes") {
                    let list = arr.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'keyframes' must be an array".into())
                    })?;
                    if list.is_empty() || list.len() > 2048 {
                        return Err(AiError::InvalidArguments(
                            "'keyframes' must contain between 1 and 2048 entries".into(),
                        ));
                    }
                    let mut parsed = Vec::with_capacity(list.len());
                    for item in list {
                        parsed.push(parse_entry(item)?);
                    }
                    Some(parsed)
                } else {
                    None
                };

            let single_entry = if bulk_entries.is_none() {
                Some(parse_entry(args)?)
            } else {
                None
            };

            let max_time = bulk_entries
                .as_ref()
                .map(|list| list.iter().map(|(_, k)| k.time_secs).fold(2.0f32, f32::max))
                .or_else(|| single_entry.as_ref().map(|(_, k)| k.time_secs.max(2.0)))
                .unwrap_or(2.0);
            let (clip_index, create_cmd) = plan_clip_index_or_create(args, scene, true, max_time)?;

            if let Some(entries) = bulk_entries {
                let count = entries.len();
                let mut cmds =
                    Vec::with_capacity(entries.len() + usize::from(create_cmd.is_some()));
                if let Some(cmd) = create_cmd {
                    cmds.push(cmd);
                }
                cmds.extend(entries.into_iter().map(|(node_id, keyframe)| {
                    Command::SetNodeTransformKeyframe {
                        clip_index,
                        node_id,
                        keyframe,
                    }
                }));
                history.execute(scene, Command::Transaction(cmds))?;
                return Ok(json!({
                    "ok": true,
                    "clip_index": clip_index,
                    "count": count
                }));
            }

            let Some((node_id, keyframe)) = single_entry else {
                return Err(AiError::InvalidArguments("missing keyframe payload".into()));
            };
            let time_secs = keyframe.time_secs;
            let translation = keyframe.translation;
            let scale = keyframe.scale;
            let key_cmd = Command::SetNodeTransformKeyframe {
                clip_index,
                node_id,
                keyframe,
            };
            if let Some(cmd) = create_cmd {
                history.execute(scene, Command::Transaction(vec![cmd, key_cmd]))?;
            } else {
                history.execute(scene, key_cmd)?;
            }
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "node_id": node_id.0,
                "time_secs": time_secs,
                "translation": translation.to_array(),
                "scale": scale.to_array()
            }))
        }
        "scene_remove_node_keyframe" => {
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .filter(|&n| n >= 1)
                .map(NodeId)
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing positive integer 'node_id'".into())
                })?;
            let time_secs = args
                .get("time_secs")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'time_secs'".into()))?
                as f32;
            if !time_secs.is_finite() || !(0.0..=600.0).contains(&time_secs) {
                return Err(AiError::InvalidArguments(
                    "'time_secs' must be finite in 0.0..=600.0".into(),
                ));
            }
            history.execute(
                scene,
                Command::RemoveNodeTransformKeyframe {
                    clip_index,
                    node_id,
                    time_secs,
                },
            )?;
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "node_id": node_id.0,
                "time_secs": time_secs
            }))
        }
        "scene_set_node_transform" | "set_node_transform" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or(scene.selected_node)
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing 'node_id' and no node selected".into())
                })?;
            let mut transform = scene
                .nodes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments(format!("node {} not found", node_id.0)))?
                .transform;
            if let Some(pos) = parse_opt_vec3(args, "position")? {
                transform.translation = pos;
            }
            if args.get("rotation_deg").is_some() {
                transform.rotation = parse_rotation_deg(args)?;
            }
            if let Some(sc) = parse_opt_vec3(args, "scale")? {
                transform.scale = sc;
            }
            let dry_run = parse_opt_bool(args, "dry_run")?;
            if dry_run {
                let parent_mat = scene
                    .nodes
                    .get(&node_id)
                    .and_then(|n| n.parent)
                    .map(|pid| scene.node_world_matrix(pid))
                    .unwrap_or(glam::Mat4::IDENTITY);
                let local_mat = glam::Mat4::from_scale_rotation_translation(
                    transform.scale,
                    transform.rotation,
                    transform.translation,
                );
                let world_mat = parent_mat * local_mat;
                let world_pos = world_mat.transform_point3(glam::Vec3::ZERO);
                let world_up = world_mat
                    .transform_vector3(glam::Vec3::Y)
                    .normalize_or_zero();
                let world_fwd = world_mat
                    .transform_vector3(glam::Vec3::Z)
                    .normalize_or_zero();
                let world_bounds = scene.lowpoly_meshes.get(&node_id).and_then(|m| {
                    if m.vertices.is_empty() {
                        return None;
                    }
                    let mut bmin = glam::Vec3::splat(f32::INFINITY);
                    let mut bmax = glam::Vec3::splat(f32::NEG_INFINITY);
                    for &v in &m.vertices {
                        let wv = world_mat.transform_point3(v);
                        bmin = bmin.min(wv);
                        bmax = bmax.max(wv);
                    }
                    (bmin.is_finite() && bmax.is_finite())
                        .then(|| json!({ "min": bmin.to_array(), "max": bmax.to_array() }))
                });
                return Ok(json!({
                    "ok": true,
                    "dry_run": true,
                    "node_id": node_id.0,
                    "position": transform.translation.to_array(),
                    "scale": transform.scale.to_array(),
                    "world_position": world_pos.to_array(),
                    "world_up_dir": world_up.to_array(),
                    "world_forward_dir": world_fwd.to_array(),
                    "world_bounds": world_bounds
                }));
            }
            history.execute(scene, Command::SetNodeTransform { node_id, transform })?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "position": transform.translation.to_array(),
                "scale": transform.scale.to_array()
            }))
        }
        "scene_set_parent" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let node_id = NodeId(raw_id);
            let parent = args
                .get("parent_node_id")
                .and_then(Value::as_u64)
                .map(NodeId);
            history.execute(scene, Command::SetNodeParent { node_id, parent })?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "parent_node_id": parent.map(|p| p.0)
            }))
        }
        "scene_set_lighting" => {
            let reset = read_opt_bool(args, "reset")?.unwrap_or(false);
            let has_dir = args.get("azimuth_deg").is_some_and(|v| !v.is_null())
                || args.get("elevation_deg").is_some_and(|v| !v.is_null());
            let mut cmds = Vec::new();
            if has_dir {
                let azimuth = match args.get("azimuth_deg") {
                    None | Some(Value::Null) => scene.light_azimuth,
                    Some(v) => {
                        let d = v.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'azimuth_deg' must be a finite number".into(),
                            )
                        })? as f32;
                        if !d.is_finite() {
                            return Err(AiError::InvalidArguments(
                                "'azimuth_deg' must be a finite number".into(),
                            ));
                        }
                        d.to_radians()
                    }
                };
                let elevation = match args.get("elevation_deg") {
                    None | Some(Value::Null) => scene.light_elevation,
                    Some(v) => {
                        let d = v.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'elevation_deg' must be a finite number in 5.0..=85.0".into(),
                            )
                        })? as f32;
                        if !d.is_finite() || !(5.0..=85.0).contains(&d) {
                            return Err(AiError::InvalidArguments(
                                "'elevation_deg' must be a finite number in 5.0..=85.0".into(),
                            ));
                        }
                        d.to_radians()
                    }
                };
                cmds.push(Command::SetLightDirection { azimuth, elevation });
            }

            let has_lighting_fields = reset
                || args.get("shadow_strength").is_some_and(|v| !v.is_null())
                || args.get("key_light_color").is_some_and(|v| !v.is_null())
                || args.get("key_intensity").is_some_and(|v| !v.is_null())
                || args.get("ambient_intensity").is_some_and(|v| !v.is_null())
                || args.get("fill_intensity").is_some_and(|v| !v.is_null())
                || args.get("rim_intensity").is_some_and(|v| !v.is_null());
            if has_lighting_fields {
                let mut lighting = if reset {
                    tessel_core::LightingSettings::default()
                } else {
                    scene.lighting
                };
                if let Some(v) = read_opt_bounded_f32(args, "shadow_strength", 0.0, 1.0)? {
                    lighting.shadow_strength = v;
                }
                if let Some(rgb) = read_opt_rgb(args, "key_light_color", 0.0, 1.0)? {
                    lighting.key_light_color = rgb;
                }
                if let Some(v) = read_opt_bounded_f32(args, "key_intensity", 0.0, 3.0)? {
                    lighting.key_intensity = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "ambient_intensity", 0.0, 2.0)? {
                    lighting.ambient_intensity = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "fill_intensity", 0.0, 2.0)? {
                    lighting.fill_intensity = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "rim_intensity", 0.0, 2.0)? {
                    lighting.rim_intensity = v;
                }
                cmds.push(Command::SetLightingSettings(lighting));
            }

            if cmds.len() == 1 {
                if let Some(c) = cmds.into_iter().next() {
                    history.execute(scene, c)?;
                }
            } else if !cmds.is_empty() {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(json!({
                "ok": true,
                "azimuth_deg": scene.light_azimuth.to_degrees(),
                "elevation_deg": scene.light_elevation.to_degrees(),
                "lighting": scene.lighting
            }))
        }
        "scene_set_environment" => {
            let reset = read_opt_bool(args, "reset")?.unwrap_or(false);
            let mut env = if reset {
                tessel_core::EnvironmentSettings::default()
            } else {
                scene.environment
            };
            if let Some(val) = args.get("preset").filter(|v| !v.is_null()) {
                let p = val
                    .as_str()
                    .ok_or_else(|| AiError::InvalidArguments("'preset' must be a string".into()))?;
                let preset_env = match p {
                    "dark_studio" => tessel_core::EnvironmentSettings::dark_studio(),
                    "neutral_gray" => tessel_core::EnvironmentSettings::neutral_gray(),
                    "washi_paper" => tessel_core::EnvironmentSettings::washi_paper(),
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unsupported environment preset '{other}'; use dark_studio|neutral_gray|washi_paper"
                        )));
                    }
                };
                // Preserve user's explicit grid/shadow toggles while updating palette/sky/pedestal colors
                env.background_color = preset_env.background_color;
                env.sky_horizon_color = preset_env.sky_horizon_color;
                env.sky_zenith_color = preset_env.sky_zenith_color;
                env.grid_color = preset_env.grid_color;
                env.grid_opacity = preset_env.grid_opacity;
                env.ground_shadow_opacity = preset_env.ground_shadow_opacity;
                env.pedestal_color = preset_env.pedestal_color;
            }
            if let Some(rgb) = read_opt_rgb(args, "background_color", 0.0, 1.0)? {
                env.background_color = rgb;
            }
            if let Some(rgb) = read_opt_rgb(args, "sky_horizon_color", 0.0, 1.0)? {
                env.sky_horizon_color = rgb;
            }
            if let Some(rgb) = read_opt_rgb(args, "sky_zenith_color", 0.0, 1.0)? {
                env.sky_zenith_color = rgb;
            }
            if let Some(v) = read_opt_bool(args, "show_ground_shadow")? {
                env.show_ground_shadow = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ground_shadow_opacity", 0.0, 1.0)? {
                env.ground_shadow_opacity = v;
            }
            if let Some(rgb) = read_opt_rgb(args, "pedestal_color", 0.0, 1.0)? {
                env.pedestal_color = rgb;
            }
            history.execute(scene, Command::SetEnvironmentSettings(env))?;
            Ok(json!({
                "ok": true,
                "environment": scene.environment
            }))
        }
        "viewport_set_grid" => {
            let reset = read_opt_bool(args, "reset")?.unwrap_or(false);
            let mut env = scene.environment;
            if reset {
                let def = tessel_core::EnvironmentSettings::default();
                env.show_grid = def.show_grid;
                env.grid_spacing = def.grid_spacing;
                env.grid_opacity = def.grid_opacity;
                env.grid_color = def.grid_color;
                env.show_ground_shadow = def.show_ground_shadow;
                env.ground_shadow_opacity = def.ground_shadow_opacity;
                env.pedestal_color = def.pedestal_color;
            }
            if let Some(v) = read_opt_bool(args, "show_grid")? {
                env.show_grid = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "grid_spacing", 0.1, 10.0)? {
                env.grid_spacing = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "grid_opacity", 0.0, 1.0)? {
                env.grid_opacity = v;
            }
            if let Some(rgb) = read_opt_rgb(args, "grid_color", 0.0, 1.0)? {
                env.grid_color = rgb;
            }
            if let Some(v) = read_opt_bool(args, "show_ground_shadow")? {
                env.show_ground_shadow = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ground_shadow_opacity", 0.0, 1.0)? {
                env.ground_shadow_opacity = v;
            } else if let Some(v) = read_opt_bounded_f32(args, "shadow_opacity", 0.0, 1.0)? {
                env.ground_shadow_opacity = v;
            }
            if let Some(rgb) = read_opt_rgb(args, "pedestal_color", 0.0, 1.0)? {
                env.pedestal_color = rgb;
            }
            history.execute(scene, Command::SetEnvironmentSettings(env))?;
            Ok(json!({
                "ok": true,
                "environment": scene.environment
            }))
        }
        "viewport_set_shading_mode" => {
            let mode_str = args
                .get("mode")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'mode'".into()))?;
            let mode = match mode_str.to_ascii_lowercase().as_str() {
                "pbr" => tessel_core::ViewportShadingMode::Pbr,
                "npr_sumie" | "npr" | "sumie" => tessel_core::ViewportShadingMode::NprSumie,
                "silhouette_check" | "silhouette" => {
                    tessel_core::ViewportShadingMode::SilhouetteCheck
                }
                "luminance_value_check" | "luminance" => {
                    tessel_core::ViewportShadingMode::LuminanceValueCheck
                }
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unknown shading mode '{other}', expected pbr|npr_sumie|silhouette_check|luminance_value_check"
                    )))
                }
            };
            history.execute(scene, Command::SetShadingMode(mode))?;
            Ok(json!({ "ok": true, "shading_mode": mode }))
        }
        "scene_duplicate_node" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no node found".into()))?;
            let name = args.get("name").and_then(Value::as_str).map(str::to_string);
            let pos_override = parse_opt_vec3(args, "position")?;
            let rot_override = if args.get("rotation_deg").is_some() {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let scale_override = parse_opt_vec3(args, "scale")?;
            let has_transform =
                pos_override.is_some() || rot_override.is_some() || scale_override.is_some();

            if has_transform {
                let mut transform = scene
                    .nodes
                    .get(&node_id)
                    .ok_or_else(|| {
                        AiError::InvalidArguments(format!("node {} not found", node_id.0))
                    })?
                    .transform;
                if let Some(p) = pos_override {
                    transform.translation = p;
                } else {
                    transform.translation += glam::Vec3::new(0.5, 0.0, 0.0);
                }
                if let Some(r) = rot_override {
                    transform.rotation = r;
                }
                if let Some(s) = scale_override {
                    transform.scale = s;
                }
                history.execute(scene, Command::DuplicateNode { node_id, name })?;
                let new_id = scene.selected_node.ok_or_else(|| {
                    AiError::InvalidArguments("duplicate produced no node".into())
                })?;
                history.execute(
                    scene,
                    Command::SetNodeTransform {
                        node_id: new_id,
                        transform,
                    },
                )?;
                Ok(json!({ "ok": true, "node_id": new_id.0 }))
            } else {
                history.execute(scene, Command::DuplicateNode { node_id, name })?;
                let new_id = scene.selected_node.ok_or_else(|| {
                    AiError::InvalidArguments("duplicate produced no node".into())
                })?;
                Ok(json!({ "ok": true, "node_id": new_id.0 }))
            }
        }
        "scene_set_node_visibility" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let visible = args
                .get("visible")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'visible'".into()))?;
            history.execute(scene, Command::SetNodeVisibility { node_id, visible })?;
            Ok(json!({ "ok": true, "node_id": node_id.0, "visible": visible }))
        }
        "history_undo" => {
            history.undo(scene)?;
            Ok(json!({ "ok": true, "undo_remaining": history.undo_len() }))
        }
        "history_redo" => {
            history.redo(scene)?;
            Ok(json!({ "ok": true, "redo_remaining": history.redo_len() }))
        }
        "scene_set_node_metadata" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let node_id = NodeId(raw_id);
            if !scene.nodes.contains_key(&node_id) {
                return Err(AiError::InvalidArguments(format!(
                    "node {} not found",
                    node_id.0
                )));
            }
            let mut cmds = Vec::new();
            match args.get("extras") {
                None | Some(Value::Null) => {}
                Some(Value::Object(obj)) => {
                    if obj.len() > 64 {
                        return Err(AiError::InvalidArguments(
                            "'extras' must contain at most 64 keys".into(),
                        ));
                    }
                    let mut map = std::collections::BTreeMap::new();
                    for (k, v) in obj {
                        let s = v.as_str().ok_or_else(|| {
                            AiError::InvalidArguments(format!("extras['{k}'] must be a string"))
                        })?;
                        map.insert(k.clone(), s.to_string());
                    }
                    cmds.push(Command::SetNodeExtras {
                        node_id,
                        extras: map,
                    });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'extras' must be a JSON object of string values".into(),
                    ));
                }
            }
            match args.get("collision_shape") {
                None | Some(Value::Null) => {}
                Some(Value::String(shape)) => {
                    let hull = match shape.as_str() {
                        "none" => None,
                        "box" => {
                            let he = parse_opt_vec3(args, "half_extents")?
                                .unwrap_or(glam::Vec3::splat(0.5));
                            if !he.is_finite() || he.x <= 0.0 || he.y <= 0.0 || he.z <= 0.0 {
                                return Err(AiError::InvalidArguments(
                                    "'half_extents' must have finite components > 0".into(),
                                ));
                            }
                            Some(tessel_core::CollisionHull::Box {
                                half_extents: he.to_array(),
                                offset: [0.0, 0.0, 0.0],
                            })
                        }
                        "capsule" => {
                            let radius = parse_opt_f32_finite(args, "radius", 0.35)?;
                            let height = parse_opt_f32_finite(args, "height", 1.8)?;
                            if radius <= 0.0 || height <= 0.0 {
                                return Err(AiError::InvalidArguments(
                                    "'radius' and 'height' must be > 0".into(),
                                ));
                            }
                            Some(tessel_core::CollisionHull::Capsule {
                                radius,
                                height,
                                offset: [0.0, 0.0, 0.0],
                            })
                        }
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unsupported collision_shape '{other}'"
                            )))
                        }
                    };
                    cmds.push(Command::SetCollisionHull { node_id, hull });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'collision_shape' must be a string".into(),
                    ));
                }
            }
            if cmds.len() == 1 {
                if let Some(c) = cmds.into_iter().next() {
                    history.execute(scene, c)?;
                }
            } else if !cmds.is_empty() {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "scene_set_lookdev" => {
            let mut cmds = Vec::new();
            match args.get("preset") {
                None | Some(Value::Null) => {}
                Some(Value::String(p)) => {
                    let preset = match p.as_str() {
                        "daylight" => tessel_core::LookDevPreset::Daylight,
                        "night" => tessel_core::LookDevPreset::Night,
                        "indoor" => tessel_core::LookDevPreset::Indoor,
                        "sunset" => tessel_core::LookDevPreset::Sunset,
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unsupported lookdev preset '{other}'"
                            )))
                        }
                    };
                    cmds.push(Command::SetLookDevPreset { preset });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'preset' must be a string".into(),
                    ));
                }
            }
            match args.get("bookmark_name") {
                None | Some(Value::Null) => {}
                Some(Value::String(raw_name)) => {
                    let bname = raw_name.trim();
                    if bname.is_empty() {
                        return Err(AiError::InvalidArguments(
                            "'bookmark_name' must not be empty".into(),
                        ));
                    }
                    let target = parse_opt_vec3(args, "target")?.unwrap_or(glam::Vec3::ZERO);
                    let yaw = parse_opt_f32_finite(args, "yaw", 0.6)?;
                    let pitch = parse_opt_f32_finite(args, "pitch", 0.35)?;
                    let distance = parse_opt_f32_finite(args, "distance", 3.5)?.max(0.25);
                    cmds.push(Command::SaveCameraBookmark {
                        bookmark: tessel_core::CameraBookmark {
                            name: bname.to_string(),
                            target: target.to_array(),
                            yaw,
                            pitch,
                            distance,
                        },
                    });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'bookmark_name' must be a string".into(),
                    ));
                }
            }
            if args.get("hatching_strength").is_some()
                || args.get("bloom_strength").is_some()
                || args.get("msaa_samples").is_some()
            {
                let mut params = scene.npr_look;
                if args.get("hatching_strength").is_some() {
                    params.hatching_strength =
                        parse_opt_f32_finite(args, "hatching_strength", params.hatching_strength)?
                            .clamp(0.0, 1.0);
                }
                if args.get("bloom_strength").is_some() {
                    params.bloom_strength =
                        parse_opt_f32_finite(args, "bloom_strength", params.bloom_strength)?
                            .clamp(0.0, 2.0);
                }
                if args.get("msaa_samples").is_some() {
                    let s = parse_opt_u32(args, "msaa_samples", params.msaa_samples)?;
                    if s != 1 && s != 4 {
                        return Err(AiError::InvalidArguments(
                            "'msaa_samples' must be 1 or 4".into(),
                        ));
                    }
                    params.msaa_samples = s;
                }
                cmds.push(Command::SetNprLookParams { params });
            }
            if cmds.len() == 1 {
                if let Some(c) = cmds.into_iter().next() {
                    history.execute(scene, c)?;
                }
            } else if !cmds.is_empty() {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(
                json!({ "ok": true, "lookdev_preset": scene.lookdev_preset, "bookmarks": scene.camera_bookmarks.len() }),
            )
        }
        "scene_set_post_process" => {
            let mut settings = scene.post_process;
            if let Some(v) = read_opt_bool(args, "bloom_enabled")? {
                settings.bloom_enabled = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "bloom_threshold", 0.0, 10.0)? {
                settings.bloom_threshold = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "bloom_intensity", 0.0, 4.0)? {
                settings.bloom_intensity = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "bloom_radius", 0.25, 4.0)? {
                settings.bloom_radius = v;
            }
            if let Some(v) = read_opt_bool(args, "allow_post_process_in_npr")? {
                settings.allow_post_process_in_npr = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "exposure", 0.05, 8.0)? {
                settings.exposure = v;
            }
            if let Some(v) = read_opt_bool(args, "aces_enabled")? {
                settings.aces_enabled = v;
            }
            if let Some(v) = read_opt_bool(args, "fog_enabled")? {
                settings.fog_enabled = v;
            }
            if let Some(col) = read_opt_rgb(args, "fog_color", 0.0, 1.0)? {
                settings.fog_color = col;
            }
            if let Some(v) = read_opt_bounded_f32(args, "fog_density", 0.0, 1.0)? {
                settings.fog_density = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "fog_start", 0.0, 5000.0)? {
                settings.fog_start = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "fog_height_falloff", 0.0, 5.0)? {
                settings.fog_height_falloff = v;
            }
            history.execute(scene, Command::SetPostProcess(settings))?;
            Ok(json!({
                "ok": true,
                "post_process": scene.post_process
            }))
        }
        "scene_set_sumie_settings" => {
            let reset = read_opt_bool(args, "reset")?.unwrap_or(false);
            let mut settings = if reset {
                tessel_core::SumieSettings::default()
            } else {
                scene.sumie
            };
            if let Some(v) = read_opt_bounded_f32(args, "outline_width", 0.0, 0.06)? {
                settings.outline_width = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "paper_grain", 0.0, 0.25)? {
                settings.paper_grain = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "paper_grain_scale", 2.0, 120.0)? {
                settings.paper_grain_scale = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ink_rim_strength", 0.0, 1.0)? {
                settings.ink_rim_strength = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ink_rim_power", 0.5, 8.0)? {
                settings.ink_rim_power = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "specular_strength", 0.0, 0.6)? {
                settings.specular_strength = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "outline_distance_scale", 0.0, 0.5)? {
                settings.outline_distance_scale = v;
            }
            if let Some(val) = args.get("band_thresholds").filter(|v| !v.is_null()) {
                let arr = val.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(
                        "'band_thresholds' must be [low, high] in 0.0..=1.0".into(),
                    )
                })?;
                if arr.len() != 2 {
                    return Err(AiError::InvalidArguments(
                        "'band_thresholds' must have 2 numbers [low, high]".into(),
                    ));
                }
                let lo = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'band_thresholds[0]' must be a finite number".into())
                })? as f32;
                let hi = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'band_thresholds[1]' must be a finite number".into())
                })? as f32;
                if !lo.is_finite()
                    || !hi.is_finite()
                    || !(0.0..=1.0).contains(&lo)
                    || !(0.0..=1.0).contains(&hi)
                    || lo > hi
                {
                    return Err(AiError::InvalidArguments(
                        "'band_thresholds' must be ascending finite numbers [low, high] in 0.0..=1.0"
                            .into(),
                    ));
                }
                settings.band_thresholds = [lo, hi];
            }
            if let Some(col) = read_opt_rgb(args, "ink_color", 0.0, 1.0)? {
                settings.ink_color = col;
            }
            history.execute(scene, Command::SetSumieSettings(settings))?;
            Ok(json!({
                "ok": true,
                "sumie": scene.sumie
            }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

fn read_opt_bool(args: &Value, key: &str) -> Result<Option<bool>, AiError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{key}' must be a boolean"
        ))),
    }
}

fn read_opt_bounded_f32(
    args: &Value,
    key: &str,
    min: f32,
    max: f32,
) -> Result<Option<f32>, AiError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{key}' must be a finite number"))
            })? as f32;
            if !n.is_finite() || !(min..=max).contains(&n) {
                return Err(AiError::InvalidArguments(format!(
                    "'{key}' must be a finite number in {min}..={max}"
                )));
            }
            Ok(Some(n))
        }
    }
}

fn read_opt_rgb(args: &Value, key: &str, min: f32, max: f32) -> Result<Option<[f32; 3]>, AiError> {
    let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let arr = val.as_array().ok_or_else(|| {
        AiError::InvalidArguments(format!("'{key}' must be [r, g, b] in {min}..={max}"))
    })?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(format!(
            "'{key}' must have 3 numbers [r, g, b]"
        )));
    }
    let mut col = [0.0f32; 3];
    for (i, item) in arr.iter().enumerate() {
        let c = item.as_f64().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{key}' entries must be finite numbers"))
        })? as f32;
        if !c.is_finite() || !(min..=max).contains(&c) {
            return Err(AiError::InvalidArguments(format!(
                "'{key}' entries must be in {min}..={max}"
            )));
        }
        col[i] = c;
    }
    Ok(Some(col))
}
