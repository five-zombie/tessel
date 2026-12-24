use std::collections::{BTreeMap, BTreeSet};

use glam::{DVec3, Mat4, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::face::Face;
use crate::mesh::npr::validate_mesh_topology;
use crate::mesh::poly::PolyMesh;
use crate::palette::PaletteIndex;

/// Maximum bridge ring subdivisions for `EdgeLoop` mode (`D2a`).
pub const MAX_BRIDGE_SEGMENTS: usize = 16;
/// Maximum voxel grid resolution along the longest axis for `VoxelRemesh` mode (`D2a`).
pub const MAX_BRIDGE_REMESH_RESOLUTION: u32 = 64;
/// Minimum voxel grid resolution along the longest axis for `VoxelRemesh` mode (`D2a`).
pub const MIN_BRIDGE_REMESH_RESOLUTION: u32 = 8;
/// Maximum Taubin smoothing iterations (`D2a`).
pub const MAX_BRIDGE_SMOOTH_ITERATIONS: u32 = 10;

/// Bridging / stitching strategy for `mesh_bridge` (`D2a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeshBridgeMode {
    /// Connects two boundary edge loops (explicit or auto-detected/opened facing caps) with
    /// interpolated quad/triangle rings while preserving existing mesh topology.
    #[default]
    EdgeLoop,
    /// Combines two meshes via a local signed-distance polynomial smooth-minimum union (`smin`)
    /// and extracts a watertight quad mesh via Naive Surface Nets + Taubin smoothing.
    VoxelRemesh,
}

impl MeshBridgeMode {
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = crate::mesh::normalize_strict_enum_token(raw)?;
        match norm.as_str() {
            "edge_loop" => Some(Self::EdgeLoop),
            "voxel_remesh" => Some(Self::VoxelRemesh),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EdgeLoop => "edge_loop",
            Self::VoxelRemesh => "voxel_remesh",
        }
    }
}

fn default_segments() -> usize {
    2
}

fn default_smoothness() -> f32 {
    0.35
}

fn default_resolution() -> u32 {
    28
}

fn default_blend_radius() -> f32 {
    0.08
}

fn default_smooth_iterations() -> u32 {
    2
}

/// Parameters for `mesh_bridge` (`D2a`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshBridgeParams {
    #[serde(default)]
    pub mode: MeshBridgeMode,
    /// Optional explicit ordered vertex indices for loop A on target mesh (`EdgeLoop` mode).
    #[serde(default)]
    pub loop_a: Option<Vec<usize>>,
    /// Optional explicit ordered vertex indices for loop B on other mesh or target mesh (`EdgeLoop` mode).
    #[serde(default)]
    pub loop_b: Option<Vec<usize>>,
    /// Number of longitudinal bridge segments (`1..=16`, default `2`, `EdgeLoop` mode).
    #[serde(default = "default_segments")]
    pub segments: usize,
    /// Hermite tangent smoothness weight (`0.0..=1.0`, default `0.35`, `EdgeLoop` mode).
    #[serde(default = "default_smoothness")]
    pub smoothness: f32,
    /// Grid resolution along the union longest axis (`8..=64`, default `28`, `VoxelRemesh` mode).
    #[serde(default = "default_resolution")]
    pub resolution: u32,
    /// Smooth-minimum organic fillet radius in local meters (`0.0..=5.0`, default `0.08`, `VoxelRemesh` mode).
    #[serde(default = "default_blend_radius")]
    pub blend_radius: f32,
    /// Volume-preserving Taubin smoothing iterations (`0..=10`, default `2`).
    #[serde(default = "default_smooth_iterations")]
    pub smooth_iterations: u32,
    /// Optional override palette index for newly created bridge faces.
    #[serde(default)]
    pub material: Option<PaletteIndex>,
    /// Optional Polycount Guard triangle limit override (`D2c`).
    #[serde(default)]
    pub max_triangles: Option<usize>,
}

impl Default for MeshBridgeParams {
    fn default() -> Self {
        Self {
            mode: MeshBridgeMode::EdgeLoop,
            loop_a: None,
            loop_b: None,
            segments: default_segments(),
            smoothness: default_smoothness(),
            resolution: default_resolution(),
            blend_radius: default_blend_radius(),
            smooth_iterations: default_smooth_iterations(),
            material: None,
            max_triangles: None,
        }
    }
}

impl MeshBridgeParams {
    pub fn validate(&self) -> Result<(), CoreError> {
        if !(1..=MAX_BRIDGE_SEGMENTS).contains(&self.segments) {
            return Err(CoreError::OutOfBounds);
        }
        if !self.smoothness.is_finite() || !(0.0..=1.0).contains(&self.smoothness) {
            return Err(CoreError::OutOfBounds);
        }
        if !(MIN_BRIDGE_REMESH_RESOLUTION..=MAX_BRIDGE_REMESH_RESOLUTION).contains(&self.resolution)
        {
            return Err(CoreError::OutOfBounds);
        }
        if !self.blend_radius.is_finite() || !(0.0..=5.0).contains(&self.blend_radius) {
            return Err(CoreError::OutOfBounds);
        }
        if self.smooth_iterations > MAX_BRIDGE_SMOOTH_ITERATIONS {
            return Err(CoreError::OutOfBounds);
        }
        if let Some(la) = &self.loop_a {
            if la.len() < 3 {
                return Err(CoreError::OutOfBounds);
            }
        }
        if let Some(lb) = &self.loop_b {
            if lb.len() < 3 {
                return Err(CoreError::OutOfBounds);
            }
        }
        Ok(())
    }
}

/// Output mesh and topology metrics returned by [`bridge_meshes`] (`D2a`).
#[derive(Debug, Clone, PartialEq)]
pub struct MeshBridgeResult {
    pub mesh: PolyMesh,
    pub mode: MeshBridgeMode,
    pub bridge_faces_added: usize,
    pub loop_a_len: usize,
    pub loop_b_len: usize,
    pub non_manifold_edges: usize,
    pub boundary_edges: usize,
    pub is_watertight: bool,
    pub warnings: Vec<String>,
}

#[inline]
fn canon_edge(a: usize, b: usize) -> (usize, usize) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

fn count_boundary_edges(mesh: &PolyMesh) -> usize {
    super::topology::count_mesh_boundary_edges(mesh)
}

fn transform_mesh_copy(mesh: &PolyMesh, rel: Mat4) -> Result<PolyMesh, CoreError> {
    if !rel.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let det_neg = rel.determinant() < 0.0;
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        if !v.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        *v = rel.transform_point3(*v);
    }
    if det_neg {
        for f in &mut out.faces {
            f.vertices.reverse();
            f.uvs.reverse();
        }
    }
    out.invalidate_bounds();
    Ok(out)
}

/// Extracts all closed open-boundary edge loops (`edge_count == 1`) from `mesh`.
/// Each returned loop is ordered in the direction of its existing mesh half-edges.
fn extract_boundary_loops(mesh: &PolyMesh) -> Vec<Vec<usize>> {
    let mut edge_counts: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    let mut directed_half_edges: Vec<(usize, usize)> = Vec::new();
    for face in &mesh.faces {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            *edge_counts.entry(canon_edge(a, b)).or_insert(0) += 1;
            directed_half_edges.push((a, b));
        }
    }

    let mut next_map: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (a, b) in directed_half_edges {
        if edge_counts.get(&canon_edge(a, b)).copied() == Some(1) {
            next_map.entry(a).or_default().push(b);
        }
    }

    let mut visited_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut loops = Vec::new();
    let starts: Vec<usize> = next_map.keys().copied().collect();
    for start in starts {
        let Some(outs) = next_map.get(&start) else {
            continue;
        };
        for &first_next in outs {
            if visited_edges.contains(&(start, first_next)) {
                continue;
            }
            let mut chain = vec![start];
            let mut cur = start;
            let mut nxt = first_next;
            let mut closed = false;
            for _ in 0..=mesh.vertices.len() {
                if !visited_edges.insert((cur, nxt)) {
                    break;
                }
                if nxt == start {
                    closed = true;
                    break;
                }
                chain.push(nxt);
                cur = nxt;
                let Some(cands) = next_map.get(&cur) else {
                    break;
                };
                if let Some(&chosen) = cands.iter().find(|&&c| !visited_edges.contains(&(cur, c))) {
                    nxt = chosen;
                } else {
                    break;
                }
            }
            if closed && chain.len() >= 3 {
                loops.push(chain);
            }
        }
    }
    loops
}

