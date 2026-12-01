use std::collections::{BTreeMap, BTreeSet};

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::scene::{validate_node_name, NodeId, Transform, MAX_NODE_NAME_LEN};

use super::anim::{AnimationClip, BoneChannel};
use super::bone::Bone;
use super::constraints::safe_quat_normalize;
use super::ik::solve_chain_ik;
use super::nano::{BoneId, Keyframe, KeyframeInterpolation};
use super::rig::CharacterRig;

/// Specification for generating an `M × N` multi-chain cloth bone grid.
/// Each column `0..cols` forms a skeletal chain from row `0` (pinned root) to `rows - 1` (free tip).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoneGridSpec {
    pub prefix: String,
    pub cols: usize,
    pub rows: usize,
    pub origin: Vec3,
    pub width: f32,
    pub height: f32,
    #[serde(default = "default_axis_u")]
    pub axis_u: Vec3,
    #[serde(default = "default_axis_v")]
    pub axis_v: Vec3,
    #[serde(default)]
    pub parent_bone: Option<BoneId>,
    #[serde(default = "default_true")]
    pub pin_top_row: bool,
}

fn default_axis_u() -> Vec3 {
    Vec3::X
}

fn default_axis_v() -> Vec3 {
    -Vec3::Y
}

fn default_true() -> bool {
    true
}

impl Default for BoneGridSpec {
    fn default() -> Self {
        Self {
            prefix: "Cloth".to_string(),
            cols: 4,
            rows: 4,
            origin: Vec3::new(0.0, 1.4, -0.15),
            width: 0.6,
            height: 0.9,
            axis_u: default_axis_u(),
            axis_v: default_axis_v(),
            parent_bone: None,
            pin_top_row: true,
        }
    }
}

fn default_wave_freq() -> f32 {
    1.0
}

fn default_flutter() -> f32 {
    1.0
}

fn default_cloth_ik_iterations() -> u32 {
    12
}

fn default_cloth_ik_tolerance() -> f32 {
    1e-3
}

/// Deterministic kinematic wind/gravity bake parameters for a cloth bone grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClothWindParams {
    pub clip_name: String,
    pub wind_dir: Vec3,
    pub wind_strength: f32,
    pub gravity: f32,
    pub turbulence: f32,
    #[serde(default)]
    pub phase_offset: f32,
    pub duration_secs: f32,
    pub fps: f32,
    /// Cloth fabric stiffness in `0.0..=1.0` (`0.0` = loose/default, `1.0` = very stiff).
    #[serde(default)]
    pub stiffness: f32,
    /// Traveling wave cycles per clip duration (`0.1..=10.0`, default `1.0`).
    #[serde(default = "default_wave_freq")]
    pub wave_freq: f32,
    /// High-frequency secondary flutter multiplier (`0.0..=4.0`, default `1.0`).
    #[serde(default = "default_flutter")]
    pub flutter: f32,
    /// Per-frame CCD IK iteration cap (`1..=64`, default `12`).
    #[serde(default = "default_cloth_ik_iterations")]
    pub ik_iterations: u32,
    /// Per-frame CCD IK convergence tolerance (`1e-4..=1.0`, default `1e-3`).
    #[serde(default = "default_cloth_ik_tolerance")]
    pub ik_tolerance: f32,
    /// Keyframe interpolation mode written onto baked cloth keyframes (default `Linear`).
    #[serde(default)]
    pub interpolation: KeyframeInterpolation,
}

impl Default for ClothWindParams {
    fn default() -> Self {
        Self {
            clip_name: "ClothWind".to_string(),
            wind_dir: Vec3::new(0.0, 0.0, -1.0),
            wind_strength: 0.25,
            gravity: 0.15,
            turbulence: 0.12,
            phase_offset: 0.0,
            duration_secs: 2.0,
            fps: 12.0,
            stiffness: 0.0,
            wave_freq: default_wave_freq(),
            flutter: default_flutter(),
            ik_iterations: default_cloth_ik_iterations(),
            ik_tolerance: default_cloth_ik_tolerance(),
            interpolation: KeyframeInterpolation::Linear,
        }
    }
}

