//! Phase M6 (`§2.10`) — 3D Voronoi Fracture (`Shatter`) & Modular Architecture Math:
//! - Exact 3D Voronoi cell bisector half-space clipping yielding closed watertight shards
//!   with impact-concentrated seed placement
//! - `Blondel's Law` ergonomic staircase solver (`2R + T ≈ 0.63 m`) synchronized with
//!   `View Renderer` character step-up height (`DEFAULT_STEP_UP_HEIGHT_M`)
//! - Exact 1-matrix `Socket_A -> Socket_B` modular architectural snapping (`position + forward + up`)

use glam::{DVec3, Mat3, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{Face, LowPolyMesh};
use crate::palette::PaletteIndex;
use crate::scene::{Transform, DEFAULT_STEP_UP_HEIGHT_M};

use super::nano::{ensure_finite_f32, ensure_finite_vec3, MATH_EPSILON};
use super::procedural::SeededRng;
use super::spatial3d::signed_mesh_volume_and_com;

/// Maximum Voronoi fracture shards permitted per operation.
pub const MAX_VORONOI_SHARDS: usize = 48;
/// Minimum Voronoi fracture shards permitted per operation.
pub const MIN_VORONOI_SHARDS: usize = 2;

/// Parameters for 3D Voronoi Fracture (`Shatter`, `§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoronoiFractureParams {
    /// Target shard count (`2..=48`, default `8`).
    pub seed_count: usize,
    /// Optional local-space impact point around which seeds cluster more densely.
    pub impact_point: Option<Vec3>,
    /// Impact clustering concentration in `[0.0, 1.0]` (`0` = uniform, `1` = tightly concentrated).
    pub impact_concentration: f32,
    /// Radial outward explosion separation offset applied to each shard (meters, `>= 0`).
    pub explode_offset: f32,
    /// Deterministic PRNG seed.
    pub seed: u64,
    /// Palette slot assigned to freshly exposed interior fracture planes.
    pub interior_material: PaletteIndex,
}

impl Default for VoronoiFractureParams {
    fn default() -> Self {
        Self {
            seed_count: 8,
            impact_point: None,
            impact_concentration: 0.65,
            explode_offset: 0.04,
            seed: 1337,
            interior_material: PaletteIndex::DEFAULT_ACTIVE,
        }
    }
}

/// Single watertight 3D Voronoi fracture shard (`§2.10`).
#[derive(Debug, Clone, PartialEq)]
pub struct VoronoiCellShard {
    pub cell_index: usize,
    pub seed_point: Vec3,
    pub centroid: Vec3,
    pub volume: f32,
    pub mesh: LowPolyMesh,
}

/// Result of [`fracture_mesh_voronoi`].
#[derive(Debug, Clone, PartialEq)]
pub struct VoronoiFractureResult {
    pub shards: Vec<VoronoiCellShard>,
    pub total_triangles: usize,
    pub watertight_shard_count: usize,
}

/// Indexed convex polyhedron stored in double precision (`DVec3`) so sequential Voronoi
/// half-space clips share canonical cut-vertex IDs across adjacent faces with zero drift
/// or welding-tolerance cracks (`IM-16`).
#[derive(Clone)]
struct IndexedPolyFace {
    verts: Vec<usize>,
    material: PaletteIndex,
}

#[derive(Clone)]
struct IndexedPolyhedron {
    verts: Vec<DVec3>,
    faces: Vec<IndexedPolyFace>,
}

fn dvec3_newell_normal(verts: &[DVec3]) -> DVec3 {
    let n = verts.len();
    if n < 3 {
        return DVec3::ZERO;
    }
    let centroid = verts.iter().copied().sum::<DVec3>() / (n as f64);
    let mut normal = DVec3::ZERO;
    for i in 0..n {
        let a = verts[i] - centroid;
        let b = verts[(i + 1) % n] - centroid;
        normal += a.cross(b);
    }
    normal.normalize_or_zero()
}

fn face_newell_normal(verts: &[Vec3]) -> Vec3 {
    let n = verts.len();
    if n < 3 {
        return Vec3::ZERO;
    }
    let centroid = verts.iter().copied().sum::<Vec3>() / n as f32;
    let mut normal = Vec3::ZERO;
    for i in 0..n {
        let a = verts[i] - centroid;
        let b = verts[(i + 1) % n] - centroid;
        normal += a.cross(b);
    }
    normal.normalize_or_zero()
}

/// Converts a closed, watertight, convex [`LowPolyMesh`] into outward-oriented planar
/// [`ClipPolyFace`] polygons and their half-space planes `(normal, d)` (`normal · x <= d`).
///
/// Fails fast with [`CoreError::InvalidGeometry`] when `mesh` is open, non-manifold, degenerate,
/// or non-convex instead of silently replacing the mesh with its AABB box (`IM-16`).
struct ConvexPolyhedronData {
    poly: IndexedPolyhedron,
    planes: Vec<(Vec3, f32)>,
    centroid: Vec3,
    clip_eps: f64,
}

