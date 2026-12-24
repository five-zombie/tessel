//! Phase M4 (`§2.6`) — Natural & structural curves (`Catenary`, `Helix`, `Golden-Angle Phyllotaxis`),
//! local `Mean Curvature` convexity/cavity masks, `UV Texel Density & Stretch` validator,
//! `Analytic 2-Bone IK`, `Damped Harmonic Spring`, and `3-Point Studio Light Solver`.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};

use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{Face, PolyMesh};
use crate::palette::PaletteIndex;
use crate::scene::{quat_from_light_direction, SceneLight, SceneLightKind};

use super::nano::{ensure_finite_f32, ensure_finite_vec3, MATH_EPSILON};

/// Exact Golden Angle in degrees (`360 * (1 - 1/phi) ≈ 137.507764°`).
pub const GOLDEN_ANGLE_DEG: f32 = 137.507_77;
/// Exact Golden Angle in radians.
pub const GOLDEN_ANGLE_RAD: f32 = 2.399_963_1;

/// Maximum sample points permitted on a generated curve or phyllotaxis pattern.
pub const MAX_MATH_CURVE_SAMPLES: usize = 512;

/// Parameters for a hanging gravitational `Catenary` curve (`y = a * cosh(x / a)`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CatenaryParams {
    pub start: Vec3,
    pub end: Vec3,
    /// Sag amount below the straight chord midpoint in meters (`>= 0`).
    pub sag: f32,
    /// Number of polyline samples (`2..=512`, default `24`).
    pub segments: usize,
}

impl Default for CatenaryParams {
    fn default() -> Self {
        Self {
            start: Vec3::new(-1.0, 1.5, 0.0),
            end: Vec3::new(1.0, 1.5, 0.0),
            sag: 0.35,
            segments: 24,
        }
    }
}

/// Evaluates exact midpoint drop below the straight chord for a general sloped catenary
/// `y(x) = y0 + a * (cosh((x - x0) / a) - cosh(-x0 / a))` with horizontal span `2 * half_span`
/// and vertical rise `dh`.
#[inline]
fn catenary_midpoint_drop(a: f64, half_span: f64, dh: f64) -> f64 {
    let v = half_span / a;
    if v > 40.0 {
        return f64::INFINITY;
    }
    let sh_v = v.sinh();
    let ch_v = v.cosh();
    let denom = (2.0 * a * sh_v).max(1e-12);
    let sh_u = dh / denom;
    let ch_u = (1.0 + sh_u * sh_u).sqrt();
    a * ch_u * (ch_v - 1.0)
}

/// Solves for the exact catenary parameter `a > 0` satisfying `catenary_midpoint_drop(a, half_span, dh) = sag`
/// using monotonic bisection in `f64` (overflow-free for arbitrary sag/slope, `IM-29`).
fn solve_sloped_catenary_a(half_span: f64, dh: f64, sag: f64) -> f64 {
    if !half_span.is_finite() || !sag.is_finite() || half_span <= 1e-6 || sag <= 1e-6 {
        return f64::INFINITY;
    }
    let mut lo = (half_span / 30.0).max(1e-6);
    while catenary_midpoint_drop(lo, half_span, dh) < sag && lo > 1e-9 {
        lo *= 0.5;
    }
    let mut hi = (half_span * half_span / (2.0 * sag)).max(half_span) * 2.0 + dh.abs();
    while catenary_midpoint_drop(hi, half_span, dh) > sag && hi < 1e9 {
        hi *= 2.0;
    }
    for _ in 0..64 {
        let mid = 0.5 * (lo + hi);
        let drop = catenary_midpoint_drop(mid, half_span, dh);
        if drop > sag {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// Solves for the horizontal catenary parameter `a > 0` satisfying `a * (cosh(half_span / a) - 1) = sag`.
pub fn solve_catenary_parameter_a(half_span: f32, sag: f32) -> f32 {
    let a = solve_sloped_catenary_a(f64::from(half_span), 0.0, f64::from(sag));
    if a.is_finite() {
        a as f32
    } else {
        f32::INFINITY
    }
}

/// Samples a true gravitational `Catenary` curve `y(x) = y0 + a * (cosh((x - x0)/a) - cosh(-x0/a))`
/// between `start` and `end`, accurately shifting the lowest point toward the lower anchor when
/// `start.y != end.y` (`IM-29`).
pub fn sample_catenary_curve(params: &CatenaryParams) -> Result<Vec<Vec3>, CoreError> {
    let p0 = ensure_finite_vec3(params.start)?;
    let p1 = ensure_finite_vec3(params.end)?;
    let sag = ensure_finite_f32(params.sag)?.max(0.0);
    let segments = params.segments.clamp(2, MAX_MATH_CURVE_SAMPLES);

    let delta = p1 - p0;
    let horiz = Vec3::new(delta.x, 0.0, delta.z);
    let span = f64::from(horiz.length());
    let half_span = span * 0.5;
    let dh = f64::from(delta.y);
    let a = solve_sloped_catenary_a(half_span, dh, f64::from(sag));

    let x0_shift = if a.is_finite() && half_span > 1e-6 {
        let v = (half_span / a).min(35.0);
        let sh_u = dh / (2.0 * a * v.sinh()).max(1e-12);
        half_span - a * sh_u.asinh()
    } else {
        half_span
    };
    let y_base_cosh = if a.is_finite() && half_span > 1e-6 {
        ((-x0_shift) / a).clamp(-35.0, 35.0).cosh()
    } else {
        1.0
    };

    let mut out = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let mut pt = p0.lerp(p1, t);
        if sag > 1e-5 {
            if a.is_finite() && half_span > 1e-6 {
                let x = f64::from(t) * span;
                let y_val = f64::from(p0.y)
                    + a * (((x - x0_shift) / a).clamp(-35.0, 35.0).cosh() - y_base_cosh);
                pt.y = y_val as f32;
            } else {
                // Degenerate vertical span fallback: smooth symmetric sag.
                pt.y -= 4.0 * sag * t * (1.0 - t);
            }
        }
        out.push(pt);
    }
    Ok(out)
}

/// Parameters for a 3D `Helix / Spiral` curve (`p(t) = (R(t) cos(w t), h t, R(t) sin(w t))`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HelixParams {
    pub center: Vec3,
    pub start_radius: f32,
    pub end_radius: f32,
    pub height: f32,
    /// Number of full `360°` turns (`> 0`).
    pub turns: f32,
    /// Total sample segments (`4..=512`, default `48`).
    pub segments: usize,
    /// Initial azimuth phase offset in radians.
    pub phase_rad: f32,
}

impl Default for HelixParams {
    fn default() -> Self {
        Self {
            center: Vec3::ZERO,
            start_radius: 0.4,
            end_radius: 0.4,
            height: 1.6,
            turns: 3.0,
            segments: 48,
            phase_rad: 0.0,
        }
    }
}

/// Samples a 3D `Helix / Spiral` polyline.
pub fn sample_helix_curve(params: &HelixParams) -> Result<Vec<Vec3>, CoreError> {
    let center = ensure_finite_vec3(params.center)?;
    let r0 = ensure_finite_f32(params.start_radius)?.max(0.0);
    let r1 = ensure_finite_f32(params.end_radius)?.max(0.0);
    let height = ensure_finite_f32(params.height)?;
    let turns = ensure_finite_f32(params.turns)?.clamp(-32.0, 32.0);
    let phase = ensure_finite_f32(params.phase_rad)?;
    let segments = params.segments.clamp(4, MAX_MATH_CURVE_SAMPLES);

    let omega = turns * TAU;
    let mut out = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let r = r0 + (r1 - r0) * t;
        let angle = phase + omega * t;
        out.push(center + Vec3::new(r * angle.cos(), height * t, r * angle.sin()));
    }
    Ok(out)
}

