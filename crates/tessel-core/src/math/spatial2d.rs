use std::collections::HashMap;
use std::f32::consts::TAU;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

use super::nano::{ensure_finite_vec2, MATH_EPSILON};
use super::procedural::SeededRng;

/// 2D axis-aligned bounding box (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Aabb2 {
    pub min: Vec2,
    pub max: Vec2,
}

impl Aabb2 {
    /// Creates a validated 2D AABB (`min <= max`, all finite).
    pub fn new(min: Vec2, max: Vec2) -> Result<Self, CoreError> {
        ensure_finite_vec2(min)?;
        ensure_finite_vec2(max)?;
        if min.x > max.x || min.y > max.y {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self { min, max })
    }

    /// Creates a 2D AABB from `center` and non-negative `half_extents`.
    pub fn from_center_half_extents(center: Vec2, half_extents: Vec2) -> Result<Self, CoreError> {
        ensure_finite_vec2(center)?;
        ensure_finite_vec2(half_extents)?;
        if half_extents.x < 0.0 || half_extents.y < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            min: center - half_extents,
            max: center + half_extents,
        })
    }

    /// Computes the enclosing 2D AABB of a non-empty point slice.
    pub fn from_points(points: &[Vec2]) -> Result<Self, CoreError> {
        if points.is_empty() {
            return Err(CoreError::OutOfBounds);
        }
        let mut bmin = Vec2::splat(f32::INFINITY);
        let mut bmax = Vec2::splat(f32::NEG_INFINITY);
        for &p in points {
            ensure_finite_vec2(p)?;
            bmin = bmin.min(p);
            bmax = bmax.max(p);
        }
        Ok(Self {
            min: bmin,
            max: bmax,
        })
    }

    #[inline]
    pub fn size(&self) -> Vec2 {
        self.max - self.min
    }

    #[inline]
    pub fn center(&self) -> Vec2 {
        (self.min + self.max) * 0.5
    }

    #[inline]
    pub fn area(&self) -> f32 {
        let s = self.size();
        (s.x * s.y).max(0.0)
    }

    #[inline]
    pub fn contains_point(&self, p: Vec2) -> bool {
        p.is_finite()
            && p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y
            && p.y <= self.max.y
    }

    #[inline]
    pub fn intersects(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
    }

    #[inline]
    pub fn overlap_area(&self, other: &Self) -> f32 {
        let ox = (self.max.x.min(other.max.x) - self.min.x.max(other.min.x)).max(0.0);
        let oy = (self.max.y.min(other.max.y) - self.min.y.max(other.min.y)).max(0.0);
        ox * oy
    }

    #[inline]
    pub fn closest_point(&self, p: Vec2) -> Vec2 {
        p.clamp(self.min, self.max)
    }
}

/// 2D circle primitive (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Circle2 {
    pub center: Vec2,
    pub radius: f32,
}

impl Circle2 {
    pub fn new(center: Vec2, radius: f32) -> Result<Self, CoreError> {
        ensure_finite_vec2(center)?;
        if !radius.is_finite() || radius < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self { center, radius })
    }

    #[inline]
    pub fn area(&self) -> f32 {
        std::f32::consts::PI * self.radius * self.radius
    }

    #[inline]
    pub fn contains_point(&self, p: Vec2) -> bool {
        p.is_finite() && self.center.distance_squared(p) <= self.radius * self.radius
    }

    #[inline]
    pub fn intersects_circle(&self, other: &Self) -> bool {
        let r_sum = self.radius + other.radius;
        self.center.distance_squared(other.center) <= r_sum * r_sum
    }

    #[inline]
    pub fn intersects_aabb(&self, aabb: &Aabb2) -> bool {
        let closest = aabb.closest_point(self.center);
        self.center.distance_squared(closest) <= self.radius * self.radius
    }
}

/// Closest point on 2D line segment `[a, b]` to point `p`.
#[inline]
pub fn closest_point_on_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> Vec2 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq <= MATH_EPSILON * MATH_EPSILON {
        return a;
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    a + ab * t
}

/// Shortest Euclidean distance from point `p` to 2D line segment `[a, b]`.
#[inline]
pub fn distance_to_segment_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    p.distance(closest_point_on_segment_2d(p, a, b))
}

