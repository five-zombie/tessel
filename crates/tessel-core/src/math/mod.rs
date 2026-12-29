//! Internal headless math, 2D/3D spatial metrics, terrain sampling, ray casting primitives (`M1`),
//! analytic surface deformations, SDF cutouts, knife-cut ribbon, raised relief & parametric blade
//! (`M2`), file-scoped causal graph, multi-hop traversal & dirty propagation (`M3`), non-linear
//! deformers, shell/solidify, natural curves, mean curvature, UV texel density, analytic 2-bone IK,
//! damped spring & 3-point studio light solver (`M4`), anatomical joint constraints, rational
//! locomotion gait & dynamic action physics (`M5`), and environment dynamics, Verlet rope/cloth,
//! facial micro-motion, Gerstner buoyancy, 3D Voronoi fracture & Blondel/socket modular snap (`M6`).
//!
//! Strictly Pure Rust (`glam`, `serde`, `thiserror`) with zero GPU, windowing, or async runtime
//! dependencies, organized by Single Responsibility Principle under `crates/tessel-core/src/math/`.

pub mod anatomy;
pub mod blade;
pub mod causal_graph;
pub mod curves_lookdev;
pub mod deform;
pub mod dynamics;
pub mod fracture_arch;
pub mod knife_cut;
pub mod locomotion;
pub mod nano;
pub mod procedural;
pub mod ray;
pub mod sdf_cutout;
pub mod spatial2d;
pub mod spatial3d;
pub mod spatial_geometry;
pub mod surface_deform;
pub mod surface_relief;
pub mod terrain;
pub mod transform;

#[cfg(test)]
mod tests;