/// Surface layout mode for Golden-Angle Phyllotaxis distribution (`137.508°`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhyllotaxisSurface {
    #[default]
    Disk,
    Dome,
    Cylinder,
}

impl PhyllotaxisSurface {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "disk" | "flat" | "vogel" => Some(Self::Disk),
            "dome" | "hemisphere" | "sphere" => Some(Self::Dome),
            "cylinder" | "stem" | "spiral" => Some(Self::Cylinder),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disk => "disk",
            Self::Dome => "dome",
            Self::Cylinder => "cylinder",
        }
    }
}

/// Parameters for Golden-Angle (`137.508°`) Phyllotaxis organic distribution.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PhyllotaxisParams {
    pub center: Vec3,
    pub count: usize,
    pub radius: f32,
    pub height: f32,
    pub surface: PhyllotaxisSurface,
}

impl Default for PhyllotaxisParams {
    fn default() -> Self {
        Self {
            center: Vec3::ZERO,
            count: 48,
            radius: 0.6,
            height: 0.5,
            surface: PhyllotaxisSurface::Disk,
        }
    }
}

/// Sampled phyllotaxis placement with position, outward normal, azimuth angle, and scale hint.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PhyllotaxisPoint {
    pub index: usize,
    pub position: Vec3,
    pub normal: Vec3,
    pub angle_rad: f32,
    pub normalized_radius: f32,
}

/// Generates Golden-Angle (`137.508°`) Phyllotaxis points across a disk, dome, or cylinder.
pub fn generate_phyllotaxis_points(
    params: &PhyllotaxisParams,
) -> Result<Vec<PhyllotaxisPoint>, CoreError> {
    let center = ensure_finite_vec3(params.center)?;
    let radius = ensure_finite_f32(params.radius)?.max(1e-4);
    let height = ensure_finite_f32(params.height)?.max(0.0);
    let count = params.count.clamp(1, MAX_MATH_CURVE_SAMPLES);

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let u = (i as f32 + 0.5) / count as f32;
        let angle = i as f32 * GOLDEN_ANGLE_RAD;
        let (pos, normal, norm_r) = match params.surface {
            PhyllotaxisSurface::Disk => {
                let r_norm = u.sqrt();
                let r = r_norm * radius;
                (
                    center + Vec3::new(r * angle.cos(), 0.0, r * angle.sin()),
                    Vec3::Y,
                    r_norm,
                )
            }
            PhyllotaxisSurface::Dome => {
                let r_norm = u.sqrt();
                let phi = r_norm * (PI * 0.5);
                let sin_p = phi.sin();
                let cos_p = phi.cos();
                let dir = Vec3::new(sin_p * angle.cos(), cos_p, sin_p * angle.sin()).normalize();
                (
                    center + Vec3::new(dir.x * radius, dir.y * height.max(radius), dir.z * radius),
                    dir,
                    r_norm,
                )
            }
            PhyllotaxisSurface::Cylinder => {
                let dir = Vec3::new(angle.cos(), 0.0, angle.sin());
                (
                    center + Vec3::new(dir.x * radius, u * height, dir.z * radius),
                    dir,
                    1.0,
                )
            }
        };
        out.push(PhyllotaxisPoint {
            index: i,
            position: pos,
            normal,
            angle_rad: angle,
            normalized_radius: norm_r,
        });
    }
    Ok(out)
}

