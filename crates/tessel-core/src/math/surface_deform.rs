//! Analytic surface deformations of unit cubes (`M2` / `§2.1`):
//!
//! - **Cube → Quad Sphere** (uniform all-quad mapping free of pole pinching + morph + analytic smooth normals)
//! - **Cube → All-Quad Half-Cylinder** (elliptical half-disk mapping + morph + split normals)
//! - **Bevel of Cube** (Inner-Core Clamp $L_k$ Superellipse projection + edge-only subdivision `12 + 24s + 8s²` tris)

use std::collections::BTreeMap;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::{check_generated_triangle_limit, Face, PolyMesh};
use crate::palette::PaletteIndex;

use super::nano::{ensure_finite_f32, ensure_finite_vec3, MATH_EPSILON};

/// Maximum per-face grid subdivisions allowed for quad spheres and half-cylinders.
pub const MAX_SURFACE_DEFORM_SUBDIVISIONS: u32 = 64;

/// Maximum bevel edge segments allowed for edge-only beveled cubes.
pub const MAX_BEVEL_EDGE_SEGMENTS: u32 = 32;

/// Minimum supported $L_k$ superellipse exponent (concave bevel lower bound).
pub const MIN_SUPERELLIPSE_K: f32 = 0.25;

/// Maximum supported $L_k$ superellipse exponent (sharp squircle upper bound).
pub const MAX_SUPERELLIPSE_K: f32 = 16.0;

/// Parameters for analytic `Cube → Quad Sphere` generation (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QuadSphereParams {
    pub center: Vec3,
    pub radius: f32,
    pub subdivisions: u32,
    /// Blend factor `0.0` (cube) .. `1.0` (sphere).
    pub morph: f32,
    pub material: PaletteIndex,
    pub smooth_shading: bool,
    pub max_triangles: Option<usize>,
}

impl Default for QuadSphereParams {
    fn default() -> Self {
        Self {
            center: Vec3::ZERO,
            radius: 0.5,
            subdivisions: 8,
            morph: 1.0,
            material: PaletteIndex::DEFAULT_ACTIVE,
            smooth_shading: true,
            max_triangles: None,
        }
    }
}

/// Parameters for analytic `Cube → All-Quad Half-Cylinder` generation (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HalfCylinderParams {
    pub center: Vec3,
    pub radius: f32,
    pub height: f32,
    pub radial_subdivisions: u32,
    pub height_subdivisions: u32,
    /// Blend factor `0.0` (rectangular half-block) .. `1.0` (exact half-cylinder).
    pub morph: f32,
    pub material: PaletteIndex,
    pub max_triangles: Option<usize>,
}

impl Default for HalfCylinderParams {
    fn default() -> Self {
        Self {
            center: Vec3::ZERO,
            radius: 0.5,
            height: 1.0,
            radial_subdivisions: 8,
            height_subdivisions: 1,
            morph: 1.0,
            material: PaletteIndex::DEFAULT_ACTIVE,
            max_triangles: None,
        }
    }
}

/// Surface zone identifier for analytic split-normal evaluation on a half-cylinder (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HalfCylinderRegion {
    CurvedWall,
    FlatCutPlane,
    TopCap,
    BottomCap,
}

/// Parameters for `Bevel of Cube` using Inner-Core Clamp $L_k$ Superellipse projection (`§2.1`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BeveledCubeParams {
    pub center: Vec3,
    pub half_extents: Vec3,
    pub bevel_radius: f32,
    /// Superellipse exponent `k`: `1.0` = 45° chamfer, `2.0` = round fillet, `>2` = squircle, `<1` = concave.
    pub profile_k: f32,
    pub edge_segments: u32,
    pub material: PaletteIndex,
    pub max_triangles: Option<usize>,
}

impl Default for BeveledCubeParams {
    fn default() -> Self {
        Self {
            center: Vec3::ZERO,
            half_extents: Vec3::splat(0.5),
            bevel_radius: 0.12,
            profile_k: 2.0,
            edge_segments: 3,
            material: PaletteIndex::DEFAULT_ACTIVE,
            max_triangles: None,
        }
    }
}

/// Exact triangle count produced by [`generate_quad_sphere_mesh`] for `subdivisions = n`.
#[inline]
pub const fn quad_sphere_triangle_count(subdivisions: u32) -> usize {
    let n = subdivisions as usize;
    12 * n * n
}

/// Exact triangle count produced by [`generate_beveled_cube_mesh`] for `edge_segments = s` (`s >= 1`).
#[inline]
pub const fn beveled_cube_triangle_count(edge_segments: u32) -> usize {
    let s = edge_segments as usize;
    12 + 24 * s + 8 * s * s
}

/// Maximum per-axis planar subdivision cap when two or more axes of a beveled cube are
/// simultaneously wide (thin flat plates/slabs), preventing `O(N²)` cap explosion (`#15`).
const MAX_BEVELED_CUBE_PLANAR_AXIS_SUBDIVS: u32 = 24;

