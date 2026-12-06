use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

use image::{ImageFormat, RgbaImage};
use tessel_core::voxel::greedy_mesh_chunk_split;
use tessel_core::{
    AppMode, ChunkCoord, NodeId, Palette, PixelDirtyQuery, SceneState, ViewportBackgroundMode,
    ViewportShadingMode, VoxelCoord, PIXEL_TILE_SIZE,
};

use crate::background_pass::BackgroundPass;
use crate::camera::{GizmoAxis, OrbitCamera, TransformGizmoMode};
use crate::error::RenderError;
use crate::grid_pass::GridPass;
use crate::mesh_pass::MeshPass;
use crate::overlay_pass::{OverlayPass, PlacementGhost};
use crate::pixel_pass::{PixelCamera2D, PixelPass};
use crate::post_process_pass::PostProcessPass;
use crate::shadow_pass::{ShadowPass, ShadowUniform};
use crate::vertex::{srgb_rgb_to_linear, StudioVertex3D};

/// Converts an sRGB `[r, g, b]` color (`0.0..=1.0`) to a linear `wgpu::Color` for clear ops.
fn srgb_rgb_to_wgpu_clear_color(rgb: [f32; 3]) -> wgpu::Color {
    let lin = srgb_rgb_to_linear(rgb, [0.0, 0.0, 0.0]);
    wgpu::Color {
        r: f64::from(lin[0]),
        g: f64::from(lin[1]),
        b: f64::from(lin[2]),
        a: 1.0,
    }
}

pub const VIEWPORT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
pub const HDR_VIEWPORT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Default upper bound for synchronous GPU-to-CPU viewport readback before timing out.
pub const DEFAULT_READBACK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PixelUploadState {
    scene_uid: u64,
    tracker_uid: u64,
    node_id: tessel_core::NodeId,
    width: u32,
    height: u32,
    active_frame: usize,
    onion_skin: bool,
    onion_hash: u64,
    palette_hash: u64,
}

fn fnv1a_step(mut h: u64, byte: u8) -> u64 {
    h ^= u64::from(byte);
    h.wrapping_mul(0x1000_0000_01b3)
}

fn hash_palette_rgba(palette: &Palette) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for raw in 1u8..=255 {
        if let Ok(idx) = tessel_core::PaletteIndex::new(raw) {
            if let Some(entry) = palette.get(idx) {
                h = fnv1a_step(h, raw);
                h = fnv1a_step(h, entry.color.r);
                h = fnv1a_step(h, entry.color.g);
                h = fnv1a_step(h, entry.color.b);
                h = fnv1a_step(h, entry.color.a);
            }
        }
    }
    h
}

fn hash_onion_settings(s: tessel_core::OnionSkinSettings) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.prev_color {
        h = fnv1a_step(h, b);
    }
    for b in s.next_color {
        h = fnv1a_step(h, b);
    }
    for b in s.opacity.to_bits().to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    h = fnv1a_step(h, s.prev_frames);
    h = fnv1a_step(h, s.next_frames);
    h
}

fn fnv1a_u64(mut h: u64, val: u64) -> u64 {
    for b in val.to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    h
}

fn fnv1a_f32(mut h: u64, val: f32) -> u64 {
    for b in val.to_bits().to_le_bytes() {
        h = fnv1a_step(h, b);
    }
    h
}

fn hash_mat4(mut h: u64, mat: &glam::Mat4) -> u64 {
    for v in mat.to_cols_array() {
        for b in v.to_bits().to_le_bytes() {
            h = fnv1a_step(h, b);
        }
    }
    h
}

fn hash_palette_transmission(palette: &Palette) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for raw in 1u8..=255 {
        if let Ok(idx) = tessel_core::PaletteIndex::new(raw) {
            if let Some(entry) = palette.get(idx) {
                if entry.transmission > 0.0 {
                    h = fnv1a_step(h, raw);
                    h = fnv1a_f32(h, entry.transmission);
                }
            }
        }
    }
    h
}