fn mesh_to_convex_polyhedron(mesh: &LowPolyMesh) -> Result<ConvexPolyhedronData, CoreError> {
    if mesh.vertices.is_empty() || mesh.faces.len() < 4 {
        return Err(CoreError::InvalidGeometry {
            operation: "fracture_mesh_voronoi".into(),
            reason: "mesh must have at least 4 faces to form a closed 3D volume".into(),
        });
    }
    for &v in &mesh.vertices {
        ensure_finite_vec3(v)?;
    }
    let (bmin, bmax) = mesh.bounds();
    let ext = bmax - bmin;
    let max_ext = ext.max_element();
    if ext.x <= 1e-4 || ext.y <= 1e-4 || ext.z <= 1e-4 || !max_ext.is_finite() {
        return Err(CoreError::InvalidGeometry {
            operation: "fracture_mesh_voronoi".into(),
            reason: "mesh bounding volume is degenerate along at least one axis".into(),
        });
    }

    // 1. Weld coincident vertices so split-UV/hard-edge meshes form clean topological edges.
    let weld_eps = (max_ext * 1e-5).clamp(1e-6, 1e-4);
    let weld_eps_sq = weld_eps * weld_eps;
    let mut welded_verts: Vec<Vec3> = Vec::with_capacity(mesh.vertices.len());
    let mut remap: Vec<usize> = Vec::with_capacity(mesh.vertices.len());
    for &v in &mesh.vertices {
        if let Some(existing) = welded_verts
            .iter()
            .position(|&q| q.distance_squared(v) <= weld_eps_sq)
        {
            remap.push(existing);
        } else {
            let idx = welded_verts.len();
            welded_verts.push(v);
            remap.push(idx);
        }
    }

    // 2. Remap face loops and verify closed watertight manifold edge topology.
    let mut remapped_faces: Vec<(Vec<usize>, PaletteIndex)> = Vec::with_capacity(mesh.faces.len());
    let mut edge_counts = std::collections::BTreeMap::<(usize, usize), u32>::new();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    for face in &mesh.faces {
        if face.vertices.len() < 3 {
            continue;
        }
        let mut loop_idx: Vec<usize> = Vec::with_capacity(face.vertices.len());
        for &orig in &face.vertices {
            let Some(&mapped) = remap.get(orig) else {
                return Err(CoreError::InvalidGeometry {
                    operation: "fracture_mesh_voronoi".into(),
                    reason: "mesh face references out-of-range vertex index".into(),
                });
            };
            if loop_idx.last().copied() != Some(mapped) {
                loop_idx.push(mapped);
            }
        }
        while loop_idx.len() > 1 && loop_idx.first() == loop_idx.last() {
            loop_idx.pop();
        }
        if loop_idx.len() < 3 {
            continue;
        }
        let m = loop_idx.len();
        for i in 0..m {
            let a = loop_idx[i];
            let b = loop_idx[(i + 1) % m];
            let key = if a < b { (a, b) } else { (b, a) };
            *edge_counts.entry(key).or_insert(0) += 1;
        }
        for k in 1..(m - 1) {
            tris.push([loop_idx[0], loop_idx[k], loop_idx[k + 1]]);
        }
        remapped_faces.push((loop_idx, face.material));
    }

    if remapped_faces.len() < 4 || edge_counts.is_empty() || !edge_counts.values().all(|&c| c == 2)
    {
        return Err(CoreError::InvalidGeometry {
            operation: "fracture_mesh_voronoi".into(),
            reason:
                "mesh must be closed and watertight (open boundary or non-manifold edges detected)"
                    .into(),
        });
    }

    let vol_rep = signed_mesh_volume_and_com(&welded_verts, &tris)?;
    if vol_rep.signed_volume.abs() <= 1e-7 {
        return Err(CoreError::InvalidGeometry {
            operation: "fracture_mesh_voronoi".into(),
            reason: "mesh has near-zero enclosed volume".into(),
        });
    }
    let flip_winding = vol_rep.signed_volume < 0.0;
    let mesh_centroid = vol_rep.center_of_mass;

    // 3. Emit outward-oriented indexed planar faces (splitting non-planar quads along their convex diagonal).
    let planarity_tol = max_ext * 1e-4 + 1e-5;
    let mut poly_faces: Vec<IndexedPolyFace> = Vec::with_capacity(remapped_faces.len());
    for (mut idx_loop, mat) in remapped_faces {
        if flip_winding {
            idx_loop.reverse();
        }
        let pts: Vec<Vec3> = idx_loop.iter().map(|&i| welded_verts[i]).collect();
        let n = face_newell_normal(&pts);
        if n.length_squared() <= 1e-10 {
            return Err(CoreError::InvalidGeometry {
                operation: "fracture_mesh_voronoi".into(),
                reason: "mesh contains a zero-area degenerate face".into(),
            });
        }
        let d0 = n.dot(pts[0]);
        let is_planar =
            pts.len() == 3 || pts.iter().all(|&p| (n.dot(p) - d0).abs() <= planarity_tol);

        if is_planar {
            poly_faces.push(IndexedPolyFace {
                verts: idx_loop,
                material: mat,
            });
        } else if pts.len() == 4 {
            // Choose the diagonal that produces a convex fold so spherical quads remain convex.
            let n_ac0 = (pts[1] - pts[0]).cross(pts[2] - pts[0]).normalize_or_zero();
            let diag_ac_convex = n_ac0.dot(pts[3] - pts[0]) <= planarity_tol;
            if diag_ac_convex {
                poly_faces.push(IndexedPolyFace {
                    verts: vec![idx_loop[0], idx_loop[1], idx_loop[2]],
                    material: mat,
                });
                poly_faces.push(IndexedPolyFace {
                    verts: vec![idx_loop[0], idx_loop[2], idx_loop[3]],
                    material: mat,
                });
            } else {
                poly_faces.push(IndexedPolyFace {
                    verts: vec![idx_loop[0], idx_loop[1], idx_loop[3]],
                    material: mat,
                });
                poly_faces.push(IndexedPolyFace {
                    verts: vec![idx_loop[1], idx_loop[2], idx_loop[3]],
                    material: mat,
                });
            }
        } else {
            for k in 1..(idx_loop.len() - 1) {
                poly_faces.push(IndexedPolyFace {
                    verts: vec![idx_loop[0], idx_loop[k], idx_loop[k + 1]],
                    material: mat,
                });
            }
        }
    }

    if poly_faces.len() < 4 {
        return Err(CoreError::InvalidGeometry {
            operation: "fracture_mesh_voronoi".into(),
            reason: "mesh produced fewer than 4 non-degenerate planar faces".into(),
        });
    }

    // 4. Verify strict convexity against every face half-space plane.
    let convex_tol = max_ext * 2e-3 + 1e-4;
    let mut planes: Vec<(Vec3, f32)> = Vec::with_capacity(poly_faces.len());
    for pf in &poly_faces {
        let pts: Vec<Vec3> = pf.verts.iter().map(|&i| welded_verts[i]).collect();
        let n = face_newell_normal(&pts);
        if n.length_squared() <= 1e-10 {
            continue;
        }
        let d = n.dot(pts[0]);
        for &v in &welded_verts {
            if n.dot(v) - d > convex_tol {
                return Err(CoreError::InvalidGeometry {
                    operation: "fracture_mesh_voronoi".into(),
                    reason: "3D Voronoi half-space fracture requires a closed convex mesh; non-convex geometry is rejected instead of being replaced by its bounding box"
                        .into(),
                });
            }
        }
        planes.push((n, d));
    }

    let poly_verts: Vec<DVec3> = welded_verts.iter().map(|&v| v.as_dvec3()).collect();
    let clip_eps = (f64::from(max_ext) * 1e-9).max(1e-10);
    Ok(ConvexPolyhedronData {
        poly: IndexedPolyhedron {
            verts: poly_verts,
            faces: poly_faces,
        },
        planes,
        centroid: mesh_centroid,
        clip_eps,
    })
}

