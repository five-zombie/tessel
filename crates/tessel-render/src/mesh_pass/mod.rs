use std::cell::Cell;

use tessel_core::{
    CullingFrameResult, FrustumPlanes, MeshMaterial, MeshTexture, NodeMaterialOverride,
    StudioRenderConfig,
};

use crate::arena::{
    DrawIndexedIndirectArgs, GpuTransformPool, GroupArenaKey, GroupArenaPool, IndirectDrawPool,
};
use crate::human_clay::{
    human_clay_part_world_matrices, human_clay_status_tint, HUMAN_CLAY_PART_COUNT,
};
use crate::overlay_pass::WalkthroughCapsuleOverlay;
use crate::vertex::{CameraUniform, ClayUniform, InstanceRaw, SceneLightsUniform, StudioVertex3D};
use crate::voxel_character::{
    voxel_character_part_world_matrices, voxel_character_status_tint, VOXEL_CHAR_PART_COUNT,
};

mod draw;
mod init;
mod shadow;
mod upload;

pub(crate) use upload::GroupArenaUpload;

const SHADOW_MAP_SIZE: u32 = 2048;

pub(super) fn scene_bounds_sphere(min: [f32; 3], max: [f32; 3]) -> (glam::Vec3, f32) {
    if min.iter().all(|v| v.is_finite())
        && max.iter().all(|v| v.is_finite())
        && min[0] <= max[0]
        && min[1] <= max[1]
        && min[2] <= max[2]
    {
        let mn = glam::Vec3::from_array(min);
        let mx = glam::Vec3::from_array(max);
        ((mn + mx) * 0.5, ((mx - mn).length() * 0.5).max(0.25))
    } else {
        (glam::Vec3::ZERO, 4.0)
    }
}