fn hash_skin_matrices(mats: Option<&Vec<glam::Mat4>>) -> u64 {
    let Some(mats) = mats else {
        return 0;
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv1a_u64(h, mats.len() as u64);
    for m in mats {
        h = hash_mat4(h, m);
    }
    h
}

fn hash_rig_skin_config(rig: Option<&tessel_core::CharacterRig>) -> u64 {
    let Some(rig) = rig else {
        return 0;
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    h = fnv1a_u64(h, rig.bones.len() as u64);
    for bone in &rig.bones {
        h = fnv1a_u64(h, u64::from(bone.id.0));
        h = fnv1a_u64(h, bone.parent.map_or(u64::MAX, |p| u64::from(p.0)));
        h = fnv1a_step(h, u8::from(bone.deform));
        for b in bone.name.as_bytes() {
            h = fnv1a_step(h, *b);
        }
        for v in [
            bone.rest_local.translation.x,
            bone.rest_local.translation.y,
            bone.rest_local.translation.z,
            bone.rest_local.rotation.x,
            bone.rest_local.rotation.y,
            bone.rest_local.rotation.z,
            bone.rest_local.rotation.w,
            bone.rest_local.scale.x,
            bone.rest_local.scale.y,
            bone.rest_local.scale.z,
        ] {
            h = fnv1a_f32(h, v);
        }
    }
    h
}

fn hash_node_skin_binding(rig: Option<&tessel_core::CharacterRig>, node_id: NodeId) -> u64 {
    let Some(rig) = rig else {
        return 0;
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for binding in &rig.bindings {
        if binding.node_id == node_id {
            h = fnv1a_u64(h, u64::from(binding.bone_id.0));
        }
    }
    if let Some(mask) = rig.node_bone_masks.get(&node_id) {
        h = fnv1a_step(h, 1);
        h = fnv1a_u64(h, mask.len() as u64);
        for bid in mask {
            h = fnv1a_u64(h, u64::from(bid.0));
        }
    } else {
        h = fnv1a_step(h, 0);
    }
    h
}

fn hash_morph_weights(scene: &SceneState, node_id: NodeId, mesh: &tessel_core::LowPolyMesh) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let rig_weights = scene
        .character_rig
        .as_ref()
        .filter(|r| !r.morph_weights.is_empty());
    for morph in &mesh.morphs {
        let w = rig_weights
            .and_then(|rig| {
                rig.morph_weights
                    .get(&(node_id, morph.name.clone()))
                    .copied()
            })
            .unwrap_or(morph.default_weight);
        h = fnv1a_f32(h, w);
    }
    h
}

fn make_chunk_draw_id(node_id: NodeId, cc: ChunkCoord) -> u64 {
    let mut h: u64 = 0x9e37_79b9_7f4a_7c15;
    h = fnv1a_u64(h, node_id.0);
    h = fnv1a_u64(h, cc.x as i64 as u64);
    h = fnv1a_u64(h, cc.y as i64 as u64);
    h = fnv1a_u64(h, cc.z as i64 as u64);
    // Bit 63 = 1 distinguishes translucent voxel chunk draw IDs from low-poly node draw IDs.
    (h | (1u64 << 63)).max(1)
}

fn make_lowpoly_draw_id(node_id: NodeId) -> u64 {
    // Bit 63 = 0 for low-poly node draw IDs (never collides with chunk draw IDs or 0).
    (node_id.0 & !(1u64 << 63)).max(1)
}

fn compute_bounds_of(verts: &[StudioVertex3D]) -> ([f32; 3], [f32; 3]) {
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    for v in verts {
        for axis in 0..3 {
            bmin[axis] = bmin[axis].min(v.position[axis]);
            bmax[axis] = bmax[axis].max(v.position[axis]);
        }
    }
    (bmin, bmax)
}

fn merge_bounds(dst: &mut ([f32; 3], [f32; 3]), src: ([f32; 3], [f32; 3])) {
    for axis in 0..3 {
        dst.0[axis] = dst.0[axis].min(src.0[axis]);
        dst.1[axis] = dst.1[axis].max(src.1[axis]);
    }
}

struct CachedVoxelChunk {
    fingerprint: u64,
    opaque_vertices: Vec<StudioVertex3D>,
    opaque_indices: Vec<u32>,
    has_translucent: bool,
    bounds: ([f32; 3], [f32; 3]),
}

struct CachedLowPolyNode {
    fingerprint: u64,
    is_custom: bool,
    has_geometry: bool,
    palette_vertices: Vec<StudioVertex3D>,
    palette_indices: Vec<u32>,
    bounds: ([f32; 3], [f32; 3]),
}

/// `(scene_uid, render_settings_gen, lighting_gen, transform_gen)` key enabling O(1) reuse
/// of `hash_render_settings(scene)` across frames when render/lighting/transform state is unchanged (`MF4a`).
type RenderSettingsCacheKey = (u64, u64, u64, u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ViewportFrameCacheKey {
    size: (u32, u32),
    active_mode: AppMode,
    has_active_pixel_canvas: bool,
    geometry_sync_generation: u64,
    overlay_generation: u64,
    render_preview: bool,
    draft_mode: bool,
    shading_mode: ViewportShadingMode,
    camera_hash: u64,
    light_hash: u64,
    render_settings_hash: u64,
}

fn hash_camera_3d(cam: &OrbitCamera) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [
        cam.target.x,
        cam.target.y,
        cam.target.z,
        cam.yaw,
        cam.pitch,
        cam.distance,
        cam.fov_y_radians,
        cam.near,
        cam.far,
    ] {
        h = fnv1a_f32(h, v);
    }
    h = fnv1a_step(h, u8::from(cam.orthographic));
    h
}

fn hash_camera_2d(cam: &PixelCamera2D, ppp: f32) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [cam.pan[0], cam.pan[1], cam.zoom, ppp] {
        h = fnv1a_f32(h, v);
    }
    h = fnv1a_step(h, u8::from(cam.show_grid));
    h
}

fn hash_render_settings(scene: &SceneState) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let e = &scene.environment;
    h = fnv1a_step(h, e.background_mode as u8);
    h = fnv1a_step(h, e.sky_preset as u8);
    for v in [
        e.background_color[0],
        e.background_color[1],
        e.background_color[2],
        e.background_secondary_color[0],
        e.background_secondary_color[1],
        e.background_secondary_color[2],
        e.sky_sun_glow,
        e.sky_horizon_color[0],
        e.sky_horizon_color[1],
        e.sky_horizon_color[2],
        e.sky_zenith_color[0],
        e.sky_zenith_color[1],
        e.sky_zenith_color[2],
        e.ibl_intensity,
        e.ibl_rotation_deg,
        e.hemisphere_sky_color[0],
        e.hemisphere_sky_color[1],
        e.hemisphere_sky_color[2],
        e.hemisphere_ground_color[0],
        e.hemisphere_ground_color[1],
        e.hemisphere_ground_color[2],
        e.hemisphere_intensity,
        e.grid_spacing,
        e.grid_opacity,
        e.grid_color[0],
        e.grid_color[1],
        e.grid_color[2],
        e.ground_shadow_opacity,
        e.pedestal_color[0],
        e.pedestal_color[1],
        e.pedestal_color[2],
        e.shadow_softness,
        e.shadow_bias,
        e.shadow_normal_bias,
    ] {
        h = fnv1a_f32(h, v);
    }
    h = fnv1a_step(h, u8::from(e.ibl_enabled));
    h = fnv1a_step(h, u8::from(e.show_grid));
    h = fnv1a_step(h, u8::from(e.show_ground_shadow));
    let l = &scene.lighting;
    for v in [
        l.shadow_strength,
        l.key_light_color[0],
        l.key_light_color[1],
        l.key_light_color[2],
        l.key_intensity,
        l.ambient_intensity,
        l.fill_intensity,
        l.rim_intensity,
    ] {
        h = fnv1a_f32(h, v);
    }
    let p = &scene.post_process;
    for v in [
        p.bloom_threshold,
        p.bloom_intensity,
        p.bloom_radius,
        p.exposure,
        p.fog_color[0],
        p.fog_color[1],
        p.fog_color[2],
        p.fog_density,
        p.fog_start,
        p.fog_height_falloff,
    ] {
        h = fnv1a_f32(h, v);
    }
    h = fnv1a_step(h, u8::from(p.bloom_enabled));
    h = fnv1a_step(h, u8::from(p.allow_post_process_in_npr));
    h = fnv1a_step(h, u8::from(p.aces_enabled));
    h = fnv1a_step(h, u8::from(p.fog_enabled));
    let s = &scene.sumie;
    for v in [
        s.outline_width,
        s.paper_grain,
        s.ink_rim_strength,
        s.specular_strength,
        s.ink_color[0],
        s.ink_color[1],
        s.ink_color[2],
        s.band_thresholds[0],
        s.band_thresholds[1],
        s.paper_grain_scale,
        s.ink_rim_power,
        s.outline_distance_scale,
    ] {
        h = fnv1a_f32(h, v);
    }
    h = fnv1a_step(h, scene.lookdev_preset as u8);
    let (active_lights, light_count) = tessel_core::select_active_scene_lights(scene);
    h = fnv1a_u64(h, light_count as u64);
    for entry in active_lights.iter().take(light_count).flatten() {
        h = fnv1a_u64(h, entry.node_id.0);
        h = fnv1a_step(h, entry.light.kind as u8);
        for v in [
            entry.world_position.x,
            entry.world_position.y,
            entry.world_position.z,
            entry.world_direction.x,
            entry.world_direction.y,
            entry.world_direction.z,
            entry.light.color[0],
            entry.light.color[1],
            entry.light.color[2],
            entry.light.intensity,
            entry.light.range,
            entry.light.inner_cone_deg,
            entry.light.outer_cone_deg,
        ] {
            h = fnv1a_f32(h, v);
        }
    }
    h
}

/// Per-frame render options controlling preview overlays and lightweight Draft mode.
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewportRenderOptions {
    pub render_preview: bool,
    pub draft_mode: bool,
}

/// Owns the offscreen viewport render targets and orchestrates 2D/3D HDR + post-process passes.
pub struct ViewportRenderer {
    size: (u32, u32),
    sample_count: u32,
    color_texture: wgpu::Texture,
    color_view: wgpu::TextureView,
    hdr_color_texture: wgpu::Texture,
    hdr_color_view: wgpu::TextureView,
    opaque_copy_texture: wgpu::Texture,
    opaque_copy_view: wgpu::TextureView,
    msaa_hdr_color_texture: Option<wgpu::Texture>,
    msaa_hdr_color_view: Option<wgpu::TextureView>,
    depth_texture: wgpu::Texture,
    depth_view: wgpu::TextureView,
    background_pass: BackgroundPass,
    grid_pass: GridPass,
    shadow_pass: ShadowPass,
    mesh_pass: MeshPass,
    post_process_pass: PostProcessPass,
    overlay_pass: OverlayPass,
    pixel_pass: PixelPass,
    last_uploaded_scene_uid: u64,
    last_uploaded_revision: u64,
    last_uploaded_shading_mode: ViewportShadingMode,
    last_pixel_cache_key: Option<(u64, u64, Option<tessel_core::NodeId>)>,
    last_pixel_upload_state: Option<PixelUploadState>,
    last_pixel_dirty_seq: u64,
    pixel_full_upload_count: u64,
    pixel_partial_upload_count: u64,
    has_active_pixel_canvas: bool,
    last_playback_time_bits: Option<u32>,
    last_hover_voxel: Option<VoxelCoord>,
    last_gizmo_axis: Option<GizmoAxis>,
    gizmo_mode: TransformGizmoMode,
    last_gizmo_mode: TransformGizmoMode,
    show_gizmo: bool,
    last_show_gizmo: bool,
    placement_ghost: Option<PlacementGhost>,
    last_placement_ghost: Option<PlacementGhost>,
    last_light_angles: (f32, f32),
    scene_bounds: ([f32; 3], [f32; 3]),
    cached_voxel_chunks: HashMap<(NodeId, ChunkCoord), CachedVoxelChunk>,
    cached_lowpoly_nodes: HashMap<NodeId, CachedLowPolyNode>,
    last_batched_opaque_fp: Option<u64>,
    voxel_chunk_rebuild_count: u64,
    lowpoly_node_rebuild_count: u64,
    geometry_sync_generation: u64,
    overlay_generation: u64,
    cached_render_settings_hash: Cell<Option<(RenderSettingsCacheKey, u64)>>,
    render_settings_hash_compute_count: Cell<u64>,
    last_rendered_frame_key: Cell<Option<ViewportFrameCacheKey>>,
    viewport_render_count: Cell<u64>,
    scratch_vertices: Vec<StudioVertex3D>,
    scratch_indices: Vec<u32>,
    scratch_pixel_rgba: Vec<u8>,
    scratch_onion_rgba: Vec<u8>,
    scratch_onion_accum: Vec<u8>,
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
        let mesh_pass = MeshPass::new(
            device,
            HDR_VIEWPORT_FORMAT,
            DEPTH_FORMAT,
            sample_count,
            &opaque_copy_view,
        );
        let post_process_pass =
            PostProcessPass::new(device, VIEWPORT_FORMAT, safe_size, &hdr_color_view);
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
            post_process_pass,
            overlay_pass,
            pixel_pass,
            last_uploaded_scene_uid: 0,
            last_uploaded_revision: u64::MAX,
            last_uploaded_shading_mode: ViewportShadingMode::Pbr,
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
            placement_ghost: None,
            last_placement_ghost: None,
            last_light_angles: (f32::NAN, f32::NAN),
            scene_bounds: ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
            cached_voxel_chunks: HashMap::new(),
            cached_lowpoly_nodes: HashMap::new(),
            last_batched_opaque_fp: None,
            voxel_chunk_rebuild_count: 0,
            lowpoly_node_rebuild_count: 0,
            geometry_sync_generation: 1,
            overlay_generation: 1,
            cached_render_settings_hash: Cell::new(None),
            render_settings_hash_compute_count: Cell::new(0),
            last_rendered_frame_key: Cell::new(None),
            viewport_render_count: Cell::new(0),
            scratch_vertices: Vec::new(),
            scratch_indices: Vec::new(),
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