/// Sweeps a circular cross-section tube along `points` into a clean watertight `PolyMesh`.
pub fn generate_curve_tube_mesh_from_points(
    points: &[Vec3],
    radius: f32,
    radial_sides: usize,
    material: PaletteIndex,
    cap_ends: bool,
) -> Result<PolyMesh, CoreError> {
    if points.len() < 2 {
        return Err(CoreError::OutOfBounds);
    }
    let radius = ensure_finite_f32(radius)?.clamp(1e-4, 10.0);
    let sides = radial_sides.clamp(3, 24);
    let mut mesh = PolyMesh::new();

    // Parallel-transport framing for twist-free rings.
    let mut prev_tangent = (points[1] - points[0]).normalize_or_zero();
    if prev_tangent.length_squared() < 1e-8 {
        prev_tangent = Vec3::Y;
    }
    let seed = if prev_tangent.y.abs() < 0.9 {
        Vec3::Y
    } else {
        Vec3::X
    };
    let mut frame_n = (seed - prev_tangent * seed.dot(prev_tangent)).normalize_or_zero();
    if frame_n.length_squared() < 1e-8 {
        frame_n = Vec3::X;
    }

    let n_pts = points.len();
    for (idx, &p) in points.iter().enumerate() {
        let p = ensure_finite_vec3(p)?;
        let tangent = if idx == 0 {
            (points[1] - points[0]).normalize_or_zero()
        } else if idx + 1 == n_pts {
            (points[idx] - points[idx - 1]).normalize_or_zero()
        } else {
            (points[idx + 1] - points[idx - 1]).normalize_or_zero()
        };
        let tangent = if tangent.length_squared() < 1e-8 {
            prev_tangent
        } else {
            tangent
        };
        if idx > 0 {
            let dot_t = prev_tangent.dot(tangent).clamp(-1.0, 1.0);
            if dot_t > -0.999 {
                let rot = Quat::from_rotation_arc(prev_tangent, tangent);
                if rot.is_finite() {
                    frame_n = (rot * frame_n).normalize_or_zero();
                }
            } else {
                // 180° hairpin reversal: flip around current frame_n to avoid rotation_arc singularity.
                frame_n = -frame_n;
            }
            // Re-orthogonalize against tangent.
            frame_n = (frame_n - tangent * frame_n.dot(tangent)).normalize_or_zero();
            if frame_n.length_squared() < 1e-8 {
                let alt = if tangent.y.abs() < 0.9 {
                    Vec3::Y
                } else {
                    Vec3::X
                };
                frame_n = (alt - tangent * alt.dot(tangent)).normalize();
            }
        }
        let frame_b = tangent.cross(frame_n).normalize();
        prev_tangent = tangent;

        for s in 0..sides {
            let theta = TAU * (s as f32 / sides as f32);
            let offset = (frame_n * theta.cos() + frame_b * theta.sin()) * radius;
            mesh.vertices.push(p + offset);
        }
    }

    for seg in 0..(n_pts - 1) {
        let base0 = seg * sides;
        let base1 = (seg + 1) * sides;
        let v0 = seg as f32 / (n_pts - 1) as f32;
        let v1 = (seg + 1) as f32 / (n_pts - 1) as f32;
        for s in 0..sides {
            let sn = (s + 1) % sides;
            let u0 = s as f32 / sides as f32;
            let u1 = (s + 1) as f32 / sides as f32;
            let mut face = Face::new(vec![base0 + s, base0 + sn, base1 + sn, base1 + s], material);
            face.uvs = vec![[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
            mesh.faces.push(face);
        }
    }

    if cap_ends {
        let cap_uvs: Vec<[f32; 2]> = (0..sides)
            .map(|s| {
                let theta = TAU * (s as f32 / sides as f32);
                [0.5 + 0.5 * theta.cos(), 0.5 + 0.5 * theta.sin()]
            })
            .collect();
        let start_cap: Vec<usize> = (0..sides).rev().collect();
        let start_uvs: Vec<[f32; 2]> = cap_uvs.iter().rev().copied().collect();
        mesh.faces
            .push(Face::with_uvs(start_cap, material, start_uvs));
        let last_base = (n_pts - 1) * sides;
        let end_cap: Vec<usize> = (0..sides).map(|s| last_base + s).collect();
        mesh.faces.push(Face::with_uvs(end_cap, material, cap_uvs));
    }

    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = Some(60.0);
    Ok(mesh)
}

/// Per-vertex discrete Mean Curvature sample for Smart Material wear/cavity masking.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VertexCurvatureSample {
    pub vertex_index: usize,
    /// Signed discrete mean curvature (`> 0` convex / edge wear, `< 0` concave / cavity).
    pub mean_curvature: f32,
    /// Normalized convex wear mask in `[0, 1]` (edge wear / metal scratch).
    pub convexity_mask: f32,
    /// Normalized concave cavity mask in `[0, 1]` (dirt / rust / moss / AO).
    pub cavity_mask: f32,
    pub normal: Vec3,
}

/// Summary report returned by [`compute_mesh_mean_curvature`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshCurvatureReport {
    pub samples: Vec<VertexCurvatureSample>,
    pub min_curvature: f32,
    pub max_curvature: f32,
    pub mean_abs_curvature: f32,
    pub convex_vertex_count: usize,
    pub concave_vertex_count: usize,
}

