use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use tessel_core::{
    ChunkCoord, ColorGradingLut3D, CullingStats, NodeId, SceneState, ViewportShadingMode,
    VoxelCoord, MAX_GPU_REBUILD_REFS_PER_FRAME,
};

use crate::background_pass::BackgroundPass;
use crate::camera::{GizmoAxis, OrbitCamera, TransformGizmoMode};
use crate::decal_pass::DecalPass;
use crate::dynamic_visuals::{
    apply_foliage_wind_to_gpu_vertices, build_dynamic_rope_gpu_vertices,
    build_gerstner_water_patch_gpu_vertices, recompute_dynamic_gpu_normals, DynamicGpuMeshBuffer,
};
use crate::grid_pass::GridPass;
use crate::mesh_pass::MeshPass;
use crate::overlay_pass::{
    CharacterViewportOverlay, OverlayPass, PlacementGhost, PolyFaceHandleOverlay,
    WalkthroughCapsuleOverlay,
};
use crate::pixel_pass::PixelPass;
use crate::post_process_pass::PostProcessPass;
use crate::reference_plane::ReferencePlanePass;
use crate::reflection_pass::ReflectionPass;
use crate::shadow_pass::ShadowPass;
use crate::skinning::GpuSkinningPool;
use crate::ssao_pass::SsaoPass;
use crate::vertex::{GpuModelMatrix, InstanceRaw, StructuralVertex, StudioVertex3D};

mod cache;
mod render;
mod sync;
mod sync_arena;
mod sync_mesh;
mod sync_voxel;
mod targets;
mod vertex_build;

use cache::{
    hash_render_settings, CachedLowPolyNode, CachedVoxelChunk, PixelUploadState,
    RenderSettingsCacheKey, ViewportFrameCacheKey,
};
use targets::{
    create_color_target, create_depth_target, create_hdr_color_target,
    create_msaa_hdr_color_target, create_opaque_copy_target,
};

pub const VIEWPORT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
pub const HDR_VIEWPORT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Default upper bound for synchronous GPU-to-CPU viewport readback before timing out.
pub const DEFAULT_READBACK_TIMEOUT: Duration = Duration::from_secs(5);

/// Per-frame render options controlling preview overlays and lightweight Draft mode.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewportRenderOptions {
    pub render_preview: bool,
    pub draft_mode: bool,
}

/// Telemetry returned by [`ViewportRenderer::sync_scene_with_budget`] (`O7`, `MF4c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncBudgetReport {
    /// Distinct group refs uploaded to VRAM during this sync call (`<= 32` under default budget).
    pub uploaded_refs: usize,
    /// Distinct dirty group refs deferred to subsequent frames due to `gpu_rebuild_budget`.
    pub pending_refs: usize,
    /// Number of dirty voxel chunks meshed in parallel via Rayon during this sync call.
    pub parallel_meshed_chunks: usize,
    /// Number of dirty poly mesh groups triangulated in parallel via Rayon during this sync call.
    pub parallel_triangulated_meshes: usize,
}

