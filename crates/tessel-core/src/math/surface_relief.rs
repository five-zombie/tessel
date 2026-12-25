//! Raised surface relief, branching veins (Murray's Law), surface-crawling roots/vines,
//! weld seams, rivets, slope-filtered moss/bark lumps, and height emboss (`M2` / `§2.1`).

use std::collections::{BTreeMap, BTreeSet};

use glam::{Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{
    check_generated_triangle_limit, resolve_polyguard_hard_limit, Face, MeshBvh, PolyMesh,
};
use crate::palette::PaletteIndex;

use super::nano::{ensure_finite_f32, ensure_finite_vec3, smoothstep, MATH_EPSILON};
use super::procedural::{simplex_noise_3d, SeededRng};
use super::sdf_cutout::{sdf_smooth_union, sdf_spline_swept_variable_radius};
use super::spatial2d::{poisson_disk_2d, Aabb2};
use super::transform::quat_from_direction;

/// Maximum branching recursion depth for Murray's Law veins and creeping roots.
pub const MAX_RELIEF_BRANCH_DEPTH: u32 = 5;

/// Maximum walk steps per branch during surface-crawling root traversal.
pub const MAX_CRAWL_STEPS: usize = 128;

/// Cross-section profile for raised surface veins/ridges (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VeinProfileKind {
    /// Cosine arch: `+H(u) * (1 + cos(π r)) / 2`.
    #[default]
    Cosine,
    /// Semicircular ridge: `+H(u) * sqrt(1 - r²)`.
    Semicircle,
}

/// A surface sample `(position, outward_normal)` with local radius along a crawled branch.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceCrawlPoint {
    pub position: Vec3,
    pub normal: Vec3,
    pub radius: f32,
}

/// A single crawled/branched curve on a surface (`§2.1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SurfaceReliefBranch {
    pub depth: u32,
    pub points: Vec<SurfaceCrawlPoint>,
}

/// Parameters for branching surface-crawling roots, vines, or veins (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CreepingRootParams {
    pub start_point: Vec3,
    pub start_direction: Vec3,
    pub base_radius: f32,
    /// Radius taper exponent `γ` in `r(u) = r0 * (1 - u)^γ`.
    pub taper_exponent: f32,
    pub step_size: f32,
    pub steps: usize,
    pub branch_depth: u32,
    pub branch_angle_deg: f32,
    /// Asymmetric Murray's Law split ratio `α ∈ [0.15, 0.85]` (`0.5` = symmetric split).
    pub branch_ratio: f32,
    /// Fraction of radius embedded into the host surface (`0.25` grips tightly without floating).
    pub embed_fraction: f32,
    /// Number of radial sides around each swept tube (`4..=12`, default `6`).
    pub radial_sides: usize,
    /// Organic tangent curl amplitude in radians per step.
    pub curl_strength: f32,
    pub seed: u64,
    pub material: PaletteIndex,
    pub max_triangles: Option<usize>,
}

impl Default for CreepingRootParams {
    fn default() -> Self {
        Self {
            start_point: Vec3::new(0.0, 0.0, 0.5),
            start_direction: Vec3::Y,
            base_radius: 0.04,
            taper_exponent: 0.65,
            step_size: 0.08,
            steps: 14,
            branch_depth: 2,
            branch_angle_deg: 28.0,
            branch_ratio: 0.5,
            embed_fraction: 0.25,
            radial_sides: 6,
            curl_strength: 0.18,
            seed: 42,
            material: PaletteIndex::DEFAULT_ACTIVE,
            max_triangles: None,
        }
    }
}

/// Parameters for a periodic modulated weld seam sweep tube (`§2.1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeldSeamParams {
    pub points: Vec<Vec3>,
    pub surface_normal: Vec3,
    pub base_radius: f32,
    /// Periodic ripple amplitude `a ∈ [0.0, 0.6]` in `R(u) = R0 * (1 + a * sin(2π f u))`.
    pub ripple_amplitude: f32,
    /// Number of weld bead cycles `f` along the seam.
    pub ripple_frequency: f32,
    pub embed_fraction: f32,
    pub radial_sides: usize,
    pub material: PaletteIndex,
    pub max_triangles: Option<usize>,
}

/// Oriented surface instance placement (rivets, barnacles, bolts, or moss lumps) (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceAttachment {
    pub position: Vec3,
    pub normal: Vec3,
    pub orientation: Quat,
    pub radius: f32,
}

/// Output summary & generated mesh for surface relief features (`§2.1`).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceReliefResult {
    pub mesh: PolyMesh,
    pub branch_count: usize,
    pub point_count: usize,
}

/// Computes child radii `(r_child1, r_child2)` satisfying **Murray's Law**
/// `r_parent³ = r_child1³ + r_child2³` with split ratio `ratio ∈ (0, 1)` (`§2.1`).
#[inline]
pub fn murrays_law_child_radii(parent_radius: f32, ratio: f32) -> (f32, f32) {
    let r = parent_radius.max(0.0);
    let alpha = ratio.clamp(0.05, 0.95);
    let r1 = r * alpha.cbrt();
    let r2 = r * (1.0 - alpha).cbrt();
    (r1, r2)
}

/// Evaluates the raised vein cross-section profile `Δh >= 0` for normalized radial distance `r ∈ [0, 1]`
/// and peak height `height_u` (`§2.1`).
#[inline]
pub fn eval_vein_profile(r: f32, height_u: f32, kind: VeinProfileKind) -> f32 {
    if r >= 1.0 || height_u <= 0.0 {
        return 0.0;
    }
    let rr = r.clamp(0.0, 1.0);
    match kind {
        VeinProfileKind::Cosine => height_u * 0.5 * (1.0 + (std::f32::consts::PI * rr).cos()),
        VeinProfileKind::Semicircle => height_u * (1.0 - rr * rr).max(0.0).sqrt(),
    }
}

/// Procedural ridged noise for wood grain / stone veins: `(1 - |noise(ω p + seed)|)^p` (`p ∈ [4, 12]`, `§2.1`).
#[inline]
pub fn ridged_vein_noise_3d(p: Vec3, frequency: f32, power: f32, seed: u64) -> f32 {
    let n = simplex_noise_3d(p * frequency.max(MATH_EPSILON), seed as u32);
    let ridge = (1.0 - n.abs()).clamp(0.0, 1.0);
    ridge.powf(power.clamp(1.0, 16.0))
}