/// Result of creating a multi-chain cloth bone grid.
#[derive(Debug, Clone, PartialEq)]
pub struct BoneGridResult {
    /// Column-major grid: `columns[col][row] = BoneId`.
    pub columns: Vec<Vec<BoneId>>,
}

impl BoneGridResult {
    pub fn all_bone_ids(&self) -> Vec<BoneId> {
        self.columns
            .iter()
            .flat_map(|col| col.iter().copied())
            .collect()
    }
}

/// Creates an `M × N` cloth bone grid inside `rig`.
/// Each column is a parent-child chain (`r=0 -> r=1 -> ... -> r=rows-1`).
pub fn create_bone_grid(
    rig: &mut CharacterRig,
    spec: &BoneGridSpec,
) -> Result<BoneGridResult, CoreError> {
    const MAX_RIG_BONES: usize = 1024;
    if !spec.origin.is_finite()
        || !spec.width.is_finite()
        || !spec.height.is_finite()
        || !spec.axis_u.is_finite()
        || !spec.axis_v.is_finite()
        || spec.width < 0.01
        || spec.height < 0.01
        || !(2..=16).contains(&spec.cols)
        || !(2..=16).contains(&spec.rows)
    {
        return Err(CoreError::OutOfBounds);
    }
    let cols = spec.cols;
    let rows = spec.rows;
    if rig.bones.len().saturating_add(cols * rows) > MAX_RIG_BONES {
        return Err(CoreError::OutOfBounds);
    }
    let u_dir = spec.axis_u.normalize_or_zero();
    let v_dir = spec.axis_v.normalize_or_zero();
    if u_dir.length_squared() < 1e-6
        || v_dir.length_squared() < 1e-6
        || u_dir.cross(v_dir).length_squared() <= 1e-6
    {
        return Err(CoreError::OutOfBounds);
    }

    let prefix = if spec.prefix.trim().is_empty() {
        "Cloth".to_string()
    } else {
        validate_node_name(spec.prefix.trim())?
    };
    // Ensure generated `{prefix}_c15_r15` names stay within MAX_NODE_NAME_LEN.
    if prefix.chars().count() + 8 > MAX_NODE_NAME_LEN {
        return Err(CoreError::OutOfBounds);
    }

    let effective_parent = if spec.pin_top_row {
        spec.parent_bone
    } else {
        None
    };
    let parent_world = if let Some(pid) = effective_parent {
        if rig.bone(pid).is_none() {
            return Err(CoreError::OutOfBounds);
        }
        rig.world_rest_matrices()
            .get(&pid)
            .copied()
            .unwrap_or(glam::Mat4::IDENTITY)
    } else {
        glam::Mat4::IDENTITY
    };
    if parent_world.determinant().abs() <= 1e-8 {
        return Err(CoreError::OutOfBounds);
    }
    let parent_world_inv = parent_world.inverse();

    let mut next_id = match rig.bones.iter().map(|b| b.id.0).max() {
        Some(m) => m.checked_add(1).ok_or(CoreError::OutOfBounds)?,
        None => 0,
    };
    // Verify BoneId range won't overflow across the entire grid before mutating `rig`.
    let total_bones = u32::try_from(cols * rows).map_err(|_| CoreError::OutOfBounds)?;
    if total_bones > 0 && next_id.checked_add(total_bones - 1).is_none() {
        return Err(CoreError::OutOfBounds);
    }

    let row_step = spec.height / (rows - 1) as f32;
    let mut columns = Vec::with_capacity(cols);
    let mut new_bones = Vec::with_capacity(cols * rows);

    for c in 0..cols {
        let u_frac = if cols > 1 {
            c as f32 / (cols - 1) as f32 - 0.5
        } else {
            0.0
        };
        let mut col_ids = Vec::with_capacity(rows);
        let mut prev_world_pos = Vec3::ZERO;
        let mut prev_id = effective_parent;

        for r in 0..rows {
            let world_pos =
                spec.origin + u_dir * (u_frac * spec.width) + v_dir * (r as f32 * row_step);
            let local_pos = if r == 0 {
                parent_world_inv.transform_point3(world_pos)
            } else {
                // Local translation relative to parent bone (which has identity rest rotation)
                parent_world_inv.transform_vector3(world_pos - prev_world_pos)
            };
            if !local_pos.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let id = BoneId(next_id);
            next_id = next_id.saturating_add(1);
            let name = format!("{prefix}_c{c}_r{r}");
            let bone = Bone::new(
                id,
                name,
                prev_id,
                Transform {
                    translation: local_pos,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            );
            new_bones.push(bone);
            col_ids.push(id);
            prev_world_pos = world_pos;
            prev_id = Some(id);
        }
        columns.push(col_ids);
    }
    rig.bones.extend(new_bones);

    Ok(BoneGridResult { columns })
}

/// Assigns a mesh node's `bone_mask` to a subset of cloth grid cells (e.g. a cape/skirt panel).
pub fn assign_bone_grid_mask(rig: &mut CharacterRig, node_id: NodeId, bone_ids: Vec<BoneId>) {
    if bone_ids.is_empty() {
        rig.node_bone_masks.remove(&node_id);
    } else {
        rig.node_bone_masks.insert(node_id, bone_ids);
    }
}

/// Deterministically bakes kinematic cloth wind/gravity motion into an `AnimationClip`
/// by solving each column chain with multi-bone CCD IK (`solve_chain_ik`).
/// Returns the clip index written into `rig.animations`.
pub fn bake_cloth_grid_animation(
    rig: &mut CharacterRig,
    columns: &[Vec<BoneId>],
    params: &ClothWindParams,
) -> Result<usize, CoreError> {
    const MAX_RIG_CLIPS: usize = 256;
    if columns.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if !params.wind_dir.is_finite()
        || !params.wind_strength.is_finite()
        || !(-50.0..=50.0).contains(&params.wind_strength)
        || !params.gravity.is_finite()
        || !(-50.0..=50.0).contains(&params.gravity)
        || !params.turbulence.is_finite()
        || !(0.0..=50.0).contains(&params.turbulence)
        || !params.phase_offset.is_finite()
        || !params.duration_secs.is_finite()
        || !(0.1..=120.0).contains(&params.duration_secs)
        || !params.fps.is_finite()
        || !(1.0..=60.0).contains(&params.fps)
        || !params.stiffness.is_finite()
        || !(0.0..=1.0).contains(&params.stiffness)
        || !params.wave_freq.is_finite()
        || !(0.1..=10.0).contains(&params.wave_freq)
        || !params.flutter.is_finite()
        || !(0.0..=4.0).contains(&params.flutter)
        || !(1..=64).contains(&params.ik_iterations)
        || !params.ik_tolerance.is_finite()
        || !(1e-4..=1.0).contains(&params.ik_tolerance)
    {
        return Err(CoreError::OutOfBounds);
    }
    if let KeyframeInterpolation::CubicBezier { p1x, p1y, p2x, p2y } = params.interpolation {
        if !p1x.is_finite()
            || !p1y.is_finite()
            || !p2x.is_finite()
            || !p2y.is_finite()
            || !(0.0..=1.0).contains(&p1x)
            || !(0.0..=1.0).contains(&p2x)
            || !(-1.0..=2.0).contains(&p1y)
            || !(-1.0..=2.0).contains(&p2y)
        {
            return Err(CoreError::OutOfBounds);
        }
    }

    let clip_name = if params.clip_name.trim().is_empty() {
        "ClothWind".to_string()
    } else {
        validate_node_name(params.clip_name.trim())?
    };

    // Validate all column chains up front BEFORE mutating `rig`.
    let mut grid_bone_set = BTreeSet::new();
    for col in columns {
        if col.len() < 2 || col.len() > 32 {
            return Err(CoreError::OutOfBounds);
        }
        rig.bone(col[0]).ok_or(CoreError::OutOfBounds)?;
        grid_bone_set.insert(col[0]);
        for pair in col.windows(2) {
            let child = rig.bone(pair[1]).ok_or(CoreError::OutOfBounds)?;
            if child.parent != Some(pair[0]) {
                return Err(CoreError::OutOfBounds);
            }
            grid_bone_set.insert(pair[1]);
        }
    }
    let existing_clip_idx = rig.animations.iter().position(|c| c.name == clip_name);
    if existing_clip_idx.is_none() && rig.animations.len() >= MAX_RIG_CLIPS {
        return Err(CoreError::OutOfBounds);
    }

    let duration = params.duration_secs;
    let fps = params.fps;
    let steps = ((duration * fps).round() as usize).clamp(2, 240);
    let flex = 1.0 - params.stiffness * 0.9;
    let wave_freq = params.wave_freq;
    let flutter_amp = params.flutter;
    let ik_iterations = params.ik_iterations;
    let ik_tolerance = params.ik_tolerance;
    let wind_dir = params.wind_dir.normalize_or_zero();
    let wind_dir = if wind_dir.length_squared() < 1e-6 {
        Vec3::NEG_Z
    } else {
        wind_dir
    };
    let lateral = wind_dir.cross(Vec3::Y).normalize_or_zero();
    let lateral = if lateral.length_squared() < 1e-6 {
        Vec3::X
    } else {
        lateral
    };

    let rest_world = rig.world_rest_matrices();
    let rest_rots: BTreeMap<BoneId, Quat> = rig
        .bones
        .iter()
        .map(|b| (b.id, b.rest_local.rotation))
        .collect();
    let saved_poses: Vec<(BoneId, Transform)> =
        rig.bones.iter().map(|b| (b.id, b.pose_local)).collect();

    // Reset ALL rig bones to rest pose so rest-space targets match parent bone transforms.
    for b in &mut rig.bones {
        b.pose_local = b.rest_local;
    }

    let tau = std::f32::consts::TAU;
    let mut baked_keys: BTreeMap<BoneId, Vec<Keyframe>> = BTreeMap::new();
    let mut solve_err: Option<CoreError> = None;

    'outer: for step in 0..=steps {
        let frac = step as f32 / steps as f32;
        let t = if step == steps {
            duration
        } else {
            frac * duration
        };

        for (c_idx, col) in columns.iter().enumerate() {
            let (Some(&tip_id), Some(&root_id)) = (col.last(), col.first()) else {
                solve_err = Some(CoreError::OutOfBounds);
                break 'outer;
            };
            let (Some(&tip_rest_mat), Some(&root_rest_mat)) =
                (rest_world.get(&tip_id), rest_world.get(&root_id))
            else {
                solve_err = Some(CoreError::OutOfBounds);
                break 'outer;
            };

            let tip_rest = tip_rest_mat.transform_point3(Vec3::ZERO);
            let root_rest = root_rest_mat.transform_point3(Vec3::ZERO);
            let chain_len = (tip_rest - root_rest).length().max(0.05);

            // Deterministic traveling wave across columns so neighboring chains ripple smoothly
            let col_phase = c_idx as f32 * 0.65 + params.phase_offset;
            let wave = (frac * tau * wave_freq + col_phase).sin();
            let flutter = (frac * tau * wave_freq * 2.0 + col_phase * 1.7).cos();

            let wind_push =
                wind_dir * (params.wind_strength * flex * chain_len * (0.65 + 0.35 * wave));
            let turb_push =
                lateral * (params.turbulence * flex * flutter_amp * chain_len * flutter * 0.5);
            let grav_sag = Vec3::NEG_Y * (params.gravity * flex * chain_len * 0.25);

            let raw_target = tip_rest + wind_push + turb_push + grav_sag;
            if !raw_target.is_finite() {
                solve_err = Some(CoreError::OutOfBounds);
                break 'outer;
            }
            // Clamp target within chain reach from root so CCD converges cleanly
            let offset = raw_target - root_rest;
            let dist = offset.length();
            let target = if dist > chain_len * 0.98 {
                root_rest + offset.normalize_or_zero() * (chain_len * 0.98)
            } else {
                raw_target
            };

            match solve_chain_ik(rig, col, target, ik_iterations, ik_tolerance) {
                Ok(rotations) => {
                    for (bid, rot) in rotations {
                        let rest_rot = rest_rots.get(&bid).copied().unwrap_or(Quat::IDENTITY);
                        let delta_rot = safe_quat_normalize(rest_rot.inverse() * rot);
                        baked_keys.entry(bid).or_default().push(Keyframe {
                            time_secs: t,
                            translation: Vec3::ZERO,
                            rotation: delta_rot,
                            scale: Vec3::ONE,
                            interpolation: params.interpolation,
                        });
                    }
                }
                Err(err) => {
                    solve_err = Some(err);
                    break 'outer;
                }
            }
        }
    }

    // Always restore original live pose before returning (even on error).
    for (bid, pose) in saved_poses {
        if let Some(b) = rig.bone_mut(bid) {
            b.pose_local = pose;
        }
    }
    if let Some(err) = solve_err {
        return Err(err);
    }
    if baked_keys.is_empty() {
        return Err(CoreError::OutOfBounds);
    }

    let clip_idx = if let Some(idx) = existing_clip_idx {
        let clip = &mut rig.animations[idx];
        let cloth_only = clip
            .channels
            .iter()
            .all(|ch| grid_bone_set.contains(&ch.bone_id))
            && clip.morph_tracks.is_empty()
            && clip.visibility_tracks.is_empty()
            && clip.parent_switch_tracks.is_empty()
            && clip.node_transform_tracks.is_empty();
        if cloth_only {
            clip.duration_secs = duration;
        } else {
            clip.duration_secs = clip.duration_secs.max(duration);
        }
        idx
    } else {
        rig.animations
            .push(AnimationClip::new_empty(clip_name, duration));
        rig.animations.len() - 1
    };

    if let Some(clip) = rig.animations.get_mut(clip_idx) {
        for (bid, kfs) in baked_keys {
            if let Some(ch) = clip.channels.iter_mut().find(|c| c.bone_id == bid) {
                ch.keyframes = kfs;
            } else {
                clip.channels.push(BoneChannel {
                    bone_id: bid,
                    keyframes: kfs,
                });
            }
        }
    }

    Ok(clip_idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bone_grid_creates_columns_and_bakes_deterministic_wind_clip() {
        let mut rig = CharacterRig::default();
        let spec = BoneGridSpec {
            prefix: "Cape".to_string(),
            cols: 3,
            rows: 4,
            ..Default::default()
        };
        let grid = create_bone_grid(&mut rig, &spec).unwrap();
        assert_eq!(grid.columns.len(), 3);
        assert_eq!(grid.columns[0].len(), 4);
        assert_eq!(rig.bones.len(), 12);

        let params = ClothWindParams {
            clip_name: "CapeWind".to_string(),
            duration_secs: 1.0,
            fps: 6.0,
            ..Default::default()
        };
        let clip_idx = bake_cloth_grid_animation(&mut rig, &grid.columns, &params).unwrap();
        let clip = &rig.animations[clip_idx];
        assert_eq!(clip.name, "CapeWind");
        assert!(!clip.channels.is_empty());
        // Verify loop keyframes were written across multiple frames
        assert!(clip.channels[0].keyframes.len() >= 5);
    }

    #[test]
    fn cloth_wind_dynamic_params_stiffness_and_interpolation() {
        let defaults = ClothWindParams::default();
        assert_eq!(defaults.stiffness, 0.0);
        assert_eq!(defaults.wave_freq, 1.0);
        assert_eq!(defaults.flutter, 1.0);
        assert_eq!(defaults.ik_iterations, 12);
        assert_eq!(defaults.interpolation, KeyframeInterpolation::Linear);

        let mut loose_rig = CharacterRig::default();
        let grid_a = create_bone_grid(&mut loose_rig, &BoneGridSpec::default()).unwrap();
        let loose_idx = bake_cloth_grid_animation(
            &mut loose_rig,
            &grid_a.columns,
            &ClothWindParams {
                clip_name: "Loose".into(),
                wind_strength: 0.6,
                stiffness: 0.0,
                wave_freq: 2.0,
                flutter: 1.5,
                ik_iterations: 20,
                ik_tolerance: 5e-4,
                interpolation: KeyframeInterpolation::EaseInOut,
                duration_secs: 1.0,
                fps: 6.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            loose_rig.animations[loose_idx].channels[0].keyframes[0].interpolation,
            KeyframeInterpolation::EaseInOut
        );

        let mut stiff_rig = CharacterRig::default();
        let grid_b = create_bone_grid(&mut stiff_rig, &BoneGridSpec::default()).unwrap();
        let stiff_idx = bake_cloth_grid_animation(
            &mut stiff_rig,
            &grid_b.columns,
            &ClothWindParams {
                clip_name: "Stiff".into(),
                wind_strength: 0.6,
                stiffness: 0.95,
                wave_freq: 2.0,
                flutter: 1.5,
                duration_secs: 1.0,
                fps: 6.0,
                ..Default::default()
            },
        )
        .unwrap();

        let max_angle = |rig: &CharacterRig, idx: usize| -> f32 {
            rig.animations[idx]
                .channels
                .iter()
                .flat_map(|c| c.keyframes.iter())
                .map(|k| k.rotation.angle_between(Quat::IDENTITY))
                .fold(0.0_f32, f32::max)
        };
        assert!(
            max_angle(&stiff_rig, stiff_idx) < max_angle(&loose_rig, loose_idx),
            "higher cloth stiffness must reduce peak deflection"
        );
    }

    #[test]
    fn cloth_audit_regressions_collinear_axes_posed_parent_and_rebake_cleanup() {
        let mut rig = CharacterRig::humanoid_template();
        // Collinear axis_u and axis_v must be rejected
        assert!(create_bone_grid(
            &mut rig,
            &BoneGridSpec {
                prefix: "Bad".into(),
                axis_u: Vec3::X,
                axis_v: Vec3::new(-2.0, 0.0, 0.0),
                ..Default::default()
            }
        )
        .is_err());

        // Create cloth grid attached to Torso (bone 2), pose Torso before baking
        let spec = BoneGridSpec {
            prefix: "Cloak".into(),
            cols: 2,
            rows: 3,
            parent_bone: Some(BoneId(2)),
            ..Default::default()
        };
        let grid = create_bone_grid(&mut rig, &spec).unwrap();
        let posed_torso = Quat::from_rotation_x(0.8);
        rig.bone_mut(BoneId(2)).unwrap().pose_local.rotation = posed_torso;

        // Bake 2.0s clip then re-bake shorter 0.5s clip -> ghost keyframes must be cleared and pose restored
        let idx1 = bake_cloth_grid_animation(
            &mut rig,
            &grid.columns,
            &ClothWindParams {
                clip_name: "CloakWind".into(),
                duration_secs: 2.0,
                fps: 6.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            rig.bone(BoneId(2))
                .unwrap()
                .pose_local
                .rotation
                .angle_between(posed_torso)
                < 1e-5,
            "baking cloth must restore pre-existing live rig pose"
        );
        let idx2 = bake_cloth_grid_animation(
            &mut rig,
            &grid.columns,
            &ClothWindParams {
                clip_name: "CloakWind".into(),
                duration_secs: 0.5,
                fps: 6.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(idx1, idx2);
        let clip = &rig.animations[idx2];
        assert!((clip.duration_secs - 0.5).abs() < 1e-5);
        assert!(
            clip.channels
                .iter()
                .flat_map(|c| c.keyframes.iter())
                .all(|k| k.time_secs <= 0.5 + 1e-4),
            "re-baking shorter cloth clip must not leave ghost keyframes past 0.5s"
        );
    }
}
