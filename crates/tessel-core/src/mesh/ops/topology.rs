use std::collections::{BTreeMap, BTreeSet, VecDeque};

use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::palette::PaletteIndex;

use super::super::face::Face;
use super::super::nano::FaceId;
use super::super::poly::PolyMesh;

pub(super) fn mesh_has_any_uvs(mesh: &PolyMesh) -> bool {
    mesh.faces
        .iter()
        .any(|f| f.vertices.len() >= 3 && f.uvs.len() == f.vertices.len())
}

pub(super) fn face_uvs_valid_positive(uvs: &[[f32; 2]]) -> bool {
    if uvs.len() < 3 {
        return false;
    }
    for &uv in uvs {
        if !uv[0].is_finite()
            || !uv[1].is_finite()
            || uv[0] < -1e-4
            || uv[0] > 1.0 + 1e-4
            || uv[1] < -1e-4
            || uv[1] > 1.0 + 1e-4
        {
            return false;
        }
    }
    let u0 = uvs[0];
    let mut signed_area = 0.0f32;
    for k in 1..(uvs.len() - 1) {
        let du1 = [uvs[k][0] - u0[0], uvs[k][1] - u0[1]];
        let du2 = [uvs[k + 1][0] - u0[0], uvs[k + 1][1] - u0[1]];
        let det = du1[0] * du2[1] - du1[1] * du2[0];
        if !det.is_finite() || det <= 1e-9 {
            return false;
        }
        signed_area += 0.5 * det;
    }
    signed_area > 1e-9
}

pub(super) fn compute_face_uv_scale(mesh: &PolyMesh, face: &Face) -> Option<f32> {
    let n = face.vertices.len();
    if n < 3 || face.uvs.len() != n {
        return None;
    }
    let p0 = *mesh.vertices.get(face.vertices[0])?;
    let u0 = face.uvs[0];
    let mut world_area = 0.0f32;
    let mut uv_signed_area = 0.0f32;
    for k in 1..(n - 1) {
        let p1 = *mesh.vertices.get(face.vertices[k])?;
        let p2 = *mesh.vertices.get(face.vertices[k + 1])?;
        world_area += 0.5 * (p1 - p0).cross(p2 - p0).length();
        let du1 = [face.uvs[k][0] - u0[0], face.uvs[k][1] - u0[1]];
        let du2 = [face.uvs[k + 1][0] - u0[0], face.uvs[k + 1][1] - u0[1]];
        uv_signed_area += 0.5 * (du1[0] * du2[1] - du1[1] * du2[0]);
    }
    let uv_area = uv_signed_area.abs();
    if world_area > 1e-9 && uv_area > 1e-10 {
        let scale = (uv_area / world_area).sqrt();
        scale.is_finite().then_some(scale)
    } else {
        None
    }
}

pub(super) fn average_mesh_uv_scale(mesh: &PolyMesh) -> f32 {
    let mut sum = 0.0f32;
    let mut count = 0usize;
    for face in &mesh.faces {
        if let Some(s) = compute_face_uv_scale(mesh, face) {
            sum += s;
            count += 1;
        }
    }
    if count > 0 {
        (sum / count as f32).clamp(0.02, 4.0)
    } else {
        0.25
    }
}

/// Projects a CCW 3D polygon onto a right-handed tangent basis (`axis_u × axis_v == +normal`)
/// scaled cleanly to `uv_scale` within `[0.02, 0.98]`, guaranteeing finite `[0, 1]` coordinates,
/// positive 2D UV winding (`det_uv > 0`), and ~1:1 aspect ratio.
pub(super) fn project_polygon_planar_uvs(
    points: &[Vec3],
    normal_hint: Vec3,
    uv_scale: f32,
) -> Vec<[f32; 2]> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let p0 = points[0];
    let mut poly_n = Vec3::ZERO;
    for k in 1..(n - 1) {
        poly_n += (points[k] - p0).cross(points[k + 1] - p0);
    }
    let normal = if poly_n.length_squared() > 1e-12 {
        poly_n.normalize()
    } else if normal_hint.length_squared() > 1e-12 {
        normal_hint.normalize()
    } else {
        Vec3::ZERO
    };
    if normal.length_squared() < 0.5 {
        return fallback_regular_polygon_uvs(n);
    }

    let mut axis_u = Vec3::ZERO;
    for i in 0..n {
        let edge = points[(i + 1) % n] - points[i];
        let proj = edge - normal * edge.dot(normal);
        if proj.length_squared() > 1e-10 {
            axis_u = proj.normalize();
            break;
        }
    }
    if axis_u.length_squared() < 0.5 {
        let ref_v = if normal.y.abs() < 0.9 {
            Vec3::Y
        } else {
            Vec3::X
        };
        axis_u = ref_v.cross(normal).normalize_or_zero();
    }
    let axis_v = normal.cross(axis_u).normalize_or_zero();
    if axis_u.length_squared() < 0.5 || axis_v.length_squared() < 0.5 {
        return fallback_regular_polygon_uvs(n);
    }

    let mut raw = Vec::with_capacity(n);
    let mut min_u = f32::INFINITY;
    let mut max_u = f32::NEG_INFINITY;
    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    for &p in points {
        let rel = p - p0;
        let u = rel.dot(axis_u);
        let v = rel.dot(axis_v);
        min_u = min_u.min(u);
        max_u = max_u.max(u);
        min_v = min_v.min(v);
        max_v = max_v.max(v);
        raw.push([u, v]);
    }

    let span_u = max_u - min_u;
    let span_v = max_v - min_v;
    let max_span = span_u.max(span_v);
    if !max_span.is_finite() || max_span <= 1e-7 {
        return fallback_regular_polygon_uvs(n);
    }

    let pad = 0.02f32;
    let max_box = 1.0 - 2.0 * pad;
    let fit_scale = max_box / max_span;
    let desired = if uv_scale.is_finite() && uv_scale > 1e-5 {
        uv_scale.min(fit_scale)
    } else {
        fit_scale
    };
    let scale = desired.max((0.02 / max_span).min(fit_scale)).min(fit_scale);

    let out: Vec<[f32; 2]> = raw
        .into_iter()
        .map(|[u, v]| {
            [
                (pad + (u - min_u) * scale).clamp(0.0, 1.0),
                (pad + (v - min_v) * scale).clamp(0.0, 1.0),
            ]
        })
        .collect();
    if face_uvs_valid_positive(&out) {
        out
    } else {
        fallback_regular_polygon_uvs(n)
    }
}