/// Computes signed local Mean Curvature per vertex using discrete umbrella/Laplacian displacement
/// projected onto area-weighted outward vertex normals (`H = -0.5 * (L(p) · n)`).
///
/// Positive `mean_curvature` indicates convex ridges/corners (`convexity_mask` -> edge wear),
/// while negative `mean_curvature` indicates concave valleys/crevices (`cavity_mask` -> dirt/AO).
pub fn compute_mesh_mean_curvature(mesh: &PolyMesh) -> MeshCurvatureReport {
    let n = mesh.vertices.len();
    if n == 0 {
        return MeshCurvatureReport {
            samples: Vec::new(),
            min_curvature: 0.0,
            max_curvature: 0.0,
            mean_abs_curvature: 0.0,
            convex_vertex_count: 0,
            concave_vertex_count: 0,
        };
    }

    let mut normals = vec![Vec3::ZERO; n];
    let mut adj: Vec<BTreeMap<usize, ()>> = vec![BTreeMap::new(); n];

    for face in &mesh.faces {
        let len = face.vertices.len();
        if len < 3 {
            continue;
        }
        let mut fn_acc = Vec3::ZERO;
        for i in 0..len {
            let a_idx = face.vertices[i];
            let b_idx = face.vertices[(i + 1) % len];
            if a_idx < n && b_idx < n {
                adj[a_idx].insert(b_idx, ());
                adj[b_idx].insert(a_idx, ());
                fn_acc += mesh.vertices[a_idx].cross(mesh.vertices[b_idx]);
            }
        }
        for &vi in &face.vertices {
            if vi < n {
                normals[vi] += fn_acc;
            }
        }
    }

    let (bmin, bmax) = mesh.bounds();
    let char_scale = (bmax - bmin).length().max(1e-3);

    let mut samples = Vec::with_capacity(n);
    let mut min_c = f32::INFINITY;
    let mut max_c = f32::NEG_INFINITY;
    let mut abs_sum = 0.0f32;
    let mut convex_count = 0usize;
    let mut concave_count = 0usize;

    for i in 0..n {
        let unit_n = normals[i].normalize_or_zero();
        let unit_n = if unit_n.length_squared() < 1e-10 {
            Vec3::Y
        } else {
            unit_n
        };
        // Exact dimensional discrete mean curvature (`1/meter`):
        // On a sphere of radius R, every neighbor chord satisfies `-(p_j - p) · n / |p_j - p|^2 = 1 / (2R)`,
        // so `H = (2 / k) * sum( -(p_j - p) · n / |p_j - p|^2 ) = 1 / R` independent of edge length (`IM-24`).
        let p = mesh.vertices[i];
        let mut h_sum = 0.0f32;
        let mut nb_count = 0usize;
        for &nb in adj[i].keys() {
            let diff = mesh.vertices[nb] - p;
            let len_sq = diff.length_squared();
            if len_sq > MATH_EPSILON * MATH_EPSILON {
                h_sum += -(diff.dot(unit_n)) / len_sq;
                nb_count += 1;
            }
        }
        let mean_h = if nb_count > 0 {
            2.0 * h_sum / (nb_count as f32)
        } else {
            0.0
        };
        let mean_h = if mean_h.is_finite() { mean_h } else { 0.0 };

        // Dimensionless object-scale-invariant curvature `H * (char_scale * 0.5)` drives the
        // `[0, 1]` wear & cavity masks consistently across tiny props (cm) and large buildings (m).
        let norm_h = mean_h * (char_scale * 0.5);
        let convexity_mask = (norm_h / (norm_h.abs() + 0.35)).clamp(0.0, 1.0);
        let cavity_mask = ((-norm_h) / (norm_h.abs() + 0.35)).clamp(0.0, 1.0);

        if mean_h > 1e-3 {
            convex_count += 1;
        } else if mean_h < -1e-3 {
            concave_count += 1;
        }
        min_c = min_c.min(mean_h);
        max_c = max_c.max(mean_h);
        abs_sum += mean_h.abs();

        samples.push(VertexCurvatureSample {
            vertex_index: i,
            mean_curvature: mean_h,
            convexity_mask,
            cavity_mask,
            normal: unit_n,
        });
    }

    MeshCurvatureReport {
        samples,
        min_curvature: if min_c.is_finite() { min_c } else { 0.0 },
        max_curvature: if max_c.is_finite() { max_c } else { 0.0 },
        mean_abs_curvature: abs_sum / n as f32,
        convex_vertex_count: convex_count,
        concave_vertex_count: concave_count,
    }
}

