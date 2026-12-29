//! Exact closest-point, triangle-triangle distance, solid-angle winding number,
//! and signed-distance kernels for points and meshes (`SG1`, Issue #13).

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{FaceId, VertexId};

use super::super::nano::{ensure_finite_vec3, DET_EPSILON, MATH_EPSILON};
use super::{SpatialMesh, SpatialTriangle};

const TOUCH_EPS: f32 = 1e-4;
const TOUCH_EPS_SQ: f32 = TOUCH_EPS * TOUCH_EPS;
const SEGMENT_EPS: f32 = 1e-10;
const GJK_MAX_ITER: usize = 48;
const EPA_MAX_ITER: usize = 64;
const EPA_TOLERANCE: f32 = 1e-6;
const MAX_CONVEX_UNIQUE_PLANES: usize = 256;

/// Nearest Voronoi feature on a triangle for a closest-point query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriangleFeature {
    Vertex0,
    Vertex1,
    Vertex2,
    Edge01,
    Edge12,
    Edge20,
    Interior,
}

/// Detailed closest-point result on a single 3D triangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TriangleClosestPoint {
    pub point: Vec3,
    pub barycentric: [f32; 3],
    pub feature: TriangleFeature,
    pub distance_sq: f32,
}

/// Exact closest pair (or intersection point) between two 3D triangles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrianglePairClosest {
    pub point_a: Vec3,
    pub point_b: Vec3,
    pub barycentric_a: [f32; 3],
    pub barycentric_b: [f32; 3],
    pub distance_sq: f32,
    pub intersects: bool,
}

/// Spatial contact classification derived from signed distance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialRelation {
    Separated,
    Touching,
    Penetrating,
}

/// Exact point-to-mesh distance & signed-distance report.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PointMeshDistanceReport {
    pub distance: f32,
    /// `> 0.0` outside, `0.0` on surface, `< 0.0` inside a closed manifold mesh.
    pub signed_distance: f32,
    pub is_inside: bool,
    pub query_point: Vec3,
    pub closest_point: Vec3,
    /// Axis-wise vector `closest_point - query_point`.
    pub delta: Vec3,
    pub face_id: FaceId,
    pub vertex_id: VertexId,
    pub normal: Vec3,
}

/// Exact mesh-to-mesh closest-points & signed-distance report.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeshDistanceReport {
    /// Non-negative Euclidean surface distance (`0.0` when touching or penetrating).
    pub distance: f32,
    /// Signed distance: `> 0.0` gap, `0.0` flush touch, `< 0.0` penetration depth.
    pub signed_distance: f32,
    pub relation: SpatialRelation,
    pub closest_point_a: Vec3,
    pub closest_point_b: Vec3,
    /// Axis-wise delta `closest_point_b - closest_point_a`.
    pub delta: Vec3,
    pub face_id_a: FaceId,
    pub face_id_b: FaceId,
    pub vertex_id_a: VertexId,
    pub vertex_id_b: VertexId,
    pub normal_a: Vec3,
    pub normal_b: Vec3,
}

/// Exact closest point on triangle `(a, b, c)` to query `p` (Ericson, RTCD §5.1.5).
pub fn closest_point_on_triangle_detailed(
    p: Vec3,
    a: Vec3,
    b: Vec3,
    c: Vec3,
) -> TriangleClosestPoint {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;

    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return TriangleClosestPoint {
            point: a,
            barycentric: [1.0, 0.0, 0.0],
            feature: TriangleFeature::Vertex0,
            distance_sq: p.distance_squared(a),
        };
    }

    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return TriangleClosestPoint {
            point: b,
            barycentric: [0.0, 1.0, 0.0],
            feature: TriangleFeature::Vertex1,
            distance_sq: p.distance_squared(b),
        };
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = (d1 / (d1 - d3).max(SEGMENT_EPS)).clamp(0.0, 1.0);
        let pt = a + ab * v;
        return TriangleClosestPoint {
            point: pt,
            barycentric: [1.0 - v, v, 0.0],
            feature: TriangleFeature::Edge01,
            distance_sq: p.distance_squared(pt),
        };
    }

    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return TriangleClosestPoint {
            point: c,
            barycentric: [0.0, 0.0, 1.0],
            feature: TriangleFeature::Vertex2,
            distance_sq: p.distance_squared(c),
        };
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = (d2 / (d2 - d6).max(SEGMENT_EPS)).clamp(0.0, 1.0);
        let pt = a + ac * w;
        return TriangleClosestPoint {
            point: pt,
            barycentric: [1.0 - w, 0.0, w],
            feature: TriangleFeature::Edge20,
            distance_sq: p.distance_squared(pt),
        };
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = ((d4 - d3) / ((d4 - d3) + (d5 - d6)).max(SEGMENT_EPS)).clamp(0.0, 1.0);
        let pt = b + (c - b) * w;
        return TriangleClosestPoint {
            point: pt,
            barycentric: [0.0, 1.0 - w, w],
            feature: TriangleFeature::Edge12,
            distance_sq: p.distance_squared(pt),
        };
    }

    let denom = 1.0 / (va + vb + vc).max(SEGMENT_EPS);
    let v = (vb * denom).clamp(0.0, 1.0);
    let w = (vc * denom).clamp(0.0, 1.0);
    let u = (1.0 - v - w).max(0.0);
    let pt = a + ab * v + ac * w;
    TriangleClosestPoint {
        point: pt,
        barycentric: [u, v, w],
        feature: TriangleFeature::Interior,
        distance_sq: p.distance_squared(pt),
    }
}

