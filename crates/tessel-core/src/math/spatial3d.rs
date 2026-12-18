use std::collections::HashMap;

use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

use super::nano::{ensure_finite_f32, ensure_finite_vec3, MATH_EPSILON};
use super::spatial2d::Aabb2;
use super::transform::safe_quat_normalize;

/// 3D axis-aligned bounding box (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Aabb3 {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb3 {
    pub fn new(min: Vec3, max: Vec3) -> Result<Self, CoreError> {
        ensure_finite_vec3(min)?;
        ensure_finite_vec3(max)?;
        if min.x > max.x || min.y > max.y || min.z > max.z {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self { min, max })
    }

    pub fn from_points(points: &[Vec3]) -> Result<Self, CoreError> {
        if points.is_empty() {
            return Err(CoreError::OutOfBounds);
        }
        let mut bmin = Vec3::splat(f32::INFINITY);
        let mut bmax = Vec3::splat(f32::NEG_INFINITY);
        for &p in points {
            ensure_finite_vec3(p)?;
            bmin = bmin.min(p);
            bmax = bmax.max(p);
        }
        Ok(Self {
            min: bmin,
            max: bmax,
        })
    }

    #[inline]
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    #[inline]
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }

    #[inline]
    pub fn half_extents(&self) -> Vec3 {
        self.size() * 0.5
    }

    #[inline]
    pub fn volume(&self) -> f32 {
        let s = self.size();
        (s.x * s.y * s.z).max(0.0)
    }

    #[inline]
    pub fn surface_area(&self) -> f32 {
        let s = self.size();
        2.0 * (s.x * s.y + s.y * s.z + s.z * s.x).max(0.0)
    }

    #[inline]
    pub fn contains_point(&self, p: Vec3) -> bool {
        p.is_finite()
            && p.x >= self.min.x
            && p.x <= self.max.x
            && p.y >= self.min.y
            && p.y <= self.max.y
            && p.z >= self.min.z
            && p.z <= self.max.z
    }

    #[inline]
    pub fn closest_point(&self, p: Vec3) -> Vec3 {
        p.clamp(self.min, self.max)
    }

    #[inline]
    pub fn intersects(&self, other: &Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }

    #[inline]
    pub fn merge(&self, other: &Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// Transforms the 8 corners of this AABB by `mat` and returns the enclosing world AABB.
    pub fn transform_affine(&self, mat: Mat4) -> Result<Self, CoreError> {
        if !mat.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        let mut wmin = Vec3::splat(f32::INFINITY);
        let mut wmax = Vec3::splat(f32::NEG_INFINITY);
        for dx in [self.min.x, self.max.x] {
            for dy in [self.min.y, self.max.y] {
                for dz in [self.min.z, self.max.z] {
                    let p = mat.transform_point3(Vec3::new(dx, dy, dz));
                    ensure_finite_vec3(p)?;
                    wmin = wmin.min(p);
                    wmax = wmax.max(p);
                }
            }
        }
        Ok(Self {
            min: wmin,
            max: wmax,
        })
    }
}

/// 3D oriented bounding box (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Obb3 {
    pub center: Vec3,
    pub half_extents: Vec3,
    pub orientation: Quat,
}

impl Obb3 {
    pub fn new(center: Vec3, half_extents: Vec3, orientation: Quat) -> Result<Self, CoreError> {
        ensure_finite_vec3(center)?;
        ensure_finite_vec3(half_extents)?;
        if half_extents.x < 0.0 || half_extents.y < 0.0 || half_extents.z < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            center,
            half_extents,
            orientation: safe_quat_normalize(orientation),
        })
    }

    /// Returns the 3 orthonormal local axes `(right, up, forward)` in world space.
    #[inline]
    pub fn axes(&self) -> [Vec3; 3] {
        let q = safe_quat_normalize(self.orientation);
        [q * Vec3::X, q * Vec3::Y, q * Vec3::Z]
    }

    /// Closest point on or inside this OBB to world point `p`.
    pub fn closest_point(&self, p: Vec3) -> Vec3 {
        let d = p - self.center;
        let axes = self.axes();
        let mut q = self.center;
        for (i, axis) in axes.iter().enumerate() {
            let dist = d
                .dot(*axis)
                .clamp(-self.half_extents[i], self.half_extents[i]);
            q += *axis * dist;
        }
        q
    }

    pub fn contains_point(&self, p: Vec3) -> bool {
        if !p.is_finite() {
            return false;
        }
        let d = p - self.center;
        let axes = self.axes();
        for (i, axis) in axes.iter().enumerate() {
            if d.dot(*axis).abs() > self.half_extents[i] + MATH_EPSILON {
                return false;
            }
        }
        true
    }

    /// Enclosing world-space `Aabb3` around this OBB.
    pub fn to_world_aabb(&self) -> Aabb3 {
        let axes = self.axes();
        let extent = axes[0].abs() * self.half_extents.x
            + axes[1].abs() * self.half_extents.y
            + axes[2].abs() * self.half_extents.z;
        Aabb3 {
            min: self.center - extent,
            max: self.center + extent,
        }
    }
}

