use std::ops::Range;

use glam::{Mat4, Vec3};

use crate::human_clay::{human_clay_status_tint, human_clay_world_matrix};
use crate::overlay_pass::WalkthroughCapsuleOverlay;
use crate::vertex::{pack_vec3_scalar_snorm8, StructuralVertex, STRUCTURAL_FLAG_VOXEL};

/// Number of articulated body segments in the Voxel Character proxy:
/// 0: Head+Visor+Neck+Torso+Pelvis, 1: Left Arm, 2: Right Arm,
/// 3: Left Thigh, 4: Left Shin+Boot, 5: Right Thigh, 6: Right Shin+Boot.
pub const VOXEL_CHAR_PART_COUNT: usize = 7;

/// Micro-voxel grid unit (`32` vertical units = exact unit height `1.0`).
const U: f32 = 1.0 / 32.0;

const PIVOT_PELVIS: Vec3 = Vec3::new(0.0, 16.5 * U, 0.0);
const PIVOT_SHOULDER_L: Vec3 = Vec3::new(-4.0 * U, 24.0 * U, 0.0);
const PIVOT_SHOULDER_R: Vec3 = Vec3::new(4.0 * U, 24.0 * U, 0.0);
const PIVOT_HIP_L: Vec3 = Vec3::new(-1.5 * U, 15.0 * U, 0.0);
const PIVOT_KNEE_L: Vec3 = Vec3::new(-1.5 * U, 8.0 * U, 0.0);
const PIVOT_HIP_R: Vec3 = Vec3::new(1.5 * U, 15.0 * U, 0.0);
const PIVOT_KNEE_R: Vec3 = Vec3::new(1.5 * U, 8.0 * U, 0.0);

/// Static procedural unit-height (`y in [0.0, 1.0]`, facing `-Z`) articulated voxel-block
/// humanoid proxy mesh (`PV2`), compatible with `MeshPass` (`structural_clay.wgsl`).
pub struct VoxelCharacterMesh {
    pub vertices: Vec<StructuralVertex>,
    pub indices: Vec<u32>,
    /// Index buffer ranges for each of the [`VOXEL_CHAR_PART_COUNT`] articulated body parts.
    pub part_ranges: [Range<u32>; VOXEL_CHAR_PART_COUNT],
}

#[inline]
fn rotate_around_pivot(pivot: Vec3, rot: Mat4) -> Mat4 {
    Mat4::from_translation(pivot) * rot * Mat4::from_translation(-pivot)
}

/// Computes the root world-space transform for the unit-height Voxel Character proxy from
/// `WalkthroughCapsuleOverlay` (`feet_position`, `height`, `radius`, `yaw`).
pub fn voxel_character_world_matrix(capsule: &WalkthroughCapsuleOverlay) -> Mat4 {
    human_clay_world_matrix(capsule)
}

