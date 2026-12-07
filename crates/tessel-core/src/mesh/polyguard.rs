use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::voxel::{VoxelCoord, VoxelVolume};

use super::lowpoly::LowPolyMesh;
use super::ops::{
    MeshBridgeMode, MeshBridgeParams, VoxelRemeshMode, VoxelRemeshParams, MAX_CSG_INPUT_TRIANGLES,
    MAX_ORGANIC_REMESH_GRID_CELLS,
};
use super::texture::MAX_MESH_TEX_SIZE;

/// Soft warning threshold for a single mesh's triangle count on heavy geometry/baking operations (`D2c`).
pub const DEFAULT_POLYGUARD_WARN_TRIANGLES: usize = 16_000;
/// Default hard triangle cap for heavy mesh-generating operations (`mesh_smooth_subdivide`, remesh, CPU bake) (`D2c`).
pub const DEFAULT_POLYGUARD_HARD_MAX_TRIANGLES: usize = 65_536;
/// Absolute upper triangle cap allowed even when a caller explicitly requests a higher `max_triangles` (`MidHighPoly` ceiling) (`D2c`).
pub const ABSOLUTE_POLYGUARD_MAX_TRIANGLES: usize = 250_000;
/// Hard CPU BVH ray-work budget for texture baking (prevents multi-minute UI/MCP freezes) (`D2c`).
pub const MAX_BAKE_RAY_BVH_BUDGET: u64 = 3_000_000_000;
/// Soft warning threshold for CPU BVH ray-work budget during texture baking (`D2c`).
pub const WARN_BAKE_RAY_BVH_BUDGET: u64 = 250_000_000;
/// Texture resolution threshold (in pixels per side) at which a memory/perf warning is emitted (`D2c`).
pub const WARN_BAKE_TEXTURE_RESOLUTION: u32 = 2048;
/// Padded 3D grid cell count threshold at which organic voxel remeshing emits a structured warning (`80^3`) (`D2c`).
pub const WARN_ORGANIC_REMESH_GRID_CELLS: usize = 524_288;
/// Bridge `voxel_remesh` grid resolution threshold at which a structured warning is emitted (`D2c`).
pub const WARN_BRIDGE_REMESH_RESOLUTION: u32 = 48;

/// Nano-Unit: Severity level for a Polycount Guard finding (`D2c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolyGuardSeverity {
    Warning,
    Blocked,
}

/// Sub-Unit: Structured diagnostic emitted by the Polycount Guard (`D2c`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolyGuardWarning {
    pub code: String,
    pub severity: PolyGuardSeverity,
    pub operation: String,
    pub estimated: u64,
    pub limit: u64,
    pub message: String,
    pub suggestion: String,
}

/// Unit Report: Structured summary returned by Polycount Guard pre-flight checks (`D2c`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolyGuardReport {
    pub operation: String,
    pub current_triangles: usize,
    pub estimated_triangles: usize,
    pub warn_threshold: usize,
    pub hard_limit: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_work: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_limit: Option<u64>,
    pub blocked: bool,
    pub warnings: Vec<PolyGuardWarning>,
}

impl PolyGuardReport {
    /// Converts a blocked report into [`CoreError::PolycountGuardExceeded`], or returns `Ok(self)`
    /// (preserving any non-blocking structured warnings for the caller to surface).
    pub fn into_result(self) -> Result<Self, CoreError> {
        if !self.blocked {
            return Ok(self);
        }
        if let Some(blocker) = self
            .warnings
            .iter()
            .find(|w| w.severity == PolyGuardSeverity::Blocked)
        {
            return Err(CoreError::PolycountGuardExceeded {
                operation: self.operation,
                estimated: blocker.estimated,
                limit: blocker.limit,
                reason: format!("{} {}", blocker.message, blocker.suggestion),
            });
        }
        Err(CoreError::PolycountGuardExceeded {
            operation: self.operation,
            estimated: self.estimated_triangles as u64,
            limit: self.hard_limit as u64,
            reason: "estimated geometry exceeds safe polygon budget".into(),
        })
    }
}

