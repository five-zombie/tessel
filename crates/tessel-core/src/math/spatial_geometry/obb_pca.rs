//! 3x3 symmetric Jacobi PCA eigensolver, tight OBB fitting, 8 world-space corners,
//! 12 edges, and corner-to-corner / edge-to-edge OBB pair measurements (`SG1`, Issue #13).

use glam::{Mat3, Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

use super::super::nano::{ensure_finite_vec3, DET_EPSILON, MATH_EPSILON};
use super::super::spatial2d::convex_hull_2d;
use super::super::spatial3d::{obb_clearance_and_penetration, Aabb3, ClearanceReport, Obb3};
use super::closest_distance::closest_points_segments_3d;
use super::SpatialMesh;

/// Canonical 12 edge corner-index pairs for an OBB's 8 corners.
///
/// Corner index bitmask: `bit 0 = +X`, `bit 1 = +Y`, `bit 2 = +Z`.
pub const OBB_EDGE_INDICES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

/// Principal Component Analysis basis in 3D space (right-handed, sorted by descending variance).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PcaBasis3D {
    pub centroid: Vec3,
    /// Orthonormal right-handed principal axes `[major, middle, minor]`.
    pub axes: [Vec3; 3],
    /// Non-negative eigenvalues corresponding to `axes`.
    pub eigenvalues: [f32; 3],
    /// Orientation quaternion whose rotated `(X, Y, Z)` basis equals `axes`.
    pub orientation: Quat,
}

/// One of the 12 edges of an [`Obb3`] in world space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ObbEdge {
    pub index: usize,
    pub corner_a: usize,
    pub corner_b: usize,
    pub start: Vec3,
    pub end: Vec3,
    pub length: f32,
}

/// Tight PCA-fitted OBB along with its 8 world-space corners, 12 edges, and volume metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TightObbReport {
    pub obb: Obb3,
    pub axes: [Vec3; 3],
    pub pca_eigenvalues: [f32; 3],
    pub corners: [Vec3; 8],
    pub edges: [ObbEdge; 12],
    pub volume: f32,
    pub surface_area: f32,
    pub world_aabb: Aabb3,
}

/// Distance measurement between a corner of OBB A and a corner of OBB B.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ObbCornerPairDistance {
    pub corner_index_a: usize,
    pub corner_index_b: usize,
    pub point_a: Vec3,
    pub point_b: Vec3,
    pub distance: f32,
    pub delta: Vec3,
}

/// Distance measurement between an edge of OBB A and an edge of OBB B.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ObbEdgePairDistance {
    pub edge_index_a: usize,
    pub edge_index_b: usize,
    pub point_a: Vec3,
    pub point_b: Vec3,
    pub distance: f32,
    pub delta: Vec3,
}

/// Combined corner-to-corner, edge-to-edge, and SAT clearance measurements between two OBBs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ObbPairMeasurements {
    pub closest_corner_pair: ObbCornerPairDistance,
    pub farthest_corner_pair: ObbCornerPairDistance,
    pub closest_edge_pair: ObbEdgePairDistance,
    pub obb_clearance: ClearanceReport,
}

/// Returns the 8 world-space corners of `obb`.
///
/// Corner index bitmask: `bit 0 = +X`, `bit 1 = +Y`, `bit 2 = +Z`.
pub fn obb_corners(obb: &Obb3) -> [Vec3; 8] {
    let axes = obb.axes();
    let ex = axes[0] * obb.half_extents.x;
    let ey = axes[1] * obb.half_extents.y;
    let ez = axes[2] * obb.half_extents.z;
    [
        obb.center - ex - ey - ez,
        obb.center + ex - ey - ez,
        obb.center - ex + ey - ez,
        obb.center + ex + ey - ez,
        obb.center - ex - ey + ez,
        obb.center + ex - ey + ez,
        obb.center - ex + ey + ez,
        obb.center + ex + ey + ez,
    ]
}