/// Computes per-axis flat-face subdivisions `(nx, ny, nz)` for [`generate_beveled_cube_mesh`].
fn beveled_cube_axis_subdivs(
    half_extents: Vec3,
    r_safe: f32,
    edge_segments: u32,
) -> (u32, u32, u32) {
    let core = (half_extents - Vec3::splat(r_safe)).max(Vec3::ZERO);
    let bevel_strip_w =
        (std::f32::consts::FRAC_PI_2 * r_safe / (edge_segments.max(1) as f32)).max(MATH_EPSILON);
    let span_x = 2.0 * core.x;
    let span_y = 2.0 * core.y;
    let span_z = 2.0 * core.z;
    // Topology sliver threshold (`quality = area / perim^2 < 1e-3`) triggers around ~124:1 aspect
    // ratio on right triangles. Subdividing past 80:1 toward ~72:1 keeps all quads comfortably
    // sliver-free while avoiding excessive tessellation on thin wide plates (`#15`, `#7`).
    let axis_subdivs = |span: f32, other_a: f32, other_b: f32| -> u32 {
        let mut min_perp = bevel_strip_w;
        if other_a > MATH_EPSILON {
            min_perp = min_perp.min(other_a);
        }
        if other_b > MATH_EPSILON {
            min_perp = min_perp.min(other_b);
        }
        if span > min_perp * 80.0 {
            ((span / (min_perp * 72.0)).ceil() as u32).clamp(1, 128)
        } else {
            1
        }
    };
    let mut nx = axis_subdivs(span_x, span_y, span_z);
    let mut ny = axis_subdivs(span_y, span_x, span_z);
    let mut nz = axis_subdivs(span_z, span_x, span_y);
    let multi_axis_count = usize::from(nx > 1) + usize::from(ny > 1) + usize::from(nz > 1);
    if multi_axis_count >= 2 {
        nx = nx.min(MAX_BEVELED_CUBE_PLANAR_AXIS_SUBDIVS);
        ny = ny.min(MAX_BEVELED_CUBE_PLANAR_AXIS_SUBDIVS);
        nz = nz.min(MAX_BEVELED_CUBE_PLANAR_AXIS_SUBDIVS);
    }
    (nx, ny, nz)
}

/// Exact triangle count produced by [`generate_beveled_cube_mesh`] for `params`, including
/// elongated-axis subdivisions `(nx, ny, nz)` (`TE-09`).
pub fn beveled_cube_triangle_count_for_params(params: &BeveledCubeParams) -> usize {
    if !params.half_extents.is_finite()
        || !params.bevel_radius.is_finite()
        || params.edge_segments == 0
    {
        return 12;
    }
    let r_safe = clamp_bevel_radius(params.half_extents, params.bevel_radius);
    if r_safe <= MATH_EPSILON {
        return 12;
    }
    let s = params.edge_segments;
    let (nx, ny, nz) = beveled_cube_axis_subdivs(params.half_extents, r_safe, s);
    let (nx, ny, nz, s) = (nx as usize, ny as usize, nz as usize, s as usize);
    4 * (nx * ny + ny * nz + nx * nz) + 8 * s * (nx + ny + nz) + 8 * s * s
}

/// Maps a point `p` on the unit cube `[-1, 1]³` analytically onto the unit sphere with uniform quad
/// distribution and zero pole pinching (`§2.1`).
#[inline]
pub fn spherify_cube_point(p: Vec3) -> Vec3 {
    let x2 = p.x * p.x;
    let y2 = p.y * p.y;
    let z2 = p.z * p.z;
    let sx = p.x
        * (1.0 - y2 * 0.5 - z2 * 0.5 + (y2 * z2) / 3.0)
            .max(0.0)
            .sqrt();
    let sy = p.y
        * (1.0 - z2 * 0.5 - x2 * 0.5 + (z2 * x2) / 3.0)
            .max(0.0)
            .sqrt();
    let sz = p.z
        * (1.0 - x2 * 0.5 - y2 * 0.5 + (x2 * y2) / 3.0)
            .max(0.0)
            .sqrt();
    Vec3::new(sx, sy, sz)
}

/// Evaluates the morphed `Cube → Quad Sphere` point and analytic smooth normal for cube coordinate `unit_cube_p`.
pub fn eval_quad_sphere_point(
    unit_cube_p: Vec3,
    center: Vec3,
    radius: f32,
    morph: f32,
) -> (Vec3, Vec3) {
    let t = morph.clamp(0.0, 1.0);
    let cube_p = unit_cube_p * radius;
    let sphere_p = spherify_cube_point(unit_cube_p) * radius;
    let local = cube_p.lerp(sphere_p, t);
    let normal = local.normalize_or_zero();
    let safe_normal = if normal.length_squared() > MATH_EPSILON {
        normal
    } else {
        Vec3::Y
    };
    (center + local, safe_normal)
}

