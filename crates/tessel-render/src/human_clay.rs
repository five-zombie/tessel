use std::ops::Range;

use glam::{Mat4, Vec3};

use crate::overlay_pass::WalkthroughCapsuleOverlay;
use crate::vertex::{pack_vec3_scalar_snorm8, StructuralVertex, STRUCTURAL_FLAG_POLY};

/// Number of articulated body segments in the Human Clay mannequin:
/// 0: Torso+Head+Pelvis, 1: Left Arm, 2: Right Arm,
/// 3: Left Thigh, 4: Left Shin+Foot, 5: Right Thigh, 6: Right Shin+Foot.
pub const HUMAN_CLAY_PART_COUNT: usize = 7;

const PIVOT_PELVIS: Vec3 = Vec3::new(0.0, 0.56, 0.0);
const PIVOT_SHOULDER_L: Vec3 = Vec3::new(-0.122, 0.800, 0.0);
const PIVOT_SHOULDER_R: Vec3 = Vec3::new(0.122, 0.800, 0.0);
const PIVOT_HIP_L: Vec3 = Vec3::new(-0.052, 0.502, 0.0);
const PIVOT_KNEE_L: Vec3 = Vec3::new(-0.052, 0.278, -0.008);
const PIVOT_HIP_R: Vec3 = Vec3::new(0.052, 0.502, 0.0);
const PIVOT_KNEE_R: Vec3 = Vec3::new(0.052, 0.278, -0.008);

/// Visual display mode for `Spawn Character Helper` during `View Renderer` walkthroughs (`HC1–HC3`, `PV2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WalkthroughHelperVisual {
    /// Solid 3D matte clay humanoid mannequin rendered via `structural_clay.wgsl`.
    #[default]
    HumanClay,
    /// Solid 3D flat-shaded voxel-block humanoid proxy rendered via `structural_clay.wgsl` (`PV2`).
    VoxelCharacter,
    /// Legacy wireframe collision capsule & spine/arrow overlay for clearance debugging.
    WireframeCapsule,
}

impl WalkthroughHelperVisual {
    pub fn label(self) -> &'static str {
        match self {
            Self::HumanClay => "Human Clay",
            Self::VoxelCharacter => "Voxel Char",
            Self::WireframeCapsule => "Capsule Wire",
        }
    }

    pub fn is_solid(self) -> bool {
        matches!(self, Self::HumanClay | Self::VoxelCharacter)
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::HumanClay | Self::VoxelCharacter => Self::WireframeCapsule,
            Self::WireframeCapsule => Self::HumanClay,
        }
    }
}

/// Static procedural unit-height (`y in [0.0, 1.0]`, facing `-Z`) articulated Human Clay mesh (`HC1`).
pub struct HumanClayMesh {
    pub vertices: Vec<StructuralVertex>,
    pub indices: Vec<u32>,
    /// Index buffer ranges for each of the [`HUMAN_CLAY_PART_COUNT`] articulated body parts.
    pub part_ranges: [Range<u32>; HUMAN_CLAY_PART_COUNT],
}

/// Canonical `radius / height` ratio for `WalkthroughCharacterPreset::HumanStandard` (`0.30 / 1.75`).
const CANONICAL_RADIUS_HEIGHT_RATIO: f32 = 0.30 / 1.75;