/// Returns the 12 world-space edges of `obb` in deterministic [`OBB_EDGE_INDICES`] order.
pub fn obb_edges(obb: &Obb3) -> [ObbEdge; 12] {
    let corners = obb_corners(obb);
    let mut edges = [ObbEdge {
        index: 0,
        corner_a: 0,
        corner_b: 0,
        start: Vec3::ZERO,
        end: Vec3::ZERO,
        length: 0.0,
    }; 12];
    for (index, &(corner_a, corner_b)) in OBB_EDGE_INDICES.iter().enumerate() {
        let start = corners[corner_a];
        let end = corners[corner_b];
        edges[index] = ObbEdge {
            index,
            corner_a,
            corner_b,
            start,
            end,
            length: start.distance(end),
        };
    }
    edges
}

/// Computes the PCA basis of a non-empty 3D point cloud using an exact `f64` Jacobi eigensolver.
pub fn compute_pca_points(points: &[Vec3]) -> Result<PcaBasis3D, CoreError> {
    if points.is_empty() {
        return Err(CoreError::InvalidGeometry {
            operation: "compute_pca_points".into(),
            reason: "point slice is empty".into(),
        });
    }
    let mut mean = [0.0_f64; 3];
    for &p in points {
        ensure_finite_vec3(p)?;
        mean[0] += p.x as f64;
        mean[1] += p.y as f64;
        mean[2] += p.z as f64;
    }
    let inv_n = 1.0 / points.len() as f64;
    mean[0] *= inv_n;
    mean[1] *= inv_n;
    mean[2] *= inv_n;

    let mut cov = [[0.0_f64; 3]; 3];
    for &p in points {
        let dx = p.x as f64 - mean[0];
        let dy = p.y as f64 - mean[1];
        let dz = p.z as f64 - mean[2];
        cov[0][0] += dx * dx;
        cov[0][1] += dx * dy;
        cov[0][2] += dx * dz;
        cov[1][1] += dy * dy;
        cov[1][2] += dy * dz;
        cov[2][2] += dz * dz;
    }
    for row in &mut cov {
        for cell in row.iter_mut() {
            *cell *= inv_n;
        }
    }
    cov[1][0] = cov[0][1];
    cov[2][0] = cov[0][2];
    cov[2][1] = cov[1][2];

    let centroid = Vec3::new(mean[0] as f32, mean[1] as f32, mean[2] as f32);
    solve_pca_from_covariance(centroid, cov)
}

/// Computes the continuous triangle area-weighted PCA basis of `mesh` (Gottschalk OBBTree).
///
/// Area-weighting prevents uneven mesh tessellation from skewing the principal axes.
pub fn compute_pca_mesh(mesh: &SpatialMesh) -> Result<PcaBasis3D, CoreError> {
    let mut area_sum = 0.0_f64;
    let mut mean = [0.0_f64; 3];

    for tri in mesh.triangles() {
        let Some([v0, v1, v2]) = mesh.triangle_positions(tri) else {
            return Err(CoreError::OutOfBounds);
        };
        let area = 0.5 * (v1 - v0).cross(v2 - v0).length() as f64;
        if area <= 0.0 || !area.is_finite() {
            continue;
        }
        let cx = (v0.x as f64 + v1.x as f64 + v2.x as f64) / 3.0;
        let cy = (v0.y as f64 + v1.y as f64 + v2.y as f64) / 3.0;
        let cz = (v0.z as f64 + v1.z as f64 + v2.z as f64) / 3.0;
        area_sum += area;
        mean[0] += area * cx;
        mean[1] += area * cy;
        mean[2] += area * cz;
    }

    if area_sum <= 1e-15 {
        return compute_pca_points(mesh.vertices());
    }
    mean[0] /= area_sum;
    mean[1] /= area_sum;
    mean[2] /= area_sum;

    let mut cov = [[0.0_f64; 3]; 3];
    for tri in mesh.triangles() {
        let Some([v0, v1, v2]) = mesh.triangle_positions(tri) else {
            return Err(CoreError::OutOfBounds);
        };
        let area = 0.5 * (v1 - v0).cross(v2 - v0).length() as f64;
        if area <= 0.0 || !area.is_finite() {
            continue;
        }
        let p = [
            v0.x as f64 - mean[0],
            v0.y as f64 - mean[1],
            v0.z as f64 - mean[2],
        ];
        let q = [
            v1.x as f64 - mean[0],
            v1.y as f64 - mean[1],
            v1.z as f64 - mean[2],
        ];
        let r = [
            v2.x as f64 - mean[0],
            v2.y as f64 - mean[1],
            v2.z as f64 - mean[2],
        ];
        let m = [
            (p[0] + q[0] + r[0]) / 3.0,
            (p[1] + q[1] + r[1]) / 3.0,
            (p[2] + q[2] + r[2]) / 3.0,
        ];
        let w = area / 12.0;
        for i in 0..3 {
            for j in i..3 {
                cov[i][j] += w * (9.0 * m[i] * m[j] + p[i] * p[j] + q[i] * q[j] + r[i] * r[j]);
            }
        }
    }

    for i in 0..3 {
        for j in i..3 {
            cov[i][j] /= area_sum;
            cov[j][i] = cov[i][j];
        }
    }

    let centroid = Vec3::new(mean[0] as f32, mean[1] as f32, mean[2] as f32);
    solve_pca_from_covariance(centroid, cov)
}