/// Evaluates whether a surface normal qualifies for slope-filtered moss/bark lumps
/// (`n · Y > cos(max_slope_deg)`, `§2.1`).
#[inline]
pub fn evaluate_slope_lump_mask(normal: Vec3, max_slope_deg: f32) -> bool {
    let n = normal.normalize_or_zero();
    if n.length_squared() <= MATH_EPSILON {
        return false;
    }
    n.y > max_slope_deg.clamp(0.0, 180.0).to_radians().cos()
}

/// Smooth-union (`smin`) SDF helper blending a root/tendril spline into a host object SDF (`§2.1`).
#[inline]
pub fn sdf_root_smooth_union(
    p: Vec3,
    host_sdf: f32,
    root_points: &[Vec3],
    root_radii: &[f32],
    blend_k: f32,
) -> f32 {
    let d_root = sdf_spline_swept_variable_radius(p, root_points, root_radii);
    sdf_smooth_union(d_root, host_sdf, blend_k)
}

/// Closest point on triangle `(a, b, c)` to query point `p` (Ericson, Real-Time Collision Detection).
fn closest_point_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3).max(MATH_EPSILON);
        return a + ab * v;
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6).max(MATH_EPSILON);
        return a + ac * w;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(MATH_EPSILON);
        return b + (c - b) * w;
    }
    let denom = 1.0 / (va + vb + vc).max(MATH_EPSILON);
    let v = vb * denom;
    let w = vc * denom;
    a + ab * v + ac * w
}

/// Projects `query` onto the closest surface point and outward normal on `host` (`PolyMesh`).
/// Uses BVH branch-and-bound pruning for larger meshes (`IM-12`).
pub fn closest_point_on_mesh(host: &PolyMesh, query: Vec3) -> Option<(Vec3, Vec3)> {
    if host.faces.len() > 24 {
        return MeshBvh::from_mesh(host).closest_point(query);
    }
    let mut best_dist_sq = f32::INFINITY;
    let mut best: Option<(Vec3, Vec3)> = None;

    for face in &host.faces {
        if face.vertices.len() < 3 {
            continue;
        }
        let Some(&p0) = host.vertices.get(face.vertices[0]) else {
            continue;
        };
        for fan in 1..(face.vertices.len() - 1) {
            let (Some(&p1), Some(&p2)) = (
                host.vertices.get(face.vertices[fan]),
                host.vertices.get(face.vertices[fan + 1]),
            ) else {
                continue;
            };
            let cross = (p1 - p0).cross(p2 - p0);
            if cross.length_squared() <= 1e-12 {
                continue;
            }
            let cp = closest_point_on_triangle(query, p0, p1, p2);
            let dist_sq = (query - cp).length_squared();
            if dist_sq < best_dist_sq {
                best_dist_sq = dist_sq;
                best = Some((cp, cross.normalize()));
            }
        }
    }
    best
}

/// Crawls branching roots/vines/veins over `host` (or a planar fallback surface when `host` is
/// `None`) using tangent projection + closest-point re-projection + Murray's Law branching (`§2.1`).
pub fn crawl_surface_branches(
    host: Option<&PolyMesh>,
    params: &CreepingRootParams,
) -> Result<Vec<SurfaceReliefBranch>, CoreError> {
    ensure_finite_vec3(params.start_point)?;
    ensure_finite_vec3(params.start_direction)?;
    ensure_finite_f32(params.base_radius)?;
    ensure_finite_f32(params.taper_exponent)?;
    ensure_finite_f32(params.step_size)?;
    ensure_finite_f32(params.branch_angle_deg)?;
    ensure_finite_f32(params.branch_ratio)?;
    ensure_finite_f32(params.embed_fraction)?;
    ensure_finite_f32(params.curl_strength)?;

    if params.base_radius <= MATH_EPSILON
        || params.step_size <= MATH_EPSILON
        || params.steps == 0
        || params.steps > MAX_CRAWL_STEPS
        || params.branch_depth > MAX_RELIEF_BRANCH_DEPTH
        || params.start_direction.length_squared() <= MATH_EPSILON
    {
        return Err(CoreError::OutOfBounds);
    }

    let host_bvh = host.map(MeshBvh::from_mesh);
    let project = |p: Vec3, fallback_n: Vec3| -> (Vec3, Vec3) {
        if let Some(ref bvh) = host_bvh {
            if let Some((cp, cn)) = bvh.closest_point(p) {
                return (cp, cn);
            }
        }
        // Planar fallback on z = start_point.z with normal +Z.
        let n = if fallback_n.length_squared() > MATH_EPSILON {
            fallback_n.normalize()
        } else {
            Vec3::Z
        };
        let d = (p - params.start_point).dot(n);
        (p - n * d, n)
    };

    let (root_pos, root_norm) = project(params.start_point, Vec3::Z);
    let mut rng = SeededRng::new(params.seed);
    let mut branches = Vec::new();
    let mut queue: Vec<(u32, Vec3, Vec3, Vec3, f32, usize)> = vec![(
        0,
        root_pos,
        root_norm,
        params.start_direction.normalize(),
        params.base_radius,
        params.steps,
    )];

    while let Some((depth, start_p, start_n, mut dir, start_r, step_count)) = queue.pop() {
        let mut pts = Vec::with_capacity(step_count + 1);
        let mut cur_p = start_p;
        let mut cur_n = start_n;
        pts.push(SurfaceCrawlPoint {
            position: cur_p,
            normal: cur_n,
            radius: start_r,
        });

        let split_step = (step_count * 2 / 3).max(2);
        let mut did_split = false;

        for step in 1..=step_count {
            let u = step as f32 / step_count as f32;
            // Project growth direction onto local tangent plane: t = normalize(g - (g·n)n).
            let mut tangent = dir - cur_n * dir.dot(cur_n);
            if tangent.length_squared() <= 1e-8 {
                let aux = if cur_n.y.abs() < 0.9 {
                    Vec3::Y
                } else {
                    Vec3::X
                };
                tangent = cur_n.cross(aux);
            }
            tangent = tangent.normalize_or_zero();
            if params.curl_strength.abs() > MATH_EPSILON {
                let jitter = (rng.next_f32() * 2.0 - 1.0) * params.curl_strength;
                tangent = (Quat::from_axis_angle(cur_n, jitter) * tangent).normalize_or_zero();
            }

            let candidate = cur_p + tangent * params.step_size;
            let (next_p, next_n) = project(candidate, cur_n);

            // Preserve surface-following direction across 90° corners.
            let moved = next_p - cur_p;
            if moved.length_squared() > 1e-8 {
                dir = moved.normalize();
            } else {
                dir = tangent;
            }
            cur_p = next_p;
            cur_n = next_n;

            let r_u = (start_r
                * (1.0 - u * 0.88)
                    .max(0.05)
                    .powf(params.taper_exponent.max(0.05)))
            .max(start_r * 0.08);
            pts.push(SurfaceCrawlPoint {
                position: cur_p,
                normal: cur_n,
                radius: r_u,
            });

            if !did_split && depth < params.branch_depth && step == split_step {
                did_split = true;
                let (r1, r2) = murrays_law_child_radii(r_u, params.branch_ratio);
                let ang = params.branch_angle_deg.clamp(5.0, 80.0).to_radians();
                let child_steps = (step_count * 2 / 3).max(3);
                let d1 = (Quat::from_axis_angle(cur_n, ang) * tangent).normalize_or_zero();
                let d2 = (Quat::from_axis_angle(cur_n, -ang) * tangent).normalize_or_zero();
                if d1.length_squared() > MATH_EPSILON {
                    queue.push((depth + 1, cur_p, cur_n, d1, r1, child_steps));
                }
                if d2.length_squared() > MATH_EPSILON {
                    queue.push((depth + 1, cur_p, cur_n, d2, r2, child_steps));
                }
            }
        }

        branches.push(SurfaceReliefBranch { depth, points: pts });
    }

    Ok(branches)
}