fn fallback_regular_polygon_uvs(n: usize) -> Vec<[f32; 2]> {
    let mut out = Vec::with_capacity(n);
    let r = 0.02f32;
    for i in 0..n {
        let ang = (i as f32 / n as f32) * std::f32::consts::TAU;
        out.push([0.5 + r * ang.cos(), 0.5 + r * ang.sin()]);
    }
    out
}

pub(super) fn inset_face_uvs(
    orig_uvs: &[[f32; 2]],
    t: f32,
    new_points: &[Vec3],
    old_points: &[Vec3],
    uv_scale: f32,
) -> (Vec<[f32; 2]>, Vec<Vec<[f32; 2]>>) {
    let n = orig_uvs.len();
    let mut c_uv = [0.0f32, 0.0f32];
    for uv in orig_uvs {
        c_uv[0] += uv[0];
        c_uv[1] += uv[1];
    }
    c_uv[0] /= n as f32;
    c_uv[1] /= n as f32;
    let inset_uvs: Vec<[f32; 2]> = orig_uvs
        .iter()
        .map(|uv| [uv[0] + (c_uv[0] - uv[0]) * t, uv[1] + (c_uv[1] - uv[1]) * t])
        .collect();
    let cap_uvs = if face_uvs_valid_positive(&inset_uvs) {
        inset_uvs.clone()
    } else {
        project_polygon_planar_uvs(new_points, Vec3::ZERO, uv_scale)
    };
    let mut ring_uvs = Vec::with_capacity(n);
    for i in 0..n {
        let j = (i + 1) % n;
        let cand = vec![orig_uvs[i], orig_uvs[j], inset_uvs[j], inset_uvs[i]];
        if face_uvs_valid_positive(&cand) {
            ring_uvs.push(cand);
        } else {
            ring_uvs.push(project_polygon_planar_uvs(
                &[old_points[i], old_points[j], new_points[j], new_points[i]],
                Vec3::ZERO,
                uv_scale,
            ));
        }
    }
    (cap_uvs, ring_uvs)
}

/// Simplifies `mesh` using manifold-preserving Garland-Heckbert QEM iterative edge collapse
/// (`target_ratio` clamped to `0.1..=0.9`), enforcing the vertex link condition so clean
/// watertight meshes remain 2-manifold (`non_manifold_edges == 0`).
/// Clears manual skin weights and morphs (full rebuild reindexes every vertex).
pub fn decimate_mesh(mesh: &PolyMesh, target_ratio: f32) -> Result<PolyMesh, CoreError> {
    if !target_ratio.is_finite() || mesh.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    if mesh.vertices.len() <= 8 {
        return Ok(mesh.clone());
    }
    let ratio = target_ratio.clamp(0.1, 0.9);
    let mut decimated = super::lod::decimate_mesh_for_lod(mesh, ratio)?;
    decimated.skin_weights.clear();
    decimated.morphs.clear();
    Ok(decimated)
}

/// Extrudes `face_id` along its face normal by `distance`.
/// Preserves existing UVs on the extruded cap face and projects valid positive-winding UVs onto
/// newly created side quads whenever the mesh carries UVs.
pub fn extrude_face(
    mesh: &PolyMesh,
    face_id: FaceId,
    distance: f32,
) -> Result<PolyMesh, CoreError> {
    if !distance.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let face = mesh.faces.get(face_id.0).ok_or(CoreError::OutOfBounds)?;
    if face.vertices.len() < 3 {
        return Err(CoreError::OutOfBounds);
    }
    for &vi in &face.vertices {
        if vi >= mesh.vertices.len() {
            return Err(CoreError::OutOfBounds);
        }
    }
    let p0 = *mesh
        .vertices
        .get(face.vertices[0])
        .ok_or(CoreError::OutOfBounds)?;
    let p1 = *mesh
        .vertices
        .get(face.vertices[1])
        .ok_or(CoreError::OutOfBounds)?;
    let p2 = *mesh
        .vertices
        .get(face.vertices[2])
        .ok_or(CoreError::OutOfBounds)?;
    let normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();

    let mesh_has_uvs = mesh_has_any_uvs(mesh);
    let fallback_uv_scale = if mesh_has_uvs {
        compute_face_uv_scale(mesh, face).unwrap_or_else(|| average_mesh_uv_scale(mesh))
    } else {
        0.25
    };
    let orig_uvs = face.uvs.clone();

    let mut next = mesh.clone();
    let old_verts = face.vertices.clone();
    let material = face.material;
    let mut new_verts = Vec::with_capacity(old_verts.len());

    for &vi in &old_verts {
        let base = *next.vertices.get(vi).ok_or(CoreError::OutOfBounds)?;
        let idx = next.vertices.len();
        next.vertices.push(base + normal * distance);
        new_verts.push(idx);
    }

    // Replace extruded cap face, preserving its UVs when present (or projecting if mesh has UVs).
    let mut cap_face = Face::new(new_verts.clone(), material);
    if orig_uvs.len() == new_verts.len() {
        cap_face.uvs = orig_uvs;
    } else if mesh_has_uvs {
        let cap_pts: Vec<Vec3> = new_verts.iter().map(|&vi| next.vertices[vi]).collect();
        cap_face.uvs = project_polygon_planar_uvs(&cap_pts, normal, fallback_uv_scale);
    }
    next.faces[face_id.0] = cap_face;

    // Add side quads with positive-winding projected UVs whenever the mesh carries UVs.
    let n = old_verts.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let q_verts = vec![old_verts[i], old_verts[j], new_verts[j], new_verts[i]];
        let mut side = Face::new(q_verts, material);
        if mesh_has_uvs {
            let pts = [
                next.vertices[old_verts[i]],
                next.vertices[old_verts[j]],
                next.vertices[new_verts[j]],
                next.vertices[new_verts[i]],
            ];
            side.uvs = project_polygon_planar_uvs(&pts, Vec3::ZERO, fallback_uv_scale);
        }
        next.faces.push(side);
    }

    Ok(next)
}

