pub mod animation;
pub mod bvh;
pub mod character_physics;
pub mod culling;
mod decal;
mod light;
pub mod lut3d;
pub mod nano;
pub mod scatter;
pub mod scenario;
pub mod sequencer;
pub mod spatial;
pub mod spatial_geometry;
mod state;
pub mod studio;
pub mod studio_doctor;
pub mod studio_hierarchy;
pub mod transform_cache;
pub mod virtual_studio;

pub use animation::{CameraKeyframe, CameraTrack, SceneAnimationState, SceneClip};
pub use bvh::{BvhColliderCandidate, TwoLevelBvh};
pub use character_physics::{
    probe_headroom_clearance, run_walkthrough_path, simulate_walkthrough_move,
    spawn_walkthrough_character, step_walkthrough_character, WalkthroughCharacterConfig,
    WalkthroughCharacterState, WalkthroughInput, WalkthroughMoveReport, WalkthroughPathReport,
    WalkthroughPathSegmentReport, DEFAULT_CHARACTER_HEIGHT_M, DEFAULT_CHARACTER_RADIUS_M,
    DEFAULT_GRAVITY_MPS2, DEFAULT_HEADROOM_PROBE_DISTANCE_M, DEFAULT_HUMAN_EYE_HEIGHT_M,
    DEFAULT_JUMP_VELOCITY_MPS, DEFAULT_MAX_SLOPE_DEG, DEFAULT_SPRINT_MULTIPLIER,
    DEFAULT_STEP_UP_HEIGHT_M, DEFAULT_VOID_DROP_THRESHOLD_M, DEFAULT_WALK_SPEED_MPS,
};
pub use culling::{
    compute_cascade_shadow_bounds, compute_near_mid_shadow_bounds, evaluate_unified_culling,
    is_aabb_occluded_by_box, point_to_aabb_distance, CullReason, CullingCameraInput,
    CullingFrameResult, CullingStats, FrustumPlanes, GroupCullDecision, SoftwareHiZBuffer,
    ViewRangeRing,
};
pub use decal::{
    decal_node_world_matrix, is_decal_node_effectively_visible, quat_from_decal_normal,
    select_active_scene_decals, ActiveSceneDecal, DecalBlendMode, DecalNode, DecalPreset,
    MAX_ACTIVE_SCENE_DECALS, MAX_DECAL_TEXTURE_ID_LEN, MAX_SCENE_DECAL_NODES,
};
pub use light::{
    is_light_node_effectively_visible, light_direction_from_world_matrix, light_node_world_matrix,
    quat_from_light_direction, select_active_scene_lights, ActiveSceneLight, SceneLight,
    SceneLightKind, MAX_ACTIVE_SCENE_LIGHTS, MAX_SCENE_LIGHT_NODES,
};
pub use lut3d::{ColorGradingLut3D, MAX_LUT_3D_SIZE, MIN_LUT_3D_SIZE};
pub use nano::{AppMode, NodeId, NodeKind, Transform};
pub use scatter::{
    generate_scatter_transforms, ScatterParams, ScatterRegion, ScatterResult, MAX_SCATTER_COUNT,
};
pub use scenario::{StudioScenario, StudioScenarioState, MAX_STUDIO_SCENARIOS};
pub use sequencer::{
    validate_rig_id, validate_sequencer_track_id, MasterSequencerState, MasterSequencerTarget,
    MasterSequencerTrack, ScopedRig, MAX_SCOPED_RIGS, MAX_SEQUENCER_TRACKS,
};
pub use spatial::{
    check_scene_overlaps, compute_align_to_node_transform, compute_ground_node_transform,
    compute_ground_node_transform_cached, compute_snap_to_surface_transform,
    detect_coplanar_z_fighting_pair, is_ancestor_or_self, is_node_effectively_visible,
    node_world_bounds_with_override, raycast_scene, scene_visible_world_bounds,
    world_delta_to_local_translation, AlignSide, CoplanarZFightingHit, SceneOverlapPair,
    SceneRayHit, SceneRaycastCache,
};
pub use spatial_geometry::{
    area_weighted_node_face_normal, build_node_spatial_mesh, check_nodes_collision,
    check_scene_collisions, compute_align_angle_transform, compute_resolve_collision_transforms,
    node_world_origin, node_world_rotation, sweep_node_against_scene, swept_aabb_conservative,
    CollisionMoveTarget, NodeTransformResolution, SceneCollisionResolution, SceneSweepResult,
};
pub use state::{
    remap_prefab_node_palette, validate_node_name, CameraBookmark, EnvironmentSettings,
    LightingSettings, LookDevPreset, NodeMaterialOverride, NprLookParams, PostProcessSettings,
    PrefabSubtreeNode, ReferenceImagePlane, SceneNode, SceneState, SkyPreset, SumieSettings,
    ViewportBackgroundMode, ViewportShadingMode, MAX_NODE_HIERARCHY_DEPTH, MAX_NODE_NAME_LEN,
    MAX_REFERENCE_IMAGE_PLANES,
};
pub use studio::{
    default_type_file_for_mode, validate_group_type_file_transition, validate_type_file_for_mode,
    BatchingMode, CollisionProfile, GroupLoadState, GroupPath, GroupTypeFile, LinkedModuleOverride,
    LinkedModuleRef, OccluderRole, PolyTierProfile, RenderRefEntry, SectionPlaneState,
    StudioRenderConfig, TierCapabilityMatrix, TierCapabilitySpec, ViewRendererHelper,
    ViewRendererState, MAX_GROUP_PATH_DEPTH, MAX_GROUP_PATH_LEN, SINGLE_ASSET_GROUP_PATH,
    STUDIO_GROUPS_PREFIX,
};
pub use studio_doctor::{
    diagnose_studio_scene, repair_studio_scene, StudioDoctorIssue, StudioDoctorIssueKind,
    StudioDoctorRepair, StudioDoctorReport, StudioDoctorSeverity,
};
pub use studio_hierarchy::{
    allocate_unique_sibling_name, collect_node_subtree_ids, is_node_studio_child_group_root,
    is_node_studio_main_group_root, next_unique_studio_group_path,
    resolve_studio_child_group_for_node, resolve_studio_main_group_for_node,
    valid_studio_parent_candidates, validate_studio_hierarchy, validate_studio_reparent,
    validate_studio_unique_sibling_names, wrap_nodes_into_studio_main_child,
    wrap_scene_into_studio_main_child,
};
pub use transform_cache::WorldMatrixTable;
pub use virtual_studio::{
    apply_virtual_studio_stage, extract_virtual_studio_group, merge_virtual_studio_into_main,
    VirtualStudioExtraction, VirtualStudioOrigin, VirtualStudioStage,
};