fn loop_centroid(verts: &[Vec3], loop_ids: &[usize]) -> Vec3 {
    if loop_ids.is_empty() {
        return Vec3::ZERO;
    }
    let sum: Vec3 = loop_ids.iter().map(|&vi| verts[vi]).sum();
    sum / loop_ids.len() as f32
}

/// Newell's method normal for a 3D vertex ring.
fn loop_normal(verts: &[Vec3], loop_ids: &[usize]) -> Vec3 {
    let n = loop_ids.len();
    if n < 3 {
        return Vec3::Y;
    }
    let mut acc = Vec3::ZERO;
    for i in 0..n {
        let a = verts[loop_ids[i]];
        let b = verts[loop_ids[(i + 1) % n]];
        acc.x += (a.y - b.y) * (a.z + b.z);
        acc.y += (a.z - b.z) * (a.x + b.x);
        acc.z += (a.x - b.x) * (a.y + b.y);
    }
    let len = acc.length();
    if len > 1e-6 {
        acc / len
    } else {
        Vec3::Y
    }
}

fn face_centroid_and_normal(mesh: &PolyMesh, fi: usize) -> Option<(Vec3, Vec3)> {
    super::topology::face_centroid_and_normal(mesh, fi)
        .filter(|(_, nrm)| nrm.length_squared() > 1e-8)
}

/// Opens a facing cap on a closed mesh toward `target_center` and returns the newly opened boundary loop.
/// Handles both polygon caps (cube face, cylinder cap) and polar triangle fans (UV sphere poles).
fn open_facing_cap_on_closed_mesh(mesh: &mut PolyMesh, target_center: Vec3) -> Option<Vec<usize>> {
    let (mn, mx) = mesh.bounds();
    let mesh_center = 0.5 * (mn + mx);
    let span = (mx - mn).length().max(1e-3);
    let to_target = (target_center - mesh_center).normalize_or_zero();

    // Pick best facing face toward `target_center`
    let mut best_face: Option<(usize, f32)> = None;
    for fi in 0..mesh.faces.len() {
        let Some((fc, fnrm)) = face_centroid_and_normal(mesh, fi) else {
            continue;
        };
        let dist = fc.distance(target_center);
        let align = if to_target.length_squared() > 1e-6 {
            fnrm.dot(to_target)
        } else {
            0.0
        };
        // Strongly prefer faces pointing toward the other mesh, then closest.
        let score = if align > 0.1 {
            dist - align * span * 0.35
        } else {
            dist + span * 2.0
        };
        if best_face.is_none_or(|(_, bs)| score < bs) {
            best_face = Some((fi, score));
        }
    }
    let (best_fi, _) = best_face?;

    // Check if the best face belongs to a polar triangle fan (e.g. UV sphere pole):
    // if it's a triangle and its vertex closest to `target_center` has >= 5 incident triangles all facing target.
    let mut remove_faces: BTreeSet<usize> = BTreeSet::new();
    if mesh.faces[best_fi].vertices.len() == 3 {
        let pole_cand = mesh.faces[best_fi]
            .vertices
            .iter()
            .copied()
            .min_by(|&a, &b| {
                mesh.vertices[a]
                    .distance_squared(target_center)
                    .total_cmp(&mesh.vertices[b].distance_squared(target_center))
            });
        if let Some(pole_v) = pole_cand {
            let incident: Vec<usize> = mesh
                .faces
                .iter()
                .enumerate()
                .filter(|(_, f)| f.vertices.contains(&pole_v))
                .map(|(idx, _)| idx)
                .collect();
            let all_tris_facing = incident.len() >= 5
                && incident.iter().all(|&fi| {
                    mesh.faces[fi].vertices.len() == 3
                        && face_centroid_and_normal(mesh, fi)
                            .is_some_and(|(_, n)| n.dot(to_target) > 0.25)
                });
            if all_tris_facing {
                remove_faces.extend(incident);
            }
        }
    }
    if remove_faces.is_empty() {
        remove_faces.insert(best_fi);
    }

    let kept_faces: Vec<Face> = mesh
        .faces
        .iter()
        .enumerate()
        .filter(|(idx, _)| !remove_faces.contains(idx))
        .map(|(_, f)| f.clone())
        .collect();
    if kept_faces.is_empty() {
        return None;
    }
    mesh.faces = kept_faces;
    let loops = extract_boundary_loops(mesh);
    loops.into_iter().min_by(|a, b| {
        loop_centroid(&mesh.vertices, a)
            .distance_squared(target_center)
            .total_cmp(&loop_centroid(&mesh.vertices, b).distance_squared(target_center))
    })
}

fn collect_directed_half_edges(mesh: &PolyMesh) -> BTreeSet<(usize, usize)> {
    let mut set = BTreeSet::new();
    for f in &mesh.faces {
        let n = f.vertices.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            set.insert((f.vertices[i], f.vertices[(i + 1) % n]));
        }
    }
    set
}

/// Counts how many directed edges `(loop[i] -> loop[i+1])` already exist in `half_edges`.
fn count_matching_half_edges(loop_ids: &[usize], half_edges: &BTreeSet<(usize, usize)>) -> usize {
    let n = loop_ids.len();
    (0..n)
        .filter(|&i| half_edges.contains(&(loop_ids[i], loop_ids[(i + 1) % n])))
        .count()
}

/// Samples a closed polygon ring at normalized arc-length parameter `s in [0, 1)`.
fn sample_ring_at_arc(verts: &[Vec3], ring: &[usize], s: f32) -> Vec3 {
    let n = ring.len();
    if n == 0 {
        return Vec3::ZERO;
    }
    if n == 1 {
        return verts[ring[0]];
    }
    let mut cum = Vec::with_capacity(n + 1);
    cum.push(0.0_f32);
    let mut total = 0.0_f32;
    for i in 0..n {
        total += verts[ring[i]].distance(verts[ring[(i + 1) % n]]);
        cum.push(total);
    }
    if total <= 1e-6 {
        return verts[ring[0]];
    }
    let target = (s.rem_euclid(1.0)) * total;
    for i in 0..n {
        let a = cum[i];
        let b = cum[i + 1];
        if target <= b + 1e-6 || i + 1 == n {
            let seg = (b - a).max(1e-6);
            let t = ((target - a) / seg).clamp(0.0, 1.0);
            return verts[ring[i]].lerp(verts[ring[(i + 1) % n]], t);
        }
    }
    verts[ring[0]]
}

fn normalized_ring_arc_params(verts: &[Vec3], ring: &[usize]) -> Vec<f32> {
    let n = ring.len();
    let mut cum = Vec::with_capacity(n + 1);
    cum.push(0.0_f32);
    let mut total = 0.0_f32;
    for i in 0..n {
        total += verts[ring[i]].distance(verts[ring[(i + 1) % n]]);
        cum.push(total);
    }
    let inv = if total > 1e-6 {
        1.0 / total
    } else {
        1.0 / (n.max(1) as f32)
    };
    (0..n)
        .map(|i| {
            if total > 1e-6 {
                cum[i] * inv
            } else {
                (i as f32) * inv
            }
        })
        .collect()
}

