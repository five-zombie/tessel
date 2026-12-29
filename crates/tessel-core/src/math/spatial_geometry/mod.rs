//! Headless spatial & computational geometry math kernels (`SG1` & `SG2`, Issue #13):
//! - World-space triangle soup & flat AABB BVH (`SpatialMesh`, `SpatialTriangle`)
//! - Exact point/segment/triangle/mesh closest points & signed distance (`closest_distance`)
//! - 3x3 symmetric PCA eigensolver, tight OBB, 8 corners, 12 edges & pair distances (`obb_pca`)
//! - Relative orientation, dihedral face-to-face, edge-to-edge & 3-point angles (`angle`)
//! - Surface area, volume, center of mass, PCA axes & XZ support-polygon stability (`geometry_metrics`)
//! - OBB & triangle-BVH collision, contact points, overlap volume, MTV & resolution (`collision`)
//! - Continuous translation/rotation sweep collision with exact `toi` (`sweep`)

pub mod angle;
pub mod closest_distance;
pub mod collision;
pub mod geometry_metrics;
pub mod obb_pca;
pub mod sweep;

#[cfg(test)]
mod tests;

use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::bvh::{build_flat_bvh, BvhNode};
use crate::mesh::{FaceId, PolyMesh};

use super::nano::{ensure_finite_mat4, ensure_finite_quat, ensure_finite_vec3};
use super::spatial3d::{Aabb3, Obb3};

pub use angle::{
    compute_align_angle_rotation, compute_match_plane_rotation, measure_angle_segments,
    measure_angle_three_points, measure_angle_vectors, measure_dihedral_angle,
    measure_mesh_faces_dihedral, measure_relative_orientation, AngleReport, DihedralAngleReport,
    RelativeOrientationReport,
};
pub use closest_distance::{
    closest_point_on_triangle_detailed, closest_points_segments_3d, closest_points_triangles_3d,
    measure_mesh_distance, measure_point_to_mesh_distance, point_in_closed_mesh,
    winding_number_mesh, MeshDistanceReport, PointMeshDistanceReport, SpatialRelation,
    TriangleClosestPoint, TriangleFeature, TrianglePairClosest,
};
pub use collision::{
    check_mesh_collision, check_obb_collision, compute_collision_resolution, obb_overlap_volume,
    triangle_triangle_intersection_3d, CollisionContact, CollisionMode, CollisionReport,
    CollisionResolutionReport, TriangleIntersection3D,
};
pub use geometry_metrics::{
    measure_mesh_geometry, measure_poly_mesh_geometry, GeometryMetricsReport, SupportPolygonReport,
};
pub use obb_pca::{
    compute_pca_mesh, compute_pca_points, fit_tight_obb_mesh, fit_tight_obb_points,
    measure_obb_pair_corners_and_edges, obb_corners, obb_edges, ObbCornerPairDistance, ObbEdge,
    ObbEdgePairDistance, ObbPairMeasurements, PcaBasis3D, TightObbReport, OBB_EDGE_INDICES,
};
pub use sweep::{
    sweep_mesh_collision, sweep_mesh_collision_with_options, SweepCollisionReport, SweepMotion,
    SweepOptions,
};

const TRIANGLE_AREA_EPS_SQ: f32 = 1e-12;
const SPATIAL_BVH_MAX_LEAF_TRIS: usize = 8;
const SPATIAL_BVH_MAX_DEPTH: usize = 32;
const SPATIAL_BVH_MAX_NODES: usize = 262_144;

/// A single validated non-degenerate CCW triangle in world space carrying source `FaceId`
/// and vertex indices into its owning [`SpatialMesh`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpatialTriangle {
    pub vertices: [usize; 3],
    pub face_id: FaceId,
    pub normal: Vec3,
    pub centroid: Vec3,
    pub aabb_min: Vec3,
    pub aabb_max: Vec3,
}

