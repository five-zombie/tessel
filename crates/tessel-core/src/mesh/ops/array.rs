use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::character::{safe_decompose_trs, safe_quat_normalize};
use crate::error::CoreError;
use crate::mesh::lowpoly::LowPolyMesh;
use crate::scene::Transform;

/// Maximum copy count for linear and radial array operations (`D1b`).
pub const MAX_ARRAY_COUNT: usize = 256;

/// Polycount guard when baking array copies into one merged mesh (`D1b`).
const MAX_MERGED_ARRAY_VERTICES: usize = 262_144;
const MAX_MERGED_ARRAY_FACES: usize = 262_144;

/// Parameters for `mesh_array_linear` (`D1b`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LinearArrayParams {
    /// Total element count including the source element (`2..=256`).
    pub count: usize,
    /// Per-step translation offset `[dx, dy, dz]`.
    pub offset: Vec3,
    /// Optional incremental XYZ Euler rotation in degrees per step.
    pub rotation_step_deg: Vec3,
    /// Optional multiplicative per-step scale factor (default `Vec3::ONE`).
    pub scale_step: Vec3,
}

impl LinearArrayParams {
    pub fn validate(&self) -> Result<(), CoreError> {
        if !(2..=MAX_ARRAY_COUNT).contains(&self.count)
            || !self.offset.is_finite()
            || !self.rotation_step_deg.is_finite()
            || !self.scale_step.is_finite()
            || self.scale_step.x <= 1e-3
            || self.scale_step.y <= 1e-3
            || self.scale_step.z <= 1e-3
        {
            return Err(CoreError::OutOfBounds);
        }
        Ok(())
    }
}

/// Parameters for `mesh_array_radial` (`D1b`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RadialArrayParams {
    /// Total element count along the circle or arc (`2..=256`).
    pub count: usize,
    /// Radius from `center` in the plane perpendicular to `axis` (`>= 0.0`).
    pub radius: f32,
    /// Center of the ring/arc.
    pub center: Vec3,
    /// Starting angle in degrees (`0.0` lies along `+X` for Y/Z axis, `+Y` for X axis).
    pub start_angle_deg: f32,
    /// Total angular sweep in degrees (default `360.0`; non-zero, `[-3600.0, 3600.0]`).
    pub angle_deg: f32,
    /// Rotation axis index (`0=X`, `1=Y`, `2=Z`).
    pub axis: u8,
    /// When `true`, rotates each element around `axis` to follow the arc orientation.
    pub align_to_arc: bool,
    /// When `true` on a full `360°` sweep, places the last element at `start + angle_deg` instead of dividing by `count`.
    pub include_end: bool,
}

impl RadialArrayParams {
    pub fn validate(&self) -> Result<(), CoreError> {
        if !(2..=MAX_ARRAY_COUNT).contains(&self.count)
            || !self.radius.is_finite()
            || self.radius < 0.0
            || !self.center.is_finite()
            || !self.start_angle_deg.is_finite()
            || !self.angle_deg.is_finite()
            || self.angle_deg.abs() < 1e-4
            || self.angle_deg.abs() > 3600.0
            || self.axis > 2
        {
            return Err(CoreError::OutOfBounds);
        }
        Ok(())
    }

    fn angle_at(&self, index: usize) -> f32 {
        let is_full_circle = (self.angle_deg.abs() - 360.0).abs() <= 1e-3 && !self.include_end;
        let denom = if is_full_circle {
            self.count as f32
        } else {
            (self.count - 1) as f32
        };
        (self.start_angle_deg + self.angle_deg * (index as f32 / denom)).to_radians()
    }

    fn radial_offset(&self, theta: f32) -> Vec3 {
        let (s, c) = theta.sin_cos();
        match self.axis {
            0 => Vec3::new(0.0, c * self.radius, s * self.radius),
            1 => Vec3::new(c * self.radius, 0.0, s * self.radius),
            _ => Vec3::new(c * self.radius, s * self.radius, 0.0),
        }
    }

    fn arc_rotation(&self, theta: f32) -> Quat {
        match self.axis {
            0 => Quat::from_rotation_x(theta),
            // Right-handed +Y rotation maps +X -> (cos a, 0, -sin a), so -theta maps +X -> (cos theta, 0, sin theta).
            1 => Quat::from_rotation_y(-theta),
            _ => Quat::from_rotation_z(theta),
        }
    }
}

