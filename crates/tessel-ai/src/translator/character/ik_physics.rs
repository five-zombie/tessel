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
            let default_chain = match mode {
                tessel_core::StickGizmoMode::Twist | tessel_core::StickGizmoMode::RollTwist => 3,
                _ => 1,
            };
            let chain_len = parse_opt_usize(args, "chain_len", default_chain)?;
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
        "character_bake_spring_bones" => {
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or_else(|| AiError::InvalidArguments("no character rig applied".into()))?;
            let clip_index = resolve_clip_index_readonly(args, scene)?;
            let fps = parse_opt_f32_finite(args, "fps", 24.0)?;
            if !(1.0..=120.0).contains(&fps) {
                return Err(AiError::InvalidArguments(
                    "'fps' must be in 1.0..=120.0".into(),
                ));
            }
            let Some(base_clip) = rig.animations.get(clip_index) else {
                return Err(AiError::InvalidArguments(format!(
                    "animation clip index {clip_index} not found (rig has {} clip(s))",
                    rig.animations.len()
                )));
            };
            if !base_clip.duration_secs.is_finite() || base_clip.duration_secs <= 0.0 {
                return Err(AiError::InvalidArguments(format!(
                    "animation clip '{}' (index {clip_index}) has invalid duration_secs",
                    base_clip.name
                )));
            }
            let spring_bone_count = rig
                .bones
                .iter()
                .filter(|b| b.spring_stiffness > 0.0 && b.spring_stiffness.is_finite())
                .count();
            if spring_bone_count == 0 {
                return Err(AiError::InvalidArguments(
                    "no bones with spring_stiffness > 0 configured on the active rig (set spring_stiffness > 0 via character_rig action='set_bone_properties' first)".into(),
                ));
            }
            let baked = tessel_core::bake_spring_bones(rig, clip_index, fps).ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "failed to bake spring bones for clip '{}' (index {clip_index})",
                    base_clip.name
                ))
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
            Ok(json!({
                "ok": true,
                "clip_index": clip_index,
                "clip_name": clip_name,
                "spring_bones_baked": spring_bone_count
            }))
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
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
