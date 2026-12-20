use std::collections::BTreeMap;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::mesh::face::Face;
use crate::mesh::lowpoly::LowPolyMesh;
use crate::palette::PaletteIndex;
use crate::voxel::{VoxelCoord, VoxelVolume};

use super::primitives::voxel_to_lowpoly;

/// Maximum padded 3D grid cell count for organic voxel remeshing (prevents OOM on huge sparse volumes).
pub const MAX_ORGANIC_REMESH_GRID_CELLS: usize = 4_194_304;
/// Maximum Taubin / Laplacian smoothing iterations permitted during voxel conversion.
pub const MAX_VOXEL_REMESH_SMOOTH_ITERATIONS: u32 = 32;

/// Remeshing mode used when converting a `VoxelVolume` into a `LowPolyMesh` (`D2b`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoxelRemeshMode {
    /// Blocky greedy meshing (exact voxel faces, flat shading).
    #[default]
    Greedy,
    /// Organic Dual Contouring / Surface Nets isosurface extraction from a feature-preserving
    /// smoothed occupancy field, followed by optional Taubin/Laplacian smoothing.
    DualContouring,
    /// T-junction-free per-voxel manifold quad extraction followed by Taubin/Laplacian smoothing.
    Laplacian,
}

impl VoxelRemeshMode {
    pub fn parse(raw: &str) -> Option<Self> {
        let norm = crate::mesh::normalize_strict_enum_token(raw)?;
        match norm.as_str() {
            "greedy" | "blocky" => Some(Self::Greedy),
            "dual_contouring" | "surface_nets" | "smooth_remesh" | "organic" => {
                Some(Self::DualContouring)
            }
            "laplacian" | "laplacian_smooth" | "taubin" => Some(Self::Laplacian),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Greedy => "greedy",
            Self::DualContouring => "dual_contouring",
            Self::Laplacian => "laplacian",
        }
    }
}

fn default_smooth_strength() -> f32 {
    0.5
}

use crate::math::default_true;

fn default_qef_threshold() -> f32 {
    0.1
}

/// Parameters controlling voxel-to-lowpoly conversion & organic smooth remesh (`D2b`, `AR4.2`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoxelRemeshParams {
    #[serde(default)]
    pub mode: VoxelRemeshMode,
    /// Number of Taubin / Laplacian smoothing iterations (`0..=32`).
    /// When `None`, defaults to `0` (`Greedy` or `sharp_features`), `2` (`DualContouring`), or `3` (`Laplacian`).
    #[serde(default)]
    pub smooth_iterations: Option<u32>,
    /// Smoothing step factor `lambda` (`0.05..=1.0`, default `0.5`).
    #[serde(default = "default_smooth_strength")]
    pub smooth_strength: f32,
    /// When `true` (default), uses volume-preserving Taubin smoothing (`lambda`, `mu`) instead of pure Laplacian shrinkage.
    #[serde(default = "default_true")]
    pub preserve_volume: bool,
    /// Optional explicit smooth shading flag (`None` -> `false` for `Greedy`/`sharp_features`, `true` for organic modes).
    #[serde(default)]
    pub smooth_shading: Option<bool>,
    /// Optional auto-smooth dihedral angle threshold in degrees (`0.0..=180.0`).
    #[serde(default)]
    pub auto_smooth_angle_deg: Option<f32>,
    /// Optional Polycount Guard triangle limit override (`D2c`).
    #[serde(default)]
    pub max_triangles: Option<usize>,
    /// When `true` with `VoxelRemeshMode::DualContouring`, solves per-cell 3x3 Quadric Error Functions (QEF)
    /// from Hermite edge crossings to preserve crisp hard-surface edges and 90-degree corners (`AR4.2`, `au-025`).
    #[serde(default)]
    pub sharp_features: bool,
    /// Relative singular-value cutoff (`1e-4..=1.0`, default `0.1`) for QEF pseudo-inverse regularization (`AR4.2`).
    #[serde(default = "default_qef_threshold")]
    pub qef_threshold: f32,
}

impl Default for VoxelRemeshParams {
    fn default() -> Self {
        Self {
            mode: VoxelRemeshMode::Greedy,
            smooth_iterations: None,
            smooth_strength: default_smooth_strength(),
            preserve_volume: true,
            smooth_shading: None,
            auto_smooth_angle_deg: None,
            max_triangles: None,
            sharp_features: false,
            qef_threshold: default_qef_threshold(),
        }
    }
}

