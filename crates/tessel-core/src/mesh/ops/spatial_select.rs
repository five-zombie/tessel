use std::collections::BTreeSet;

use glam::Vec3;

use crate::error::CoreError;
use crate::mesh::lowpoly::LowPolyMesh;
use crate::mesh::nano::FaceId;
use crate::mesh::ops::compute_smooth_vertex_normals;

/// Default cosine alignment threshold (`cos(45°) ≈ 0.7071`) for `normal_dir`/`facing` spatial filtering (`D1d`).
pub const DEFAULT_SPATIAL_NORMAL_MIN_DOT: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Spatial filter for selecting mesh faces or vertices without manual ID lookup (`D1d`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshSpatialFilter {
    /// Target unit normal direction (`normal_dir` or parsed `facing`).
    pub normal_dir: Option<Vec3>,
    /// Minimum dot product against `normal_dir` (default `cos(45°)`).
    pub min_dot: f32,
    /// Optional inclusive local-space Y coordinate range `[y_min, y_max]`.
    pub y_range: Option<[f32; 2]>,
}

impl Default for MeshSpatialFilter {
    fn default() -> Self {
        Self {
            normal_dir: None,
            min_dot: DEFAULT_SPATIAL_NORMAL_MIN_DOT,
            y_range: None,
        }
    }
}

impl MeshSpatialFilter {
    pub fn is_active(&self) -> bool {
        self.normal_dir.is_some() || self.y_range.is_some()
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        if let Some(dir) = self.normal_dir {
            if !dir.is_finite() || dir.length_squared() < 1e-8 {
                return Err(CoreError::OutOfBounds);
            }
        }
        if !self.min_dot.is_finite() || !(-1.0..=1.0).contains(&self.min_dot) {
            return Err(CoreError::OutOfBounds);
        }
        if let Some([ymin, ymax]) = self.y_range {
            if !ymin.is_finite() || !ymax.is_finite() || ymin > ymax {
                return Err(CoreError::OutOfBounds);
            }
        }
        Ok(())
    }
}

/// Parses a cardinal facing token (`+x`, `-x`, `+y`, `-y`, `+z`, `-z`, `top`, `bottom`, `front`, `back`, `left`, `right`).
pub fn parse_facing_direction(raw: &str) -> Option<Vec3> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "+x" | "pos_x" | "left" => Some(Vec3::X),
        "-x" | "neg_x" | "right" => Some(Vec3::NEG_X),
        "+y" | "pos_y" | "top" | "up" => Some(Vec3::Y),
        "-y" | "neg_y" | "bottom" | "down" => Some(Vec3::NEG_Y),
        "+z" | "pos_z" | "front" => Some(Vec3::Z),
        "-z" | "neg_z" | "back" => Some(Vec3::NEG_Z),
        _ => None,
    }
}

fn face_centroid_and_normal(mesh: &LowPolyMesh, face_idx: usize) -> Option<(Vec3, Vec3)> {
    let face = mesh.faces.get(face_idx)?;
    if face.vertices.len() < 3 {
        return None;
    }
    let mut centroid = Vec3::ZERO;
    let mut count = 0usize;
    for &vi in &face.vertices {
        let p = *mesh.vertices.get(vi)?;
        centroid += p;
        count += 1;
    }
    if count == 0 {
        return None;
    }
    centroid /= count as f32;

    let p0 = *mesh.vertices.get(face.vertices[0])?;
    let mut area_n = Vec3::ZERO;
    for fan in 1..(face.vertices.len() - 1) {
        let p1 = *mesh.vertices.get(face.vertices[fan])?;
        let p2 = *mesh.vertices.get(face.vertices[fan + 1])?;
        area_n += (p1 - p0).cross(p2 - p0);
    }
    let normal = area_n.normalize_or_zero();
    Some((centroid, normal))
}

