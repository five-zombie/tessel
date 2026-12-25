use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use glam::{DVec3, Vec2, Vec3};

use crate::character::VertexSkinWeights;
use crate::error::CoreError;
use crate::mesh::bake::{dilate_normal_rgb, edge_fn, float_to_u8, rgb_to_texture};
use crate::mesh::texture::{MeshTexture, MAX_MESH_TEX_SIZE};
use crate::palette::PaletteIndex;

use super::super::face::Face;
use super::super::poly::PolyMesh;

/// Maximum number of LOD levels allowed in a single export request (`D3b`).
pub const MAX_LOD_LEVELS: usize = 6;

/// Minimum allowed LOD triangle reduction ratio (`0.05` = 5% of original triangles).
pub const MIN_LOD_RATIO: f32 = 0.05;

/// Validates, sorts descending, and deduplicates LOD ratios (`0.05..=1.0`, max 6 entries).
pub fn normalize_lod_ratios(ratios: &[f32]) -> Result<Vec<f32>, CoreError> {
    if ratios.is_empty() || ratios.len() > MAX_LOD_LEVELS {
        return Err(CoreError::OutOfBounds);
    }
    let mut cleaned = Vec::with_capacity(ratios.len());
    for &r in ratios {
        if !r.is_finite() || !(MIN_LOD_RATIO..=1.0).contains(&r) {
            return Err(CoreError::OutOfBounds);
        }
        cleaned.push(r);
    }
    cleaned.sort_by(|a, b| b.total_cmp(a));
    let mut dedup: Vec<f32> = Vec::with_capacity(cleaned.len());
    for r in cleaned {
        if dedup.last().is_none_or(|&prev| (prev - r).abs() > 1e-4) {
            dedup.push(r);
        }
    }
    if dedup.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    Ok(dedup)
}

/// Symmetric 4x4 Garland-Heckbert quadric error matrix stored in 10 upper-triangular `f64`s.
#[derive(Debug, Clone, Copy, Default)]
struct Quadric {
    // [a00, a01, a02, a03, a11, a12, a13, a22, a23, a33]
    q: [f64; 10],
}

impl Quadric {
    fn from_plane(n: DVec3, d: f64, weight: f64) -> Self {
        let a = n.x;
        let b = n.y;
        let c = n.z;
        Self {
            q: [
                a * a * weight,
                a * b * weight,
                a * c * weight,
                a * d * weight,
                b * b * weight,
                b * c * weight,
                b * d * weight,
                c * c * weight,
                c * d * weight,
                d * d * weight,
            ],
        }
    }

    fn add(self, other: Self) -> Self {
        let mut out = [0.0f64; 10];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.q[i] + other.q[i];
        }
        Self { q: out }
    }

    fn evaluate(&self, p: DVec3) -> f64 {
        let x = p.x;
        let y = p.y;
        let z = p.z;
        let q = &self.q;
        let val = q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9];
        if val.is_finite() {
            val.max(0.0)
        } else {
            f64::MAX
        }
    }

    /// Attempts to solve the 3x3 linear system for the optimal contraction position; falls back
    /// to evaluating the endpoints and midpoint of `(p0, p1)` if the quadric is singular or escapes
    /// the edge's local bounding box.
    fn optimal_position(&self, p0: DVec3, p1: DVec3) -> (DVec3, f64) {
        let q = &self.q;
        let a00 = q[0];
        let a01 = q[1];
        let a02 = q[2];
        let a11 = q[4];
        let a12 = q[5];
        let a22 = q[7];
        let b0 = -q[3];
        let b1 = -q[6];
        let b2 = -q[8];

        let det = a00 * (a11 * a22 - a12 * a12) - a01 * (a01 * a22 - a12 * a02)
            + a02 * (a01 * a12 - a11 * a02);

        let mid = (p0 + p1) * 0.5;
        let mut best_p = mid;
        let mut best_cost = self.evaluate(mid);

        for cand in [p0, p1] {
            let cost = self.evaluate(cand);
            if cost < best_cost {
                best_cost = cost;
                best_p = cand;
            }
        }

        if det.is_finite() && det.abs() > 1e-10 {
            let inv_det = 1.0 / det;
            let cx = (b0 * (a11 * a22 - a12 * a12) - a01 * (b1 * a22 - a12 * b2)
                + a02 * (b1 * a12 - a11 * b2))
                * inv_det;
            let cy = (a00 * (b1 * a22 - a12 * b2) - b0 * (a01 * a22 - a12 * a02)
                + a02 * (a01 * b2 - b1 * a02))
                * inv_det;
            let cz = (a00 * (a11 * b2 - b1 * a12) - a01 * (a01 * b2 - b1 * a02)
                + b0 * (a01 * a12 - a11 * a02))
                * inv_det;
            let solved = DVec3::new(cx, cy, cz);
            let edge_len = p0.distance(p1).max(1e-5);
            let pad = edge_len * 0.75;
            let lo = p0.min(p1) - DVec3::splat(pad);
            let hi = p0.max(p1) + DVec3::splat(pad);
            if solved.is_finite()
                && solved.x >= lo.x
                && solved.x <= hi.x
                && solved.y >= lo.y
                && solved.y <= hi.y
                && solved.z >= lo.z
                && solved.z <= hi.z
            {
                let cost = self.evaluate(solved);
                if cost < best_cost {
                    best_cost = cost;
                    best_p = solved;
                }
            }
        }

        (best_p, best_cost)
    }
}

