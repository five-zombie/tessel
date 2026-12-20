//! MCP & Direct AI translator handlers for Phase M5 (`§2.7`–`§2.9`):
//! - `character_apply_anatomical_limits` (`humanoid` | `quadruped` | `avian` Swing-Twist limits + soft clamp)
//! - `character_evaluate_balance` (read-only Center of Mass + Foot Support Polygon + joint violation report)
//! - `character_generate_gait_clip` (Froude-number distance-driven `Walk`/`Jog`/`Sprint`/`Trot`/`Gallop` clip)
//! - `character_generate_action_clip` (`jump` | `side_hop` | `power_slide` | `kinetic_strike` | `landing_roll` | `vault_mantle`)

use glam::Vec2;
use serde_json::{json, Value};
use tessel_core::math::{
    anatomical_joint_profiles, apply_anatomical_limits_to_rig, apply_soft_joint_limit,
    bake_dynamic_action_clip, bake_rational_gait_clip, classify_parkour_obstacle,
    evaluate_center_of_mass_balance, evaluate_landing_roll, evaluate_power_slide,
    match_anatomical_profile, solve_jump_ballistics, AnatomySpecies, DynamicActionBakeKind,
    JumpBallisticsParams, KineticChainParams, MassPoint, PowerSlideParams, SideHopParams,
    SurfaceFrictionPreset,
};
use tessel_core::{Command, HistoryStack, SceneState, DEFAULT_GRAVITY_MPS2};

use super::helpers::{parse_opt_bool_default, parse_opt_f32_finite, parse_opt_str, parse_opt_u32};
use crate::error::AiError;

fn parse_species(args: &Value) -> Result<AnatomySpecies, AiError> {
    match parse_opt_str(args, "species")? {
        None => Ok(AnatomySpecies::Humanoid),
        Some(raw) => AnatomySpecies::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unknown species '{raw}'; expected 'humanoid', 'quadruped', or 'avian'"
            ))
        }),
    }
}

pub(super) fn execute_apply_anatomical_limits(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let species = parse_species(args)?;
    let clamp_pose = parse_opt_bool_default(args, "clamp_current_pose", true)?;
    let mut rig = scene
        .character_rig
        .clone()
        .ok_or_else(|| AiError::InvalidArguments("scene has no active character rig".into()))?;

    let (matched_bones, clamped_bones) =
        apply_anatomical_limits_to_rig(&mut rig, species, clamp_pose)?;
    let total_bones = rig.bones.len();

    history.execute(scene, Command::SetCharacterRig { rig: Some(rig) })?;

    Ok(json!({
        "ok": true,
        "species": species.as_str(),
        "total_bones": total_bones,
        "matched_bones": matched_bones,
        "clamped_bones": clamped_bones
    }))
}

pub(super) fn execute_evaluate_balance(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let species = parse_species(args)?;
    let rig = scene
        .character_rig
        .as_ref()
        .ok_or_else(|| AiError::InvalidArguments("scene has no active character rig".into()))?;
    if rig.bones.is_empty() {
        return Err(AiError::InvalidArguments(
            "active character rig has no bones".into(),
        ));
    }

    let world = rig.world_pose_matrices();
    let profiles = anatomical_joint_profiles(species);
    let mut masses = Vec::with_capacity(rig.bones.len());
    let mut foot_contacts = Vec::new();
    let mut lowest_y = f32::INFINITY;
    let mut joint_warnings = Vec::new();

    for bone in &rig.bones {
        let pos = world
            .get(&bone.id)
            .map(|m| m.transform_point3(glam::Vec3::ZERO))
            .unwrap_or(bone.pose_local.translation);
        let lower = bone.name.to_ascii_lowercase();
        let mass = if lower.contains("hips")
            || lower.contains("pelvis")
            || lower.contains("torso")
            || lower.contains("chest")
            || lower.contains("spine")
        {
            14.0
        } else if lower.contains("head") {
            5.0
        } else if lower.contains("thigh") || lower.contains("femur") || lower.contains("upperleg") {
            7.0
        } else if lower.contains("calf")
            || lower.contains("shin")
            || lower.contains("tibia")
            || lower.contains("lowerleg")
            || lower.contains("lower_leg")
        {
            3.5
        } else {
            1.5
        };
        masses.push(MassPoint {
            position: pos,
            mass,
        });
        lowest_y = lowest_y.min(pos.y);

        if lower.contains("foot")
            || lower.contains("toe")
            || lower.contains("ankle")
            || lower.contains("paw")
            || lower.contains("claw")
        {
            foot_contacts.push(Vec2::new(pos.x, pos.z));
        }

        if let Some(prof) = match_anatomical_profile(&bone.name, &profiles) {
            if let Ok(res) =
                apply_soft_joint_limit(bone.pose_local.rotation, prof.twist_axis, &prof.limit)
            {
                if res.was_clamped || res.in_soft_zone {
                    joint_warnings.push(json!({
                        "bone_id": bone.id.0,
                        "bone_name": bone.name,
                        "joint_key": prof.joint_key,
                        "raw_swing_ratio": res.raw_swing_ratio,
                        "raw_twist_ratio": res.raw_twist_ratio,
                        "in_soft_zone": res.in_soft_zone,
                        "exceeded_hard_limit": res.was_clamped
                    }));
                }
            }
        }
    }

    if foot_contacts.is_empty() {
        // Fallback: use lowest bones within 0.15m of ground level as contact points.
        for mp in &masses {
            if (mp.position.y - lowest_y).abs() <= 0.15 {
                foot_contacts.push(Vec2::new(mp.position.x, mp.position.z));
            }
        }
    }

    let balance = evaluate_center_of_mass_balance(&masses, &foot_contacts)?;
    Ok(json!({
        "ok": true,
        "species": species.as_str(),
        "center_of_mass": balance.center_of_mass.to_array(),
        "com_xz": balance.com_xz.to_array(),
        "total_mass": balance.total_mass,
        "support_polygon_vertices": balance.support_polygon_xz.len(),
        "is_balanced": balance.is_balanced,
        "signed_margin_m": balance.signed_margin_m,
        "joint_warnings": joint_warnings
    }))
}

