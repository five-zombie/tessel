use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;

use crate::character::VertexSkinWeights;
use crate::error::CoreError;
use crate::palette::PaletteIndex;

use super::super::nano::FaceId;
use super::super::poly::{MorphTarget, PolyMesh};
use super::super::texture;

/// Translates all unique vertices belonging to `face_id` by `delta`.
pub fn translate_face(
    mesh: &PolyMesh,
    face_id: FaceId,
    delta: Vec3,
) -> Result<PolyMesh, CoreError> {
    if !delta.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let face = mesh.faces.get(face_id.0).ok_or(CoreError::OutOfBounds)?;
    if face.vertices.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let mut next = mesh.clone();
    let unique_verts: BTreeSet<usize> = face.vertices.iter().copied().collect();
    for vi in unique_verts {
        let v = next.vertices.get_mut(vi).ok_or(CoreError::OutOfBounds)?;
        *v += delta;
    }
    Ok(next)
}

/// Proportional editing falloff curve for `mesh_move_vertices` (`D1d`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProportionalFalloff {
    #[default]
    Smooth,
    Linear,
    Sharp,
}

impl ProportionalFalloff {
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = crate::mesh::normalize_strict_enum_token(raw)?;
        match norm.as_str() {
            "smooth" => Some(Self::Smooth),
            "linear" => Some(Self::Linear),
            "sharp" => Some(Self::Sharp),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Smooth => "smooth",
            Self::Linear => "linear",
            Self::Sharp => "sharp",
        }
    }

    /// Evaluates falloff weight in `[0.0, 1.0]` for normalized distance `u = dist / radius`.
    pub fn weight(self, u: f32) -> f32 {
        let s = (1.0 - u.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        match self {
            Self::Linear => s,
            Self::Smooth => s * s * (3.0 - 2.0 * s),
            Self::Sharp => s * s,
        }
    }
}

/// Moves an explicit list of vertices by `delta` (per-vertex editing: unlike
/// `translate_face`, the caller picks individual corners, including vertices
/// shared across faces, without touching their neighbours).
pub fn move_mesh_vertices(
    mesh: &PolyMesh,
    vertex_ids: &[usize],
    delta: Vec3,
) -> Result<PolyMesh, CoreError> {
    let (next, _) = move_mesh_vertices_proportional(
        mesh,
        vertex_ids,
        delta,
        None,
        ProportionalFalloff::Smooth,
    )?;
    Ok(next)
}

/// Moves `vertex_ids` by `delta`, optionally dragging neighboring vertices within `falloff_radius`
/// using `falloff_type` (`Smooth`/`Linear`/`Sharp`) proportional editing (`D1d`).
/// Returns `(updated_mesh, affected_vertex_count)`.
pub fn move_mesh_vertices_proportional(
    mesh: &PolyMesh,
    vertex_ids: &[usize],
    delta: Vec3,
    falloff_radius: Option<f32>,
    falloff_type: ProportionalFalloff,
) -> Result<(PolyMesh, usize), CoreError> {
    if !delta.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    if vertex_ids.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if let Some(r) = falloff_radius {
        if !r.is_finite() || r <= 0.0 {
            return Err(CoreError::OutOfBounds);
        }
    }
    let unique_verts: BTreeSet<usize> = vertex_ids.iter().copied().collect();
    if unique_verts.iter().any(|vi| *vi >= mesh.vertices.len()) {
        return Err(CoreError::OutOfBounds);
    }
    let mut next = mesh.clone();
    for &vi in &unique_verts {
        next.vertices[vi] += delta;
    }
    let mut affected = unique_verts.len();

    if let Some(radius) = falloff_radius {
        let radius_sq = radius * radius;
        let handles: Vec<Vec3> = unique_verts.iter().map(|&vi| mesh.vertices[vi]).collect();
        for (vi, &orig_pos) in mesh.vertices.iter().enumerate() {
            if unique_verts.contains(&vi) || !orig_pos.is_finite() {
                continue;
            }
            let mut min_dist_sq = f32::INFINITY;
            for &hp in &handles {
                let d2 = orig_pos.distance_squared(hp);
                if d2 < min_dist_sq {
                    min_dist_sq = d2;
                }
            }
            if min_dist_sq < radius_sq {
                let u = (min_dist_sq.sqrt() / radius).clamp(0.0, 1.0);
                let w = falloff_type.weight(u);
                if w > 1e-6 {
                    next.vertices[vi] += delta * w;
                    affected += 1;
                }
            }
        }
    }

    Ok((next, affected))
}

/// Sets one vertex to an absolute `position` (precise 1:1 placement).
pub fn set_mesh_vertex(
    mesh: &PolyMesh,
    vertex_id: usize,
    position: Vec3,
) -> Result<PolyMesh, CoreError> {
    if !position.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    if vertex_id >= mesh.vertices.len() {
        return Err(CoreError::OutOfBounds);
    }
    let mut next = mesh.clone();
    next.vertices[vertex_id] = position;
    Ok(next)
}