#[derive(Debug, Clone)]
struct LodTri {
    verts: [usize; 3],
    uvs: Option<[[f32; 2]; 3]>,
    material: PaletteIndex,
    alive: bool,
}

#[derive(Debug, Clone, Copy)]
struct CollapseCandidate {
    cost_bits: u64,
    v0: usize,
    v1: usize,
    ver0: u32,
    ver1: u32,
    target_pos: [f64; 3],
}

impl PartialEq for CollapseCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.cost_bits == other.cost_bits && self.v0 == other.v0 && self.v1 == other.v1
    }
}

impl Eq for CollapseCandidate {}

impl PartialOrd for CollapseCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CollapseCandidate {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap order: lower cost first, then deterministic tie-break on (v0, v1).
        let self_cost = f64::from_bits(self.cost_bits);
        let other_cost = f64::from_bits(other.cost_bits);
        other_cost
            .total_cmp(&self_cost)
            .then_with(|| other.v0.cmp(&self.v0))
            .then_with(|| other.v1.cmp(&self.v1))
    }
}

fn canonical_pair(a: usize, b: usize) -> (usize, usize) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

fn blend_skin_weights(
    a: Option<VertexSkinWeights>,
    b: Option<VertexSkinWeights>,
) -> Option<VertexSkinWeights> {
    match (a, b) {
        (Some(wa), Some(wb)) => {
            let mut accum: BTreeMap<u16, f32> = BTreeMap::new();
            for i in 0..4 {
                if wa.weights[i] > 0.0 {
                    *accum.entry(wa.joints[i]).or_insert(0.0) += wa.weights[i] * 0.5;
                }
                if wb.weights[i] > 0.0 {
                    *accum.entry(wb.joints[i]).or_insert(0.0) += wb.weights[i] * 0.5;
                }
            }
            let mut pairs: Vec<(u16, f32)> = accum.into_iter().collect();
            pairs.sort_by(|x, y| y.1.total_cmp(&x.1).then_with(|| x.0.cmp(&y.0)));
            let mut joints = [0u16; 4];
            let mut weights = [0.0f32; 4];
            let mut sum = 0.0f32;
            for (slot, &(j, w)) in pairs.iter().take(4).enumerate() {
                joints[slot] = j;
                weights[slot] = w;
                sum += w;
            }
            if sum > 1e-6 {
                for w in &mut weights {
                    *w /= sum;
                }
                Some(VertexSkinWeights { joints, weights })
            } else {
                Some(wa)
            }
        }
        (Some(w), None) | (None, Some(w)) => Some(w),
        (None, None) => None,
    }
}