/// Generates a watertight all-quad `Cube → Quad Sphere` [`PolyMesh`] (`§2.1`).
pub fn generate_quad_sphere_mesh(params: &QuadSphereParams) -> Result<PolyMesh, CoreError> {
    ensure_finite_vec3(params.center)?;
    ensure_finite_f32(params.radius)?;
    ensure_finite_f32(params.morph)?;
    if params.radius <= MATH_EPSILON
        || params.subdivisions == 0
        || params.subdivisions > MAX_SURFACE_DEFORM_SUBDIVISIONS
    {
        return Err(CoreError::OutOfBounds);
    }

    let n = params.subdivisions;
    let est_tris = quad_sphere_triangle_count(n);
    check_generated_triangle_limit("quad_sphere", est_tris, params.max_triangles)?;

    let mut vert_map: BTreeMap<[u32; 3], usize> = BTreeMap::new();
    let mut vertices: Vec<Vec3> = Vec::new();
    let mut proxy_normals: BTreeMap<usize, Vec3> = BTreeMap::new();
    let mut faces: Vec<Face> = Vec::with_capacity((6 * n * n) as usize);

    let t = params.morph.clamp(0.0, 1.0);
    let use_analytic_radial = params.smooth_shading && t >= 0.25;

    let mut get_or_insert = |gx: u32, gy: u32, gz: u32| -> usize {
        if let Some(&idx) = vert_map.get(&[gx, gy, gz]) {
            return idx;
        }
        let inv_n = 1.0 / (n as f32);
        let u = Vec3::new(
            (gx as f32) * inv_n * 2.0 - 1.0,
            (gy as f32) * inv_n * 2.0 - 1.0,
            (gz as f32) * inv_n * 2.0 - 1.0,
        );
        let (pos, radial_n) = eval_quad_sphere_point(u, params.center, params.radius, t);
        let idx = vertices.len();
        vertices.push(pos);
        vert_map.insert([gx, gy, gz], idx);
        if use_analytic_radial {
            proxy_normals.insert(idx, radial_n);
        }
        idx
    };

    // 6 cube faces with outward-CCW `(u, v)` parameterizations.
    for face_idx in 0..6u8 {
        for v in 0..n {
            for u in 0..n {
                let grid_pt = |du: u32, dv: u32| -> [u32; 3] {
                    let a = u + du;
                    let b = v + dv;
                    match face_idx {
                        0 => [n, b, n - a], // +X: U=-Z, V=+Y
                        1 => [0, b, a],     // -X: U=+Z, V=+Y
                        2 => [a, n, n - b], // +Y: U=+X, V=-Z
                        3 => [a, 0, b],     // -Y: U=+X, V=+Z
                        4 => [a, b, n],     // +Z: U=+X, V=+Y
                        _ => [n - a, b, 0], // -Z: U=-X, V=+Y
                    }
                };
                let c0 = grid_pt(0, 0);
                let c1 = grid_pt(1, 0);
                let c2 = grid_pt(1, 1);
                let c3 = grid_pt(0, 1);
                let i0 = get_or_insert(c0[0], c0[1], c0[2]);
                let i1 = get_or_insert(c1[0], c1[1], c1[2]);
                let i2 = get_or_insert(c2[0], c2[1], c2[2]);
                let i3 = get_or_insert(c3[0], c3[1], c3[2]);

                let inv_n = 1.0 / (n as f32);
                let u0 = u as f32 * inv_n;
                let u1 = (u + 1) as f32 * inv_n;
                let v0 = v as f32 * inv_n;
                let v1 = (v + 1) as f32 * inv_n;
                faces.push(Face::with_uvs(
                    vec![i0, i1, i2, i3],
                    params.material,
                    vec![[u0, v0], [u1, v0], [u1, v1], [u0, v1]],
                ));
            }
        }
    }

    let mut mesh = PolyMesh::from_geometry(vertices, faces);
    mesh.smooth_shading = params.smooth_shading;
    mesh.auto_smooth_angle_deg = if params.smooth_shading && !use_analytic_radial {
        Some(55.0)
    } else {
        None
    };
    mesh.proxy_normals = proxy_normals;
    Ok(mesh)
}

/// Maps a unit cube point `(x, y, z) ∈ [-1, 1]³` analytically onto a half-cylinder of `radius` and
/// `height` with flat cut plane at `z' = 0` and curved semicircular arc on `z' >= 0` (`§2.1`).
#[inline]
pub fn half_cylinder_cube_point(p: Vec3, radius: f32, height: f32, morph: f32) -> Vec3 {
    let t = morph.clamp(0.0, 1.0);
    let z_norm = ((p.z + 1.0) * 0.5).clamp(0.0, 1.0);
    let x_cyl = radius * p.x * (1.0 - 0.5 * z_norm * z_norm).max(0.0).sqrt();
    let z_cyl = radius * z_norm * (1.0 - 0.5 * p.x * p.x).max(0.0).sqrt();
    let y_cyl = p.y * (height * 0.5);

    let cube_p = Vec3::new(radius * p.x, y_cyl, radius * z_norm);
    let half_cyl_p = Vec3::new(x_cyl, y_cyl, z_cyl);
    cube_p.lerp(half_cyl_p, t)
}

/// Evaluates the analytic split normal for a point on a half-cylinder region (`§2.1`).
#[inline]
pub fn half_cylinder_analytic_normal(region: HalfCylinderRegion, local_pos: Vec3) -> Vec3 {
    match region {
        HalfCylinderRegion::CurvedWall => {
            let radial = Vec3::new(local_pos.x, 0.0, local_pos.z).normalize_or_zero();
            if radial.length_squared() > MATH_EPSILON {
                radial
            } else {
                Vec3::Z
            }
        }
        HalfCylinderRegion::FlatCutPlane => Vec3::NEG_Z,
        HalfCylinderRegion::TopCap => Vec3::Y,
        HalfCylinderRegion::BottomCap => Vec3::NEG_Y,
    }
}

