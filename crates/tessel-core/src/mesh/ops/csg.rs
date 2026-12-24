use std::collections::{BTreeMap, BTreeSet};

use glam::{DMat4, DVec2, DVec3, Mat4, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::face::Face;
use crate::mesh::npr::validate_mesh_topology;
use crate::mesh::poly::PolyMesh;
use crate::palette::PaletteIndex;

/// Maximum input triangles per operand accepted by CSG Boolean (`D2a`).
pub const MAX_CSG_INPUT_TRIANGLES: usize = 32_768;
/// Maximum output triangles produced by CSG Boolean (`D2a`).
pub const MAX_CSG_OUTPUT_TRIANGLES: usize = 131_072;

const WELD_TOL: f64 = 1e-5;
const PLANE_EPS: f64 = 1e-6;
const SEG_EPS: f64 = 1e-6;
const COPLANAR_DIST_EPS: f64 = 2e-5;
const COPLANAR_NORMAL_DOT: f64 = 0.999;

/// CSG Boolean solid operation (`D2a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CsgOperation {
    Union,
    Difference,
    Intersection,
}

impl CsgOperation {
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = crate::mesh::normalize_strict_enum_token(raw)?;
        match norm.as_str() {
            "union" => Some(Self::Union),
            "difference" => Some(Self::Difference),
            "intersection" => Some(Self::Intersection),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Union => "union",
            Self::Difference => "difference",
            Self::Intersection => "intersection",
        }
    }
}

/// Summary and output mesh returned by [`boolean_meshes`] (`D2a`).
#[derive(Debug, Clone, PartialEq)]
pub struct CsgBooleanResult {
    pub mesh: PolyMesh,
    pub operation: CsgOperation,
    pub non_manifold_edges: usize,
    pub boundary_edges: usize,
    pub is_watertight: bool,
    pub used_perturbation_retry: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MeshSide {
    A,
    B,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SolidClassification {
    Outside,
    Inside,
    CoplanarSame,
    CoplanarOpposite,
}

#[derive(Debug, Clone, Copy)]
struct InputTri {
    verts: [usize; 3],
    orig_face: usize,
    normal: DVec3,
    d: f64,
    aabb_min: DVec3,
    aabb_max: DVec3,
    material: PaletteIndex,
}

/// 27-neighbor spatial-hash vertex pool in `f64` for boundary-artifact-free welding.
struct VertexPool {
    positions: Vec<DVec3>,
    cell_size: f64,
    tol_sq: f64,
    grid: BTreeMap<[i64; 3], Vec<usize>>,
}

impl VertexPool {
    fn new(tol: f64) -> Self {
        let safe_tol = tol.max(1e-8);
        Self {
            positions: Vec::new(),
            cell_size: safe_tol * 2.0,
            tol_sq: safe_tol * safe_tol,
            grid: BTreeMap::new(),
        }
    }

    fn cell_of(&self, p: DVec3) -> [i64; 3] {
        let inv = 1.0 / self.cell_size;
        [
            (p.x * inv).floor() as i64,
            (p.y * inv).floor() as i64,
            (p.z * inv).floor() as i64,
        ]
    }

    fn snap_or_insert(&mut self, p: DVec3) -> usize {
        let base = self.cell_of(p);
        let mut best: Option<(usize, f64)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    let key = [base[0] + dx, base[1] + dy, base[2] + dz];
                    if let Some(bucket) = self.grid.get(&key) {
                        for &idx in bucket {
                            let d2 = self.positions[idx].distance_squared(p);
                            if d2 <= self.tol_sq && best.is_none_or(|(_, bd2)| d2 < bd2) {
                                best = Some((idx, d2));
                            }
                        }
                    }
                }
            }
        }
        if let Some((idx, _)) = best {
            return idx;
        }
        let idx = self.positions.len();
        self.positions.push(p);
        self.grid.entry(base).or_default().push(idx);
        idx
    }
}

#[inline]
fn canon_edge(a: usize, b: usize) -> (usize, usize) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

#[inline]
fn aabbs_overlap_d(a_min: DVec3, a_max: DVec3, b_min: DVec3, b_max: DVec3, pad: f64) -> bool {
    a_min.x <= b_max.x + pad
        && a_max.x + pad >= b_min.x
        && a_min.y <= b_max.y + pad
        && a_max.y + pad >= b_min.y
        && a_min.z <= b_max.z + pad
        && a_max.z + pad >= b_min.z
}

/// Compact `f64` BVH over triangle indices for fast AABB overlap & ray parity queries.
struct TriBvh {
    nodes: Vec<TriBvhNode>,
    order: Vec<usize>,
}

#[derive(Debug, Clone, Copy)]
struct TriBvhNode {
    aabb_min: DVec3,
    aabb_max: DVec3,
    left_or_first: u32,
    count: u32,
}

impl TriBvh {
    fn build(tris: &[InputTri]) -> Self {
        if tris.is_empty() {
            return Self {
                nodes: Vec::new(),
                order: Vec::new(),
            };
        }
        let order: Vec<usize> = (0..tris.len()).collect();
        let nodes = vec![TriBvhNode {
            aabb_min: DVec3::splat(f64::INFINITY),
            aabb_max: DVec3::splat(f64::NEG_INFINITY),
            left_or_first: 0,
            count: tris.len() as u32,
        }];
        let mut bvh = Self { nodes, order };
        bvh.update_bounds(0, tris);
        bvh.subdivide(0, 0, tris);
        bvh
    }

    fn root_aabb(&self) -> Option<(DVec3, DVec3)> {
        self.nodes.first().map(|n| (n.aabb_min, n.aabb_max))
    }

    fn update_bounds(&mut self, node_idx: usize, tris: &[InputTri]) {
        let Some(node) = self.nodes.get(node_idx).copied() else {
            return;
        };
        let start = node.left_or_first as usize;
        let end = (start + node.count as usize).min(self.order.len());
        let mut bmin = DVec3::splat(f64::INFINITY);
        let mut bmax = DVec3::splat(f64::NEG_INFINITY);
        for &ti in &self.order[start..end] {
            bmin = bmin.min(tris[ti].aabb_min);
            bmax = bmax.max(tris[ti].aabb_max);
        }
        if let Some(n) = self.nodes.get_mut(node_idx) {
            n.aabb_min = bmin;
            n.aabb_max = bmax;
        }
    }

    fn subdivide(&mut self, node_idx: usize, depth: usize, tris: &[InputTri]) {
        if depth >= 32 {
            return;
        }
        let Some(node) = self.nodes.get(node_idx).copied() else {
            return;
        };
        let count = node.count as usize;
        if count <= crate::mesh::bvh::BVH_MAX_LEAF_TRIS {
            return;
        }
        let start = node.left_or_first as usize;
        let end = (start + count).min(self.order.len());
        let ext = node.aabb_max - node.aabb_min;
        let axis = if ext.y > ext.x && ext.y >= ext.z {
            1
        } else if ext.z > ext.x && ext.z > ext.y {
            2
        } else {
            0
        };
        let split = 0.5 * (node.aabb_min[axis] + node.aabb_max[axis]);
        let mut i = start;
        let mut j = end;
        while i < j {
            let ti = self.order[i];
            let c = 0.5 * (tris[ti].aabb_min[axis] + tris[ti].aabb_max[axis]);
            if c < split {
                i += 1;
            } else {
                j -= 1;
                self.order.swap(i, j);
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
        let left_idx = self.nodes.len();
        let right_idx = left_idx + 1;
        self.nodes.push(TriBvhNode {
            aabb_min: DVec3::splat(f64::INFINITY),
            aabb_max: DVec3::splat(f64::NEG_INFINITY),
            left_or_first: start as u32,
            count: left_count as u32,
        });
        self.nodes.push(TriBvhNode {
            aabb_min: DVec3::splat(f64::INFINITY),
            aabb_max: DVec3::splat(f64::NEG_INFINITY),
            left_or_first: (start + left_count) as u32,
            count: right_count as u32,
        });
        if let Some(n) = self.nodes.get_mut(node_idx) {
            n.left_or_first = left_idx as u32;
            n.count = 0;
        }
        self.update_bounds(left_idx, tris);
        self.update_bounds(right_idx, tris);
        self.subdivide(left_idx, depth + 1, tris);
        self.subdivide(right_idx, depth + 1, tris);
    }

    fn query_aabb(
        &self,
        qmin: DVec3,
        qmax: DVec3,
        pad: f64,
        tris: &[InputTri],
        out: &mut Vec<usize>,
    ) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        while sp > 0 {
            sp -= 1;
            let idx = stack[sp] as usize;
            let Some(node) = self.nodes.get(idx) else {
                continue;
            };
            if !aabbs_overlap_d(node.aabb_min, node.aabb_max, qmin, qmax, pad) {
                continue;
            }
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = (start + node.count as usize).min(self.order.len());
                for &ti in &self.order[start..end] {
                    if aabbs_overlap_d(tris[ti].aabb_min, tris[ti].aabb_max, qmin, qmax, pad) {
                        out.push(ti);
                    }
                }
            } else {
                let left = node.left_or_first;
                let right = left + 1;
                if sp + 2 <= stack.len() {
                    stack[sp] = right;
                    stack[sp + 1] = left;
                    sp += 2;
                }
            }
        }
    }

    /// Casts an infinite ray `(origin, dir)` and returns `Some(hit_count)` if all hits are
    /// cleanly interior to triangles (away from edges/vertices), or `None` if a grazing hit
    /// occurred (signaling the caller to fall back to exact solid-angle winding number).
    fn ray_parity_clean(
        &self,
        origin: DVec3,
        dir: DVec3,
        tris: &[InputTri],
        verts: &[DVec3],
    ) -> Option<usize> {
        if self.nodes.is_empty() {
            return Some(0);
        }
        let inv_dir = DVec3::new(
            if dir.x.abs() > 1e-12 {
                1.0 / dir.x
            } else {
                f64::INFINITY
            },
            if dir.y.abs() > 1e-12 {
                1.0 / dir.y
            } else {
                f64::INFINITY
            },
            if dir.z.abs() > 1e-12 {
                1.0 / dir.z
            } else {
                f64::INFINITY
            },
        );
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        let mut hits = 0usize;
        const BARY_MARGIN: f64 = 1e-4;

        while sp > 0 {
            sp -= 1;
            let idx = stack[sp] as usize;
            let Some(node) = self.nodes.get(idx) else {
                continue;
            };
            if !ray_hits_aabb_d(origin, inv_dir, node.aabb_min, node.aabb_max) {
                continue;
            }
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = (start + node.count as usize).min(self.order.len());
                for &ti in &self.order[start..end] {
                    let tri = &tris[ti];
                    let v0 = verts[tri.verts[0]];
                    let v1 = verts[tri.verts[1]];
                    let v2 = verts[tri.verts[2]];
                    let e1 = v1 - v0;
                    let e2 = v2 - v0;
                    let p = dir.cross(e2);
                    let det = e1.dot(p);
                    if det.abs() < 1e-11 {
                        continue;
                    }
                    let inv_det = 1.0 / det;
                    let tvec = origin - v0;
                    let u = tvec.dot(p) * inv_det;
                    if !(-BARY_MARGIN..=1.0 + BARY_MARGIN).contains(&u) {
                        continue;
                    }
                    let q = tvec.cross(e1);
                    let v = dir.dot(q) * inv_det;
                    if v < -BARY_MARGIN || u + v > 1.0 + BARY_MARGIN {
                        continue;
                    }
                    let t = e2.dot(q) * inv_det;
                    if t <= 1e-9 {
                        continue;
                    }
                    let w = 1.0 - u - v;
                    if u < BARY_MARGIN || v < BARY_MARGIN || w < BARY_MARGIN {
                        // Grazing edge or vertex hit — request exact winding number.
                        return None;
                    }
                    hits += 1;
                }
            } else {
                let left = node.left_or_first;
                let right = left + 1;
                if sp + 2 <= stack.len() {
                    stack[sp] = right;
                    stack[sp + 1] = left;
                    sp += 2;
                }
            }
        }
        Some(hits)
    }
}