/// Insets `face_id` toward its centroid by `factor` (clamped to `0.05..=0.9`) and adds side quads.
/// Preserves/interpolates face-varying UVs on the inset cap and ring quads whenever the mesh has UVs.
pub fn inset_face(mesh: &PolyMesh, face_id: FaceId, factor: f32) -> Result<PolyMesh, CoreError> {
    if !factor.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let face = mesh.faces.get(face_id.0).ok_or(CoreError::OutOfBounds)?;
    if face.vertices.len() < 3 {
        return Err(CoreError::OutOfBounds);
    }

    let t = factor.clamp(0.05, 0.9);
    let mut centroid = Vec3::ZERO;
    for &vi in &face.vertices {
        centroid += *mesh.vertices.get(vi).ok_or(CoreError::OutOfBounds)?;
    }
    centroid /= face.vertices.len() as f32;

    let mesh_has_uvs = mesh_has_any_uvs(mesh);
    let uv_scale = if mesh_has_uvs {
        compute_face_uv_scale(mesh, face).unwrap_or_else(|| average_mesh_uv_scale(mesh))
    } else {
        0.25
    };
    let orig_uvs = face.uvs.clone();

    let mut next = mesh.clone();
    let old_verts = face.vertices.clone();
    let material = face.material;
    let mut new_verts = Vec::with_capacity(old_verts.len());
    let mut old_pts = Vec::with_capacity(old_verts.len());
    let mut new_pts = Vec::with_capacity(old_verts.len());

    for &vi in &old_verts {
        let p = next.vertices[vi];
        let inset_p = p.lerp(centroid, t);
        let idx = next.vertices.len();
        next.vertices.push(inset_p);
        new_verts.push(idx);
        old_pts.push(p);
        new_pts.push(inset_p);
    }

    let (cap_uvs, ring_uvs) = if mesh_has_uvs {
        let base_uvs = if orig_uvs.len() == old_verts.len() {
            orig_uvs
        } else {
            project_polygon_planar_uvs(&old_pts, Vec3::ZERO, uv_scale)
        };
        let (c, r) = inset_face_uvs(&base_uvs, t, &new_pts, &old_pts, uv_scale);
        (Some(c), Some(r))
    } else {
        (None, None)
    };

    let mut cap_face = Face::new(new_verts.clone(), material);
    if let Some(uvs) = cap_uvs {
        cap_face.uvs = uvs;
    }
    next.faces[face_id.0] = cap_face;

    let n = old_verts.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let mut ring = Face::new(
            vec![old_verts[i], old_verts[j], new_verts[j], new_verts[i]],
            material,
        );
        if let Some(ref rings) = ring_uvs {
            ring.uvs = rings[i].clone();
        }
        next.faces.push(ring);
    }

    Ok(next)
}