impl VoxelRemeshParams {
    pub fn effective_smooth_iterations(&self) -> u32 {
        self.smooth_iterations
            .unwrap_or(match self.mode {
                VoxelRemeshMode::Greedy => 0,
                VoxelRemeshMode::DualContouring if self.sharp_features => 0,
                VoxelRemeshMode::DualContouring => 2,
                VoxelRemeshMode::Laplacian => 3,
            })
            .min(MAX_VOXEL_REMESH_SMOOTH_ITERATIONS)
    }

    pub fn effective_smooth_shading(&self) -> bool {
        self.smooth_shading
            .unwrap_or(self.mode != VoxelRemeshMode::Greedy && !self.sharp_features)
    }
}

/// Converts a `VoxelVolume` into a `LowPolyMesh` using either blocky Greedy Meshing
/// or organic smooth remeshing (`DualContouring` / `Laplacian`) (`D2b`).
pub fn voxel_to_lowpoly_with_params(
    volume: &VoxelVolume,
    unit_scale: f32,
    params: &VoxelRemeshParams,
) -> Result<LowPolyMesh, CoreError> {
    if !unit_scale.is_finite()
        || unit_scale <= 0.0
        || !params.smooth_strength.is_finite()
        || params.smooth_strength < 0.0
        || params.smooth_strength > 1.0
        || !params.qef_threshold.is_finite()
        || !(1e-4..=1.0).contains(&params.qef_threshold)
        || params
            .auto_smooth_angle_deg
            .is_some_and(|deg| !deg.is_finite() || !(0.0..=180.0).contains(&deg))
    {
        return Err(CoreError::OutOfBounds);
    }

    crate::mesh::polyguard::evaluate_voxel_remesh_guard(volume, params, params.max_triangles)
        .into_result()?;

    let mut mesh = match params.mode {
        VoxelRemeshMode::Greedy => voxel_to_lowpoly(volume, unit_scale),
        VoxelRemeshMode::DualContouring => {
            dual_contouring_voxel_remesh(volume, unit_scale, params)?
        }
        VoxelRemeshMode::Laplacian => laplacian_voxel_remesh(volume, unit_scale, params)?,
    };

    crate::mesh::polyguard::check_generated_triangle_limit(
        "voxel_convert_to_lowpoly",
        mesh.triangle_count(),
        params.max_triangles,
    )?;

    mesh.smooth_shading = params.effective_smooth_shading();
    mesh.auto_smooth_angle_deg = params.auto_smooth_angle_deg;
    mesh.mark_dirty();
    Ok(mesh)
}