/// Maximum absolute finite UV coordinate permitted for manual tiled / trim-sheet UVs (`#29`).
pub const MAX_TILED_UV_COORD: f32 = 64.0;

/// Sets manual per-corner UVs on `face_id` (manual UV unwrap: `uvs` must carry
/// exactly one coordinate per face corner; finite coordinates in `-64..=64` are preserved
/// unclamped for tiled/repeat-wrap textures). Export preserves them via `TEXCOORD_0`,
/// overriding the auto box-atlas UV.
pub fn set_face_uvs(
    mesh: &PolyMesh,
    face_id: FaceId,
    uvs: &[[f32; 2]],
) -> Result<PolyMesh, CoreError> {
    let face = mesh.faces.get(face_id.0).ok_or(CoreError::OutOfBounds)?;
    if face.vertices.len() < 3 || uvs.len() != face.vertices.len() {
        return Err(CoreError::OutOfBounds);
    }
    if uvs.iter().any(|uv| {
        !uv[0].is_finite()
            || !uv[1].is_finite()
            || uv[0].abs() > MAX_TILED_UV_COORD
            || uv[1].abs() > MAX_TILED_UV_COORD
    }) {
        return Err(CoreError::OutOfBounds);
    }
    let mut next = mesh.clone();
    next.faces[face_id.0].uvs = uvs.to_vec();
    Ok(next)
}

/// Paints smooth radial skin-weight influence onto vertices of `mesh` within `radius`
/// of local-space `hit_point` for `joint_index` with `strength` in `(0.0..=1.0]`.
/// Blends smoothly with existing manual or `fallback_weights` (from `AutoSkinSolver`),
/// keeping up to 4 normalized influences per vertex. Returns `Ok(None)` if no vertex falls
/// within `radius`.
pub fn paint_vertex_weights_brush(
    mesh: &PolyMesh,
    hit_point: Vec3,
    radius: f32,
    joint_index: u16,
    strength: f32,
    fallback_weights: Option<&dyn Fn(usize, Vec3) -> VertexSkinWeights>,
) -> Result<Option<PolyMesh>, CoreError> {
    if !hit_point.is_finite()
        || !radius.is_finite()
        || radius <= 0.0
        || !strength.is_finite()
        || !(0.0..=1.0).contains(&strength)
    {
        return Err(CoreError::OutOfBounds);
    }
    if strength <= 1e-6 {
        return Ok(None);
    }

    let mut next = mesh.clone();
    let mut touched = false;

    for (vi, &vpos) in mesh.vertices.iter().enumerate() {
        if !vpos.is_finite() {
            continue;
        }
        let dist = (vpos - hit_point).length();
        if !dist.is_finite() || dist > radius {
            continue;
        }
        let falloff = (1.0 - dist / radius).clamp(0.0, 1.0);
        let alpha = (strength * falloff).clamp(0.0, 1.0);
        if !alpha.is_finite() || alpha <= 1e-6 {
            continue;
        }

        let base = next
            .skin_weights
            .get(&vi)
            .copied()
            .or_else(|| fallback_weights.map(|f| f(vi, vpos)))
            .unwrap_or(VertexSkinWeights {
                joints: [joint_index, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
            });

        let mut merged: BTreeMap<u16, f32> = BTreeMap::new();
        for (&j, &w) in base.joints.iter().zip(base.weights.iter()) {
            if !w.is_finite() || w <= 0.0 {
                continue;
            }
            let scaled = w * (1.0 - alpha);
            if scaled.is_finite() && scaled > 1e-6 {
                *merged.entry(j).or_insert(0.0) += scaled;
            }
        }
        *merged.entry(joint_index).or_insert(0.0) += alpha;

        let mut pairs: Vec<(u16, f32)> = merged.into_iter().collect();
        pairs.sort_by(|a, b| b.1.total_cmp(&a.1));
        pairs.truncate(4);
        let sum: f32 = pairs.iter().map(|(_, w)| *w).sum();
        if !sum.is_finite() || sum <= 1e-6 {
            continue;
        }

        let mut joints = [0u16; 4];
        let mut weights = [0.0f32; 4];
        for (slot, (j, w)) in pairs.into_iter().enumerate() {
            joints[slot] = j;
            weights[slot] = w / sum;
        }
        next.skin_weights
            .insert(vi, VertexSkinWeights { joints, weights });
        touched = true;
    }

    if touched {
        Ok(Some(next))
    } else {
        Ok(None)
    }
}

/// Paints manual skin weights onto explicit vertices (weight paint). `joints`
/// holds up to 4 bone indices and `weights` their influences; weights are
/// normalized to sum 1. At least one weight must be positive. Export prefers
/// these over the auto solver. Survives index-stable edits; cleared by
/// bevel/subdivide/decimate.
pub fn set_vertex_weights(
    mesh: &PolyMesh,
    vertex_ids: &[usize],
    joints: [u16; 4],
    weights: [f32; 4],
) -> Result<PolyMesh, CoreError> {
    if vertex_ids.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if !weights.iter().all(|w| w.is_finite() && *w >= 0.0) {
        return Err(CoreError::OutOfBounds);
    }
    let sum: f32 = weights.iter().sum();
    if !sum.is_finite() || sum <= 1e-6 {
        return Err(CoreError::OutOfBounds);
    }
    let unique_verts: BTreeSet<usize> = vertex_ids.iter().copied().collect();
    if unique_verts.iter().any(|vi| *vi >= mesh.vertices.len()) {
        return Err(CoreError::OutOfBounds);
    }
    let normalized = VertexSkinWeights {
        joints,
        weights: [
            weights[0] / sum,
            weights[1] / sum,
            weights[2] / sum,
            weights[3] / sum,
        ],
    };
    let mut next = mesh.clone();
    for vi in unique_verts {
        next.skin_weights.insert(vi, normalized);
    }
    Ok(next)
}

/// Clears manual skin-weight overrides: all of them when `vertex_ids` is
/// `None`, otherwise only the listed vertices.
pub fn clear_vertex_weights(
    mesh: &PolyMesh,
    vertex_ids: Option<&[usize]>,
) -> Result<PolyMesh, CoreError> {
    let mut next = mesh.clone();
    match vertex_ids {
        None => next.skin_weights.clear(),
        Some(ids) => {
            for vi in ids {
                if *vi >= mesh.vertices.len() {
                    return Err(CoreError::OutOfBounds);
                }
                next.skin_weights.remove(vi);
            }
        }
    }
    Ok(next)
}

/// High-level weight-paint utility operation for `PolyMesh` (`RV-04`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MeshWeightOp {
    /// Prunes tiny weights, caps influences to `max_influences` (1..=4), and renormalizes sums to 1.0.
    Normalize { max_influences: usize },
    /// Iteratively blends painted vertex weights toward adjacent face-neighbor averages.
    Smooth {
        iterations: u32,
        factor: f32,
        max_influences: usize,
    },
    /// Mirrors painted weights across the local X=0 plane, swapping Left/Right bone pairs when present.
    MirrorX { left_to_right: bool },
}