/// Resolves an effective hard triangle limit clamped to `[1, ABSOLUTE_POLYGUARD_MAX_TRIANGLES]`.
pub fn resolve_polyguard_hard_limit(max_triangles_override: Option<usize>) -> usize {
    max_triangles_override
        .unwrap_or(DEFAULT_POLYGUARD_HARD_MAX_TRIANGLES)
        .clamp(1, ABSOLUTE_POLYGUARD_MAX_TRIANGLES)
}

/// Computes the exact `(faces, triangles)` produced by `iterations` rounds of Catmull-Clark
/// [`super::ops::smooth_subdivide_mesh`] without allocating output geometry (`D2c`).
///
/// Iteration 1 turns every `k`-gon into `k` quads (`2*k` triangles). Every subsequent iteration
/// turns each quad into 4 quads (`4x` faces and `4x` triangles).
pub fn estimate_smooth_subdivide_counts(mesh: &LowPolyMesh, iterations: u32) -> (usize, usize) {
    let cur_faces = mesh.faces.len();
    let cur_tris = mesh.triangle_count();
    if iterations == 0 || cur_faces == 0 {
        return (cur_faces, cur_tris);
    }
    let iter1_faces: usize = mesh
        .faces
        .iter()
        .fold(0usize, |acc, f| acc.saturating_add(f.vertices.len()));
    let extra_iters = iterations.saturating_sub(1);
    let mult = 4usize.saturating_pow(extra_iters.min(12));
    let est_faces = iter1_faces.saturating_mul(mult);
    let est_tris = est_faces.saturating_mul(2);
    (est_faces, est_tris)
}

/// Evaluates the Polycount Guard for `mesh_smooth_subdivide` before running subdivision (`D2c`).
pub fn evaluate_smooth_subdivide_guard(
    mesh: &LowPolyMesh,
    iterations: u32,
    max_triangles_override: Option<usize>,
) -> PolyGuardReport {
    let operation = "mesh_smooth_subdivide".to_string();
    let current_triangles = mesh.triangle_count();
    let (_, estimated_triangles) = estimate_smooth_subdivide_counts(mesh, iterations);
    let hard_limit = resolve_polyguard_hard_limit(max_triangles_override);
    let warn_threshold = DEFAULT_POLYGUARD_WARN_TRIANGLES.min(hard_limit);

    let mut warnings = Vec::new();
    let mut blocked = false;

    if estimated_triangles > hard_limit {
        blocked = true;
        warnings.push(PolyGuardWarning {
            code: "polyguard_subdivide_limit".into(),
            severity: PolyGuardSeverity::Blocked,
            operation: operation.clone(),
            estimated: estimated_triangles as u64,
            limit: hard_limit as u64,
            message: format!(
                "Catmull-Clark subdivision ({iterations} iteration(s)) would expand {current_triangles} triangles to ~{estimated_triangles} triangles (limit: {hard_limit})."
            ),
            suggestion: "Reduce 'iterations' to 1, run 'mesh_decimate' first, or raise 'max_triangles' within your polygon tier.".into(),
        });
    } else if estimated_triangles >= warn_threshold {
        warnings.push(PolyGuardWarning {
            code: "polyguard_subdivide_high_poly".into(),
            severity: PolyGuardSeverity::Warning,
            operation: operation.clone(),
            estimated: estimated_triangles as u64,
            limit: warn_threshold as u64,
            message: format!(
                "Subdivision ({iterations} iteration(s)) will grow mesh from {current_triangles} to ~{estimated_triangles} triangles (soft warning threshold: {warn_threshold})."
            ),
            suggestion: "Avoid additional smooth-subdivide passes or use 'mesh_set_shading' with 'auto_smooth_angle_deg' for smoother silhouettes at lower polycount.".into(),
        });
    }

    PolyGuardReport {
        operation,
        current_triangles,
        estimated_triangles,
        warn_threshold,
        hard_limit,
        estimated_work: None,
        work_limit: None,
        blocked,
        warnings,
    }
}