    /// Number of full viewport render executions (excluding skipped cached frames) (`A3` telemetry/tests).
    pub fn viewport_render_count(&self) -> u64 {
        self.viewport_render_count.get()
    }

    /// Number of times `hash_render_settings` was recomputed on generation cache miss (`MF4a` telemetry/tests).
    pub fn render_settings_hash_compute_count(&self) -> u64 {
        self.render_settings_hash_compute_count.get()
    }

    /// O(1) generation-counter lookup for `hash_render_settings(scene)` (`MF4a`).
    /// Recomputes the FNV-1a hash only when `(scene_uid, render_settings_gen, lighting_gen, transform_gen)` changes.
    fn resolve_render_settings_hash(&self, scene: &SceneState) -> u64 {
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

    /// Number of individual low-poly nodes re-triangulated (`A3` telemetry/tests).
    pub const fn lowpoly_node_rebuild_count(&self) -> u64 {
        self.lowpoly_node_rebuild_count
    }

    /// Number of custom/textured GPU mesh uploads performed (`A3` telemetry/tests).
    pub const fn custom_mesh_upload_count(&self) -> u64 {
        self.mesh_pass.custom_mesh_upload_count()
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
        );
        self.last_uploaded_revision = u64::MAX;
        self.cached_voxel_chunks.clear();
        self.cached_lowpoly_nodes.clear();
        self.last_batched_opaque_fp = None;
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
        self.mesh_pass
            .rebind_opaque_copy(device, &self.opaque_copy_view);
        self.post_process_pass
            .resize(device, next, &self.hdr_color_view);
        self.last_rendered_frame_key.set(None);
        true
    }

    /// Sets the active 3D transform gizmo mode (`Move`, `Rotate`, or `Scale`).
    pub fn set_gizmo_mode(&mut self, mode: TransformGizmoMode) {
        self.gizmo_mode = mode;
    }

    /// Shows or hides the 3D viewport transform gizmo overlay.
    pub fn set_show_gizmo(&mut self, show: bool) {
        self.show_gizmo = show;
    }

    /// Sets or clears the 3D wireframe ghost box shown during interactive object placement.
    pub fn set_placement_ghost(&mut self, ghost: Option<PlacementGhost>) {
        self.placement_ghost = ghost;
    }