fn point_inside_convex_planes(p: Vec3, planes: &[(Vec3, f32)], margin: f32) -> bool {
    planes.iter().all(|&(n, d)| n.dot(p) <= d - margin)
}

fn clamp_point_inside_convex_planes(
    p: Vec3,
    interior_origin: Vec3,
    planes: &[(Vec3, f32)],
    margin: f32,
) -> Vec3 {
    if point_inside_convex_planes(p, planes, margin) {
        return p;
    }
    let dir = p - interior_origin;
    let mut t_max = 1.0f32;
    for &(n, d) in planes {
        let denom = n.dot(dir);
        if denom > 1e-7 {
            let limit = (d - margin) - n.dot(interior_origin);
            let t = (limit / denom).clamp(0.0, 1.0);
            t_max = t_max.min(t);
        }
    }
    interior_origin + dir * (t_max * 0.95)
}

fn dedup_consecutive_indices(verts: &mut Vec<usize>) {
    verts.dedup();
    while verts.len() > 1 && verts.first() == verts.last() {
        verts.pop();
    }
}

/// Clips an indexed `DVec3` convex polyhedron against the half-space `normal · x <= d`.
///
/// Adjacent faces share canonical cut vertex IDs via `edge_cut[(min(a,b), max(a,b))]`
/// and the cap polygon chains the exact reversed cut-plane half-edges, preserving closed
/// watertight edge topology without post-hoc vertex welding (`IM-16`).
fn clip_indexed_polyhedron_half_space(
    poly: &mut IndexedPolyhedron,
    normal: DVec3,
    d: f64,
    cap_material: PaletteIndex,
    eps: f64,
) {
    if poly.faces.is_empty() {
        return;
    }

    let dists: Vec<f64> = poly.verts.iter().map(|&v| normal.dot(v) - d).collect();
    let sides: Vec<i8> = dists
        .iter()
        .map(|&dist| {
            if dist > eps {
                1
            } else if dist < -eps {
                -1
            } else {
                0
            }
        })
        .collect();

    let mut has_in = false;
    let mut has_out = false;
    for face in &poly.faces {
        for &vi in &face.verts {
            match sides[vi] {
                -1 => has_in = true,
                1 => has_out = true,
                _ => {}
            }
        }
    }
    if !has_out {
        return;
    }
    if !has_in {
        poly.faces.clear();
        return;
    }

    let orig_vert_count = poly.verts.len();
    let mut on_cap = vec![false; orig_vert_count];
    for (vi, &s) in sides.iter().enumerate() {
        if s == 0 {
            on_cap[vi] = true;
        }
    }

    let mut edge_cut = std::collections::BTreeMap::<(usize, usize), usize>::new();
    let mut new_faces: Vec<IndexedPolyFace> = Vec::with_capacity(poly.faces.len() + 1);
    let mut cap_edges: Vec<(usize, usize)> = Vec::new();
    let old_faces = std::mem::take(&mut poly.faces);

    for face in old_faces {
        let len = face.verts.len();
        if len < 3 {
            continue;
        }
        // Only retain faces with at least one strictly inside vertex; coplanar or wholly outside
        // faces are either discarded or replaced by the newly stitched cap polygon.
        if !face.verts.iter().any(|&vi| sides[vi] < 0) {
            continue;
        }
        let mut clipped = Vec::with_capacity(len + 1);
        for i in 0..len {
            let a = face.verts[i];
            let b = face.verts[(i + 1) % len];
            let sa = sides[a];
            let sb = sides[b];
            if sa <= 0 {
                clipped.push(a);
            }
            if (sa < 0 && sb > 0) || (sa > 0 && sb < 0) {
                let key = if a < b { (a, b) } else { (b, a) };
                let hit = if let Some(&cached) = edge_cut.get(&key) {
                    cached
                } else {
                    let da = dists[key.0];
                    let db = dists[key.1];
                    let t = (da / (da - db)).clamp(0.0, 1.0);
                    let pt = poly.verts[key.0].lerp(poly.verts[key.1], t);
                    let idx = poly.verts.len();
                    poly.verts.push(pt);
                    on_cap.push(true);
                    edge_cut.insert(key, idx);
                    idx
                };
                clipped.push(hit);
            }
        }
        dedup_consecutive_indices(&mut clipped);
        if clipped.len() >= 3 {
            let m = clipped.len();
            for i in 0..m {
                let u = clipped[i];
                let v = clipped[(i + 1) % m];
                if u != v && on_cap[u] && on_cap[v] {
                    // Reverse direction so the cap polygon shares the exact twin half-edge.
                    cap_edges.push((v, u));
                }
            }
            new_faces.push(IndexedPolyFace {
                verts: clipped,
                material: face.material,
            });
        }
    }

    if cap_edges.len() >= 3 {
        let mut next_map = std::collections::BTreeMap::<usize, usize>::new();
        let mut simple_cycle = true;
        for &(u, v) in &cap_edges {
            if next_map.insert(u, v).is_some() {
                simple_cycle = false;
                break;
            }
        }

        let mut cap_loop = Vec::with_capacity(cap_edges.len());
        if simple_cycle {
            let start = cap_edges[0].0;
            let mut cur = start;
            for _ in 0..cap_edges.len() {
                cap_loop.push(cur);
                let Some(&nxt) = next_map.get(&cur) else {
                    simple_cycle = false;
                    break;
                };
                cur = nxt;
                if cur == start {
                    break;
                }
            }
            if !simple_cycle || cur != start || cap_loop.len() != cap_edges.len() {
                cap_loop.clear();
            }
        }

        if cap_loop.len() < 3 {
            // Fallback for rare near-tangent degeneracies: angular sort of unique cap vertex IDs.
            let mut unique_ids = std::collections::BTreeSet::<usize>::new();
            for &(u, v) in &cap_edges {
                unique_ids.insert(u);
                unique_ids.insert(v);
            }
            cap_loop = unique_ids.into_iter().collect();
            if cap_loop.len() >= 3 {
                let centroid = cap_loop.iter().map(|&id| poly.verts[id]).sum::<DVec3>()
                    / (cap_loop.len() as f64);
                let seed = if normal.y.abs() < 0.9 {
                    DVec3::Y
                } else {
                    DVec3::X
                };
                let u_axis = (seed - normal * seed.dot(normal)).normalize_or_zero();
                let v_axis = normal.cross(u_axis).normalize_or_zero();
                cap_loop.sort_by(|&a, &b| {
                    let da = poly.verts[a] - centroid;
                    let db = poly.verts[b] - centroid;
                    let ang_a = da.dot(v_axis).atan2(da.dot(u_axis));
                    let ang_b = db.dot(v_axis).atan2(db.dot(u_axis));
                    ang_a.total_cmp(&ang_b)
                });
                let pts: Vec<DVec3> = cap_loop.iter().map(|&id| poly.verts[id]).collect();
                if dvec3_newell_normal(&pts).dot(normal) < 0.0 {
                    cap_loop.reverse();
                }
            }
        }

        if cap_loop.len() >= 3 {
            new_faces.push(IndexedPolyFace {
                verts: cap_loop,
                material: cap_material,
            });
        }
    }

    poly.faces = new_faces;
}