#[inline]
fn ray_hits_aabb_d(origin: DVec3, inv_dir: DVec3, bmin: DVec3, bmax: DVec3) -> bool {
    let mut tmin = 0.0_f64;
    let mut tmax = f64::INFINITY;
    for axis in 0..3 {
        let inv = inv_dir[axis];
        if inv.is_infinite() {
            if origin[axis] < bmin[axis] - 1e-9 || origin[axis] > bmax[axis] + 1e-9 {
                return false;
            }
            continue;
        }
        let mut t0 = (bmin[axis] - origin[axis]) * inv;
        let mut t1 = (bmax[axis] - origin[axis]) * inv;
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        tmin = tmin.max(t0);
        tmax = tmax.min(t1);
        if tmax < tmin {
            return false;
        }
    }
    tmax >= 0.0
}

/// Exact Van Oosterom & Strackee (1983) generalized winding number `W(p)` for closed CCW solids:
/// returns `~1.0` strictly inside, `~0.0` strictly outside.
fn generalized_winding_number(p: DVec3, tris: &[InputTri], verts: &[DVec3]) -> f64 {
    let mut omega_sum = 0.0_f64;
    for tri in tris {
        let a = verts[tri.verts[0]] - p;
        let b = verts[tri.verts[1]] - p;
        let c = verts[tri.verts[2]] - p;
        let la = a.length();
        let lb = b.length();
        let lc = c.length();
        if la < 1e-12 || lb < 1e-12 || lc < 1e-12 {
            continue;
        }
        let num = a.dot(b.cross(c));
        let den = la * lb * lc + a.dot(b) * lc + b.dot(c) * la + c.dot(a) * lb;
        omega_sum += 2.0 * num.atan2(den);
    }
    omega_sum / (4.0 * std::f64::consts::PI)
}

fn classify_point_against_solid(
    p: DVec3,
    face_normal: DVec3,
    solid_tris: &[InputTri],
    solid_bvh: &TriBvh,
    verts: &[DVec3],
    query_buf: &mut Vec<usize>,
) -> SolidClassification {
    // 1. Check coplanar surface contact via tight AABB query around `p`.
    query_buf.clear();
    solid_bvh.query_aabb(p, p, COPLANAR_DIST_EPS, solid_tris, query_buf);
    for &ti in query_buf.iter() {
        let tri = &solid_tris[ti];
        let plane_dist = (tri.normal.dot(p) - tri.d).abs();
        if plane_dist <= COPLANAR_DIST_EPS {
            let dot = face_normal.dot(tri.normal);
            if dot.abs() >= COPLANAR_NORMAL_DOT {
                let v0 = verts[tri.verts[0]];
                let v1 = verts[tri.verts[1]];
                let v2 = verts[tri.verts[2]];
                if point_in_triangle_3d(p, v0, v1, v2, tri.normal, 1e-4) {
                    return if dot > 0.0 {
                        SolidClassification::CoplanarSame
                    } else {
                        SolidClassification::CoplanarOpposite
                    };
                }
            }
        }
    }

    // 2. Quick outside-AABB rejection.
    if let Some((rmin, rmax)) = solid_bvh.root_aabb() {
        if !aabbs_overlap_d(p, p, rmin, rmax, 1e-6) {
            return SolidClassification::Outside;
        }
    } else {
        return SolidClassification::Outside;
    }

    // 3. For small meshes, exact generalized winding number is cheap and infallible.
    if solid_tris.len() <= 160 {
        let w = generalized_winding_number(p, solid_tris, verts);
        return if w > 0.5 {
            SolidClassification::Inside
        } else {
            SolidClassification::Outside
        };
    }

    // 4. For larger meshes, cast 3 irrational skew rays; fall back to exact winding number on any ambiguity.
    const RAY_DIRS: [DVec3; 3] = [
        DVec3::new(
            0.577_350_269_189_625_8,
            0.713_192_471_118_119_5,
            0.397_782_017_098_601_1,
        ),
        DVec3::new(
            -0.312_418_291_512_911_3,
            0.449_127_530_981_442_1,
            0.837_065_813_298_114_5,
        ),
        DVec3::new(
            0.819_231_920_519_040_5,
            -0.491_539_152_311_424_3,
            -0.295_349_483_774_980_7,
        ),
    ];
    let mut inside_votes = 0u32;
    let mut outside_votes = 0u32;
    let mut all_clean = true;
    for dir in RAY_DIRS {
        let unit = dir.normalize();
        if let Some(hits) = solid_bvh.ray_parity_clean(p, unit, solid_tris, verts) {
            if hits % 2 == 1 {
                inside_votes += 1;
            } else {
                outside_votes += 1;
            }
        } else {
            all_clean = false;
            break;
        }
    }
    if all_clean && (inside_votes == 3 || outside_votes == 3) {
        return if inside_votes == 3 {
            SolidClassification::Inside
        } else {
            SolidClassification::Outside
        };
    }

    let w = generalized_winding_number(p, solid_tris, verts);
    if w > 0.5 {
        SolidClassification::Inside
    } else {
        SolidClassification::Outside
    }
}

fn point_in_triangle_3d(p: DVec3, a: DVec3, b: DVec3, c: DVec3, normal: DVec3, tol: f64) -> bool {
    let e0 = b - a;
    let e1 = c - b;
    let e2 = a - c;
    let area2 = (b - a).cross(c - a).length();
    if area2 < 1e-12 {
        return false;
    }
    let scale = area2.sqrt().max(1e-6);
    let eps = -tol * scale;
    let c0 = e0.cross(p - a).dot(normal);
    let c1 = e1.cross(p - b).dot(normal);
    let c2 = e2.cross(p - c).dot(normal);
    c0 >= eps && c1 >= eps && c2 >= eps
}

fn keep_sub_triangle(op: CsgOperation, side: MeshSide, class: SolidClassification) -> Option<bool> {
    // Returns `Some(flip_winding)` when kept, `None` when discarded.
    match (op, side, class) {
        // Union (A ∪ B): keep outside of both; keep coplanar-same from A only; drop coplanar-opposite (internal wall).
        (CsgOperation::Union, MeshSide::A, SolidClassification::Outside) => Some(false),
        (CsgOperation::Union, MeshSide::A, SolidClassification::CoplanarSame) => Some(false),
        (CsgOperation::Union, MeshSide::B, SolidClassification::Outside) => Some(false),

        // Difference (A \ B): keep A outside + A coplanar-opposite (external flush contact); keep B inside flipped!
        (CsgOperation::Difference, MeshSide::A, SolidClassification::Outside) => Some(false),
        (CsgOperation::Difference, MeshSide::A, SolidClassification::CoplanarOpposite) => {
            Some(false)
        }
        (CsgOperation::Difference, MeshSide::B, SolidClassification::Inside) => Some(true),

        // Intersection (A ∩ B): keep inside of both; keep coplanar-same from A only.
        (CsgOperation::Intersection, MeshSide::A, SolidClassification::Inside) => Some(false),
        (CsgOperation::Intersection, MeshSide::A, SolidClassification::CoplanarSame) => Some(false),
        (CsgOperation::Intersection, MeshSide::B, SolidClassification::Inside) => Some(false),

        _ => None,
    }
}

#[derive(Default)]
struct TriConstraints {
    segments: Vec<(usize, usize)>,
    points: Vec<usize>,
}

fn extract_input_triangles(
    mesh: &PolyMesh,
    rel_mat: DMat4,
    flip_winding: bool,
    pool: &mut VertexPool,
    orig_to_pool: &mut Vec<usize>,
) -> Result<Vec<InputTri>, CoreError> {
    orig_to_pool.clear();
    orig_to_pool.resize(mesh.vertices.len(), usize::MAX);
    let mut tris = Vec::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        let len = face.vertices.len();
        if len < 3 {
            continue;
        }
        let Some(&i0) = face.vertices.first() else {
            continue;
        };
        let Some(&raw0) = mesh.vertices.get(i0) else {
            return Err(CoreError::OutOfBounds);
        };
        if !raw0.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        for fan in 1..(len - 1) {
            let (Some(&i1), Some(&i2)) = (face.vertices.get(fan), face.vertices.get(fan + 1))
            else {
                return Err(CoreError::OutOfBounds);
            };
            let (Some(&raw1), Some(&raw2)) = (mesh.vertices.get(i1), mesh.vertices.get(i2)) else {
                return Err(CoreError::OutOfBounds);
            };
            if !raw1.is_finite() || !raw2.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let p0 = rel_mat.transform_point3(raw0.as_dvec3());
            let (p1, p2, o1, o2) = if flip_winding {
                (
                    rel_mat.transform_point3(raw2.as_dvec3()),
                    rel_mat.transform_point3(raw1.as_dvec3()),
                    i2,
                    i1,
                )
            } else {
                (
                    rel_mat.transform_point3(raw1.as_dvec3()),
                    rel_mat.transform_point3(raw2.as_dvec3()),
                    i1,
                    i2,
                )
            };
            let cross = (p1 - p0).cross(p2 - p0);
            let len_sq = cross.length_squared();
            if !len_sq.is_finite() || len_sq < 1e-14 {
                continue;
            }
            let v0 = pool.snap_or_insert(p0);
            let v1 = pool.snap_or_insert(p1);
            let v2 = pool.snap_or_insert(p2);
            orig_to_pool[i0] = v0;
            orig_to_pool[o1] = v1;
            orig_to_pool[o2] = v2;
            if v0 == v1 || v1 == v2 || v2 == v0 {
                continue;
            }
            let q0 = pool.positions[v0];
            let q1 = pool.positions[v1];
            let q2 = pool.positions[v2];
            let qcross = (q1 - q0).cross(q2 - q0);
            if qcross.length_squared() < 1e-14 {
                continue;
            }
            let normal = qcross.normalize();
            let d = normal.dot(q0);
            tris.push(InputTri {
                verts: [v0, v1, v2],
                orig_face: fi,
                normal,
                d,
                aabb_min: q0.min(q1).min(q2),
                aabb_max: q0.max(q1).max(q2),
                material: face.material,
            });
            if tris.len() > MAX_CSG_INPUT_TRIANGLES {
                return Err(CoreError::OutOfBounds);
            }
        }
    }
    Ok(tris)
}

/// Computes the 2D orthonormal frame `(origin, u, v)` for triangle `(p0, p1, p2)` with normal `n`.
fn triangle_frame_2d(p0: DVec3, p1: DVec3, normal: DVec3) -> (DVec3, DVec3, DVec3) {
    let mut u = p1 - p0;
    u -= normal * u.dot(normal);
    if u.length_squared() < 1e-16 {
        let fallback = if normal.y.abs() < 0.9 {
            DVec3::Y
        } else {
            DVec3::X
        };
        u = fallback.cross(normal);
    }
    let u = u.normalize();
    let v = normal.cross(u).normalize();
    (p0, u, v)
}

#[inline]
fn proj_2d(p: DVec3, origin: DVec3, u: DVec3, v: DVec3) -> DVec2 {
    let d = p - origin;
    DVec2::new(d.dot(u), d.dot(v))
}

#[inline]
fn orient_2d(a: DVec2, b: DVec2, c: DVec2) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

/// Clips 2D segment `(s0, s1)` against CCW triangle `(t0, t1, t2)` returning `Some((u0, u1))`
/// parametric interval in `[0, 1]`.
fn clip_segment_2d_to_triangle(s0: DVec2, s1: DVec2, tri: [DVec2; 3]) -> Option<(f64, f64)> {
    let mut t_min = 0.0_f64;
    let mut t_max = 1.0_f64;
    let d = s1 - s0;
    for k in 0..3 {
        let a = tri[k];
        let b = tri[(k + 1) % 3];
        let e = b - a;
        // Inward normal for CCW triangle: (-e.y, e.x)
        let n = DVec2::new(-e.y, e.x);
        let num = n.dot(s0 - a);
        let den = n.dot(d);
        if den.abs() < 1e-12 {
            if num < -1e-7 {
                return None;
            }
            continue;
        }
        let t = -num / den;
        if den > 0.0 {
            // Entering half-plane
            t_min = t_min.max(t);
        } else {
            // Leaving half-plane
            t_max = t_max.min(t);
        }
        if t_min > t_max + 1e-7 {
            return None;
        }
    }
    let u0 = t_min.clamp(0.0, 1.0);
    let u1 = t_max.clamp(0.0, 1.0);
    if u1 + 1e-7 < u0 {
        return None;
    }
    Some((u0, u1.max(u0)))
}