/// Sweeps a tapered closed tube mesh along `points` using twist-free parallel-transport framing
/// embedded by `-embed_fraction * R(u) * normal` into the host surface (`§2.1` / `IM-12`).
///
/// When `vein_profile` is `Some(kind)`, the cross-section top arch is shaped with
/// [`eval_vein_profile`] so raised surface veins stay distinct from circular root tubes.
fn append_swept_relief_tube(
    vertices: &mut Vec<Vec3>,
    faces: &mut Vec<Face>,
    points: &[SurfaceCrawlPoint],
    radial_sides: usize,
    embed_fraction: f32,
    vein_profile: Option<VeinProfileKind>,
    material: PaletteIndex,
) {
    if points.len() < 2 || radial_sides < 3 {
        return;
    }
    let sides = radial_sides.clamp(3, 16);
    let base_v = vertices.len();
    let ring_count = points.len();

    let mut prev_t = (points[1].position - points[0].position).normalize_or_zero();
    if prev_t.length_squared() <= MATH_EPSILON {
        prev_t = Vec3::Y;
    }
    let mut frame_n = points[0].normal - prev_t * points[0].normal.dot(prev_t);
    if frame_n.length_squared() <= 1e-8 {
        let aux = if prev_t.y.abs() < 0.9 {
            Vec3::Y
        } else {
            Vec3::X
        };
        frame_n = aux.cross(prev_t);
    }
    frame_n = frame_n.normalize_or_zero();

    for (i, pt) in points.iter().enumerate() {
        let tangent = if i == 0 {
            (points[1].position - pt.position).normalize_or_zero()
        } else if i + 1 == ring_count {
            (pt.position - points[i - 1].position).normalize_or_zero()
        } else {
            (points[i + 1].position - points[i - 1].position).normalize_or_zero()
        };
        let t = if tangent.length_squared() > MATH_EPSILON {
            tangent
        } else {
            prev_t
        };
        if i > 0 {
            let dot_t = prev_t.dot(t).clamp(-1.0, 1.0);
            if dot_t > -0.999 {
                let rot = Quat::from_rotation_arc(prev_t, t);
                if rot.is_finite() {
                    frame_n = rot * frame_n;
                }
            }
            // Re-orthogonalize against `t` while keeping continuous orientation across sharp corners.
            frame_n = (frame_n - t * frame_n.dot(t)).normalize_or_zero();
            if frame_n.length_squared() <= 1e-8 {
                let aux = if t.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
                frame_n = aux.cross(t).normalize();
            }
            // Gently align toward surface normal only when already in the same hemisphere.
            let surf_n = (pt.normal - t * pt.normal.dot(t)).normalize_or_zero();
            if surf_n.length_squared() > 1e-6 && surf_n.dot(frame_n) > 0.2 {
                frame_n = (frame_n * 0.65 + surf_n * 0.35).normalize_or_zero();
                frame_n = (frame_n - t * frame_n.dot(t)).normalize();
            }
        }
        prev_t = t;
        let b = t.cross(frame_n).normalize_or_zero();

        // Embed tube slightly into host surface (`-embed_fraction * R * normal`) so it grips tightly.
        let center = pt.position - pt.normal * (embed_fraction * pt.radius);
        for s in 0..sides {
            let theta = (s as f32 / sides as f32) * std::f32::consts::TAU;
            let cos_th = theta.cos();
            let sin_th = theta.sin();
            let offset = if let Some(kind) = vein_profile {
                let lateral = cos_th * pt.radius;
                let radial_h = if sin_th >= 0.0 {
                    eval_vein_profile(cos_th.abs(), pt.radius * 1.15, kind)
                } else {
                    sin_th * pt.radius * 0.55
                };
                b * lateral + frame_n * radial_h
            } else {
                (b * cos_th + frame_n * sin_th) * pt.radius
            };
            vertices.push(center + offset);
        }
    }

    // Side quads with outward CCW winding.
    for r in 0..(ring_count - 1) {
        let ring_a = base_v + r * sides;
        let ring_b = base_v + (r + 1) * sides;
        let center_mid = (points[r].position + points[r + 1].position) * 0.5;
        for s in 0..sides {
            let s_next = (s + 1) % sides;
            let v0 = ring_a + s;
            let v1 = ring_a + s_next;
            let v2 = ring_b + s_next;
            let v3 = ring_b + s;
            let out_hint =
                ((vertices[v0] + vertices[v1] + vertices[v2] + vertices[v3]) * 0.25) - center_mid;
            let n_quad = (vertices[v1] - vertices[v0]).cross(vertices[v2] - vertices[v0]);
            let quad = if n_quad.dot(out_hint) >= 0.0 {
                vec![v0, v1, v2, v3]
            } else {
                vec![v0, v3, v2, v1]
            };
            faces.push(Face::new(quad, material));
        }
    }

    // Start & end caps to keep each swept tube closed and watertight.
    let start_tip = vertices.len();
    let start_dir = (points[0].position - points[1].position).normalize_or_zero();
    let start_center = points[0].position - points[0].normal * (embed_fraction * points[0].radius);
    vertices.push(start_center + start_dir * (points[0].radius * 0.25));
    for s in 0..sides {
        let s_next = (s + 1) % sides;
        let v0 = start_tip;
        let v1 = base_v + s_next;
        let v2 = base_v + s;
        let n_tri = (vertices[v1] - vertices[v0]).cross(vertices[v2] - vertices[v0]);
        let tri = if n_tri.dot(start_dir) >= 0.0 {
            vec![v0, v1, v2]
        } else {
            vec![v0, v2, v1]
        };
        faces.push(Face::new(tri, material));
    }

    let end_tip = vertices.len();
    let last = ring_count - 1;
    let end_dir = (points[last].position - points[last - 1].position).normalize_or_zero();
    let end_center =
        points[last].position - points[last].normal * (embed_fraction * points[last].radius);
    vertices.push(end_center + end_dir * (points[last].radius * 0.35));
    let last_ring = base_v + last * sides;
    for s in 0..sides {
        let s_next = (s + 1) % sides;
        let v0 = end_tip;
        let v1 = last_ring + s;
        let v2 = last_ring + s_next;
        let n_tri = (vertices[v1] - vertices[v0]).cross(vertices[v2] - vertices[v0]);
        let tri = if n_tri.dot(end_dir) >= 0.0 {
            vec![v0, v1, v2]
        } else {
            vec![v0, v2, v1]
        };
        faces.push(Face::new(tri, material));
    }
}