/// Computes `params.count` transforms starting from `base` (element 0 = `base`) along a linear step (`D1b`).
pub fn compute_linear_array_transforms(
    base: &Transform,
    params: &LinearArrayParams,
) -> Result<Vec<Transform>, CoreError> {
    params.validate()?;
    if !base.translation.is_finite() || !base.rotation.is_finite() || !base.scale.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let base_rot = safe_quat_normalize(base.rotation);
    let step_rot = Quat::from_euler(
        EulerRot::XYZ,
        params.rotation_step_deg.x.to_radians(),
        params.rotation_step_deg.y.to_radians(),
        params.rotation_step_deg.z.to_radians(),
    );

    let mut out = Vec::with_capacity(params.count);
    let mut cur_rot = base_rot;
    let mut cur_scale = base.scale;
    for i in 0..params.count {
        if i > 0 {
            cur_rot = safe_quat_normalize(step_rot * cur_rot);
            cur_scale *= params.scale_step;
            if !cur_scale.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
        }
        out.push(Transform {
            translation: base.translation + params.offset * (i as f32),
            rotation: cur_rot,
            scale: cur_scale,
        });
    }
    Ok(out)
}

/// Computes `params.count` transforms distributed around a circle or arc (`D1b`).
pub fn compute_radial_array_transforms(
    base: &Transform,
    params: &RadialArrayParams,
) -> Result<Vec<Transform>, CoreError> {
    params.validate()?;
    if !base.translation.is_finite() || !base.rotation.is_finite() || !base.scale.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let base_rot = safe_quat_normalize(base.rotation);
    let mut out = Vec::with_capacity(params.count);
    for i in 0..params.count {
        let theta = params.angle_at(i);
        let pos = params.center + params.radial_offset(theta);
        let rot = if params.align_to_arc {
            safe_quat_normalize(params.arc_rotation(theta) * base_rot)
        } else {
            base_rot
        };
        out.push(Transform {
            translation: pos,
            rotation: rot,
            scale: base.scale,
        });
    }
    Ok(out)
}

/// Converts absolute/parent-local `targets` into local-space instance transforms relative to `base_mat`
/// so `base_mat * inst_mat == target_mat` for GPU `SceneState::mesh_instances` rendering (`D1b`).
pub fn compute_relative_instance_transforms(
    base_mat: Mat4,
    targets: &[Transform],
) -> Result<Vec<Transform>, CoreError> {
    if base_mat.determinant().abs() <= 1e-8 {
        return Err(CoreError::OutOfBounds);
    }
    let inv_base = base_mat.inverse();
    let mut out = Vec::with_capacity(targets.len());
    for tr in targets {
        let target_mat = Mat4::from_scale_rotation_translation(
            tr.scale,
            safe_quat_normalize(tr.rotation),
            tr.translation,
        );
        let rel = inv_base * target_mat;
        let (scale, rotation, translation) = safe_decompose_trs(rel);
        if !scale.is_finite() || !rotation.is_finite() || !translation.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        out.push(Transform {
            translation,
            rotation: safe_quat_normalize(rotation),
            scale,
        });
    }
    Ok(out)
}

/// Bakes `transforms` copies of `mesh` into a single unified `LowPolyMesh` in local space (`D1b`).
pub fn bake_mesh_array_copies(
    mesh: &LowPolyMesh,
    transforms: &[Transform],
) -> Result<LowPolyMesh, CoreError> {
    if mesh.vertices.is_empty() || mesh.faces.is_empty() || transforms.is_empty() {
        return Err(CoreError::OutOfBounds);
    }
    let total_verts = mesh
        .vertices
        .len()
        .checked_mul(transforms.len())
        .filter(|&n| n <= MAX_MERGED_ARRAY_VERTICES)
        .ok_or(CoreError::OutOfBounds)?;
    let total_faces = mesh
        .faces
        .len()
        .checked_mul(transforms.len())
        .filter(|&n| n <= MAX_MERGED_ARRAY_FACES)
        .ok_or(CoreError::OutOfBounds)?;

    let mut vertices = Vec::with_capacity(total_verts);
    let mut faces = Vec::with_capacity(total_faces);

    for tr in transforms {
        let mat = Mat4::from_scale_rotation_translation(
            tr.scale,
            safe_quat_normalize(tr.rotation),
            tr.translation,
        );
        let det_neg = mat.determinant() < 0.0;
        let base_v = vertices.len();
        for &v in &mesh.vertices {
            vertices.push(mat.transform_point3(v));
        }
        for f in &mesh.faces {
            let mut copy = f.clone();
            for vi in &mut copy.vertices {
                *vi += base_v;
            }
            if det_neg {
                copy.vertices.reverse();
                copy.uvs.reverse();
            }
            faces.push(copy);
        }
    }

    let mut out = mesh.clone();
    out.vertices = vertices;
    out.faces = faces;
    out.skin_weights.clear();
    out.morphs.clear();
    out.vertex_colors.clear();
    out.crease_edges.clear();
    out.uv_seams.clear();
    out.proxy_normals.clear();
    out.mark_dirty();
    Ok(out)
}