fn pack_normalized_skin_weights(
    pairs: &[(u16, f32)],
    max_influences: usize,
) -> Option<VertexSkinWeights> {
    let cap = max_influences.clamp(1, 4);
    let mut acc: BTreeMap<u16, f32> = BTreeMap::new();
    for &(joint, w) in pairs {
        if w.is_finite() && w > 1e-6 {
            *acc.entry(joint).or_insert(0.0) += w;
        }
    }
    let mut sorted: Vec<(u16, f32)> = acc.into_iter().collect();
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    sorted.truncate(cap);
    let sum: f32 = sorted.iter().map(|(_, w)| *w).sum();
    if !sum.is_finite() || sum <= 1e-6 {
        return None;
    }
    let mut joints = [0u16; 4];
    let mut weights = [0.0f32; 4];
    for (slot, (j, w)) in sorted.into_iter().enumerate() {
        joints[slot] = j;
        weights[slot] = w / sum;
    }
    let rem = (1.0 - weights[1] - weights[2] - weights[3]).max(0.0);
    weights[0] = rem;
    Some(VertexSkinWeights { joints, weights })
}

/// Normalizes all manual `skin_weights` on `mesh`, capping per-vertex influences to `max_influences` (`RV-04`).
pub fn normalize_vertex_weights(
    mesh: &PolyMesh,
    max_influences: usize,
) -> Result<PolyMesh, CoreError> {
    let cap = max_influences.clamp(1, 4);
    let mut next = mesh.clone();
    let mut updated = BTreeMap::new();
    for (&vi, sw) in &mesh.skin_weights {
        if vi >= mesh.vertices.len() {
            continue;
        }
        let pairs: Vec<(u16, f32)> = (0..4)
            .map(|k| (sw.joints[k], sw.weights[k]))
            .filter(|&(_, w)| w > 0.0)
            .collect();
        if let Some(norm) = pack_normalized_skin_weights(&pairs, cap) {
            updated.insert(vi, norm);
        }
    }
    next.skin_weights = updated;
    Ok(next)
}

