use std::collections::{BTreeMap, VecDeque};

use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};

use super::poly::PolyMesh;
use super::texture::MeshTexture;

/// Alpha blending / cutout mode mapping 1:1 to glTF 2.0 `material.alphaMode`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlphaMode {
    #[default]
    Opaque,
    Mask {
        cutoff: f32,
    },
    Blend,
}

/// Automated NPR / silhouette mesh hygiene & texel-density report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopologyReport {
    pub vertex_count: usize,
    pub face_count: usize,
    pub triangle_count: usize,
    pub sliver_triangles: usize,
    pub degenerate_normals: usize,
    pub non_manifold_edges: usize,
    #[serde(default)]
    pub inconsistent_winding_edges: usize,
    #[serde(default)]
    pub inverted_shell_count: usize,
    pub min_texel_density: f32,
    pub max_texel_density: f32,
    pub texel_density_ratio: f32,
    pub is_clean: bool,
}

/// Computes averaged smooth outline normals per source vertex by merging face normals across
/// spatially coincident vertices (ignoring UV/hard-edge splits) so inverted-hull outlines never
/// crack at sharp corners.
pub fn compute_smooth_outline_normals(mesh: &PolyMesh) -> Vec<Vec3> {
    let quantize = |p: Vec3| -> (i64, i64, i64) {
        (
            (p.x * 10_000.0).round() as i64,
            (p.y * 10_000.0).round() as i64,
            (p.z * 10_000.0).round() as i64,
        )
    };

    let mut accum: BTreeMap<(i64, i64, i64), Vec3> = BTreeMap::new();
    for face in &mesh.faces {
        if face.vertices.len() < 3 {
            continue;
        }
        let Some(&i0) = face.vertices.first() else {
            continue;
        };
        let Some(&p0) = mesh.vertices.get(i0) else {
            continue;
        };
        for fan in 1..(face.vertices.len() - 1) {
            let (Some(&i1), Some(&i2)) = (face.vertices.get(fan), face.vertices.get(fan + 1))
            else {
                continue;
            };
            let (Some(&p1), Some(&p2)) = (mesh.vertices.get(i1), mesh.vertices.get(i2)) else {
                continue;
            };
            let cross = (p1 - p0).cross(p2 - p0);
            if cross.length_squared() >= 1e-10 {
                for p in [p0, p1, p2] {
                    *accum.entry(quantize(p)).or_insert(Vec3::ZERO) += cross;
                }
            }
        }
    }

    mesh.vertices
        .iter()
        .enumerate()
        .map(|(idx, &p)| {
            if let Some(&proxy) = mesh.proxy_normals.get(&idx) {
                let n = proxy.normalize_or_zero();
                if n.length_squared() > 1e-6 {
                    return n;
                }
            }
            let n = accum
                .get(&quantize(p))
                .copied()
                .unwrap_or(Vec3::Y)
                .normalize_or_zero();
            if n.length_squared() > 1e-6 {
                n
            } else {
                Vec3::Y
            }
        })
        .collect()
}