/// Cyclically shifts `loop_b` to minimize squared correspondence distance against `loop_a`.
fn align_loop_shift(verts: &[Vec3], loop_a: &[usize], loop_b: &mut [usize]) {
    let m = loop_a.len();
    let k = loop_b.len();
    if m < 3 || k < 3 {
        return;
    }
    let mut best_shift = 0usize;
    let mut best_cost = f32::INFINITY;
    for shift in 0..k {
        let mut cost = 0.0_f32;
        for (i, &va) in loop_a.iter().enumerate() {
            let bi = (shift + (i * k) / m) % k;
            cost += verts[va].distance_squared(verts[loop_b[bi]]);
        }
        if cost < best_cost {
            best_cost = cost;
            best_shift = shift;
        }
    }
    loop_b.rotate_left(best_shift);
}

/// Volume-preserving Taubin smoothing (`λ = 0.5, μ = -0.53`) on selected `mutable_verts` (or all vertices if `None`).
fn apply_taubin_smoothing(
    mesh: &mut PolyMesh,
    mutable_verts: Option<&BTreeSet<usize>>,
    iterations: u32,
) {
    if iterations == 0 || mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return;
    }
    let n = mesh.vertices.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for face in &mesh.faces {
        let flen = face.vertices.len();
        if flen < 2 {
            continue;
        }
        for i in 0..flen {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % flen];
            if a < n && b < n && a != b {
                if !adj[a].contains(&b) {
                    adj[a].push(b);
                }
                if !adj[b].contains(&a) {
                    adj[b].push(a);
                }
            }
        }
    }

    const LAMBDA: f32 = 0.5;
    const MU: f32 = -0.53;
    let mut next_pos = mesh.vertices.clone();
    for _ in 0..iterations {
        for factor in [LAMBDA, MU] {
            next_pos.copy_from_slice(&mesh.vertices);
            for vi in 0..n {
                if let Some(allowed) = mutable_verts {
                    if !allowed.contains(&vi) {
                        continue;
                    }
                }
                let nbrs = &adj[vi];
                if nbrs.is_empty() {
                    continue;
                }
                let mut avg = Vec3::ZERO;
                for &ni in nbrs {
                    avg += mesh.vertices[ni];
                }
                avg /= nbrs.len() as f32;
                let updated = mesh.vertices[vi] + (avg - mesh.vertices[vi]) * factor;
                if updated.is_finite() {
                    next_pos[vi] = updated;
                }
            }
            mesh.vertices.copy_from_slice(&next_pos);
        }
    }
    mesh.invalidate_bounds();
}

/// Emits watertight triangles zippering `ring_a` (bottom, oriented A->A+1) to `ring_b` (top, oriented B->B+1)
/// when `ring_a.len() != ring_b.len()`.
fn emit_zipper_strip(
    verts: &[Vec3],
    ring_a: &[usize],
    ring_b: &[usize],
    material: PaletteIndex,
    out_faces: &mut Vec<Face>,
) -> usize {
    let m = ring_a.len();
    let k = ring_b.len();
    let mut sa = normalized_ring_arc_params(verts, ring_a);
    let mut sb = normalized_ring_arc_params(verts, ring_b);
    sa.push(1.0);
    sb.push(1.0);

    let mut i = 0usize;
    let mut j = 0usize;
    let mut added = 0usize;
    while i < m || j < k {
        let ai = ring_a[i % m];
        let bj = ring_b[j % k];
        let advance_a = if i >= m {
            false
        } else if j >= k {
            true
        } else {
            // Advance whichever step keeps arc-lengths best synchronized (tie-break by shorter diagonal).
            let a_next_arc = sa[i + 1];
            let b_next_arc = sb[j + 1];
            let d_a = (a_next_arc - sb[j]).abs();
            let d_b = (b_next_arc - sa[i]).abs();
            if (d_a - d_b).abs() > 1e-3 {
                d_a < d_b
            } else {
                let diag_a = verts[ring_a[(i + 1) % m]].distance_squared(verts[bj]);
                let diag_b = verts[ai].distance_squared(verts[ring_b[(j + 1) % k]]);
                diag_a <= diag_b
            }
        };

        if advance_a {
            let a_next = ring_a[(i + 1) % m];
            if ai != a_next && a_next != bj && bj != ai {
                out_faces.push(Face::new(vec![ai, a_next, bj], material));
                added += 1;
            }
            i += 1;
        } else {
            let b_next = ring_b[(j + 1) % k];
            if ai != b_next && b_next != bj && bj != ai {
                out_faces.push(Face::new(vec![ai, b_next, bj], material));
                added += 1;
            }
            j += 1;
        }
    }
    added
}

