use std::collections::{BTreeMap, BTreeSet};

use glam::Vec3;

use crate::error::CoreError;
use crate::mesh::face::Face;
use crate::mesh::lowpoly::LowPolyMesh;
use crate::mesh::nano::FaceId;

use super::edit::{move_mesh_vertices_proportional, ProportionalFalloff};

#[inline]
pub fn mirror_x_vec(v: Vec3) -> Vec3 {
    Vec3::new(-v.x, v.y, v.z)
}

/// Adaptive symmetry matching tolerance derived from mesh bounding-box diagonal.
pub fn symmetry_tolerance(mesh: &LowPolyMesh) -> f32 {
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
pub fn find_mirror_x_vertex(mesh: &LowPolyMesh, vertex_id: usize) -> Option<usize> {
    let &p = mesh.vertices.get(vertex_id)?;
    if !p.is_finite() {
        return None;
    }
    let tol = symmetry_tolerance(mesh);
    if p.x.abs() <= tol {
        return Some(vertex_id);
    }
    let target = mirror_x_vec(p);
    let tol_sq = tol * tol;
    let mut best: Option<(usize, f32)> = None;
    for (vi, &cand) in mesh.vertices.iter().enumerate() {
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

fn face_centroid_and_normal(mesh: &LowPolyMesh, fi: usize) -> Option<(Vec3, Vec3)> {
    let f = mesh.faces.get(fi)?;
    let n = f.vertices.len();
    if n < 3 {
        return None;
    }
    let mut c = Vec3::ZERO;
    for &vi in &f.vertices {
        let p = *mesh.vertices.get(vi)?;
        if !p.is_finite() {
            return None;
        }
        c += p;
    }
    c /= n as f32;
    let p0 = *mesh.vertices.get(f.vertices[0])?;
    let mut area = Vec3::ZERO;
    for k in 1..(n - 1) {
        let p1 = *mesh.vertices.get(f.vertices[k])?;
        let p2 = *mesh.vertices.get(f.vertices[k + 1])?;
        area += (p1 - p0).cross(p2 - p0);
    }
    let nrm = area.normalize_or_zero();
    Some((c, nrm))
}

/// Finds the X-mirrored counterpart face of `face_id` in `mesh` (returns `Some(face_id)` when
/// the face straddles the `x = 0` symmetry plane).
pub fn find_mirror_x_face(mesh: &LowPolyMesh, face_id: FaceId) -> Option<FaceId> {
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
    mesh: &LowPolyMesh,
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
    mesh: &LowPolyMesh,
    face_ids: &[FaceId],
    distance: f32,
    mirror_x: bool,
) -> Result<(LowPolyMesh, Vec<FaceId>), CoreError> {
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
    let mut side_quads: Vec<Face> = Vec::new();
    for &fid in &expanded {
        let orig_face = mesh.faces[fid.0].clone();
        let mat = orig_face.material;
        let old_verts = orig_face.vertices;
        let n = old_verts.len();
        let new_verts: Vec<usize> = old_verts.iter().map(|vi| old_to_new[vi]).collect();
        next.faces[fid.0] = Face::new(new_verts.clone(), mat);

        for i in 0..n {
            let j = (i + 1) % n;
            let a = old_verts[i];
            let b = old_verts[j];
            if directed_edges.contains(&(b, a)) {
                // Interior shared edge between two simultaneously extruded faces: no internal wall.
                continue;
            }
            side_quads.push(Face::new(vec![a, b, new_verts[j], new_verts[i]], mat));
        }
    }
    next.faces.extend(side_quads);
    next.invalidate_bounds();
    Ok((next, expanded))
}

/// Insets one or more faces toward their centroids with optional live X-symmetry (`mirror_x: true`) (`D2a`).
pub fn inset_faces_with_mirror_x(
    mesh: &LowPolyMesh,
    face_ids: &[FaceId],
    factor: f32,
    mirror_x: bool,
) -> Result<(LowPolyMesh, Vec<FaceId>), CoreError> {
    if !factor.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let expanded = expand_faces_mirror_x(mesh, face_ids, mirror_x)?;
    let t = factor.clamp(0.05, 0.9);
    let mut next = mesh.clone();

    for &fid in &expanded {
        let face = next.faces.get(fid.0).ok_or(CoreError::OutOfBounds)?.clone();
        let n = face.vertices.len();
        if n < 3 {
            return Err(CoreError::OutOfBounds);
        }
        let mut centroid = Vec3::ZERO;
        for &vi in &face.vertices {
            centroid += *next.vertices.get(vi).ok_or(CoreError::OutOfBounds)?;
        }
        centroid /= n as f32;

        let mut new_verts = Vec::with_capacity(n);
        for &vi in &face.vertices {
            let p = next.vertices[vi];
            let idx = next.vertices.len();
            next.vertices.push(p.lerp(centroid, t));
            new_verts.push(idx);
        }
        next.faces[fid.0] = Face::new(new_verts.clone(), face.material);
        for i in 0..n {
            let j = (i + 1) % n;
            next.faces.push(Face::new(
                vec![
                    face.vertices[i],
                    face.vertices[j],
                    new_verts[j],
                    new_verts[i],
                ],
                face.material,
            ));
        }
    }
    next.invalidate_bounds();
    Ok((next, expanded))
}

/// Moves `vertex_ids` by `delta` with optional proportional editing (`falloff_radius`, `falloff_type`)
/// AND optional live X-symmetry (`mirror_x: true`) (`D2a`).
///
/// Returns `(updated_mesh, affected_vertex_count, effective_handle_vertex_ids)`.
pub fn move_mesh_vertices_symmetric(
    mesh: &LowPolyMesh,
    vertex_ids: &[usize],
    delta: Vec3,
    falloff_radius: Option<f32>,
    falloff_type: ProportionalFalloff,
    mirror_x: bool,
) -> Result<(LowPolyMesh, usize, Vec<usize>), CoreError> {
    if !mirror_x {
        let unique: BTreeSet<usize> = vertex_ids.iter().copied().collect();
        let (next, affected) =
            move_mesh_vertices_proportional(mesh, vertex_ids, delta, falloff_radius, falloff_type)?;
        return Ok((next, affected, unique.into_iter().collect()));
    }

    if !delta.is_finite() || vertex_ids.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if let Some(r) = falloff_radius {
        if !r.is_finite() || r <= 0.0 {
            return Err(CoreError::OutOfBounds);
        }
    }
    let selected: BTreeSet<usize> = vertex_ids.iter().copied().collect();
    if selected.iter().any(|&vi| vi >= mesh.vertices.len()) {
        return Err(CoreError::OutOfBounds);
    }

    let tol = symmetry_tolerance(mesh);
    let mirror_delta = mirror_x_vec(delta);
    let center_delta = Vec3::new(0.0, delta.y, delta.z);

    // Assign each handle vertex its exact symmetric delta once.
    let mut handle_deltas: BTreeMap<usize, Vec3> = BTreeMap::new();
    let mut primary_handle_positions: Vec<Vec3> = Vec::new();
    let mut mirror_handle_positions: Vec<Vec3> = Vec::new();

    for &vi in &selected {
        let p = mesh.vertices[vi];
        if !p.is_finite() {
            continue;
        }
        if p.x.abs() <= tol {
            handle_deltas.insert(vi, center_delta);
            primary_handle_positions.push(p);
            mirror_handle_positions.push(p);
            continue;
        }
        let mirror_vi = find_mirror_x_vertex(mesh, vi);
        let mirror_also_selected = mirror_vi.is_some_and(|m| m != vi && selected.contains(&m));
        if mirror_also_selected {
            // Both symmetric twins were selected (e.g., via y_range filter): assign +X -> delta, -X -> mirror_delta.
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
                    mirror_handle_positions.push(mesh.vertices[mi]);
                }
            } else {
                // Even if mesh is slightly asymmetric, mirror the proportional influence center across x=0.
                mirror_handle_positions.push(mirror_x_vec(p));
            }
        }
    }

    let mut next = mesh.clone();
    for (&vi, &d) in &handle_deltas {
        next.vertices[vi] += d;
    }
    let mut affected = handle_deltas.len();

    if let Some(radius) = falloff_radius {
        let radius_sq = radius * radius;
        for (vi, &orig_pos) in mesh.vertices.iter().enumerate() {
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
                next.vertices[vi] += blended;
                affected += 1;
            }
        }
    }

    next.invalidate_bounds();
    let effective_handles: Vec<usize> = handle_deltas.keys().copied().collect();
    Ok((next, affected, effective_handles))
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
}