fn polyhedron_to_mesh(poly: &IndexedPolyhedron) -> LowPolyMesh {
    let mut mesh = LowPolyMesh::new();
    let mut remap = std::collections::BTreeMap::<usize, usize>::new();

    for pf in &poly.faces {
        if pf.verts.len() < 3 {
            continue;
        }
        let mut indices = Vec::with_capacity(pf.verts.len());
        for &vid in &pf.verts {
            let idx = *remap.entry(vid).or_insert_with(|| {
                let p = poly.verts[vid];
                let out_idx = mesh.vertices.len();
                mesh.vertices
                    .push(Vec3::new(p.x as f32, p.y as f32, p.z as f32));
                out_idx
            });
            indices.push(idx);
        }
        dedup_consecutive_indices(&mut indices);
        if indices.len() >= 3 {
            mesh.faces.push(Face::new(indices, pf.material));
        }
    }
    mesh
}

fn mesh_is_watertight_edges(mesh: &LowPolyMesh) -> bool {
    if mesh.faces.is_empty() {
        return false;
    }
    let mut counts = std::collections::BTreeMap::<(usize, usize), u32>::new();
    for face in &mesh.faces {
        let n = face.vertices.len();
        if n < 3 {
            return false;
        }
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            let key = if a < b { (a, b) } else { (b, a) };
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    !counts.is_empty() && counts.values().all(|&c| c == 2)
}

/// Partitions `mesh`'s bounding volume into watertight 3D Voronoi cell shards using exact
/// bisector half-space clipping, clustering seeds denser near `impact_point` (`§2.10`).
pub fn fracture_mesh_voronoi(
    mesh: &LowPolyMesh,
    params: &VoronoiFractureParams,
) -> Result<VoronoiFractureResult, CoreError> {
    if mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let seed_count = params
        .seed_count
        .clamp(MIN_VORONOI_SHARDS, MAX_VORONOI_SHARDS);
    let concentration = ensure_finite_f32(params.impact_concentration)?.clamp(0.0, 1.0);
    let explode = ensure_finite_f32(params.explode_offset)?.clamp(0.0, 10.0);

    let ConvexPolyhedronData {
        poly: base_poly,
        planes,
        centroid: center,
        clip_eps,
    } = mesh_to_convex_polyhedron(mesh)?;
    let (bmin, bmax) = mesh.bounds();
    let ext = bmax - bmin;
    let seed_margin = (ext.min_element() * 0.01).clamp(1e-4, 0.02);

    let impact = match params.impact_point {
        Some(pt) => Some(clamp_point_inside_convex_planes(
            ensure_finite_vec3(pt)?,
            center,
            &planes,
            seed_margin,
        )),
        None => None,
    };

    let mut rng = SeededRng::new(params.seed);
    let mut seeds: Vec<Vec3> = Vec::with_capacity(seed_count);
    let margin = ext * 0.02;
    let lo = bmin + margin;
    let hi = bmax - margin;

    for i in 0..seed_count {
        let mut chosen = None;
        for _attempt in 0..48 {
            let raw = Vec3::new(
                rng.range_f32(lo.x, hi.x),
                rng.range_f32(lo.y, hi.y),
                rng.range_f32(lo.z, hi.z),
            );
            let candidate = if let Some(imp) = impact {
                // Pull ~65% of seeds toward impact point proportionally to concentration.
                if i < (seed_count * 2) / 3 {
                    let pull = concentration * rng.range_f32(0.35, 0.85);
                    raw.lerp(imp, pull)
                } else {
                    raw
                }
            } else {
                raw
            };
            if point_inside_convex_planes(candidate, &planes, seed_margin)
                && seeds
                    .iter()
                    .all(|prev| prev.distance_squared(candidate) > 1e-12)
            {
                chosen = Some(candidate);
                break;
            }
        }
        let p = chosen.unwrap_or_else(|| {
            let raw = Vec3::new(
                rng.range_f32(lo.x, hi.x),
                rng.range_f32(lo.y, hi.y),
                rng.range_f32(lo.z, hi.z),
            );
            let candidate = if let Some(imp) = impact {
                if i < (seed_count * 2) / 3 {
                    raw.lerp(imp, concentration * 0.6)
                } else {
                    raw
                }
            } else {
                raw
            };
            clamp_point_inside_convex_planes(candidate, center, &planes, seed_margin)
        });
        seeds.push(p);
    }
    let mut unique_seeds: Vec<Vec3> = Vec::with_capacity(seeds.len());
    for s in seeds {
        if unique_seeds
            .iter()
            .all(|prev| prev.distance_squared(s) > 1e-12)
        {
            unique_seeds.push(s);
        }
    }
    let seeds = unique_seeds;
    let mut shards = Vec::with_capacity(seeds.len());
    let mut total_triangles = 0usize;
    let mut watertight_shard_count = 0usize;

    for (i, &si) in seeds.iter().enumerate() {
        let mut cell = base_poly.clone();
        let si_d = si.as_dvec3();
        for (j, &sj) in seeds.iter().enumerate() {
            if i == j || cell.faces.is_empty() {
                continue;
            }
            let diff = sj.as_dvec3() - si_d;
            let dist = diff.length();
            if dist <= 1e-6 {
                continue;
            }
            let normal = diff / dist;
            let mid = (si_d + sj.as_dvec3()) * 0.5;
            let d = normal.dot(mid);
            clip_indexed_polyhedron_half_space(
                &mut cell,
                normal,
                d,
                params.interior_material,
                clip_eps,
            );
        }

        let mut shard_mesh = polyhedron_to_mesh(&cell);
        if shard_mesh.faces.len() < 4 {
            continue;
        }
        let mut tris = Vec::new();
        for f in &shard_mesh.faces {
            for k in 1..f.vertices.len().saturating_sub(1) {
                tris.push([f.vertices[0], f.vertices[k], f.vertices[k + 1]]);
            }
        }
        let Ok(vol_rep) = signed_mesh_volume_and_com(&shard_mesh.vertices, &tris) else {
            continue;
        };
        if vol_rep.signed_volume.abs() <= 1e-7 {
            continue;
        }
        let centroid = vol_rep.center_of_mass;

        if explode > 1e-5 {
            let push_dir = (centroid - center).normalize_or_zero();
            let offset = push_dir * explode;
            for v in &mut shard_mesh.vertices {
                *v += offset;
            }
        }

        total_triangles += shard_mesh.triangle_count();
        if mesh_is_watertight_edges(&shard_mesh) {
            watertight_shard_count += 1;
        }
        shards.push(VoronoiCellShard {
            cell_index: i,
            seed_point: si,
            centroid,
            volume: vol_rep.signed_volume.abs(),
            mesh: shard_mesh,
        });
    }

    Ok(VoronoiFractureResult {
        shards,
        total_triangles,
        watertight_shard_count,
    })
}

/// Parameters for ergonomic `Blondel's Law` staircase generation (`2R + T ≈ 0.63 m`, `§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BlondelStairParams {
    /// Total vertical climb in meters (`> 0`).
    pub total_rise_m: f32,
    /// Staircase width in meters (`> 0`).
    pub width_m: f32,
    /// Blondel target constant `2R + T` in meters (standard `0.63 m`, range `0.60..=0.65 m`).
    pub target_blondel_m: f32,
    /// Preferred riser height `R` in meters (default `0.17 m`).
    pub preferred_riser_m: f32,
    /// Walkthrough character maximum step-up height (`DEFAULT_STEP_UP_HEIGHT_M = 0.35 m`).
    pub max_character_step_up_m: f32,
    pub material: PaletteIndex,
}