/// Fits a tight oriented bounding box to a 3D point cloud using PCA followed by 2D convex-hull
/// minimum-area planar refinement so symmetric / rotated boxes recover exact tightness.
pub fn fit_tight_obb_points(points: &[Vec3]) -> Result<TightObbReport, CoreError> {
    let pca = compute_pca_points(points)?;
    fit_tight_obb_with_pca(points, &pca, &[])
}

/// Fits a tight oriented bounding box to `mesh` using area-weighted PCA, dominant face normals,
/// and 2D convex-hull planar refinement.
pub fn fit_tight_obb_mesh(mesh: &SpatialMesh) -> Result<TightObbReport, CoreError> {
    let pca = compute_pca_mesh(mesh)?;
    let face_seed_bases = dominant_face_normal_bases(mesh);
    fit_tight_obb_with_pca(mesh.vertices(), &pca, &face_seed_bases)
}

/// Computes closest/farthest corner-to-corner distances, closest edge-to-edge distance,
/// and exact 15-axis SAT OBB clearance/penetration between two OBBs.
pub fn measure_obb_pair_corners_and_edges(a: &Obb3, b: &Obb3) -> ObbPairMeasurements {
    let corners_a = obb_corners(a);
    let corners_b = obb_corners(b);

    let mut closest_corner = ObbCornerPairDistance {
        corner_index_a: 0,
        corner_index_b: 0,
        point_a: corners_a[0],
        point_b: corners_b[0],
        distance: f32::INFINITY,
        delta: Vec3::ZERO,
    };
    let mut farthest_corner = ObbCornerPairDistance {
        corner_index_a: 0,
        corner_index_b: 0,
        point_a: corners_a[0],
        point_b: corners_b[0],
        distance: -1.0,
        delta: Vec3::ZERO,
    };

    for (ia, &pa) in corners_a.iter().enumerate() {
        for (ib, &pb) in corners_b.iter().enumerate() {
            let delta = pb - pa;
            let dist = delta.length();
            if dist < closest_corner.distance {
                closest_corner = ObbCornerPairDistance {
                    corner_index_a: ia,
                    corner_index_b: ib,
                    point_a: pa,
                    point_b: pb,
                    distance: dist,
                    delta,
                };
            }
            if dist > farthest_corner.distance {
                farthest_corner = ObbCornerPairDistance {
                    corner_index_a: ia,
                    corner_index_b: ib,
                    point_a: pa,
                    point_b: pb,
                    distance: dist,
                    delta,
                };
            }
        }
    }

    let edges_a = obb_edges(a);
    let edges_b = obb_edges(b);
    let mut best_edge_dist_sq = f32::INFINITY;
    let mut closest_edge = ObbEdgePairDistance {
        edge_index_a: 0,
        edge_index_b: 0,
        point_a: edges_a[0].start,
        point_b: edges_b[0].start,
        distance: f32::INFINITY,
        delta: Vec3::ZERO,
    };

    for ea in &edges_a {
        for eb in &edges_b {
            let (pa, pb, _, _, dist_sq) =
                closest_points_segments_3d(ea.start, ea.end, eb.start, eb.end);
            if dist_sq < best_edge_dist_sq {
                best_edge_dist_sq = dist_sq;
                let delta = pb - pa;
                closest_edge = ObbEdgePairDistance {
                    edge_index_a: ea.index,
                    edge_index_b: eb.index,
                    point_a: pa,
                    point_b: pb,
                    distance: dist_sq.max(0.0).sqrt(),
                    delta,
                };
            }
        }
    }

    ObbPairMeasurements {
        closest_corner_pair: closest_corner,
        farthest_corner_pair: farthest_corner,
        closest_edge_pair: closest_edge,
        obb_clearance: obb_clearance_and_penetration(a, b),
    }
}