/// Computes local articulated transforms (in unit proxy space) for all [`VOXEL_CHAR_PART_COUNT`]
/// voxel-block segments from the walkthrough walk cycle and grounded state.
pub fn voxel_character_part_local_matrices(
    capsule: &WalkthroughCapsuleOverlay,
) -> [Mat4; VOXEL_CHAR_PART_COUNT] {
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
        let body = Mat4::from_translation(Vec3::new(0.0, 0.03, 0.0))
            * rotate_around_pivot(PIVOT_PELVIS, Mat4::from_rotation_x(-0.08));
        (body, 0.42, 0.28, 0.52, -0.68, 0.20, -0.44)
    } else if blend <= 1e-4 {
        (Mat4::IDENTITY, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    } else {
        let s = phase.sin();
        let c = phase.cos();
        let bob_y = (s.abs() * 0.020) * blend;
        let lean_x = -0.055 * blend;
        let twist_y = s * 0.065 * blend;
        let body = Mat4::from_translation(Vec3::new(0.0, bob_y, 0.0))
            * rotate_around_pivot(
                PIVOT_PELVIS,
                Mat4::from_rotation_y(twist_y) * Mat4::from_rotation_x(lean_x),
            );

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

/// Computes world-space transforms for all [`VOXEL_CHAR_PART_COUNT`] articulated voxel segments.
pub fn voxel_character_part_world_matrices(
    capsule: &WalkthroughCapsuleOverlay,
) -> [Mat4; VOXEL_CHAR_PART_COUNT] {
    let root = voxel_character_world_matrix(capsule);
    let locals = voxel_character_part_local_matrices(capsule);
    std::array::from_fn(|i| root * locals[i])
}

/// Returns the per-instance tint multiplier encoding physical walkthrough status (`PV2`).
pub fn voxel_character_status_tint(capsule: &WalkthroughCapsuleOverlay) -> [f32; 4] {
    human_clay_status_tint(capsule)
}

/// Builds a crisp flat-shaded voxel-block unit-height (`y in [0.0, 1.0]`, facing `-Z`)
/// articulated humanoid proxy using compact 24-byte `StructuralVertex` records (`PV2`).
pub fn build_unit_voxel_character_mesh() -> VoxelCharacterMesh {
    let mut vertices = Vec::with_capacity(512);
    let mut indices = Vec::with_capacity(768);

    // Cool architectural voxel clay palette with clear visual contrast for visor/joints/boots.
    let voxel_main: [u8; 4] = [214, 222, 230, 255];
    let voxel_joint: [u8; 4] = [184, 194, 206, 255];
    let voxel_accent: [u8; 4] = [148, 160, 176, 255];
    let voxel_eye: [u8; 4] = [108, 120, 138, 255];

    // Part 0: Cubic head + visor/eyes (-Z indicator) + neck + torso + chest plate + pelvis
    let p0_start = indices.len() as u32;
    // Head cube (6u x 6u x 6u, crown at exact 32u = 1.0)
    push_voxel_box(
        &mut vertices,
        &mut indices,
        Vec3::new(-3.0 * U, 26.0 * U, -3.0 * U),
        Vec3::new(3.0 * U, 32.0 * U, 3.0 * U),
        voxel_main,
        0.96,
    );
    // Visor band facing -Z
    push_voxel_box(
        &mut vertices,
        &mut indices,
        Vec3::new(-2.5 * U, 28.0 * U, -3.5 * U),
        Vec3::new(2.5 * U, 30.0 * U, -3.0 * U),
        voxel_accent,
        0.90,
    );
    // Left & right crisp voxel eye blocks facing -Z
    for sign in [-1.0_f32, 1.0_f32] {
        let x_min = if sign < 0.0 { -2.0 * U } else { U };
        let x_max = if sign < 0.0 { -U } else { 2.0 * U };
        push_voxel_box(
            &mut vertices,
            &mut indices,
            Vec3::new(x_min, 28.5 * U, -4.0 * U),
            Vec3::new(x_max, 29.5 * U, -3.5 * U),
            voxel_eye,
            0.88,
        );
    }
    // Neck block
    push_voxel_box(
        &mut vertices,
        &mut indices,
        Vec3::new(-U, 25.0 * U, -U),
        Vec3::new(U, 26.0 * U, U),
        voxel_joint,
        0.86,
    );
    // Torso block (6u x 7u x 4u)
    push_voxel_box(
        &mut vertices,
        &mut indices,
        Vec3::new(-3.0 * U, 18.0 * U, -2.0 * U),
        Vec3::new(3.0 * U, 25.0 * U, 2.0 * U),
        voxel_main,
        0.94,
    );
    // Front chest plate accent (-Z)
    push_voxel_box(
        &mut vertices,
        &mut indices,
        Vec3::new(-2.0 * U, 21.0 * U, -2.5 * U),
        Vec3::new(2.0 * U, 24.0 * U, -2.0 * U),
        voxel_accent,
        0.96,
    );
    // Pelvis / belt block (6u x 3u x 4u)
    push_voxel_box(
        &mut vertices,
        &mut indices,
        Vec3::new(-3.0 * U, 15.0 * U, -2.0 * U),
        Vec3::new(3.0 * U, 18.0 * U, 2.0 * U),
        voxel_joint,
        0.86,
    );
    let p0_end = indices.len() as u32;

    // Part 1 (Left Arm) & Part 2 (Right Arm)
    let mut arm_ranges: [Range<u32>; 2] = [0..0, 0..0];
    for (idx, sign) in [-1.0_f32, 1.0_f32].into_iter().enumerate() {
        let start = indices.len() as u32;
        let (x0, x1) = if sign < 0.0 {
            (-5.0 * U, -3.0 * U)
        } else {
            (3.0 * U, 5.0 * U)
        };
        // Shoulder block
        push_voxel_box(
            &mut vertices,
            &mut indices,
            Vec3::new(x0, 23.0 * U, -U),
            Vec3::new(x1, 25.0 * U, U),
            voxel_joint,
            0.92,
        );
        // Upper arm & forearm block
        push_voxel_box(
            &mut vertices,
            &mut indices,
            Vec3::new(x0, 15.0 * U, -U),
            Vec3::new(x1, 23.0 * U, U),
            voxel_main,
            0.90,
        );
        // Hand cube
        push_voxel_box(
            &mut vertices,
            &mut indices,
            Vec3::new(x0, 13.0 * U, -U),
            Vec3::new(x1, 15.0 * U, U),
            voxel_accent,
            0.86,
        );
        let end = indices.len() as u32;
        arm_ranges[idx] = start..end;
    }

    // Parts 3..6: Left Thigh, Left Shin+Boot, Right Thigh, Right Shin+Boot
    let mut leg_ranges: [Range<u32>; 4] = [0..0, 0..0, 0..0, 0..0];
    for (side_idx, sign) in [-1.0_f32, 1.0_f32].into_iter().enumerate() {
        let (x0, x1) = if sign < 0.0 {
            (-2.5 * U, -0.5 * U)
        } else {
            (0.5 * U, 2.5 * U)
        };

        let thigh_start = indices.len() as u32;
        push_voxel_box(
            &mut vertices,
            &mut indices,
            Vec3::new(x0, 8.0 * U, -U),
            Vec3::new(x1, 15.0 * U, U),
            voxel_main,
            0.86,
        );
        let thigh_end = indices.len() as u32;

        let shin_start = indices.len() as u32;
        // Knee joint cube
        push_voxel_box(
            &mut vertices,
            &mut indices,
            Vec3::new(x0, 7.0 * U, -U),
            Vec3::new(x1, 8.0 * U, U),
            voxel_joint,
            0.84,
        );
        // Lower leg block
        push_voxel_box(
            &mut vertices,
            &mut indices,
            Vec3::new(x0, 2.0 * U, -U),
            Vec3::new(x1, 7.0 * U, U),
            voxel_main,
            0.82,
        );
        // Boot block (soles at exact y = 0.0, toes forward along -Z)
        push_voxel_box(
            &mut vertices,
            &mut indices,
            Vec3::new(x0, 0.0, -3.0 * U),
            Vec3::new(x1, 2.0 * U, U),
            voxel_accent,
            0.78,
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

    VoxelCharacterMesh {
        vertices,
        indices,
        part_ranges,
    }
}

fn make_voxel_vertex(pos: Vec3, normal: Vec3, ao: f32, clay_tint: [u8; 4]) -> StructuralVertex {
    StructuralVertex {
        position_bits: [pos.x.to_bits(), pos.y.to_bits(), pos.z.to_bits()],
        normal_ao: pack_vec3_scalar_snorm8(normal.to_array(), ao.clamp(0.20, 1.0)),
        clay_tint,
        structural_flags: STRUCTURAL_FLAG_VOXEL,
    }
}

/// Appends a crisp flat-shaded axis-aligned voxel block `[min, max]` with exact orthogonal
/// cardinal face normals and outward CCW triangle winding.
fn push_voxel_box(
    vertices: &mut Vec<StructuralVertex>,
    indices: &mut Vec<u32>,
    min: Vec3,
    max: Vec3,
    clay_tint: [u8; 4],
    ao_base: f32,
) {
    let faces: [([Vec3; 4], Vec3, f32); 6] = [
        // +X
        (
            [
                Vec3::new(max.x, min.y, max.z),
                Vec3::new(max.x, min.y, min.z),
                Vec3::new(max.x, max.y, min.z),
                Vec3::new(max.x, max.y, max.z),
            ],
            Vec3::X,
            0.92,
        ),
        // -X
        (
            [
                Vec3::new(min.x, min.y, min.z),
                Vec3::new(min.x, min.y, max.z),
                Vec3::new(min.x, max.y, max.z),
                Vec3::new(min.x, max.y, min.z),
            ],
            Vec3::NEG_X,
            0.92,
        ),
        // +Y
        (
            [
                Vec3::new(min.x, max.y, max.z),
                Vec3::new(max.x, max.y, max.z),
                Vec3::new(max.x, max.y, min.z),
                Vec3::new(min.x, max.y, min.z),
            ],
            Vec3::Y,
            1.00,
        ),
        // -Y
        (
            [
                Vec3::new(min.x, min.y, min.z),
                Vec3::new(max.x, min.y, min.z),
                Vec3::new(max.x, min.y, max.z),
                Vec3::new(min.x, min.y, max.z),
            ],
            Vec3::NEG_Y,
            0.74,
        ),
        // +Z
        (
            [
                Vec3::new(min.x, min.y, max.z),
                Vec3::new(max.x, min.y, max.z),
                Vec3::new(max.x, max.y, max.z),
                Vec3::new(min.x, max.y, max.z),
            ],
            Vec3::Z,
            0.90,
        ),
        // -Z
        (
            [
                Vec3::new(max.x, min.y, min.z),
                Vec3::new(min.x, min.y, min.z),
                Vec3::new(min.x, max.y, min.z),
                Vec3::new(max.x, max.y, min.z),
            ],
            Vec3::NEG_Z,
            0.94,
        ),
    ];

    for (corners, normal, face_ao) in faces {
        let base = vertices.len() as u32;
        let ao = (ao_base * face_ao).clamp(0.20, 1.0);
        for p in corners {
            vertices.push(make_voxel_vertex(p, normal, ao, clay_tint));
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::human_clay::WalkthroughHelperVisual;

    fn sample_voxel_capsule() -> WalkthroughCapsuleOverlay {
        WalkthroughCapsuleOverlay {
            feet_position: [2.0, 0.5, -3.0],
            height: 1.75,
            radius: 0.30,
            yaw: std::f32::consts::FRAC_PI_2,
            grounded: true,
            blocked_by_wall: false,
            visual: WalkthroughHelperVisual::VoxelCharacter,
            walk_phase: 0.0,
            walk_blend: 0.0,
        }
    }

    #[test]
    fn pv2_voxel_character_mesh_has_exact_bounds_facing_orthogonal_normals_and_ccw_winding() {
        let mesh = build_unit_voxel_character_mesh();
        assert!(!mesh.vertices.is_empty());
        assert!(!mesh.indices.is_empty());
        assert_eq!(mesh.indices.len() % 3, 0);

        let covered: u32 = mesh.part_ranges.iter().map(|r| r.end - r.start).sum();
        assert_eq!(covered as usize, mesh.indices.len());
        for range in &mesh.part_ranges {
            assert!(
                !range.is_empty(),
                "every articulated voxel body part must have indices"
            );
        }

        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &mesh.vertices {
            let p = Vec3::from_array(v.position());
            assert!(p.is_finite(), "voxel vertex position must be finite");
            assert_eq!(v.structural_flags, STRUCTURAL_FLAG_VOXEL);
            min = min.min(p);
            max = max.max(p);

            // Every vertex normal must be a crisp cardinal orthogonal cube normal (±X, ±Y, or ±Z).
            let nx = (f32::from(v.normal_ao[0]) / 127.0).clamp(-1.0, 1.0);
            let ny = (f32::from(v.normal_ao[1]) / 127.0).clamp(-1.0, 1.0);
            let nz = (f32::from(v.normal_ao[2]) / 127.0).clamp(-1.0, 1.0);
            let l1 = nx.abs() + ny.abs() + nz.abs();
            let linf = nx.abs().max(ny.abs()).max(nz.abs());
            assert!(
                (l1 - 1.0).abs() <= 1e-4 && (linf - 1.0).abs() <= 1e-4,
                "voxel block vertex normal must be orthogonal cardinal unit vector, got ({nx}, {ny}, {nz})"
            );
        }

        assert!(
            min.y.abs() <= 1e-5,
            "voxel character soles must rest on y = 0.0, got min.y = {}",
            min.y
        );
        assert!(
            (max.y - 1.0).abs() <= 1e-5,
            "voxel character head crown must reach y = 1.0, got max.y = {}",
            max.y
        );
        assert!(
            (min.x + max.x).abs() <= 1e-5,
            "voxel character must be symmetric in X: [{}, {}]",
            min.x,
            max.x
        );
        assert!(
            min.z.abs() > max.z.abs(),
            "visor/toes must extend farther along -Z (forward): min.z={}, max.z={}",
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
            assert!(
                cross.length_squared() > 1e-12,
                "voxel triangle must not be degenerate"
            );
            let n0 = Vec3::new(
                f32::from(v0.normal_ao[0]) / 127.0,
                f32::from(v0.normal_ao[1]) / 127.0,
                f32::from(v0.normal_ao[2]) / 127.0,
            );
            assert!(
                cross.dot(n0) > 0.0,
                "voxel triangle winding must be outward CCW: cross={cross:?}, n0={n0:?}"
            );
        }
    }

    #[test]
    fn pv2_voxel_character_status_tints_and_walk_cycle_articulate_cleanly() {
        let idle = sample_voxel_capsule();
        assert_eq!(
            WalkthroughHelperVisual::VoxelCharacter.label(),
            "Voxel Char"
        );
        assert!(WalkthroughHelperVisual::VoxelCharacter.is_solid());

        let idle_mats = voxel_character_part_local_matrices(&idle);
        for m in idle_mats {
            assert!(m.abs_diff_eq(Mat4::IDENTITY, 1e-5));
        }

        let stride = WalkthroughCapsuleOverlay {
            walk_phase: std::f32::consts::FRAC_PI_2,
            walk_blend: 1.0,
            ..idle
        };
        let stride_mats = voxel_character_part_local_matrices(&stride);
        let l_boot = stride_mats[4].transform_point3(Vec3::new(-1.5 * U, 0.0, 0.0));
        let r_boot = stride_mats[6].transform_point3(Vec3::new(1.5 * U, 0.0, 0.0));
        let l_hand = stride_mats[1].transform_point3(Vec3::new(-4.0 * U, 14.0 * U, 0.0));
        let r_hand = stride_mats[2].transform_point3(Vec3::new(4.0 * U, 14.0 * U, 0.0));
        assert!(
            l_boot.z < -0.10,
            "left boot should swing forward (-Z): {l_boot:?}"
        );
        assert!(
            r_boot.z > 0.10,
            "right boot should swing back (+Z): {r_boot:?}"
        );
        assert!(
            l_hand.z > 0.08,
            "left arm should counter-swing back (+Z): {l_hand:?}"
        );
        assert!(
            r_hand.z < -0.08,
            "right arm should counter-swing forward (-Z): {r_hand:?}"
        );

        let grounded_tint = voxel_character_status_tint(&idle);
        let airborne_tint = voxel_character_status_tint(&WalkthroughCapsuleOverlay {
            grounded: false,
            ..idle
        });
        let blocked_tint = voxel_character_status_tint(&WalkthroughCapsuleOverlay {
            blocked_by_wall: true,
            ..idle
        });
        assert_ne!(grounded_tint, airborne_tint);
        assert_ne!(grounded_tint, blocked_tint);
        assert!(blocked_tint[0] > blocked_tint[1] && blocked_tint[0] > blocked_tint[2]);
    }

    #[test]
    fn pv4_voxel_character_box_face_counts_proportions_and_world_transform_scale() {
        let mesh = build_unit_voxel_character_mesh();
        // Pure flat-shaded voxel cubes: every cube emits 6 quads (24 verts, 36 indices).
        assert_eq!(mesh.vertices.len() % 24, 0);
        assert_eq!(mesh.indices.len() % 36, 0);
        assert_eq!(mesh.vertices.len() / 4, mesh.indices.len() / 6);

        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &mesh.vertices {
            let p = Vec3::from_array(v.position());
            min = min.min(p);
            max = max.max(p);
        }
        let width = max.x - min.x;
        let depth = max.z - min.z;
        assert!(
            width > 0.20 && width <= 0.40,
            "voxel character width should stay humanoid-proportioned, got {width}"
        );
        assert!(
            depth > 0.15 && depth <= 0.30,
            "voxel character depth should stay humanoid-proportioned, got {depth}"
        );

        // World matrix scales unit-height [0, 1] to exact feet_position.y .. feet_position.y + height.
        let capsule = sample_voxel_capsule();
        let world = voxel_character_world_matrix(&capsule);
        let feet_w = world.transform_point3(Vec3::ZERO);
        let crown_w = world.transform_point3(Vec3::Y);
        assert!((feet_w.y - capsule.feet_position[1]).abs() <= 1e-4);
        assert!((crown_w.y - (capsule.feet_position[1] + capsule.height)).abs() <= 1e-4);

        // Non-finite walk parameters must sanitize cleanly without NaN transforms.
        let bad_capsule = WalkthroughCapsuleOverlay {
            walk_phase: f32::NAN,
            walk_blend: f32::INFINITY,
            ..capsule
        };
        for m in voxel_character_part_world_matrices(&bad_capsule) {
            assert!(
                m.to_cols_array().iter().all(|c| c.is_finite()),
                "voxel character part world matrix must remain finite on non-finite walk inputs"
            );
        }
    }
}
