//! Geometric property measurements (`SG1`, Issue #13):
//! surface area, signed/unsigned volume, translation-invariant center of mass,
//! watertight check, PCA axes, tight OBB, and XZ support-polygon stability check.

use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::PolyMesh;

use super::super::nano::{ensure_finite_f32, MATH_EPSILON};
use super::super::spatial2d::{convex_hull_2d, distance_to_segment_2d, point_in_polygon_2d};
use super::super::spatial3d::{Aabb3, Obb3};
use super::obb_pca::{compute_pca_mesh, fit_tight_obb_mesh};
use super::SpatialMesh;

/// XZ ground support-polygon stability analysis for a 3D mesh (`+Y` up).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SupportPolygonReport {
    /// Minimum world Y coordinate of the mesh vertices.
    pub support_y: f32,
    /// Vertical contact band `[support_y, support_y + contact_tolerance]` used for hull vertices.
    pub contact_tolerance: f32,
    /// 2D CCW convex hull `(x, z)` of bottom-contact vertices.
    pub hull_xz: Vec<Vec2>,
    /// Area of the 2D support polygon in square meters.
    pub support_area: f32,
    /// XZ projection of the mesh's center of mass.
    pub com_xz: Vec2,
    /// `true` when `com_xz` lies inside or on the boundary of `hull_xz`.
    pub is_stable: bool,
    /// Signed distance margin in meters (`>= 0.0` inside support hull, `< 0.0` outside).
    pub stability_margin: f32,
}

/// Complete geometric property report for a world-space mesh (`measure_geometry`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeometryMetricsReport {
    pub vertex_count: usize,
    pub triangle_count: usize,
    pub surface_area: f32,
    /// Signed volume `V = (1/6) sum (v0' . (v1' x v2'))` computed in local shifted `f64` coords.
    pub signed_volume: f32,
    /// Unsigned volume magnitude `|signed_volume|`.
    pub volume: f32,
    pub has_inverted_winding: bool,
    /// `true` when every undirected edge is shared by exactly 2 triangles.
    pub is_watertight: bool,
    /// Volume-weighted center of mass for closed meshes, or area-weighted surface centroid for open sheets.
    pub center_of_mass: Vec3,
    /// Right-handed orthonormal PCA axes sorted by descending variance.
    pub pca_axes: [Vec3; 3],
    /// Non-negative PCA eigenvalues corresponding to `pca_axes`.
    pub pca_eigenvalues: [f32; 3],
    pub aabb: Aabb3,
    pub obb: Obb3,
    pub support_polygon: SupportPolygonReport,
}

/// Computes surface area, signed/unsigned volume, center of mass, PCA axes, tight OBB,
/// and XZ support-polygon stability for a [`SpatialMesh`].
///
/// When `support_tolerance` is `None`, defaults to `(height * 0.01).clamp(1e-4, 0.02)`.
pub fn measure_mesh_geometry(
    mesh: &SpatialMesh,
    support_tolerance: Option<f32>,
) -> Result<GeometryMetricsReport, CoreError> {
    let aabb = mesh.aabb();
    let tol = match support_tolerance {
        Some(t) => {
            let t = ensure_finite_f32(t)?;
            if t < 0.0 {
                return Err(CoreError::OutOfBounds);
            }
            t
        }
        None => (aabb.size().y * 0.01).clamp(1e-4, 0.02),
    };

    // Shift vertices by AABB center in f64 before volume/COM integration to eliminate
    // catastrophic floating-point cancellation for meshes positioned far from the world origin.
    let origin = aabb.center();
    let ox = origin.x as f64;
    let oy = origin.y as f64;
    let oz = origin.z as f64;

    let mut area_sum = 0.0_f64;
    let mut area_centroid_accum = [0.0_f64; 3];
    let mut signed_vol6 = 0.0_f64;
    let mut vol_com_accum = [0.0_f64; 3];

    for tri in mesh.triangles() {
        let Some([v0, v1, v2]) = mesh.triangle_positions(tri) else {
            return Err(CoreError::OutOfBounds);
        };
        let p0 = [v0.x as f64 - ox, v0.y as f64 - oy, v0.z as f64 - oz];
        let p1 = [v1.x as f64 - ox, v1.y as f64 - oy, v1.z as f64 - oz];
        let p2 = [v2.x as f64 - ox, v2.y as f64 - oy, v2.z as f64 - oz];

        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
        let nx = e1[1] * e2[2] - e1[2] * e2[1];
        let ny = e1[2] * e2[0] - e1[0] * e2[2];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];
        let area = 0.5 * (nx * nx + ny * ny + nz * nz).sqrt();

        if area > 0.0 && area.is_finite() {
            area_sum += area;
            area_centroid_accum[0] += area * (p0[0] + p1[0] + p2[0]) / 3.0;
            area_centroid_accum[1] += area * (p0[1] + p1[1] + p2[1]) / 3.0;
            area_centroid_accum[2] += area * (p0[2] + p1[2] + p2[2]) / 3.0;
        }

        let cx = p1[1] * p2[2] - p1[2] * p2[1];
        let cy = p1[2] * p2[0] - p1[0] * p2[2];
        let cz = p1[0] * p2[1] - p1[1] * p2[0];
        let tet_vol6 = p0[0] * cx + p0[1] * cy + p0[2] * cz;
        signed_vol6 += tet_vol6;
        vol_com_accum[0] += tet_vol6 * (p0[0] + p1[0] + p2[0]);
        vol_com_accum[1] += tet_vol6 * (p0[1] + p1[1] + p2[1]);
        vol_com_accum[2] += tet_vol6 * (p0[2] + p1[2] + p2[2]);
    }

    let is_watertight = mesh.is_closed_manifold();
    let signed_volume = (signed_vol6 / 6.0) as f32;
    let center_of_mass = if is_watertight && signed_vol6.abs() > 1e-12 {
        let denom = 4.0 * signed_vol6;
        Vec3::new(
            (ox + vol_com_accum[0] / denom) as f32,
            (oy + vol_com_accum[1] / denom) as f32,
            (oz + vol_com_accum[2] / denom) as f32,
        )
    } else if area_sum > 1e-12 {
        Vec3::new(
            (ox + area_centroid_accum[0] / area_sum) as f32,
            (oy + area_centroid_accum[1] / area_sum) as f32,
            (oz + area_centroid_accum[2] / area_sum) as f32,
        )
    } else {
        origin
    };

    let pca = compute_pca_mesh(mesh)?;
    let tight_obb = fit_tight_obb_mesh(mesh)?;
    let support_polygon = evaluate_support_polygon(mesh, center_of_mass, tol);

    Ok(GeometryMetricsReport {
        vertex_count: mesh.vertices().len(),
        triangle_count: mesh.triangles().len(),
        surface_area: area_sum as f32,
        signed_volume,
        volume: signed_volume.abs(),
        has_inverted_winding: is_watertight && signed_volume < -MATH_EPSILON,
        is_watertight,
        center_of_mass,
        pca_axes: pca.axes,
        pca_eigenvalues: pca.eigenvalues,
        aabb,
        obb: tight_obb.obb,
        support_polygon,
    })
}

