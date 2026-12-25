//! Parameterized SDF subtraction & adaptive localized cutouts (`M2` / `§2.1`).
//!
//! Supports all 5 localized cutout conditions on a host box (`10×` cube or custom half-extents)
//! with hard or smooth polynomial subtraction and non-uniform rectilinear Dual Contouring /
//! Surface Nets extraction so the local cutout region achieves `cell_size <= slit_width / 2`
//! while untouched outer faces remain Low-Poly and 100% watertight.

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{check_generated_triangle_limit, PolyMesh};
use crate::palette::PaletteIndex;

use super::nano::{ensure_finite_f32, ensure_finite_vec3, lerp_f32, MATH_EPSILON};
use super::procedural::{fbm_3d, FbmParams, NoiseKind};

/// Maximum total cells permitted in the adaptive rectilinear SDF grid (prevents OOM).
pub const MAX_SDF_LOCAL_CELLS: usize = 262_144;

/// Maximum per-axis grid subdivisions inside the local cutout AABB.
pub const MAX_SDF_LOCAL_AXIS_RES: usize = 48;

/// Internal per-axis subdivision budget for `ThinSlit` Nyquist enforcement (still bounded by
/// [`MAX_SDF_LOCAL_CELLS`] total cells).
const MAX_THIN_SLIT_AXIS_RES: usize = 512;

/// Host box face axis on which fractional cutouts (`CylinderFraction`, `SphereFraction`) sit (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CutoutFaceAxis {
    #[serde(alias = "+x")]
    PosX,
    #[serde(alias = "-x")]
    NegX,
    #[serde(alias = "+y")]
    PosY,
    #[serde(alias = "-y")]
    NegY,
    #[default]
    #[serde(alias = "+z")]
    PosZ,
    #[serde(alias = "-z")]
    NegZ,
}

impl CutoutFaceAxis {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "+x" | "pos_x" | "right" => Some(Self::PosX),
            "-x" | "neg_x" | "left" => Some(Self::NegX),
            "+y" | "pos_y" | "top" => Some(Self::PosY),
            "-y" | "neg_y" | "bottom" => Some(Self::NegY),
            "+z" | "pos_z" | "front" => Some(Self::PosZ),
            "-z" | "neg_z" | "back" => Some(Self::NegZ),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PosX => "+x",
            Self::NegX => "-x",
            Self::PosY => "+y",
            Self::NegY => "-y",
            Self::PosZ => "+z",
            Self::NegZ => "-z",
        }
    }

    /// Outward unit normal of the selected box face.
    pub const fn normal(self) -> Vec3 {
        match self {
            Self::PosX => Vec3::X,
            Self::NegX => Vec3::NEG_X,
            Self::PosY => Vec3::Y,
            Self::NegY => Vec3::NEG_Y,
            Self::PosZ => Vec3::Z,
            Self::NegZ => Vec3::NEG_Z,
        }
    }

    /// Right-handed tangent basis `(u_axis, v_axis, normal)` where `u_axis × v_axis = normal`.
    pub const fn basis(self) -> (Vec3, Vec3, Vec3) {
        match self {
            Self::PosX => (Vec3::NEG_Z, Vec3::Y, Vec3::X),
            Self::NegX => (Vec3::Z, Vec3::Y, Vec3::NEG_X),
            Self::PosY => (Vec3::X, Vec3::NEG_Z, Vec3::Y),
            Self::NegY => (Vec3::X, Vec3::Z, Vec3::NEG_Y),
            Self::PosZ => (Vec3::X, Vec3::Y, Vec3::Z),
            Self::NegZ => (Vec3::NEG_X, Vec3::Y, Vec3::NEG_Z),
        }
    }

    /// Half-extent component along this face's normal axis.
    #[inline]
    pub fn face_coord(self, half_extents: Vec3) -> f32 {
        match self {
            Self::PosX | Self::NegX => half_extents.x,
            Self::PosY | Self::NegY => half_extents.y,
            Self::PosZ | Self::NegZ => half_extents.z,
        }
    }
}

/// Base shape for noise-displaced organic SDF cutouts (`§2.1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum OrganicCutoutBase {
    Sphere {
        center: Vec3,
        radius: f32,
    },
    Box {
        center: Vec3,
        half_extents: Vec3,
        corner_radius: f32,
    },
    SplineSwept {
        points: Vec<Vec3>,
        radii: Vec<f32>,
    },
}

