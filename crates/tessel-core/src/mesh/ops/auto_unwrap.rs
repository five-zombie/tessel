use std::collections::{BTreeMap, BTreeSet, VecDeque};

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::lowpoly::LowPolyMesh;
use crate::mesh::polyguard::ABSOLUTE_POLYGUARD_MAX_TRIANGLES;
use crate::mesh::texture::MAX_MESH_TEX_SIZE;
use crate::mesh::uv_seam::canonical_edge;

/// Default dihedral angle limit in degrees for `mesh_unwrap_auto` (matches Blender Smart UV Project) (`D2c`).
pub const DEFAULT_AUTO_UNWRAP_ANGLE_DEG: f32 = 66.0;
/// Minimum permitted angle limit in degrees (`D2c`).
pub const MIN_AUTO_UNWRAP_ANGLE_DEG: f32 = 5.0;
/// Maximum permitted angle limit in degrees (`D2c`).
pub const MAX_AUTO_UNWRAP_ANGLE_DEG: f32 = 175.0;
/// Default UV margin between packed islands in normalized `[0, 1]` UV space (`D2c`).
pub const DEFAULT_AUTO_UNWRAP_MARGIN: f32 = 0.01;
/// Maximum UV margin between packed islands (`D2c`).
pub const MAX_AUTO_UNWRAP_MARGIN: f32 = 0.05;
/// Triangle count threshold above which LSCM chart flattening fans out across islands via Rayon (`AR4.3`, `au-026`).
pub const PARALLEL_LSCM_TRIANGLE_THRESHOLD: usize = 30_000;
/// Default target texture size in pixels when `AutoUnwrapParams::margin_px` is supplied without `target_texture_size` (`AR4.3`).
pub const DEFAULT_MARGIN_TARGET_TEXTURE_SIZE: u32 = 1024;

const MAX_CHART_FACES: usize = 4_096;
const MAX_CHART_CONE_DEG: f32 = 82.0;
const MAX_BISECT_DEPTH: usize = 16;

fn default_angle_limit_deg() -> f32 {
    DEFAULT_AUTO_UNWRAP_ANGLE_DEG
}

fn default_island_margin() -> f32 {
    DEFAULT_AUTO_UNWRAP_MARGIN
}

fn default_true() -> bool {
    true
}

/// Parameters controlling angle-based automatic UV unwrapping and island packing (`D2c`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AutoUnwrapParams {
    /// Dihedral angle threshold in degrees (`5.0..=175.0`, default `66.0`).
    /// Adjacent faces whose normals differ by more than this threshold are split across a UV seam.
    #[serde(default = "default_angle_limit_deg")]
    pub angle_limit_deg: f32,
    /// Padding margin between packed UV islands in normalized `[0, 1]` UV units (`0.0..=0.05`, default `0.01`).
    #[serde(default = "default_island_margin")]
    pub island_margin: f32,
    /// When `true` (default), flattens curved multi-face charts with LSCM (Least-Squares Conformal Maps)
    /// and automatically falls back/splits on foldovers to guarantee zero self-overlap.
    #[serde(default = "default_true")]
    pub conformal: bool,
    /// When `true` (default), equalizes world-to-UV texel density across all islands before packing.
    #[serde(default = "default_true")]
    pub normalize_texel_density: bool,
    /// When `true` (default), honors any explicit manual `mesh.uv_seams` as additional hard chart cuts.
    #[serde(default = "default_true")]
    pub respect_manual_seams: bool,
    /// When `true` (default `false`), writes the detected chart boundary edges into `mesh.uv_seams`.
    #[serde(default)]
    pub write_seams: bool,
    /// Optional target pixel margin between packed UV islands (`0.0..=128.0`, `AR4.3`, `au-026`).
    /// When `Some(px)`, computes normalized margin `px / target_texture_size` (clamped to `0.0..=MAX_AUTO_UNWRAP_MARGIN`).
    #[serde(default)]
    pub margin_px: Option<f32>,
    /// Target texture resolution in pixels (`16..=4096`, default `1024`) paired with `margin_px` (`AR4.3`).
    #[serde(default)]
    pub target_texture_size: Option<u32>,
}

impl Default for AutoUnwrapParams {
    fn default() -> Self {
        Self {
            angle_limit_deg: default_angle_limit_deg(),
            island_margin: default_island_margin(),
            conformal: true,
            normalize_texel_density: true,
            respect_manual_seams: true,
            write_seams: false,
            margin_px: None,
            target_texture_size: None,
        }
    }
}

impl AutoUnwrapParams {
    /// Resolves the effective normalized `[0, 1]` UV island margin, honoring `margin_px` against
    /// `target_texture_size` when provided (`AR4.3`).
    pub fn effective_island_margin(&self) -> Result<f32, CoreError> {
        if let Some(px) = self.margin_px {
            if !px.is_finite() || !(0.0..=128.0).contains(&px) {
                return Err(CoreError::OutOfBounds);
            }
            let tex_size = self
                .target_texture_size
                .unwrap_or(DEFAULT_MARGIN_TARGET_TEXTURE_SIZE);
            if !(16..=MAX_MESH_TEX_SIZE).contains(&tex_size) {
                return Err(CoreError::OutOfBounds);
            }
            Ok((px / tex_size as f32).clamp(0.0, MAX_AUTO_UNWRAP_MARGIN))
        } else {
            if !self.island_margin.is_finite()
                || !(0.0..=MAX_AUTO_UNWRAP_MARGIN).contains(&self.island_margin)
            {
                return Err(CoreError::OutOfBounds);
            }
            Ok(self.island_margin)
        }
    }
}

/// Diagnostic summary returned by [`auto_unwrap_mesh`] (`D2c`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AutoUnwrapReport {
    pub face_count: usize,
    pub island_count: usize,
    pub seam_edge_count: usize,
    /// Fraction of `[0, 1] x [0, 1]` UV area covered by unwrapped triangles (`0.0..=1.0`).
    pub uv_coverage: f32,
    /// Maximum relative scale/stretch ratio across unwrapped faces (`>= 1.0`, `1.0` = isometric).
    pub max_stretch: f32,
    /// Verified number of UV triangles with strict interior overlap (target: `0`).
    pub overlapping_triangles: usize,
    /// Number of curved islands flattened using LSCM conformal mapping.
    pub used_conformal_islands: usize,
    /// Number of curved/overhanging charts split to eliminate self-overlaps.
    pub split_overlap_islands: usize,
}

#[derive(Debug, Clone)]
struct FaceGeom {
    normal: Vec3,
    centroid: Vec3,
    area_3d: f32,
}

#[derive(Debug, Clone)]
struct FlattenedChart {
    /// Original mesh face indices in this chart.
    faces: Vec<usize>,
    /// Per-face corner UVs aligned with `mesh.faces[fi].vertices`.
    face_uvs: Vec<Vec<Vec2>>,
    /// Total 3D surface area of the chart.
    area_3d: f32,
    /// Total 2D UV area of the chart.
    area_uv: f32,
    /// Bounding box min after optimal 2D rotation.
    min: Vec2,
    /// Bounding box extent `(width, height)` after optimal 2D rotation.
    size: Vec2,
    used_conformal: bool,
}

#[derive(Debug, Clone, Copy)]
struct UvTri {
    a: Vec2,
    b: Vec2,
    c: Vec2,
    min: Vec2,
    max: Vec2,
}

impl UvTri {
    fn from_pts(a: Vec2, b: Vec2, c: Vec2) -> Self {
        Self {
            a,
            b,
            c,
            min: a.min(b).min(c),
            max: a.max(b).max(c),
        }
    }

    fn signed_area(&self) -> f32 {
        0.5 * ((self.b.x - self.a.x) * (self.c.y - self.a.y)
            - (self.b.y - self.a.y) * (self.c.x - self.a.x))
    }
}