/// Generates a watertight all-quad `Cube → All-Quad Half-Cylinder` [`PolyMesh`] with clean
/// hard-edge split shading between curved wall, flat cut plane, and top/bottom caps (`§2.1`).
pub fn generate_half_cylinder_mesh(params: &HalfCylinderParams) -> Result<PolyMesh, CoreError> {
    ensure_finite_vec3(params.center)?;
    ensure_finite_f32(params.radius)?;
    ensure_finite_f32(params.height)?;
    ensure_finite_f32(params.morph)?;
    if params.radius <= MATH_EPSILON
        || params.height <= MATH_EPSILON
        || params.radial_subdivisions == 0
        || params.radial_subdivisions > MAX_SURFACE_DEFORM_SUBDIVISIONS
        || params.height_subdivisions == 0
        || params.height_subdivisions > MAX_SURFACE_DEFORM_SUBDIVISIONS
    {
        return Err(CoreError::OutOfBounds);
    }

    let n = params.radial_subdivisions;
    let h = params.height_subdivisions;
    let est_quads = (2 * n * n + 4 * n * h) as usize;
    let est_tris = est_quads * 2;
    check_generated_triangle_limit("half_cylinder", est_tris, params.max_triangles)?;

    let mut vert_map: BTreeMap<[u32; 3], usize> = BTreeMap::new();
    let mut vertices: Vec<Vec3> = Vec::new();
    let mut faces: Vec<Face> = Vec::with_capacity(est_quads);

    let t = params.morph.clamp(0.0, 1.0);
    let mut get_or_insert = |gx: u32, gy: u32, gz: u32| -> usize {
        if let Some(&idx) = vert_map.get(&[gx, gy, gz]) {
            return idx;
        }
        let ux = (gx as f32) / (n as f32) * 2.0 - 1.0;
        let uy = (gy as f32) / (h as f32) * 2.0 - 1.0;
        let uz = (gz as f32) / (n as f32) * 2.0 - 1.0;
        let pos = params.center
            + half_cylinder_cube_point(Vec3::new(ux, uy, uz), params.radius, params.height, t);
        let idx = vertices.len();
        vertices.push(pos);
        vert_map.insert([gx, gy, gz], idx);
        idx
    };

    let inv_n = 1.0 / (n as f32);
    let inv_h = 1.0 / (h as f32);

    // Top cap (+Y, gy = h) and bottom cap (-Y, gy = 0): N × N quads each.
    for (is_top, gy) in [(true, h), (false, 0)] {
        for v in 0..n {
            for u in 0..n {
                let (c0, c1, c2, c3) = if is_top {
                    (
                        [u, gy, n - v],
                        [u + 1, gy, n - v],
                        [u + 1, gy, n - (v + 1)],
                        [u, gy, n - (v + 1)],
                    )
                } else {
                    (
                        [u, gy, v],
                        [u + 1, gy, v],
                        [u + 1, gy, v + 1],
                        [u, gy, v + 1],
                    )
                };
                let i0 = get_or_insert(c0[0], c0[1], c0[2]);
                let i1 = get_or_insert(c1[0], c1[1], c1[2]);
                let i2 = get_or_insert(c2[0], c2[1], c2[2]);
                let i3 = get_or_insert(c3[0], c3[1], c3[2]);
                faces.push(Face::with_uvs(
                    vec![i0, i1, i2, i3],
                    params.material,
                    vec![
                        [u as f32 * inv_n, v as f32 * inv_n],
                        [(u + 1) as f32 * inv_n, v as f32 * inv_n],
                        [(u + 1) as f32 * inv_n, (v + 1) as f32 * inv_n],
                        [u as f32 * inv_n, (v + 1) as f32 * inv_n],
                    ],
                ));
            }
        }
    }

    // 4 vertical walls: +X, -X, +Z (curved arc), and -Z (flat cut plane).
    for wall in 0..4u8 {
        for vy in 0..h {
            for u in 0..n {
                let pt = |du: u32, dy: u32| -> [u32; 3] {
                    let a = u + du;
                    let b = vy + dy;
                    match wall {
                        0 => [n, b, n - a], // +X curved
                        1 => [0, b, a],     // -X curved
                        2 => [a, b, n],     // +Z curved
                        _ => [n - a, b, 0], // -Z flat cut plane
                    }
                };
                let c0 = pt(0, 0);
                let c1 = pt(1, 0);
                let c2 = pt(1, 1);
                let c3 = pt(0, 1);
                let i0 = get_or_insert(c0[0], c0[1], c0[2]);
                let i1 = get_or_insert(c1[0], c1[1], c1[2]);
                let i2 = get_or_insert(c2[0], c2[1], c2[2]);
                let i3 = get_or_insert(c3[0], c3[1], c3[2]);
                faces.push(Face::with_uvs(
                    vec![i0, i1, i2, i3],
                    params.material,
                    vec![
                        [u as f32 * inv_n, vy as f32 * inv_h],
                        [(u + 1) as f32 * inv_n, vy as f32 * inv_h],
                        [(u + 1) as f32 * inv_n, (vy + 1) as f32 * inv_h],
                        [u as f32 * inv_n, (vy + 1) as f32 * inv_h],
                    ],
                ));
            }
        }
    }

    let mut mesh = PolyMesh::from_geometry(vertices, faces);
    // Adaptive auto-smooth keeps curved wall smooth even at coarse radial subdivisions (e.g. n=2,
    // where adjacent curved wall dihedral reaches ~67.5°) while still splitting 90° caps & cut plane.
    let smooth_threshold = (90.0_f32 / (n as f32) + 25.0).clamp(55.0, 82.0);
    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = Some(smooth_threshold);
    Ok(mesh)
}

/// Unified safe bevel radius clamp shared by [`bevel_cube_point`], [`bevel_cube_normal_with_k`],
/// and [`generate_beveled_cube_mesh`].
#[inline]
fn clamp_bevel_radius(half_extents: Vec3, bevel_radius: f32) -> f32 {
    let min_ext = half_extents.min_element().max(0.0);
    let max_bevel = (min_ext * 0.92).min((min_ext - 1e-4).max(0.0));
    bevel_radius.clamp(0.0, max_bevel)
}