/// Selects all `FaceId`s in `mesh` matching `filter` (`normal_dir`/`facing` and/or `y_range`) (`D1d`).
pub fn select_faces_by_filter(
    mesh: &LowPolyMesh,
    filter: &MeshSpatialFilter,
) -> Result<Vec<FaceId>, CoreError> {
    filter.validate()?;
    let unit_dir = filter.normal_dir.map(|d| d.normalize());
    let mut out = Vec::new();
    for fi in 0..mesh.faces.len() {
        let Some((centroid, normal)) = face_centroid_and_normal(mesh, fi) else {
            continue;
        };
        if let Some(dir) = unit_dir {
            if normal.length_squared() < 1e-8 || normal.dot(dir) < filter.min_dot - 1e-4 {
                continue;
            }
        }
        if let Some([ymin, ymax]) = filter.y_range {
            if centroid.y < ymin - 1e-5 || centroid.y > ymax + 1e-5 {
                continue;
            }
        }
        out.push(FaceId(fi));
    }
    Ok(out)
}

/// Selects all vertex indices in `mesh` matching `filter` (`normal_dir`/`facing` and/or `y_range`) (`D1d`).
///
/// For `normal_dir`/`facing`, a vertex matches if either its averaged smooth vertex normal aligns
/// with `normal_dir` OR it belongs to an incident face whose face normal aligns with `normal_dir`
/// (ensuring sharp-corner meshes such as cubes select all 4 top vertices for `facing: "+y"`).
pub fn select_vertices_by_filter(
    mesh: &LowPolyMesh,
    filter: &MeshSpatialFilter,
) -> Result<Vec<usize>, CoreError> {
    filter.validate()?;
    let unit_dir = filter.normal_dir.map(|d| d.normalize());

    let (vert_normals, face_matched_verts) = if let Some(dir) = unit_dir {
        let vns = compute_smooth_vertex_normals(mesh);
        let mut incident_ok: BTreeSet<usize> = BTreeSet::new();
        for fi in 0..mesh.faces.len() {
            if let Some((_, fnrm)) = face_centroid_and_normal(mesh, fi) {
                if fnrm.length_squared() >= 1e-8 && fnrm.dot(dir) >= filter.min_dot - 1e-4 {
                    for &vi in &mesh.faces[fi].vertices {
                        incident_ok.insert(vi);
                    }
                }
            }
        }
        (Some(vns), Some(incident_ok))
    } else {
        (None, None)
    };

    let mut out = Vec::new();
    for (vi, &p) in mesh.vertices.iter().enumerate() {
        if !p.is_finite() {
            continue;
        }
        if let Some(dir) = unit_dir {
            let vn_ok = vert_normals
                .as_ref()
                .and_then(|ns| ns.get(vi).copied())
                .is_some_and(|n| n.dot(dir) >= filter.min_dot - 1e-4);
            let face_ok = face_matched_verts
                .as_ref()
                .is_some_and(|set| set.contains(&vi));
            if !vn_ok && !face_ok {
                continue;
            }
        }
        if let Some([ymin, ymax]) = filter.y_range {
            if p.y < ymin - 1e-5 || p.y > ymax + 1e-5 {
                continue;
            }
        }
        out.push(vi);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::create_primitive;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn spatial_filter_selects_cube_top_face_and_top_vertices() {
        let mat = PaletteIndex::new(1).unwrap();
        let cube = create_primitive(PrimitiveKind::Cube, 2.0, mat);
        // Cube with anchor bottom spans y in [0, 2]
        let filter = MeshSpatialFilter {
            normal_dir: parse_facing_direction("+y"),
            ..MeshSpatialFilter::default()
        };
        let top_faces = select_faces_by_filter(&cube, &filter).unwrap();
        assert_eq!(top_faces.len(), 1);

        let top_verts = select_vertices_by_filter(&cube, &filter).unwrap();
        assert_eq!(top_verts.len(), 4);
        for vi in top_verts {
            assert!((cube.vertices[vi].y - 2.0).abs() < 1e-4);
        }

        // y_range filter alone
        let bottom_filter = MeshSpatialFilter {
            y_range: Some([-0.1, 0.1]),
            ..MeshSpatialFilter::default()
        };
        let bottom_verts = select_vertices_by_filter(&cube, &bottom_filter).unwrap();
        assert_eq!(bottom_verts.len(), 4);
    }
}