/// Automatically unwraps `mesh` into non-overlapping UV islands using angle-based chart
/// segmentation, LSCM conformal flattening (with foldover/self-overlap auto-splitting),
/// minimum-area OBB orientation, optional texel-density equalization, and Skyline island packing (`D2c`).
pub fn auto_unwrap_mesh(
    mesh: &mut LowPolyMesh,
    params: &AutoUnwrapParams,
) -> Result<AutoUnwrapReport, CoreError> {
    if !params.angle_limit_deg.is_finite()
        || !(MIN_AUTO_UNWRAP_ANGLE_DEG..=MAX_AUTO_UNWRAP_ANGLE_DEG)
            .contains(&params.angle_limit_deg)
    {
        return Err(CoreError::OutOfBounds);
    }
    let effective_margin = params.effective_island_margin()?;

    let tri_count = mesh.triangle_count();
    if tri_count > ABSOLUTE_POLYGUARD_MAX_TRIANGLES {
        return Err(CoreError::PolycountGuardExceeded {
            operation: "mesh_unwrap_auto".into(),
            estimated: tri_count as u64,
            limit: ABSOLUTE_POLYGUARD_MAX_TRIANGLES as u64,
            reason: format!(
                "mesh has {tri_count} triangles, exceeding auto-unwrap ceiling {ABSOLUTE_POLYGUARD_MAX_TRIANGLES}; decimate first"
            ),
        });
    }

    if mesh.faces.is_empty() {
        return Ok(AutoUnwrapReport {
            face_count: 0,
            island_count: 0,
            seam_edge_count: 0,
            uv_coverage: 0.0,
            max_stretch: 1.0,
            overlapping_triangles: 0,
            used_conformal_islands: 0,
            split_overlap_islands: 0,
        });
    }

    let face_geoms = compute_face_geoms(mesh);
    let raw_charts = segment_charts_by_angle(mesh, &face_geoms, params);

    let mut flattened: Vec<FlattenedChart> = Vec::with_capacity(raw_charts.len());
    let mut split_overlap_islands = 0usize;

    flatten_charts_maybe_parallel(
        mesh,
        &face_geoms,
        &raw_charts,
        tri_count,
        params.conformal,
        &mut flattened,
        &mut split_overlap_islands,
    );

    // Orient each island to its minimum-area 2D bounding box and equalize texel density if requested.
    let mut used_conformal_islands = 0usize;
    for chart in &mut flattened {
        if chart.used_conformal {
            used_conformal_islands += 1;
        }
        orient_chart_min_obb(chart);
        if params.normalize_texel_density && chart.area_3d > 1e-10 && chart.area_uv > 1e-10 {
            let scale = (chart.area_3d / chart.area_uv).sqrt().clamp(1e-4, 1e4);
            scale_chart_uvs(chart, scale);
        }
        recompute_chart_bounds(chart);
    }

    // Pack all islands with strict inter-island margin into [0, 1] x [0, 1].
    pack_charts_skyline(&mut flattened, effective_margin);

    // Write final per-corner UVs onto the mesh faces.
    let mut face_to_chart = vec![usize::MAX; mesh.faces.len()];
    for (ci, chart) in flattened.iter().enumerate() {
        for (&fi, uvs) in chart.faces.iter().zip(&chart.face_uvs) {
            face_to_chart[fi] = ci;
            mesh.faces[fi].uvs = uvs
                .iter()
                .map(|v| [v.x.clamp(0.0, 1.0), v.y.clamp(0.0, 1.0)])
                .collect();
        }
    }

    // Detect chart boundary seam edges deterministically.
    let detected_seams = collect_chart_seam_edges(mesh, &face_to_chart);
    let seam_edge_count = detected_seams.len();
    if params.write_seams {
        mesh.uv_seams = detected_seams;
    }

    mesh.mark_dirty();

    // Compute final coverage, stretch, and exact overlap audit.
    let (uv_coverage, max_stretch, overlapping_triangles) = audit_unwrapped_uvs(mesh, &face_geoms);

    Ok(AutoUnwrapReport {
        face_count: mesh.faces.len(),
        island_count: flattened.len(),
        seam_edge_count,
        uv_coverage,
        max_stretch,
        overlapping_triangles,
        used_conformal_islands,
        split_overlap_islands,
    })
}

/// Flattens all segmented UV charts deterministically, fanning out across islands via Rayon when
/// the optional `parallel` feature is enabled and `tri_count > PARALLEL_LSCM_TRIANGLE_THRESHOLD` (`AR4.3`).
fn flatten_charts_maybe_parallel(
    mesh: &LowPolyMesh,
    face_geoms: &[FaceGeom],
    raw_charts: &[Vec<usize>],
    tri_count: usize,
    conformal: bool,
    out: &mut Vec<FlattenedChart>,
    split_count: &mut usize,
) {
    #[cfg(feature = "parallel")]
    if tri_count > PARALLEL_LSCM_TRIANGLE_THRESHOLD && raw_charts.len() >= 2 {
        use rayon::prelude::*;
        let per_chart: Vec<(Vec<FlattenedChart>, usize)> = raw_charts
            .par_iter()
            .map(|chart_faces| {
                let mut local_out = Vec::new();
                let mut local_splits = 0usize;
                flatten_chart_recursive(
                    mesh,
                    face_geoms,
                    chart_faces,
                    conformal,
                    0,
                    &mut local_out,
                    &mut local_splits,
                );
                (local_out, local_splits)
            })
            .collect();
        for (mut local_out, local_splits) in per_chart {
            *split_count += local_splits;
            out.append(&mut local_out);
        }
        return;
    }

    let _ = tri_count;
    for chart_faces in raw_charts {
        flatten_chart_recursive(
            mesh,
            face_geoms,
            chart_faces,
            conformal,
            0,
            out,
            split_count,
        );
    }
}

/// Audits the current UV layout of `mesh` (UV island count, boundary seam count, `[0, 1]` coverage,
/// max stretch, and exact overlapping UV triangle count) without mutating `mesh` (`D2c`).
pub fn audit_mesh_uvs(mesh: &LowPolyMesh) -> AutoUnwrapReport {
    if mesh.faces.is_empty() {
        return AutoUnwrapReport {
            face_count: 0,
            island_count: 0,
            seam_edge_count: 0,
            uv_coverage: 0.0,
            max_stretch: 1.0,
            overlapping_triangles: 0,
            used_conformal_islands: 0,
            split_overlap_islands: 0,
        };
    }
    let geoms = compute_face_geoms(mesh);
    let (uv_coverage, max_stretch, overlapping_triangles) = audit_unwrapped_uvs(mesh, &geoms);

    // Count UV-connected face islands (two adjacent faces share an island iff their shared edge
    // endpoints coincide in UV space within 1e-3).
    type EdgeCornerList = Vec<(usize, usize, usize)>;
    let mut edge_map: BTreeMap<(usize, usize), EdgeCornerList> = BTreeMap::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        for k in 0..n {
            let e = canonical_edge(face.vertices[k], face.vertices[(k + 1) % n]);
            edge_map.entry(e).or_default().push((fi, k, (k + 1) % n));
        }
    }
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); mesh.faces.len()];
    let mut seam_edge_count = 0usize;
    for incident in edge_map.values() {
        if incident.len() < 2 {
            continue;
        }
        let mut any_split = false;
        for i in 0..incident.len() {
            for j in (i + 1)..incident.len() {
                let (f1, k1a, k1b) = incident[i];
                let (f2, k2a, k2b) = incident[j];
                if f1 == f2 {
                    continue;
                }
                let u1 = &mesh.faces[f1].uvs;
                let u2 = &mesh.faces[f2].uvs;
                let connected =
                    if k1a < u1.len() && k1b < u1.len() && k2a < u2.len() && k2b < u2.len() {
                        let a1 = Vec2::from_array(u1[k1a]);
                        let b1 = Vec2::from_array(u1[k1b]);
                        let a2 = Vec2::from_array(u2[k2a]);
                        let b2 = Vec2::from_array(u2[k2b]);
                        (a1.distance(a2) < 1e-3 && b1.distance(b2) < 1e-3)
                            || (a1.distance(b2) < 1e-3 && b1.distance(a2) < 1e-3)
                    } else {
                        false
                    };
                if connected {
                    adj[f1].push(f2);
                    adj[f2].push(f1);
                } else {
                    any_split = true;
                }
            }
        }
        if any_split {
            seam_edge_count += 1;
        }
    }

    let mut visited = vec![false; mesh.faces.len()];
    let mut island_count = 0usize;
    for start in 0..mesh.faces.len() {
        if visited[start] || mesh.faces[start].vertices.len() < 3 {
            continue;
        }
        island_count += 1;
        visited[start] = true;
        let mut q = VecDeque::new();
        q.push_back(start);
        while let Some(cur) = q.pop_front() {
            for &nxt in &adj[cur] {
                if !visited[nxt] {
                    visited[nxt] = true;
                    q.push_back(nxt);
                }
            }
        }
    }

    AutoUnwrapReport {
        face_count: mesh.faces.len(),
        island_count,
        seam_edge_count,
        uv_coverage,
        max_stretch,
        overlapping_triangles,
        used_conformal_islands: 0,
        split_overlap_islands: 0,
    }
}

