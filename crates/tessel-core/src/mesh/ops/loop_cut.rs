use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::face::Face;
use crate::mesh::lowpoly::LowPolyMesh;
use crate::mesh::nano::FaceId;
use crate::mesh::uv_seam::canonical_edge;

/// Maximum parallel loop cuts per operation (`D1c`).
pub const MAX_LOOP_CUTS: usize = 16;

/// How the caller selects which quad edge ring to cut (`D1c`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum LoopCutTarget {
    /// Explicit edge `[v0, v1]` belonging to a quad face; walks the full quad edge ring.
    Edge(usize, usize),
    /// Specific quad `face_id` and its local edge index (`0..4`).
    FaceEdge { face_id: FaceId, edge_index: usize },
    /// Automatic ring selection: picks the quad ring whose cut edges align best with `axis`
    /// (`0=X`, `1=Y`, `2=Z`), optionally preferring the ring closest to `position` along `axis`.
    Axis { axis: u8, position: Option<f32> },
}

/// Parameters for `mesh_loop_cut` (`D1c`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LoopCutParams {
    pub target: LoopCutTarget,
    /// Number of parallel loop cuts (`1..=16`, default `1`).
    pub cuts: usize,
    /// Slide factor in `0.05..=0.95` (`0.5` = centered/evenly spaced).
    pub factor: f32,
}

/// Summary returned by [`loop_cut_mesh`].
#[derive(Debug, Clone, PartialEq)]
pub struct LoopCutResult {
    pub mesh: LowPolyMesh,
    pub cut_edges: usize,
    pub split_faces: usize,
    pub added_vertices: usize,
    pub closed_loop: bool,
}

fn compute_cut_fractions(cuts: usize, factor: f32) -> Vec<f32> {
    let f = factor.clamp(0.05, 0.95);
    if cuts == 1 {
        return vec![f];
    }
    let shift = f - 0.5;
    let step = 1.0 / ((cuts + 1) as f32);
    let max_shift = (step * 0.45).min(0.45);
    let applied_shift = shift.clamp(-max_shift, max_shift);
    (1..=cuts)
        .map(|i| ((i as f32) * step + applied_shift).clamp(0.02, 0.98))
        .collect()
}

fn find_edge_in_quad(verts: &[usize], a: usize, b: usize) -> Option<(usize, bool)> {
    if verts.len() != 4 {
        return None;
    }
    for k in 0..4 {
        let u = verts[k];
        let v = verts[(k + 1) % 4];
        if u == a && v == b {
            return Some((k, true));
        }
        if u == b && v == a {
            return Some((k, false));
        }
    }
    None
}

fn opposite_directed_edge(verts: &[usize], k: usize, forward: bool) -> (usize, usize) {
    if forward {
        (verts[(k + 3) % 4], verts[(k + 2) % 4])
    } else {
        (verts[(k + 2) % 4], verts[(k + 3) % 4])
    }
}

struct EdgeRing {
    /// Canonical edge -> directed orientation `(u, v)` along the ring.
    directed_edges: BTreeMap<(usize, usize), (usize, usize)>,
    /// Quad face index -> local edge index `k` (`0..4`) that is cut (along with `(k+2)%4`).
    ring_faces: BTreeMap<usize, usize>,
    closed: bool,
}

fn build_edge_to_faces(mesh: &LowPolyMesh) -> BTreeMap<(usize, usize), Vec<usize>> {
    let mut map: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            let ce = canonical_edge(a, b);
            let entry = map.entry(ce).or_default();
            if !entry.contains(&fi) {
                entry.push(fi);
            }
        }
    }
    map
}

