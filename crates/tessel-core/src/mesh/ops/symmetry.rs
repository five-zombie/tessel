use std::collections::{BTreeMap, BTreeSet};

use glam::{Quat, Vec3};

use crate::error::CoreError;
use crate::mesh::face::Face;
use crate::mesh::nano::FaceId;
use crate::mesh::poly::PolyMesh;

use super::edit::ProportionalFalloff;

#[inline]
pub fn mirror_x_vec(v: Vec3) -> Vec3 {
    Vec3::new(-v.x, v.y, v.z)
}

/// Reflects a rotation quaternion across the `X = 0` symmetry plane (`UX3`).
/// Under reflection `M = diag(-1, 1, 1)`, an axial rotation vector `(ax, ay, az)` transforms to
/// `(ax, -ay, -az)`, so `M R M` corresponds to `(q.x, -q.y, -q.z, q.w)`.
#[inline]
pub fn mirror_x_quat(q: Quat) -> Quat {
    let reflected = Quat::from_xyzw(q.x, -q.y, -q.z, q.w);
    let len_sq = reflected.length_squared();
    if len_sq.is_finite() && len_sq > 1e-8 {
        reflected.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Adaptive symmetry matching tolerance computed directly from a vertex slice.
pub fn symmetry_tolerance_from_vertices(vertices: &[Vec3]) -> f32 {
    let mut mn = Vec3::splat(f32::INFINITY);
    let mut mx = Vec3::splat(f32::NEG_INFINITY);
    for &p in vertices {
        if p.is_finite() {
            mn = mn.min(p);
            mx = mx.max(p);
        }
    }
    if mn.is_finite() && mx.is_finite() {
        let diag = (mx - mn).length();
        if diag.is_finite() && diag > 1e-6 {
            return (diag * 1e-3).clamp(1e-4, 0.05);
        }
    }
    1e-3
}

/// Finds the X-mirrored counterpart vertex of `vertex_id` in `vertices` within `tol`.
pub fn find_mirror_x_vertex_in_slice(
    vertices: &[Vec3],
    vertex_id: usize,
    tol: f32,
) -> Option<usize> {
    let &p = vertices.get(vertex_id)?;
    if !p.is_finite() {
        return None;
    }
    if p.x.abs() <= tol {
        return Some(vertex_id);
    }
    let target = mirror_x_vec(p);
    let tol_sq = tol * tol;
    let mut best: Option<(usize, f32)> = None;
    for (vi, &cand) in vertices.iter().enumerate() {
        if vi == vertex_id || !cand.is_finite() {
            continue;
        }
        let d2 = cand.distance_squared(target);
        if d2 <= tol_sq && best.is_none_or(|(_, bd2)| d2 < bd2) {
            best = Some((vi, d2));
        }
    }
    best.map(|(vi, _)| vi)
}

/// Adaptive symmetry matching tolerance derived from mesh bounding-box diagonal.
pub fn symmetry_tolerance(mesh: &PolyMesh) -> f32 {
    let (mn, mx) = mesh.bounds();
    let diag = (mx - mn).length();
    if diag.is_finite() && diag > 1e-6 {
        (diag * 1e-3).clamp(1e-4, 0.05)
    } else {
        1e-3
    }
}

/// Finds the X-mirrored counterpart vertex of `vertex_id` in `mesh` (returns `Some(vertex_id)`
/// when the vertex lies on the `x = 0` symmetry plane within tolerance).
pub fn find_mirror_x_vertex(mesh: &PolyMesh, vertex_id: usize) -> Option<usize> {
    find_mirror_x_vertex_in_slice(&mesh.vertices, vertex_id, symmetry_tolerance(mesh))
}

use super::topology::face_centroid_and_normal;

/// Finds the X-mirrored counterpart face of `face_id` in `mesh` (returns `Some(face_id)` when
/// the face straddles the `x = 0` symmetry plane).
pub fn find_mirror_x_face(mesh: &PolyMesh, face_id: FaceId) -> Option<FaceId> {
    let face = mesh.faces.get(face_id.0)?;
    let (c, nrm) = face_centroid_and_normal(mesh, face_id.0)?;
    let tol = symmetry_tolerance(mesh);
    if c.x.abs() <= tol && nrm.x.abs() <= 0.15 {
        return Some(face_id);
    }
    let target_c = mirror_x_vec(c);
    let target_n = mirror_x_vec(nrm);
    let tol_sq = (tol * 2.0) * (tol * 2.0);
    let mut best: Option<(usize, f32)> = None;
    for fi in 0..mesh.faces.len() {
        if fi == face_id.0 || mesh.faces[fi].vertices.len() != face.vertices.len() {
            continue;
        }
        let Some((fc, fnrm)) = face_centroid_and_normal(mesh, fi) else {
            continue;
        };
        let d2 = fc.distance_squared(target_c);
        if d2 <= tol_sq {
            let normal_ok = nrm.length_squared() < 1e-6
                || fnrm.length_squared() < 1e-6
                || fnrm.dot(target_n) >= 0.85;
            if normal_ok && best.is_none_or(|(_, bd2)| d2 < bd2) {
                best = Some((fi, d2));
            }
        }
    }
    best.map(|(fi, _)| FaceId(fi))
}

/// Deduplicates `face_ids` and, when `mirror_x` is `true`, appends each face's X-mirrored
/// counterpart (without duplicating faces already in the set or straddling `x = 0`).
pub fn expand_faces_mirror_x(
    mesh: &PolyMesh,
    face_ids: &[FaceId],
    mirror_x: bool,
) -> Result<Vec<FaceId>, CoreError> {
    if face_ids.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    let mut out: Vec<FaceId> = Vec::with_capacity(face_ids.len() * if mirror_x { 2 } else { 1 });
    for &fid in face_ids {
        if fid.0 >= mesh.faces.len() {
            return Err(CoreError::OutOfBounds);
        }
        if seen.insert(fid.0) {
            out.push(fid);
        }
    }
    if mirror_x {
        let primary_count = out.len();
        for idx in 0..primary_count {
            let fid = out[idx];
            if let Some(mir) = find_mirror_x_face(mesh, fid) {
                if seen.insert(mir.0) {
                    out.push(mir);
                }
            }
        }
    }
    Ok(out)
}

/// Region-aware face extrusion supporting single or multiple faces and optional live X-symmetry
/// (`mirror_x: true`) (`D2a`).
///
/// Adjacent extruded faces (for example left & right mirrored faces meeting along `x = 0`) share
/// extruded seam vertices and suppress duplicate internal walls, preserving manifold topology.
pub fn extrude_faces_with_mirror_x(
    mesh: &PolyMesh,
    face_ids: &[FaceId],
    distance: f32,
    mirror_x: bool,
) -> Result<(PolyMesh, Vec<FaceId>), CoreError> {
    if !distance.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let expanded = expand_faces_mirror_x(mesh, face_ids, mirror_x)?;
    for &fid in &expanded {
        let f = mesh.faces.get(fid.0).ok_or(CoreError::OutOfBounds)?;
        if f.vertices.len() < 3 || f.vertices.iter().any(|&vi| vi >= mesh.vertices.len()) {
            return Err(CoreError::OutOfBounds);
        }
    }

    // Track directed edges belonging to extruded faces so interior shared edges do not emit walls.
    let mut directed_edges: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut vert_normal_accum: BTreeMap<usize, Vec3> = BTreeMap::new();
    let mut face_normals: BTreeMap<usize, Vec3> = BTreeMap::new();

    for &fid in &expanded {
        let face = &mesh.faces[fid.0];
        let (_, fnrm) = face_centroid_and_normal(mesh, fid.0).ok_or(CoreError::OutOfBounds)?;
        face_normals.insert(fid.0, fnrm);
        let n = face.vertices.len();
        for i in 0..n {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % n];
            directed_edges.insert((a, b));
            *vert_normal_accum.entry(a).or_insert(Vec3::ZERO) += fnrm;
        }
    }

    let tol = symmetry_tolerance(mesh);
    let mut next = mesh.clone();

    // Allocate one new extruded vertex per unique vertex touched by `expanded`.
    let mut old_to_new: BTreeMap<usize, usize> = BTreeMap::new();
    for (&vi, &acc_n) in &vert_normal_accum {
        let mut dir = acc_n.normalize_or_zero();
        if mirror_x && next.vertices[vi].x.abs() <= tol {
            // Keep center-seam vertices strictly pinned on the x = 0 symmetry plane.
            dir.x = 0.0;
            dir = dir.normalize_or_zero();
        }
        let new_idx = next.vertices.len();
        next.vertices.push(next.vertices[vi] + dir * distance);
        old_to_new.insert(vi, new_idx);
    }

    // Replace each extruded cap face in-place and emit side quads only on region boundary edges.
    let mesh_has_uvs = super::topology::mesh_has_any_uvs(mesh);
    let default_uv_scale = if mesh_has_uvs {
        super::topology::average_mesh_uv_scale(mesh)
    } else {
        0.25
    };
    let mut side_quads: Vec<Face> = Vec::new();
    for &fid in &expanded {
        let orig_face = mesh.faces[fid.0].clone();
        let face_scale = if mesh_has_uvs {
            super::topology::compute_face_uv_scale(mesh, &orig_face).unwrap_or(default_uv_scale)
        } else {
            default_uv_scale
        };
        let mat = orig_face.material;
        let orig_uvs = orig_face.uvs;
        let old_verts = orig_face.vertices;
        let n = old_verts.len();
        let new_verts: Vec<usize> = old_verts.iter().map(|vi| old_to_new[vi]).collect();
        let mut cap_face = Face::new(new_verts.clone(), mat);
        if orig_uvs.len() == n {
            cap_face.uvs = orig_uvs;
        } else if mesh_has_uvs {
            let cap_pts: Vec<Vec3> = new_verts.iter().map(|&vi| next.vertices[vi]).collect();
            cap_face.uvs = super::topology::project_polygon_planar_uvs(
                &cap_pts,
                face_normals.get(&fid.0).copied().unwrap_or(Vec3::ZERO),
                face_scale,
            );
        }
        next.faces[fid.0] = cap_face;

        for i in 0..n {
            let j = (i + 1) % n;
            let a = old_verts[i];
            let b = old_verts[j];
            if directed_edges.contains(&(b, a)) {
                // Interior shared edge between two simultaneously extruded faces: no internal wall.
                continue;
            }
            let mut side = Face::new(vec![a, b, new_verts[j], new_verts[i]], mat);
            if mesh_has_uvs {
                let pts = [
                    next.vertices[a],
                    next.vertices[b],
                    next.vertices[new_verts[j]],
                    next.vertices[new_verts[i]],
                ];
                side.uvs =
                    super::topology::project_polygon_planar_uvs(&pts, Vec3::ZERO, face_scale);
            }
            side_quads.push(side);
        }
    }
    next.faces.extend(side_quads);
    next.invalidate_bounds();
    Ok((next, expanded))
}

/// Insets one or more faces toward their centroids with optional live X-symmetry (`mirror_x: true`) (`D2a`).
pub fn inset_faces_with_mirror_x(
    mesh: &PolyMesh,
    face_ids: &[FaceId],
    factor: f32,
    mirror_x: bool,
) -> Result<(PolyMesh, Vec<FaceId>), CoreError> {
    if !factor.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let expanded = expand_faces_mirror_x(mesh, face_ids, mirror_x)?;
    let t = factor.clamp(0.05, 0.9);
    let mesh_has_uvs = super::topology::mesh_has_any_uvs(mesh);
    let default_uv_scale = if mesh_has_uvs {
        super::topology::average_mesh_uv_scale(mesh)
    } else {
        0.25
    };
    let mut next = mesh.clone();

    for &fid in &expanded {
        let face = next.faces.get(fid.0).ok_or(CoreError::OutOfBounds)?.clone();
        let n = face.vertices.len();
        if n < 3 {
            return Err(CoreError::OutOfBounds);
        }
        let face_scale = if mesh_has_uvs {
            super::topology::compute_face_uv_scale(&next, &face).unwrap_or(default_uv_scale)
        } else {
            default_uv_scale
        };
        let mut centroid = Vec3::ZERO;
        for &vi in &face.vertices {
            centroid += *next.vertices.get(vi).ok_or(CoreError::OutOfBounds)?;
        }
        centroid /= n as f32;

        let mut new_verts = Vec::with_capacity(n);
        let mut old_pts = Vec::with_capacity(n);
        let mut new_pts = Vec::with_capacity(n);
        for &vi in &face.vertices {
            let p = next.vertices[vi];
            let inset_p = p.lerp(centroid, t);
            let idx = next.vertices.len();
            next.vertices.push(inset_p);
            new_verts.push(idx);
            old_pts.push(p);
            new_pts.push(inset_p);
        }
        let (cap_uvs, ring_uvs) = if mesh_has_uvs {
            let base_uvs = if face.uvs.len() == n {
                face.uvs.clone()
            } else {
                super::topology::project_polygon_planar_uvs(&old_pts, Vec3::ZERO, face_scale)
            };
            let (c, r) =
                super::topology::inset_face_uvs(&base_uvs, t, &new_pts, &old_pts, face_scale);
            (Some(c), Some(r))
        } else {
            (None, None)
        };
        let mut cap_face = Face::new(new_verts.clone(), face.material);
        if let Some(uvs) = cap_uvs {
            cap_face.uvs = uvs;
        }
        next.faces[fid.0] = cap_face;
        for i in 0..n {
            let j = (i + 1) % n;
            let mut ring = Face::new(
                vec![
                    face.vertices[i],
                    face.vertices[j],
                    new_verts[j],
                    new_verts[i],
                ],
                face.material,
            );
            if let Some(ref rings) = ring_uvs {
                ring.uvs = rings[i].clone();
            }
            next.faces.push(ring);
        }
    }
    next.invalidate_bounds();
    Ok((next, expanded))
}

/// Computes updated vertex positions for moving `vertex_ids` by `delta` with optional
/// proportional editing (`falloff_radius`, `falloff_type`) and live X-symmetry (`mirror_x`) (`UX3`).
///
/// Operates directly on `&[Vec3]` without cloning mesh textures/maps so 60fps interactive gizmo
/// drag previews share exact bit-for-bit math with [`move_mesh_vertices_symmetric`].
/// Returns `(updated_vertices, affected_vertex_count, effective_handle_vertex_ids)`.
pub fn compute_moved_vertices_symmetric(
    base_vertices: &[Vec3],
    vertex_ids: &[usize],
    delta: Vec3,
    falloff_radius: Option<f32>,
    falloff_type: ProportionalFalloff,
    mirror_x: bool,
) -> Result<(Vec<Vec3>, usize, Vec<usize>), CoreError> {
    if !delta.is_finite() || vertex_ids.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if let Some(r) = falloff_radius {
        if !r.is_finite() || r <= 0.0 {
            return Err(CoreError::OutOfBounds);
        }
    }
    let selected: BTreeSet<usize> = vertex_ids.iter().copied().collect();
    if selected.iter().any(|&vi| vi >= base_vertices.len()) {
        return Err(CoreError::OutOfBounds);
    }

    if !mirror_x {
        let mut next = base_vertices.to_vec();
        for &vi in &selected {
            next[vi] += delta;
        }
        let mut affected = selected.len();
        if let Some(radius) = falloff_radius {
            let radius_sq = radius * radius;
            let handles: Vec<Vec3> = selected.iter().map(|&vi| base_vertices[vi]).collect();
            for (vi, &orig_pos) in base_vertices.iter().enumerate() {
                if selected.contains(&vi) || !orig_pos.is_finite() {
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
                        next[vi] += delta * w;
                        affected += 1;
                    }
                }
            }
        }
        return Ok((next, affected, selected.into_iter().collect()));
    }

    let tol = symmetry_tolerance_from_vertices(base_vertices);
    let mirror_delta = mirror_x_vec(delta);
    let center_delta = Vec3::new(0.0, delta.y, delta.z);

    let mut handle_deltas: BTreeMap<usize, Vec3> = BTreeMap::new();
    let mut primary_handle_positions: Vec<Vec3> = Vec::new();
    let mut mirror_handle_positions: Vec<Vec3> = Vec::new();

    for &vi in &selected {
        let p = base_vertices[vi];
        if !p.is_finite() {
            continue;
        }
        if p.x.abs() <= tol {
            handle_deltas.insert(vi, center_delta);
            primary_handle_positions.push(p);
            mirror_handle_positions.push(p);
            continue;
        }
        let mirror_vi = find_mirror_x_vertex_in_slice(base_vertices, vi, tol);
        let mirror_also_selected = mirror_vi.is_some_and(|m| m != vi && selected.contains(&m));
        if mirror_also_selected {
            if p.x >= 0.0 {
                handle_deltas.insert(vi, delta);
                primary_handle_positions.push(p);
            } else {
                handle_deltas.insert(vi, mirror_delta);
                mirror_handle_positions.push(p);
            }
        } else {
            handle_deltas.insert(vi, delta);
            primary_handle_positions.push(p);
            if let Some(mi) = mirror_vi {
                if mi != vi {
                    handle_deltas.entry(mi).or_insert(mirror_delta);
                    mirror_handle_positions.push(base_vertices[mi]);
                }
            } else {
                mirror_handle_positions.push(mirror_x_vec(p));
            }
        }
    }

    let mut next = base_vertices.to_vec();
    for (&vi, &d) in &handle_deltas {
        next[vi] += d;
    }
    let mut affected = handle_deltas.len();

    if let Some(radius) = falloff_radius {
        let radius_sq = radius * radius;
        for (vi, &orig_pos) in base_vertices.iter().enumerate() {
            if handle_deltas.contains_key(&vi) || !orig_pos.is_finite() {
                continue;
            }
            let min_d2_primary = primary_handle_positions
                .iter()
                .map(|&hp| orig_pos.distance_squared(hp))
                .fold(f32::INFINITY, f32::min);
            let min_d2_mirror = mirror_handle_positions
                .iter()
                .map(|&hp| orig_pos.distance_squared(hp))
                .fold(f32::INFINITY, f32::min);

            let w_p = if min_d2_primary < radius_sq {
                falloff_type.weight((min_d2_primary.sqrt() / radius).clamp(0.0, 1.0))
            } else {
                0.0
            };
            let w_m = if min_d2_mirror < radius_sq {
                falloff_type.weight((min_d2_mirror.sqrt() / radius).clamp(0.0, 1.0))
            } else {
                0.0
            };
            let w_sum = w_p + w_m;
            if w_sum > 1e-6 {
                let w_max = w_p.max(w_m);
                let blended = ((delta * w_p + mirror_delta * w_m) / w_sum) * w_max;
                next[vi] += blended;
                affected += 1;
            }
        }
    }

    let effective_handles: Vec<usize> = handle_deltas.keys().copied().collect();
    Ok((next, affected, effective_handles))
}