impl Default for BlondelStairParams {
    fn default() -> Self {
        Self {
            total_rise_m: 2.72,
            width_m: 1.2,
            target_blondel_m: 0.63,
            preferred_riser_m: 0.17,
            max_character_step_up_m: DEFAULT_STEP_UP_HEIGHT_M,
            material: PaletteIndex::DEFAULT_ACTIVE,
        }
    }
}

/// Solved ergonomic staircase dimensions complying with Blondel's Law (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BlondelStairSpec {
    pub step_count: usize,
    pub riser_m: f32,
    pub tread_m: f32,
    pub total_rise_m: f32,
    pub total_run_m: f32,
    pub width_m: f32,
    pub blondel_value_m: f32,
    pub slope_deg: f32,
    pub walkable_by_character: bool,
}

/// Solves ergonomic staircase riser `R` and tread `T` satisfying Blondel's Law (`2R + T ≈ 0.63 m`)
/// and `View Renderer` character step-up compatibility (`§2.10`).
pub fn solve_blondel_stairs(params: &BlondelStairParams) -> Result<BlondelStairSpec, CoreError> {
    let total_rise = ensure_finite_f32(params.total_rise_m)?;
    let width = ensure_finite_f32(params.width_m)?;
    if total_rise <= 0.05 || total_rise > 100.0 || width <= 0.1 || width > 50.0 {
        return Err(CoreError::OutOfBounds);
    }
    let target_blondel = ensure_finite_f32(params.target_blondel_m)?.clamp(0.55, 0.70);
    let max_step_up = ensure_finite_f32(params.max_character_step_up_m)?.clamp(0.10, 0.50);
    let pref_r = ensure_finite_f32(params.preferred_riser_m)?.clamp(0.10, max_step_up.min(0.24));

    let min_steps_for_walk = (total_rise / max_step_up).ceil() as usize;
    let ideal_steps = (total_rise / pref_r).round() as usize;
    let step_count = ideal_steps.max(min_steps_for_walk).clamp(1, 256);

    let riser_m = total_rise / step_count as f32;
    let tread_m = (target_blondel - 2.0 * riser_m).clamp(0.22, 0.42);
    let blondel_value_m = 2.0 * riser_m + tread_m;
    let total_run_m = tread_m * step_count as f32;
    let slope_deg = riser_m.atan2(tread_m).to_degrees();
    let walkable_by_character = riser_m <= max_step_up + 1e-4 && slope_deg <= 45.0;

    Ok(BlondelStairSpec {
        step_count,
        riser_m,
        tread_m,
        total_rise_m: total_rise,
        total_run_m,
        width_m: width,
        blondel_value_m,
        slope_deg,
        walkable_by_character,
    })
}