    pub fn sync_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
    ) {
        self.sync_scene_with_draft(device, queue, scene, hover_voxel, active_gizmo_axis, false);
    }

    /// Synchronizes scene geometry to GPU buffers. When `draft_mode` is `true`, forces 1x MSAA
    /// so lightweight offscreen previews skip 4x multisample allocation and resolve overhead.
    pub fn sync_scene_with_draft(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
        hover_voxel: Option<VoxelCoord>,
        active_gizmo_axis: Option<GizmoAxis>,
        draft_mode: bool,
    ) {
        let is_pixel_mode = scene.active_mode == AppMode::Pixel;
        let requested_msaa = if is_pixel_mode || draft_mode {
            1
        } else {
            scene.npr_look.msaa_samples
        };
        let msaa_changed = if is_pixel_mode {
            false
        } else {
            self.set_sample_count(device, requested_msaa)
        };
        let playback_time_bits = scene
            .character_rig
            .as_ref()
            .map(|r| r.playback_time.to_bits());
        let shading_needs_outline_changed = (self.last_uploaded_shading_mode
            == ViewportShadingMode::NprSumie)
            != (scene.shading_mode == ViewportShadingMode::NprSumie);
        let scene_changed = msaa_changed
            || shading_needs_outline_changed
            || self.last_uploaded_scene_uid != scene.scene_uid()
            || self.last_uploaded_revision != scene.revision
            || self.last_playback_time_bits != playback_time_bits
            || scene.dirty_viewport;
        if !is_pixel_mode {
            let hover_changed = self.last_hover_voxel != hover_voxel;
            let gizmo_changed = self.last_gizmo_axis != active_gizmo_axis
                || self.last_gizmo_mode != self.gizmo_mode
                || self.last_show_gizmo != self.show_gizmo;
            let ghost_changed = self.last_placement_ghost != self.placement_ghost;
            let light_angles = (scene.light_azimuth, scene.light_elevation);
            let light_changed = self.last_light_angles != light_angles;
            if scene_changed || hover_changed || gizmo_changed || ghost_changed || light_changed {
                self.overlay_pass.update_lines(
                    device,
                    queue,
                    scene,
                    hover_voxel,
                    active_gizmo_axis,
                    self.gizmo_mode,
                    self.show_gizmo,
                    self.placement_ghost,
                );
                self.last_hover_voxel = hover_voxel;
                self.last_gizmo_axis = active_gizmo_axis;
                self.last_gizmo_mode = self.gizmo_mode;
                self.last_show_gizmo = self.show_gizmo;
                self.last_placement_ghost = self.placement_ghost;
                self.last_light_angles = light_angles;
                self.overlay_generation = self.overlay_generation.saturating_add(1);
            }
        }
        const SHRINK_THRESHOLD_BYTES: usize = 4 * 1024 * 1024;
        if scene.active_mode != AppMode::Pixel {
            if self.scratch_pixel_rgba.capacity() > SHRINK_THRESHOLD_BYTES {
                self.scratch_pixel_rgba.clear();
                self.scratch_pixel_rgba.shrink_to_fit();
            }
            if self.scratch_onion_rgba.capacity() > SHRINK_THRESHOLD_BYTES {
                self.scratch_onion_rgba.clear();
                self.scratch_onion_rgba.shrink_to_fit();
            }
            if self.scratch_onion_accum.capacity() > SHRINK_THRESHOLD_BYTES {
                self.scratch_onion_accum.clear();
                self.scratch_onion_accum.shrink_to_fit();
            }
        }
        let active_pixel_node = scene.active_pixel_node();
        let pixel_key = (scene.scene_uid(), scene.revision, active_pixel_node);
        let pixel_needs_sync = scene.active_mode == AppMode::Pixel
            && (self.last_pixel_cache_key != Some(pixel_key) || scene.dirty_viewport);
        if !scene_changed && !pixel_needs_sync {
            return;
        }
        if pixel_needs_sync {
            if let Some((node_id, canvas)) =
                active_pixel_node.and_then(|id| scene.pixel_canvases.get(&id).map(|c| (id, c)))
            {
                let cur_state = PixelUploadState {
                    scene_uid: scene.scene_uid(),
                    tracker_uid: canvas.dirty_tracker_uid(),
                    node_id,
                    width: canvas.width,
                    height: canvas.height,
                    active_frame: canvas.active_frame,
                    onion_skin: canvas.onion_skin,
                    onion_hash: hash_onion_settings(canvas.onion_skin_settings),
                    palette_hash: hash_palette_rgba(&scene.palette),
                };
                let same_canvas_state = self.last_pixel_upload_state == Some(cur_state);
                let dirty_query = if same_canvas_state && self.has_active_pixel_canvas {
                    canvas.dirty_since(self.last_pixel_dirty_seq)
                } else {
                    PixelDirtyQuery::Full
                };

                let total_area = u64::from(canvas.width) * u64::from(canvas.height);
                match dirty_query {
                    PixelDirtyQuery::Clean => {}
                    PixelDirtyQuery::Rect(rect) if rect.area().saturating_mul(2) < total_area => {
                        let tiles = rect.split_into_tiles(PIXEL_TILE_SIZE);
                        let mut upload_ok = true;
                        for tile in tiles {
                            canvas.composite_viewport_rgba_rect_with_scratches(
                                tile,
                                &scene.palette,
                                &mut self.scratch_pixel_rgba,
                                &mut self.scratch_onion_rgba,
                                &mut self.scratch_onion_accum,
                            );
                            if let Err(err) = self.pixel_pass.upload_canvas_region(
                                queue,
                                tile.x,
                                tile.y,
                                tile.width,
                                tile.height,
                                &self.scratch_pixel_rgba,
                            ) {
                                tracing::warn!(
                                    error = %err,
                                    "Skipping partial pixel tile GPU upload"
                                );
                                upload_ok = false;
                                break;
                            }
                        }
                        if upload_ok {
                            self.has_active_pixel_canvas = true;
                            self.pixel_partial_upload_count =
                                self.pixel_partial_upload_count.saturating_add(1);
                            self.last_pixel_upload_state = Some(cur_state);
                            self.last_pixel_dirty_seq = canvas.dirty_seq();
                            self.geometry_sync_generation =
                                self.geometry_sync_generation.saturating_add(1);
                        } else {
                            self.has_active_pixel_canvas = false;
                            self.last_pixel_upload_state = None;
                            self.geometry_sync_generation =
                                self.geometry_sync_generation.saturating_add(1);
                        }
                    }
                    PixelDirtyQuery::Rect(_) | PixelDirtyQuery::Full => {
                        canvas.composite_viewport_rgba_with_scratches(
                            &scene.palette,
                            &mut self.scratch_pixel_rgba,
                            &mut self.scratch_onion_rgba,
                            &mut self.scratch_onion_accum,
                        );
                        if self.scratch_pixel_rgba.capacity() > SHRINK_THRESHOLD_BYTES
                            && self.scratch_pixel_rgba.len().saturating_mul(4)
                                < self.scratch_pixel_rgba.capacity()
                        {
                            self.scratch_pixel_rgba.shrink_to_fit();
                        }
                        for buf in [&mut self.scratch_onion_rgba, &mut self.scratch_onion_accum] {
                            if !canvas.onion_skin && buf.capacity() > SHRINK_THRESHOLD_BYTES {
                                buf.clear();
                                buf.shrink_to_fit();
                            } else if buf.capacity() > SHRINK_THRESHOLD_BYTES
                                && buf.len().saturating_mul(4) < buf.capacity()
                            {
                                buf.shrink_to_fit();
                            }
                        }
                        match self.pixel_pass.upload_canvas(
                            device,
                            queue,
                            canvas.width,
                            canvas.height,
                            &self.scratch_pixel_rgba,
                        ) {
                            Ok(()) => {
                                self.has_active_pixel_canvas = true;
                                self.pixel_full_upload_count =
                                    self.pixel_full_upload_count.saturating_add(1);
                                self.last_pixel_upload_state = Some(cur_state);
                                self.last_pixel_dirty_seq = canvas.dirty_seq();
                                self.geometry_sync_generation =
                                    self.geometry_sync_generation.saturating_add(1);
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "Skipping pixel canvas GPU upload");
                                self.has_active_pixel_canvas = false;
                                self.last_pixel_upload_state = None;
                                self.geometry_sync_generation =
                                    self.geometry_sync_generation.saturating_add(1);
                            }
                        }
                    }
                }
            } else {
                self.has_active_pixel_canvas = false;
                self.last_pixel_upload_state = None;
                self.last_pixel_dirty_seq = 0;
                self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
                for buf in [
                    &mut self.scratch_pixel_rgba,
                    &mut self.scratch_onion_rgba,
                    &mut self.scratch_onion_accum,
                ] {
                    if buf.capacity() > SHRINK_THRESHOLD_BYTES {
                        buf.clear();
                        buf.shrink_to_fit();
                    }
                }
            }
            self.last_pixel_cache_key = Some(pixel_key);
        }
        // Mode-gated 3D sync: skip 3D meshing & GPU buffer uploads while editing in 2D Pixel mode (`A3`).
        if !scene_changed || is_pixel_mode {
            return;
        }
        if self.last_uploaded_scene_uid != scene.scene_uid() {
            self.cached_voxel_chunks.clear();
            self.cached_lowpoly_nodes.clear();
            self.last_batched_opaque_fp = None;
        }
        self.last_uploaded_scene_uid = scene.scene_uid();
        self.last_uploaded_shading_mode = scene.shading_mode;
        self.last_playback_time_bits = playback_time_bits;
        self.mesh_pass.upload_palette(queue, &scene.palette);

        let skin_solver = scene
            .character_rig
            .as_ref()
            .and_then(|r| tessel_core::AutoSkinSolver::from_rig(r, 1.0));
        let skin_mats = skin_solver
            .as_ref()
            .zip(scene.character_rig.as_ref())
            .map(|(solver, rig)| solver.skin_matrices(rig));
        let skin_mats_hash = hash_skin_matrices(skin_mats.as_ref());
        let rig_skin_config_hash = hash_rig_skin_config(scene.character_rig.as_ref());
        let palette_trans_hash = hash_palette_transmission(&scene.palette);
        let need_outline_normals = scene.shading_mode == ViewportShadingMode::NprSumie;

        let is_visible = |node_id: tessel_core::NodeId| -> bool {
            let mut curr = Some(node_id);
            let mut visited = 0usize;
            while let Some(nid) = curr {
                if visited >= tessel_core::MAX_NODE_HIERARCHY_DEPTH {
                    break;
                }
                visited += 1;
                let vis = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.node_visibility.get(&nid).copied())
                    .unwrap_or_else(|| scene.nodes.get(&nid).map(|n| n.visible).unwrap_or(true));
                if !vis {
                    return false;
                }
                curr = scene.nodes.get(&nid).and_then(|n| n.parent);
            }
            true
        };
        let rig_pose_mats = scene
            .character_rig
            .as_ref()
            .filter(|r| !r.node_parent_overrides.is_empty())
            .map(|r| (r.world_pose_matrices(), r.world_rest_matrices()));
        let effective_node_world = |node_id: tessel_core::NodeId| -> (glam::Mat4, bool) {
            let Some((world_mats, rest_mats)) = &rig_pose_mats else {
                return (scene.node_world_matrix(node_id), false);
            };
            let Some(rig) = scene.character_rig.as_ref() else {
                return (scene.node_world_matrix(node_id), false);
            };
            let mut chain = Vec::new();
            let mut curr = Some(node_id);
            while let Some(nid) = curr {
                if chain.len() >= tessel_core::MAX_NODE_HIERARCHY_DEPTH || chain.contains(&nid) {
                    break;
                }
                let Some(node) = scene.nodes.get(&nid) else {
                    break;
                };
                chain.push(nid);
                curr = node.parent;
            }
            let mut mat = glam::Mat4::IDENTITY;
            let mut overridden = false;
            for nid in chain.into_iter().rev() {
                if let Some(&ps_key) = rig.node_parent_overrides.get(&nid) {
                    let base_mat = scene.node_world_matrix(nid);
                    mat = tessel_core::CharacterRig::compute_node_override_matrix(
                        ps_key, base_mat, world_mats, rest_mats,
                    );
                    overridden = true;
                } else if let Some(node) = scene.nodes.get(&nid) {
                    let mut tr = node.transform;
                    if let Some(delta) = rig.node_transform_overrides.get(&nid) {
                        tr.translation += delta.translation;
                        tr.rotation =
                            tessel_core::safe_quat_normalize(tr.rotation * delta.rotation);
                        tr.scale *= delta.scale;
                    }
                    mat *= glam::Mat4::from_scale_rotation_translation(
                        tr.scale,
                        tessel_core::safe_quat_normalize(tr.rotation),
                        tr.translation,
                    );
                }
            }
            (mat, overridden)
        };

        let mut custom_items = Vec::new();
        let mut scene_bounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        let mut live_voxel_chunks: HashSet<(NodeId, ChunkCoord)> = HashSet::new();
        let mut live_lowpoly_nodes: HashSet<NodeId> = HashSet::new();
        let mut ordered_opaque_chunks: Vec<(NodeId, ChunkCoord)> = Vec::new();
        let mut ordered_palette_nodes: Vec<NodeId> = Vec::new();
        let mut batched_opaque_fp: u64 =
            fnv1a_step(0xcbf2_9ce4_8422_2325, u8::from(need_outline_normals));

        for (node_id, vol) in &scene.voxel_volumes {
            let visible = is_visible(*node_id);
            if !visible || vol.is_empty() {
                continue;
            }
            let (node_mat, has_parent_override) = effective_node_world(*node_id);
            let skip_skin = has_parent_override
                || !scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.should_skin_node(*node_id));
            let normal_mat = if node_mat.determinant().abs() > 1e-8 {
                node_mat.inverse().transpose()
            } else {
                glam::Mat4::IDENTITY
            };
            let rest_node_mat = scene.node_rest_world_matrix(*node_id);
            let node_skin_fp = if skip_skin || skin_solver.is_none() {
                0
            } else {
                let mut sh = fnv1a_u64(skin_mats_hash, rig_skin_config_hash);
                sh = fnv1a_u64(
                    sh,
                    hash_node_skin_binding(scene.character_rig.as_ref(), *node_id),
                );
                sh
            };
            let mut base_fp = 0xcbf2_9ce4_8422_2325u64;
            base_fp = fnv1a_u64(base_fp, palette_trans_hash);
            base_fp = fnv1a_f32(base_fp, scene.unit_scale);
            base_fp = hash_mat4(base_fp, &node_mat);
            base_fp = fnv1a_u64(base_fp, node_skin_fp);
            if !skip_skin && skin_solver.is_some() {
                base_fp = hash_mat4(base_fp, &rest_node_mat);
            }
            let node_ov = scene
                .node_material_overrides
                .get(node_id)
                .copied()
                .unwrap_or_default();
            let node_override_vec = [
                node_ov.color_tint[0],
                node_ov.color_tint[1],
                node_ov.color_tint[2],
                node_ov.roughness_offset,
            ];
            for v in node_override_vec {
                base_fp = fnv1a_f32(base_fp, v);
            }
            base_fp = fnv1a_step(base_fp, u8::from(need_outline_normals));

            let voxel_vc = [
                node_ov.color_tint[0],
                node_ov.color_tint[1],
                node_ov.color_tint[2],
                1.0,
            ];
            let transform_voxel_vertex = |v: tessel_core::VoxelVertex| -> StudioVertex3D {
                let u = (f32::from(v.palette_index.get()) + 0.5) / 256.0;
                let mut wp = node_mat.transform_point3(glam::Vec3::from_array(v.position));
                let mut wn = normal_mat
                    .transform_vector3(glam::Vec3::from_array(v.normal))
                    .normalize_or_zero();
                if !skip_skin {
                    if let (Some(solver), Some(mats)) = (&skin_solver, &skin_mats) {
                        let rest_wp =
                            rest_node_mat.transform_point3(glam::Vec3::from_array(v.position));
                        let w = solver.weights_for_vertex(Some(*node_id), rest_wp);
                        let (sp, sn) = solver.deform_point_normal(mats, w, wp, wn);
                        wp = sp;
                        wn = sn;
                    }
                }
                StudioVertex3D {
                    position: wp.to_array(),
                    normal: wn.to_array(),
                    palette_uv: [u, 0.5],
                    ao: v.ao,
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    outline_normal: wn.to_array(),
                    surface_uv: [0.0, 0.0],
                    vertex_color: voxel_vc,
                }
            };

            for &cc in vol.chunks().keys() {
                let chunk_key = (*node_id, cc);
                live_voxel_chunks.insert(chunk_key);
                let chunk_fp = fnv1a_u64(base_fp, vol.chunk_version(cc));
                let draw_id = make_chunk_draw_id(*node_id, cc);
                let opaque_custom_draw_id = draw_id ^ (1u64 << 62);
                let needs_opaque_custom = node_ov.roughness_offset.abs() > 1e-5;
                let cache_hit = self
                    .cached_voxel_chunks
                    .get(&chunk_key)
                    .is_some_and(|c| c.fingerprint == chunk_fp);

                if !cache_hit {
                    self.voxel_chunk_rebuild_count =
                        self.voxel_chunk_rebuild_count.saturating_add(1);
                    let split = greedy_mesh_chunk_split(vol, cc, &scene.palette, scene.unit_scale);
                    let opaque_verts: Vec<StudioVertex3D> = split
                        .opaque
                        .vertices
                        .into_iter()
                        .map(&transform_voxel_vertex)
                        .collect();
                    let trans_verts: Vec<StudioVertex3D> = split
                        .translucent
                        .vertices
                        .into_iter()
                        .map(&transform_voxel_vertex)
                        .collect();
                    let mut cbounds = compute_bounds_of(&opaque_verts);
                    merge_bounds(&mut cbounds, compute_bounds_of(&trans_verts));
                    let has_translucent =
                        !trans_verts.is_empty() && !split.translucent.indices.is_empty();
                    if has_translucent {
                        custom_items.push(crate::mesh_pass::CustomMeshUpload {
                            cache_id: draw_id,
                            cache_fingerprint: chunk_fp,
                            texture: None,
                            normal_map: None,
                            ao_map: None,
                            matcap_map: None,
                            face_sdf_map: None,
                            hatching_ramp_map: None,
                            material: tessel_core::MeshMaterial::default(),
                            node_override: [1.0, 1.0, 1.0, node_ov.roughness_offset],
                            force_palette_lut: true,
                            vertices: trans_verts,
                            indices: split.translucent.indices,
                        });
                    }
                    let has_opaque = !opaque_verts.is_empty() && !split.opaque.indices.is_empty();
                    let (stored_opaque_verts, stored_opaque_indices) =
                        if needs_opaque_custom && has_opaque {
                            custom_items.push(crate::mesh_pass::CustomMeshUpload {
                                cache_id: opaque_custom_draw_id,
                                cache_fingerprint: chunk_fp,
                                texture: None,
                                normal_map: None,
                                ao_map: None,
                                matcap_map: None,
                                face_sdf_map: None,
                                hatching_ramp_map: None,
                                material: tessel_core::MeshMaterial::default(),
                                node_override: [1.0, 1.0, 1.0, node_ov.roughness_offset],
                                force_palette_lut: false,
                                vertices: opaque_verts,
                                indices: split.opaque.indices,
                            });
                            (Vec::new(), Vec::new())
                        } else {
                            (opaque_verts, split.opaque.indices)
                        };
                    self.cached_voxel_chunks.insert(
                        chunk_key,
                        CachedVoxelChunk {
                            fingerprint: chunk_fp,
                            opaque_vertices: stored_opaque_verts,
                            opaque_indices: stored_opaque_indices,
                            has_translucent,
                            bounds: cbounds,
                        },
                    );
                } else if let Some(cached) = self.cached_voxel_chunks.get(&chunk_key) {
                    if cached.has_translucent {
                        custom_items.push(crate::mesh_pass::CustomMeshUpload {
                            cache_id: draw_id,
                            cache_fingerprint: chunk_fp,
                            texture: None,
                            normal_map: None,
                            ao_map: None,
                            matcap_map: None,
                            face_sdf_map: None,
                            hatching_ramp_map: None,
                            material: tessel_core::MeshMaterial::default(),
                            node_override: [1.0, 1.0, 1.0, node_ov.roughness_offset],
                            force_palette_lut: true,
                            vertices: Vec::new(),
                            indices: Vec::new(),
                        });
                    }
                    if needs_opaque_custom && cached.opaque_vertices.is_empty() {
                        custom_items.push(crate::mesh_pass::CustomMeshUpload {
                            cache_id: opaque_custom_draw_id,
                            cache_fingerprint: chunk_fp,
                            texture: None,
                            normal_map: None,
                            ao_map: None,
                            matcap_map: None,
                            face_sdf_map: None,
                            hatching_ramp_map: None,
                            material: tessel_core::MeshMaterial::default(),
                            node_override: [1.0, 1.0, 1.0, node_ov.roughness_offset],
                            force_palette_lut: false,
                            vertices: Vec::new(),
                            indices: Vec::new(),
                        });
                    }
                }

                if let Some(cached) = self.cached_voxel_chunks.get(&chunk_key) {
                    if !cached.opaque_vertices.is_empty() && !cached.opaque_indices.is_empty() {
                        ordered_opaque_chunks.push(chunk_key);
                        batched_opaque_fp = fnv1a_u64(batched_opaque_fp, node_id.0);
                        batched_opaque_fp = fnv1a_u64(batched_opaque_fp, chunk_fp);
                    }
                    merge_bounds(&mut scene_bounds, cached.bounds);
                }
            }
        }
        self.cached_voxel_chunks
            .retain(|k, _| live_voxel_chunks.contains(k));

        for (node_id, mesh) in &scene.lowpoly_meshes {
            let visible = is_visible(*node_id);
            if !visible || mesh.faces.is_empty() {
                continue;
            }
            live_lowpoly_nodes.insert(*node_id);
            let (node_mat, has_parent_override) = effective_node_world(*node_id);
            let skip_skin = has_parent_override
                || !scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.should_skin_node(*node_id));
            let rest_node_mat = scene.node_rest_world_matrix(*node_id);
            let node_skin_fp = if skip_skin || skin_solver.is_none() {
                0
            } else {
                let mut sh = fnv1a_u64(skin_mats_hash, rig_skin_config_hash);
                sh = fnv1a_u64(
                    sh,
                    hash_node_skin_binding(scene.character_rig.as_ref(), *node_id),
                );
                sh
            };
            let morph_fp = hash_morph_weights(scene, *node_id, mesh);
            let mut node_fp = 0xcbf2_9ce4_8422_2325u64;
            node_fp = fnv1a_u64(node_fp, mesh.version());
            node_fp = hash_mat4(node_fp, &node_mat);
            node_fp = fnv1a_u64(node_fp, morph_fp);
            node_fp = fnv1a_u64(node_fp, node_skin_fp);
            if !skip_skin && skin_solver.is_some() {
                node_fp = hash_mat4(node_fp, &rest_node_mat);
            }
            let node_ov = scene
                .node_material_overrides
                .get(node_id)
                .copied()
                .unwrap_or_default();
            let node_override_vec = [
                node_ov.color_tint[0],
                node_ov.color_tint[1],
                node_ov.color_tint[2],
                node_ov.roughness_offset,
            ];
            for v in node_override_vec {
                node_fp = fnv1a_f32(node_fp, v);
            }
            node_fp = fnv1a_step(node_fp, u8::from(need_outline_normals));

            let draw_id = make_lowpoly_draw_id(*node_id);
            let cache_hit = self
                .cached_lowpoly_nodes
                .get(node_id)
                .is_some_and(|c| c.fingerprint == node_fp);

            if !cache_hit {
                self.lowpoly_node_rebuild_count = self.lowpoly_node_rebuild_count.saturating_add(1);
                let normal_mat = if node_mat.determinant().abs() > 1e-8 {
                    node_mat.inverse().transpose()
                } else {
                    glam::Mat4::IDENTITY
                };

                // Apply live morph-target deformations (position + normal deltas) using active rig
                // weight or each morph target's `default_weight`.
                let morphed_mesh = {
                    let has_active_morph = mesh.morphs.iter().any(|m| {
                        let w = scene
                            .character_rig
                            .as_ref()
                            .and_then(|rig| {
                                rig.morph_weights.get(&(*node_id, m.name.clone())).copied()
                            })
                            .unwrap_or(m.default_weight);
                        w.abs() > 1e-5
                    });
                    if !has_active_morph {
                        None
                    } else {
                        let mut deformed: tessel_core::LowPolyMesh = (**mesh).clone();
                        let has_normal_deltas =
                            mesh.morphs.iter().any(|m| !m.normal_deltas.is_empty());
                        let computed_base_normals = if has_normal_deltas {
                            let mut acc = vec![glam::Vec3::ZERO; deformed.vertices.len()];
                            for face in &deformed.faces {
                                if face.vertices.len() < 3 {
                                    continue;
                                }
                                let Some(&i0) = face.vertices.first() else {
                                    continue;
                                };
                                let Some(&p0) = deformed.vertices.get(i0) else {
                                    continue;
                                };
                                for fan in 1..(face.vertices.len() - 1) {
                                    let (Some(&i1), Some(&i2)) =
                                        (face.vertices.get(fan), face.vertices.get(fan + 1))
                                    else {
                                        continue;
                                    };
                                    let (Some(&p1), Some(&p2)) =
                                        (deformed.vertices.get(i1), deformed.vertices.get(i2))
                                    else {
                                        continue;
                                    };
                                    let cross = (p1 - p0).cross(p2 - p0);
                                    if cross.length_squared() > 1e-10 {
                                        acc[i0] += cross;
                                        acc[i1] += cross;
                                        acc[i2] += cross;
                                    }
                                }
                            }
                            for n in &mut acc {
                                *n = n.normalize_or_zero();
                                if n.length_squared() < 1e-6 {
                                    *n = glam::Vec3::Y;
                                }
                            }
                            Some(acc)
                        } else {
                            None
                        };
                        for morph in &mesh.morphs {
                            let w = scene
                                .character_rig
                                .as_ref()
                                .and_then(|rig| {
                                    rig.morph_weights
                                        .get(&(*node_id, morph.name.clone()))
                                        .copied()
                                })
                                .unwrap_or(morph.default_weight);
                            if w.abs() <= 1e-5 {
                                continue;
                            }
                            for (&vi, &delta) in &morph.deltas {
                                if let Some(pos) = deformed.vertices.get_mut(vi) {
                                    *pos += delta * w;
                                }
                            }
                            for (&vi, &nd) in &morph.normal_deltas {
                                let base_n = deformed
                                    .proxy_normals
                                    .get(&vi)
                                    .copied()
                                    .or_else(|| {
                                        computed_base_normals
                                            .as_ref()
                                            .and_then(|bn| bn.get(vi).copied())
                                    })
                                    .unwrap_or(glam::Vec3::Y);
                                deformed
                                    .proxy_normals
                                    .insert(vi, (base_n + nd * w).normalize_or_zero());
                            }
                        }
                        Some(deformed)
                    }
                };
                let active_mesh = morphed_mesh.as_ref().unwrap_or(mesh);
                let tri = active_mesh.to_triangulated_flat();
                let has_custom = active_mesh.texture.is_some()
                    || active_mesh.normal_map.is_some()
                    || active_mesh.ao_map.is_some()
                    || active_mesh.matcap_map.is_some()
                    || active_mesh.face_sdf_map.is_some()
                    || active_mesh.hatching_ramp_map.is_some()
                    || active_mesh.material != tessel_core::MeshMaterial::default()
                    || !node_ov.is_identity();

                let verts = build_lowpoly_studio_vertices(&LowPolyVertexBuildParams {
                    tri: &tri,
                    active_mesh,
                    base_mesh: mesh,
                    node_id: *node_id,
                    node_mat: &node_mat,
                    normal_mat: &normal_mat,
                    rest_node_mat: &rest_node_mat,
                    skin: if skip_skin {
                        None
                    } else {
                        skin_solver.as_ref().zip(skin_mats.as_deref())
                    },
                    has_custom,
                    need_outline_normals,
                });
                let nbounds = compute_bounds_of(&verts);
                let has_geo = !verts.is_empty() && !tri.indices.is_empty();
                if has_custom {
                    if has_geo {
                        custom_items.push(crate::mesh_pass::CustomMeshUpload {
                            cache_id: draw_id,
                            cache_fingerprint: node_fp,
                            texture: mesh.texture.as_ref(),
                            normal_map: mesh.normal_map.as_ref(),
                            ao_map: mesh.ao_map.as_ref(),
                            matcap_map: mesh.matcap_map.as_ref(),
                            face_sdf_map: mesh.face_sdf_map.as_ref(),
                            hatching_ramp_map: mesh.hatching_ramp_map.as_ref(),
                            material: mesh.material,
                            node_override: node_override_vec,
                            force_palette_lut: false,
                            vertices: verts,
                            indices: tri.indices,
                        });
                    }
                    self.cached_lowpoly_nodes.insert(
                        *node_id,
                        CachedLowPolyNode {
                            fingerprint: node_fp,
                            is_custom: true,
                            has_geometry: has_geo,
                            palette_vertices: Vec::new(),
                            palette_indices: Vec::new(),
                            bounds: nbounds,
                        },
                    );
                } else {
                    self.cached_lowpoly_nodes.insert(
                        *node_id,
                        CachedLowPolyNode {
                            fingerprint: node_fp,
                            is_custom: false,
                            has_geometry: has_geo,
                            palette_vertices: verts,
                            palette_indices: tri.indices,
                            bounds: nbounds,
                        },
                    );
                }
            } else if let Some(cached) = self.cached_lowpoly_nodes.get(node_id) {
                if cached.is_custom && cached.has_geometry {
                    custom_items.push(crate::mesh_pass::CustomMeshUpload {
                        cache_id: draw_id,
                        cache_fingerprint: node_fp,
                        texture: mesh.texture.as_ref(),
                        normal_map: mesh.normal_map.as_ref(),
                        ao_map: mesh.ao_map.as_ref(),
                        matcap_map: mesh.matcap_map.as_ref(),
                        face_sdf_map: mesh.face_sdf_map.as_ref(),
                        hatching_ramp_map: mesh.hatching_ramp_map.as_ref(),
                        material: mesh.material,
                        node_override: node_override_vec,
                        force_palette_lut: false,
                        vertices: Vec::new(),
                        indices: Vec::new(),
                    });
                }
            }

            if let Some(cached) = self.cached_lowpoly_nodes.get(node_id) {
                if !cached.is_custom && cached.has_geometry {
                    ordered_palette_nodes.push(*node_id);
                    batched_opaque_fp = fnv1a_u64(batched_opaque_fp, node_id.0);
                    batched_opaque_fp = fnv1a_u64(batched_opaque_fp, node_fp);
                }
                merge_bounds(&mut scene_bounds, cached.bounds);
            }
        }
        self.cached_lowpoly_nodes
            .retain(|k, _| live_lowpoly_nodes.contains(k));

        if self.last_batched_opaque_fp != Some(batched_opaque_fp) {
            self.scratch_vertices.clear();
            self.scratch_indices.clear();
            for chunk_key in &ordered_opaque_chunks {
                if let Some(cached) = self.cached_voxel_chunks.get(chunk_key) {
                    let base = self.scratch_vertices.len() as u32;
                    self.scratch_vertices
                        .extend_from_slice(&cached.opaque_vertices);
                    self.scratch_indices
                        .extend(cached.opaque_indices.iter().map(|&idx| idx + base));
                }
            }
            for node_id in &ordered_palette_nodes {
                if let Some(cached) = self.cached_lowpoly_nodes.get(node_id) {
                    let base = self.scratch_vertices.len() as u32;
                    self.scratch_vertices
                        .extend_from_slice(&cached.palette_vertices);
                    self.scratch_indices
                        .extend(cached.palette_indices.iter().map(|&idx| idx + base));
                }
            }
            if need_outline_normals && !ordered_opaque_chunks.is_empty() {
                fill_smooth_outline_normals(&mut self.scratch_vertices);
            }
            self.mesh_pass.upload_mesh(
                device,
                queue,
                &self.scratch_vertices,
                &self.scratch_indices,
            );
            self.last_batched_opaque_fp = Some(batched_opaque_fp);
        }
        self.mesh_pass
            .upload_custom_meshes(device, queue, &custom_items);

        self.scene_bounds = scene_bounds;
        self.shadow_pass.update_bounds(
            queue,
            &ShadowUniform::from_bounds_with_env(
                scene_bounds.0,
                scene_bounds.1,
                &scene.environment,
            ),
        );
        self.last_uploaded_revision = scene.revision;
        self.geometry_sync_generation = self.geometry_sync_generation.saturating_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        render_preview: bool,
    ) {
        self.render_with_light(
            queue,
            encoder,
            scene,
            camera_3d,
            camera_2d,
            pixels_per_point,
            render_preview,
            scene.light_azimuth,
            scene.light_elevation,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_with_light(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        render_preview: bool,
        light_azimuth: f32,
        light_elevation: f32,
    ) {
        self.render_with_options(
            queue,
            encoder,
            scene,
            camera_3d,
            camera_2d,
            pixels_per_point,
            ViewportRenderOptions {
                render_preview,
                draft_mode: false,
            },
            light_azimuth,
            light_elevation,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_with_options(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        options: ViewportRenderOptions,
        light_azimuth: f32,
        light_elevation: f32,
    ) {
        let render_preview = options.render_preview;
        let draft_mode = options.draft_mode;
        let camera_hash = match scene.active_mode {
            AppMode::Pixel => hash_camera_2d(camera_2d, pixels_per_point),
            _ => hash_camera_3d(camera_3d),
        };
        let mut light_hash = 0xcbf2_9ce4_8422_2325u64;
        light_hash = fnv1a_f32(light_hash, light_azimuth);
        light_hash = fnv1a_f32(light_hash, light_elevation);
        let frame_key = ViewportFrameCacheKey {
            size: self.size,
            active_mode: scene.active_mode,
            has_active_pixel_canvas: self.has_active_pixel_canvas,
            geometry_sync_generation: self.geometry_sync_generation,
            overlay_generation: if scene.active_mode == AppMode::Pixel {
                0
            } else {
                self.overlay_generation
            },
            render_preview,
            draft_mode,
            shading_mode: scene.shading_mode,
            camera_hash,
            light_hash,
            render_settings_hash: self.resolve_render_settings_hash(scene),
        };
        if self.last_rendered_frame_key.get() == Some(frame_key) {
            return;
        }
        self.last_rendered_frame_key.set(Some(frame_key));
        self.viewport_render_count
            .set(self.viewport_render_count.get().saturating_add(1));

        let clear_color = srgb_rgb_to_wgpu_clear_color(scene.environment.background_color);
        let bg_mode = scene.environment.background_mode;
        match scene.active_mode {
            AppMode::Pixel => {
                let draw_2d_bg = matches!(
                    bg_mode,
                    ViewportBackgroundMode::Gradient | ViewportBackgroundMode::Checkerboard
                );
                if draw_2d_bg {
                    self.background_pass
                        .update_2d(queue, &scene.environment, self.size);
                }
                self.pixel_pass
                    .update_view(queue, self.size, camera_2d, pixels_per_point);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tessel-pixel-viewport-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.color_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(clear_color),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                if draw_2d_bg {
                    self.background_pass.draw_ldr(&mut pass);
                }
                if self.has_active_pixel_canvas {
                    self.pixel_pass.draw(&mut pass);
                }
            }
            AppMode::Voxel | AppMode::LowPoly | AppMode::Character => {
                let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
                let uniform = camera_3d.to_uniform(aspect, light_azimuth, light_elevation);
                let draw_3d_bg = bg_mode != ViewportBackgroundMode::Solid;
                if draw_3d_bg {
                    self.background_pass
                        .update_3d(queue, &uniform, &scene.environment, self.size);
                }
                self.grid_pass.update_camera(queue, &uniform);
                self.grid_pass.update_settings(queue, &scene.environment);
                self.shadow_pass.update_camera(queue, &uniform);
                self.shadow_pass.update_bounds(
                    queue,
                    &ShadowUniform::from_bounds_with_env(
                        self.scene_bounds.0,
                        self.scene_bounds.1,
                        &scene.environment,
                    ),
                );
                self.mesh_pass.update_camera(queue, &uniform);
                self.overlay_pass.update_camera(queue, &uniform);

                let light_dir = glam::Vec3::new(
                    uniform.light_dir[0],
                    uniform.light_dir[1],
                    uniform.light_dir[2],
                );
                self.mesh_pass.update_scene_lights(queue, scene);
                self.mesh_pass.render_shadow_map_with_options(
                    queue,
                    encoder,
                    light_dir,
                    self.scene_bounds.0,
                    self.scene_bounds.1,
                    scene.shading_mode,
                    &scene.post_process,
                    &scene.sumie,
                    &scene.environment,
                    &scene.lighting,
                    scene.lookdev_preset,
                    draft_mode,
                );

                // Pass 2: Main 3D HDR Opaque Pass (Rgba16Float, MSAA StoreOp::Store preserved for Pass 2.5)
                let (hdr_target, resolve_target) =
                    if let Some(msaa_view) = self.msaa_hdr_color_view.as_ref() {
                        (msaa_view, Some(&self.hdr_color_view))
                    } else {
                        (&self.hdr_color_view, None)
                    };
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("tessel-3d-hdr-viewport-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: hdr_target,
                            resolve_target,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(clear_color),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });
                    if draw_3d_bg {
                        self.background_pass.draw_hdr(&mut pass);
                    }
                    if !render_preview && scene.environment.show_grid {
                        self.grid_pass.draw(&mut pass);
                    }
                    if scene.environment.show_ground_shadow {
                        self.shadow_pass.draw(&mut pass);
                    }
                    self.mesh_pass.draw_opaque(&mut pass, scene.shading_mode);
                }

                // Pass 2.5: Glass Refraction & Back-to-Front Translucent Pass
                // In Draft mode, skip the full-screen opaque copy and glass refraction shader (`A3`).
                if self.mesh_pass.has_translucent_draws() {
                    if !draft_mode {
                        encoder.copy_texture_to_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &self.hdr_color_texture,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            wgpu::TexelCopyTextureInfo {
                                texture: &self.opaque_copy_texture,
                                mip_level: 0,
                                origin: wgpu::Origin3d::ZERO,
                                aspect: wgpu::TextureAspect::All,
                            },
                            wgpu::Extent3d {
                                width: self.size.0,
                                height: self.size.1,
                                depth_or_array_layers: 1,
                            },
                        );
                    }
                    let cam_pos = glam::Vec3::new(
                        uniform.camera_pos[0],
                        uniform.camera_pos[1],
                        uniform.camera_pos[2],
                    );
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("tessel-3d-glass-translucent-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: hdr_target,
                            resolve_target,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });
                    self.mesh_pass.draw_translucent_with_draft(
                        &mut pass,
                        scene.shading_mode,
                        cam_pos,
                        draft_mode,
                    );
                }

                // Pass 3 & 4: Dual-Kawase Bloom (skipped in Draft mode) + Final HDR -> LDR Composite
                let effective_pp = if draft_mode {
                    let mut pp = scene.post_process;
                    pp.bloom_enabled = false;
                    pp.bloom_intensity = 0.0;
                    pp
                } else {
                    scene.post_process
                };
                self.post_process_pass.execute(
                    queue,
                    encoder,
                    &effective_pp,
                    scene.shading_mode,
                    &self.color_view,
                );

                // Pass 5: Crisp UI & Overlay Pass directly over post-ACES LDR color_view
                if !render_preview {
                    let mut overlay = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("tessel-3d-overlay-ldr-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &self.color_view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });
                    self.overlay_pass.draw(&mut overlay);
                }
            }
        }
    }

    /// Captures the current offscreen viewport texture as raw sRGB RGBA8 bytes `(width, height, rgba)`.
    ///
    /// Fails with [`RenderError::ReadbackTimeout`] if GPU readback does not complete within
    /// [`DEFAULT_READBACK_TIMEOUT`].
    pub fn capture_rgba_bytes(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(u32, u32, Vec<u8>), RenderError> {
        self.capture_rgba_bytes_with_timeout(device, queue, DEFAULT_READBACK_TIMEOUT)
    }

    /// Captures the current offscreen viewport texture as raw sRGB RGBA8 bytes `(width, height, rgba)`,
    /// aborting with [`RenderError::ReadbackTimeout`] if mapping does not finish within `timeout`.
    pub fn capture_rgba_bytes_with_timeout(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        timeout: Duration,
    ) -> Result<(u32, u32, Vec<u8>), RenderError> {
        let (width, height) = self.size;
        let bytes_per_pixel = 4u32;
        let unpadded_bpr = width * bytes_per_pixel;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;

        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tessel-viewport-readback"),
            size: u64::from(padded_bpr) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-viewport-capture-encoder"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        wait_for_map_with_timeout(&rx, timeout, || {
            device.poll(wgpu::Maintain::Poll);
        })?;

        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for row in 0..height as usize {
            let start = row * (padded_bpr as usize);
            rgba.extend_from_slice(&mapped[start..start + (unpadded_bpr as usize)]);
        }
        drop(mapped);
        staging.unmap();
        Ok((width, height, rgba))
    }

    /// Captures the current offscreen viewport texture as PNG bytes for MCP `tessel://viewport/preview`.
    pub fn capture_png_bytes(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<Vec<u8>, RenderError> {
        let (width, height, rgba) = self.capture_rgba_bytes(device, queue)?;
        let img = RgbaImage::from_raw(width, height, rgba)
            .ok_or_else(|| RenderError::PreviewEncode("invalid image buffer size".into()))?;
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png)
            .map_err(|e| RenderError::PreviewEncode(e.to_string()))?;
        Ok(out.into_inner())
    }
}