fn bridge_edge_loops_internal(
    mesh_a: &PolyMesh,
    other: Option<(&PolyMesh, Mat4)>,
    params: &MeshBridgeParams,
) -> Result<MeshBridgeResult, CoreError> {
    let mut combined = mesh_a.clone();
    combined.skin_weights.clear();
    combined.morphs.clear();
    combined.modifiers.clear();

    let (mut loop_a, mut loop_b, bridge_mat) = if let Some((mesh_b, rel_b)) = other {
        let mut local_b = transform_mesh_copy(mesh_b, rel_b)?;
        let (a_min, a_max) = combined.bounds();
        let (b_min, b_max) = local_b.bounds();
        let center_a = 0.5 * (a_min + a_max);
        let center_b = 0.5 * (b_min + b_max);

        let la = if let Some(explicit) = &params.loop_a {
            if explicit.iter().any(|&vi| vi >= combined.vertices.len()) {
                return Err(CoreError::OutOfBounds);
            }
            explicit.clone()
        } else {
            let existing = extract_boundary_loops(&combined);
            if !existing.is_empty() {
                existing
                    .into_iter()
                    .min_by(|x, y| {
                        loop_centroid(&combined.vertices, x)
                            .distance_squared(center_b)
                            .total_cmp(
                                &loop_centroid(&combined.vertices, y).distance_squared(center_b),
                            )
                    })
                    .ok_or(CoreError::OutOfBounds)?
            } else {
                open_facing_cap_on_closed_mesh(&mut combined, center_b)
                    .ok_or(CoreError::OutOfBounds)?
            }
        };

        let mut lb = if let Some(explicit) = &params.loop_b {
            if explicit.iter().any(|&vi| vi >= local_b.vertices.len()) {
                return Err(CoreError::OutOfBounds);
            }
            explicit.clone()
        } else {
            let existing = extract_boundary_loops(&local_b);
            if !existing.is_empty() {
                existing
                    .into_iter()
                    .min_by(|x, y| {
                        loop_centroid(&local_b.vertices, x)
                            .distance_squared(center_a)
                            .total_cmp(
                                &loop_centroid(&local_b.vertices, y).distance_squared(center_a),
                            )
                    })
                    .ok_or(CoreError::OutOfBounds)?
            } else {
                open_facing_cap_on_closed_mesh(&mut local_b, center_a)
                    .ok_or(CoreError::OutOfBounds)?
            }
        };

        let mat = params
            .material
            .or_else(|| combined.faces.first().map(|f| f.material))
            .unwrap_or(PaletteIndex::DEFAULT_ACTIVE);

        // Append `local_b` into `combined`
        let base_b = combined.vertices.len();
        combined.vertices.extend_from_slice(&local_b.vertices);
        for mut f in local_b.faces {
            for vi in &mut f.vertices {
                *vi += base_b;
            }
            combined.faces.push(f);
        }
        for vi in &mut lb {
            *vi += base_b;
        }
        (la, lb, mat)
    } else {
        // Single-mesh bridge between two open loops on `mesh_a`
        let (la, lb) = match (&params.loop_a, &params.loop_b) {
            (Some(a), Some(b)) => {
                if a.iter().any(|&vi| vi >= combined.vertices.len())
                    || b.iter().any(|&vi| vi >= combined.vertices.len())
                {
                    return Err(CoreError::OutOfBounds);
                }
                (a.clone(), b.clone())
            }
            (None, None) => {
                let loops = extract_boundary_loops(&combined);
                if loops.len() < 2 {
                    return Err(CoreError::OutOfBounds);
                }
                let mut best_pair = (0usize, 1usize);
                let mut best_d2 = f32::INFINITY;
                for (i, li) in loops.iter().enumerate() {
                    let ci = loop_centroid(&combined.vertices, li);
                    for (j, lj) in loops.iter().enumerate().skip(i + 1) {
                        let cj = loop_centroid(&combined.vertices, lj);
                        let d2 = ci.distance_squared(cj);
                        if d2 < best_d2 {
                            best_d2 = d2;
                            best_pair = (i, j);
                        }
                    }
                }
                (loops[best_pair.0].clone(), loops[best_pair.1].clone())
            }
            _ => return Err(CoreError::OutOfBounds),
        };
        let mat = params
            .material
            .or_else(|| combined.faces.first().map(|f| f.material))
            .unwrap_or(PaletteIndex::DEFAULT_ACTIVE);
        (la, lb, mat)
    };

    // Ensure loops are disjoint
    let set_a: BTreeSet<usize> = loop_a.iter().copied().collect();
    if set_a.len() < 3 || loop_b.iter().any(|vi| set_a.contains(vi)) {
        return Err(CoreError::OutOfBounds);
    }
    let set_b: BTreeSet<usize> = loop_b.iter().copied().collect();
    if set_b.len() < 3 {
        return Err(CoreError::OutOfBounds);
    }

    // Orient loop_a so bridge bottom edges `a[i] -> a[i+1]` oppose mesh_a's boundary half-edges,
    // and loop_b so bridge top edges `b[i+1] -> b[i]` oppose mesh_b's boundary half-edges.
    let half_edges = collect_directed_half_edges(&combined);
    let ca = loop_centroid(&combined.vertices, &loop_a);
    let cb = loop_centroid(&combined.vertices, &loop_b);
    let axis_ab = (cb - ca).normalize_or_zero();

    let a_fwd = count_matching_half_edges(&loop_a, &half_edges);
    let mut la_rev = loop_a.clone();
    la_rev.reverse();
    let a_rev = count_matching_half_edges(&la_rev, &half_edges);
    if a_fwd > a_rev {
        // Mesh already uses `a[i] -> a[i+1]`; reverse so bridge uses opposite direction.
        loop_a.reverse();
    } else if a_fwd == 0
        && a_rev == 0
        && loop_normal(&combined.vertices, &loop_a).dot(axis_ab) < 0.0
    {
        // Explicit interior loop: align normal along axis A -> B.
        loop_a.reverse();
    }

    let b_fwd = count_matching_half_edges(&loop_b, &half_edges);
    let mut lb_rev = loop_b.clone();
    lb_rev.reverse();
    let b_rev = count_matching_half_edges(&lb_rev, &half_edges);
    if b_rev > b_fwd {
        // Mesh uses reversed direction; reverse so `b[i] -> b[i+1]` matches mesh_b (and bridge top `b[i+1] -> b[i]` opposes it).
        loop_b.reverse();
    } else if b_fwd == 0
        && b_rev == 0
        && loop_normal(&combined.vertices, &loop_b).dot(axis_ab) < 0.0
    {
        loop_b.reverse();
    }

    // Minimize twist between loop_a and loop_b
    align_loop_shift(&combined.vertices, &loop_a, &mut loop_b);

    let loop_a_len = loop_a.len();
    let loop_b_len = loop_b.len();
    let segments = params.segments.clamp(1, MAX_BRIDGE_SEGMENTS);
    let dist = ca.distance(cb).max(1e-4);

    // Build Hermite tangent directions along loop normals toward each other
    let mut na = loop_normal(&combined.vertices, &loop_a);
    if na.dot(axis_ab) < 0.0 {
        na = -na;
    }
    let mut nb = loop_normal(&combined.vertices, &loop_b);
    if nb.dot(axis_ab) < 0.0 {
        nb = -nb;
    }
    let tangent_scale = dist * (0.2 + 0.8 * params.smoothness);
    let tan_a = (na * params.smoothness + axis_ab * (1.0 - params.smoothness)).normalize_or_zero()
        * tangent_scale;
    let tan_b = (nb * params.smoothness + axis_ab * (1.0 - params.smoothness)).normalize_or_zero()
        * tangent_scale;

    let hermite = |p0: Vec3, p1: Vec3, u: f32| -> Vec3 {
        let u2 = u * u;
        let u3 = u2 * u;
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + u;
        let h01 = -2.0 * u3 + 3.0 * u2;
        let h11 = u3 - u2;
        p0 * h00 + tan_a * h10 + p1 * h01 + tan_b * h11
    };

    let mut bridge_faces_added = 0usize;
    let mut smoothable_verts: BTreeSet<usize> = BTreeSet::new();

    if loop_a_len == loop_b_len {
        let n = loop_a_len;
        let mut rings: Vec<Vec<usize>> = Vec::with_capacity(segments + 1);
        rings.push(loop_a.clone());
        for seg in 1..segments {
            let u = (seg as f32) / (segments as f32);
            let mut ring = Vec::with_capacity(n);
            for i in 0..n {
                let p0 = combined.vertices[loop_a[i]];
                let p1 = combined.vertices[loop_b[i]];
                let idx = combined.vertices.len();
                combined.vertices.push(hermite(p0, p1, u));
                ring.push(idx);
                smoothable_verts.insert(idx);
            }
            rings.push(ring);
        }
        rings.push(loop_b.clone());

        for r in 0..segments {
            let lo = &rings[r];
            let hi = &rings[r + 1];
            for i in 0..n {
                let j = (i + 1) % n;
                combined
                    .faces
                    .push(Face::new(vec![lo[i], lo[j], hi[j], hi[i]], bridge_mat));
                bridge_faces_added += 1;
            }
        }
    } else if segments == 1 {
        bridge_faces_added += emit_zipper_strip(
            &combined.vertices,
            &loop_a,
            &loop_b,
            bridge_mat,
            &mut combined.faces,
        );
    } else {
        // Match the larger loop for all intermediate quad rings, then zipper to the smaller loop.
        let a_is_larger = loop_a_len >= loop_b_len;
        let large_len = loop_a_len.max(loop_b_len);
        let large_params = if a_is_larger {
            normalized_ring_arc_params(&combined.vertices, &loop_a)
        } else {
            normalized_ring_arc_params(&combined.vertices, &loop_b)
        };

        let mut rings: Vec<Vec<usize>> = Vec::with_capacity(segments - 1);
        for seg in 1..segments {
            let u = (seg as f32) / (segments as f32);
            let mut ring = Vec::with_capacity(large_len);
            for (i, &s) in large_params.iter().enumerate() {
                let (p0, p1) = if a_is_larger {
                    (
                        combined.vertices[loop_a[i]],
                        sample_ring_at_arc(&combined.vertices, &loop_b, s),
                    )
                } else {
                    (
                        sample_ring_at_arc(&combined.vertices, &loop_a, s),
                        combined.vertices[loop_b[i]],
                    )
                };
                let idx = combined.vertices.len();
                combined.vertices.push(hermite(p0, p1, u));
                ring.push(idx);
                smoothable_verts.insert(idx);
            }
            rings.push(ring);
        }

        if a_is_larger {
            // loop_a -> rings[0] -> ... -> rings[last] (all pure quads), then rings[last] -> loop_b (zipper)
            let mut prev_ring: &[usize] = &loop_a;
            for ring in &rings {
                for i in 0..large_len {
                    let j = (i + 1) % large_len;
                    combined.faces.push(Face::new(
                        vec![prev_ring[i], prev_ring[j], ring[j], ring[i]],
                        bridge_mat,
                    ));
                    bridge_faces_added += 1;
                }
                prev_ring = ring;
            }
            bridge_faces_added += emit_zipper_strip(
                &combined.vertices,
                prev_ring,
                &loop_b,
                bridge_mat,
                &mut combined.faces,
            );
        } else {
            // loop_a -> rings[0] (zipper), then rings[0] -> ... -> loop_b (pure quads)
            bridge_faces_added += emit_zipper_strip(
                &combined.vertices,
                &loop_a,
                &rings[0],
                bridge_mat,
                &mut combined.faces,
            );
            for w in rings.windows(2) {
                for i in 0..large_len {
                    let j = (i + 1) % large_len;
                    combined.faces.push(Face::new(
                        vec![w[0][i], w[0][j], w[1][j], w[1][i]],
                        bridge_mat,
                    ));
                    bridge_faces_added += 1;
                }
            }
            if let Some(last_ring) = rings.last() {
                for i in 0..large_len {
                    let j = (i + 1) % large_len;
                    combined.faces.push(Face::new(
                        vec![last_ring[i], last_ring[j], loop_b[j], loop_b[i]],
                        bridge_mat,
                    ));
                    bridge_faces_added += 1;
                }
            }
        }
    }

    if params.smooth_iterations > 0 && !smoothable_verts.is_empty() {
        apply_taubin_smoothing(
            &mut combined,
            Some(&smoothable_verts),
            params.smooth_iterations,
        );
    }
    combined.invalidate_bounds();

    let report = validate_mesh_topology(&combined);
    let boundary = count_boundary_edges(&combined);
    Ok(MeshBridgeResult {
        mesh: combined,
        mode: MeshBridgeMode::EdgeLoop,
        bridge_faces_added,
        loop_a_len,
        loop_b_len,
        non_manifold_edges: report.non_manifold_edges,
        boundary_edges: boundary,
        is_watertight: report.non_manifold_edges == 0 && boundary == 0,
        warnings: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Voxel-Remesh Smooth Union (Exact BVH SDF + Smooth-Min + Naive Surface Nets)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct SdfTri {
    a: Vec3,
    b: Vec3,
    c: Vec3,
    aabb_min: Vec3,
    aabb_max: Vec3,
    centroid: Vec3,
    material: PaletteIndex,
}

#[derive(Debug, Clone)]
struct SdfMeshBvh {
    nodes: Vec<crate::mesh::bvh::BvhNode>,
    tris: Vec<SdfTri>,
}

impl SdfMeshBvh {
    fn from_mesh(mesh: &PolyMesh) -> Self {
        let mut tris = Vec::new();
        for f in &mesh.faces {
            if f.vertices.len() < 3 {
                continue;
            }
            let Some(&p0) = mesh.vertices.get(f.vertices[0]) else {
                continue;
            };
            if !p0.is_finite() {
                continue;
            }
            for k in 1..(f.vertices.len() - 1) {
                let (Some(&p1), Some(&p2)) = (
                    mesh.vertices.get(f.vertices[k]),
                    mesh.vertices.get(f.vertices[k + 1]),
                ) else {
                    continue;
                };
                if !p1.is_finite() || !p2.is_finite() {
                    continue;
                }
                if (p1 - p0).cross(p2 - p0).length_squared() <= 1e-12 {
                    continue;
                }
                tris.push(SdfTri {
                    a: p0,
                    b: p1,
                    c: p2,
                    aabb_min: p0.min(p1).min(p2),
                    aabb_max: p0.max(p1).max(p2),
                    centroid: (p0 + p1 + p2) / 3.0,
                    material: f.material,
                });
            }
        }
        if tris.is_empty() {
            return Self {
                nodes: Vec::new(),
                tris,
            };
        }
        let nodes = crate::mesh::bvh::build_flat_bvh(
            &mut tris,
            crate::mesh::bvh::BVH_MAX_LEAF_TRIS,
            28,
            131_072,
            |t| (t.aabb_min, t.aabb_max),
            |t| t.centroid,
        );
        Self { nodes, tris }
    }

    /// Returns `(unsigned_distance, nearest_material)` from `p` to this mesh surface.
    fn unsigned_distance(&self, p: Vec3) -> (f32, PaletteIndex) {
        if self.nodes.is_empty() {
            return (f32::INFINITY, PaletteIndex::DEFAULT_ACTIVE);
        }
        let mut best_d2 = f32::INFINITY;
        let mut best_mat = self.tris[0].material;
        let mut stack = [(0u32, 0.0_f32); 64];
        let mut sp = 1usize;
        stack[0] = (
            0,
            point_aabb_dist_sq(p, self.nodes[0].aabb_min, self.nodes[0].aabb_max),
        );

        while sp > 0 {
            sp -= 1;
            let (idx, lb) = stack[sp];
            if lb >= best_d2 {
                continue;
            }
            let node = self.nodes[idx as usize];
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = (start + node.count as usize).min(self.tris.len());
                for tri in &self.tris[start..end] {
                    if point_aabb_dist_sq(p, tri.aabb_min, tri.aabb_max) >= best_d2 {
                        continue;
                    }
                    let d2 = point_triangle_dist_sq(p, tri.a, tri.b, tri.c);
                    if d2 < best_d2 {
                        best_d2 = d2;
                        best_mat = tri.material;
                    }
                }
            } else {
                let l = node.left_or_first;
                let r = l + 1;
                let dl = point_aabb_dist_sq(
                    p,
                    self.nodes[l as usize].aabb_min,
                    self.nodes[l as usize].aabb_max,
                );
                let dr = point_aabb_dist_sq(
                    p,
                    self.nodes[r as usize].aabb_min,
                    self.nodes[r as usize].aabb_max,
                );
                if dl <= dr {
                    if dr < best_d2 && sp < stack.len() {
                        stack[sp] = (r, dr);
                        sp += 1;
                    }
                    if dl < best_d2 && sp < stack.len() {
                        stack[sp] = (l, dl);
                        sp += 1;
                    }
                } else {
                    if dl < best_d2 && sp < stack.len() {
                        stack[sp] = (l, dl);
                        sp += 1;
                    }
                    if dr < best_d2 && sp < stack.len() {
                        stack[sp] = (r, dr);
                        sp += 1;
                    }
                }
            }
        }
        (best_d2.sqrt(), best_mat)
    }

    fn is_inside(&self, p: Vec3) -> bool {
        let Some(root) = self.nodes.first() else {
            return false;
        };
        if p.x < root.aabb_min.x
            || p.x > root.aabb_max.x
            || p.y < root.aabb_min.y
            || p.y > root.aabb_max.y
            || p.z < root.aabb_min.z
            || p.z > root.aabb_max.z
        {
            return false;
        }
        // Cast two independent irrational skew rays; fall back to exact solid-angle winding
        // number whenever either ray grazes an edge/vertex/near-zero plane or they disagree.
        let dir0 = Vec3::new(0.577_350_3, 0.713_192_5, 0.397_782).normalize();
        let dir1 = Vec3::new(-0.312_418_3, 0.449_127_5, 0.837_065_8).normalize();
        if let (Some(h0), Some(h1)) = (
            self.ray_parity_clean(p, dir0),
            self.ray_parity_clean(p, dir1),
        ) {
            if (h0 % 2) == (h1 % 2) {
                return h0 % 2 == 1;
            }
        }
        // Exact Van Oosterom & Strackee winding number fallback
        let pd = p.as_dvec3();
        let mut omega = 0.0_f64;
        for tri in &self.tris {
            let a = tri.a.as_dvec3() - pd;
            let b = tri.b.as_dvec3() - pd;
            let c = tri.c.as_dvec3() - pd;
            let la = a.length();
            let lb = b.length();
            let lc = c.length();
            if la < 1e-10 || lb < 1e-10 || lc < 1e-10 {
                continue;
            }
            let num = a.dot(b.cross(c));
            let den = la * lb * lc + a.dot(b) * lc + b.dot(c) * la + c.dot(a) * lb;
            omega += 2.0 * num.atan2(den);
        }
        omega / (4.0 * std::f64::consts::PI) > 0.5
    }

    fn ray_parity_clean(&self, origin: Vec3, dir: Vec3) -> Option<usize> {
        let inv_dir = Vec3::new(1.0 / dir.x, 1.0 / dir.y, 1.0 / dir.z);
        let mut stack = [0u32; 64];
        let mut sp = 1usize;
        stack[0] = 0;
        let mut hits = 0usize;
        const MARGIN: f32 = 1e-3;
        while sp > 0 {
            sp -= 1;
            let node = self.nodes[stack[sp] as usize];
            if !ray_hits_aabb_f32(origin, inv_dir, node.aabb_min, node.aabb_max) {
                continue;
            }
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = (start + node.count as usize).min(self.tris.len());
                for tri in &self.tris[start..end] {
                    let e1 = tri.b - tri.a;
                    let e2 = tri.c - tri.a;
                    let pv = dir.cross(e2);
                    let det = e1.dot(pv);
                    if det.abs() < 1e-8 {
                        continue;
                    }
                    let inv_det = 1.0 / det;
                    let tv = origin - tri.a;
                    let u = tv.dot(pv) * inv_det;
                    if !(-MARGIN..=1.0 + MARGIN).contains(&u) {
                        continue;
                    }
                    let qv = tv.cross(e1);
                    let v = dir.dot(qv) * inv_det;
                    if v < -MARGIN || u + v > 1.0 + MARGIN {
                        continue;
                    }
                    let t = e2.dot(qv) * inv_det;
                    if t <= -1e-4 {
                        continue;
                    }
                    if t <= 1e-4 {
                        return None;
                    }
                    let w = 1.0 - u - v;
                    if u < MARGIN || v < MARGIN || w < MARGIN {
                        return None;
                    }
                    hits += 1;
                }
            } else {
                let l = node.left_or_first;
                let r = l + 1;
                if sp + 2 <= stack.len() {
                    stack[sp] = r;
                    stack[sp + 1] = l;
                    sp += 2;
                }
            }
        }
        Some(hits)
    }

    fn signed_distance(&self, p: Vec3) -> (f32, PaletteIndex) {
        let (d, mat) = self.unsigned_distance(p);
        if self.is_inside(p) {
            (-d, mat)
        } else {
            (d, mat)
        }
    }
}

#[inline]
fn point_aabb_dist_sq(p: Vec3, mn: Vec3, mx: Vec3) -> f32 {
    let clamped = p.clamp(mn, mx);
    p.distance_squared(clamped)
}

#[inline]
fn ray_hits_aabb_f32(origin: Vec3, inv_dir: Vec3, mn: Vec3, mx: Vec3) -> bool {
    let t0 = (mn - origin) * inv_dir;
    let t1 = (mx - origin) * inv_dir;
    let tmin = t0.min(t1).max_element().max(0.0);
    let tmax = t0.max(t1).min_element();
    tmax >= tmin
}

/// Exact closest-point squared distance from point `p` to triangle `(a, b, c)`
/// (Ericson, *Real-Time Collision Detection*, §5.1.5).
fn point_triangle_dist_sq(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> f32 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return p.distance_squared(a);
    }

    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return p.distance_squared(b);
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return p.distance_squared(a + ab * v);
    }

    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return p.distance_squared(c);
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return p.distance_squared(a + ac * w);
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return p.distance_squared(b + (c - b) * w);
    }

    let denom = 1.0 / (va + vb + vc).max(1e-12);
    let v = vb * denom;
    let w = vc * denom;
    p.distance_squared(a + ab * v + ac * w)
}