/// Computes an orthographic directional light view-projection matrix framing `[min, max]`.
pub fn compute_light_view_proj(light_dir: glam::Vec3, min: [f32; 3], max: [f32; 3]) -> glam::Mat4 {
    let dir = light_dir.normalize_or_zero();
    let key_dir = if dir.length_squared() > 1e-6 {
        dir
    } else {
        glam::Vec3::new(0.55, 0.82, 0.45).normalize()
    };
    let (center, radius) = scene_bounds_sphere(min, max);
    let eye = center + key_dir * (radius * 2.5);
    let up = if key_dir.y.abs() > 0.98 {
        glam::Vec3::Z
    } else {
        glam::Vec3::Y
    };
    let view = glam::Mat4::look_at_rh(eye, center, up);
    let extent = radius * 1.25;
    let proj = glam::Mat4::orthographic_rh(-extent, extent, -extent, extent, 0.05, radius * 5.5);
    proj * view
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ShadowCacheKey {
    pub(super) caster_fingerprint: u64,
    pub(super) transform_upload_count: u64,
    pub(super) skinning_pose_generation: u64,
    pub(super) palette_dissolve_hash: u64,
    pub(super) light_dir_bits: [u32; 3],
    pub(super) bounds_bits: [u32; 6],
    pub(super) cascade_enabled: bool,
    pub(super) near_bounds_bits: [u32; 6],
}

#[inline]
pub(super) fn frustum_allows_aabb(
    frustum: Option<&FrustumPlanes>,
    aabb: ([f32; 3], [f32; 3]),
) -> bool {
    let Some(f) = frustum else {
        return true;
    };
    if !is_valid_aabb_arr(aabb) {
        return true;
    }
    f.intersects_aabb(
        glam::Vec3::from_array(aabb.0),
        glam::Vec3::from_array(aabb.1),
    )
}

#[inline]
pub(super) fn culling_allows_visible(
    culling: Option<&CullingFrameResult>,
    key: &GroupArenaKey,
) -> bool {
    let Some(cull) = culling else {
        return true;
    };
    match key {
        GroupArenaKey::ModularGroup(gp) => cull.is_group_visible(gp),
        GroupArenaKey::Root | GroupArenaKey::NodeGroup(_) => true,
    }
}

#[inline]
pub(super) fn culling_allows_shadow(
    culling: Option<&CullingFrameResult>,
    key: &GroupArenaKey,
) -> bool {
    let Some(cull) = culling else {
        return true;
    };
    match key {
        GroupArenaKey::ModularGroup(gp) => cull.group_casts_shadow(gp),
        GroupArenaKey::Root | GroupArenaKey::NodeGroup(_) => true,
    }
}

#[inline]
pub(super) fn is_valid_aabb_arr(b: ([f32; 3], [f32; 3])) -> bool {
    b.0.iter().all(|v| v.is_finite())
        && b.1.iter().all(|v| v.is_finite())
        && b.0[0] <= b.1[0]
        && b.0[1] <= b.1[1]
        && b.0[2] <= b.1[2]
}

#[inline]
pub(super) fn aabbs_overlap(a: ([f32; 3], [f32; 3]), b: ([f32; 3], [f32; 3])) -> bool {
    if !is_valid_aabb_arr(a) || !is_valid_aabb_arr(b) {
        return true;
    }
    tessel_core::math::aabbs_overlap(
        glam::Vec3::from_array(a.0),
        glam::Vec3::from_array(a.1),
        glam::Vec3::from_array(b.0),
        glam::Vec3::from_array(b.1),
    )
}

#[inline]
pub(super) fn shadow_hash_u64(mut h: u64, v: u64) -> u64 {
    for b in v.to_le_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

pub struct CustomMeshUpload<'a> {
    /// Stable draw identifier (e.g. node or chunk key) for per-object GPU cache reuse (`A3`).
    pub cache_id: u64,
    /// Fingerprint of local geometry + material + textures; unchanged draws skip GPU re-creation (`A3`, `O2`).
    pub cache_fingerprint: u64,
    /// Owning group arena key for unified modular culling (`MF4c`).
    pub arena_key: GroupArenaKey,
    /// Live world-space AABB for Near+Mid shadow frustum filtering (`O6`, `MF4c`).
    pub world_aabb: ([f32; 3], [f32; 3]),
    pub texture: Option<&'a MeshTexture>,
    pub normal_map: Option<&'a MeshTexture>,
    pub ao_map: Option<&'a MeshTexture>,
    pub lightmap: Option<&'a MeshTexture>,
    pub matcap_map: Option<&'a MeshTexture>,
    pub face_sdf_map: Option<&'a MeshTexture>,
    pub hatching_ramp_map: Option<&'a MeshTexture>,
    pub material: MeshMaterial,
    /// Per-node visual tint, roughness offset, wrap/SSS & dissolve override (`C3b`, `C2b`).
    pub node_override: NodeMaterialOverride,
    /// When `true` (translucent voxel submeshes), forces Palette Material LUT lookup and Pass 2.5 glass routing.
    pub force_palette_lut: bool,
    /// When `true` (3D PixelCanvas sprites), keeps crisp Nearest/mip-0 sampling instead of mipmapped anisotropy.
    pub pixel_art_nearest: bool,
    /// Starting index in [`GpuTransformPool`] instance buffer (`B5`).
    pub instance_start: u32,
    /// Number of hardware GPU instances drawn in one `draw_indexed` call (`B5`).
    pub instance_count: u32,
    /// World-space centroid used for back-to-front translucent sorting.
    pub world_centroid: [f32; 3],
    /// `true` when any instance has negative determinant (reflected winding requires `cull_mode: None`).
    pub flipped_winding: bool,
    /// Structural clay tint packed into the companion 24B `StructuralVertex` buffer (`A6`, `B4`).
    pub structural_tint: [u8; 4],
    /// Structural clay flags packed into the companion 24B `StructuralVertex` buffer (`A6`, `B4`).
    pub structural_flags: u32,
    /// Optional GPU-compute-skinned `(studio_vb, structural_vb)` pair bypassing CPU vertex uploads (`AR3.1`).
    pub preallocated_buffers: Option<(wgpu::Buffer, wgpu::Buffer)>,
    pub vertices: Vec<StudioVertex3D>,
    pub indices: Vec<u32>,
}

pub(super) struct TexturedMeshDraw {
    pub(super) cache_id: u64,
    pub(super) cache_fingerprint: u64,
    pub(super) arena_key: GroupArenaKey,
    pub(super) world_aabb: ([f32; 3], [f32; 3]),
    pub(super) _texture: Option<wgpu::Texture>,
    pub(super) _normal_texture: Option<wgpu::Texture>,
    pub(super) _ao_texture: Option<wgpu::Texture>,
    pub(super) _lightmap_texture: Option<wgpu::Texture>,
    pub(super) _matcap_texture: Option<wgpu::Texture>,
    pub(super) _face_sdf_texture: Option<wgpu::Texture>,
    pub(super) _hatching_texture: Option<wgpu::Texture>,
    pub(super) _material_buffer: wgpu::Buffer,
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) vertex_buffer: wgpu::Buffer,
    pub(super) structural_vb: wgpu::Buffer,
    pub(super) index_buffer: wgpu::Buffer,
    pub(super) index_count: u32,
    pub(super) instance_start: u32,
    pub(super) instance_count: u32,
    pub(super) cast_shadow: bool,
    pub(super) has_alpha_mask: bool,
    pub(super) has_dissolve: bool,
    pub(super) base_double_sided: bool,
    pub(super) double_sided: bool,
    pub(super) is_glass: bool,
    pub(super) is_thin_glass: bool,
    pub(super) alpha_blend: bool,
    pub(super) centroid: [f32; 3],
}