/// 3D bounding sphere (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoundingSphere {
    pub center: Vec3,
    pub radius: f32,
}

impl BoundingSphere {
    pub fn new(center: Vec3, radius: f32) -> Result<Self, CoreError> {
        ensure_finite_vec3(center)?;
        ensure_finite_f32(radius)?;
        if radius < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self { center, radius })
    }

    #[inline]
    pub fn from_aabb(aabb: &Aabb3) -> Self {
        let center = aabb.center();
        let radius = aabb.half_extents().length();
        Self { center, radius }
    }

    pub fn from_points(points: &[Vec3]) -> Result<Self, CoreError> {
        let aabb = Aabb3::from_points(points)?;
        let center = aabb.center();
        let mut max_sq = 0.0_f32;
        for &p in points {
            max_sq = max_sq.max(center.distance_squared(p));
        }
        Ok(Self {
            center,
            radius: max_sq.sqrt(),
        })
    }

    #[inline]
    pub fn contains_point(&self, p: Vec3) -> bool {
        p.is_finite() && self.center.distance_squared(p) <= self.radius * self.radius
    }

    #[inline]
    pub fn intersects_sphere(&self, other: &Self) -> bool {
        let r = self.radius + other.radius;
        self.center.distance_squared(other.center) <= r * r
    }

    #[inline]
    pub fn intersects_aabb(&self, aabb: &Aabb3) -> bool {
        let closest = aabb.closest_point(self.center);
        self.center.distance_squared(closest) <= self.radius * self.radius
    }
}

/// Six frustum planes extracted from a Right-Handed `wgpu` (`z in [0, 1]`) `view_proj` matrix (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frustum3 {
    pub planes: [Vec4; 6],
}

impl Frustum3 {
    pub fn from_view_proj(view_proj: Mat4) -> Result<Self, CoreError> {
        if !view_proj.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        let r0 = view_proj.row(0);
        let r1 = view_proj.row(1);
        let r2 = view_proj.row(2);
        let r3 = view_proj.row(3);
        Ok(Self {
            planes: [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2],
        })
    }

    pub fn intersects_aabb(&self, aabb: &Aabb3) -> bool {
        for p in self.planes {
            let n = p.truncate();
            let len = n.length();
            if len <= MATH_EPSILON {
                continue;
            }
            let p_vert = Vec4::new(
                if p.x >= 0.0 { aabb.max.x } else { aabb.min.x },
                if p.y >= 0.0 { aabb.max.y } else { aabb.min.y },
                if p.z >= 0.0 { aabb.max.z } else { aabb.min.z },
                1.0,
            );
            if p.dot(p_vert) < 0.0 {
                return false;
            }
        }
        true
    }

    pub fn intersects_sphere(&self, sphere: &BoundingSphere) -> bool {
        for p in self.planes {
            let len = p.truncate().length();
            if len <= MATH_EPSILON {
                continue;
            }
            let signed_dist = p.dot(sphere.center.extend(1.0)) / len;
            if signed_dist < -sphere.radius {
                return false;
            }
        }
        true
    }
}

/// Clearance / penetration report between two 3D bounding volumes (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClearanceReport {
    pub overlaps: bool,
    /// Euclidean gap distance (`0.0` when overlapping).
    pub clearance: f32,
    /// Minimum translation penetration depth (`0.0` when separated).
    pub penetration_depth: f32,
    /// Unit vector pointing from `a` toward `b` along minimum separation / penetration axis.
    pub axis: Vec3,
}