#[inline]
fn smin_union(a: f32, b: f32, k: f32) -> (f32, bool) {
    if k <= 1e-5 {
        return if a <= b { (a, false) } else { (b, true) };
    }
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    let d = b * (1.0 - h) + a * h - k * h * (1.0 - h);
    (d, b < a)
}

fn component_min_axis_extent(mesh: &PolyMesh, face_indices: &[usize]) -> f32 {
    let mut bmin = Vec3::splat(f32::INFINITY);
    let mut bmax = Vec3::splat(f32::NEG_INFINITY);
    for &fi in face_indices {
        let Some(face) = mesh.faces.get(fi) else {
            continue;
        };
        for &vi in &face.vertices {
            if let Some(&p) = mesh.vertices.get(vi) {
                bmin = bmin.min(p);
                bmax = bmax.max(p);
            }
        }
    }
    if bmin.is_finite() && bmax.is_finite() {
        (bmax - bmin).min_element()
    } else {
        0.0
    }
}

fn compute_voxel_remesh_grid_params(
    mesh_a: &PolyMesh,
    local_b: &PolyMesh,
    params: &MeshBridgeParams,
) -> (Vec3, Vec3, usize, usize, usize, Vec3) {
    let (amin, amax) = mesh_a.bounds();
    let (bmin, bmax) = local_b.bounds();
    let umin = amin.min(bmin);
    let umax = amax.max(bmax);
    let raw_ext = (umax - umin).max(Vec3::splat(1e-3));
    let max_ext = raw_ext.max_element();

    let res = params
        .resolution
        .clamp(MIN_BRIDGE_REMESH_RESOLUTION, MAX_BRIDGE_REMESH_RESOLUTION);
    let h = (max_ext / (res as f32)).max(1e-4);
    let pad = params.blend_radius.max(0.0) + h * 2.5;
    let grid_min = umin - Vec3::splat(pad);
    let grid_max = umax + Vec3::splat(pad);
    let span = grid_max - grid_min;

    let nx = ((span.x / h).ceil() as usize + 1).clamp(6, 72);
    let ny = ((span.y / h).ceil() as usize + 1).clamp(6, 72);
    let nz = ((span.z / h).ceil() as usize + 1).clamp(6, 72);

    let step = Vec3::new(
        span.x / (nx - 1) as f32,
        span.y / (ny - 1) as f32,
        span.z / (nz - 1) as f32,
    );
    (grid_min, grid_max, nx, ny, nz, step)
}

