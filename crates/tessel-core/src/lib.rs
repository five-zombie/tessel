pub mod character;
pub mod command;
pub mod error;
pub mod mesh;
pub mod palette;
pub mod pixel;
pub mod scene;
pub mod voxel;

pub use character::{
    apply_foot_roll, apply_stick_gizmo_pose, assign_bone_grid_mask, bake_cloth_grid_animation,
    bake_spring_bones, bone_longitudinal_axis, create_bone_grid, evaluate_rig_constraints,
    find_mirror_bone, mirror_rig_pose, prune_and_normalize_weights, retarget_clip_from_mixamo,
    safe_decompose_trs, safe_matrix_rotation, safe_quat_normalize, snap_angle_deg, solve_chain_ik,
    solve_chain_ik_with_pole, solve_for_rig, solve_two_bone_ik, swap_rig_pose_lr, AnimationClip,
    AnimationEventKey, AutoSkinSolver, Bone, BoneChannel, BoneColliderMeta, BoneConstraint,
    BoneGridResult, BoneGridSpec, BoneGroup, BoneId, CharacterRig, ClipGroundingRequest, ClipLayer,
    ClipLayerBlendMode, ClothWindParams, ContactChain, GroundingOptions, Keyframe,
    KeyframeInterpolation, MorphWeightKey, MorphWeightTrack, NodeTransformTrack, ParentSwitchKey,
    ParentSwitchTrack, RigSocket, SampledBonePose, SkinBinding, SkinnedBoundsCache, StickGizmoMode,
    StickGizmoParams, StickGizmoSettings, SurfaceHit, SurfaceSource, SurfaceTarget,
    VertexSkinWeights, VisibilityKey, VisibilityTrack, MIXAMO_TO_TESSEL_MAP,
};
pub use command::{
    compute_scene_diff, estimate_command_bytes, estimate_mesh_bytes, estimate_scene_state_bytes,
    estimate_undo_delta_bytes, ChangeId, CheckpointMeta, Command, DeltaJournal, DiffNodeSummary,
    GlobalChangeNode, HistoryStack, LocalTurnRecord, ModifiedNodeDiff, NodeDiffMeta, PropertyPatch,
    SceneChangeLog, SceneCheckpoint, SceneDiffReport, SceneDiffSnapshot, TesselChangeBudget,
    TesselChangeHistory, TesselChangePageResult, TesselChangeTarget, UndoDelta,
    DEFAULT_EXECUTION_DEADLINE_MS, DEFAULT_MAX_HISTORY_BYTES, DEFAULT_TESSEL_CHANGE_MAX_TARGETS,
    HARD_MAX_TESSEL_CHANGE_TARGETS, MAX_CHECKPOINTS, MAX_CHECKPOINT_NAME_LEN, MAX_DIFF_SNAPSHOTS,
    MAX_GPU_REBUILD_REFS_PER_FRAME,
};
pub use error::CoreError;
pub use mesh::{
    apply_primitive_anchor, apply_sculpt_stroke, array_linear_mesh, array_radial_mesh,
    bake_mesh_array_copies, bake_mesh_maps, bake_vertex_animation_texture, blend_rgba_over,
    boolean_meshes, boolean_meshes_local, box_atlas_uv, bridge_meshes,
    build_ribbon_visibility_track, canonical_edge, cleanup_mesh, composite_paint_layers,
    compute_linear_array_transforms, compute_radial_array_transforms,
    compute_relative_instance_transforms, compute_smooth_outline_normals, create_billboard_mesh,
    dilate_rgba_texture, displace_mesh_noise, evaluate_modifier_stack, evaluate_paint_falloff,
    expand_faces_mirror_x, extract_rgba_silhouette_and_palette, extrude_faces_with_mirror_x,
    find_mirror_x_face, find_mirror_x_vertex, generate_pattern_texture, generate_ribbon_mesh,
    generate_smart_material_texture, inset_faces_with_mirror_x, loop_cut_mesh, mirror_x_vec,
    move_mesh_vertices_proportional, move_mesh_vertices_symmetric, normalize_imported_mesh,
    normalize_texel_density, pack_orm_texture, paint_mesh_gradient, paint_mesh_spot_3d,
    parse_facing_direction, perlin_noise_3d, preflight_check_scene, sample_trajectory_points,
    sample_vat_position, select_faces_by_filter, select_vertices_by_filter, simplex_noise_3d,
    symmetry_tolerance, unwrap_with_uv_seams, validate_mesh_topology, voxel_to_lowpoly_with_params,
    with_mesh_tex_decode_budget, AlphaMode, BakeMapKind, BakeParams, BakedMaps, BillboardMode,
    BillboardParams, BillboardStyle, BillboardTexturePreset, CollisionHull, CsgBooleanResult,
    CsgOperation, DisplaceDirection, DisplaceNoiseKind, DisplaceNoiseParams, Face, FaceId,
    GradientBlendMode, ImageSilhouettePalette, LinearArrayParams, LoopCutParams, LoopCutResult,
    LoopCutTarget, LowPolyMesh, MeshBridgeMode, MeshBridgeParams, MeshBridgeResult, MeshBvh,
    MeshBvhTriangle, MeshImportNormalizeOptions, MeshMaterial, MeshModifier, MeshNormalizeReport,
    MeshPaintLayer, MeshSpatialFilter, MeshTexture, MorphTarget, NprTextureSlot,
    PaintGradientParams, PaintSpot3DParams, PatternFillOutput, PatternFillParams,
    PbrMaterialPreset, PreflightIssue, PreflightReport, PreflightSeverity, PrimitiveAnchor,
    PrimitiveKind, ProceduralPatternKind, ProportionalFalloff, ProxyCage, RadialArrayParams,
    RibbonParams, SculptBrushKind, SculptFalloff, SculptStrokeParams, SmartMaterialNoiseKind,
    SmartMaterialOutput, SmartMaterialParams, TerrainParams, TexelDensityReport, TopologyReport,
    TriVertex, TriangulatedMesh, VatBakeParams, VatBakeResult, VatMetadata, VertexId,
    VoxelRemeshMode, VoxelRemeshParams, DEFAULT_BILLBOARD_TEX_SIZE, DEFAULT_MESH_TEX_SIZE,
    DEFAULT_SPATIAL_NORMAL_MIN_DOT, MAX_ARRAY_COUNT, MAX_BILLBOARD_TEX_SIZE,
    MAX_BRIDGE_REMESH_RESOLUTION, MAX_BRIDGE_SEGMENTS, MAX_BRIDGE_SMOOTH_ITERATIONS,
    MAX_CSG_INPUT_TRIANGLES, MAX_CSG_OUTPUT_TRIANGLES, MAX_LOOP_CUTS, MAX_MESH_TEX_SIZE,
    MAX_ORGANIC_REMESH_GRID_CELLS, MAX_VOXEL_REMESH_SMOOTH_ITERATIONS, MIN_BILLBOARD_TEX_SIZE,
    MIN_BRIDGE_REMESH_RESOLUTION,
};
pub use palette::{Palette, PaletteEntry, PaletteIndex, Rgba8};
pub use pixel::{
    FrameIndex, LayerId, OnionSkinSettings, PixelCanvas, PixelCoord, PixelDirtyQuery, PixelEdit,
    PixelFrame, PixelLayer, PixelRect, PixelTileSnapshot, PixelTool, Symmetry2D,
    MAX_PIXEL_CANVAS_DIM, PIXEL_TILE_SIZE,
};
pub use scene::{
    apply_virtual_studio_stage, check_scene_overlaps, compute_align_to_node_transform,
    compute_ground_node_transform, compute_ground_node_transform_cached,
    compute_near_mid_shadow_bounds, compute_snap_to_surface_transform, decal_node_world_matrix,
    evaluate_unified_culling, extract_virtual_studio_group, generate_scatter_transforms,
    is_aabb_occluded_by_box, is_ancestor_or_self, is_decal_node_effectively_visible,
    is_light_node_effectively_visible, is_node_effectively_visible,
    light_direction_from_world_matrix, light_node_world_matrix, merge_virtual_studio_into_main,
    node_world_bounds_with_override, point_to_aabb_distance, quat_from_decal_normal,
    quat_from_light_direction, raycast_scene, remap_prefab_node_palette,
    scene_visible_world_bounds, select_active_scene_decals, select_active_scene_lights,
    spawn_walkthrough_character, step_walkthrough_character, validate_node_name,
    world_delta_to_local_translation, ActiveSceneDecal, ActiveSceneLight, AlignSide, AppMode,
    BatchingMode, BvhColliderCandidate, CameraBookmark, CollisionProfile, CullReason,
    CullingCameraInput, CullingFrameResult, CullingStats, DecalBlendMode, DecalNode, DecalPreset,
    EnvironmentSettings, FrustumPlanes, GroupCullDecision, GroupPath, GroupTypeFile,
    LightingSettings, LookDevPreset, NodeId, NodeKind, NodeMaterialOverride, NprLookParams,
    OccluderRole, PostProcessSettings, PrefabSubtreeNode, ReferenceImagePlane, RenderRefEntry,
    ScatterParams, ScatterRegion, ScatterResult, SceneLight, SceneLightKind, SceneNode,
    SceneOverlapPair, SceneRayHit, SceneRaycastCache, SceneState, SkyPreset, StudioRenderConfig,
    SumieSettings, Transform, TwoLevelBvh, ViewRangeRing, ViewRendererHelper, ViewRendererState,
    ViewportBackgroundMode, ViewportShadingMode, VirtualStudioExtraction, VirtualStudioOrigin,
    VirtualStudioStage, WalkthroughCharacterConfig, WalkthroughCharacterState, WalkthroughInput,
    WorldMatrixTable, DEFAULT_CHARACTER_HEIGHT_M, DEFAULT_CHARACTER_RADIUS_M, DEFAULT_GRAVITY_MPS2,
    DEFAULT_JUMP_VELOCITY_MPS, DEFAULT_MAX_SLOPE_DEG, DEFAULT_SPRINT_MULTIPLIER,
    DEFAULT_STEP_UP_HEIGHT_M, DEFAULT_WALK_SPEED_MPS, MAX_ACTIVE_SCENE_DECALS,
    MAX_ACTIVE_SCENE_LIGHTS, MAX_DECAL_TEXTURE_ID_LEN, MAX_GROUP_PATH_DEPTH, MAX_GROUP_PATH_LEN,
    MAX_NODE_HIERARCHY_DEPTH, MAX_NODE_NAME_LEN, MAX_SCATTER_COUNT, MAX_SCENE_DECAL_NODES,
    MAX_SCENE_LIGHT_NODES, SINGLE_ASSET_GROUP_PATH, STUDIO_GROUPS_PREFIX,
};
pub use voxel::{
    greedy_mesh_chunk_split, greedy_mesh_volume, greedy_mesh_volume_split, ChunkCoord,
    SplitVoxelMeshOutput, Symmetry3D, VoxelChunk, VoxelCoord, VoxelEdit, VoxelHit, VoxelMeshOutput,
    VoxelTool, VoxelVertex, VoxelVolume,
};