fn walk_quad_edge_ring(
    mesh: &LowPolyMesh,
    edge_faces: &BTreeMap<(usize, usize), Vec<usize>>,
    seed_u: usize,
    seed_v: usize,
) -> EdgeRing {
    let seed_ce = canonical_edge(seed_u, seed_v);
    let mut directed_edges: BTreeMap<(usize, usize), (usize, usize)> = BTreeMap::new();
    let mut ring_faces: BTreeMap<usize, usize> = BTreeMap::new();
    directed_edges.insert(seed_ce, (seed_u, seed_v));

    let incident = edge_faces.get(&seed_ce).cloned().unwrap_or_default();
    let mut closed = false;

    for start_fi in incident {
        if ring_faces.contains_key(&start_fi) {
            continue;
        }
        let mut cur_fi = start_fi;
        let mut cur_u = seed_u;
        let mut cur_v = seed_v;

        while let Some(face) = mesh.faces.get(cur_fi) {
            let Some((k, forward)) = find_edge_in_quad(&face.vertices, cur_u, cur_v) else {
                break;
            };
            if ring_faces.contains_key(&cur_fi) {
                break;
            }
            ring_faces.insert(cur_fi, k);

            let (opp_u, opp_v) = opposite_directed_edge(&face.vertices, k, forward);
            let opp_ce = canonical_edge(opp_u, opp_v);

            if opp_ce == seed_ce {
                closed = true;
                break;
            }
            if directed_edges.contains_key(&opp_ce) {
                closed = true;
                break;
            }
            directed_edges.insert(opp_ce, (opp_u, opp_v));

            let Some(next_faces) = edge_faces.get(&opp_ce) else {
                break;
            };
            // Only continue cleanly across manifold edges shared by exactly 2 faces.
            if next_faces.len() != 2 {
                break;
            }
            let next_fi = if next_faces[0] == cur_fi {
                next_faces[1]
            } else {
                next_faces[0]
            };
            if ring_faces.contains_key(&next_fi) {
                closed = true;
                break;
            }
            cur_fi = next_fi;
            cur_u = opp_u;
            cur_v = opp_v;
        }
    }

    EdgeRing {
        directed_edges,
        ring_faces,
        closed,
    }
}

fn select_seed_edge_by_axis(
    mesh: &LowPolyMesh,
    edge_faces: &BTreeMap<(usize, usize), Vec<usize>>,
    axis: u8,
    position: Option<f32>,
) -> Option<(usize, usize)> {
    let axis_vec = match axis {
        0 => Vec3::X,
        1 => Vec3::Y,
        _ => Vec3::Z,
    };
    let axis_idx = usize::from(axis);
    let (bmin, bmax) = mesh.bounds();
    let target_pos = position.unwrap_or((bmin[axis_idx] + bmax[axis_idx]) * 0.5);

    // Candidate edges belonging to at least one quad face.
    let mut visited_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut best: Option<((usize, usize), f32, usize, f32)> = None;

    for (&(a, b), faces) in edge_faces {
        if visited_edges.contains(&(a, b)) {
            continue;
        }
        let has_quad = faces
            .iter()
            .any(|&fi| mesh.faces.get(fi).is_some_and(|f| f.vertices.len() == 4));
        if !has_quad {
            continue;
        }
        let (Some(&pa), Some(&pb)) = (mesh.vertices.get(a), mesh.vertices.get(b)) else {
            continue;
        };
        let dir = (pb - pa).normalize_or_zero();
        let align = dir.dot(axis_vec).abs();
        if align < 0.25 {
            continue;
        }
        // Orient seed edge positively along axis so `factor` slides consistently along +axis.
        let (u, v) = if (pb - pa).dot(axis_vec) >= 0.0 {
            (a, b)
        } else {
            (b, a)
        };
        let ring = walk_quad_edge_ring(mesh, edge_faces, u, v);
        if ring.ring_faces.is_empty() {
            continue;
        }
        let mut avg_align = 0.0f32;
        let mut avg_coord = 0.0f32;
        let mut cnt = 0usize;
        for (&ce, &(eu, ev)) in &ring.directed_edges {
            visited_edges.insert(ce);
            if let (Some(&p0), Some(&p1)) = (mesh.vertices.get(eu), mesh.vertices.get(ev)) {
                let d = (p1 - p0).normalize_or_zero();
                avg_align += d.dot(axis_vec).abs();
                avg_coord += ((p0 + p1) * 0.5)[axis_idx];
                cnt += 1;
            }
        }
        if cnt == 0 {
            continue;
        }
        avg_align /= cnt as f32;
        avg_coord /= cnt as f32;
        let dist = (avg_coord - target_pos).abs();
        let face_cnt = ring.ring_faces.len();

        let is_better = match best {
            None => true,
            Some((_, best_align, best_faces, best_dist)) => {
                // Prefer strongly axis-aligned rings (>= 0.65), then closer to target position, then larger ring.
                let cand_strong = avg_align >= 0.65;
                let best_strong = best_align >= 0.65;
                if cand_strong != best_strong {
                    cand_strong
                } else if (dist - best_dist).abs() > 1e-3 {
                    dist < best_dist
                } else if face_cnt != best_faces {
                    face_cnt > best_faces
                } else {
                    avg_align > best_align
                }
            }
        };
        if is_better {
            best = Some(((u, v), avg_align, face_cnt, dist));
        }
    }

    best.map(|(e, _, _, _)| e)
}

