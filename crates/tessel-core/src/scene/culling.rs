//! Unified composable culling pipeline and Near+Mid shadow frustum math (`MF4c`, `O6`).
//!
//! Pure, headless evaluation of the `.tesselstudio` per-frame culling stages (§5.2 B):
//! 1. **Zone & Portal Culling** (`zone_id` + `connected_zones`)
//! 2. **Frustum & 3-Ring View-Range Culling** (`Near` / `Mid` / `Far` / `Culled`, `view_range_override`, `macro_landmark`)
//! 3. **Wall Occlusion vs Transparent Divider** (exact 3D convex silhouette cone test; `Occluder` culls `Occludee`, `TransparentDivider` never blocks)
//! 4. **Shadow Culling Policy & Near+Mid Shadow Frustum** (`0–45 m`, `shadow_cull_distance_m`)

use std::collections::{BTreeMap, BTreeSet};

use glam::{Mat4, Vec3, Vec4};

use crate::scene::{GroupLoadState, GroupPath, OccluderRole, RenderRefEntry, StudioRenderConfig};

/// Maximum number of nearest/largest visible `Occluder` volumes evaluated per frame to guarantee
/// bounded CPU cost on very dense architectural scenes.
const MAX_ACTIVE_OCCLUDERS: usize = 64;

/// Software Hi-Z occlusion pyramid base resolution (`64 × 32`, `AR3.1`).
/// Small enough to rasterize up to 64 wall occluders in < 0.1 ms on CPU while resolving L-shaped
/// corners and multi-slab combined occluders conservatively.
const HIZ_WIDTH: usize = 64;
const HIZ_HEIGHT: usize = 32;

/// Hierarchical conservative software depth pyramid (`AR3.1`) for multi-wall combined occluders
/// (L-shaped corners, adjacent slabs, room enclosures) where no single box alone hides all 8 corners
/// of an `Occludee`, yet their union blocks it completely.
#[derive(Debug, Clone)]
pub struct SoftwareHiZBuffer {
    /// Mip levels from `64×32` (level 0) down to `1×1`, storing conservative farthest depth (`z in [0, 1]`).
    levels: Vec<(usize, usize, Vec<f32>)>,
}

impl Default for SoftwareHiZBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl SoftwareHiZBuffer {
    /// Allocates an empty Hi-Z pyramid initialized to far depth `1.0`.
    pub fn new() -> Self {
        let mut levels = Vec::new();
        let mut w = HIZ_WIDTH;
        let mut h = HIZ_HEIGHT;
        loop {
            levels.push((w, h, vec![1.0f32; w * h]));
            if w == 1 && h == 1 {
                break;
            }
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }
        Self { levels }
    }

    /// Conservatively rasterizes a solid world-space occluder AABB `[bmin, bmax]` into mip 0.
    ///
    /// Every cell written is strictly **inside** the projected triangle footprint (inner
    /// conservative rasterization) and records the **maximum (farthest)** depth across the cell
    /// plus safety margin, guaranteeing zero false occlusion on peeking edges.
    pub fn rasterize_occluder_aabb(&mut self, bmin: Vec3, bmax: Vec3, view_proj: Mat4, eye: Vec3) {
        if !is_non_degenerate_aabb(bmin, bmax) || aabb_contains_point(bmin, bmax, eye, 1e-2) {
            return;
        }
        let corners = [
            Vec3::new(bmin.x, bmin.y, bmin.z),
            Vec3::new(bmax.x, bmin.y, bmin.z),
            Vec3::new(bmax.x, bmax.y, bmin.z),
            Vec3::new(bmin.x, bmax.y, bmin.z),
            Vec3::new(bmin.x, bmin.y, bmax.z),
            Vec3::new(bmax.x, bmin.y, bmax.z),
            Vec3::new(bmax.x, bmax.y, bmax.z),
            Vec3::new(bmin.x, bmax.y, bmax.z),
        ];
        // Six outward-facing planar box faces as convex quads (rasterized as whole quads to avoid
        // inner-conservative diagonal cracks across split triangles).
        const BOX_QUADS: [[usize; 4]; 6] = [
            [0, 3, 2, 1], // -Z
            [4, 5, 6, 7], // +Z
            [0, 4, 7, 3], // -X
            [1, 2, 6, 5], // +X
            [0, 1, 5, 4], // -Y
            [3, 7, 6, 2], // +Y
        ];
        let mut clip_verts = [Vec4::ZERO; 8];
        for (i, &c) in corners.iter().enumerate() {
            clip_verts[i] = view_proj * c.extend(1.0);
        }

        let (w, h, ref mut depth_buf) = self.levels[0];
        let wf = w as f32;
        let hf = h as f32;

        for quad in BOX_QUADS {
            let poly = clip_polygon_near_plane(&[
                clip_verts[quad[0]],
                clip_verts[quad[1]],
                clip_verts[quad[2]],
                clip_verts[quad[3]],
            ]);
            if poly.len() < 3 {
                continue;
            }
            let screen_poly: Vec<Vec3> = poly.iter().map(|&v| clip_to_screen(v, wf, hf)).collect();
            rasterize_convex_poly_inner_conservative(depth_buf, w, h, &screen_poly);
        }
    }

    /// Rebuilds the hierarchical max-depth mip pyramid (`levels[1..]`) from mip 0.
    pub fn build_pyramid(&mut self) {
        for lvl in 1..self.levels.len() {
            let (pw, ph, prev) = {
                let (w0, h0, ref data) = self.levels[lvl - 1];
                (w0, h0, data.clone())
            };
            let (cw, ch, ref mut curr) = self.levels[lvl];
            for y in 0..ch {
                let y0 = (y * 2).min(ph - 1);
                let y1 = (y * 2 + 1).min(ph - 1);
                for x in 0..cw {
                    let x0 = (x * 2).min(pw - 1);
                    let x1 = (x * 2 + 1).min(pw - 1);
                    let d00 = prev[y0 * pw + x0];
                    let d10 = prev[y0 * pw + x1];
                    let d01 = prev[y1 * pw + x0];
                    let d11 = prev[y1 * pw + x1];
                    curr[y * cw + x] = d00.max(d10).max(d01).max(d11);
                }
            }
        }
    }