fn collect_voxel_remesh_warnings(
    mesh_a: &PolyMesh,
    local_b: &PolyMesh,
    step: Vec3,
    resolution: u32,
    inside_samples_a: Option<usize>,
    inside_samples_b: Option<usize>,
    result_mesh: &PolyMesh,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let h = step.max_element();
    let nyquist_min = 2.0 * h;

    let comps_a = super::surface_nets::mesh_connected_face_components(mesh_a);
    let comps_b = super::surface_nets::mesh_connected_face_components(local_b);
    let mut thinnest = f32::INFINITY;
    for comp in &comps_a {
        thinnest = thinnest.min(component_min_axis_extent(mesh_a, comp));
    }
    for comp in &comps_b {
        thinnest = thinnest.min(component_min_axis_extent(local_b, comp));
    }
    if thinnest.is_finite() && thinnest < nyquist_min {
        warnings.push(format!(
            "voxel_remesh: input geometry has thin features (min thickness {:.4}m) below 2x voxel grid step ({:.4}m at resolution={}); thin details may collapse or detach — increase resolution or remesh smaller sub-regions separately",
            thinnest, h, resolution
        ));
    }
    if inside_samples_a == Some(0) || inside_samples_b == Some(0) {
        warnings.push(format!(
            "voxel_remesh: at least one input operand fell completely below voxel grid resolution (cell step {:.4}m at resolution={}) and had zero interior SDF samples",
            h, resolution
        ));
    }

    let out_comps = super::surface_nets::mesh_connected_face_components(result_mesh);
    let in_comp_total = comps_a.len().saturating_add(comps_b.len()).max(1);
    let stray_tiny = if out_comps.len() > 1 {
        out_comps.iter().filter(|c| c.len() < 24).count()
    } else {
        0
    };
    if out_comps.len() > in_comp_total || stray_tiny > 0 {
        warnings.push(format!(
            "voxel_remesh: output fragmented into {} connected component(s) ({} small <24-face fragment(s)) due to thin features near voxel cell size ({:.4}m)",
            out_comps.len(),
            stray_tiny,
            h
        ));
    }
    warnings
}