/// Per-face UV Texel Density & Stretch quality diagnostic (`§2.6`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FaceUvQuality {
    pub face_index: usize,
    pub world_area: f32,
    pub uv_area: f32,
    /// `sqrt(A_uv / A_world) * texture_resolution` in texels per meter.
    pub texels_per_meter: f32,
    /// Anisotropic UV stretch ratio (`sigma_max / sigma_min >= 1.0`).
    pub stretch_ratio: f32,
    pub flipped: bool,
    pub out_of_bounds: bool,
    #[serde(default)]
    pub has_uvs: bool,
}

/// Aggregate UV Texel Density & Stretch report for pre-export `.glb` validation (`§2.6`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshUvTexelReport {
    pub texture_resolution: u32,
    pub face_count: usize,
    #[serde(default)]
    pub has_uvs: bool,
    #[serde(default)]
    pub missing_uv_face_count: usize,
    pub min_texels_per_meter: f32,
    pub max_texels_per_meter: f32,
    pub mean_texels_per_meter: f32,
    pub std_dev_texels_per_meter: f32,
    /// `min / max` uniformity score (`1.0` = perfectly uniform texel density).
    pub uniformity_ratio: f32,
    pub max_stretch_ratio: f32,
    pub flipped_face_count: usize,
    pub out_of_bounds_face_count: usize,
    pub faces: Vec<FaceUvQuality>,
}

/// Evaluates UV Texel Density (`sqrt(A_uv / A_world) * tex_res`), Jacobian stretch distortion,
/// flipped UVs, missing UVs, and `[0, 1]` bounds across all faces of `mesh`.
pub fn analyze_mesh_uv_texel_density(
    mesh: &PolyMesh,
    texture_resolution: u32,
) -> MeshUvTexelReport {
    let tex_res = texture_resolution.clamp(16, 16384) as f32;
    let mut faces = Vec::with_capacity(mesh.faces.len());
    let mut densities = Vec::with_capacity(mesh.faces.len());
    let mut min_td = f32::INFINITY;
    let mut max_td = 0.0f32;
    let mut max_stretch = 0.0f32;
    let mut flipped_count = 0usize;
    let mut oob_count = 0usize;
    let mut missing_uv_count = 0usize;

    for (fi, face) in mesh.faces.iter().enumerate() {
        let len = face.vertices.len();
        if len < 3 {
            continue;
        }
        let has_uvs = face.uvs.len() == len;
        let Some(&p0) = mesh.vertices.get(face.vertices[0]) else {
            continue;
        };

        let mut world_area = 0.0f32;
        let mut uv_signed_area = 0.0f32;
        let mut face_stretch = 0.0f32;
        let mut oob = false;

        if has_uvs {
            for &uv in &face.uvs {
                if !uv[0].is_finite()
                    || !uv[1].is_finite()
                    || uv[0] < -1e-4
                    || uv[0] > 1.0 + 1e-4
                    || uv[1] < -1e-4
                    || uv[1] > 1.0 + 1e-4
                {
                    oob = true;
                }
            }
        } else {
            missing_uv_count += 1;
        }

        let u0 = if has_uvs {
            Vec2::from_array(face.uvs[0])
        } else {
            Vec2::ZERO
        };

        for k in 1..(len - 1) {
            let (Some(&p1), Some(&p2)) = (
                mesh.vertices.get(face.vertices[k]),
                mesh.vertices.get(face.vertices[k + 1]),
            ) else {
                continue;
            };
            let e1 = p1 - p0;
            let e2 = p2 - p0;
            let tri_world_area = 0.5 * e1.cross(e2).length();
            world_area += tri_world_area;

            if has_uvs {
                let du1 = Vec2::from_array(face.uvs[k]) - u0;
                let du2 = Vec2::from_array(face.uvs[k + 1]) - u0;
                let det_uv = du1.x * du2.y - du1.y * du2.x;
                uv_signed_area += 0.5 * det_uv;

                // Compute 2x2 Jacobian singular value stretch ratio sigma_max / sigma_min.
                if det_uv.abs() > 1e-9 && tri_world_area > 1e-9 {
                    let inv_det = 1.0 / det_uv;
                    let ss = (e1 * du2.y - e2 * du1.y) * inv_det;
                    let st = (e2 * du1.x - e1 * du2.x) * inv_det;
                    let a = ss.length_squared();
                    let b = ss.dot(st);
                    let c = st.length_squared();
                    let trace = a + c;
                    let disc = ((a - c) * (a - c) + 4.0 * b * b).max(0.0).sqrt();
                    let lam_max = (0.5 * (trace + disc)).max(1e-12);
                    let lam_min = (0.5 * (trace - disc)).max(1e-12);
                    let ratio = (lam_max / lam_min).sqrt().min(1000.0);
                    if ratio.is_finite() {
                        face_stretch = face_stretch.max(ratio);
                    }
                }
            }
        }

        let uv_area = uv_signed_area.abs();
        let flipped = has_uvs && uv_signed_area < -1e-9;
        let texels_per_meter = if world_area > 1e-9 && uv_area > 0.0 {
            (uv_area / world_area).sqrt() * tex_res
        } else {
            0.0
        };

        if flipped {
            flipped_count += 1;
        }
        if oob {
            oob_count += 1;
        }
        if world_area > 1e-9 {
            densities.push(texels_per_meter);
            min_td = min_td.min(texels_per_meter);
            max_td = max_td.max(texels_per_meter);
        }
        max_stretch = max_stretch.max(face_stretch);

        faces.push(FaceUvQuality {
            face_index: fi,
            world_area,
            uv_area,
            texels_per_meter,
            stretch_ratio: face_stretch,
            flipped,
            out_of_bounds: oob,
            has_uvs,
        });
    }

    let mean_td = if densities.is_empty() {
        0.0
    } else {
        densities.iter().sum::<f32>() / densities.len() as f32
    };
    let std_dev = if densities.is_empty() {
        0.0
    } else {
        let var = densities
            .iter()
            .map(|&d| (d - mean_td) * (d - mean_td))
            .sum::<f32>()
            / densities.len() as f32;
        var.sqrt()
    };
    let min_td = if min_td.is_finite() { min_td } else { 0.0 };
    let uniformity_ratio = if max_td > 1e-6 {
        (min_td / max_td).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mesh_has_uvs = faces.len() > missing_uv_count;

    MeshUvTexelReport {
        texture_resolution: texture_resolution.clamp(16, 16384),
        face_count: faces.len(),
        has_uvs: mesh_has_uvs,
        missing_uv_face_count: missing_uv_count,
        min_texels_per_meter: min_td,
        max_texels_per_meter: max_td,
        mean_texels_per_meter: mean_td,
        std_dev_texels_per_meter: std_dev,
        uniformity_ratio,
        max_stretch_ratio: max_stretch,
        flipped_face_count: flipped_count,
        out_of_bounds_face_count: oob_count,
        faces,
    }
}

/// Pure Law-of-Cosines Analytic 2-Bone IK output (`§2.6`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AnalyticTwoBoneIkResult {
    pub mid_position: Vec3,
    pub end_position: Vec3,
    /// Interior shoulder/hip angle between aim vector and upper bone (radians).
    pub root_bend_angle_rad: f32,
    /// Interior knee/elbow flexion angle (0 = straight, PI = fully folded).
    pub mid_flexion_angle_rad: f32,
    /// World-space rotation delta for the upper bone.
    pub root_delta: Quat,
    /// World-space rotation delta for the lower bone (post root_delta).
    pub mid_delta: Quat,
    /// `true` when `target` exceeded `[|L1 - L2|, L1 + L2]` and was clamped.
    pub clamped: bool,
}