fn dominant_face_normal_bases(mesh: &SpatialMesh) -> Vec<[Vec3; 3]> {
    // Accumulate surface area per canonical undirected normal direction (up to 16 buckets).
    let mut buckets: Vec<(Vec3, f32)> = Vec::new();
    for tri in mesh.triangles() {
        let Some([v0, v1, v2]) = mesh.triangle_positions(tri) else {
            continue;
        };
        let area = 0.5 * (v1 - v0).cross(v2 - v0).length();
        if !area.is_finite() || area <= MATH_EPSILON {
            continue;
        }
        let n = canonicalize_axis(tri.normal);
        if n.length_squared() <= DET_EPSILON {
            continue;
        }
        if let Some((_, acc)) = buckets.iter_mut().find(|(dir, _)| dir.dot(n).abs() > 0.999) {
            *acc += area;
        } else if buckets.len() < 16 {
            buckets.push((n, area));
        }
    }
    buckets.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut bases = Vec::new();
    for (dir, _) in buckets.into_iter().take(3) {
        let ref_v = if dir.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        let u = (ref_v - dir * ref_v.dot(dir)).normalize_or_zero();
        if u.length_squared() <= DET_EPSILON {
            continue;
        }
        let v = dir.cross(u).normalize_or_zero();
        if v.length_squared() <= DET_EPSILON {
            continue;
        }
        bases.push([dir, u, v]);
    }
    bases
}

fn fit_tight_obb_with_pca(
    points: &[Vec3],
    pca: &PcaBasis3D,
    extra_seed_bases: &[[Vec3; 3]],
) -> Result<TightObbReport, CoreError> {
    let mut best_axes = pca.axes;
    let (mut best_obb, mut best_score) = obb_from_axes(points, best_axes)?;

    // Candidate 1: world axes (guarantees tight OBB is never looser than world AABB).
    let world_axes = [Vec3::X, Vec3::Y, Vec3::Z];
    let (world_obb, world_score) = obb_from_axes(points, world_axes)?;
    if is_tighter_score(world_score, best_score) {
        best_axes = world_axes;
        best_obb = world_obb;
        best_score = world_score;
    }

    // Candidate 2: 2D minimum-area bounding box refinement around each axis of PCA, world,
    // and dominant face normal seed bases (resolves equal-eigenvalue ambiguity on rotated boxes).
    let mut seed_bases = Vec::with_capacity(2 + extra_seed_bases.len());
    seed_bases.push(pca.axes);
    seed_bases.push(best_axes);
    seed_bases.extend_from_slice(extra_seed_bases);
    for basis in seed_bases {
        for fixed_idx in 0..3 {
            let u_idx = (fixed_idx + 1) % 3;
            let v_idx = (fixed_idx + 2) % 3;
            let fixed = basis[fixed_idx];
            let u = basis[u_idx];
            let v = basis[v_idx];

            let projected: Vec<Vec2> = points
                .iter()
                .map(|&p| Vec2::new(p.dot(u), p.dot(v)))
                .collect();
            let hull = convex_hull_2d(&projected);
            if hull.len() < 2 {
                continue;
            }
            for i in 0..hull.len() {
                let edge = hull[(i + 1) % hull.len()] - hull[i];
                let len = edge.length();
                if len <= MATH_EPSILON {
                    continue;
                }
                let dir2 = edge / len;
                let e_u = (u * dir2.x + v * dir2.y).normalize_or_zero();
                if e_u.length_squared() <= DET_EPSILON {
                    continue;
                }
                let e_v = fixed.cross(e_u).normalize_or_zero();
                if e_v.length_squared() <= DET_EPSILON {
                    continue;
                }
                let cand_axes = make_right_handed_basis(fixed, e_u, e_v);
                let (cand_obb, cand_score) = obb_from_axes(points, cand_axes)?;
                if is_tighter_score(cand_score, best_score) {
                    best_axes = cand_axes;
                    best_obb = cand_obb;
                    best_score = cand_score;
                }
            }
        }
    }

    // Reorder axes by descending half-extent for deterministic canonical output.
    let mut order = [0usize, 1, 2];
    order.sort_by(|&a, &b| best_obb.half_extents[b].total_cmp(&best_obb.half_extents[a]));
    let mut sorted_axes = [
        canonicalize_axis(best_axes[order[0]]),
        canonicalize_axis(best_axes[order[1]]),
        Vec3::ZERO,
    ];
    sorted_axes[2] = sorted_axes[0].cross(sorted_axes[1]).normalize_or_zero();
    if sorted_axes[2].length_squared() <= DET_EPSILON {
        sorted_axes = [Vec3::X, Vec3::Y, Vec3::Z];
    }
    let (final_obb, _) = obb_from_axes(points, sorted_axes)?;

    let size = final_obb.half_extents * 2.0;
    let volume = (size.x * size.y * size.z).max(0.0);
    let surface_area = 2.0 * (size.x * size.y + size.y * size.z + size.z * size.x).max(0.0);
    let corners = obb_corners(&final_obb);
    let edges = obb_edges(&final_obb);
    let world_aabb = final_obb.to_world_aabb();

    Ok(TightObbReport {
        obb: final_obb,
        axes: sorted_axes,
        pca_eigenvalues: pca.eigenvalues,
        corners,
        edges,
        volume,
        surface_area,
        world_aabb,
    })
}