fn intersect_tri_plane_interval(
    pts: [DVec3; 3],
    dists: [f64; 3],
    line_dir: DVec3,
) -> Option<(f64, DVec3, f64, DVec3)> {
    let mut hits: [(f64, DVec3); 6] = [(0.0, DVec3::ZERO); 6];
    let mut count = 0usize;
    for i in 0..3 {
        let j = (i + 1) % 3;
        let di = dists[i];
        let dj = dists[j];
        if di == 0.0 {
            hits[count] = (pts[i].dot(line_dir), pts[i]);
            count += 1;
        }
        if (di > 0.0 && dj < 0.0) || (di < 0.0 && dj > 0.0) {
            let t = di / (di - dj);
            let p = pts[i] + (pts[j] - pts[i]) * t;
            hits[count] = (p.dot(line_dir), p);
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    let mut min_t = hits[0].0;
    let mut min_p = hits[0].1;
    let mut max_t = hits[0].0;
    let mut max_p = hits[0].1;
    for &(t, p) in &hits[1..count] {
        if t < min_t {
            min_t = t;
            min_p = p;
        }
        if t > max_t {
            max_t = t;
            max_p = p;
        }
    }
    Some((min_t, min_p, max_t, max_p))
}

/// Computes exact intersection constraints between `tri_a` and `tri_b` and records them into
/// `cons_a` and `cons_b`.
fn record_tri_tri_intersection(
    tri_a: &InputTri,
    tri_b: &InputTri,
    pool: &mut VertexPool,
    cons_a: &mut TriConstraints,
    cons_b: &mut TriConstraints,
) {
    let pa = [
        pool.positions[tri_a.verts[0]],
        pool.positions[tri_a.verts[1]],
        pool.positions[tri_a.verts[2]],
    ];
    let pb = [
        pool.positions[tri_b.verts[0]],
        pool.positions[tri_b.verts[1]],
        pool.positions[tri_b.verts[2]],
    ];

    let mut db = [
        tri_a.normal.dot(pb[0]) - tri_a.d,
        tri_a.normal.dot(pb[1]) - tri_a.d,
        tri_a.normal.dot(pb[2]) - tri_a.d,
    ];
    for x in &mut db {
        if x.abs() < PLANE_EPS {
            *x = 0.0;
        }
    }
    if (db[0] > 0.0 && db[1] > 0.0 && db[2] > 0.0) || (db[0] < 0.0 && db[1] < 0.0 && db[2] < 0.0) {
        return;
    }

    let mut da = [
        tri_b.normal.dot(pa[0]) - tri_b.d,
        tri_b.normal.dot(pa[1]) - tri_b.d,
        tri_b.normal.dot(pa[2]) - tri_b.d,
    ];
    for x in &mut da {
        if x.abs() < PLANE_EPS {
            *x = 0.0;
        }
    }
    if (da[0] > 0.0 && da[1] > 0.0 && da[2] > 0.0) || (da[0] < 0.0 && da[1] < 0.0 && da[2] < 0.0) {
        return;
    }

    let line_raw = tri_a.normal.cross(tri_b.normal);
    if line_raw.length_squared() < 1e-10 {
        // Coplanar triangles: only interact when both planes coincide.
        if db[0] != 0.0 || db[1] != 0.0 || db[2] != 0.0 {
            return;
        }
        let (orig, u, v) = triangle_frame_2d(pa[0], pa[1], tri_a.normal);
        let a2 = [
            proj_2d(pa[0], orig, u, v),
            proj_2d(pa[1], orig, u, v),
            proj_2d(pa[2], orig, u, v),
        ];
        let mut b2 = [
            proj_2d(pb[0], orig, u, v),
            proj_2d(pb[1], orig, u, v),
            proj_2d(pb[2], orig, u, v),
        ];
        // Ensure b2 is CCW in tri_a's frame for clipping A's edges against B.
        let b2_ccw = if orient_2d(b2[0], b2[1], b2[2]) < 0.0 {
            b2.swap(1, 2);
            b2
        } else {
            b2
        };
        let pb_raw_2d = [
            proj_2d(pb[0], orig, u, v),
            proj_2d(pb[1], orig, u, v),
            proj_2d(pb[2], orig, u, v),
        ];

        // Clip B's edges against A
        for k in 0..3 {
            let kn = (k + 1) % 3;
            if let Some((u0, u1)) = clip_segment_2d_to_triangle(pb_raw_2d[k], pb_raw_2d[kn], a2) {
                let p0 = pb[k] + (pb[kn] - pb[k]) * u0;
                let p1 = pb[k] + (pb[kn] - pb[k]) * u1;
                let v0 = pool.snap_or_insert(p0);
                let v1 = pool.snap_or_insert(p1);
                if v0 != v1 {
                    cons_a.segments.push((v0, v1));
                    cons_b.segments.push((v0, v1));
                } else {
                    cons_a.points.push(v0);
                    cons_b.points.push(v0);
                }
            }
        }
        // Clip A's edges against B
        for k in 0..3 {
            let kn = (k + 1) % 3;
            if let Some((u0, u1)) = clip_segment_2d_to_triangle(a2[k], a2[kn], b2_ccw) {
                let p0 = pa[k] + (pa[kn] - pa[k]) * u0;
                let p1 = pa[k] + (pa[kn] - pa[k]) * u1;
                let v0 = pool.snap_or_insert(p0);
                let v1 = pool.snap_or_insert(p1);
                if v0 != v1 {
                    cons_b.segments.push((v0, v1));
                    cons_a.segments.push((v0, v1));
                } else {
                    cons_b.points.push(v0);
                    cons_a.points.push(v0);
                }
            }
        }
        return;
    }

    // Non-coplanar intersection along line `L = nA × nB`.
    let line_dir = line_raw.normalize();
    let Some((ta0, pa0, ta1, pa1)) = intersect_tri_plane_interval(pa, da, line_dir) else {
        return;
    };
    let Some((tb0, pb0, tb1, pb1)) = intersect_tri_plane_interval(pb, db, line_dir) else {
        return;
    };

    let (t0, p0) = if ta0 >= tb0 { (ta0, pa0) } else { (tb0, pb0) };
    let (t1, p1) = if ta1 <= tb1 { (ta1, pa1) } else { (tb1, pb1) };
    if t1 + SEG_EPS < t0 {
        return;
    }
    if t1 - t0 > SEG_EPS {
        let v0 = pool.snap_or_insert(p0);
        let v1 = pool.snap_or_insert(p1);
        if v0 != v1 {
            cons_a.segments.push((v0, v1));
            cons_b.segments.push((v0, v1));
        } else {
            cons_a.points.push(v0);
            cons_b.points.push(v0);
        }
    } else {
        let mid = 0.5 * (p0 + p1);
        let vm = pool.snap_or_insert(mid);
        cons_a.points.push(vm);
        cons_b.points.push(vm);
    }
}

/// Checks if point `p` lies strictly on the open 3D segment `(a, b)` within `tol`.
fn point_on_open_segment_3d(p: DVec3, a: DVec3, b: DVec3, tol: f64) -> bool {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-14 {
        return false;
    }
    let t = (p - a).dot(ab) / len_sq;
    if t <= 1e-6 || t >= 1.0 - 1e-6 {
        return false;
    }
    let proj = a + ab * t;
    proj.distance_squared(p) <= tol * tol
}

fn collect_edge_splits(
    tris: &[InputTri],
    constraints: &[TriConstraints],
    pool: &VertexPool,
    edge_splits: &mut BTreeMap<(usize, usize), BTreeSet<usize>>,
) {
    let mut candidate_verts = BTreeSet::new();
    for (ti, tri) in tris.iter().enumerate() {
        candidate_verts.clear();
        for &(a, b) in &constraints[ti].segments {
            candidate_verts.insert(a);
            candidate_verts.insert(b);
        }
        for &p in &constraints[ti].points {
            candidate_verts.insert(p);
        }
        if candidate_verts.is_empty() {
            continue;
        }
        for k in 0..3 {
            let ea = tri.verts[k];
            let eb = tri.verts[(k + 1) % 3];
            let pa = pool.positions[ea];
            let pb = pool.positions[eb];
            let ce = canon_edge(ea, eb);
            for &vid in &candidate_verts {
                if vid == ea || vid == eb {
                    continue;
                }
                if point_on_open_segment_3d(pool.positions[vid], pa, pb, WELD_TOL * 2.0) {
                    edge_splits.entry(ce).or_default().insert(vid);
                }
            }
        }
    }
}

/// 2D proper open-segment intersection `(a, b)` vs `(c, d)` returning `(t_ab, t_cd)` in `(0, 1)`.
fn segment_proper_intersect_2d(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> Option<(f64, f64)> {
    let ab = b - a;
    let cd = d - c;
    let denom = ab.x * cd.y - ab.y * cd.x;
    if denom.abs() < 1e-12 {
        return None;
    }
    let ac = c - a;
    let t = (ac.x * cd.y - ac.y * cd.x) / denom;
    let s = (ac.x * ab.y - ac.y * ab.x) / denom;
    const MARGIN: f64 = 1e-6;
    if t > MARGIN && t < 1.0 - MARGIN && s > MARGIN && s < 1.0 - MARGIN {
        Some((t, s))
    } else {
        None
    }
}

#[inline]
fn point_on_open_segment_2d(p: DVec2, a: DVec2, b: DVec2, tol: f64) -> Option<f64> {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-16 {
        return None;
    }
    let t = (p - a).dot(ab) / len_sq;
    if t <= 1e-6 || t >= 1.0 - 1e-6 {
        return None;
    }
    let proj = a + ab * t;
    if proj.distance_squared(p) <= tol * tol {
        Some(t)
    } else {
        None
    }
}

#[inline]
fn point_in_tri_2d_inclusive(p: DVec2, a: DVec2, b: DVec2, c: DVec2, eps: f64) -> bool {
    orient_2d(a, b, p) >= -eps && orient_2d(b, c, p) >= -eps && orient_2d(c, a, p) >= -eps
}

/// Ear-clips a CCW simple polygon `poly` into CCW triangles, preferring the highest-quality ear.
fn ear_clip_polygon_2d(poly: &[usize], pts: &[DVec2], out: &mut Vec<[usize; 3]>) {
    let mut ring = poly.to_vec();
    // Strip consecutive duplicates
    let mut i = 0;
    while i < ring.len() && ring.len() >= 3 {
        let next = (i + 1) % ring.len();
        if ring[i] == ring[next] {
            ring.remove(next);
        } else {
            i += 1;
        }
    }
    while ring.len() > 3 {
        let n = ring.len();
        let mut best_ear: Option<(usize, f64)> = None;
        for idx in 0..n {
            let prev = ring[(idx + n - 1) % n];
            let curr = ring[idx];
            let next = ring[(idx + 1) % n];
            let a = pts[prev];
            let b = pts[curr];
            let c = pts[next];
            let area2 = orient_2d(a, b, c);
            if area2 <= 1e-11 {
                continue;
            }
            let mut blocked = false;
            for (k, &m) in ring.iter().enumerate() {
                if k == idx || m == prev || m == curr || m == next {
                    continue;
                }
                if point_in_tri_2d_inclusive(pts[m], a, b, c, 1e-9) {
                    blocked = true;
                    break;
                }
            }
            if !blocked {
                let perim = a.distance(b) + b.distance(c) + c.distance(a);
                let quality = if perim > 1e-12 {
                    area2 / (perim * perim)
                } else {
                    0.0
                };
                if best_ear.is_none_or(|(_, bq)| quality > bq) {
                    best_ear = Some((idx, quality));
                }
            }
        }
        let chosen = match best_ear {
            Some((idx, _)) => idx,
            None => {
                // Numerical degeneracy fallback: clip corner with largest positive orientation.
                let mut fb_idx = 0usize;
                let mut fb_area = f64::NEG_INFINITY;
                for idx in 0..n {
                    let prev = ring[(idx + n - 1) % n];
                    let curr = ring[idx];
                    let next = ring[(idx + 1) % n];
                    let a2 = orient_2d(pts[prev], pts[curr], pts[next]);
                    if a2 > fb_area {
                        fb_area = a2;
                        fb_idx = idx;
                    }
                }
                fb_idx
            }
        };
        let prev = ring[(chosen + n - 1) % n];
        let curr = ring[chosen];
        let next = ring[(chosen + 1) % n];
        if orient_2d(pts[prev], pts[curr], pts[next]) > 1e-12 {
            out.push([prev, curr, next]);
        }
        ring.remove(chosen);
    }
    if ring.len() == 3 && orient_2d(pts[ring[0]], pts[ring[1]], pts[ring[2]]) > 1e-12 {
        out.push([ring[0], ring[1], ring[2]]);
    }
}

type EdgeSplitEntry = ((usize, usize), usize);
type SubdividedTriOutput = (Vec<[usize; 3]>, Vec<EdgeSplitEntry>);

/// Constrained 2D PSLG triangulation of a single triangle `tri` with boundary edge splits and
/// interior intersection segments. Returns global-vertex-indexed sub-triangles and any newly
/// discovered boundary edge splits to propagate to neighbor triangles.
fn subdivide_constrained_triangle(
    tri: &InputTri,
    cons: &TriConstraints,
    edge_splits: &BTreeMap<(usize, usize), BTreeSet<usize>>,
    pool: &mut VertexPool,
) -> SubdividedTriOutput {
    let e0 = canon_edge(tri.verts[0], tri.verts[1]);
    let e1 = canon_edge(tri.verts[1], tri.verts[2]);
    let e2 = canon_edge(tri.verts[2], tri.verts[0]);
    let has_splits = edge_splits.contains_key(&e0)
        || edge_splits.contains_key(&e1)
        || edge_splits.contains_key(&e2);
    if cons.segments.is_empty() && cons.points.is_empty() && !has_splits {
        return (vec![tri.verts], Vec::new());
    }

    let p0 = pool.positions[tri.verts[0]];
    let p1 = pool.positions[tri.verts[1]];
    let p2 = pool.positions[tri.verts[2]];
    let max_edge = p0
        .distance(p1)
        .max(p1.distance(p2))
        .max(p2.distance(p0))
        .max(1e-6);
    let inv_scale = 1.0 / max_edge;
    let (orig, u_ax, v_ax) = triangle_frame_2d(p0, p1, tri.normal);
    let to_2d = |p: DVec3| proj_2d(p, orig, u_ax, v_ax) * inv_scale;

    let mut local_to_global: Vec<usize> = vec![tri.verts[0], tri.verts[1], tri.verts[2]];
    let mut global_to_local: BTreeMap<usize, usize> = BTreeMap::new();
    let mut pts_2d: Vec<DVec2> = vec![to_2d(p0), to_2d(p1), to_2d(p2)];
    for (li, &gi) in local_to_global.iter().enumerate() {
        global_to_local.insert(gi, li);
    }

    let add_global_vert = |gi: usize,
                           pool_ref: &VertexPool,
                           l2g: &mut Vec<usize>,
                           g2l: &mut BTreeMap<usize, usize>,
                           p2d: &mut Vec<DVec2>|
     -> Option<usize> {
        if let Some(&li) = g2l.get(&gi) {
            return Some(li);
        }
        let q = to_2d(pool_ref.positions[gi]);
        // Only admit vertices that lie on or inside triangle `tri` (within small tolerance).
        if !point_in_tri_2d_inclusive(q, p2d[0], p2d[1], p2d[2], 1e-4) {
            return None;
        }
        // Merge near-duplicate 2D projections to existing local vertex if closer than 1e-6.
        for (li, &ex) in p2d.iter().enumerate() {
            if ex.distance_squared(q) < 1e-12 {
                g2l.insert(gi, li);
                return Some(li);
            }
        }
        let li = l2g.len();
        l2g.push(gi);
        g2l.insert(gi, li);
        p2d.push(q);
        Some(li)
    };

    // Admit edge split vertices
    for ce in [e0, e1, e2] {
        if let Some(set) = edge_splits.get(&ce) {
            for &vid in set {
                let _ = add_global_vert(
                    vid,
                    pool,
                    &mut local_to_global,
                    &mut global_to_local,
                    &mut pts_2d,
                );
            }
        }
    }
    // Admit constraint points
    for &vid in &cons.points {
        let _ = add_global_vert(
            vid,
            pool,
            &mut local_to_global,
            &mut global_to_local,
            &mut pts_2d,
        );
    }
    // Admit constraint segments (plus boundary edges)
    let mut raw_segments: Vec<(usize, usize)> = vec![(0, 1), (1, 2), (2, 0)];
    for &(ga, gb) in &cons.segments {
        if let (Some(la), Some(lb)) = (
            add_global_vert(
                ga,
                pool,
                &mut local_to_global,
                &mut global_to_local,
                &mut pts_2d,
            ),
            add_global_vert(
                gb,
                pool,
                &mut local_to_global,
                &mut global_to_local,
                &mut pts_2d,
            ),
        ) {
            if la != lb {
                raw_segments.push(canon_edge(la, lb));
            }
        }
    }
    raw_segments.sort_unstable();
    raw_segments.dedup();

    // Step 1: PSLG noding — find all proper 2D crossings between constraint segments.
    let mut new_edge_splits: Vec<((usize, usize), usize)> = Vec::new();
    let seg_count = raw_segments.len();
    for i in 0..seg_count {
        for j in (i + 1)..seg_count {
            let (a, b) = raw_segments[i];
            let (c, d) = raw_segments[j];
            if a == c || a == d || b == c || b == d {
                continue;
            }
            if let Some((t_ab, _)) =
                segment_proper_intersect_2d(pts_2d[a], pts_2d[b], pts_2d[c], pts_2d[d])
            {
                let pa3 = pool.positions[local_to_global[a]];
                let pb3 = pool.positions[local_to_global[b]];
                let p3 = pa3 + (pb3 - pa3) * t_ab;
                let gx = pool.snap_or_insert(p3);
                let _ = add_global_vert(
                    gx,
                    pool,
                    &mut local_to_global,
                    &mut global_to_local,
                    &mut pts_2d,
                );
            }
        }
    }

    // Check if any local vertex >= 3 lies on one of the 3 outer edges (for neighbor propagation).
    for &gi in local_to_global.iter().skip(3) {
        let p3 = pool.positions[gi];
        for (k, ce) in [e0, e1, e2].into_iter().enumerate() {
            let ea = tri.verts[k];
            let eb = tri.verts[(k + 1) % 3];
            if gi != ea
                && gi != eb
                && point_on_open_segment_3d(
                    p3,
                    pool.positions[ea],
                    pool.positions[eb],
                    WELD_TOL * 2.0,
                )
            {
                let already = edge_splits.get(&ce).is_some_and(|set| set.contains(&gi));
                if !already {
                    new_edge_splits.push((ce, gi));
                }
            }
        }
    }

    // Step 2: Split every raw segment at all local vertices lying on it -> atomic non-crossing segments.
    const NODE_TOL_2D: f64 = 1e-5;
    let mut atomic_segments: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut split_pts: Vec<(f64, usize)> = Vec::new();
    for &(a, b) in &raw_segments {
        split_pts.clear();
        for li in 0..pts_2d.len() {
            if li == a || li == b {
                continue;
            }
            if let Some(t) = point_on_open_segment_2d(pts_2d[li], pts_2d[a], pts_2d[b], NODE_TOL_2D)
            {
                split_pts.push((t, li));
            }
        }
        split_pts.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut prev = a;
        for &(_, mid) in &split_pts {
            if prev != mid {
                atomic_segments.insert(canon_edge(prev, mid));
                prev = mid;
            }
        }
        if prev != b {
            atomic_segments.insert(canon_edge(prev, b));
        }
    }

    // Step 3: Incremental vertex insertion starting from root triangle [0, 1, 2].
    let mut local_tris: Vec<[usize; 3]> = vec![[0, 1, 2]];
    const EDGE_SPLIT_TOL: f64 = 1e-5;
    for vi in 3..pts_2d.len() {
        let p = pts_2d[vi];
        // 3a. Check if `vi` lies on any existing triangle edge.
        let mut split_edge: Option<(usize, usize)> = None;
        let mut best_edge_dist = EDGE_SPLIT_TOL * EDGE_SPLIT_TOL;
        for t in &local_tris {
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                let pa = pts_2d[a];
                let pb = pts_2d[b];
                let ab = pb - pa;
                let l2 = ab.length_squared();
                if l2 < 1e-16 {
                    continue;
                }
                let proj_t = (p - pa).dot(ab) / l2;
                if proj_t > 1e-6 && proj_t < 1.0 - 1e-6 {
                    let d2 = (pa + ab * proj_t).distance_squared(p);
                    if d2 < best_edge_dist {
                        best_edge_dist = d2;
                        split_edge = Some(canon_edge(a, b));
                    }
                }
            }
        }

        if let Some(se) = split_edge {
            let mut next_tris = Vec::with_capacity(local_tris.len() + 2);
            for t in local_tris {
                let mut matched_slot = None;
                for k in 0..3 {
                    if canon_edge(t[k], t[(k + 1) % 3]) == se {
                        matched_slot = Some(k);
                        break;
                    }
                }
                if let Some(k) = matched_slot {
                    let a = t[k];
                    let b = t[(k + 1) % 3];
                    let c = t[(k + 2) % 3];
                    if orient_2d(pts_2d[a], pts_2d[vi], pts_2d[c]) > 1e-12 {
                        next_tris.push([a, vi, c]);
                    }
                    if orient_2d(pts_2d[vi], pts_2d[b], pts_2d[c]) > 1e-12 {
                        next_tris.push([vi, b, c]);
                    }
                } else {
                    next_tris.push(t);
                }
            }
            local_tris = next_tris;
            continue;
        }

        // 3b. Locate enclosing triangle strictly containing `vi`.
        let mut enclosing: Option<(usize, f64)> = None;
        for (ti, t) in local_tris.iter().enumerate() {
            let o0 = orient_2d(pts_2d[t[0]], pts_2d[t[1]], p);
            let o1 = orient_2d(pts_2d[t[1]], pts_2d[t[2]], p);
            let o2 = orient_2d(pts_2d[t[2]], pts_2d[t[0]], p);
            let min_o = o0.min(o1).min(o2);
            if min_o >= -1e-6 && enclosing.is_none_or(|(_, bm)| min_o > bm) {
                enclosing = Some((ti, min_o));
            }
        }
        if let Some((ti, _)) = enclosing {
            let [a, b, c] = local_tris.swap_remove(ti);
            for cand in [[a, b, vi], [b, c, vi], [c, a, vi]] {
                if orient_2d(pts_2d[cand[0]], pts_2d[cand[1]], pts_2d[cand[2]]) > 1e-12 {
                    local_tris.push(cand);
                }
            }
        }
    }

    // Step 4: Enforce every atomic constraint segment via cavity removal + pocket ear-clipping.
    for &(u, v) in &atomic_segments {
        let target_ce = canon_edge(u, v);
        let already_present = local_tris.iter().any(|t| {
            canon_edge(t[0], t[1]) == target_ce
                || canon_edge(t[1], t[2]) == target_ce
                || canon_edge(t[2], t[0]) == target_ce
        });
        if already_present {
            continue;
        }

        // Identify all triangles with at least one edge properly crossed by open segment `(u, v)`.
        let pu = pts_2d[u];
        let pv = pts_2d[v];
        let mut crossed_indices = Vec::new();
        for (ti, t) in local_tris.iter().enumerate() {
            let mut crosses = false;
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                if a == u || a == v || b == u || b == v {
                    continue;
                }
                if segment_proper_intersect_2d(pu, pv, pts_2d[a], pts_2d[b]).is_some() {
                    crosses = true;
                    break;
                }
            }
            if crosses {
                crossed_indices.push(ti);
            }
        }
        if crossed_indices.is_empty() {
            continue;
        }

        let crossed_set: BTreeSet<usize> = crossed_indices.iter().copied().collect();
        let mut removed_tris = Vec::with_capacity(crossed_indices.len());
        let mut kept_tris = Vec::with_capacity(local_tris.len());
        for (ti, t) in local_tris.into_iter().enumerate() {
            if crossed_set.contains(&ti) {
                removed_tris.push(t);
            } else {
                kept_tris.push(t);
            }
        }

        // Extract directed CCW boundary edges of the cavity polygon (canceling interior opposite half-edges).
        let mut directed_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
        for t in &removed_tris {
            for k in 0..3 {
                let a = t[k];
                let b = t[(k + 1) % 3];
                if !directed_edges.remove(&(b, a)) {
                    directed_edges.insert((a, b));
                }
            }
        }

        let mut next_map: BTreeMap<usize, usize> = BTreeMap::new();
        let mut valid_cycle = true;
        for &(a, b) in &directed_edges {
            if next_map.insert(a, b).is_some() {
                valid_cycle = false;
                break;
            }
        }
        if !valid_cycle || !next_map.contains_key(&u) || !next_map.contains_key(&v) {
            // Restore if cavity wasn't a simple cycle (defensive guard).
            kept_tris.extend(removed_tris);
            local_tris = kept_tris;
            continue;
        }

        // Walk right pocket `u -> ... -> v` and left pocket `v -> ... -> u`.
        let walk_chain = |start: usize, end: usize| -> Option<Vec<usize>> {
            let mut chain = vec![start];
            let mut cur = start;
            let max_steps = next_map.len() + 1;
            for _ in 0..max_steps {
                let &nxt = next_map.get(&cur)?;
                chain.push(nxt);
                if nxt == end {
                    return Some(chain);
                }
                cur = nxt;
            }
            None
        };

        if let (Some(pocket_right), Some(pocket_left)) = (walk_chain(u, v), walk_chain(v, u)) {
            ear_clip_polygon_2d(&pocket_right, &pts_2d, &mut kept_tris);
            ear_clip_polygon_2d(&pocket_left, &pts_2d, &mut kept_tris);
            local_tris = kept_tris;
        } else {
            kept_tris.extend(removed_tris);
            local_tris = kept_tris;
        }
    }

    let mut out_tris = Vec::with_capacity(local_tris.len());
    for [a, b, c] in local_tris {
        let ga = local_to_global[a];
        let gb = local_to_global[b];
        let gc = local_to_global[c];
        if ga == gb || gb == gc || gc == ga {
            continue;
        }
        let cross = (pool.positions[gb] - pool.positions[ga])
            .cross(pool.positions[gc] - pool.positions[ga]);
        if cross.length_squared() > 1e-14 {
            out_tris.push([ga, gb, gc]);
        }
    }
    (out_tris, new_edge_splits)
}

fn count_boundary_edges(mesh: &PolyMesh) -> usize {
    super::topology::count_mesh_boundary_edges(mesh)
}

fn tri_quality_d(a: DVec3, b: DVec3, c: DVec3) -> f64 {
    let area2 = (b - a).cross(c - a).length();
    if !area2.is_finite() || area2 <= 1e-14 {
        return 0.0;
    }
    let perim = a.distance(b) + b.distance(c) + c.distance(a);
    if perim > 1e-12 {
        (0.5 * area2) / (perim * perim)
    } else {
        0.0
    }
}

/// Eliminates sliver triangles along the CSG intersection seam using manifold-safe edge flips
/// (for obtuse cap slivers) and link-conditioned short-edge collapses (for needle slivers), while
/// keeping all vertices and boundary edges of preserved untouched faces strictly pinned (`#12`).
fn cleanup_csg_slivers(
    positions: &[DVec3],
    seam_tris: &mut Vec<([usize; 3], PaletteIndex)>,
    preserved_edges: &BTreeSet<(usize, usize)>,
    pinned_verts: &BTreeSet<usize>,
) {
    const SLIVER_THRESH: f64 = 1.5e-3;
    if seam_tris.len() < 2 {
        return;
    }

    let has_any_sliver = |tris: &[([usize; 3], PaletteIndex)]| -> bool {
        tris.iter().any(|(v, _)| {
            tri_quality_d(positions[v[0]], positions[v[1]], positions[v[2]]) < SLIVER_THRESH
        })
    };
    if !has_any_sliver(seam_tris) {
        return;
    }

    // Build full static adjacency for preserved faces (immutable during seam cleanup).
    let mut preserved_adj: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for &(u, v) in preserved_edges {
        preserved_adj.entry(u).or_default().insert(v);
        preserved_adj.entry(v).or_default().insert(u);
    }

    // Pass A: Manifold-safe edge flips on obtuse cap slivers.
    type SeamEdgeIncidence = Vec<(usize, usize, usize)>;
    for _pass in 0..4 {
        let mut edge_map: BTreeMap<(usize, usize), SeamEdgeIncidence> = BTreeMap::new();
        for (ti, (v, _)) in seam_tris.iter().enumerate() {
            for k in 0..3 {
                let a = v[k];
                let b = v[(k + 1) % 3];
                edge_map
                    .entry(canon_edge(a, b))
                    .or_default()
                    .push((ti, a, b));
            }
        }
        let mut flipped_any = false;
        let mut touched: BTreeSet<usize> = BTreeSet::new();
        let n = seam_tris.len();
        for ti in 0..n {
            if touched.contains(&ti) {
                continue;
            }
            let (v0, mat0) = seam_tris[ti];
            let q0 = tri_quality_d(positions[v0[0]], positions[v0[1]], positions[v0[2]]);
            if q0 >= SLIVER_THRESH {
                continue;
            }
            // Pick the longest edge of the sliver triangle as flip candidate.
            let mut best_k = 0usize;
            let mut best_len_sq = -1.0_f64;
            for k in 0..3 {
                let l2 = positions[v0[k]].distance_squared(positions[v0[(k + 1) % 3]]);
                if l2 > best_len_sq {
                    best_len_sq = l2;
                    best_k = k;
                }
            }
            let a = v0[best_k];
            let b = v0[(best_k + 1) % 3];
            let opp0 = v0[(best_k + 2) % 3];
            let ce = canon_edge(a, b);
            if preserved_edges.contains(&ce) {
                continue;
            }
            let Some(inc) = edge_map.get(&ce) else {
                continue;
            };
            if inc.len() != 2 {
                continue;
            }
            let other = if inc[0].0 == ti { inc[1] } else { inc[0] };
            let (tj, oa, ob) = other;
            if touched.contains(&tj) || tj == ti || !(oa == b && ob == a) {
                continue;
            }
            let (v1, mat1) = seam_tris[tj];
            if mat0 != mat1 {
                continue;
            }
            let Some(&opp1) = v1.iter().find(|&&vi| vi != a && vi != b) else {
                continue;
            };
            if opp0 == opp1 {
                continue;
            }
            let new_ce = canon_edge(opp0, opp1);
            if preserved_edges.contains(&new_ce) || edge_map.contains_key(&new_ce) {
                continue;
            }
            let q1 = tri_quality_d(positions[v1[0]], positions[v1[1]], positions[v1[2]]);
            let n1_raw =
                (positions[v1[1]] - positions[v1[0]]).cross(positions[v1[2]] - positions[v1[0]]);
            let n1_len = n1_raw.length();
            if n1_len <= 1e-12 {
                continue;
            }
            let n_ref = n1_raw / n1_len;

            // Flipped pair preserving CCW orientation of (a,b,opp0) + (b,a,opp1):
            // (a, opp1, opp0) and (opp1, b, opp0).
            let nt0 = [a, opp1, opp0];
            let nt1 = [opp1, b, opp0];
            let nn0 = (positions[nt0[1]] - positions[nt0[0]])
                .cross(positions[nt0[2]] - positions[nt0[0]]);
            let nn1 = (positions[nt1[1]] - positions[nt1[0]])
                .cross(positions[nt1[2]] - positions[nt1[0]]);
            let nl0 = nn0.length();
            let nl1 = nn1.length();
            if nl0 <= 1e-12 || nl1 <= 1e-12 {
                continue;
            }
            if (nn0 / nl0).dot(n_ref) < 0.35 || (nn1 / nl1).dot(n_ref) < 0.35 {
                continue;
            }
            let nq0 = tri_quality_d(positions[nt0[0]], positions[nt0[1]], positions[nt0[2]]);
            let nq1 = tri_quality_d(positions[nt1[0]], positions[nt1[1]], positions[nt1[2]]);
            if nq0.min(nq1) > q0.min(q1) + 1e-4 {
                seam_tris[ti].0 = nt0;
                seam_tris[tj].0 = nt1;
                touched.insert(ti);
                touched.insert(tj);
                flipped_any = true;
            }
        }
        if !flipped_any {
            break;
        }
    }

    // Pass B: Link-conditioned short-edge collapse for needle slivers.
    for _pass in 0..8 {
        if !has_any_sliver(seam_tris) {
            break;
        }
        let mut collapsed_any = false;
        let mut ti = 0usize;
        while ti < seam_tris.len() {
            let (v, _) = seam_tris[ti];
            let q = tri_quality_d(positions[v[0]], positions[v[1]], positions[v[2]]);
            if q >= SLIVER_THRESH {
                ti += 1;
                continue;
            }
            // Pick shortest edge of the sliver triangle.
            let mut edges_by_len = [
                (
                    positions[v[0]].distance_squared(positions[v[1]]),
                    v[0],
                    v[1],
                ),
                (
                    positions[v[1]].distance_squared(positions[v[2]]),
                    v[1],
                    v[2],
                ),
                (
                    positions[v[2]].distance_squared(positions[v[0]]),
                    v[2],
                    v[0],
                ),
            ];
            edges_by_len.sort_by(|x, y| x.0.total_cmp(&y.0));

            let mut did_collapse = false;
            for &(_, a, b) in &edges_by_len {
                let ce = canon_edge(a, b);
                if preserved_edges.contains(&ce) {
                    continue;
                }
                let a_pinned = pinned_verts.contains(&a);
                let b_pinned = pinned_verts.contains(&b);
                if a_pinned && b_pinned {
                    continue;
                }

                // Collect all seam triangles incident to edge (a, b) and full neighbor sets of a & b.
                let mut inc_edge_tris = Vec::new();
                let mut nbr_a: BTreeSet<usize> = preserved_adj.get(&a).cloned().unwrap_or_default();
                let mut nbr_b: BTreeSet<usize> = preserved_adj.get(&b).cloned().unwrap_or_default();
                let mut inc_a_tris = Vec::new();
                let mut inc_b_tris = Vec::new();

                for (idx, (tv, _)) in seam_tris.iter().enumerate() {
                    let has_a = tv.contains(&a);
                    let has_b = tv.contains(&b);
                    if has_a {
                        inc_a_tris.push(idx);
                        for &u in tv {
                            if u != a {
                                nbr_a.insert(u);
                            }
                        }
                    }
                    if has_b {
                        inc_b_tris.push(idx);
                        for &u in tv {
                            if u != b {
                                nbr_b.insert(u);
                            }
                        }
                    }
                    if has_a && has_b {
                        inc_edge_tris.push(idx);
                    }
                }
                if inc_edge_tris.len() != 2 {
                    continue;
                }
                let t0_idx = inc_edge_tris[0];
                let t1_idx = inc_edge_tris[1];
                let opp0 = seam_tris[t0_idx]
                    .0
                    .iter()
                    .copied()
                    .find(|&u| u != a && u != b);
                let opp1 = seam_tris[t1_idx]
                    .0
                    .iter()
                    .copied()
                    .find(|&u| u != a && u != b);
                let (Some(c), Some(d)) = (opp0, opp1) else {
                    continue;
                };
                if c == d {
                    continue;
                }
                // Exact manifold link condition: common neighbors of a and b must be EXACTLY {c, d}.
                let common: BTreeSet<usize> = nbr_a.intersection(&nbr_b).copied().collect();
                if common.len() != 2 || !common.contains(&c) || !common.contains(&d) {
                    continue;
                }

                // Candidate collapse directions: (keep, drop).
                let candidates: Vec<(usize, usize)> = if a_pinned {
                    vec![(a, b)]
                } else if b_pinned {
                    vec![(b, a)]
                } else {
                    vec![(a, b), (b, a)]
                };

                let mut chosen: Option<(usize, usize, f64)> = None;
                for (keep, drop) in candidates {
                    let drop_tris = if drop == a { &inc_a_tris } else { &inc_b_tris };
                    let mut valid = true;
                    let mut worst_new_q = f64::INFINITY;
                    let mut new_sorted_keys: BTreeSet<[usize; 3]> = BTreeSet::new();
                    for &idx in drop_tris {
                        if idx == t0_idx || idx == t1_idx {
                            continue;
                        }
                        let old_v = seam_tris[idx].0;
                        let new_v = [
                            if old_v[0] == drop { keep } else { old_v[0] },
                            if old_v[1] == drop { keep } else { old_v[1] },
                            if old_v[2] == drop { keep } else { old_v[2] },
                        ];
                        if new_v[0] == new_v[1] || new_v[1] == new_v[2] || new_v[2] == new_v[0] {
                            valid = false;
                            break;
                        }
                        let mut key = new_v;
                        key.sort_unstable();
                        if !new_sorted_keys.insert(key) {
                            valid = false;
                            break;
                        }
                        let old_n = (positions[old_v[1]] - positions[old_v[0]])
                            .cross(positions[old_v[2]] - positions[old_v[0]]);
                        let new_n = (positions[new_v[1]] - positions[new_v[0]])
                            .cross(positions[new_v[2]] - positions[new_v[0]]);
                        let old_len = old_n.length();
                        let new_len = new_n.length();
                        if new_len <= 1e-12 {
                            valid = false;
                            break;
                        }
                        let old_q = tri_quality_d(
                            positions[old_v[0]],
                            positions[old_v[1]],
                            positions[old_v[2]],
                        );
                        let new_q = tri_quality_d(
                            positions[new_v[0]],
                            positions[new_v[1]],
                            positions[new_v[2]],
                        );
                        if old_q >= SLIVER_THRESH
                            && old_len > 1e-12
                            && (new_n / new_len).dot(old_n / old_len) < 0.25
                        {
                            valid = false;
                            break;
                        }
                        if new_q < SLIVER_THRESH && new_q < old_q {
                            valid = false;
                            break;
                        }
                        worst_new_q = worst_new_q.min(new_q);
                    }
                    if valid && chosen.is_none_or(|(_, _, best_q)| worst_new_q > best_q) {
                        chosen = Some((keep, drop, worst_new_q));
                    }
                }

                if let Some((keep, drop, _)) = chosen {
                    // Remove the 2 collapsed triangles and remap `drop -> keep` on all other seam tris.
                    let (hi, lo) = if t0_idx > t1_idx {
                        (t0_idx, t1_idx)
                    } else {
                        (t1_idx, t0_idx)
                    };
                    seam_tris.swap_remove(hi);
                    seam_tris.swap_remove(lo);
                    for (tv, _) in seam_tris.iter_mut() {
                        for slot in tv.iter_mut() {
                            if *slot == drop {
                                *slot = keep;
                            }
                        }
                    }
                    collapsed_any = true;
                    did_collapse = true;
                    break;
                }
            }
            if !did_collapse {
                ti += 1;
            }
        }
        if !collapsed_any {
            break;
        }
    }
}

fn run_csg_pass(
    mesh_a: &PolyMesh,
    mesh_b: &PolyMesh,
    b_to_a: DMat4,
    operation: CsgOperation,
) -> Result<PolyMesh, CoreError> {
    let flip_b = b_to_a.determinant() < 0.0;
    let mut pool = VertexPool::new(WELD_TOL);
    let mut orig_to_pool_a: Vec<usize> = Vec::new();
    let mut orig_to_pool_b: Vec<usize> = Vec::new();

    let tris_a = extract_input_triangles(
        mesh_a,
        DMat4::IDENTITY,
        false,
        &mut pool,
        &mut orig_to_pool_a,
    )?;
    let tris_b = extract_input_triangles(mesh_b, b_to_a, flip_b, &mut pool, &mut orig_to_pool_b)?;
    if tris_a.is_empty() || tris_b.is_empty() {
        return Err(CoreError::OutOfBounds);
    }

    let bvh_a = TriBvh::build(&tris_a);
    let bvh_b = TriBvh::build(&tris_b);

    let mut cons_a: Vec<TriConstraints> = (0..tris_a.len())
        .map(|_| TriConstraints::default())
        .collect();
    let mut cons_b: Vec<TriConstraints> = (0..tris_b.len())
        .map(|_| TriConstraints::default())
        .collect();

    // Fast path when root AABBs do not overlap at all.
    let roots_overlap = match (bvh_a.root_aabb(), bvh_b.root_aabb()) {
        (Some((amin, amax)), Some((bmin, bmax))) => {
            aabbs_overlap_d(amin, amax, bmin, bmax, COPLANAR_DIST_EPS * 2.0)
        }
        _ => false,
    };

    if roots_overlap {
        let mut candidates = Vec::new();
        for (ai, ta) in tris_a.iter().enumerate() {
            candidates.clear();
            bvh_b.query_aabb(
                ta.aabb_min,
                ta.aabb_max,
                COPLANAR_DIST_EPS * 2.0,
                &tris_b,
                &mut candidates,
            );
            for &bi in &candidates {
                record_tri_tri_intersection(
                    ta,
                    &tris_b[bi],
                    &mut pool,
                    &mut cons_a[ai],
                    &mut cons_b[bi],
                );
            }
        }
    }

    // Collect shared edge splits on A and B separately so adjacent triangles conform with zero T-junctions.
    let mut edge_splits_a: BTreeMap<(usize, usize), BTreeSet<usize>> = BTreeMap::new();
    let mut edge_splits_b: BTreeMap<(usize, usize), BTreeSet<usize>> = BTreeMap::new();
    collect_edge_splits(&tris_a, &cons_a, &pool, &mut edge_splits_a);
    collect_edge_splits(&tris_b, &cons_b, &pool, &mut edge_splits_b);

    let subdivide_all = |tris: &[InputTri],
                         cons: &[TriConstraints],
                         edge_splits: &mut BTreeMap<(usize, usize), BTreeSet<usize>>,
                         pool_mut: &mut VertexPool|
     -> Vec<(usize, [usize; 3], DVec3, PaletteIndex)> {
        let mut results: Vec<Vec<[usize; 3]>> = Vec::with_capacity(tris.len());
        for _pass in 0..4 {
            results.clear();
            let mut discovered: Vec<((usize, usize), usize)> = Vec::new();
            for (ti, tri) in tris.iter().enumerate() {
                let (subs, new_splits) =
                    subdivide_constrained_triangle(tri, &cons[ti], edge_splits, pool_mut);
                results.push(subs);
                discovered.extend(new_splits);
            }
            if discovered.is_empty() {
                break;
            }
            let mut any_new = false;
            for (ce, vid) in discovered {
                if edge_splits.entry(ce).or_default().insert(vid) {
                    any_new = true;
                }
            }
            if !any_new {
                break;
            }
        }
        let mut flat = Vec::new();
        for (ti, subs) in results.into_iter().enumerate() {
            let tri = &tris[ti];
            for verts in subs {
                flat.push((ti, verts, tri.normal, tri.material));
            }
        }
        flat
    };

    let subs_a = subdivide_all(&tris_a, &cons_a, &mut edge_splits_a, &mut pool);
    let subs_b = subdivide_all(&tris_b, &cons_b, &mut edge_splits_b, &mut pool);

    // Identify original faces of `mesh_a` that were 100% untouched by intersection constraints and
    // boundary edge splits so unaffected curved regions preserve their original quad topology,
    // UVs, and smooth vertex normals without patchy diagonal triangulation (`#12`).
    let mut face_a_untouched = vec![true; mesh_a.faces.len()];
    let mut face_a_tri_total = vec![0usize; mesh_a.faces.len()];
    for (ti, tri) in tris_a.iter().enumerate() {
        let fi = tri.orig_face;
        face_a_tri_total[fi] += 1;
        if !cons_a[ti].segments.is_empty() || !cons_a[ti].points.is_empty() {
            face_a_untouched[fi] = false;
        }
    }
    for (fi, face) in mesh_a.faces.iter().enumerate() {
        if !face_a_untouched[fi] || face.vertices.len() < 3 {
            continue;
        }
        // Only preserve polygons whose vertices all map cleanly to distinct pool vertices
        // and none of whose perimeter edges were split by neighboring triangles.
        let mut mapped_ok = true;
        let n = face.vertices.len();
        for k in 0..n {
            let va = orig_to_pool_a
                .get(face.vertices[k])
                .copied()
                .unwrap_or(usize::MAX);
            let vb = orig_to_pool_a
                .get(face.vertices[(k + 1) % n])
                .copied()
                .unwrap_or(usize::MAX);
            if va == usize::MAX || vb == usize::MAX || va == vb {
                mapped_ok = false;
                break;
            }
            if edge_splits_a.contains_key(&canon_edge(va, vb)) {
                mapped_ok = false;
                break;
            }
        }
        if !mapped_ok {
            face_a_untouched[fi] = false;
        }
    }

    // Classify every sub-triangle and collect kept triangles.
    let mut query_buf = Vec::new();
    let mut kept_a_tris: Vec<(usize, [usize; 3], PaletteIndex, bool)> = Vec::new();
    let mut face_a_kept_unflipped = vec![0usize; mesh_a.faces.len()];
    let mut kept_b_tris: Vec<([usize; 3], PaletteIndex)> = Vec::new();

    for (ti, verts, normal, mat) in subs_a {
        let centroid =
            (pool.positions[verts[0]] + pool.positions[verts[1]] + pool.positions[verts[2]]) / 3.0;
        let class = classify_point_against_solid(
            centroid,
            normal,
            &tris_b,
            &bvh_b,
            &pool.positions,
            &mut query_buf,
        );
        if let Some(flip) = keep_sub_triangle(operation, MeshSide::A, class) {
            let out_v = if flip {
                [verts[0], verts[2], verts[1]]
            } else {
                verts
            };
            let orig_fi = tris_a[ti].orig_face;
            if !flip {
                face_a_kept_unflipped[orig_fi] += 1;
            }
            kept_a_tris.push((orig_fi, out_v, mat, flip));
        }
    }

    for (_ti, verts, normal, mat) in subs_b {
        let centroid =
            (pool.positions[verts[0]] + pool.positions[verts[1]] + pool.positions[verts[2]]) / 3.0;
        let class = classify_point_against_solid(
            centroid,
            normal,
            &tris_a,
            &bvh_a,
            &pool.positions,
            &mut query_buf,
        );
        if let Some(flip) = keep_sub_triangle(operation, MeshSide::B, class) {
            let out_v = if flip {
                [verts[0], verts[2], verts[1]]
            } else {
                verts
            };
            kept_b_tris.push((out_v, mat));
        }
    }

    // Separate completely preserved untouched faces of `mesh_a` from CSG seam triangles.
    type PreservedPoolFace = (Vec<usize>, PaletteIndex, Vec<[f32; 2]>);
    let mut preserved_face_ids = vec![false; mesh_a.faces.len()];
    let mut preserved_faces_pool: Vec<PreservedPoolFace> = Vec::new();
    let mut preserved_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut pinned_verts: BTreeSet<usize> = BTreeSet::new();

    for (fi, face) in mesh_a.faces.iter().enumerate() {
        if face_a_untouched[fi]
            && face_a_tri_total[fi] > 0
            && face_a_kept_unflipped[fi] == face_a_tri_total[fi]
        {
            let pool_verts: Vec<usize> =
                face.vertices.iter().map(|&vi| orig_to_pool_a[vi]).collect();
            let n = pool_verts.len();
            for k in 0..n {
                let a = pool_verts[k];
                let b = pool_verts[(k + 1) % n];
                preserved_edges.insert(canon_edge(a, b));
                pinned_verts.insert(a);
            }
            preserved_face_ids[fi] = true;
            preserved_faces_pool.push((pool_verts, face.material, face.uvs.clone()));
        }
    }

    let mut seam_tris_raw: Vec<([usize; 3], PaletteIndex)> = Vec::new();
    for (orig_fi, v, mat, _) in kept_a_tris {
        if !preserved_face_ids[orig_fi] {
            seam_tris_raw.push((v, mat));
        }
    }
    seam_tris_raw.extend(kept_b_tris);

    let total_est_tris = seam_tris_raw.len()
        + preserved_faces_pool
            .iter()
            .map(|(v, _, _)| v.len().saturating_sub(2))
            .sum::<usize>();
    if total_est_tris == 0 || total_est_tris > MAX_CSG_OUTPUT_TRIANGLES {
        return Err(CoreError::OutOfBounds);
    }

    // Deduplicate identical / exact-opposite seam triangles cleanly.
    let mut seen_sorted: BTreeMap<[usize; 3], usize> = BTreeMap::new();
    let mut deduped: Vec<Option<([usize; 3], PaletteIndex)>> =
        Vec::with_capacity(seam_tris_raw.len());
    for (v, mat) in seam_tris_raw {
        let mut key = v;
        key.sort_unstable();
        if let Some(&prev_idx) = seen_sorted.get(&key) {
            if let Some((prev_v, _)) = deduped[prev_idx] {
                let same_orient = (prev_v[0] == v[0] && prev_v[1] == v[1])
                    || (prev_v[1] == v[0] && prev_v[2] == v[1])
                    || (prev_v[2] == v[0] && prev_v[0] == v[1]);
                if !same_orient {
                    deduped[prev_idx] = None;
                }
            }
            continue;
        }
        let idx = deduped.len();
        seen_sorted.insert(key, idx);
        deduped.push(Some((v, mat)));
    }
    let seam_tris: Vec<([usize; 3], PaletteIndex)> = deduped.into_iter().flatten().collect();

    let build_mesh_from_parts = |pool_pos: &[DVec3],
                                 preserved: &[PreservedPoolFace],
                                 seam: &[([usize; 3], PaletteIndex)]|
     -> Result<PolyMesh, CoreError> {
        let mut vert_remap: BTreeMap<usize, usize> = BTreeMap::new();
        let mut out_vertices: Vec<Vec3> = Vec::new();
        let mut out_faces: Vec<Face> = Vec::with_capacity(preserved.len() + seam.len());

        let mut map_v = |old_vi: usize| -> usize {
            *vert_remap.entry(old_vi).or_insert_with(|| {
                let id = out_vertices.len();
                out_vertices.push(pool_pos[old_vi].as_vec3());
                id
            })
        };

        for (pv, mat, uvs) in preserved {
            let mapped: Vec<usize> = pv.iter().map(|&old_vi| map_v(old_vi)).collect();
            if uvs.len() == mapped.len() {
                out_faces.push(Face::with_uvs(mapped, *mat, uvs.clone()));
            } else {
                out_faces.push(Face::new(mapped, *mat));
            }
        }
        for &(v, mat) in seam {
            let p0 = pool_pos[v[0]].as_vec3();
            let p1 = pool_pos[v[1]].as_vec3();
            let p2 = pool_pos[v[2]].as_vec3();
            if (p1 - p0).cross(p2 - p0).length_squared() > 1e-12 {
                let mapped = [map_v(v[0]), map_v(v[1]), map_v(v[2])];
                out_faces.push(Face::new(mapped.to_vec(), mat));
            }
        }
        if out_faces.is_empty() {
            return Err(CoreError::OutOfBounds);
        }

        // Preserve explicit proxy normals for surviving original vertices of `mesh_a`.
        let mut out_proxy_normals = BTreeMap::new();
        for (&orig_vi, &nrm) in &mesh_a.proxy_normals {
            if let Some(&out_vi) = orig_to_pool_a
                .get(orig_vi)
                .copied()
                .filter(|&pv| pv != usize::MAX)
                .and_then(|pv| vert_remap.get(&pv))
            {
                out_proxy_normals.insert(out_vi, nrm);
            }
        }

        let mut out_mesh = PolyMesh {
            vertices: out_vertices,
            faces: out_faces,
            texture: mesh_a.texture.clone(),
            normal_map: mesh_a.normal_map.clone(),
            ao_map: mesh_a.ao_map.clone(),
            roughness_map: mesh_a.roughness_map.clone(),
            lightmap: None,
            matcap_map: mesh_a.matcap_map.clone(),
            face_sdf_map: mesh_a.face_sdf_map.clone(),
            hatching_ramp_map: mesh_a.hatching_ramp_map.clone(),
            paint_layers: mesh_a.paint_layers.clone(),
            active_paint_layer: mesh_a.active_paint_layer,
            vertex_colors: BTreeMap::new(),
            crease_edges: Vec::new(),
            uv_seams: Vec::new(),
            proxy_normals: out_proxy_normals,
            modifiers: Vec::new(),
            primitive_segments: None,
            version: Default::default(),
            cached_local_bounds: Default::default(),
            cached_bvh: Default::default(),
            smooth_shading: mesh_a.smooth_shading,
            auto_smooth_angle_deg: mesh_a.auto_smooth_angle_deg,
            material: mesh_a.material,
            skin_weights: BTreeMap::new(),
            morphs: Default::default(),
        };
        let _ = remerge_coplanar_quads(&mut out_mesh);
        Ok(out_mesh)
    };

    let baseline_mesh = build_mesh_from_parts(&pool.positions, &preserved_faces_pool, &seam_tris)?;
    let base_rep = validate_mesh_topology(&baseline_mesh);
    if base_rep.sliver_triangles > 0 {
        let base_bnd = count_boundary_edges(&baseline_mesh);
        let mut cleaned_seam = seam_tris.clone();
        cleanup_csg_slivers(
            &pool.positions,
            &mut cleaned_seam,
            &preserved_edges,
            &pinned_verts,
        );
        if let Ok(cleaned_mesh) =
            build_mesh_from_parts(&pool.positions, &preserved_faces_pool, &cleaned_seam)
        {
            let clean_rep = validate_mesh_topology(&cleaned_mesh);
            let clean_bnd = count_boundary_edges(&cleaned_mesh);
            if clean_rep.non_manifold_edges <= base_rep.non_manifold_edges
                && clean_bnd <= base_bnd
                && (
                    clean_rep.non_manifold_edges,
                    clean_bnd,
                    clean_rep.sliver_triangles,
                    clean_rep.degenerate_normals,
                ) < (
                    base_rep.non_manifold_edges,
                    base_bnd,
                    base_rep.sliver_triangles,
                    base_rep.degenerate_normals,
                )
            {
                return Ok(cleaned_mesh);
            }
        }
    }
    Ok(baseline_mesh)
}

/// Dissolves unnecessary interior triangulation diagonals shared by coplanar, same-material
/// triangle pairs into strictly convex manifold quads (`AR4.2`, `au-024`), producing cleaner
/// architectural CSG topology ready for `mesh_loop_cut`. Returns the number of merged quads.
pub fn remerge_coplanar_quads(mesh: &mut PolyMesh) -> usize {
    const COPLANAR_MIN_DOT: f32 = 0.9995;
    const MIN_CORNER_SIN: f32 = 0.08;

    let face_count = mesh.faces.len();
    if face_count < 2 {
        return 0;
    }

    // Precompute unit normals for triangle faces and index undirected edges.
    type EdgeTriIncidence = Vec<(usize, usize, usize)>;
    let mut tri_normals: Vec<Option<Vec3>> = vec![None; face_count];
    let mut edge_adj: BTreeMap<(usize, usize), EdgeTriIncidence> = BTreeMap::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        if face.vertices.len() != 3 {
            continue;
        }
        let (a, b, c) = (face.vertices[0], face.vertices[1], face.vertices[2]);
        let (Some(&pa), Some(&pb), Some(&pc)) = (
            mesh.vertices.get(a),
            mesh.vertices.get(b),
            mesh.vertices.get(c),
        ) else {
            continue;
        };
        let n = (pb - pa).cross(pc - pa);
        let len_sq = n.length_squared();
        if len_sq <= 1e-12 {
            continue;
        }
        tri_normals[fi] = Some(n / len_sq.sqrt());
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let key = if u < v { (u, v) } else { (v, u) };
            edge_adj.entry(key).or_default().push((fi, u, v));
        }
    }

    struct QuadCandidate {
        score: f32,
        t0: usize,
        t1: usize,
        quad: [usize; 4],
        mat: PaletteIndex,
    }

    let mut candidates: Vec<QuadCandidate> = Vec::new();
    for incident in edge_adj.values() {
        if incident.len() != 2 {
            continue;
        }
        let (t0, u0, v0) = incident[0];
        let (t1, u1, v1) = incident[1];
        if t0 == t1 {
            continue;
        }
        // Require opposite directed half-edges (manifold consistent CCW orientation).
        if !(u0 == v1 && v0 == u1) {
            continue;
        }
        let mat0 = mesh.faces[t0].material;
        if mat0 != mesh.faces[t1].material {
            continue;
        }
        let (Some(n0), Some(n1)) = (tri_normals[t0], tri_normals[t1]) else {
            continue;
        };
        if n0.dot(n1) < COPLANAR_MIN_DOT {
            continue;
        }
        let Some(&opp0) = mesh.faces[t0]
            .vertices
            .iter()
            .find(|&&vi| vi != u0 && vi != v0)
        else {
            continue;
        };
        let Some(&opp1) = mesh.faces[t1]
            .vertices
            .iter()
            .find(|&&vi| vi != u1 && vi != v1)
        else {
            continue;
        };
        if opp0 == opp1 || opp0 == u0 || opp0 == v0 || opp1 == u0 || opp1 == v0 {
            continue;
        }
        // Winding: t0 has directed edge u0 -> v0 -> opp0, t1 has v0 -> u0 -> opp1,
        // so the merged CCW boundary around the dissolved diagonal (u0, v0) is [u0, opp1, v0, opp0].
        let quad = [u0, opp1, v0, opp0];
        let (Some(&p0), Some(&p1), Some(&p2), Some(&p3)) = (
            mesh.vertices.get(quad[0]),
            mesh.vertices.get(quad[1]),
            mesh.vertices.get(quad[2]),
            mesh.vertices.get(quad[3]),
        ) else {
            continue;
        };
        let pts = [p0, p1, p2, p3];
        let mut min_sin = f32::INFINITY;
        let mut min_edge = f32::INFINITY;
        let mut max_edge = 0.0f32;
        let mut convex = true;
        for k in 0..4 {
            let prev = pts[(k + 3) % 4];
            let curr = pts[k];
            let next = pts[(k + 1) % 4];
            let e_in = curr - prev;
            let e_out = next - curr;
            let len_in = e_in.length();
            let len_out = e_out.length();
            if len_in <= 1e-6 || len_out <= 1e-6 {
                convex = false;
                break;
            }
            min_edge = min_edge.min(len_out);
            max_edge = max_edge.max(len_out);
            let cross = e_in.cross(e_out);
            let sin_angle = cross.dot(n0) / (len_in * len_out);
            if !sin_angle.is_finite() || sin_angle < MIN_CORNER_SIN {
                convex = false;
                break;
            }
            min_sin = min_sin.min(sin_angle);
        }
        if !convex {
            continue;
        }
        let aspect = (min_edge / max_edge.max(1e-6)).clamp(0.0, 1.0);
        let score = min_sin * 0.75 + aspect * 0.25;
        let (lo_t, hi_t) = if t0 < t1 { (t0, t1) } else { (t1, t0) };
        candidates.push(QuadCandidate {
            score,
            t0: lo_t,
            t1: hi_t,
            quad,
            mat: mat0,
        });
    }

    if candidates.is_empty() {
        return 0;
    }

    candidates.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.t0.cmp(&b.t0))
            .then_with(|| a.t1.cmp(&b.t1))
    });

    let mut consumed = vec![false; face_count];
    let mut merged_faces: Vec<Face> = Vec::with_capacity(face_count);
    let mut merged_count = 0usize;
    for cand in candidates {
        if consumed[cand.t0] || consumed[cand.t1] {
            continue;
        }
        consumed[cand.t0] = true;
        consumed[cand.t1] = true;
        merged_faces.push(Face::new(cand.quad.to_vec(), cand.mat));
        merged_count += 1;
    }

    if merged_count == 0 {
        return 0;
    }

    for (fi, face) in mesh.faces.iter().enumerate() {
        if !consumed[fi] {
            merged_faces.push(face.clone());
        }
    }
    mesh.faces = merged_faces;
    mesh.mark_dirty();
    merged_count
}