/// Evaluates the Polycount & CPU Ray-Budget Guard for texture bakers (`mesh_bake_maps`,
/// `mesh_fill_smart_material`, `mesh_fill_pattern`) (`D2c`).
pub fn evaluate_texture_bake_guard(
    operation: &str,
    tri_count: usize,
    resolution: u32,
    samples: u32,
    ray_map_count: u32,
    max_triangles_override: Option<usize>,
) -> PolyGuardReport {
    let op = operation.to_string();
    let hard_limit = resolve_polyguard_hard_limit(max_triangles_override);
    let warn_threshold = DEFAULT_POLYGUARD_WARN_TRIANGLES.min(hard_limit);

    let res = resolution.clamp(16, MAX_MESH_TEX_SIZE);
    let smp = samples.max(1);
    let log_cost = u64::from(tri_count.max(1).ilog2()) + 2;
    let est_work = if ray_map_count > 0 {
        Some(
            u64::from(res)
                .saturating_mul(u64::from(res))
                .saturating_mul(u64::from(smp))
                .saturating_mul(log_cost)
                .saturating_mul(u64::from(ray_map_count)),
        )
    } else {
        None
    };

    let mut warnings = Vec::new();
    let mut blocked = false;

    if tri_count > hard_limit {
        blocked = true;
        warnings.push(PolyGuardWarning {
            code: "polyguard_bake_triangle_limit".into(),
            severity: PolyGuardSeverity::Blocked,
            operation: op.clone(),
            estimated: tri_count as u64,
            limit: hard_limit as u64,
            message: format!(
                "Mesh has {tri_count} triangles, exceeding texture bake safety limit {hard_limit}."
            ),
            suggestion:
                "Run 'mesh_decimate' before baking or pass a higher 'max_triangles' (up to 250000)."
                    .into(),
        });
    } else if tri_count >= warn_threshold {
        warnings.push(PolyGuardWarning {
            code: "polyguard_bake_high_poly".into(),
            severity: PolyGuardSeverity::Warning,
            operation: op.clone(),
            estimated: tri_count as u64,
            limit: warn_threshold as u64,
            message: format!(
                "Baking on a dense mesh ({tri_count} triangles >= warning threshold {warn_threshold}) may increase CPU bake time."
            ),
            suggestion: "Consider keeping resolution <= 1024 and samples <= 16, or decimating first.".into(),
        });
    }

    if let Some(work) = est_work {
        if work > MAX_BAKE_RAY_BVH_BUDGET {
            blocked = true;
            warnings.push(PolyGuardWarning {
                code: "polyguard_bake_ray_budget_exceeded".into(),
                severity: PolyGuardSeverity::Blocked,
                operation: op.clone(),
                estimated: work,
                limit: MAX_BAKE_RAY_BVH_BUDGET,
                message: format!(
                    "Estimated CPU ray-bake work ({work}) at {res}x{res} with {smp} samples and {ray_map_count} ray map(s) exceeds freeze-protection cap ({MAX_BAKE_RAY_BVH_BUDGET})."
                ),
                suggestion: "Lower 'resolution' (e.g. 512 or 1024), reduce 'samples' (e.g. 8-16), or bake fewer raytraced maps at once.".into(),
            });
        } else if work >= WARN_BAKE_RAY_BVH_BUDGET {
            warnings.push(PolyGuardWarning {
                code: "polyguard_bake_heavy_ray_budget".into(),
                severity: PolyGuardSeverity::Warning,
                operation: op.clone(),
                estimated: work,
                limit: WARN_BAKE_RAY_BVH_BUDGET,
                message: format!(
                    "Heavy CPU ray-bake workload ({res}x{res}, {smp} samples, {tri_count} triangles; estimated work {work})."
                ),
                suggestion: "Use 512-1024px or 8-16 samples during iterative look-dev for faster turnaround.".into(),
            });
        }
    }

    if res >= WARN_BAKE_TEXTURE_RESOLUTION {
        let mb = (u64::from(res) * u64::from(res) * 4) / (1024 * 1024);
        warnings.push(PolyGuardWarning {
            code: "polyguard_bake_high_resolution".into(),
            severity: PolyGuardSeverity::Warning,
            operation: op.clone(),
            estimated: u64::from(res),
            limit: u64::from(WARN_BAKE_TEXTURE_RESOLUTION),
            message: format!(
                "High bake texture resolution ({res}x{res}, ~{mb} MiB uncompressed RGBA per map)."
            ),
            suggestion: "Use 512 or 1024 for low/mid-poly assets unless hero close-up detail requires >= 2048px.".into(),
        });
    }

    PolyGuardReport {
        operation: op,
        current_triangles: tri_count,
        estimated_triangles: tri_count,
        warn_threshold,
        hard_limit,
        estimated_work: est_work,
        work_limit: (ray_map_count > 0).then_some(MAX_BAKE_RAY_BVH_BUDGET),
        blocked,
        warnings,
    }
}