/// Smooths manual `skin_weights` across topological vertex adjacency (`RV-04`).
pub fn smooth_vertex_weights(
    mesh: &PolyMesh,
    iterations: u32,
    factor: f32,
    max_influences: usize,
) -> Result<PolyMesh, CoreError> {
    if !factor.is_finite() || factor <= 0.0 {
        return Err(CoreError::OutOfBounds);
    }
    let iters = iterations.clamp(1, 16);
    let alpha = factor.clamp(0.05, 1.0);
    let cap = max_influences.clamp(1, 4);
    if mesh.skin_weights.is_empty() {
        return Ok(mesh.clone());
    }

    let mut neighbors: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); mesh.vertices.len()];
    for face in &mesh.faces {
        let len = face.vertices.len();
        if len < 2 {
            continue;
        }
        for i in 0..len {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % len];
            if a < mesh.vertices.len() && b < mesh.vertices.len() && a != b {
                neighbors[a].insert(b);
                neighbors[b].insert(a);
            }
        }
    }

    let mut cur = mesh.skin_weights.clone();
    for _ in 0..iters {
        let mut next_map = cur.clone();
        for (&vi, sw) in &cur {
            let Some(adj) = neighbors.get(vi) else {
                continue;
            };
            let mut avg: BTreeMap<u16, f32> = BTreeMap::new();
            let mut count = 0usize;
            for &ni in adj {
                if let Some(nsw) = cur.get(&ni) {
                    count += 1;
                    for k in 0..4 {
                        if nsw.weights[k] > 0.0 {
                            *avg.entry(nsw.joints[k]).or_insert(0.0) += nsw.weights[k];
                        }
                    }
                }
            }
            if count == 0 {
                continue;
            }
            let inv_n = 1.0 / (count as f32);
            let mut blended: BTreeMap<u16, f32> = BTreeMap::new();
            for k in 0..4 {
                if sw.weights[k] > 0.0 {
                    *blended.entry(sw.joints[k]).or_insert(0.0) += sw.weights[k] * (1.0 - alpha);
                }
            }
            for (j, w_sum) in avg {
                *blended.entry(j).or_insert(0.0) += (w_sum * inv_n) * alpha;
            }
            let pairs: Vec<(u16, f32)> = blended.into_iter().collect();
            if let Some(packed) = pack_normalized_skin_weights(&pairs, cap) {
                next_map.insert(vi, packed);
            }
        }
        cur = next_map;
    }

    let mut next = mesh.clone();
    next.skin_weights = cur;
    Ok(next)
}

/// Mirrors manual `skin_weights` across the local X=0 plane (`left_to_right`: `+X -> -X`, else `-X -> +X`),
/// remapping Left/Right bone joint indices via [`crate::character::find_mirror_bone`] (`RV-04`).
pub fn mirror_vertex_weights_x(
    mesh: &PolyMesh,
    rig: &crate::character::CharacterRig,
    left_to_right: bool,
    max_influences: usize,
) -> Result<PolyMesh, CoreError> {
    if mesh.skin_weights.is_empty() || mesh.vertices.is_empty() {
        return Ok(mesh.clone());
    }
    let cap = max_influences.clamp(1, 4);
    let tol = super::symmetry::symmetry_tolerance_from_vertices(&mesh.vertices);

    // Build joint-index mirror lookup from rig bone names.
    let mut joint_mirror: Vec<u16> = Vec::with_capacity(rig.bones.len());
    for (idx, bone) in rig.bones.iter().enumerate() {
        let Ok(j) = u16::try_from(idx) else {
            break;
        };
        let mapped = crate::character::find_mirror_bone(rig, bone.id)
            .and_then(|mb| rig.bones.iter().position(|b| b.id == mb))
            .and_then(|m_idx| u16::try_from(m_idx).ok())
            .unwrap_or(j);
        joint_mirror.push(mapped);
    }

    let mut next = mesh.clone();
    let eps = tol.max(1e-4);
    for (&vi, sw) in &mesh.skin_weights {
        let Some(&pos) = mesh.vertices.get(vi) else {
            continue;
        };
        let is_source_side = if left_to_right {
            pos.x > eps
        } else {
            pos.x < -eps
        };
        if !is_source_side {
            continue;
        }
        if let Some(mirror_vi) =
            super::symmetry::find_mirror_x_vertex_in_slice(&mesh.vertices, vi, tol)
        {
            let pairs: Vec<(u16, f32)> = (0..4)
                .filter_map(|k| {
                    let w = sw.weights[k];
                    if w <= 0.0 {
                        return None;
                    }
                    let mj = joint_mirror
                        .get(usize::from(sw.joints[k]))
                        .copied()
                        .unwrap_or(sw.joints[k]);
                    Some((mj, w))
                })
                .collect();
            if let Some(packed) = pack_normalized_skin_weights(&pairs, cap) {
                next.skin_weights.insert(mirror_vi, packed);
            }
        }
    }
    Ok(next)
}

