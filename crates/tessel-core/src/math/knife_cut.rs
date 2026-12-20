//! Localized Knife-Cut Ribbon & V/U-Groove Engraving Math (`M2` / `§2.1`).
//!
//! Computes exact perpendicular distance & normalized arc-length along straight lines or
//! connected S-curve polylines, tapered V-Groove / U-Groove depth profiles with optional
//! lip micro-ridge, miter-clamped ribbon geometry (`~6 × segments` tris for V-Groove),
//! and an SDF V-wedge subtraction fallback when a cut penetrates a box edge.

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{check_generated_triangle_limit, Face, LowPolyMesh};
use crate::palette::PaletteIndex;

use super::nano::{
    ensure_finite_f32, ensure_finite_vec2, ensure_finite_vec3, smoothstep, MATH_EPSILON,
};
use super::procedural::sample_catmull_rom_chain;
use super::sdf_cutout::CutoutFaceAxis;
use super::spatial2d::closest_point_on_segment_2d;

/// Maximum polyline control points accepted by knife-cut engraving.
pub const MAX_KNIFE_CUT_POINTS: usize = 256;

/// Maximum miter extension factor at sharp S-curve bends (prevents self-intersecting spikes).
pub const MAX_MITER_LIMIT: f32 = 2.0;

/// Groove cross-section profile (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrooveProfileKind {
    /// Sharp V-shaped knife cut: `Δh = -D(u) * (1 - r)`.
    #[default]
    VGroove,
    /// Rounded U-shaped chisel/carving groove: `Δh = -D(u) * sqrt(1 - r²)`.
    UGroove,
}

impl GrooveProfileKind {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw
            .contains(|c: char| c.is_control() || matches!(c, '\u{00A0}' | '\u{FEFF}' | '\u{200B}'))
        {
            return None;
        }
        match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
            "v" | "v_groove" | "v-groove" | "sharp" => Some(Self::VGroove),
            "u" | "u_groove" | "u-groove" | "round" | "blunt" => Some(Self::UGroove),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VGroove => "v_groove",
            Self::UGroove => "u_groove",
        }
    }
}

/// Closest-point query result along a 2D polyline groove path (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PolylineGrooveSample {
    /// Perpendicular distance `d_⊥` from query point to the polyline.
    pub perp_distance: f32,
    /// Normalized arc-length parameter `u ∈ [0, 1]` from start to end of the polyline.
    pub arc_u: f32,
    /// Closest point on the polyline.
    pub closest_point: Vec2,
    /// Unit tangent along the polyline at `closest_point`.
    pub tangent: Vec2,
    /// Signed lateral distance (positive to the left of `tangent`).
    pub signed_offset: f32,
}

/// Parameters for localized knife-cut ribbon engraving on a slab / box face (`§2.1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnifeCutParams {
    pub host_center: Vec3,
    pub host_half_extents: Vec3,
    pub face_axis: CutoutFaceAxis,
    /// 2D path coordinates in face-local `(u, v)` space (`[-e_u, +e_u] × [-e_v, +e_v]`).
    pub points_2d: Vec<Vec2>,
    pub profile: GrooveProfileKind,
    /// Maximum groove depth `D > 0`.
    pub max_depth: f32,
    /// Explicit half-width `w`; when `None`, computed from `max_depth * tan(blade_angle_deg / 2)`.
    pub half_width: Option<f32>,
    /// Blade bevel angle `α` in degrees (`5.0..=160.0`, default `60.0`) used when `half_width` is `None`.
    pub blade_angle_deg: f32,
    /// Normalized tip-taper fraction `τ ∈ [0.0, 0.49]` (default `0.15`).
    pub tip_taper: f32,
    /// Optional subtle raised lip micro-ridge height at `r ≈ 1.0` (`>= 0.0`).
    pub lip_ridge_height: f32,
    /// Smooth Catmull-Rom subdivisions per input segment (`1` = raw polyline, `>= 2` = smooth S-curve).
    pub subdivisions_per_segment: u32,
    pub material: PaletteIndex,
    pub max_triangles: Option<usize>,
}