/// Quickly estimates `(padded_grid_cells, estimated_triangles)` for converting `volume` into a
/// `LowPolyMesh` under `mode`, counting exposed voxel faces in `O(V)` without allocating geometry (`D2c`).
pub fn estimate_voxel_remesh_counts(volume: &VoxelVolume, mode: VoxelRemeshMode) -> (usize, usize) {
    let Some((bmin, bmax)) = volume.bounds() else {
        return (0, 0);
    };
    let dx = (bmax.x as i64 - bmin.x as i64 + 1).max(0) as usize;
    let dy = (bmax.y as i64 - bmin.y as i64 + 1).max(0) as usize;
    let dz = (bmax.z as i64 - bmin.z as i64 + 1).max(0) as usize;
    let grid_cells = match mode {
        VoxelRemeshMode::Greedy => dx.saturating_mul(dy).saturating_mul(dz),
        VoxelRemeshMode::DualContouring | VoxelRemeshMode::Laplacian => dx
            .saturating_add(4)
            .saturating_mul(dy.saturating_add(4))
            .saturating_mul(dz.saturating_add(4)),
    };

    const DIRS: [(i32, i32, i32); 6] = [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 1, 0),
        (0, -1, 0),
        (0, 0, 1),
        (0, 0, -1),
    ];
    let mut exposed_faces: usize = 0;
    for (coord, _) in volume.iter_voxels() {
        for (ox, oy, oz) in DIRS {
            let n = VoxelCoord::new(
                coord.x.saturating_add(ox),
                coord.y.saturating_add(oy),
                coord.z.saturating_add(oz),
            );
            if volume.get(n).is_none() {
                exposed_faces = exposed_faces.saturating_add(1);
            }
        }
    }

    // For Laplacian & DualContouring, surface quad count closely tracks exposed voxel faces (2 tris/quad).
    // For Greedy, coplanar merging significantly reduces face count, so use exposed_faces * 2 as safe upper bound.
    let est_tris = match mode {
        VoxelRemeshMode::Greedy => exposed_faces.saturating_mul(2),
        VoxelRemeshMode::DualContouring | VoxelRemeshMode::Laplacian => {
            exposed_faces.saturating_mul(2)
        }
    };
    (grid_cells, est_tris)
}