/// Generates a solid watertight stepped `LowPolyMesh` staircase complying with Blondel's Law (`§2.10`).
pub fn generate_blondel_stair_mesh(
    params: &BlondelStairParams,
) -> Result<(BlondelStairSpec, LowPolyMesh), CoreError> {
    let spec = solve_blondel_stairs(params)?;
    let mut mesh = LowPolyMesh::new();
    let half_w = spec.width_m * 0.5;
    let mat = params.material;
    let n = spec.step_count;

    // Unified watertight manifold vertices along +Z (run) and +Y (rise), centered on X in [-half_w, +half_w]:
    // Bottom row left/right: b_l[k], b_r[k] for k in 0..=n
    // Top step corners for step i in 0..n: f_l[i], f_r[i] (riser top) and t_l[i], t_r[i] (tread back)
    let mut b_l = Vec::with_capacity(n + 1);
    let mut b_r = Vec::with_capacity(n + 1);
    for k in 0..=n {
        let z = k as f32 * spec.tread_m;
        b_l.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(-half_w, 0.0, z));
        b_r.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(half_w, 0.0, z));
    }

    let mut f_l = Vec::with_capacity(n);
    let mut f_r = Vec::with_capacity(n);
    let mut t_l = Vec::with_capacity(n);
    let mut t_r = Vec::with_capacity(n);
    for i in 0..n {
        let z0 = i as f32 * spec.tread_m;
        let z1 = (i + 1) as f32 * spec.tread_m;
        let y = (i + 1) as f32 * spec.riser_m;
        f_l.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(-half_w, y, z0));
        f_r.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(half_w, y, z0));
        t_l.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(-half_w, y, z1));
        t_r.push(mesh.vertices.len());
        mesh.vertices.push(Vec3::new(half_w, y, z1));
    }

    for i in 0..n {
        // Riser face (normal -Z): from previous top (or bottom[0]) up to f_l[i]/f_r[i]
        let prev_l = if i == 0 { b_l[0] } else { t_l[i - 1] };
        let prev_r = if i == 0 { b_r[0] } else { t_r[i - 1] };
        mesh.faces
            .push(Face::new(vec![prev_l, f_l[i], f_r[i], prev_r], mat));

        // Tread face (normal +Y)
        mesh.faces
            .push(Face::new(vec![f_l[i], t_l[i], t_r[i], f_r[i]], mat));

        // Bottom strip (normal -Y)
        mesh.faces
            .push(Face::new(vec![b_l[i], b_r[i], b_r[i + 1], b_l[i + 1]], mat));

        // Left cheek strip (normal -X): split along non-collinear diagonal (prev_l <-> t_l[i])
        // when i > 0 so every cheek face is strictly non-degenerate with zero T-junctions (`IM-22`).
        if i == 0 {
            mesh.faces
                .push(Face::new(vec![b_l[0], b_l[1], t_l[0], f_l[0]], mat));
        } else {
            mesh.faces
                .push(Face::new(vec![b_l[i], b_l[i + 1], t_l[i], prev_l], mat));
            mesh.faces
                .push(Face::new(vec![prev_l, t_l[i], f_l[i]], mat));
        }
        // Right cheek strip (normal +X)
        if i == 0 {
            mesh.faces
                .push(Face::new(vec![b_r[0], f_r[0], t_r[0], b_r[1]], mat));
        } else {
            mesh.faces
                .push(Face::new(vec![b_r[i], prev_r, t_r[i], b_r[i + 1]], mat));
            mesh.faces
                .push(Face::new(vec![prev_r, f_r[i], t_r[i]], mat));
        }
    }

    // Back wall (normal +Z)
    mesh.faces
        .push(Face::new(vec![b_l[n], b_r[n], t_r[n - 1], t_l[n - 1]], mat));

    Ok((spec, mesh))
}