/// Generates a branching Low/Mid-Poly creeping-roots / veins [`PolyMesh`] crawling over `host`
/// (`§2.1`).
pub fn generate_creeping_roots_mesh(
    host: Option<&PolyMesh>,
    params: &CreepingRootParams,
) -> Result<SurfaceReliefResult, CoreError> {
    let branches = crawl_surface_branches(host, params)?;
    let sides = params.radial_sides.clamp(4, 12);
    let total_pts: usize = branches.iter().map(|b| b.points.len()).sum();
    let est_tris: usize = branches
        .iter()
        .map(|b| b.points.len().saturating_sub(1) * sides * 2 + sides * 2)
        .sum();
    check_generated_triangle_limit("creeping_roots", est_tris, params.max_triangles)?;

    let mut vertices = Vec::with_capacity(total_pts * sides + branches.len() * 2);
    let mut faces = Vec::with_capacity(est_tris);
    for branch in &branches {
        append_swept_relief_tube(
            &mut vertices,
            &mut faces,
            &branch.points,
            sides,
            params.embed_fraction.clamp(0.0, 0.75),
            None,
            params.material,
        );
    }

    let mut mesh = PolyMesh::from_geometry(vertices, faces);
    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = Some(60.0);
    Ok(SurfaceReliefResult {
        mesh,
        branch_count: branches.len(),
        point_count: total_pts,
    })
}

/// Generates branching raised surface veins whose arch cross-section is shaped by
/// [`eval_vein_profile`] (`Cosine` or `Semicircle`) (`§2.1` / `IM-12`).
pub fn generate_surface_veins_mesh(
    host: Option<&PolyMesh>,
    params: &CreepingRootParams,
    profile: VeinProfileKind,
) -> Result<SurfaceReliefResult, CoreError> {
    let branches = crawl_surface_branches(host, params)?;
    let sides = params.radial_sides.clamp(4, 12);
    let total_pts: usize = branches.iter().map(|b| b.points.len()).sum();
    let est_tris: usize = branches
        .iter()
        .map(|b| b.points.len().saturating_sub(1) * sides * 2 + sides * 2)
        .sum();
    check_generated_triangle_limit("surface_veins", est_tris, params.max_triangles)?;

    let mut vertices = Vec::with_capacity(total_pts * sides + branches.len() * 2);
    let mut faces = Vec::with_capacity(est_tris);
    for branch in &branches {
        append_swept_relief_tube(
            &mut vertices,
            &mut faces,
            &branch.points,
            sides,
            params.embed_fraction.clamp(0.0, 0.75),
            Some(profile),
            params.material,
        );
    }

    let mut mesh = PolyMesh::from_geometry(vertices, faces);
    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = Some(60.0);
    Ok(SurfaceReliefResult {
        mesh,
        branch_count: branches.len(),
        point_count: total_pts,
    })
}

/// Generates a periodic modulated weld-seam sweep tube `R(u) = R0 * (1 + a * sin(2π f u))` (`§2.1`).
pub fn generate_weld_seam_mesh(params: &WeldSeamParams) -> Result<SurfaceReliefResult, CoreError> {
    if params.points.len() < 2 {
        return Err(CoreError::OutOfBounds);
    }
    for &p in &params.points {
        ensure_finite_vec3(p)?;
    }
    ensure_finite_vec3(params.surface_normal)?;
    ensure_finite_f32(params.base_radius)?;
    ensure_finite_f32(params.ripple_amplitude)?;
    ensure_finite_f32(params.ripple_frequency)?;
    ensure_finite_f32(params.embed_fraction)?;
    if params.base_radius <= MATH_EPSILON || params.ripple_frequency < 0.0 {
        return Err(CoreError::OutOfBounds);
    }

    let norm = if params.surface_normal.length_squared() > MATH_EPSILON {
        params.surface_normal.normalize()
    } else {
        Vec3::Y
    };
    let amp = params.ripple_amplitude.clamp(0.0, 0.6);
    let sides = params.radial_sides.clamp(4, 12);

    // Subdivide path densely enough to capture weld-bead ripples cleanly.
    let target_samples = ((params.ripple_frequency * 6.0).ceil() as usize)
        .max(params.points.len() * 2)
        .clamp(4, 256);

    let mut cum_len = Vec::with_capacity(params.points.len());
    cum_len.push(0.0f32);
    let mut total_len = 0.0f32;
    for i in 0..(params.points.len() - 1) {
        total_len += params.points[i].distance(params.points[i + 1]);
        cum_len.push(total_len);
    }
    if total_len <= MATH_EPSILON {
        return Err(CoreError::OutOfBounds);
    }

    let mut crawl_pts = Vec::with_capacity(target_samples + 1);
    for s in 0..=target_samples {
        let u = s as f32 / target_samples as f32;
        let target_d = u * total_len;
        let mut seg = 0usize;
        while seg + 1 < cum_len.len() - 1 && cum_len[seg + 1] < target_d {
            seg += 1;
        }
        let seg_len = (cum_len[seg + 1] - cum_len[seg]).max(MATH_EPSILON);
        let local_t = ((target_d - cum_len[seg]) / seg_len).clamp(0.0, 1.0);
        let pos = params.points[seg].lerp(params.points[seg + 1], local_t);
        let radius = params.base_radius
            * (1.0 + amp * (std::f32::consts::TAU * params.ripple_frequency * u).sin());
        crawl_pts.push(SurfaceCrawlPoint {
            position: pos,
            normal: norm,
            radius: radius.max(params.base_radius * 0.2),
        });
    }

    let est_tris = target_samples * sides * 2 + sides * 2;
    check_generated_triangle_limit("weld_seam", est_tris, params.max_triangles)?;

    let mut vertices = Vec::with_capacity((target_samples + 1) * sides + 2);
    let mut faces = Vec::with_capacity(est_tris);
    append_swept_relief_tube(
        &mut vertices,
        &mut faces,
        &crawl_pts,
        sides,
        params.embed_fraction.clamp(0.0, 0.75),
        None,
        params.material,
    );

    let mut mesh = PolyMesh::from_geometry(vertices, faces);
    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = Some(60.0);
    Ok(SurfaceReliefResult {
        mesh,
        branch_count: 1,
        point_count: crawl_pts.len(),
    })
}