/// Inserts `params.cuts` parallel loop cuts across a quad edge ring on `mesh`, preserving outward
/// winding, materials, and UVs while splitting adjacent boundary polygons cleanly to avoid T-junctions (`D1c`).
pub fn loop_cut_mesh(
    mesh: &LowPolyMesh,
    params: &LoopCutParams,
) -> Result<LoopCutResult, CoreError> {
    if !(1..=MAX_LOOP_CUTS).contains(&params.cuts)
        || !params.factor.is_finite()
        || !(0.05..=0.95).contains(&params.factor)
        || mesh.vertices.is_empty()
        || mesh.faces.is_empty()
    {
        return Err(CoreError::OutOfBounds);
    }

    let edge_faces = build_edge_to_faces(mesh);

    let (seed_u, seed_v) = match params.target {
        LoopCutTarget::Edge(a, b) => {
            if a == b || a >= mesh.vertices.len() || b >= mesh.vertices.len() {
                return Err(CoreError::OutOfBounds);
            }
            let ce = canonical_edge(a, b);
            let faces = edge_faces.get(&ce).ok_or(CoreError::OutOfBounds)?;
            if !faces
                .iter()
                .any(|&fi| mesh.faces.get(fi).is_some_and(|f| f.vertices.len() == 4))
            {
                return Err(CoreError::OutOfBounds);
            }
            (a, b)
        }
        LoopCutTarget::FaceEdge {
            face_id,
            edge_index,
        } => {
            let face = mesh.faces.get(face_id.0).ok_or(CoreError::OutOfBounds)?;
            if face.vertices.len() != 4 || edge_index >= 4 {
                return Err(CoreError::OutOfBounds);
            }
            (
                face.vertices[edge_index],
                face.vertices[(edge_index + 1) % 4],
            )
        }
        LoopCutTarget::Axis { axis, position } => {
            if axis > 2 || position.is_some_and(|p| !p.is_finite()) {
                return Err(CoreError::OutOfBounds);
            }
            select_seed_edge_by_axis(mesh, &edge_faces, axis, position)
                .ok_or(CoreError::OutOfBounds)?
        }
    };

    let ring = walk_quad_edge_ring(mesh, &edge_faces, seed_u, seed_v);
    if ring.ring_faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }

    let fracs = compute_cut_fractions(params.cuts, params.factor);
    let mut out = mesh.clone();
    out.skin_weights.clear();
    out.morphs.clear();

    // Create split vertices for every edge in the ring.
    // Stored as `canonical_edge -> (dir_u, dir_v, Vec<new_vert_idx_from_u_to_v>)`.
    let mut edge_splits: BTreeMap<(usize, usize), (usize, usize, Vec<usize>)> = BTreeMap::new();
    let initial_verts = out.vertices.len();

    for (&ce, &(u, v)) in &ring.directed_edges {
        let pu = *out.vertices.get(u).ok_or(CoreError::OutOfBounds)?;
        let pv = *out.vertices.get(v).ok_or(CoreError::OutOfBounds)?;
        let vc_u = mesh.vertex_colors.get(&u).copied();
        let vc_v = mesh.vertex_colors.get(&v).copied();
        let mut mids = Vec::with_capacity(fracs.len());
        for &t in &fracs {
            let idx = out.vertices.len();
            out.vertices.push(pu.lerp(pv, t));
            if let (Some(cu), Some(cv)) = (vc_u, vc_v) {
                out.vertex_colors.insert(
                    idx,
                    [
                        cu[0] + (cv[0] - cu[0]) * t,
                        cu[1] + (cv[1] - cu[1]) * t,
                        cu[2] + (cv[2] - cu[2]) * t,
                        cu[3] + (cv[3] - cu[3]) * t,
                    ],
                );
            }
            mids.push(idx);
        }
        edge_splits.insert(ce, (u, v, mids));
    }

    let get_chain = |p: usize, q: usize| -> Option<(Vec<usize>, Vec<f32>)> {
        let ce = canonical_edge(p, q);
        let (u, v, mids) = edge_splits.get(&ce)?;
        let mut chain_v = Vec::with_capacity(mids.len() + 2);
        let mut chain_t = Vec::with_capacity(mids.len() + 2);
        chain_v.push(p);
        chain_t.push(0.0);
        if *u == p && *v == q {
            for (&vid, &t) in mids.iter().zip(fracs.iter()) {
                chain_v.push(vid);
                chain_t.push(t);
            }
        } else {
            for (&vid, &t) in mids.iter().rev().zip(fracs.iter().rev()) {
                chain_v.push(vid);
                chain_t.push(1.0 - t);
            }
        }
        chain_v.push(q);
        chain_t.push(1.0);
        Some((chain_v, chain_t))
    };

    let mut new_faces = Vec::with_capacity(mesh.faces.len() + ring.ring_faces.len() * params.cuts);
    for (fi, face) in mesh.faces.iter().enumerate() {
        if let Some(&k) = ring.ring_faces.get(&fi) {
            let q = [
                face.vertices[k],
                face.vertices[(k + 1) % 4],
                face.vertices[(k + 2) % 4],
                face.vertices[(k + 3) % 4],
            ];
            let has_uvs = face.uvs.len() == 4;
            let q_uv = if has_uvs {
                [
                    face.uvs[k],
                    face.uvs[(k + 1) % 4],
                    face.uvs[(k + 2) % 4],
                    face.uvs[(k + 3) % 4],
                ]
            } else {
                [[0.0, 0.0]; 4]
            };

            let (c0_v, c0_t) = get_chain(q[0], q[1]).ok_or(CoreError::OutOfBounds)?;
            let (c2_v, c2_t) = get_chain(q[3], q[2]).ok_or(CoreError::OutOfBounds)?;

            let segs = c0_v.len().saturating_sub(1);
            for s in 0..segs {
                let mut sub = Face::new(
                    vec![c0_v[s], c0_v[s + 1], c2_v[s + 1], c2_v[s]],
                    face.material,
                );
                if has_uvs {
                    let lerp_uv = |a: [f32; 2], b: [f32; 2], t: f32| -> [f32; 2] {
                        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
                    };
                    sub.uvs = vec![
                        lerp_uv(q_uv[0], q_uv[1], c0_t[s]),
                        lerp_uv(q_uv[0], q_uv[1], c0_t[s + 1]),
                        lerp_uv(q_uv[3], q_uv[2], c2_t[s + 1]),
                        lerp_uv(q_uv[3], q_uv[2], c2_t[s]),
                    ];
                }
                new_faces.push(sub);
            }
        } else {
            // Preserve watertight manifold topology if any non-ring face shares a split edge.
            let n = face.vertices.len();
            let has_uvs = face.uvs.len() == n;
            let mut touched = false;
            for i in 0..n {
                let ce = canonical_edge(face.vertices[i], face.vertices[(i + 1) % n]);
                if edge_splits.contains_key(&ce) {
                    touched = true;
                    break;
                }
            }
            if !touched {
                new_faces.push(face.clone());
            } else {
                let mut verts = Vec::with_capacity(n + params.cuts);
                let mut uvs = if has_uvs {
                    Vec::with_capacity(n + params.cuts)
                } else {
                    Vec::new()
                };
                for i in 0..n {
                    let p = face.vertices[i];
                    let q = face.vertices[(i + 1) % n];
                    verts.push(p);
                    if has_uvs {
                        uvs.push(face.uvs[i]);
                    }
                    if let Some((chain_v, chain_t)) = get_chain(p, q) {
                        for idx in 1..(chain_v.len() - 1) {
                            verts.push(chain_v[idx]);
                            if has_uvs {
                                let ua = face.uvs[i];
                                let ub = face.uvs[(i + 1) % n];
                                let t = chain_t[idx];
                                uvs.push([
                                    ua[0] + (ub[0] - ua[0]) * t,
                                    ua[1] + (ub[1] - ua[1]) * t,
                                ]);
                            }
                        }
                    }
                }
                let mut updated = Face::new(verts, face.material);
                if has_uvs {
                    updated.uvs = uvs;
                }
                new_faces.push(updated);
            }
        }
    }

    let added_vertices = out.vertices.len().saturating_sub(initial_verts);
    out.faces = new_faces;
    out.mark_dirty();

    Ok(LoopCutResult {
        mesh: out,
        cut_edges: ring.directed_edges.len(),
        split_faces: ring.ring_faces.len(),
        added_vertices,
        closed_loop: ring.closed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::npr::validate_mesh_topology;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn loop_cut_cube_along_y_splits_four_sides_watertight() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat);
        assert_eq!(cube.faces.len(), 6);
        assert_eq!(cube.vertices.len(), 8);

        let res = loop_cut_mesh(
            &cube,
            &LoopCutParams {
                target: LoopCutTarget::Axis {
                    axis: 1,
                    position: None,
                },
                cuts: 1,
                factor: 0.5,
            },
        )
        .unwrap();

        assert!(res.closed_loop);
        assert_eq!(res.cut_edges, 4);
        assert_eq!(res.split_faces, 4);
        assert_eq!(res.added_vertices, 4);
        assert_eq!(res.mesh.faces.len(), 10);
        assert_eq!(res.mesh.vertices.len(), 12);

        let topo = validate_mesh_topology(&res.mesh);
        assert_eq!(topo.non_manifold_edges, 0);
        assert_eq!(topo.degenerate_normals, 0);
        assert!(topo.is_clean);
    }

    #[test]
    fn loop_cut_multi_cuts_and_slide_factor_work_on_cylinder() {
        let mat = PaletteIndex::new(2).unwrap();
        let cyl = create_primitive(PrimitiveKind::Cylinder, 2.0, mat);
        let side_quads = cyl.faces.iter().filter(|f| f.vertices.len() == 4).count();

        let res = loop_cut_mesh(
            &cyl,
            &LoopCutParams {
                target: LoopCutTarget::Axis {
                    axis: 1,
                    position: None,
                },
                cuts: 3,
                factor: 0.6,
            },
        )
        .unwrap();

        assert!(res.closed_loop);
        assert_eq!(res.split_faces, side_quads);
        assert_eq!(res.mesh.faces.len(), cyl.faces.len() + side_quads * 3);
        let topo = validate_mesh_topology(&res.mesh);
        assert_eq!(topo.non_manifold_edges, 0);
        assert_eq!(topo.degenerate_normals, 0);
    }
}