fn dual_contouring_voxel_remesh(
    volume: &VoxelVolume,
    unit_scale: f32,
    params: &VoxelRemeshParams,
) -> Result<LowPolyMesh, CoreError> {
    let Some((min_b, max_b)) = volume.bounds() else {
        return Ok(LowPolyMesh::new());
    };
    let dx = i64::from(max_b.x) - i64::from(min_b.x) + 1;
    let dy = i64::from(max_b.y) - i64::from(min_b.y) + 1;
    let dz = i64::from(max_b.z) - i64::from(min_b.z) + 1;
    if dx <= 0 || dy <= 0 || dz <= 0 {
        return Ok(LowPolyMesh::new());
    }
    let nx = (dx + 4) as usize;
    let ny = (dy + 4) as usize;
    let nz = (dz + 4) as usize;
    let total_cells = nx
        .checked_mul(ny)
        .and_then(|v| v.checked_mul(nz))
        .ok_or(CoreError::OutOfBounds)?;
    if total_cells > MAX_ORGANIC_REMESH_GRID_CELLS {
        return Err(CoreError::OutOfBounds);
    }

    let ox = min_b.x - 2;
    let oy = min_b.y - 2;
    let oz = min_b.z - 2;
    let idx3 = |x: usize, y: usize, z: usize| -> usize { (z * ny + y) * nx + x };

    let mut occ = vec![false; total_cells];
    let mut mats: Vec<Option<PaletteIndex>> = vec![None; total_cells];
    let mut phi = vec![1.0_f32; total_cells];

    for z in 2..(nz - 2) {
        let vz = oz + z as i32;
        for y in 2..(ny - 2) {
            let vy = oy + y as i32;
            for x in 2..(nx - 2) {
                let vx = ox + x as i32;
                if let Some(mat) = volume.get(VoxelCoord::new(vx, vy, vz)) {
                    let i = idx3(x, y, z);
                    occ[i] = true;
                    mats[i] = Some(mat);
                    phi[i] = -1.0;
                }
            }
        }
    }

    // Separable 3D field blur with strict sign-clamping so 1-voxel thin features never vanish
    // while diagonal staircases shift smoothly toward organic slopes. Skipped in QEF sharp-feature
    // mode (`AR4.2`) so crisp 90-degree hard-surface creases and corners are preserved.
    let blur_passes = if params.sharp_features {
        0
    } else if params.smooth_strength >= 0.75 {
        2
    } else if params.smooth_strength >= 0.1 {
        1
    } else {
        0
    };
    let mut tmp = vec![1.0_f32; total_cells];
    for _ in 0..blur_passes {
        // X pass
        tmp.copy_from_slice(&phi);
        for z in 1..(nz - 1) {
            for y in 1..(ny - 1) {
                for x in 1..(nx - 1) {
                    let i = idx3(x, y, z);
                    tmp[i] =
                        0.2 * phi[idx3(x - 1, y, z)] + 0.6 * phi[i] + 0.2 * phi[idx3(x + 1, y, z)];
                }
            }
        }
        // Y pass
        phi.copy_from_slice(&tmp);
        for z in 1..(nz - 1) {
            for y in 1..(ny - 1) {
                for x in 1..(nx - 1) {
                    let i = idx3(x, y, z);
                    phi[i] =
                        0.2 * tmp[idx3(x, y - 1, z)] + 0.6 * tmp[i] + 0.2 * tmp[idx3(x, y + 1, z)];
                }
            }
        }
        // Z pass
        tmp.copy_from_slice(&phi);
        for z in 1..(nz - 1) {
            for y in 1..(ny - 1) {
                for x in 1..(nx - 1) {
                    let i = idx3(x, y, z);
                    tmp[i] =
                        0.2 * phi[idx3(x, y, z - 1)] + 0.6 * phi[i] + 0.2 * phi[idx3(x, y, z + 1)];
                }
            }
        }
        for i in 0..total_cells {
            phi[i] = if occ[i] {
                tmp[i].min(-0.15)
            } else {
                tmp[i].max(0.15)
            };
        }
    }

    const CORNER_OFFSETS: [[usize; 3]; 8] = [
        [0, 0, 0],
        [1, 0, 0],
        [0, 1, 0],
        [1, 1, 0],
        [0, 0, 1],
        [1, 0, 1],
        [0, 1, 1],
        [1, 1, 1],
    ];
    const CUBE_EDGES: [[usize; 2]; 12] = [
        [0, 1],
        [2, 3],
        [4, 5],
        [6, 7],
        [0, 2],
        [1, 3],
        [4, 6],
        [5, 7],
        [0, 4],
        [1, 5],
        [2, 6],
        [3, 7],
    ];

    let cx_len = nx - 1;
    let cy_len = ny - 1;
    let cz_len = nz - 1;
    let cell_idx = |x: usize, y: usize, z: usize| -> usize { (z * cy_len + y) * cx_len + x };
    let mut cell_vert: Vec<u32> = vec![u32::MAX; cx_len * cy_len * cz_len];
    let mut vertices: Vec<Vec3> = Vec::new();

    for cz in 0..cz_len {
        for cy in 0..cy_len {
            for cx in 0..cx_len {
                let mut vals = [0.0_f32; 8];
                let mut mask = 0u8;
                for (k, off) in CORNER_OFFSETS.iter().enumerate() {
                    let v = phi[idx3(cx + off[0], cy + off[1], cz + off[2])];
                    vals[k] = v;
                    if v < 0.0 {
                        mask |= 1 << k;
                    }
                }
                if mask == 0 || mask == 0xFF {
                    continue;
                }

                let mut sum = Vec3::ZERO;
                let mut count = 0u32;
                let mut hermite_samples: [(Vec3, Vec3); 12] = [(Vec3::ZERO, Vec3::ZERO); 12];
                for [ea, eb] in CUBE_EDGES {
                    let va = vals[ea];
                    let vb = vals[eb];
                    if (va < 0.0) == (vb < 0.0) {
                        continue;
                    }
                    let denom = vb - va;
                    let t = if denom.abs() > 1e-6 {
                        (-va / denom).clamp(0.05, 0.95)
                    } else {
                        0.5
                    };
                    let pa = Vec3::new(
                        CORNER_OFFSETS[ea][0] as f32,
                        CORNER_OFFSETS[ea][1] as f32,
                        CORNER_OFFSETS[ea][2] as f32,
                    );
                    let pb = Vec3::new(
                        CORNER_OFFSETS[eb][0] as f32,
                        CORNER_OFFSETS[eb][1] as f32,
                        CORNER_OFFSETS[eb][2] as f32,
                    );
                    let p_cross = pa.lerp(pb, t);
                    if params.sharp_features {
                        // Exact outward Hermite edge normal pointing from inside (< 0) to outside (> 0).
                        let edge_dir = pb - pa;
                        let n_raw = if va < 0.0 { edge_dir } else { -edge_dir };
                        let n = n_raw.normalize_or_zero();
                        if (count as usize) < hermite_samples.len() {
                            hermite_samples[count as usize] = (p_cross, n);
                        }
                    }
                    sum += p_cross;
                    count += 1;
                }
                if count == 0 {
                    continue;
                }
                let mass_point = sum / (count as f32);
                let local = if params.sharp_features {
                    solve_qef_sharp_feature(
                        &hermite_samples[..(count as usize).min(12)],
                        mass_point,
                        params.qef_threshold,
                    )
                } else {
                    mass_point
                };
                // Primal node `(x, y, z)` sits at voxel center `(origin + x + 0.5) * unit_scale`.
                let world = Vec3::new(
                    ((ox + cx as i32) as f32 + 0.5 + local.x) * unit_scale,
                    ((oy + cy as i32) as f32 + 0.5 + local.y) * unit_scale,
                    ((oz + cz as i32) as f32 + 0.5 + local.z) * unit_scale,
                );
                let vid = vertices.len() as u32;
                vertices.push(world);
                cell_vert[cell_idx(cx, cy, cz)] = vid;
            }
        }
    }

    let mut faces: Vec<Face> = Vec::new();
    let push_quad = |faces: &mut Vec<Face>, q: [u32; 4], mat: PaletteIndex| {
        if q.iter().all(|&v| v != u32::MAX) {
            faces.push(Face::new(
                vec![q[0] as usize, q[1] as usize, q[2] as usize, q[3] as usize],
                mat,
            ));
        }
    };

    // X-edges: `(x, y, z) -> (x + 1, y, z)`
    for z in 1..cz_len {
        for y in 1..cy_len {
            for x in 0..cx_len {
                let ia = idx3(x, y, z);
                let ib = idx3(x + 1, y, z);
                let sa = phi[ia] < 0.0;
                let sb = phi[ib] < 0.0;
                if sa == sb {
                    continue;
                }
                let mat =
                    if sa { mats[ia] } else { mats[ib] }.unwrap_or(PaletteIndex::DEFAULT_ACTIVE);
                let v00 = cell_vert[cell_idx(x, y - 1, z - 1)];
                let v10 = cell_vert[cell_idx(x, y, z - 1)];
                let v11 = cell_vert[cell_idx(x, y, z)];
                let v01 = cell_vert[cell_idx(x, y - 1, z)];
                if sa {
                    push_quad(&mut faces, [v00, v10, v11, v01], mat);
                } else {
                    push_quad(&mut faces, [v00, v01, v11, v10], mat);
                }
            }
        }
    }

    // Y-edges: `(x, y, z) -> (x, y + 1, z)`
    for z in 1..cz_len {
        for y in 0..cy_len {
            for x in 1..cx_len {
                let ia = idx3(x, y, z);
                let ib = idx3(x, y + 1, z);
                let sa = phi[ia] < 0.0;
                let sb = phi[ib] < 0.0;
                if sa == sb {
                    continue;
                }
                let mat =
                    if sa { mats[ia] } else { mats[ib] }.unwrap_or(PaletteIndex::DEFAULT_ACTIVE);
                let v00 = cell_vert[cell_idx(x - 1, y, z - 1)];
                let v01 = cell_vert[cell_idx(x - 1, y, z)];
                let v11 = cell_vert[cell_idx(x, y, z)];
                let v10 = cell_vert[cell_idx(x, y, z - 1)];
                if sa {
                    push_quad(&mut faces, [v00, v01, v11, v10], mat);
                } else {
                    push_quad(&mut faces, [v00, v10, v11, v01], mat);
                }
            }
        }
    }

    // Z-edges: `(x, y, z) -> (x, y, z + 1)`
    for z in 0..cz_len {
        for y in 1..cy_len {
            for x in 1..cx_len {
                let ia = idx3(x, y, z);
                let ib = idx3(x, y, z + 1);
                let sa = phi[ia] < 0.0;
                let sb = phi[ib] < 0.0;
                if sa == sb {
                    continue;
                }
                let mat =
                    if sa { mats[ia] } else { mats[ib] }.unwrap_or(PaletteIndex::DEFAULT_ACTIVE);
                let v00 = cell_vert[cell_idx(x - 1, y - 1, z)];
                let v10 = cell_vert[cell_idx(x, y - 1, z)];
                let v11 = cell_vert[cell_idx(x, y, z)];
                let v01 = cell_vert[cell_idx(x - 1, y, z)];
                if sa {
                    push_quad(&mut faces, [v00, v10, v11, v01], mat);
                } else {
                    push_quad(&mut faces, [v00, v01, v11, v10], mat);
                }
            }
        }
    }

    let mut mesh = LowPolyMesh::from_geometry(vertices, faces);
    let iters = params.effective_smooth_iterations();
    if iters > 0 {
        smooth_mesh_vertices(
            &mut mesh,
            iters,
            params.smooth_strength,
            params.preserve_volume,
        );
    }
    Ok(mesh)
}

