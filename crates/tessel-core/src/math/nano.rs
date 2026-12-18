use glam::{Mat4, Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// General floating-point comparison tolerance for headless math (`M1`).
pub const MATH_EPSILON: f32 = 1e-6;

/// Minimum ray step/hit distance tolerance (`M1`).
pub const RAY_EPSILON: f32 = 1e-5;

/// Minimum matrix determinant magnitude considered non-singular (`M1`).
pub const DET_EPSILON: f32 = 1e-8;

/// Minimum non-zero scale component magnitude (`M1`).
pub const MIN_SCALE: f32 = 1e-5;

/// Standard pivot anchor presets for re-centering local geometry (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PivotAnchor {
    #[default]
    Center,
    BottomCenter,
    TopCenter,
    MinCorner,
    MaxCorner,
}

/// Validates that `v` is finite.
#[inline]
pub fn ensure_finite_f32(v: f32) -> Result<f32, CoreError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CoreError::OutOfBounds)
    }
}

/// Validates that all components of `v` are finite.
#[inline]
pub fn ensure_finite_vec2(v: Vec2) -> Result<Vec2, CoreError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CoreError::OutOfBounds)
    }
}

/// Validates that all components of `v` are finite.
#[inline]
pub fn ensure_finite_vec3(v: Vec3) -> Result<Vec3, CoreError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(CoreError::OutOfBounds)
    }
}

/// Validates that all components of `q` are finite and non-zero.
#[inline]
pub fn ensure_finite_quat(q: Quat) -> Result<Quat, CoreError> {
    if q.is_finite() && q.length_squared() > DET_EPSILON {
        Ok(q.normalize())
    } else {
        Err(CoreError::OutOfBounds)
    }
}

/// Validates that all entries of `m` are finite.
#[inline]
pub fn ensure_finite_mat4(m: Mat4) -> Result<Mat4, CoreError> {
    if m.is_finite() {
        Ok(m)
    } else {
        Err(CoreError::OutOfBounds)
    }
}

/// Clamps `v` into `[lo, hi]`, ordering bounds safely and rejecting non-finite inputs.
#[inline]
pub fn safe_clamp(v: f32, a: f32, b: f32) -> Result<f32, CoreError> {
    if !v.is_finite() || !a.is_finite() || !b.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    Ok(v.clamp(lo, hi))
}

/// Linear interpolation between `a` and `b` by unclamped `t`.
#[inline]
pub fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Normalized position of `v` within `[a, b]`, returning `0.0` when degenerate or non-finite.
#[inline]
pub fn inverse_lerp(a: f32, b: f32, v: f32) -> f32 {
    if !a.is_finite() || !b.is_finite() || !v.is_finite() {
        return 0.0;
    }
    let span = b - a;
    if !span.is_finite() || span.abs() <= MATH_EPSILON {
        return 0.0;
    }
    ((v - a) / span).clamp(0.0, 1.0)
}

/// Remaps `v` from `[in_min, in_max]` to `[out_min, out_max]` (clamped to `[0, 1]` parameter).
#[inline]
pub fn remap_range(v: f32, in_min: f32, in_max: f32, out_min: f32, out_max: f32) -> f32 {
    let t = inverse_lerp(in_min, in_max, v);
    lerp_f32(out_min, out_max, t)
}

/// Classic Ken Perlin cubic Hermite smoothstep on `[edge0, edge1]`.
#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = inverse_lerp(edge0, edge1, x);
    t * t * (3.0 - 2.0 * t)
}

/// Quintic Ken Perlin smootherstep on `[edge0, edge1]` with zero 1st & 2nd derivatives at endpoints.
#[inline]
pub fn smootherstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = inverse_lerp(edge0, edge1, x);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// Snaps a scalar value to the nearest multiple of `step` (no-op if `step <= 0` or non-finite).
#[inline]
pub fn snap_to_grid_f32(value: f32, step: f32) -> f32 {
    if !value.is_finite() || !step.is_finite() || step <= MATH_EPSILON {
        return value;
    }
    (value / step).round() * step
}

/// Snaps a 3D point component-wise to the nearest multiple of `grid_size`.
#[inline]
pub fn snap_to_grid_vec3(v: Vec3, grid_size: f32) -> Vec3 {
    Vec3::new(
        snap_to_grid_f32(v.x, grid_size),
        snap_to_grid_f32(v.y, grid_size),
        snap_to_grid_f32(v.z, grid_size),
    )
}

/// Snaps an angle in degrees to the nearest increment `step_deg`.
#[inline]
pub fn snap_angle_deg(angle_deg: f32, step_deg: f32) -> f32 {
    snap_to_grid_f32(angle_deg, step_deg)
}

/// Wraps an angle in degrees into `[-180.0, 180.0)`.
#[inline]
pub fn wrap_angle_deg(angle_deg: f32) -> f32 {
    if !angle_deg.is_finite() {
        return 0.0;
    }
    let mut a = (angle_deg + 180.0).rem_euclid(360.0) - 180.0;
    if a >= 180.0 {
        a -= 360.0;
    }
    a
}

/// Wraps an angle in radians into `[-PI, PI)`.
#[inline]
pub fn wrap_angle_rad(angle_rad: f32) -> f32 {
    if !angle_rad.is_finite() {
        return 0.0;
    }
    let tau = std::f32::consts::TAU;
    let mut a = (angle_rad + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI;
    if a >= std::f32::consts::PI {
        a -= tau;
    }
    a
}

/// Converts a single sRGB channel (`0.0..=1.0`) to linear radiance.
#[inline]
pub fn srgb_to_linear_channel(c: f32) -> f32 {
    let s = if c.is_finite() {
        c.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts a single linear radiance channel (`0.0..=1.0`) to sRGB.
#[inline]
pub fn linear_to_srgb_channel(c: f32) -> f32 {
    let l = if c.is_finite() {
        c.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// Serde default helper returning `true`.
#[inline]
pub const fn default_true() -> bool {
    true
}

/// Serde default helper returning `1.0_f32`.
#[inline]
pub const fn default_one_f32() -> f32 {
    1.0
}
