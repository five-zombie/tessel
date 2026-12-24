mod array;
mod atlas;
mod auto_unwrap;
mod billboard;
mod bridge;
mod csg;
mod displace;
mod edit;
mod lod;
mod loop_cut;
mod primitives;
mod spatial_select;
pub(crate) mod surface_nets;
mod symmetry;
mod topology;
mod voxel_remesh;

#[cfg(test)]
mod tests;

pub use array::*;
pub use atlas::*;
pub use auto_unwrap::*;
pub use billboard::*;
pub use bridge::*;
pub use csg::*;
pub use displace::*;
pub use edit::*;
pub use lod::*;
pub use loop_cut::*;
pub use primitives::*;
pub use spatial_select::*;
pub use symmetry::*;
pub use topology::*;
pub use voxel_remesh::*;

/// Computes area-weighted smooth per-vertex normals across all faces of `mesh`,
/// fanning every polygon `1..(len - 1)` so quads and n-gons with non-planar or
/// collinear initial corners receive accurate normals.
pub(crate) fn compute_smooth_vertex_normals(mesh: &super::poly::PolyMesh) -> Vec<glam::Vec3> {
    let mut normals = vec![glam::Vec3::ZERO; mesh.vertices.len()];
    for face in &mesh.faces {
        let len = face.vertices.len();
        if len < 3 {
            continue;
        }
        let i0 = face.vertices[0];
        let Some(&v0) = mesh.vertices.get(i0) else {
            continue;
        };
        for fan in 1..(len - 1) {
            let i1 = face.vertices[fan];
            let i2 = face.vertices[fan + 1];
            let (Some(&v1), Some(&v2)) = (mesh.vertices.get(i1), mesh.vertices.get(i2)) else {
                continue;
            };
            let cross = (v1 - v0).cross(v2 - v0);
            if cross.is_finite() && cross.length_squared() > 1e-12 {
                if let Some(acc) = normals.get_mut(i0) {
                    *acc += cross;
                }
                if let Some(acc) = normals.get_mut(i1) {
                    *acc += cross;
                }
                if let Some(acc) = normals.get_mut(i2) {
                    *acc += cross;
                }
            }
        }
    }
    for n in &mut normals {
        let len = n.length();
        *n = if len > 1e-6 { *n / len } else { glam::Vec3::Y };
    }
    normals
}