/// Solves pure Analytic 2-Bone IK via Law of Cosines for terrain foot-planting and tool/weapon grip.
pub fn solve_analytic_two_bone_ik(
    root_pos: Vec3,
    mid_pos: Vec3,
    end_pos: Vec3,
    target_pos: Vec3,
    pole_dir: Vec3,
) -> Result<AnalyticTwoBoneIkResult, CoreError> {
    let root = ensure_finite_vec3(root_pos)?;
    let mid = ensure_finite_vec3(mid_pos)?;
    let end = ensure_finite_vec3(end_pos)?;
    let target = ensure_finite_vec3(target_pos)?;
    let pole = ensure_finite_vec3(pole_dir)?;

    let l1 = (mid - root).length();
    let l2 = (end - mid).length();
    if l1 <= 1e-5 || l2 <= 1e-5 {
        return Err(CoreError::OutOfBounds);
    }

    let raw_to_target = target - root;
    let raw_dist = raw_to_target.length();
    let aim = if raw_dist > 1e-6 {
        raw_to_target / raw_dist
    } else {
        (mid - root).normalize()
    };

    let eps = l1.min(l2) * 1e-3;
    let min_reach = ((l1 - l2).abs() + eps).max(1e-5);
    let max_reach = (l1 + l2 - eps).max(min_reach + 1e-5);
    let dist = raw_dist.clamp(min_reach, max_reach);
    let clamped = (dist - raw_dist).abs() > 1e-4;

    let mut bend_dir = pole - aim * pole.dot(aim);
    if bend_dir.length_squared() < 1e-8 {
        let fallback = if aim.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        bend_dir = fallback - aim * fallback.dot(aim);
    }
    bend_dir = bend_dir.normalize();

    // Law of cosines:
    // cos(alpha) = (l1^2 + dist^2 - l2^2) / (2 * l1 * dist)
    // cos(beta)  = (l1^2 + l2^2 - dist^2) / (2 * l1 * l2)
    let cos_alpha = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
    let root_bend_angle_rad = cos_alpha.acos();
    let cos_beta = ((l1 * l1 + l2 * l2 - dist * dist) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
    let mid_flexion_angle_rad = PI - cos_beta.acos();

    let new_mid = root + aim * (l1 * cos_alpha) + bend_dir * (l1 * root_bend_angle_rad.sin());
    let new_end = root + aim * dist;

    let old_u1 = (mid - root).normalize();
    let new_u1 = (new_mid - root).normalize();
    let root_delta = Quat::from_rotation_arc(old_u1, new_u1);

    let old_u2_rotated = (root_delta * (end - mid)).normalize();
    let new_u2 = (new_end - new_mid).normalize();
    let mid_delta = Quat::from_rotation_arc(old_u2_rotated, new_u2);

    Ok(AnalyticTwoBoneIkResult {
        mid_position: new_mid,
        end_position: new_end,
        root_bend_angle_rad,
        mid_flexion_angle_rad,
        root_delta,
        mid_delta,
        clamped,
    })
}

/// Parameters for a Damped Harmonic Spring (`x'' + 2*zeta*omega*x' + omega^2*(x - target) = 0`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DampedSpringParams {
    /// Undamped angular natural frequency `omega` in rad/s (`> 0`).
    pub angular_freq_omega: f32,
    /// Damping ratio `zeta` (`< 1` underdamped/bouncy, `= 1` critically damped, `> 1` overdamped).
    pub damping_ratio_zeta: f32,
}