/// Adds (accumulates) a position delta onto a named morph target
/// (blend shape), creating the target if missing. Deltas compose with the
/// base vertex positions at export. Survives index-stable edits; cleared by
/// bevel/subdivide/decimate.
pub fn add_morph_delta(
    mesh: &PolyMesh,
    name: &str,
    vertex_ids: &[usize],
    delta: Vec3,
) -> Result<PolyMesh, CoreError> {
    if name.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if !delta.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    if vertex_ids.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let unique_verts: BTreeSet<usize> = vertex_ids.iter().copied().collect();
    if unique_verts.iter().any(|vi| *vi >= mesh.vertices.len()) {
        return Err(CoreError::OutOfBounds);
    }
    let mut next = mesh.clone();
    let target = match next.morphs.iter_mut().find(|m| m.name == name) {
        Some(t) => t,
        None => {
            let idx = next.morphs.len();
            next.morphs.push(MorphTarget {
                name: name.to_string(),
                deltas: BTreeMap::new(),
                normal_deltas: BTreeMap::new(),
                default_weight: 0.0,
            });
            &mut next.morphs[idx]
        }
    };
    for vi in unique_verts {
        let entry = target.deltas.entry(vi).or_insert(Vec3::ZERO);
        *entry += delta;
        if entry.length_squared() < 1e-12 {
            target.deltas.remove(&vi);
        }
    }
    next.morphs.retain(|m| !m.deltas.is_empty());
    Ok(next)
}

/// Clears morph targets: all of them when `name` is `None`, otherwise only
/// the named target (missing names are a no-op success).
pub fn clear_morphs(mesh: &PolyMesh, name: Option<&str>) -> Result<PolyMesh, CoreError> {
    let mut next = mesh.clone();
    match name {
        None => next.morphs.clear(),
        Some(n) => next.morphs.retain(|m| m.name != n),
    }
    Ok(next)
}

/// Updates multiple vertex positions in one atomic operation.
pub fn set_vertices_batch(
    mesh: &PolyMesh,
    updates: &[(usize, Vec3)],
) -> Result<PolyMesh, CoreError> {
    if updates.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let vlen = mesh.vertices.len();
    for &(vid, pos) in updates {
        if vid >= vlen || !pos.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
    }
    let mut out = mesh.clone();
    for &(vid, pos) in updates {
        out.vertices[vid] = pos;
    }
    Ok(out)
}

/// Assigns `material` to one or more faces on `mesh`.
pub fn set_face_materials(
    mesh: &PolyMesh,
    face_ids: &[FaceId],
    material: PaletteIndex,
) -> Result<PolyMesh, CoreError> {
    if face_ids.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let flen = mesh.faces.len();
    for &fid in face_ids {
        if fid.0 >= flen {
            return Err(CoreError::OutOfBounds);
        }
    }
    let mut out = mesh.clone();
    for &fid in face_ids {
        out.faces[fid.0].material = material;
    }
    Ok(out)
}

/// Default symmetry-plane vertex welding epsilon used by [`mirror_mesh`] (`#18`).
pub const DEFAULT_MIRROR_MERGE_THRESHOLD: f32 = 1e-4;

/// Mirrors `mesh` across `axis` (`0=X`, `1=Y`, `2=Z`), flipping mirrored face winding so normals
/// remain outward. When `merge_original` is true, merges the mirrored copy with the original mesh,
/// welding symmetry-plane vertices within [`DEFAULT_MIRROR_MERGE_THRESHOLD`] and removing duplicate
/// internal coplanar faces lying on the symmetry plane (`#18`).
pub fn mirror_mesh(mesh: &PolyMesh, axis: u8, merge_original: bool) -> Result<PolyMesh, CoreError> {
    mirror_mesh_with_options(
        mesh,
        axis,
        merge_original,
        DEFAULT_MIRROR_MERGE_THRESHOLD,
        true,
        true,
    )
}