fn compute_face_geoms(mesh: &LowPolyMesh) -> Vec<FaceGeom> {
    let mut out = Vec::with_capacity(mesh.faces.len());
    for face in &mesh.faces {
        let len = face.vertices.len();
        if len < 3 {
            out.push(FaceGeom {
                normal: Vec3::Y,
                centroid: Vec3::ZERO,
                area_3d: 0.0,
            });
            continue;
        }
        let mut centroid = Vec3::ZERO;
        let mut valid_count = 0usize;
        for &vi in &face.vertices {
            if let Some(&p) = mesh.vertices.get(vi) {
                centroid += p;
                valid_count += 1;
            }
        }
        if valid_count > 0 {
            centroid /= valid_count as f32;
        }
        let Some(&p0) = mesh.vertices.get(face.vertices[0]) else {
            out.push(FaceGeom {
                normal: Vec3::Y,
                centroid,
                area_3d: 0.0,
            });
            continue;
        };
        let mut cross_sum = Vec3::ZERO;
        let mut area_3d = 0.0f32;
        for k in 1..(len - 1) {
            let (Some(&p1), Some(&p2)) = (
                mesh.vertices.get(face.vertices[k]),
                mesh.vertices.get(face.vertices[k + 1]),
            ) else {
                continue;
            };
            let c = (p1 - p0).cross(p2 - p0);
            if c.is_finite() {
                let mag = c.length();
                area_3d += 0.5 * mag;
                cross_sum += c;
            }
        }
        let normal = if cross_sum.length_squared() > 1e-12 {
            cross_sum.normalize()
        } else {
            Vec3::Y
        };
        out.push(FaceGeom {
            normal,
            centroid,
            area_3d,
        });
    }
    out
}

/// Segments mesh faces into open, cone-bounded charts separated by dihedral angles exceeding
/// `params.angle_limit_deg`, non-manifold edges, and optional manual seams.
fn segment_charts_by_angle(
    mesh: &LowPolyMesh,
    geoms: &[FaceGeom],
    params: &AutoUnwrapParams,
) -> Vec<Vec<usize>> {
    let face_count = mesh.faces.len();
    let manual_seams: BTreeSet<(usize, usize)> = if params.respect_manual_seams {
        mesh.uv_seams
            .iter()
            .map(|&(a, b)| canonical_edge(a, b))
            .collect()
    } else {
        BTreeSet::new()
    };

    let mut edge_faces: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        for k in 0..n {
            let edge = canonical_edge(face.vertices[k], face.vertices[(k + 1) % n]);
            if manual_seams.contains(&edge) {
                continue;
            }
            edge_faces.entry(edge).or_default().push(fi);
        }
    }

    let cos_dihedral = params.angle_limit_deg.to_radians().cos();
    let cos_cone = params
        .angle_limit_deg
        .min(MAX_CHART_CONE_DEG)
        .to_radians()
        .cos();

    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); face_count];
    for incident in edge_faces.values() {
        // Only cross clean manifold edges shared by exactly 2 faces.
        if incident.len() != 2 {
            continue;
        }
        let f1 = incident[0];
        let f2 = incident[1];
        if f1 == f2 {
            continue;
        }
        if geoms[f1].normal.dot(geoms[f2].normal) >= cos_dihedral - 1e-5 {
            adj[f1].push(f2);
            adj[f2].push(f1);
        }
    }
    for list in &mut adj {
        list.sort_unstable();
        list.dedup();
    }

    // Deterministic seed order: largest faces first, tie-break by face index.
    let mut seed_order: Vec<usize> = (0..face_count)
        .filter(|&fi| mesh.faces[fi].vertices.len() >= 3)
        .collect();
    seed_order.sort_by(|&a, &b| {
        geoms[b]
            .area_3d
            .total_cmp(&geoms[a].area_3d)
            .then_with(|| a.cmp(&b))
    });

    let mut visited = vec![false; face_count];
    let mut charts: Vec<Vec<usize>> = Vec::new();

    for seed in seed_order {
        if visited[seed] {
            continue;
        }
        visited[seed] = true;
        let mut chart = vec![seed];
        let mut normal_sum = geoms[seed].normal * geoms[seed].area_3d.max(1e-6);
        let mut queue = VecDeque::new();
        queue.push_back(seed);

        while let Some(cur) = queue.pop_front() {
            if chart.len() >= MAX_CHART_FACES {
                break;
            }
            let avg_n = if normal_sum.length_squared() > 1e-12 {
                normal_sum.normalize()
            } else {
                geoms[seed].normal
            };
            for &nxt in &adj[cur] {
                if visited[nxt] || chart.len() >= MAX_CHART_FACES {
                    continue;
                }
                if avg_n.dot(geoms[nxt].normal) >= cos_cone - 1e-5 {
                    visited[nxt] = true;
                    chart.push(nxt);
                    normal_sum += geoms[nxt].normal * geoms[nxt].area_3d.max(1e-6);
                    queue.push_back(nxt);
                }
            }
        }
        chart.sort_unstable();
        charts.push(chart);
    }

    charts
}

fn chart_tangent_frame(geoms: &[FaceGeom], faces: &[usize]) -> (Vec3, Vec3, Vec3) {
    let mut avg_n = Vec3::ZERO;
    for &fi in faces {
        avg_n += geoms[fi].normal * geoms[fi].area_3d.max(1e-6);
    }
    let n = if avg_n.length_squared() > 1e-10 {
        avg_n.normalize()
    } else {
        Vec3::Y
    };
    let up = if n.y.abs() > 0.9 { Vec3::Z } else { Vec3::Y };
    let t = up.cross(n).normalize_or_zero();
    let b = n.cross(t).normalize_or_zero();
    (t, b, n)
}

fn flatten_chart_planar(mesh: &LowPolyMesh, geoms: &[FaceGeom], faces: &[usize]) -> FlattenedChart {
    let (t, b, _) = chart_tangent_frame(geoms, faces);
    let mut face_uvs = Vec::with_capacity(faces.len());
    let mut area_3d = 0.0f32;
    let mut area_uv = 0.0f32;

    for &fi in faces {
        area_3d += geoms[fi].area_3d;
        let verts = &mesh.faces[fi].vertices;
        let mut uvs = Vec::with_capacity(verts.len());
        for &vi in verts {
            let p = mesh.vertices.get(vi).copied().unwrap_or(Vec3::ZERO);
            uvs.push(Vec2::new(p.dot(t), p.dot(b)));
        }
        area_uv += polygon_uv_area(&uvs);
        face_uvs.push(uvs);
    }

    let mut chart = FlattenedChart {
        faces: faces.to_vec(),
        face_uvs,
        area_3d,
        area_uv,
        min: Vec2::ZERO,
        size: Vec2::ONE,
        used_conformal: false,
    };
    ensure_positive_winding(&mut chart);
    recompute_chart_bounds(&mut chart);
    chart
}