/// Per-frame cubemap, planar reflection, SSAO split, skinning & shadow cascade parameters
/// forwarded into `ShadowMapUniform` (`C2d`, `AR3.1`, `AR3.2`).
#[derive(Debug, Clone, Copy)]
pub struct ReflectionFrameParams {
    pub viewport_size: (u32, u32),
    pub reflection_probe_active: bool,
    pub planar_active: bool,
    pub planar_view_proj: glam::Mat4,
    pub planar_normal: glam::Vec3,
    pub planar_max_mip_lod: f32,
    pub ssao_ambient_active: bool,
    pub skinning_pose_generation: u64,
    pub near_cascade_bounds: Option<([f32; 3], [f32; 3])>,
    pub cascade_split_m: f32,
}

impl Default for ReflectionFrameParams {
    fn default() -> Self {
        Self {
            viewport_size: (1, 1),
            reflection_probe_active: false,
            planar_active: false,
            planar_view_proj: glam::Mat4::IDENTITY,
            planar_normal: glam::Vec3::Y,
            planar_max_mip_lod: 0.0,
            ssao_ambient_active: false,
            skinning_pose_generation: 0,
            near_cascade_bounds: None,
            cascade_split_m: 10.0,
        }
    }
}

/// Renders shaded 3D Voxel & Poly meshes using unified slab per-group GPU arenas (`O1`, `AR3.1`),
/// indirect multi-draw (`AR3.1`), GPU `ModelMatrix` storage buffer (`O2`), hardware GPU instancing
/// (`B5`), packed 44B/24B vertices (`B4`), and a dedicated zero-texture `structural_clay.wgsl`
/// pipeline (`A6`), alongside full PBR, NPR Sumi-e, Pass 2.5 glass refraction, 2-cascade directional
/// shadow maps with dissolve/cutout support, mipmapped anisotropic filtering, separated ambient/IBL
/// SSAO, and cubemap/tilted multi-mip planar reflections (`C2d`, `AR3.1`, `AR3.2`).
pub struct MeshPass {
    pub(super) pipeline: wgpu::RenderPipeline,
    pub(super) pipeline_double_sided: wgpu::RenderPipeline,
    pub(super) pipeline_planar_reflection: wgpu::RenderPipeline,
    pub(super) blend_pipeline: wgpu::RenderPipeline,
    pub(super) glass_pipeline: wgpu::RenderPipeline,
    pub(super) outline_pipeline: wgpu::RenderPipeline,
    pub(super) shadow_depth_pipeline: wgpu::RenderPipeline,
    pub(super) shadow_depth_pipeline_double_sided: wgpu::RenderPipeline,
    pub(super) shadow_depth_dissolve_pipeline: wgpu::RenderPipeline,
    pub(super) shadow_depth_dissolve_pipeline_double_sided: wgpu::RenderPipeline,
    pub(super) clay_pipeline: wgpu::RenderPipeline,
    pub(super) clay_pipeline_double_sided: wgpu::RenderPipeline,
    pub(super) bgl: wgpu::BindGroupLayout,
    pub(super) glass_opaque_bgl: wgpu::BindGroupLayout,
    pub(super) glass_opaque_sampler: wgpu::Sampler,
    pub(super) _default_glass_depth_texture: wgpu::Texture,
    pub(super) default_glass_depth_view: wgpu::TextureView,
    pub(super) glass_opaque_bg: wgpu::BindGroup,
    pub(super) camera_buffer: wgpu::Buffer,
    pub(super) clay_uniform_buffer: wgpu::Buffer,
    pub(super) clay_bg: wgpu::BindGroup,
    pub(super) _default_material_buffer: wgpu::Buffer,
    pub(super) palette_texture: wgpu::Texture,
    pub(super) palette_view: wgpu::TextureView,
    pub(super) palette_mat_texture: wgpu::Texture,
    pub(super) palette_mat_view: wgpu::TextureView,
    pub(super) _default_normal_texture: wgpu::Texture,
    pub(super) default_normal_view: wgpu::TextureView,
    pub(super) _default_white_texture: wgpu::Texture,
    pub(super) default_white_view: wgpu::TextureView,
    pub(super) sampler: wgpu::Sampler,
    pub(super) aniso_sampler: wgpu::Sampler,
    pub(super) aniso_repeat_sampler: wgpu::Sampler,
    pub(super) reflection_sampler: wgpu::Sampler,
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) _shadow_depth_texture: wgpu::Texture,
    pub(super) shadow_depth_array_view: wgpu::TextureView,
    pub(super) shadow_depth_c0_view: wgpu::TextureView,
    pub(super) shadow_depth_c1_view: wgpu::TextureView,
    pub(super) shadow_sampler: wgpu::Sampler,
    pub(super) shadow_sample_bgl: wgpu::BindGroupLayout,
    pub(super) shadow_uniform_buffer: wgpu::Buffer,
    pub(super) shadow_c1_uniform_buffer: wgpu::Buffer,
    pub(super) refl_shadow_uniform_buffer: wgpu::Buffer,
    pub(super) scene_lights_buffer: wgpu::Buffer,
    pub(super) shadow_depth_bg: wgpu::BindGroup,
    pub(super) shadow_depth_c1_bg: wgpu::BindGroup,
    pub(super) shadow_sample_bg: wgpu::BindGroup,
    pub(super) shadow_sample_refl_pass_bg: wgpu::BindGroup,
    pub(super) transform_pool: GpuTransformPool,
    pub(super) human_clay_vb: wgpu::Buffer,
    pub(super) human_clay_ib: wgpu::Buffer,
    pub(super) human_clay_part_ranges: [std::ops::Range<u32>; HUMAN_CLAY_PART_COUNT],
    pub(super) human_clay_instance_buffer: wgpu::Buffer,
    pub(super) _human_clay_model_buffer: wgpu::Buffer,
    pub(super) human_clay_model_bg: wgpu::BindGroup,
    pub(super) voxel_char_vb: wgpu::Buffer,
    pub(super) voxel_char_ib: wgpu::Buffer,
    pub(super) voxel_char_part_ranges: [std::ops::Range<u32>; VOXEL_CHAR_PART_COUNT],
    pub(super) voxel_char_instance_buffer: wgpu::Buffer,
    pub(super) group_arenas: GroupArenaPool,
    pub(super) indirect_pool: IndirectDrawPool,
    pub(super) indirect_cmd_scratch: std::cell::RefCell<Vec<DrawIndexedIndirectArgs>>,
    pub(super) textured_draws: Vec<TexturedMeshDraw>,
    pub(super) geometry_generation: u64,
    pub(super) cached_shadow_key: Cell<Option<ShadowCacheKey>>,
    pub(super) shadow_map_render_count: Cell<u64>,
    pub(super) shadow_cascade_render_count: Cell<u64>,
    pub(super) last_shadow_frustum_radius_m: Cell<f32>,
    pub(super) custom_mesh_upload_count: u64,
    pub(super) last_draw_call_count: Cell<u64>,
    pub(super) last_instanced_count: Cell<u64>,
    pub(super) arena_frustum_culled_count: Cell<u64>,
    pub(super) structural_clay_draw_count: Cell<u64>,
    pub(super) defaults_uploaded: Cell<bool>,
    pub(super) last_palette_hash: Cell<Option<u64>>,
    pub(super) palette_has_dissolve: Cell<bool>,
    pub(super) palette_dissolve_hash: Cell<u64>,
    pub(super) translucent_sort_scratch: std::cell::RefCell<Vec<(usize, f32)>>,
}