/// The 5 parameterized localized SDF cutout conditions (`§2.1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SdfCutoutKind {
    /// 1. Box cutout (`r_c = 0` sharp corners, `r_c > 0` rounded corners).
    Box {
        center: Vec3,
        half_extents: Vec3,
        corner_radius: f32,
    },
    /// 2. Fractional cylinder cutout (`f = 1/2`, `1/3`, or arbitrary `f ∈ (0, 1)`).
    CylinderFraction {
        face_axis: CutoutFaceAxis,
        center_uv: [f32; 2],
        radius: f32,
        fraction: f32,
        axis_length: f32,
    },
    /// 3. Fractional sphere cutout (`f < 0.5` shallow dish, `f = 0.5` hemisphere, `f > 0.5` undercut).
    SphereFraction {
        face_axis: CutoutFaceAxis,
        center_uv: [f32; 2],
        radius: f32,
        fraction: f32,
    },
    /// 4. Irregular / organic cutout via fBM noise displacement or variable-radius swept spline.
    Organic {
        base: Box<OrganicCutoutBase>,
        noise_amplitude: f32,
        noise_frequency: f32,
        octaves: u32,
        seed: u64,
    },
    /// 5. Narrow slit / thin groove cutout via shell/onioning SDF `|d_curve(p)| - w/2`.
    ThinSlit {
        curve_points: Vec<Vec3>,
        slit_width: f32,
        depth: f32,
    },
}

/// Parameters for generating a host box with an adaptive localized SDF cutout (`§2.1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SdfCutoutParams {
    pub host_center: Vec3,
    pub host_half_extents: Vec3,
    pub cutout: SdfCutoutKind,
    /// Smooth bevel blend factor `k` (`0.0` = hard cut; `> 0.0` = smooth polynomial bevel cut).
    pub smooth_k: f32,
    /// Desired subdivisions along the longest axis of the local cutout AABB (`8..=48`).
    pub local_resolution: usize,
    pub material: PaletteIndex,
    pub max_triangles: Option<usize>,
}

/// Output summary & generated mesh for an adaptive localized SDF cutout (`§2.1`).
#[derive(Debug, Clone, PartialEq)]
pub struct SdfCutoutResult {
    pub mesh: PolyMesh,
    /// Exact analytic opening width (`CylinderFraction`) or opening radius (`SphereFraction`), when applicable.
    pub opening_metric: Option<f32>,
    /// Effective local cell spacing inside the cutout AABB (guaranteed `<= slit_width / 2` for `ThinSlit` within budget).
    pub local_cell_size: f32,
    pub grid_dims: [usize; 3],
}

/// Signed distance to a rounded axis-aligned box centered at origin (`r_c = 0` for sharp box).
#[inline]
pub fn sdf_box(p: Vec3, half_extents: Vec3, corner_radius: f32) -> f32 {
    let r = corner_radius.clamp(0.0, half_extents.min_element().max(0.0));
    let b = (half_extents - Vec3::splat(r)).max(Vec3::ZERO);
    let q = p.abs() - b;
    q.max(Vec3::ZERO).length() + q.max_element().min(0.0) - r
}

/// Signed distance to a sphere of `radius` centered at `center`.
#[inline]
pub fn sdf_sphere(p: Vec3, center: Vec3, radius: f32) -> f32 {
    (p - center).length() - radius
}

/// Signed distance to a capped cylinder aligned with `axis_dir` (unit), centered at `center`.
#[inline]
pub fn sdf_capped_cylinder(
    p: Vec3,
    center: Vec3,
    axis_dir: Vec3,
    radius: f32,
    half_length: f32,
) -> f32 {
    let rel = p - center;
    let axial = rel.dot(axis_dir);
    let radial_vec = rel - axis_dir * axial;
    let dx = radial_vec.length() - radius;
    let dy = axial.abs() - half_length;
    let outside = glam::Vec2::new(dx.max(0.0), dy.max(0.0)).length();
    outside + dx.max(dy).min(0.0)
}

/// Exact hard SDF subtraction `max(d_box, -d_cut)` (`§2.1`).
#[inline]
pub fn sdf_subtract_hard(d_box: f32, d_cut: f32) -> f32 {
    d_box.max(-d_cut)
}

/// Smooth polynomial SDF subtraction with fillet radius `k` (`§2.1`).
#[inline]
pub fn sdf_subtract_smooth(d_box: f32, d_cut: f32, k: f32) -> f32 {
    if k <= MATH_EPSILON {
        return sdf_subtract_hard(d_box, d_cut);
    }
    let h = (0.5 - 0.5 * (d_box + d_cut) / k).clamp(0.0, 1.0);
    lerp_f32(d_box, -d_cut, h) + k * h * (1.0 - h)
}

/// Smooth polynomial SDF union (`smin`) with blend radius `k` (`§2.1`).
#[inline]
pub fn sdf_smooth_union(d_a: f32, d_b: f32, k: f32) -> f32 {
    if k <= MATH_EPSILON {
        return d_a.min(d_b);
    }
    let h = (0.5 + 0.5 * (d_b - d_a) / k).clamp(0.0, 1.0);
    lerp_f32(d_b, d_a, h) - k * h * (1.0 - h)
}