/// Validated world-space triangulated mesh with an immutable flat AABB BVH for exact
/// closest-point, signed-distance, PCA/OBB, and geometric metric queries (`SG1`).
#[derive(Debug, Clone)]
pub struct SpatialMesh {
    vertices: Vec<Vec3>,
    triangles: Vec<SpatialTriangle>,
    bvh_nodes: Vec<BvhNode>,
    aabb: Aabb3,
}

impl SpatialMesh {
    /// Builds a [`SpatialMesh`] from raw indexed world-space vertices and CCW triangle indices.
    pub fn from_indexed(vertices: &[Vec3], triangles: &[[usize; 3]]) -> Result<Self, CoreError> {
        if vertices.is_empty() || triangles.is_empty() {
            return Err(CoreError::InvalidGeometry {
                operation: "SpatialMesh::from_indexed".into(),
                reason: "mesh must contain at least one vertex and one triangle".into(),
            });
        }
        let mut verts = Vec::with_capacity(vertices.len());
        for &v in vertices {
            verts.push(ensure_finite_vec3(v)?);
        }

        let mut tris = Vec::with_capacity(triangles.len());
        for (idx, &[i0, i1, i2]) in triangles.iter().enumerate() {
            let (Some(&v0), Some(&v1), Some(&v2)) = (verts.get(i0), verts.get(i1), verts.get(i2))
            else {
                return Err(CoreError::OutOfBounds);
            };
            if i0 == i1 || i1 == i2 || i2 == i0 {
                continue;
            }
            let cross = (v1 - v0).cross(v2 - v0);
            let len_sq = cross.length_squared();
            if !len_sq.is_finite() || len_sq <= TRIANGLE_AREA_EPS_SQ {
                continue;
            }
            let normal = cross / len_sq.sqrt();
            tris.push(SpatialTriangle {
                vertices: [i0, i1, i2],
                face_id: FaceId(idx),
                normal,
                centroid: (v0 + v1 + v2) / 3.0,
                aabb_min: v0.min(v1).min(v2),
                aabb_max: v0.max(v1).max(v2),
            });
        }
        Self::finalize(verts, tris, "SpatialMesh::from_indexed")
    }

    /// Builds a [`SpatialMesh`] from a [`PolyMesh`] transformed by `world_matrix`.
    ///
    /// Automatically flips triangle winding when `world_matrix.determinant() < 0.0` so outward
    /// CCW orientation is preserved under reflection scales.
    pub fn from_poly_mesh(mesh: &PolyMesh, world_matrix: Mat4) -> Result<Self, CoreError> {
        ensure_finite_mat4(world_matrix)?;
        if mesh.vertices.is_empty() || mesh.faces.is_empty() {
            return Err(CoreError::InvalidGeometry {
                operation: "SpatialMesh::from_poly_mesh".into(),
                reason: "poly mesh has no vertices or faces".into(),
            });
        }
        let mut verts = Vec::with_capacity(mesh.vertices.len());
        for &v in &mesh.vertices {
            ensure_finite_vec3(v)?;
            let wp = world_matrix.transform_point3(v);
            verts.push(ensure_finite_vec3(wp)?);
        }

        let flip_winding = world_matrix.determinant() < 0.0;
        let mut tris = Vec::with_capacity(mesh.faces.len());
        for (fi, face) in mesh.faces.iter().enumerate() {
            if face.vertices.len() < 3 {
                continue;
            }
            let i0 = face.vertices[0];
            let Some(&v0) = verts.get(i0) else {
                return Err(CoreError::OutOfBounds);
            };
            for k in 1..(face.vertices.len() - 1) {
                let (i1, i2) = if flip_winding {
                    (face.vertices[k + 1], face.vertices[k])
                } else {
                    (face.vertices[k], face.vertices[k + 1])
                };
                let (Some(&v1), Some(&v2)) = (verts.get(i1), verts.get(i2)) else {
                    return Err(CoreError::OutOfBounds);
                };
                if i0 == i1 || i1 == i2 || i2 == i0 {
                    continue;
                }
                let cross = (v1 - v0).cross(v2 - v0);
                let len_sq = cross.length_squared();
                if !len_sq.is_finite() || len_sq <= TRIANGLE_AREA_EPS_SQ {
                    continue;
                }
                let normal = cross / len_sq.sqrt();
                tris.push(SpatialTriangle {
                    vertices: [i0, i1, i2],
                    face_id: FaceId(fi),
                    normal,
                    centroid: (v0 + v1 + v2) / 3.0,
                    aabb_min: v0.min(v1).min(v2),
                    aabb_max: v0.max(v1).max(v2),
                });
            }
        }
        Self::finalize(verts, tris, "SpatialMesh::from_poly_mesh")
    }

