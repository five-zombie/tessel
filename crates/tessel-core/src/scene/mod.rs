pub mod bvh;
pub mod culling;
mod light;
mod nano;
pub mod spatial;
mod state;
pub mod studio;
pub mod transform_cache;

pub use bvh::{BvhColliderCandidate, TwoLevelBvh};
pub use culling::{
    compute_near_mid_shadow_bounds, evaluate_unified_culling, is_aabb_occluded_by_box,
    point_to_aabb_distance, CullReason, CullingCameraInput, CullingFrameResult, CullingStats,
    FrustumPlanes, GroupCullDecision, ViewRangeRing,
};
pub use light::{
    is_light_node_effectively_visible, light_direction_from_world_matrix, light_node_world_matrix,
    quat_from_light_direction, select_active_scene_lights, ActiveSceneLight, SceneLight,
    SceneLightKind, MAX_ACTIVE_SCENE_LIGHTS, MAX_SCENE_LIGHT_NODES,
};
pub use nano::{AppMode, NodeId, NodeKind, Transform};
pub use spatial::{
    check_scene_overlaps, compute_align_to_node_transform, compute_ground_node_transform,
    compute_ground_node_transform_cached, compute_snap_to_surface_transform, is_ancestor_or_self,
    is_node_effectively_visible, node_world_bounds_with_override, raycast_scene,
    scene_visible_world_bounds, world_delta_to_local_translation, AlignSide, SceneOverlapPair,
    SceneRayHit, SceneRaycastCache,
};
pub use state::{
    remap_prefab_node_palette, validate_node_name, CameraBookmark, EnvironmentSettings,
    LightingSettings, LookDevPreset, NodeMaterialOverride, NprLookParams, PostProcessSettings,
    PrefabSubtreeNode, ReferenceImagePlane, SceneNode, SceneState, SkyPreset, SumieSettings,
    ViewportBackgroundMode, ViewportShadingMode, MAX_NODE_HIERARCHY_DEPTH, MAX_NODE_NAME_LEN,
};
pub use studio::{
    BatchingMode, CollisionProfile, GroupPath, GroupTypeFile, OccluderRole, RenderRefEntry,
    StudioRenderConfig, ViewRendererHelper, ViewRendererState, MAX_GROUP_PATH_DEPTH,
    MAX_GROUP_PATH_LEN, SINGLE_ASSET_GROUP_PATH, STUDIO_GROUPS_PREFIX,
};
pub use transform_cache::WorldMatrixTable;
