pub(crate) mod arena;
pub mod background_pass;
pub mod camera;
pub mod decal_pass;
pub mod dynamic_visuals;
pub mod error;
pub mod grid_pass;
pub mod human_clay;
pub mod image_encode;
pub mod mesh_pass;
pub(crate) mod mipmap;
pub mod overlay_pass;
pub mod pixel_pass;
pub mod post_process_pass;
pub mod reference_plane;
pub mod reflection_pass;
pub(crate) mod shaders;
pub mod shadow_pass;
pub(crate) mod skinning;
pub mod ssao_pass;
pub(crate) mod static_batch;
pub mod vertex;
pub mod viewport;
pub mod voxel_character;

pub use arena::{recommended_device_features, DrawIndexedIndirectArgs};
pub use camera::{
    closest_point_on_axis, gizmo_world_axis_len, intersect_ray_plane, pick_move_gizmo,
    CameraFramingReport, CameraPreset, GizmoAxis, OrbitCamera, PanAxisLock, PanBounds,
    TransformGizmoMode, DEFAULT_PAN_BOUND_EXTENT, GIZMO_PLANE_MAX, GIZMO_PLANE_MIN,
    MAX_CAMERA_DISTANCE, MIN_CAMERA_DISTANCE,
};
pub use dynamic_visuals::{
    apply_foliage_wind_to_gpu_vertices, build_dynamic_rope_gpu_vertices,
    build_gerstner_water_patch_gpu_vertices, recompute_dynamic_gpu_normals, DynamicGpuMeshBuffer,
};
pub use error::RenderError;
pub use human_clay::WalkthroughHelperVisual;
pub use image_encode::{
    compose_rgba_grid_2x2, compose_rgba_grid_2x2_labeled, encode_rgba_image, resize_rgba_image,
    ImageOutputFormat,
};
pub use overlay_pass::{
    gizmo_world_origin_for_node, CharacterViewportOverlay, PlacementGhost, PolyFaceHandleOverlay,
    WalkthroughCapsuleOverlay, GIZMO_AXIS_LEN,
};
pub use pixel_pass::PixelCamera2D;
pub use reference_plane::{
    build_reference_plane_quad, load_reference_image_rgba, DecodedReferenceImage,
    RefPlaneLoadError, ReferencePlanePass, ReferencePlaneVertex, MAX_REF_PLANES,
    MAX_REF_PLANE_BYTES, MAX_REF_PLANE_DIM,
};
pub use reflection_pass::{
    compute_arbitrary_planar_reflection_matrix, compute_planar_reflection_matrix,
};
pub use vertex::{
    CameraUniform, ClayUniform, GpuModelMatrix, InstanceRaw, StructuralVertex, StudioVertex3D,
};
pub use viewport::{SyncBudgetReport, ViewportRenderOptions, ViewportRenderer};