impl Default for KnifeCutParams {
    fn default() -> Self {
        Self {
            host_center: Vec3::ZERO,
            host_half_extents: Vec3::splat(0.5),
            face_axis: CutoutFaceAxis::PosZ,
            points_2d: vec![Vec2::new(-0.3, 0.0), Vec2::new(0.3, 0.0)],
            profile: GrooveProfileKind::VGroove,
            max_depth: 0.06,
            half_width: None,
            blade_angle_deg: 60.0,
            tip_taper: 0.15,
            lip_ridge_height: 0.0,
            subdivisions_per_segment: 4,
            material: PaletteIndex::DEFAULT_ACTIVE,
            max_triangles: None,
        }
    }
}

/// Output summary & generated mesh for localized knife-cut ribbon engraving (`§2.1`).
#[derive(Debug, Clone, PartialEq)]
pub struct KnifeCutResult {
    pub mesh: LowPolyMesh,
    pub groove_length: f32,
    pub effective_half_width: f32,
    pub ribbon_segments: usize,
}

/// Computes effective groove half-width `w = D * tan(α / 2)` when `explicit_half_width` is `None`.
#[inline]
pub fn resolve_knife_half_width(
    max_depth: f32,
    explicit_half_width: Option<f32>,
    blade_angle_deg: f32,
) -> Result<f32, CoreError> {
    ensure_finite_f32(max_depth)?;
    ensure_finite_f32(blade_angle_deg)?;
    if max_depth <= MATH_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    if let Some(w) = explicit_half_width {
        ensure_finite_f32(w)?;
        if w <= MATH_EPSILON {
            return Err(CoreError::OutOfBounds);
        }
        return Ok(w);
    }
    if !(5.0..=160.0).contains(&blade_angle_deg) {
        return Err(CoreError::OutOfBounds);
    }
    Ok(max_depth * (blade_angle_deg.to_radians() * 0.5).tan())
}

/// Evaluates closest point, perpendicular distance `d_⊥`, and normalized arc-length `u ∈ [0, 1]`
/// from 2D query point `p` to a connected polyline `points` (`§2.1`).
pub fn polyline_closest_point_2d(p: Vec2, points: &[Vec2]) -> Option<PolylineGrooveSample> {
    if points.len() < 2 {
        return None;
    }
    let mut cum_len = Vec::with_capacity(points.len());
    cum_len.push(0.0f32);
    let mut total_len = 0.0f32;
    for i in 0..(points.len() - 1) {
        total_len += points[i].distance(points[i + 1]);
        cum_len.push(total_len);
    }
    if total_len <= MATH_EPSILON {
        return None;
    }

    let mut best_dist_sq = f32::INFINITY;
    let mut best_sample = None;

    for i in 0..(points.len() - 1) {
        let a = points[i];
        let b = points[i + 1];
        let seg = b - a;
        let seg_len = seg.length();
        if seg_len <= MATH_EPSILON {
            continue;
        }
        let closest = closest_point_on_segment_2d(p, a, b);
        let diff = p - closest;
        let dist_sq = diff.length_squared();
        if dist_sq < best_dist_sq {
            best_dist_sq = dist_sq;
            let local_t = ((closest - a).dot(seg) / (seg_len * seg_len)).clamp(0.0, 1.0);
            let arc_u = ((cum_len[i] + local_t * seg_len) / total_len).clamp(0.0, 1.0);
            let tangent = seg / seg_len;
            let left_n = Vec2::new(-tangent.y, tangent.x);
            let signed_offset = diff.dot(left_n);
            best_sample = Some(PolylineGrooveSample {
                perp_distance: dist_sq.sqrt(),
                arc_u,
                closest_point: closest,
                tangent,
                signed_offset,
            });
        }
    }
    best_sample
}

/// Evaluates the tapered knife depth `D(u) = D * smoothstep(0, τ, u) * smoothstep(0, τ, 1 - u)`.
#[inline]
pub fn eval_tapered_groove_depth(max_depth: f32, arc_u: f32, tip_taper: f32) -> f32 {
    let tau = tip_taper.clamp(0.0, 0.49);
    if tau <= MATH_EPSILON {
        return max_depth;
    }
    let u = arc_u.clamp(0.0, 1.0);
    max_depth * smoothstep(0.0, tau, u) * smoothstep(0.0, tau, 1.0 - u)
}

