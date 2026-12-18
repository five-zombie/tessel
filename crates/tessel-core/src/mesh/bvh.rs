use glam::Vec3;

use crate::math::{aabbs_overlap, ray_aabb_entry};
use crate::mesh::ops::MeshRayHit;
use crate::mesh::{FaceId, LowPolyMesh};

pub const BVH_MAX_LEAF_TRIS: usize = 8;

/// Triangle primitive returned by [`MeshBvh::query_aabb_triangles`] for local-space collision queries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshBvhTriangle {
    pub v0: Vec3,
    pub v1: Vec3,
    pub v2: Vec3,
    pub normal: Vec3,
    pub face_id: FaceId,
}

#[derive(Debug, Clone, Copy)]
struct BvhTri {
    v0: Vec3,
    v1: Vec3,
    v2: Vec3,
    centroid: Vec3,
    normal: Vec3,
    face_id: FaceId,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BvhNode {
    pub(crate) aabb_min: Vec3,
    pub(crate) aabb_max: Vec3,
    /// If `count > 0`, index of first triangle in `tris`; otherwise index of left child (`right = left + 1`).
    pub(crate) left_or_first: u32,
    /// Number of triangles in leaf, or `0` for internal node.
    pub(crate) count: u32,
}

pub(crate) fn build_flat_bvh<T>(
    tris: &mut [T],
    max_leaf_tris: usize,
    max_depth: usize,
    max_nodes_cap: usize,
    aabb_of: impl Fn(&T) -> (Vec3, Vec3),
    centroid_of: impl Fn(&T) -> Vec3,
) -> Vec<BvhNode> {
    if tris.is_empty() {
        return Vec::new();
    }
    let mut nodes = Vec::with_capacity(tris.len().saturating_mul(2).min(max_nodes_cap));
    nodes.push(BvhNode {
        aabb_min: Vec3::splat(f32::INFINITY),
        aabb_max: Vec3::splat(f32::NEG_INFINITY),
        left_or_first: 0,
        count: tris.len() as u32,
    });
    update_bvh_bounds(&mut nodes, tris, 0, &aabb_of);
    subdivide_bvh(
        &mut nodes,
        tris,
        0,
        0,
        max_leaf_tris.max(1),
        max_depth,
        &aabb_of,
        &centroid_of,
    );
    nodes
}

fn update_bvh_bounds<T>(
    nodes: &mut [BvhNode],
    tris: &[T],
    node_idx: usize,
    aabb_of: &impl Fn(&T) -> (Vec3, Vec3),
) {
    let Some(node) = nodes.get(node_idx).copied() else {
        return;
    };
    let start = node.left_or_first as usize;
    let end = start.saturating_add(node.count as usize).min(tris.len());
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    for tri in &tris[start..end] {
        let (tmin, tmax) = aabb_of(tri);
        bmin = bmin.min(tmin);
        bmax = bmax.max(tmax);
    }
    if let Some(n) = nodes.get_mut(node_idx) {
        n.aabb_min = bmin;
        n.aabb_max = bmax;
    }
}

#[allow(clippy::too_many_arguments)]
fn subdivide_bvh<T>(
    nodes: &mut Vec<BvhNode>,
    tris: &mut [T],
    node_idx: usize,
    depth: usize,
    max_leaf_tris: usize,
    max_depth: usize,
    aabb_of: &impl Fn(&T) -> (Vec3, Vec3),
    centroid_of: &impl Fn(&T) -> Vec3,
) {
    if depth >= max_depth {
        return;
    }
    let Some(node) = nodes.get(node_idx).copied() else {
        return;
    };
    if (node.count as usize) <= max_leaf_tris {
        return;
    }
    let start = node.left_or_first as usize;
    let count = node.count as usize;
    let end = start.saturating_add(count).min(tris.len());
    if end <= start + max_leaf_tris {
        return;
    }

    let extent = node.aabb_max - node.aabb_min;
    let axis = if extent.y > extent.x && extent.y >= extent.z {
        1
    } else if extent.z > extent.x && extent.z > extent.y {
        2
    } else {
        0
    };
    let split_pos = (node.aabb_min[axis] + node.aabb_max[axis]) * 0.5;

    let mut i = start;
    let mut j = end;
    while i < j {
        if centroid_of(&tris[i])[axis] < split_pos {
            i += 1;
        } else {
            j -= 1;
            tris.swap(i, j);
        }
    }
    let mut left_count = i - start;
    if left_count == 0 || left_count == count {
        left_count = count / 2;
    }
    let right_count = count - left_count;
    if left_count == 0 || right_count == 0 {
        return;
    }

    let left_idx = nodes.len();
    let right_idx = left_idx + 1;
    nodes.push(BvhNode {
        aabb_min: Vec3::splat(f32::INFINITY),
        aabb_max: Vec3::splat(f32::NEG_INFINITY),
        left_or_first: start as u32,
        count: left_count as u32,
    });
    nodes.push(BvhNode {
        aabb_min: Vec3::splat(f32::INFINITY),
        aabb_max: Vec3::splat(f32::NEG_INFINITY),
        left_or_first: (start + left_count) as u32,
        count: right_count as u32,
    });
    if let Some(n) = nodes.get_mut(node_idx) {
        n.left_or_first = left_idx as u32;
        n.count = 0;
    }
    update_bvh_bounds(nodes, tris, left_idx, aabb_of);
    update_bvh_bounds(nodes, tris, right_idx, aabb_of);
    subdivide_bvh(
        nodes,
        tris,
        left_idx,
        depth + 1,
        max_leaf_tris,
        max_depth,
        aabb_of,
        centroid_of,
    );
    subdivide_bvh(
        nodes,
        tris,
        right_idx,
        depth + 1,
        max_leaf_tris,
        max_depth,
        aabb_of,
        centroid_of,
    );
}

/// Flat-array Bounding Volume Hierarchy for fast `O(log N)` raycast queries on `LowPolyMesh`.
#[derive(Debug, Clone, Default)]
pub struct MeshBvh {
    nodes: Vec<BvhNode>,
    tris: Vec<BvhTri>,
}

impl MeshBvh {
    /// Builds a BVH over all triangles fanned from `mesh.faces`.
    pub fn from_mesh(mesh: &LowPolyMesh) -> Self {
        let mut tris = Vec::new();
        for (fi, face) in mesh.faces.iter().enumerate() {
            if face.vertices.len() < 3 {
                continue;
            }
            let Some(&i0) = face.vertices.first() else {
                continue;
            };
            let Some(&v0) = mesh.vertices.get(i0) else {
                continue;
            };
            if !v0.is_finite() {
                continue;
            }
            for k in 1..(face.vertices.len() - 1) {
                let (Some(&i1), Some(&i2)) = (face.vertices.get(k), face.vertices.get(k + 1))
                else {
                    continue;
                };
                let (Some(&v1), Some(&v2)) = (mesh.vertices.get(i1), mesh.vertices.get(i2)) else {
                    continue;
                };
                if !v1.is_finite() || !v2.is_finite() {
                    continue;
                }
                let cross = (v1 - v0).cross(v2 - v0);
                let normal = if cross.length_squared() > 1e-12 {
                    cross.normalize()
                } else {
                    continue;
                };
                tris.push(BvhTri {
                    v0,
                    v1,
                    v2,
                    centroid: (v0 + v1 + v2) / 3.0,
                    normal,
                    face_id: FaceId(fi),
                });
            }
        }
        if tris.is_empty() {
            return Self::default();
        }
        let nodes = build_flat_bvh(
            &mut tris,
            BVH_MAX_LEAF_TRIS,
            32,
            131_072,
            |tri| {
                (
                    tri.v0.min(tri.v1).min(tri.v2),
                    tri.v0.max(tri.v1).max(tri.v2),
                )
            },
            |tri| tri.centroid,
        );
        Self { nodes, tris }
    }

    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    /// Returns the root local-space AABB `(min, max)` of this BVH in O(1), or `None` if empty.
    pub fn aabb(&self) -> Option<(Vec3, Vec3)> {
        let root = self.nodes.first()?;
        (root.aabb_min.is_finite() && root.aabb_max.is_finite())
            .then_some((root.aabb_min, root.aabb_max))
    }