/// Evaluates the Polycount & Grid-Cell Guard for `voxel_convert_to_lowpoly` (`D2c`).
pub fn evaluate_voxel_remesh_guard(
    volume: &VoxelVolume,
    params: &VoxelRemeshParams,
    max_triangles_override: Option<usize>,
) -> PolyGuardReport {
    let operation = "voxel_convert_to_lowpoly".to_string();
    let effective_override = max_triangles_override.or(params.max_triangles);
    let hard_limit = resolve_polyguard_hard_limit(effective_override);
    let warn_threshold = DEFAULT_POLYGUARD_WARN_TRIANGLES.min(hard_limit);

    let (grid_cells, estimated_triangles) = estimate_voxel_remesh_counts(volume, params.mode);
    let is_organic = params.mode != VoxelRemeshMode::Greedy;

    let mut warnings = Vec::new();
    let mut blocked = false;

    if is_organic && grid_cells > MAX_ORGANIC_REMESH_GRID_CELLS {
        blocked = true;
        warnings.push(PolyGuardWarning {
            code: "polyguard_voxel_grid_limit".into(),
            severity: PolyGuardSeverity::Blocked,
            operation: operation.clone(),
            estimated: grid_cells as u64,
            limit: MAX_ORGANIC_REMESH_GRID_CELLS as u64,
            message: format!(
                "Organic voxel remesh ({}) requires {grid_cells} padded grid cells, exceeding safety limit {MAX_ORGANIC_REMESH_GRID_CELLS}.",
                params.mode.as_str()
            ),
            suggestion: "Compact the voxel bounds (remove distant stray voxels) or use 'mode: \"greedy\"'.".into(),
        });
    } else if is_organic && grid_cells >= WARN_ORGANIC_REMESH_GRID_CELLS {
        warnings.push(PolyGuardWarning {
            code: "polyguard_voxel_grid_large".into(),
            severity: PolyGuardSeverity::Warning,
            operation: operation.clone(),
            estimated: grid_cells as u64,
            limit: WARN_ORGANIC_REMESH_GRID_CELLS as u64,
            message: format!(
                "Organic voxel remesh spans a large 3D grid ({grid_cells} cells >= warning threshold {WARN_ORGANIC_REMESH_GRID_CELLS})."
            ),
            suggestion: "Trim unused bounding space or keep 'smooth_iterations' low (1-4) for fast conversion.".into(),
        });
    }

    // For organic remesh, pre-block on exact exposed-face triangle count. For greedy remesh,
    // greedy merging collapses coplanar faces aggressively, so only warn pre-conversion and let
    // the post-greedy exact triangle check enforce hard_limit.
    if is_organic && estimated_triangles > hard_limit {
        blocked = true;
        warnings.push(PolyGuardWarning {
            code: "polyguard_remesh_triangle_limit".into(),
            severity: PolyGuardSeverity::Blocked,
            operation: operation.clone(),
            estimated: estimated_triangles as u64,
            limit: hard_limit as u64,
            message: format!(
                "Organic voxel remesh ({}) is estimated to generate ~{estimated_triangles} triangles (limit: {hard_limit}).",
                params.mode.as_str()
            ),
            suggestion: "Use 'mode: \"greedy\"', reduce voxel volume size, or raise 'max_triangles' within your polygon tier.".into(),
        });
    } else if estimated_triangles >= warn_threshold {
        warnings.push(PolyGuardWarning {
            code: "polyguard_remesh_high_poly".into(),
            severity: PolyGuardSeverity::Warning,
            operation: operation.clone(),
            estimated: estimated_triangles as u64,
            limit: warn_threshold as u64,
            message: format!(
                "Voxel remesh ({}) may produce up to ~{estimated_triangles} triangles (warning threshold: {warn_threshold}).",
                params.mode.as_str()
            ),
            suggestion: "Follow with 'mesh_decimate' if a lower game-ready polycount is needed.".into(),
        });
    }

    let iters = params.effective_smooth_iterations();
    if is_organic && iters >= 16 {
        warnings.push(PolyGuardWarning {
            code: "polyguard_remesh_high_iterations".into(),
            severity: PolyGuardSeverity::Warning,
            operation: operation.clone(),
            estimated: u64::from(iters),
            limit: 16,
            message: format!(
                "High smoothing iteration count ({iters}) can noticeably slow remeshing."
            ),
            suggestion: "2-6 Taubin iterations are usually sufficient for organic surfaces.".into(),
        });
    }

    PolyGuardReport {
        operation,
        current_triangles: 0,
        estimated_triangles,
        warn_threshold,
        hard_limit,
        estimated_work: is_organic.then_some(grid_cells as u64),
        work_limit: is_organic.then_some(MAX_ORGANIC_REMESH_GRID_CELLS as u64),
        blocked,
        warnings,
    }
}