/// Scatters surface-oriented rivets/barnacles using 2D Poisson-disk spacing on a plane patch (`§2.1`).
#[allow(clippy::too_many_arguments)]
pub fn scatter_surface_rivets_poisson(
    origin: Vec3,
    u_axis: Vec3,
    v_axis: Vec3,
    width: f32,
    height: f32,
    min_spacing: f32,
    rivet_radius: f32,
    seed: u64,
) -> Result<Vec<SurfaceAttachment>, CoreError> {
    ensure_finite_vec3(origin)?;
    ensure_finite_vec3(u_axis)?;
    ensure_finite_vec3(v_axis)?;
    ensure_finite_f32(width)?;
    ensure_finite_f32(height)?;
    ensure_finite_f32(min_spacing)?;
    ensure_finite_f32(rivet_radius)?;
    if width <= MATH_EPSILON
        || height <= MATH_EPSILON
        || min_spacing <= MATH_EPSILON
        || rivet_radius <= 0.0
    {
        return Err(CoreError::OutOfBounds);
    }
    let u = u_axis.normalize_or_zero();
    let v = v_axis.normalize_or_zero();
    let normal = u.cross(v).normalize_or_zero();
    if normal.length_squared() <= MATH_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    let bounds = Aabb2::new(
        Vec2::new(-width * 0.5, -height * 0.5),
        Vec2::new(width * 0.5, height * 0.5),
    )?;
    let pts = poisson_disk_2d(bounds, min_spacing, 1024, 24, seed)?;
    let orientation = quat_from_direction(normal, Some(Vec3::Y)).unwrap_or(Quat::IDENTITY);
    Ok(pts
        .into_iter()
        .map(|p| SurfaceAttachment {
            position: origin + u * p.x + v * p.y,
            normal,
            orientation,
            radius: rivet_radius,
        })
        .collect())
}

/// Applies raised height emboss `+H * mask(u, v)` along vertex normals of `mesh` (returning a new mesh,
/// `§2.1`).
pub fn apply_height_emboss_to_mesh<F>(
    mesh: &PolyMesh,
    max_height: f32,
    mask_fn: F,
) -> Result<PolyMesh, CoreError>
where
    F: Fn(Vec2) -> f32,
{
    ensure_finite_f32(max_height)?;
    let (bmin, bmax) = mesh.bounds();
    let span = (bmax - bmin).max(Vec3::splat(MATH_EPSILON));

    // Area-weighted smooth vertex normals.
    let mut normals = vec![Vec3::ZERO; mesh.vertices.len()];
    for face in &mesh.faces {
        if face.vertices.len() < 3 {
            continue;
        }
        let Some(&p0) = mesh.vertices.get(face.vertices[0]) else {
            continue;
        };
        for fan in 1..(face.vertices.len() - 1) {
            let (Some(&p1), Some(&p2)) = (
                mesh.vertices.get(face.vertices[fan]),
                mesh.vertices.get(face.vertices[fan + 1]),
            ) else {
                continue;
            };
            let cross = (p1 - p0).cross(p2 - p0);
            if cross.is_finite() && cross.length_squared() > 1e-12 {
                for &vi in &[face.vertices[0], face.vertices[fan], face.vertices[fan + 1]] {
                    if let Some(acc) = normals.get_mut(vi) {
                        *acc += cross;
                    }
                }
            }
        }
    }

    // Collect authored per-vertex UVs if present on mesh faces; otherwise fall back to triplanar
    // dominant-normal projection so ±X/±Y faces do not streak along XY (`IM-12`).
    let mut authored_uvs: Vec<Option<Vec2>> = vec![None; mesh.vertices.len()];
    for face in &mesh.faces {
        if face.uvs.len() == face.vertices.len() {
            for (&vi, &uv) in face.vertices.iter().zip(face.uvs.iter()) {
                if vi < authored_uvs.len()
                    && authored_uvs[vi].is_none()
                    && uv[0].is_finite()
                    && uv[1].is_finite()
                {
                    authored_uvs[vi] = Some(Vec2::new(uv[0], uv[1]));
                }
            }
        }
    }

    let mut out = mesh.clone();
    for (vi, v) in out.vertices.iter_mut().enumerate() {
        let n = normals[vi].normalize_or_zero();
        if n.length_squared() <= MATH_EPSILON {
            continue;
        }
        let uv = if let Some(authored) = authored_uvs[vi] {
            authored
        } else {
            let nx = ((v.x - bmin.x) / span.x).clamp(0.0, 1.0);
            let ny = ((v.y - bmin.y) / span.y).clamp(0.0, 1.0);
            let nz = ((v.z - bmin.z) / span.z).clamp(0.0, 1.0);
            let na = n.abs();
            if na.x >= na.y && na.x >= na.z {
                Vec2::new(nz, ny)
            } else if na.y >= na.z {
                Vec2::new(nx, nz)
            } else {
                Vec2::new(nx, ny)
            }
        };
        let m = mask_fn(uv);
        if m.is_finite() && m.abs() > MATH_EPSILON {
            *v += n * (max_height * m);
        }
    }
    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(out)
}

#[inline]
fn canonical_edge_key(a: usize, b: usize) -> (usize, usize) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