/// Attempts LSCM (Least-Squares Conformal Maps) flattening of a curved chart using pinned
/// farthest boundary vertices and a sparse Jacobi-Preconditioned Conjugate Gradient solver.
fn try_flatten_chart_lscm(
    mesh: &LowPolyMesh,
    geoms: &[FaceGeom],
    faces: &[usize],
) -> Option<FlattenedChart> {
    if faces.len() < 2 {
        return None;
    }

    // Skip LSCM for nearly flat charts where rigid tangent projection is already exact isometric.
    let (t_axis, b_axis, avg_n) = chart_tangent_frame(geoms, faces);
    let min_dot = faces
        .iter()
        .map(|&fi| geoms[fi].normal.dot(avg_n))
        .fold(1.0f32, f32::min);
    if min_dot > 0.999 {
        return None;
    }

    // Build deterministic local vertex index table and triangulate chart faces.
    let mut global_to_local: BTreeMap<usize, usize> = BTreeMap::new();
    let mut local_pos: Vec<Vec3> = Vec::new();
    let mut tris: Vec<[usize; 3]> = Vec::new();
    let mut edge_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();

    for &fi in faces {
        let fv = &mesh.faces[fi].vertices;
        let n = fv.len();
        if n < 3 {
            continue;
        }
        let mut local_ring = Vec::with_capacity(n);
        for &gvi in fv {
            let lvi = *global_to_local.entry(gvi).or_insert_with(|| {
                let idx = local_pos.len();
                local_pos.push(mesh.vertices.get(gvi).copied().unwrap_or(Vec3::ZERO));
                idx
            });
            local_ring.push(lvi);
        }
        for k in 0..n {
            let e = canonical_edge(local_ring[k], local_ring[(k + 1) % n]);
            *edge_counts.entry(e).or_insert(0) += 1;
        }
        for k in 1..(n - 1) {
            tris.push([local_ring[0], local_ring[k], local_ring[k + 1]]);
        }
    }

    let v_count = local_pos.len();
    if v_count < 4 || tris.len() < 2 {
        return None;
    }

    // Verify all local vertices belong to one connected component (LSCM requires connectivity to pins).
    let mut vert_adj: Vec<Vec<usize>> = vec![Vec::new(); v_count];
    for &(a, b) in edge_counts.keys() {
        vert_adj[a].push(b);
        vert_adj[b].push(a);
    }
    let mut seen_v = vec![false; v_count];
    let mut q = VecDeque::new();
    seen_v[0] = true;
    q.push_back(0usize);
    let mut reached = 0usize;
    while let Some(u) = q.pop_front() {
        reached += 1;
        for &w in &vert_adj[u] {
            if !seen_v[w] {
                seen_v[w] = true;
                q.push_back(w);
            }
        }
    }
    if reached != v_count {
        return None;
    }

    // Collect boundary vertices (incident to an edge appearing once in this chart).
    let mut boundary_set = BTreeSet::new();
    for (&(a, b), &cnt) in &edge_counts {
        if cnt == 1 {
            boundary_set.insert(a);
            boundary_set.insert(b);
        }
    }
    if boundary_set.len() < 2 {
        return None;
    }
    let boundary_verts: Vec<usize> = boundary_set.into_iter().collect();

    // Pick two farthest boundary vertices as conformal pins (O(B) extremal pre-filter if large).
    let candidates: Vec<usize> = if boundary_verts.len() <= 128 {
        boundary_verts
    } else {
        const PROBE_DIRS: [Vec3; 7] = [
            Vec3::X,
            Vec3::Y,
            Vec3::Z,
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(1.0, 0.0, 1.0),
            Vec3::new(0.0, 1.0, 1.0),
            Vec3::new(1.0, 1.0, 1.0),
        ];
        let mut extreme = BTreeSet::new();
        for dir in PROBE_DIRS {
            let mut min_v = boundary_verts[0];
            let mut max_v = boundary_verts[0];
            let mut min_d = f32::INFINITY;
            let mut max_d = f32::NEG_INFINITY;
            for &vi in &boundary_verts {
                let d = local_pos[vi].dot(dir);
                if d < min_d {
                    min_d = d;
                    min_v = vi;
                }
                if d > max_d {
                    max_d = d;
                    max_v = vi;
                }
            }
            extreme.insert(min_v);
            extreme.insert(max_v);
        }
        extreme.into_iter().collect()
    };

    let mut pin_a = candidates[0];
    let mut pin_b = candidates[1];
    let mut best_dist_sq = -1.0f32;
    for i in 0..candidates.len() {
        for j in (i + 1)..candidates.len() {
            let a = candidates[i];
            let b = candidates[j];
            let d2 = local_pos[a].distance_squared(local_pos[b]);
            if d2 > best_dist_sq {
                best_dist_sq = d2;
                pin_a = a;
                pin_b = b;
            }
        }
    }
    if !best_dist_sq.is_finite() || best_dist_sq < 1e-10 {
        return None;
    }

    // Initial guess & pin coordinates from tangent-plane projection.
    let init_uv: Vec<Vec2> = local_pos
        .iter()
        .map(|&p| Vec2::new(p.dot(t_axis), p.dot(b_axis)))
        .collect();
    let pin_a_uv = init_uv[pin_a];
    let mut pin_b_uv = init_uv[pin_b];
    if pin_a_uv.distance_squared(pin_b_uv) < 1e-10 {
        pin_b_uv = pin_a_uv + Vec2::new(best_dist_sq.sqrt(), 0.0);
    }

    // Map each non-pinned vertex to a compact free-variable index `0..free_verts`.
    let mut free_index: Vec<Option<usize>> = vec![None; v_count];
    let mut free_verts = 0usize;
    for (vi, slot) in free_index.iter_mut().enumerate() {
        if vi != pin_a && vi != pin_b {
            *slot = Some(free_verts);
            free_verts += 1;
        }
    }
    if free_verts == 0 {
        return None;
    }

    let dim = free_verts * 2;
    let mut rows: Vec<BTreeMap<usize, f64>> = vec![BTreeMap::new(); dim];
    let mut rhs: Vec<f64> = vec![0.0; dim];

    let mut valid_tris = 0usize;
    for &[i0, i1, i2] in &tris {
        let p0 = local_pos[i0];
        let p1 = local_pos[i1];
        let p2 = local_pos[i2];
        let e1 = p1 - p0;
        let e2 = p2 - p0;
        let l1 = f64::from(e1.length());
        let area2 = f64::from(e1.cross(e2).length());
        if l1 < 1e-8 || area2 < 1e-10 {
            continue;
        }
        valid_tris += 1;
        let x1 = l1;
        let x2 = f64::from(e1.dot(e2)) / l1;
        let y2 = area2 / l1;
        let inv_sqrt_area = 1.0 / area2.sqrt();

        // Cauchy-Riemann complex weights c_k = a_k + i b_k for k in 0..3.
        let coeffs = [
            (i0, (x2 - x1) * inv_sqrt_area, y2 * inv_sqrt_area),
            (i1, -x2 * inv_sqrt_area, -y2 * inv_sqrt_area),
            (i2, x1 * inv_sqrt_area, 0.0),
        ];

        // Row 1 (Real): sum_k (a_k * u_k - b_k * v_k) = 0
        // Row 2 (Imag): sum_k (b_k * u_k + a_k * v_k) = 0
        for row_kind in 0..2 {
            let mut terms: [(usize, f64); 6] = [(0, 0.0); 6];
            let mut term_count = 0usize;
            let mut pinned_sum = 0.0f64;

            for &(vi, ak, bk) in &coeffs {
                let (cu, cv) = if row_kind == 0 { (ak, -bk) } else { (bk, ak) };
                if let Some(fi) = free_index[vi] {
                    if cu != 0.0 {
                        terms[term_count] = (fi * 2, cu);
                        term_count += 1;
                    }
                    if cv != 0.0 {
                        terms[term_count] = (fi * 2 + 1, cv);
                        term_count += 1;
                    }
                } else {
                    let puv = if vi == pin_a { pin_a_uv } else { pin_b_uv };
                    pinned_sum += cu * f64::from(puv.x) + cv * f64::from(puv.y);
                }
            }

            for a_idx in 0..term_count {
                let (r_i, val_i) = terms[a_idx];
                rhs[r_i] -= val_i * pinned_sum;
                let row_map = &mut rows[r_i];
                for &(c_j, val_j) in &terms[..term_count] {
                    *row_map.entry(c_j).or_insert(0.0) += val_i * val_j;
                }
            }
        }
    }

    if valid_tris < 2 {
        return None;
    }

    // Compact CSR-style row vectors + diagonal Jacobi preconditioner.
    let mut mat: Vec<Vec<(usize, f64)>> = Vec::with_capacity(dim);
    let mut inv_diag = vec![1.0f64; dim];
    for (r, row_map) in rows.into_iter().enumerate() {
        let diag = row_map.get(&r).copied().unwrap_or(0.0);
        if diag <= 1e-12 || !diag.is_finite() {
            return None;
        }
        inv_diag[r] = 1.0 / diag;
        mat.push(row_map.into_iter().collect());
    }

    // Warm-start x with initial tangent-plane projection.
    let mut x = vec![0.0f64; dim];
    for (vi, slot) in free_index.iter().enumerate() {
        if let Some(fi) = *slot {
            x[fi * 2] = f64::from(init_uv[vi].x);
            x[fi * 2 + 1] = f64::from(init_uv[vi].y);
        }
    }

    solve_spd_jacobi_pcg(&mat, &inv_diag, &rhs, &mut x)?;

    // Reconstruct per-local-vertex UVs.
    let mut solved_uv = vec![Vec2::ZERO; v_count];
    solved_uv[pin_a] = pin_a_uv;
    solved_uv[pin_b] = pin_b_uv;
    for (vi, slot) in free_index.iter().enumerate() {
        if let Some(fi) = *slot {
            let u = x[fi * 2] as f32;
            let v = x[fi * 2 + 1] as f32;
            if !u.is_finite() || !v.is_finite() {
                return None;
            }
            solved_uv[vi] = Vec2::new(u, v);
        }
    }

    // Build FlattenedChart and validate orientation + absence of foldovers/overlaps.
    let mut face_uvs = Vec::with_capacity(faces.len());
    let mut area_3d = 0.0f32;
    let mut area_uv = 0.0f32;
    for &fi in faces {
        area_3d += geoms[fi].area_3d;
        let fv = &mesh.faces[fi].vertices;
        let mut uvs = Vec::with_capacity(fv.len());
        for &gvi in fv {
            let lvi = *global_to_local.get(&gvi)?;
            uvs.push(solved_uv[lvi]);
        }
        area_uv += polygon_uv_area(&uvs);
        face_uvs.push(uvs);
    }

    let mut chart = FlattenedChart {
        faces: faces.to_vec(),
        face_uvs,
        area_3d,
        area_uv,
        min: Vec2::ZERO,
        size: Vec2::ONE,
        used_conformal: true,
    };
    ensure_positive_winding(&mut chart);
    recompute_chart_bounds(&mut chart);

    if chart_has_foldover_or_overlap(&chart) {
        return None;
    }

    Some(chart)
}