/// Evaluates the Polycount Guard for `mesh_bridge` (`voxel_remesh` and `edge_loop` modes) (`D2c`).
pub fn evaluate_bridge_remesh_guard(
    target: &LowPolyMesh,
    other: Option<&LowPolyMesh>,
    params: &MeshBridgeParams,
    max_triangles_override: Option<usize>,
) -> PolyGuardReport {
    let operation = "mesh_bridge".to_string();
    let target_tris = target.triangle_count();
    let other_tris = other.map_or(0, LowPolyMesh::triangle_count);
    let current_triangles = target_tris.saturating_add(other_tris);
    let hard_limit = resolve_polyguard_hard_limit(max_triangles_override);
    let warn_threshold = DEFAULT_POLYGUARD_WARN_TRIANGLES.min(hard_limit);

    let (estimated_triangles, estimated_work, work_limit) = match params.mode {
        MeshBridgeMode::EdgeLoop => {
            let est_collar = params.segments.saturating_mul(64);
            (current_triangles.saturating_add(est_collar), None, None)
        }
        MeshBridgeMode::VoxelRemesh => {
            let res = params.resolution.clamp(8, 64) as usize;
            let grid_cells = res.saturating_mul(res).saturating_mul(res);
            // Closed isosurface inside an R^3 grid typically crosses ~3..6 * R^2 faces -> ~8 * R^2 triangles.
            let est_surface_tris = res.saturating_mul(res).saturating_mul(8);
            (
                est_surface_tris,
                Some(grid_cells as u64),
                Some(64u64 * 64 * 64),
            )
        }
    };

    let mut warnings = Vec::new();
    let mut blocked = false;

    if params.mode == MeshBridgeMode::VoxelRemesh
        && (target_tris > MAX_CSG_INPUT_TRIANGLES || other_tris > MAX_CSG_INPUT_TRIANGLES)
    {
        blocked = true;
        let max_in = target_tris.max(other_tris);
        warnings.push(PolyGuardWarning {
            code: "polyguard_bridge_input_limit".into(),
            severity: PolyGuardSeverity::Blocked,
            operation: operation.clone(),
            estimated: max_in as u64,
            limit: MAX_CSG_INPUT_TRIANGLES as u64,
            message: format!(
                "Bridge voxel_remesh input mesh has {max_in} triangles, exceeding input cap {MAX_CSG_INPUT_TRIANGLES}."
            ),
            suggestion: "Decimate input meshes before running SDF voxel remesh bridging.".into(),
        });
    }

    if estimated_triangles > hard_limit {
        blocked = true;
        warnings.push(PolyGuardWarning {
            code: "polyguard_bridge_triangle_limit".into(),
            severity: PolyGuardSeverity::Blocked,
            operation: operation.clone(),
            estimated: estimated_triangles as u64,
            limit: hard_limit as u64,
            message: format!(
                "Bridge ({}) is estimated to produce ~{estimated_triangles} triangles (limit: {hard_limit}).",
                params.mode.as_str()
            ),
            suggestion: "Reduce 'resolution' (e.g. 20-32) or 'segments', or raise 'max_triangles' within your polygon tier.".into(),
        });
    } else if estimated_triangles >= warn_threshold {
        warnings.push(PolyGuardWarning {
            code: "polyguard_bridge_high_poly".into(),
            severity: PolyGuardSeverity::Warning,
            operation: operation.clone(),
            estimated: estimated_triangles as u64,
            limit: warn_threshold as u64,
            message: format!(
                "Bridge ({}) is estimated to produce ~{estimated_triangles} triangles (warning threshold: {warn_threshold}).",
                params.mode.as_str()
            ),
            suggestion: "Consider using resolution 24-36 or decimating after bridging.".into(),
        });
    }

    if params.mode == MeshBridgeMode::VoxelRemesh
        && params.resolution >= WARN_BRIDGE_REMESH_RESOLUTION
    {
        warnings.push(PolyGuardWarning {
            code: "polyguard_bridge_high_resolution".into(),
            severity: PolyGuardSeverity::Warning,
            operation: operation.clone(),
            estimated: u64::from(params.resolution),
            limit: u64::from(WARN_BRIDGE_REMESH_RESOLUTION),
            message: format!(
                "High voxel_remesh grid resolution ({}) evaluates {} SDF cells.",
                params.resolution,
                u64::from(params.resolution).pow(3)
            ),
            suggestion: "Resolution 24-36 is recommended for responsive organic joins.".into(),
        });
    }

    PolyGuardReport {
        operation,
        current_triangles,
        estimated_triangles,
        warn_threshold,
        hard_limit,
        estimated_work,
        work_limit,
        blocked,
        warnings,
    }
}