/// Computes the root world-space transform for the unit-height Human Clay mannequin from
/// `WalkthroughCapsuleOverlay` (`feet_position`, `height`, `radius`, `yaw`).
///
/// Local `-Z` aligns with the walkthrough forward vector `(-yaw.sin(), 0.0, -yaw.cos())`,
/// local `y = 0.0` rests exactly at `feet_position.y`, and local `y = 1.0` sits at `feet_position.y + height`.
pub fn human_clay_world_matrix(capsule: &WalkthroughCapsuleOverlay) -> Mat4 {
    let feet = Vec3::from_array(capsule.feet_position);
    let feet = if feet.is_finite() { feet } else { Vec3::ZERO };
    let r = if capsule.radius.is_finite() {
        capsule.radius.clamp(0.10, 1.50)
    } else {
        0.30
    };
    let h = if capsule.height.is_finite() {
        capsule.height.clamp(r * 2.0 + 0.05, 5.0)
    } else {
        1.75
    };
    let yaw = if capsule.yaw.is_finite() {
        capsule.yaw
    } else {
        0.0
    };
    let width_scale = (r / CANONICAL_RADIUS_HEIGHT_RATIO).clamp(h * 0.60, h * 1.50);

    Mat4::from_translation(feet)
        * Mat4::from_rotation_y(yaw)
        * Mat4::from_scale(Vec3::new(width_scale, h, width_scale))
}

#[inline]
fn rotate_around_pivot(pivot: Vec3, rot: Mat4) -> Mat4 {
    Mat4::from_translation(pivot) * rot * Mat4::from_translation(-pivot)
}

