//! Pure 3D angle measurement and orientation alignment kernels (`SG1`, Issue #13):
//! - Three-point angle `A -> B -> C`
//! - Vector / edge-to-edge angle
//! - Face-to-face dihedral angle
//! - Relative object orientation angle
//! - Pure plane-matching and target-angle rotation solvers

use std::f32::consts::PI;

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::FaceId;

use super::super::nano::{
    ensure_finite_f32, ensure_finite_quat, ensure_finite_vec3, DET_EPSILON, MATH_EPSILON,
};
use super::super::transform::quat_to_euler_deg;
use super::SpatialMesh;

/// Angle report between two directions, edges, or three points (`A -> B -> C`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AngleReport {
    /// Unsigned angle in `[0.0, 180.0]` degrees.
    pub angle_deg: f32,
    /// Unsigned angle in `[0.0, PI]` radians.
    pub angle_rad: f32,
    /// Signed angle in `[-180.0, 180.0]` degrees when a reference normal is supplied.
    pub signed_angle_deg: Option<f32>,
    /// Signed angle in `[-PI, PI]` radians when a reference normal is supplied.
    pub signed_angle_rad: Option<f32>,
    /// Unit normal of the plane spanned by the two directions (`None` if collinear).
    pub plane_normal: Option<Vec3>,
}

impl AngleReport {
    /// Returns the acute undirected angle in `[0.0, 90.0]` degrees.
    #[inline]
    pub fn acute_angle_deg(&self) -> f32 {
        self.angle_deg.min(180.0 - self.angle_deg)
    }
}

/// Face-to-face dihedral angle report between two planes/faces.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DihedralAngleReport {
    /// Angle between the two outward face normals (`0` = coplanar same-facing, `90` = right angle).
    pub normal_angle_deg: f32,
    pub normal_angle_rad: f32,
    /// Interior dihedral angle (`180 - normal_angle_deg`; `90` for a cube edge, `180` for a flat sheet).
    pub interior_dihedral_deg: f32,
    pub interior_dihedral_rad: f32,
    /// Signed turn angle around `shared_edge_dir` in `[-180.0, 180.0]` degrees when provided.
    pub signed_angle_deg: Option<f32>,
    pub signed_angle_rad: Option<f32>,
}

/// Relative 3D orientation report between two object rotations `rot_a` and `rot_b`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RelativeOrientationReport {
    /// Shortest geodesic rotation angle from `rot_a` to `rot_b` in `[0.0, 180.0]` degrees.
    pub angle_deg: f32,
    pub angle_rad: f32,
    /// Unit world-space axis of shortest rotation (`None` when orientations match).
    pub axis: Option<Vec3>,
    /// Shortest-arc relative rotation `delta_q` such that `delta_q * rot_a == rot_b`.
    pub relative_rotation: Quat,
    /// Relative Euler delta `[rx, ry, rz]` in degrees (`EulerRot::YXZ`).
    pub euler_delta_deg: Vec3,
    /// Angular separation in degrees between corresponding local axes `[+X, +Y, +Z]`.
    pub axis_angles_deg: [f32; 3],
}

/// Measures the angle between two non-zero 3D direction vectors `dir_a` and `dir_b`
/// using numerically stable `atan2(||u x v||, u . v)`.
pub fn measure_angle_vectors(
    dir_a: Vec3,
    dir_b: Vec3,
    reference_normal: Option<Vec3>,
) -> Result<AngleReport, CoreError> {
    let u = normalize_non_zero(dir_a, "measure_angle_vectors")?;
    let v = normalize_non_zero(dir_b, "measure_angle_vectors")?;
    let cross = u.cross(v);
    let cross_len = cross.length();
    let dot = u.dot(v).clamp(-1.0, 1.0);
    let angle_rad = cross_len.atan2(dot);
    let plane_normal = (cross_len > MATH_EPSILON).then(|| cross / cross_len);

    let (signed_angle_rad, signed_angle_deg) = match reference_normal {
        Some(ref_n) => {
            let n = normalize_non_zero(ref_n, "measure_angle_vectors")?;
            let sr = cross.dot(n).atan2(dot);
            (Some(sr), Some(sr.to_degrees()))
        }
        None => (None, None),
    };

    Ok(AngleReport {
        angle_deg: angle_rad.to_degrees(),
        angle_rad,
        signed_angle_deg,
        signed_angle_rad,
        plane_normal,
    })
}