/// Returns `true` when `p` lies inside or on the boundary of `poly` (even-odd rule).
pub fn point_in_polygon_2d(p: Vec2, poly: &[Vec2]) -> bool {
    if !p.is_finite() || poly.len() < 3 {
        return false;
    }
    let n = poly.len();
    for i in 0..n {
        let a = poly[i];
        let b = poly[(i + 1) % n];
        if distance_to_segment_2d(p, a, b) <= MATH_EPSILON {
            return true;
        }
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let pi = poly[i];
        let pj = poly[j];
        let crosses_y = (pi.y > p.y) != (pj.y > p.y);
        if crosses_y {
            let x_intersect = pi.x + (p.y - pi.y) * (pj.x - pi.x) / (pj.y - pi.y);
            if p.x < x_intersect {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Computes the intersection point of two closed 2D segments `[a0, a1]` and `[b0, b1]`, if any.
///
/// Scale-normalized so sub-millimeter segments do not falsely degenerate into parallel/point cases.
pub fn segments_intersect_2d(a0: Vec2, a1: Vec2, b0: Vec2, b1: Vec2) -> Option<Vec2> {
    if !a0.is_finite() || !a1.is_finite() || !b0.is_finite() || !b1.is_finite() {
        return None;
    }
    const PT_EPS: f32 = 1e-6;
    const PT_EPS_SQ: f32 = PT_EPS * PT_EPS;

    let r = a1 - a0;
    let s = b1 - b0;
    let r_len_sq = r.length_squared();
    let s_len_sq = s.length_squared();

    if r_len_sq <= PT_EPS_SQ && s_len_sq <= PT_EPS_SQ {
        return (a0.distance_squared(b0) <= PT_EPS_SQ).then_some(a0);
    }
    if r_len_sq <= PT_EPS_SQ {
        return (distance_to_segment_2d(a0, b0, b1) <= PT_EPS).then_some(a0);
    }
    if s_len_sq <= PT_EPS_SQ {
        return (distance_to_segment_2d(b0, a0, a1) <= PT_EPS).then_some(b0);
    }

    let denom = r.perp_dot(s);
    let qmp = b0 - a0;
    let cross_scale = (r_len_sq * s_len_sq).sqrt();

    if denom.abs() <= MATH_EPSILON * cross_scale {
        // Parallel or collinear: check perpendicular distance from `b0` to line `a`.
        let r_len = r_len_sq.sqrt();
        let col_tol = MATH_EPSILON * r_len.min(1.0);
        if (qmp.perp_dot(r).abs() / r_len) > col_tol {
            return None;
        }
        let t0 = qmp.dot(r) / r_len_sq;
        let t1 = (b1 - a0).dot(r) / r_len_sq;
        let t_lo = t0.min(t1).max(0.0);
        let t_hi = t0.max(t1).min(1.0);
        return (t_lo <= t_hi + MATH_EPSILON).then(|| a0 + r * ((t_lo + t_hi) * 0.5));
    }

    let t = qmp.perp_dot(s) / denom;
    let u = qmp.perp_dot(r) / denom;
    if (-MATH_EPSILON..=1.0 + MATH_EPSILON).contains(&t)
        && (-MATH_EPSILON..=1.0 + MATH_EPSILON).contains(&u)
    {
        Some(a0 + r * t.clamp(0.0, 1.0))
    } else {
        None
    }
}

/// Returns `true` if two simple 2D polygons overlap (edge intersection or containment).
pub fn polygons_intersect_2d(poly_a: &[Vec2], poly_b: &[Vec2]) -> bool {
    if poly_a.len() < 3 || poly_b.len() < 3 {
        return false;
    }
    for i in 0..poly_a.len() {
        let a0 = poly_a[i];
        let a1 = poly_a[(i + 1) % poly_a.len()];
        for j in 0..poly_b.len() {
            let b0 = poly_b[j];
            let b1 = poly_b[(j + 1) % poly_b.len()];
            if segments_intersect_2d(a0, a1, b0, b1).is_some() {
                return true;
            }
        }
    }
    point_in_polygon_2d(poly_a[0], poly_b) || point_in_polygon_2d(poly_b[0], poly_a)
}

/// Signed shoelace area of a 2D polygon (positive for CCW in `+X` right / `+Y` up).
pub fn polygon_signed_area_2d(poly: &[Vec2]) -> f32 {
    if poly.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0_f32;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        sum += a.x * b.y - b.x * a.y;
    }
    sum * 0.5
}

/// Unsigned area of a 2D polygon.
#[inline]
pub fn polygon_area_2d(poly: &[Vec2]) -> f32 {
    polygon_signed_area_2d(poly).abs()
}

/// Shortest distance from point `p` to a 2D polygon (`0.0` when inside or on boundary).
pub fn distance_to_polygon_2d(p: Vec2, poly: &[Vec2]) -> f32 {
    if poly.is_empty() || !p.is_finite() {
        return 0.0;
    }
    if poly.len() == 1 {
        return p.distance(poly[0]);
    }
    if poly.len() >= 3 && point_in_polygon_2d(p, poly) {
        return 0.0;
    }
    let mut best = f32::INFINITY;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        best = best.min(distance_to_segment_2d(p, a, b));
    }
    if best.is_finite() {
        best
    } else {
        0.0
    }
}

/// Computes the deterministic 2D CCW convex hull using Andrew's monotone chain.
pub fn convex_hull_2d(points: &[Vec2]) -> Vec<Vec2> {
    let mut pts: Vec<Vec2> = points.iter().copied().filter(|p| p.is_finite()).collect();
    if pts.len() <= 1 {
        return pts;
    }
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| a.distance_squared(*b) <= MATH_EPSILON * MATH_EPSILON);
    if pts.len() <= 2 {
        return pts;
    }

    let cross = |o: Vec2, a: Vec2, b: Vec2| -> f32 { (a - o).perp_dot(b - o) };

    let mut lower = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }

    let mut upper = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }

    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Deterministic Bridson 2D Poisson-disk sampling within `bounds` (`§2.2`).