fn solve_spd_jacobi_pcg(
    mat: &[Vec<(usize, f64)>],
    inv_diag: &[f64],
    b: &[f64],
    x: &mut [f64],
) -> Option<()> {
    let n = b.len();
    if n == 0 {
        return Some(());
    }
    let mul = |v: &[f64], out: &mut [f64]| {
        for (row, dst) in mat.iter().zip(out.iter_mut()) {
            let mut sum = 0.0f64;
            for &(c, val) in row {
                sum += val * v[c];
            }
            *dst = sum;
        }
    };

    let mut ax = vec![0.0f64; n];
    mul(x, &mut ax);
    let mut r = vec![0.0f64; n];
    let mut z = vec![0.0f64; n];
    let mut b_norm_sq = 0.0f64;
    let mut r_norm_sq = 0.0f64;
    for i in 0..n {
        r[i] = b[i] - ax[i];
        z[i] = inv_diag[i] * r[i];
        b_norm_sq += b[i] * b[i];
        r_norm_sq += r[i] * r[i];
    }
    let tol_sq = (1e-12 * b_norm_sq.max(1.0)).max(1e-18);
    if r_norm_sq <= tol_sq {
        return Some(());
    }

    let mut p = z.clone();
    let mut rz: f64 = r.iter().zip(&z).map(|(&ri, &zi)| ri * zi).sum();
    let max_iters = (n * 2).clamp(64, 512);
    let mut ap = vec![0.0f64; n];

    for _ in 0..max_iters {
        mul(&p, &mut ap);
        let pap: f64 = p.iter().zip(&ap).map(|(&pi, &api)| pi * api).sum();
        if !pap.is_finite() || pap <= 1e-24 {
            break;
        }
        let alpha = rz / pap;
        if !alpha.is_finite() {
            return None;
        }
        r_norm_sq = 0.0;
        let mut next_rz = 0.0f64;
        for i in 0..n {
            x[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
            r_norm_sq += r[i] * r[i];
            z[i] = inv_diag[i] * r[i];
            next_rz += r[i] * z[i];
        }
        if !r_norm_sq.is_finite() {
            return None;
        }
        if r_norm_sq <= tol_sq {
            return Some(());
        }
        let beta = next_rz / rz.max(1e-30);
        if !beta.is_finite() {
            return None;
        }
        for i in 0..n {
            p[i] = z[i] + beta * p[i];
        }
        rz = next_rz;
    }

    x.iter().all(|v| v.is_finite()).then_some(())
}

/// Flattens `faces` into one or more guaranteed overlap-free, fold-free [`FlattenedChart`]s.
fn flatten_chart_recursive(
    mesh: &LowPolyMesh,
    geoms: &[FaceGeom],
    faces: &[usize],
    conformal: bool,
    depth: usize,
    out: &mut Vec<FlattenedChart>,
    split_count: &mut usize,
) {
    if faces.is_empty() {
        return;
    }

    // 1. Try LSCM conformal flattening for curved multi-face charts.
    if conformal && faces.len() >= 2 {
        if let Some(chart) = try_flatten_chart_lscm(mesh, geoms, faces) {
            out.push(chart);
            return;
        }
    }

    // 2. Try rigid tangent-plane projection.
    let planar = flatten_chart_planar(mesh, geoms, faces);
    if faces.len() <= 1 || depth >= MAX_BISECT_DEPTH || !chart_has_foldover_or_overlap(&planar) {
        out.push(planar);
        return;
    }

    // 3. Chart still folds or overlaps itself: bisect deterministically into 2 sub-charts.
    let (left, right) = bisect_chart_faces(geoms, faces);
    if left.is_empty() || right.is_empty() {
        out.push(planar);
        return;
    }
    *split_count += 1;
    flatten_chart_recursive(mesh, geoms, &left, conformal, depth + 1, out, split_count);
    flatten_chart_recursive(mesh, geoms, &right, conformal, depth + 1, out, split_count);
}

fn bisect_chart_faces(geoms: &[FaceGeom], faces: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let mut cmin = Vec3::splat(f32::INFINITY);
    let mut cmax = Vec3::splat(f32::NEG_INFINITY);
    for &fi in faces {
        cmin = cmin.min(geoms[fi].centroid);
        cmax = cmax.max(geoms[fi].centroid);
    }
    let ext = cmax - cmin;
    let axis = if ext.y > ext.x && ext.y >= ext.z {
        1
    } else if ext.z > ext.x && ext.z > ext.y {
        2
    } else {
        0
    };

    let mut ordered = faces.to_vec();
    if ext[axis] > 1e-6 {
        ordered.sort_by(|&a, &b| {
            geoms[a].centroid[axis]
                .total_cmp(&geoms[b].centroid[axis])
                .then_with(|| a.cmp(&b))
        });
    } else {
        // Fallback: split by normal direction if centroids coincide.
        ordered.sort_by(|&a, &b| {
            geoms[a]
                .normal
                .x
                .total_cmp(&geoms[b].normal.x)
                .then_with(|| geoms[a].normal.y.total_cmp(&geoms[b].normal.y))
                .then_with(|| a.cmp(&b))
        });
    }
    let mid = ordered.len() / 2;
    let right = ordered.split_off(mid);
    (ordered, right)
}

fn ensure_positive_winding(chart: &mut FlattenedChart) {
    let mut signed_sum = 0.0f32;
    for uvs in &chart.face_uvs {
        if uvs.len() < 3 {
            continue;
        }
        let u0 = uvs[0];
        for k in 1..(uvs.len() - 1) {
            signed_sum += UvTri::from_pts(u0, uvs[k], uvs[k + 1]).signed_area();
        }
    }
    if signed_sum < 0.0 {
        for uvs in &mut chart.face_uvs {
            for pt in uvs {
                pt.x = -pt.x;
            }
        }
    }
}

fn chart_uv_tris(chart: &FlattenedChart) -> Vec<UvTri> {
    let mut tris = Vec::with_capacity(chart.face_uvs.len() * 2);
    for uvs in &chart.face_uvs {
        if uvs.len() < 3 {
            continue;
        }
        let u0 = uvs[0];
        for k in 1..(uvs.len() - 1) {
            tris.push(UvTri::from_pts(u0, uvs[k], uvs[k + 1]));
        }
    }
    tris
}

fn chart_has_foldover_or_overlap(chart: &FlattenedChart) -> bool {
    let tris = chart_uv_tris(chart);
    if tris.is_empty() {
        return false;
    }
    let mut total_abs = 0.0f32;
    for t in &tris {
        if !t.a.is_finite() || !t.b.is_finite() || !t.c.is_finite() {
            return true;
        }
        total_abs += t.signed_area().abs();
    }
    let avg_area = (total_abs / tris.len() as f32).max(1e-10);
    // Reject inverted (folded-over) triangles.
    for t in &tris {
        if t.signed_area() < -avg_area * 1e-3 {
            return true;
        }
    }
    count_overlapping_uv_tris(&tris) > 0
}

fn polygon_uv_area(uvs: &[Vec2]) -> f32 {
    if uvs.len() < 3 {
        return 0.0;
    }
    let u0 = uvs[0];
    let mut area = 0.0f32;
    for k in 1..(uvs.len() - 1) {
        let e1 = uvs[k] - u0;
        let e2 = uvs[k + 1] - u0;
        area += 0.5 * (e1.x * e2.y - e1.y * e2.x).abs();
    }
    area
}

fn recompute_chart_bounds(chart: &mut FlattenedChart) {
    let mut mn = Vec2::splat(f32::INFINITY);
    let mut mx = Vec2::splat(f32::NEG_INFINITY);
    let mut area_uv = 0.0f32;
    for uvs in &chart.face_uvs {
        area_uv += polygon_uv_area(uvs);
        for &p in uvs {
            if p.is_finite() {
                mn = mn.min(p);
                mx = mx.max(p);
            }
        }
    }
    if !mn.is_finite() || !mx.is_finite() {
        chart.min = Vec2::ZERO;
        chart.size = Vec2::splat(1e-4);
        chart.area_uv = 0.0;
    } else {
        chart.min = mn;
        chart.size = (mx - mn).max(Vec2::splat(1e-4));
        chart.area_uv = area_uv;
    }
}

fn scale_chart_uvs(chart: &mut FlattenedChart, scale: f32) {
    let origin = chart.min;
    for uvs in &mut chart.face_uvs {
        for p in uvs {
            *p = (*p - origin) * scale;
        }
    }
}

/// Rotates a chart in 2D to minimize its axis-aligned bounding box area using its 2D convex hull.
fn orient_chart_min_obb(chart: &mut FlattenedChart) {
    let mut pts: Vec<Vec2> = chart
        .face_uvs
        .iter()
        .flat_map(|uvs| uvs.iter().copied())
        .filter(|p| p.is_finite())
        .collect();
    if pts.len() < 3 {
        recompute_chart_bounds(chart);
        return;
    }
    let hull = convex_hull_2d(&mut pts);
    if hull.len() < 2 {
        recompute_chart_bounds(chart);
        return;
    }

    let mut best_area = f32::INFINITY;
    let mut best_angle = 0.0f32;
    let hlen = hull.len();
    for i in 0..hlen {
        let edge = hull[(i + 1) % hlen] - hull[i];
        if edge.length_squared() < 1e-12 {
            continue;
        }
        let angle = -edge.y.atan2(edge.x);
        let (sin_a, cos_a) = angle.sin_cos();
        let mut mn = Vec2::splat(f32::INFINITY);
        let mut mx = Vec2::splat(f32::NEG_INFINITY);
        for &p in &hull {
            let rx = p.x * cos_a - p.y * sin_a;
            let ry = p.x * sin_a + p.y * cos_a;
            mn = mn.min(Vec2::new(rx, ry));
            mx = mx.max(Vec2::new(rx, ry));
        }
        let ext = mx - mn;
        let area = ext.x.max(1e-5) * ext.y.max(1e-5);
        if area + 1e-9 < best_area {
            best_area = area;
            best_angle = angle;
        }
    }

    let (sin_a, cos_a) = best_angle.sin_cos();
    for uvs in &mut chart.face_uvs {
        for p in uvs {
            let rx = p.x * cos_a - p.y * sin_a;
            let ry = p.x * sin_a + p.y * cos_a;
            *p = Vec2::new(rx, ry);
        }
    }
    recompute_chart_bounds(chart);
    // Normalize island local origin to (0, 0).
    let mn = chart.min;
    for uvs in &mut chart.face_uvs {
        for p in uvs {
            *p -= mn;
        }
    }
    chart.min = Vec2::ZERO;
}

/// Andrew's monotone chain 2D convex hull (`O(N log N)`, deterministic).
fn convex_hull_2d(pts: &mut [Vec2]) -> Vec<Vec2> {
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then_with(|| a.y.total_cmp(&b.y)));
    let cross = |o: Vec2, a: Vec2, b: Vec2| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);

    let mut lower: Vec<Vec2> = Vec::new();
    for &p in pts.iter() {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 1e-9 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<Vec2> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 1e-9 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

#[derive(Debug, Clone, Copy)]
struct SkylineSeg {
    x: f32,
    y: f32,
    w: f32,
}

#[derive(Debug, Clone, Copy)]
struct PackPlacement {
    chart_idx: usize,
    pos: Vec2,
    rotated: bool,
}

/// Attempts Bottom-Left Skyline packing of `order` into a square of side `inner_side`,
/// reserving `gap` on the right and top of every box.
fn try_skyline_pack(
    charts: &[FlattenedChart],
    order: &[usize],
    inner_side: f32,
    gap: f32,
) -> Option<Vec<PackPlacement>> {
    let mut skyline = vec![SkylineSeg {
        x: 0.0,
        y: 0.0,
        w: inner_side,
    }];
    let mut placements = Vec::with_capacity(order.len());

    for &ci in order {
        let base_w = charts[ci].size.x;
        let base_h = charts[ci].size.y;
        let orientations = [
            (base_w + gap, base_h + gap, false),
            (base_h + gap, base_w + gap, true),
        ];

        let mut best_top = f32::INFINITY;
        let mut best_x = f32::INFINITY;
        let mut best_seg_idx = usize::MAX;
        let mut best_choice: Option<(f32, f32, f32, bool)> = None;

        for (bw, bh, rotated) in orientations {
            if bw > inner_side + 1e-6 || bh > inner_side + 1e-6 {
                continue;
            }
            for i in 0..skyline.len() {
                let x = skyline[i].x;
                if x + bw > inner_side + 1e-6 {
                    break;
                }
                // Find max skyline y covered by [x, x + bw].
                let mut width_left = bw;
                let mut j = i;
                let mut y = skyline[i].y;
                while width_left > 1e-6 && j < skyline.len() {
                    y = y.max(skyline[j].y);
                    if y + bh > inner_side + 1e-6 {
                        break;
                    }
                    width_left -= skyline[j].w;
                    j += 1;
                }
                if width_left > 1e-6 || y + bh > inner_side + 1e-6 {
                    continue;
                }
                let top = y + bh;
                if top + 1e-6 < best_top || ((top - best_top).abs() <= 1e-6 && x < best_x) {
                    best_top = top;
                    best_x = x;
                    best_seg_idx = i;
                    best_choice = Some((x, y, bw, rotated));
                }
            }
        }

        let (px, py, bw, rotated) = best_choice?;
        let bh = if rotated { base_w + gap } else { base_h + gap };
        placements.push(PackPlacement {
            chart_idx: ci,
            pos: Vec2::new(px, py),
            rotated,
        });

        // Insert new skyline segment [px, px + bw] at height py + bh.
        let new_seg = SkylineSeg {
            x: px,
            y: py + bh,
            w: bw,
        };
        let end_x = px + bw;
        skyline.insert(best_seg_idx, new_seg);

        let k = best_seg_idx + 1;
        while k < skyline.len() {
            let seg = skyline[k];
            if seg.x < end_x - 1e-6 {
                let overlap = end_x - seg.x;
                if seg.w <= overlap + 1e-6 {
                    skyline.remove(k);
                    continue;
                }
                skyline[k].x += overlap;
                skyline[k].w -= overlap;
                break;
            }
            break;
        }

        // Merge adjacent skyline segments with identical height.
        let mut m = 0usize;
        while m + 1 < skyline.len() {
            if (skyline[m].y - skyline[m + 1].y).abs() <= 1e-6 {
                skyline[m].w += skyline[m + 1].w;
                skyline.remove(m + 1);
            } else {
                m += 1;
            }
        }
    }

    Some(placements)
}

/// Packs `charts` tightly into `[0, 1] x [0, 1]` using Skyline Bottom-Left with binary search
/// over container side and guaranteed inter-island separation `>= effective_margin`.
fn pack_charts_skyline(charts: &mut [FlattenedChart], margin: f32) {
    if charts.is_empty() {
        return;
    }

    let n = charts.len();
    // Ensure margin never consumes more than 35% of the UV square even for hundreds of tiny islands.
    let eff_margin = margin
        .clamp(0.0, MAX_AUTO_UNWRAP_MARGIN)
        .min(0.35 / (n as f32).sqrt().max(1.0));

    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        let ma = charts[a].size.x.max(charts[a].size.y);
        let mb = charts[b].size.x.max(charts[b].size.y);
        let aa = charts[a].size.x * charts[a].size.y;
        let ab = charts[b].size.x * charts[b].size.y;
        mb.total_cmp(&ma)
            .then_with(|| ab.total_cmp(&aa))
            .then_with(|| a.cmp(&b))
    });

    let total_box_area: f32 = charts.iter().map(|c| c.size.x * c.size.y).sum();
    let max_dim: f32 = charts
        .iter()
        .map(|c| c.size.x.max(c.size.y))
        .fold(1e-4f32, f32::max);

    // For a candidate total UV side S:
    //   gap = eff_margin * S
    //   usable inner box = S - gap (we offset placements by +0.5*gap so outer border >= 0.5*eff_margin)
    let can_pack = |side: f32| -> Option<Vec<PackPlacement>> {
        let gap = eff_margin * side;
        let inner = side - gap * 0.5;
        if inner <= 1e-6 {
            return None;
        }
        try_skyline_pack(charts, &order, inner, gap)
    };

    let mut lo = (total_box_area.sqrt() / (1.0 - eff_margin).max(0.25))
        .max(max_dim / (1.0 - 1.5 * eff_margin).max(0.25))
        .max(1e-4);
    let mut hi = lo;
    let mut best_placements = None;
    for _ in 0..24 {
        if let Some(p) = can_pack(hi) {
            best_placements = Some(p);
            break;
        }
        hi *= 1.5;
    }

    let mut best_side = hi;
    if best_placements.is_some() {
        for _ in 0..14 {
            let mid = 0.5 * (lo + hi);
            if let Some(p) = can_pack(mid) {
                best_placements = Some(p);
                best_side = mid;
                hi = mid;
            } else {
                lo = mid;
            }
        }
    }

    let Some(placements) = best_placements else {
        // Ultra-defensive fallback: simple grid packing (guaranteed never to overlap).
        let cols = (n as f32).sqrt().ceil().max(1.0) as usize;
        let cell = 1.0 / cols as f32;
        let pad = (cell * 0.05).min(eff_margin * 0.5);
        let usable = (cell - 2.0 * pad).max(1e-5);
        for (idx, &ci) in order.iter().enumerate() {
            let col = idx % cols;
            let row = idx / cols;
            let ox = col as f32 * cell + pad;
            let oy = row as f32 * cell + pad;
            let sx = charts[ci].size.x.max(1e-5);
            let sy = charts[ci].size.y.max(1e-5);
            let scale = usable / sx.max(sy);
            for uvs in &mut charts[ci].face_uvs {
                for p in uvs {
                    *p = Vec2::new(ox + p.x * scale, oy + p.y * scale);
                }
            }
        }
        return;
    };

    let inv_side = 1.0 / best_side.max(1e-6);
    let border = 0.5 * eff_margin;
    for pl in placements {
        let chart = &mut charts[pl.chart_idx];
        let base_w = chart.size.x;
        let offset = pl.pos * inv_side + Vec2::splat(border);
        for uvs in &mut chart.face_uvs {
            for p in uvs {
                let local = if pl.rotated {
                    // 90 deg CCW rotation preserving positive winding: (x, y) -> (y, base_w - x)
                    Vec2::new(p.y, base_w - p.x)
                } else {
                    *p
                };
                let packed = offset + local * inv_side;
                *p = Vec2::new(packed.x.clamp(0.0, 1.0), packed.y.clamp(0.0, 1.0));
            }
        }
    }
}