/// Moves `vertex_ids` by `delta` with optional proportional editing (`falloff_radius`, `falloff_type`)
/// AND optional live X-symmetry (`mirror_x: true`) (`D2a`).
///
/// Returns `(updated_mesh, affected_vertex_count, effective_handle_vertex_ids)`.
pub fn move_mesh_vertices_symmetric(
    mesh: &PolyMesh,
    vertex_ids: &[usize],
    delta: Vec3,
    falloff_radius: Option<f32>,
    falloff_type: ProportionalFalloff,
    mirror_x: bool,
) -> Result<(PolyMesh, usize, Vec<usize>), CoreError> {
    let (next_verts, affected, handles) = compute_moved_vertices_symmetric(
        &mesh.vertices,
        vertex_ids,
        delta,
        falloff_radius,
        falloff_type,
        mirror_x,
    )?;
    let mut next = mesh.clone();
    next.vertices = next_verts;
    next.invalidate_bounds();
    Ok((next, affected, handles))
}

/// Computes updated vertex positions for rotating and/or scaling `vertex_ids` around `pivot`
/// with optional proportional editing (`falloff_radius`, `falloff_type`) and live X-symmetry (`mirror_x`) (`UX3`).
///
/// Operates directly on `&[Vec3]` for allocation-light 60fps viewport gizmo previews.
/// Returns `(updated_vertices, affected_vertex_count, effective_handle_vertex_ids)`.
#[allow(clippy::too_many_arguments)]
pub fn compute_transformed_vertices_symmetric(
    base_vertices: &[Vec3],
    vertex_ids: &[usize],
    pivot: Vec3,
    rotation: Quat,
    scale: Vec3,
    falloff_radius: Option<f32>,
    falloff_type: ProportionalFalloff,
    mirror_x: bool,
) -> Result<(Vec<Vec3>, usize, Vec<usize>), CoreError> {
    if !pivot.is_finite() || !rotation.is_finite() || !scale.is_finite() || vertex_ids.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if let Some(r) = falloff_radius {
        if !r.is_finite() || r <= 0.0 {
            return Err(CoreError::OutOfBounds);
        }
    }
    let selected: BTreeSet<usize> = vertex_ids.iter().copied().collect();
    if selected.iter().any(|&vi| vi >= base_vertices.len()) {
        return Err(CoreError::OutOfBounds);
    }

    let rot = if rotation.length_squared() > 1e-8 {
        rotation.normalize()
    } else {
        Quat::IDENTITY
    };
    let eval_primary = |p: Vec3, w: f32| -> Vec3 {
        let q = Quat::IDENTITY.slerp(rot, w);
        let s = Vec3::ONE.lerp(scale, w);
        (pivot + q * ((p - pivot) * s)) - p
    };

    if !mirror_x {
        let mut next = base_vertices.to_vec();
        for &vi in &selected {
            let p = base_vertices[vi];
            if p.is_finite() {
                next[vi] = p + eval_primary(p, 1.0);
            }
        }
        let mut affected = selected.len();
        if let Some(radius) = falloff_radius {
            let radius_sq = radius * radius;
            let handles: Vec<Vec3> = selected.iter().map(|&vi| base_vertices[vi]).collect();
            for (vi, &orig_pos) in base_vertices.iter().enumerate() {
                if selected.contains(&vi) || !orig_pos.is_finite() {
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
                        next[vi] = orig_pos + eval_primary(orig_pos, w);
                        affected += 1;
                    }
                }
            }
        }
        return Ok((next, affected, selected.into_iter().collect()));
    }

    let tol = symmetry_tolerance_from_vertices(base_vertices);
    let mirror_pivot = mirror_x_vec(pivot);
    let mirror_rot = mirror_x_quat(rot);
    let eval_mirror = |p: Vec3, w: f32| -> Vec3 {
        let q = Quat::IDENTITY.slerp(mirror_rot, w);
        let s = Vec3::ONE.lerp(scale, w);
        (mirror_pivot + q * ((p - mirror_pivot) * s)) - p
    };
    let eval_center_seam = |p: Vec3, w: f32| -> Vec3 {
        let d_p = eval_primary(p, w);
        let d_m = eval_mirror(p, w);
        let avg = (d_p + d_m) * 0.5;
        Vec3::new(0.0, avg.y, avg.z)
    };

    let mut handle_deltas: BTreeMap<usize, Vec3> = BTreeMap::new();
    let mut primary_handle_positions: Vec<Vec3> = Vec::new();
    let mut mirror_handle_positions: Vec<Vec3> = Vec::new();

    for &vi in &selected {
        let p = base_vertices[vi];
        if !p.is_finite() {
            continue;
        }
        if p.x.abs() <= tol {
            handle_deltas.insert(vi, eval_center_seam(p, 1.0));
            primary_handle_positions.push(p);
            mirror_handle_positions.push(p);
            continue;
        }
        let mirror_vi = find_mirror_x_vertex_in_slice(base_vertices, vi, tol);
        let mirror_also_selected = mirror_vi.is_some_and(|m| m != vi && selected.contains(&m));
        if mirror_also_selected {
            if p.x >= 0.0 {
                handle_deltas.insert(vi, eval_primary(p, 1.0));
                primary_handle_positions.push(p);
            } else {
                handle_deltas.insert(vi, eval_mirror(p, 1.0));
                mirror_handle_positions.push(p);
            }
        } else {
            handle_deltas.insert(vi, eval_primary(p, 1.0));
            primary_handle_positions.push(p);
            if let Some(mi) = mirror_vi {
                if mi != vi {
                    let mp = base_vertices[mi];
                    handle_deltas
                        .entry(mi)
                        .or_insert_with(|| eval_mirror(mp, 1.0));
                    mirror_handle_positions.push(mp);
                }
            } else {
                mirror_handle_positions.push(mirror_x_vec(p));
            }
        }
    }

    let mut next = base_vertices.to_vec();
    for (&vi, &d) in &handle_deltas {
        next[vi] += d;
    }
    let mut affected = handle_deltas.len();

    if let Some(radius) = falloff_radius {
        let radius_sq = radius * radius;
        for (vi, &orig_pos) in base_vertices.iter().enumerate() {
            if handle_deltas.contains_key(&vi) || !orig_pos.is_finite() {
                continue;
            }
            let min_d2_primary = primary_handle_positions
                .iter()
                .map(|&hp| orig_pos.distance_squared(hp))
                .fold(f32::INFINITY, f32::min);
            let min_d2_mirror = mirror_handle_positions
                .iter()
                .map(|&hp| orig_pos.distance_squared(hp))
                .fold(f32::INFINITY, f32::min);

            let w_p = if min_d2_primary < radius_sq {
                falloff_type.weight((min_d2_primary.sqrt() / radius).clamp(0.0, 1.0))
            } else {
                0.0
            };
            let w_m = if min_d2_mirror < radius_sq {
                falloff_type.weight((min_d2_mirror.sqrt() / radius).clamp(0.0, 1.0))
            } else {
                0.0
            };
            let w_sum = w_p + w_m;
            if w_sum > 1e-6 {
                let d_p = if w_p > 1e-6 {
                    eval_primary(orig_pos, w_p)
                } else {
                    Vec3::ZERO
                };
                let d_m = if w_m > 1e-6 {
                    eval_mirror(orig_pos, w_m)
                } else {
                    Vec3::ZERO
                };
                let mut blended = (d_p * w_p + d_m * w_m) / w_sum;
                if orig_pos.x.abs() <= tol {
                    blended.x = 0.0;
                }
                next[vi] += blended;
                affected += 1;
            }
        }
    }

    let effective_handles: Vec<usize> = handle_deltas.keys().copied().collect();
    Ok((next, affected, effective_handles))
}