    /// Collects all triangles whose AABB intersects `[query_min, query_max]` in O(log T + k).
    pub fn query_aabb_triangles(
        &self,
        query_min: Vec3,
        query_max: Vec3,
        out: &mut Vec<MeshBvhTriangle>,
    ) {
        if self.nodes.is_empty() || !query_min.is_finite() || !query_max.is_finite() {
            return;
        }
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;

        while sp > 0 {
            sp -= 1;
            let node_idx = stack[sp] as usize;
            let Some(node) = self.nodes.get(node_idx) else {
                continue;
            };
            if !aabbs_overlap(node.aabb_min, node.aabb_max, query_min, query_max) {
                continue;
            }
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start
                    .saturating_add(node.count as usize)
                    .min(self.tris.len());
                for tri in &self.tris[start..end] {
                    let tmin = tri.v0.min(tri.v1).min(tri.v2);
                    let tmax = tri.v0.max(tri.v1).max(tri.v2);
                    if aabbs_overlap(tmin, tmax, query_min, query_max) {
                        out.push(MeshBvhTriangle {
                            v0: tri.v0,
                            v1: tri.v1,
                            v2: tri.v2,
                            normal: tri.normal,
                            face_id: tri.face_id,
                        });
                    }
                }
            } else {
                let left = node.left_or_first;
                let right = left.saturating_add(1);
                if sp + 2 <= stack.len() {
                    stack[sp] = right;
                    stack[sp + 1] = left;
                    sp += 2;
                }
            }
        }
    }