fn collect_chart_seam_edges(mesh: &LowPolyMesh, face_to_chart: &[usize]) -> Vec<(usize, usize)> {
    let mut edge_charts: BTreeMap<(usize, usize), BTreeSet<usize>> = BTreeMap::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.vertices.len();
        if n < 3 {
            continue;
        }
        let ci = face_to_chart[fi];
        for k in 0..n {
            let e = canonical_edge(face.vertices[k], face.vertices[(k + 1) % n]);
            edge_charts.entry(e).or_default().insert(ci);
        }
    }
    edge_charts
        .into_iter()
        .filter_map(|(edge, charts)| (charts.len() > 1).then_some(edge))
        .collect()
}

fn audit_unwrapped_uvs(mesh: &LowPolyMesh, geoms: &[FaceGeom]) -> (f32, f32, usize) {
    let mut tris = Vec::with_capacity(mesh.faces.len() * 2);
    let mut total_uv_area = 0.0f32;
    let mut total_3d_area = 0.0f32;
    let mut face_ratios: Vec<f32> = Vec::with_capacity(mesh.faces.len());

    for (fi, face) in mesh.faces.iter().enumerate() {
        if face.uvs.len() < 3 {
            continue;
        }
        let u0 = Vec2::from_array(face.uvs[0]);
        let mut f_uv_area = 0.0f32;
        for k in 1..(face.uvs.len() - 1) {
            let u1 = Vec2::from_array(face.uvs[k]);
            let u2 = Vec2::from_array(face.uvs[k + 1]);
            let tri = UvTri::from_pts(u0, u1, u2);
            f_uv_area += tri.signed_area().abs();
            tris.push(tri);
        }
        total_uv_area += f_uv_area;
        let a3d = geoms[fi].area_3d;
        total_3d_area += a3d;
        if a3d > 1e-8 && f_uv_area > 1e-10 {
            face_ratios.push((f_uv_area / a3d).sqrt());
        }
    }

    let mean_ratio = if total_3d_area > 1e-8 && total_uv_area > 1e-10 {
        (total_uv_area / total_3d_area).sqrt()
    } else {
        1.0
    };
    let mut max_stretch = 1.0f32;
    for r in face_ratios {
        let rel = if r >= mean_ratio {
            r / mean_ratio.max(1e-6)
        } else {
            mean_ratio / r.max(1e-6)
        };
        if rel.is_finite() {
            max_stretch = max_stretch.max(rel);
        }
    }

    let overlapping = count_overlapping_uv_tris(&tris);
    (total_uv_area.clamp(0.0, 1.0), max_stretch, overlapping)
}