fn quantize_outline_key(pos: [f32; 3]) -> Option<[i64; 3]> {
    if !pos.iter().all(|c| c.is_finite()) {
        return None;
    }
    const MAX_COORD: f32 = 1e10;
    Some([
        (pos[0].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
        (pos[1].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
        (pos[2].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
    ])
}

/// Computes position-welded smooth extrusion normals for `outline_hull.wgsl` so flat-shaded
/// low-poly and voxel meshes never split apart at sharp corners.
struct LowPolyVertexBuildParams<'a> {
    tri: &'a tessel_core::TriangulatedMesh,
    active_mesh: &'a tessel_core::LowPolyMesh,
    base_mesh: &'a tessel_core::LowPolyMesh,
    node_id: NodeId,
    node_mat: &'a glam::Mat4,
    normal_mat: &'a glam::Mat4,
    rest_node_mat: &'a glam::Mat4,
    skin: Option<(&'a tessel_core::AutoSkinSolver, &'a [glam::Mat4])>,
    has_custom: bool,
    need_outline_normals: bool,
}

fn build_lowpoly_studio_vertices(params: &LowPolyVertexBuildParams<'_>) -> Vec<StudioVertex3D> {
    let mut verts = Vec::with_capacity(params.tri.vertices.len());
    for (corner, v) in params.tri.vertices.iter().enumerate() {
        let mut wp = params
            .node_mat
            .transform_point3(glam::Vec3::from_array(v.position));
        let mut wn = params
            .normal_mat
            .transform_vector3(glam::Vec3::from_array(v.normal))
            .normalize_or_zero();
        let mut wt = if params.has_custom {
            params
                .normal_mat
                .transform_vector3(glam::Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]))
                .normalize_or_zero()
        } else {
            glam::Vec3::X
        };
        if let Some((solver, mats)) = params.skin {
            let w = params
                .tri
                .source_indices
                .get(corner)
                .and_then(|src| params.active_mesh.skin_weights.get(src).copied())
                .unwrap_or_else(|| {
                    let rest_local = params
                        .tri
                        .source_indices
                        .get(corner)
                        .and_then(|src| params.base_mesh.vertices.get(*src).copied())
                        .unwrap_or_else(|| glam::Vec3::from_array(v.position));
                    let rest_wp = params.rest_node_mat.transform_point3(rest_local);
                    solver.weights_for_vertex(Some(params.node_id), rest_wp)
                });
            let (sp, sn) = solver.deform_point_normal(mats, w, wp, wn);
            if params.has_custom {
                let (_, st) = solver.deform_point_normal(mats, w, wp, wt);
                wt = st;
            }
            wp = sp;
            wn = sn;
        }
        let palette_uv = if params.has_custom && params.active_mesh.texture.is_some() {
            v.uv
        } else {
            [(f32::from(v.palette_index.get()) + 0.5) / 256.0, 0.5]
        };
        let tangent = if params.has_custom {
            [wt.x, wt.y, wt.z, v.tangent[3]]
        } else {
            [1.0, 0.0, 0.0, 1.0]
        };
        let vcol = params
            .tri
            .source_indices
            .get(corner)
            .and_then(|src| params.active_mesh.vertex_colors.get(src).copied())
            .unwrap_or([1.0, 1.0, 1.0, 1.0]);
        verts.push(StudioVertex3D {
            position: wp.to_array(),
            normal: wn.to_array(),
            palette_uv,
            ao: 1.0,
            tangent,
            outline_normal: wn.to_array(),
            surface_uv: v.uv,
            vertex_color: vcol,
        });
    }
    if params.need_outline_normals {
        fill_smooth_outline_normals(&mut verts);
    }
    verts
}