/// Evaluates tightness score `(volume, surface_area)` so degenerate flat/linear point clouds
/// still minimize surface area when volume is zero.
#[inline]
fn is_tighter_score(candidate: (f32, f32), current: (f32, f32)) -> bool {
    let vol_tol = 1e-6 * current.0.max(1.0);
    if candidate.0 + vol_tol < current.0 {
        true
    } else if (candidate.0 - current.0).abs() <= vol_tol {
        candidate.1 + 1e-6 * current.1.max(1.0) < current.1
    } else {
        false
    }
}

fn obb_from_axes(points: &[Vec3], axes: [Vec3; 3]) -> Result<(Obb3, (f32, f32)), CoreError> {
    let mut min_p = Vec3::splat(f32::INFINITY);
    let mut max_p = Vec3::splat(f32::NEG_INFINITY);
    for &p in points {
        let proj = Vec3::new(p.dot(axes[0]), p.dot(axes[1]), p.dot(axes[2]));
        min_p = min_p.min(proj);
        max_p = max_p.max(proj);
    }
    let center_local = (min_p + max_p) * 0.5;
    let half_extents = ((max_p - min_p) * 0.5).max(Vec3::ZERO);
    let center = axes[0] * center_local.x + axes[1] * center_local.y + axes[2] * center_local.z;
    let rot_mat = Mat3::from_cols(axes[0], axes[1], axes[2]);
    let orientation = Quat::from_mat3(&rot_mat).normalize();
    let obb = Obb3::new(center, half_extents, orientation)?;
    let size = half_extents * 2.0;
    let vol = (size.x * size.y * size.z).max(0.0);
    let area = 2.0 * (size.x * size.y + size.y * size.z + size.z * size.x).max(0.0);
    Ok((obb, (vol, area)))
}

fn make_right_handed_basis(a: Vec3, b: Vec3, c: Vec3) -> [Vec3; 3] {
    let x = a.normalize_or_zero();
    let y = (b - x * b.dot(x)).normalize_or_zero();
    if x.length_squared() <= DET_EPSILON || y.length_squared() <= DET_EPSILON {
        return [Vec3::X, Vec3::Y, Vec3::Z];
    }
    let mut z = x.cross(y).normalize_or_zero();
    if z.dot(c) < 0.0 {
        // Flip y and z together to preserve det = +1 while keeping orientation close to c.
        z = -z;
        return [x, -y, z];
    }
    [x, y, z]
}