/// Mirrors `mesh` across `axis` (`0=X`, `1=Y`, `2=Z`) with explicit seam-welding and internal
/// coplanar symmetry-plane face removal controls (`#18`).
pub fn mirror_mesh_with_options(
    mesh: &PolyMesh,
    axis: u8,
    merge_original: bool,
    merge_threshold: f32,
    weld_seam: bool,
    remove_internal_faces: bool,
) -> Result<PolyMesh, CoreError> {
    if axis > 2 || mesh.vertices.is_empty() || !merge_threshold.is_finite() || merge_threshold < 0.0
    {
        return Err(CoreError::OutOfBounds);
    }
    let axis_idx = usize::from(axis);
    let flip = |v: Vec3| -> Vec3 {
        match axis {
            0 => Vec3::new(-v.x, v.y, v.z),
            1 => Vec3::new(v.x, -v.y, v.z),
            _ => Vec3::new(v.x, v.y, -v.z),
        }
    };
    let mut out = mesh.clone();
    out.skin_weights.clear();
    out.morphs.clear();
    if !merge_original {
        for v in &mut out.vertices {
            *v = flip(*v);
        }
        for f in &mut out.faces {
            f.vertices.reverse();
            f.uvs.reverse();
        }
        return Ok(out);
    }

    let orig_verts = out.vertices.clone();
    let orig_faces = out.faces.clone();
    let on_plane: Vec<bool> = orig_verts
        .iter()
        .map(|v| v[axis_idx].abs() <= merge_threshold)
        .collect();

    let face_on_plane: Vec<bool> = orig_faces
        .iter()
        .map(|f| {
            !f.vertices.is_empty()
                && f.vertices
                    .iter()
                    .all(|&vi| on_plane.get(vi).copied().unwrap_or(false))
        })
        .collect();
    // Only cull symmetry-plane interior faces if there is non-plane geometry to preserve
    // (mirroring a pure 2D sheet lying entirely on the plane should not delete the entire mesh).
    let cull_plane_faces = remove_internal_faces && face_on_plane.iter().any(|&on| !on);

    if weld_seam {
        for (i, v) in out.vertices.iter_mut().enumerate() {
            if on_plane[i] {
                v[axis_idx] = 0.0;
            }
        }
    }

    let mut mirrored_vid = vec![0usize; orig_verts.len()];
    for (i, &v) in orig_verts.iter().enumerate() {
        if weld_seam && on_plane[i] {
            mirrored_vid[i] = i;
        } else {
            let new_idx = out.vertices.len();
            out.vertices.push(flip(v));
            mirrored_vid[i] = new_idx;
        }
    }

    out.faces.clear();
    for (fi, f) in orig_faces.iter().enumerate() {
        if cull_plane_faces && face_on_plane[fi] {
            continue;
        }
        out.faces.push(f.clone());
    }
    for (fi, f) in orig_faces.into_iter().enumerate() {
        if cull_plane_faces && face_on_plane[fi] {
            continue;
        }
        let mut mf = f;
        for vi in &mut mf.vertices {
            *vi = mirrored_vid[*vi];
        }
        mf.vertices.reverse();
        mf.uvs.reverse();
        out.faces.push(mf);
    }

    // Compact any vertices that became unreferenced after culling symmetry-plane interior faces.
    if cull_plane_faces {
        let mut used = vec![false; out.vertices.len()];
        for f in &out.faces {
            for &vi in &f.vertices {
                if let Some(flag) = used.get_mut(vi) {
                    *flag = true;
                }
            }
        }
        if used.iter().any(|&u| !u) {
            let mut remap = vec![0usize; out.vertices.len()];
            let mut compact_verts = Vec::with_capacity(out.vertices.len());
            for (old_idx, v) in out.vertices.into_iter().enumerate() {
                if used[old_idx] {
                    remap[old_idx] = compact_verts.len();
                    compact_verts.push(v);
                }
            }
            for f in &mut out.faces {
                for vi in &mut f.vertices {
                    *vi = remap[*vi];
                }
            }
            out.vertices = compact_verts;
        }
    }

    Ok(out)
}

/// Linearly tapers perpendicular axes of `mesh` along `axis` (`0=X`, `1=Y`, `2=Z`)
/// from `start_scale` (at min) to `end_scale` (at max).
pub fn taper_mesh(
    mesh: &PolyMesh,
    axis: u8,
    start_scale: f32,
    end_scale: f32,
) -> Result<PolyMesh, CoreError> {
    if axis > 2
        || mesh.vertices.is_empty()
        || !start_scale.is_finite()
        || !end_scale.is_finite()
        || start_scale <= 0.0
        || end_scale <= 0.0
    {
        return Err(CoreError::OutOfBounds);
    }
    let (min_b, max_b) = mesh.bounds();
    let center = (min_b + max_b) * 0.5;
    let a = usize::from(axis);
    let span = (max_b[a] - min_b[a]).max(1e-5);
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        let t = ((v[a] - min_b[a]) / span).clamp(0.0, 1.0);
        let s = start_scale + (end_scale - start_scale) * t;
        for k in 0..3 {
            if k != a {
                v[k] = center[k] + (v[k] - center[k]) * s;
            }
        }
    }
    Ok(out)
}