/// Bakes a linear array directly into a single `LowPolyMesh` (`D1b`).
pub fn array_linear_mesh(
    mesh: &LowPolyMesh,
    params: &LinearArrayParams,
) -> Result<LowPolyMesh, CoreError> {
    let transforms = compute_linear_array_transforms(&Transform::default(), params)?;
    bake_mesh_array_copies(mesh, &transforms)
}

/// Bakes a radial/arc array directly into a single `LowPolyMesh` (`D1b`).
pub fn array_radial_mesh(
    mesh: &LowPolyMesh,
    params: &RadialArrayParams,
) -> Result<LowPolyMesh, CoreError> {
    let transforms = compute_radial_array_transforms(&Transform::default(), params)?;
    bake_mesh_array_copies(mesh, &transforms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn linear_array_computes_exact_offsets_and_bakes_geometry() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 1.0, mat);
        let params = LinearArrayParams {
            count: 4,
            offset: Vec3::new(2.0, 0.0, 0.0),
            rotation_step_deg: Vec3::new(0.0, 15.0, 0.0),
            scale_step: Vec3::ONE,
        };
        let trs = compute_linear_array_transforms(&Transform::default(), &params).unwrap();
        assert_eq!(trs.len(), 4);
        assert!((trs[0].translation - Vec3::ZERO).length() < 1e-5);
        assert!((trs[3].translation - Vec3::new(6.0, 0.0, 0.0)).length() < 1e-5);

        let baked = array_linear_mesh(&cube, &params).unwrap();
        assert_eq!(baked.vertices.len(), cube.vertices.len() * 4);
        assert_eq!(baked.faces.len(), cube.faces.len() * 4);
    }

    #[test]
    fn radial_array_full_circle_and_arc_align_outward() {
        let full = RadialArrayParams {
            count: 4,
            radius: 10.0,
            center: Vec3::ZERO,
            start_angle_deg: 0.0,
            angle_deg: 360.0,
            axis: 1,
            align_to_arc: true,
            include_end: false,
        };
        let trs = compute_radial_array_transforms(&Transform::default(), &full).unwrap();
        assert_eq!(trs.len(), 4);
        // 0 deg -> (+10, 0, 0), 90 deg -> (0, 0, +10), 180 deg -> (-10, 0, 0), 270 deg -> (0, 0, -10)
        assert!((trs[0].translation - Vec3::new(10.0, 0.0, 0.0)).length() < 1e-4);
        assert!((trs[1].translation - Vec3::new(0.0, 0.0, 10.0)).length() < 1e-4);
        assert!((trs[2].translation - Vec3::new(-10.0, 0.0, 0.0)).length() < 1e-4);
        assert!((trs[3].translation - Vec3::new(0.0, 0.0, -10.0)).length() < 1e-4);
        // Local +X of element 1 must point radially along +Z.
        let radial_1 = trs[1].rotation * Vec3::X;
        assert!((radial_1 - Vec3::Z).length() < 1e-4);

        // Partial 90-degree arc with 3 items lands on 0, 45, 90 degrees.
        let arc = RadialArrayParams {
            count: 3,
            radius: 5.0,
            center: Vec3::new(1.0, 2.0, 3.0),
            start_angle_deg: 0.0,
            angle_deg: 90.0,
            axis: 1,
            align_to_arc: true,
            include_end: false,
        };
        let arc_trs = compute_radial_array_transforms(&Transform::default(), &arc).unwrap();
        assert!((arc_trs[0].translation - Vec3::new(6.0, 2.0, 3.0)).length() < 1e-4);
        assert!((arc_trs[2].translation - Vec3::new(1.0, 2.0, 8.0)).length() < 1e-4);
    }

    #[test]
    fn relative_instance_transforms_roundtrip_exact_world_matrix() {
        let base = Transform {
            translation: Vec3::new(3.0, 1.0, -2.0),
            rotation: Quat::from_rotation_y(0.7),
            scale: Vec3::new(1.5, 2.0, 1.5),
        };
        let base_mat =
            Mat4::from_scale_rotation_translation(base.scale, base.rotation, base.translation);
        let targets = vec![Transform {
            translation: Vec3::new(10.0, 1.0, 5.0),
            rotation: Quat::from_rotation_y(-1.2),
            scale: Vec3::new(1.5, 2.0, 1.5),
        }];
        let rel = compute_relative_instance_transforms(base_mat, &targets).unwrap();
        let composed = base_mat
            * Mat4::from_scale_rotation_translation(
                rel[0].scale,
                rel[0].rotation,
                rel[0].translation,
            );
        let expected = Mat4::from_scale_rotation_translation(
            targets[0].scale,
            targets[0].rotation,
            targets[0].translation,
        );
        let p = Vec3::new(0.4, 0.7, -0.2);
        assert!((composed.transform_point3(p) - expected.transform_point3(p)).length() < 1e-4);
    }
}