pub(super) fn execute_generate_gait_clip(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let species = parse_species(args)?;
    let rig = scene
        .character_rig
        .as_ref()
        .ok_or_else(|| AiError::InvalidArguments("scene has no active character rig".into()))?;
    if rig.bones.is_empty() {
        return Err(AiError::InvalidArguments(
            "active character rig has no bones".into(),
        ));
    }

    let speed_mps = parse_opt_f32_finite(args, "speed_mps", 1.45)?;
    let leg_length_m = parse_opt_f32_finite(args, "leg_length_m", 0.90)?;
    let duration_secs = parse_opt_f32_finite(args, "duration_secs", 1.2)?;
    let fps = parse_opt_u32(args, "fps", 24)?.clamp(6, 60);
    let activate = parse_opt_bool_default(args, "activate", true)?;
    let default_name = format!("{}_gait", species.as_str());
    let clip_name = parse_opt_str(args, "name")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&default_name)
        .to_string();

    let (clip, summary) = bake_rational_gait_clip(
        rig,
        species,
        speed_mps,
        leg_length_m,
        duration_secs,
        fps,
        &clip_name,
    )?;
    let actual_duration_secs = clip.duration_secs;
    let channels = clip.channels.len();

    history.execute(scene, Command::UpsertAnimationClip { clip, activate })?;
    let clip_index = scene
        .character_rig
        .as_ref()
        .and_then(|r| r.animations.iter().position(|c| c.name == clip_name))
        .unwrap_or(0);

    Ok(json!({
        "ok": true,
        "clip_index": clip_index,
        "name": clip_name,
        "species": species.as_str(),
        "gait_mode": summary.mode.as_str(),
        "froude_number": summary.froude_number,
        "stride_length_m": summary.stride_length_m,
        "duty_factor": summary.duty_factor,
        "duration_secs": actual_duration_secs,
        "channels": channels
    }))
}