pub use anatomy::{
    anatomical_joint_profiles, apply_anatomical_limits_to_rig, apply_soft_joint_limit,
    compute_avian_head_stabilization, compute_avian_wing_zfold, compute_clavicle_elevation_deg,
    compute_coupled_finger_dip_deg, compute_eye_vergence_and_eyelid, decompose_swing_twist,
    evaluate_center_of_mass_balance, match_anatomical_profile, AnatomicalJointProfile,
    AnatomySpecies, BalanceReport, EyeVergenceResult, JointAngularLimit, JointDofKind, MassPoint,
    SoftLimitResult, SwingTwistDecomposition, DEFAULT_SOFT_LIMIT_FRACTION,
};
pub use blade::{
    eval_blade_half_thickness, eval_blade_profile_u, generate_blade_mesh, BladeFullerParams,
    BladeGrindKind, BladeParams, BladeSerrationParams, BladeTipKind,
};
pub use causal_graph::{
    command_affected_entities, extract_command_lineage, extract_command_lineage_for_entities,
    CausalEdge, CausalEntityId, CausalGraph, CausalLineageEntry, CausalRelation, CausalTraceNode,
    CausalTraceResult, DirtyPropagationReport, TraceVia, TraversalDirection, MAX_CAUSAL_HOPS,
};
pub use curves_lookdev::{
    analyze_mesh_uv_texel_density, compute_mesh_mean_curvature,
    generate_curve_tube_mesh_from_points, generate_phyllotaxis_points, sample_catenary_curve,
    sample_helix_curve, solve_analytic_two_bone_ik, solve_catenary_parameter_a,
    solve_three_point_studio_lights, step_damped_spring_1d, step_damped_spring_3d,
    AnalyticTwoBoneIkResult, CatenaryParams, DampedSpringParams, DampedSpringState1D,
    DampedSpringState3D, FaceUvQuality, HelixParams, MeshCurvatureReport, MeshUvTexelReport,
    PhyllotaxisParams, PhyllotaxisPoint, PhyllotaxisSurface, SolvedStudioLight,
    ThreePointLightPreset, ThreePointLightingSolution, VertexCurvatureSample, GOLDEN_ANGLE_DEG,
    GOLDEN_ANGLE_RAD, MAX_MATH_CURVE_SAMPLES,
};
pub use deform::{
    compute_angle_weighted_miter_offsets, deform_mesh_bend, deform_mesh_ffd, deform_mesh_taper,
    deform_mesh_twist, deform_point_bend, deform_point_taper, deform_point_twist, eval_bernstein,
    solidify_mesh_shell, BendDeformParams, DeformAxis, FfdLattice3D, ShellSolidifyParams,
    ShellSolidifyResult, TaperDeformParams, TwistDeformParams, MAX_FFD_AXIS_POINTS,
    MIN_FFD_AXIS_POINTS,
};
pub use dynamics::{
    apply_foliage_sway_to_mesh, bake_rope_frames_to_bone_chain, build_rope_swept_tube_mesh,
    capstan_holding_tension, eval_foliage_sway_offset, evaluate_archimedes_buoyancy,
    evaluate_facial_micro_motion, resolve_point_capsule_collision,
    resolve_point_cylinder_collision, sample_gerstner_wave, sample_gerstner_wave_at_world_xz,
    step_verlet_cloth_grid, step_verlet_rope, BuoyancyBodyParams, BuoyancyStepResult,
    CapsuleCollider, CylinderCollider, FacialMicroMotionParams, FacialRigSample, FoliageWindParams,
    GerstnerWaveComponent, VerletClothGridParams, VerletClothGridState, VerletRopeParams,
    VerletRopeState, VisemeKind, WaterSurfaceSample, MAX_ROPE_PARTICLES, MIN_ROPE_PARTICLES,
};
pub use fracture_arch::{
    compute_socket_snap_transform, fracture_mesh_voronoi, generate_blondel_stair_mesh,
    solve_blondel_stairs, BlondelStairParams, BlondelStairSpec, ModularSocket, SocketSnapResult,
    VoronoiCellShard, VoronoiFractureParams, VoronoiFractureResult, MAX_VORONOI_SHARDS,
    MIN_VORONOI_SHARDS,
};
pub use knife_cut::{
    eval_groove_displacement, eval_tapered_groove_depth, generate_knife_cut_mesh,
    polyline_closest_point_2d, resolve_knife_half_width, sdf_knife_groove_wedge, GrooveProfileKind,
    KnifeCutParams, KnifeCutResult, PolylineGrooveSample, MAX_KNIFE_CUT_POINTS, MAX_MITER_LIMIT,
};
pub use locomotion::{
    advance_distance_driven_phase, bake_dynamic_action_clip, bake_rational_gait_clip,
    classify_gait_by_froude, classify_parkour_obstacle, compute_banking_lean_rad,
    compute_froude_number, eval_locomotion_arm_swing_rad, eval_swing_foot_arc_height,
    evaluate_gait_frame, evaluate_kinetic_strike_chain, evaluate_landing_roll,
    evaluate_power_slide, evaluate_side_hop, rational_duty_factor, rational_stride_length_m,
    sample_jump_pose, solve_jump_ballistics, DynamicActionBakeKind, GaitMode, GaitPoseFrame,
    JumpBallisticsParams, JumpPhase, JumpPoseSample, JumpTrajectoryReport, KineticChainParams,
    KineticChainSample, LandingRollReport, LimbPhaseSample, ObstacleActionKind, PowerSlideParams,
    PowerSlideSample, SideHopParams, SideHopSample, StrikePhase, SurfaceFrictionPreset,
};
pub use nano::{
    default_one_f32, default_true, ensure_finite_f32, ensure_finite_mat4, ensure_finite_quat,
    ensure_finite_vec2, ensure_finite_vec3, inverse_lerp, lerp_f32, linear_to_srgb_channel,
    remap_range, safe_clamp, smootherstep, smoothstep, snap_angle_deg, snap_to_grid_f32,
    snap_to_grid_vec3, srgb_to_linear_channel, wrap_angle_deg, wrap_angle_rad, PivotAnchor,
    DET_EPSILON, MATH_EPSILON, MIN_SCALE, RAY_EPSILON,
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
    ray_aabb_distance, ray_aabb_entry, ray_capsule, ray_obb, ray_plane, ray_sphere,
    ray_triangle_moller_trumbore, sample_sky_visibility, Ray2, Ray3, RayHit2, RayHit3,
    RayPrimitive, VoxelDdaHit,
};
pub use sdf_cutout::{
    cylinder_fraction_opening_width, distance_to_polyline_3d, eval_sdf_cutout,
    generate_sdf_cutout_mesh, sdf_box, sdf_capped_cylinder, sdf_smooth_union, sdf_sphere,
    sdf_spline_swept_variable_radius, sdf_subtract_hard, sdf_subtract_smooth,
    sphere_fraction_opening_radius, CutoutFaceAxis, OrganicCutoutBase, SdfCutoutKind,
    SdfCutoutParams, SdfCutoutResult, MAX_SDF_LOCAL_AXIS_RES, MAX_SDF_LOCAL_CELLS,
};
pub use spatial2d::{
    closest_point_on_segment_2d, convex_hull_2d, distance_to_polygon_2d, distance_to_segment_2d,
    pack_footprints_2d, point_in_polygon_2d, poisson_disk_2d, polygon_area_2d,
    polygon_signed_area_2d, polygons_intersect_2d, segments_intersect_2d, Aabb2, Circle2,
};
pub use spatial3d::{
    aabb_clearance_and_penetration, aabbs_overlap, compute_auto_frame_camera,
    compute_grounded_snap_delta_y, density_2d, density_3d, distance_3d, distance_squared_3d,
    distance_xz, footprint_coverage_ratio_xz, local_neighborhood_density_2d,
    local_neighborhood_density_3d, manhattan_2d, manhattan_3d, nearest_neighbor_index_2d,
    obb_clearance_and_penetration, poisson_min_spacing_from_density_2d, poly_density,
    screen_projected_coverage, select_lod_by_coverage, signed_mesh_volume_and_com,
    transform_aabb_finite, voxel_occupancy_ratio, Aabb3, AutoFrameCamera, BoundingSphere,
    ClearanceReport, Frustum3, MeshVolumeReport, NearestNeighborReport, Obb3,
    SpatialDistributionClass, SpatialHashGrid3D,
};
pub use spatial_geometry::{
    check_mesh_collision, check_obb_collision, closest_point_on_triangle_detailed,
    closest_points_segments_3d, closest_points_triangles_3d, compute_align_angle_rotation,
    compute_collision_resolution, compute_match_plane_rotation, compute_pca_mesh,
    compute_pca_points, fit_tight_obb_mesh, fit_tight_obb_points, measure_angle_segments,
    measure_angle_three_points, measure_angle_vectors, measure_dihedral_angle,
    measure_mesh_distance, measure_mesh_faces_dihedral, measure_mesh_geometry,
    measure_obb_pair_corners_and_edges, measure_point_to_mesh_distance, measure_poly_mesh_geometry,
    measure_relative_orientation, obb_corners, obb_edges, obb_overlap_volume, point_in_closed_mesh,
    sweep_mesh_collision, sweep_mesh_collision_with_options, triangle_triangle_intersection_3d,
    winding_number_mesh, AngleReport, CollisionContact, CollisionMode, CollisionReport,
    CollisionResolutionReport, DihedralAngleReport, GeometryMetricsReport, MeshDistanceReport,
    ObbCornerPairDistance, ObbEdge, ObbEdgePairDistance, ObbPairMeasurements, PcaBasis3D,
    PointMeshDistanceReport, RelativeOrientationReport, SpatialMesh, SpatialRelation,
    SpatialTriangle, SupportPolygonReport, SweepCollisionReport, SweepMotion, SweepOptions,
    TightObbReport, TriangleClosestPoint, TriangleFeature, TriangleIntersection3D,
    TrianglePairClosest, OBB_EDGE_INDICES,
};
pub use surface_deform::{
    bevel_cube_normal, bevel_cube_normal_with_k, bevel_cube_point, beveled_cube_triangle_count,
    beveled_cube_triangle_count_for_params, eval_quad_sphere_point, generate_beveled_cube_mesh,
    generate_half_cylinder_mesh, generate_quad_sphere_mesh, half_cylinder_analytic_normal,
    half_cylinder_cube_point, quad_sphere_triangle_count, spherify_cube_point, BeveledCubeParams,
    HalfCylinderParams, HalfCylinderRegion, QuadSphereParams, MAX_BEVEL_EDGE_SEGMENTS,
    MAX_SUPERELLIPSE_K, MAX_SURFACE_DEFORM_SUBDIVISIONS, MIN_SUPERELLIPSE_K,
};
pub use surface_relief::{
    apply_curve_emboss_to_mesh, apply_height_emboss_to_mesh, closest_point_on_mesh,
    crawl_surface_branches, eval_vein_profile, evaluate_slope_lump_mask,
    generate_creeping_roots_mesh, generate_surface_veins_mesh, generate_weld_seam_mesh,
    murrays_law_child_radii, ridged_vein_noise_3d, scatter_surface_rivets_poisson,
    sdf_root_smooth_union, CreepingRootParams, SurfaceAttachment, SurfaceCrawlPoint,
    SurfaceReliefBranch, SurfaceReliefResult, VeinProfileKind, WeldSeamParams, MAX_CRAWL_STEPS,
    MAX_RELIEF_BRANCH_DEPTH,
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