fn fill_smooth_outline_normals(vertices: &mut [StudioVertex3D]) {
    if vertices.is_empty() {
        return;
    }
    let mut accum: std::collections::HashMap<[i64; 3], glam::Vec3> =
        std::collections::HashMap::with_capacity(vertices.len());
    for v in vertices.iter() {
        let Some(key) = quantize_outline_key(v.position) else {
            continue;
        };
        let n = glam::Vec3::from_array(v.normal);
        if n.is_finite() {
            *accum.entry(key).or_insert(glam::Vec3::ZERO) += n;
        }
    }
    for v in vertices.iter_mut() {
        let Some(key) = quantize_outline_key(v.position) else {
            continue;
        };
        if let Some(sum) = accum.get(&key) {
            let smooth = sum.normalize_or_zero();
            if smooth.length_squared() > 1e-6 {
                v.outline_normal = smooth.to_array();
            }
        }
    }
}

fn create_color_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-color"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_hdr_color_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-hdr-color"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_opaque_copy_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-opaque-copy"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_msaa_hdr_color_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    sample_count: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-msaa-hdr-color"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn create_depth_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    sample_count: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-viewport-depth"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn wait_for_map_with_timeout<E, F>(
    rx: &Receiver<Result<(), E>>,
    timeout: Duration,
    mut poll_device: F,
) -> Result<(), RenderError>
where
    E: std::fmt::Display,
    F: FnMut(),
{
    let deadline = Instant::now().checked_add(timeout);
    loop {
        poll_device();
        match rx.try_recv() {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(e)) => return Err(RenderError::PreviewEncode(e.to_string())),
            Err(TryRecvError::Disconnected) => {
                return Err(RenderError::PreviewEncode(
                    "GPU readback channel disconnected".into(),
                ));
            }
            Err(TryRecvError::Empty) => {
                let wait_step = match deadline {
                    Some(dl) => {
                        let Some(remaining) = dl.checked_duration_since(Instant::now()) else {
                            return Err(RenderError::ReadbackTimeout(timeout));
                        };
                        if remaining.is_zero() {
                            return Err(RenderError::ReadbackTimeout(timeout));
                        }
                        remaining.min(Duration::from_millis(1))
                    }
                    None => Duration::from_millis(1),
                };
                match rx.recv_timeout(wait_step) {
                    Ok(Ok(())) => return Ok(()),
                    Ok(Err(e)) => return Err(RenderError::PreviewEncode(e.to_string())),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(RenderError::PreviewEncode(
                            "GPU readback channel disconnected".into(),
                        ));
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

        // Repeated lookups with unchanged generation counters must be O(1) cache hits.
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
        // Pure voxel edit bumps geometry_gen only, keeping render_settings_hash cache warm.
        assert_eq!(lookup(&scene), h_after_node);
        assert_eq!(compute_count.get(), 2);

        // Mutating post-process settings bumps render_settings_gen -> invalidates cache & updates hash.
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

        // Mutating lighting bumps lighting_gen -> invalidates cache & updates hash.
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

        // A brand-new SceneState with identical default counters has a distinct scene_uid -> cache miss.
        let fresh_scene = SceneState::new();
        let _ = lookup(&fresh_scene);
        assert_eq!(compute_count.get(), 5);
    }
}