/// Chamfers/bevels all shared edges and corners of `mesh` by `amount` (`0.05..=0.45`)
/// while keeping main face centers flat (Doo-Sabin edge/corner bevel).
/// Preserves/interpolates face-varying UVs onto shrunk main faces and generates valid
/// positive-winding UVs on bevel quads and corner polygons whenever the mesh has UVs.
/// Clears manual skin weights (full rebuild reindexes every vertex).
pub fn bevel_mesh(mesh: &PolyMesh, amount: f32) -> Result<PolyMesh, CoreError> {
    if !amount.is_finite() || mesh.faces.is_empty() || mesh.faces.len() > 8_000 {
        return Err(CoreError::OutOfBounds);
    }
    let t = amount.clamp(0.05, 0.45);
    let mesh_has_uvs = mesh_has_any_uvs(mesh);
    let avg_uv_scale = if mesh_has_uvs {
        average_mesh_uv_scale(mesh)
    } else {
        0.25
    };

    let mut new_vertices = Vec::new();
    let mut face_corner_verts: Vec<Vec<usize>> = Vec::with_capacity(mesh.faces.len());
    let mut face_corner_uvs: Vec<Vec<[f32; 2]>> = Vec::with_capacity(mesh.faces.len());
    let mut face_uv_scales: Vec<f32> = Vec::with_capacity(mesh.faces.len());
    let mut face_normals: Vec<Vec3> = Vec::with_capacity(mesh.faces.len());
    let mut face_materials: Vec<PaletteIndex> = Vec::with_capacity(mesh.faces.len());

    // Map directed edge (a, b) -> (face_idx, inset_a, inset_b, orig_uv_a, orig_uv_b, inset_uv_a, inset_uv_b)
    #[allow(clippy::type_complexity)]
    let mut half_edges: BTreeMap<
        (usize, usize),
        (
            usize,
            usize,
            usize,
            Option<([f32; 2], [f32; 2], [f32; 2], [f32; 2])>,
        ),
    > = BTreeMap::new();
    // Map original vertex vi -> Vec<(face_idx, inset_vi, orig_uv, inset_uv)>
    #[allow(clippy::type_complexity)]
    let mut vert_corners: BTreeMap<usize, Vec<(usize, usize, Option<([f32; 2], [f32; 2])>)>> =
        BTreeMap::new();

    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        if n < 3 {
            return Err(CoreError::OutOfBounds);
        }
        let mut centroid = Vec3::ZERO;
        let mut orig_pts = Vec::with_capacity(n);
        for &vi in &face.vertices {
            let p = *mesh.vertices.get(vi).ok_or(CoreError::OutOfBounds)?;
            centroid += p;
            orig_pts.push(p);
        }
        centroid /= n as f32;

        let p0 = mesh.vertices[face.vertices[0]];
        let p1 = mesh.vertices[face.vertices[1]];
        let p2 = mesh.vertices[face.vertices[2]];
        let normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        face_normals.push(normal);
        face_materials.push(face.material);

        let f_scale = if mesh_has_uvs {
            compute_face_uv_scale(mesh, face).unwrap_or(avg_uv_scale)
        } else {
            avg_uv_scale
        };
        face_uv_scales.push(f_scale);

        let mut corners = Vec::with_capacity(n);
        let mut inset_pts = Vec::with_capacity(n);
        for &vi in &face.vertices {
            let inset_p = mesh.vertices[vi].lerp(centroid, t);
            let idx = new_vertices.len();
            new_vertices.push(inset_p);
            corners.push(idx);
            inset_pts.push(inset_p);
        }

        let (orig_uvs_opt, inset_uvs_opt) = if mesh_has_uvs {
            let base = if face.uvs.len() == n {
                face.uvs.clone()
            } else {
                project_polygon_planar_uvs(&orig_pts, normal, f_scale)
            };
            let mut c_uv = [0.0f32, 0.0f32];
            for uv in &base {
                c_uv[0] += uv[0];
                c_uv[1] += uv[1];
            }
            c_uv[0] /= n as f32;
            c_uv[1] /= n as f32;
            let raw_inset: Vec<[f32; 2]> = base
                .iter()
                .map(|uv| [uv[0] + (c_uv[0] - uv[0]) * t, uv[1] + (c_uv[1] - uv[1]) * t])
                .collect();
            let final_inset = if face_uvs_valid_positive(&raw_inset) {
                raw_inset
            } else {
                project_polygon_planar_uvs(&inset_pts, normal, f_scale)
            };
            (Some(base), Some(final_inset))
        } else {
            (None, None)
        };

        for i in 0..n {
            let vi = face.vertices[i];
            let uv_pair = orig_uvs_opt
                .as_ref()
                .zip(inset_uvs_opt.as_ref())
                .map(|(o, ins)| (o[i], ins[i]));
            vert_corners
                .entry(vi)
                .or_default()
                .push((fi, corners[i], uv_pair));
        }
        for i in 0..n {
            let next_i = (i + 1) % n;
            let a = face.vertices[i];
            let b = face.vertices[next_i];
            let edge_uvs = orig_uvs_opt
                .as_ref()
                .zip(inset_uvs_opt.as_ref())
                .map(|(o, ins)| (o[i], o[next_i], ins[i], ins[next_i]));
            half_edges.insert((a, b), (fi, corners[i], corners[next_i], edge_uvs));
        }
        face_corner_verts.push(corners);
        face_corner_uvs.push(inset_uvs_opt.unwrap_or_default());
    }

    let uv_close = |a: [f32; 2], b: [f32; 2]| -> bool {
        let du = a[0] - b[0];
        let dv = a[1] - b[1];
        du * du + dv * dv <= 1e-6
    };

    let mut new_faces = Vec::new();
    // 1. Shrunk main faces
    for (fi, corners) in face_corner_verts.iter().enumerate() {
        let mut f = Face::new(corners.clone(), face_materials[fi]);
        if mesh_has_uvs {
            f.uvs = face_corner_uvs[fi].clone();
        }
        new_faces.push(f);
    }

    // 2. Bevel quads along shared edges
    for (&(a, b), &(f1, u1_a, u1_b, uv1)) in &half_edges {
        if a < b {
            if let Some(&(f2, u2_b, u2_a, uv2)) = half_edges.get(&(b, a)) {
                let mut quad = Face::new(vec![u1_b, u1_a, u2_a, u2_b], face_materials[f1]);
                if mesh_has_uvs {
                    let seamless = match (uv1, uv2) {
                        (Some((o1_a, o1_b, i1_a, i1_b)), Some((o2_b, o2_a, i2_b, i2_a)))
                            if uv_close(o1_a, o2_a) && uv_close(o1_b, o2_b) =>
                        {
                            let cand = vec![i1_b, i1_a, i2_a, i2_b];
                            face_uvs_valid_positive(&cand).then_some(cand)
                        }
                        _ => None,
                    };
                    quad.uvs = seamless.unwrap_or_else(|| {
                        let pts = [
                            new_vertices[u1_b],
                            new_vertices[u1_a],
                            new_vertices[u2_a],
                            new_vertices[u2_b],
                        ];
                        let scale = 0.5 * (face_uv_scales[f1] + face_uv_scales[f2]);
                        project_polygon_planar_uvs(
                            &pts,
                            (face_normals[f1] + face_normals[f2]).normalize_or_zero(),
                            scale,
                        )
                    });
                }
                new_faces.push(quad);
            }
        }
    }

    // 3. Corner polygons at vertices shared by >= 3 faces
    for (vi, items) in vert_corners {
        if items.len() < 3 {
            continue;
        }
        let mut avg_n = Vec3::ZERO;
        let mut center = Vec3::ZERO;
        for &(fi, u_idx, _) in &items {
            avg_n += face_normals[fi];
            center += new_vertices[u_idx];
        }
        center /= items.len() as f32;
        let n_dir = if avg_n.length_squared() > 1e-6 {
            avg_n.normalize()
        } else {
            (mesh.vertices[vi] - center).normalize_or_zero()
        };
        let up = if n_dir.y.abs() < 0.9 {
            Vec3::Y
        } else {
            Vec3::X
        };
        let t_axis = up.cross(n_dir).normalize_or_zero();
        let b_axis = n_dir.cross(t_axis).normalize_or_zero();

        let mut sorted = items.clone();
        sorted.sort_by(|&(_, idx_a, _), &(_, idx_b, _)| {
            let da = new_vertices[idx_a] - center;
            let db = new_vertices[idx_b] - center;
            let ang_a = da.dot(b_axis).atan2(da.dot(t_axis));
            let ang_b = db.dot(b_axis).atan2(db.dot(t_axis));
            ang_a.total_cmp(&ang_b)
        });
        let mat = face_materials[sorted[0].0];
        let loop_verts: Vec<usize> = sorted.iter().map(|&(_, idx, _)| idx).collect();
        let mut corner_face = Face::new(loop_verts, mat);
        if mesh_has_uvs {
            let seamless = sorted
                .first()
                .and_then(|s0| s0.2)
                .and_then(|(ref_orig, _)| {
                    let all_match = sorted.iter().all(|&(_, _, uv_pair)| {
                        uv_pair.is_some_and(|(o, _)| uv_close(o, ref_orig))
                    });
                    if !all_match {
                        return None;
                    }
                    let cand: Vec<[f32; 2]> = sorted
                        .iter()
                        .filter_map(|&(_, _, uv_pair)| uv_pair.map(|(_, ins)| ins))
                        .collect();
                    (cand.len() == sorted.len() && face_uvs_valid_positive(&cand)).then_some(cand)
                });
            corner_face.uvs = seamless.unwrap_or_else(|| {
                let pts: Vec<Vec3> = sorted
                    .iter()
                    .map(|&(_, idx, _)| new_vertices[idx])
                    .collect();
                let scale = sorted
                    .iter()
                    .map(|&(fi, _, _)| face_uv_scales[fi])
                    .sum::<f32>()
                    / sorted.len() as f32;
                project_polygon_planar_uvs(&pts, n_dir, scale)
            });
        }
        new_faces.push(corner_face);
    }

    // Full rebuild: vertex indices stop meaning the same corners, so manual
    // skin weights and morphs cannot be carried over and are cleared.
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
        paint_layers: mesh.paint_layers.clone(),
        active_paint_layer: mesh.active_paint_layer,
        vertex_colors: BTreeMap::new(),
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
        skin_weights: BTreeMap::new(),
        morphs: Default::default(),
    })
}

/// Applies one iteration of Catmull-Clark smooth subdivision to `mesh`.
/// Turns sharp corners (e.g. a Cube) into a rounded box and progressively into a smooth sphere.
/// Clears manual skin weights (full rebuild reindexes every vertex).
pub fn smooth_subdivide_mesh(mesh: &PolyMesh) -> Result<PolyMesh, CoreError> {
    smooth_subdivide_mesh_with_limit(mesh, None)
}