/// Solves the 3x3 symmetric Quadric Error Function (QEF) `min_x sum_k (n_k · (x - p_k))^2`
/// centered at `mass_point` using 3x3 Jacobi eigendecomposition with truncated pseudo-inverse
/// regularization (`qef_threshold`), clamping to `[0, 1]^3` to guarantee manifold dual cells (`AR4.2`).
fn solve_qef_sharp_feature(samples: &[(Vec3, Vec3)], mass_point: Vec3, qef_threshold: f32) -> Vec3 {
    if samples.is_empty() {
        return mass_point;
    }
    let mp = mass_point.as_dvec3();
    let mut a = [[0.0f64; 3]; 3];
    let mut rhs = [0.0f64; 3];

    for &(p, n) in samples {
        if n.length_squared() <= 1e-8 {
            continue;
        }
        let nd = n.normalize().as_dvec3();
        let d = p.as_dvec3() - mp;
        let proj = nd.dot(d);
        let nv = [nd.x, nd.y, nd.z];
        for r in 0..3 {
            rhs[r] += nv[r] * proj;
            for c in 0..3 {
                a[r][c] += nv[r] * nv[c];
            }
        }
    }

    // Jacobi symmetric 3x3 eigendecomposition: A = V * diag(lambda) * V^T.
    let mut v = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for _ in 0..16 {
        let mut p_idx = 0usize;
        let mut q_idx = 1usize;
        let mut max_off = a[0][1].abs();
        if a[0][2].abs() > max_off {
            max_off = a[0][2].abs();
            p_idx = 0;
            q_idx = 2;
        }
        if a[1][2].abs() > max_off {
            max_off = a[1][2].abs();
            p_idx = 1;
            q_idx = 2;
        }
        if max_off <= 1e-12 {
            break;
        }
        let app = a[p_idx][p_idx];
        let aqq = a[q_idx][q_idx];
        let apq = a[p_idx][q_idx];
        let tau = (aqq - app) / (2.0 * apq);
        let t = if tau >= 0.0 {
            1.0 / (tau + (1.0 + tau * tau).sqrt())
        } else {
            -1.0 / (-tau + (1.0 + tau * tau).sqrt())
        };
        let c = 1.0 / (1.0 + t * t).sqrt();
        let s = t * c;

        a[p_idx][p_idx] = app - t * apq;
        a[q_idx][q_idx] = aqq + t * apq;
        a[p_idx][q_idx] = 0.0;
        a[q_idx][p_idx] = 0.0;
        for r in 0..3 {
            if r != p_idx && r != q_idx {
                let arp = a[r][p_idx];
                let arq = a[r][q_idx];
                a[r][p_idx] = c * arp - s * arq;
                a[p_idx][r] = a[r][p_idx];
                a[r][q_idx] = s * arp + c * arq;
                a[q_idx][r] = a[r][q_idx];
            }
        }
        for row in &mut v {
            let vrp = row[p_idx];
            let vrq = row[q_idx];
            row[p_idx] = c * vrp - s * vrq;
            row[q_idx] = s * vrp + c * vrq;
        }
    }

    let eig = [a[0][0], a[1][1], a[2][2]];
    let max_eig = eig[0].abs().max(eig[1].abs()).max(eig[2].abs());
    if !max_eig.is_finite() || max_eig <= 1e-10 {
        return mass_point;
    }
    let cutoff = max_eig * f64::from(qef_threshold.clamp(1e-4, 1.0));

    let mut delta = [0.0f64; 3];
    for k in 0..3 {
        if eig[k] > cutoff {
            let dot_vr = v[0][k] * rhs[0] + v[1][k] * rhs[1] + v[2][k] * rhs[2];
            let coeff = dot_vr / eig[k];
            for r in 0..3 {
                delta[r] += v[r][k] * coeff;
            }
        }
    }

    let solved = Vec3::new(
        (mp.x + delta[0]) as f32,
        (mp.y + delta[1]) as f32,
        (mp.z + delta[2]) as f32,
    );
    if !solved.is_finite() {
        return mass_point;
    }
    solved.clamp(Vec3::ZERO, Vec3::ONE)
}