    /// Returns the closest surface `(point, outward_normal)` on this mesh to `query` using
    /// branch-and-bound AABB distance pruning (`O(log F)` average complexity).
    pub fn closest_point(&self, query: Vec3) -> Option<(Vec3, Vec3)> {
        if self.nodes.is_empty() || !query.is_finite() {
            return None;
        }
        let aabb_dist_sq = |min: Vec3, max: Vec3| -> f32 {
            let clamped = query.clamp(min, max);
            (query - clamped).length_squared()
        };

        let mut stack = [(0u32, 0.0_f32); 64];
        let mut sp: usize = 1;
        let root = self.nodes.first()?;
        stack[0] = (0, aabb_dist_sq(root.aabb_min, root.aabb_max));

        let mut best_dist_sq = f32::INFINITY;
        let mut best: Option<(Vec3, Vec3)> = None;

        while sp > 0 {
            sp -= 1;
            let (node_idx, box_d_sq) = stack[sp];
            if box_d_sq >= best_dist_sq {
                continue;
            }
            let Some(node) = self.nodes.get(node_idx as usize) else {
                continue;
            };
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start
                    .saturating_add(node.count as usize)
                    .min(self.tris.len());
                for tri in &self.tris[start..end] {
                    let cp = closest_point_on_tri_bvh(query, tri.v0, tri.v1, tri.v2);
                    let d_sq = (query - cp).length_squared();
                    if d_sq < best_dist_sq {
                        best_dist_sq = d_sq;
                        best = Some((cp, tri.normal));
                    }
                }
            } else {
                let left_idx = node.left_or_first;
                let right_idx = left_idx.saturating_add(1);
                let left_d = self
                    .nodes
                    .get(left_idx as usize)
                    .map_or(f32::INFINITY, |n| aabb_dist_sq(n.aabb_min, n.aabb_max));
                let right_d = self
                    .nodes
                    .get(right_idx as usize)
                    .map_or(f32::INFINITY, |n| aabb_dist_sq(n.aabb_min, n.aabb_max));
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
        best
    }

    /// Casts a ray `(origin, dir)` and returns the closest hit with `t > 1e-5`.
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<MeshRayHit> {
        self.raycast_max_t(origin, dir, f32::INFINITY)
    }

    /// Casts a ray `(origin, dir)` bounded by `max_t` using front-to-back child ordering.
    pub fn raycast_max_t(&self, origin: Vec3, dir: Vec3, max_t: f32) -> Option<MeshRayHit> {
        if self.nodes.is_empty()
            || !origin.is_finite()
            || !dir.is_finite()
            || max_t.is_nan()
            || max_t <= 1e-5
        {
            return None;
        }
        let dir_len_sq = dir.length_squared();
        if dir_len_sq <= 1e-12 {
            return None;
        }
        let inv_dir = Vec3::new(
            if dir.x.abs() > 1e-12 {
                1.0 / dir.x
            } else {
                f32::INFINITY
            },
            if dir.y.abs() > 1e-12 {
                1.0 / dir.y
            } else {
                f32::INFINITY
            },
            if dir.z.abs() > 1e-12 {
                1.0 / dir.z
            } else {
                f32::INFINITY
            },
        );

        let root = self.nodes.first()?;
        ray_aabb_entry(origin, inv_dir, root.aabb_min, root.aabb_max, max_t)?;

        let mut stack = [(0u32, 0.0_f32); 64];
        let mut sp: usize = 1;
        stack[0] = (0, 0.0);

        let mut best_t = max_t;
        let mut best_hit: Option<MeshRayHit> = None;

        while sp > 0 {
            sp -= 1;
            let (node_idx, entry_t) = stack[sp];
            if entry_t >= best_t {
                continue;
            }
            let Some(node) = self.nodes.get(node_idx as usize) else {
                continue;
            };
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start
                    .saturating_add(node.count as usize)
                    .min(self.tris.len());
                for tri in &self.tris[start..end] {
                    if let Some(t) = intersect_triangle(origin, dir, tri.v0, tri.v1, tri.v2) {
                        if t > 1e-5 && t < best_t {
                            best_t = t;
                            best_hit = Some(MeshRayHit {
                                face_id: tri.face_id,
                                point: origin + dir * t,
                                normal: tri.normal,
                                uv: [0.0, 0.0],
                            });
                        }
                    }
                }
            } else {
                let left_idx = node.left_or_first;
                let right_idx = left_idx.saturating_add(1);
                let left_t = self
                    .nodes
                    .get(left_idx as usize)
                    .and_then(|n| ray_aabb_entry(origin, inv_dir, n.aabb_min, n.aabb_max, best_t));
                let right_t = self
                    .nodes
                    .get(right_idx as usize)
                    .and_then(|n| ray_aabb_entry(origin, inv_dir, n.aabb_min, n.aabb_max, best_t));
                match (left_t, right_t) {
                    (Some(lt), Some(rt)) if sp + 2 <= stack.len() => {
                        // Push farther child first so the closer child is popped next.
                        if lt <= rt {
                            stack[sp] = (right_idx, rt);
                            stack[sp + 1] = (left_idx, lt);
                        } else {
                            stack[sp] = (left_idx, lt);
                            stack[sp + 1] = (right_idx, rt);
                        }
                        sp += 2;
                    }
                    (Some(lt), None) if sp < stack.len() => {
                        stack[sp] = (left_idx, lt);
                        sp += 1;
                    }
                    (None, Some(rt)) if sp < stack.len() => {
                        stack[sp] = (right_idx, rt);
                        sp += 1;
                    }
                    _ => {}
                }
            }
        }
        best_hit
    }
}