pub fn poisson_disk_2d(
    bounds: Aabb2,
    min_dist: f32,
    max_samples: usize,
    k_attempts: u32,
    seed: u64,
) -> Result<Vec<Vec2>, CoreError> {
    if !min_dist.is_finite()
        || min_dist <= MATH_EPSILON
        || bounds.area() <= MATH_EPSILON
        || max_samples == 0
    {
        return Err(CoreError::OutOfBounds);
    }
    let k = k_attempts.clamp(4, 64);
    let cell_size = min_dist / std::f32::consts::SQRT_2;
    let inv_cell = 1.0 / cell_size;
    let min_dist_sq = min_dist * min_dist;

    let mut grid: HashMap<(i32, i32), usize> = HashMap::new();
    let mut samples: Vec<Vec2> = Vec::with_capacity(max_samples.min(1024));
    let mut active: Vec<usize> = Vec::new();
    let mut rng = SeededRng::new(seed);

    let cell_of = |p: Vec2| -> (i32, i32) {
        (
            ((p.x - bounds.min.x) * inv_cell).floor() as i32,
            ((p.y - bounds.min.y) * inv_cell).floor() as i32,
        )
    };

    let first = Vec2::new(
        rng.range_f32(bounds.min.x, bounds.max.x),
        rng.range_f32(bounds.min.y, bounds.max.y),
    );
    grid.insert(cell_of(first), 0);
    samples.push(first);
    active.push(0);

    while !active.is_empty() && samples.len() < max_samples {
        let active_idx = rng.next_usize(active.len());
        let base = samples[active[active_idx]];
        let mut found = false;

        for _ in 0..k {
            let angle = rng.next_f32() * TAU;
            let radius = min_dist * (1.0 + rng.next_f32());
            let cand = base + Vec2::new(angle.cos(), angle.sin()) * radius;
            if !bounds.contains_point(cand) {
                continue;
            }
            let (cx, cy) = cell_of(cand);
            let mut ok = true;
            'nbr: for dy in -2..=2 {
                for dx in -2..=2 {
                    if let Some(&idx) = grid.get(&(cx + dx, cy + dy)) {
                        if samples[idx].distance_squared(cand) < min_dist_sq {
                            ok = false;
                            break 'nbr;
                        }
                    }
                }
            }
            if ok {
                let new_idx = samples.len();
                grid.insert((cx, cy), new_idx);
                samples.push(cand);
                active.push(new_idx);
                found = true;
                break;
            }
        }

        if !found {
            active.swap_remove(active_idx);
        }
    }

    Ok(samples)
}

/// Deterministic anti-overlap 2D shelf packing for XZ studio footprints or UV islands (`§2.2`).
///
/// Preserves the input index order in the returned `Vec<Aabb2>`.
pub fn pack_footprints_2d(
    sizes: &[Vec2],
    container_width: f32,
    padding: f32,
) -> Result<Vec<Aabb2>, CoreError> {
    if !container_width.is_finite()
        || container_width <= MATH_EPSILON
        || !padding.is_finite()
        || padding < 0.0
    {
        return Err(CoreError::OutOfBounds);
    }
    if sizes.is_empty() {
        return Ok(Vec::new());
    }
    for &sz in sizes {
        ensure_finite_vec2(sz)?;
        if sz.x <= 0.0 || sz.y <= 0.0 || sz.x > container_width {
            return Err(CoreError::OutOfBounds);
        }
    }

    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|&a, &b| {
        sizes[b]
            .y
            .total_cmp(&sizes[a].y)
            .then_with(|| sizes[b].x.total_cmp(&sizes[a].x))
            .then_with(|| a.cmp(&b))
    });

    let mut placed = vec![
        Aabb2 {
            min: Vec2::ZERO,
            max: Vec2::ZERO
        };
        sizes.len()
    ];
    let mut cursor_x = 0.0_f32;
    let mut cursor_y = 0.0_f32;
    let mut shelf_height = 0.0_f32;

    for idx in order {
        let sz = sizes[idx];
        if cursor_x > 0.0 && cursor_x + sz.x > container_width {
            cursor_x = 0.0;
            cursor_y += shelf_height + padding;
            shelf_height = 0.0;
        }
        let min = Vec2::new(cursor_x, cursor_y);
        placed[idx] = Aabb2 { min, max: min + sz };
        cursor_x += sz.x + padding;
        shelf_height = shelf_height.max(sz.y);
    }

    Ok(placed)
}