/// Measures the 3-point angle `A -> B -> C` at vertex `b` between rays `b -> a` and `b -> c`.
pub fn measure_angle_three_points(
    a: Vec3,
    b: Vec3,
    c: Vec3,
    reference_normal: Option<Vec3>,
) -> Result<AngleReport, CoreError> {
    let a = ensure_finite_vec3(a)?;
    let b = ensure_finite_vec3(b)?;
    let c = ensure_finite_vec3(c)?;
    measure_angle_vectors(a - b, c - b, reference_normal)
}

/// Measures the edge-to-edge angle between directed 3D segments `[a0, a1]` and `[b0, b1]`.
pub fn measure_angle_segments(
    a0: Vec3,
    a1: Vec3,
    b0: Vec3,
    b1: Vec3,
    reference_normal: Option<Vec3>,
) -> Result<AngleReport, CoreError> {
    let a0 = ensure_finite_vec3(a0)?;
    let a1 = ensure_finite_vec3(a1)?;
    let b0 = ensure_finite_vec3(b0)?;
    let b1 = ensure_finite_vec3(b1)?;
    measure_angle_vectors(a1 - a0, b1 - b0, reference_normal)
}

/// Measures the face-to-face dihedral angle from outward face normals `normal_a` and `normal_b`.
pub fn measure_dihedral_angle(
    normal_a: Vec3,
    normal_b: Vec3,
    shared_edge_dir: Option<Vec3>,
) -> Result<DihedralAngleReport, CoreError> {
    let na = normalize_non_zero(normal_a, "measure_dihedral_angle")?;
    let nb = normalize_non_zero(normal_b, "measure_dihedral_angle")?;
    let cross = na.cross(nb);
    let dot = na.dot(nb).clamp(-1.0, 1.0);
    let normal_angle_rad = cross.length().atan2(dot);
    let interior_dihedral_rad = (PI - normal_angle_rad).clamp(0.0, PI);

    let (signed_angle_rad, signed_angle_deg) = match shared_edge_dir {
        Some(edge) => {
            let e = normalize_non_zero(edge, "measure_dihedral_angle")?;
            let sr = cross.dot(e).atan2(dot);
            (Some(sr), Some(sr.to_degrees()))
        }
        None => (None, None),
    };

    Ok(DihedralAngleReport {
        normal_angle_deg: normal_angle_rad.to_degrees(),
        normal_angle_rad,
        interior_dihedral_deg: interior_dihedral_rad.to_degrees(),
        interior_dihedral_rad,
        signed_angle_deg,
        signed_angle_rad,
    })
}

/// Measures the dihedral angle between `face_a` of `mesh_a` and `face_b` of `mesh_b`
/// using area-averaged face normals.
pub fn measure_mesh_faces_dihedral(
    mesh_a: &SpatialMesh,
    face_a: FaceId,
    mesh_b: &SpatialMesh,
    face_b: FaceId,
) -> Result<DihedralAngleReport, CoreError> {
    let na = area_weighted_face_normal(mesh_a, face_a)?;
    let nb = area_weighted_face_normal(mesh_b, face_b)?;
    measure_dihedral_angle(na, nb, None)
}

/// Measures the relative rotation from orientation `rot_a` to orientation `rot_b`.
pub fn measure_relative_orientation(
    rot_a: Quat,
    rot_b: Quat,
) -> Result<RelativeOrientationReport, CoreError> {
    let qa = ensure_finite_quat(rot_a)?;
    let qb = ensure_finite_quat(rot_b)?;
    let mut delta = (qb * qa.conjugate()).normalize();
    if delta.w < 0.0 {
        delta = -delta;
    }

    let imag = Vec3::new(delta.x, delta.y, delta.z);
    let imag_len = imag.length();
    let angle_rad = 2.0 * imag_len.atan2(delta.w.clamp(-1.0, 1.0));
    let axis = (imag_len > MATH_EPSILON).then(|| imag / imag_len);
    let euler_delta_deg = quat_to_euler_deg(delta, EulerRot::YXZ)?;

    let axis_angle = |local_axis: Vec3| -> f32 {
        let va = qa * local_axis;
        let vb = qb * local_axis;
        va.cross(vb)
            .length()
            .atan2(va.dot(vb).clamp(-1.0, 1.0))
            .to_degrees()
    };

    Ok(RelativeOrientationReport {
        angle_deg: angle_rad.to_degrees(),
        angle_rad,
        axis,
        relative_rotation: delta,
        euler_delta_deg,
        axis_angles_deg: [
            axis_angle(Vec3::X),
            axis_angle(Vec3::Y),
            axis_angle(Vec3::Z),
        ],
    })
}