    /// Builds a closed outward-CCW 8-vertex, 12-triangle [`SpatialMesh`] matching `aabb`.
    pub fn from_aabb(aabb: &Aabb3) -> Result<Self, CoreError> {
        let validated = Aabb3::new(aabb.min, aabb.max)?;
        let obb = Obb3::new(
            validated.center(),
            validated.half_extents(),
            glam::Quat::IDENTITY,
        )?;
        Self::from_obb(&obb)
    }

    /// Builds a closed outward-CCW 8-vertex, 12-triangle [`SpatialMesh`] matching `obb`.
    pub fn from_obb(obb: &Obb3) -> Result<Self, CoreError> {
        let validated = Obb3::new(obb.center, obb.half_extents, obb.orientation)?;
        let corners = obb_corners(&validated);
        // Corner index bitmask: bit 0 = +X, bit 1 = +Y, bit 2 = +Z.
        // All 12 triangles follow outward right-handed CCW winding.
        const BOX_TRIS: [[usize; 3]; 12] = [
            // +Z face (4, 5, 7, 6)
            [4, 5, 7],
            [4, 7, 6],
            // -Z face (1, 0, 2, 3)
            [1, 0, 2],
            [1, 2, 3],
            // +X face (5, 1, 3, 7)
            [5, 1, 3],
            [5, 3, 7],
            // -X face (0, 4, 6, 2)
            [0, 4, 6],
            [0, 6, 2],
            // +Y face (6, 7, 3, 2)
            [6, 7, 3],
            [6, 3, 2],
            // -Y face (0, 1, 5, 4)
            [0, 1, 5],
            [0, 5, 4],
        ];
        Self::from_indexed(&corners, &BOX_TRIS)
    }

    fn finalize(
        vertices: Vec<Vec3>,
        mut triangles: Vec<SpatialTriangle>,
        operation: &str,
    ) -> Result<Self, CoreError> {
        if triangles.is_empty() {
            return Err(CoreError::InvalidGeometry {
                operation: operation.into(),
                reason: "all triangles are degenerate".into(),
            });
        }
        let aabb = Aabb3::from_points(&vertices)?;
        let bvh_nodes = build_flat_bvh(
            &mut triangles,
            SPATIAL_BVH_MAX_LEAF_TRIS,
            SPATIAL_BVH_MAX_DEPTH,
            SPATIAL_BVH_MAX_NODES,
            |tri| (tri.aabb_min, tri.aabb_max),
            |tri| tri.centroid,
        );
        Ok(Self {
            vertices,
            triangles,
            bvh_nodes,
            aabb,
        })
    }

    #[inline]
    pub fn vertices(&self) -> &[Vec3] {
        &self.vertices
    }

    #[inline]
    pub fn triangles(&self) -> &[SpatialTriangle] {
        &self.triangles
    }

    #[inline]
    pub fn aabb(&self) -> Aabb3 {
        self.aabb
    }

    #[inline]
    pub(crate) fn bvh_nodes(&self) -> &[BvhNode] {
        &self.bvh_nodes
    }

    #[inline]
    pub fn triangle_positions(&self, tri: &SpatialTriangle) -> Option<[Vec3; 3]> {
        Some([
            *self.vertices.get(tri.vertices[0])?,
            *self.vertices.get(tri.vertices[1])?,
            *self.vertices.get(tri.vertices[2])?,
        ])
    }