fn laplacian_voxel_remesh(
    volume: &VoxelVolume,
    unit_scale: f32,
    params: &VoxelRemeshParams,
) -> Result<LowPolyMesh, CoreError> {
    let Some((min_b, max_b)) = volume.bounds() else {
        return Ok(LowPolyMesh::new());
    };
    let dx = i64::from(max_b.x) - i64::from(min_b.x) + 1;
    let dy = i64::from(max_b.y) - i64::from(min_b.y) + 1;
    let dz = i64::from(max_b.z) - i64::from(min_b.z) + 1;
    if dx <= 0 || dy <= 0 || dz <= 0 {
        return Ok(LowPolyMesh::new());
    }
    let total_voxels = (dx as usize)
        .checked_mul(dy as usize)
        .and_then(|v| v.checked_mul(dz as usize))
        .ok_or(CoreError::OutOfBounds)?;
    if total_voxels > MAX_ORGANIC_REMESH_GRID_CELLS {
        return Err(CoreError::OutOfBounds);
    }

    let mut weld: BTreeMap<[i32; 3], usize> = BTreeMap::new();
    let mut vertices: Vec<Vec3> = Vec::new();
    let mut faces: Vec<Face> = Vec::new();

    let mut get_vert = |gx: i32, gy: i32, gz: i32| -> usize {
        *weld.entry([gx, gy, gz]).or_insert_with(|| {
            let id = vertices.len();
            vertices.push(Vec3::new(
                gx as f32 * unit_scale,
                gy as f32 * unit_scale,
                gz as f32 * unit_scale,
            ));
            id
        })
    };

    // Each face neighbor offset paired with its 4 CCW corner offsets on the unit voxel `[0..=1]^3`.
    const NEIGHBORS: [([i32; 3], [[i32; 3]; 4]); 6] = [
        // +X
        ([1, 0, 0], [[1, 0, 0], [1, 1, 0], [1, 1, 1], [1, 0, 1]]),
        // -X
        ([-1, 0, 0], [[0, 0, 0], [0, 0, 1], [0, 1, 1], [0, 1, 0]]),
        // +Y
        ([0, 1, 0], [[0, 1, 0], [0, 1, 1], [1, 1, 1], [1, 1, 0]]),
        // -Y
        ([0, -1, 0], [[0, 0, 0], [1, 0, 0], [1, 0, 1], [0, 0, 1]]),
        // +Z
        ([0, 0, 1], [[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]]),
        // -Z
        ([0, 0, -1], [[0, 0, 0], [0, 1, 0], [1, 1, 0], [1, 0, 0]]),
    ];

    for z in min_b.z..=max_b.z {
        for y in min_b.y..=max_b.y {
            for x in min_b.x..=max_b.x {
                let Some(mat) = volume.get(VoxelCoord::new(x, y, z)) else {
                    continue;
                };
                for (delta, corners) in NEIGHBORS {
                    let nb = VoxelCoord::new(x + delta[0], y + delta[1], z + delta[2]);
                    if volume.get(nb).is_some() {
                        continue;
                    }
                    let q = [
                        get_vert(x + corners[0][0], y + corners[0][1], z + corners[0][2]),
                        get_vert(x + corners[1][0], y + corners[1][1], z + corners[1][2]),
                        get_vert(x + corners[2][0], y + corners[2][1], z + corners[2][2]),
                        get_vert(x + corners[3][0], y + corners[3][1], z + corners[3][2]),
                    ];
                    faces.push(Face::new(q.to_vec(), mat));
                }
            }
        }
    }

    let mut mesh = LowPolyMesh::from_geometry(vertices, faces);
    let iters = params.effective_smooth_iterations();
    if iters > 0 {
        smooth_mesh_vertices(
            &mut mesh,
            iters,
            params.smooth_strength,
            params.preserve_volume,
        );
    }
    Ok(mesh)
}