/// Smoothly bends `mesh` along `bend_axis` (`0=X`, `1=Y`, `2=Z`) curving toward `curve_axis`
/// by total angle `angle_rad` around the mesh center.
pub fn bend_mesh(
    mesh: &PolyMesh,
    bend_axis: u8,
    curve_axis: u8,
    angle_rad: f32,
) -> Result<PolyMesh, CoreError> {
    if bend_axis > 2
        || curve_axis > 2
        || bend_axis == curve_axis
        || mesh.vertices.is_empty()
        || !angle_rad.is_finite()
    {
        return Err(CoreError::OutOfBounds);
    }
    if angle_rad.abs() < 1e-5 {
        return Ok(mesh.clone());
    }
    let (min_b, max_b) = mesh.bounds();
    let center = (min_b + max_b) * 0.5;
    let ba = usize::from(bend_axis);
    let ca = usize::from(curve_axis);
    let span = (max_b[ba] - min_b[ba]).max(1e-5);
    let radius = span / angle_rad;
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        let local_b = v[ba] - center[ba];
        let local_c = v[ca] - center[ca];
        let theta = (local_b / span) * angle_rad;
        let r = radius - local_c;
        v[ba] = center[ba] + r * theta.sin();
        v[ca] = center[ca] + radius - r * theta.cos();
    }
    Ok(out)
}

/// Shifts all vertices by `-origin_local` so the mesh's local origin moves to `origin_local`.
pub fn set_mesh_origin(mesh: &PolyMesh, origin_local: Vec3) -> Result<PolyMesh, CoreError> {
    if !origin_local.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        *v -= origin_local;
    }
    Ok(out)
}

/// Projects explicit per-corner UVs onto every face of `mesh` using `mode`.
pub fn project_uvs(mesh: &PolyMesh, mode: texture::UvProjection) -> Result<PolyMesh, CoreError> {
    use texture::{box_atlas_uv, UvProjection};
    if mesh.vertices.is_empty() || mesh.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let (min_b, max_b) = mesh.bounds();
    let ext = (max_b - min_b).max(Vec3::splat(1e-4));
    let center = (min_b + max_b) * 0.5;
    let mut out = mesh.clone();

    for face in &mut out.faces {
        if face.vertices.len() < 3 {
            continue;
        }
        let p0 = mesh
            .vertices
            .get(face.vertices[0])
            .copied()
            .unwrap_or_default();
        let p1 = mesh
            .vertices
            .get(face.vertices[1])
            .copied()
            .unwrap_or_default();
        let p2 = mesh
            .vertices
            .get(face.vertices[2])
            .copied()
            .unwrap_or_default();
        let normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();

        let mut uvs = Vec::with_capacity(face.vertices.len());
        for &vi in &face.vertices {
            let p = mesh.vertices.get(vi).copied().unwrap_or_default();
            let uv = match mode {
                UvProjection::Box => box_atlas_uv(p, normal, min_b, max_b),
                UvProjection::PlanarX => [
                    ((p.z - min_b.z) / ext.z).clamp(0.0, 1.0),
                    (1.0 - (p.y - min_b.y) / ext.y).clamp(0.0, 1.0),
                ],
                UvProjection::PlanarY => [
                    ((p.x - min_b.x) / ext.x).clamp(0.0, 1.0),
                    (1.0 - (p.z - min_b.z) / ext.z).clamp(0.0, 1.0),
                ],
                UvProjection::PlanarZ => [
                    ((p.x - min_b.x) / ext.x).clamp(0.0, 1.0),
                    ((p.y - min_b.y) / ext.y).clamp(0.0, 1.0),
                ],
                UvProjection::CylindricalY => {
                    let rel = p - center;
                    let u = (rel.x.atan2(rel.z) / std::f32::consts::TAU + 0.5).clamp(0.0, 1.0);
                    let v = ((p.y - min_b.y) / ext.y).clamp(0.0, 1.0);
                    [u, v]
                }
                UvProjection::Spherical => {
                    let dir = (p - center).normalize_or_zero();
                    let u = (dir.x.atan2(dir.z) / std::f32::consts::TAU + 0.5).clamp(0.0, 1.0);
                    let v = (1.0 - dir.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI)
                        .clamp(0.0, 1.0);
                    [u, v]
                }
            };
            uvs.push(uv);
        }
        if matches!(mode, UvProjection::CylindricalY | UvProjection::Spherical) {
            let (mut min_u, mut max_u) = (f32::INFINITY, f32::NEG_INFINITY);
            for uv in &uvs {
                min_u = min_u.min(uv[0]);
                max_u = max_u.max(uv[0]);
            }
            if max_u - min_u > 0.5 {
                for uv in &mut uvs {
                    if uv[0] < 0.5 {
                        uv[0] += 1.0;
                    }
                }
            }
        }
        face.uvs = uvs;
    }
    Ok(out)
}

/// Bakes a node's local `Transform` (`translation`, `rotation`, `scale`) directly into the mesh
/// vertices so the node's transform can be reset to identity (standard "Apply Transform").
pub fn apply_transform(
    mesh: &PolyMesh,
    transform: &crate::scene::Transform,
) -> Result<PolyMesh, CoreError> {
    if !transform.translation.is_finite()
        || !transform.rotation.is_finite()
        || !transform.scale.is_finite()
    {
        return Err(CoreError::OutOfBounds);
    }
    let mat = glam::Mat4::from_scale_rotation_translation(
        transform.scale,
        transform.rotation,
        transform.translation,
    );
    let det_neg = mat.determinant() < 0.0;
    let mut out = mesh.clone();
    for v in &mut out.vertices {
        *v = mat.transform_point3(*v);
    }
    if det_neg {
        for f in &mut out.faces {
            f.vertices.reverse();
            f.uvs.reverse();
        }
    }
    Ok(out)
}