/// Performs a manifold-safe CSG Boolean (`Union`, `Difference`, or `Intersection`) between
/// `mesh_a` (with `world_a`) and `mesh_b` (with `world_b`), returning the result in `mesh_a`'s
/// local coordinate space (`D2a`).
pub fn boolean_meshes(
    mesh_a: &PolyMesh,
    world_a: Mat4,
    mesh_b: &PolyMesh,
    world_b: Mat4,
    operation: CsgOperation,
) -> Result<CsgBooleanResult, CoreError> {
    if mesh_a.vertices.is_empty()
        || mesh_a.faces.is_empty()
        || mesh_b.vertices.is_empty()
        || mesh_b.faces.is_empty()
    {
        return Err(CoreError::OutOfBounds);
    }
    let wa = world_a.as_dmat4();
    let wb = world_b.as_dmat4();
    if wa.determinant().abs() <= 1e-10 || !wa.is_finite() || !wb.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let b_to_a = wa.inverse() * wb;
    if !b_to_a.is_finite() {
        return Err(CoreError::OutOfBounds);
    }

    let primary = run_csg_pass(mesh_a, mesh_b, b_to_a, operation);
    match primary {
        Ok(mesh) => {
            let report = validate_mesh_topology(&mesh);
            let boundary = count_boundary_edges(&mesh);
            if report.non_manifold_edges == 0 && boundary == 0 && report.sliver_triangles == 0 {
                return Ok(CsgBooleanResult {
                    mesh,
                    operation,
                    non_manifold_edges: 0,
                    boundary_edges: 0,
                    is_watertight: true,
                    used_perturbation_retry: false,
                });
            }
            // Retry once with deterministic micro-perturbation to break pathological grazing degeneracies or slivers.
            let jitter = DMat4::from_translation(DVec3::new(3.1e-5, 4.7e-5, 2.3e-5));
            if let Ok(retried) = run_csg_pass(mesh_a, mesh_b, jitter * b_to_a, operation) {
                let r_report = validate_mesh_topology(&retried);
                let r_boundary = count_boundary_edges(&retried);
                if (
                    r_report.non_manifold_edges,
                    r_boundary,
                    r_report.sliver_triangles,
                ) < (report.non_manifold_edges, boundary, report.sliver_triangles)
                {
                    return Ok(CsgBooleanResult {
                        mesh: retried,
                        operation,
                        non_manifold_edges: r_report.non_manifold_edges,
                        boundary_edges: r_boundary,
                        is_watertight: r_report.non_manifold_edges == 0 && r_boundary == 0,
                        used_perturbation_retry: true,
                    });
                }
            }
            Ok(CsgBooleanResult {
                mesh,
                operation,
                non_manifold_edges: report.non_manifold_edges,
                boundary_edges: boundary,
                is_watertight: report.non_manifold_edges == 0 && boundary == 0,
                used_perturbation_retry: false,
            })
        }
        Err(err) => Err(err),
    }
}