/// Counts triangles participating in at least one strict interior 2D overlap using a uniform
/// spatial hash grid + exact 2D Separating Axis Theorem (SAT) triangle-triangle test.
fn count_overlapping_uv_tris(tris: &[UvTri]) -> usize {
    if tris.len() < 2 {
        return 0;
    }
    let mut bmin = Vec2::splat(f32::INFINITY);
    let mut bmax = Vec2::splat(f32::NEG_INFINITY);
    for t in tris {
        bmin = bmin.min(t.min);
        bmax = bmax.max(t.max);
    }
    let span = (bmax - bmin).max(Vec2::splat(1e-5));
    let grid_n = ((tris.len() as f32).sqrt().ceil() as usize).clamp(8, 64);
    let mut cells: Vec<Vec<usize>> = vec![Vec::new(); grid_n * grid_n];

    let to_cell = |v: f32, lo: f32, sp: f32| -> usize {
        let norm = ((v - lo) / sp).clamp(0.0, 0.999_999);
        ((norm * grid_n as f32).floor() as usize).min(grid_n - 1)
    };

    for (ti, t) in tris.iter().enumerate() {
        if t.signed_area().abs() < 1e-11 {
            continue;
        }
        let x0 = to_cell(t.min.x, bmin.x, span.x);
        let x1 = to_cell(t.max.x, bmin.x, span.x);
        let y0 = to_cell(t.min.y, bmin.y, span.y);
        let y1 = to_cell(t.max.y, bmin.y, span.y);
        for cy in y0..=y1 {
            for cx in x0..=x1 {
                cells[cy * grid_n + cx].push(ti);
            }
        }
    }

    let eps = span.x.max(span.y) * 1e-5;
    let mut overlapped = vec![false; tris.len()];
    let mut tested: BTreeSet<(usize, usize)> = BTreeSet::new();

    for bucket in &cells {
        let len = bucket.len();
        if len < 2 {
            continue;
        }
        for i in 0..len {
            let a = bucket[i];
            for &b in &bucket[(i + 1)..] {
                let pair = if a < b { (a, b) } else { (b, a) };
                if overlapped[a] && overlapped[b] {
                    continue;
                }
                if !tested.insert(pair) {
                    continue;
                }
                let ta = &tris[a];
                let tb = &tris[b];
                if ta.max.x <= tb.min.x + eps
                    || tb.max.x <= ta.min.x + eps
                    || ta.max.y <= tb.min.y + eps
                    || tb.max.y <= ta.min.y + eps
                {
                    continue;
                }
                if triangles_strictly_overlap_2d(ta, tb, eps) {
                    overlapped[a] = true;
                    overlapped[b] = true;
                }
            }
        }
    }

    overlapped.into_iter().filter(|&v| v).count()
}