    /// Returns a rigidly transformed copy of this mesh (`p' = pivot + translation + rotation * (p - pivot)`),
    /// refitting the existing flat BVH in `O(V + T + N)` without rebuilding tree topology.
    pub fn transformed_rigid(
        &self,
        rotation: Quat,
        pivot: Vec3,
        translation: Vec3,
    ) -> Result<Self, CoreError> {
        let q = ensure_finite_quat(rotation)?;
        let piv = ensure_finite_vec3(pivot)?;
        let trans = ensure_finite_vec3(translation)?;
        let mut out = self.clone();
        self.refit_from_rigid(q, piv, trans, &mut out);
        Ok(out)
    }

    /// Refits `dst` (which must have been cloned from `self`) to the rigid pose
    /// `p' = pivot + translation + rotation * (p - pivot)` with zero heap allocations.
    pub(crate) fn refit_from_rigid(
        &self,
        rotation: Quat,
        pivot: Vec3,
        translation: Vec3,
        dst: &mut Self,
    ) {
        let q = rotation.normalize();
        let origin_shift = pivot + translation;
        for (dst_v, &src_v) in dst.vertices.iter_mut().zip(self.vertices.iter()) {
            *dst_v = origin_shift + q * (src_v - pivot);
        }

        for (dst_t, src_t) in dst.triangles.iter_mut().zip(self.triangles.iter()) {
            let v0 = dst.vertices[src_t.vertices[0]];
            let v1 = dst.vertices[src_t.vertices[1]];
            let v2 = dst.vertices[src_t.vertices[2]];
            dst_t.normal = (q * src_t.normal).normalize_or_zero();
            dst_t.centroid = (v0 + v1 + v2) / 3.0;
            dst_t.aabb_min = v0.min(v1).min(v2);
            dst_t.aabb_max = v0.max(v1).max(v2);
        }

        // Bottom-up BVH refit: children always have strictly larger indices than parents.
        let node_count = dst.bvh_nodes.len();
        for idx in (0..node_count).rev() {
            let node = dst.bvh_nodes[idx];
            if node.count > 0 {
                let start = node.left_or_first as usize;
                let end = start
                    .saturating_add(node.count as usize)
                    .min(dst.triangles.len());
                let mut bmin = Vec3::splat(f32::INFINITY);
                let mut bmax = Vec3::splat(f32::NEG_INFINITY);
                for tri in &dst.triangles[start..end] {
                    bmin = bmin.min(tri.aabb_min);
                    bmax = bmax.max(tri.aabb_max);
                }
                dst.bvh_nodes[idx].aabb_min = bmin;
                dst.bvh_nodes[idx].aabb_max = bmax;
            } else {
                let left_idx = node.left_or_first as usize;
                let right_idx = left_idx.saturating_add(1);
                if let (Some(l), Some(r)) = (
                    dst.bvh_nodes.get(left_idx).copied(),
                    dst.bvh_nodes.get(right_idx).copied(),
                ) {
                    dst.bvh_nodes[idx].aabb_min = l.aabb_min.min(r.aabb_min);
                    dst.bvh_nodes[idx].aabb_max = l.aabb_max.max(r.aabb_max);
                }
            }
        }

        if let Some(root) = dst.bvh_nodes.first() {
            dst.aabb = Aabb3 {
                min: root.aabb_min,
                max: root.aabb_max,
            };
        }
    }

    /// Returns `true` when every undirected canonical edge is incident to exactly 2 triangles
    /// (closed watertight 2-manifold without boundary holes).
    pub fn is_closed_manifold(&self) -> bool {
        if self.triangles.len() < 4 {
            return false;
        }
        let mut edges = Vec::with_capacity(self.triangles.len() * 3);
        for tri in &self.triangles {
            let [a, b, c] = tri.vertices;
            edges.push(if a < b { (a, b) } else { (b, a) });
            edges.push(if b < c { (b, c) } else { (c, b) });
            edges.push(if c < a { (c, a) } else { (a, c) });
        }
        edges.sort_unstable();
        let mut i = 0usize;
        while i < edges.len() {
            let e = edges[i];
            let mut count = 1usize;
            while i + count < edges.len() && edges[i + count] == e {
                count += 1;
            }
            if count != 2 {
                return false;
            }
            i += count;
        }
        true
    }
}