/// Exact opening width $W_{open} = 4R\sqrt{f(1 - f)}$ for a fractional cylinder cutout (`§2.1`).
#[inline]
pub fn cylinder_fraction_opening_width(radius: f32, fraction: f32) -> f32 {
    let f = fraction.clamp(0.0, 1.0);
    4.0 * radius.max(0.0) * (f * (1.0 - f)).max(0.0).sqrt()
}

/// Exact opening radius $r_{open} = 2R\sqrt{f(1 - f)}$ for a fractional sphere cutout (`§2.1`).
#[inline]
pub fn sphere_fraction_opening_radius(radius: f32, fraction: f32) -> f32 {
    let f = fraction.clamp(0.0, 1.0);
    2.0 * radius.max(0.0) * (f * (1.0 - f)).max(0.0).sqrt()
}

/// Signed distance to a piecewise-linear swept variable-radius capsule chain (`§2.1`).
pub fn sdf_spline_swept_variable_radius(p: Vec3, points: &[Vec3], radii: &[f32]) -> f32 {
    if points.is_empty() {
        return f32::INFINITY;
    }
    if points.len() == 1 {
        let r = radii.first().copied().unwrap_or(0.1).max(MATH_EPSILON);
        return (p - points[0]).length() - r;
    }
    let mut best = f32::INFINITY;
    for i in 0..(points.len() - 1) {
        let a = points[i];
        let b = points[i + 1];
        let ra = radii
            .get(i)
            .copied()
            .or_else(|| radii.last().copied())
            .unwrap_or(0.1)
            .max(MATH_EPSILON);
        let rb = radii
            .get(i + 1)
            .copied()
            .or_else(|| radii.last().copied())
            .unwrap_or(ra)
            .max(MATH_EPSILON);
        let ab = b - a;
        let len_sq = ab.length_squared();
        let t = if len_sq > 1e-12 {
            ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let closest = a + ab * t;
        let r = lerp_f32(ra, rb, t);
        let d = (p - closest).length() - r;
        if d < best {
            best = d;
        }
    }
    best
}

/// Minimum unsigned distance from `p` to a 3D polyline.
pub fn distance_to_polyline_3d(p: Vec3, points: &[Vec3]) -> f32 {
    if points.is_empty() {
        return f32::INFINITY;
    }
    if points.len() == 1 {
        return (p - points[0]).length();
    }
    let mut best_sq = f32::INFINITY;
    for i in 0..(points.len() - 1) {
        let a = points[i];
        let b = points[i + 1];
        let ab = b - a;
        let len_sq = ab.length_squared();
        let t = if len_sq > 1e-12 {
            ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let d_sq = (p - (a + ab * t)).length_squared();
        if d_sq < best_sq {
            best_sq = d_sq;
        }
    }
    best_sq.sqrt()
}

/// Identifies the dominant host box face outward unit normal for a `ThinSlit` curve.
fn thin_slit_face_normal(curve_points: &[Vec3], host_half_extents: Vec3) -> Vec3 {
    if curve_points.is_empty() {
        return Vec3::Z;
    }
    let c_avg = curve_points.iter().copied().sum::<Vec3>() / (curve_points.len() as f32);
    let rx = c_avg.x.abs() / host_half_extents.x.max(MATH_EPSILON);
    let ry = c_avg.y.abs() / host_half_extents.y.max(MATH_EPSILON);
    let rz = c_avg.z.abs() / host_half_extents.z.max(MATH_EPSILON);
    if rx >= ry && rx >= rz {
        Vec3::new(if c_avg.x >= 0.0 { 1.0 } else { -1.0 }, 0.0, 0.0)
    } else if ry >= rz {
        Vec3::new(0.0, if c_avg.y >= 0.0 { 1.0 } else { -1.0 }, 0.0)
    } else {
        Vec3::new(0.0, 0.0, if c_avg.z >= 0.0 { 1.0 } else { -1.0 })
    }
}

/// Evaluates the cutout SDF `d_cut(p)` in host-box local coordinates (`§2.1`).
pub fn eval_sdf_cutout(p: Vec3, host_half_extents: Vec3, cutout: &SdfCutoutKind) -> f32 {
    match cutout {
        SdfCutoutKind::Box {
            center,
            half_extents,
            corner_radius,
        } => sdf_box(p - *center, *half_extents, *corner_radius),
        SdfCutoutKind::CylinderFraction {
            face_axis,
            center_uv,
            radius,
            fraction,
            axis_length,
        } => {
            let (u_ax, v_ax, n_ax) = face_axis.basis();
            let face_dist = face_axis.face_coord(host_half_extents);
            let offset_along_n = face_dist + *radius * (1.0 - 2.0 * *fraction);
            let center = u_ax * center_uv[0] + v_ax * center_uv[1] + n_ax * offset_along_n;
            // Cylinder runs along v_ax (parallel to the host face).
            sdf_capped_cylinder(
                p,
                center,
                v_ax,
                *radius,
                (*axis_length * 0.5).max(MATH_EPSILON),
            )
        }
        SdfCutoutKind::SphereFraction {
            face_axis,
            center_uv,
            radius,
            fraction,
        } => {
            let (u_ax, v_ax, n_ax) = face_axis.basis();
            let face_dist = face_axis.face_coord(host_half_extents);
            let offset_along_n = face_dist + *radius * (1.0 - 2.0 * *fraction);
            let center = u_ax * center_uv[0] + v_ax * center_uv[1] + n_ax * offset_along_n;
            sdf_sphere(p, center, *radius)
        }
        SdfCutoutKind::Organic {
            base,
            noise_amplitude,
            noise_frequency,
            octaves,
            seed,
        } => {
            let d_base = match base.as_ref() {
                OrganicCutoutBase::Sphere { center, radius } => sdf_sphere(p, *center, *radius),
                OrganicCutoutBase::Box {
                    center,
                    half_extents,
                    corner_radius,
                } => sdf_box(p - *center, *half_extents, *corner_radius),
                OrganicCutoutBase::SplineSwept { points, radii } => {
                    sdf_spline_swept_variable_radius(p, points, radii)
                }
            };
            if *noise_amplitude <= MATH_EPSILON {
                d_base
            } else {
                let fbm = FbmParams {
                    octaves: (*octaves).clamp(1, 6),
                    frequency: (*noise_frequency).max(0.01),
                    lacunarity: 2.0,
                    persistence: 0.5,
                    // Fold all 64 seed bits so high-32-bit seed differences are preserved (`D09-06`).
                    seed: (*seed ^ (*seed >> 32)) as u32,
                };
                d_base + *noise_amplitude * fbm_3d(p, fbm, NoiseKind::Simplex)
            }
        }
        SdfCutoutKind::ThinSlit {
            curve_points,
            slit_width,
            depth,
        } => {
            // True thin-slit SDF: lateral slot of exact width `slit_width` extruded inward from
            // the nearest host box face by `depth` along the face normal (no concentric pipe or
            // floating solid core).
            if curve_points.is_empty() {
                return f32::INFINITY;
            }
            let half_w = (*slit_width * 0.5).max(MATH_EPSILON);
            let slit_depth = depth.max(MATH_EPSILON);

            // Identify dominant host face normal from curve centroid relative to host_half_extents.
            let n_face = thin_slit_face_normal(curve_points, host_half_extents);
            let face_h = n_face.abs().dot(host_half_extents);

            // Compute tangential distance to the projected slit centerline and local curve elevation.
            let p_n = p.dot(n_face);
            let p_tan = p - n_face * p_n;
            let mut best_lat_sq = f32::INFINITY;
            let mut best_curve_n = face_h;
            if curve_points.len() == 1 {
                let c0 = curve_points[0];
                let c0_n = c0.dot(n_face);
                let c0_tan = c0 - n_face * c0_n;
                best_lat_sq = (p_tan - c0_tan).length_squared();
                best_curve_n = c0_n;
            } else {
                for seg in curve_points.windows(2) {
                    let a_n = seg[0].dot(n_face);
                    let b_n = seg[1].dot(n_face);
                    let a_t = seg[0] - n_face * a_n;
                    let b_t = seg[1] - n_face * b_n;
                    let ab = b_t - a_t;
                    let len_sq = ab.length_squared();
                    let t = if len_sq > 1e-12 {
                        ((p_tan - a_t).dot(ab) / len_sq).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let closest_t = a_t + ab * t;
                    let d_sq = (p_tan - closest_t).length_squared();
                    if d_sq < best_lat_sq {
                        best_lat_sq = d_sq;
                        best_curve_n = lerp_f32(a_n, b_n, t);
                    }
                }
            }
            let d_lateral = best_lat_sq.sqrt();
            let z_top = best_curve_n.max(face_h) + half_w;
            let z_bot = best_curve_n.min(face_h) - slit_depth;
            let z_mid = 0.5 * (z_top + z_bot);
            let z_half = 0.5 * (z_top - z_bot);

            let dx = d_lateral - half_w;
            let dz = (p_n - z_mid).abs() - z_half;
            glam::Vec2::new(dx.max(0.0), dz.max(0.0)).length() + dx.max(dz).min(0.0)
        }
    }
}

fn validate_cutout(cutout: &SdfCutoutKind) -> Result<(), CoreError> {
    match cutout {
        SdfCutoutKind::Box {
            center,
            half_extents,
            corner_radius,
        } => {
            ensure_finite_vec3(*center)?;
            ensure_finite_vec3(*half_extents)?;
            ensure_finite_f32(*corner_radius)?;
            if half_extents.min_element() <= MATH_EPSILON || *corner_radius < 0.0 {
                return Err(CoreError::OutOfBounds);
            }
        }
        SdfCutoutKind::CylinderFraction {
            center_uv,
            radius,
            fraction,
            axis_length,
            ..
        } => {
            ensure_finite_f32(center_uv[0])?;
            ensure_finite_f32(center_uv[1])?;
            ensure_finite_f32(*radius)?;
            ensure_finite_f32(*fraction)?;
            ensure_finite_f32(*axis_length)?;
            if *radius <= MATH_EPSILON
                || *axis_length <= MATH_EPSILON
                || *fraction <= 0.01
                || *fraction >= 0.99
            {
                return Err(CoreError::OutOfBounds);
            }
        }
        SdfCutoutKind::SphereFraction {
            center_uv,
            radius,
            fraction,
            ..
        } => {
            ensure_finite_f32(center_uv[0])?;
            ensure_finite_f32(center_uv[1])?;
            ensure_finite_f32(*radius)?;
            ensure_finite_f32(*fraction)?;
            if *radius <= MATH_EPSILON || *fraction <= 0.01 || *fraction >= 0.99 {
                return Err(CoreError::OutOfBounds);
            }
        }
        SdfCutoutKind::Organic {
            base,
            noise_amplitude,
            noise_frequency,
            ..
        } => {
            ensure_finite_f32(*noise_amplitude)?;
            ensure_finite_f32(*noise_frequency)?;
            if *noise_amplitude < 0.0 || *noise_frequency <= MATH_EPSILON {
                return Err(CoreError::OutOfBounds);
            }
            match base.as_ref() {
                OrganicCutoutBase::Sphere { center, radius } => {
                    ensure_finite_vec3(*center)?;
                    ensure_finite_f32(*radius)?;
                    if *radius <= MATH_EPSILON {
                        return Err(CoreError::OutOfBounds);
                    }
                }
                OrganicCutoutBase::Box {
                    center,
                    half_extents,
                    corner_radius,
                } => {
                    ensure_finite_vec3(*center)?;
                    ensure_finite_vec3(*half_extents)?;
                    ensure_finite_f32(*corner_radius)?;
                    if half_extents.min_element() <= MATH_EPSILON || *corner_radius < 0.0 {
                        return Err(CoreError::OutOfBounds);
                    }
                }
                OrganicCutoutBase::SplineSwept { points, radii } => {
                    if points.is_empty() || radii.is_empty() {
                        return Err(CoreError::OutOfBounds);
                    }
                    for &p in points {
                        ensure_finite_vec3(p)?;
                    }
                    for &r in radii {
                        ensure_finite_f32(r)?;
                        if r <= MATH_EPSILON {
                            return Err(CoreError::OutOfBounds);
                        }
                    }
                }
            }
        }
        SdfCutoutKind::ThinSlit {
            curve_points,
            slit_width,
            depth,
        } => {
            if curve_points.len() < 2 {
                return Err(CoreError::OutOfBounds);
            }
            for &p in curve_points {
                ensure_finite_vec3(p)?;
            }
            ensure_finite_f32(*slit_width)?;
            ensure_finite_f32(*depth)?;
            if *slit_width <= MATH_EPSILON || *depth <= MATH_EPSILON {
                return Err(CoreError::OutOfBounds);
            }
        }
    }
    Ok(())
}

fn cutout_local_aabb(
    host_half_extents: Vec3,
    cutout: &SdfCutoutKind,
    smooth_k: f32,
) -> (Vec3, Vec3) {
    let pad = smooth_k.max(0.0) + 0.05;
    let (raw_min, raw_max) = match cutout {
        SdfCutoutKind::Box {
            center,
            half_extents,
            ..
        } => (*center - *half_extents, *center + *half_extents),
        SdfCutoutKind::CylinderFraction {
            face_axis,
            center_uv,
            radius,
            fraction,
            axis_length,
        } => {
            let (u_ax, v_ax, n_ax) = face_axis.basis();
            let face_dist = face_axis.face_coord(host_half_extents);
            let offset_along_n = face_dist + *radius * (1.0 - 2.0 * *fraction);
            let c = u_ax * center_uv[0] + v_ax * center_uv[1] + n_ax * offset_along_n;
            let ext =
                u_ax.abs() * *radius + v_ax.abs() * (*axis_length * 0.5) + n_ax.abs() * *radius;
            (c - ext, c + ext)
        }
        SdfCutoutKind::SphereFraction {
            face_axis,
            center_uv,
            radius,
            fraction,
        } => {
            let (u_ax, v_ax, n_ax) = face_axis.basis();
            let face_dist = face_axis.face_coord(host_half_extents);
            let offset_along_n = face_dist + *radius * (1.0 - 2.0 * *fraction);
            let c = u_ax * center_uv[0] + v_ax * center_uv[1] + n_ax * offset_along_n;
            let ext = Vec3::splat(*radius);
            (c - ext, c + ext)
        }
        SdfCutoutKind::Organic {
            base,
            noise_amplitude,
            ..
        } => {
            let amp = Vec3::splat(*noise_amplitude);
            match base.as_ref() {
                OrganicCutoutBase::Sphere { center, radius } => (
                    *center - Vec3::splat(*radius) - amp,
                    *center + Vec3::splat(*radius) + amp,
                ),
                OrganicCutoutBase::Box {
                    center,
                    half_extents,
                    ..
                } => (*center - *half_extents - amp, *center + *half_extents + amp),
                OrganicCutoutBase::SplineSwept { points, radii } => {
                    let mut lo = Vec3::splat(f32::INFINITY);
                    let mut hi = Vec3::splat(f32::NEG_INFINITY);
                    let max_r = radii.iter().copied().fold(0.0f32, f32::max);
                    for &p in points {
                        lo = lo.min(p);
                        hi = hi.max(p);
                    }
                    let exp = Vec3::splat(max_r) + amp;
                    (lo - exp, hi + exp)
                }
            }
        }
        SdfCutoutKind::ThinSlit {
            curve_points,
            slit_width,
            depth,
        } => {
            // Bound tangential axes tightly around `curve_points ± (slit_width/2 + pad)` and
            // extend strictly along `-n_face * depth` so narrow slits never waste grid cells on
            // isotropic depth expansion (`#24`).
            let n_face = thin_slit_face_normal(curve_points, host_half_extents);
            let half_w = (*slit_width * 0.5).max(MATH_EPSILON);
            let slit_pad = smooth_k.max(0.0) + (*slit_width).max(0.015);
            let mut lo = Vec3::splat(f32::INFINITY);
            let mut hi = Vec3::splat(f32::NEG_INFINITY);
            for &p in curve_points {
                let p_bottom = p - n_face * depth.max(MATH_EPSILON);
                lo = lo.min(p).min(p_bottom);
                hi = hi.max(p).max(p_bottom);
            }
            let exp = Vec3::splat(half_w + slit_pad);
            let host_min = -host_half_extents;
            let host_max = host_half_extents;
            return (
                (lo - exp).clamp(host_min, host_max),
                (hi + exp).clamp(host_min, host_max),
            );
        }
    };
    let host_min = -host_half_extents;
    let host_max = host_half_extents;
    let clamped_min = (raw_min - Vec3::splat(pad)).clamp(host_min, host_max);
    let clamped_max = (raw_max + Vec3::splat(pad)).clamp(host_min, host_max);
    (clamped_min, clamped_max)
}

/// Pushes gently graded flank coordinates spanning `(from, to)` so outer box quads bordering
/// fine local cutout cells never exceed safe aspect ratios (`<= ~44:1`), preventing flank slivers (`#24`).
fn push_graded_flank(coords: &mut Vec<f32>, from: f32, to: f32, max_flank_step: f32) {
    let span = to - from;
    if span <= 1e-4 {
        return;
    }
    let step_cap = max_flank_step.max(1e-3);
    let sub = ((span / step_cap).ceil() as usize).clamp(1, 16);
    for i in 1..sub {
        let x = lerp_f32(from, to, i as f32 / sub as f32);
        if coords.last().is_none_or(|&prev| (x - prev).abs() > 1e-5) {
            coords.push(x);
        }
    }
}

/// Builds a 1D non-uniform rectilinear coordinate axis covering `[-ext - margin, +ext + margin]`
/// with dense uniform spacing `cell_size` strictly inside `[cut_lo, cut_hi]` and aspect-safe
/// sparse outer cells on each untouched flank (`§2.1` adaptive local resolution).
fn build_adaptive_axis(
    ext: f32,
    cut_lo: f32,
    cut_hi: f32,
    cell_size: f32,
    max_steps: usize,
    max_flank_step: f32,
) -> Vec<f32> {
    // Scale exterior margin proportionally for sub-5mm hosts instead of forcing a 20mm floor (`D09-03`).
    let max_margin = (ext * 0.25).max(1e-4);
    let min_margin = (ext * 0.05).clamp(1e-4, 0.02).min(max_margin);
    let margin = (cell_size * 1.5).clamp(min_margin, max_margin);
    let lo_bound = -ext;
    let hi_bound = ext;
    let start = cut_lo.max(lo_bound);
    let end = cut_hi.min(hi_bound).max(start + 1e-4);
    let mut coords = Vec::new();
    coords.push(lo_bound - margin);
    if start > lo_bound + cell_size * 0.75 {
        coords.push(lo_bound);
        push_graded_flank(&mut coords, lo_bound, start, max_flank_step);
    }
    let span = (end - start).max(cell_size);
    let steps = ((span / cell_size).ceil() as usize).clamp(4, max_steps);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = lerp_f32(start, end, t);
        if coords.last().is_none_or(|&prev| (x - prev).abs() > 1e-5) {
            coords.push(x);
        }
    }
    if coords.last().is_none_or(|&prev| (hi_bound - prev) > 1e-4) {
        if let Some(&last_cut) = coords.last() {
            push_graded_flank(&mut coords, last_cut, hi_bound, max_flank_step);
        }
        coords.push(hi_bound);
    }
    coords.push(hi_bound + margin);
    coords
}

/// Generates a watertight host box with an adaptive localized SDF cutout using non-uniform
/// rectilinear Manifold Surface Nets (`§2.1`, `#24`).
pub fn generate_sdf_cutout_mesh(params: &SdfCutoutParams) -> Result<SdfCutoutResult, CoreError> {
    ensure_finite_vec3(params.host_center)?;
    ensure_finite_vec3(params.host_half_extents)?;
    ensure_finite_f32(params.smooth_k)?;
    if params.host_half_extents.min_element() <= MATH_EPSILON || params.smooth_k < 0.0 {
        return Err(CoreError::OutOfBounds);
    }
    validate_cutout(&params.cutout)?;

    let (cut_min, cut_max) =
        cutout_local_aabb(params.host_half_extents, &params.cutout, params.smooth_k);
    let cut_size = (cut_max - cut_min).max(Vec3::splat(1e-3));
    let longest_cut = cut_size.max_element();
    let req_res = params.local_resolution.clamp(8, MAX_SDF_LOCAL_AXIS_RES);
    let mut cell_size = longest_cut / req_res as f32;

    let (axis_cap, nyquist_limit_opt) = match &params.cutout {
        SdfCutoutKind::ThinSlit { slit_width, .. } => {
            // Strictly enforce Nyquist sampling `local_cell_size <= slit_width / 2.0` (`#24`).
            let nyquist = *slit_width * 0.5;
            let target_cell = nyquist * 0.995;
            cell_size = cell_size.min(target_cell);
            let req_x = ((cut_size.x / target_cell).ceil() as usize).max(4);
            let req_y = ((cut_size.y / target_cell).ceil() as usize).max(4);
            let req_z = ((cut_size.z / target_cell).ceil() as usize).max(4);
            let est_cells = req_x
                .saturating_add(4)
                .saturating_mul(req_y.saturating_add(4))
                .saturating_mul(req_z.saturating_add(4));
            if req_x > MAX_THIN_SLIT_AXIS_RES
                || req_y > MAX_THIN_SLIT_AXIS_RES
                || req_z > MAX_THIN_SLIT_AXIS_RES
                || est_cells > MAX_SDF_LOCAL_CELLS
            {
                return Err(CoreError::PolycountGuardExceeded {
                    operation: "sdf_cutout(thin_slit)".to_string(),
                    estimated: est_cells as u64,
                    limit: MAX_SDF_LOCAL_CELLS as u64,
                    reason: format!(
                        "slit_width={slit_width:.4}m requires local_cell_size <= {nyquist:.4}m (Nyquist) across cut AABB [{:.3}, {:.3}, {:.3}], exceeding safe grid budget ({MAX_SDF_LOCAL_CELLS} cells)",
                        cut_size.x, cut_size.y, cut_size.z
                    ),
                });
            }
            (MAX_THIN_SLIT_AXIS_RES, Some(nyquist))
        }
        _ => (MAX_SDF_LOCAL_AXIS_RES, None),
    };

    let max_flank_step = cell_size * 85.0;
    let xs = build_adaptive_axis(
        params.host_half_extents.x,
        cut_min.x,
        cut_max.x,
        cell_size,
        axis_cap,
        max_flank_step,
    );
    let ys = build_adaptive_axis(
        params.host_half_extents.y,
        cut_min.y,
        cut_max.y,
        cell_size,
        axis_cap,
        max_flank_step,
    );
    let zs = build_adaptive_axis(
        params.host_half_extents.z,
        cut_min.z,
        cut_max.z,
        cell_size,
        axis_cap,
        max_flank_step,
    );

    let nx = xs.len();
    let ny = ys.len();
    let nz = zs.len();
    let total_cells = (nx - 1) * (ny - 1) * (nz - 1);

    // Measure actual achieved cell spacing inside `[cut_min, cut_max]` after axis-budget clamping.
    let axis_local_max_step = |coords: &[f32], lo: f32, hi: f32| -> f32 {
        let mut max_step = 0.0_f32;
        for w in coords.windows(2) {
            if w[1] > lo + 1e-5 && w[0] < hi - 1e-5 {
                max_step = max_step.max(w[1] - w[0]);
            }
        }
        max_step
    };
    let actual_cell_size = axis_local_max_step(&xs, cut_min.x, cut_max.x)
        .max(axis_local_max_step(&ys, cut_min.y, cut_max.y))
        .max(axis_local_max_step(&zs, cut_min.z, cut_max.z))
        .max(MATH_EPSILON);
    if total_cells > MAX_SDF_LOCAL_CELLS {
        return Err(CoreError::PolycountGuardExceeded {
            operation: "sdf_cutout".to_string(),
            estimated: total_cells as u64,
            limit: MAX_SDF_LOCAL_CELLS as u64,
            reason: format!(
                "adaptive grid dimensions [{}, {}, {}] exceed MAX_SDF_LOCAL_CELLS",
                nx - 1,
                ny - 1,
                nz - 1
            ),
        });
    }
    if let Some(nyquist) = nyquist_limit_opt {
        if actual_cell_size > nyquist + 1e-6 {
            return Err(CoreError::PolycountGuardExceeded {
                operation: "sdf_cutout(thin_slit)".to_string(),
                estimated: total_cells as u64,
                limit: MAX_SDF_LOCAL_CELLS as u64,
                reason: format!(
                    "achieved local_cell_size={actual_cell_size:.5}m exceeds Nyquist limit slit_width/2={nyquist:.5}m"
                ),
            });
        }
    }

    let eval_field = |p: Vec3| -> f32 {
        let d_box = sdf_box(p, params.host_half_extents, 0.0);
        let d_cut = eval_sdf_cutout(p, params.host_half_extents, &params.cutout);
        sdf_subtract_smooth(d_box, d_cut, params.smooth_k)
    };

    // Sample scalar SDF at every grid corner. Offset by `-1e-6` so `phi < 0.0` matches exact
    // `d <= 1e-6` on host box boundary planes (`±ext`), flipping sign cleanly across exterior margins.
    let stride_y = nx;
    let stride_z = nx * ny;
    let mut phi = vec![0.0f32; nx * ny * nz];
    for (iz, &z) in zs.iter().enumerate() {
        for (iy, &y) in ys.iter().enumerate() {
            let base = iz * stride_z + iy * stride_y;
            for (ix, &x) in xs.iter().enumerate() {
                phi[base + ix] = eval_field(Vec3::new(x, y, z)) - 1e-6;
            }
        }
    }

    let mat_grid = vec![params.material; nx * ny * nz];
    let grid = crate::mesh::ops::surface_nets::RectilinearSurfaceNetsGrid {
        xs: &xs,
        ys: &ys,
        zs: &zs,
        phi: &phi,
        mat_grid: &mat_grid,
    };

    let (mut vertices, faces) =
        crate::mesh::ops::surface_nets::extract_manifold_surface_nets_rectilinear(
            &grid,
            |_cx, _cy, _cz, crossings, cell_min, cell_max| {
                let mut sum = Vec3::ZERO;
                for &(p, _) in crossings {
                    sum += p;
                }
                let mut pos = if crossings.is_empty() {
                    (cell_min + cell_max) * 0.5
                } else {
                    sum / (crossings.len() as f32)
                };
                let cell_ext = (cell_max - cell_min).max(Vec3::splat(1e-5));
                let eps = cell_ext.min_element().max(1e-4) * 0.25;
                let f0 = eval_field(pos);
                let grad = Vec3::new(
                    eval_field(pos + Vec3::X * eps) - eval_field(pos - Vec3::X * eps),
                    eval_field(pos + Vec3::Y * eps) - eval_field(pos - Vec3::Y * eps),
                    eval_field(pos + Vec3::Z * eps) - eval_field(pos - Vec3::Z * eps),
                ) / (2.0 * eps);
                let g_sq = grad.length_squared();
                if g_sq > 1e-8 && f0.is_finite() {
                    let max_step = cell_ext * 0.5;
                    let step = (grad * (f0 / g_sq)).clamp(-max_step, max_step);
                    pos = (pos - step).clamp(cell_min, cell_max);
                }
                pos
            },
        );

    for v in &mut vertices {
        *v += params.host_center;
    }

    let est_tris: usize = faces
        .iter()
        .map(|f| f.vertices.len().saturating_sub(2))
        .sum();
    check_generated_triangle_limit("sdf_cutout", est_tris, params.max_triangles)?;

    let mut mesh = PolyMesh::from_geometry(vertices, faces);
    crate::mesh::ops::surface_nets::relax_sliver_vertices(&mut mesh, 1.5e-3, 12);
    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = Some(42.0);

    let opening_metric = match &params.cutout {
        SdfCutoutKind::CylinderFraction {
            radius, fraction, ..
        } => Some(cylinder_fraction_opening_width(*radius, *fraction)),
        SdfCutoutKind::SphereFraction {
            radius, fraction, ..
        } => Some(sphere_fraction_opening_radius(*radius, *fraction)),
        _ => None,
    };

    Ok(SdfCutoutResult {
        mesh,
        opening_metric,
        local_cell_size: actual_cell_size,
        grid_dims: [nx - 1, ny - 1, nz - 1],
    })
}