/// Exact closest points `(c1, c2, s, t, dist_sq)` between 3D line segments `[p1, q1]` and `[p2, q2]`
/// (Ericson, RTCD §5.1.9).
pub fn closest_points_segments_3d(
    p1: Vec3,
    q1: Vec3,
    p2: Vec3,
    q2: Vec3,
) -> (Vec3, Vec3, f32, f32, f32) {
    let d1 = q1 - p1;
    let d2 = q2 - p2;
    let r = p1 - p2;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);

    let (s, t) = if a <= SEGMENT_EPS && e <= SEGMENT_EPS {
        (0.0, 0.0)
    } else if a <= SEGMENT_EPS {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);
        if e <= SEGMENT_EPS {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom.abs() > SEGMENT_EPS {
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

    let c1 = p1 + d1 * s;
    let c2 = p2 + d2 * t;
    (c1, c2, s, t, c1.distance_squared(c2))
}

/// Computes exact closest points (and detects intersection) between two 3D triangles `a` and `b`.
pub fn closest_points_triangles_3d(a: [Vec3; 3], b: [Vec3; 3]) -> TrianglePairClosest {
    // 1. Check edge-piercing intersections (edges of A against triangle B, and B against A).
    const EDGES: [(usize, usize); 3] = [(0, 1), (1, 2), (2, 0)];
    for &(i0, i1) in &EDGES {
        if let Some((pt, t, bary_b)) = segment_intersects_triangle_3d(a[i0], a[i1], b) {
            let mut bary_a = [0.0_f32; 3];
            bary_a[i0] = 1.0 - t;
            bary_a[i1] = t;
            return TrianglePairClosest {
                point_a: pt,
                point_b: pt,
                barycentric_a: bary_a,
                barycentric_b: bary_b,
                distance_sq: 0.0,
                intersects: true,
            };
        }
    }
    for &(i0, i1) in &EDGES {
        if let Some((pt, t, bary_a)) = segment_intersects_triangle_3d(b[i0], b[i1], a) {
            let mut bary_b = [0.0_f32; 3];
            bary_b[i0] = 1.0 - t;
            bary_b[i1] = t;
            return TrianglePairClosest {
                point_a: pt,
                point_b: pt,
                barycentric_a: bary_a,
                barycentric_b: bary_b,
                distance_sq: 0.0,
                intersects: true,
            };
        }
    }

    // 2. Non-piercing minimum distance between two convex triangles is attained on either:
    //    - one of the 9 edge-edge pairs, or
    //    - one of the 6 vertex-triangle projections (also handles coplanar overlaps with dist_sq == 0).
    let mut best = TrianglePairClosest {
        point_a: a[0],
        point_b: b[0],
        barycentric_a: [1.0, 0.0, 0.0],
        barycentric_b: [1.0, 0.0, 0.0],
        distance_sq: f32::INFINITY,
        intersects: false,
    };

    for &(ia0, ia1) in &EDGES {
        for &(ib0, ib1) in &EDGES {
            let (pa, pb, s, t, d_sq) = closest_points_segments_3d(a[ia0], a[ia1], b[ib0], b[ib1]);
            if d_sq < best.distance_sq {
                let mut bary_a = [0.0_f32; 3];
                bary_a[ia0] = 1.0 - s;
                bary_a[ia1] = s;
                let mut bary_b = [0.0_f32; 3];
                bary_b[ib0] = 1.0 - t;
                bary_b[ib1] = t;
                best = TrianglePairClosest {
                    point_a: pa,
                    point_b: pb,
                    barycentric_a: bary_a,
                    barycentric_b: bary_b,
                    distance_sq: d_sq,
                    intersects: d_sq <= 1e-10,
                };
            }
        }
    }

    for (i, &va) in a.iter().enumerate() {
        let cp = closest_point_on_triangle_detailed(va, b[0], b[1], b[2]);
        if cp.distance_sq < best.distance_sq {
            let mut bary_a = [0.0_f32; 3];
            bary_a[i] = 1.0;
            best = TrianglePairClosest {
                point_a: va,
                point_b: cp.point,
                barycentric_a: bary_a,
                barycentric_b: cp.barycentric,
                distance_sq: cp.distance_sq,
                intersects: cp.distance_sq <= 1e-10,
            };
        }
    }

    for (i, &vb) in b.iter().enumerate() {
        let cp = closest_point_on_triangle_detailed(vb, a[0], a[1], a[2]);
        if cp.distance_sq < best.distance_sq {
            let mut bary_b = [0.0_f32; 3];
            bary_b[i] = 1.0;
            best = TrianglePairClosest {
                point_a: cp.point,
                point_b: vb,
                barycentric_a: cp.barycentric,
                barycentric_b: bary_b,
                distance_sq: cp.distance_sq,
                intersects: cp.distance_sq <= 1e-10,
            };
        }
    }

    best
}

/// Computes the Generalized Winding Number of `mesh` at `query` using the exact
/// Van Oosterom & Strackee (1983) solid angle formula in `f64`.
///
/// For a closed outward-CCW mesh: `~ +1.0` inside, `~ 0.0` outside, `~ 0.5` on surface.
pub fn winding_number_mesh(mesh: &SpatialMesh, query: Vec3) -> Result<f32, CoreError> {
    let p = ensure_finite_vec3(query)?;
    let aabb = mesh.aabb();
    let pad = Vec3::splat(1e-4);
    if p.x < aabb.min.x - pad.x
        || p.x > aabb.max.x + pad.x
        || p.y < aabb.min.y - pad.y
        || p.y > aabb.max.y + pad.y
        || p.z < aabb.min.z - pad.z
        || p.z > aabb.max.z + pad.z
    {
        return Ok(0.0);
    }

    let px = p.x as f64;
    let py = p.y as f64;
    let pz = p.z as f64;
    let mut omega_sum = 0.0_f64;

    for tri in mesh.triangles() {
        let Some([v0, v1, v2]) = mesh.triangle_positions(tri) else {
            return Err(CoreError::OutOfBounds);
        };
        let a = [v0.x as f64 - px, v0.y as f64 - py, v0.z as f64 - pz];
        let b = [v1.x as f64 - px, v1.y as f64 - py, v1.z as f64 - pz];
        let c = [v2.x as f64 - px, v2.y as f64 - py, v2.z as f64 - pz];

        let la = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        let lb = (b[0] * b[0] + b[1] * b[1] + b[2] * b[2]).sqrt();
        let lc = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        if la <= 1e-12 || lb <= 1e-12 || lc <= 1e-12 {
            continue;
        }

        let bc_x = b[1] * c[2] - b[2] * c[1];
        let bc_y = b[2] * c[0] - b[0] * c[2];
        let bc_z = b[0] * c[1] - b[1] * c[0];
        let det = a[0] * bc_x + a[1] * bc_y + a[2] * bc_z;

        let ab = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let bc = b[0] * c[0] + b[1] * c[1] + b[2] * c[2];
        let ca = c[0] * a[0] + c[1] * a[1] + c[2] * a[2];

        let denom = la * lb * lc + ab * lc + bc * la + ca * lb;
        omega_sum += 2.0 * det.atan2(denom);
    }

    Ok((omega_sum / (4.0 * std::f64::consts::PI)) as f32)
}

/// Returns `true` when `query` lies strictly inside a closed manifold `mesh`.
pub fn point_in_closed_mesh(mesh: &SpatialMesh, query: Vec3) -> Result<bool, CoreError> {
    ensure_finite_vec3(query)?;
    if !mesh.is_closed_manifold() {
        return Ok(false);
    }
    let w = winding_number_mesh(mesh, query)?;
    Ok(w.abs() > 0.5)
}

/// Measures exact Euclidean distance, signed distance, closest point, `FaceId`, `VertexId`,
/// surface normal, and axis delta from `query` to `mesh` using BVH branch-and-bound pruning.
pub fn measure_point_to_mesh_distance(
    query: Vec3,
    mesh: &SpatialMesh,
) -> Result<PointMeshDistanceReport, CoreError> {
    let q = ensure_finite_vec3(query)?;
    let hit = bvh_closest_point_on_mesh(q, mesh)?;
    let distance = hit.distance_sq.max(0.0).sqrt();

    let (is_inside, signed_distance) = if distance <= TOUCH_EPS {
        (false, 0.0)
    } else if mesh.is_closed_manifold() && point_in_closed_mesh(mesh, q)? {
        (true, -distance)
    } else {
        (false, distance)
    };

    Ok(PointMeshDistanceReport {
        distance,
        signed_distance,
        is_inside,
        query_point: q,
        closest_point: hit.point,
        delta: hit.point - q,
        face_id: hit.face_id,
        vertex_id: hit.vertex_id,
        normal: hit.normal,
    })
}

/// Measures exact closest points, Euclidean distance, and `signed_distance` (`> 0` gap,
/// `0` flush touch, `< 0` penetration depth) between two world-space meshes `mesh_a` and `mesh_b`.
pub fn measure_mesh_distance(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
) -> Result<MeshDistanceReport, CoreError> {
    let pair = dual_bvh_closest_triangles(mesh_a, mesh_b)?;
    let raw_dist = pair.distance_sq.max(0.0).sqrt();
    let closed_a = mesh_a.is_closed_manifold();
    let closed_b = mesh_b.is_closed_manifold();

    // Case 1: Separated surfaces (no triangle intersection and gap > TOUCH_EPS).
    // Verify neither closed solid completely encloses the other.
    if !pair.intersects && raw_dist > TOUCH_EPS {
        let a_in_b = closed_b
            && mesh_a
                .vertices()
                .first()
                .is_some_and(|&v| point_in_closed_mesh(mesh_b, v).unwrap_or(false));
        let b_in_a = closed_a
            && mesh_b
                .vertices()
                .first()
                .is_some_and(|&v| point_in_closed_mesh(mesh_a, v).unwrap_or(false));

        if !a_in_b && !b_in_a {
            return Ok(MeshDistanceReport {
                distance: raw_dist,
                signed_distance: raw_dist,
                relation: SpatialRelation::Separated,
                closest_point_a: pair.point_a,
                closest_point_b: pair.point_b,
                delta: pair.point_b - pair.point_a,
                face_id_a: pair.face_id_a,
                face_id_b: pair.face_id_b,
                vertex_id_a: pair.vertex_id_a,
                vertex_id_b: pair.vertex_id_b,
                normal_a: pair.normal_a,
                normal_b: pair.normal_b,
            });
        }
    }

    // Case 2 vs 3: Distinguish flush surface touch (`signed_distance == 0.0`) from true
    // volumetric penetration (`signed_distance < 0.0`).
    let interior_depth_a_in_b = if closed_b {
        deepest_interior_sample_depth(mesh_a, mesh_b)?
    } else {
        0.0
    };
    let interior_depth_b_in_a = if closed_a {
        deepest_interior_sample_depth(mesh_b, mesh_a)?
    } else {
        0.0
    };
    let max_interior_depth = interior_depth_a_in_b.max(interior_depth_b_in_a);
    let transverse_depth = if max_interior_depth <= TOUCH_EPS {
        transverse_piercing_depth(mesh_a, mesh_b)
    } else {
        0.0
    };

    if max_interior_depth <= TOUCH_EPS && transverse_depth <= TOUCH_EPS {
        return Ok(MeshDistanceReport {
            distance: 0.0,
            signed_distance: 0.0,
            relation: SpatialRelation::Touching,
            closest_point_a: pair.point_a,
            closest_point_b: pair.point_b,
            delta: pair.point_b - pair.point_a,
            face_id_a: pair.face_id_a,
            face_id_b: pair.face_id_b,
            vertex_id_a: pair.vertex_id_a,
            vertex_id_b: pair.vertex_id_b,
            normal_a: pair.normal_a,
            normal_b: pair.normal_b,
        });
    }

    // True penetration: for convex pairs, exact 3D GJK/EPA computes exact Minkowski penetration depth;
    // for non-convex pairs, fall back to the deepest interior / transverse surface depth.
    let mut penetration_depth = max_interior_depth.max(transverse_depth);
    let mut point_a = pair.point_a;
    let mut point_b = pair.point_b;
    let mut normal_a = pair.normal_a;
    let mut normal_b = pair.normal_b;

    if closed_a && closed_b && is_mesh_convex(mesh_a) && is_mesh_convex(mesh_b) {
        if let Some(epa) = convex_gjk_epa_penetration(mesh_a.vertices(), mesh_b.vertices()) {
            if epa.depth > TOUCH_EPS {
                penetration_depth = epa.depth;
                point_a = epa.witness_a;
                point_b = epa.witness_b;
                normal_a = epa.normal_a_to_b;
                normal_b = -epa.normal_a_to_b;
            }
        }
    }

    Ok(MeshDistanceReport {
        distance: 0.0,
        signed_distance: -penetration_depth,
        relation: SpatialRelation::Penetrating,
        closest_point_a: point_a,
        closest_point_b: point_b,
        delta: point_b - point_a,
        face_id_a: pair.face_id_a,
        face_id_b: pair.face_id_b,
        vertex_id_a: pair.vertex_id_a,
        vertex_id_b: pair.vertex_id_b,
        normal_a,
        normal_b,
    })
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PointHit {
    pub(crate) point: Vec3,
    pub(crate) distance_sq: f32,
    pub(crate) face_id: FaceId,
    pub(crate) vertex_id: VertexId,
    pub(crate) normal: Vec3,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct MeshPairHit {
    pub(crate) point_a: Vec3,
    pub(crate) point_b: Vec3,
    pub(crate) distance_sq: f32,
    pub(crate) intersects: bool,
    pub(crate) face_id_a: FaceId,
    pub(crate) face_id_b: FaceId,
    pub(crate) vertex_id_a: VertexId,
    pub(crate) vertex_id_b: VertexId,
    pub(crate) normal_a: Vec3,
    pub(crate) normal_b: Vec3,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct BvhPairEntry {
    dist_sq_bits: u32,
    node_a: u32,
    node_b: u32,
}

impl Ord for BvhPairEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse ordering so BinaryHeap behaves as a deterministic min-heap.
        other
            .dist_sq_bits
            .cmp(&self.dist_sq_bits)
            .then_with(|| other.node_a.cmp(&self.node_a))
            .then_with(|| other.node_b.cmp(&self.node_b))
    }
}

impl PartialOrd for BvhPairEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
fn nearest_vertex_id(tri: &SpatialTriangle, bary: [f32; 3]) -> VertexId {
    let mut best_idx = 0usize;
    let mut best_w = bary[0];
    if bary[1] > best_w {
        best_w = bary[1];
        best_idx = 1;
    }
    if bary[2] > best_w {
        best_idx = 2;
    }
    VertexId(tri.vertices[best_idx])
}

#[inline]
fn point_aabb_dist_sq(p: Vec3, bmin: Vec3, bmax: Vec3) -> f32 {
    let clamped = p.clamp(bmin, bmax);
    p.distance_squared(clamped)
}

#[inline]
pub(crate) fn aabb_aabb_dist_sq(a_min: Vec3, a_max: Vec3, b_min: Vec3, b_max: Vec3) -> f32 {
    let dx = (a_min.x - b_max.x).max(b_min.x - a_max.x).max(0.0);
    let dy = (a_min.y - b_max.y).max(b_min.y - a_max.y).max(0.0);
    let dz = (a_min.z - b_max.z).max(b_min.z - a_max.z).max(0.0);
    dx * dx + dy * dy + dz * dz
}

pub(crate) fn bvh_closest_point_on_mesh(
    query: Vec3,
    mesh: &SpatialMesh,
) -> Result<PointHit, CoreError> {
    let nodes = mesh.bvh_nodes();
    let tris = mesh.triangles();
    let Some(root) = nodes.first() else {
        return Err(CoreError::InvalidGeometry {
            operation: "measure_point_to_mesh_distance".into(),
            reason: "mesh BVH is empty".into(),
        });
    };

    let mut stack = [(0u32, 0.0_f32); 64];
    let mut sp = 1usize;
    stack[0] = (0, point_aabb_dist_sq(query, root.aabb_min, root.aabb_max));

    let mut best: Option<PointHit> = None;
    let mut best_dist_sq = f32::INFINITY;

    while sp > 0 {
        sp -= 1;
        let (node_idx, box_d_sq) = stack[sp];
        if box_d_sq >= best_dist_sq {
            continue;
        }
        let Some(node) = nodes.get(node_idx as usize) else {
            continue;
        };
        if node.count > 0 {
            let start = node.left_or_first as usize;
            let end = start.saturating_add(node.count as usize).min(tris.len());
            for tri in &tris[start..end] {
                let Some([v0, v1, v2]) = mesh.triangle_positions(tri) else {
                    continue;
                };
                let cp = closest_point_on_triangle_detailed(query, v0, v1, v2);
                if cp.distance_sq < best_dist_sq {
                    best_dist_sq = cp.distance_sq;
                    best = Some(PointHit {
                        point: cp.point,
                        distance_sq: cp.distance_sq,
                        face_id: tri.face_id,
                        vertex_id: nearest_vertex_id(tri, cp.barycentric),
                        normal: tri.normal,
                    });
                }
            }
        } else {
            let left_idx = node.left_or_first;
            let right_idx = left_idx.saturating_add(1);
            let left_d = nodes.get(left_idx as usize).map_or(f32::INFINITY, |n| {
                point_aabb_dist_sq(query, n.aabb_min, n.aabb_max)
            });
            let right_d = nodes.get(right_idx as usize).map_or(f32::INFINITY, |n| {
                point_aabb_dist_sq(query, n.aabb_min, n.aabb_max)
            });
            if left_d < right_d {
                if right_d < best_dist_sq && sp < stack.len() {
                    stack[sp] = (right_idx, right_d);
                    sp += 1;
                }
                if left_d < best_dist_sq && sp < stack.len() {
                    stack[sp] = (left_idx, left_d);
                    sp += 1;
                }
            } else {
                if left_d < best_dist_sq && sp < stack.len() {
                    stack[sp] = (left_idx, left_d);
                    sp += 1;
                }
                if right_d < best_dist_sq && sp < stack.len() {
                    stack[sp] = (right_idx, right_d);
                    sp += 1;
                }
            }
        }
    }

    best.ok_or_else(|| CoreError::InvalidGeometry {
        operation: "measure_point_to_mesh_distance".into(),
        reason: "no valid triangles found in mesh".into(),
    })
}

pub(crate) fn dual_bvh_closest_triangles(
    mesh_a: &SpatialMesh,
    mesh_b: &SpatialMesh,
) -> Result<MeshPairHit, CoreError> {
    let nodes_a = mesh_a.bvh_nodes();
    let nodes_b = mesh_b.bvh_nodes();
    let tris_a = mesh_a.triangles();
    let tris_b = mesh_b.triangles();
    let (Some(root_a), Some(root_b)) = (nodes_a.first(), nodes_b.first()) else {
        return Err(CoreError::InvalidGeometry {
            operation: "measure_mesh_distance".into(),
            reason: "mesh BVH is empty".into(),
        });
    };

    let mut heap = BinaryHeap::new();
    let root_d_sq = aabb_aabb_dist_sq(
        root_a.aabb_min,
        root_a.aabb_max,
        root_b.aabb_min,
        root_b.aabb_max,
    );
    heap.push(BvhPairEntry {
        dist_sq_bits: root_d_sq.max(0.0).to_bits(),
        node_a: 0,
        node_b: 0,
    });

    let mut best: Option<MeshPairHit> = None;
    let mut best_dist_sq = f32::INFINITY;

    while let Some(entry) = heap.pop() {
        let lower_bound_sq = f32::from_bits(entry.dist_sq_bits);
        if lower_bound_sq >= best_dist_sq {
            break;
        }
        let (Some(na), Some(nb)) = (
            nodes_a.get(entry.node_a as usize),
            nodes_b.get(entry.node_b as usize),
        ) else {
            continue;
        };

        if na.count > 0 && nb.count > 0 {
            let sa = na.left_or_first as usize;
            let ea = sa.saturating_add(na.count as usize).min(tris_a.len());
            let sb = nb.left_or_first as usize;
            let eb = sb.saturating_add(nb.count as usize).min(tris_b.len());
            for ta in &tris_a[sa..ea] {
                let Some(pa) = mesh_a.triangle_positions(ta) else {
                    continue;
                };
                for tb in &tris_b[sb..eb] {
                    let tri_box_d =
                        aabb_aabb_dist_sq(ta.aabb_min, ta.aabb_max, tb.aabb_min, tb.aabb_max);
                    if tri_box_d >= best_dist_sq {
                        continue;
                    }
                    let Some(pb) = mesh_b.triangle_positions(tb) else {
                        continue;
                    };
                    let res = closest_points_triangles_3d(pa, pb);
                    if res.distance_sq < best_dist_sq {
                        best_dist_sq = res.distance_sq;
                        best = Some(MeshPairHit {
                            point_a: res.point_a,
                            point_b: res.point_b,
                            distance_sq: res.distance_sq,
                            intersects: res.intersects,
                            face_id_a: ta.face_id,
                            face_id_b: tb.face_id,
                            vertex_id_a: nearest_vertex_id(ta, res.barycentric_a),
                            vertex_id_b: nearest_vertex_id(tb, res.barycentric_b),
                            normal_a: ta.normal,
                            normal_b: tb.normal,
                        });
                        if res.intersects {
                            return best.ok_or_else(|| CoreError::InvalidGeometry {
                                operation: "measure_mesh_distance".into(),
                                reason: "unexpected missing pair".into(),
                            });
                        }
                    }
                }
            }
        } else {
            let expand_a = if na.count > 0 {
                false
            } else if nb.count > 0 {
                true
            } else {
                let ext_a = (na.aabb_max - na.aabb_min).length_squared();
                let ext_b = (nb.aabb_max - nb.aabb_min).length_squared();
                ext_a >= ext_b
            };

            if expand_a {
                let left = na.left_or_first;
                let right = left.saturating_add(1);
                for child_a in [left, right] {
                    if let Some(ca) = nodes_a.get(child_a as usize) {
                        let d_sq =
                            aabb_aabb_dist_sq(ca.aabb_min, ca.aabb_max, nb.aabb_min, nb.aabb_max);
                        if d_sq < best_dist_sq {
                            heap.push(BvhPairEntry {
                                dist_sq_bits: d_sq.max(0.0).to_bits(),
                                node_a: child_a,
                                node_b: entry.node_b,
                            });
                        }
                    }
                }
            } else {
                let left = nb.left_or_first;
                let right = left.saturating_add(1);
                for child_b in [left, right] {
                    if let Some(cb) = nodes_b.get(child_b as usize) {
                        let d_sq =
                            aabb_aabb_dist_sq(na.aabb_min, na.aabb_max, cb.aabb_min, cb.aabb_max);
                        if d_sq < best_dist_sq {
                            heap.push(BvhPairEntry {
                                dist_sq_bits: d_sq.max(0.0).to_bits(),
                                node_a: entry.node_a,
                                node_b: child_b,
                            });
                        }
                    }
                }
            }
        }
    }

    best.ok_or_else(|| CoreError::InvalidGeometry {
        operation: "measure_mesh_distance".into(),
        reason: "no valid triangle pairs evaluated".into(),
    })
}

pub(crate) fn segment_intersects_triangle_3d(
    p0: Vec3,
    p1: Vec3,
    tri: [Vec3; 3],
) -> Option<(Vec3, f32, [f32; 3])> {
    let dir = p1 - p0;
    let e1 = tri[1] - tri[0];
    let e2 = tri[2] - tri[0];
    let pvec = dir.cross(e2);
    let det = e1.dot(pvec);
    if det.abs() <= DET_EPSILON {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = p0 - tri[0];
    let u = tvec.dot(pvec) * inv_det;
    if !(-MATH_EPSILON..=1.0 + MATH_EPSILON).contains(&u) {
        return None;
    }
    let qvec = tvec.cross(e1);
    let v = dir.dot(qvec) * inv_det;
    if v < -MATH_EPSILON || u + v > 1.0 + MATH_EPSILON {
        return None;
    }
    let t = e2.dot(qvec) * inv_det;
    if !t.is_finite() || !(-MATH_EPSILON..=1.0 + MATH_EPSILON).contains(&t) {
        return None;
    }
    let tc = t.clamp(0.0, 1.0);
    let uc = u.clamp(0.0, 1.0);
    let vc = v.clamp(0.0, 1.0 - uc);
    let wc = (1.0 - uc - vc).max(0.0);
    Some((p0 + dir * tc, tc, [wc, uc, vc]))
}

/// Evaluates the deepest strictly interior sample (vertices, triangle centroids, and edge midpoints)
/// of `probe_mesh` inside the closed solid `host_mesh`.
fn deepest_interior_sample_depth(
    probe_mesh: &SpatialMesh,
    host_mesh: &SpatialMesh,
) -> Result<f32, CoreError> {
    let host_aabb = host_mesh.aabb();
    let mut max_depth = 0.0_f32;

    let mut check_sample = |pt: Vec3| -> Result<(), CoreError> {
        if !host_aabb.contains_point(pt) {
            return Ok(());
        }
        let hit = bvh_closest_point_on_mesh(pt, host_mesh)?;
        if hit.distance_sq <= TOUCH_EPS_SQ {
            return Ok(());
        }
        if point_in_closed_mesh(host_mesh, pt)? {
            let d = hit.distance_sq.sqrt();
            if d > max_depth {
                max_depth = d;
            }
        }
        Ok(())
    };

    for &v in probe_mesh.vertices() {
        check_sample(v)?;
    }
    for tri in probe_mesh.triangles() {
        let Some([v0, v1, v2]) = probe_mesh.triangle_positions(tri) else {
            continue;
        };
        check_sample(tri.centroid)?;
        check_sample((v0 + v1) * 0.5)?;
        check_sample((v1 + v2) * 0.5)?;
        check_sample((v2 + v0) * 0.5)?;
    }
    Ok(max_depth)
}

/// Detects transverse edge-through-triangle piercing (excluding flush coplanar contact)
/// and returns the maximum crossing depth across intersecting triangle pairs.
fn transverse_piercing_depth(mesh_a: &SpatialMesh, mesh_b: &SpatialMesh) -> f32 {
    if !mesh_a.aabb().intersects(&mesh_b.aabb()) {
        return 0.0;
    }
    let nodes_a = mesh_a.bvh_nodes();
    let nodes_b = mesh_b.bvh_nodes();
    let tris_a = mesh_a.triangles();
    let tris_b = mesh_b.triangles();
    if nodes_a.is_empty() || nodes_b.is_empty() {
        return 0.0;
    }

    let mut stack = vec![(0u32, 0u32)];
    let mut max_depth = 0.0_f32;

    while let Some((ia, ib)) = stack.pop() {
        let (Some(na), Some(nb)) = (nodes_a.get(ia as usize), nodes_b.get(ib as usize)) else {
            continue;
        };
        if aabb_aabb_dist_sq(na.aabb_min, na.aabb_max, nb.aabb_min, nb.aabb_max) > TOUCH_EPS_SQ {
            continue;
        }
        if na.count > 0 && nb.count > 0 {
            let sa = na.left_or_first as usize;
            let ea = sa.saturating_add(na.count as usize).min(tris_a.len());
            let sb = nb.left_or_first as usize;
            let eb = sb.saturating_add(nb.count as usize).min(tris_b.len());
            for ta in &tris_a[sa..ea] {
                let Some(pa) = mesh_a.triangle_positions(ta) else {
                    continue;
                };
                for tb in &tris_b[sb..eb] {
                    if aabb_aabb_dist_sq(ta.aabb_min, ta.aabb_max, tb.aabb_min, tb.aabb_max)
                        > TOUCH_EPS_SQ
                    {
                        continue;
                    }
                    let Some(pb) = mesh_b.triangle_positions(tb) else {
                        continue;
                    };
                    max_depth = max_depth
                        .max(edge_piercing_triangle_depth(pa, ta.normal, pb, tb.normal))
                        .max(edge_piercing_triangle_depth(pb, tb.normal, pa, ta.normal));
                }
            }
        } else if na.count > 0 {
            let left = nb.left_or_first;
            stack.push((ia, left));
            stack.push((ia, left.saturating_add(1)));
        } else if nb.count > 0 {
            let left = na.left_or_first;
            stack.push((left, ib));
            stack.push((left.saturating_add(1), ib));
        } else {
            let ext_a = (na.aabb_max - na.aabb_min).length_squared();
            let ext_b = (nb.aabb_max - nb.aabb_min).length_squared();
            if ext_a >= ext_b {
                let left = na.left_or_first;
                stack.push((left, ib));
                stack.push((left.saturating_add(1), ib));
            } else {
                let left = nb.left_or_first;
                stack.push((ia, left));
                stack.push((ia, left.saturating_add(1)));
            }
        }
    }
    max_depth
}

pub(crate) fn edge_piercing_triangle_depth(
    src: [Vec3; 3],
    src_normal: Vec3,
    dst: [Vec3; 3],
    dst_normal: Vec3,
) -> f32 {
    // Two non-coplanar triangles pierce transversely only when BOTH straddle each other's plane
    // (eliminates false positives on flush T-junctions like a cube resting on a larger floor).
    let d_src = [
        (src[0] - dst[0]).dot(dst_normal),
        (src[1] - dst[0]).dot(dst_normal),
        (src[2] - dst[0]).dot(dst_normal),
    ];
    let src_min = d_src[0].min(d_src[1]).min(d_src[2]);
    let src_max = d_src[0].max(d_src[1]).max(d_src[2]);
    if src_min >= -TOUCH_EPS || src_max <= TOUCH_EPS {
        return 0.0;
    }

    let d_dst = [
        (dst[0] - src[0]).dot(src_normal),
        (dst[1] - src[0]).dot(src_normal),
        (dst[2] - src[0]).dot(src_normal),
    ];
    let dst_min = d_dst[0].min(d_dst[1]).min(d_dst[2]);
    let dst_max = d_dst[0].max(d_dst[1]).max(d_dst[2]);
    if dst_min >= -TOUCH_EPS || dst_max <= TOUCH_EPS {
        return 0.0;
    }

    const EDGES: [(usize, usize); 3] = [(0, 1), (1, 2), (2, 0)];
    let mut best = 0.0_f32;
    for &(i0, i1) in &EDGES {
        let p0 = src[i0];
        let p1 = src[i1];
        let d0 = d_src[i0];
        let d1 = d_src[i1];
        // Require endpoints on strictly opposite sides of the target triangle's plane.
        if d0 * d1 < -TOUCH_EPS_SQ && segment_intersects_triangle_3d(p0, p1, dst).is_some() {
            best = best.max(d0.abs().min(d1.abs()));
        }
    }
    best
}

/// Checks if a closed outward-CCW mesh is convex (all vertices lie on or behind every face plane).
pub(crate) fn is_mesh_convex(mesh: &SpatialMesh) -> bool {
    let verts = mesh.vertices();
    let mut planes: Vec<(Vec3, f32)> = Vec::new();
    let scale = mesh.aabb().size().length().max(1.0);
    let tol = 2e-4 * scale;

    for tri in mesh.triangles() {
        let Some([v0, _, _]) = mesh.triangle_positions(tri) else {
            return false;
        };
        let n = tri.normal;
        let d = n.dot(v0);
        if planes
            .iter()
            .any(|(pn, pd)| pn.dot(n) > 0.9999 && (*pd - d).abs() <= tol)
        {
            continue;
        }
        if planes.len() >= MAX_CONVEX_UNIQUE_PLANES {
            return false;
        }
        planes.push((n, d));
    }

    for &(n, d) in &planes {
        for &v in verts {
            if n.dot(v) - d > tol {
                return false;
            }
        }
    }
    true
}

#[derive(Debug, Clone, Copy)]
struct SupportVertex {
    p: Vec3,
    a: Vec3,
    b: Vec3,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct EpaResult {
    pub(crate) depth: f32,
    pub(crate) normal_a_to_b: Vec3,
    pub(crate) witness_a: Vec3,
    pub(crate) witness_b: Vec3,
}

#[inline]
fn support_point(verts: &[Vec3], dir: Vec3) -> Vec3 {
    let mut best = verts[0];
    let mut best_dot = best.dot(dir);
    for &v in verts.iter().skip(1) {
        let d = v.dot(dir);
        if d > best_dot {
            best_dot = d;
            best = v;
        }
    }
    best
}

#[inline]
fn minkowski_support(verts_a: &[Vec3], verts_b: &[Vec3], dir: Vec3) -> SupportVertex {
    let a = support_point(verts_a, dir);
    let b = support_point(verts_b, -dir);
    SupportVertex { p: a - b, a, b }
}

/// Exact 3D GJK + EPA penetration depth solver for convex vertex sets `verts_a` and `verts_b`.
pub(crate) fn convex_gjk_epa_penetration(verts_a: &[Vec3], verts_b: &[Vec3]) -> Option<EpaResult> {
    if verts_a.len() < 4 || verts_b.len() < 4 {
        return None;
    }

    let mut dir = Vec3::X;
    let first = minkowski_support(verts_a, verts_b, dir);
    let mut simplex: Vec<SupportVertex> = vec![first];
    dir = -first.p;
    if dir.length_squared() <= DET_EPSILON {
        dir = Vec3::Y;
    }

    let mut enclosed = false;
    for _ in 0..GJK_MAX_ITER {
        if dir.length_squared() <= DET_EPSILON {
            enclosed = true;
            break;
        }
        let next = minkowski_support(verts_a, verts_b, dir);
        if next.p.dot(dir) < -1e-6 {
            return None;
        }
        simplex.push(next);
        if update_gjk_simplex(&mut simplex, &mut dir) {
            enclosed = true;
            break;
        }
    }

    if !enclosed {
        return None;
    }

    let tetra = expand_simplex_to_tetrahedron(verts_a, verts_b, simplex)?;
    run_epa_3d(verts_a, verts_b, tetra)
}

fn update_gjk_simplex(simplex: &mut Vec<SupportVertex>, dir: &mut Vec3) -> bool {
    match simplex.len() {
        2 => {
            let a = simplex[1];
            let b = simplex[0];
            let ab = b.p - a.p;
            let ao = -a.p;
            if ab.dot(ao) > 0.0 {
                *dir = ab.cross(ao).cross(ab);
                if dir.length_squared() <= DET_EPSILON {
                    // Origin lies directly on segment AB.
                    return true;
                }
            } else {
                *simplex = vec![a];
                *dir = ao;
            }
            false
        }
        3 => {
            let a = simplex[2];
            let b = simplex[1];
            let c = simplex[0];
            let ab = b.p - a.p;
            let ac = c.p - a.p;
            let ao = -a.p;
            let abc = ab.cross(ac);

            if abc.cross(ac).dot(ao) > 0.0 {
                if ac.dot(ao) > 0.0 {
                    *simplex = vec![c, a];
                    *dir = ac.cross(ao).cross(ac);
                } else {
                    *simplex = vec![b, a];
                    return update_gjk_simplex(simplex, dir);
                }
            } else if ab.cross(abc).dot(ao) > 0.0 {
                *simplex = vec![b, a];
                return update_gjk_simplex(simplex, dir);
            } else if abc.dot(ao) > 0.0 {
                *dir = abc;
            } else if abc.dot(ao) < 0.0 {
                *simplex = vec![b, c, a];
                *dir = -abc;
            } else {
                // Origin lies directly on triangle ABC.
                return true;
            }
            false
        }
        4 => {
            let a = simplex[3];
            let b = simplex[2];
            let c = simplex[1];
            let d = simplex[0];
            let ab = b.p - a.p;
            let ac = c.p - a.p;
            let ad = d.p - a.p;
            let ao = -a.p;

            let abc = ab.cross(ac);
            let acd = ac.cross(ad);
            let adb = ad.cross(ab);

            if abc.dot(ao) > 0.0 {
                *simplex = vec![c, b, a];
                *dir = abc;
                false
            } else if acd.dot(ao) > 0.0 {
                *simplex = vec![d, c, a];
                *dir = acd;
                false
            } else if adb.dot(ao) > 0.0 {
                *simplex = vec![b, d, a];
                *dir = adb;
                false
            } else {
                true
            }
        }
        _ => false,
    }
}

fn expand_simplex_to_tetrahedron(
    verts_a: &[Vec3],
    verts_b: &[Vec3],
    mut simplex: Vec<SupportVertex>,
) -> Option<[SupportVertex; 4]> {
    const SEARCH_DIRS: [Vec3; 6] = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ];

    if simplex.len() == 1 {
        for d in SEARCH_DIRS {
            let s = minkowski_support(verts_a, verts_b, d);
            if s.p.distance_squared(simplex[0].p) > 1e-8 {
                simplex.push(s);
                break;
            }
        }
    }
    if simplex.len() == 2 {
        let ab = simplex[1].p - simplex[0].p;
        for d in SEARCH_DIRS {
            let perp = ab.cross(d);
            if perp.length_squared() <= 1e-8 {
                continue;
            }
            let s = minkowski_support(verts_a, verts_b, perp);
            if (s.p - simplex[0].p).cross(ab).length_squared() > 1e-8 {
                simplex.push(s);
                break;
            }
        }
    }
    if simplex.len() == 3 {
        let n = (simplex[1].p - simplex[0].p).cross(simplex[2].p - simplex[0].p);
        if n.length_squared() <= 1e-10 {
            return None;
        }
        let s_pos = minkowski_support(verts_a, verts_b, n);
        if (s_pos.p - simplex[0].p).dot(n).abs() > 1e-6 {
            simplex.push(s_pos);
        } else {
            let s_neg = minkowski_support(verts_a, verts_b, -n);
            if (s_neg.p - simplex[0].p).dot(n).abs() > 1e-6 {
                simplex.push(s_neg);
            }
        }
    }

    if simplex.len() != 4 {
        return None;
    }

    let mut t = [simplex[0], simplex[1], simplex[2], simplex[3]];
    // Ensure positive tetrahedral orientation so outward face normals point away from centroid.
    let vol6 = (t[1].p - t[0].p)
        .cross(t[2].p - t[0].p)
        .dot(t[3].p - t[0].p);
    if vol6.abs() <= 1e-10 {
        return None;
    }
    if vol6 < 0.0 {
        t.swap(1, 2);
    }
    Some(t)
}

#[derive(Debug, Clone, Copy)]
struct EpaFace {
    idx: [usize; 3],
    normal: Vec3,
    dist: f32,
}

fn make_epa_face(
    poly: &[SupportVertex],
    i0: usize,
    i1: usize,
    i2: usize,
    interior_ref: Vec3,
) -> Option<EpaFace> {
    let a = poly.get(i0)?.p;
    let b = poly.get(i1)?.p;
    let c = poly.get(i2)?.p;
    let cross = (b - a).cross(c - a);
    let len_sq = cross.length_squared();
    if !len_sq.is_finite() || len_sq <= 1e-12 {
        return None;
    }
    let mut normal = cross / len_sq.sqrt();
    let mut idx = [i0, i1, i2];
    if normal.dot(a - interior_ref) < 0.0 {
        normal = -normal;
        idx.swap(1, 2);
    }
    let dist = normal.dot(a);
    Some(EpaFace { idx, normal, dist })
}

fn run_epa_3d(verts_a: &[Vec3], verts_b: &[Vec3], tetra: [SupportVertex; 4]) -> Option<EpaResult> {
    let interior_ref = (tetra[0].p + tetra[1].p + tetra[2].p + tetra[3].p) * 0.25;
    let mut poly: Vec<SupportVertex> = tetra.to_vec();
    let mut faces: Vec<EpaFace> = Vec::with_capacity(64);
    for [i0, i1, i2] in [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]] {
        faces.push(make_epa_face(&poly, i0, i1, i2, interior_ref)?);
    }

    for _ in 0..EPA_MAX_ITER {
        let mut best_face_idx = None;
        let mut min_dist = f32::INFINITY;
        for (fi, f) in faces.iter().enumerate() {
            if f.dist < min_dist {
                min_dist = f.dist;
                best_face_idx = Some(fi);
            }
        }
        let fi = best_face_idx?;
        let closest = faces[fi];

        let support = minkowski_support(verts_a, verts_b, closest.normal);
        let sup_dist = support.p.dot(closest.normal);
        if sup_dist - closest.dist <= EPA_TOLERANCE {
            return Some(finalize_epa_witness(&poly, closest));
        }

        let new_idx = poly.len();
        poly.push(support);

        let mut unique_edges: Vec<(usize, usize)> = Vec::new();
        let mut surviving: Vec<EpaFace> = Vec::with_capacity(faces.len());
        for f in faces {
            let a = poly[f.idx[0]].p;
            if (support.p - a).dot(f.normal) > 1e-6 {
                for (e0, e1) in [
                    (f.idx[0], f.idx[1]),
                    (f.idx[1], f.idx[2]),
                    (f.idx[2], f.idx[0]),
                ] {
                    if let Some(pos) = unique_edges
                        .iter()
                        .position(|&(u0, u1)| u0 == e1 && u1 == e0)
                    {
                        unique_edges.swap_remove(pos);
                    } else {
                        unique_edges.push((e0, e1));
                    }
                }
            } else {
                surviving.push(f);
            }
        }

        if unique_edges.is_empty() {
            return Some(finalize_epa_witness(&poly, closest));
        }

        for (e0, e1) in unique_edges {
            if let Some(nf) = make_epa_face(&poly, e0, e1, new_idx, interior_ref) {
                surviving.push(nf);
            }
        }
        if surviving.is_empty() {
            return Some(finalize_epa_witness(&poly, closest));
        }
        faces = surviving;
    }

    let best = faces.into_iter().min_by(|a, b| a.dist.total_cmp(&b.dist))?;
    Some(finalize_epa_witness(&poly, best))
}

fn finalize_epa_witness(poly: &[SupportVertex], face: EpaFace) -> EpaResult {
    let s0 = poly[face.idx[0]];
    let s1 = poly[face.idx[1]];
    let s2 = poly[face.idx[2]];
    let proj = face.normal * face.dist;
    let cp = closest_point_on_triangle_detailed(proj, s0.p, s1.p, s2.p);
    let [u, v, w] = cp.barycentric;
    let witness_a = s0.a * u + s1.a * v + s2.a * w;
    let witness_b = s0.b * u + s1.b * v + s2.b * w;
    // In Minkowski difference A - B, the closest face's outward normal points from A toward B
    // (moving B by +normal * depth or A by -normal * depth separates the solids).
    EpaResult {
        depth: face.dist.max(0.0),
        normal_a_to_b: face.normal,
        witness_a,
        witness_b,
    }
}