/// Evaluates thin-feature resolution and stray-fragmentation warnings for a completed
/// `mesh_bridge(mode="voxel_remesh")` without re-running SDF extraction (`#12`).
pub fn evaluate_bridge_voxel_warnings(
    mesh_a: &PolyMesh,
    world_a: Mat4,
    mesh_b: &PolyMesh,
    world_b: Mat4,
    params: &MeshBridgeParams,
    result_mesh: &PolyMesh,
) -> Vec<String> {
    if params.mode != MeshBridgeMode::VoxelRemesh {
        return Vec::new();
    }
    if world_a.determinant().abs() <= 1e-8 || !world_a.is_finite() || !world_b.is_finite() {
        return Vec::new();
    }
    let rel_b = world_a.inverse() * world_b;
    let Ok(local_b) = transform_mesh_copy(mesh_b, rel_b) else {
        return Vec::new();
    };
    let (_, _, _, _, _, step) = compute_voxel_remesh_grid_params(mesh_a, &local_b, params);
    collect_voxel_remesh_warnings(
        mesh_a,
        &local_b,
        step,
        params.resolution,
        None,
        None,
        result_mesh,
    )
}

/// Local SDF Smooth-Min Union + Manifold Surface Nets pure-quad remesh (`D2a`, `#12`).
fn bridge_voxel_remesh_internal(
    mesh_a: &PolyMesh,
    mesh_b: &PolyMesh,
    rel_b: Mat4,
    params: &MeshBridgeParams,
) -> Result<MeshBridgeResult, CoreError> {
    let local_b = transform_mesh_copy(mesh_b, rel_b)?;
    let bvh_a = SdfMeshBvh::from_mesh(mesh_a);
    let bvh_b = SdfMeshBvh::from_mesh(&local_b);
    if bvh_a.tris.is_empty() || bvh_b.tris.is_empty() {
        return Err(CoreError::OutOfBounds);
    }

    let (grid_min, _grid_max, nx, ny, nz, step) =
        compute_voxel_remesh_grid_params(mesh_a, &local_b, params);
    let grid_idx = |x: usize, y: usize, z: usize| -> usize { (z * ny + y) * nx + x };

    let total_pts = nx * ny * nz;
    let mut sdf = vec![1.0_f32; total_pts];
    let mut mat_grid = vec![PaletteIndex::DEFAULT_ACTIVE; total_pts];
    let mut inside_samples_a = 0usize;
    let mut inside_samples_b = 0usize;

    // Evaluate smooth-minimum union SDF at every grid corner.
    // Force outer boundary ring strictly positive so Manifold Surface Nets never hits the grid border.
    for z in 0..nz {
        let pz = grid_min.z + (z as f32) * step.z;
        for y in 0..ny {
            let py = grid_min.y + (y as f32) * step.y;
            for x in 0..nx {
                let gi = grid_idx(x, y, z);
                if x == 0 || y == 0 || z == 0 || x + 1 == nx || y + 1 == ny || z + 1 == nz {
                    sdf[gi] = step.max_element().max(0.01);
                    continue;
                }
                let p = Vec3::new(grid_min.x + (x as f32) * step.x, py, pz);
                let (da, ma) = bvh_a.signed_distance(p);
                let (db, mb) = bvh_b.signed_distance(p);
                if da < 0.0 {
                    inside_samples_a += 1;
                }
                if db < 0.0 {
                    inside_samples_b += 1;
                }
                let (d, pick_b) = smin_union(da, db, params.blend_radius);
                sdf[gi] = d;
                mat_grid[gi] = params.material.unwrap_or(if pick_b { mb } else { ma });
            }
        }
    }

    let grid = super::surface_nets::SurfaceNetsGrid {
        nx,
        ny,
        nz,
        phi: &sdf,
        mat_grid: &mat_grid,
        origin: grid_min,
        step,
    };
    let (vertices, faces) =
        super::surface_nets::extract_manifold_surface_nets(&grid, |_, _, _, crossings| {
            let mut accum = DVec3::ZERO;
            for &(pos, _) in crossings {
                accum += pos.as_dvec3();
            }
            (accum / (crossings.len().max(1) as f64)).as_vec3()
        });

    if vertices.is_empty() || faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }

    let face_count = faces.len();
    let mut out = PolyMesh {
        vertices,
        faces,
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
        proxy_normals: BTreeMap::new(),
        modifiers: Vec::new(),
        primitive_segments: None,
        version: Default::default(),
        cached_local_bounds: Default::default(),
        cached_bvh: Default::default(),
        smooth_shading: true,
        auto_smooth_angle_deg: mesh_a.auto_smooth_angle_deg,
        material: mesh_a.material,
        skin_weights: BTreeMap::new(),
        morphs: Default::default(),
    };

    if params.smooth_iterations > 0 {
        super::surface_nets::apply_sliver_safe_taubin_smoothing(
            &mut out,
            None,
            params.smooth_iterations,
            0.5,
            true,
        );
    } else {
        super::surface_nets::optimize_quad_diagonals(&mut out);
    }

    let warnings = collect_voxel_remesh_warnings(
        mesh_a,
        &local_b,
        step,
        params.resolution,
        Some(inside_samples_a),
        Some(inside_samples_b),
        &out,
    );
    let report = validate_mesh_topology(&out);
    let boundary = count_boundary_edges(&out);
    Ok(MeshBridgeResult {
        mesh: out,
        mode: MeshBridgeMode::VoxelRemesh,
        bridge_faces_added: face_count,
        loop_a_len: 0,
        loop_b_len: 0,
        non_manifold_edges: report.non_manifold_edges,
        boundary_edges: boundary,
        is_watertight: report.non_manifold_edges == 0 && boundary == 0,
        warnings,
    })
}