/// Convenience wrapper for [`boolean_meshes`] when both meshes already share the same local space.
pub fn boolean_meshes_local(
    mesh_a: &PolyMesh,
    mesh_b: &PolyMesh,
    operation: CsgOperation,
) -> Result<CsgBooleanResult, CoreError> {
    boolean_meshes(mesh_a, Mat4::IDENTITY, mesh_b, Mat4::IDENTITY, operation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;

    fn signed_mesh_volume(mesh: &PolyMesh) -> f64 {
        let mut vol6 = 0.0_f64;
        for f in &mesh.faces {
            if f.vertices.len() < 3 {
                continue;
            }
            let p0 = mesh.vertices[f.vertices[0]].as_dvec3();
            for k in 1..(f.vertices.len() - 1) {
                let p1 = mesh.vertices[f.vertices[k]].as_dvec3();
                let p2 = mesh.vertices[f.vertices[k + 1]].as_dvec3();
                vol6 += p0.dot(p1.cross(p2));
            }
        }
        vol6 / 6.0
    }

    #[test]
    fn csg_difference_cuts_clean_watertight_doorway_flush_with_floor() {
        let wall_mat = PaletteIndex::new(2).unwrap();
        let gate_mat = PaletteIndex::new(5).unwrap();
        // Wall: 4 x 4 x 1 centered in XZ, y in [0, 4]
        let mut wall = create_primitive(PrimitiveKind::Cube, 1.0, wall_mat);
        for v in &mut wall.vertices {
            v.x *= 4.0;
            v.y *= 4.0;
            v.z *= 1.0;
        }
        wall.invalidate_bounds();
        // Gate cutter: 1.5 x 2.5 x 2.0 piercing through wall, flush with floor y = 0
        let mut gate = create_primitive(PrimitiveKind::Cube, 1.0, gate_mat);
        for v in &mut gate.vertices {
            v.x *= 1.5;
            v.y *= 2.5;
            v.z *= 2.0;
        }
        gate.invalidate_bounds();

        let res = boolean_meshes_local(&wall, &gate, CsgOperation::Difference).unwrap();
        assert_eq!(res.non_manifold_edges, 0);
        assert_eq!(res.boundary_edges, 0);
        assert!(res.is_watertight);
        let vol = signed_mesh_volume(&res.mesh);
        let expected_vol = 4.0 * 4.0 * 1.0 - 1.5 * 2.5 * 1.0; // 16.0 - 3.75 = 12.25
        assert!(
            (vol - expected_vol).abs() < 0.05,
            "expected volume ~{expected_vol}, got {vol}"
        );
        // Inner doorway faces should preserve gate cutter's material palette index
        assert!(res.mesh.faces.iter().any(|f| f.material == wall_mat));
        assert!(res.mesh.faces.iter().any(|f| f.material == gate_mat));
    }

    #[test]
    fn csg_union_and_intersection_of_overlapping_cubes_preserve_exact_volume_and_manifold() {
        let mat_a = PaletteIndex::new(1).unwrap();
        let mat_b = PaletteIndex::new(3).unwrap();
        let cube_a = create_primitive(PrimitiveKind::Cube, 2.0, mat_a); // [-1,1] x [0,2] x [-1,1], vol=8
        let cube_b = create_primitive(PrimitiveKind::Cube, 2.0, mat_b);
        let world_b = Mat4::from_translation(Vec3::new(1.0, 0.0, 0.0)); // [0,2] x [0,2] x [-1,1], overlap=[0,1]x[0,2]x[-1,1] vol=4

        let union = boolean_meshes(
            &cube_a,
            Mat4::IDENTITY,
            &cube_b,
            world_b,
            CsgOperation::Union,
        )
        .unwrap();
        assert_eq!(union.non_manifold_edges, 0);
        assert_eq!(union.boundary_edges, 0);
        assert!(union.is_watertight);
        let v_union = signed_mesh_volume(&union.mesh);
        assert!(
            (v_union - 12.0).abs() < 0.05,
            "expected union volume 12.0, got {v_union}"
        );

        let inter = boolean_meshes(
            &cube_a,
            Mat4::IDENTITY,
            &cube_b,
            world_b,
            CsgOperation::Intersection,
        )
        .unwrap();
        assert_eq!(inter.non_manifold_edges, 0);
        assert_eq!(inter.boundary_edges, 0);
        assert!(inter.is_watertight);
        let v_inter = signed_mesh_volume(&inter.mesh);
        assert!(
            (v_inter - 4.0).abs() < 0.05,
            "expected intersection volume 4.0, got {v_inter}"
        );
    }

    #[test]
    fn csg_difference_carves_sphere_socket_into_cube_manifold_safe() {
        let mat_a = PaletteIndex::new(1).unwrap();
        let mat_b = PaletteIndex::new(6).unwrap();
        let head = create_primitive(PrimitiveKind::Cube, 2.0, mat_a);
        let eye_cutter = create_primitive(PrimitiveKind::Sphere, 1.0, mat_b);
        let world_eye = Mat4::from_translation(Vec3::new(0.0, 0.5, 0.9));

        let res = boolean_meshes(
            &head,
            Mat4::IDENTITY,
            &eye_cutter,
            world_eye,
            CsgOperation::Difference,
        )
        .unwrap();
        assert_eq!(res.non_manifold_edges, 0);
        assert_eq!(res.boundary_edges, 0);
        assert!(res.is_watertight);
        let vol = signed_mesh_volume(&res.mesh);
        assert!(
            vol > 6.5 && vol < 7.9,
            "expected carved skull volume between 6.5 and 7.9, got {vol}"
        );
    }

    #[test]
    fn csg_intersection_of_disjoint_meshes_returns_error() {
        let mat = PaletteIndex::new(1).unwrap();
        let a = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let b = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let far = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));
        assert!(boolean_meshes(&a, Mat4::IDENTITY, &b, far, CsgOperation::Intersection).is_err());
    }

    #[test]
    fn ar4_2_csg_boolean_remerges_coplanar_quads_for_clean_topology() {
        let mat = PaletteIndex::new(1).unwrap();
        let a = create_primitive(PrimitiveKind::Cube, 2.0, mat);
        let b = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let offset = Mat4::from_translation(Vec3::new(1.0, 0.0, 0.0));
        let res = boolean_meshes(&a, Mat4::IDENTITY, &b, offset, CsgOperation::Difference).unwrap();
        assert!(
            res.is_watertight,
            "quad-remerged CSG mesh must stay watertight"
        );
        let quad_count = res
            .mesh
            .faces
            .iter()
            .filter(|f| f.vertices.len() == 4)
            .count();
        assert!(
            quad_count >= 4,
            "coplanar quad re-merging must dissolve flat CSG diagonals into clean quads (got {quad_count} quads)"
        );
    }

    #[test]
    fn issue12_csg_difference_on_curved_remeshed_head_avoids_slivers_and_preserves_unaffected_quads(
    ) {
        use crate::mesh::ops::{bridge_meshes, MeshBridgeMode, MeshBridgeParams};
        let skin = PaletteIndex::new(1).unwrap();
        let socket_mat = PaletteIndex::new(3).unwrap();
        let cranium = create_primitive(PrimitiveKind::Sphere, 1.0, skin);
        let jaw = create_primitive(PrimitiveKind::Sphere, 0.75, skin);
        let jaw_world = Mat4::from_translation(Vec3::new(0.0, -0.35, 0.15));
        let mut head = bridge_meshes(
            &cranium,
            Mat4::IDENTITY,
            Some((&jaw, jaw_world)),
            &MeshBridgeParams {
                mode: MeshBridgeMode::VoxelRemesh,
                resolution: 22,
                blend_radius: 0.08,
                smooth_iterations: 2,
                ..MeshBridgeParams::default()
            },
        )
        .unwrap()
        .mesh;
        head.smooth_shading = true;
        head.auto_smooth_angle_deg = Some(52.0);
        let orig_quad_count = head.faces.iter().filter(|f| f.vertices.len() == 4).count();
        assert!(orig_quad_count > 100);

        let eye_cutter = create_primitive(PrimitiveKind::Sphere, 0.28, socket_mat);
        let cutter_world = Mat4::from_translation(Vec3::new(0.18, 0.55, 0.44));
        let res = boolean_meshes(
            &head,
            Mat4::IDENTITY,
            &eye_cutter,
            cutter_world,
            CsgOperation::Difference,
        )
        .unwrap();
        let topo = validate_mesh_topology(&res.mesh);
        assert_eq!(
            topo.non_manifold_edges, 0,
            "expected 0 non-manifold edges: {topo:?}"
        );
        assert_eq!(res.boundary_edges, 0, "expected watertight result");
        assert_eq!(
            topo.sliver_triangles, 0,
            "expected 0 sliver triangles: {topo:?}"
        );
        assert!(topo.is_clean, "expected clean CSG mesh: {topo:?}");

        let preserved_quads = res
            .mesh
            .faces
            .iter()
            .filter(|f| f.vertices.len() == 4)
            .count();
        assert!(
            preserved_quads * 10 >= orig_quad_count * 7,
            "unaffected curved cranium quads must remain intact (orig={orig_quad_count}, after={preserved_quads})"
        );
    }
}