impl MeshPass {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        sample_count: u32,
        opaque_copy_view: &wgpu::TextureView,
        env_cubemap_view: &wgpu::TextureView,
        planar_refl_view: &wgpu::TextureView,
        dummy_planar_view: &wgpu::TextureView,
    ) -> Self {
        init::build_mesh_pass(init::MeshPassInitArgs {
            device,
            color_format,
            depth_format,
            sample_count,
            opaque_copy_view,
            env_cubemap_view,
            planar_refl_view,
            dummy_planar_view,
        })
    }

    /// Resets per-frame indirect command bump allocator and frustum culling counters (`AR3.1`).
    pub fn begin_frame(&self) {
        self.indirect_pool.begin_frame();
        self.arena_frustum_culled_count.set(0);
    }

    /// Pre-allocates enough indirect command buffer slots for all sub-draws across all passes (`AR3.1`).
    pub fn ensure_indirect_capacity(&mut self, device: &wgpu::Device) {
        let slots = self
            .group_arenas
            .total_sub_draws()
            .saturating_mul(12)
            .max(1024);
        self.indirect_pool.ensure_capacity(device, slots);
    }

    /// Forces GPU-to-GPU compaction of the unified group arena vertex/index slabs (`AR3.1`).
    pub fn compact_arenas(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.group_arenas.compact(device, queue);
    }

    /// Exposes the shared material/palette bind-group layout for cutout/dissolve prepasses (`AR3.2`).
    pub(crate) fn mesh_bgl(&self) -> &wgpu::BindGroupLayout {
        &self.bgl
    }

    /// Exposes the shared GPU `ModelMatrix` storage bind-group layout for prepass pipelines (`C1c`).
    pub(crate) fn model_bgl(&self) -> &wgpu::BindGroupLayout {
        self.transform_pool.model_bgl()
    }

    /// Number of `2048×2048` directional shadow depth passes actually executed (`A3` telemetry/tests).
    pub fn shadow_map_render_count(&self) -> u64 {
        self.shadow_map_render_count.get()
    }

    /// Number of Mid-cascade (`layer 1`) directional shadow depth passes executed (`AR3.1` telemetry/tests).
    pub fn shadow_cascade_render_count(&self) -> u64 {
        self.shadow_cascade_render_count.get()
    }

    /// Active bounding-sphere radius (meters) of the Near+Mid directional shadow map frustum (`O6` telemetry/tests).
    pub fn last_shadow_frustum_radius_m(&self) -> f32 {
        self.last_shadow_frustum_radius_m.get()
    }

    /// Number of custom/textured GPU mesh uploads performed (`A3` telemetry/tests).
    pub const fn custom_mesh_upload_count(&self) -> u64 {
        self.custom_mesh_upload_count
    }

    /// Number of per-group local-space GPU arena buffer uploads performed (`O1` telemetry/tests).
    pub const fn arena_upload_count(&self) -> u64 {
        self.group_arenas.upload_count()
    }

    /// Number of GPU-to-GPU unified slab compactions executed (`AR3.1` telemetry/tests).
    pub const fn arena_compaction_count(&self) -> u64 {
        self.group_arenas.compaction_count()
    }

    /// Current vertex slab fragmentation ratio (`0.0..=1.0`, `AR3.1`).
    pub fn arena_vertex_fragmentation(&self) -> f32 {
        self.group_arenas.vertex_fragmentation_ratio()
    }

    /// Current index slab fragmentation ratio (`0.0..=1.0`, `AR3.1`).
    pub fn arena_index_fragmentation(&self) -> f32 {
        self.group_arenas.index_fragmentation_ratio()
    }

    /// Number of active per-group GPU arenas resident in VRAM (`O1` telemetry/tests).
    pub fn arena_count(&self) -> usize {
        self.group_arenas.len()
    }

    /// Number of arenas skipped by per-arena frustum culling during the last main draw (`AR3.1`).
    pub fn arena_frustum_culled_count(&self) -> u64 {
        self.arena_frustum_culled_count.get()
    }

    /// Whether hardware `multi_draw_indexed_indirect` with `first_instance` is active on this device (`AR3.1`).
    pub const fn supports_multi_draw_indirect(&self) -> bool {
        self.indirect_pool.supports_multi_draw()
    }

    /// Total `multi_draw_indexed_indirect` batches submitted across frames (`AR3.1`).
    pub fn indirect_multi_draw_batch_count(&self) -> u64 {
        self.indirect_pool.multi_draw_batch_count()
    }

    /// Total indirect sub-draw commands submitted across frames (`AR3.1`).
    pub fn indirect_draw_count(&self) -> u64 {
        self.indirect_pool.indirect_draw_count()
    }

    /// Number of GPU `ModelMatrix` / `InstanceRaw` transform buffer uploads performed (`O2` telemetry/tests).
    pub const fn transform_upload_count(&self) -> u64 {
        self.transform_pool.upload_count()
    }

    /// Number of `draw_indexed` calls executed during the last 3D frame (`B5` telemetry/tests).
    pub fn last_draw_call_count(&self) -> u64 {
        self.last_draw_call_count.get()
    }

    /// Total GPU instances drawn during the last 3D frame (`B5` telemetry/tests).
    pub fn last_instanced_count(&self) -> u64 {
        self.last_instanced_count.get()
    }

    /// Total `structural_clay.wgsl` draw calls executed across frames (`A6` telemetry/tests).
    pub fn structural_clay_draw_count(&self) -> u64 {
        self.structural_clay_draw_count.get()
    }

    /// Updates the `ClayUniform` buffer for `.tesselstudio` Structural Clay Pass (`A6`).
    pub fn update_clay_uniform(&self, queue: &wgpu::Queue, studio_cfg: &StudioRenderConfig) {
        let uniform = ClayUniform::from_studio_config(studio_cfg);
        queue.write_buffer(&self.clay_uniform_buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// Uploads the per-frame articulated world transforms & physical status tint for all
    /// [`HUMAN_CLAY_PART_COUNT`] body segments of the `Spawn Character Helper` Human Clay proxy (`HC2`).
    pub fn update_human_clay_instance(
        &self,
        queue: &wgpu::Queue,
        capsule: &WalkthroughCapsuleOverlay,
    ) {
        let part_mats = human_clay_part_world_matrices(capsule);
        let tint = human_clay_status_tint(capsule);
        let instances: [InstanceRaw; HUMAN_CLAY_PART_COUNT] =
            std::array::from_fn(|i| InstanceRaw::from_matrix(part_mats[i], 0, tint));
        queue.write_buffer(
            &self.human_clay_instance_buffer,
            0,
            bytemuck::cast_slice(&instances),
        );
    }

    /// Draws the articulated 3D Human Clay proxy mannequin inside the main HDR/Structural Clay pass (`HC2`).
    pub fn draw_human_clay<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_pipeline(&self.clay_pipeline);
        pass.set_bind_group(0, &self.clay_bg, &[]);
        pass.set_bind_group(1, &self.human_clay_model_bg, &[]);
        pass.set_vertex_buffer(0, self.human_clay_vb.slice(..));
        pass.set_vertex_buffer(1, self.human_clay_instance_buffer.slice(..));
        pass.set_index_buffer(self.human_clay_ib.slice(..), wgpu::IndexFormat::Uint32);
        let mut drawn = 0u64;
        for (i, range) in self.human_clay_part_ranges.iter().enumerate() {
            if range.is_empty() {
                continue;
            }
            let inst = i as u32;
            pass.draw_indexed(range.clone(), 0, inst..(inst + 1));
            drawn += 1;
        }
        self.structural_clay_draw_count
            .set(self.structural_clay_draw_count.get().saturating_add(drawn));
    }

    /// Uploads the per-frame articulated world transforms & physical status tint for all
    /// [`VOXEL_CHAR_PART_COUNT`] body segments of the `Spawn Character Helper` Voxel Character proxy (`PV2`).
    pub fn update_voxel_character_instance(
        &self,
        queue: &wgpu::Queue,
        capsule: &WalkthroughCapsuleOverlay,
    ) {
        let part_mats = voxel_character_part_world_matrices(capsule);
        let tint = voxel_character_status_tint(capsule);
        let instances: [InstanceRaw; VOXEL_CHAR_PART_COUNT] =
            std::array::from_fn(|i| InstanceRaw::from_matrix(part_mats[i], 0, tint));
        queue.write_buffer(
            &self.voxel_char_instance_buffer,
            0,
            bytemuck::cast_slice(&instances),
        );
    }

    /// Draws the articulated 3D Voxel Character proxy inside the main HDR/Structural Clay pass (`PV2`).
    pub fn draw_voxel_character<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_pipeline(&self.clay_pipeline);
        pass.set_bind_group(0, &self.clay_bg, &[]);
        pass.set_bind_group(1, &self.human_clay_model_bg, &[]);
        pass.set_vertex_buffer(0, self.voxel_char_vb.slice(..));
        pass.set_vertex_buffer(1, self.voxel_char_instance_buffer.slice(..));
        pass.set_index_buffer(self.voxel_char_ib.slice(..), wgpu::IndexFormat::Uint32);
        let mut drawn = 0u64;
        for (i, range) in self.voxel_char_part_ranges.iter().enumerate() {
            if range.is_empty() {
                continue;
            }
            let inst = i as u32;
            pass.draw_indexed(range.clone(), 0, inst..(inst + 1));
            drawn += 1;
        }
        self.structural_clay_draw_count
            .set(self.structural_clay_draw_count.get().saturating_add(drawn));
    }

    /// Rebinds `opaque_copy_view` for Pass 2.5 screen-space glass refraction after viewport resize.
    pub fn rebind_opaque_copy(
        &mut self,
        device: &wgpu::Device,
        opaque_copy_view: &wgpu::TextureView,
    ) {
        let fallback_depth = self.default_glass_depth_view.clone();
        self.rebind_glass_opaque_and_depth(device, opaque_copy_view, &fallback_depth);
    }

    /// Rebinds `opaque_copy_view` and packed opaque depth (`ssao_pass.depth_color_view()`) for
    /// Pass 2.5 depth-rejected screen-space glass refraction (`#35`).
    pub fn rebind_glass_opaque_and_depth(
        &mut self,
        device: &wgpu::Device,
        opaque_copy_view: &wgpu::TextureView,
        opaque_depth_view: &wgpu::TextureView,
    ) {
        self.glass_opaque_bg = init::create_glass_opaque_bind_group(
            device,
            &self.glass_opaque_bgl,
            opaque_copy_view,
            &self.glass_opaque_sampler,
            opaque_depth_view,
        );
    }

    /// Rebinds cubemap, half-resolution planar reflection, and SSAO texture views (`C2d`, `AR3.2`).
    #[allow(clippy::too_many_arguments)]
    pub fn rebind_reflections_and_ssao(
        &mut self,
        device: &wgpu::Device,
        env_cubemap_view: &wgpu::TextureView,
        planar_refl_view: &wgpu::TextureView,
        dummy_planar_view: &wgpu::TextureView,
        ssao_ao_view: &wgpu::TextureView,
    ) {
        self.shadow_sample_bg =
            init::create_shadow_sample_bind_group(init::ShadowSampleBindGroupArgs {
                device,
                layout: &self.shadow_sample_bgl,
                label: "tessel-shadow-sample-bg",
                shadow_uniform_buffer: &self.shadow_uniform_buffer,
                shadow_depth_view: &self.shadow_depth_array_view,
                shadow_sampler: &self.shadow_sampler,
                scene_lights_buffer: &self.scene_lights_buffer,
                env_cubemap_view,
                planar_refl_view,
                reflection_sampler: &self.reflection_sampler,
                ssao_ao_view,
            });
        self.shadow_sample_refl_pass_bg =
            init::create_shadow_sample_bind_group(init::ShadowSampleBindGroupArgs {
                device,
                layout: &self.shadow_sample_bgl,
                label: "tessel-shadow-sample-refl-pass-bg",
                shadow_uniform_buffer: &self.refl_shadow_uniform_buffer,
                shadow_depth_view: &self.shadow_depth_array_view,
                shadow_sampler: &self.shadow_sampler,
                scene_lights_buffer: &self.scene_lights_buffer,
                env_cubemap_view,
                planar_refl_view: dummy_planar_view,
                reflection_sampler: &self.reflection_sampler,
                ssao_ao_view: &self.default_white_view,
            });
    }

    /// Rebinds cubemap and half-resolution planar reflection texture views after viewport resize (`C2d`).
    pub fn rebind_reflections(
        &mut self,
        device: &wgpu::Device,
        env_cubemap_view: &wgpu::TextureView,
        planar_refl_view: &wgpu::TextureView,
        dummy_planar_view: &wgpu::TextureView,
    ) {
        let white_view = self.default_white_view.clone();
        self.rebind_reflections_and_ssao(
            device,
            env_cubemap_view,
            planar_refl_view,
            dummy_planar_view,
            &white_view,
        );
    }

    pub fn has_translucent_draws(&self) -> bool {
        self.has_translucent_draws_culled(None)
    }

    pub fn has_translucent_draws_culled(&self, culling: Option<&CullingFrameResult>) -> bool {
        self.textured_draws.iter().any(|d| {
            (d.is_glass || d.alpha_blend)
                && d.instance_count > 0
                && culling_allows_visible(culling, &d.arena_key)
        })
    }

    /// Computes a back-to-front split `(split_idx, total_len)` when `>= 2` volumetric (non-thin-walled)
    /// glass draws are visible so Pass 2.5 can execute a 2-layer iterative grab-pass and keep
    /// glass-behind-glass visible (`#35`).
    pub fn volumetric_glass_split_index(
        &self,
        camera_pos: glam::Vec3,
        culling: Option<&CullingFrameResult>,
    ) -> Option<(usize, usize)> {
        let mut scratch = self.translucent_sort_scratch.borrow_mut();
        scratch.clear();
        for (i, d) in self.textured_draws.iter().enumerate() {
            if (d.is_glass || d.alpha_blend)
                && d.instance_count > 0
                && culling_allows_visible(culling, &d.arena_key)
            {
                let c = glam::Vec3::from_array(d.centroid);
                scratch.push((i, c.distance_squared(camera_pos)));
            }
        }
        let total = scratch.len();
        if total < 2 {
            return None;
        }
        scratch.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        let vol_positions: Vec<usize> = scratch
            .iter()
            .enumerate()
            .filter_map(|(pos, &(idx, _))| {
                let d = &self.textured_draws[idx];
                (d.is_glass && !d.is_thin_glass).then_some(pos)
            })
            .collect();
        if vol_positions.len() < 2 {
            return None;
        }
        let split = vol_positions[vol_positions.len() / 2];
        if split > 0 && split < total {
            Some((split, total))
        } else {
            None
        }
    }

    pub fn update_camera(&self, queue: &wgpu::Queue, uniform: &CameraUniform) {
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(uniform));
    }

    /// Uploads active scene lights (`Point`, `Spot`, `Rim`) into the GPU multi-light uniform buffer (`C1b`).
    pub fn update_scene_lights(&self, queue: &wgpu::Queue, scene: &tessel_core::SceneState) {
        let uniform = SceneLightsUniform::from_scene(scene);
        queue.write_buffer(&self.scene_lights_buffer, 0, bytemuck::bytes_of(&uniform));
    }
}