#[inline]
fn closest_point_on_tri_bvh(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    const EPS: f32 = 1e-6;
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
        let v = d1 / (d1 - d3).max(EPS);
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
        let w = d2 / (d2 - d6).max(EPS);
        return a + ac * w;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(EPS);
        return b + (c - b) * w;
    }
    let denom = 1.0 / (va + vb + vc).max(EPS);
    let v = vb * denom;
    let w = vc * denom;
    a + ab * v + ac * w
}

fn intersect_triangle(origin: Vec3, dir: Vec3, v0: Vec3, v1: Vec3, v2: Vec3) -> Option<f32> {
    let e1 = v1 - v0;
    let e2 = v2 - v0;
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return None;
    }
    let inv_det = 1.0 / det;
    let tvec = origin - v0;
    let u = tvec.dot(p) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = tvec.cross(e1);
    let v = dir.dot(q) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv_det;
    if t.is_finite() && t > 1e-5 {
        Some(t)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::{create_primitive, raycast_mesh_hit};
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn bvh_raycast_matches_linear_scan_on_subdivided_mesh() {
        let mat = PaletteIndex::new(1).unwrap();
        let mesh = create_primitive(PrimitiveKind::Sphere, 4.0, mat);
        let bvh = MeshBvh::from_mesh(&mesh);
        assert!(bvh.triangle_count() >= 64);

        for ix in -3..=3 {
            for iz in -3..=3 {
                let origin = Vec3::new(ix as f32 * 0.6 + 0.07, 10.0, iz as f32 * 0.6 + 0.05);
                let dir = -Vec3::Y;
                let linear = raycast_mesh_hit(&mesh, origin, dir);
                let accel = bvh.raycast(origin, dir);
                match (linear, accel) {
                    (Some(a), Some(b)) => {
                        assert!((a.point - b.point).length() < 1e-4);
                        assert!((a.normal - b.normal).length() < 1e-4);
                    }
                    (None, None) => {}
                    (l, r) => panic!("mismatch at ({ix},{iz}): linear={l:?}, bvh={r:?}"),
                }
            }
        }
    }
}