/// Projects local point `p` onto a beveled box with `half_extents`, `bevel_radius`, and
/// $L_k$ Superellipse profile exponent `profile_k` via Inner-Core Clamp Projection (`§2.1`).
pub fn bevel_cube_point(p: Vec3, half_extents: Vec3, bevel_radius: f32, profile_k: f32) -> Vec3 {
    let r_safe = clamp_bevel_radius(half_extents, bevel_radius);
    if r_safe <= MATH_EPSILON {
        return p.clamp(-half_extents, half_extents);
    }
    let k = profile_k.clamp(MIN_SUPERELLIPSE_K, MAX_SUPERELLIPSE_K);
    let core = (half_extents - Vec3::splat(r_safe)).max(Vec3::ZERO);
    let q = p.clamp(-core, core);
    let d = p - q;
    if d.length_squared() <= 1e-12 {
        return p;
    }
    let lk = (d.x.abs().powf(k) + d.y.abs().powf(k) + d.z.abs().powf(k)).powf(1.0 / k);
    if !lk.is_finite() || lk <= MATH_EPSILON {
        return q;
    }
    q + d * (r_safe / lk)
}

/// Evaluates the exact analytic outward surface normal for a local point on an $L_k$ superellipse
/// beveled cube (`∇(||d||_k^k) ∝ (sign(d_i) * |d_i|^(k-1))`, `§2.1` / `IM-14`).
pub fn bevel_cube_normal_with_k(
    p: Vec3,
    half_extents: Vec3,
    bevel_radius: f32,
    profile_k: f32,
    fallback_axis_normal: Vec3,
) -> Vec3 {
    let r_safe = clamp_bevel_radius(half_extents, bevel_radius);
    if r_safe <= MATH_EPSILON {
        return fallback_axis_normal.normalize_or_zero();
    }
    let k = profile_k.clamp(MIN_SUPERELLIPSE_K, MAX_SUPERELLIPSE_K);
    let core = (half_extents - Vec3::splat(r_safe)).max(Vec3::ZERO);
    let q = p.clamp(-core, core);
    let d = p - q;
    if d.length_squared() <= 1e-10 {
        return fallback_axis_normal.normalize_or_zero();
    }
    let comp = |c: f32| -> f32 {
        let a = c.abs();
        if a <= 1e-7 {
            0.0
        } else {
            c.signum() * a.powf(k - 1.0)
        }
    };
    let grad = Vec3::new(comp(d.x), comp(d.y), comp(d.z));
    if grad.is_finite() && grad.length_squared() > 1e-12 {
        grad.normalize()
    } else {
        d.normalize()
    }
}

/// Evaluates the analytic outward surface normal for a round-fillet (`profile_k = 2.0`) beveled cube (`§2.1`).
pub fn bevel_cube_normal(
    p: Vec3,
    half_extents: Vec3,
    bevel_radius: f32,
    fallback_axis_normal: Vec3,
) -> Vec3 {
    bevel_cube_normal_with_k(p, half_extents, bevel_radius, 2.0, fallback_axis_normal)
}

fn push_oriented_quad(
    faces: &mut Vec<Face>,
    vertices: &[Vec3],
    mut idxs: [usize; 4],
    outward_hint: Vec3,
    material: PaletteIndex,
) {
    let p0 = vertices[idxs[0]];
    let p1 = vertices[idxs[1]];
    let p2 = vertices[idxs[2]];
    let n = (p1 - p0).cross(p2 - p0);
    if n.dot(outward_hint) < 0.0 {
        idxs.reverse();
    }
    faces.push(Face::new(idxs.to_vec(), material));
}

fn push_oriented_tri(
    faces: &mut Vec<Face>,
    vertices: &[Vec3],
    mut idxs: [usize; 3],
    outward_hint: Vec3,
    material: PaletteIndex,
) {
    let p0 = vertices[idxs[0]];
    let p1 = vertices[idxs[1]];
    let p2 = vertices[idxs[2]];
    let n = (p1 - p0).cross(p2 - p0);
    if n.dot(outward_hint) < 0.0 {
        idxs.swap(1, 2);
    }
    faces.push(Face::new(idxs.to_vec(), material));
}