/// Returns `true` iff two 2D triangles share positive interior area (touching edges/vertices return `false`).
fn triangles_strictly_overlap_2d(ta: &UvTri, tb: &UvTri, eps: f32) -> bool {
    let pa = [ta.a, ta.b, ta.c];
    let pb = [tb.a, tb.b, tb.c];

    let separated_by_edges = |poly1: &[Vec2; 3], poly2: &[Vec2; 3]| -> bool {
        for i in 0..3 {
            let e = poly1[(i + 1) % 3] - poly1[i];
            let elen = e.length();
            if elen < 1e-9 {
                return true;
            }
            let axis = Vec2::new(-e.y / elen, e.x / elen);
            let mut min1 = f32::INFINITY;
            let mut max1 = f32::NEG_INFINITY;
            for &p in poly1 {
                let d = p.dot(axis);
                min1 = min1.min(d);
                max1 = max1.max(d);
            }
            let mut min2 = f32::INFINITY;
            let mut max2 = f32::NEG_INFINITY;
            for &p in poly2 {
                let d = p.dot(axis);
                min2 = min2.min(d);
                max2 = max2.max(d);
            }
            if max1 <= min2 + eps || max2 <= min1 + eps {
                return true;
            }
        }
        false
    };

    !separated_by_edges(&pa, &pb) && !separated_by_edges(&pb, &pa)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::{create_primitive, displace_mesh_noise, DisplaceNoiseParams};
    use crate::mesh::paint::{paint_mesh_spot_3d, PaintSpot3DParams};
    use crate::mesh::smart_material::{generate_smart_material_texture, SmartMaterialParams};
    use crate::mesh::texture::MeshTexture;
    use crate::mesh::PrimitiveKind;
    use crate::palette::{PaletteIndex, Rgba8};

    #[test]
    fn auto_unwrap_cube_splits_into_six_non_overlapping_islands() {
        let mut cube = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
        let report = auto_unwrap_mesh(&mut cube, &AutoUnwrapParams::default()).unwrap();
        assert_eq!(report.face_count, 6);
        assert_eq!(report.island_count, 6);
        assert_eq!(report.overlapping_triangles, 0);
        assert!(report.uv_coverage > 0.45, "coverage={}", report.uv_coverage);
        assert!(
            (report.max_stretch - 1.0).abs() < 1e-3,
            "cube should be isometric: stretch={}",
            report.max_stretch
        );
        for face in &cube.faces {
            assert_eq!(face.uvs.len(), face.vertices.len());
            for &[u, v] in &face.uvs {
                assert!((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v));
            }
        }
    }

    #[test]
    fn auto_unwrap_sphere_and_torus_use_lscm_with_zero_overlap() {
        for kind in [
            PrimitiveKind::Sphere,
            PrimitiveKind::Torus,
            PrimitiveKind::Capsule,
        ] {
            let mut mesh = create_primitive(kind, 1.2, PaletteIndex::DEFAULT_ACTIVE);
            let params = AutoUnwrapParams {
                angle_limit_deg: 66.0,
                island_margin: 0.01,
                conformal: true,
                normalize_texel_density: true,
                respect_manual_seams: true,
                write_seams: true,
                ..AutoUnwrapParams::default()
            };
            let report = auto_unwrap_mesh(&mut mesh, &params).unwrap();
            assert!(
                report.island_count >= 2,
                "{kind:?} should split into multiple islands, got {}",
                report.island_count
            );
            assert_eq!(
                report.overlapping_triangles, 0,
                "{kind:?} must have zero overlapping UV triangles"
            );
            assert!(
                report.used_conformal_islands >= 1,
                "{kind:?} should use LSCM conformal flattening on curved charts"
            );
            assert!(
                report.uv_coverage > 0.2,
                "{kind:?} coverage too low: {}",
                report.uv_coverage
            );
            assert!(
                !mesh.uv_seams.is_empty(),
                "{kind:?} should record seams when write_seams=true"
            );
            for face in &mesh.faces {
                assert_eq!(face.uvs.len(), face.vertices.len());
                for &[u, v] in &face.uvs {
                    assert!(
                        u.is_finite()
                            && v.is_finite()
                            && (0.0..=1.0).contains(&u)
                            && (0.0..=1.0).contains(&v)
                    );
                }
            }
        }
    }

    #[test]
    fn auto_unwrap_sculpted_organic_mesh_supports_smart_material_and_clean_3d_paint() {
        let base = create_primitive(PrimitiveKind::Sphere, 1.5, PaletteIndex::DEFAULT_ACTIVE);
        let (mut sculpted, _) = displace_mesh_noise(
            &base,
            &DisplaceNoiseParams {
                strength: 0.22,
                scale: 2.5,
                octaves: 3,
                seed: 7,
                ..DisplaceNoiseParams::default()
            },
        )
        .unwrap();

        let report = auto_unwrap_mesh(&mut sculpted, &AutoUnwrapParams::default()).unwrap();
        assert_eq!(report.overlapping_triangles, 0);

        // Smart Material bake must cover texels cleanly with zero errors.
        let mut sm_params = SmartMaterialParams::from_base(Rgba8::rgb(170, 120, 95));
        sm_params.resolution = 64;
        sm_params.samples = 8;
        let baked = generate_smart_material_texture(&sculpted, &sm_params).unwrap();
        assert!(baked.covered_texels > 1000);

        // 3D paint spot on +Y pole should not bleed onto -Y pole (verified via UV lookup).
        let mut tex = MeshTexture::solid(64, 64, Rgba8::rgb(200, 200, 200));
        let (bmin, bmax) = sculpted.bounds();
        let top_pt = Vec3::new(0.0, bmax.y, 0.0);
        let red = Rgba8::rgb(240, 20, 20);
        let prev = paint_mesh_spot_3d(
            &sculpted,
            &mut tex,
            &PaintSpot3DParams {
                center: top_pt,
                radius: 0.25,
                color: red,
                brush_normal: Some(Vec3::Y),
                camera_pos: None,
                falloff: crate::mesh::SculptFalloff::Constant,
                hardness: 1.0,
                opacity: 1.0,
            },
        );
        assert!(!prev.is_empty());

        // Sample bottom-most face centroid UV and verify it remained unpainted gray.
        let bottom_fi = sculpted
            .faces
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                let ya = a
                    .vertices
                    .iter()
                    .map(|&v| sculpted.vertices[v].y)
                    .sum::<f32>()
                    / a.vertices.len().max(1) as f32;
                let yb = b
                    .vertices
                    .iter()
                    .map(|&v| sculpted.vertices[v].y)
                    .sum::<f32>()
                    / b.vertices.len().max(1) as f32;
                ya.total_cmp(&yb)
            })
            .map(|(fi, _)| fi)
            .unwrap();
        let bottom_uvs = &sculpted.faces[bottom_fi].uvs;
        let avg_u = bottom_uvs.iter().map(|u| u[0]).sum::<f32>() / bottom_uvs.len() as f32;
        let avg_v = bottom_uvs.iter().map(|u| u[1]).sum::<f32>() / bottom_uvs.len() as f32;
        let px = ((avg_u * 64.0).floor() as usize).min(63);
        let py = ((avg_v * 64.0).floor() as usize).min(63);
        let off = (py * 64 + px) * 4;
        assert_eq!(
            &tex.rgba[off..off + 3],
            &[200, 200, 200],
            "paint on +Y pole must not bleed onto -Y pole (bmin={bmin}, bmax={bmax})"
        );
    }

    #[test]
    fn auto_unwrap_rejects_invalid_params() {
        let mut cube = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
        assert!(auto_unwrap_mesh(
            &mut cube,
            &AutoUnwrapParams {
                angle_limit_deg: 2.0,
                ..AutoUnwrapParams::default()
            }
        )
        .is_err());
        assert!(auto_unwrap_mesh(
            &mut cube,
            &AutoUnwrapParams {
                island_margin: 0.2,
                ..AutoUnwrapParams::default()
            }
        )
        .is_err());
    }

    #[test]
    fn ar4_3_margin_px_and_target_texture_size_resolve_exact_margin_without_overlap() {
        let mut sphere = create_primitive(PrimitiveKind::Sphere, 1.2, PaletteIndex::DEFAULT_ACTIVE);
        let params = AutoUnwrapParams {
            margin_px: Some(8.0),
            target_texture_size: Some(512),
            ..AutoUnwrapParams::default()
        };
        let resolved = params.effective_island_margin().unwrap();
        assert!((resolved - (8.0 / 512.0)).abs() < 1e-6);

        let rep_a = auto_unwrap_mesh(&mut sphere, &params).unwrap();
        assert_eq!(rep_a.overlapping_triangles, 0);
        assert!(rep_a.island_count >= 2);
        let uvs_a: Vec<_> = sphere.faces.iter().map(|f| f.uvs.clone()).collect();

        let mut sphere_b =
            create_primitive(PrimitiveKind::Sphere, 1.2, PaletteIndex::DEFAULT_ACTIVE);
        let rep_b = auto_unwrap_mesh(&mut sphere_b, &params).unwrap();
        let uvs_b: Vec<_> = sphere_b.faces.iter().map(|f| f.uvs.clone()).collect();
        assert_eq!(rep_a, rep_b);
        assert_eq!(uvs_a, uvs_b);

        // Invalid margin_px rejected cleanly.
        assert!(AutoUnwrapParams {
            margin_px: Some(-1.0),
            ..AutoUnwrapParams::default()
        }
        .effective_island_margin()
        .is_err());
    }
}