/// Rotates and/or scales `vertex_ids` around `pivot` on `mesh`, with optional proportional editing
/// and live X-symmetry (`UX3`).
#[allow(clippy::too_many_arguments)]
pub fn transform_mesh_vertices_symmetric(
    mesh: &PolyMesh,
    vertex_ids: &[usize],
    pivot: Vec3,
    rotation: Quat,
    scale: Vec3,
    falloff_radius: Option<f32>,
    falloff_type: ProportionalFalloff,
    mirror_x: bool,
) -> Result<(PolyMesh, usize, Vec<usize>), CoreError> {
    let (next_verts, affected, handles) = compute_transformed_vertices_symmetric(
        &mesh.vertices,
        vertex_ids,
        pivot,
        rotation,
        scale,
        falloff_radius,
        falloff_type,
        mirror_x,
    )?;
    let mut next = mesh.clone();
    next.vertices = next_verts;
    next.invalidate_bounds();
    Ok((next, affected, handles))
}

/// Extracts minimal `(vertex_index, new_position)` deltas between `before` and `after` for
/// atomic `Command::SetMeshVerticesBatch` commits (`UX3`).
pub fn compute_mesh_vertex_updates(before: &[Vec3], after: &[Vec3]) -> Vec<(usize, Vec3)> {
    before
        .iter()
        .zip(after.iter())
        .enumerate()
        .filter_map(|(vi, (&a, &b))| {
            (b.is_finite() && (b - a).length_squared() > 1e-12).then_some((vi, b))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::npr::validate_mesh_topology;
    use crate::mesh::ops::{create_primitive, loop_cut_mesh, LoopCutParams, LoopCutTarget};
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn extrude_face_mirror_x_extrudes_both_left_and_right_sides_symmetrically() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat); // x in [-1, 1]
        let right_face = (0..cube.faces.len())
            .find(|&fi| face_centroid_and_normal(&cube, fi).is_some_and(|(c, _)| c.x > 0.5))
            .map(FaceId)
            .unwrap();

        let (ext, applied) = extrude_faces_with_mirror_x(&cube, &[right_face], 0.5, true).unwrap();
        assert_eq!(applied.len(), 2, "must extrude both +X and -X faces");
        let (mn, mx) = ext.bounds();
        assert!((mx.x - 1.5).abs() < 1e-4);
        assert!((mn.x - (-1.5)).abs() < 1e-4);
        let report = validate_mesh_topology(&ext);
        assert_eq!(report.non_manifold_edges, 0);
    }

    #[test]
    fn extrude_face_mirror_x_on_center_seam_suppresses_internal_wall() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat);
        // Split cube along X = 0 so front face has left (+X) and right (-X) quads sharing center edge
        let cut = loop_cut_mesh(
            &cube,
            &LoopCutParams {
                target: LoopCutTarget::Axis {
                    axis: 0,
                    position: Some(0.0),
                },
                cuts: 1,
                factor: 0.5,
            },
        )
        .unwrap()
        .mesh;

        let front_left = (0..cut.faces.len())
            .find(|&fi| {
                face_centroid_and_normal(&cut, fi).is_some_and(|(c, n)| n.z > 0.9 && c.x > 0.1)
            })
            .map(FaceId)
            .unwrap();

        let (ext, applied) = extrude_faces_with_mirror_x(&cut, &[front_left], 0.4, true).unwrap();
        assert_eq!(applied.len(), 2);
        let report = validate_mesh_topology(&ext);
        assert_eq!(
            report.non_manifold_edges, 0,
            "shared center edge extrusion must produce zero non-manifold edges"
        );
        // 2 front quads share 1 center edge -> 6 boundary edges -> 6 side quads (not 8)
        assert_eq!(ext.faces.len(), cut.faces.len() + 6);
    }

    #[test]
    fn inset_face_mirror_x_insets_both_sides_symmetrically() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat);
        let pos_x_face = (0..cube.faces.len())
            .find(|&fi| face_centroid_and_normal(&cube, fi).is_some_and(|(c, _)| c.x > 0.5))
            .map(FaceId)
            .unwrap();

        let (inset, applied) = inset_faces_with_mirror_x(&cube, &[pos_x_face], 0.3, true).unwrap();
        assert_eq!(applied.len(), 2);
        assert_eq!(inset.faces.len(), cube.faces.len() + 8);
        assert_eq!(validate_mesh_topology(&inset).non_manifold_edges, 0);
    }

    #[test]
    fn move_vertices_mirror_x_mirrors_delta_and_keeps_center_seam_pinned() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat);
        // Cut at x = 0 so we have both center-plane vertices (x=0) and off-center (+1, -1) vertices
        let cut = loop_cut_mesh(
            &cube,
            &LoopCutParams {
                target: LoopCutTarget::Axis {
                    axis: 0,
                    position: Some(0.0),
                },
                cuts: 1,
                factor: 0.5,
            },
        )
        .unwrap()
        .mesh;

        let pos_corner = cut
            .vertices
            .iter()
            .position(|v| v.x > 0.9 && v.y > 1.9 && v.z > 0.9)
            .unwrap();
        let neg_corner = find_mirror_x_vertex(&cut, pos_corner).unwrap();
        assert_ne!(pos_corner, neg_corner);

        let (moved, affected, handles) = move_mesh_vertices_symmetric(
            &cut,
            &[pos_corner],
            Vec3::new(0.25, 0.3, 0.1),
            Some(1.5),
            ProportionalFalloff::Smooth,
            true,
        )
        .unwrap();
        assert_eq!(handles.len(), 2);
        assert!(affected > 2);
        // +X corner moved by (+0.25, +0.3, +0.1); -X mirror moved by (-0.25, +0.3, +0.1)
        assert!((moved.vertices[pos_corner].x - 1.25).abs() < 1e-4);
        assert!((moved.vertices[neg_corner].x - (-1.25)).abs() < 1e-4);
        assert!((moved.vertices[pos_corner].y - moved.vertices[neg_corner].y).abs() < 1e-4);
        assert!((moved.vertices[pos_corner].z - moved.vertices[neg_corner].z).abs() < 1e-4);
        // Center-plane vertices stay pinned on x = 0 even under proportional falloff!
        for (vi, &orig) in cut.vertices.iter().enumerate() {
            if orig.x.abs() < 1e-4 {
                assert!(
                    moved.vertices[vi].x.abs() < 1e-4,
                    "center-plane vertex {vi} drifted to x={}",
                    moved.vertices[vi].x
                );
            }
        }
    }

    #[test]
    fn ux3_transform_vertices_rotate_and_scale_respect_mirror_x_and_proportional_falloff() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat);
        // Find +X face vertices and mirror -X face vertices.
        let pos_x_face = (0..cube.faces.len())
            .find(|&fi| face_centroid_and_normal(&cube, fi).is_some_and(|(c, _)| c.x > 0.5))
            .unwrap();
        let pos_verts = cube.faces[pos_x_face].vertices.clone();
        let pivot =
            pos_verts.iter().map(|&vi| cube.vertices[vi]).sum::<Vec3>() / pos_verts.len() as f32;

        // Scale +X face uniformly by 0.5 with mirror_x = true -> both +X and -X faces shrink symmetrically.
        let (scaled, affected, handles) = transform_mesh_vertices_symmetric(
            &cube,
            &pos_verts,
            pivot,
            Quat::IDENTITY,
            Vec3::splat(0.5),
            None,
            ProportionalFalloff::Smooth,
            true,
        )
        .unwrap();
        assert_eq!(handles.len(), 8);
        assert_eq!(affected, 8);
        for &vi in &pos_verts {
            let mi = find_mirror_x_vertex(&cube, vi).unwrap();
            let sp = scaled.vertices[vi];
            let sm = scaled.vertices[mi];
            assert!((sp.x + sm.x).abs() < 1e-4);
            assert!((sp.y - sm.y).abs() < 1e-4);
            assert!((sp.z - sm.z).abs() < 1e-4);
        }

        // Rotate +X face around +Z by 45 deg with mirror_x = true -> mirror_x_quat reflects rotation cleanly.
        let rot_z = Quat::from_rotation_z(45.0_f32.to_radians());
        let (rotated, _, _) = transform_mesh_vertices_symmetric(
            &cube,
            &pos_verts,
            pivot,
            rot_z,
            Vec3::ONE,
            None,
            ProportionalFalloff::Smooth,
            true,
        )
        .unwrap();
        for &vi in &pos_verts {
            let mi = find_mirror_x_vertex(&cube, vi).unwrap();
            let rp = rotated.vertices[vi];
            let rm = rotated.vertices[mi];
            assert!((rp.x + rm.x).abs() < 1e-4, "rp={rp:?}, rm={rm:?}");
            assert!((rp.y - rm.y).abs() < 1e-4, "rp={rp:?}, rm={rm:?}");
            assert!((rp.z - rm.z).abs() < 1e-4, "rp={rp:?}, rm={rm:?}");
        }
        let updates = compute_mesh_vertex_updates(&cube.vertices, &rotated.vertices);
        assert_eq!(updates.len(), 8);
    }
}