/// Named architectural connection port / socket (`position + forward + up`, `§2.10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModularSocket {
    pub name: String,
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
}

impl ModularSocket {
    /// Builds a right-handed orthonormal basis `Mat3(right, up, forward)` for this socket.
    pub fn basis_matrix(&self) -> Result<Mat3, CoreError> {
        let fwd = ensure_finite_vec3(self.forward)?.normalize_or_zero();
        if fwd.length_squared() < 1e-8 {
            return Err(CoreError::OutOfBounds);
        }
        let raw_up = ensure_finite_vec3(self.up)?.normalize_or_zero();
        let raw_up = if raw_up.length_squared() < 1e-8 {
            Vec3::Y
        } else {
            raw_up
        };
        let mut right = raw_up.cross(fwd).normalize_or_zero();
        if right.length_squared() < 1e-8 {
            let alt = if fwd.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
            right = alt.cross(fwd).normalize();
        }
        let ortho_up = fwd.cross(right).normalize();
        Ok(Mat3::from_cols(right, ortho_up, fwd))
    }
}

/// Result of exact 1-matrix `Socket_A -> Socket_B` modular snapping (`§2.10`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SocketSnapResult {
    pub transform: Transform,
    pub world_matrix: Mat4,
    pub alignment_error_rad: f32,
    pub gap_distance_m: f32,
}