/// Owns the offscreen viewport render targets and orchestrates 2D/3D HDR + post-process passes.
pub struct ViewportRenderer {
    pub(super) size: (u32, u32),
    pub(super) sample_count: u32,
    pub(super) color_texture: wgpu::Texture,
    pub(super) color_view: wgpu::TextureView,
    pub(super) hdr_color_texture: wgpu::Texture,
    pub(super) hdr_color_view: wgpu::TextureView,
    pub(super) opaque_copy_texture: wgpu::Texture,
    pub(super) opaque_copy_view: wgpu::TextureView,
    pub(super) msaa_hdr_color_texture: Option<wgpu::Texture>,
    pub(super) msaa_hdr_color_view: Option<wgpu::TextureView>,
    pub(super) depth_texture: wgpu::Texture,
    pub(super) depth_view: wgpu::TextureView,
    pub(super) background_pass: BackgroundPass,
    pub(super) grid_pass: GridPass,
    pub(super) shadow_pass: ShadowPass,
    pub(super) mesh_pass: MeshPass,
    pub(super) skinning_pool: GpuSkinningPool,
    pub(super) reflection_pass: ReflectionPass,
    pub(super) ssao_pass: SsaoPass,
    pub(super) decal_pass: DecalPass,
    pub(super) reference_plane_pass: ReferencePlanePass,
    pub(super) post_process_pass: PostProcessPass,
    pub(super) last_lut_fingerprint: Option<u64>,
    pub(super) overlay_pass: OverlayPass,
    pub(super) pixel_pass: PixelPass,
    pub(super) last_uploaded_scene_uid: u64,
    pub(super) last_uploaded_revision: u64,
    pub(super) last_uploaded_geometry_gen: u64,
    pub(super) last_uploaded_transform_gen: u64,
    pub(super) last_uploaded_shading_mode: ViewportShadingMode,
    pub(super) last_uploaded_view_renderer_active: bool,
    pub(super) gpu_rebuild_budget: Option<usize>,
    pub(super) pending_gpu_ref_rebuilds: usize,
    pub(super) last_sync_report: SyncBudgetReport,
    pub(super) geometry_sync_count: u64,
    pub(super) live_group_world_bounds: BTreeMap<String, (glam::Vec3, glam::Vec3)>,
    pub(super) last_culling_stats: RefCell<CullingStats>,
    pub(super) last_pixel_cache_key: Option<(u64, u64, Option<NodeId>)>,
    last_pixel_upload_state: Option<PixelUploadState>,
    pub(super) last_pixel_dirty_seq: u64,
    pub(super) pixel_full_upload_count: u64,
    pub(super) pixel_partial_upload_count: u64,
    pub(super) has_active_pixel_canvas: bool,
    pub(super) last_playback_time_bits: Option<u32>,
    pub(super) last_hover_voxel: Option<VoxelCoord>,
    pub(super) last_gizmo_axis: Option<GizmoAxis>,
    pub(super) gizmo_mode: TransformGizmoMode,
    pub(super) last_gizmo_mode: TransformGizmoMode,
    pub(super) show_gizmo: bool,
    pub(super) last_show_gizmo: bool,
    pub(super) show_light_gizmos: bool,
    pub(super) last_show_light_gizmos: bool,
    pub(super) gizmo_origin_override: Option<[f32; 3]>,
    pub(super) last_gizmo_origin_override: Option<[f32; 3]>,
    pub(super) overlay_camera: OrbitCamera,
    pub(super) last_overlay_camera_hash: u64,
    pub(super) placement_ghost: Option<PlacementGhost>,
    pub(super) last_placement_ghost: Option<PlacementGhost>,
    pub(super) poly_face_handle: Option<PolyFaceHandleOverlay>,
    pub(super) last_poly_face_handle: Option<PolyFaceHandleOverlay>,
    pub(super) character_overlay: CharacterViewportOverlay,
    pub(super) last_character_overlay: CharacterViewportOverlay,
    pub(super) walkthrough_capsule: Option<WalkthroughCapsuleOverlay>,
    pub(super) last_walkthrough_capsule: Option<WalkthroughCapsuleOverlay>,
    /// Opt-in live dynamic preview meshes (rope swept tubes, Gerstner water patches, foliage sway, `IM-21`).
    pub(super) dynamic_previews: Vec<(u64, DynamicGpuMeshBuffer, tessel_core::MeshMaterial)>,
    pub(super) dynamic_preview_generation: u64,
    pub(super) last_uploaded_dynamic_preview_gen: u64,
    pub(super) last_light_angles: (f32, f32),
    pub(super) last_edit_overlay_hash: u64,
    pub(super) scene_bounds: ([f32; 3], [f32; 3]),
    cached_voxel_chunks: HashMap<(NodeId, ChunkCoord), CachedVoxelChunk>,
    cached_lowpoly_nodes: HashMap<NodeId, CachedLowPolyNode>,
    pub(super) cached_pixel_3d_textures: HashMap<NodeId, (u64, tessel_core::MeshTexture)>,
    pub(super) voxel_chunk_rebuild_count: u64,
    pub(super) lowpoly_node_rebuild_count: u64,
    pub(super) static_batch_count: usize,
    pub(super) static_batched_mesh_count: usize,
    pub(super) geometry_sync_generation: u64,
    pub(super) overlay_generation: u64,
    pub(super) cached_render_settings_hash: Cell<Option<(RenderSettingsCacheKey, u64)>>,
    pub(super) render_settings_hash_compute_count: Cell<u64>,
    last_rendered_frame_key: Cell<Option<ViewportFrameCacheKey>>,
    pub(super) viewport_render_count: Cell<u64>,
    pub(super) scratch_vertices: Vec<StudioVertex3D>,
    pub(super) scratch_structural_vertices: Vec<StructuralVertex>,
    pub(super) scratch_indices: Vec<u32>,
    pub(super) scratch_model_matrices: Vec<GpuModelMatrix>,
    pub(super) scratch_instances: Vec<InstanceRaw>,
    pub(super) scratch_pixel_rgba: Vec<u8>,
    pub(super) scratch_onion_rgba: Vec<u8>,
    pub(super) scratch_onion_accum: Vec<u8>,
}