/// Validates mesh silhouette topology (sliver triangles, degenerate normals, non-manifold edges,
/// inconsistent half-edge winding, and inverted closed shells) and measures UV texel-density uniformity.
pub fn validate_mesh_topology(mesh: &PolyMesh) -> TopologyReport {
    // Per undirected edge (min, max): (forward_count where a < b, backward_count where a > b, incident face indices).
    let mut edge_info: BTreeMap<(usize, usize), (u32, u32, Vec<usize>)> = BTreeMap::new();
    let mut sliver_triangles = 0usize;
    let mut degenerate_normals = 0usize;
    let mut triangle_count = 0usize;
    let mut min_td = f32::INFINITY;
    let mut max_td = 0.0_f32;

    let (min_b, max_b) = mesh.bounds();
    let diag_sq = (max_b - min_b).length_squared();
    let min_area2 = if diag_sq.is_finite() && diag_sq > 0.0 {
        (diag_sq * 1e-10).clamp(1e-14, 1e-8)
    } else {
        1e-12
    };

    for (fi, face) in mesh.faces.iter().enumerate() {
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
            let entry = edge_info.entry(key).or_insert_with(|| (0, 0, Vec::new()));
            if is_forward {
                entry.0 += 1;
            } else {
                entry.1 += 1;
            }
            entry.2.push(fi);
        }

        let Some(&i0) = face.vertices.first() else {
            continue;
        };
        let Some(&p0) = mesh.vertices.get(i0) else {
            continue;
        };
        let has_uvs = face.uvs.len() == len;

        for fan in 1..(len - 1) {
            let (Some(&i1), Some(&i2)) = (face.vertices.get(fan), face.vertices.get(fan + 1))
            else {
                continue;
            };
            let (Some(&p1), Some(&p2)) = (mesh.vertices.get(i1), mesh.vertices.get(i2)) else {
                continue;
            };
            triangle_count += 1;
            let cross = (p1 - p0).cross(p2 - p0);
            let area2 = cross.length();
            if !area2.is_finite() || area2 < min_area2 {
                degenerate_normals += 1;
                continue;
            }
            let perim = (p1 - p0).length() + (p2 - p1).length() + (p0 - p2).length();
            let quality = if perim > 1e-9 {
                (0.5 * area2) / (perim * perim)
            } else {
                0.0
            };
            if quality < 1e-3 {
                sliver_triangles += 1;
            }

            let fn_dir = cross / area2;
            let uv0 = if has_uvs {
                face.uvs[0]
            } else {
                super::texture::box_atlas_uv(p0, fn_dir, min_b, max_b)
            };
            let uv1 = if has_uvs {
                face.uvs[fan]
            } else {
                super::texture::box_atlas_uv(p1, fn_dir, min_b, max_b)
            };
            let uv2 = if has_uvs {
                face.uvs[fan + 1]
            } else {
                super::texture::box_atlas_uv(p2, fn_dir, min_b, max_b)
            };
            let uv_area = 0.5
                * ((uv1[0] - uv0[0]) * (uv2[1] - uv0[1]) - (uv2[0] - uv0[0]) * (uv1[1] - uv0[1]))
                    .abs();
            let world_area = 0.5 * area2;
            if world_area > 1e-8 && uv_area > 1e-10 {
                let td = (uv_area / world_area).sqrt();
                min_td = min_td.min(td);
                max_td = max_td.max(td);
            }
        }
    }

    let mut non_manifold_edges = 0usize;
    let mut inconsistent_winding_edges = 0usize;
    let mut face_adj: Vec<Vec<usize>> = vec![Vec::new(); mesh.faces.len()];
    for &(fwd, bwd, ref faces) in edge_info.values() {
        let total = fwd + bwd;
        if total > 2 {
            non_manifold_edges += 1;
        } else if total == 2 && (fwd == 2 || bwd == 2) {
            inconsistent_winding_edges += 1;
        }
        if faces.len() >= 2 {
            let f0 = faces[0];
            for &f1 in &faces[1..] {
                if f0 != f1 {
                    face_adj[f0].push(f1);
                    face_adj[f1].push(f0);
                }
            }
        }
    }

    // Detect closed, consistently-oriented connected components with negative signed volume,
    // distinguishing genuinely inverted shells from valid sealed interior cavities nested inside
    // positive-volume outer shells (e.g. hollowed voxel shells / solidified closed hulls, `#17`).
    struct ClosedShellInfo {
        faces: Vec<usize>,
        min: DVec3,
        max: DVec3,
        sample_point: DVec3,
        signed_vol: f64,
        is_negative: bool,
    }

    let mut closed_shells: Vec<ClosedShellInfo> = Vec::new();
    let mut visited = vec![false; mesh.faces.len()];
    let mut queue = VecDeque::new();
    for seed in 0..mesh.faces.len() {
        if visited[seed] || mesh.faces[seed].vertices.len() < 3 {
            continue;
        }
        visited[seed] = true;
        queue.push_back(seed);
        let mut comp = Vec::new();
        while let Some(u) = queue.pop_front() {
            comp.push(u);
            for &v in &face_adj[u] {
                if !visited[v] && mesh.faces[v].vertices.len() >= 3 {
                    visited[v] = true;
                    queue.push_back(v);
                }
            }
        }

        // A shell is closed & consistently oriented iff every incident edge has fwd == 1 && bwd == 1.
        let mut is_closed_consistent = true;
        let mut sum_pos = DVec3::ZERO;
        let mut pos_count = 0usize;
        let mut comp_min = DVec3::splat(f64::INFINITY);
        let mut comp_max = DVec3::splat(f64::NEG_INFINITY);
        'edge_check: for &fi in &comp {
            let face = &mesh.faces[fi];
            let len = face.vertices.len();
            for e in 0..len {
                let a = face.vertices[e];
                let b = face.vertices[(e + 1) % len];
                if a == b {
                    continue;
                }
                let key = if a < b { (a, b) } else { (b, a) };
                match edge_info.get(&key) {
                    Some(&(1, 1, _)) => {}
                    _ => {
                        is_closed_consistent = false;
                        break 'edge_check;
                    }
                }
            }
            for &vi in &face.vertices {
                if let Some(&p) = mesh.vertices.get(vi) {
                    let dp = p.as_dvec3();
                    sum_pos += dp;
                    pos_count += 1;
                    comp_min = comp_min.min(dp);
                    comp_max = comp_max.max(dp);
                }
            }
        }
        if !is_closed_consistent || pos_count == 0 {
            continue;
        }

        let center = sum_pos / (pos_count as f64);
        let diag = (comp_max - comp_min).length();
        let vol_eps = (diag * diag * diag * 1e-6).max(1e-24);
        let mut signed_vol6 = 0.0_f64;
        let mut sample_point: Option<DVec3> = None;
        for &fi in &comp {
            let face = &mesh.faces[fi];
            let len = face.vertices.len();
            if len < 3 {
                continue;
            }
            let Some(&p0) = mesh.vertices.get(face.vertices[0]) else {
                continue;
            };
            let d0 = p0.as_dvec3();
            let q0 = d0 - center;
            for fan in 1..(len - 1) {
                let (Some(&p1), Some(&p2)) = (
                    mesh.vertices.get(face.vertices[fan]),
                    mesh.vertices.get(face.vertices[fan + 1]),
                ) else {
                    continue;
                };
                let d1 = p1.as_dvec3();
                let d2 = p2.as_dvec3();
                if sample_point.is_none() && (d1 - d0).cross(d2 - d0).length_squared() > 1e-20 {
                    sample_point = Some((d0 + d1 + d2) / 3.0);
                }
                let q1 = d1 - center;
                let q2 = d2 - center;
                signed_vol6 += q0.dot(q1.cross(q2));
            }
        }
        let signed_vol = signed_vol6 / 6.0;
        if signed_vol.is_finite() {
            closed_shells.push(ClosedShellInfo {
                faces: comp,
                min: comp_min,
                max: comp_max,
                sample_point: sample_point.unwrap_or(center),
                signed_vol,
                is_negative: signed_vol < -vol_eps,
            });
        }
    }

    let point_strictly_inside_shell = |pt: DVec3, shell: &ClosedShellInfo| -> bool {
        let pad = ((shell.max - shell.min).length() * 1e-5).max(1e-7);
        if pt.x < shell.min.x - pad
            || pt.x > shell.max.x + pad
            || pt.y < shell.min.y - pad
            || pt.y > shell.max.y + pad
            || pt.z < shell.min.z - pad
            || pt.z > shell.max.z + pad
        {
            return false;
        }
        // Cast 3 non-axis-aligned rays and take majority odd-parity vote so edge/vertex grazes never flip parity.
        let ray_dirs = [
            DVec3::new(0.731_042, 0.517_813, 0.444_349).normalize(),
            DVec3::new(-0.412_917, 0.809_341, 0.417_692).normalize(),
            DVec3::new(0.389_541, -0.461_209, 0.797_210).normalize(),
        ];
        let mut inside_votes = 0usize;
        for dir in ray_dirs {
            let mut hits = 0usize;
            for &fi in &shell.faces {
                let face = &mesh.faces[fi];
                let len = face.vertices.len();
                if len < 3 {
                    continue;
                }
                let Some(&v0) = mesh.vertices.get(face.vertices[0]) else {
                    continue;
                };
                let a = v0.as_dvec3();
                for fan in 1..(len - 1) {
                    let (Some(&v1), Some(&v2)) = (
                        mesh.vertices.get(face.vertices[fan]),
                        mesh.vertices.get(face.vertices[fan + 1]),
                    ) else {
                        continue;
                    };
                    let b = v1.as_dvec3();
                    let c = v2.as_dvec3();
                    let e1 = b - a;
                    let e2 = c - a;
                    let h = dir.cross(e2);
                    let det = e1.dot(h);
                    if det.abs() < 1e-12 {
                        continue;
                    }
                    let inv_det = 1.0 / det;
                    let s = pt - a;
                    let u = inv_det * s.dot(h);
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let q = s.cross(e1);
                    let v = inv_det * dir.dot(q);
                    if v < 0.0 || u + v > 1.0 {
                        continue;
                    }
                    let t = inv_det * e2.dot(q);
                    if t > 1e-8 {
                        hits += 1;
                    }
                }
            }
            if hits % 2 == 1 {
                inside_votes += 1;
            }
        }
        inside_votes >= 2
    };

    let mut inverted_shell_count = 0usize;
    for (idx, shell) in closed_shells.iter().enumerate() {
        if !shell.is_negative {
            continue;
        }
        let mut pos_enclosing = 0usize;
        let mut neg_enclosing = 0usize;
        for (other_idx, other) in closed_shells.iter().enumerate() {
            if other_idx == idx || other.signed_vol.abs() <= shell.signed_vol.abs() {
                continue;
            }
            if point_strictly_inside_shell(shell.sample_point, other) {
                if other.is_negative {
                    neg_enclosing += 1;
                } else {
                    pos_enclosing += 1;
                }
            }
        }
        if pos_enclosing <= neg_enclosing {
            inverted_shell_count += 1;
        }
    }

    let (min_td, max_td, ratio) = if min_td.is_finite() && max_td > 0.0 {
        (min_td, max_td, max_td / min_td.max(1e-6))
    } else {
        (0.0, 0.0, 1.0)
    };

    TopologyReport {
        vertex_count: mesh.vertices.len(),
        face_count: mesh.faces.len(),
        triangle_count,
        sliver_triangles,
        degenerate_normals,
        non_manifold_edges,
        inconsistent_winding_edges,
        inverted_shell_count,
        min_texel_density: min_td,
        max_texel_density: max_td,
        texel_density_ratio: ratio,
        is_clean: sliver_triangles == 0
            && degenerate_normals == 0
            && non_manifold_edges == 0
            && inconsistent_winding_edges == 0
            && inverted_shell_count == 0,
    }
}