/// Computes the minimal-arc world rotation that aligns `source_normal` to `target_normal`
/// (or `-target_normal` when `anti_parallel == true`, e.g., mating two faces flush together).
pub fn compute_match_plane_rotation(
    current_rot: Quat,
    source_normal: Vec3,
    target_normal: Vec3,
    anti_parallel: bool,
) -> Result<Quat, CoreError> {
    let q = ensure_finite_quat(current_rot)?;
    let src = normalize_non_zero(source_normal, "compute_match_plane_rotation")?;
    let mut dst = normalize_non_zero(target_normal, "compute_match_plane_rotation")?;
    if anti_parallel {
        dst = -dst;
    }
    let delta = shortest_arc_quat(src, dst);
    Ok((delta * q).normalize())
}

/// Computes a new world rotation for an object currently at `current_rot` so that `source_dir`
/// forms `target_angle_deg` (`0..=180`) with `target_dir` around `pivot_axis` (or the plane normal
/// spanned by `source_dir` and `target_dir` when `pivot_axis` is `None`).
pub fn compute_align_angle_rotation(
    current_rot: Quat,
    source_dir: Vec3,
    target_dir: Vec3,
    target_angle_deg: f32,
    pivot_axis: Option<Vec3>,
) -> Result<Quat, CoreError> {
    let q = ensure_finite_quat(current_rot)?;
    let src = normalize_non_zero(source_dir, "compute_align_angle_rotation")?;
    let dst = normalize_non_zero(target_dir, "compute_align_angle_rotation")?;
    let target_deg = ensure_finite_f32(target_angle_deg)?;
    if !(0.0..=180.0).contains(&target_deg) {
        return Err(CoreError::OutOfBounds);
    }

    let current = measure_angle_vectors(src, dst, pivot_axis)?;
    let target_rad = target_deg.to_radians();

    let (axis, delta_rad) = if let Some(raw_axis) = pivot_axis {
        let ax = normalize_non_zero(raw_axis, "compute_align_angle_rotation")?;
        let signed = current.signed_angle_rad.unwrap_or(current.angle_rad);
        // Move `src` toward `dst` keeping the sign of the current offset (or positive when 0).
        let sign = if signed < 0.0 { -1.0 } else { 1.0 };
        let desired_signed = sign * target_rad;
        (ax, signed - desired_signed)
    } else {
        let ax = match current.plane_normal {
            Some(n) => n,
            None => deterministic_perpendicular(src),
        };
        // Positive rotation around `src x dst` moves `src` toward `dst`, reducing `angle_rad`.
        (ax, current.angle_rad - target_rad)
    };

    let delta = Quat::from_axis_angle(axis, delta_rad);
    Ok((delta * q).normalize())
}

fn area_weighted_face_normal(mesh: &SpatialMesh, face_id: FaceId) -> Result<Vec3, CoreError> {
    let mut sum = Vec3::ZERO;
    let mut found = false;
    for tri in mesh.triangles() {
        if tri.face_id == face_id {
            let Some([v0, v1, v2]) = mesh.triangle_positions(tri) else {
                continue;
            };
            sum += (v1 - v0).cross(v2 - v0);
            found = true;
        }
    }
    if !found {
        return Err(CoreError::OutOfBounds);
    }
    normalize_non_zero(sum, "measure_mesh_faces_dihedral")
}

fn normalize_non_zero(v: Vec3, operation: &str) -> Result<Vec3, CoreError> {
    let v = ensure_finite_vec3(v)?;
    let len_sq = v.length_squared();
    if len_sq <= DET_EPSILON {
        return Err(CoreError::InvalidGeometry {
            operation: operation.into(),
            reason: "direction or normal vector is zero-length".into(),
        });
    }
    Ok(v / len_sq.sqrt())
}

fn deterministic_perpendicular(unit_v: Vec3) -> Vec3 {
    let seed = if unit_v.x.abs() < 0.9 {
        Vec3::X
    } else {
        Vec3::Y
    };
    (seed - unit_v * seed.dot(unit_v)).normalize()
}

fn shortest_arc_quat(src: Vec3, dst: Vec3) -> Quat {
    let dot = src.dot(dst).clamp(-1.0, 1.0);
    if dot >= 1.0 - 1e-6 {
        return Quat::IDENTITY;
    }
    if dot <= -1.0 + 1e-6 {
        return Quat::from_axis_angle(deterministic_perpendicular(src), PI);
    }
    let cross = src.cross(dst);
    let angle = cross.length().atan2(dot);
    Quat::from_axis_angle(cross.normalize(), angle)
}