/// Generates a watertight, polygon-efficient `Bevel of Cube` [`PolyMesh`] using Inner-Core Clamp
/// $L_k$ Superellipse projection and Edge-Only Subdivision (`12 + 24s + 8s²` triangles; `44` tris at
/// `edge_segments = 1`, `§2.1`).
pub fn generate_beveled_cube_mesh(params: &BeveledCubeParams) -> Result<PolyMesh, CoreError> {
    ensure_finite_vec3(params.center)?;
    ensure_finite_vec3(params.half_extents)?;
    ensure_finite_f32(params.bevel_radius)?;
    ensure_finite_f32(params.profile_k)?;

    if params.half_extents.x <= MATH_EPSILON
        || params.half_extents.y <= MATH_EPSILON
        || params.half_extents.z <= MATH_EPSILON
        || params.bevel_radius < 0.0
        || params.profile_k < MIN_SUPERELLIPSE_K
        || params.profile_k > MAX_SUPERELLIPSE_K
        || params.edge_segments > MAX_BEVEL_EDGE_SEGMENTS
    {
        return Err(CoreError::OutOfBounds);
    }

    let r_safe = clamp_bevel_radius(params.half_extents, params.bevel_radius);
    if r_safe <= MATH_EPSILON || params.edge_segments == 0 {
        // Degenerate zero-bevel: standard 6-quad watertight box.
        check_generated_triangle_limit("beveled_cube", 12, params.max_triangles)?;
        let e = params.half_extents;
        let c = params.center;
        let verts = vec![
            c + Vec3::new(-e.x, -e.y, -e.z),
            c + Vec3::new(e.x, -e.y, -e.z),
            c + Vec3::new(e.x, e.y, -e.z),
            c + Vec3::new(-e.x, e.y, -e.z),
            c + Vec3::new(-e.x, -e.y, e.z),
            c + Vec3::new(e.x, -e.y, e.z),
            c + Vec3::new(e.x, e.y, e.z),
            c + Vec3::new(-e.x, e.y, e.z),
        ];
        let m = params.material;
        let unit_uv = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let faces = vec![
            Face::with_uvs(vec![4, 5, 6, 7], m, unit_uv.clone()),
            Face::with_uvs(vec![1, 0, 3, 2], m, unit_uv.clone()),
            Face::with_uvs(vec![5, 1, 2, 6], m, unit_uv.clone()),
            Face::with_uvs(vec![0, 4, 7, 3], m, unit_uv.clone()),
            Face::with_uvs(vec![7, 6, 2, 3], m, unit_uv.clone()),
            Face::with_uvs(vec![0, 1, 5, 4], m, unit_uv),
        ];
        return Ok(PolyMesh::from_geometry(verts, faces));
    }

    let s = params.edge_segments;
    let k = params.profile_k;
    let core = (params.half_extents - Vec3::splat(r_safe)).max(Vec3::ZERO);

    // Subdivide elongated axes only when aspect ratio vs bevel strip or perpendicular flat span
    // would produce sliver triangles (`GH-07`, `TE-09`); standard proportions keep `nx = ny = nz = 1`.
    let span_x = 2.0 * core.x;
    let span_y = 2.0 * core.y;
    let span_z = 2.0 * core.z;
    let (nx, ny, nz) = beveled_cube_axis_subdivs(params.half_extents, r_safe, s);

    let est_tris = 4
        * (nx as usize * ny as usize + ny as usize * nz as usize + nx as usize * nz as usize)
        + 8 * (s as usize) * (nx as usize + ny as usize + nz as usize)
        + 8 * (s as usize) * (s as usize);
    check_generated_triangle_limit("beveled_cube", est_tris, params.max_triangles)?;

    // Combinatorial vertex table: key = (ix, iy, iz, i, j, m) where
    // ix in 0..=nx, iy in 0..=ny, iz in 0..=nz, and i + j + m = s.
    // Interior grid indices (0 < ix < nx) always have i = 0 (and similarly for iy/j, iz/m).
    let mut vert_map: BTreeMap<[u8; 6], usize> = BTreeMap::new();
    let mut vertices: Vec<Vec3> = Vec::new();
    let inv_s = 1.0 / (s as f32);

    let ensure_vert = |vert_map: &mut BTreeMap<[u8; 6], usize>,
                       vertices: &mut Vec<Vec3>,
                       ix: u32,
                       iy: u32,
                       iz: u32,
                       i: u32,
                       j: u32,
                       m: u32|
     -> usize {
        let key = [ix as u8, iy as u8, iz as u8, i as u8, j as u8, m as u8];
        if let Some(&idx) = vert_map.get(&key) {
            return idx;
        }
        let tx = if nx == 0 {
            0.0
        } else {
            (ix as f32) / (nx as f32)
        };
        let ty = if ny == 0 {
            0.0
        } else {
            (iy as f32) / (ny as f32)
        };
        let tz = if nz == 0 {
            0.0
        } else {
            (iz as f32) / (nz as f32)
        };
        let q = Vec3::new(
            (-core.x) + span_x * tx,
            (-core.y) + span_y * ty,
            (-core.z) + span_z * tz,
        );
        let sx = if ix == 0 { -1.0f32 } else { 1.0f32 };
        let sy = if iy == 0 { -1.0f32 } else { 1.0f32 };
        let sz = if iz == 0 { -1.0f32 } else { 1.0f32 };
        let d = Vec3::new(
            sx * (i as f32) * inv_s,
            sy * (j as f32) * inv_s,
            sz * (m as f32) * inv_s,
        );
        let lk = (d.x.abs().powf(k) + d.y.abs().powf(k) + d.z.abs().powf(k)).powf(1.0 / k);
        let local_p = if lk.is_finite() && lk > MATH_EPSILON {
            q + d * (r_safe / lk)
        } else {
            q
        };
        let idx = vertices.len();
        vertices.push(params.center + local_p);
        vert_map.insert(key, idx);
        idx
    };

    let mut faces: Vec<Face> = Vec::with_capacity(est_tris / 2 + 8);
    let mat = params.material;

    // 1. 6 flat center faces (subdivided along elongated axes to stay watertight & sliver-free).
    // ±X faces (ix in {0, nx}; i = s, j = 0, m = 0)
    for (sx_b, ix) in [(0u8, 0u32), (1u8, nx)] {
        let hint = if sx_b == 1 { Vec3::X } else { Vec3::NEG_X };
        for iy in 0..ny {
            for iz in 0..nz {
                let v0 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, s, 0, 0);
                let v1 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz + 1, s, 0, 0);
                let v2 = ensure_vert(&mut vert_map, &mut vertices, ix, iy + 1, iz + 1, s, 0, 0);
                let v3 = ensure_vert(&mut vert_map, &mut vertices, ix, iy + 1, iz, s, 0, 0);
                push_oriented_quad(&mut faces, &vertices, [v0, v1, v2, v3], hint, mat);
            }
        }
    }
    // ±Y faces (iy in {0, ny}; i = 0, j = s, m = 0)
    for (sy_b, iy) in [(0u8, 0u32), (1u8, ny)] {
        let hint = if sy_b == 1 { Vec3::Y } else { Vec3::NEG_Y };
        for ix in 0..nx {
            for iz in 0..nz {
                let v0 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, 0, s, 0);
                let v1 = ensure_vert(&mut vert_map, &mut vertices, ix + 1, iy, iz, 0, s, 0);
                let v2 = ensure_vert(&mut vert_map, &mut vertices, ix + 1, iy, iz + 1, 0, s, 0);
                let v3 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz + 1, 0, s, 0);
                push_oriented_quad(&mut faces, &vertices, [v0, v1, v2, v3], hint, mat);
            }
        }
    }
    // ±Z faces (iz in {0, nz}; i = 0, j = 0, m = s)
    for (sz_b, iz) in [(0u8, 0u32), (1u8, nz)] {
        let hint = if sz_b == 1 { Vec3::Z } else { Vec3::NEG_Z };
        for ix in 0..nx {
            for iy in 0..ny {
                let v0 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, 0, 0, s);
                let v1 = ensure_vert(&mut vert_map, &mut vertices, ix + 1, iy, iz, 0, 0, s);
                let v2 = ensure_vert(&mut vert_map, &mut vertices, ix + 1, iy + 1, iz, 0, 0, s);
                let v3 = ensure_vert(&mut vert_map, &mut vertices, ix, iy + 1, iz, 0, 0, s);
                push_oriented_quad(&mut faces, &vertices, [v0, v1, v2, v3], hint, mat);
            }
        }
    }

    // 2. 12 bevel edges (nx/ny/nz × s quads each).
    // 4 edges parallel to X (ix in 0..nx; i=0, j+m=s)
    for (sy_b, iy) in [(0u8, 0u32), (1u8, ny)] {
        for (sz_b, iz) in [(0u8, 0u32), (1u8, nz)] {
            let hint = Vec3::new(
                0.0,
                if sy_b == 1 { 1.0 } else { -1.0 },
                if sz_b == 1 { 1.0 } else { -1.0 },
            );
            for ix in 0..nx {
                for step in 0..s {
                    let j0 = step;
                    let m0 = s - step;
                    let j1 = step + 1;
                    let m1 = s - (step + 1);
                    let v0 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, 0, j0, m0);
                    let v1 = ensure_vert(&mut vert_map, &mut vertices, ix + 1, iy, iz, 0, j0, m0);
                    let v2 = ensure_vert(&mut vert_map, &mut vertices, ix + 1, iy, iz, 0, j1, m1);
                    let v3 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, 0, j1, m1);
                    push_oriented_quad(&mut faces, &vertices, [v0, v1, v2, v3], hint, mat);
                }
            }
        }
    }
    // 4 edges parallel to Y (iy in 0..ny; j=0, i+m=s)
    for (sx_b, ix) in [(0u8, 0u32), (1u8, nx)] {
        for (sz_b, iz) in [(0u8, 0u32), (1u8, nz)] {
            let hint = Vec3::new(
                if sx_b == 1 { 1.0 } else { -1.0 },
                0.0,
                if sz_b == 1 { 1.0 } else { -1.0 },
            );
            for iy in 0..ny {
                for step in 0..s {
                    let i0 = step;
                    let m0 = s - step;
                    let i1 = step + 1;
                    let m1 = s - (step + 1);
                    let v0 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, i0, 0, m0);
                    let v1 = ensure_vert(&mut vert_map, &mut vertices, ix, iy + 1, iz, i0, 0, m0);
                    let v2 = ensure_vert(&mut vert_map, &mut vertices, ix, iy + 1, iz, i1, 0, m1);
                    let v3 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, i1, 0, m1);
                    push_oriented_quad(&mut faces, &vertices, [v0, v1, v2, v3], hint, mat);
                }
            }
        }
    }
    // 4 edges parallel to Z (iz in 0..nz; m=0, i+j=s)
    for (sx_b, ix) in [(0u8, 0u32), (1u8, nx)] {
        for (sy_b, iy) in [(0u8, 0u32), (1u8, ny)] {
            let hint = Vec3::new(
                if sx_b == 1 { 1.0 } else { -1.0 },
                if sy_b == 1 { 1.0 } else { -1.0 },
                0.0,
            );
            for iz in 0..nz {
                for step in 0..s {
                    let i0 = step;
                    let j0 = s - step;
                    let i1 = step + 1;
                    let j1 = s - (step + 1);
                    let v0 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, i0, j0, 0);
                    let v1 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz + 1, i0, j0, 0);
                    let v2 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz + 1, i1, j1, 0);
                    let v3 = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, i1, j1, 0);
                    push_oriented_quad(&mut faces, &vertices, [v0, v1, v2, v3], hint, mat);
                }
            }
        }
    }

    // 3. 8 bevel corners (s² triangles each).
    for (sx_b, ix) in [(0u8, 0u32), (1u8, nx)] {
        for (sy_b, iy) in [(0u8, 0u32), (1u8, ny)] {
            for (sz_b, iz) in [(0u8, 0u32), (1u8, nz)] {
                let hint = Vec3::new(
                    if sx_b == 1 { 1.0 } else { -1.0 },
                    if sy_b == 1 { 1.0 } else { -1.0 },
                    if sz_b == 1 { 1.0 } else { -1.0 },
                );
                for i in 0..s {
                    let row_max = s - i;
                    for j in 0..row_max {
                        let m = s - i - j;
                        // Upward triangle: (i, j, m), (i+1, j, m-1), (i, j+1, m-1)
                        let a = ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, i, j, m);
                        let b =
                            ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, i + 1, j, m - 1);
                        let c =
                            ensure_vert(&mut vert_map, &mut vertices, ix, iy, iz, i, j + 1, m - 1);
                        push_oriented_tri(&mut faces, &vertices, [a, b, c], hint, mat);

                        // Downward triangle when within grid: (i+1, j, m-1), (i+1, j+1, m-2), (i, j+1, m-1)
                        if j + 1 < row_max {
                            let d = ensure_vert(
                                &mut vert_map,
                                &mut vertices,
                                ix,
                                iy,
                                iz,
                                i + 1,
                                j + 1,
                                m - 2,
                            );
                            push_oriented_tri(&mut faces, &vertices, [b, d, c], hint, mat);
                        }
                    }
                }
            }
        }
    }

    // Assign positive-winding, isotropic tangent-projected UVs in `[0, 1]` on every face so
    // beveled cubes (and blade guards/rivets) have 0 flipped faces and uniform texel density (`#18`).
    let max_span = (params.half_extents.max_element() * 2.0).max(MATH_EPSILON);
    let uv_scale = 0.9 / max_span;
    for face in &mut faces {
        if face.vertices.len() < 3 {
            continue;
        }
        let p0 = vertices[face.vertices[0]];
        let p1 = vertices[face.vertices[1]];
        let p2 = vertices[face.vertices[2]];
        let raw_n = (p1 - p0).cross(p2 - p0);
        let n = if raw_n.length_squared() > 1e-12 {
            raw_n.normalize()
        } else {
            Vec3::Y
        };
        let ref_up = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::Z };
        let tangent = ref_up.cross(n).normalize_or_zero();
        let tangent = if tangent.length_squared() > 1e-12 {
            tangent
        } else {
            Vec3::X
        };
        let bitangent = n.cross(tangent).normalize_or_zero();
        face.uvs = face
            .vertices
            .iter()
            .map(|&vi| {
                let rel = vertices[vi] - params.center;
                [
                    (rel.dot(tangent) * uv_scale + 0.5).clamp(0.0, 1.0),
                    (rel.dot(bitangent) * uv_scale + 0.5).clamp(0.0, 1.0),
                ]
            })
            .collect();
    }

    let mut mesh = PolyMesh::from_geometry(vertices, faces);
    // Flat chamfer (k ~ 1.0) uses hard-angle split; rounded/squircle fillets use smooth weighted shading.
    mesh.smooth_shading = true;
    mesh.auto_smooth_angle_deg = if k <= 1.15 || s == 1 {
        Some(35.0)
    } else {
        Some(65.0)
    };
    Ok(mesh)
}