/// Automatic UV gutter dilation: bleeds opaque pixels (`alpha > 0`) outward into transparent
/// gutter pixels for `passes` iterations so mipmapping never bleeds black UV borders.
pub fn dilate_rgba_texture(tex: &MeshTexture, passes: u32) -> MeshTexture {
    if passes == 0 || tex.width == 0 || tex.height == 0 {
        return tex.clone();
    }
    let w = tex.width as i32;
    let h = tex.height as i32;
    let Some(expected) = (tex.width as usize)
        .checked_mul(tex.height as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return tex.clone();
    };
    if tex.rgba.len() < expected {
        return tex.clone();
    }

    let mut cur = tex.rgba[..expected].to_vec();
    let mut next = cur.clone();
    const OFFSETS: [(i32, i32); 8] = [
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
        (-1, -1),
        (1, -1),
        (-1, 1),
        (1, 1),
    ];

    for _ in 0..passes.clamp(0, 16) {
        let mut changed = false;
        for y in 0..h {
            for x in 0..w {
                let off = ((y as usize) * (w as usize) + (x as usize)) * 4;
                if cur[off + 3] > 0 {
                    continue;
                }
                let mut sr = 0u32;
                let mut sg = 0u32;
                let mut sb = 0u32;
                let mut cnt = 0u32;
                for (dx, dy) in OFFSETS {
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx >= 0 && nx < w && ny >= 0 && ny < h {
                        let noff = ((ny as usize) * (w as usize) + (nx as usize)) * 4;
                        if cur[noff + 3] > 0 {
                            sr += u32::from(cur[noff]);
                            sg += u32::from(cur[noff + 1]);
                            sb += u32::from(cur[noff + 2]);
                            cnt += 1;
                        }
                    }
                }
                if let (Some(r), Some(g), Some(b)) = (
                    sr.checked_div(cnt),
                    sg.checked_div(cnt),
                    sb.checked_div(cnt),
                ) {
                    next[off] = r as u8;
                    next[off + 1] = g as u8;
                    next[off + 2] = b as u8;
                    next[off + 3] = 255;
                    changed = true;
                }
            }
        }
        cur.copy_from_slice(&next);
        if !changed {
            break;
        }
    }

    MeshTexture {
        width: tex.width,
        height: tex.height,
        rgba: cur,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::nano::PrimitiveKind;
    use crate::mesh::ops::create_primitive;
    use crate::palette::PaletteIndex;

    #[test]
    fn smooth_outline_normals_and_topology_report_on_cube() {
        let mat = PaletteIndex::new(3).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let normals = compute_smooth_outline_normals(&cube);
        assert_eq!(normals.len(), cube.vertices.len());
        // Corner vertex (0.5, 1.0, 0.5) should point diagonally outward ~(1,1,1)/sqrt(3).
        let corner_n = normals[2];
        assert!(corner_n.x > 0.4 && corner_n.y > 0.4 && corner_n.z > 0.4);

        let report = validate_mesh_topology(&cube);
        assert!(report.is_clean);
        assert_eq!(report.triangle_count, 12);
        assert_eq!(report.non_manifold_edges, 0);
        assert!(report.texel_density_ratio >= 1.0);
    }

    #[test]
    fn dilate_rgba_bleeds_opaque_pixel_into_transparent_neighbors() {
        let mut tex = MeshTexture::solid(16, 16, crate::palette::Rgba8::rgba(0, 0, 0, 0));
        let center = (8 * 16 + 8) * 4;
        tex.rgba[center..center + 4].copy_from_slice(&[200, 100, 50, 255]);
        let dilated = dilate_rgba_texture(&tex, 2);
        let neighbor = (8 * 16 + 10) * 4;
        assert_eq!(&dilated.rgba[neighbor..neighbor + 4], &[200, 100, 50, 255]);
    }
}
