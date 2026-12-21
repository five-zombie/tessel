use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};

use crate::error::CoreError;

use super::nano::{
    ensure_finite_mat4, ensure_finite_vec3, PivotAnchor, DET_EPSILON, MATH_EPSILON, MIN_SCALE,
};

/// Normalizes a quaternion safely, falling back to `Quat::IDENTITY` for degenerate or non-finite inputs.
#[inline]
pub fn safe_quat_normalize(q: Quat) -> Quat {
    if q.is_finite() && q.length_squared() > DET_EPSILON {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Builds a roll-free right-handed rotation quaternion whose local `+Z` axis points along
/// `direction` (matching Tessel / glTF 2.0 `+Z` forward convention).
///
/// When `reference_up` is `None`, defaults to `+Y` with automatic `+Z` fallback near the poles.
pub fn quat_from_direction(direction: Vec3, reference_up: Option<Vec3>) -> Result<Quat, CoreError> {
    if !direction.is_finite() || direction.length_squared() <= DET_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    let z_axis = direction.normalize();
    let up_hint = match reference_up {
        Some(u) if u.is_finite() && u.length_squared() > DET_EPSILON => u.normalize(),
        Some(_) => return Err(CoreError::OutOfBounds),
        None => Vec3::Y,
    };

    let mut x_axis = up_hint.cross(z_axis);
    if x_axis.length_squared() <= MATH_EPSILON {
        let fallback_up = if z_axis.y.abs() > 0.98 {
            Vec3::Z
        } else {
            Vec3::Y
        };
        x_axis = fallback_up.cross(z_axis);
    }
    if !x_axis.is_finite() || x_axis.length_squared() <= DET_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    let x_axis = x_axis.normalize();
    let y_axis = z_axis.cross(x_axis).normalize();
    let rot = Quat::from_mat3(&Mat3::from_cols(x_axis, y_axis, z_axis));
    if !rot.is_finite() || rot.length_squared() <= DET_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    Ok(rot.normalize())
}

/// Builds a roll-free right-handed rotation quaternion whose local `-Z` axis points along
/// `direction` (glTF 2.0 `KHR_lights_punctual` / camera forward convention).
pub fn quat_from_neg_z_direction(
    direction: Vec3,
    reference_up: Option<Vec3>,
) -> Result<Quat, CoreError> {
    quat_from_direction(-direction, reference_up)
}

/// Computes a roll-free orientation quaternion at `eye` looking toward `target` (local `+Z` forward).
pub fn look_at_quat(eye: Vec3, target: Vec3, up: Vec3) -> Result<Quat, CoreError> {
    ensure_finite_vec3(eye)?;
    ensure_finite_vec3(target)?;
    ensure_finite_vec3(up)?;
    quat_from_direction(target - eye, Some(up))
}

/// Converts Euler angles `[rx_deg, ry_deg, rz_deg]` (always indexed as X, Y, Z axes) to a
/// normalized quaternion using the specified `EulerRot` rotation order.
pub fn euler_deg_to_quat(deg: Vec3, order: EulerRot) -> Result<Quat, CoreError> {
    ensure_finite_vec3(deg)?;
    let rx = deg.x.to_radians();
    let ry = deg.y.to_radians();
    let rz = deg.z.to_radians();
    let (a, b, c) = match order {
        EulerRot::XYZ | EulerRot::XYZEx => (rx, ry, rz),
        EulerRot::XZY | EulerRot::XZYEx => (rx, rz, ry),
        EulerRot::YXZ | EulerRot::YXZEx => (ry, rx, rz),
        EulerRot::YZX | EulerRot::YZXEx => (ry, rz, rx),
        EulerRot::ZXY | EulerRot::ZXYEx => (rz, rx, ry),
        EulerRot::ZYX | EulerRot::ZYXEx => (rz, ry, rx),
        _ => return Err(CoreError::OutOfBounds),
    };
    let q = Quat::from_euler(order, a, b, c);
    if !q.is_finite() || q.length_squared() <= DET_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    Ok(q.normalize())
}

/// Converts a quaternion to Euler angles `[rx_deg, ry_deg, rz_deg]` (always indexed as X, Y, Z
/// axes) using the specified `EulerRot` rotation order.
pub fn quat_to_euler_deg(q: Quat, order: EulerRot) -> Result<Vec3, CoreError> {
    if !q.is_finite() || q.length_squared() <= DET_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    let (a, b, c) = q.normalize().to_euler(order);
    let (rx, ry, rz) = match order {
        EulerRot::XYZ | EulerRot::XYZEx => (a, b, c),
        EulerRot::XZY | EulerRot::XZYEx => (a, c, b),
        EulerRot::YXZ | EulerRot::YXZEx => (b, a, c),
        EulerRot::YZX | EulerRot::YZXEx => (c, a, b),
        EulerRot::ZXY | EulerRot::ZXYEx => (b, c, a),
        EulerRot::ZYX | EulerRot::ZYXEx => (c, b, a),
        _ => return Err(CoreError::OutOfBounds),
    };
    let deg = Vec3::new(rx.to_degrees(), ry.to_degrees(), rz.to_degrees());
    ensure_finite_vec3(deg)
}

/// Shortest-path spherical linear interpolation safe against non-finite or zero quaternions.
pub fn quat_slerp_safe(a: Quat, b: Quat, t: f32) -> Quat {
    let qa = safe_quat_normalize(a);
    let mut qb = safe_quat_normalize(b);
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if qa.dot(qb) < 0.0 {
        qb = -qb;
    }
    safe_quat_normalize(qa.slerp(qb, t))
}

/// Shortest-path normalized linear interpolation safe against non-finite or zero quaternions.
pub fn quat_nlerp_safe(a: Quat, b: Quat, t: f32) -> Quat {
    let qa = safe_quat_normalize(a);
    let mut qb = safe_quat_normalize(b);
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if qa.dot(qb) < 0.0 {
        qb = -qb;
    }
    safe_quat_normalize(Quat::from_xyzw(
        qa.x + (qb.x - qa.x) * t,
        qa.y + (qb.y - qa.y) * t,
        qa.z + (qb.z - qa.z) * t,
        qa.w + (qb.w - qa.w) * t,
    ))
}

/// Transforms a local-space point into world space via `world_matrix`.
#[inline]
pub fn local_to_world_point(world_matrix: Mat4, local_point: Vec3) -> Result<Vec3, CoreError> {
    ensure_finite_mat4(world_matrix)?;
    ensure_finite_vec3(local_point)?;
    ensure_finite_vec3(world_matrix.transform_point3(local_point))
}

/// Minimum 4x4/3x3 determinant floor aligned with [`MIN_SCALE`] (`MIN_SCALE^3 = 1e-15`).
const MIN_SCALE_DET: f32 = MIN_SCALE * MIN_SCALE * MIN_SCALE;

#[inline]
fn safe_invert_mat4(m: Mat4) -> Result<Mat4, CoreError> {
    ensure_finite_mat4(m)?;
    let det = m.determinant();
    if !det.is_finite() || det.abs() <= MIN_SCALE_DET {
        return Err(CoreError::OutOfBounds);
    }
    let inv = m.inverse();
    ensure_finite_mat4(inv)
}

/// Transforms a world-space point into local space via `world_matrix.inverse()`.
#[inline]
pub fn world_to_local_point(world_matrix: Mat4, world_point: Vec3) -> Result<Vec3, CoreError> {
    ensure_finite_vec3(world_point)?;
    let inv = safe_invert_mat4(world_matrix)?;
    ensure_finite_vec3(inv.transform_point3(world_point))
}

/// Transforms a local-space direction vector into world space (ignores translation).
#[inline]
pub fn local_to_world_dir(world_matrix: Mat4, local_dir: Vec3) -> Result<Vec3, CoreError> {
    ensure_finite_mat4(world_matrix)?;
    ensure_finite_vec3(local_dir)?;
    ensure_finite_vec3(world_matrix.transform_vector3(local_dir))
}

/// Transforms a world-space direction vector into local space (ignores translation).
#[inline]
pub fn world_to_local_dir(world_matrix: Mat4, world_dir: Vec3) -> Result<Vec3, CoreError> {
    ensure_finite_vec3(world_dir)?;
    let inv = safe_invert_mat4(world_matrix)?;
    ensure_finite_vec3(inv.transform_vector3(world_dir))
}

/// Computes `child_local` from `child_world` and `new_parent_world` (`new_parent_world^-1 * child_world`).
pub fn world_to_parent_local_matrix(
    child_world: Mat4,
    new_parent_world: Mat4,
) -> Result<Mat4, CoreError> {
    ensure_finite_mat4(child_world)?;
    let inv_parent = safe_invert_mat4(new_parent_world)?;
    ensure_finite_mat4(inv_parent * child_world)
}

/// Computes `child_world = parent_world * local`.
#[inline]
pub fn parent_local_to_world_matrix(
    parent_world: Mat4,
    local_matrix: Mat4,
) -> Result<Mat4, CoreError> {
    ensure_finite_mat4(parent_world)?;
    ensure_finite_mat4(local_matrix)?;
    ensure_finite_mat4(parent_world * local_matrix)
}

/// Computes the 3×3 normal matrix `(M_3x3^-1)^T`, safe under non-uniform/sub-5mm scale and reflection.
///
/// Rejects singular/zero-scale matrices where any axis collapses below [`MIN_SCALE`] or axes become
/// coplanar (scale-normalized determinant `<= MATH_EPSILON`).
pub fn safe_normal_matrix(model_matrix: Mat4) -> Result<Mat3, CoreError> {
    ensure_finite_mat4(model_matrix)?;
    let m3 = Mat3::from_mat4(model_matrix);
    let lx = m3.x_axis.length();
    let ly = m3.y_axis.length();
    let lz = m3.z_axis.length();
    if lx < MIN_SCALE || ly < MIN_SCALE || lz < MIN_SCALE {
        return Err(CoreError::OutOfBounds);
    }
    let unit_basis = Mat3::from_cols(m3.x_axis / lx, m3.y_axis / ly, m3.z_axis / lz);
    let unit_det = unit_basis.determinant();
    if !unit_det.is_finite() || unit_det.abs() <= MATH_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    let u_inv = unit_basis.inverse();
    let nmat = Mat3::from_cols(u_inv.row(0) / lx, u_inv.row(1) / ly, u_inv.row(2) / lz);
    if !nmat.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    Ok(nmat)
}

/// Transforms and normalizes a surface normal using a precomputed normal matrix.
#[inline]
pub fn transform_normal_safe(normal_matrix: Mat3, normal: Vec3) -> Result<Vec3, CoreError> {
    if !normal_matrix.is_finite() || !normal.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let out = normal_matrix * normal;
    if !out.is_finite() || out.length_squared() <= DET_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    Ok(out.normalize())
}

/// Returns the local-space pivot position for an AABB `[min, max]` under `anchor`.
pub fn pivot_point_for_bounds(
    min: Vec3,
    max: Vec3,
    anchor: PivotAnchor,
) -> Result<Vec3, CoreError> {
    ensure_finite_vec3(min)?;
    ensure_finite_vec3(max)?;
    if min.x > max.x || min.y > max.y || min.z > max.z {
        return Err(CoreError::OutOfBounds);
    }
    let center = (min + max) * 0.5;
    Ok(match anchor {
        PivotAnchor::Center => center,
        PivotAnchor::BottomCenter => Vec3::new(center.x, min.y, center.z),
        PivotAnchor::TopCenter => Vec3::new(center.x, max.y, center.z),
        PivotAnchor::MinCorner => min,
        PivotAnchor::MaxCorner => max,
    })
}

/// Re-centers `points` in-place so the requested `PivotAnchor` moves to `(0, 0, 0)`.
///
/// Returns the old pivot position (`shift_applied = old_pivot`), so callers can add `shift_applied`
/// (transformed to parent space) to the node translation to preserve world geometry position.
pub fn recenter_points_by_pivot(
    points: &mut [Vec3],
    anchor: PivotAnchor,
) -> Result<Vec3, CoreError> {
    if points.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    for &p in points.iter() {
        ensure_finite_vec3(p)?;
        bmin = bmin.min(p);
        bmax = bmax.max(p);
    }
    let pivot = pivot_point_for_bounds(bmin, bmax, anchor)?;
    for p in points.iter_mut() {
        *p -= pivot;
    }
    Ok(pivot)
}