#[cfg(test)]
mod te09_tests {
    use super::*;

    #[test]
    fn te09_beveled_cube_triangle_count_for_params_matches_generated_mesh() {
        // Standard 1x1x1 cube matches uniform formula.
        let uniform = BeveledCubeParams::default();
        assert_eq!(
            beveled_cube_triangle_count_for_params(&uniform),
            beveled_cube_triangle_count(uniform.edge_segments)
        );
        let uniform_mesh = generate_beveled_cube_mesh(&uniform).unwrap();
        assert_eq!(
            uniform_mesh.triangle_count(),
            beveled_cube_triangle_count_for_params(&uniform)
        );

        // Elongated thin beam subdivides past the old 32 cap (up to 128) and matches exact count.
        let elongated = BeveledCubeParams {
            half_extents: Vec3::new(10.0, 0.05, 0.05),
            bevel_radius: 0.01,
            edge_segments: 2,
            ..BeveledCubeParams::default()
        };
        let expected = beveled_cube_triangle_count_for_params(&elongated);
        assert!(expected > beveled_cube_triangle_count(elongated.edge_segments));
        let mesh = generate_beveled_cube_mesh(&elongated).unwrap();
        assert_eq!(mesh.triangle_count(), expected);

        // Zero-bevel degenerate box returns 12 triangles.
        let zero_bevel = BeveledCubeParams {
            bevel_radius: 0.0,
            ..BeveledCubeParams::default()
        };
        assert_eq!(beveled_cube_triangle_count_for_params(&zero_bevel), 12);
    }

    #[test]
    fn issue15_beveled_cube_thin_flat_plate_caps_subdivision_and_stays_clean() {
        let slab = BeveledCubeParams {
            center: Vec3::ZERO,
            half_extents: Vec3::new(3.18, 0.025, 3.18),
            bevel_radius: 0.02,
            profile_k: 2.0,
            edge_segments: 2,
            ..BeveledCubeParams::default()
        };
        let expected = beveled_cube_triangle_count_for_params(&slab);
        let mesh = generate_beveled_cube_mesh(&slab).unwrap();
        assert_eq!(mesh.triangle_count(), expected);
        assert!(
            mesh.triangle_count() < 1500,
            "thin wide beveled_cube slab must not over-subdivide to 10k+ tris (got {})",
            mesh.triangle_count()
        );
        let topo = crate::mesh::validate_mesh_topology(&mesh);
        assert_eq!(topo.sliver_triangles, 0, "expected 0 slivers: {topo:?}");
        assert_eq!(topo.non_manifold_edges, 0, "expected manifold: {topo:?}");
        assert!(topo.is_clean, "slab topology must be clean: {topo:?}");
    }
}