impl ViewportRenderer {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let safe_size = (width.max(1), height.max(1));
        let sample_count = 1u32;
        let (color_texture, color_view) = create_color_target(device, safe_size.0, safe_size.1);
        let (hdr_color_texture, hdr_color_view) =
            create_hdr_color_target(device, safe_size.0, safe_size.1);
        let (opaque_copy_texture, opaque_copy_view) =
            create_opaque_copy_target(device, safe_size.0, safe_size.1);
        let (depth_texture, depth_view) =
            create_depth_target(device, safe_size.0, safe_size.1, sample_count);
        let background_pass = BackgroundPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            sample_count,
        );
        let grid_pass = GridPass::new(device, HDR_VIEWPORT_FORMAT, DEPTH_FORMAT, sample_count);
        let shadow_pass = ShadowPass::new(device, HDR_VIEWPORT_FORMAT, DEPTH_FORMAT, sample_count);
        let reflection_pass = ReflectionPass::new(device, safe_size);
        let mut mesh_pass = MeshPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            sample_count,
            &opaque_copy_view,
            reflection_pass.cubemap_view(),
            reflection_pass.planar_view(),
            reflection_pass.dummy_planar_view(),
        );
        let ssao_pass = SsaoPass::new(
            device,
            safe_size,
            mesh_pass.model_bgl(),
            mesh_pass.mesh_bgl(),
        );
        mesh_pass.rebind_glass_opaque_and_depth(
            device,
            &opaque_copy_view,
            ssao_pass.depth_color_view(),
        );
        mesh_pass.rebind_reflections_and_ssao(
            device,
            reflection_pass.cubemap_view(),
            reflection_pass.planar_view(),
            reflection_pass.dummy_planar_view(),
            ssao_pass.output_view(),
        );
        let skinning_pool = GpuSkinningPool::new(device);
        let decal_pass = DecalPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            safe_size,
            sample_count,
            ssao_pass.depth_color_view(),
            ssao_pass.normal_view(),
        );
        let reference_plane_pass =
            ReferencePlanePass::new(device, VIEWPORT_FORMAT, DEPTH_FORMAT, 1);
        let post_process_pass = PostProcessPass::new(
            device,
            VIEWPORT_FORMAT,
            safe_size,
            &hdr_color_view,
            ssao_pass.output_view(),
            ssao_pass.depth_color_view(),
        );
        let overlay_pass = OverlayPass::new(device, VIEWPORT_FORMAT);
        let pixel_pass = PixelPass::new(device, VIEWPORT_FORMAT);

        Self {
            size: safe_size,
            sample_count,
            color_texture,
            color_view,
            hdr_color_texture,
            hdr_color_view,
            opaque_copy_texture,
            opaque_copy_view,
            msaa_hdr_color_texture: None,
            msaa_hdr_color_view: None,
            depth_texture,
            depth_view,
            background_pass,
            grid_pass,
            shadow_pass,
            mesh_pass,
            skinning_pool,
            reflection_pass,
            ssao_pass,
            decal_pass,
            reference_plane_pass,
            post_process_pass,
            last_lut_fingerprint: None,
            overlay_pass,
            pixel_pass,
            last_uploaded_scene_uid: 0,
            last_uploaded_revision: u64::MAX,
            last_uploaded_geometry_gen: u64::MAX,
            last_uploaded_transform_gen: u64::MAX,
            last_uploaded_shading_mode: ViewportShadingMode::Pbr,
            last_uploaded_view_renderer_active: false,
            gpu_rebuild_budget: Some(MAX_GPU_REBUILD_REFS_PER_FRAME),
            pending_gpu_ref_rebuilds: 0,
            last_sync_report: SyncBudgetReport::default(),
            geometry_sync_count: 0,
            live_group_world_bounds: BTreeMap::new(),
            last_culling_stats: RefCell::new(CullingStats::default()),
            last_pixel_cache_key: None,
            last_pixel_upload_state: None,
            last_pixel_dirty_seq: 0,
            pixel_full_upload_count: 0,
            pixel_partial_upload_count: 0,
            has_active_pixel_canvas: false,
            last_playback_time_bits: None,
            last_hover_voxel: None,
            last_gizmo_axis: None,
            gizmo_mode: TransformGizmoMode::Move,
            last_gizmo_mode: TransformGizmoMode::Move,
            show_gizmo: true,
            last_show_gizmo: true,
            show_light_gizmos: true,
            last_show_light_gizmos: true,
            gizmo_origin_override: None,
            last_gizmo_origin_override: None,
            overlay_camera: OrbitCamera::new(),
            last_overlay_camera_hash: 0,
            placement_ghost: None,
            last_placement_ghost: None,
            poly_face_handle: None,
            last_poly_face_handle: None,
            character_overlay: CharacterViewportOverlay::default(),
            last_character_overlay: CharacterViewportOverlay::default(),
            walkthrough_capsule: None,
            last_walkthrough_capsule: None,
            dynamic_previews: Vec::new(),
            dynamic_preview_generation: 0,
            last_uploaded_dynamic_preview_gen: 0,
            last_light_angles: (f32::NAN, f32::NAN),
            last_edit_overlay_hash: 0,
            scene_bounds: ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
            cached_voxel_chunks: HashMap::new(),
            cached_lowpoly_nodes: HashMap::new(),
            cached_pixel_3d_textures: HashMap::new(),
            voxel_chunk_rebuild_count: 0,
            lowpoly_node_rebuild_count: 0,
            static_batch_count: 0,
            static_batched_mesh_count: 0,
            geometry_sync_generation: 1,
            overlay_generation: 1,
            cached_render_settings_hash: Cell::new(None),
            render_settings_hash_compute_count: Cell::new(0),
            last_rendered_frame_key: Cell::new(None),
            viewport_render_count: Cell::new(0),
            scratch_vertices: Vec::new(),
            scratch_structural_vertices: Vec::new(),
            scratch_indices: Vec::new(),
            scratch_model_matrices: Vec::new(),
            scratch_instances: Vec::new(),
            scratch_pixel_rgba: Vec::new(),
            scratch_onion_rgba: Vec::new(),
            scratch_onion_accum: Vec::new(),
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn sample_count(&self) -> u32 {
        self.sample_count
    }

    pub fn color_view(&self) -> &wgpu::TextureView {
        &self.color_view
    }

    /// Number of full-canvas pixel GPU uploads performed by this renderer (`A2` telemetry/tests).
    pub const fn pixel_full_upload_count(&self) -> u64 {
        self.pixel_full_upload_count
    }

    /// Number of partial dirty-rect/tile pixel GPU uploads performed by this renderer (`A2` telemetry/tests).
    pub const fn pixel_partial_upload_count(&self) -> u64 {
        self.pixel_partial_upload_count
    }

    /// Number of `2048×2048` directional shadow depth passes actually executed (`A3` telemetry/tests).
    pub fn shadow_map_render_count(&self) -> u64 {
        self.mesh_pass.shadow_map_render_count()
    }

    /// Number of Mid-cascade (`layer 1`) directional shadow depth passes executed (`AR3.1`).
    pub fn shadow_cascade_render_count(&self) -> u64 {
        self.mesh_pass.shadow_cascade_render_count()
    }

    /// Number of real-time SSAO executions (0 when disabled or bypassed in Draft / Clay modes, `C1c`).
    pub fn ssao_render_count(&self) -> u64 {
        self.ssao_pass.render_count()
    }

    /// Number of half-resolution SSAO + depth/normal bilateral upsample executions (`AR3.2`).
    pub fn ssao_half_res_render_count(&self) -> u64 {
        self.ssao_pass.half_res_render_count()
    }

    /// Number of half-resolution DoF bokeh gather passes executed (`AR3.2`).
    pub fn dof_half_res_render_count(&self) -> u64 {
        self.post_process_pass.dof_half_res_count()
    }

    /// Number of 3D `.cube` color grading LUT GPU uploads performed (`AR3.2`).
    pub const fn lut_3d_upload_count(&self) -> u64 {
        self.post_process_pass.lut_3d_upload_count()
    }

    /// Uploads or clears a 3D `.cube` Color Grading LUT directly on the post-process pipeline (`AR3.2`).
    pub fn set_color_grading_lut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: Option<&ColorGradingLut3D>,
    ) {
        self.post_process_pass.set_color_grading_lut(
            device,
            queue,
            lut,
            &self.hdr_color_view,
            self.ssao_pass.output_view(),
            self.ssao_pass.depth_color_view(),
        );
        self.last_lut_fingerprint = lut.map(ColorGradingLut3D::fingerprint);
        self.last_rendered_frame_key.set(None);
    }

    /// Number of screen-space depth-projected decal passes executed (`C2e`).
    pub fn decal_render_count(&self) -> u64 {
        self.decal_pass.render_count()
    }

    /// Number of active projected decals drawn during the last 3D frame (`C2e`).
    pub fn last_decal_count(&self) -> u32 {
        self.decal_pass.last_decal_count()
    }

    /// Number of editor-only 3D reference image plane draw calls executed (`E7`).
    pub fn reference_plane_draw_count(&self) -> u64 {
        self.reference_plane_pass.draw_call_count()
    }

    /// Configures the sandbox root directory for resolving and loading 3D reference image planes.
    ///
    /// Passing `None` fails closed and refuses to open any reference image files from disk.
    pub fn set_reference_plane_root(&mut self, root: Option<PathBuf>) {
        let prev_gen = self.reference_plane_pass.generation();
        self.reference_plane_pass.set_reference_plane_root(root);
        if self.reference_plane_pass.generation() != prev_gen {
            self.last_rendered_frame_key.set(None);
        }
    }

    /// Number of HDR Sky/Environment Cubemap Reflection Probe bakes executed (`C2d`).
    pub fn cubemap_bake_count(&self) -> u64 {
        self.reflection_pass.cubemap_bake_count()
    }

    /// Number of real-time arbitrary-plane Planar Reflection passes executed (`C2d`, `AR3.2`).
    pub fn planar_reflection_render_count(&self) -> u64 {
        self.reflection_pass.planar_render_count()
    }

    /// Number of planar reflection roughness mip blur passes executed (`AR3.2`).
    pub fn planar_reflection_mip_blur_count(&self) -> u64 {
        self.reflection_pass.planar_mip_blur_count()
    }

    /// Number of GPU compute skinning workgroup dispatches executed (`AR3.1`).
    pub fn gpu_skinning_dispatch_count(&self) -> u64 {
        self.skinning_pool.dispatch_count()
    }

    /// Number of immutable rest-pose vertex buffer uploads for GPU-skinned meshes (`AR3.1`).
    pub const fn gpu_skinning_rest_upload_count(&self) -> u64 {
        self.skinning_pool.rest_upload_count()
    }

    /// Number of full viewport render executions (excluding skipped cached frames) (`A3` telemetry/tests).
    pub fn viewport_render_count(&self) -> u64 {
        self.viewport_render_count.get()
    }

    /// Number of times `hash_render_settings` was recomputed on generation cache miss (`MF4a` telemetry/tests).
    pub fn render_settings_hash_compute_count(&self) -> u64 {
        self.render_settings_hash_compute_count.get()
    }

    /// O(1) generation-counter lookup for `hash_render_settings(scene)` (`MF4a`).
    pub(super) fn resolve_render_settings_hash(&self, scene: &SceneState) -> u64 {
        let key: RenderSettingsCacheKey = (
            scene.scene_uid(),
            scene.render_settings_generation(),
            scene.lighting_generation(),
            scene.transform_generation(),
        );
        if let Some((cached_key, cached_hash)) = self.cached_render_settings_hash.get() {
            if cached_key == key {
                return cached_hash;
            }
        }
        self.render_settings_hash_compute_count.set(
            self.render_settings_hash_compute_count
                .get()
                .saturating_add(1),
        );
        let computed = hash_render_settings(scene);
        self.cached_render_settings_hash.set(Some((key, computed)));
        computed
    }

    /// Number of individual voxel chunks re-meshed via `greedy_mesh_chunk_split` (`A3` telemetry/tests).
    pub const fn voxel_chunk_rebuild_count(&self) -> u64 {
        self.voxel_chunk_rebuild_count
    }

    /// Number of individual poly nodes re-triangulated (`A3` telemetry/tests).
    pub const fn lowpoly_node_rebuild_count(&self) -> u64 {
        self.lowpoly_node_rebuild_count
    }

    /// Number of active merged static draw-call batches (`>= 2` static opaque meshes coalesced into 1 draw call, `C2f`).
    pub const fn static_batch_count(&self) -> usize {
        self.static_batch_count
    }

    /// Total number of static opaque meshes currently folded into merged static draw-call batches (`C2f`).
    pub const fn static_batched_mesh_count(&self) -> usize {
        self.static_batched_mesh_count
    }

    /// Number of custom/textured GPU mesh uploads performed (`A3` telemetry/tests).
    pub const fn custom_mesh_upload_count(&self) -> u64 {
        self.mesh_pass.custom_mesh_upload_count()
    }

    /// Number of per-group GPU vertex/index arena uploads performed (`O1` telemetry/tests).
    pub const fn arena_upload_count(&self) -> u64 {
        self.mesh_pass.arena_upload_count()
    }

    /// Number of GPU-to-GPU unified slab compactions executed (`AR3.1` telemetry/tests).
    pub const fn arena_compaction_count(&self) -> u64 {
        self.mesh_pass.arena_compaction_count()
    }

    /// Current vertex slab fragmentation ratio (`0.0..=1.0`, `AR3.1`).
    pub fn arena_vertex_fragmentation(&self) -> f32 {
        self.mesh_pass.arena_vertex_fragmentation()
    }

    /// Current index slab fragmentation ratio (`0.0..=1.0`, `AR3.1`).
    pub fn arena_index_fragmentation(&self) -> f32 {
        self.mesh_pass.arena_index_fragmentation()
    }

    /// Forces immediate GPU-to-GPU compaction of the unified group arena vertex/index slabs (`AR3.1`).
    pub fn compact_arenas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.mesh_pass.compact_arenas(device, queue);
    }

    /// Number of overlay line vertices currently queued for the 3D overlay pass (`TS6` telemetry/tests).
    pub const fn overlay_vertex_count(&self) -> u32 {
        self.overlay_pass.vertex_count()
    }

    /// Number of active per-group GPU arenas currently resident in VRAM (`O1` telemetry/tests).
    pub fn arena_count(&self) -> usize {
        self.mesh_pass.arena_count()
    }

    /// Number of arenas skipped by per-arena frustum culling during the last main draw (`AR3.1`).
    pub fn arena_frustum_culled_count(&self) -> u64 {
        self.mesh_pass.arena_frustum_culled_count()
    }

    /// Whether hardware `multi_draw_indexed_indirect` with `first_instance` is active (`AR3.1`).
    pub const fn supports_multi_draw_indirect(&self) -> bool {
        self.mesh_pass.supports_multi_draw_indirect()
    }

    /// Total `multi_draw_indexed_indirect` batches submitted across frames (`AR3.1`).
    pub fn indirect_multi_draw_batch_count(&self) -> u64 {
        self.mesh_pass.indirect_multi_draw_batch_count()
    }

    /// Total indirect sub-draw commands submitted across frames (`AR3.1`).
    pub fn indirect_draw_count(&self) -> u64 {
        self.mesh_pass.indirect_draw_count()
    }

    /// Number of GPU `ModelMatrix` / `InstanceRaw` transform buffer uploads performed (`O2` telemetry/tests).
    pub const fn transform_upload_count(&self) -> u64 {
        self.mesh_pass.transform_upload_count()
    }

    /// Number of `draw_indexed` calls executed during the last 3D frame (`B5` telemetry/tests).
    pub fn last_draw_call_count(&self) -> u64 {
        self.mesh_pass.last_draw_call_count()
    }

    /// Total GPU instances rendered during the last 3D frame (`B5` telemetry/tests).
    pub fn last_instanced_count(&self) -> u64 {
        self.mesh_pass.last_instanced_count()
    }

    /// Total `structural_clay.wgsl` draws executed across frames (`A6` telemetry/tests).
    pub fn structural_clay_draw_count(&self) -> u64 {
        self.mesh_pass.structural_clay_draw_count()
    }

    /// Active Near+Mid directional shadow frustum bounding-sphere radius in meters (`O6` telemetry/tests).
    pub fn last_shadow_frustum_radius_m(&self) -> f32 {
        self.mesh_pass.last_shadow_frustum_radius_m()
    }

    /// Configures the per-frame GPU arena upload budget (`Some(1..=32)` for interactive frames,
    /// `None` for unlimited single-shot offscreen capture). Defaults to `Some(32)` (`O7`).
    pub fn set_gpu_rebuild_budget(&mut self, budget: Option<usize>) {
        self.gpu_rebuild_budget = budget.map(|b| b.clamp(1, MAX_GPU_REBUILD_REFS_PER_FRAME));
    }

    /// Returns `true` while deferred dirty group refs remain queued for subsequent frame uploads (`O7`).
    pub const fn has_pending_gpu_rebuilds(&self) -> bool {
        self.pending_gpu_ref_rebuilds > 0
    }

    /// Number of dirty group refs currently deferred past `gpu_rebuild_budget` (`O7`).
    pub const fn pending_gpu_rebuilds(&self) -> usize {
        self.pending_gpu_ref_rebuilds
    }

    /// Telemetry snapshot from the most recent `sync_scene*` call (`O7`).
    pub const fn last_sync_report(&self) -> SyncBudgetReport {
        self.last_sync_report
    }

    /// Total number of 3D geometry sync passes executed (excludes `studio/config`-only skips, §5.2 B.2).
    pub const fn geometry_sync_count(&self) -> u64 {
        self.geometry_sync_count
    }

    /// Per-frame unified culling telemetry from the most recent 3D render pass (`MF4c`).
    pub fn last_culling_stats(&self) -> CullingStats {
        self.last_culling_stats.borrow().clone()
    }

    /// Switches the 3D viewport MSAA sample count (`1` or `4`) and rebuilds multisampled
    /// attachments and 3D render pipelines only when changed (`L1`).
    pub fn set_sample_count(&mut self, device: &wgpu::Device, requested: u32) -> bool {
        let normalized = if requested >= 4 { 4 } else { 1 };
        if normalized == self.sample_count {
            return false;
        }
        self.sample_count = normalized;
        let (w, h) = self.size;
        let (msaa_tex, msaa_view) = if normalized > 1 {
            let (t, v) = create_msaa_hdr_color_target(device, w, h, normalized);
            (Some(t), Some(v))
        } else {
            (None, None)
        };
        let (dtex, dview) = create_depth_target(device, w, h, normalized);
        self.msaa_hdr_color_texture = msaa_tex;
        self.msaa_hdr_color_view = msaa_view;
        self.depth_texture = dtex;
        self.depth_view = dview;
        self.background_pass = BackgroundPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            normalized,
        );
        self.grid_pass = GridPass::new(device, HDR_VIEWPORT_FORMAT, DEPTH_FORMAT, normalized);
        self.shadow_pass = ShadowPass::new(device, HDR_VIEWPORT_FORMAT, DEPTH_FORMAT, normalized);
        self.mesh_pass = MeshPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            normalized,
            &self.opaque_copy_view,
            self.reflection_pass.cubemap_view(),
            self.reflection_pass.planar_view(),
            self.reflection_pass.dummy_planar_view(),
        );
        self.ssao_pass.rebind_model_bgl(
            device,
            self.mesh_pass.model_bgl(),
            self.mesh_pass.mesh_bgl(),
        );
        self.mesh_pass.rebind_glass_opaque_and_depth(
            device,
            &self.opaque_copy_view,
            self.ssao_pass.depth_color_view(),
        );
        self.mesh_pass.rebind_reflections_and_ssao(
            device,
            self.reflection_pass.cubemap_view(),
            self.reflection_pass.planar_view(),
            self.reflection_pass.dummy_planar_view(),
            self.ssao_pass.output_view(),
        );
        self.skinning_pool.retain_ids(&HashSet::new());
        self.decal_pass.set_sample_count(device, normalized);
        self.last_uploaded_revision = u64::MAX;
        self.last_uploaded_geometry_gen = u64::MAX;
        self.last_uploaded_transform_gen = u64::MAX;
        self.pending_gpu_ref_rebuilds = 0;
        self.cached_voxel_chunks.clear();
        self.cached_lowpoly_nodes.clear();
        self.live_group_world_bounds.clear();
        self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
        self.last_rendered_frame_key.set(None);
        true
    }

    /// Resizes offscreen color, HDR, opaque copy, MSAA, & depth targets only when physical pixel dimensions change.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) -> bool {
        let next = (width.max(1), height.max(1));
        if next == self.size {
            return false;
        }
        self.size = next;
        let (tex, view) = create_color_target(device, next.0, next.1);
        let (hdr_tex, hdr_view) = create_hdr_color_target(device, next.0, next.1);
        let (opaque_tex, opaque_view) = create_opaque_copy_target(device, next.0, next.1);
        let (msaa_tex, msaa_view) = if self.sample_count > 1 {
            let (t, v) = create_msaa_hdr_color_target(device, next.0, next.1, self.sample_count);
            (Some(t), Some(v))
        } else {
            (None, None)
        };
        let (dtex, dview) = create_depth_target(device, next.0, next.1, self.sample_count);
        self.color_texture = tex;
        self.color_view = view;
        self.hdr_color_texture = hdr_tex;
        self.hdr_color_view = hdr_view;
        self.opaque_copy_texture = opaque_tex;
        self.opaque_copy_view = opaque_view;
        self.msaa_hdr_color_texture = msaa_tex;
        self.msaa_hdr_color_view = msaa_view;
        self.depth_texture = dtex;
        self.depth_view = dview;
        self.reflection_pass.resize(device, next);
        self.ssao_pass.resize(device, next);
        self.mesh_pass.rebind_glass_opaque_and_depth(
            device,
            &self.opaque_copy_view,
            self.ssao_pass.depth_color_view(),
        );
        self.mesh_pass.rebind_reflections_and_ssao(
            device,
            self.reflection_pass.cubemap_view(),
            self.reflection_pass.planar_view(),
            self.reflection_pass.dummy_planar_view(),
            self.ssao_pass.output_view(),
        );
        self.decal_pass.resize(
            device,
            next,
            self.ssao_pass.depth_color_view(),
            self.ssao_pass.normal_view(),
        );
        self.post_process_pass.resize(
            device,
            next,
            &self.hdr_color_view,
            self.ssao_pass.output_view(),
            self.ssao_pass.depth_color_view(),
        );
        self.last_rendered_frame_key.set(None);
        true
    }

    pub fn set_gizmo_mode(&mut self, mode: TransformGizmoMode) {
        self.gizmo_mode = mode;
    }

    pub fn set_show_gizmo(&mut self, show: bool) {
        self.show_gizmo = show;
    }

    pub fn set_show_light_gizmos(&mut self, show: bool) {
        self.show_light_gizmos = show;
    }

    pub fn set_gizmo_origin_override(&mut self, origin: Option<[f32; 3]>) {
        self.gizmo_origin_override = origin;
    }

    pub fn set_overlay_camera(&mut self, camera: OrbitCamera) {
        self.overlay_camera = camera;
    }

    pub fn set_placement_ghost(&mut self, ghost: Option<PlacementGhost>) {
        self.placement_ghost = ghost;
    }

    pub fn set_poly_face_handle(&mut self, handle: Option<PolyFaceHandleOverlay>) {
        self.poly_face_handle = handle;
    }

    pub fn set_character_overlay(&mut self, overlay: CharacterViewportOverlay) {
        self.character_overlay = overlay;
    }

    pub fn set_walkthrough_capsule(&mut self, capsule: Option<WalkthroughCapsuleOverlay>) {
        self.walkthrough_capsule = capsule;
    }

    /// Uploads or replaces a live dynamic swept-tube rope preview mesh (`IM-21`).
    pub fn set_dynamic_rope_preview(
        &mut self,
        slot_id: u64,
        rope: &tessel_core::math::VerletRopeState,
        radius: f32,
        radial_sides: usize,
        material: tessel_core::PaletteIndex,
    ) {
        let buf = build_dynamic_rope_gpu_vertices(rope, radius, radial_sides, material);
        self.upsert_dynamic_preview(slot_id, buf, tessel_core::MeshMaterial::default());
    }

    /// Uploads or replaces a live dynamic Gerstner water patch preview mesh (`IM-21`).
    #[allow(clippy::too_many_arguments)]
    pub fn set_dynamic_water_preview(
        &mut self,
        slot_id: u64,
        center_xz: glam::Vec2,
        size_xz: glam::Vec2,
        grid_x: usize,
        grid_z: usize,
        time_s: f32,
        waves: &[tessel_core::math::GerstnerWaveComponent],
        material: tessel_core::PaletteIndex,
    ) {
        let buf = build_gerstner_water_patch_gpu_vertices(
            center_xz, size_xz, grid_x, grid_z, time_s, waves, material,
        );
        let water_mat = tessel_core::MeshMaterial {
            roughness: 0.14,
            transmission: 0.35,
            ior: 1.333,
            double_sided: true,
            ..tessel_core::MeshMaterial::default()
        };
        self.upsert_dynamic_preview(slot_id, buf, water_mat);
    }

    /// Applies multi-harmonic foliage wind displacement and refreshes vertex normals on an active
    /// dynamic preview buffer (`IM-21`).
    pub fn apply_dynamic_foliage_wind_preview(
        &mut self,
        slot_id: u64,
        time_s: f32,
        params: &tessel_core::math::FoliageWindParams,
    ) -> bool {
        if let Some((_, buf, _)) = self
            .dynamic_previews
            .iter_mut()
            .find(|(id, _, _)| *id == slot_id)
        {
            apply_foliage_wind_to_gpu_vertices(&mut buf.vertices, time_s, params);
            recompute_dynamic_gpu_normals(buf);
            self.dynamic_preview_generation = self.dynamic_preview_generation.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Clears all opt-in dynamic preview buffers (zero cost when unused).
    pub fn clear_dynamic_previews(&mut self) {
        if !self.dynamic_previews.is_empty() {
            self.dynamic_previews.clear();
            self.dynamic_preview_generation = self.dynamic_preview_generation.wrapping_add(1);
        }
    }

    /// Number of active opt-in dynamic preview meshes registered on this viewport.
    pub fn dynamic_preview_count(&self) -> usize {
        self.dynamic_previews.len()
    }

    fn upsert_dynamic_preview(
        &mut self,
        slot_id: u64,
        buf: DynamicGpuMeshBuffer,
        mat: tessel_core::MeshMaterial,
    ) {
        if let Some(entry) = self
            .dynamic_previews
            .iter_mut()
            .find(|(id, _, _)| *id == slot_id)
        {
            entry.1 = buf;
            entry.2 = mat;
        } else {
            self.dynamic_previews.push((slot_id, buf, mat));
        }
        self.dynamic_preview_generation = self.dynamic_preview_generation.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::RenderError;
    use targets::wait_for_map_with_timeout;

    #[test]
    fn wait_for_map_times_out_when_gpu_never_signals() {
        let (_tx, rx) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        let mut polls = 0usize;
        let timeout = Duration::from_millis(15);
        let err = wait_for_map_with_timeout(&rx, timeout, || {
            polls += 1;
        })
        .unwrap_err();
        assert!(matches!(err, RenderError::ReadbackTimeout(d) if d == timeout));
        assert!(polls >= 1);
    }

    #[test]
    fn wait_for_map_succeeds_after_poll_triggers_callback() {
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        let mut polls = 0usize;
        let res = wait_for_map_with_timeout(&rx, Duration::from_millis(100), || {
            polls += 1;
            if polls == 2 {
                let _ = tx.send(Ok(()));
            }
        });
        assert!(res.is_ok());
        assert_eq!(polls, 2);
    }

    #[test]
    fn wait_for_map_errors_on_disconnected_channel() {
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        drop(tx);
        let err = wait_for_map_with_timeout(&rx, Duration::from_millis(50), || {}).unwrap_err();
        assert!(matches!(err, RenderError::PreviewEncode(_)));
    }

    #[test]
    fn wait_for_map_handles_zero_max_duration_and_map_error() {
        let (_tx0, rx0) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        let err0 = wait_for_map_with_timeout(&rx0, Duration::ZERO, || {}).unwrap_err();
        assert!(matches!(err0, RenderError::ReadbackTimeout(d) if d.is_zero()));

        let (tx_max, rx_max) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        let res_max = wait_for_map_with_timeout(&rx_max, Duration::MAX, || {
            let _ = tx_max.send(Ok(()));
        });
        assert!(res_max.is_ok());

        let (tx_err, rx_err) = std::sync::mpsc::channel::<Result<(), &'static str>>();
        tx_err.send(Err("buffer map failed")).unwrap();
        let err_map =
            wait_for_map_with_timeout(&rx_err, Duration::from_millis(50), || {}).unwrap_err();
        assert!(matches!(err_map, RenderError::PreviewEncode(msg) if msg.contains("map failed")));
    }

    #[test]
    fn render_settings_generation_cache_hits_on_unchanged_generations_and_invalidates_on_mutations()
    {
        let mut scene = SceneState::new();
        let cache: Cell<Option<(RenderSettingsCacheKey, u64)>> = Cell::new(None);
        let compute_count = Cell::new(0u64);

        let lookup = |sc: &SceneState| -> u64 {
            let key: RenderSettingsCacheKey = (
                sc.scene_uid(),
                sc.render_settings_generation(),
                sc.lighting_generation(),
                sc.transform_generation(),
            );
            if let Some((cached_key, cached_hash)) = cache.get() {
                if cached_key == key {
                    return cached_hash;
                }
            }
            compute_count.set(compute_count.get() + 1);
            let h = hash_render_settings(sc);
            cache.set(Some((key, h)));
            h
        };

        let h0 = lookup(&scene);
        assert_eq!(compute_count.get(), 1);
        assert_eq!(lookup(&scene), h0);
        assert_eq!(lookup(&scene), h0);
        assert_eq!(compute_count.get(), 1);

        let mut history = tessel_core::HistoryStack::new();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreateVoxelVolume { name: "Vol".into() },
            )
            .unwrap();
        let h_after_node = lookup(&scene);
        assert_eq!(compute_count.get(), 2);
        assert_eq!(lookup(&scene), h_after_node);
        assert_eq!(compute_count.get(), 2);

        let vol_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetVoxels {
                    node_id: vol_id,
                    edits: vec![tessel_core::VoxelEdit {
                        coord: VoxelCoord::new(1, 1, 1),
                        color: Some(tessel_core::PaletteIndex::new(2).unwrap()),
                    }],
                },
            )
            .unwrap();
        assert_eq!(lookup(&scene), h_after_node);
        assert_eq!(compute_count.get(), 2);

        history
            .execute(
                &mut scene,
                tessel_core::Command::SetPostProcess(tessel_core::PostProcessSettings {
                    bloom_enabled: true,
                    bloom_intensity: 1.4,
                    ..tessel_core::PostProcessSettings::default()
                }),
            )
            .unwrap();
        let h_after_pp = lookup(&scene);
        assert_eq!(compute_count.get(), 3);
        assert_ne!(h_after_pp, h_after_node);
        assert_eq!(lookup(&scene), h_after_pp);
        assert_eq!(compute_count.get(), 3);

        history
            .execute(
                &mut scene,
                tessel_core::Command::SetLightingSettings(tessel_core::LightingSettings {
                    key_intensity: 1.75,
                    ..tessel_core::LightingSettings::default()
                }),
            )
            .unwrap();
        let h_after_light = lookup(&scene);
        assert_eq!(compute_count.get(), 4);
        assert_ne!(h_after_light, h_after_pp);

        let fresh_scene = SceneState::new();
        let _ = lookup(&fresh_scene);
        assert_eq!(compute_count.get(), 5);
    }
}