/// Simplifies `mesh` for game-engine LOD export using deterministic Garland-Heckbert QEM
/// iterative edge collapse (`D3b`), preserving UVs, palette materials, vertex colors, and skin weights.
///
/// Ratios `>= 0.999` return an exact lossless clone of `mesh`.
pub fn decimate_mesh_for_lod(mesh: &PolyMesh, target_ratio: f32) -> Result<PolyMesh, CoreError> {
    if !target_ratio.is_finite() || !(MIN_LOD_RATIO..=1.0).contains(&target_ratio) {
        return Err(CoreError::OutOfBounds);
    }
    if mesh.faces.is_empty() || mesh.vertices.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if target_ratio >= 0.999 {
        return Ok(mesh.clone());
    }

    // Fan-triangulate faces while keeping per-corner UVs and face PaletteIndex.
    let mut tris: Vec<LodTri> = Vec::new();
    for face in &mesh.faces {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        let has_uvs = face.uvs.len() == n;
        let i0 = face.vertices[0];
        if i0 >= mesh.vertices.len() {
            continue;
        }
        for fan in 1..(n - 1) {
            let i1 = face.vertices[fan];
            let i2 = face.vertices[fan + 1];
            if i1 >= mesh.vertices.len() || i2 >= mesh.vertices.len() {
                continue;
            }
            if i0 == i1 || i1 == i2 || i0 == i2 {
                continue;
            }
            let uvs = if has_uvs {
                Some([face.uvs[0], face.uvs[fan], face.uvs[fan + 1]])
            } else {
                None
            };
            tris.push(LodTri {
                verts: [i0, i1, i2],
                uvs,
                material: face.material,
                alive: true,
            });
        }
    }

    let orig_tri_count = tris.len();
    if orig_tri_count <= 4 {
        return Ok(mesh.clone());
    }
    let target_tris = ((orig_tri_count as f32) * target_ratio).round().max(4.0) as usize;
    if target_tris >= orig_tri_count {
        return Ok(mesh.clone());
    }

    let vert_count = mesh.vertices.len();
    let mut positions: Vec<DVec3> = mesh.vertices.iter().map(|v| v.as_dvec3()).collect();
    let mut vert_alive = vec![true; vert_count];
    let mut vert_version = vec![0u32; vert_count];
    let mut vert_tris: Vec<Vec<usize>> = vec![Vec::new(); vert_count];
    let mut quadrics = vec![Quadric::default(); vert_count];
    let mut vcolors: Vec<Option<[f32; 4]>> = (0..vert_count)
        .map(|i| mesh.vertex_colors.get(&i).copied())
        .collect();
    let mut sweights: Vec<Option<VertexSkinWeights>> = (0..vert_count)
        .map(|i| mesh.skin_weights.get(&i).copied())
        .collect();

    // Build adjacency and initial triangle plane quadrics.
    let mut edge_tri_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    let mut edge_materials: BTreeMap<(usize, usize), BTreeSet<u8>> = BTreeMap::new();
    for (ti, tri) in tris.iter().enumerate() {
        let [a, b, c] = tri.verts;
        vert_tris[a].push(ti);
        vert_tris[b].push(ti);
        vert_tris[c].push(ti);

        let pa = positions[a];
        let pb = positions[b];
        let pc = positions[c];
        let cross = (pb - pa).cross(pc - pa);
        let area2 = cross.length();
        if area2 > 1e-12 && cross.is_finite() {
            let n = cross / area2;
            let d = -n.dot(pa);
            let q = Quadric::from_plane(n, d, area2.max(1e-6));
            quadrics[a] = quadrics[a].add(q);
            quadrics[b] = quadrics[b].add(q);
            quadrics[c] = quadrics[c].add(q);
        }

        for &(u, v) in &[(a, b), (b, c), (c, a)] {
            let key = canonical_pair(u, v);
            *edge_tri_counts.entry(key).or_insert(0) += 1;
            edge_materials
                .entry(key)
                .or_default()
                .insert(tri.material.get());
        }
    }

    // Add boundary & material-seam preservation planes to keep silhouettes and color borders sharp.
    let (bmin, bmax) = mesh.bounds();
    let diag = (bmax - bmin).length().max(1e-3) as f64;
    let boundary_weight = diag * 4.0;
    let seam_weight = diag * 1.5;

    let mut is_boundary_vert = vec![false; vert_count];
    let mut is_seam_vert = vec![false; vert_count];
    for (&(u, v), &count) in &edge_tri_counts {
        let mat_seam = edge_materials.get(&(u, v)).is_some_and(|s| s.len() > 1);
        if count == 1 || mat_seam {
            if count == 1 {
                is_boundary_vert[u] = true;
                is_boundary_vert[v] = true;
            }
            if mat_seam {
                is_seam_vert[u] = true;
                is_seam_vert[v] = true;
            }
            let edge_vec = positions[v] - positions[u];
            if edge_vec.length_squared() > 1e-12 {
                // Find an adjacent triangle normal to build a perpendicular wall plane along the edge.
                let adj_norm = vert_tris[u]
                    .iter()
                    .find_map(|&ti| {
                        let t = &tris[ti];
                        if t.verts.contains(&v) {
                            let cross = (positions[t.verts[1]] - positions[t.verts[0]])
                                .cross(positions[t.verts[2]] - positions[t.verts[0]]);
                            let len = cross.length();
                            (len > 1e-12).then_some(cross / len)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(DVec3::Y);
                let wall_n = edge_vec.cross(adj_norm).normalize_or_zero();
                if wall_n.length_squared() > 0.5 {
                    let w = if count == 1 {
                        boundary_weight
                    } else {
                        seam_weight
                    };
                    let d = -wall_n.dot(positions[u]);
                    let q = Quadric::from_plane(wall_n, d, w);
                    quadrics[u] = quadrics[u].add(q);
                    quadrics[v] = quadrics[v].add(q);
                }
            }
        }
    }

    let score_edge = |u: usize,
                      v: usize,
                      positions: &[DVec3],
                      quadrics: &[Quadric],
                      vert_version: &[u32],
                      is_boundary_vert: &[bool],
                      is_seam_vert: &[bool]|
     -> CollapseCandidate {
        let (v0, v1) = canonical_pair(u, v);
        let q_sum = quadrics[v0].add(quadrics[v1]);
        let (target, base_cost) = q_sum.optimal_position(positions[v0], positions[v1]);
        // Slight regularization by edge length so flat coplanar regions simplify uniformly.
        let edge_len = positions[v0].distance(positions[v1]);
        let mut penalty = edge_len * edge_len * 1e-4;
        if is_boundary_vert[v0] && !is_boundary_vert[v1]
            || is_boundary_vert[v1] && !is_boundary_vert[v0]
        {
            penalty += diag * 0.25;
        }
        if is_seam_vert[v0] != is_seam_vert[v1] {
            penalty += diag * 0.1;
        }
        let total_cost = (base_cost + penalty).max(0.0);
        CollapseCandidate {
            cost_bits: total_cost.to_bits(),
            v0,
            v1,
            ver0: vert_version[v0],
            ver1: vert_version[v1],
            target_pos: [target.x, target.y, target.z],
        }
    };

    let mut heap: BinaryHeap<CollapseCandidate> = BinaryHeap::with_capacity(edge_tri_counts.len());
    for &(u, v) in edge_tri_counts.keys() {
        heap.push(score_edge(
            u,
            v,
            &positions,
            &quadrics,
            &vert_version,
            &is_boundary_vert,
            &is_seam_vert,
        ));
    }

    let mut alive_tris = orig_tri_count;
    while alive_tris > target_tris {
        let Some(cand) = heap.pop() else {
            break;
        };
        let (v0, v1) = (cand.v0, cand.v1);
        if !vert_alive[v0]
            || !vert_alive[v1]
            || cand.ver0 != vert_version[v0]
            || cand.ver1 != vert_version[v1]
        {
            continue;
        }
        let target = DVec3::from_array(cand.target_pos);
        if !target.is_finite() {
            continue;
        }

        // Enforce the manifold link condition before accepting edge collapse `(v0, v1)`:
        // 1. Edge `(v0, v1)` must have 1 (boundary) or 2 (interior) incident alive triangles.
        // 2. `(N(v0) ∩ N(v1)) \ {v0, v1}` must equal the exact opposite vertices of the shared triangles
        //    (otherwise merging `v1 -> v0` creates non-manifold edges with >= 3 incident faces).
        // 3. Do not collapse an interior edge connecting two boundary vertices (boundary pinch).
        // 4. Every merged edge `(v0, w)` for `w ∈ opp` must keep incident face count `<= 2`, and
        //    no surviving triangle from `v1` may collide with an existing surviving triangle of `v0`
        //    (prevents tetrahedron collapse / double-cover faces).
        let mut shared_tris_idx: Vec<usize> = Vec::with_capacity(2);
        let mut opp_verts: Vec<usize> = Vec::with_capacity(2);
        let mut n0_counts: BTreeMap<usize, usize> = BTreeMap::new();
        let mut n1_counts: BTreeMap<usize, usize> = BTreeMap::new();
        let mut v0_surviving_sorted: BTreeSet<[usize; 3]> = BTreeSet::new();

        for &ti in &vert_tris[v0] {
            let tri = &tris[ti];
            if !tri.alive {
                continue;
            }
            for &nv in &tri.verts {
                if nv != v0 {
                    *n0_counts.entry(nv).or_insert(0) += 1;
                }
            }
            if tri.verts.contains(&v1) {
                shared_tris_idx.push(ti);
                if let Some(&w) = tri.verts.iter().find(|&&v| v != v0 && v != v1) {
                    opp_verts.push(w);
                }
            } else {
                let mut key = tri.verts;
                key.sort_unstable();
                v0_surviving_sorted.insert(key);
            }
        }
        if shared_tris_idx.is_empty()
            || shared_tris_idx.len() > 2
            || opp_verts.len() != shared_tris_idx.len()
            || (opp_verts.len() == 2 && opp_verts[0] == opp_verts[1])
        {
            continue;
        }
        let mut duplicate_or_degenerate = false;
        for &ti in &vert_tris[v1] {
            let tri = &tris[ti];
            if !tri.alive {
                continue;
            }
            for &nv in &tri.verts {
                if nv != v1 {
                    *n1_counts.entry(nv).or_insert(0) += 1;
                }
            }
            if !tri.verts.contains(&v0) {
                let mut remapped = [
                    if tri.verts[0] == v1 { v0 } else { tri.verts[0] },
                    if tri.verts[1] == v1 { v0 } else { tri.verts[1] },
                    if tri.verts[2] == v1 { v0 } else { tri.verts[2] },
                ];
                remapped.sort_unstable();
                if remapped[0] == remapped[1]
                    || remapped[1] == remapped[2]
                    || v0_surviving_sorted.contains(&remapped)
                {
                    duplicate_or_degenerate = true;
                    break;
                }
            }
        }
        if duplicate_or_degenerate {
            continue;
        }

        // Link condition: every common neighbor of v0 and v1 (excluding v0, v1) must be in opp_verts.
        let link_violated = n0_counts
            .keys()
            .any(|&nv| nv != v1 && n1_counts.contains_key(&nv) && !opp_verts.contains(&nv));
        if link_violated {
            continue;
        }

        // Interior edge connecting two boundary vertices would pinch a non-manifold bow-tie vertex.
        if shared_tris_idx.len() == 2 {
            let v0_boundary = n0_counts.values().any(|&c| c == 1);
            let v1_boundary = n1_counts.values().any(|&c| c == 1);
            if v0_boundary && v1_boundary {
                continue;
            }
        }

        // Merged edges `(v0, w)` for `w ∈ opp_verts` must remain 2-manifold (`<= 2` incident faces).
        let opp_non_manifold = opp_verts.iter().any(|&w| {
            let c0 = n0_counts.get(&w).copied().unwrap_or(0);
            let c1 = n1_counts.get(&w).copied().unwrap_or(0);
            c0 + c1 < 2 || c0 + c1 - 2 > 2 || (shared_tris_idx.len() == 2 && c0 == 1 && c1 == 1)
        });
        if opp_non_manifold {
            continue;
        }

        // Verify no surviving adjacent triangle flips its normal or collapses to zero area.
        let mut flips_or_invalid = false;
        let mut surviving_tris = 0usize;
        for &ti in vert_tris[v0].iter().chain(vert_tris[v1].iter()) {
            let tri = &tris[ti];
            if !tri.alive {
                continue;
            }
            let has0 = tri.verts.contains(&v0);
            let has1 = tri.verts.contains(&v1);
            if has0 && has1 {
                continue;
            }
            surviving_tris += 1;
            let p_old = [
                positions[tri.verts[0]],
                positions[tri.verts[1]],
                positions[tri.verts[2]],
            ];
            let old_n = (p_old[1] - p_old[0]).cross(p_old[2] - p_old[0]);
            let p_new = [
                if tri.verts[0] == v0 || tri.verts[0] == v1 {
                    target
                } else {
                    p_old[0]
                },
                if tri.verts[1] == v0 || tri.verts[1] == v1 {
                    target
                } else {
                    p_old[1]
                },
                if tri.verts[2] == v0 || tri.verts[2] == v1 {
                    target
                } else {
                    p_old[2]
                },
            ];
            let new_n = (p_new[1] - p_new[0]).cross(p_new[2] - p_new[0]);
            if new_n.length_squared() <= 1e-16 {
                flips_or_invalid = true;
                break;
            }
            if old_n.length_squared() > 1e-16 && old_n.dot(new_n) <= 0.0 {
                flips_or_invalid = true;
                break;
            }
        }
        let removed_tris = shared_tris_idx.len();
        if flips_or_invalid || removed_tris == 0 || surviving_tris == 0 {
            continue;
        }
        if alive_tris.saturating_sub(removed_tris) < 4 {
            continue;
        }

        // Compute interpolation factor t along v0 -> v1 for smooth UV blending.
        let edge_vec = positions[v1] - positions[v0];
        let edge_len_sq = edge_vec.length_squared();
        let t_interp = if edge_len_sq > 1e-14 {
            ((target - positions[v0]).dot(edge_vec) / edge_len_sq).clamp(0.0, 1.0) as f32
        } else {
            0.5
        };

        // Sample UV interpolation across shared triangles when UV-continuous.
        let mut blended_uv: Option<[f32; 2]> = None;
        for &ti in &vert_tris[v0] {
            let tri = &tris[ti];
            if !tri.alive {
                continue;
            }
            let Some(uvs) = tri.uvs else {
                continue;
            };
            let pos0 = tri.verts.iter().position(|&v| v == v0);
            let pos1 = tri.verts.iter().position(|&v| v == v1);
            if let (Some(p0), Some(p1)) = (pos0, pos1) {
                let u0 = uvs[p0];
                let u1 = uvs[p1];
                blended_uv = Some([
                    u0[0] + (u1[0] - u0[0]) * t_interp,
                    u0[1] + (u1[1] - u0[1]) * t_interp,
                ]);
                break;
            }
        }

        // Commit collapse: merge v1 into v0.
        positions[v0] = target;
        quadrics[v0] = quadrics[v0].add(quadrics[v1]);
        is_boundary_vert[v0] = is_boundary_vert[v0] || is_boundary_vert[v1];
        is_seam_vert[v0] = is_seam_vert[v0] || is_seam_vert[v1];
        if let (Some(c0), Some(c1)) = (vcolors[v0], vcolors[v1]) {
            vcolors[v0] = Some([
                c0[0] + (c1[0] - c0[0]) * t_interp,
                c0[1] + (c1[1] - c0[1]) * t_interp,
                c0[2] + (c1[2] - c0[2]) * t_interp,
                c0[3] + (c1[3] - c0[3]) * t_interp,
            ]);
        } else if vcolors[v0].is_none() {
            vcolors[v0] = vcolors[v1];
        }
        sweights[v0] = blend_skin_weights(sweights[v0], sweights[v1]);

        vert_alive[v1] = false;
        vert_version[v0] = vert_version[v0].saturating_add(1);
        vert_version[v1] = vert_version[v1].saturating_add(1);

        let moved_tris = std::mem::take(&mut vert_tris[v1]);
        let mut neighbor_verts: BTreeSet<usize> = BTreeSet::new();

        for &ti in &vert_tris[v0] {
            let tri = &mut tris[ti];
            if !tri.alive {
                continue;
            }
            if tri.verts.contains(&v1) {
                tri.alive = false;
                alive_tris = alive_tris.saturating_sub(1);
            } else {
                if let (Some(buv), Some(uvs)) = (blended_uv, tri.uvs.as_mut()) {
                    for slot in 0..3 {
                        if tri.verts[slot] == v0 {
                            let d2 =
                                (uvs[slot][0] - buv[0]).powi(2) + (uvs[slot][1] - buv[1]).powi(2);
                            // Only blend UV if continuous (not across a UV island seam).
                            if d2 < 0.04 {
                                uvs[slot] = buv;
                            }
                        }
                    }
                }
                for &nv in &tri.verts {
                    if nv != v0 && vert_alive[nv] {
                        neighbor_verts.insert(nv);
                    }
                }
            }
        }

        for ti in moved_tris {
            let tri = &mut tris[ti];
            if !tri.alive {
                continue;
            }
            if tri.verts.contains(&v0) {
                tri.alive = false;
                alive_tris = alive_tris.saturating_sub(1);
                continue;
            }
            for slot in 0..3 {
                if tri.verts[slot] == v1 {
                    tri.verts[slot] = v0;
                    if let (Some(buv), Some(uvs)) = (blended_uv, tri.uvs.as_mut()) {
                        let d2 = (uvs[slot][0] - buv[0]).powi(2) + (uvs[slot][1] - buv[1]).powi(2);
                        if d2 < 0.04 {
                            uvs[slot] = buv;
                        }
                    }
                }
            }
            for &nv in &tri.verts {
                if nv != v0 && vert_alive[nv] {
                    neighbor_verts.insert(nv);
                }
            }
            vert_tris[v0].push(ti);
        }

        // Prune dead triangles from v0 adjacency list to keep memory bounded.
        vert_tris[v0].retain(|&ti| tris[ti].alive);

        // Re-score affected edges incident to v0.
        for nv in neighbor_verts {
            if vert_alive[nv] {
                heap.push(score_edge(
                    v0,
                    nv,
                    &positions,
                    &quadrics,
                    &vert_version,
                    &is_boundary_vert,
                    &is_seam_vert,
                ));
            }
        }
    }

    // Compact surviving vertices and faces into a fresh LowPolyMesh.
    let mut old_to_new: Vec<Option<usize>> = vec![None; vert_count];
    let mut new_vertices: Vec<Vec3> = Vec::new();
    let mut new_vcolors: BTreeMap<usize, [f32; 4]> = BTreeMap::new();
    let mut new_sweights: BTreeMap<usize, VertexSkinWeights> = BTreeMap::new();
    let mut new_faces: Vec<Face> = Vec::with_capacity(alive_tris);

    for tri in &tris {
        if !tri.alive {
            continue;
        }
        let [a, b, c] = tri.verts;
        if a == b || b == c || a == c {
            continue;
        }
        let mut mapped = [0usize; 3];
        for (slot, &old_i) in tri.verts.iter().enumerate() {
            let new_i = match old_to_new[old_i] {
                Some(idx) => idx,
                None => {
                    let idx = new_vertices.len();
                    let p = positions[old_i].as_vec3();
                    new_vertices.push(if p.is_finite() { p } else { Vec3::ZERO });
                    if let Some(col) = vcolors[old_i] {
                        new_vcolors.insert(idx, col);
                    }
                    if let Some(sw) = sweights[old_i] {
                        new_sweights.insert(idx, sw);
                    }
                    old_to_new[old_i] = Some(idx);
                    idx
                }
            };
            mapped[slot] = new_i;
        }
        if let Some(uvs) = tri.uvs {
            new_faces.push(Face::with_uvs(mapped.to_vec(), tri.material, uvs.to_vec()));
        } else {
            new_faces.push(Face::new(mapped.to_vec(), tri.material));
        }
    }

    if new_faces.is_empty() || new_vertices.is_empty() {
        return Ok(mesh.clone());
    }

    Ok(PolyMesh {
        vertices: new_vertices,
        faces: new_faces,
        texture: mesh.texture.clone(),
        normal_map: mesh.normal_map.clone(),
        ao_map: mesh.ao_map.clone(),
        roughness_map: mesh.roughness_map.clone(),
        lightmap: mesh.lightmap.clone(),
        matcap_map: mesh.matcap_map.clone(),
        face_sdf_map: mesh.face_sdf_map.clone(),
        hatching_ramp_map: mesh.hatching_ramp_map.clone(),
        paint_layers: Vec::new(),
        active_paint_layer: None,
        vertex_colors: new_vcolors,
        crease_edges: Vec::new(),
        uv_seams: Vec::new(),
        proxy_normals: BTreeMap::new(),
        modifiers: Vec::new(),
        primitive_segments: None,
        version: Default::default(),
        cached_local_bounds: Default::default(),
        cached_bvh: Default::default(),
        smooth_shading: mesh.smooth_shading,
        auto_smooth_angle_deg: mesh.auto_smooth_angle_deg,
        material: mesh.material,
        skin_weights: new_sweights,
        morphs: Default::default(),
    })
}

/// Generates an ordered LOD chain `(ratio, LowPolyMesh)` from highest to lowest detail (`D3b`).
pub fn generate_mesh_lods(
    mesh: &PolyMesh,
    ratios: &[f32],
) -> Result<Vec<(f32, PolyMesh)>, CoreError> {
    let normalized = normalize_lod_ratios(ratios)?;
    let mut out = Vec::with_capacity(normalized.len());
    for ratio in normalized {
        let lod_mesh = decimate_mesh_for_lod(mesh, ratio)?;
        out.push((ratio, lod_mesh));
    }
    Ok(out)
}

/// Re-bakes a tangent-space normal map transferring high-poly (`high_poly`) surface detail onto
/// a decimated low-poly (`low_poly`) LOD mesh in `low_poly`'s UV space (`AR4.1`, `au-028`).
pub fn rebake_lod_tangent_normal_map(
    high_poly: &PolyMesh,
    low_poly: &PolyMesh,
    resolution: u32,
    dilation_px: u32,
) -> Result<MeshTexture, CoreError> {
    if high_poly.faces.is_empty() || low_poly.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let res = resolution.clamp(16, MAX_MESH_TEX_SIZE);
    let dilate = dilation_px.clamp(0, 16);
    let low_tri = low_poly.to_triangulated_flat();
    let low_tri_count = low_tri.indices.len() / 3;
    if low_tri_count == 0 {
        return Err(CoreError::OutOfBounds);
    }

    let bvh = high_poly.bvh();
    if bvh.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let (bmin, bmax) = high_poly.bounds();
    let diag = (bmax - bmin).length().max(1e-2);
    let cage_dist = (diag * 0.12).clamp(0.02, 5.0);
    let smooth_high = if high_poly.smooth_shading {
        Some(super::compute_smooth_vertex_normals(high_poly))
    } else {
        None
    };

    let pixel_count = (res as usize).saturating_mul(res as usize);
    let mut covered = vec![false; pixel_count];
    let mut buf = vec![[128u8, 128u8, 255u8]; pixel_count];
    let res_f = res as f32;
    let max_coord = (res - 1) as i32;

    for t in 0..low_tri_count {
        let i0 = low_tri.indices[t * 3] as usize;
        let i1 = low_tri.indices[t * 3 + 1] as usize;
        let i2 = low_tri.indices[t * 3 + 2] as usize;
        let v0 = low_tri.vertices[i0];
        let v1 = low_tri.vertices[i1];
        let v2 = low_tri.vertices[i2];

        let uv0 = Vec2::from_array(v0.uv);
        let uv1 = Vec2::from_array(v1.uv);
        let uv2 = Vec2::from_array(v2.uv);
        if !uv0.is_finite() || !uv1.is_finite() || !uv2.is_finite() {
            continue;
        }
        let uv0 = uv0.clamp(Vec2::ZERO, Vec2::ONE);
        let uv1 = uv1.clamp(Vec2::ZERO, Vec2::ONE);
        let uv2 = uv2.clamp(Vec2::ZERO, Vec2::ONE);
        let area = edge_fn(uv0, uv1, uv2);
        if !area.is_finite() || area.abs() < 1e-10 {
            continue;
        }
        let inv_area = 1.0 / area;

        let min_px = ((uv0.x.min(uv1.x).min(uv2.x) * res_f).floor() as i32).clamp(0, max_coord);
        let max_px = ((uv0.x.max(uv1.x).max(uv2.x) * res_f).ceil() as i32).clamp(0, max_coord);
        let min_py = ((uv0.y.min(uv1.y).min(uv2.y) * res_f).floor() as i32).clamp(0, max_coord);
        let max_py = ((uv0.y.max(uv1.y).max(uv2.y) * res_f).ceil() as i32).clamp(0, max_coord);

        let p0 = Vec3::from_array(v0.position);
        let p1 = Vec3::from_array(v1.position);
        let p2 = Vec3::from_array(v2.position);
        let n0 = Vec3::from_array(v0.normal);
        let n1 = Vec3::from_array(v1.normal);
        let n2 = Vec3::from_array(v2.normal);
        let t0 = Vec3::new(v0.tangent[0], v0.tangent[1], v0.tangent[2]);
        let t1 = Vec3::new(v1.tangent[0], v1.tangent[1], v1.tangent[2]);
        let t2 = Vec3::new(v2.tangent[0], v2.tangent[1], v2.tangent[2]);
        let handedness = if v0.tangent[3] < 0.0 { -1.0 } else { 1.0 };

        for py in min_py..=max_py {
            let tv = (py as f32 + 0.5) / res_f;
            for px in min_px..=max_px {
                let tu = (px as f32 + 0.5) / res_f;
                let p_uv = Vec2::new(tu, tv);
                let w0 = edge_fn(uv1, uv2, p_uv) * inv_area;
                let w1 = edge_fn(uv2, uv0, p_uv) * inv_area;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }

                let idx = (py as usize) * (res as usize) + (px as usize);
                covered[idx] = true;

                let pos = p0 * w0 + p1 * w1 + p2 * w2;
                let n_low = (n0 * w0 + n1 * w1 + n2 * w2).normalize_or_zero();
                if n_low.length_squared() < 1e-6 {
                    continue;
                }
                let t_raw = t0 * w0 + t1 * w1 + t2 * w2;
                let t_ortho = t_raw - n_low * n_low.dot(t_raw);
                let t_dir = if t_ortho.length_squared() > 1e-6 {
                    t_ortho.normalize()
                } else {
                    let up = if n_low.y.abs() > 0.95 {
                        Vec3::X
                    } else {
                        Vec3::Y
                    };
                    up.cross(n_low).normalize_or_zero()
                };
                let b_dir = (n_low.cross(t_dir).normalize_or_zero()) * handedness;

                // Cast bi-directional cage rays (inward from +cage_dist and outward from -cage_dist).
                let hit_in = bvh.raycast_max_t(pos + n_low * cage_dist, -n_low, cage_dist * 2.0);
                let hit_out = bvh.raycast_max_t(pos - n_low * cage_dist, n_low, cage_dist * 2.0);
                let chosen = match (hit_in, hit_out) {
                    (Some(a), Some(b)) => {
                        if a.point.distance_squared(pos) <= b.point.distance_squared(pos) {
                            Some(a)
                        } else {
                            Some(b)
                        }
                    }
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };

                let mut n_high = if let Some(hit) = chosen {
                    if let Some(sh) = smooth_high.as_ref() {
                        sample_high_poly_smooth_normal(high_poly, sh, hit.face_id.0, hit.point)
                            .unwrap_or(hit.normal)
                    } else {
                        hit.normal
                    }
                } else {
                    n_low
                };
                if n_high.dot(n_low) < 0.0 {
                    n_high = -n_high;
                }

                let ts = Vec3::new(
                    n_high.dot(t_dir),
                    n_high.dot(b_dir),
                    n_high.dot(n_low).max(0.05),
                )
                .normalize_or_zero();
                let encoded = if ts.length_squared() > 1e-6 {
                    [
                        float_to_u8(ts.x * 0.5 + 0.5),
                        float_to_u8(ts.y * 0.5 + 0.5),
                        float_to_u8(ts.z * 0.5 + 0.5),
                    ]
                } else {
                    [128, 128, 255]
                };
                buf[idx] = encoded;
            }
        }
    }

    dilate_normal_rgb(&mut buf, &covered, res, dilate);
    Ok(rgb_to_texture(res, &buf))
}

fn sample_high_poly_smooth_normal(
    high_poly: &PolyMesh,
    smooth_normals: &[Vec3],
    face_idx: usize,
    hit_point: Vec3,
) -> Option<Vec3> {
    let face = high_poly.faces.get(face_idx)?;
    if face.vertices.len() < 3 {
        return None;
    }
    let i0 = *face.vertices.first()?;
    let v0 = *high_poly.vertices.get(i0)?;
    let n0 = high_poly
        .proxy_normals
        .get(&i0)
        .copied()
        .or_else(|| smooth_normals.get(i0).copied())?;
    let mut best_n = None;
    let mut best_err = f32::INFINITY;
    for k in 1..(face.vertices.len() - 1) {
        let i1 = *face.vertices.get(k)?;
        let i2 = *face.vertices.get(k + 1)?;
        let v1 = *high_poly.vertices.get(i1)?;
        let v2 = *high_poly.vertices.get(i2)?;
        let e0 = v1 - v0;
        let e1 = v2 - v0;
        let ep = hit_point - v0;
        let d00 = e0.dot(e0);
        let d01 = e0.dot(e1);
        let d11 = e1.dot(e1);
        let d20 = ep.dot(e0);
        let d21 = ep.dot(e1);
        let denom = d00 * d11 - d01 * d01;
        if denom.abs() <= 1e-12 {
            continue;
        }
        let v = (d11 * d20 - d01 * d21) / denom;
        let w = (d00 * d21 - d01 * d20) / denom;
        let u = 1.0 - v - w;
        let err = (-u).max(0.0) + (-v).max(0.0) + (-w).max(0.0);
        if err < best_err {
            best_err = err;
            let n1 = high_poly
                .proxy_normals
                .get(&i1)
                .copied()
                .or_else(|| smooth_normals.get(i1).copied())
                .unwrap_or(n0);
            let n2 = high_poly
                .proxy_normals
                .get(&i2)
                .copied()
                .or_else(|| smooth_normals.get(i2).copied())
                .unwrap_or(n0);
            let interp = (n0 * u.clamp(0.0, 1.0) + n1 * v.clamp(0.0, 1.0) + n2 * w.clamp(0.0, 1.0))
                .normalize_or_zero();
            if interp.length_squared() > 1e-6 {
                best_n = Some(interp);
            }
        }
    }
    best_n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::{create_primitive, smooth_subdivide_mesh};
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    fn tri_count(mesh: &PolyMesh) -> usize {
        mesh.faces
            .iter()
            .map(|f| f.vertices.len().saturating_sub(2))
            .sum()
    }

    #[test]
    fn normalize_lod_ratios_sorts_dedups_and_rejects_invalid() {
        let ok = normalize_lod_ratios(&[0.25, 1.0, 0.5, 0.5]).unwrap();
        assert_eq!(ok, vec![1.0, 0.5, 0.25]);
        assert!(normalize_lod_ratios(&[]).is_err());
        assert!(normalize_lod_ratios(&[0.01]).is_err());
        assert!(normalize_lod_ratios(&[1.2]).is_err());
        assert!(normalize_lod_ratios(&[f32::NAN]).is_err());
        assert!(normalize_lod_ratios(&[1.0, 0.8, 0.6, 0.5, 0.4, 0.3, 0.2]).is_err());
    }

    #[test]
    fn generate_mesh_lods_reduces_triangles_monotonically_and_preserves_uvs() {
        let mat = PaletteIndex::new(3).unwrap();
        let base = create_primitive(PrimitiveKind::Sphere, 1.0, mat);
        let mut dense = smooth_subdivide_mesh(&base).unwrap();
        // Assign valid UVs to every face so UV preservation is verified.
        for face in &mut dense.faces {
            face.uvs = face
                .vertices
                .iter()
                .map(|&vi| {
                    let p = dense.vertices[vi];
                    [
                        (p.x * 0.5 + 0.5).clamp(0.0, 1.0),
                        (p.y * 0.5 + 0.5).clamp(0.0, 1.0),
                    ]
                })
                .collect();
        }
        let orig_tris = tri_count(&dense);
        assert!(orig_tris > 100);

        let lods = generate_mesh_lods(&dense, &[1.0, 0.5, 0.25]).unwrap();
        assert_eq!(lods.len(), 3);
        let t0 = tri_count(&lods[0].1);
        let t1 = tri_count(&lods[1].1);
        let t2 = tri_count(&lods[2].1);
        assert_eq!(t0, orig_tris);
        assert!(t1 < t0, "expected LOD1 ({t1}) < LOD0 ({t0})");
        assert!(t2 < t1, "expected LOD2 ({t2}) < LOD1 ({t1})");
        assert!(t2 >= 4);

        for (_, lod_mesh) in &lods {
            for face in &lod_mesh.faces {
                assert_eq!(face.uvs.len(), face.vertices.len());
                assert_eq!(face.material, mat);
                for uv in &face.uvs {
                    assert!(uv[0].is_finite() && uv[1].is_finite());
                }
            }
        }

        // Deterministic across repeated runs.
        let lods_b = generate_mesh_lods(&dense, &[1.0, 0.5, 0.25]).unwrap();
        assert_eq!(lods[1].1.vertices, lods_b[1].1.vertices);
        assert_eq!(lods[2].1.faces, lods_b[2].1.faces);
    }

    #[test]
    fn ar4_1_rebake_lod_tangent_normal_map_transfers_highpoly_normals() {
        let mat = PaletteIndex::new(1).unwrap();
        let mut high = create_primitive(PrimitiveKind::Sphere, 1.0, mat);
        high = smooth_subdivide_mesh(&high).unwrap();
        high.smooth_shading = true;
        let low = decimate_mesh_for_lod(&high, 0.25).unwrap();
        assert!(low.triangle_count() < high.triangle_count());

        let normal_tex = rebake_lod_tangent_normal_map(&high, &low, 64, 2).unwrap();
        assert_eq!((normal_tex.width, normal_tex.height), (64, 64));
        let mut varied = 0usize;
        for px in normal_tex.rgba.as_chunks::<4>().0 {
            assert!(px[2] >= 128, "tangent normal Z must point outward");
            assert_eq!(px[3], 255);
            if px[0].abs_diff(128) > 4 || px[1].abs_diff(128) > 4 {
                varied += 1;
            }
        }
        assert!(
            varied > 32,
            "re-baked LOD normal map should encode non-flat high-poly surface detail (varied={varied})"
        );
    }
}