#[cfg(test)]
pub(crate) fn sort_back_to_front_indices(
    centroids: &[[f32; 3]],
    camera_pos: glam::Vec3,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..centroids.len()).collect();
    order.sort_by(|&a, &b| {
        let da = glam::Vec3::from_array(centroids[a]).distance_squared(camera_pos);
        let db = glam::Vec3::from_array(centroids[b]).distance_squared(camera_pos);
        db.total_cmp(&da).then_with(|| a.cmp(&b))
    });
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vertex::f32_to_f16_bits;

    #[test]
    fn f32_to_f16_bits_encodes_material_values_accurately() {
        assert_eq!(f32_to_f16_bits(0.0), 0x0000);
        assert_eq!(f32_to_f16_bits(1.0), 0x3c00);
        assert_eq!(f32_to_f16_bits(1.5), 0x3e00);
        assert_eq!(f32_to_f16_bits(20.0), 0x4d00);
        assert_eq!(f32_to_f16_bits(f32::NAN), 0x0000);
        assert_eq!(f32_to_f16_bits(f32::INFINITY), 0x0000);
    }

    #[test]
    fn sort_back_to_front_orders_farthest_centroid_first() {
        let cam = glam::Vec3::new(0.0, 0.0, 10.0);
        let centroids = [
            [0.0, 0.0, 5.0],  // dist 5 (nearest)
            [0.0, 0.0, -4.0], // dist 14 (farthest)
            [0.0, 0.0, 1.0],  // dist 9 (middle)
        ];
        assert_eq!(sort_back_to_front_indices(&centroids, cam), vec![1, 2, 0]);
    }

    #[test]
    fn compute_light_view_proj_frames_scene_bounds_in_clip_space() {
        let vp = compute_light_view_proj(
            glam::Vec3::new(0.5, 0.8, 0.3),
            [-2.0, 0.0, -2.0],
            [2.0, 3.0, 2.0],
        );
        for x in [-2.0_f32, 2.0] {
            for y in [0.0_f32, 3.0] {
                for z in [-2.0_f32, 2.0] {
                    let clip = vp * glam::Vec4::new(x, y, z, 1.0);
                    let ndc = clip.truncate() / clip.w;
                    assert!(
                        ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0 && (0.0..=1.0).contains(&ndc.z),
                        "corner ({x},{y},{z}) projected outside shadow frustum: {ndc:?}"
                    );
                }
            }
        }

        // Large-scene bounds (500m wide) must also project cleanly inside the orthographic shadow frustum.
        let large_vp = compute_light_view_proj(
            glam::Vec3::new(0.4, 0.85, 0.35),
            [-250.0, 0.0, -250.0],
            [250.0, 200.0, 250.0],
        );
        for x in [-250.0_f32, 250.0] {
            for y in [0.0_f32, 200.0] {
                for z in [-250.0_f32, 250.0] {
                    let clip = large_vp * glam::Vec4::new(x, y, z, 1.0);
                    let ndc = clip.truncate() / clip.w;
                    assert!(
                        ndc.x.abs() <= 1.0 && ndc.y.abs() <= 1.0 && (0.0..=1.0).contains(&ndc.z),
                        "large corner ({x},{y},{z}) projected outside shadow frustum: {ndc:?}"
                    );
                }
            }
        }
    }
}