/// Evaluates the groove height displacement `Δh` at perpendicular distance `d_perp` and normalized
/// arc-length `arc_u` for `VGroove` or `UGroove` with optional lip micro-ridge (`§2.1`).
pub fn eval_groove_displacement(
    d_perp: f32,
    arc_u: f32,
    max_depth: f32,
    half_width: f32,
    tip_taper: f32,
    profile: GrooveProfileKind,
    lip_ridge_height: f32,
) -> f32 {
    if half_width <= MATH_EPSILON {
        return 0.0;
    }
    let depth_u = eval_tapered_groove_depth(max_depth, arc_u, tip_taper);
    let r = (d_perp / half_width).max(0.0);
    let groove_dh = if r >= 1.0 {
        0.0
    } else {
        match profile {
            GrooveProfileKind::VGroove => -depth_u * (1.0 - r),
            GrooveProfileKind::UGroove => -depth_u * (1.0 - r * r).max(0.0).sqrt(),
        }
    };
    let lip_dh = if lip_ridge_height > MATH_EPSILON {
        let taper_factor = if max_depth > MATH_EPSILON {
            depth_u / max_depth
        } else {
            1.0
        };
        let delta = (r - 1.0) / 0.18;
        lip_ridge_height * taper_factor * (-delta * delta).exp()
    } else {
        0.0
    };
    groove_dh + lip_dh
}

/// SDF fallback for a V-wedge / U-groove cut along a 2D polyline on `face_axis` (used when a
/// knife cut penetrates through the side edge of a box, `§2.1`).
#[allow(clippy::too_many_arguments)]
pub fn sdf_knife_groove_wedge(
    local_p: Vec3,
    host_half_extents: Vec3,
    face_axis: CutoutFaceAxis,
    points_2d: &[Vec2],
    max_depth: f32,
    half_width: f32,
    tip_taper: f32,
    profile: GrooveProfileKind,
) -> f32 {
    let (u_ax, v_ax, n_ax) = face_axis.basis();
    let face_h = face_axis.face_coord(host_half_extents);
    let uv = Vec2::new(local_p.dot(u_ax), local_p.dot(v_ax));
    let height_above_face = local_p.dot(n_ax) - face_h;
    let Some(sample) = polyline_closest_point_2d(uv, points_2d) else {
        return f32::INFINITY;
    };
    let dh = eval_groove_displacement(
        sample.perp_distance,
        sample.arc_u,
        max_depth,
        half_width,
        tip_taper,
        profile,
        0.0,
    );
    if dh >= -MATH_EPSILON {
        let outside_r = (sample.perp_distance - half_width).max(0.0);
        let below = (-height_above_face).max(0.0);
        return (outside_r * outside_r + below * below).sqrt().max(1e-4);
    }
    // Inside groove footprint: carved volume is between `face_h + dh` and `+∞` above the face.
    let dist_from_bottom = (face_h + dh) - local_p.dot(n_ax);
    let dist_from_wall = sample.perp_distance - half_width;
    dist_from_bottom.max(dist_from_wall)
}

fn resample_groove_path_2d(
    points: &[Vec2],
    subdivisions_per_segment: u32,
) -> Result<Vec<Vec2>, CoreError> {
    if points.len() <= 2 || subdivisions_per_segment <= 1 {
        if points.len() == 2 && subdivisions_per_segment > 1 {
            let steps = subdivisions_per_segment.clamp(1, 32) as usize;
            let mut out = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                out.push(points[0].lerp(points[1], t));
            }
            return Ok(out);
        }
        return Ok(points.to_vec());
    }
    let pts3: Vec<Vec3> = points.iter().map(|p| Vec3::new(p.x, p.y, 0.0)).collect();
    let sampled = sample_catmull_rom_chain(
        &pts3,
        subdivisions_per_segment.clamp(1, 16) as usize,
        false,
        0.5,
    )?;
    Ok(sampled.into_iter().map(|p| Vec2::new(p.x, p.y)).collect())
}