    /// Queries the Hi-Z pyramid for world-space `occludee` AABB `[bmin, bmax]`.
    /// Returns `true` only when every covered pyramid cell is strictly closer than the occludee's
    /// nearest projected corner (`fail-open` whenever any corner crosses near plane or screen edge).
    pub fn is_aabb_occluded(&self, bmin: Vec3, bmax: Vec3, view_proj: Mat4, eye: Vec3) -> bool {
        if !is_non_degenerate_aabb(bmin, bmax) || aabb_contains_point(bmin, bmax, eye, 1e-2) {
            return false;
        }
        let wf = HIZ_WIDTH as f32;
        let hf = HIZ_HEIGHT as f32;
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;

        for ix in 0..2 {
            let x = if ix == 0 { bmin.x } else { bmax.x };
            for iy in 0..2 {
                let y = if iy == 0 { bmin.y } else { bmax.y };
                for iz in 0..2 {
                    let z = if iz == 0 { bmin.z } else { bmax.z };
                    let clip = view_proj * Vec4::new(x, y, z, 1.0);
                    if !clip.is_finite() || clip.w <= 1e-4 {
                        return false;
                    }
                    let inv_w = 1.0 / clip.w;
                    let ndc_x = clip.x * inv_w;
                    let ndc_y = clip.y * inv_w;
                    let ndc_z = clip.z * inv_w;
                    if ndc_z <= 0.0 || ndc_z > 1.0 {
                        return false;
                    }
                    let sx = (ndc_x * 0.5 + 0.5) * wf;
                    let sy = (0.5 - ndc_y * 0.5) * hf;
                    min_x = min_x.min(sx);
                    max_x = max_x.max(sx);
                    min_y = min_y.min(sy);
                    max_y = max_y.max(sy);
                    min_z = min_z.min(ndc_z);
                }
            }
        }
        if !min_x.is_finite() || !min_z.is_finite() {
            return false;
        }
        // Fail open if occludee extends outside the Hi-Z viewport boundary.
        if min_x < 0.0 || min_y < 0.0 || max_x > wf || max_y > hf {
            return false;
        }

        let ix0 = (min_x.floor() as isize).clamp(0, (HIZ_WIDTH - 1) as isize) as usize;
        let ix1 = (max_x.floor() as isize).clamp(0, (HIZ_WIDTH - 1) as isize) as usize;
        let iy0 = (min_y.floor() as isize).clamp(0, (HIZ_HEIGHT - 1) as isize) as usize;
        let iy1 = (max_y.floor() as isize).clamp(0, (HIZ_HEIGHT - 1) as isize) as usize;

        // Pick coarsest mip where the projected footprint spans at most 2×2 cells (O(1) Hi-Z lookup).
        let span = (ix1 - ix0 + 1).max(iy1 - iy0 + 1);
        let mut mip = 0usize;
        while mip + 1 < self.levels.len() && (span >> mip) > 2 {
            mip += 1;
        }
        let (mw, mh, ref data) = self.levels[mip];
        let mx0 = (ix0 >> mip).min(mw - 1);
        let mx1 = (ix1 >> mip).min(mw - 1);
        let my0 = (iy0 >> mip).min(mh - 1);
        let my1 = (iy1 >> mip).min(mh - 1);

        let depth_eps = 1e-4;
        for y in my0..=my1 {
            for x in mx0..=mx1 {
                if data[y * mw + x] + depth_eps >= min_z {
                    return false;
                }
            }
        }
        true
    }
}

/// Clips a convex clip-space polygon against one linear half-space `signed_dist(v) >= 0`.
fn clip_polygon_halfspace(input: &[Vec4], signed_dist: impl Fn(Vec4) -> f32) -> Vec<Vec4> {
    if input.len() < 3 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(input.len() + 1);
    for i in 0..input.len() {
        let a = input[i];
        let b = input[(i + 1) % input.len()];
        let da = signed_dist(a);
        let db = signed_dist(b);
        let a_in = da >= 0.0;
        let b_in = db >= 0.0;
        if a_in {
            out.push(a);
        }
        if a_in != b_in {
            let denom = da - db;
            if denom.abs() > 1e-8 {
                let t = (da / denom).clamp(0.0, 1.0);
                out.push(a.lerp(b, t));
            }
        }
    }
    out
}

/// Clips a convex clip-space polygon against the wgpu near plane (`w >= 1e-4` and `z >= 0`).
fn clip_polygon_near_plane(input: &[Vec4]) -> Vec<Vec4> {
    let w_clipped = clip_polygon_halfspace(input, |v| v.w - 1e-4);
    clip_polygon_halfspace(&w_clipped, |v| v.z)
}

#[inline]
fn clip_to_screen(clip: Vec4, wf: f32, hf: f32) -> Vec3 {
    let inv_w = 1.0 / clip.w.max(1e-4);
    let ndc_x = clip.x * inv_w;
    let ndc_y = clip.y * inv_w;
    let ndc_z = (clip.z * inv_w).clamp(0.0, 1.0);
    Vec3::new((ndc_x * 0.5 + 0.5) * wf, (0.5 - ndc_y * 0.5) * hf, ndc_z)
}

/// Inner-conservative convex polygon depth rasterizer: writes a cell `(x, y)` ONLY when all 4
/// corners of `[x, x+1] × [y, y+1]` lie inside the projected polygon, storing the maximum
/// (farthest) corner depth so the Hi-Z buffer never overestimates occluder coverage and never
/// leaves internal quad-diagonal cracks.
fn rasterize_convex_poly_inner_conservative(buf: &mut [f32], w: usize, h: usize, poly_in: &[Vec3]) {
    let n = poly_in.len();
    if n < 3 {
        return;
    }
    let mut poly = poly_in.to_vec();
    let mut signed_area2 = 0.0f32;
    for i in 0..n {
        let p = poly[i];
        let q = poly[(i + 1) % n];
        signed_area2 += p.x * q.y - q.x * p.y;
    }
    if signed_area2.abs() < 1e-4 {
        return;
    }
    if signed_area2 < 0.0 {
        poly.reverse();
    }

    // For a CCW polygon in screen space, directed edge `p -> q` satisfies
    // `(p.y - q.y) * x + (q.x - p.x) * y + (p.x * q.y - q.x * p.y) >= 0` for all interior points.
    let mut edges: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(n);
    let mut min_xf = f32::INFINITY;
    let mut max_xf = f32::NEG_INFINITY;
    let mut min_yf = f32::INFINITY;
    let mut max_yf = f32::NEG_INFINITY;
    let mut z_min_poly = f32::INFINITY;
    let mut z_max_poly = f32::NEG_INFINITY;
    for i in 0..n {
        let p = poly[i];
        let q = poly[(i + 1) % n];
        min_xf = min_xf.min(p.x);
        max_xf = max_xf.max(p.x);
        min_yf = min_yf.min(p.y);
        max_yf = max_yf.max(p.y);
        z_min_poly = z_min_poly.min(p.z);
        z_max_poly = z_max_poly.max(p.z);
        let ea = p.y - q.y;
        let eb = q.x - p.x;
        let ec = p.x * q.y - q.x * p.y;
        let len_l1 = ea.abs() + eb.abs();
        if len_l1 > 1e-6 {
            edges.push((ea, eb, ec, -1e-5 * len_l1));
        }
    }
    if edges.len() < 3 {
        return;
    }

    // Pick the largest-area CCW triangle from the planar polygon to compute the exact perspective
    // screen-space depth plane `z(x, y) = dz_dx * x + dz_dy * y + z_const`.
    let mut best_area = 0.0f32;
    let mut best_tri = (poly[0], poly[1], poly[2]);
    let a = poly[0];
    for i in 1..(n - 1) {
        let b = poly[i];
        let c = poly[i + 1];
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area > best_area {
            best_area = area;
            best_tri = (a, b, c);
        }
    }
    if best_area < 1e-4 {
        return;
    }
    let (ta, tb, tc) = best_tri;
    let inv_area = 1.0 / best_area;
    let e_bc = (tb.y - tc.y, tc.x - tb.x, tb.x * tc.y - tc.x * tb.y);
    let e_ca = (tc.y - ta.y, ta.x - tc.x, tc.x * ta.y - ta.x * tc.y);
    let e_ab = (ta.y - tb.y, tb.x - ta.x, ta.x * tb.y - tb.x * ta.y);
    let dz_dx = ((ta.z * e_bc.0) + (tb.z * e_ca.0) + (tc.z * e_ab.0)) * inv_area;
    let dz_dy = ((ta.z * e_bc.1) + (tb.z * e_ca.1) + (tc.z * e_ab.1)) * inv_area;
    let z_const = ((ta.z * e_bc.2) + (tb.z * e_ca.2) + (tc.z * e_ab.2)) * inv_area;

    let min_x = (min_xf.floor() as isize).clamp(0, w as isize) as usize;
    let max_x = (max_xf.ceil() as isize).clamp(0, w as isize) as usize;
    let min_y = (min_yf.floor() as isize).clamp(0, h as isize) as usize;
    let max_y = (max_yf.ceil() as isize).clamp(0, h as isize) as usize;

    for y in min_y..max_y {
        let yf = y as f32;
        for x in min_x..max_x {
            let xf = x as f32;
            // Require all 4 corners of `[xf, xf+1] × [yf, yf+1]` to satisfy every polygon edge
            // (equivalent to testing each edge's minimum corner on the unit square).
            let mut fully_inside = true;
            for &(ea, eb, ec, tol) in &edges {
                let worst_x = if ea < 0.0 { xf + 1.0 } else { xf };
                let worst_y = if eb < 0.0 { yf + 1.0 } else { yf };
                if ea * worst_x + eb * worst_y + ec < tol {
                    fully_inside = false;
                    break;
                }
            }
            if !fully_inside {
                continue;
            }
            let far_x = if dz_dx >= 0.0 { xf + 1.0 } else { xf };
            let far_y = if dz_dy >= 0.0 { yf + 1.0 } else { yf };
            let cell_far_z = (dz_dx * far_x + dz_dy * far_y + z_const)
                .clamp(z_min_poly, z_max_poly)
                .min(1.0);
            let slot = &mut buf[y * w + x];
            if cell_far_z < *slot {
                *slot = cell_far_z;
            }
        }
    }
}