/// Computes the exact node world [`Transform`] that snaps a module's local `source_socket_local`
/// flush onto `target_socket_world` (`position + forward + up`, `§2.10`).
///
/// When `oppose_forward` is `true` (standard face-to-face mating for walls, pipes, and bridges),
/// `source_socket_local.forward` aligns with `-target_socket_world.forward` while preserving `up`.
pub fn compute_socket_snap_transform(
    source_socket_local: &ModularSocket,
    target_socket_world: &ModularSocket,
    oppose_forward: bool,
) -> Result<SocketSnapResult, CoreError> {
    let src_pos = ensure_finite_vec3(source_socket_local.position)?;
    let dst_pos = ensure_finite_vec3(target_socket_world.position)?;

    let src_basis = source_socket_local.basis_matrix()?;
    let target_socket_oriented = if oppose_forward {
        ModularSocket {
            name: target_socket_world.name.clone(),
            position: dst_pos,
            forward: -target_socket_world.forward,
            up: target_socket_world.up,
        }
    } else {
        target_socket_world.clone()
    };
    let dst_basis = target_socket_oriented.basis_matrix()?;

    // Desired rotation maps source local basis onto target world basis: R * B_src = B_dst => R = B_dst * B_src^T.
    let rot_mat = dst_basis * src_basis.transpose();
    let rotation = Quat::from_mat3(&rot_mat).normalize();
    let translation = dst_pos - rotation * src_pos;

    let transform = Transform {
        translation,
        rotation,
        scale: Vec3::ONE,
    };
    let world_matrix = Mat4::from_scale_rotation_translation(
        transform.scale,
        transform.rotation,
        transform.translation,
    );

    // Verify residual gap and angular error.
    let snapped_pos = world_matrix.transform_point3(src_pos);
    let snapped_fwd = (rotation * source_socket_local.forward).normalize_or_zero();
    let desired_fwd = target_socket_oriented.forward.normalize_or_zero();
    let alignment_error_rad = snapped_fwd.dot(desired_fwd).clamp(-1.0, 1.0).acos();
    let gap_distance_m = snapped_pos.distance(dst_pos);

    if !alignment_error_rad.is_finite()
        || !gap_distance_m.is_finite()
        || gap_distance_m > 1e-2 + MATH_EPSILON
    {
        return Err(CoreError::OutOfBounds);
    }

    Ok(SocketSnapResult {
        transform,
        world_matrix,
        alignment_error_rad,
        gap_distance_m,
    })
}