/// Computes miter-clamped 2D left-normal offset vectors at every vertex of a polyline so sharp
/// `S`-curve bends never self-intersect (`§2.1`).
fn compute_miter_offsets_2d(path: &[Vec2], half_width: f32) -> Vec<Vec2> {
    let n = path.len();
    let mut offsets = Vec::with_capacity(n);
    for i in 0..n {
        let t_prev = if i > 0 {
            (path[i] - path[i - 1]).normalize_or_zero()
        } else {
            Vec2::ZERO
        };
        let t_next = if i + 1 < n {
            (path[i + 1] - path[i]).normalize_or_zero()
        } else {
            Vec2::ZERO
        };
        let n_prev = Vec2::new(-t_prev.y, t_prev.x);
        let n_next = Vec2::new(-t_next.y, t_next.x);
        let offset = if t_prev.length_squared() <= MATH_EPSILON {
            n_next * half_width
        } else if t_next.length_squared() <= MATH_EPSILON {
            n_prev * half_width
        } else {
            let bisector = (n_prev + n_next).normalize_or_zero();
            if bisector.length_squared() <= MATH_EPSILON {
                n_next * half_width
            } else {
                let denom = bisector.dot(n_next).max(1.0 / MAX_MITER_LIMIT);
                let miter_len = (half_width / denom).min(half_width * MAX_MITER_LIMIT);
                bisector * miter_len
            }
        };
        offsets.push(offset);
    }
    offsets
}

