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

use super::CharacterTranslateCtx;
use crate::error::AiError;
use crate::translator::helpers::*;
use crate::translator::{execute_tool_call, palette_summary_json, scene_summary_json};

pub(super) fn execute(
    name: &str,
    args: &Value,
    ctx: &mut CharacterTranslateCtx<'_>,
) -> Result<Value, AiError> {
    let CharacterTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        active_workspace,
        target_group: _,
    } = ctx;
    let scene = &mut **scene;
    let history = &mut **history;
    let allowed_export_dir: &Path = allowed_export_dir;
    let active_workspace = *active_workspace;
    let is_ws = active_workspace.is_some();
    match name {
        "character_create_clip" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            let duration_secs = parse_opt_f32_finite(args, "duration_secs", 2.0)?;
            if !(0.05..=600.0).contains(&duration_secs) {
                return Err(AiError::InvalidArguments(
                    "'duration_secs' must be finite in 0.05..=600.0".into(),
                ));
            }
            let activate = parse_opt_bool_default(args, "activate", true)?;
            let overwrite = parse_opt_bool_default(args, "overwrite", false)?;
            if !overwrite
                && scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.animations.iter().any(|c| c.name == name))
            {
                return Err(AiError::InvalidArguments(format!(
                    "animation clip '{name}' already exists; pass overwrite=true to replace it"
                )));
            }
            if scene.character_rig.is_none() {
                history.execute(
                    scene,
                    Command::AddAnimationClip {
                        name: name.clone(),
                        duration_secs,
                    },
                )?;
            } else {
                let clip = tessel_core::AnimationClip::new_empty(name.clone(), duration_secs);
                history.execute(scene, Command::UpsertAnimationClip { clip, activate })?;
            }
            let (clip_index, stored_duration) = scene
                .character_rig
                .as_ref()
                .and_then(|r| {
                    r.animations
                        .iter()
                        .enumerate()
                        .find(|(_, c)| c.name == name)
                        .map(|(i, c)| (i, c.duration_secs))
                })
                .unwrap_or((0, duration_secs));
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "name": name,
                "duration_secs": stored_duration
            }))
        }
        "character_update_clip" => {
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let name = match parse_opt_str(args, "name")? {
                None => None,
                Some(s) => {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        return Err(AiError::InvalidArguments("'name' must not be empty".into()));
                    }
                    Some(trimmed.to_string())
                }
            };
            let duration_secs = match args.get("duration_secs") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let d = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'duration_secs' must be a number".into())
                    })? as f32;
                    if !d.is_finite() || !(0.05..=600.0).contains(&d) {
                        return Err(AiError::InvalidArguments(
                            "'duration_secs' must be finite in 0.05..=600.0".into(),
                        ));
                    }
                    Some(d)
                }
            };
            if name.is_none() && duration_secs.is_none() {
                return Err(AiError::InvalidArguments(
                    "character_update_clip requires 'name' and/or 'duration_secs'".into(),
                ));
            }
            history.execute(
                scene,
                Command::UpdateAnimationClipMeta {
                    clip_index,
                    name,
                    duration_secs,
                },
            )?;
            let updated = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.animations.get(clip_index));
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "name": updated.map(|c| c.name.as_str()),
                "duration_secs": updated.map(|c| c.duration_secs)
            }))
        }
        "character_set_clip_layer" => {
            if parse_opt_bool_default(args, "clear", false)? {
                history.execute(scene, Command::SetClipLayers { layers: Vec::new() })?;
                return Ok(json!({ "ok": true, "layers": 0 }));
            }
            let bone_prefix = parse_opt_str(args, "bone_prefix")?
                .unwrap_or("")
                .to_string();
            let explicit_blend_mode = match parse_opt_str(args, "blend_mode")? {
                None => None,
                Some("override") => Some(tessel_core::ClipLayerBlendMode::Override),
                Some("additive") => Some(tessel_core::ClipLayerBlendMode::Additive),
                Some(other) => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported blend_mode '{other}'; use 'override' or 'additive'"
                    )));
                }
            };
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
            let opt_clip_index = if args.get("clip_index").is_some_and(|v| !v.is_null())
                || args.get("clip_name").is_some_and(|v| !v.is_null())
            {
                let idx = resolve_clip_index_readonly(args, scene)?;
                if idx >= rig.animations.len() {
                    return Err(AiError::InvalidArguments("clip_index out of range".into()));
                }
                Some(idx)
            } else {
                None
            };
            if parse_opt_bool_default(args, "remove", false)? {
                let mut layers = rig.clip_layers.clone();
                let before = layers.len();
                layers.retain(|l| {
                    let prefix_match = l.bone_prefix == bone_prefix;
                    let clip_match = opt_clip_index.is_none_or(|idx| l.clip_index == idx);
                    let mode_match = explicit_blend_mode.is_none_or(|m| l.blend_mode == m);
                    !(prefix_match && clip_match && mode_match)
                });
                let removed = before - layers.len();
                let remaining = layers.len();
                history.execute(scene, Command::SetClipLayers { layers })?;
                return Ok(json!({
                    "ok": true,
                    "removed": removed,
                    "layers": remaining
                }));
            }
            let time_offset = parse_opt_f32_finite(args, "time_offset", 0.0)?;
            let blend_mode =
                explicit_blend_mode.unwrap_or(tessel_core::ClipLayerBlendMode::Override);
            let weight = parse_opt_f32_finite(args, "weight", 1.0)?;
            if !(0.0..=1.0).contains(&weight) {
                return Err(AiError::InvalidArguments(
                    "'weight' must be in 0.0..=1.0".into(),
                ));
            }
            let clip_index = opt_clip_index.ok_or_else(|| {
                AiError::InvalidArguments("missing 'clip_name' or 'clip_index'".into())
            })?;
            let mut layers = rig.clip_layers.clone();
            let existing_pos = layers.iter().position(|l| {
                l.bone_prefix == bone_prefix
                    && l.blend_mode == blend_mode
                    && (blend_mode == tessel_core::ClipLayerBlendMode::Override
                        || l.clip_index == clip_index)
            });
            if let Some(pos) = existing_pos {
                layers[pos].clip_index = clip_index;
                layers[pos].time_offset = time_offset;
                layers[pos].blend_mode = blend_mode;
                layers[pos].weight = weight;
            } else {
                layers.push(tessel_core::ClipLayer {
                    clip_index,
                    bone_prefix: bone_prefix.clone(),
                    time_offset,
                    blend_mode,
                    weight,
                });
            }
            let count = layers.len();
            history.execute(scene, Command::SetClipLayers { layers })?;
            Ok(json!({
                "ok": true,
                "bone_prefix": bone_prefix,
                "clip_index": clip_index,
                "blend_mode": blend_mode,
                "weight": weight,
                "layers": count
            }))
        }
        "character_bake_clip_layers" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            let fps = parse_opt_f32_finite(args, "fps", 24.0)?;
            if !(1.0..=120.0).contains(&fps) {
                return Err(AiError::InvalidArguments(
                    "'fps' must be in 1.0..=120.0".into(),
                ));
            }
            let duration_override = match args.get("duration_secs") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let d = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'duration_secs' must be a number".into())
                    })? as f32;
                    if !d.is_finite() || !(0.05..=600.0).contains(&d) {
                        return Err(AiError::InvalidArguments(
                            "'duration_secs' must be in 0.05..=600.0".into(),
                        ));
                    }
                    Some(d)
                }
            };
            let clamp_floor_y = match args.get("floor_y") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let fy = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'floor_y' must be a number".into())
                    })? as f32;
                    if !fy.is_finite() {
                        return Err(AiError::InvalidArguments("'floor_y' must be finite".into()));
                    }
                    Some(fy)
                }
            };
            let activate = parse_opt_bool_default(args, "activate", true)?;
            let clear_layers = parse_opt_bool_default(args, "clear_layers", false)?;
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
            let bounds = tessel_core::SkinnedBoundsCache::from_scene(scene, rig);
            let baked = rig
                .bake_clip_layers_with_bounds(
                    name.clone(),
                    fps,
                    duration_override,
                    clamp_floor_y,
                    bounds.as_ref(),
                )
                .ok_or_else(|| {
                    AiError::InvalidArguments("rig has no bones or animations to bake".into())
                })?;
            let duration_secs = baked.duration_secs;
            let channels = baked.channels.len();
            let visibility_tracks = baked.visibility_tracks.len();
            let mut cmds = vec![Command::UpsertAnimationClip {
                clip: baked,
                activate,
            }];
            if clear_layers {
                cmds.push(Command::SetClipLayers { layers: Vec::new() });
            }
            history.execute(scene, Command::Transaction(cmds))?;
            let clip_index = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.animations.iter().position(|c| c.name == name))
                .unwrap_or(0);
            Ok(json!({
                "ok": true,
                "name": name,
                "clip_index": clip_index,
                "duration_secs": duration_secs,
                "channels": channels,
                "visibility_tracks": visibility_tracks
            }))
        }
        "character_set_clip_stepped_fps" => {
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
            let mut clip =
                rig.animations.get(clip_index).cloned().ok_or_else(|| {
                    AiError::InvalidArguments(format!("clip {clip_index} not found"))
                })?;
            let stepped_fps = match args.get("stepped_fps") {
                Some(Value::Null) => None,
                Some(v) => {
                    let f = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'stepped_fps' must be a number or null".into())
                    })? as f32;
                    if !f.is_finite() || !(1.0..=60.0).contains(&f) {
                        return Err(AiError::InvalidArguments(
                            "'stepped_fps' must be finite in 1.0..=60.0".into(),
                        ));
                    }
                    Some(f)
                }
                None => clip.stepped_fps,
            };
            let bake_stepped = parse_opt_bool_default(args, "bake_stepped", false)?;
            clip.stepped_fps = stepped_fps;
            if bake_stepped {
                let fps = stepped_fps.unwrap_or(12.0);
                clip = clip.bake_stepped(fps);
            }
            let persisted_stepped_fps = clip.stepped_fps;
            let clip_name = clip.name.clone();
            history.execute(
                scene,
                Command::ReplaceAnimationClip {
                    clip_index,
                    clip,
                    activate: false,
                },
            )?;
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "clip_name": clip_name,
                "stepped_fps": persisted_stepped_fps,
                "baked": bake_stepped
            }))
        }
        "character_set_parent_switch_keyframe" => {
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
            let bone_id = match args.get("bone_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'bone_id' must be integer or null".into())
                    })?;
                    Some(BoneId(u32::try_from(raw).map_err(|_| {
                        AiError::InvalidArguments("bone_id overflow".into())
                    })?))
                }
            };
            let position = parse_opt_vec3(args, "position")?.unwrap_or(glam::Vec3::ZERO);
            let rotation = if args.get("rotation_deg").is_some_and(|v| !v.is_null()) {
                parse_rotation_deg(args)?
            } else {
                glam::Quat::IDENTITY
            };
            let (clip_index, create_cmd) =
                plan_clip_index_or_create(args, scene, true, time_secs.max(1.0))?;
            let key = tessel_core::ParentSwitchKey {
                time_secs,
                bone_id,
                position,
                rotation,
            };
            let key_cmd = Command::SetParentSwitchKeyframe {
                clip_index,
                node_id,
                key,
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
                "bone_id": bone_id.map(|b| b.0),
                "detached": bone_id.is_none()
            }))
        }
        "character_remove_parent_switch_keyframe" => {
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
                Command::RemoveParentSwitchKeyframe {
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
        "character_set_visibility_keyframe" => {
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
            let visible = args
                .get("visible")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'visible'".into()))?;
            let (clip_index, create_cmd) =
                plan_clip_index_or_create(args, scene, true, time_secs.max(1.0))?;
            let key_cmd = Command::SetVisibilityKeyframe {
                clip_index,
                node_id,
                time_secs,
                visible,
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
                "visible": visible
            }))
        }
        "character_remove_visibility_keyframe" => {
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
                Command::RemoveVisibilityKeyframe {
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
        "character_set_keyframe" => {
            let parse_kf_entry = |obj: &Value| -> Result<(BoneId, Keyframe), AiError> {
                let bone_id = parse_bone_id(obj, "bone_id")?;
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
                let rotation = parse_rotation_deg(obj)?;
                let translation = parse_opt_vec3(obj, "translation")?.unwrap_or(glam::Vec3::ZERO);
                let scale = parse_opt_vec3(obj, "scale")?.unwrap_or(glam::Vec3::ONE);
                let interpolation = parse_interpolation_strict(obj)?;
                Ok((
                    bone_id,
                    Keyframe {
                        time_secs,
                        translation,
                        rotation,
                        scale,
                        interpolation,
                    },
                ))
            };

            let bulk_entries: Option<Vec<(BoneId, Keyframe)>> =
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
                        parsed.push(parse_kf_entry(item)?);
                    }
                    Some(parsed)
                } else {
                    None
                };

            let single_entry = if bulk_entries.is_none() {
                Some(parse_kf_entry(args)?)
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
                cmds.extend(entries.into_iter().map(|(bone_id, keyframe)| {
                    Command::SetAnimationKeyframe {
                        clip_index,
                        bone_id,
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

            let Some((bone_id, keyframe)) = single_entry else {
                return Err(AiError::InvalidArguments("missing keyframe payload".into()));
            };
            let time_secs = keyframe.time_secs;
            let translation = keyframe.translation;
            let scale = keyframe.scale;
            let key_cmd = Command::SetAnimationKeyframe {
                clip_index,
                bone_id,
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
                "bone_id": bone_id.0,
                "time_secs": time_secs,
                "translation": translation.to_array(),
                "scale": scale.to_array()
            }))
        }
        "character_snapshot_pose_to_keyframe" => {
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
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
            let filter_ids: Option<Vec<BoneId>> = match args.get("bone_ids") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'bone_ids' must be an array".into())
                    })?;
                    let mut out = Vec::with_capacity(arr.len());
                    for item in arr {
                        let raw = item.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments("'bone_ids' must contain integers".into())
                        })?;
                        out.push(BoneId(u32::try_from(raw).map_err(|_| {
                            AiError::InvalidArguments("bone_id overflow".into())
                        })?));
                    }
                    Some(out)
                }
            };
            let interpolation = parse_interpolation_strict(args)?;
            let (clip_index, create_cmd) =
                plan_clip_index_or_create(args, scene, true, time_secs.max(1.0))?;
            let key_cmds: Vec<Command> = rig
                .bones
                .iter()
                .filter(|b| filter_ids.as_ref().is_none_or(|list| list.contains(&b.id)))
                .map(|b| {
                    let rot_delta = tessel_core::safe_quat_normalize(
                        b.rest_local.rotation.inverse() * b.pose_local.rotation,
                    );
                    let trans_delta = b.pose_local.translation - b.rest_local.translation;
                    let rs = b.rest_local.scale;
                    let ps = b.pose_local.scale;
                    let scale_delta = glam::Vec3::new(
                        if rs.x.abs() > 1e-6 { ps.x / rs.x } else { ps.x },
                        if rs.y.abs() > 1e-6 { ps.y / rs.y } else { ps.y },
                        if rs.z.abs() > 1e-6 { ps.z / rs.z } else { ps.z },
                    );
                    Command::SetAnimationKeyframe {
                        clip_index,
                        bone_id: b.id,
                        keyframe: Keyframe {
                            time_secs,
                            translation: trans_delta,
                            rotation: rot_delta,
                            scale: scale_delta,
                            interpolation,
                        },
                    }
                })
                .collect();
            let keyframed_bones = key_cmds.len();
            if keyframed_bones == 0 {
                return Err(AiError::InvalidArguments(
                    "no matching bones found to snapshot".into(),
                ));
            }
            let mut cmds = Vec::with_capacity(key_cmds.len() + usize::from(create_cmd.is_some()));
            if let Some(cmd) = create_cmd {
                cmds.push(cmd);
            }
            cmds.extend(key_cmds);
            history.execute(scene, Command::Transaction(cmds))?;
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "time_secs": time_secs,
                "keyframed_bones": keyframed_bones
            }))
        }
        "character_set_morph_weight" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .filter(|&n| n >= 1)
                .map(NodeId)
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing positive integer 'node_id'".into())
                })?;
            let target = args
                .get("target")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'target'".into()))?;
            if target.trim().is_empty() {
                return Err(AiError::InvalidArguments(
                    "'target' must not be empty".into(),
                ));
            }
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
            let weight = args
                .get("weight")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'weight'".into()))?
                as f32;
            if !weight.is_finite() || !(0.0..=1.0).contains(&weight) {
                return Err(AiError::InvalidArguments(
                    "'weight' must be finite in 0.0..=1.0".into(),
                ));
            }
            let (clip_index, create_cmd) =
                plan_clip_index_or_create(args, scene, true, time_secs.max(2.0))?;
            let key_cmd = Command::SetMorphWeightKeyframe {
                clip_index,
                node_id,
                target: target.to_string(),
                time_secs,
                weight,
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
                "target": target,
                "time_secs": time_secs,
                "weight": weight
            }))
        }
        "character_remove_morph_weight" => {
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .filter(|&n| n >= 1)
                .map(NodeId)
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing positive integer 'node_id'".into())
                })?;
            let target = args
                .get("target")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'target'".into()))?;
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
                Command::RemoveMorphWeightKeyframe {
                    clip_index,
                    node_id,
                    target: target.to_string(),
                    time_secs,
                },
            )?;
            Ok(json!({ "ok": true, "clip_index": clip_index }))
        }
        "character_inspect_clip" => {
            let clip_index = resolve_clip_index(args, scene, history, false)?;
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            let clip = rig
                .animations
                .get(clip_index)
                .ok_or_else(|| AiError::InvalidArguments("clip_index out of range".into()))?;
            let channels: Vec<Value> = clip
                .channels
                .iter()
                .map(|ch| {
                    let keys: Vec<Value> = ch
                        .keyframes
                        .iter()
                        .map(|k| {
                            json!({
                                "time_secs": k.time_secs,
                                "translation": k.translation.to_array(),
                                "rotation_quat": k.rotation.to_array(),
                                "rotation_deg": quat_to_degrees(k.rotation),
                                "scale": k.scale.to_array(),
                                "interpolation": k.interpolation,
                            })
                        })
                        .collect();
                    json!({ "bone_id": ch.bone_id.0, "keyframes": keys })
                })
                .collect();
            let morph_tracks: Vec<Value> = clip
                .morph_tracks
                .iter()
                .map(|t| {
                    json!({
                        "node_id": t.node.0,
                        "target": t.target,
                        "keys": t.keys.iter().map(|k| json!({ "time_secs": k.time_secs, "weight": k.weight })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let visibility_tracks: Vec<Value> = clip
                .visibility_tracks
                .iter()
                .map(|t| {
                    json!({
                        "node_id": t.node.0,
                        "keys": t.keys.iter().map(|k| json!({ "time_secs": k.time_secs, "visible": k.visible })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let parent_switch_tracks: Vec<Value> = clip
                .parent_switch_tracks
                .iter()
                .map(|t| {
                    json!({
                        "node_id": t.node.0,
                        "keys": t.keys.iter().map(|k| json!({
                            "time_secs": k.time_secs,
                            "bone_id": k.bone_id.map(|b| b.0),
                            "position": k.position.to_array(),
                            "rotation_deg": quat_to_degrees(k.rotation),
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let node_transform_tracks: Vec<Value> = clip
                .node_transform_tracks
                .iter()
                .map(|t| {
                    json!({
                        "node_id": t.node.0,
                        "keyframes": t.keyframes.iter().map(|k| json!({
                            "time_secs": k.time_secs,
                            "translation": k.translation.to_array(),
                            "rotation_deg": quat_to_degrees(k.rotation),
                            "scale": k.scale.to_array(),
                            "interpolation": k.interpolation,
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let events: Vec<Value> = clip
                .events
                .iter()
                .map(|e| json!({ "time_secs": e.time_secs, "name": e.name, "payload": e.payload }))
                .collect();
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "name": clip.name,
                "duration_secs": clip.duration_secs,
                "stepped_fps": clip.stepped_fps,
                "is_active": rig.active_animation == clip_index,
                "channels": channels,
                "morph_tracks": morph_tracks,
                "visibility_tracks": visibility_tracks,
                "parent_switch_tracks": parent_switch_tracks,
                "node_transform_tracks": node_transform_tracks,
                "events": events,
            }))
        }
        "character_sample_pose" => {
            let clip_index = resolve_clip_index(args, scene, history, false)?;
            let time_secs = args
                .get("time_secs")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'time_secs'".into()))?
                as f32;
            if !time_secs.is_finite() || time_secs < 0.0 {
                return Err(AiError::InvalidArguments(
                    "'time_secs' must be a finite number >= 0".into(),
                ));
            }
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            let sampled = rig
                .sample_clip_pose(clip_index, time_secs)
                .ok_or_else(|| AiError::InvalidArguments("clip_index out of range".into()))?;
            let bones: Vec<Value> = sampled
                .iter()
                .map(|s| {
                    let name = rig
                        .bone(s.bone_id)
                        .map(|b| b.name.clone())
                        .unwrap_or_default();
                    json!({
                        "bone_id": s.bone_id.0,
                        "name": name,
                        "world_position": s.world_position.to_array(),
                        "local_rotation_deg": quat_to_degrees(s.local_rotation),
                    })
                })
                .collect();
            Ok(
                json!({ "ok": true, "clip_index": clip_index, "time_secs": time_secs, "bones": bones }),
            )
        }
        "character_get_live_pose" => {
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            let filter_ids: Option<std::collections::BTreeSet<BoneId>> = match args
                .get("bone_ids")
                .filter(|v| !v.is_null())
            {
                None => None,
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'bone_ids' must be an array of integers".into())
                    })?;
                    let mut set = std::collections::BTreeSet::new();
                    for item in arr {
                        let raw = item
                            .as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .ok_or_else(|| {
                                AiError::InvalidArguments("invalid bone_id in 'bone_ids'".into())
                            })?;
                        set.insert(BoneId(raw));
                    }
                    Some(set)
                }
            };
            let filter_names: Option<std::collections::BTreeSet<String>> = match args
                .get("bone_names")
                .filter(|v| !v.is_null())
            {
                None => None,
                Some(v) => {
                    let arr = v.as_array().ok_or_else(|| {
                        AiError::InvalidArguments("'bone_names' must be an array of strings".into())
                    })?;
                    let mut set = std::collections::BTreeSet::new();
                    for item in arr {
                        let s = item.as_str().ok_or_else(|| {
                            AiError::InvalidArguments("'bone_names' must contain strings".into())
                        })?;
                        set.insert(s.trim().to_ascii_lowercase());
                    }
                    Some(set)
                }
            };

            let world_mats = rig.world_pose_matrices();
            let bones: Vec<Value> = rig
                .bones
                .iter()
                .filter(|b| {
                    let id_ok = filter_ids.as_ref().is_none_or(|s| s.contains(&b.id));
                    let name_ok = filter_names
                        .as_ref()
                        .is_none_or(|s| s.contains(&b.name.to_ascii_lowercase()));
                    id_ok && name_ok
                })
                .map(|b| {
                    let world_pos = world_mats
                        .get(&b.id)
                        .map(|m| m.w_axis.truncate().to_array())
                        .unwrap_or(b.pose_local.translation.to_array());
                    let rot_delta = tessel_core::safe_quat_normalize(
                        b.rest_local.rotation.inverse() * b.pose_local.rotation,
                    );
                    let trans_delta = b.pose_local.translation - b.rest_local.translation;
                    json!({
                        "bone_id": b.id.0,
                        "name": b.name,
                        "parent_id": b.parent.map(|p| p.0),
                        "world_position": world_pos,
                        "local_position": b.pose_local.translation.to_array(),
                        "local_translation_delta": trans_delta.to_array(),
                        "local_rotation_deg": quat_to_degrees(b.pose_local.rotation),
                        "local_rotation_delta_deg": quat_to_degrees(rot_delta),
                        "local_scale": b.pose_local.scale.to_array(),
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "bone_count": bones.len(),
                "bones": bones
            }))
        }
        "character_set_active_clip" => {
            let clip_index = resolve_clip_index(args, scene, history, false)?;
            history.execute(scene, Command::SetActiveAnimationClip { clip_index })?;
            Ok(json!({ "ok": true, "clip_index": clip_index }))
        }
        "character_set_playback_time" => {
            let requested_clip_name = parse_opt_str(args, "clip_name")?;
            let rig_has_requested = match (scene.character_rig.as_ref(), requested_clip_name) {
                (Some(r), Some(cn)) => r.animations.iter().any(|c| c.name == cn.trim()),
                (Some(r), None) => !r.animations.is_empty(),
                (None, _) => false,
            };
            if !rig_has_requested && scene.scene_animation.has_clips() {
                return crate::translator::scene_anim::execute(
                    "scene_set_playback_time",
                    args,
                    scene,
                    history,
                );
            }
            let clip_index = if args.get("clip_index").is_some_and(|v| !v.is_null())
                || args.get("clip_name").is_some_and(|v| !v.is_null())
            {
                Some(resolve_clip_index_readonly(args, scene)?)
            } else {
                None
            };
            let playing = parse_opt_bool_opt(args, "playing")?;
            let time_secs = match args.get("time_secs") {
                None | Some(Value::Null) => {
                    if playing.is_some() {
                        scene
                            .character_rig
                            .as_ref()
                            .map_or(0.0, |r| r.playback_time)
                    } else {
                        return Err(AiError::InvalidArguments(
                            "missing 'time_secs' or 'playing'".into(),
                        ));
                    }
                }
                Some(v) => {
                    let t = v.as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("'time_secs' must be a finite number".into())
                    })? as f32;
                    if !t.is_finite() || t < 0.0 {
                        return Err(AiError::InvalidArguments(
                            "'time_secs' must be finite and >= 0".into(),
                        ));
                    }
                    t
                }
            };
            history.execute(
                scene,
                Command::SetAnimationPlaybackTime {
                    clip_index,
                    time_secs,
                    playing,
                },
            )?;
            let active_idx = scene
                .character_rig
                .as_ref()
                .map_or(0, |r| r.active_animation);
            let playing_now = scene.character_rig.as_ref().is_some_and(|r| r.playing);
            Ok(json!({
                "ok": true,
                "clip_index": active_idx,
                "time_secs": time_secs,
                "playing": playing_now
            }))
        }
        "character_remove_keyframe" => {
            let clip_index = resolve_clip_index(args, scene, history, false)?;
            let bone_id = parse_bone_id(args, "bone_id")?;
            let time_secs = args
                .get("time_secs")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'time_secs'".into()))?
                as f32;
            if !time_secs.is_finite() || time_secs < 0.0 {
                return Err(AiError::InvalidArguments(
                    "'time_secs' must be a finite number >= 0".into(),
                ));
            }
            if let Some(rig) = scene.character_rig.as_ref() {
                if let Some(clip) = rig.animations.get(clip_index) {
                    let matching = clip
                        .channels
                        .iter()
                        .find(|c| c.bone_id == bone_id)
                        .and_then(|c| {
                            c.keyframes
                                .iter()
                                .find(|k| (k.time_secs - time_secs).abs() <= 1e-3)
                        });
                    if matching.is_none() {
                        let available: Vec<f32> = clip
                            .channels
                            .iter()
                            .find(|c| c.bone_id == bone_id)
                            .map(|c| c.keyframes.iter().map(|k| k.time_secs).collect())
                            .unwrap_or_default();
                        return Err(AiError::InvalidArguments(format!(
                            "no keyframe found for bone_id {} at time_secs {:.4} in clip {} (available timestamps: {:?})",
                            bone_id.0, time_secs, clip_index, available
                        )));
                    }
                }
            }
            history.execute(
                scene,
                Command::RemoveAnimationKeyframe {
                    clip_index,
                    bone_id,
                    time_secs,
                },
            )?;
            Ok(json!({ "ok": true, "clip_index": clip_index, "bone_id": bone_id.0 }))
        }
        "character_remove_clip" => {
            let clip_index = resolve_clip_index(args, scene, history, false)?;
            let removed_name = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.animations.get(clip_index))
                .map(|c| c.name.clone())
                .unwrap_or_default();
            history.execute(scene, Command::RemoveAnimationClip { clip_index })?;
            let remaining = scene
                .character_rig
                .as_ref()
                .map(|r| r.animations.len())
                .unwrap_or(0);
            Ok(json!({ "ok": true, "removed": removed_name, "remaining_clips": remaining }))
        }
        "character_add_event" => {
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let time_secs = args
                .get("time_secs")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing finite numeric 'time_secs'".into())
                })?;
            if !(0.0..=600.0).contains(&time_secs) {
                return Err(AiError::InvalidArguments(
                    "'time_secs' must be finite in 0.0..=600.0".into(),
                ));
            }
            let ename = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            let payload = match args.get("payload") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => s.clone(),
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'payload' must be a string".into(),
                    ))
                }
            };
            history.execute(
                scene,
                Command::AddAnimationEvent {
                    clip_index,
                    event: tessel_core::AnimationEventKey {
                        time_secs,
                        name: ename.clone(),
                        payload,
                    },
                },
            )?;
            Ok(
                json!({ "ok": true, "clip_index": clip_index, "name": ename, "time_secs": time_secs }),
            )
        }
        "character_remove_event" => {
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let event_index = parse_opt_usize_opt(args, "event_index")?.ok_or_else(|| {
                AiError::InvalidArguments("missing non-negative integer 'event_index'".into())
            })?;
            history.execute(
                scene,
                Command::RemoveAnimationEvent {
                    clip_index,
                    event_index,
                },
            )?;
            Ok(json!({ "ok": true, "clip_index": clip_index, "event_index": event_index }))
        }
        "character_retarget_mixamo" => {
            let target_rig = scene.character_rig.as_ref().ok_or_else(|| {
                AiError::InvalidArguments("scene has no active character rig".into())
            })?;
            if target_rig.bones.is_empty() {
                return Err(AiError::InvalidArguments(
                    "active character rig has no bones".into(),
                ));
            }
            let clip_name = parse_opt_str(args, "clip_name")?
                .or(parse_opt_str(args, "name")?)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("MixamoRetargeted")
                .to_string();
            let height_scale = if args.get("height_scale").is_some_and(|v| !v.is_null()) {
                parse_opt_f32_finite(args, "height_scale", 1.0)?
            } else {
                parse_opt_f32_finite(args, "hip_scale", 1.0)?
            };
            if !(0.01..=100.0).contains(&height_scale) {
                return Err(AiError::InvalidArguments(
                    "'height_scale' must be finite in 0.01..=100.0".into(),
                ));
            }
            let activate = parse_opt_bool_default(args, "activate", true)?;

            let mut tracks: Vec<(String, Vec<Keyframe>)> = Vec::new();
            let mut inferred_duration: f32 = 1.0;

            if let Some(raw_tracks) = args.get("tracks").and_then(Value::as_array) {
                const MAX_RETARGET_KFS_PER_TRACK: usize = 2_048;
                const MAX_RETARGET_TOTAL_KFS: usize = 32_768;
                if raw_tracks.is_empty() || raw_tracks.len() > 256 {
                    return Err(AiError::InvalidArguments(
                        "'tracks' must contain between 1 and 256 bone entries".into(),
                    ));
                }
                let mut total_kfs: usize = 0;
                for entry in raw_tracks {
                    let bone_name = entry
                        .get("bone")
                        .or_else(|| entry.get("name"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            AiError::InvalidArguments(
                                "each entry in 'tracks' requires a non-empty 'bone' name".into(),
                            )
                        })?
                        .to_string();
                    let raw_kfs = entry
                        .get("keyframes")
                        .and_then(Value::as_array)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "track '{bone_name}' missing 'keyframes' array"
                            ))
                        })?;
                    if raw_kfs.is_empty() || raw_kfs.len() > MAX_RETARGET_KFS_PER_TRACK {
                        return Err(AiError::InvalidArguments(format!(
                            "track '{bone_name}' must contain between 1 and {MAX_RETARGET_KFS_PER_TRACK} keyframes"
                        )));
                    }
                    total_kfs = total_kfs.saturating_add(raw_kfs.len());
                    if total_kfs > MAX_RETARGET_TOTAL_KFS {
                        return Err(AiError::InvalidArguments(format!(
                            "total retarget keyframes across all tracks exceeds limit {MAX_RETARGET_TOTAL_KFS}"
                        )));
                    }
                    let mut parsed_kfs = Vec::with_capacity(raw_kfs.len());
                    for kf_val in raw_kfs {
                        let time_secs =
                            kf_val
                                .get("time_secs")
                                .and_then(Value::as_f64)
                                .ok_or_else(|| {
                                    AiError::InvalidArguments(
                                        "keyframe missing numeric 'time_secs'".into(),
                                    )
                                })? as f32;
                        if !time_secs.is_finite() || !(0.0..=600.0).contains(&time_secs) {
                            return Err(AiError::InvalidArguments(
                                "keyframe 'time_secs' must be finite in 0.0..=600.0".into(),
                            ));
                        }
                        inferred_duration = inferred_duration.max(time_secs);
                        let translation =
                            parse_opt_vec3(kf_val, "translation")?.unwrap_or(glam::Vec3::ZERO);
                        let rotation = if kf_val.get("rotation_deg").is_some_and(|v| !v.is_null()) {
                            parse_rotation_deg(kf_val)?
                        } else {
                            glam::Quat::IDENTITY
                        };
                        let scale = parse_opt_vec3(kf_val, "scale")?.unwrap_or(glam::Vec3::ONE);
                        let interpolation = parse_interpolation_strict(kf_val)?;
                        parsed_kfs.push(Keyframe {
                            time_secs,
                            translation,
                            rotation,
                            scale,
                            interpolation,
                        });
                    }
                    tracks.push((bone_name, parsed_kfs));
                }
            } else if let Some(filename) = parse_opt_str(args, "filename")? {
                let target_path =
                    tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
                let imported = tessel_io::import_rig_from_path(&target_path)?;
                let src_clip_idx = if let Some(scn) = parse_opt_str(args, "source_clip_name")? {
                    imported
                        .animations
                        .iter()
                        .position(|c| c.name == scn.trim())
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "clip '{scn}' not found in '{filename}'"
                            ))
                        })?
                } else {
                    parse_opt_usize(args, "source_clip_index", 0)?
                };
                let src_clip = imported.animations.get(src_clip_idx).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "imported rig '{filename}' has no animation clip at index {src_clip_idx}"
                    ))
                })?;
                inferred_duration = src_clip.duration_secs.max(0.05);
                for ch in &src_clip.channels {
                    if let Some(src_bone) = imported.bone(ch.bone_id) {
                        tracks.push((src_bone.name.clone(), ch.keyframes.clone()));
                    }
                }
            } else {
                let src_clip_idx = if let Some(scn) = parse_opt_str(args, "source_clip_name")? {
                    target_rig
                        .animations
                        .iter()
                        .position(|c| c.name == scn.trim())
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!("source clip '{scn}' not found"))
                        })?
                } else if args.get("source_clip_index").is_some_and(|v| !v.is_null()) {
                    parse_opt_usize(args, "source_clip_index", 0)?
                } else {
                    return Err(AiError::InvalidArguments(
                        "character_retarget_mixamo requires 'tracks', 'filename', or 'source_clip_name'/'source_clip_index'"
                            .into(),
                    ));
                };
                let src_clip = target_rig.animations.get(src_clip_idx).ok_or_else(|| {
                    AiError::InvalidArguments("source_clip_index out of range".into())
                })?;
                inferred_duration = src_clip.duration_secs.max(0.05);
                for ch in &src_clip.channels {
                    if let Some(src_bone) = target_rig.bone(ch.bone_id) {
                        tracks.push((src_bone.name.clone(), ch.keyframes.clone()));
                    }
                }
            }

            let duration_secs = parse_opt_f32_finite(args, "duration_secs", inferred_duration)?;
            if !(0.05..=600.0).contains(&duration_secs) {
                return Err(AiError::InvalidArguments(
                    "'duration_secs' must be finite in 0.05..=600.0".into(),
                ));
            }
            if tracks.is_empty() {
                return Err(AiError::InvalidArguments(
                    "no Mixamo bone channels found to retarget".into(),
                ));
            }
            history.execute(
                scene,
                Command::RetargetClipFromMixamo {
                    tracks,
                    clip_name: clip_name.clone(),
                    duration_secs,
                    height_scale,
                    activate,
                },
            )?;
            let (clip_index, channels) = scene
                .character_rig
                .as_ref()
                .and_then(|r| {
                    r.animations
                        .iter()
                        .enumerate()
                        .find(|(_, c)| c.name == clip_name)
                        .map(|(i, c)| (i, c.channels.len()))
                })
                .unwrap_or((0, 0));
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "name": clip_name,
                "duration_secs": duration_secs,
                "height_scale": height_scale,
                "mapped_channels": channels
            }))
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