/// AABB diagonal threshold (meters) below which `Occludee` non-landmark groups are treated as small
/// props and culled in the `Far` ring (`mid_max_m < d <= far_max_m`).
const SMALL_PROP_MAX_DIAGONAL_M: f32 = 2.0;

/// Distance ring classification produced by the 3-ring view-range evaluator (§5.2 A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewRangeRing {
    /// `0 ..= near_max_m` (default `0–15 m`): full detail according to `type_file`.
    Near,
    /// `near_max_m ..= mid_max_m` (default `15–45 m`): main geometry, shadow frustum boundary.
    Mid,
    /// `mid_max_m ..= far_max_m` (default `45–100 m`, or `macro_landmark` beyond): macro structures only.
    Far,
    /// Beyond effective cull distance (or small prop in `Far` ring).
    Culled,
}

/// Primary reason a [`RenderRefEntry`] passed or was culled during unified culling evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CullReason {
    Visible,
    ProxyBbox,
    Unloaded,
    ZonePortalIsolated,
    FrustumOutside,
    ViewRangeCulled,
    WallOccluded,
}

/// Camera parameters consumed by [`evaluate_unified_culling`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CullingCameraInput {
    pub position: Vec3,
    pub forward: Vec3,
    pub view_proj: Mat4,
    pub orthographic: bool,
}

/// Six clip-space frustum planes extracted from a Right-Handed `wgpu` (`z in [0, 1]`) `view_proj`.
/// A point `P` is inside when `plane.dot(P.extend(1.0)) >= 0.0` for all six planes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrustumPlanes {
    pub planes: [Vec4; 6],
}

impl FrustumPlanes {
    /// Extracts `[left, right, bottom, top, near, far]` planes from `view_proj`.
    pub fn from_view_proj(view_proj: Mat4) -> Self {
        let r0 = view_proj.row(0);
        let r1 = view_proj.row(1);
        let r2 = view_proj.row(2);
        let r3 = view_proj.row(3);
        Self {
            planes: [
                r3 + r0, // left
                r3 - r0, // right
                r3 + r1, // bottom
                r3 - r1, // top
                r2,      // near (z >= 0)
                r3 - r2, // far  (z <= w)
            ],
        }
    }

    /// Returns `true` when world-space AABB `[bmin, bmax]` intersects or lies inside the frustum.
    /// Non-finite or inverted bounds fail open (`true`) to prevent accidental invisibility.
    pub fn intersects_aabb(&self, bmin: Vec3, bmax: Vec3) -> bool {
        if !is_valid_aabb(bmin, bmax) {
            return true;
        }
        for p in self.planes {
            if !p.is_finite() {
                continue;
            }
            let p_vert = Vec4::new(
                if p.x >= 0.0 { bmax.x } else { bmin.x },
                if p.y >= 0.0 { bmax.y } else { bmin.y },
                if p.z >= 0.0 { bmax.z } else { bmin.z },
                1.0,
            );
            if p.dot(p_vert) < 0.0 {
                return false;
            }
        }
        true
    }
}

/// Per-group visibility and shadow decision produced for a single frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupCullDecision {
    pub visible: bool,
    pub cast_shadow: bool,
    pub ring: ViewRangeRing,
    pub reason: CullReason,
    pub distance_m: f32,
}

/// Aggregated per-frame telemetry counters from [`evaluate_unified_culling`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CullingStats {
    pub active_camera_zone: Option<String>,
    pub total_groups: usize,
    pub visible_groups: usize,
    pub shadow_casting_groups: usize,
    pub culled_by_load_state: usize,
    pub culled_by_zone: usize,
    pub culled_by_frustum: usize,
    pub culled_by_view_range: usize,
    pub culled_by_occlusion: usize,
}

/// Complete per-frame culling map keyed by canonical [`GroupPath`].
#[derive(Debug, Clone, Default)]
pub struct CullingFrameResult {
    pub decisions: BTreeMap<GroupPath, GroupCullDecision>,
    pub stats: CullingStats,
}

impl CullingFrameResult {
    /// Looks up the decision for a canonical group path string.
    pub fn decision_str(&self, group_path: &str) -> Option<&GroupCullDecision> {
        // GroupPath wraps String and orders identically to str; check via direct key lookup if valid.
        GroupPath::new(group_path)
            .ok()
            .and_then(|gp| self.decisions.get(&gp))
    }

    /// Returns `true` if `group_path` should be drawn in main/clay/translucent passes.
    /// Groups not present in `decisions` fail open (`true`).
    pub fn is_group_visible(&self, group_path: &str) -> bool {
        self.decision_str(group_path).is_none_or(|d| d.visible)
    }

    /// Returns `true` if `group_path` should cast directional shadows this frame.
    /// Groups not present in `decisions` fail open (`true`).
    pub fn group_casts_shadow(&self, group_path: &str) -> bool {
        self.decision_str(group_path).is_none_or(|d| d.cast_shadow)
    }
}

#[inline]
fn is_valid_aabb(bmin: Vec3, bmax: Vec3) -> bool {
    bmin.is_finite() && bmax.is_finite() && bmin.x <= bmax.x && bmin.y <= bmax.y && bmin.z <= bmax.z
}

#[inline]
fn is_non_degenerate_aabb(bmin: Vec3, bmax: Vec3) -> bool {
    is_valid_aabb(bmin, bmax) && (bmax - bmin).length_squared() > 1e-10
}

/// Closest Euclidean distance in meters from `point` to axis-aligned box `[bmin, bmax]`.
/// Returns `0.0` when `point` lies inside or on the boundary of the box.
pub fn point_to_aabb_distance(point: Vec3, bmin: Vec3, bmax: Vec3) -> f32 {
    if !point.is_finite() || !is_valid_aabb(bmin, bmax) {
        return 0.0;
    }
    let clamped = point.clamp(bmin, bmax);
    point.distance(clamped)
}

#[inline]
fn aabb_contains_point(bmin: Vec3, bmax: Vec3, p: Vec3, eps: f32) -> bool {
    p.x >= bmin.x - eps
        && p.x <= bmax.x + eps
        && p.y >= bmin.y - eps
        && p.y <= bmax.y + eps
        && p.z >= bmin.z - eps
        && p.z <= bmax.z + eps
}

/// Exact slab intersection test between ray segment `origin + t * dir` (`t in (0, max_t)`)
/// and solid AABB `[bmin, bmax]`. Returns `true` when the segment enters `bmin..bmax` strictly
/// before `max_t`.
fn ray_segment_hits_aabb(origin: Vec3, dir: Vec3, max_t: f32, bmin: Vec3, bmax: Vec3) -> bool {
    let mut tmin = 0.0_f32;
    let mut tmax = max_t;

    for axis in 0..3 {
        let o = origin[axis];
        let d = dir[axis];
        let lo = bmin[axis];
        let hi = bmax[axis];
        if d.abs() < 1e-8 {
            if o < lo || o > hi {
                return false;
            }
        } else {
            let inv = 1.0 / d;
            let mut t0 = (lo - o) * inv;
            let mut t1 = (hi - o) * inv;
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            tmin = tmin.max(t0);
            tmax = tmax.min(t1);
            if tmin > tmax {
                return false;
            }
        }
    }
    tmax > 1e-4 && tmin < max_t
}