/// Convenience wrapper measuring geometric metrics of a [`PolyMesh`] under `world_matrix`.
pub fn measure_poly_mesh_geometry(
    mesh: &PolyMesh,
    world_matrix: Mat4,
    support_tolerance: Option<f32>,
) -> Result<GeometryMetricsReport, CoreError> {
    let spatial = SpatialMesh::from_poly_mesh(mesh, world_matrix)?;
    measure_mesh_geometry(&spatial, support_tolerance)
}

fn evaluate_support_polygon(
    mesh: &SpatialMesh,
    center_of_mass: Vec3,
    contact_tolerance: f32,
) -> SupportPolygonReport {
    let aabb = mesh.aabb();
    let support_y = aabb.min.y;
    let cutoff = support_y + contact_tolerance;
    // Shift XZ coordinates relative to the AABB center before hull/area/containment math
    // to prevent catastrophic f32 shoelace cancellation for meshes far from the world origin.
    let anchor_xz = Vec2::new(aabb.center().x, aabb.center().z);
    let contact_local: Vec<Vec2> = mesh
        .vertices()
        .iter()
        .filter(|v| v.y <= cutoff)
        .map(|v| Vec2::new(v.x - anchor_xz.x, v.z - anchor_xz.y))
        .collect();

    let hull_local = convex_hull_2d(&contact_local);
    let support_area = polygon_area_2d_f64(&hull_local);
    let com_xz = Vec2::new(center_of_mass.x, center_of_mass.z);
    let com_local = com_xz - anchor_xz;

    let (is_stable, stability_margin) = if hull_local.len() >= 3 && support_area > MATH_EPSILON {
        let inside = point_in_polygon_2d(com_local, &hull_local);
        let mut edge_dist = f32::INFINITY;
        for i in 0..hull_local.len() {
            let a = hull_local[i];
            let b = hull_local[(i + 1) % hull_local.len()];
            edge_dist = edge_dist.min(distance_to_segment_2d(com_local, a, b));
        }
        let edge_dist = if edge_dist.is_finite() {
            edge_dist
        } else {
            0.0
        };
        (inside, if inside { edge_dist } else { -edge_dist })
    } else if hull_local.len() == 2 {
        let d = distance_to_segment_2d(com_local, hull_local[0], hull_local[1]);
        let on_seg = d <= MATH_EPSILON;
        (on_seg, if on_seg { 0.0 } else { -d })
    } else if hull_local.len() == 1 {
        let d = com_local.distance(hull_local[0]);
        let on_pt = d <= MATH_EPSILON;
        (on_pt, if on_pt { 0.0 } else { -d })
    } else {
        (false, 0.0)
    };

    let hull_xz = hull_local.into_iter().map(|p| p + anchor_xz).collect();

    SupportPolygonReport {
        support_y,
        contact_tolerance,
        hull_xz,
        support_area,
        com_xz,
        is_stable,
        stability_margin,
    }
}

fn polygon_area_2d_f64(poly: &[Vec2]) -> f32 {
    if poly.len() < 3 {
        return 0.0;
    }
    let o = poly[0];
    let ox = o.x as f64;
    let oy = o.y as f64;
    let mut sum = 0.0_f64;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let ax = a.x as f64 - ox;
        let ay = a.y as f64 - oy;
        let bx = b.x as f64 - ox;
        let by = b.y as f64 - oy;
        sum += ax * by - bx * ay;
    }
    (0.5 * sum.abs()) as f32
}