/// Bridges or stitches `mesh_a` with an optional second mesh `(mesh_b, world_b)` using either
/// `EdgeLoop` quad/triangle collar stitching or `VoxelRemesh` local smooth-min SDF Surface Nets
/// union (`D2a`).
pub fn bridge_meshes(
    mesh_a: &PolyMesh,
    world_a: Mat4,
    other: Option<(&PolyMesh, Mat4)>,
    params: &MeshBridgeParams,
) -> Result<MeshBridgeResult, CoreError> {
    params.validate()?;
    if mesh_a.vertices.is_empty() || mesh_a.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if world_a.determinant().abs() <= 1e-8 || !world_a.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let world_a_inv = world_a.inverse();

    crate::mesh::polyguard::evaluate_bridge_remesh_guard(
        mesh_a,
        other.map(|(mb, _)| mb),
        params,
        params.max_triangles,
    )
    .into_result()?;

    let result = match params.mode {
        MeshBridgeMode::EdgeLoop => {
            let rel_other = match other {
                Some((mb, wb)) => {
                    if mb.vertices.is_empty() || mb.faces.is_empty() || !wb.is_finite() {
                        return Err(CoreError::OutOfBounds);
                    }
                    Some((mb, world_a_inv * wb))
                }
                None => None,
            };
            bridge_edge_loops_internal(mesh_a, rel_other, params)?
        }
        MeshBridgeMode::VoxelRemesh => {
            let Some((mb, wb)) = other else {
                return Err(CoreError::OutOfBounds);
            };
            if mb.vertices.is_empty() || mb.faces.is_empty() || !wb.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            bridge_voxel_remesh_internal(mesh_a, mb, world_a_inv * wb, params)?
        }
    };

    crate::mesh::polyguard::check_generated_triangle_limit(
        "mesh_bridge",
        result.mesh.triangle_count(),
        params.max_triangles,
    )?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;

    #[test]
    fn edge_loop_bridge_stitches_two_closed_cylinders_into_watertight_manifold() {
        let mat = PaletteIndex::new(2).unwrap();
        let neck = create_primitive(PrimitiveKind::Cylinder, 1.0, mat); // y in [0, 1]
        let head = create_primitive(PrimitiveKind::Cylinder, 1.0, mat); // placed at y = 1.6
        let world_head = Mat4::from_translation(Vec3::new(0.0, 1.6, 0.0));

        let params = MeshBridgeParams {
            mode: MeshBridgeMode::EdgeLoop,
            segments: 3,
            smoothness: 0.4,
            smooth_iterations: 1,
            ..MeshBridgeParams::default()
        };
        let res = bridge_meshes(&neck, Mat4::IDENTITY, Some((&head, world_head)), &params).unwrap();
        assert_eq!(res.mode, MeshBridgeMode::EdgeLoop);
        assert!(res.bridge_faces_added >= 12);
        assert_eq!(res.non_manifold_edges, 0);
        assert_eq!(res.boundary_edges, 0);
        assert!(res.is_watertight);
    }

    #[test]
    fn edge_loop_bridge_handles_mismatched_vertex_counts_cube_to_cylinder_watertight() {
        let mat = PaletteIndex::new(1).unwrap();
        let torso = create_primitive(PrimitiveKind::Cube, 1.2, mat); // 4-vert top face
        let neck = create_primitive(PrimitiveKind::Cylinder, 0.8, mat); // 12-vert bottom cap
        let world_neck = Mat4::from_translation(Vec3::new(0.0, 1.6, 0.0));

        let params = MeshBridgeParams {
            mode: MeshBridgeMode::EdgeLoop,
            segments: 2,
            smoothness: 0.3,
            smooth_iterations: 1,
            ..MeshBridgeParams::default()
        };
        let res =
            bridge_meshes(&torso, Mat4::IDENTITY, Some((&neck, world_neck)), &params).unwrap();
        assert_ne!(res.loop_a_len, res.loop_b_len);
        assert_eq!(res.non_manifold_edges, 0);
        assert_eq!(res.boundary_edges, 0);
        assert!(res.is_watertight);
    }

    #[test]
    fn voxel_remesh_smooth_union_blends_head_and_neck_watertight() {
        let head_mat = PaletteIndex::new(3).unwrap();
        let neck_mat = PaletteIndex::new(4).unwrap();
        let neck = create_primitive(PrimitiveKind::Cylinder, 1.0, neck_mat);
        let head = create_primitive(PrimitiveKind::Sphere, 1.2, head_mat);
        let world_head = Mat4::from_translation(Vec3::new(0.0, 0.85, 0.0));

        let params = MeshBridgeParams {
            mode: MeshBridgeMode::VoxelRemesh,
            resolution: 20,
            blend_radius: 0.15,
            smooth_iterations: 2,
            ..MeshBridgeParams::default()
        };
        let res = bridge_meshes(&neck, Mat4::IDENTITY, Some((&head, world_head)), &params).unwrap();
        assert_eq!(res.mode, MeshBridgeMode::VoxelRemesh);
        assert_eq!(res.non_manifold_edges, 0);
        assert_eq!(res.boundary_edges, 0);
        assert!(res.is_watertight);
        assert!(res.mesh.faces.len() > 100);
        // Material preservation from both input meshes
        assert!(res.mesh.faces.iter().any(|f| f.material == head_mat));
        assert!(res.mesh.faces.iter().any(|f| f.material == neck_mat));
    }

    #[test]
    fn issue12_voxel_remesh_concave_joint_and_thin_features_stay_manifold_and_warn() {
        // Concave L-shaped arm joint with tight blend radius (analog of Arm_R_Seamless in #12).
        let mat = PaletteIndex::new(2).unwrap();
        let upper = create_primitive(PrimitiveKind::Capsule, 0.4, mat);
        let forearm = create_primitive(PrimitiveKind::Capsule, 0.36, mat);
        let world_forearm =
            Mat4::from_translation(Vec3::new(0.14, 0.25, 0.0)) * Mat4::from_rotation_z(-1.15);

        let params = MeshBridgeParams {
            mode: MeshBridgeMode::VoxelRemesh,
            resolution: 32,
            blend_radius: 0.015,
            smooth_iterations: 4,
            ..MeshBridgeParams::default()
        };
        let res = bridge_meshes(
            &upper,
            Mat4::IDENTITY,
            Some((&forearm, world_forearm)),
            &params,
        )
        .unwrap();
        let topo = validate_mesh_topology(&res.mesh);
        assert_eq!(
            topo.non_manifold_edges, 0,
            "expected 0 non-manifold edges: {topo:?}"
        );
        assert_eq!(res.boundary_edges, 0, "expected watertight output");
        assert_eq!(topo.sliver_triangles, 0, "expected 0 slivers: {topo:?}");
        assert_eq!(
            topo.degenerate_normals, 0,
            "expected 0 degenerate normals: {topo:?}"
        );
        assert!(topo.is_clean, "expected is_clean == true: {topo:?}");

        // Thin toe capsule well below 2x voxel grid step must stay manifold AND emit a resolution warning.
        let foot = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let mut thin_toe = create_primitive(PrimitiveKind::Capsule, 0.04, mat);
        for v in &mut thin_toe.vertices {
            v.x *= 0.25;
            v.z *= 0.25;
        }
        thin_toe.invalidate_bounds();
        let world_toe = Mat4::from_translation(Vec3::new(0.0, 0.02, 0.52));
        let thin_params = MeshBridgeParams {
            mode: MeshBridgeMode::VoxelRemesh,
            resolution: 24,
            blend_radius: 0.005,
            smooth_iterations: 2,
            ..MeshBridgeParams::default()
        };
        let thin_res = bridge_meshes(
            &foot,
            Mat4::IDENTITY,
            Some((&thin_toe, world_toe)),
            &thin_params,
        )
        .unwrap();
        let thin_topo = validate_mesh_topology(&thin_res.mesh);
        assert_eq!(
            thin_topo.non_manifold_edges, 0,
            "thin remesh must stay manifold: {thin_topo:?}"
        );
        assert!(
            thin_topo.is_clean,
            "thin remesh must be clean: {thin_topo:?}"
        );
        assert!(
            !thin_res.warnings.is_empty(),
            "expected thin-feature resolution warning when input falls below 2x voxel step"
        );
    }
}