/// Exact AABB-to-AABB clearance and penetration depth (`§2.2`).
pub fn aabb_clearance_and_penetration(a: &Aabb3, b: &Aabb3) -> ClearanceReport {
    let gap = Vec3::new(
        (a.min.x - b.max.x).max(b.min.x - a.max.x).max(0.0),
        (a.min.y - b.max.y).max(b.min.y - a.max.y).max(0.0),
        (a.min.z - b.max.z).max(b.min.z - a.max.z).max(0.0),
    );
    let clearance = gap.length();
    if clearance > 0.0 {
        let dir = (b.center() - a.center()).normalize_or_zero();
        return ClearanceReport {
            overlaps: false,
            clearance,
            penetration_depth: 0.0,
            axis: if dir.length_squared() > MATH_EPSILON {
                dir
            } else {
                Vec3::X
            },
        };
    }

    let pen = a.max.min(b.max) - a.min.max(b.min);
    let (min_axis, depth) = if pen.x <= pen.y && pen.x <= pen.z {
        (0, pen.x.max(0.0))
    } else if pen.y <= pen.z {
        (1, pen.y.max(0.0))
    } else {
        (2, pen.z.max(0.0))
    };
    let mut axis = Vec3::ZERO;
    let sign = if b.center()[min_axis] >= a.center()[min_axis] {
        1.0
    } else {
        -1.0
    };
    axis[min_axis] = sign;
    ClearanceReport {
        overlaps: true,
        clearance: 0.0,
        penetration_depth: depth,
        axis,
    }
}

/// Exact 15-axis SAT OBB-to-OBB overlap/penetration check plus Euclidean clearance when separated (`§2.2`).
pub fn obb_clearance_and_penetration(a: &Obb3, b: &Obb3) -> ClearanceReport {
    let axes_a = a.axes();
    let axes_b = b.axes();
    let t = b.center - a.center;

    let mut min_overlap = f32::INFINITY;
    let mut best_axis = Vec3::X;
    let mut separated = false;

    let mut test_axis = |raw_axis: Vec3| {
        let len_sq = raw_axis.length_squared();
        if len_sq <= 1e-10 {
            return;
        }
        let axis = raw_axis / len_sq.sqrt();
        let ra = axes_a[0].dot(axis).abs() * a.half_extents.x
            + axes_a[1].dot(axis).abs() * a.half_extents.y
            + axes_a[2].dot(axis).abs() * a.half_extents.z;
        let rb = axes_b[0].dot(axis).abs() * b.half_extents.x
            + axes_b[1].dot(axis).abs() * b.half_extents.y
            + axes_b[2].dot(axis).abs() * b.half_extents.z;
        let dist = t.dot(axis).abs();
        let overlap = (ra + rb) - dist;
        if overlap < 0.0 {
            separated = true;
        } else if overlap < min_overlap {
            min_overlap = overlap;
            best_axis = if t.dot(axis) >= 0.0 { axis } else { -axis };
        }
    };

    for ax in axes_a {
        test_axis(ax);
    }
    for bx in axes_b {
        test_axis(bx);
    }
    for ax in axes_a {
        for bx in axes_b {
            test_axis(ax.cross(bx));
        }
    }

    if !separated {
        return ClearanceReport {
            overlaps: true,
            clearance: 0.0,
            penetration_depth: min_overlap.max(0.0),
            axis: best_axis,
        };
    }

    // Exact Euclidean closest pair between two separated OBBs:
    // check all 8 vertices of each OBB against the opposite OBB plus all 12x12 edge pairs.
    let corners_of = |obb: &Obb3, axes: [Vec3; 3]| -> [Vec3; 8] {
        let ex = axes[0] * obb.half_extents.x;
        let ey = axes[1] * obb.half_extents.y;
        let ez = axes[2] * obb.half_extents.z;
        [
            obb.center - ex - ey - ez,
            obb.center + ex - ey - ez,
            obb.center - ex + ey - ez,
            obb.center + ex + ey - ez,
            obb.center - ex - ey + ez,
            obb.center + ex - ey + ez,
            obb.center - ex + ey + ez,
            obb.center + ex + ey + ez,
        ]
    };
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];

    let ca = corners_of(a, axes_a);
    let cb = corners_of(b, axes_b);

    let mut best_pa = a.center;
    let mut best_pb = b.center;
    let mut best_dist_sq = f32::INFINITY;

    for &va in &ca {
        let pb = b.closest_point(va);
        let d_sq = va.distance_squared(pb);
        if d_sq < best_dist_sq {
            best_dist_sq = d_sq;
            best_pa = va;
            best_pb = pb;
        }
    }
    for &vb in &cb {
        let pa = a.closest_point(vb);
        let d_sq = pa.distance_squared(vb);
        if d_sq < best_dist_sq {
            best_dist_sq = d_sq;
            best_pa = pa;
            best_pb = vb;
        }
    }
    for &(ea0, ea1) in &EDGES {
        let p1 = ca[ea0];
        let q1 = ca[ea1];
        for &(eb0, eb1) in &EDGES {
            let (pa, pb) = closest_points_segments_3d(p1, q1, cb[eb0], cb[eb1]);
            let d_sq = pa.distance_squared(pb);
            if d_sq < best_dist_sq {
                best_dist_sq = d_sq;
                best_pa = pa;
                best_pb = pb;
            }
        }
    }

    let diff = best_pb - best_pa;
    let clearance = diff.length();
    let axis = if clearance > MATH_EPSILON {
        diff / clearance
    } else {
        (b.center - a.center).normalize_or_zero()
    };
    ClearanceReport {
        overlaps: false,
        clearance,
        penetration_depth: 0.0,
        axis,
    }
}