/// Generates a localized Knife-Cut Ribbon engraved onto the specified face of a Low-Poly host box
/// (`~6 × segments` tris for V-Groove ribbon + clean perimeter framing + hard-edge crease records,
/// `§2.1`).
pub fn generate_knife_cut_mesh(params: &KnifeCutParams) -> Result<KnifeCutResult, CoreError> {
    ensure_finite_vec3(params.host_center)?;
    ensure_finite_vec3(params.host_half_extents)?;
    ensure_finite_f32(params.max_depth)?;
    ensure_finite_f32(params.tip_taper)?;
    ensure_finite_f32(params.lip_ridge_height)?;
    if params.host_half_extents.min_element() <= MATH_EPSILON
        || params.points_2d.len() < 2
        || params.points_2d.len() > MAX_KNIFE_CUT_POINTS
        || params.lip_ridge_height < 0.0
    {
        return Err(CoreError::OutOfBounds);
    }
    for &p in &params.points_2d {
        ensure_finite_vec2(p)?;
    }

    let half_w =
        resolve_knife_half_width(params.max_depth, params.half_width, params.blade_angle_deg)?;

    let (u_ax, v_ax, n_ax) = params.face_axis.basis();
    let face_u_ext = u_ax.abs().dot(params.host_half_extents);
    let face_v_ext = v_ax.abs().dot(params.host_half_extents);
    let face_n_ext = n_ax.abs().dot(params.host_half_extents);

    let safe_depth = params.max_depth.min((face_n_ext * 1.9).max(MATH_EPSILON));

    let path = resample_groove_path_2d(&params.points_2d, params.subdivisions_per_segment)?;
    if path.len() < 2 {
        return Err(CoreError::OutOfBounds);
    }

    let mut cum_len = Vec::with_capacity(path.len());
    cum_len.push(0.0f32);
    let mut total_len = 0.0f32;
    for i in 0..(path.len() - 1) {
        total_len += path[i].distance(path[i + 1]);
        cum_len.push(total_len);
    }
    if total_len <= MATH_EPSILON {
        return Err(CoreError::OutOfBounds);
    }

    // Clamp groove path and mitered ribbon vertices strictly inside the host face boundary so
    // the ribbon loop forms a clean interior hole inside the top-face rectangle.
    let edge_pad = (face_u_ext.min(face_v_ext) * 0.02).clamp(1e-4, 0.02);
    let max_u_inner = (face_u_ext - edge_pad).max(0.0);
    let max_v_inner = (face_v_ext - edge_pad).max(0.0);
    let path_margin = (half_w + edge_pad).min(face_u_ext.min(face_v_ext) * 0.45);
    let clamped_path: Vec<Vec2> = path
        .iter()
        .map(|&p| {
            Vec2::new(
                p.x.clamp(
                    -(face_u_ext - path_margin).max(0.0),
                    (face_u_ext - path_margin).max(0.0),
                ),
                p.y.clamp(
                    -(face_v_ext - path_margin).max(0.0),
                    (face_v_ext - path_margin).max(0.0),
                ),
            )
        })
        .collect();

    let offsets = compute_miter_offsets_2d(&clamped_path, half_w);

    // Cross-section stations `r ∈ [-1, +1]`:
    // VGroove: 3 stations (-1.0 left lip, 0.0 center crease, +1.0 right lip) -> 2 quads/seg = 4 tris/seg (+ caps ~6 tris/seg).
    // UGroove: 5 stations (-1.0, -0.5, 0.0, +0.5, +1.0) -> 4 quads/seg for smooth concave U trough.
    let stations: &[f32] = match params.profile {
        GrooveProfileKind::VGroove => &[-1.0, 0.0, 1.0],
        GrooveProfileKind::UGroove => &[-1.0, -0.5, 0.0, 0.5, 1.0],
    };
    let cols = stations.len();
    let rows = clamped_path.len();
    let est_tris = (rows - 1) * (cols - 1) * 2 + 24;
    check_generated_triangle_limit("knife_cut_ribbon", est_tris, params.max_triangles)?;

    let mut vertices: Vec<Vec3> = Vec::with_capacity(rows * cols + 16);
    let mut faces: Vec<Face> = Vec::with_capacity((rows - 1) * (cols - 1) + 16);
    let mut crease_edges: Vec<(usize, usize)> = Vec::new();
    let mat = params.material;

    let to_world = |uv: Vec2, dh: f32| -> Vec3 {
        params.host_center + u_ax * uv.x + v_ax * uv.y + n_ax * (face_n_ext + dh)
    };

    // Build ribbon vertices: rows × cols.
    for (row_i, (&center_uv, &miter_off)) in clamped_path.iter().zip(offsets.iter()).enumerate() {
        let u_arc = (cum_len[row_i] / total_len).clamp(0.0, 1.0);
        for &s in stations {
            let uv = Vec2::new(
                (center_uv.x + miter_off.x * s).clamp(-max_u_inner, max_u_inner),
                (center_uv.y + miter_off.y * s).clamp(-max_v_inner, max_v_inner),
            );
            let dh = eval_groove_displacement(
                s.abs() * half_w,
                u_arc,
                safe_depth,
                half_w,
                params.tip_taper,
                params.profile,
                params.lip_ridge_height,
            );
            vertices.push(to_world(uv, dh));
        }
    }

    // Emit ribbon quads (oriented outward along +n_ax).
    let center_col = cols / 2;
    for r in 0..(rows - 1) {
        for c in 0..(cols - 1) {
            let v00 = r * cols + c;
            let v01 = r * cols + (c + 1);
            let v11 = (r + 1) * cols + (c + 1);
            let v10 = (r + 1) * cols + c;
            let p0 = vertices[v00];
            let p1 = vertices[v01];
            let p2 = vertices[v11];
            let quad = if (p1 - p0).cross(p2 - p0).dot(n_ax) >= 0.0 {
                vec![v00, v01, v11, v10]
            } else {
                vec![v00, v10, v11, v01]
            };
            faces.push(Face::new(quad, mat));
        }
        // Record hard crease edges along the center V bottom and both outer lips.
        for crease_c in [0usize, center_col, cols - 1] {
            let a = r * cols + crease_c;
            let b = (r + 1) * cols + crease_c;
            crease_edges.push(if a < b { (a, b) } else { (b, a) });
        }
    }

    // Emit the 5 untouched outer faces + top-face perimeter frame of the host box so the
    // engraved block is immediately previewable and editable in the viewport.
    let base_idx = vertices.len();
    let corners_uv = [
        Vec2::new(-face_u_ext, -face_v_ext),
        Vec2::new(face_u_ext, -face_v_ext),
        Vec2::new(face_u_ext, face_v_ext),
        Vec2::new(-face_u_ext, face_v_ext),
    ];
    // Top face corners (indices base_idx..base_idx+4) and bottom face corners (base_idx+4..base_idx+8).
    for &uv in &corners_uv {
        vertices.push(to_world(uv, 0.0));
    }
    for &uv in &corners_uv {
        vertices.push(params.host_center + u_ax * uv.x + v_ax * uv.y - n_ax * face_n_ext);
    }

    let t0 = base_idx;
    let t1 = base_idx + 1;
    let t2 = base_idx + 2;
    let t3 = base_idx + 3;
    let b0 = base_idx + 4;
    let b1 = base_idx + 5;
    let b2 = base_idx + 6;
    let b3 = base_idx + 7;

    let push_box_face = |faces: &mut Vec<Face>, mut q: [usize; 4], hint: Vec3| {
        let n = (vertices[q[1]] - vertices[q[0]]).cross(vertices[q[2]] - vertices[q[0]]);
        if n.dot(hint) < 0.0 {
            q.reverse();
        }
        faces.push(Face::new(q.to_vec(), mat));
    };

    // Back face (-n_ax) and 4 side walls (±u_ax, ±v_ax).
    push_box_face(&mut faces, [b0, b3, b2, b1], -n_ax);
    push_box_face(&mut faces, [b0, b1, t1, t0], -v_ax);
    push_box_face(&mut faces, [b1, b2, t2, t1], u_ax);
    push_box_face(&mut faces, [b2, b3, t3, t2], v_ax);
    push_box_face(&mut faces, [b3, b0, t0, t3], -u_ax);

    // Stitch the outer lip perimeter of the groove ribbon cleanly to the 4 top-face box corners
    // using a deterministic fan around the ribbon boundary loop (zero T-junctions on the slab!).
    let mut ribbon_loop: Vec<usize> = Vec::with_capacity(rows * 2 + cols * 2);
    // Start end cap: left -> right
    for c in 0..cols {
        ribbon_loop.push(c);
    }
    // Right lip: row 1..rows
    for r in 1..rows {
        ribbon_loop.push(r * cols + (cols - 1));
    }
    // End cap: right-1 -> 0
    for c in (0..(cols - 1)).rev() {
        ribbon_loop.push((rows - 1) * cols + c);
    }
    // Left lip: row rows-2 ..= 1
    for r in (1..(rows - 1)).rev() {
        ribbon_loop.push(r * cols);
    }

    // Stitch the outer top-face rectangle `[t0, t1, t2, t3]` (CCW) around the interior groove hole
    // `ribbon_loop` via exact rightmost-vertex hole bridging + 2D ear-clipping triangulation so
    // arbitrary S-curves stay 100% manifold, non-overlapping, and watertight (`IM-09`).
    if ribbon_loop.len() >= 3 {
        let project_uv = |vi: usize| -> Vec2 {
            let rel = vertices[vi] - params.host_center;
            Vec2::new(rel.dot(u_ax), rel.dot(v_ax))
        };

        // Orient `ribbon_loop` clockwise (negative signed area in 2D `(u, v)`) as an interior hole.
        let mut signed_area2 = 0.0_f64;
        for i in 0..ribbon_loop.len() {
            let a = project_uv(ribbon_loop[i]);
            let b = project_uv(ribbon_loop[(i + 1) % ribbon_loop.len()]);
            signed_area2 += (a.x as f64) * (b.y as f64) - (b.x as f64) * (a.y as f64);
        }
        if signed_area2 > 0.0 {
            ribbon_loop.reverse();
        }

        // Rightmost hole vertex `M` (max u, tie-break max v) has open segment `(M, t2)` strictly
        // in the half-plane `u > M.u`, guaranteeing zero intersection with any hole edge.
        let mut right_pos = 0usize;
        let mut best_uv = project_uv(ribbon_loop[0]);
        for (idx, &vi) in ribbon_loop.iter().enumerate().skip(1) {
            let uv = project_uv(vi);
            if uv.x > best_uv.x || ((uv.x - best_uv.x).abs() <= 1e-7 && uv.y > best_uv.y) {
                best_uv = uv;
                right_pos = idx;
            }
        }

        let m = ribbon_loop.len();
        let mut poly: Vec<usize> = Vec::with_capacity(m + 6);
        poly.extend_from_slice(&[t2, t3, t0, t1, t2]);
        for k in 0..=m {
            poly.push(ribbon_loop[(right_pos + k) % m]);
        }

        let uv_of = |vi: usize| -> [f64; 2] {
            let p = project_uv(vi);
            [p.x as f64, p.y as f64]
        };
        let orient2d = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| -> f64 {
            (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
        };
        let point_in_tri = |p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]| -> bool {
            let c1 = orient2d(a, b, p);
            let c2 = orient2d(b, c, p);
            let c3 = orient2d(c, a, p);
            c1 >= -1e-12 && c2 >= -1e-12 && c3 >= -1e-12
        };

        let mut top_tris: Vec<[usize; 3]> = Vec::with_capacity(poly.len());
        let mut push_top_tri_raw = |mut tri: [usize; 3]| {
            if tri[0] == tri[1] || tri[1] == tri[2] || tri[2] == tri[0] {
                return;
            }
            if orient2d(uv_of(tri[0]), uv_of(tri[1]), uv_of(tri[2])) < 0.0 {
                tri.swap(1, 2);
            }
            top_tris.push(tri);
        };

        let mut max_iters = poly.len() * poly.len() + 16;
        while poly.len() > 3 && max_iters > 0 {
            max_iters -= 1;
            let n = poly.len();
            let mut best_ear: Option<(usize, f64)> = None;

            for i in 0..n {
                let prev = poly[(i + n - 1) % n];
                let curr = poly[i];
                let next = poly[(i + 1) % n];
                if prev == curr || curr == next || next == prev {
                    continue;
                }
                let pa = uv_of(prev);
                let pb = uv_of(curr);
                let pc = uv_of(next);
                let area2 = orient2d(pa, pb, pc);
                if area2 <= 1e-14 {
                    continue;
                }
                let mut blocked = false;
                for &cand in &poly {
                    if cand == prev || cand == curr || cand == next {
                        continue;
                    }
                    let pp = uv_of(cand);
                    if (pp[0] - pa[0]).hypot(pp[1] - pa[1]) <= 1e-9
                        || (pp[0] - pb[0]).hypot(pp[1] - pb[1]) <= 1e-9
                        || (pp[0] - pc[0]).hypot(pp[1] - pc[1]) <= 1e-9
                    {
                        continue;
                    }
                    if point_in_tri(pp, pa, pb, pc) {
                        blocked = true;
                        break;
                    }
                }
                if !blocked {
                    // Prefer well-shaped ears (`area2 / perimeter^2`) to avoid thin slivers.
                    let e0 = (pb[0] - pa[0]).hypot(pb[1] - pa[1]);
                    let e1 = (pc[0] - pb[0]).hypot(pc[1] - pb[1]);
                    let e2 = (pa[0] - pc[0]).hypot(pa[1] - pc[1]);
                    let perim = (e0 + e1 + e2).max(1e-9);
                    let score = area2 / (perim * perim);
                    if best_ear.is_none_or(|(_, bs)| score > bs) {
                        best_ear = Some((i, score));
                    }
                }
            }

            if let Some((ear_idx, _)) = best_ear {
                let prev = poly[(ear_idx + n - 1) % n];
                let curr = poly[ear_idx];
                let next = poly[(ear_idx + 1) % n];
                push_top_tri_raw([prev, curr, next]);
                poly.remove(ear_idx);
            } else {
                // Fallback for nearly collinear vertices: clip the smallest non-negative corner.
                let mut fallback_idx: Option<(usize, f64)> = None;
                for i in 0..n {
                    let prev = poly[(i + n - 1) % n];
                    let curr = poly[i];
                    let next = poly[(i + 1) % n];
                    if prev == curr || curr == next || next == prev {
                        continue;
                    }
                    let area2 = orient2d(uv_of(prev), uv_of(curr), uv_of(next));
                    if area2 >= -1e-12 && fallback_idx.is_none_or(|(_, ba)| area2 < ba) {
                        fallback_idx = Some((i, area2));
                    }
                }
                if let Some((fi, _)) = fallback_idx {
                    let prev = poly[(fi + n - 1) % n];
                    let curr = poly[fi];
                    let next = poly[(fi + 1) % n];
                    push_top_tri_raw([prev, curr, next]);
                    poly.remove(fi);
                } else {
                    break;
                }
            }
        }
        if poly.len() == 3 {
            push_top_tri_raw([poly[0], poly[1], poly[2]]);
        }

        // Lawson quality-improving interior-edge flips eliminate skinny slivers along S-curve lips
        // while keeping all outer box & inner ribbon boundary edges strictly unchanged.
        let tri_quality_3d = |tri: [usize; 3]| -> f32 {
            let p0 = vertices[tri[0]];
            let p1 = vertices[tri[1]];
            let p2 = vertices[tri[2]];
            let area2 = (p1 - p0).cross(p2 - p0).length();
            let perim = (p1 - p0).length() + (p2 - p1).length() + (p0 - p2).length();
            if perim > 1e-9 && area2.is_finite() {
                (0.5 * area2) / (perim * perim)
            } else {
                0.0
            }
        };
        let max_flip_passes = top_tris.len().saturating_mul(4).max(8);
        for _ in 0..max_flip_passes {
            let mut flipped = false;
            let mut edge_to_tris: std::collections::BTreeMap<(usize, usize), Vec<usize>> =
                std::collections::BTreeMap::new();
            for (ti, tri) in top_tris.iter().enumerate() {
                for e in 0..3 {
                    let a = tri[e];
                    let b = tri[(e + 1) % 3];
                    let key = if a < b { (a, b) } else { (b, a) };
                    edge_to_tris.entry(key).or_default().push(ti);
                }
            }
            for (&(u, v), owners) in &edge_to_tris {
                if owners.len() != 2 {
                    continue;
                }
                let t1_idx = owners[0];
                let t2_idx = owners[1];
                let t1 = top_tris[t1_idx];
                let t2 = top_tris[t2_idx];
                // Orient shared edge `(a, b)` as it appears in `t1`, with `c` opposite in `t1` and `d` opposite in `t2`.
                let Some(pos1) = (0..3).find(|&e| {
                    let x = t1[e];
                    let y = t1[(e + 1) % 3];
                    (x == u && y == v) || (x == v && y == u)
                }) else {
                    continue;
                };
                let a = t1[pos1];
                let b = t1[(pos1 + 1) % 3];
                let c = t1[(pos1 + 2) % 3];
                let Some(d) = t2.iter().copied().find(|&w| w != a && w != b) else {
                    continue;
                };
                if c == d {
                    continue;
                }
                let diag_key = if c < d { (c, d) } else { (d, c) };
                if edge_to_tris.contains_key(&diag_key) {
                    continue;
                }
                let cand1 = [c, a, d];
                let cand2 = [d, b, c];
                if orient2d(uv_of(cand1[0]), uv_of(cand1[1]), uv_of(cand1[2])) <= 1e-12
                    || orient2d(uv_of(cand2[0]), uv_of(cand2[1]), uv_of(cand2[2])) <= 1e-12
                {
                    continue;
                }
                let old_q = tri_quality_3d(t1).min(tri_quality_3d(t2));
                let new_q = tri_quality_3d(cand1).min(tri_quality_3d(cand2));
                if new_q > old_q + 1e-6 {
                    top_tris[t1_idx] = cand1;
                    top_tris[t2_idx] = cand2;
                    flipped = true;
                    break;
                }
            }
            if !flipped {
                break;
            }
        }

        for mut tri in top_tris {
            let n =
                (vertices[tri[1]] - vertices[tri[0]]).cross(vertices[tri[2]] - vertices[tri[0]]);
            if n.dot(n_ax) < 0.0 {
                tri.swap(1, 2);
            }
            faces.push(Face::new(tri.to_vec(), mat));
        }
    }

    crease_edges.sort_unstable();
    crease_edges.dedup();

    let mut mesh = LowPolyMesh::from_geometry(vertices, faces);
    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = Some(35.0);
    mesh.crease_edges = crease_edges;

    Ok(KnifeCutResult {
        mesh,
        groove_length: total_len,
        effective_half_width: half_w,
        ribbon_segments: rows - 1,
    })
}