/// Computes local articulated transforms (in unit mannequin space) for all [`HUMAN_CLAY_PART_COUNT`]
/// body segments from the walkthrough walk cycle and grounded state.
pub fn human_clay_part_local_matrices(
    capsule: &WalkthroughCapsuleOverlay,
) -> [Mat4; HUMAN_CLAY_PART_COUNT] {
    let phase = if capsule.walk_phase.is_finite() {
        capsule.walk_phase
    } else {
        0.0
    };
    let blend = if capsule.walk_blend.is_finite() {
        capsule.walk_blend.clamp(0.0, 1.0)
    } else {
        0.0
    };

    let (
        torso_mat,
        arm_l_pitch,
        arm_r_pitch,
        thigh_l_pitch,
        knee_l_pitch,
        thigh_r_pitch,
        knee_r_pitch,
    ) = if !capsule.grounded {
        // Crisp airborne jump pose: slight forward lean, knees tucked, arms slightly raised.
        let body = Mat4::from_translation(Vec3::new(0.0, 0.03, 0.0))
            * rotate_around_pivot(PIVOT_PELVIS, Mat4::from_rotation_x(-0.08));
        (body, 0.42, 0.28, 0.52, -0.68, 0.20, -0.44)
    } else if blend <= 1e-4 {
        (Mat4::IDENTITY, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    } else {
        let s = phase.sin();
        let c = phase.cos();
        // Vertical step bob peaks twice per full 2-step stride cycle.
        let bob_y = (s.abs() * 0.020) * blend;
        let lean_x = -0.055 * blend;
        let twist_y = s * 0.065 * blend;
        let body = Mat4::from_translation(Vec3::new(0.0, bob_y, 0.0))
            * rotate_around_pivot(
                PIVOT_PELVIS,
                Mat4::from_rotation_y(twist_y) * Mat4::from_rotation_x(lean_x),
            );

        // Positive rotation_x swings downward limbs forward (-Z); negative swings backward (+Z).
        // Knees only bend backward (negative pitch) during each leg's forward swing phase.
        let thigh_l = s * 0.60 * blend;
        let knee_l = -c.max(0.0) * 0.78 * blend;
        let thigh_r = -s * 0.60 * blend;
        let knee_r = -(-c).max(0.0) * 0.78 * blend;
        let arm_l = -s * 0.56 * blend;
        let arm_r = s * 0.56 * blend;
        (body, arm_l, arm_r, thigh_l, knee_l, thigh_r, knee_r)
    };

    let arm_l_mat =
        torso_mat * rotate_around_pivot(PIVOT_SHOULDER_L, Mat4::from_rotation_x(arm_l_pitch));
    let arm_r_mat =
        torso_mat * rotate_around_pivot(PIVOT_SHOULDER_R, Mat4::from_rotation_x(arm_r_pitch));

    let hip_bob_only = if !capsule.grounded {
        Mat4::from_translation(Vec3::new(0.0, 0.03, 0.0))
    } else if blend <= 1e-4 {
        Mat4::IDENTITY
    } else {
        Mat4::from_translation(Vec3::new(0.0, (phase.sin().abs() * 0.016) * blend, 0.0))
    };

    let thigh_l_mat =
        hip_bob_only * rotate_around_pivot(PIVOT_HIP_L, Mat4::from_rotation_x(thigh_l_pitch));
    let shin_l_mat =
        thigh_l_mat * rotate_around_pivot(PIVOT_KNEE_L, Mat4::from_rotation_x(knee_l_pitch));

    let thigh_r_mat =
        hip_bob_only * rotate_around_pivot(PIVOT_HIP_R, Mat4::from_rotation_x(thigh_r_pitch));
    let shin_r_mat =
        thigh_r_mat * rotate_around_pivot(PIVOT_KNEE_R, Mat4::from_rotation_x(knee_r_pitch));

    [
        torso_mat,
        arm_l_mat,
        arm_r_mat,
        thigh_l_mat,
        shin_l_mat,
        thigh_r_mat,
        shin_r_mat,
    ]
}

/// Computes world-space transforms for all [`HUMAN_CLAY_PART_COUNT`] articulated body segments.
pub fn human_clay_part_world_matrices(
    capsule: &WalkthroughCapsuleOverlay,
) -> [Mat4; HUMAN_CLAY_PART_COUNT] {
    let root = human_clay_world_matrix(capsule);
    let locals = human_clay_part_local_matrices(capsule);
    std::array::from_fn(|i| root * locals[i])
}

/// Returns the per-instance clay tint multiplier encoding physical walkthrough status (`HC2`).
pub fn human_clay_status_tint(capsule: &WalkthroughCapsuleOverlay) -> [f32; 4] {
    if capsule.blocked_by_wall {
        [1.22, 0.52, 0.48, 1.0]
    } else if capsule.grounded {
        [1.02, 0.99, 0.95, 1.0]
    } else {
        [1.18, 0.96, 0.52, 1.0]
    }
}

/// Builds a lightweight, anatomically proportioned unit-height (`y in [0.0, 1.0]`, facing `-Z`)
/// articulated matte clay humanoid mannequin using compact 24-byte `StructuralVertex` records (`HC1`).
pub fn build_unit_human_clay_mesh() -> HumanClayMesh {
    let mut vertices = Vec::with_capacity(900);
    let mut indices = Vec::with_capacity(3200);

    let clay_main: [u8; 4] = [224, 219, 212, 255];
    let clay_joint: [u8; 4] = [206, 200, 193, 255];
    let clay_accent: [u8; 4] = [184, 178, 170, 255];

    // Part 0: Head + visor + neck + upper torso + chest + pelvis
    let p0_start = indices.len() as u32;
    push_ellipsoid(
        &mut vertices,
        &mut indices,
        Vec3::new(0.0, 0.932, -0.004),
        Vec3::new(0.056, 0.068, 0.062),
        10,
        14,
        clay_main,
        0.96,
    );
    push_ellipsoid(
        &mut vertices,
        &mut indices,
        Vec3::new(0.0, 0.930, -0.056),
        Vec3::new(0.036, 0.018, 0.020),
        6,
        10,
        clay_accent,
        0.88,
    );
    push_tapered_limb(
        &mut vertices,
        &mut indices,
        Vec3::new(0.0, 0.822, 0.0),
        Vec3::new(0.0, 0.878, -0.002),
        [0.032, 0.030],
        [0.026, 0.026],
        10,
        clay_joint,
        0.86,
        0.92,
    );
    push_tapered_limb(
        &mut vertices,
        &mut indices,
        Vec3::new(0.0, 0.625, 0.0),
        Vec3::new(0.0, 0.832, 0.0),
        [0.078, 0.052],
        [0.114, 0.064],
        12,
        clay_main,
        0.90,
        0.98,
    );
    push_ellipsoid(
        &mut vertices,
        &mut indices,
        Vec3::new(0.0, 0.755, -0.052),
        Vec3::new(0.064, 0.044, 0.022),
        6,
        10,
        clay_main,
        0.98,
    );
    push_tapered_limb(
        &mut vertices,
        &mut indices,
        Vec3::new(0.0, 0.495, 0.0),
        Vec3::new(0.0, 0.632, 0.0),
        [0.082, 0.054],
        [0.080, 0.052],
        12,
        clay_joint,
        0.84,
        0.90,
    );
    let p0_end = indices.len() as u32;

    // Part 1 (Left Arm) & Part 2 (Right Arm)
    let mut arm_ranges: [Range<u32>; 2] = [0..0, 0..0];
    for (idx, sign) in [-1.0_f32, 1.0_f32].into_iter().enumerate() {
        let start = indices.len() as u32;
        let shoulder = Vec3::new(sign * 0.122, 0.800, 0.0);
        let elbow = Vec3::new(sign * 0.140, 0.642, 0.006);
        let wrist = Vec3::new(sign * 0.146, 0.495, -0.018);
        let hand_center = Vec3::new(sign * 0.146, 0.464, -0.026);

        push_ellipsoid(
            &mut vertices,
            &mut indices,
            shoulder,
            Vec3::splat(0.036),
            7,
            10,
            clay_joint,
            0.94,
        );
        push_tapered_limb(
            &mut vertices,
            &mut indices,
            elbow,
            shoulder,
            [0.027, 0.027],
            [0.033, 0.033],
            10,
            clay_main,
            0.88,
            0.94,
        );
        push_ellipsoid(
            &mut vertices,
            &mut indices,
            elbow,
            Vec3::splat(0.026),
            6,
            8,
            clay_joint,
            0.88,
        );
        push_tapered_limb(
            &mut vertices,
            &mut indices,
            wrist,
            elbow,
            [0.021, 0.021],
            [0.027, 0.027],
            10,
            clay_main,
            0.86,
            0.90,
        );
        push_ellipsoid(
            &mut vertices,
            &mut indices,
            hand_center,
            Vec3::new(0.018, 0.034, 0.026),
            6,
            8,
            clay_joint,
            0.86,
        );
        let end = indices.len() as u32;
        arm_ranges[idx] = start..end;
    }

    // Parts 3..6: Left Thigh, Left Shin+Foot, Right Thigh, Right Shin+Foot
    let mut leg_ranges: [Range<u32>; 4] = [0..0, 0..0, 0..0, 0..0];
    for (side_idx, sign) in [-1.0_f32, 1.0_f32].into_iter().enumerate() {
        let hip = Vec3::new(sign * 0.052, 0.502, 0.0);
        let knee = Vec3::new(sign * 0.052, 0.278, -0.008);
        let ankle = Vec3::new(sign * 0.052, 0.048, 0.006);

        let thigh_start = indices.len() as u32;
        push_ellipsoid(
            &mut vertices,
            &mut indices,
            hip,
            Vec3::splat(0.042),
            6,
            8,
            clay_joint,
            0.84,
        );
        push_tapered_limb(
            &mut vertices,
            &mut indices,
            knee,
            hip,
            [0.033, 0.034],
            [0.044, 0.044],
            10,
            clay_main,
            0.82,
            0.88,
        );
        let thigh_end = indices.len() as u32;

        let shin_start = indices.len() as u32;
        push_ellipsoid(
            &mut vertices,
            &mut indices,
            knee,
            Vec3::splat(0.032),
            6,
            8,
            clay_joint,
            0.82,
        );
        push_tapered_limb(
            &mut vertices,
            &mut indices,
            ankle,
            knee,
            [0.023, 0.024],
            [0.033, 0.034],
            10,
            clay_main,
            0.76,
            0.84,
        );
        push_rounded_foot(
            &mut vertices,
            &mut indices,
            sign * 0.052,
            0.000,
            0.050,
            0.030,
            -0.088,
            0.034,
            clay_accent,
        );
        let shin_end = indices.len() as u32;

        leg_ranges[side_idx * 2] = thigh_start..thigh_end;
        leg_ranges[side_idx * 2 + 1] = shin_start..shin_end;
    }

    let part_ranges = [
        p0_start..p0_end,
        arm_ranges[0].clone(),
        arm_ranges[1].clone(),
        leg_ranges[0].clone(),
        leg_ranges[1].clone(),
        leg_ranges[2].clone(),
        leg_ranges[3].clone(),
    ];

    HumanClayMesh {
        vertices,
        indices,
        part_ranges,
    }
}

fn make_vertex(pos: Vec3, normal: Vec3, ao: f32, clay_tint: [u8; 4]) -> StructuralVertex {
    let n = normal.normalize_or_zero();
    let n = if n.length_squared() > 1e-6 {
        n
    } else {
        Vec3::Y
    };
    StructuralVertex {
        position_bits: [pos.x.to_bits(), pos.y.to_bits(), pos.z.to_bits()],
        normal_ao: pack_vec3_scalar_snorm8(n.to_array(), ao.clamp(0.20, 1.0)),
        clay_tint,
        structural_flags: STRUCTURAL_FLAG_POLY,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_ellipsoid(
    vertices: &mut Vec<StructuralVertex>,
    indices: &mut Vec<u32>,
    center: Vec3,
    radii: Vec3,
    stacks: usize,
    slices: usize,
    clay_tint: [u8; 4],
    ao_base: f32,
) {
    let base = vertices.len() as u32;
    let inv_rx2 = 1.0 / (radii.x * radii.x).max(1e-8);
    let inv_ry2 = 1.0 / (radii.y * radii.y).max(1e-8);
    let inv_rz2 = 1.0 / (radii.z * radii.z).max(1e-8);

    for lat in 0..=stacks {
        let phi = std::f32::consts::PI * (lat as f32 / stacks as f32);
        let sin_phi = phi.sin();
        let cos_phi = phi.cos();
        let ao = (ao_base * (0.88 + 0.12 * (cos_phi * 0.5 + 0.5))).clamp(0.20, 1.0);
        for lon in 0..=slices {
            let theta = std::f32::consts::TAU * (lon as f32 / slices as f32);
            let dir = Vec3::new(sin_phi * theta.cos(), cos_phi, sin_phi * theta.sin());
            let local = Vec3::new(dir.x * radii.x, dir.y * radii.y, dir.z * radii.z);
            let normal = Vec3::new(local.x * inv_rx2, local.y * inv_ry2, local.z * inv_rz2);
            vertices.push(make_vertex(center + local, normal, ao, clay_tint));
        }
    }

    let stride = (slices + 1) as u32;
    for lat in 0..stacks as u32 {
        let r0 = base + lat * stride;
        let r1 = r0 + stride;
        for lon in 0..slices as u32 {
            if lat > 0 {
                indices.extend_from_slice(&[r0 + lon, r0 + lon + 1, r1 + lon]);
            }
            if lat + 1 < stacks as u32 {
                indices.extend_from_slice(&[r0 + lon + 1, r1 + lon + 1, r1 + lon]);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn push_tapered_limb(
    vertices: &mut Vec<StructuralVertex>,
    indices: &mut Vec<u32>,
    p0: Vec3,
    p1: Vec3,
    r0_xz: [f32; 2],
    r1_xz: [f32; 2],
    segs: usize,
    clay_tint: [u8; 4],
    ao0: f32,
    ao1: f32,
) {
    let delta = p1 - p0;
    let len = delta.length();
    if len <= 1e-6 {
        return;
    }
    let axis = delta / len;
    let ref_fwd = if axis.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
    let right = axis.cross(ref_fwd).normalize_or_zero();
    let forward = right.cross(axis).normalize_or_zero();

    let bot_ring = vertices.len() as u32;
    for i in 0..=segs {
        let theta = std::f32::consts::TAU * (i as f32 / segs as f32);
        let c = theta.cos();
        let s = theta.sin();
        let offset = right * (c * r0_xz[0]) + forward * (s * r0_xz[1]);
        let normal = right * (c / r0_xz[0].max(1e-5)) + forward * (s / r0_xz[1].max(1e-5));
        vertices.push(make_vertex(p0 + offset, normal, ao0, clay_tint));
    }

    let top_ring = vertices.len() as u32;
    for i in 0..=segs {
        let theta = std::f32::consts::TAU * (i as f32 / segs as f32);
        let c = theta.cos();
        let s = theta.sin();
        let offset = right * (c * r1_xz[0]) + forward * (s * r1_xz[1]);
        let normal = right * (c / r1_xz[0].max(1e-5)) + forward * (s / r1_xz[1].max(1e-5));
        vertices.push(make_vertex(p1 + offset, normal, ao1, clay_tint));
    }

    for i in 0..segs as u32 {
        let b0 = bot_ring + i;
        let b1 = bot_ring + i + 1;
        let t0 = top_ring + i;
        let t1 = top_ring + i + 1;
        indices.extend_from_slice(&[b0, t0, b1, t0, t1, b1]);
    }

    let bot_center = vertices.len() as u32;
    vertices.push(make_vertex(p0, -axis, ao0, clay_tint));
    let bot_cap_ring = vertices.len() as u32;
    for i in 0..=segs {
        let theta = std::f32::consts::TAU * (i as f32 / segs as f32);
        let offset = right * (theta.cos() * r0_xz[0]) + forward * (theta.sin() * r0_xz[1]);
        vertices.push(make_vertex(p0 + offset, -axis, ao0, clay_tint));
    }
    for i in 0..segs as u32 {
        indices.extend_from_slice(&[bot_center, bot_cap_ring + i, bot_cap_ring + i + 1]);
    }

    let top_center = vertices.len() as u32;
    vertices.push(make_vertex(p1, axis, ao1, clay_tint));
    let top_cap_ring = vertices.len() as u32;
    for i in 0..=segs {
        let theta = std::f32::consts::TAU * (i as f32 / segs as f32);
        let offset = right * (theta.cos() * r1_xz[0]) + forward * (theta.sin() * r1_xz[1]);
        vertices.push(make_vertex(p1 + offset, axis, ao1, clay_tint));
    }
    for i in 0..segs as u32 {
        indices.extend_from_slice(&[top_center, top_cap_ring + i + 1, top_cap_ring + i]);
    }
}

#[allow(clippy::too_many_arguments)]
fn push_rounded_foot(
    vertices: &mut Vec<StructuralVertex>,
    indices: &mut Vec<u32>,
    center_x: f32,
    y_min: f32,
    y_max: f32,
    half_w: f32,
    z_front: f32,
    z_back: f32,
    clay_tint: [u8; 4],
) {
    let x0 = center_x - half_w;
    let x1 = center_x + half_w;
    let y_toe = y_min + (y_max - y_min) * 0.62;

    let corners = [
        Vec3::new(x0, y_min, z_front),
        Vec3::new(x1, y_min, z_front),
        Vec3::new(x1, y_min, z_back),
        Vec3::new(x0, y_min, z_back),
        Vec3::new(x0, y_toe, z_front),
        Vec3::new(x1, y_toe, z_front),
        Vec3::new(x1, y_max, z_back),
        Vec3::new(x0, y_max, z_back),
    ];

    let faces: [([usize; 4], f32); 6] = [
        ([0, 1, 2, 3], 0.68),
        ([4, 7, 6, 5], 0.86),
        ([0, 4, 5, 1], 0.78),
        ([2, 6, 7, 3], 0.76),
        ([0, 3, 7, 4], 0.78),
        ([1, 5, 6, 2], 0.78),
    ];

    for (quad, ao) in faces {
        let p0 = corners[quad[0]];
        let p1 = corners[quad[1]];
        let p2 = corners[quad[2]];
        let p3 = corners[quad[3]];
        let normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        let base = vertices.len() as u32;
        vertices.push(make_vertex(p0, normal, ao, clay_tint));
        vertices.push(make_vertex(p1, normal, ao, clay_tint));
        vertices.push(make_vertex(p2, normal, ao, clay_tint));
        vertices.push(make_vertex(p3, normal, ao, clay_tint));
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_capsule() -> WalkthroughCapsuleOverlay {
        WalkthroughCapsuleOverlay {
            feet_position: [3.0, 1.25, -4.5],
            height: 1.75,
            radius: 0.30,
            yaw: std::f32::consts::FRAC_PI_2,
            grounded: true,
            blocked_by_wall: false,
            visual: WalkthroughHelperVisual::HumanClay,
            walk_phase: 0.0,
            walk_blend: 0.0,
        }
    }

    #[test]
    fn hc1_unit_human_clay_mesh_has_exact_height_grounding_facing_and_ccw_winding() {
        let mesh = build_unit_human_clay_mesh();
        assert!(!mesh.vertices.is_empty());
        assert!(!mesh.indices.is_empty());
        assert_eq!(mesh.indices.len() % 3, 0);

        let covered: u32 = mesh.part_ranges.iter().map(|r| r.end - r.start).sum();
        assert_eq!(covered as usize, mesh.indices.len());
        for r in &mesh.part_ranges {
            assert!(
                !r.is_empty(),
                "every articulated body part must have indices"
            );
        }

        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &mesh.vertices {
            let p = Vec3::from_array(v.position());
            assert!(p.is_finite(), "vertex position must be finite");
            min = min.min(p);
            max = max.max(p);
        }

        assert!(
            min.y.abs() <= 1e-4,
            "feet soles must rest on y = 0.0, got min.y = {}",
            min.y
        );
        assert!(
            (max.y - 1.0).abs() <= 1e-4,
            "head crown must reach y = 1.0, got max.y = {}",
            max.y
        );
        assert!(
            (min.x + max.x).abs() <= 1e-4,
            "human clay must be symmetric in X: [{}, {}]",
            min.x,
            max.x
        );
        assert!(
            min.z.abs() > max.z.abs(),
            "toes/visor should extend farther along -Z (forward): min.z={}, max.z={}",
            min.z,
            max.z
        );

        for tri in mesh.indices.as_chunks::<3>().0 {
            let v0 = mesh.vertices[tri[0] as usize];
            let v1 = mesh.vertices[tri[1] as usize];
            let v2 = mesh.vertices[tri[2] as usize];
            let p0 = Vec3::from_array(v0.position());
            let p1 = Vec3::from_array(v1.position());
            let p2 = Vec3::from_array(v2.position());
            let cross = (p1 - p0).cross(p2 - p0);
            if cross.length_squared() <= 1e-12 {
                continue;
            }
            let unpack = |n: [i8; 4]| {
                Vec3::new(
                    (n[0] as f32 / 127.0).clamp(-1.0, 1.0),
                    (n[1] as f32 / 127.0).clamp(-1.0, 1.0),
                    (n[2] as f32 / 127.0).clamp(-1.0, 1.0),
                )
            };
            let avg_n = (unpack(v0.normal_ao) + unpack(v1.normal_ao) + unpack(v2.normal_ao))
                .normalize_or_zero();
            assert!(
                cross.dot(avg_n) > 0.0,
                "triangle winding must be outward CCW: cross={cross:?}, avg_n={avg_n:?}"
            );
        }
    }

    #[test]
    fn hc2_human_clay_world_matrix_scales_height_and_aligns_yaw_forward() {
        let capsule = sample_capsule();
        let mat = human_clay_world_matrix(&capsule);
        let feet_world = mat.transform_point3(Vec3::ZERO);
        let crown_world = mat.transform_point3(Vec3::Y);
        assert!((feet_world - Vec3::new(3.0, 1.25, -4.5)).length() < 1e-4);
        assert!((crown_world - Vec3::new(3.0, 3.00, -4.5)).length() < 1e-4);

        let forward_world = mat.transform_vector3(Vec3::NEG_Z).normalize_or_zero();
        let expected_forward =
            Vec3::new(-capsule.yaw.sin(), 0.0, -capsule.yaw.cos()).normalize_or_zero();
        assert!(
            (forward_world - expected_forward).length() < 1e-4,
            "local -Z must map to walkthrough forward: got {forward_world:?}, expected {expected_forward:?}"
        );

        let grounded_tint = human_clay_status_tint(&capsule);
        let airborne_tint = human_clay_status_tint(&WalkthroughCapsuleOverlay {
            grounded: false,
            ..capsule
        });
        let blocked_tint = human_clay_status_tint(&WalkthroughCapsuleOverlay {
            blocked_by_wall: true,
            ..capsule
        });
        assert_ne!(grounded_tint, airborne_tint);
        assert_ne!(grounded_tint, blocked_tint);
        assert!(blocked_tint[0] > blocked_tint[1] && blocked_tint[0] > blocked_tint[2]);
    }

    #[test]
    fn articulated_walk_cycle_swings_opposite_limbs_bends_knee_and_poses_jump() {
        let idle = sample_capsule();
        let idle_mats = human_clay_part_local_matrices(&idle);
        for m in idle_mats {
            assert!(m.abs_diff_eq(Mat4::IDENTITY, 1e-5));
        }

        // Peak stride (phase = PI/2): left leg forward (-Z), right leg back (+Z),
        // left arm back (+Z), right arm forward (-Z).
        let stride = WalkthroughCapsuleOverlay {
            walk_phase: std::f32::consts::FRAC_PI_2,
            walk_blend: 1.0,
            ..idle
        };
        let stride_mats = human_clay_part_local_matrices(&stride);
        let l_foot = stride_mats[4].transform_point3(Vec3::new(-0.052, 0.02, 0.0));
        let r_foot = stride_mats[6].transform_point3(Vec3::new(0.052, 0.02, 0.0));
        let l_hand = stride_mats[1].transform_point3(Vec3::new(-0.146, 0.464, 0.0));
        let r_hand = stride_mats[2].transform_point3(Vec3::new(0.146, 0.464, 0.0));
        assert!(
            l_foot.z < -0.15,
            "left foot should swing forward (-Z): {l_foot:?}"
        );
        assert!(
            r_foot.z > 0.15,
            "right foot should swing back (+Z): {r_foot:?}"
        );
        assert!(
            l_hand.z > 0.10,
            "left arm should counter-swing back (+Z): {l_hand:?}"
        );
        assert!(
            r_hand.z < -0.10,
            "right arm should counter-swing forward (-Z): {r_hand:?}"
        );

        // Mid-swing (phase = 0): left knee bends backward (+Z) and lifts foot off y = 0.
        let swing = WalkthroughCapsuleOverlay {
            walk_phase: 0.0,
            walk_blend: 1.0,
            ..idle
        };
        let swing_mats = human_clay_part_local_matrices(&swing);
        let l_lifted = swing_mats[4].transform_point3(Vec3::new(-0.052, 0.0, 0.0));
        let r_planted = swing_mats[6].transform_point3(Vec3::new(0.052, 0.0, 0.0));
        assert!(
            l_lifted.z > 0.10 && l_lifted.y > 0.05,
            "swinging left knee should bend backward (+Z) and lift foot: {l_lifted:?}"
        );
        assert!(
            r_planted.y.abs() < 1e-3,
            "planted right foot should stay grounded at y=0: {r_planted:?}"
        );

        // Airborne jump pose tucks both knees and raises hands.
        let airborne = WalkthroughCapsuleOverlay {
            grounded: false,
            ..idle
        };
        let air_mats = human_clay_part_local_matrices(&airborne);
        let air_l_foot = air_mats[4].transform_point3(Vec3::new(-0.052, 0.0, 0.0));
        assert!(
            air_l_foot.y > 0.05,
            "airborne pose should tuck feet upward: {air_l_foot:?}"
        );
    }
}