/// Options for normalizing an imported `.obj`/`.glb` mesh into Tessel's right-handed `+Y`-up space (`D3a`).
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct MeshImportNormalizeOptions {
    /// Optional target Y height in meters; uniformly scales the mesh to match.
    pub target_height: Option<f32>,
    /// Optional pivot alignment (`Bottom` = center XZ + base at Y=0, `Center` = center XYZ, `Top` = center XZ + top at Y=0).
    pub center_pivot: Option<crate::mesh::PrimitiveAnchor>,
    /// When `true`, detects Z-up imported geometry (Z extent > 1.5× Y extent) and rotates `-90°` around `+X` to `+Y` up.
    pub auto_up_axis: bool,
}

/// Diagnostic summary returned by [`normalize_imported_mesh`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshNormalizeReport {
    pub rotated_z_to_y: bool,
    pub applied_scale: f32,
    pub pivot_shift: [f32; 3],
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

/// Normalizes an imported `PolyMesh` in-place (optional Z-up -> Y-up conversion, uniform
/// `target_height` scaling, and `center_pivot` grounding/centering) (`D3a`).
pub fn normalize_imported_mesh(
    mesh: &mut PolyMesh,
    opts: &MeshImportNormalizeOptions,
) -> Result<MeshNormalizeReport, CoreError> {
    if let Some(h) = opts.target_height {
        if !h.is_finite() || h <= 1e-4 {
            return Err(CoreError::OutOfBounds);
        }
    }
    if mesh.vertices.is_empty() {
        return Ok(MeshNormalizeReport {
            rotated_z_to_y: false,
            applied_scale: 1.0,
            pivot_shift: [0.0, 0.0, 0.0],
            bounds_min: [0.0, 0.0, 0.0],
            bounds_max: [0.0, 0.0, 0.0],
        });
    }

    let mut rotated_z_to_y = false;
    if opts.auto_up_axis {
        let (mn, mx) = mesh.bounds();
        let ext = mx - mn;
        if ext.z > 1e-4 && ext.z > ext.y * 1.5 {
            // Rotate -90 deg around +X: (x, y, z) -> (x, z, -y) (det = +1, preserves CCW winding)
            let rot_vec = |v: Vec3| Vec3::new(v.x, v.z, -v.y);
            for v in &mut mesh.vertices {
                *v = rot_vec(*v);
            }
            for morph in &mut mesh.morphs {
                for delta in morph.deltas.values_mut() {
                    *delta = rot_vec(*delta);
                }
                for nd in morph.normal_deltas.values_mut() {
                    *nd = rot_vec(*nd);
                }
            }
            for n in mesh.proxy_normals.values_mut() {
                *n = rot_vec(*n).normalize_or_zero();
            }
            mesh.invalidate_bounds();
            rotated_z_to_y = true;
        }
    }

    let mut applied_scale = 1.0f32;
    if let Some(target_h) = opts.target_height {
        let (mn, mx) = mesh.bounds();
        let cur_h = mx.y - mn.y;
        if cur_h > 1e-6 {
            let s = target_h / cur_h;
            for v in &mut mesh.vertices {
                *v *= s;
            }
            for morph in &mut mesh.morphs {
                for delta in morph.deltas.values_mut() {
                    *delta *= s;
                }
            }
            mesh.invalidate_bounds();
            applied_scale = s;
        }
    }

    let mut pivot_shift = Vec3::ZERO;
    if let Some(anchor) = opts.center_pivot {
        let (mn, mx) = mesh.bounds();
        let cx = (mn.x + mx.x) * 0.5;
        let cz = (mn.z + mx.z) * 0.5;
        let ref_y = match anchor {
            crate::mesh::PrimitiveAnchor::Bottom => mn.y,
            crate::mesh::PrimitiveAnchor::Center => (mn.y + mx.y) * 0.5,
            crate::mesh::PrimitiveAnchor::Top => mx.y,
        };
        pivot_shift = Vec3::new(-cx, -ref_y, -cz);
        for v in &mut mesh.vertices {
            *v += pivot_shift;
        }
    }

    mesh.mark_dirty();
    let (final_min, final_max) = mesh.bounds();
    Ok(MeshNormalizeReport {
        rotated_z_to_y,
        applied_scale,
        pivot_shift: pivot_shift.to_array(),
        bounds_min: final_min.to_array(),
        bounds_max: final_max.to_array(),
    })
}