/// Applies Taubin (`preserve_volume == true`) or pure Laplacian (`preserve_volume == false`)
/// smoothing to all vertices of `mesh`.
fn smooth_mesh_vertices(
    mesh: &mut LowPolyMesh,
    iterations: u32,
    strength: f32,
    preserve_volume: bool,
) {
    let n = mesh.vertices.len();
    if iterations == 0 || n == 0 || mesh.faces.is_empty() {
        return;
    }
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for face in &mesh.faces {
        let flen = face.vertices.len();
        if flen < 2 {
            continue;
        }
        for i in 0..flen {
            let a = face.vertices[i];
            let b = face.vertices[(i + 1) % flen];
            if a < n && b < n && a != b {
                if !adj[a].contains(&b) {
                    adj[a].push(b);
                }
                if !adj[b].contains(&a) {
                    adj[b].push(a);
                }
            }
        }
    }

    let lambda = strength.clamp(0.05, 0.65);
    let mu = -(lambda + 0.03);
    let mut next_pos = mesh.vertices.clone();
    for _ in 0..iterations {
        let steps: &[f32] = if preserve_volume {
            &[lambda, mu]
        } else {
            &[lambda]
        };
        for &factor in steps {
            next_pos.copy_from_slice(&mesh.vertices);
            for vi in 0..n {
                let nbs = &adj[vi];
                if nbs.is_empty() {
                    continue;
                }
                let mut avg = Vec3::ZERO;
                for &nb in nbs {
                    avg += mesh.vertices[nb];
                }
                avg /= nbs.len() as f32;
                let cand = mesh.vertices[vi] + (avg - mesh.vertices[vi]) * factor;
                if cand.is_finite() {
                    next_pos[vi] = cand;
                }
            }
            mesh.vertices.copy_from_slice(&next_pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::validate_mesh_topology;

    fn signed_mesh_volume(mesh: &LowPolyMesh) -> f32 {
        let mut vol6 = 0.0_f32;
        for f in &mesh.faces {
            if f.vertices.len() < 3 {
                continue;
            }
            let p0 = mesh.vertices[f.vertices[0]];
            for k in 1..(f.vertices.len() - 1) {
                let p1 = mesh.vertices[f.vertices[k]];
                let p2 = mesh.vertices[f.vertices[k + 1]];
                vol6 += p0.dot(p1.cross(p2));
            }
        }
        vol6 / 6.0
    }

    fn count_boundary_edges(mesh: &LowPolyMesh) -> usize {
        let mut counts: BTreeMap<(usize, usize), u32> = BTreeMap::new();
        for f in &mesh.faces {
            let n = f.vertices.len();
            if n < 3 {
                continue;
            }
            for i in 0..n {
                let a = f.vertices[i];
                let b = f.vertices[(i + 1) % n];
                let key = if a < b { (a, b) } else { (b, a) };
                *counts.entry(key).or_insert(0) += 1;
            }
        }
        counts.values().filter(|&&c| c == 1).count()
    }

    fn build_voxel_sphere(
        radius: i32,
        mat_top: PaletteIndex,
        mat_bot: PaletteIndex,
    ) -> VoxelVolume {
        let mut vol = VoxelVolume::new();
        let r2 = radius * radius;
        for z in -radius..=radius {
            for y in -radius..=radius {
                for x in -radius..=radius {
                    if x * x + y * y + z * z <= r2 {
                        let mat = if y >= 0 { mat_top } else { mat_bot };
                        vol.set(VoxelCoord::new(x, y, z), Some(mat));
                    }
                }
            }
        }
        vol
    }

    #[test]
    fn d2b_dual_contouring_voxel_remesh_is_watertight_manifold_outward_and_preserves_materials() {
        let m1 = PaletteIndex::new(3).unwrap();
        let m2 = PaletteIndex::new(5).unwrap();
        let vol = build_voxel_sphere(4, m1, m2);

        let mesh = voxel_to_lowpoly_with_params(
            &vol,
            0.25,
            &VoxelRemeshParams {
                mode: VoxelRemeshMode::DualContouring,
                smooth_iterations: Some(3),
                smooth_strength: 0.5,
                preserve_volume: true,
                smooth_shading: None,
                auto_smooth_angle_deg: Some(45.0),
                max_triangles: None,
                ..VoxelRemeshParams::default()
            },
        )
        .unwrap();

        assert!(mesh.smooth_shading);
        assert_eq!(mesh.auto_smooth_angle_deg, Some(45.0));
        assert!(!mesh.vertices.is_empty());
        assert!(!mesh.faces.is_empty());

        let rep = validate_mesh_topology(&mesh);
        assert_eq!(rep.non_manifold_edges, 0, "DC remesh must be manifold");
        assert_eq!(
            count_boundary_edges(&mesh),
            0,
            "DC remesh must be watertight"
        );

        let signed_vol = signed_mesh_volume(&mesh);
        assert!(
            signed_vol > 1.0,
            "DC remesh must have outward CCW winding with positive volume, got {signed_vol}"
        );

        let has_m1 = mesh.faces.iter().any(|f| f.material == m1);
        let has_m2 = mesh.faces.iter().any(|f| f.material == m2);
        assert!(
            has_m1 && has_m2,
            "DC remesh must preserve multi-material voxels"
        );
    }

    #[test]
    fn d2b_dual_contouring_preserves_single_isolated_voxel() {
        let m1 = PaletteIndex::new(2).unwrap();
        let mut vol = VoxelVolume::new();
        vol.set(VoxelCoord::new(0, 0, 0), Some(m1));

        let mesh = voxel_to_lowpoly_with_params(
            &vol,
            1.0,
            &VoxelRemeshParams {
                mode: VoxelRemeshMode::DualContouring,
                smooth_iterations: Some(1),
                smooth_strength: 0.5,
                preserve_volume: true,
                smooth_shading: None,
                auto_smooth_angle_deg: None,
                max_triangles: None,
                ..VoxelRemeshParams::default()
            },
        )
        .unwrap();

        assert!(!mesh.faces.is_empty(), "1-voxel feature must never vanish");
        assert!(signed_mesh_volume(&mesh) > 0.0);
        assert_eq!(count_boundary_edges(&mesh), 0);
    }

    #[test]
    fn d2b_laplacian_voxel_remesh_is_watertight_and_rounds_corners() {
        let m1 = PaletteIndex::new(4).unwrap();
        let mut vol = VoxelVolume::new();
        for z in 0..4 {
            for y in 0..4 {
                for x in 0..4 {
                    vol.set(VoxelCoord::new(x, y, z), Some(m1));
                }
            }
        }

        let blocky =
            voxel_to_lowpoly_with_params(&vol, 0.5, &VoxelRemeshParams::default()).unwrap();
        let smooth = voxel_to_lowpoly_with_params(
            &vol,
            0.5,
            &VoxelRemeshParams {
                mode: VoxelRemeshMode::Laplacian,
                smooth_iterations: Some(4),
                smooth_strength: 0.5,
                preserve_volume: true,
                smooth_shading: None,
                auto_smooth_angle_deg: None,
                max_triangles: None,
                ..VoxelRemeshParams::default()
            },
        )
        .unwrap();

        assert!(!blocky.smooth_shading);
        assert!(smooth.smooth_shading);
        let rep = validate_mesh_topology(&smooth);
        assert_eq!(rep.non_manifold_edges, 0);
        assert_eq!(count_boundary_edges(&smooth), 0);
        assert!(signed_mesh_volume(&smooth) > 0.0);

        // Corner distance from cube center `(1.0, 1.0, 1.0)` must shrink compared to sharp blocky corner `sqrt(3) ≈ 1.732`.
        let center = Vec3::splat(1.0);
        let max_r_blocky = blocky
            .vertices
            .iter()
            .map(|v| v.distance(center))
            .fold(0.0_f32, f32::max);
        let max_r_smooth = smooth
            .vertices
            .iter()
            .map(|v| v.distance(center))
            .fold(0.0_f32, f32::max);
        assert!(
            max_r_smooth < max_r_blocky - 0.05,
            "Laplacian remesh must round sharp cube corners (blocky={max_r_blocky}, smooth={max_r_smooth})"
        );
    }

    #[test]
    fn ar4_2_qef_sharp_feature_dual_contouring_preserves_crisp_cube_corners() {
        let m1 = PaletteIndex::new(3).unwrap();
        let mut vol = VoxelVolume::new();
        for z in 0..4 {
            for y in 0..4 {
                for x in 0..4 {
                    vol.set(VoxelCoord::new(x, y, z), Some(m1));
                }
            }
        }
        let organic = voxel_to_lowpoly_with_params(
            &vol,
            0.5,
            &VoxelRemeshParams {
                mode: VoxelRemeshMode::DualContouring,
                sharp_features: false,
                ..VoxelRemeshParams::default()
            },
        )
        .unwrap();
        let sharp = voxel_to_lowpoly_with_params(
            &vol,
            0.5,
            &VoxelRemeshParams {
                mode: VoxelRemeshMode::DualContouring,
                sharp_features: true,
                qef_threshold: 0.1,
                ..VoxelRemeshParams::default()
            },
        )
        .unwrap();

        assert_eq!(count_boundary_edges(&sharp), 0, "QEF DC must be watertight");
        assert!(
            signed_mesh_volume(&sharp) > 0.0,
            "QEF DC must have outward CCW winding"
        );
        let center = Vec3::splat(1.0);
        let max_r_organic = organic
            .vertices
            .iter()
            .map(|v| v.distance(center))
            .fold(0.0_f32, f32::max);
        let max_r_sharp = sharp
            .vertices
            .iter()
            .map(|v| v.distance(center))
            .fold(0.0_f32, f32::max);
        assert!(
            max_r_sharp > max_r_organic + 0.05,
            "QEF sharp-feature DC must keep cube corners crisper than organic DC (organic={max_r_organic}, sharp={max_r_sharp})"
        );
    }
}