/// Applies one iteration of Catmull-Clark smooth subdivision to `mesh`, enforcing an optional
/// Polycount Guard triangle cap (`max_triangles`, bounded by `ABSOLUTE_POLYGUARD_MAX_TRIANGLES`) (`D2c`).
pub fn smooth_subdivide_mesh_with_limit(
    mesh: &PolyMesh,
    max_triangles: Option<usize>,
) -> Result<PolyMesh, CoreError> {
    if mesh.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    crate::mesh::polyguard::evaluate_smooth_subdivide_guard(mesh, 1, max_triangles)
        .into_result()?;

    let num_verts = mesh.vertices.len();
    let num_faces = mesh.faces.len();

    // 1. Face points
    let mut face_points = Vec::with_capacity(num_faces);
    for face in &mesh.faces {
        if face.vertices.len() < 3 {
            return Err(CoreError::OutOfBounds);
        }
        let mut sum = Vec3::ZERO;
        for &vi in &face.vertices {
            sum += *mesh.vertices.get(vi).ok_or(CoreError::OutOfBounds)?;
        }
        face_points.push(sum / face.vertices.len() as f32);
    }

    // 2. Canonical edge -> incident faces & vertex adjacency
    let mut edge_faces: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    let mut vert_faces: Vec<Vec<usize>> = vec![Vec::new(); num_verts];
    let mut vert_edges: Vec<Vec<(usize, usize)>> = vec![Vec::new(); num_verts];

    let canon = |a: usize, b: usize| -> (usize, usize) {
        if a < b {
            (a, b)
        } else {
            (b, a)
        }
    };

    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        for i in 0..n {
            let v0 = face.vertices[i];
            let v1 = face.vertices[(i + 1) % n];
            vert_faces[v0].push(fi);
            let e = canon(v0, v1);
            edge_faces.entry(e).or_default().push(fi);
            if !vert_edges[v0].contains(&e) {
                vert_edges[v0].push(e);
            }
            if !vert_edges[v1].contains(&e) {
                vert_edges[v1].push(e);
            }
        }
    }

    // 3. Allocate new vertex buffer: [0..num_verts] = updated originals, then face points, then edge points
    let mut new_vertices = Vec::with_capacity(num_verts + num_faces + edge_faces.len());
    for vi in 0..num_verts {
        let old_p = mesh.vertices[vi];
        let boundary_edges: Vec<(usize, usize)> = vert_edges[vi]
            .iter()
            .copied()
            .filter(|e| edge_faces.get(e).is_some_and(|fs| fs.len() < 2))
            .collect();

        if !boundary_edges.is_empty() {
            let mut sum = old_p * 2.0;
            for (a, b) in &boundary_edges {
                sum += (mesh.vertices[*a] + mesh.vertices[*b]) * 0.5;
            }
            new_vertices.push(sum / (2.0 + boundary_edges.len() as f32));
        } else if vert_faces[vi].is_empty() {
            new_vertices.push(old_p);
        } else {
            let n = vert_faces[vi].len() as f32;
            let mut avg_f = Vec3::ZERO;
            for &fi in &vert_faces[vi] {
                avg_f += face_points[fi];
            }
            avg_f /= n;

            let mut avg_r = Vec3::ZERO;
            for &(a, b) in &vert_edges[vi] {
                avg_r += (mesh.vertices[a] + mesh.vertices[b]) * 0.5;
            }
            avg_r /= vert_edges[vi].len().max(1) as f32;

            let updated = (avg_f + 2.0 * avg_r + (n - 3.0).max(0.0) * old_p) / n;
            new_vertices.push(updated);
        }
    }

    let face_pt_offset = new_vertices.len();
    new_vertices.extend(face_points.iter().copied());

    let mut edge_pt_index: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (&(a, b), fs) in &edge_faces {
        let mid = (mesh.vertices[a] + mesh.vertices[b]) * 0.5;
        let ep = if fs.len() == 2 {
            (mesh.vertices[a] + mesh.vertices[b] + face_points[fs[0]] + face_points[fs[1]]) * 0.25
        } else {
            mid
        };
        let idx = new_vertices.len();
        new_vertices.push(ep);
        edge_pt_index.insert((a, b), idx);
    }

    // 4. Emit 1 quad per corner of every original face, interpolating face-varying UVs
    //    so existing UV islands and seams survive subdivision intact.
    let mut new_faces = Vec::with_capacity(num_faces * 4);
    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        let f_idx = face_pt_offset + fi;
        let face_uv = (face.uvs.len() == n).then(|| {
            let mut sum = [0.0_f32, 0.0_f32];
            for uv in &face.uvs {
                sum[0] += uv[0];
                sum[1] += uv[1];
            }
            let inv = 1.0 / n as f32;
            [sum[0] * inv, sum[1] * inv]
        });
        for i in 0..n {
            let v_curr = face.vertices[i];
            let v_next = face.vertices[(i + 1) % n];
            let v_prev = face.vertices[(i + n - 1) % n];
            let e_next = edge_pt_index[&canon(v_curr, v_next)];
            let e_prev = edge_pt_index[&canon(v_prev, v_curr)];
            let mut child = Face::new(vec![v_curr, e_next, f_idx, e_prev], face.material);
            if let Some(f_uv) = face_uv {
                let uv_curr = face.uvs[i];
                let uv_next = face.uvs[(i + 1) % n];
                let uv_prev = face.uvs[(i + n - 1) % n];
                child.uvs = vec![
                    uv_curr,
                    [
                        (uv_curr[0] + uv_next[0]) * 0.5,
                        (uv_curr[1] + uv_next[1]) * 0.5,
                    ],
                    f_uv,
                    [
                        (uv_prev[0] + uv_curr[0]) * 0.5,
                        (uv_prev[1] + uv_curr[1]) * 0.5,
                    ],
                ];
            }
            new_faces.push(child);
        }
    }

    // Full rebuild: vertex indices stop meaning the same corners, so manual
    // skin weights and morphs cannot be carried over and are cleared.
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
        paint_layers: mesh.paint_layers.clone(),
        active_paint_layer: mesh.active_paint_layer,
        vertex_colors: BTreeMap::new(),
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
        skin_weights: BTreeMap::new(),
        morphs: Default::default(),
    })
}