/// Validates an actual generated mesh's triangle count against the Polycount Guard hard limit (`D2c`).
pub fn check_generated_triangle_limit(
    operation: &str,
    actual_triangles: usize,
    max_triangles_override: Option<usize>,
) -> Result<(), CoreError> {
    let hard_limit = resolve_polyguard_hard_limit(max_triangles_override);
    if actual_triangles > hard_limit {
        return Err(CoreError::PolycountGuardExceeded {
            operation: operation.to_string(),
            estimated: actual_triangles as u64,
            limit: hard_limit as u64,
            reason: format!(
                "generated {actual_triangles} triangles exceeding safe limit {hard_limit}; reduce input density/resolution or raise 'max_triangles' within your polygon tier"
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::ops::{create_primitive, smooth_subdivide_mesh};
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;

    #[test]
    fn smooth_subdivide_guard_predicts_exact_counts_and_blocks_explosion() {
        let cube = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
        assert_eq!(cube.faces.len(), 6);
        assert_eq!(cube.triangle_count(), 12);

        let (f1, t1) = estimate_smooth_subdivide_counts(&cube, 1);
        assert_eq!((f1, t1), (24, 48));
        let round1 = smooth_subdivide_mesh(&cube).unwrap();
        assert_eq!(round1.faces.len(), f1);
        assert_eq!(round1.triangle_count(), t1);

        let (f2, t2) = estimate_smooth_subdivide_counts(&cube, 2);
        assert_eq!((f2, t2), (96, 192));
        let round2 = smooth_subdivide_mesh(&round1).unwrap();
        assert_eq!(round2.faces.len(), f2);
        assert_eq!(round2.triangle_count(), t2);

        // Build a denser mesh (~1536 quads = 3072 tris): 3 iterations would produce 3072 * 64 = 196,608 tris -> blocked!
        let round3 = smooth_subdivide_mesh(&round2).unwrap();
        let round4 = smooth_subdivide_mesh(&round3).unwrap();
        assert_eq!(round4.faces.len(), 1536);

        let warn_rep = evaluate_smooth_subdivide_guard(&round4, 2, None);
        assert!(!warn_rep.blocked);
        assert_eq!(warn_rep.estimated_triangles, 49_152);
        assert_eq!(warn_rep.warnings.len(), 1);
        assert_eq!(warn_rep.warnings[0].severity, PolyGuardSeverity::Warning);

        let block_rep = evaluate_smooth_subdivide_guard(&round4, 3, None);
        assert!(block_rep.blocked);
        assert_eq!(block_rep.estimated_triangles, 196_608);
        let err = block_rep.into_result().unwrap_err();
        assert!(matches!(err, CoreError::PolycountGuardExceeded { .. }));
    }

    #[test]
    fn texture_bake_guard_warns_and_blocks_heavy_jobs() {
        let safe = evaluate_texture_bake_guard("mesh_bake_maps", 500, 256, 16, 2, None);
        assert!(!safe.blocked);
        assert!(safe.warnings.is_empty());

        let warn = evaluate_texture_bake_guard("mesh_bake_maps", 20_000, 2048, 8, 1, None);
        assert!(!warn.blocked);
        assert!(warn
            .warnings
            .iter()
            .any(|w| w.code == "polyguard_bake_high_poly"));
        assert!(warn
            .warnings
            .iter()
            .any(|w| w.code == "polyguard_bake_high_resolution"));

        let blocked_ray = evaluate_texture_bake_guard("mesh_bake_maps", 4_000, 4096, 64, 2, None);
        assert!(blocked_ray.blocked);
        assert!(blocked_ray
            .warnings
            .iter()
            .any(|w| w.code == "polyguard_bake_ray_budget_exceeded"));

        let blocked_tris = evaluate_texture_bake_guard("mesh_bake_maps", 80_000, 256, 8, 1, None);
        assert!(blocked_tris.blocked);
        assert!(blocked_tris
            .warnings
            .iter()
            .any(|w| w.code == "polyguard_bake_triangle_limit"));
    }

    #[test]
    fn voxel_remesh_guard_warns_and_blocks_excessive_grid_or_triangles() {
        let mut vol = VoxelVolume::new();
        for x in 0..4 {
            for y in 0..4 {
                for z in 0..4 {
                    vol.set(VoxelCoord::new(x, y, z), Some(PaletteIndex::DEFAULT_ACTIVE));
                }
            }
        }
        let params = VoxelRemeshParams {
            mode: VoxelRemeshMode::DualContouring,
            ..VoxelRemeshParams::default()
        };
        let safe = evaluate_voxel_remesh_guard(&vol, &params, None);
        assert!(!safe.blocked);
        assert_eq!(safe.estimated_triangles, 96 * 2);

        // Tight max_triangles override blocks cleanly before allocation.
        let blocked = evaluate_voxel_remesh_guard(&vol, &params, Some(100));
        assert!(blocked.blocked);
        assert!(blocked.into_result().is_err());

        // Sparse bounding box explosion (> 4M cells) blocks organic remesh.
        let mut huge_sparse = VoxelVolume::new();
        huge_sparse.set(VoxelCoord::new(0, 0, 0), Some(PaletteIndex::DEFAULT_ACTIVE));
        huge_sparse.set(
            VoxelCoord::new(200, 200, 200),
            Some(PaletteIndex::DEFAULT_ACTIVE),
        );
        let grid_blocked = evaluate_voxel_remesh_guard(&huge_sparse, &params, None);
        assert!(grid_blocked.blocked);
        assert!(grid_blocked
            .warnings
            .iter()
            .any(|w| w.code == "polyguard_voxel_grid_limit"));
    }

    #[test]
    fn bridge_remesh_guard_warns_on_high_resolution_and_respects_limit() {
        let a = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
        let b = create_primitive(PrimitiveKind::Cube, 1.0, PaletteIndex::DEFAULT_ACTIVE);
        let params = MeshBridgeParams {
            mode: MeshBridgeMode::VoxelRemesh,
            resolution: 56,
            ..MeshBridgeParams::default()
        };
        let rep = evaluate_bridge_remesh_guard(&a, Some(&b), &params, None);
        assert!(!rep.blocked);
        assert!(rep
            .warnings
            .iter()
            .any(|w| w.code == "polyguard_bridge_high_resolution"));
        assert!(rep
            .warnings
            .iter()
            .any(|w| w.code == "polyguard_bridge_high_poly"));

        let blocked = evaluate_bridge_remesh_guard(&a, Some(&b), &params, Some(5_000));
        assert!(blocked.blocked);
        assert!(blocked.into_result().is_err());
    }
}