/// Exact conservative 3D convex silhouette test:
/// Because an AABB `occluder` is convex, its shadow volume cast from `eye` (or along `forward` in
/// orthographic mode) is also convex. Therefore `occludee` is 100% hidden behind `occluder` if and
/// only if every one of `occludee`'s 8 corners lies strictly behind `occluder` along the view ray.
pub fn is_aabb_occluded_by_box(
    eye: Vec3,
    forward: Vec3,
    orthographic: bool,
    occluder: (Vec3, Vec3),
    occludee: (Vec3, Vec3),
) -> bool {
    let (omin, omax) = occluder;
    let (bmin, bmax) = occludee;
    if !eye.is_finite() || !is_non_degenerate_aabb(omin, omax) || !is_valid_aabb(bmin, bmax) {
        return false;
    }
    // Never occlude if camera is inside the occluder or inside the occludee.
    if aabb_contains_point(omin, omax, eye, 1e-3) || aabb_contains_point(bmin, bmax, eye, 1e-3) {
        return false;
    }

    let ortho_dir = forward.normalize_or_zero();
    if orthographic && ortho_dir.length_squared() < 1e-6 {
        return false;
    }

    // Check all 8 corners of `occludee` with immediate early-exit on the first visible corner.
    for ix in 0..2 {
        let x = if ix == 0 { bmin.x } else { bmax.x };
        for iy in 0..2 {
            let y = if iy == 0 { bmin.y } else { bmax.y };
            for iz in 0..2 {
                let z = if iz == 0 { bmin.z } else { bmax.z };
                let corner = Vec3::new(x, y, z);
                if orthographic {
                    // Ray from corner back toward the orthographic camera plane along `-ortho_dir`.
                    // Occluder blocks `corner` if it intersects `corner + t * (-ortho_dir)` for `t > 1e-4`.
                    let hit = ray_segment_hits_aabb(corner, -ortho_dir, 1.0e5, omin, omax);
                    if !hit {
                        return false;
                    }
                } else {
                    let delta = corner - eye;
                    let dist = delta.length();
                    if dist <= 1e-4 {
                        return false;
                    }
                    let dir = delta / dist;
                    // Strictly in front of `corner` so coplanar/touching objects are never falsely occluded.
                    let hit = ray_segment_hits_aabb(eye, dir, dist - 1e-3, omin, omax);
                    if !hit {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// Evaluates the complete unified `.tesselstudio` culling pipeline for all registered `render_refs`:
/// Zone/Portal -> Frustum -> 3-Ring View-Range -> Wall Occluder vs TransparentDivider -> Shadow Policy.
///
/// `resolve_bounds` lets the caller supply live transformed world AABBs (e.g. from `tessel-render`
/// GPU arenas) and falls back to `entry.world_aabb` when `None`.
pub fn evaluate_unified_culling<F>(
    render_refs: &BTreeMap<GroupPath, RenderRefEntry>,
    studio_cfg: &StudioRenderConfig,
    camera: CullingCameraInput,
    mut resolve_bounds: F,
) -> CullingFrameResult
where
    F: FnMut(&GroupPath, &RenderRefEntry) -> Option<(Vec3, Vec3)>,
{
    let mut result = CullingFrameResult {
        decisions: BTreeMap::new(),
        stats: CullingStats {
            total_groups: render_refs.len(),
            ..CullingStats::default()
        },
    };
    if render_refs.is_empty() {
        return result;
    }

    // 0. Resolve effective world AABBs once per group.
    let mut group_bounds: BTreeMap<GroupPath, (Vec3, Vec3)> = BTreeMap::new();
    for (gp, entry) in render_refs {
        let resolved = resolve_bounds(gp, entry).filter(|&(mn, mx)| is_valid_aabb(mn, mx));
        let fallback = entry.world_aabb_vecs();
        let effective = match resolved {
            Some(b) => b,
            None if is_valid_aabb(fallback.0, fallback.1) => fallback,
            None => (Vec3::ZERO, Vec3::ZERO),
        };
        group_bounds.insert(gp.clone(), effective);
    }

    // 1. Stage 3 — Zone & Portal Culling (`zone_id` + bidirectional `connected_zones`).
    let mut zone_aabbs: BTreeMap<&str, (Vec3, Vec3)> = BTreeMap::new();
    let mut zone_portals: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (gp, entry) in render_refs {
        let zid = entry.zone_id.trim();
        if zid.is_empty() {
            continue;
        }
        if let Some(&(bmin, bmax)) = group_bounds.get(gp) {
            if is_non_degenerate_aabb(bmin, bmax) {
                zone_aabbs
                    .entry(zid)
                    .and_modify(|(zmin, zmax)| {
                        *zmin = zmin.min(bmin);
                        *zmax = zmax.max(bmax);
                    })
                    .or_insert((bmin, bmax));
            }
        }
        let portals = zone_portals.entry(zid).or_default();
        for conn in &entry.connected_zones {
            let cid = conn.trim();
            if !cid.is_empty() {
                portals.insert(cid);
            }
        }
    }
    // Make portal adjacency symmetric so declaring a portal on either room opens it cleanly.
    let portal_pairs: Vec<(&str, &str)> = zone_portals
        .iter()
        .flat_map(|(&a, bs)| bs.iter().map(move |&b| (a, b)))
        .collect();
    for (a, b) in portal_pairs {
        zone_portals.entry(b).or_default().insert(a);
    }

    let mut containing_zones: Vec<(&str, f32)> = Vec::new();
    for (&zid, &(zmin, zmax)) in &zone_aabbs {
        if aabb_contains_point(zmin, zmax, camera.position, 1e-3) {
            let ext = (zmax - zmin).max(Vec3::ZERO);
            let vol = ext.x * ext.y * ext.z;
            containing_zones.push((zid, vol));
        }
    }
    containing_zones.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(b.0)));

    let reachable_zones: Option<BTreeSet<&str>> = if containing_zones.is_empty() {
        None
    } else {
        result.stats.active_camera_zone = Some(containing_zones[0].0.to_string());
        let mut set = BTreeSet::new();
        for (zid, _) in &containing_zones {
            set.insert(*zid);
            if let Some(neighbors) = zone_portals.get(zid) {
                for &n in neighbors {
                    set.insert(n);
                }
            }
        }
        Some(set)
    };

    // 2. Stage 4 — Frustum & 3-Ring View-Range Evaluation + Shadow Policy.
    let frustum = FrustumPlanes::from_view_proj(camera.view_proj);
    let global_mid = if studio_cfg.mid_max_m.is_finite() && studio_cfg.mid_max_m > 0.0 {
        studio_cfg.mid_max_m
    } else {
        45.0
    };
    let global_cull = if studio_cfg.cull_beyond_m.is_finite() && studio_cfg.cull_beyond_m > 0.0 {
        studio_cfg.cull_beyond_m
    } else {
        100.0
    };

    struct OccluderCandidate {
        group_path: GroupPath,
        bounds: (Vec3, Vec3),
        distance_m: f32,
        area_proxy: f32,
    }
    let mut active_occluders: Vec<OccluderCandidate> = Vec::new();
    let mut occludee_candidates: Vec<GroupPath> = Vec::new();

    for (gp, entry) in render_refs {
        let (bmin, bmax) = group_bounds
            .get(gp)
            .copied()
            .unwrap_or((Vec3::ZERO, Vec3::ZERO));
        let distance_m = point_to_aabb_distance(camera.position, bmin, bmax);

        // Stage 0 (TS6): Streaming & Proxy Load State culling (`Unloaded` / `ProxyBbox`).
        let parent_load_state = gp
            .studio_main_group()
            .filter(|main_gp| main_gp != gp)
            .and_then(|main_gp| render_refs.get(&main_gp))
            .map(|e| e.load_state)
            .unwrap_or_default();
        let effective_load_state =
            GroupLoadState::combine_effective(parent_load_state, entry.load_state);
        if effective_load_state != GroupLoadState::Loaded {
            let reason = match effective_load_state {
                GroupLoadState::ProxyBbox => CullReason::ProxyBbox,
                GroupLoadState::Unloaded => CullReason::Unloaded,
                GroupLoadState::Loaded => unreachable!(),
            };
            result.decisions.insert(
                gp.clone(),
                GroupCullDecision {
                    visible: false,
                    cast_shadow: false,
                    ring: ViewRangeRing::Culled,
                    reason,
                    distance_m,
                },
            );
            result.stats.culled_by_load_state += 1;
            continue;
        }

        let [near_max, mid_max, far_max] = entry.effective_view_ranges(studio_cfg);
        let hard_cull = if entry.view_range_override.is_some() {
            far_max
        } else {
            global_cull.max(far_max)
        };
        let shadow_max_dist =
            if entry.shadow_cull_distance_m.is_finite() && entry.shadow_cull_distance_m >= 0.0 {
                entry.shadow_cull_distance_m.min(global_mid)
            } else {
                global_mid
            };

        // Stage 3: Zone & Portal isolation check.
        let zid = entry.zone_id.trim();
        let zone_isolated = if let Some(ref reachable) = reachable_zones {
            !zid.is_empty()
                && !reachable.contains(zid)
                && !entry.macro_landmark
                && entry.occluder_role != OccluderRole::IgnoreOcclusion
        } else {
            false
        };
        if zone_isolated {
            result.decisions.insert(
                gp.clone(),
                GroupCullDecision {
                    visible: false,
                    cast_shadow: false,
                    ring: ViewRangeRing::Culled,
                    reason: CullReason::ZonePortalIsolated,
                    distance_m,
                },
            );
            result.stats.culled_by_zone += 1;
            continue;
        }

        // Shadow eligibility is evaluated against Near+Mid distance even if outside camera frustum
        // (an object beside/behind the camera within 0–45m can still cast shadows into view).
        let base_cast_shadow = entry.cast_shadow && distance_m <= shadow_max_dist;

        // Stage 4a: 3-Ring View-Range classification.
        let diag = (bmax - bmin).length();
        let is_small_prop = !entry.macro_landmark
            && entry.occluder_role == OccluderRole::Occludee
            && is_non_degenerate_aabb(bmin, bmax)
            && diag < SMALL_PROP_MAX_DIAGONAL_M;

        let (ring, range_culled) = if distance_m <= near_max {
            (ViewRangeRing::Near, false)
        } else if distance_m <= mid_max {
            (ViewRangeRing::Mid, false)
        } else if distance_m <= hard_cull {
            if is_small_prop {
                (ViewRangeRing::Culled, true)
            } else {
                (ViewRangeRing::Far, false)
            }
        } else if entry.macro_landmark {
            (ViewRangeRing::Far, false)
        } else {
            (ViewRangeRing::Culled, true)
        };

        if range_culled {
            result.decisions.insert(
                gp.clone(),
                GroupCullDecision {
                    visible: false,
                    cast_shadow: false,
                    ring: ViewRangeRing::Culled,
                    reason: CullReason::ViewRangeCulled,
                    distance_m,
                },
            );
            result.stats.culled_by_view_range += 1;
            continue;
        }

        // Stage 4b: Camera frustum test.
        if is_non_degenerate_aabb(bmin, bmax) && !frustum.intersects_aabb(bmin, bmax) {
            result.decisions.insert(
                gp.clone(),
                GroupCullDecision {
                    visible: false,
                    cast_shadow: base_cast_shadow,
                    ring,
                    reason: CullReason::FrustumOutside,
                    distance_m,
                },
            );
            result.stats.culled_by_frustum += 1;
            if base_cast_shadow {
                result.stats.shadow_casting_groups += 1;
            }
            continue;
        }

        // Tentatively visible; register for Stage 5 Wall Occlusion pass.
        result.decisions.insert(
            gp.clone(),
            GroupCullDecision {
                visible: true,
                cast_shadow: base_cast_shadow,
                ring,
                reason: CullReason::Visible,
                distance_m,
            },
        );

        match entry.occluder_role {
            OccluderRole::Occluder => {
                if is_non_degenerate_aabb(bmin, bmax) {
                    let ext = (bmax - bmin).max(Vec3::ZERO);
                    let area_proxy = ext.x * ext.y + ext.y * ext.z + ext.z * ext.x;
                    active_occluders.push(OccluderCandidate {
                        group_path: gp.clone(),
                        bounds: (bmin, bmax),
                        distance_m,
                        area_proxy,
                    });
                }
            }
            OccluderRole::Occludee => {
                if !entry.macro_landmark && is_non_degenerate_aabb(bmin, bmax) {
                    occludee_candidates.push(gp.clone());
                }
            }
            // TransparentDivider never occludes AND is never occluded as a divider;
            // IgnoreOcclusion is exempt from occlusion altogether.
            OccluderRole::TransparentDivider | OccluderRole::IgnoreOcclusion => {}
        }
    }

    // 3. Stage 5 — Wall Occlusion Pass (`Occluder` culls `Occludee`; `TransparentDivider` excluded).
    if !active_occluders.is_empty() && !occludee_candidates.is_empty() {
        // Prioritize large, nearby occluders for fast early culling.
        active_occluders.sort_by(|a, b| {
            let score_a = a.area_proxy / (a.distance_m + 1.0).powi(2);
            let score_b = b.area_proxy / (b.distance_m + 1.0).powi(2);
            score_b
                .total_cmp(&score_a)
                .then_with(|| a.group_path.cmp(&b.group_path))
        });
        active_occluders.truncate(MAX_ACTIVE_OCCLUDERS);

        // Build hierarchical software Hi-Z depth pyramid when >= 2 occluders exist (`AR3.1`)
        // so combined multi-wall/L-shaped occluders cull occludees straddling wall seams.
        let hiz_buffer = if active_occluders.len() >= 2 {
            let mut hiz = SoftwareHiZBuffer::new();
            for occ in &active_occluders {
                hiz.rasterize_occluder_aabb(
                    occ.bounds.0,
                    occ.bounds.1,
                    camera.view_proj,
                    camera.position,
                );
            }
            hiz.build_pyramid();
            Some(hiz)
        } else {
            None
        };

        for occludee_gp in occludee_candidates {
            let Some(&occludee_bounds) = group_bounds.get(&occludee_gp) else {
                continue;
            };
            let occludee_dist = result
                .decisions
                .get(&occludee_gp)
                .map_or(0.0, |d| d.distance_m);
            let mut occluded = false;
            for occ in &active_occluders {
                if occ.group_path == occludee_gp {
                    continue;
                }
                // Perspective early-out: an occluder strictly farther away than the occludee's
                // farthest corner cannot block it.
                if !camera.orthographic
                    && occ.distance_m
                        > occludee_dist + (occludee_bounds.1 - occludee_bounds.0).length()
                {
                    continue;
                }
                if is_aabb_occluded_by_box(
                    camera.position,
                    camera.forward,
                    camera.orthographic,
                    occ.bounds,
                    occludee_bounds,
                ) {
                    occluded = true;
                    break;
                }
            }
            if !occluded {
                if let Some(ref hiz) = hiz_buffer {
                    if hiz.is_aabb_occluded(
                        occludee_bounds.0,
                        occludee_bounds.1,
                        camera.view_proj,
                        camera.position,
                    ) {
                        occluded = true;
                    }
                }
            }
            if occluded {
                if let Some(dec) = result.decisions.get_mut(&occludee_gp) {
                    dec.visible = false;
                    dec.reason = CullReason::WallOccluded;
                    result.stats.culled_by_occlusion += 1;
                }
            }
        }
    }

    // 4. Finalize visible & shadow-caster totals.
    let mut visible_count = 0usize;
    let mut shadow_count = 0usize;
    for dec in result.decisions.values() {
        if dec.visible {
            visible_count += 1;
        }
        if dec.cast_shadow {
            shadow_count += 1;
        }
    }
    result.stats.visible_groups = visible_count;
    result.stats.shadow_casting_groups = shadow_count;
    result
}

/// Computes focused Near+Mid directional shadow frustum bounds (`0..mid_max_m`, default `0–45 m`)
/// around `camera_pos` intersected with `[scene_min, scene_max]` (`O6`).
///
/// - For small/medium scenes completely fitting within `mid_max_m` of `camera_pos`, returns
///   `(scene_min, scene_max)` verbatim so orbiting the camera keeps the shadow map 100% cached.
/// - For large scenes (`200 m+`), snaps the camera focus anchor to a coarse world step and clamps
///   the shadow volume to `[anchor - mid_max_m, anchor + mid_max_m]`, maximizing 2048×2048 texel
///   density without per-frame shadow cache thrashing or swimming.
/// - Returns `None` when the scene has invalid bounds or lies entirely outside Near+Mid range.
pub fn compute_near_mid_shadow_bounds(
    scene_min: [f32; 3],
    scene_max: [f32; 3],
    camera_pos: Vec3,
    mid_max_m: f32,
) -> Option<([f32; 3], [f32; 3])> {
    let smin = Vec3::from_array(scene_min);
    let smax = Vec3::from_array(scene_max);
    if !is_valid_aabb(smin, smax) {
        return None;
    }
    let radius = if mid_max_m.is_finite() && mid_max_m > 0.0 {
        mid_max_m.clamp(1.0, 10_000.0)
    } else {
        45.0
    };
    if !camera_pos.is_finite() {
        return Some((scene_min, scene_max));
    }

    // Small-scene fast path: entire scene fits inside `[cam - radius, cam + radius]`.
    // Preserves exact scene bounds across camera orbit so shadow map caching stays 100% hit.
    let cam_min = camera_pos - Vec3::splat(radius);
    let cam_max = camera_pos + Vec3::splat(radius);
    if smin.x >= cam_min.x
        && smin.y >= cam_min.y
        && smin.z >= cam_min.z
        && smax.x <= cam_max.x
        && smax.y <= cam_max.y
        && smax.z <= cam_max.z
    {
        return Some((scene_min, scene_max));
    }

    // Large-scene Near+Mid focus: quantize camera anchor to prevent texel swimming & cache churn.
    let snap = (radius * 0.1).clamp(1.0, 8.0);
    let anchor = (camera_pos / snap).round() * snap;
    let focus_min = anchor - Vec3::splat(radius);
    let focus_max = anchor + Vec3::splat(radius);
    let out_min = smin.max(focus_min);
    let out_max = smax.min(focus_max);
    if is_valid_aabb(out_min, out_max) {
        Some((out_min.to_array(), out_max.to_array()))
    } else {
        None
    }
}

/// Axis-aligned world-space bounding box `(min_xyz, max_xyz)`.
pub type WorldAabb3 = ([f32; 3], [f32; 3]);

/// Computes optional 2-cascade directional shadow frustum bounds (`AR3.1`):
/// - **Cascade 0 (Near)**: crisp close-up range (`0..=near_split_m`, default `0–10 m`) anchored
///   slightly ahead of `camera_pos` along `camera_forward` with texel-stable coarse quantization.
/// - **Cascade 1 (Mid)**: broader Near+Mid range (`0..=mid_max_m`, default `0–45 m`) via
///   [`compute_near_mid_shadow_bounds`].
///
/// Returns `Some((near_bounds, mid_bounds))` when at least the Mid shadow volume overlaps the scene.
pub fn compute_cascade_shadow_bounds(
    scene_min: [f32; 3],
    scene_max: [f32; 3],
    camera_pos: Vec3,
    camera_forward: Vec3,
    near_split_m: f32,
    mid_max_m: f32,
) -> Option<(WorldAabb3, WorldAabb3)> {
    let mid_bounds = compute_near_mid_shadow_bounds(scene_min, scene_max, camera_pos, mid_max_m)?;
    let smin = Vec3::from_array(scene_min);
    let smax = Vec3::from_array(scene_max);
    let split = if near_split_m.is_finite() && near_split_m > 0.0 {
        near_split_m.clamp(2.0, 30.0)
    } else {
        10.0
    };
    if !camera_pos.is_finite() {
        return Some((mid_bounds, mid_bounds));
    }

    let fwd = camera_forward.normalize_or_zero();
    let half_ext = (split * 0.65).max(2.0);
    let raw_center = camera_pos + fwd * (split * 0.45);
    let snap = (half_ext * 0.12).clamp(0.5, 2.0);
    let snapped_center = (raw_center / snap).round() * snap;
    let near_focus_min = snapped_center - Vec3::splat(half_ext);
    let near_focus_max = snapped_center + Vec3::splat(half_ext);
    let near_min = smin.max(near_focus_min);
    let near_max = smax.min(near_focus_max);
    let near_bounds = if is_valid_aabb(near_min, near_max) {
        (near_min.to_array(), near_max.to_array())
    } else {
        // Fallback to Mid bounds if near frustum doesn't directly intersect the scene.
        mid_bounds
    };
    Some((near_bounds, mid_bounds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::GroupTypeFile;

    fn make_perspective_cam(pos: Vec3, target: Vec3) -> CullingCameraInput {
        let view = Mat4::look_at_rh(pos, target, Vec3::Y);
        let proj = Mat4::perspective_rh(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 500.0);
        CullingCameraInput {
            position: pos,
            forward: (target - pos).normalize_or_zero(),
            view_proj: proj * view,
            orthographic: false,
        }
    }

    fn make_entry(
        name: &str,
        bmin: Vec3,
        bmax: Vec3,
        role: OccluderRole,
    ) -> (GroupPath, RenderRefEntry) {
        let gp = GroupPath::studio_group(name).unwrap();
        let mut entry = RenderRefEntry::new(gp.clone(), GroupTypeFile::LowPoly);
        entry.set_world_aabb(bmin, bmax);
        entry.occluder_role = role;
        (gp, entry)
    }

    #[test]
    fn mf4c_zone_and_portal_culling_isolates_closed_rooms_and_opens_on_portal() {
        let mut refs = BTreeMap::new();
        let (gp_a, mut room_a) = make_entry(
            "room_a",
            Vec3::new(-5.0, 0.0, -5.0),
            Vec3::new(5.0, 4.0, 5.0),
            OccluderRole::Occludee,
        );
        room_a.zone_id = "zone_a".into();
        let (gp_b, mut room_b) = make_entry(
            "room_b",
            Vec3::new(-3.0, 0.0, -14.0),
            Vec3::new(3.0, 4.0, -8.0),
            OccluderRole::Occludee,
        );
        room_b.zone_id = "zone_b".into();
        let (gp_sky, mut sky_landmark) = make_entry(
            "sky_tower",
            Vec3::new(-2.0, 0.0, -30.0),
            Vec3::new(2.0, 20.0, -26.0),
            OccluderRole::IgnoreOcclusion,
        );
        sky_landmark.zone_id = "zone_exterior".into();
        refs.insert(gp_a.clone(), room_a);
        refs.insert(gp_b.clone(), room_b);
        refs.insert(gp_sky.clone(), sky_landmark);

        let cfg = StudioRenderConfig::studio_default();
        // Camera inside room_a looking toward -Z (directly toward room_b & sky_tower).
        let cam = make_perspective_cam(Vec3::new(0.0, 1.7, 2.0), Vec3::new(0.0, 1.7, -10.0));

        // 1. No portal connected -> room_b is zone-culled, sky_tower (`IgnoreOcclusion`) remains visible.
        let res_closed = evaluate_unified_culling(&refs, &cfg, cam, |_, _| None);
        assert_eq!(
            res_closed.stats.active_camera_zone.as_deref(),
            Some("zone_a")
        );
        assert!(res_closed.decisions[&gp_a].visible);
        assert!(!res_closed.decisions[&gp_b].visible);
        assert_eq!(
            res_closed.decisions[&gp_b].reason,
            CullReason::ZonePortalIsolated
        );
        assert!(!res_closed.decisions[&gp_b].cast_shadow);
        assert!(res_closed.decisions[&gp_sky].visible);
        assert_eq!(res_closed.stats.culled_by_zone, 1);

        // 2. Open portal from zone_b -> zone_a (tests bidirectional reachability).
        refs.get_mut(&gp_b)
            .unwrap()
            .connected_zones
            .insert("zone_a".into());
        let res_open = evaluate_unified_culling(&refs, &cfg, cam, |_, _| None);
        assert!(res_open.decisions[&gp_b].visible);
        assert_eq!(res_open.decisions[&gp_b].reason, CullReason::Visible);
        assert_eq!(res_open.stats.culled_by_zone, 0);

        // 3. Camera outside all zones -> all zones pass through.
        let cam_out = make_perspective_cam(Vec3::new(0.0, 15.0, 20.0), Vec3::new(0.0, 2.0, -10.0));
        refs.get_mut(&gp_b).unwrap().connected_zones.clear();
        let res_ext = evaluate_unified_culling(&refs, &cfg, cam_out, |_, _| None);
        assert_eq!(res_ext.stats.active_camera_zone, None);
        assert!(res_ext.decisions[&gp_b].visible);
    }

    #[test]
    fn mf4c_three_ring_view_range_small_prop_far_cull_macro_landmark_and_override() {
        let mut refs = BTreeMap::new();
        let (gp_near, near_prop) = make_entry(
            "near_chair",
            Vec3::new(-0.5, 0.0, -8.0),
            Vec3::new(0.5, 1.0, -7.0),
            OccluderRole::Occludee,
        );
        let (gp_mid, mid_struct) = make_entry(
            "mid_kiosk",
            Vec3::new(-2.0, 0.0, -30.0),
            Vec3::new(2.0, 3.0, -26.0),
            OccluderRole::Occludee,
        );
        let (gp_far_small, far_small_prop) = make_entry(
            "far_cup",
            Vec3::new(-0.2, 0.0, -65.0),
            Vec3::new(0.2, 0.4, -64.6),
            OccluderRole::Occludee,
        );
        let (gp_far_macro, far_macro_struct) = make_entry(
            "far_hall",
            Vec3::new(-6.0, 0.0, -75.0),
            Vec3::new(6.0, 8.0, -65.0),
            OccluderRole::Occludee,
        );
        let (gp_beyond, beyond_group) = make_entry(
            "beyond_mall_wing",
            Vec3::new(-5.0, 0.0, -135.0),
            Vec3::new(5.0, 6.0, -125.0),
            OccluderRole::Occludee,
        );
        let (gp_landmark, mut beyond_landmark) = make_entry(
            "distant_tower",
            Vec3::new(-4.0, 0.0, -180.0),
            Vec3::new(4.0, 40.0, -172.0),
            OccluderRole::Occludee,
        );
        beyond_landmark.macro_landmark = true;
        let (gp_override, mut custom_range) = make_entry(
            "short_range_decal",
            Vec3::new(-1.0, 0.0, -22.0),
            Vec3::new(1.0, 2.0, -20.0),
            OccluderRole::Occludee,
        );
        custom_range.view_range_override = Some([5.0, 10.0, 15.0]);
        let (gp_behind, behind_cam) = make_entry(
            "behind_pillar",
            Vec3::new(-1.0, 0.0, 8.0),
            Vec3::new(1.0, 4.0, 10.0),
            OccluderRole::Occludee,
        );

        for (gp, e) in [
            (gp_near.clone(), near_prop),
            (gp_mid.clone(), mid_struct),
            (gp_far_small.clone(), far_small_prop),
            (gp_far_macro.clone(), far_macro_struct),
            (gp_beyond.clone(), beyond_group),
            (gp_landmark.clone(), beyond_landmark),
            (gp_override.clone(), custom_range),
            (gp_behind.clone(), behind_cam),
        ] {
            refs.insert(gp, e);
        }

        let cfg = StudioRenderConfig::studio_default();
        let cam = make_perspective_cam(Vec3::new(0.0, 2.0, 0.0), Vec3::new(0.0, 2.0, -50.0));
        let res = evaluate_unified_culling(&refs, &cfg, cam, |_, _| None);

        assert_eq!(res.decisions[&gp_near].ring, ViewRangeRing::Near);
        assert!(res.decisions[&gp_near].visible && res.decisions[&gp_near].cast_shadow);

        assert_eq!(res.decisions[&gp_mid].ring, ViewRangeRing::Mid);
        assert!(res.decisions[&gp_mid].visible && res.decisions[&gp_mid].cast_shadow);

        // Small prop in Far ring (45..100m) is culled.
        assert!(!res.decisions[&gp_far_small].visible);
        assert_eq!(
            res.decisions[&gp_far_small].reason,
            CullReason::ViewRangeCulled
        );

        // Large structure in Far ring remains visible, but casts NO shadows (> 45m).
        assert!(res.decisions[&gp_far_macro].visible);
        assert_eq!(res.decisions[&gp_far_macro].ring, ViewRangeRing::Far);
        assert!(!res.decisions[&gp_far_macro].cast_shadow);

        // Beyond 100m: normal group culled, macro_landmark stays visible!
        assert!(!res.decisions[&gp_beyond].visible);
        assert_eq!(
            res.decisions[&gp_beyond].reason,
            CullReason::ViewRangeCulled
        );
        assert!(res.decisions[&gp_landmark].visible);
        assert_eq!(res.decisions[&gp_landmark].ring, ViewRangeRing::Far);
        assert!(!res.decisions[&gp_landmark].cast_shadow);

        // Per-group view_range_override `[5, 10, 15]` culls group at 20m.
        assert!(!res.decisions[&gp_override].visible);
        assert_eq!(
            res.decisions[&gp_override].reason,
            CullReason::ViewRangeCulled
        );

        // Behind camera at 8m: frustum-culled for main pass, STILL casts shadow into view!
        assert!(!res.decisions[&gp_behind].visible);
        assert_eq!(res.decisions[&gp_behind].reason, CullReason::FrustumOutside);
        assert!(res.decisions[&gp_behind].cast_shadow);
    }

    #[test]
    fn mf4c_wall_occluder_culls_occludee_while_transparent_divider_passes_through() {
        let mut refs = BTreeMap::new();
        let (gp_wall, wall) = make_entry(
            "solid_wall",
            Vec3::new(-4.0, 0.0, -5.5),
            Vec3::new(4.0, 4.0, -5.0),
            OccluderRole::Occluder,
        );
        let (gp_hidden, hidden_prop) = make_entry(
            "hidden_sofa",
            Vec3::new(-1.0, 0.2, -10.0),
            Vec3::new(1.0, 1.5, -8.5),
            OccluderRole::Occludee,
        );
        let (gp_peeking, peeking_prop) = make_entry(
            "peeking_banner",
            Vec3::new(3.5, 0.2, -10.0),
            Vec3::new(7.0, 2.5, -8.5),
            OccluderRole::Occludee,
        );
        let (gp_exempt, exempt_prop) = make_entry(
            "exempt_core",
            Vec3::new(-0.5, 0.5, -10.0),
            Vec3::new(0.5, 1.5, -9.0),
            OccluderRole::IgnoreOcclusion,
        );
        refs.insert(gp_wall.clone(), wall);
        refs.insert(gp_hidden.clone(), hidden_prop);
        refs.insert(gp_peeking.clone(), peeking_prop);
        refs.insert(gp_exempt.clone(), exempt_prop);

        let cfg = StudioRenderConfig::studio_default();
        let cam = make_perspective_cam(Vec3::new(0.0, 1.6, 2.0), Vec3::new(0.0, 1.6, -10.0));

        // 1. Solid Occluder wall hides `hidden_sofa`, keeps `peeking_banner` and `exempt_core` visible.
        let res_solid = evaluate_unified_culling(&refs, &cfg, cam, |_, _| None);
        assert!(res_solid.decisions[&gp_wall].visible);
        assert!(!res_solid.decisions[&gp_hidden].visible);
        assert_eq!(
            res_solid.decisions[&gp_hidden].reason,
            CullReason::WallOccluded
        );
        assert!(res_solid.decisions[&gp_peeking].visible);
        assert!(res_solid.decisions[&gp_exempt].visible);
        assert_eq!(res_solid.stats.culled_by_occlusion, 1);

        // 2. Switch wall to `TransparentDivider` (glass/balcony) -> `hidden_sofa` MUST NOT be culled!
        refs.get_mut(&gp_wall).unwrap().occluder_role = OccluderRole::TransparentDivider;
        let res_glass = evaluate_unified_culling(&refs, &cfg, cam, |_, _| None);
        assert!(res_glass.decisions[&gp_wall].visible);
        assert!(res_glass.decisions[&gp_hidden].visible);
        assert_eq!(res_glass.decisions[&gp_hidden].reason, CullReason::Visible);
        assert_eq!(res_glass.stats.culled_by_occlusion, 0);
    }

    #[test]
    fn mf4c_near_mid_shadow_bounds_preserves_small_scene_and_clamps_huge_scene() {
        // Small 4m asset near origin: orbiting camera at distance 9m keeps exact scene bounds!
        let small_min = [-2.0, 0.0, -2.0];
        let small_max = [2.0, 3.0, 2.0];
        let b1 =
            compute_near_mid_shadow_bounds(small_min, small_max, Vec3::new(6.0, 4.0, 6.0), 45.0)
                .unwrap();
        let b2 =
            compute_near_mid_shadow_bounds(small_min, small_max, Vec3::new(-7.0, 5.0, 5.0), 45.0)
                .unwrap();
        assert_eq!(b1, (small_min, small_max));
        assert_eq!(b2, (small_min, small_max));

        // Large 240m mall scene: shadow bounds clamp tightly around camera to `<= 45m` half-extent!
        let mall_min = [-120.0, 0.0, -120.0];
        let mall_max = [120.0, 25.0, 120.0];
        let (smin, smax) =
            compute_near_mid_shadow_bounds(mall_min, mall_max, Vec3::new(10.0, 2.0, -15.0), 45.0)
                .unwrap();
        let span_x = smax[0] - smin[0];
        let span_z = smax[2] - smin[2];
        assert!(
            span_x <= 90.001,
            "expected X shadow span <= 90m, got {span_x}"
        );
        assert!(
            span_z <= 90.001,
            "expected Z shadow span <= 90m, got {span_z}"
        );
        assert!(smin[1] >= 0.0 && smax[1] <= 25.0);

        // Micro camera jitter inside the same coarse snap cell yields bit-identical shadow bounds.
        let (smin_b, smax_b) =
            compute_near_mid_shadow_bounds(mall_min, mall_max, Vec3::new(10.2, 2.1, -14.8), 45.0)
                .unwrap();
        assert_eq!((smin, smax), (smin_b, smax_b));

        // Camera completely outside Near+Mid range (> 45m from entire scene) returns None.
        let far_out = compute_near_mid_shadow_bounds(
            small_min,
            small_max,
            Vec3::new(300.0, 50.0, 300.0),
            45.0,
        );
        assert!(far_out.is_none());
    }

    #[test]
    fn ar3_1_hiz_culls_occludee_behind_combined_multi_wall_seam_without_false_culling() {
        let mut refs = BTreeMap::new();
        // Two adjacent solid walls meeting seamlessly at X = 0 (neither wall alone covers X in [-1.5, 1.5]).
        let (gp_left, wall_left) = make_entry(
            "wall_left",
            Vec3::new(-8.0, -2.0, -5.5),
            Vec3::new(0.05, 6.0, -5.0),
            OccluderRole::Occluder,
        );
        let (gp_right, wall_right) = make_entry(
            "wall_right",
            Vec3::new(-0.05, -2.0, -5.5),
            Vec3::new(8.0, 6.0, -5.0),
            OccluderRole::Occluder,
        );
        // Occludee straddling X = 0 behind BOTH walls -> single-box test misses it, Hi-Z catches it!
        let (gp_straddle, straddle_prop) = make_entry(
            "straddle_prop",
            Vec3::new(-1.5, 0.5, -11.0),
            Vec3::new(1.5, 2.5, -9.5),
            OccluderRole::Occludee,
        );
        // Peeking prop rising well above both walls (Y up to 9.0) -> MUST stay visible!
        let (gp_tall, tall_prop) = make_entry(
            "tall_banner",
            Vec3::new(-1.0, 0.5, -11.0),
            Vec3::new(1.0, 9.0, -9.5),
            OccluderRole::Occludee,
        );
        refs.insert(gp_left.clone(), wall_left);
        refs.insert(gp_right.clone(), wall_right);
        refs.insert(gp_straddle.clone(), straddle_prop);
        refs.insert(gp_tall.clone(), tall_prop);

        let cfg = StudioRenderConfig::studio_default();
        let cam = make_perspective_cam(Vec3::new(0.0, 1.8, 2.0), Vec3::new(0.0, 1.8, -10.0));

        // Verify neither single wall alone occludes `straddle_prop`.
        assert!(!is_aabb_occluded_by_box(
            cam.position,
            cam.forward,
            false,
            (Vec3::new(-8.0, -2.0, -5.5), Vec3::new(0.05, 6.0, -5.0)),
            (Vec3::new(-1.5, 0.5, -11.0), Vec3::new(1.5, 2.5, -9.5)),
        ));
        assert!(!is_aabb_occluded_by_box(
            cam.position,
            cam.forward,
            false,
            (Vec3::new(-0.05, -2.0, -5.5), Vec3::new(8.0, 6.0, -5.0)),
            (Vec3::new(-1.5, 0.5, -11.0), Vec3::new(1.5, 2.5, -9.5)),
        ));

        // Unified culling with Hi-Z MUST cull `straddle_prop` and keep `tall_banner` visible!
        let res = evaluate_unified_culling(&refs, &cfg, cam, |_, _| None);
        assert!(
            !res.decisions[&gp_straddle].visible,
            "Hi-Z must cull occludee behind combined left+right wall seam"
        );
        assert_eq!(res.decisions[&gp_straddle].reason, CullReason::WallOccluded);
        assert!(
            res.decisions[&gp_tall].visible,
            "Hi-Z must not falsely cull peeking tall banner above walls"
        );
        assert_eq!(res.stats.culled_by_occlusion, 1);
    }

    #[test]
    fn ar3_1_cascade_shadow_bounds_tightens_near_cascade_within_mid_cascade() {
        let scene_min = [-60.0, 0.0, -60.0];
        let scene_max = [60.0, 20.0, 60.0];
        let cam_pos = Vec3::new(0.0, 2.0, 5.0);
        let cam_fwd = Vec3::new(0.0, 0.0, -1.0);
        let ((near_min, near_max), (mid_min, mid_max)) =
            compute_cascade_shadow_bounds(scene_min, scene_max, cam_pos, cam_fwd, 10.0, 45.0)
                .unwrap();

        let near_span_x = near_max[0] - near_min[0];
        let mid_span_x = mid_max[0] - mid_min[0];
        assert!(
            near_span_x <= 13.5 && near_span_x < mid_span_x * 0.3,
            "Near cascade (0-10m) must be tightly focused vs Mid cascade (near={near_span_x}, mid={mid_span_x})"
        );
        assert!(near_min[0] >= mid_min[0] - 1e-4 && near_max[0] <= mid_max[0] + 1e-4);
    }
}