/// Evaluates closest point, interpolated surface normal, and Euclidean distance from `query` to a
/// projected surface curve `samples` (`(position, outward_normal)`).
fn closest_sample_on_projected_curve(query: Vec3, samples: &[(Vec3, Vec3)]) -> (Vec3, Vec3, f32) {
    if samples.len() == 1 {
        let (p, n) = samples[0];
        return (p, n, query.distance(p));
    }
    let mut best_d_sq = f32::INFINITY;
    let mut best_cp = samples[0].0;
    let mut best_n = samples[0].1;
    for seg in samples.windows(2) {
        let (a, na) = seg[0];
        let (b, nb) = seg[1];
        let ab = b - a;
        let len_sq = ab.length_squared();
        let t = if len_sq > 1e-12 {
            ((query - a).dot(ab) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let cp = a + ab * t;
        let d_sq = (query - cp).length_squared();
        if d_sq < best_d_sq {
            best_d_sq = d_sq;
            best_cp = cp;
            let blended = na.lerp(nb, t).normalize_or_zero();
            best_n = if blended.length_squared() > MATH_EPSILON {
                blended
            } else {
                na
            };
        }
    }
    (best_cp, best_n, best_d_sq.sqrt())
}

/// Returns `true` when `face` lies within `influence_radius` of `projected_curve` and faces the
/// same hemisphere as the curve's host surface normal.
fn face_intersects_emboss_curve(
    vertices: &[Vec3],
    face: &Face,
    projected_curve: &[(Vec3, Vec3)],
    influence_radius: f32,
) -> bool {
    let len = face.vertices.len();
    if len < 3 {
        return false;
    }
    let Some(&p0) = vertices.get(face.vertices[0]) else {
        return false;
    };
    let mut f_min = p0;
    let mut f_max = p0;
    for &vi in &face.vertices[1..] {
        if let Some(&p) = vertices.get(vi) {
            f_min = f_min.min(p);
            f_max = f_max.max(p);
        }
    }
    let pad = Vec3::splat(influence_radius);
    let box_min = f_min - pad;
    let box_max = f_max + pad;
    let r_sq = influence_radius * influence_radius;

    for &(cp, cn) in projected_curve {
        if cp.x < box_min.x
            || cp.x > box_max.x
            || cp.y < box_min.y
            || cp.y > box_max.y
            || cp.z < box_min.z
            || cp.z > box_max.z
        {
            continue;
        }
        for fan in 1..(len - 1) {
            let (Some(&p1), Some(&p2)) = (
                vertices.get(face.vertices[fan]),
                vertices.get(face.vertices[fan + 1]),
            ) else {
                continue;
            };
            let cross = (p1 - p0).cross(p2 - p0);
            if cross.length_squared() <= 1e-12 {
                continue;
            }
            if cross.normalize().dot(cn) < 0.2 {
                continue;
            }
            let closest = closest_point_on_triangle(cp, p0, p1, p2);
            if (closest - cp).length_squared() <= r_sq {
                return true;
            }
        }
    }
    false
}

/// Splits `face` conformingly along all edges present in `edge_midpoints`, inserting zero
/// T-junctions while linearly interpolating face-varying UVs and maximizing triangle quality.
fn split_face_conformingly(
    face: &Face,
    edge_midpoints: &BTreeMap<(usize, usize), usize>,
    vertices: &mut Vec<Vec3>,
    out_faces: &mut Vec<Face>,
) {
    let n = face.vertices.len();
    if n < 3 {
        return;
    }
    let mut mids: Vec<Option<usize>> = Vec::with_capacity(n);
    let mut split_count = 0usize;
    for i in 0..n {
        let a = face.vertices[i];
        let b = face.vertices[(i + 1) % n];
        let mid = edge_midpoints.get(&canonical_edge_key(a, b)).copied();
        if mid.is_some() {
            split_count += 1;
        }
        mids.push(mid);
    }
    if split_count == 0 {
        out_faces.push(face.clone());
        return;
    }

    let has_uvs = face.uvs.len() == n;
    let mat = face.material;
    let uv_at = |idx: usize| -> [f32; 2] {
        if has_uvs {
            face.uvs[idx]
        } else {
            [0.0, 0.0]
        }
    };
    let uv_mid = |idx: usize| -> [f32; 2] {
        let ua = uv_at(idx);
        let ub = uv_at((idx + 1) % n);
        [0.5 * (ua[0] + ub[0]), 0.5 * (ua[1] + ub[1])]
    };
    let push_poly = |out: &mut Vec<Face>, vs: Vec<usize>, uvs: Vec<[f32; 2]>| {
        if has_uvs {
            out.push(Face::with_uvs(vs, mat, uvs));
        } else {
            out.push(Face::new(vs, mat));
        }
    };

    if n == 3 {
        let vs = [face.vertices[0], face.vertices[1], face.vertices[2]];
        let us = [uv_at(0), uv_at(1), uv_at(2)];
        match split_count {
            3 => {
                if let (Some(m0), Some(m1), Some(m2)) = (mids[0], mids[1], mids[2]) {
                    let um0 = uv_mid(0);
                    let um1 = uv_mid(1);
                    let um2 = uv_mid(2);
                    push_poly(out_faces, vec![vs[0], m0, m2], vec![us[0], um0, um2]);
                    push_poly(out_faces, vec![m0, vs[1], m1], vec![um0, us[1], um1]);
                    push_poly(out_faces, vec![m2, m1, vs[2]], vec![um2, um1, us[2]]);
                    push_poly(out_faces, vec![m0, m1, m2], vec![um0, um1, um2]);
                    return;
                }
            }
            1 => {
                if let Some(s) = mids.iter().position(Option::is_some) {
                    if let Some(m) = mids[s] {
                        let i0 = s;
                        let i1 = (s + 1) % 3;
                        let i2 = (s + 2) % 3;
                        let um = uv_mid(s);
                        push_poly(out_faces, vec![vs[i0], m, vs[i2]], vec![us[i0], um, us[i2]]);
                        push_poly(out_faces, vec![m, vs[i1], vs[i2]], vec![um, us[i1], us[i2]]);
                        return;
                    }
                }
            }
            2 => {
                if let Some(unsplit) = mids.iter().position(Option::is_none) {
                    // Unsplit edge is (unsplit -> (unsplit+1)%3). Rotate so r0 = (unsplit+1)%3,
                    // r1 = (unsplit+2)%3, r2 = unsplit; split edges are (r0, r1) and (r1, r2).
                    let r0 = (unsplit + 1) % 3;
                    let r1 = (unsplit + 2) % 3;
                    let r2 = unsplit;
                    if let (Some(m0), Some(m1)) = (mids[r0], mids[r1]) {
                        let um0 = uv_mid(r0);
                        let um1 = uv_mid(r1);
                        push_poly(out_faces, vec![m0, vs[r1], m1], vec![um0, us[r1], um1]);
                        let qa = crate::mesh::ops::surface_nets::tri_quality(
                            vertices[vs[r0]],
                            vertices[m0],
                            vertices[m1],
                        )
                        .min(crate::mesh::ops::surface_nets::tri_quality(
                            vertices[vs[r0]],
                            vertices[m1],
                            vertices[vs[r2]],
                        ));
                        let qb = crate::mesh::ops::surface_nets::tri_quality(
                            vertices[vs[r0]],
                            vertices[m0],
                            vertices[vs[r2]],
                        )
                        .min(crate::mesh::ops::surface_nets::tri_quality(
                            vertices[m0],
                            vertices[m1],
                            vertices[vs[r2]],
                        ));
                        if qa >= qb {
                            push_poly(out_faces, vec![vs[r0], m0, m1], vec![us[r0], um0, um1]);
                            push_poly(
                                out_faces,
                                vec![vs[r0], m1, vs[r2]],
                                vec![us[r0], um1, us[r2]],
                            );
                        } else {
                            push_poly(
                                out_faces,
                                vec![vs[r0], m0, vs[r2]],
                                vec![us[r0], um0, us[r2]],
                            );
                            push_poly(out_faces, vec![m0, m1, vs[r2]], vec![um0, um1, us[r2]]);
                        }
                        return;
                    }
                }
            }
            _ => {}
        }
    }

    if n == 4 {
        let vs = [
            face.vertices[0],
            face.vertices[1],
            face.vertices[2],
            face.vertices[3],
        ];
        let us = [uv_at(0), uv_at(1), uv_at(2), uv_at(3)];
        if let (Some(m0), Some(m1), Some(m2), Some(m3)) = (mids[0], mids[1], mids[2], mids[3]) {
            let center_p =
                (vertices[vs[0]] + vertices[vs[1]] + vertices[vs[2]] + vertices[vs[3]]) * 0.25;
            let center_id = vertices.len();
            vertices.push(center_p);
            let center_uv = [
                0.25 * (us[0][0] + us[1][0] + us[2][0] + us[3][0]),
                0.25 * (us[0][1] + us[1][1] + us[2][1] + us[3][1]),
            ];
            let (um0, um1, um2, um3) = (uv_mid(0), uv_mid(1), uv_mid(2), uv_mid(3));
            push_poly(
                out_faces,
                vec![vs[0], m0, center_id, m3],
                vec![us[0], um0, center_uv, um3],
            );
            push_poly(
                out_faces,
                vec![m0, vs[1], m1, center_id],
                vec![um0, us[1], um1, center_uv],
            );
            push_poly(
                out_faces,
                vec![center_id, m1, vs[2], m2],
                vec![center_uv, um1, us[2], um2],
            );
            push_poly(
                out_faces,
                vec![m3, center_id, m2, vs[3]],
                vec![um3, center_uv, um2, us[3]],
            );
            return;
        }
        if let (Some(m0), None, Some(m2), None) = (mids[0], mids[1], mids[2], mids[3]) {
            let (um0, um2) = (uv_mid(0), uv_mid(2));
            push_poly(
                out_faces,
                vec![vs[0], m0, m2, vs[3]],
                vec![us[0], um0, um2, us[3]],
            );
            push_poly(
                out_faces,
                vec![m0, vs[1], vs[2], m2],
                vec![um0, us[1], us[2], um2],
            );
            return;
        }
        if let (None, Some(m1), None, Some(m3)) = (mids[0], mids[1], mids[2], mids[3]) {
            let (um1, um3) = (uv_mid(1), uv_mid(3));
            push_poly(
                out_faces,
                vec![vs[0], vs[1], m1, m3],
                vec![us[0], us[1], um1, um3],
            );
            push_poly(
                out_faces,
                vec![m3, m1, vs[2], vs[3]],
                vec![um3, um1, us[2], us[3]],
            );
            return;
        }
    }

    // General conforming fan for partially split quads or n-gons.
    let mut loop_v: Vec<usize> = Vec::with_capacity(n + split_count);
    let mut loop_uv: Vec<[f32; 2]> = Vec::with_capacity(n + split_count);
    for i in 0..n {
        loop_v.push(face.vertices[i]);
        loop_uv.push(uv_at(i));
        if let Some(m) = mids[i] {
            loop_v.push(m);
            loop_uv.push(uv_mid(i));
        }
    }

    let mut orig_n = Vec3::ZERO;
    let p0 = vertices[face.vertices[0]];
    for fan in 1..(n - 1) {
        let p1 = vertices[face.vertices[fan]];
        let p2 = vertices[face.vertices[fan + 1]];
        orig_n += (p1 - p0).cross(p2 - p0);
    }
    let orig_n = orig_n.normalize_or_zero();

    let mlen = loop_v.len();
    let mut best_hub: Option<usize> = None;
    let mut best_min_q = 0.0f32;
    if orig_n.length_squared() > 0.25 {
        for hub in 0..mlen {
            let ph = vertices[loop_v[hub]];
            let mut min_q = f32::INFINITY;
            let mut valid = true;
            for step in 1..(mlen - 1) {
                let ia = loop_v[(hub + step) % mlen];
                let ib = loop_v[(hub + step + 1) % mlen];
                let pa = vertices[ia];
                let pb = vertices[ib];
                let cross = (pa - ph).cross(pb - ph);
                if cross.length_squared() <= 1e-12 || cross.dot(orig_n) <= 0.0 {
                    valid = false;
                    break;
                }
                min_q = min_q.min(crate::mesh::ops::surface_nets::tri_quality(ph, pa, pb));
            }
            if valid && min_q > best_min_q {
                best_min_q = min_q;
                best_hub = Some(hub);
            }
        }
    }

    if let Some(hub) = best_hub.filter(|_| best_min_q >= 1.5e-3) {
        for step in 1..(mlen - 1) {
            let ia = (hub + step) % mlen;
            let ib = (hub + step + 1) % mlen;
            push_poly(
                out_faces,
                vec![loop_v[hub], loop_v[ia], loop_v[ib]],
                vec![loop_uv[hub], loop_uv[ia], loop_uv[ib]],
            );
        }
        return;
    }

    let mut center_p = Vec3::ZERO;
    let mut center_uv = [0.0f32; 2];
    for i in 0..n {
        center_p += vertices[face.vertices[i]];
        let u = uv_at(i);
        center_uv[0] += u[0];
        center_uv[1] += u[1];
    }
    let inv_n = 1.0 / (n as f32);
    center_p *= inv_n;
    center_uv[0] *= inv_n;
    center_uv[1] *= inv_n;
    let center_id = vertices.len();
    vertices.push(center_p);
    for i in 0..mlen {
        let j = (i + 1) % mlen;
        push_poly(
            out_faces,
            vec![loop_v[i], loop_v[j], center_id],
            vec![loop_uv[i], loop_uv[j], center_uv],
        );
    }
}

/// Applies localized raised/recessed height emboss along a 3D curve `curve_points` (in mesh-local
/// space) projected onto `mesh`, displacing vertices within `radius` using a smooth cosine ridge
/// profile while leaving untouched regions and opposite faces completely unaltered (`#24`).
///
/// When coarse faces intersecting the curve cannot resolve `radius` (e.g. a single large flat quad
/// on a beveled cube), performs bounded watertight conforming edge-midpoint subdivision locally
/// around the curve before applying displacement.
pub fn apply_curve_emboss_to_mesh(
    mesh: &PolyMesh,
    curve_points: &[Vec3],
    max_height: f32,
    radius: f32,
    max_triangles: Option<usize>,
) -> Result<PolyMesh, CoreError> {
    ensure_finite_f32(max_height)?;
    ensure_finite_f32(radius)?;
    if curve_points.is_empty() || radius <= MATH_EPSILON {
        return Err(CoreError::OutOfBounds);
    }
    for &p in curve_points {
        ensure_finite_vec3(p)?;
    }
    if mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return Ok(mesh.clone());
    }

    let (bmin, bmax) = mesh.bounds();
    let max_span = (bmax - bmin).max_element().max(MATH_EPSILON);
    let bvh = MeshBvh::from_mesh(mesh);

    // Densely sample and project the curve onto the host surface to track both position and normal.
    let sample_step = (radius * 0.35).max(max_span * 0.005).max(1e-3);
    let mut projected: Vec<(Vec3, Vec3)> = Vec::new();
    if curve_points.len() == 1 {
        let hit = bvh
            .closest_point(curve_points[0])
            .unwrap_or((curve_points[0], Vec3::Z));
        projected.push(hit);
    } else {
        for (seg_idx, seg) in curve_points.windows(2).enumerate() {
            let a = seg[0];
            let b = seg[1];
            let seg_len = a.distance(b);
            let steps = ((seg_len / sample_step).ceil() as usize).clamp(1, 64);
            let start_k = if seg_idx == 0 { 0 } else { 1 };
            for k in start_k..=steps {
                let t = k as f32 / steps as f32;
                let p = a.lerp(b, t);
                let hit = bvh.closest_point(p).unwrap_or((p, Vec3::Z));
                projected.push(hit);
            }
        }
    }
    if projected.is_empty() {
        return Ok(mesh.clone());
    }

    let mut out = mesh.clone();
    let hard_limit = resolve_polyguard_hard_limit(max_triangles);
    let target_edge_len = (radius * 0.72).max(max_span * 0.015);
    let influence_pad = (radius * 1.35).max(target_edge_len);

    // Conforming local subdivision passes when coarse faces under the curve cannot resolve `radius`.
    for _ in 0..4 {
        let mut marked_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        let mut flagged_faces = 0usize;
        for face in &out.faces {
            let flen = face.vertices.len();
            if flen < 3 {
                continue;
            }
            if !face_intersects_emboss_curve(&out.vertices, face, &projected, influence_pad) {
                continue;
            }
            let mut max_edge = 0.0f32;
            for i in 0..flen {
                let a = face.vertices[i];
                let b = face.vertices[(i + 1) % flen];
                if let (Some(&pa), Some(&pb)) = (out.vertices.get(a), out.vertices.get(b)) {
                    max_edge = max_edge.max(pa.distance(pb));
                }
            }
            if max_edge <= target_edge_len {
                continue;
            }
            flagged_faces += 1;
            let min_split = (target_edge_len * 0.8).min(max_edge * 0.55);
            for i in 0..flen {
                let a = face.vertices[i];
                let b = face.vertices[(i + 1) % flen];
                if let (Some(&pa), Some(&pb)) = (out.vertices.get(a), out.vertices.get(b)) {
                    if pa.distance(pb) >= min_split {
                        marked_edges.insert(canonical_edge_key(a, b));
                    }
                }
            }
        }
        if marked_edges.is_empty() {
            break;
        }
        let est_next_tris = out.triangle_count() + flagged_faces * 8 + marked_edges.len() * 4;
        if est_next_tris > hard_limit {
            break;
        }

        let mut edge_midpoints: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        for &(a, b) in &marked_edges {
            if let (Some(&pa), Some(&pb)) = (out.vertices.get(a), out.vertices.get(b)) {
                let mid_id = out.vertices.len();
                out.vertices.push((pa + pb) * 0.5);
                edge_midpoints.insert((a, b), mid_id);
            }
        }
        let old_faces = std::mem::take(&mut out.faces);
        let mut new_faces = Vec::with_capacity(old_faces.len() + flagged_faces * 4);
        for face in &old_faces {
            split_face_conformingly(face, &edge_midpoints, &mut out.vertices, &mut new_faces);
        }
        out.faces = new_faces;
    }

    check_generated_triangle_limit("surface_relief_emboss", out.triangle_count(), max_triangles)?;

    // Compute smooth area-weighted vertex normals before displacement.
    let normals = crate::mesh::ops::compute_smooth_vertex_normals(&out);
    let sign = if max_height < 0.0 { -1.0 } else { 1.0 };
    let mag = max_height.abs();

    for (vi, v) in out.vertices.iter_mut().enumerate() {
        let n = normals[vi];
        if n.length_squared() <= MATH_EPSILON {
            continue;
        }
        let (_, cn, dist) = closest_sample_on_projected_curve(*v, &projected);
        if dist >= radius {
            continue;
        }
        let facing = smoothstep(0.05, 0.35, n.dot(cn));
        if facing <= MATH_EPSILON {
            continue;
        }
        let r_norm = (dist / radius).clamp(0.0, 1.0);
        let delta_h = eval_vein_profile(r_norm, mag, VeinProfileKind::Cosine) * facing;
        if delta_h > MATH_EPSILON {
            *v += n * (sign * delta_h);
        }
    }

    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(out)
}