/// Joins multiple `(mesh, world_matrix)` parts into one unified `PolyMesh` in `target_inv` space,
/// preserving per-face materials and manual UVs.
pub fn join_meshes(
    parts: &[(&PolyMesh, glam::Mat4)],
    target_inv: glam::Mat4,
) -> Result<PolyMesh, CoreError> {
    let Some((first, _)) = parts.first() else {
        return Err(CoreError::OutOfBounds);
    };
    const MAX_JOIN_VERTICES: usize = 262_144;
    const MAX_JOIN_FACES: usize = 262_144;
    let mut total_verts: usize = 0;
    let mut total_faces: usize = 0;
    for &(mesh, _) in parts {
        total_verts = total_verts
            .checked_add(mesh.vertices.len())
            .filter(|&n| n <= MAX_JOIN_VERTICES)
            .ok_or(CoreError::OutOfBounds)?;
        total_faces = total_faces
            .checked_add(mesh.faces.len())
            .filter(|&n| n <= MAX_JOIN_FACES)
            .ok_or(CoreError::OutOfBounds)?;
    }
    let mut vertices = Vec::with_capacity(total_verts);
    let mut faces = Vec::with_capacity(total_faces);
    for &(mesh, world_mat) in parts {
        let rel = target_inv * world_mat;
        let det_neg = rel.determinant() < 0.0;
        let base_v = vertices.len();
        for &v in &mesh.vertices {
            vertices.push(rel.transform_point3(v));
        }
        for f in &mesh.faces {
            let mut next = f.clone();
            for vi in &mut next.vertices {
                *vi += base_v;
            }
            if det_neg {
                next.vertices.reverse();
                next.uvs.reverse();
            }
            faces.push(next);
        }
    }
    Ok(PolyMesh {
        vertices,
        faces,
        texture: first.texture.clone(),
        normal_map: first.normal_map.clone(),
        ao_map: first.ao_map.clone(),
        roughness_map: first.roughness_map.clone(),
        lightmap: first.lightmap.clone(),
        matcap_map: first.matcap_map.clone(),
        face_sdf_map: first.face_sdf_map.clone(),
        hatching_ramp_map: first.hatching_ramp_map.clone(),
        paint_layers: first.paint_layers.clone(),
        active_paint_layer: first.active_paint_layer,
        vertex_colors: first.vertex_colors.clone(),
        crease_edges: first.crease_edges.clone(),
        uv_seams: first.uv_seams.clone(),
        proxy_normals: first.proxy_normals.clone(),
        modifiers: Vec::new(),
        primitive_segments: None,
        version: Default::default(),
        cached_local_bounds: Default::default(),
        cached_bvh: Default::default(),
        smooth_shading: first.smooth_shading,
        auto_smooth_angle_deg: first.auto_smooth_angle_deg,
        material: first.material,
        skin_weights: BTreeMap::new(),
        morphs: Default::default(),
    })
}

/// Locally subdivides a single face into `N` quads around its centroid and edge midpoints
/// without subdividing the rest of the mesh (ideal for local joint/face topology density).
pub fn subdivide_face(mesh: &PolyMesh, face_id: FaceId) -> Result<PolyMesh, CoreError> {
    let face = mesh.faces.get(face_id.0).ok_or(CoreError::OutOfBounds)?;
    let n = face.vertices.len();
    if n < 3 {
        return Err(CoreError::OutOfBounds);
    }
    let mut out = mesh.clone();
    out.skin_weights.clear();
    out.morphs.clear();

    let mut centroid = Vec3::ZERO;
    for &vi in &face.vertices {
        centroid += *out.vertices.get(vi).ok_or(CoreError::OutOfBounds)?;
    }
    centroid /= n as f32;
    let c_idx = out.vertices.len();
    out.vertices.push(centroid);

    let mut mid_indices = Vec::with_capacity(n);
    for i in 0..n {
        let a = out.vertices[face.vertices[i]];
        let b = out.vertices[face.vertices[(i + 1) % n]];
        let m_idx = out.vertices.len();
        out.vertices.push((a + b) * 0.5);
        mid_indices.push(m_idx);
    }

    let has_uvs = face.uvs.len() == n;
    let c_uv = if has_uvs {
        let sum = face
            .uvs
            .iter()
            .fold([0.0f32, 0.0f32], |acc, uv| [acc[0] + uv[0], acc[1] + uv[1]]);
        [sum[0] / n as f32, sum[1] / n as f32]
    } else {
        [0.0, 0.0]
    };

    let mat = face.material;
    let orig_verts = face.vertices.clone();
    let orig_uvs = face.uvs.clone();

    let mut new_faces = Vec::with_capacity(n);
    for i in 0..n {
        let prev = (i + n - 1) % n;
        let mut q = Face::new(
            vec![orig_verts[i], mid_indices[i], c_idx, mid_indices[prev]],
            mat,
        );
        if has_uvs {
            let uv_i = orig_uvs[i];
            let uv_next = orig_uvs[(i + 1) % n];
            let uv_prev = orig_uvs[prev];
            q.uvs = vec![
                uv_i,
                [(uv_i[0] + uv_next[0]) * 0.5, (uv_i[1] + uv_next[1]) * 0.5],
                c_uv,
                [(uv_prev[0] + uv_i[0]) * 0.5, (uv_prev[1] + uv_i[1]) * 0.5],
            ];
        }
        new_faces.push(q);
    }

    out.faces.splice(face_id.0..=face_id.0, new_faces);
    Ok(out)
}

/// Welds coincident vertices within `tolerance` (`1e-5..=0.5`), remapping all face indices
/// (ideal for removing center-seam creases after `mesh_mirror` or `mesh_join`).
/// Returns `(welded_mesh, removed_vertex_count)`.
pub fn weld_vertices(mesh: &PolyMesh, tolerance: f32) -> Result<(PolyMesh, usize), CoreError> {
    if !tolerance.is_finite() || tolerance <= 0.0 || mesh.vertices.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let tol = tolerance.clamp(1e-5, 0.5);
    let inv = 1.0 / tol;
    let mut cell_map: BTreeMap<[i64; 3], usize> = BTreeMap::new();
    let mut new_verts: Vec<Vec3> = Vec::with_capacity(mesh.vertices.len());
    let mut remap: Vec<usize> = Vec::with_capacity(mesh.vertices.len());

    for &v in &mesh.vertices {
        let key = [
            (v.x * inv).round() as i64,
            (v.y * inv).round() as i64,
            (v.z * inv).round() as i64,
        ];
        let idx = *cell_map.entry(key).or_insert_with(|| {
            let id = new_verts.len();
            new_verts.push(v);
            id
        });
        remap.push(idx);
    }

    let removed = mesh.vertices.len().saturating_sub(new_verts.len());
    let mut new_faces = Vec::with_capacity(mesh.faces.len());
    for f in &mesh.faces {
        let mut verts = Vec::with_capacity(f.vertices.len());
        let mut uvs = Vec::new();
        let has_uvs = f.uvs.len() == f.vertices.len();
        for (i, &vi) in f.vertices.iter().enumerate() {
            let mapped = *remap.get(vi).ok_or(CoreError::OutOfBounds)?;
            if verts.last() != Some(&mapped) {
                verts.push(mapped);
                if has_uvs {
                    uvs.push(f.uvs[i]);
                }
            }
        }
        if verts.len() > 1 && verts.first() == verts.last() {
            verts.pop();
            if has_uvs {
                uvs.pop();
            }
        }
        if verts.len() >= 3 {
            let mut next = Face::new(verts, f.material);
            if has_uvs && uvs.len() == next.vertices.len() {
                next.uvs = uvs;
            }
            new_faces.push(next);
        }
    }

    let mut out = mesh.clone();
    out.vertices = new_verts;
    out.faces = new_faces;
    out.invalidate_bounds();
    if removed > 0 {
        out.skin_weights.clear();
        out.morphs.clear();
        out.vertex_colors.clear();
        out.crease_edges.clear();
        out.proxy_normals.clear();
    }
    Ok((out, removed))
}

