//! Internal headless math, 2D/3D spatial metrics, terrain sampling, and ray casting primitives (`M1`).
//!
//! Strictly Pure Rust (`glam`, `serde`, `thiserror`) with zero GPU, windowing, or async runtime
//! dependencies, organized by Single Responsibility Principle (`nano` → `transform` / `procedural` /
//! `spatial2d` / `spatial3d` / `terrain` / `ray`).

pub mod nano;
pub mod procedural;
pub mod ray;
pub mod spatial2d;
pub mod spatial3d;
pub mod terrain;
pub mod transform;

#[cfg(test)]
mod tests;

pub use nano::{
    ensure_finite_f32, ensure_finite_mat4, ensure_finite_quat, ensure_finite_vec2,
    ensure_finite_vec3, inverse_lerp, lerp_f32, remap_range, safe_clamp, smootherstep, smoothstep,
    snap_angle_deg, snap_to_grid_f32, snap_to_grid_vec3, wrap_angle_deg, wrap_angle_rad,
    PivotAnchor, DET_EPSILON, MATH_EPSILON, MIN_SCALE, RAY_EPSILON,
};
pub use procedural::{
    ease, eval_catmull_rom, eval_cubic_bezier, eval_cubic_bezier_tangent, eval_quadratic_bezier,
    eval_quadratic_bezier_tangent, fbm_2d, fbm_3d, hash_2d, hash_3d, sample_catmull_rom_chain,
    simplex_noise_2d, simplex_noise_3d, value_noise_2d, value_noise_3d, worley_noise_2d,
    worley_noise_3d, EasingKind, FbmParams, NoiseKind, SeededRng, WorleyMetric, WorleySample,
};
pub use ray::{
    bresenham_2d, cast_ray_primitives_any, cast_ray_primitives_multi, cast_ray_primitives_nearest,
    dda_2d_traverse, dda_3d_voxel_traverse, line_of_sight_clear, ray2_aabb, ray2_circle, ray_aabb,
    ray_capsule, ray_obb, ray_plane, ray_sphere, ray_triangle_moller_trumbore,
    sample_sky_visibility, Ray2, Ray3, RayHit2, RayHit3, RayPrimitive, VoxelDdaHit,
};
pub use spatial2d::{
    closest_point_on_segment_2d, convex_hull_2d, distance_to_polygon_2d, distance_to_segment_2d,
    pack_footprints_2d, point_in_polygon_2d, poisson_disk_2d, polygon_area_2d,
    polygon_signed_area_2d, polygons_intersect_2d, segments_intersect_2d, Aabb2, Circle2,
};
pub use spatial3d::{
    aabb_clearance_and_penetration, compute_auto_frame_camera, compute_grounded_snap_delta_y,
    density_2d, density_3d, distance_3d, distance_squared_3d, distance_xz,
    footprint_coverage_ratio_xz, local_neighborhood_density_2d, local_neighborhood_density_3d,
    manhattan_2d, manhattan_3d, nearest_neighbor_index_2d, obb_clearance_and_penetration,
    poisson_min_spacing_from_density_2d, poly_density, screen_projected_coverage,
    select_lod_by_coverage, signed_mesh_volume_and_com, voxel_occupancy_ratio, Aabb3,
    AutoFrameCamera, BoundingSphere, ClearanceReport, Frustum3, MeshVolumeReport,
    NearestNeighborReport, Obb3, SpatialDistributionClass, SpatialHashGrid3D,
};
pub use terrain::{
    classify_height_band, TerrainBrushKind, TerrainGrid, TerrainHeightBand, TerrainHeightBands,
    TerrainSurfaceSample, WalkabilityResult,
};
pub use transform::{
    euler_deg_to_quat, local_to_world_dir, local_to_world_point, look_at_quat,
    parent_local_to_world_matrix, pivot_point_for_bounds, quat_from_direction,
    quat_from_neg_z_direction, quat_nlerp_safe, quat_slerp_safe, quat_to_euler_deg,
    recenter_points_by_pivot, safe_normal_matrix, safe_quat_normalize, transform_normal_safe,
    world_to_local_dir, world_to_local_point, world_to_parent_local_matrix,
};