impl Default for DampedSpringParams {
    fn default() -> Self {
        Self {
            angular_freq_omega: 14.0,
            damping_ratio_zeta: 0.75,
        }
    }
}

/// 1D state for [`step_damped_spring_1d`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct DampedSpringState1D {
    pub value: f32,
    pub velocity: f32,
}

/// 3D state for [`step_damped_spring_3d`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct DampedSpringState3D {
    pub position: Vec3,
    pub velocity: Vec3,
}

/// Advances a 1D damped harmonic oscillator using exact closed-form analytical integration
/// (unconditionally stable for any `dt >= 0`, `omega > 0`, `zeta >= 0`).
pub fn step_damped_spring_1d(
    state: DampedSpringState1D,
    target: f32,
    dt: f32,
    params: &DampedSpringParams,
) -> DampedSpringState1D {
    if !state.value.is_finite()
        || !state.velocity.is_finite()
        || !target.is_finite()
        || !dt.is_finite()
        || !params.angular_freq_omega.is_finite()
        || !params.damping_ratio_zeta.is_finite()
        || dt <= 0.0
    {
        return state;
    }
    let omega = params.angular_freq_omega.clamp(1e-3, 500.0);
    let zeta = params.damping_ratio_zeta.clamp(0.0, 20.0);
    let x0 = state.value - target;
    let v0 = state.velocity;

    let (x, v) = if zeta < 1.0 - 1e-4 {
        // Underdamped
        let wd = omega * (1.0 - zeta * zeta).sqrt();
        let decay = (-zeta * omega * dt).exp();
        let c1 = x0;
        let c2 = (v0 + zeta * omega * x0) / wd;
        let cos_t = (wd * dt).cos();
        let sin_t = (wd * dt).sin();
        let x = decay * (c1 * cos_t + c2 * sin_t);
        let v = decay
            * ((-zeta * omega * c1 + wd * c2) * cos_t + (-zeta * omega * c2 - wd * c1) * sin_t);
        (x, v)
    } else if zeta <= 1.0 + 1e-4 {
        // Critically damped
        let decay = (-omega * dt).exp();
        let c1 = x0;
        let c2 = v0 + omega * x0;
        let x = decay * (c1 + c2 * dt);
        let v = decay * (c2 - omega * (c1 + c2 * dt));
        (x, v)
    } else {
        // Overdamped
        let s = (zeta * zeta - 1.0).sqrt();
        let r1 = -omega * (zeta - s);
        let r2 = -omega * (zeta + s);
        let c2 = (v0 - r1 * x0) / (r2 - r1);
        let c1 = x0 - c2;
        let e1 = (r1 * dt).exp();
        let e2 = (r2 * dt).exp();
        let x = c1 * e1 + c2 * e2;
        let v = c1 * r1 * e1 + c2 * r2 * e2;
        (x, v)
    };

    DampedSpringState1D {
        value: target + x,
        velocity: v,
    }
}

/// Advances a 3D damped harmonic spring independently per axis with unconditional stability.
pub fn step_damped_spring_3d(
    state: DampedSpringState3D,
    target: Vec3,
    dt: f32,
    params: &DampedSpringParams,
) -> DampedSpringState3D {
    let sx = step_damped_spring_1d(
        DampedSpringState1D {
            value: state.position.x,
            velocity: state.velocity.x,
        },
        target.x,
        dt,
        params,
    );
    let sy = step_damped_spring_1d(
        DampedSpringState1D {
            value: state.position.y,
            velocity: state.velocity.y,
        },
        target.y,
        dt,
        params,
    );
    let sz = step_damped_spring_1d(
        DampedSpringState1D {
            value: state.position.z,
            velocity: state.velocity.z,
        },
        target.z,
        dt,
        params,
    );
    DampedSpringState3D {
        position: Vec3::new(sx.value, sy.value, sz.value),
        velocity: Vec3::new(sx.velocity, sy.velocity, sz.velocity),
    }
}

/// Look-dev preset for the 3-Point Studio Light Solver (`§2.6`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreePointLightPreset {
    #[default]
    NeutralStudio,
    DramaticRembrandt,
    SoftProduct,
    RimSilhouette,
}

impl ThreePointLightPreset {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "neutral_studio" | "neutral" | "studio" => Some(Self::NeutralStudio),
            "dramatic_rembrandt" | "dramatic" | "rembrandt" => Some(Self::DramaticRembrandt),
            "soft_product" | "product" | "soft" => Some(Self::SoftProduct),
            "rim_silhouette" | "silhouette" | "rim" => Some(Self::RimSilhouette),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NeutralStudio => "neutral_studio",
            Self::DramaticRembrandt => "dramatic_rembrandt",
            Self::SoftProduct => "soft_product",
            Self::RimSilhouette => "rim_silhouette",
        }
    }
}

/// Single solved studio light placement ready to spawn as a `SceneLight` node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SolvedStudioLight {
    pub role: String,
    pub light: SceneLight,
    pub position: Vec3,
    pub direction: Vec3,
    pub rotation: Quat,
}