pub(super) fn execute_generate_action_clip(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let rig = scene
        .character_rig
        .as_ref()
        .ok_or_else(|| AiError::InvalidArguments("scene has no active character rig".into()))?;
    if rig.bones.is_empty() {
        return Err(AiError::InvalidArguments(
            "active character rig has no bones".into(),
        ));
    }

    let action_str = args
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AiError::InvalidArguments(
                "missing 'action' ('jump', 'side_hop', 'power_slide', 'kinetic_strike', 'landing_roll', or 'vault_mantle')"
                    .into(),
            )
        })?
        .to_ascii_lowercase();
    let fps = parse_opt_u32(args, "fps", 24)?.clamp(6, 60);
    let activate = parse_opt_bool_default(args, "activate", true)?;

    let (action_kind, telemetry) = match action_str.as_str() {
        "jump" => {
            let params = JumpBallisticsParams {
                apex_height_m: parse_opt_f32_finite(args, "apex_height_m", 0.55)?,
                horizontal_speed_mps: parse_opt_f32_finite(args, "horizontal_speed_mps", 3.5)?,
                start_y: parse_opt_f32_finite(args, "start_y", 0.0)?,
                landing_y: parse_opt_f32_finite(args, "landing_y", 0.0)?,
                gravity: parse_opt_f32_finite(args, "gravity", DEFAULT_GRAVITY_MPS2)?,
            };
            let rep = solve_jump_ballistics(&params)?;
            (
                DynamicActionBakeKind::Jump(params),
                serde_json::to_value(rep)?,
            )
        }
        "side_hop" => {
            let dir = match parse_opt_str(args, "direction")? {
                None => 1.0,
                Some(raw) => {
                    let norm = super::helpers::normalize_strict_enum_str(raw, "direction")?;
                    match norm.as_str() {
                        "left" | "-x" | "l" => -1.0,
                        "right" | "+x" | "r" => 1.0,
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unknown side_hop direction '{other}'; expected left|right|+x|-x|l|r"
                            )));
                        }
                    }
                }
            };
            let params = SideHopParams {
                direction_sign: dir,
                lateral_distance_m: parse_opt_f32_finite(args, "lateral_distance_m", 1.4)?,
                hop_height_m: parse_opt_f32_finite(args, "hop_height_m", 0.35)?,
            };
            (
                DynamicActionBakeKind::SideHop(params),
                json!({
                    "direction_sign": params.direction_sign,
                    "lateral_distance_m": params.lateral_distance_m,
                    "hop_height_m": params.hop_height_m
                }),
            )
        }
        "power_slide" => {
            let friction = match parse_opt_str(args, "surface")? {
                Some(raw) => SurfaceFrictionPreset::parse(raw).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "unknown surface '{raw}'; expected 'ice', 'dirt', or 'concrete'"
                    ))
                })?,
                None => {
                    if args.get("mu").is_some_and(|v| !v.is_null()) {
                        SurfaceFrictionPreset::Custom(parse_opt_f32_finite(args, "mu", 0.5)?)
                    } else {
                        SurfaceFrictionPreset::Dirt
                    }
                }
            };
            let params = PowerSlideParams {
                initial_speed_mps: parse_opt_f32_finite(args, "initial_speed_mps", 6.5)?,
                slope_deg: parse_opt_f32_finite(args, "slope_deg", 0.0)?,
                friction,
                gravity: parse_opt_f32_finite(args, "gravity", DEFAULT_GRAVITY_MPS2)?,
            };
            let sample = evaluate_power_slide(0.5, &params)?;
            (
                DynamicActionBakeKind::PowerSlide(params),
                serde_json::to_value(sample)?,
            )
        }
        "kinetic_strike" => {
            let params = KineticChainParams {
                duration_secs: parse_opt_f32_finite(args, "duration_secs", 0.75)?,
                segment_delay_secs: parse_opt_f32_finite(args, "segment_delay_secs", 0.055)?,
                peak_omega_rad_s: parse_opt_f32_finite(args, "peak_omega_rad_s", 14.0)?,
                lever_length_m: parse_opt_f32_finite(args, "lever_length_m", 1.15)?,
            };
            (
                DynamicActionBakeKind::KineticStrike(params),
                json!({
                    "duration_secs": params.duration_secs,
                    "peak_tip_speed_mps": params.peak_omega_rad_s * params.lever_length_m
                }),
            )
        }
        "landing_roll" => {
            let fall_height_m = parse_opt_f32_finite(args, "fall_height_m", 2.6)?;
            let forward_speed_mps = parse_opt_f32_finite(args, "forward_speed_mps", 4.0)?;
            let rep = evaluate_landing_roll(fall_height_m, forward_speed_mps, 0.32);
            (
                DynamicActionBakeKind::LandingRoll {
                    fall_height_m,
                    forward_speed_mps,
                },
                serde_json::to_value(rep)?,
            )
        }
        "vault_mantle" => {
            let obstacle_height_m = parse_opt_f32_finite(args, "obstacle_height_m", 1.1)?;
            let character_height_m = parse_opt_f32_finite(args, "character_height_m", 1.75)?;
            let kind = classify_parkour_obstacle(obstacle_height_m, character_height_m);
            (
                DynamicActionBakeKind::VaultMantle {
                    obstacle_height_m,
                    character_height_m,
                },
                json!({
                    "obstacle_action": kind.as_str(),
                    "obstacle_height_m": obstacle_height_m,
                    "character_height_m": character_height_m
                }),
            )
        }
        other => {
            return Err(AiError::InvalidArguments(format!(
                "unknown action '{other}'; expected 'jump', 'side_hop', 'power_slide', 'kinetic_strike', 'landing_roll', or 'vault_mantle'"
            )));
        }
    };

    let clip_name = parse_opt_str(args, "name")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&action_str)
        .to_string();
    let clip = bake_dynamic_action_clip(rig, action_kind, fps, &clip_name)?;
    let duration_secs = clip.duration_secs;
    let channels = clip.channels.len();

    history.execute(scene, Command::UpsertAnimationClip { clip, activate })?;
    let clip_index = scene
        .character_rig
        .as_ref()
        .and_then(|r| r.animations.iter().position(|c| c.name == clip_name))
        .unwrap_or(0);

    Ok(json!({
        "ok": true,
        "clip_index": clip_index,
        "name": clip_name,
        "action": action_str,
        "duration_secs": duration_secs,
        "channels": channels,
        "telemetry": telemetry
    }))
}
