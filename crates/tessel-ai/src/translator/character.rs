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
) -> Result<Value, AiError> {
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
        "character_create_bone_grid" => {
            let mut spec = tessel_core::BoneGridSpec::default();
            if let Some(p) = parse_opt_str(args, "prefix")? {
                let trimmed = p.trim();
                spec.prefix = if trimmed.is_empty() {
                    "Cloth".to_string()
                } else {
                    trimmed.to_string()
                };
            }
            spec.cols = parse_opt_usize(args, "cols", spec.cols)?;
            spec.rows = parse_opt_usize(args, "rows", spec.rows)?;
            if !(2..=16).contains(&spec.cols) || !(2..=16).contains(&spec.rows) {
                return Err(AiError::InvalidArguments(
                    "'cols' and 'rows' must be in 2..=16".into(),
                ));
            }
            if let Some(v) = parse_opt_vec3(args, "origin")? {
                spec.origin = v;
            }
            spec.width = parse_opt_f32_finite(args, "width", spec.width)?;
            spec.height = parse_opt_f32_finite(args, "height", spec.height)?;
            if spec.width < 0.01 || spec.height < 0.01 {
                return Err(AiError::InvalidArguments(
                    "'width' and 'height' must be >= 0.01".into(),
                ));
            }
            if let Some(v) = parse_opt_vec3(args, "axis_u")? {
                spec.axis_u = v;
            }
            if let Some(v) = parse_opt_vec3(args, "axis_v")? {
                spec.axis_v = v;
            }
            spec.pin_top_row = parse_opt_bool_default(args, "pin_top_row", spec.pin_top_row)?;
            if let Some(raw_pb) = args.get("parent_bone").filter(|v| !v.is_null()) {
                let pb = raw_pb
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'parent_bone' must be a valid u32 bone id".into(),
                        )
                    })?;
                spec.parent_bone = Some(BoneId(pb));
            }
            let bind_node = match args.get("bind_node") {
                None | Some(Value::Null) => None,
                Some(v) => Some(NodeId(v.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                    AiError::InvalidArguments("'bind_node' must be a positive node id".into())
                })?)),
            };
            let cols = spec.cols;
            let rows = spec.rows;
            let prefix = spec.prefix.clone();
            let pin_top_row = spec.pin_top_row;
            history.execute(scene, Command::CreateBoneGrid { spec, bind_node })?;
            Ok(json!({
                "ok": true,
                "prefix": prefix,
                "cols": cols,
                "rows": rows,
                "pin_top_row": pin_top_row,
                "bone_count": cols * rows
            }))
        }
        "character_bake_cloth_wind" => {
            let bone_prefix = args
                .get("bone_prefix")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'bone_prefix'".into()))?
                .trim()
                .to_string();
            let mut params = tessel_core::ClothWindParams::default();
            if let Some(cn) = parse_opt_str(args, "clip_name")? {
                let trimmed = cn.trim();
                params.clip_name = if trimmed.is_empty() {
                    "ClothWind".to_string()
                } else {
                    trimmed.to_string()
                };
            }
            if let Some(v) = parse_opt_vec3(args, "wind_dir")? {
                params.wind_dir = v;
            }
            params.wind_strength =
                parse_opt_f32_finite(args, "wind_strength", params.wind_strength)?;
            if !(-50.0..=50.0).contains(&params.wind_strength) {
                return Err(AiError::InvalidArguments(
                    "'wind_strength' must be in -50.0..=50.0".into(),
                ));
            }
            params.gravity = parse_opt_f32_finite(args, "gravity", params.gravity)?;
            if !(-50.0..=50.0).contains(&params.gravity) {
                return Err(AiError::InvalidArguments(
                    "'gravity' must be in -50.0..=50.0".into(),
                ));
            }
            params.turbulence = parse_opt_f32_finite(args, "turbulence", params.turbulence)?;
            if !(0.0..=50.0).contains(&params.turbulence) {
                return Err(AiError::InvalidArguments(
                    "'turbulence' must be in 0.0..=50.0".into(),
                ));
            }
            params.phase_offset = parse_opt_f32_finite(args, "phase_offset", params.phase_offset)?;
            params.stiffness = parse_opt_f32_finite(args, "stiffness", params.stiffness)?;
            if !(0.0..=1.0).contains(&params.stiffness) {
                return Err(AiError::InvalidArguments(
                    "'stiffness' must be in 0.0..=1.0".into(),
                ));
            }
            params.wave_freq = parse_opt_f32_finite(args, "wave_freq", params.wave_freq)?;
            if !(0.1..=10.0).contains(&params.wave_freq) {
                return Err(AiError::InvalidArguments(
                    "'wave_freq' must be in 0.1..=10.0".into(),
                ));
            }
            params.flutter = parse_opt_f32_finite(args, "flutter", params.flutter)?;
            if !(0.0..=4.0).contains(&params.flutter) {
                return Err(AiError::InvalidArguments(
                    "'flutter' must be in 0.0..=4.0".into(),
                ));
            }
            params.ik_iterations = parse_opt_u32(args, "ik_iterations", params.ik_iterations)?;
            if !(1..=64).contains(&params.ik_iterations) {
                return Err(AiError::InvalidArguments(
                    "'ik_iterations' must be in 1..=64".into(),
                ));
            }
            params.ik_tolerance = parse_opt_f32_finite(args, "ik_tolerance", params.ik_tolerance)?;
            if !(1e-4..=1.0).contains(&params.ik_tolerance) {
                return Err(AiError::InvalidArguments(
                    "'ik_tolerance' must be in 0.0001..=1.0".into(),
                ));
            }
            params.interpolation = parse_interpolation_strict(args)?;
            params.duration_secs =
                parse_opt_f32_finite(args, "duration_secs", params.duration_secs)?;
            if !(0.1..=120.0).contains(&params.duration_secs) {
                return Err(AiError::InvalidArguments(
                    "'duration_secs' must be in 0.1..=120.0".into(),
                ));
            }
            params.fps = parse_opt_f32_finite(args, "fps", params.fps)?;
            if !(1.0..=60.0).contains(&params.fps) {
                return Err(AiError::InvalidArguments(
                    "'fps' must be in 1.0..=60.0".into(),
                ));
            }
            let clip_name = params.clip_name.clone();
            history.execute(
                scene,
                Command::BakeClothGridAnimation {
                    bone_prefix,
                    params,
                },
            )?;
            Ok(json!({ "ok": true, "clip_name": clip_name }))
        }
        "character_stick_gizmo_pose" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let mode_str = args
                .get("mode")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'mode'".into()))?;
            let mode = match mode_str.to_ascii_lowercase().as_str() {
                "roll" => tessel_core::StickGizmoMode::Roll,
                "pitch" => tessel_core::StickGizmoMode::Pitch,
                "yaw" => tessel_core::StickGizmoMode::Yaw,
                "twist" => tessel_core::StickGizmoMode::Twist,
                "roll_twist" | "rolltwist" => tessel_core::StickGizmoMode::RollTwist,
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unknown stick gizmo mode '{other}'"
                    )))
                }
            };
            let angle_deg = args
                .get("angle_deg")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing finite numeric 'angle_deg'".into())
                })?;
            let chain_len = parse_opt_usize(args, "chain_len", 3)?;
            if !(1..=32).contains(&chain_len) {
                return Err(AiError::InvalidArguments(
                    "'chain_len' must be in 1..=32".into(),
                ));
            }
            let snap_deg = parse_opt_f32_finite(args, "snap_deg", 0.0)?;
            if snap_deg < 0.0 {
                return Err(AiError::InvalidArguments(
                    "'snap_deg' must be >= 0.0".into(),
                ));
            }
            let mirror_lr = parse_opt_bool_default(args, "mirror_lr", false)?;
            let axis_lock = match args.get("axis_lock") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'axis_lock' must be an integer 0..=2".into())
                    })?;
                    let axis = u8::try_from(raw).ok().filter(|&a| a <= 2).ok_or_else(|| {
                        AiError::InvalidArguments("'axis_lock' must be 0, 1, or 2".into())
                    })?;
                    Some(axis)
                }
            };
            let params = tessel_core::StickGizmoParams {
                bone_id,
                mode,
                angle_deg,
                chain_len,
                snap_deg,
                mirror_lr,
                axis_lock,
            };
            history.execute(scene, Command::ApplyStickGizmoPose { params })?;
            Ok(json!({ "ok": true, "bone_id": bone_id.0, "mode": mode }))
        }
        "character_apply_biped_rig" => {
            let preset = parse_opt_str(args, "preset")?.unwrap_or("starter");
            let append = parse_opt_bool_default(args, "append", false)?;
            let include_default_clips =
                parse_opt_bool_default(args, "include_default_clips", true)?;
            if append {
                let template = match preset {
                    "starter" => tessel_core::CharacterRig::biped_template(),
                    "humanoid" => tessel_core::CharacterRig::humanoid_template(),
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown rig preset '{other}'; use 'starter' or 'humanoid'"
                        )));
                    }
                };
                let prefix = parse_opt_str(args, "prefix")?.unwrap_or("P2_");
                let offset = parse_opt_vec3(args, "offset")?.unwrap_or(glam::Vec3::ZERO);
                let yaw_deg = parse_opt_f32_finite(args, "yaw_deg", 0.0)?;
                let yaw_q = glam::Quat::from_rotation_y(yaw_deg.to_radians());

                let mut cmds = Vec::with_capacity(template.bones.len() + 4);
                let base_rig_clips: Vec<String>;
                let base_id = if let Some(rig) = scene.character_rig.as_ref() {
                    base_rig_clips = rig.animations.iter().map(|c| c.name.clone()).collect();
                    match rig.bones.iter().map(|b| b.id.0).max() {
                        Some(m) => m.checked_add(1).ok_or_else(|| {
                            AiError::InvalidArguments("bone id space exhausted".into())
                        })?,
                        None => 0,
                    }
                } else {
                    let (base_tmpl, base_cmd) = match preset {
                        "starter" => (
                            tessel_core::CharacterRig::biped_template(),
                            Command::ApplyBipedRig,
                        ),
                        _ => (
                            tessel_core::CharacterRig::humanoid_template(),
                            Command::ApplyHumanoidRig,
                        ),
                    };
                    cmds.push(base_cmd);
                    if !include_default_clips {
                        for _ in 0..base_tmpl.animations.len() {
                            cmds.push(Command::RemoveAnimationClip { clip_index: 0 });
                        }
                        base_rig_clips = Vec::new();
                    } else {
                        base_rig_clips = base_tmpl
                            .animations
                            .iter()
                            .map(|c| c.name.clone())
                            .collect();
                    }
                    match base_tmpl.bones.iter().map(|b| b.id.0).max() {
                        Some(m) => m.checked_add(1).ok_or_else(|| {
                            AiError::InvalidArguments("bone id space exhausted".into())
                        })?,
                        None => 0,
                    }
                };
                let mut id_map = std::collections::BTreeMap::new();
                let mut bone_ids_json = serde_json::Map::new();
                let mut appended_root: Option<BoneId> = None;
                for (i, b) in template.bones.iter().enumerate() {
                    let offset_u32 = u32::try_from(i)
                        .map_err(|_| AiError::InvalidArguments("bone id space exhausted".into()))?;
                    let new_id = BoneId(base_id.checked_add(offset_u32).ok_or_else(|| {
                        AiError::InvalidArguments("bone id space exhausted".into())
                    })?);
                    id_map.insert(b.id, new_id);
                    let new_parent = b.parent.and_then(|p| id_map.get(&p).copied());
                    let pos = if new_parent.is_none() {
                        appended_root = Some(new_id);
                        offset + b.rest_local.translation
                    } else {
                        // Keep child translations in character-local space; Root rest_local.rotation
                        // carries yaw_deg so all child pose/keyframe rotations stay character-local.
                        b.rest_local.translation
                    };
                    let name = format!("{prefix}{}", b.name);
                    bone_ids_json.insert(name.clone(), json!(new_id.0));
                    cmds.push(Command::AddBone {
                        name,
                        parent: new_parent,
                        position: pos,
                    });
                }
                if let Some(root_id) = appended_root {
                    if yaw_deg.abs() > 1e-4 {
                        cmds.push(Command::SetBoneRestRotation {
                            bone_id: root_id,
                            rotation: yaw_q,
                        });
                    }
                }
                let count = template.bones.len();
                if include_default_clips {
                    for tmpl_clip in &template.animations {
                        if let Some(clip_idx) =
                            base_rig_clips.iter().position(|n| n == &tmpl_clip.name)
                        {
                            for ch in &tmpl_clip.channels {
                                if let Some(&mapped_bone) = id_map.get(&ch.bone_id) {
                                    for kf in &ch.keyframes {
                                        cmds.push(Command::SetAnimationKeyframe {
                                            clip_index: clip_idx,
                                            bone_id: mapped_bone,
                                            keyframe: *kf,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                history.execute(scene, Command::Transaction(cmds))?;
                return Ok(json!({
                    "ok": true,
                    "preset": preset,
                    "appended": true,
                    "bones_added": count,
                    "bone_ids": bone_ids_json
                }));
            }
            let (apply_cmd, bones, default_clips) = match preset {
                "starter" => (
                    Command::ApplyBipedRig,
                    7usize,
                    tessel_core::CharacterRig::biped_template().animations.len(),
                ),
                "humanoid" => (
                    Command::ApplyHumanoidRig,
                    19usize,
                    tessel_core::CharacterRig::humanoid_template()
                        .animations
                        .len(),
                ),
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unknown rig preset '{other}'; use 'starter' or 'humanoid'"
                    )));
                }
            };
            if include_default_clips || default_clips == 0 {
                history.execute(scene, apply_cmd)?;
            } else {
                let mut cmds = Vec::with_capacity(1 + default_clips);
                cmds.push(apply_cmd);
                for _ in 0..default_clips {
                    cmds.push(Command::RemoveAnimationClip { clip_index: 0 });
                }
                history.execute(scene, Command::Transaction(cmds))?;
            }
            let clips = scene
                .character_rig
                .as_ref()
                .map(|r| r.animations.len())
                .unwrap_or(0);
            Ok(json!({ "ok": true, "preset": preset, "bones": bones, "clips": clips }))
        }
        "character_set_bone_rest_position" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let position = parse_opt_vec3(args, "position")?;
            let has_rot = args.get("rotation_deg").is_some();
            if position.is_none() && !has_rot {
                return Err(AiError::InvalidArguments(
                    "provide 'position' and/or 'rotation_deg'".into(),
                ));
            }
            let mut cmds = Vec::new();
            if let Some(pos) = position {
                cmds.push(Command::SetBoneRestPosition {
                    bone_id,
                    position: pos,
                });
            }
            if has_rot {
                let rotation = parse_rotation_deg(args)?;
                cmds.push(Command::SetBoneRestRotation { bone_id, rotation });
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
                "bone_id": bone_id.0,
                "rest_position": position.map(|p| p.to_array()),
                "rotation_updated": has_rot
            }))
        }
        "character_add_bone" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                .to_string();
            let parent = match args.get("parent_bone_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'parent_bone_id' must be a non-negative integer".into(),
                        )
                    })?;
                    Some(BoneId(u32::try_from(raw).map_err(|_| {
                        AiError::InvalidArguments("parent_bone_id overflow".into())
                    })?))
                }
            };
            let input_pos = parse_opt_vec3(args, "position")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'position'".into()))?;
            let space = match args.get("space") {
                None | Some(Value::Null) => "local",
                Some(Value::String(s)) => s.as_str(),
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'space' must be 'local' or 'world'".into(),
                    ))
                }
            };
            let position = match (space, parent) {
                ("local", _) => input_pos,
                ("world", None) => input_pos,
                ("world", Some(pid)) => {
                    let rig = scene.character_rig.as_ref().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "cannot use space='world' with parent_bone_id before a rig exists"
                                .into(),
                        )
                    })?;
                    let (parent_world, parent_rot) = bone_world_rest_transform(rig, pid)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!("parent bone {} not found", pid.0))
                        })?;
                    parent_rot.inverse() * (input_pos - parent_world)
                }
                (other, _) => {
                    return Err(AiError::InvalidArguments(format!(
                        "invalid 'space' '{other}'; expected 'local' or 'world'"
                    )))
                }
            };
            history.execute(
                scene,
                Command::AddBone {
                    name: name.clone(),
                    parent,
                    position,
                },
            )?;
            let bone_id = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.bones.last())
                .map_or(0, |b| b.id.0);
            let world_rest = scene
                .character_rig
                .as_ref()
                .and_then(|r| bone_world_rest_transform(r, BoneId(bone_id)).map(|(p, _)| p))
                .unwrap_or(position);
            Ok(json!({
                "ok": true,
                "bone_id": bone_id,
                "name": name,
                "local_rest_position": position.to_array(),
                "world_rest_position": world_rest.to_array()
            }))
        }
        "character_bind_node" => {
            let raw_node = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let node_id = NodeId(raw_node);
            let bone_id = match args.get("bone_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'bone_id' must be a non-negative integer or null".into(),
                        )
                    })?;
                    Some(BoneId(u32::try_from(raw).map_err(|_| {
                        AiError::InvalidArguments("bone_id overflow".into())
                    })?))
                }
            };
            history.execute(scene, Command::BindNodeToBone { node_id, bone_id })?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "bone_id": bone_id.map(|b| b.0)
            }))
        }
        "character_set_node_bone_mask" => {
            let node_id = NodeId(
                args.get("node_id")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?,
            );
            let bone_ids = match args.get("bone_ids") {
                None | Some(Value::Null) => None,
                Some(Value::Array(arr)) => {
                    let mut out = Vec::with_capacity(arr.len());
                    for v in arr {
                        let raw = v.as_u64().ok_or_else(|| {
                            AiError::InvalidArguments("'bone_ids' must be integers".into())
                        })?;
                        let id = u32::try_from(raw).map_err(|_| {
                            AiError::InvalidArguments("'bone_ids' entry overflows u32".into())
                        })?;
                        out.push(BoneId(id));
                    }
                    Some(out)
                }
                _ => {
                    return Err(AiError::InvalidArguments(
                        "'bone_ids' must be an array of integers or null".into(),
                    ));
                }
            };
            let count = bone_ids.as_ref().map_or(0, Vec::len);
            history.execute(scene, Command::SetNodeBoneMask { node_id, bone_ids })?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "masked_bones": count
            }))
        }
        "character_set_node_skinned" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            if raw_id == 0 {
                return Err(AiError::InvalidArguments("'node_id' must be >= 1".into()));
            }
            let node_id = NodeId(raw_id);
            let skinned = args
                .get("skinned")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'skinned'".into()))?;
            history.execute(scene, Command::SetNodeRigSkinned { node_id, skinned })?;
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "skinned": skinned
            }))
        }
        "character_set_bone_pose" => {
            let raw_id = args
                .get("bone_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'bone_id'".into()))?;
            let bone_id = BoneId(
                u32::try_from(raw_id)
                    .map_err(|_| AiError::InvalidArguments("bone_id overflow".into()))?,
            );
            let has_rot = args.get("rotation_deg").is_some_and(|v| !v.is_null());
            let trans_delta = parse_opt_vec3(args, "translation")?;
            if !has_rot && trans_delta.is_none() {
                return Err(AiError::InvalidArguments(
                    "provide 'rotation_deg' and/or 'translation'".into(),
                ));
            }
            let dry_run = parse_opt_bool(args, "dry_run")?;
            let rot_delta = if has_rot {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            if dry_run {
                let rig = scene
                    .character_rig
                    .as_ref()
                    .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
                let existing = rig.bone(bone_id).ok_or_else(|| {
                    AiError::InvalidArguments(format!("bone {} not found", bone_id.0))
                })?;
                let before_mats = rig.world_pose_matrices();
                let world_pos_before = before_mats
                    .get(&bone_id)
                    .map(|m| m.transform_point3(glam::Vec3::ZERO))
                    .unwrap_or(glam::Vec3::ZERO);
                let mut preview_rig = rig.clone();
                if let Some(b) = preview_rig.bones.iter_mut().find(|b| b.id == bone_id) {
                    if let Some(delta) = rot_delta {
                        b.pose_local.rotation = b.clamp_rotation_quat(
                            tessel_core::safe_quat_normalize(b.rest_local.rotation * delta),
                        );
                    }
                    if let Some(td) = trans_delta {
                        b.pose_local.translation = b.rest_local.translation + td;
                    }
                }
                let after_mats = preview_rig.world_pose_matrices();
                let after_mat = after_mats
                    .get(&bone_id)
                    .copied()
                    .unwrap_or(glam::Mat4::IDENTITY);
                let world_pos_after = after_mat.transform_point3(glam::Vec3::ZERO);
                let local_rot = preview_rig
                    .bone(bone_id)
                    .map(|b| b.pose_local.rotation)
                    .unwrap_or(glam::Quat::IDENTITY);
                let local_up = (local_rot * glam::Vec3::Y).normalize_or_zero();
                let local_fwd = (local_rot * glam::Vec3::Z).normalize_or_zero();
                let world_up = after_mat
                    .transform_vector3(glam::Vec3::Y)
                    .normalize_or_zero();
                let world_fwd = after_mat
                    .transform_vector3(glam::Vec3::Z)
                    .normalize_or_zero();
                return Ok(json!({
                    "ok": true,
                    "dry_run": true,
                    "bone_id": bone_id.0,
                    "bone_name": existing.name,
                    "world_pos_before": world_pos_before.to_array(),
                    "world_pos_after": world_pos_after.to_array(),
                    "local_up_dir": local_up.to_array(),
                    "local_forward_dir": local_fwd.to_array(),
                    "world_up_dir": world_up.to_array(),
                    "world_forward_dir": world_fwd.to_array(),
                }));
            }
            let (rest_rot, rest_trans) = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.bone(bone_id))
                .map(|b| (b.rest_local.rotation, b.rest_local.translation))
                .unwrap_or((glam::Quat::IDENTITY, glam::Vec3::ZERO));
            let mut cmds = Vec::new();
            if let Some(delta) = rot_delta {
                cmds.push(Command::SetBoneRotation {
                    bone_id,
                    rotation: rest_rot * delta,
                });
            }
            if let Some(td) = trans_delta {
                cmds.push(Command::SetBoneTranslation {
                    bone_id,
                    translation: rest_trans + td,
                });
            }
            if cmds.len() == 1 {
                history.execute(scene, cmds.remove(0))?;
            } else {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(json!({ "ok": true, "bone_id": bone_id.0 }))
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
        "character_solve_chain_ik" => {
            let ids_arr = args
                .get("bone_ids")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'bone_ids' array".into()))?;
            if ids_arr.len() < 2 || ids_arr.len() > 32 {
                return Err(AiError::InvalidArguments(
                    "'bone_ids' must contain 2..=32 bone IDs".into(),
                ));
            }
            let mut chain = Vec::with_capacity(ids_arr.len());
            for item in ids_arr {
                let raw = item
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| {
                        AiError::InvalidArguments("invalid bone_id in 'bone_ids'".into())
                    })?;
                chain.push(BoneId(raw));
            }
            let target = parse_opt_vec3(args, "target")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'target' [x,y,z]".into()))?;
            let max_iterations = parse_opt_u32(args, "max_iterations", 24)?;
            if !(1..=64).contains(&max_iterations) {
                return Err(AiError::InvalidArguments(
                    "'max_iterations' must be in 1..=64".into(),
                ));
            }
            let tolerance = parse_opt_f32_finite(args, "tolerance", 1e-3)?;
            if !(1e-4..=1.0).contains(&tolerance) {
                return Err(AiError::InvalidArguments(
                    "'tolerance' must be in 0.0001..=1.0".into(),
                ));
            }
            let pole = if args.get("pole_vector").is_some_and(|v| !v.is_null()) {
                parse_opt_vec3(args, "pole_vector")?
            } else {
                None
            };
            let solved_bones = chain.len().saturating_sub(1);
            let end_bone_id = chain.last().map(|b| b.0);
            history.execute(
                scene,
                Command::SolveChainIk {
                    bone_ids: chain,
                    target,
                    max_iterations,
                    tolerance,
                    pole,
                },
            )?;
            Ok(json!({
                "ok": true,
                "solved_bones": solved_bones,
                "end_bone_id": end_bone_id,
                "max_iterations": max_iterations,
                "tolerance": tolerance,
                "pole_vector": pole.map(|p| p.to_array())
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
        "character_clamp_clip_to_floor" => {
            let floor_y = parse_opt_f32_finite(args, "floor_y", 0.0)?;
            let fps = parse_opt_f32_finite(args, "fps", 24.0)?;
            if !(1.0..=120.0).contains(&fps) {
                return Err(AiError::InvalidArguments(
                    "'fps' must be in 1.0..=120.0".into(),
                ));
            }
            let bone_prefix = parse_opt_str(args, "bone_prefix")?.unwrap_or("");
            let (surface_ids, options) = parse_grounding_args(args)?;
            let surface = if !surface_ids.is_empty() {
                Some(
                    tessel_core::SurfaceTarget::from_scene_nodes(scene, &surface_ids).ok_or_else(
                        || {
                            AiError::InvalidArguments(
                                "none of the specified surface node_ids contain faces or voxels"
                                    .into(),
                            )
                        },
                    )?,
                )
            } else {
                None
            };
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
            let bounds = tessel_core::SkinnedBoundsCache::from_scene_excluding_many(
                scene,
                rig,
                &surface_ids,
            );
            let clamped = rig
                .clamp_clip_to_surface_with(tessel_core::ClipGroundingRequest {
                    clip_index,
                    bone_prefix,
                    fallback_floor_y: floor_y,
                    fps,
                    bounds: bounds.as_ref(),
                    surface: surface.as_ref(),
                    options: &options,
                })
                .ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "unable to clamp clip {clip_index} for prefix '{bone_prefix}'"
                    ))
                })?;
            let clip_name = clamped.name.clone();
            let duration_secs = clamped.duration_secs;
            history.execute(
                scene,
                Command::ReplaceAnimationClip {
                    clip_index,
                    clip: clamped,
                    activate: false,
                },
            )?;
            let ids_json: Vec<u64> = surface_ids.iter().map(|n| n.0).collect();
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "clip_name": clip_name,
                "bone_prefix": bone_prefix,
                "floor_y": floor_y,
                "surface_node_id": surface_ids.first().map(|n| n.0),
                "surface_node_ids": ids_json,
                "solve_foot_ik": options.solve_foot_ik,
                "align_foot_normal": options.align_foot_normal,
                "pelvis_tilt": options.pelvis_tilt,
                "duration_secs": duration_secs
            }))
        }
        "character_clamp_to_floor" => {
            let floor_y = parse_opt_f32_finite(args, "floor_y", 0.0)?;
            let bone_prefix = parse_opt_str(args, "bone_prefix")?.unwrap_or("");
            let (surface_ids, options) = parse_grounding_args(args)?;
            let surface = if !surface_ids.is_empty() {
                Some(
                    tessel_core::SurfaceTarget::from_scene_nodes(scene, &surface_ids).ok_or_else(
                        || {
                            AiError::InvalidArguments(
                                "none of the specified surface node_ids contain faces or voxels"
                                    .into(),
                            )
                        },
                    )?,
                )
            } else {
                None
            };
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
            let bounds = tessel_core::SkinnedBoundsCache::from_scene_excluding_many(
                scene,
                rig,
                &surface_ids,
            );
            let mut sim = rig.clone();
            let (root_id, min_y, delta_y, target_y) = sim
                .clamp_sub_skeleton_to_surface_v2(
                    bone_prefix,
                    floor_y,
                    bounds.as_ref(),
                    surface.as_ref(),
                    &options,
                )
                .ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "no root bone found or unable to compute bounds for prefix '{bone_prefix}'"
                    ))
                })?;
            let next_trans = sim
                .bone(root_id)
                .map(|b| b.pose_local.translation)
                .ok_or_else(|| AiError::InvalidArguments("root bone not found".into()))?;
            let mut cmds = vec![Command::SetBoneTranslation {
                bone_id: root_id,
                translation: next_trans,
            }];
            for (orig_b, sim_b) in rig.bones.iter().zip(sim.bones.iter()) {
                if orig_b
                    .pose_local
                    .rotation
                    .angle_between(sim_b.pose_local.rotation)
                    > 1e-4
                {
                    cmds.push(Command::SetBoneRotation {
                        bone_id: sim_b.id,
                        rotation: sim_b.pose_local.rotation,
                    });
                }
            }
            if cmds.len() == 1 {
                if let Some(cmd) = cmds.into_iter().next() {
                    history.execute(scene, cmd)?;
                }
            } else {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            let ids_json: Vec<u64> = surface_ids.iter().map(|n| n.0).collect();
            Ok(json!({
                "ok": true,
                "root_bone_id": root_id.0,
                "min_y_before": min_y,
                "delta_y": delta_y,
                "floor_y": target_y,
                "surface_node_id": surface_ids.first().map(|n| n.0),
                "surface_node_ids": ids_json,
                "solve_foot_ik": options.solve_foot_ik,
                "align_foot_normal": options.align_foot_normal,
                "pelvis_tilt": options.pelvis_tilt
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
        "character_solve_ik" => {
            let root = parse_bone_id(args, "root_bone_id")?;
            let mid = parse_bone_id(args, "mid_bone_id")?;
            let end = parse_bone_id(args, "end_bone_id")?;
            let target = parse_opt_vec3(args, "target")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'target'".into()))?;
            let pole = if let Some(pt) = parse_opt_vec3(args, "pole_target")? {
                let root_world = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.world_pose_matrices().get(&root).copied())
                    .map(|m| m.transform_point3(glam::Vec3::ZERO))
                    .unwrap_or(glam::Vec3::ZERO);
                let dir = pt - root_world;
                if dir.length_squared() > 1e-8 {
                    dir.normalize()
                } else {
                    glam::Vec3::Z
                }
            } else {
                parse_opt_vec3(args, "pole_vector")?.unwrap_or(glam::Vec3::Z)
            };
            let end_world_rot_deg = parse_opt_vec3(args, "end_world_rotation_deg")?;
            let end_rot_deg = parse_opt_vec3(args, "end_rotation_deg")?;
            if end_world_rot_deg.is_some() && end_rot_deg.is_some() {
                return Err(AiError::InvalidArguments(
                    "provide either 'end_world_rotation_deg' or 'end_rotation_deg', not both"
                        .into(),
                ));
            }

            let ik_cmd = Command::SolveTwoBoneIk {
                root_bone: root,
                mid_bone: mid,
                end_bone: end,
                target,
                pole,
            };
            if let Some(wdeg) = end_world_rot_deg {
                let rig = scene
                    .character_rig
                    .as_ref()
                    .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
                let mut sim = rig.clone();
                let (root_rot, mid_rot) =
                    tessel_core::character::solve_for_rig(&sim, root, mid, end, target, Some(pole))
                        .map_err(|e| AiError::InvalidArguments(e.to_string()))?;
                if let Some(b) = sim.bone_mut(root) {
                    b.pose_local.rotation = root_rot;
                }
                if let Some(b) = sim.bone_mut(mid) {
                    b.pose_local.rotation = mid_rot;
                }
                let desired_world = glam::Quat::from_euler(
                    glam::EulerRot::XYZ,
                    wdeg.x.to_radians(),
                    wdeg.y.to_radians(),
                    wdeg.z.to_radians(),
                );
                let inherit_rot = sim.bone(end).is_none_or(|b| b.inherit_rotation);
                let local_rot = if inherit_rot {
                    let parent_world_rot = sim
                        .world_pose_matrices()
                        .get(&mid)
                        .copied()
                        .map(tessel_core::safe_matrix_rotation)
                        .unwrap_or(glam::Quat::IDENTITY);
                    tessel_core::safe_quat_normalize(parent_world_rot.inverse() * desired_world)
                } else {
                    tessel_core::safe_quat_normalize(desired_world)
                };
                history.execute(
                    scene,
                    Command::Transaction(vec![
                        ik_cmd,
                        Command::SetBoneRotation {
                            bone_id: end,
                            rotation: local_rot,
                        },
                    ]),
                )?;
            } else if let Some(deg) = end_rot_deg {
                let rest = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.bone(end))
                    .map(|b| b.rest_local.rotation)
                    .unwrap_or(glam::Quat::IDENTITY);
                let delta = glam::Quat::from_euler(
                    glam::EulerRot::XYZ,
                    deg.x.to_radians(),
                    deg.y.to_radians(),
                    deg.z.to_radians(),
                );
                history.execute(
                    scene,
                    Command::Transaction(vec![
                        ik_cmd,
                        Command::SetBoneRotation {
                            bone_id: end,
                            rotation: tessel_core::safe_quat_normalize(rest * delta),
                        },
                    ]),
                )?;
            } else {
                history.execute(scene, ik_cmd)?;
            }

            let bone_delta_deg = |bid: BoneId| -> [f32; 3] {
                scene
                    .character_rig
                    .as_ref()
                    .and_then(|rig| rig.bone(bid))
                    .map(|b| {
                        let d = b.rest_local.rotation.inverse() * b.pose_local.rotation;
                        let (rx, ry, rz) = d.to_euler(glam::EulerRot::XYZ);
                        [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()]
                    })
                    .unwrap_or([0.0, 0.0, 0.0])
            };
            let reached = scene
                .character_rig
                .as_ref()
                .and_then(|rig| rig.world_pose_matrices().get(&end).copied())
                .map(|m| m.transform_point3(glam::Vec3::ZERO).to_array())
                .ok_or_else(|| {
                    AiError::InvalidArguments(format!("end bone {} missing after IK solve", end.0))
                })?;
            Ok(json!({
                "ok": true,
                "root_bone_id": root.0,
                "mid_bone_id": mid.0,
                "end_bone_id": end.0,
                "reached": reached,
                "rotations_deg": {
                    "root": bone_delta_deg(root),
                    "mid": bone_delta_deg(mid),
                    "end": bone_delta_deg(end)
                }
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
        "character_list_bones" => {
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            let world_rest = rig.world_rest_matrices();
            let bones: Vec<Value> = rig
                .bones
                .iter()
                .map(|b| {
                    let local_pos = b.rest_local.translation.to_array();
                    let world_pos = world_rest
                        .get(&b.id)
                        .map(|m| m.w_axis.truncate().to_array())
                        .unwrap_or(local_pos);
                    json!({
                        "bone_id": b.id.0,
                        "name": b.name,
                        "parent_bone_id": b.parent.map(|p| p.0),
                        "deform": b.deform,
                        "rest_position": local_pos,
                        "local_rest_position": local_pos,
                        "world_rest_position": world_pos,
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "coordinate_space": "local_rest_position is parent-relative; world_rest_position is rig world space",
                "bone_count": bones.len(),
                "bones": bones
            }))
        }
        "character_inspect_weights" => {
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            if rig.bones.is_empty() {
                return Err(AiError::InvalidArguments(
                    "character rig has no bones".into(),
                ));
            }
            let solver = tessel_core::AutoSkinSolver::from_rig(rig, 1.0);
            let node_id = match args.get("node_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'node_id' must be a positive integer >= 1".into(),
                        )
                    })?;
                    let nid = NodeId(raw);
                    if !scene.nodes.contains_key(&nid) {
                        return Err(AiError::InvalidArguments(format!(
                            "node {} not found",
                            nid.0
                        )));
                    }
                    Some(nid)
                }
            };
            let sample_point = if let Some(pt) = parse_opt_vec3(args, "point")? {
                pt
            } else if let Some(nid) = node_id {
                let mat = scene.node_world_matrix(nid);
                if let Some(m) = scene.lowpoly_meshes.get(&nid) {
                    let (lo, hi) = m.bounds();
                    mat.transform_point3((lo + hi) * 0.5)
                } else if let Some(vol) = scene.voxel_volumes.get(&nid).filter(|v| !v.is_empty()) {
                    let mut lo = glam::IVec3::splat(i32::MAX);
                    let mut hi = glam::IVec3::splat(i32::MIN);
                    for (c, _) in vol.iter_voxels() {
                        lo = lo.min(glam::IVec3::new(c.x, c.y, c.z));
                        hi = hi.max(glam::IVec3::new(c.x, c.y, c.z));
                    }
                    let center =
                        (lo.as_vec3() + (hi + glam::IVec3::ONE).as_vec3()) * 0.5 * scene.unit_scale;
                    mat.transform_point3(center)
                } else {
                    mat.transform_point3(glam::Vec3::ZERO)
                }
            } else {
                return Err(AiError::InvalidArguments(
                    "provide 'point' [x,y,z] and/or 'node_id'".into(),
                ));
            };
            let skinned = node_id.is_none_or(|nid| rig.should_skin_node_in_scene(scene, nid))
                && solver
                    .as_ref()
                    .is_some_and(|s| node_id.is_none_or(|nid| s.node_has_skin_influence(nid)));
            let rigid_bone = if skinned {
                node_id.and_then(|nid| {
                    rig.bindings
                        .iter()
                        .find(|b| b.node_id == nid)
                        .map(|b| b.bone_id.0)
                })
            } else {
                None
            };
            let manual_weight_vertices = node_id
                .and_then(|nid| scene.lowpoly_meshes.get(&nid))
                .map_or(0, |m| m.skin_weights.len());
            let mut influences = Vec::new();
            if skinned {
                if let Some(solver) = solver.as_ref() {
                    let w = solver.weights_for_vertex(node_id, sample_point);
                    for k in 0..4 {
                        if w.weights[k] > 0.0 {
                            let bone_name = rig
                                .bones
                                .get(usize::from(w.joints[k]))
                                .map(|b| b.name.as_str())
                                .unwrap_or("unknown");
                            influences.push(json!({
                                "joint_index": w.joints[k],
                                "bone_name": bone_name,
                                "weight": w.weights[k]
                            }));
                        }
                    }
                }
            }
            Ok(json!({
                "ok": true,
                "node_id": node_id.map(|n| n.0),
                "skinned": skinned,
                "sample_point": sample_point.to_array(),
                "rigid_bone_id": rigid_bone,
                "manual_weight_vertices": manual_weight_vertices,
                "influences": influences
            }))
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
                return super::scene_anim::execute("scene_set_playback_time", args, scene, history);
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
        "character_reset_pose" => {
            history.execute(scene, Command::ResetCharacterPose)?;
            Ok(json!({ "ok": true }))
        }
        "character_remove_keyframe" => {
            let clip_index = resolve_clip_index(args, scene, history, false)?;
            let bone_id = parse_bone_id(args, "bone_id")?;
            let time_secs = args
                .get("time_secs")
                .and_then(Value::as_f64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'time_secs'".into()))?
                as f32;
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
        "character_remove_bone" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let before = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            let before_bones = before.bones.len();
            let before_bindings = before.bindings.len();
            let before_channels: usize = before.animations.iter().map(|c| c.channels.len()).sum();
            history.execute(scene, Command::RemoveBone { bone_id })?;
            let rig = scene.character_rig.as_ref();
            let after_bones = rig.map(|r| r.bones.len()).unwrap_or(0);
            let after_bindings = rig.map(|r| r.bindings.len()).unwrap_or(0);
            let after_channels: usize = rig
                .map(|r| r.animations.iter().map(|c| c.channels.len()).sum())
                .unwrap_or(0);
            Ok(json!({
                "ok": true,
                "removed_bones": before_bones - after_bones,
                "cleared_bindings": before_bindings - after_bindings,
                "dropped_channels": before_channels - after_channels,
            }))
        }
        "character_rename_bone" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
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
                Command::RenameBone {
                    bone_id,
                    name: name.clone(),
                },
            )?;
            Ok(json!({
                "ok": true,
                "bone_id": bone_id.0,
                "name": name,
            }))
        }
        "character_reparent_bone" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let parent = match args.get("parent_bone_id") {
                None | Some(Value::Null) => None,
                Some(_) => Some(parse_bone_id(args, "parent_bone_id")?),
            };
            history.execute(scene, Command::ReparentBone { bone_id, parent })?;
            Ok(json!({
                "ok": true,
                "bone_id": bone_id.0,
                "parent_bone_id": parent.map(|b| b.0),
            }))
        }
        "character_set_bone_scale" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let scale = parse_opt_vec3(args, "scale")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'scale'".into()))?;
            if scale.x <= 1e-6
                || scale.y <= 1e-6
                || scale.z <= 1e-6
                || scale.x > 1000.0
                || scale.y > 1000.0
                || scale.z > 1000.0
            {
                return Err(AiError::InvalidArguments(
                    "'scale' axes must be > 1e-6 and <= 1000.0".into(),
                ));
            }
            history.execute(scene, Command::SetBoneScale { bone_id, scale })?;
            let persisted = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.bone(bone_id))
                .map(|b| b.pose_local.scale)
                .unwrap_or(scale);
            Ok(json!({ "ok": true, "bone_id": bone_id.0, "scale": persisted.to_array() }))
        }
        "character_set_bone_properties" => {
            let bone_id = parse_bone_id(args, "bone_id")?;
            let clear_limits = parse_opt_bool_default(args, "clear_rotation_limits", false)?;
            let parsed_min = parse_opt_vec3(args, "min_deg")?;
            let parsed_max = parse_opt_vec3(args, "max_deg")?;
            if clear_limits && (parsed_min.is_some() || parsed_max.is_some()) {
                return Err(AiError::InvalidArguments(
                    "cannot pass 'clear_rotation_limits: true' together with 'min_deg' or 'max_deg'"
                        .into(),
                ));
            }
            let rotation_limits_deg = if clear_limits {
                tessel_core::PropertyPatch::Clear
            } else {
                match (parsed_min, parsed_max) {
                    (Some(mn), Some(mx)) => {
                        if mn.x > mx.x || mn.y > mx.y || mn.z > mx.z {
                            return Err(AiError::InvalidArguments(
                                "'min_deg' must be <= 'max_deg' on all axes".into(),
                            ));
                        }
                        tessel_core::PropertyPatch::Set((mn.to_array(), mx.to_array()))
                    }
                    (None, None) => tessel_core::PropertyPatch::Unchanged,
                    _ => {
                        return Err(AiError::InvalidArguments(
                            "both 'min_deg' and 'max_deg' must be provided together".into(),
                        ))
                    }
                }
            };
            let inherit_rotation = parse_opt_bool_opt(args, "inherit_rotation")?;
            let inherit_scale = parse_opt_bool_opt(args, "inherit_scale")?;
            let connected = parse_opt_bool_opt(args, "connected")?;
            let deform = parse_opt_bool_opt(args, "deform")?;
            let spring_stiffness = match args.get("spring_stiffness") {
                None | Some(Value::Null) => None,
                Some(_) => {
                    let v = parse_opt_f32_finite(args, "spring_stiffness", 0.0)?;
                    if !(0.0..=200.0).contains(&v) {
                        return Err(AiError::InvalidArguments(
                            "'spring_stiffness' must be in 0.0..=200.0".into(),
                        ));
                    }
                    Some(v)
                }
            };
            let spring_damping = match args.get("spring_damping") {
                None | Some(Value::Null) => None,
                Some(_) => {
                    let v = parse_opt_f32_finite(args, "spring_damping", 0.5)?;
                    if !(0.01..=50.0).contains(&v) {
                        return Err(AiError::InvalidArguments(
                            "'spring_damping' must be in 0.01..=50.0".into(),
                        ));
                    }
                    Some(v)
                }
            };
            let lod_level = match args.get("lod_level") {
                None | Some(Value::Null) => None,
                Some(_) => {
                    let v = parse_opt_u32(args, "lod_level", 0)?;
                    if v > 8 {
                        return Err(AiError::InvalidArguments(
                            "'lod_level' must be in 0..=8".into(),
                        ));
                    }
                    Some(v as u8)
                }
            };
            let physics_collider = match args.get("physics_collider") {
                None => tessel_core::PropertyPatch::Unchanged,
                Some(Value::Null) => tessel_core::PropertyPatch::Clear,
                Some(obj) if obj.is_object() => {
                    let shape = obj.get("shape").and_then(Value::as_str).ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'physics_collider.shape' must be 'capsule' or 'box'".into(),
                        )
                    })?;
                    let parsed = match shape {
                        "capsule" => {
                            let radius = parse_opt_f32_finite(obj, "radius", 0.1)?;
                            let height = parse_opt_f32_finite(obj, "height", 0.3)?;
                            if radius <= 0.0 || height <= 0.0 || radius > 1000.0 || height > 1000.0
                            {
                                return Err(AiError::InvalidArguments(
                                    "capsule 'radius' and 'height' must be in (0, 1000]".into(),
                                ));
                            }
                            tessel_core::BoneColliderMeta::Capsule { radius, height }
                        }
                        "box" => {
                            let he = parse_opt_vec3(obj, "half_extents")?.ok_or_else(|| {
                                AiError::InvalidArguments(
                                    "box collider requires 'half_extents' [x,y,z]".into(),
                                )
                            })?;
                            if he.x <= 0.0
                                || he.y <= 0.0
                                || he.z <= 0.0
                                || he.x > 1000.0
                                || he.y > 1000.0
                                || he.z > 1000.0
                            {
                                return Err(AiError::InvalidArguments(
                                    "box 'half_extents' must be in (0, 1000]".into(),
                                ));
                            }
                            tessel_core::BoneColliderMeta::Box {
                                half_extents: he.to_array(),
                            }
                        }
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unsupported collider shape '{other}'; use 'capsule' or 'box'"
                            )));
                        }
                    };
                    tessel_core::PropertyPatch::Set(parsed)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'physics_collider' must be an object or null".into(),
                    ));
                }
            };
            if rotation_limits_deg == tessel_core::PropertyPatch::Unchanged
                && inherit_rotation.is_none()
                && inherit_scale.is_none()
                && connected.is_none()
                && deform.is_none()
                && spring_stiffness.is_none()
                && spring_damping.is_none()
                && lod_level.is_none()
                && physics_collider == tessel_core::PropertyPatch::Unchanged
            {
                return Err(AiError::InvalidArguments(
                    "character_set_bone_properties requires at least one property field to update"
                        .into(),
                ));
            }
            history.execute(
                scene,
                Command::SetBoneProperties {
                    bone_id,
                    rotation_limits_deg,
                    inherit_rotation,
                    inherit_scale,
                    connected,
                    deform,
                    spring_stiffness,
                    spring_damping,
                    lod_level,
                    physics_collider,
                },
            )?;
            Ok(json!({ "ok": true, "bone_id": bone_id.0 }))
        }
        "character_set_constraint" => {
            let cname = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            if parse_opt_bool_default(args, "remove", false)? {
                history.execute(
                    scene,
                    Command::RemoveRigConstraint {
                        name: cname.clone(),
                    },
                )?;
                return Ok(json!({ "ok": true, "name": cname, "removed": true }));
            }
            let kind = args
                .get("kind")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'kind'".into()))?;
            let weight = parse_opt_f32_finite(args, "weight", 1.0)?;
            if !(0.0..=1.0).contains(&weight) {
                return Err(AiError::InvalidArguments(
                    "'weight' must be finite in 0.0..=1.0".into(),
                ));
            }
            let constraint = match kind {
                "ik_fk_blend" => tessel_core::BoneConstraint::IkFkBlend {
                    name: cname.clone(),
                    root: parse_bone_id(args, "root")?,
                    mid: parse_bone_id(args, "mid")?,
                    end: parse_bone_id(args, "end")?,
                    target: parse_opt_vec3(args, "target")?
                        .ok_or_else(|| AiError::InvalidArguments("missing 'target'".into()))?,
                    pole: if args.get("pole").is_some_and(|v| !v.is_null()) {
                        parse_opt_vec3(args, "pole")?
                    } else {
                        None
                    },
                    weight,
                },
                "look_at" => {
                    let up = if args.get("up").is_some_and(|v| !v.is_null()) {
                        parse_opt_vec3(args, "up")?.unwrap_or(glam::Vec3::Y)
                    } else {
                        glam::Vec3::Y
                    };
                    if up.length_squared() <= 1e-8 {
                        return Err(AiError::InvalidArguments(
                            "'up' vector must be non-zero".into(),
                        ));
                    }
                    tessel_core::BoneConstraint::LookAt {
                        name: cname.clone(),
                        bone_id: parse_bone_id(args, "bone_id")?,
                        target: parse_opt_vec3(args, "target")?
                            .ok_or_else(|| AiError::InvalidArguments("missing 'target'".into()))?,
                        up,
                        influence: weight,
                    }
                }
                "copy_transform" => tessel_core::BoneConstraint::CopyTransform {
                    name: cname.clone(),
                    bone_id: parse_bone_id(args, "bone_id")?,
                    source_bone_id: parse_bone_id(args, "source_bone_id")?,
                    influence: weight,
                },
                other => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported constraint kind '{other}'"
                    )))
                }
            };
            history.execute(scene, Command::UpsertRigConstraint { constraint })?;
            Ok(json!({ "ok": true, "name": cname, "kind": kind }))
        }
        "character_set_socket" => {
            let sname = args
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'name'".into()))?
                .to_string();
            if parse_opt_bool_default(args, "remove", false)? {
                history.execute(
                    scene,
                    Command::RemoveRigSocket {
                        name: sname.clone(),
                    },
                )?;
                return Ok(json!({ "ok": true, "name": sname, "removed": true }));
            }
            let bone_id = parse_bone_id(args, "bone_id")?;
            let pos = parse_opt_vec3(args, "position")?.unwrap_or(glam::Vec3::ZERO);
            let rot = if args.get("rotation_deg").is_some_and(|v| !v.is_null()) {
                parse_rotation_deg(args)?
            } else {
                glam::Quat::IDENTITY
            };
            let scale = parse_opt_vec3(args, "scale")?.unwrap_or(glam::Vec3::ONE);
            if scale.x <= 1e-6 || scale.y <= 1e-6 || scale.z <= 1e-6 {
                return Err(AiError::InvalidArguments(
                    "'scale' components must be > 0".into(),
                ));
            }
            history.execute(
                scene,
                Command::UpsertRigSocket {
                    socket: tessel_core::RigSocket {
                        name: sname.clone(),
                        bone_id,
                        local_offset: tessel_core::Transform {
                            translation: pos,
                            rotation: rot,
                            scale,
                        },
                    },
                },
            )?;
            Ok(json!({ "ok": true, "name": sname, "bone_id": bone_id.0 }))
        }
        "character_pose_preset" => {
            let action = args
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'action'".into()))?;
            match action {
                "save" => {
                    let pname = args
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                        .to_string();
                    history.execute(
                        scene,
                        Command::SavePosePreset {
                            name: pname.clone(),
                        },
                    )?;
                    Ok(json!({ "ok": true, "action": "save", "name": pname }))
                }
                "apply" => {
                    let pname = args
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                        .to_string();
                    let flipped = parse_opt_bool_default(args, "flipped", false)?;
                    history.execute(
                        scene,
                        Command::ApplyPosePreset {
                            name: pname.clone(),
                            flipped,
                        },
                    )?;
                    Ok(json!({ "ok": true, "action": "apply", "name": pname, "flipped": flipped }))
                }
                "delete" => {
                    let pname = args
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                        .to_string();
                    history.execute(
                        scene,
                        Command::DeletePosePreset {
                            name: pname.clone(),
                        },
                    )?;
                    Ok(json!({ "ok": true, "action": "delete", "name": pname }))
                }
                "mirror" => {
                    let left_to_right = parse_opt_bool_default(args, "left_to_right", true)?;
                    history.execute(scene, Command::MirrorRigPose { left_to_right })?;
                    Ok(json!({ "ok": true, "action": "mirror", "left_to_right": left_to_right }))
                }
                other => Err(AiError::InvalidArguments(format!(
                    "unsupported action '{other}'; use save|apply|mirror|delete"
                ))),
            }
        }
        "character_bake_spring_bones" => {
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let fps = parse_opt_f32_finite(args, "fps", 24.0)?;
            if !(1.0..=120.0).contains(&fps) {
                return Err(AiError::InvalidArguments(
                    "'fps' must be in 1.0..=120.0".into(),
                ));
            }
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
            let baked = tessel_core::bake_spring_bones(rig, clip_index, fps).ok_or_else(|| {
                AiError::InvalidArguments(
                    "no bones with spring_stiffness > 0 or invalid clip_index".into(),
                )
            })?;
            let clip_name = baked.name.clone();
            history.execute(
                scene,
                Command::ReplaceAnimationClip {
                    clip_index,
                    clip: baked,
                    activate: false,
                },
            )?;
            Ok(json!({ "ok": true, "clip_index": clip_index, "clip_name": clip_name }))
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
        "character_apply_foot_roll" => {
            let heel_id = parse_bone_id(args, "heel_id")?;
            let ball_id = parse_bone_id(args, "ball_id")?;
            let toe_id = parse_bone_id(args, "toe_id")?;
            let roll_deg = args
                .get("roll_deg")
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing finite numeric 'roll_deg'".into())
                })?;
            if !(-60.0..=90.0).contains(&roll_deg) {
                return Err(AiError::InvalidArguments(
                    "'roll_deg' must be in -60.0..=90.0".into(),
                ));
            }
            history.execute(
                scene,
                Command::ApplyFootRoll {
                    heel_id,
                    ball_id,
                    toe_id,
                    roll_deg,
                },
            )?;
            Ok(json!({ "ok": true, "roll_deg": roll_deg }))
        }
        "character_export_rig" => {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'filename'".into()))?;
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig in scene".into()))?;
            std::fs::create_dir_all(allowed_export_dir).map_err(tessel_io::IoError::from)?;
            let canon_allowed =
                std::fs::canonicalize(allowed_export_dir).map_err(tessel_io::IoError::from)?;
            let target = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            if target.is_dir()
                || target == allowed_export_dir
                || target == canon_allowed
                || !matches!(
                    target.components().next_back(),
                    Some(std::path::Component::Normal(_))
                )
            {
                return Err(AiError::InvalidArguments(
                    "'filename' must be a file path inside the export directory".into(),
                ));
            }
            let has_json_ext = target
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if !has_json_ext {
                return Err(AiError::InvalidArguments(
                    "'filename' must end with '.tesselrig.json' or '.json'".into(),
                ));
            }
            let fallback_name = target
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("TesselRig")
                .trim_end_matches(".tesselrig");
            let template_name = match args.get("name") {
                None | Some(Value::Null) => fallback_name,
                Some(Value::String(s)) => {
                    let t = s.trim();
                    if t.is_empty() {
                        fallback_name
                    } else {
                        t
                    }
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments("'name' must be a string".into()));
                }
            };
            let bytes = tessel_io::export_rig_json_bytes(rig, template_name)?;
            tessel_io::write_sandbox_bytes_atomic(allowed_export_dir, &target, &bytes, is_ws)?;
            let out_path = match active_workspace {
                Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, &target),
                None => target.display().to_string(),
            };
            Ok(json!({
                "ok": true,
                "output_path": out_path,
                "file_size_bytes": bytes.len(),
                "bone_count": rig.bones.len(),
                "animation_count": rig.animations.len()
            }))
        }
        "character_import_rig" => {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing non-empty 'filename'".into()))?;
            let preserve_unrigged = parse_opt_bool_default(args, "preserve_unrigged", true)?;
            let target = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            let mut imported = tessel_io::import_rig_from_path(&target)?;
            if preserve_unrigged {
                if let Some(existing) = scene.character_rig.as_ref() {
                    imported.unrigged_nodes = existing
                        .unrigged_nodes
                        .iter()
                        .copied()
                        .filter(|nid| scene.nodes.contains_key(nid))
                        .collect();
                    imported.smooth_skinned_voxel_nodes = existing
                        .smooth_skinned_voxel_nodes
                        .iter()
                        .copied()
                        .filter(|nid| scene.nodes.contains_key(nid))
                        .collect();
                }
            }
            let bone_count = imported.bones.len();
            let animation_count = imported.animations.len();
            let bone_names: Vec<String> = imported.bones.iter().map(|b| b.name.clone()).collect();
            history.execute(
                scene,
                Command::SetCharacterRig {
                    rig: Some(imported),
                },
            )?;
            let out_path = match active_workspace {
                Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, &target),
                None => target.display().to_string(),
            };
            Ok(json!({
                "ok": true,
                "path": out_path,
                "bone_count": bone_count,
                "animation_count": animation_count,
                "bones": bone_names
            }))
        }
        "character_apply_anatomical_limits" => {
            super::character_m5::execute_apply_anatomical_limits(args, scene, history)
        }
        "character_evaluate_balance" => super::character_m5::execute_evaluate_balance(args, scene),
        "character_generate_gait_clip" => {
            super::character_m5::execute_generate_gait_clip(args, scene, history)
        }
        "character_generate_action_clip" => {
            super::character_m5::execute_generate_action_clip(args, scene, history)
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