/// Exact closest points `(c1, c2)` between two 3D line segments `[p1, q1]` and `[p2, q2]`
/// (Christer Ericson, Real-Time Collision Detection §5.1.9).
fn closest_points_segments_3d(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> (Vec3, Vec3) {
    const EPS: f32 = 1e-10;
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);

    let (s, t) = if a <= EPS && e <= EPS {
        (0.0, 0.0)
    } else if a <= EPS {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);
        if e <= EPS {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom.abs() > EPS {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };

    (p1 + d1 * s, p2 + d2 * t)
}

/// Computes the vertical Y translation delta required to rest `object_min_y` on `surface_y + margin`.
#[inline]
pub fn compute_grounded_snap_delta_y(
    object_min_y: f32,
    surface_y: f32,
    margin: f32,
) -> Result<f32, CoreError> {
    ensure_finite_f32(object_min_y)?;
    ensure_finite_f32(surface_y)?;
    ensure_finite_f32(margin)?;
    Ok((surface_y + margin) - object_min_y)
}

/// Result of [`compute_auto_frame_camera`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoFrameCamera {
    pub position: Vec3,
    pub target: Vec3,
    pub distance: f32,
}

/// Computes an optimal camera position/target framing `bounds` given vertical FOV, aspect ratio,
/// and desired screen fill fraction (`0.1..=0.98`).
pub fn compute_auto_frame_camera(
    bounds: &Aabb3,
    view_dir: Vec3,
    fov_y_rad: f32,
    aspect: f32,
    fill_ratio: f32,
) -> Result<AutoFrameCamera, CoreError> {
    ensure_finite_vec3(view_dir)?;
    ensure_finite_f32(fov_y_rad)?;
    ensure_finite_f32(aspect)?;
    ensure_finite_f32(fill_ratio)?;
    if view_dir.length_squared() <= MATH_EPSILON
        || fov_y_rad <= 1e-3
        || fov_y_rad >= std::f32::consts::PI - 1e-3
        || aspect <= 1e-3
    {
        return Err(CoreError::OutOfBounds);
    }

    let dir = view_dir.normalize();
    let sphere = BoundingSphere::from_aabb(bounds);
    let r = sphere.radius.max(0.05);
    let fill = fill_ratio.clamp(0.1, 0.98);
    let half_fov_y = fov_y_rad * 0.5;
    let half_fov_x = (half_fov_y.tan() * aspect).atan();
    let limiting_half_fov = half_fov_y.min(half_fov_x).max(1e-3);
    let distance = (r / (limiting_half_fov.sin() * fill)).max(r * 1.1);
    let target = sphere.center;
    let position = target - dir * distance;

    Ok(AutoFrameCamera {
        position,
        target,
        distance,
    })
}

/// Broad-phase 3D spatial hash grid for fast proximity and AABB queries (`§2.2`).
#[derive(Debug, Clone)]
pub struct SpatialHashGrid3D<T> {
    inv_cell: f32,
    cells: HashMap<(i32, i32, i32), Vec<(Vec3, T)>>,
}