/// Summary returned by [`recalculate_normals`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RecalculateNormalsReport {
    pub flipped_faces: usize,
    pub shell_count: usize,
    pub closed_shells: usize,
    pub open_shells: usize,
}

/// Evaluates `(signed_vol6, face_centroid, area2_normal)` for a single face relative to `center`,
/// respecting `reversed` winding order without allocating.
fn face_orientation_metrics(
    vertices: &[Vec3],
    face_verts: &[usize],
    reversed: bool,
    center: DVec3,
) -> (f64, DVec3, DVec3) {
    let len = face_verts.len();
    if len < 3 {
        return (0.0, center, DVec3::ZERO);
    }
    let idx = |k: usize| -> usize {
        if reversed {
            face_verts[len - 1 - k]
        } else {
            face_verts[k]
        }
    };
    let mut sum_pos = DVec3::ZERO;
    let mut count = 0usize;
    for &vi in face_verts {
        if let Some(&p) = vertices.get(vi) {
            sum_pos += p.as_dvec3();
            count += 1;
        }
    }
    let face_centroid = if count > 0 {
        sum_pos / (count as f64)
    } else {
        center
    };
    let Some(&p0) = vertices.get(idx(0)) else {
        return (0.0, face_centroid, DVec3::ZERO);
    };
    let q0 = p0.as_dvec3() - center;
    let mut vol6 = 0.0_f64;
    let mut area2_n = DVec3::ZERO;
    for fan in 1..(len - 1) {
        let (Some(&p1), Some(&p2)) = (vertices.get(idx(fan)), vertices.get(idx(fan + 1))) else {
            continue;
        };
        let q1 = p1.as_dvec3() - center;
        let q2 = p2.as_dvec3() - center;
        vol6 += q0.dot(q1.cross(q2));
        area2_n += (q1 - q0).cross(q2 - q0);
    }
    (vol6, face_centroid, area2_n)
}

/// Flood-fills connected components across 2-manifold edges to enforce consistent half-edge
/// winding, then orients each closed shell outward by signed volume (or inward when `inside` is
/// `true`) and each open shell by an area-weighted radial centroid dot test.
pub fn recalculate_normals(
    mesh: &PolyMesh,
    inside: bool,
) -> Result<(PolyMesh, RecalculateNormalsReport), CoreError> {
    if mesh.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let mut out = mesh.clone();
    let face_count = out.faces.len();

    // Map each undirected edge (min, max) -> list of (face_index, is_forward where a < b).
    let mut edge_map: BTreeMap<(usize, usize), Vec<(usize, bool)>> = BTreeMap::new();
    for (fi, face) in out.faces.iter().enumerate() {
        let len = face.vertices.len();
        if len < 3 {
            continue;
        }
        for e in 0..len {
            let a = face.vertices[e];
            let b = face.vertices[(e + 1) % len];
            if a == b {
                continue;
            }
            let (key, is_forward) = if a < b {
                ((a, b), true)
            } else {
                ((b, a), false)
            };
            edge_map.entry(key).or_default().push((fi, is_forward));
        }
    }

    // Build 2-manifold face adjacency: neighbor + whether both faces currently traverse the edge in the same direction.
    let mut adj: Vec<Vec<(usize, bool)>> = vec![Vec::new(); face_count];
    for inc in edge_map.values() {
        if inc.len() == 2 {
            let (f0, d0) = inc[0];
            let (f1, d1) = inc[1];
            if f0 != f1 {
                let same_dir = d0 == d1;
                adj[f0].push((f1, same_dir));
                adj[f1].push((f0, same_dir));
            }
        }
    }

    let mut visited = vec![false; face_count];
    let mut bfs_flip = vec![false; face_count];
    let mut final_flip = vec![false; face_count];
    let mut queue = VecDeque::new();
    let mut shell_count = 0usize;
    let mut closed_shells = 0usize;
    let mut open_shells = 0usize;

    for seed in 0..face_count {
        if visited[seed] || out.faces[seed].vertices.len() < 3 {
            continue;
        }
        shell_count += 1;
        visited[seed] = true;
        bfs_flip[seed] = false;
        queue.push_back(seed);
        let mut comp = Vec::new();
        while let Some(u) = queue.pop_front() {
            comp.push(u);
            for &(v, same_dir) in &adj[u] {
                if !visited[v] && out.faces[v].vertices.len() >= 3 {
                    visited[v] = true;
                    bfs_flip[v] = bfs_flip[u] ^ same_dir;
                    queue.push_back(v);
                }
            }
        }

        // Determine if component is a closed, consistently-oriented shell and compute centroid/bounds.
        let mut is_closed = true;
        let mut unique_verts = BTreeSet::new();
        for &fi in &comp {
            let face = &out.faces[fi];
            let len = face.vertices.len();
            for e in 0..len {
                let a = face.vertices[e];
                let b = face.vertices[(e + 1) % len];
                unique_verts.insert(a);
                if a == b {
                    continue;
                }
                let key = if a < b { (a, b) } else { (b, a) };
                if is_closed {
                    match edge_map.get(&key) {
                        Some(inc) if inc.len() == 2 => {
                            let (f0, d0) = inc[0];
                            let (f1, d1) = inc[1];
                            let eff0 = d0 ^ bfs_flip[f0];
                            let eff1 = d1 ^ bfs_flip[f1];
                            if f0 == f1 || eff0 == eff1 {
                                is_closed = false;
                            }
                        }
                        _ => is_closed = false,
                    }
                }
            }
        }

        let mut sum_pos = DVec3::ZERO;
        let mut pos_count = 0usize;
        let mut comp_min = DVec3::splat(f64::INFINITY);
        let mut comp_max = DVec3::splat(f64::NEG_INFINITY);
        for vi in unique_verts {
            if let Some(&p) = out.vertices.get(vi) {
                let dp = p.as_dvec3();
                sum_pos += dp;
                pos_count += 1;
                comp_min = comp_min.min(dp);
                comp_max = comp_max.max(dp);
            }
        }
        let center = if pos_count > 0 {
            sum_pos / (pos_count as f64)
        } else {
            DVec3::ZERO
        };
        let diag = if pos_count > 0 {
            (comp_max - comp_min).length()
        } else {
            0.0
        };
        let eps = (diag * diag * diag * 1e-6).max(1e-24);

        let invert_comp = if is_closed {
            closed_shells += 1;
            let mut total_vol6 = 0.0_f64;
            for &fi in &comp {
                let (v6, _, _) = face_orientation_metrics(
                    &out.vertices,
                    &out.faces[fi].vertices,
                    bfs_flip[fi],
                    center,
                );
                total_vol6 += v6;
            }
            let signed_vol = total_vol6 / 6.0;
            if inside {
                signed_vol > eps
            } else {
                signed_vol < -eps
            }
        } else {
            open_shells += 1;
            let mut radial_score = 0.0_f64;
            for &fi in &comp {
                let (_, face_centroid, area2_n) = face_orientation_metrics(
                    &out.vertices,
                    &out.faces[fi].vertices,
                    bfs_flip[fi],
                    center,
                );
                radial_score += (face_centroid - center).dot(area2_n);
            }
            if inside {
                radial_score > eps
            } else {
                radial_score < -eps
            }
        };

        for &fi in &comp {
            final_flip[fi] = bfs_flip[fi] ^ invert_comp;
        }
    }

    let mut flipped_faces = 0usize;
    for (fi, &should_flip) in final_flip.iter().enumerate() {
        if should_flip {
            out.faces[fi].vertices.reverse();
            out.faces[fi].uvs.reverse();
            flipped_faces += 1;
        }
    }
    if flipped_faces > 0 {
        out.mark_dirty();
    }

    Ok((
        out,
        RecalculateNormalsReport {
            flipped_faces,
            shell_count,
            closed_shells,
            open_shells,
        },
    ))
}