/// Complete Key + Fill + Rim lighting rig derived from target AABB and camera position (`§2.6`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreePointLightingSolution {
    pub preset: ThreePointLightPreset,
    pub target_center: Vec3,
    pub bounding_radius: f32,
    pub key: SolvedStudioLight,
    pub fill: SolvedStudioLight,
    pub rim: SolvedStudioLight,
}

/// Solves deterministic Key, Fill, and Rim studio light positions, orientations, cones,
/// ranges, and intensities from target AABB `(bounds_min, bounds_max)` and `camera_pos`.
pub fn solve_three_point_studio_lights(
    bounds_min: Vec3,
    bounds_max: Vec3,
    camera_pos: Vec3,
    preset: ThreePointLightPreset,
) -> Result<ThreePointLightingSolution, CoreError> {
    let bmin = ensure_finite_vec3(bounds_min)?;
    let bmax = ensure_finite_vec3(bounds_max)?;
    if bmin.x > bmax.x || bmin.y > bmax.y || bmin.z > bmax.z {
        return Err(CoreError::OutOfBounds);
    }
    let cam = ensure_finite_vec3(camera_pos)?;

    let center = (bmin + bmax) * 0.5;
    let radius = ((bmax - bmin).length() * 0.5).max(0.25);

    // Camera-relative horizontal basis (`cam_dir` points from target toward camera).
    let mut cam_horiz = Vec3::new(cam.x - center.x, 0.0, cam.z - center.z);
    if cam_horiz.length_squared() < 1e-6 {
        cam_horiz = Vec3::Z;
    }
    let forward = cam_horiz.normalize();
    let right = Vec3::Y.cross(forward).normalize();
    let up = Vec3::Y;

    let (
        key_az_deg,
        key_el_deg,
        key_int,
        key_col,
        fill_az_deg,
        fill_el_deg,
        fill_int,
        fill_col,
        rim_az_deg,
        rim_el_deg,
        rim_int,
        rim_col,
    ) = match preset {
        ThreePointLightPreset::NeutralStudio => (
            42.0f32,
            38.0f32,
            5.5f32,
            [1.0, 0.96, 0.90],
            -48.0f32,
            18.0f32,
            2.2f32,
            [0.84, 0.91, 1.0],
            155.0f32,
            40.0f32,
            3.4f32,
            [0.92, 0.96, 1.0],
        ),
        ThreePointLightPreset::DramaticRembrandt => (
            52.0,
            45.0,
            8.0,
            [1.0, 0.90, 0.78],
            -55.0,
            12.0,
            1.1,
            [0.68, 0.80, 1.0],
            162.0,
            48.0,
            4.5,
            [0.88, 0.94, 1.0],
        ),
        ThreePointLightPreset::SoftProduct => (
            35.0,
            34.0,
            4.6,
            [1.0, 0.99, 0.97],
            -38.0,
            24.0,
            3.0,
            [0.95, 0.97, 1.0],
            148.0,
            35.0,
            2.6,
            [1.0, 1.0, 1.0],
        ),
        ThreePointLightPreset::RimSilhouette => (
            65.0,
            32.0,
            2.4,
            [0.95, 0.92, 0.88],
            -65.0,
            15.0,
            0.9,
            [0.62, 0.74, 0.95],
            172.0,
            36.0,
            7.5,
            [0.95, 0.98, 1.0],
        ),
    };

    let place = |role: &str,
                 az_deg: f32,
                 el_deg: f32,
                 dist_mult: f32,
                 kind: SceneLightKind,
                 color: [f32; 3],
                 intensity: f32,
                 inner_deg: f32,
                 outer_deg: f32|
     -> Result<SolvedStudioLight, CoreError> {
        let az = az_deg.to_radians();
        let el = el_deg.to_radians();
        let horiz_dir = (forward * az.cos() + right * az.sin()).normalize();
        let offset_dir = (horiz_dir * el.cos() + up * el.sin()).normalize();
        let dist = radius * dist_mult;
        let pos = center + offset_dir * dist;
        let dir = (center - pos).normalize();
        let rot = quat_from_light_direction(dir)?;
        let range = (dist * 2.8).clamp(2.0, 450.0);
        Ok(SolvedStudioLight {
            role: role.to_string(),
            light: SceneLight {
                kind,
                color,
                intensity,
                range,
                inner_cone_deg: inner_deg,
                outer_cone_deg: outer_deg,
                enabled: true,
            },
            position: pos,
            direction: dir,
            rotation: rot,
        })
    };

    let key = place(
        "KeyLight",
        key_az_deg,
        key_el_deg,
        3.2,
        SceneLightKind::Spot,
        key_col,
        key_int,
        24.0,
        42.0,
    )?;
    let fill = place(
        "FillLight",
        fill_az_deg,
        fill_el_deg,
        3.8,
        SceneLightKind::Point,
        fill_col,
        fill_int,
        35.0,
        55.0,
    )?;
    let rim = place(
        "RimLight",
        rim_az_deg,
        rim_el_deg,
        3.4,
        SceneLightKind::Rim,
        rim_col,
        rim_int,
        20.0,
        38.0,
    )?;

    Ok(ThreePointLightingSolution {
        preset,
        target_center: center,
        bounding_radius: radius,
        key,
        fill,
        rim,
    })
}