impl<T> SpatialHashGrid3D<T> {
    pub fn new(cell_size: f32) -> Result<Self, CoreError> {
        if !cell_size.is_finite() || cell_size <= MATH_EPSILON {
            return Err(CoreError::OutOfBounds);
        }
        Ok(Self {
            inv_cell: 1.0 / cell_size,
            cells: HashMap::new(),
        })
    }

    #[inline]
    fn cell_key(&self, p: Vec3) -> (i32, i32, i32) {
        (
            (p.x * self.inv_cell).floor() as i32,
            (p.y * self.inv_cell).floor() as i32,
            (p.z * self.inv_cell).floor() as i32,
        )
    }

    pub fn insert_point(&mut self, pos: Vec3, item: T) -> Result<(), CoreError> {
        ensure_finite_vec3(pos)?;
        let key = self.cell_key(pos);
        self.cells.entry(key).or_default().push((pos, item));
        Ok(())
    }

    pub fn query_radius(&self, center: Vec3, radius: f32) -> Vec<&T> {
        if !center.is_finite() || !radius.is_finite() || radius < 0.0 || self.cells.is_empty() {
            return Vec::new();
        }
        let r_sq = radius * radius;
        let mut out = Vec::new();
        let min_p = center - Vec3::splat(radius);
        let max_p = center + Vec3::splat(radius);
        if !min_p.is_finite() || !max_p.is_finite() {
            for bucket in self.cells.values() {
                for (pos, item) in bucket {
                    if pos.distance_squared(center) <= r_sq {
                        out.push(item);
                    }
                }
            }
            return out;
        }
        let min_c = self.cell_key(min_p);
        let max_c = self.cell_key(max_p);
        let dx = (max_c.0 as i64 - min_c.0 as i64 + 1).max(0) as u64;
        let dy = (max_c.1 as i64 - min_c.1 as i64 + 1).max(0) as u64;
        let dz = (max_c.2 as i64 - min_c.2 as i64 + 1).max(0) as u64;
        let span_cells = dx.saturating_mul(dy).saturating_mul(dz);
        if span_cells > (self.cells.len() as u64).max(64) {
            for bucket in self.cells.values() {
                for (pos, item) in bucket {
                    if pos.distance_squared(center) <= r_sq {
                        out.push(item);
                    }
                }
            }
            return out;
        }
        for z in min_c.2..=max_c.2 {
            for y in min_c.1..=max_c.1 {
                for x in min_c.0..=max_c.0 {
                    if let Some(bucket) = self.cells.get(&(x, y, z)) {
                        for (pos, item) in bucket {
                            if pos.distance_squared(center) <= r_sq {
                                out.push(item);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    pub fn query_aabb(&self, bounds: &Aabb3) -> Vec<&T> {
        if self.cells.is_empty() {
            return Vec::new();
        }
        let min_c = self.cell_key(bounds.min);
        let max_c = self.cell_key(bounds.max);
        let dx = (max_c.0 as i64 - min_c.0 as i64 + 1).max(0) as u64;
        let dy = (max_c.1 as i64 - min_c.1 as i64 + 1).max(0) as u64;
        let dz = (max_c.2 as i64 - min_c.2 as i64 + 1).max(0) as u64;
        let span_cells = dx.saturating_mul(dy).saturating_mul(dz);
        let mut out = Vec::new();
        if span_cells > (self.cells.len() as u64).max(64) {
            for bucket in self.cells.values() {
                for (pos, item) in bucket {
                    if bounds.contains_point(*pos) {
                        out.push(item);
                    }
                }
            }
            return out;
        }
        for z in min_c.2..=max_c.2 {
            for y in min_c.1..=max_c.1 {
                for x in min_c.0..=max_c.0 {
                    if let Some(bucket) = self.cells.get(&(x, y, z)) {
                        for (pos, item) in bucket {
                            if bounds.contains_point(*pos) {
                                out.push(item);
                            }
                        }
                    }
                }
            }
        }
        out
    }
}

/// 3D Euclidean distance (`§2.2`).
#[inline]
pub fn distance_3d(a: Vec3, b: Vec3) -> f32 {
    a.distance(b)
}

/// 3D squared Euclidean distance (`§2.2`).
#[inline]
pub fn distance_squared_3d(a: Vec3, b: Vec3) -> f32 {
    a.distance_squared(b)
}

/// 2D ground-plane XZ distance (`§2.2`).
#[inline]
pub fn distance_xz(a: Vec3, b: Vec3) -> f32 {
    Vec2::new(a.x, a.z).distance(Vec2::new(b.x, b.z))
}

/// 3D Manhattan / grid distance (`§2.2`).
#[inline]
pub fn manhattan_3d(a: [i32; 3], b: [i32; 3]) -> u32 {
    a[0].abs_diff(b[0]) + a[1].abs_diff(b[1]) + a[2].abs_diff(b[2])
}

/// 2D Manhattan / grid distance (`§2.2`).
#[inline]
pub fn manhattan_2d(a: [i32; 2], b: [i32; 2]) -> u32 {
    a[0].abs_diff(b[0]) + a[1].abs_diff(b[1])
}

/// Global 2D area density `rho_2D = count / area` (`§2.2`).
#[inline]
pub fn density_2d(count: usize, area: f32) -> f32 {
    if !area.is_finite() || area <= MATH_EPSILON {
        return 0.0;
    }
    count as f32 / area
}

/// Global 3D volume density `rho_3D = count / volume` (`§2.2`).
#[inline]
pub fn density_3d(count: usize, volume: f32) -> f32 {
    if !volume.is_finite() || volume <= MATH_EPSILON {
        return 0.0;
    }
    count as f32 / volume
}

/// Recommended Poisson-disk minimum spacing from target 2D density: `r_min ~ sqrt(0.65 / rho_2D)`.
#[inline]
pub fn poisson_min_spacing_from_density_2d(rho_2d: f32) -> f32 {
    if !rho_2d.is_finite() || rho_2d <= MATH_EPSILON {
        return 0.0;
    }
    (0.65 / rho_2d).sqrt()
}

/// Local 2D neighborhood density `count / (PI * R^2)` (`§2.2`).
pub fn local_neighborhood_density_2d(points: &[Vec2], center: Vec2, radius: f32) -> f32 {
    if !center.is_finite() || !radius.is_finite() || radius <= MATH_EPSILON {
        return 0.0;
    }
    let r_sq = radius * radius;
    let count = points
        .iter()
        .filter(|p| p.is_finite() && p.distance_squared(center) <= r_sq)
        .count();
    count as f32 / (std::f32::consts::PI * r_sq)
}

/// Local 3D neighborhood density `count / ((4/3) * PI * R^3)` (`§2.2`).
pub fn local_neighborhood_density_3d(points: &[Vec3], center: Vec3, radius: f32) -> f32 {
    if !center.is_finite() || !radius.is_finite() || radius <= MATH_EPSILON {
        return 0.0;
    }
    let r_sq = radius * radius;
    let count = points
        .iter()
        .filter(|p| p.is_finite() && p.distance_squared(center) <= r_sq)
        .count();
    let vol = (4.0 / 3.0) * std::f32::consts::PI * radius * radius * radius;
    count as f32 / vol
}

/// Geometry polygon density `rho_poly = triangle_count / surface_area` (`§2.2`).
#[inline]
pub fn poly_density(triangle_count: usize, surface_area: f32) -> f32 {
    if !surface_area.is_finite() || surface_area <= MATH_EPSILON {
        return 0.0;
    }
    triangle_count as f32 / surface_area
}

/// Voxel occupancy ratio `phi_voxel = filled / (W * H * D)` (`§2.2`).
#[inline]
pub fn voxel_occupancy_ratio(filled_voxels: usize, dims: [u32; 3]) -> f32 {
    let total = (dims[0] as u64)
        .saturating_mul(dims[1] as u64)
        .saturating_mul(dims[2] as u64);
    if total == 0 {
        return 0.0;
    }
    (filled_voxels as f64 / total as f64) as f32
}

/// Footprint coverage ratio XZ (`union_area(footprints) / region_area`, deduplicating overlaps) (`§2.2`).
pub fn footprint_coverage_ratio_xz(footprints: &[Aabb2], region_area: f32) -> f32 {
    if !region_area.is_finite() || region_area <= MATH_EPSILON || footprints.is_empty() {
        return 0.0;
    }
    let valid: Vec<Aabb2> = footprints
        .iter()
        .copied()
        .filter(|b| {
            b.min.is_finite() && b.max.is_finite() && b.max.x > b.min.x && b.max.y > b.min.y
        })
        .collect();
    if valid.is_empty() {
        return 0.0;
    }
    let mut xs: Vec<f32> = Vec::with_capacity(valid.len() * 2);
    for b in &valid {
        xs.push(b.min.x);
        xs.push(b.max.x);
    }
    xs.sort_by(f32::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() <= MATH_EPSILON);

    let mut union_area = 0.0_f32;
    let mut intervals: Vec<(f32, f32)> = Vec::new();
    for pair in xs.windows(2) {
        let x0 = pair[0];
        let x1 = pair[1];
        let dx = x1 - x0;
        if dx <= MATH_EPSILON {
            continue;
        }
        let x_mid = 0.5 * (x0 + x1);
        intervals.clear();
        for b in &valid {
            if b.min.x <= x_mid && b.max.x >= x_mid {
                intervals.push((b.min.y, b.max.y));
            }
        }
        if intervals.is_empty() {
            continue;
        }
        intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
        let mut cur_lo = intervals[0].0;
        let mut cur_hi = intervals[0].1;
        let mut covered_y = 0.0_f32;
        for &(lo, hi) in intervals.iter().skip(1) {
            if lo <= cur_hi {
                cur_hi = cur_hi.max(hi);
            } else {
                covered_y += cur_hi - cur_lo;
                cur_lo = lo;
                cur_hi = hi;
            }
        }
        covered_y += cur_hi - cur_lo;
        union_area += dx * covered_y;
    }
    union_area / region_area
}

/// Spatial pattern classification derived from Nearest-Neighbor Index `R_NN` (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialDistributionClass {
    Clustered,
    Random,
    Uniform,
}

/// Clark-Evans Nearest-Neighbor Index report (`R_NN = d_obs / (0.5 / sqrt(rho_2D))`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NearestNeighborReport {
    pub r_nn: f32,
    pub mean_observed_nn: f32,
    pub expected_random_nn: f32,
    pub rho_2d: f32,
    pub classification: SpatialDistributionClass,
}

/// Computes the 2D Nearest-Neighbor Index `R_NN` for `>= 2` points inside `region_area` (`§2.2`).
pub fn nearest_neighbor_index_2d(
    points: &[Vec2],
    region_area: f32,
) -> Option<NearestNeighborReport> {
    if points.len() < 2
        || !region_area.is_finite()
        || region_area <= MATH_EPSILON
        || points.iter().any(|p| !p.is_finite())
    {
        return None;
    }
    let rho_2d = density_2d(points.len(), region_area);
    if rho_2d <= MATH_EPSILON {
        return None;
    }
    let mut sum_nn = 0.0_f32;
    for (i, &p) in points.iter().enumerate() {
        let mut best_sq = f32::INFINITY;
        for (j, &q) in points.iter().enumerate() {
            if i != j {
                best_sq = best_sq.min(p.distance_squared(q));
            }
        }
        sum_nn += best_sq.sqrt();
    }
    let mean_observed_nn = sum_nn / points.len() as f32;
    let expected_random_nn = 0.5 / rho_2d.sqrt();
    let r_nn = mean_observed_nn / expected_random_nn.max(MATH_EPSILON);
    let classification = if r_nn < 0.85 {
        SpatialDistributionClass::Clustered
    } else if r_nn <= 1.15 {
        SpatialDistributionClass::Random
    } else {
        SpatialDistributionClass::Uniform
    };
    Some(NearestNeighborReport {
        r_nn,
        mean_observed_nn,
        expected_random_nn,
        rho_2d,
        classification,
    })
}

/// Signed mesh volume, surface area, center of mass, and inverted-winding diagnostic (`§2.2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeshVolumeReport {
    pub signed_volume: f32,
    pub abs_volume: f32,
    pub surface_area: f32,
    pub center_of_mass: Vec3,
    pub has_inverted_winding: bool,
}

/// Computes `V = (1/6) sum v0 . (v1 x v2)`, surface area, and volume-weighted center of mass (`§2.2`).
pub fn signed_mesh_volume_and_com(
    vertices: &[Vec3],
    triangles: &[[usize; 3]],
) -> Result<MeshVolumeReport, CoreError> {
    if vertices.is_empty() || triangles.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let mut signed_vol6 = 0.0_f64;
    let mut com_accum = [0.0_f64; 3];
    let mut area_sum = 0.0_f64;

    for &[i0, i1, i2] in triangles {
        let (Some(&v0), Some(&v1), Some(&v2)) =
            (vertices.get(i0), vertices.get(i1), vertices.get(i2))
        else {
            return Err(CoreError::OutOfBounds);
        };
        if !v0.is_finite() || !v1.is_finite() || !v2.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        let cross = (v1 - v0).cross(v2 - v0);
        area_sum += 0.5 * (cross.length() as f64);

        let v0d = [v0.x as f64, v0.y as f64, v0.z as f64];
        let v1d = [v1.x as f64, v1.y as f64, v1.z as f64];
        let v2d = [v2.x as f64, v2.y as f64, v2.z as f64];
        let cx = v1d[1] * v2d[2] - v1d[2] * v2d[1];
        let cy = v1d[2] * v2d[0] - v1d[0] * v2d[2];
        let cz = v1d[0] * v2d[1] - v1d[1] * v2d[0];
        let tet_vol6 = v0d[0] * cx + v0d[1] * cy + v0d[2] * cz;
        signed_vol6 += tet_vol6;
        com_accum[0] += tet_vol6 * (v0d[0] + v1d[0] + v2d[0]);
        com_accum[1] += tet_vol6 * (v0d[1] + v1d[1] + v2d[1]);
        com_accum[2] += tet_vol6 * (v0d[2] + v1d[2] + v2d[2]);
    }

    let signed_volume = (signed_vol6 / 6.0) as f32;
    let center_of_mass = if signed_vol6.abs() > 1e-12 {
        let denom = 4.0 * signed_vol6;
        Vec3::new(
            (com_accum[0] / denom) as f32,
            (com_accum[1] / denom) as f32,
            (com_accum[2] / denom) as f32,
        )
    } else {
        let sum: Vec3 = vertices.iter().copied().sum();
        sum / vertices.len() as f32
    };

    Ok(MeshVolumeReport {
        signed_volume,
        abs_volume: signed_volume.abs(),
        surface_area: area_sum as f32,
        center_of_mass,
        has_inverted_winding: signed_volume < -MATH_EPSILON,
    })
}

/// Approximate screen-space vertical projected radius ratio `r_bound / (d_cam * tan(fov_y / 2))` (`§2.2`).
#[inline]
pub fn screen_projected_coverage(bound_radius: f32, camera_distance: f32, fov_y_rad: f32) -> f32 {
    if !bound_radius.is_finite()
        || !camera_distance.is_finite()
        || !fov_y_rad.is_finite()
        || bound_radius <= 0.0
        || fov_y_rad <= 1e-4
    {
        return 0.0;
    }
    let half_tan = (fov_y_rad * 0.5).tan().max(1e-4);
    let d = camera_distance.max(bound_radius * 0.1).max(1e-4);
    (bound_radius / (d * half_tan)).clamp(0.0, 4.0)
}

/// Selects LOD index (`0` = highest detail) from `coverage` against descending min-coverage thresholds.
pub fn select_lod_by_coverage(coverage: f32, min_coverage_per_lod_desc: &[f32]) -> usize {
    for (lod, &threshold) in min_coverage_per_lod_desc.iter().enumerate() {
        if coverage >= threshold {
            return lod;
        }
    }
    min_coverage_per_lod_desc.len()
}

/// Returns `true` if two axis-aligned bounding boxes `(a_min, a_max)` and `(b_min, b_max)` overlap.
#[inline]
pub fn aabbs_overlap(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> bool {
    a_min.x <= b_max.x
        && a_max.x >= b_min.x
        && a_min.y <= b_max.y
        && a_max.y >= b_min.y
        && a_min.z <= b_max.z
        && a_max.z >= b_min.z
}

/// Transforms a local-space AABB `(min, max)` by `mat`, returning `None` if any corner is non-finite.
pub fn transform_aabb_finite(mat: Mat4, min: Vec3, max: Vec3) -> Option<(Vec3, Vec3)> {
    let mut wmin = Vec3::splat(f32::INFINITY);
    let mut wmax = Vec3::splat(f32::NEG_INFINITY);
    for dx in [min.x, max.x] {
        for dy in [min.y, max.y] {
            for dz in [min.z, max.z] {
                let p = mat.transform_point3(Vec3::new(dx, dy, dz));
                if !p.is_finite() {
                    return None;
                }
                wmin = wmin.min(p);
                wmax = wmax.max(p);
            }
        }
    }
    (wmin.is_finite() && wmax.is_finite()).then_some((wmin, wmax))
}