fn canonicalize_axis(v: Vec3) -> Vec3 {
    let n = v.normalize_or_zero();
    if n.x.abs() > 1e-6 {
        if n.x < 0.0 {
            -n
        } else {
            n
        }
    } else if n.y.abs() > 1e-6 {
        if n.y < 0.0 {
            -n
        } else {
            n
        }
    } else if n.z < 0.0 {
        -n
    } else {
        n
    }
}

/// Solves a 3x3 real symmetric eigenproblem via cyclic Jacobi rotations in `f64`
/// and constructs a canonical right-handed [`PcaBasis3D`].
fn solve_pca_from_covariance(
    centroid: Vec3,
    mut a: [[f64; 3]; 3],
) -> Result<PcaBasis3D, CoreError> {
    let mut v = [[1.0_f64, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    for _ in 0..50 {
        // Find largest off-diagonal entry among (0,1), (0,2), (1,2).
        let (p, q) = {
            let a01 = a[0][1].abs();
            let a02 = a[0][2].abs();
            let a12 = a[1][2].abs();
            if a01 >= a02 && a01 >= a12 {
                (0usize, 1usize)
            } else if a02 >= a12 {
                (0usize, 2usize)
            } else {
                (1usize, 2usize)
            }
        };
        let apq = a[p][q];
        if apq.abs() <= 1e-15 {
            break;
        }
        let app = a[p][p];
        let aqq = a[q][q];
        let tau = (aqq - app) / (2.0 * apq);
        let t = if tau >= 0.0 {
            1.0 / (tau + (1.0 + tau * tau).sqrt())
        } else {
            -1.0 / (-tau + (1.0 + tau * tau).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;

        a[p][p] = app - t * apq;
        a[q][q] = aqq + t * apq;
        a[p][q] = 0.0;
        a[q][p] = 0.0;

        for r in 0..3 {
            if r != p && r != q {
                let arp = a[r][p];
                let arq = a[r][q];
                a[r][p] = c * arp - s * arq;
                a[p][r] = a[r][p];
                a[r][q] = s * arp + c * arq;
                a[q][r] = a[r][q];
            }
        }
        for row in &mut v {
            let vrp = row[p];
            let vrq = row[q];
            row[p] = c * vrp - s * vrq;
            row[q] = s * vrp + c * vrq;
        }
    }

    let mut pairs = [
        (
            a[0][0].max(0.0),
            Vec3::new(v[0][0] as f32, v[1][0] as f32, v[2][0] as f32),
        ),
        (
            a[1][1].max(0.0),
            Vec3::new(v[0][1] as f32, v[1][1] as f32, v[2][1] as f32),
        ),
        (
            a[2][2].max(0.0),
            Vec3::new(v[0][2] as f32, v[1][2] as f32, v[2][2] as f32),
        ),
    ];
    pairs.sort_by(|x, y| y.0.total_cmp(&x.0));

    let ax0 = canonicalize_axis(pairs[0].1);
    let ax1_raw = pairs[1].1 - ax0 * pairs[1].1.dot(ax0);
    let ax1 = if ax1_raw.length_squared() > DET_EPSILON {
        canonicalize_axis(ax1_raw)
    } else {
        let fallback = if ax0.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        canonicalize_axis(fallback - ax0 * fallback.dot(ax0))
    };
    let ax2 = ax0.cross(ax1).normalize_or_zero();
    if ax0.length_squared() <= DET_EPSILON
        || ax1.length_squared() <= DET_EPSILON
        || ax2.length_squared() <= DET_EPSILON
    {
        return Ok(PcaBasis3D {
            centroid,
            axes: [Vec3::X, Vec3::Y, Vec3::Z],
            eigenvalues: [pairs[0].0 as f32, pairs[1].0 as f32, pairs[2].0 as f32],
            orientation: Quat::IDENTITY,
        });
    }

    let orientation = Quat::from_mat3(&Mat3::from_cols(ax0, ax1, ax2)).normalize();
    Ok(PcaBasis3D {
        centroid,
        axes: [ax0, ax1, ax2],
        eigenvalues: [pairs[0].0 as f32, pairs[1].0 as f32, pairs[2].0 as f32],
        orientation,
    })
}