/// Reverses face winding (flipping outward normals) on all faces or on explicit `face_ids`.
pub fn flip_normals(mesh: &PolyMesh, face_ids: Option<&[FaceId]>) -> Result<PolyMesh, CoreError> {
    if mesh.faces.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let mut out = mesh.clone();
    if let Some(ids) = face_ids {
        if ids.is_empty() {
            return Err(CoreError::OutOfBounds);
        }
        for &fid in ids {
            if fid.0 >= out.faces.len() {
                return Err(CoreError::OutOfBounds);
            }
        }
        for &fid in ids {
            out.faces[fid.0].vertices.reverse();
            out.faces[fid.0].uvs.reverse();
        }
    } else {
        for f in &mut out.faces {
            f.vertices.reverse();
            f.uvs.reverse();
        }
    }
    Ok(out)
}

/// Detailed raycast hit on a `PolyMesh`, including the auto-UV coordinate for 3D texture painting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshRayHit {
    pub face_id: FaceId,
    pub point: Vec3,
    pub normal: Vec3,
    pub uv: [f32; 2],
}

/// Möller–Trumbore raycast returning closest hit face, 3D point, normal, and box-atlas UV.
pub fn raycast_mesh_hit(mesh: &PolyMesh, ray_origin: Vec3, ray_dir: Vec3) -> Option<MeshRayHit> {
    if !ray_origin.is_finite() || !ray_dir.is_finite() {
        return None;
    }
    let dir = ray_dir.normalize_or_zero();
    if dir.length_squared() < 1e-6 {
        return None;
    }

    let (min_b, max_b) = mesh.bounds();
    let mut closest_t = f32::INFINITY;
    let mut best: Option<MeshRayHit> = None;

    for (face_idx, face) in mesh.faces.iter().enumerate() {
        if face.vertices.len() < 3 {
            continue;
        }
        let Some(&p0) = mesh.vertices.get(face.vertices[0]) else {
            continue;
        };
        for fan in 1..(face.vertices.len() - 1) {
            let (Some(&p1), Some(&p2)) = (
                mesh.vertices.get(face.vertices[fan]),
                mesh.vertices.get(face.vertices[fan + 1]),
            ) else {
                continue;
            };
            if let Some(t) = ray_triangle_intersect(ray_origin, dir, p0, p1, p2) {
                if t < closest_t {
                    closest_t = t;
                    let point = ray_origin + dir * t;
                    let normal = (p1 - p0).cross(p2 - p0).normalize_or_zero();
                    let uv = super::super::texture::box_atlas_uv(point, normal, min_b, max_b);
                    best = Some(MeshRayHit {
                        face_id: FaceId(face_idx),
                        point,
                        normal,
                        uv,
                    });
                }
            }
        }
    }

    best
}

/// Möller–Trumbore raycast picking returning the closest hit `FaceId` on `mesh`.
pub fn raycast_mesh_face(mesh: &PolyMesh, ray_origin: Vec3, ray_dir: Vec3) -> Option<FaceId> {
    raycast_mesh_hit(mesh, ray_origin, ray_dir).map(|h| h.face_id)
}

fn ray_triangle_intersect(orig: Vec3, dir: Vec3, v0: Vec3, v1: Vec3, v2: Vec3) -> Option<f32> {
    let eps = 1e-6;
    let e1 = v1 - v0;
    let e2 = v2 - v0;
    let h = dir.cross(e2);
    let a = e1.dot(h);
    if a.abs() < eps {
        return None;
    }
    let f = 1.0 / a;
    let s = orig - v0;
    let u = f * s.dot(h);
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = f * dir.dot(q);
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = f * e2.dot(q);
    (t > eps).then_some(t)
}

/// Counts boundary (unshared) edges across all faces with at least 3 vertices.
pub fn count_mesh_boundary_edges(mesh: &PolyMesh) -> usize {
    let mut counts: BTreeMap<(usize, usize), u32> = BTreeMap::new();
    for face in &mesh.faces {
        let len = face.vertices.len();
        if len < 3 {
            continue;
        }
        for i in 0..len {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % len];
            let key = if a < b { (a, b) } else { (b, a) };
            *counts.entry(key).or_insert(0) += 1;
        }
    }
    counts.values().filter(|&&c| c == 1).count()
}

/// Computes `(centroid, area_weighted_unit_normal)` for face `fi` if all vertex indices are valid.
pub(crate) fn face_centroid_and_normal(mesh: &PolyMesh, fi: usize) -> Option<(Vec3, Vec3)> {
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
    Some((c, area.normalize_or_zero()))
}
