use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use tessel_core::{
    AlphaMode, CullingFrameResult, EnvironmentSettings, FrustumPlanes, LightingSettings,
    LookDevPreset, MeshMaterial, MeshTexture, NodeMaterialOverride, Palette, PaletteIndex,
    PostProcessSettings, StudioRenderConfig, SumieSettings, ViewportShadingMode,
};
use wgpu::util::DeviceExt;

use crate::arena::{
    ArenaSubDraw, DrawIndexedIndirectArgs, GpuTransformPool, GroupArenaKey, GroupArenaPool,
    IndirectDrawPool,
};
use crate::human_clay::{
    build_unit_human_clay_mesh, human_clay_part_world_matrices, human_clay_status_tint,
    HUMAN_CLAY_PART_COUNT,
};
use crate::mipmap::{compute_mip_level_count, generate_rgba_mip_chain, MipmapFilter};
use crate::overlay_pass::WalkthroughCapsuleOverlay;
use crate::shaders;
use crate::vertex::{
    f32_to_f16_bits, finite_or, srgb_rgb_to_linear, CameraUniform, ClayUniform, GpuModelMatrix,
    InstanceRaw, MaterialUniform, SceneLightsUniform, ShadowMapUniform, StructuralVertex,
    StudioVertex3D,
};
use crate::voxel_character::{
    build_unit_voxel_character_mesh, voxel_character_part_world_matrices,
    voxel_character_status_tint, VOXEL_CHAR_PART_COUNT,
};

const SHADOW_MAP_SIZE: u32 = 2048;

fn scene_bounds_sphere(min: [f32; 3], max: [f32; 3]) -> (glam::Vec3, f32) {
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
struct ShadowCacheKey {
    caster_fingerprint: u64,
    transform_upload_count: u64,
    skinning_pose_generation: u64,
    palette_dissolve_hash: u64,
    light_dir_bits: [u32; 3],
    bounds_bits: [u32; 6],
    cascade_enabled: bool,
    near_bounds_bits: [u32; 6],
}

#[inline]
fn frustum_allows_aabb(frustum: Option<&FrustumPlanes>, aabb: ([f32; 3], [f32; 3])) -> bool {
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
fn culling_allows_visible(culling: Option<&CullingFrameResult>, key: &GroupArenaKey) -> bool {
    let Some(cull) = culling else {
        return true;
    };
    match key {
        GroupArenaKey::ModularGroup(gp) => cull.is_group_visible(gp),
        GroupArenaKey::Root | GroupArenaKey::NodeGroup(_) => true,
    }
}

#[inline]
fn culling_allows_shadow(culling: Option<&CullingFrameResult>, key: &GroupArenaKey) -> bool {
    let Some(cull) = culling else {
        return true;
    };
    match key {
        GroupArenaKey::ModularGroup(gp) => cull.group_casts_shadow(gp),
        GroupArenaKey::Root | GroupArenaKey::NodeGroup(_) => true,
    }
}

#[inline]
fn is_valid_aabb_arr(b: ([f32; 3], [f32; 3])) -> bool {
    b.0.iter().all(|v| v.is_finite())
        && b.1.iter().all(|v| v.is_finite())
        && b.0[0] <= b.1[0]
        && b.0[1] <= b.1[1]
        && b.0[2] <= b.1[2]
}

#[inline]
fn aabbs_overlap(a: ([f32; 3], [f32; 3]), b: ([f32; 3], [f32; 3])) -> bool {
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
fn shadow_hash_u64(mut h: u64, v: u64) -> u64 {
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

struct TexturedMeshDraw {
    cache_id: u64,
    cache_fingerprint: u64,
    arena_key: GroupArenaKey,
    world_aabb: ([f32; 3], [f32; 3]),
    _texture: Option<wgpu::Texture>,
    _normal_texture: Option<wgpu::Texture>,
    _ao_texture: Option<wgpu::Texture>,
    _lightmap_texture: Option<wgpu::Texture>,
    _matcap_texture: Option<wgpu::Texture>,
    _face_sdf_texture: Option<wgpu::Texture>,
    _hatching_texture: Option<wgpu::Texture>,
    _material_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    vertex_buffer: wgpu::Buffer,
    structural_vb: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    instance_start: u32,
    instance_count: u32,
    cast_shadow: bool,
    has_alpha_mask: bool,
    has_dissolve: bool,
    base_double_sided: bool,
    double_sided: bool,
    is_glass: bool,
    alpha_blend: bool,
    centroid: [f32; 3],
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

/// Renders shaded 3D Voxel & Low-Poly meshes using unified slab per-group GPU arenas (`O1`, `AR3.1`),
/// indirect multi-draw (`AR3.1`), GPU `ModelMatrix` storage buffer (`O2`), hardware GPU instancing
/// (`B5`), packed 44B/24B vertices (`B4`), and a dedicated zero-texture `structural_clay.wgsl`
/// pipeline (`A6`), alongside full PBR, NPR Sumi-e, Pass 2.5 glass refraction, 2-cascade directional
/// shadow maps with dissolve/cutout support, mipmapped anisotropic filtering, separated ambient/IBL
/// SSAO, and cubemap/tilted multi-mip planar reflections (`C2d`, `AR3.1`, `AR3.2`).
pub struct MeshPass {
    pipeline: wgpu::RenderPipeline,
    pipeline_double_sided: wgpu::RenderPipeline,
    pipeline_planar_reflection: wgpu::RenderPipeline,
    blend_pipeline: wgpu::RenderPipeline,
    glass_pipeline: wgpu::RenderPipeline,
    outline_pipeline: wgpu::RenderPipeline,
    shadow_depth_pipeline: wgpu::RenderPipeline,
    shadow_depth_pipeline_double_sided: wgpu::RenderPipeline,
    shadow_depth_dissolve_pipeline: wgpu::RenderPipeline,
    shadow_depth_dissolve_pipeline_double_sided: wgpu::RenderPipeline,
    clay_pipeline: wgpu::RenderPipeline,
    clay_pipeline_double_sided: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    glass_opaque_bgl: wgpu::BindGroupLayout,
    glass_opaque_sampler: wgpu::Sampler,
    glass_opaque_bg: wgpu::BindGroup,
    camera_buffer: wgpu::Buffer,
    clay_uniform_buffer: wgpu::Buffer,
    clay_bg: wgpu::BindGroup,
    _default_material_buffer: wgpu::Buffer,
    palette_texture: wgpu::Texture,
    palette_view: wgpu::TextureView,
    palette_mat_texture: wgpu::Texture,
    palette_mat_view: wgpu::TextureView,
    _default_normal_texture: wgpu::Texture,
    default_normal_view: wgpu::TextureView,
    _default_white_texture: wgpu::Texture,
    default_white_view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    aniso_sampler: wgpu::Sampler,
    aniso_repeat_sampler: wgpu::Sampler,
    reflection_sampler: wgpu::Sampler,
    bind_group: wgpu::BindGroup,
    _shadow_depth_texture: wgpu::Texture,
    shadow_depth_array_view: wgpu::TextureView,
    shadow_depth_c0_view: wgpu::TextureView,
    shadow_depth_c1_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    shadow_sample_bgl: wgpu::BindGroupLayout,
    shadow_uniform_buffer: wgpu::Buffer,
    shadow_c1_uniform_buffer: wgpu::Buffer,
    refl_shadow_uniform_buffer: wgpu::Buffer,
    scene_lights_buffer: wgpu::Buffer,
    shadow_depth_bg: wgpu::BindGroup,
    shadow_depth_c1_bg: wgpu::BindGroup,
    shadow_sample_bg: wgpu::BindGroup,
    shadow_sample_refl_pass_bg: wgpu::BindGroup,
    transform_pool: GpuTransformPool,
    human_clay_vb: wgpu::Buffer,
    human_clay_ib: wgpu::Buffer,
    human_clay_part_ranges: [std::ops::Range<u32>; HUMAN_CLAY_PART_COUNT],
    human_clay_instance_buffer: wgpu::Buffer,
    _human_clay_model_buffer: wgpu::Buffer,
    human_clay_model_bg: wgpu::BindGroup,
    voxel_char_vb: wgpu::Buffer,
    voxel_char_ib: wgpu::Buffer,
    voxel_char_part_ranges: [std::ops::Range<u32>; VOXEL_CHAR_PART_COUNT],
    voxel_char_instance_buffer: wgpu::Buffer,
    group_arenas: GroupArenaPool,
    indirect_pool: IndirectDrawPool,
    indirect_cmd_scratch: std::cell::RefCell<Vec<DrawIndexedIndirectArgs>>,
    textured_draws: Vec<TexturedMeshDraw>,
    geometry_generation: u64,
    cached_shadow_key: Cell<Option<ShadowCacheKey>>,
    shadow_map_render_count: Cell<u64>,
    shadow_cascade_render_count: Cell<u64>,
    last_shadow_frustum_radius_m: Cell<f32>,
    custom_mesh_upload_count: u64,
    last_draw_call_count: Cell<u64>,
    last_instanced_count: Cell<u64>,
    arena_frustum_culled_count: Cell<u64>,
    structural_clay_draw_count: Cell<u64>,
    defaults_uploaded: Cell<bool>,
    last_palette_hash: Cell<Option<u64>>,
    palette_has_dissolve: Cell<bool>,
    palette_dissolve_hash: Cell<u64>,
    translucent_sort_scratch: std::cell::RefCell<Vec<(usize, f32)>>,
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
        let mesh_shader_src = shaders::mesh_3d_wgsl();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-mesh-3d-shader"),
            source: wgpu::ShaderSource::Wgsl(mesh_shader_src.into()),
        });

        let initial_cam = CameraUniform {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 5.0, 5.0, 1.0],
            light_dir: [0.55, 0.82, 0.45, 0.0],
        };
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-mesh-camera-uniform"),
            contents: bytemuck::bytes_of(&initial_cam),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let palette_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-palette-256x1"),
            size: wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let palette_view = palette_texture.create_view(&wgpu::TextureViewDescriptor::default());
        // 256x4 Rgba16Float Palette Material LUT:
        // Row 0 (v=0.125): [roughness, metallic, emissive_hdr, transmission]
        // Row 1 (v=0.375): [ior, wrap_sss_strength, fresnel_fade_power, dissolve_threshold]
        // Row 2 (v=0.625): [sss_tint.r, sss_tint.g, sss_tint.b, dissolve_noise_scale]
        // Row 3 (v=0.875): reserved [0.0, 0.0, 0.0, 0.0]
        let palette_mat_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-palette-mat-lut-256x4"),
            size: wgpu::Extent3d {
                width: 256,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let palette_mat_view =
            palette_mat_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-palette-sampler"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let aniso_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-surface-aniso16-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let aniso_repeat_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-surface-aniso16-repeat-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let reflection_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-reflection-trilinear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let default_normal_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-default-flat-normal-1x1"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let default_normal_view =
            default_normal_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let default_white_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-default-white-1x1"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let default_white_view =
            default_white_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let default_material = MaterialUniform::default();
        let default_material_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-default-material-uniform"),
                contents: bytemuck::bytes_of(&default_material),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-mesh-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 12,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-mesh-bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&palette_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: default_material_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&default_normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&default_white_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&default_white_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&default_white_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&palette_mat_view),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&default_white_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::Sampler(&aniso_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: wgpu::BindingResource::TextureView(&default_white_view),
                },
            ],
        });

        let shadow_depth_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-dir-shadow-depth-2048x2"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 2,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_depth_array_view =
            shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("tessel-dir-shadow-depth-array-view"),
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_array_layer: 0,
                array_layer_count: Some(2),
                ..Default::default()
            });
        let shadow_depth_c0_view = shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("tessel-dir-shadow-depth-c0-view"),
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: 0,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let shadow_depth_c1_view = shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("tessel-dir-shadow-depth-c1-view"),
            dimension: Some(wgpu::TextureViewDimension::D2),
            base_array_layer: 1,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-dir-shadow-cmp-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shadow_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-dir-shadow-uniform"),
            contents: bytemuck::bytes_of(&ShadowMapUniform::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let shadow_c1_uniform_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-dir-shadow-c1-uniform"),
                contents: bytemuck::bytes_of(&ShadowMapUniform::default()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let refl_shadow_uniform_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-planar-refl-shadow-uniform"),
                contents: bytemuck::bytes_of(&ShadowMapUniform::default()),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let scene_lights_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-scene-lights-uniform"),
            contents: bytemuck::bytes_of(&SceneLightsUniform::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let shadow_depth_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-shadow-depth-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let shadow_depth_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-shadow-depth-bg"),
            layout: &shadow_depth_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_uniform_buffer.as_entire_binding(),
            }],
        });
        let shadow_depth_c1_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-shadow-depth-c1-bg"),
            layout: &shadow_depth_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_c1_uniform_buffer.as_entire_binding(),
            }],
        });

        let shadow_sample_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-shadow-sample-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let shadow_sample_bg = create_shadow_sample_bind_group(
            device,
            &shadow_sample_bgl,
            "tessel-shadow-sample-bg",
            &shadow_uniform_buffer,
            &shadow_depth_array_view,
            &shadow_sampler,
            &scene_lights_buffer,
            env_cubemap_view,
            planar_refl_view,
            &reflection_sampler,
            &default_white_view,
        );
        let shadow_sample_refl_pass_bg = create_shadow_sample_bind_group(
            device,
            &shadow_sample_bgl,
            "tessel-shadow-sample-refl-pass-bg",
            &refl_shadow_uniform_buffer,
            &shadow_depth_array_view,
            &shadow_sampler,
            &scene_lights_buffer,
            env_cubemap_view,
            dummy_planar_view,
            &reflection_sampler,
            &default_white_view,
        );

        let transform_pool = GpuTransformPool::new(device);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-mesh-pipeline-layout"),
            bind_group_layouts: &[&bgl, &shadow_sample_bgl, transform_pool.model_bgl()],
            push_constant_ranges: &[],
        });

        let studio_vb_layouts = [
            StudioVertex3D::vertex_layout(),
            InstanceRaw::vertex_layout(),
        ];
        let structural_vb_layouts = [
            StructuralVertex::vertex_layout(),
            InstanceRaw::vertex_layout(),
        ];

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-mesh-3d-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &studio_vb_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        });
        let pipeline_double_sided =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tessel-mesh-3d-double-sided-pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &studio_vb_layouts,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview: None,
                cache: None,
            });
        let pipeline_planar_reflection =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tessel-mesh-3d-planar-reflection-pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &studio_vb_layouts,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: 1,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview: None,
                cache: None,
            });

        let shadow_shader_src = shaders::shadow_depth_wgsl();
        let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-shadow-depth-shader"),
            source: wgpu::ShaderSource::Wgsl(shadow_shader_src.into()),
        });
        let shadow_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tessel-shadow-depth-pipeline-layout"),
                bind_group_layouts: &[&shadow_depth_bgl, transform_pool.model_bgl()],
                push_constant_ranges: &[],
            });
        let shadow_depth_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tessel-shadow-depth-pipeline"),
                layout: Some(&shadow_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_main"),
                    buffers: &structural_vb_layouts,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });
        let shadow_depth_pipeline_double_sided =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tessel-shadow-depth-double-sided-pipeline"),
                layout: Some(&shadow_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_shader,
                    entry_point: Some("vs_main"),
                    buffers: &structural_vb_layouts,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: None,
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });
        let shadow_dissolve_shader_src = shaders::shadow_depth_dissolve_wgsl();
        let shadow_dissolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-shadow-depth-dissolve-shader"),
            source: wgpu::ShaderSource::Wgsl(shadow_dissolve_shader_src.into()),
        });
        let shadow_dissolve_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tessel-shadow-depth-dissolve-pipeline-layout"),
                bind_group_layouts: &[&shadow_depth_bgl, transform_pool.model_bgl(), &bgl],
                push_constant_ranges: &[],
            });
        let shadow_depth_dissolve_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tessel-shadow-depth-dissolve-pipeline"),
                layout: Some(&shadow_dissolve_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_dissolve_shader,
                    entry_point: Some("vs_main"),
                    buffers: &studio_vb_layouts,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shadow_dissolve_shader,
                    entry_point: Some("fs_main"),
                    targets: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: Some(wgpu::Face::Back),
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });
        let shadow_depth_dissolve_pipeline_double_sided =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tessel-shadow-depth-dissolve-double-sided-pipeline"),
                layout: Some(&shadow_dissolve_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shadow_dissolve_shader,
                    entry_point: Some("vs_main"),
                    buffers: &studio_vb_layouts,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shadow_dissolve_shader,
                    entry_point: Some("fs_main"),
                    targets: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        let blend_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-mesh-3d-blend-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &studio_vb_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        });

        let glass_opaque_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-glass-opaque-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let glass_opaque_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-glass-opaque-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let glass_opaque_bg = create_glass_opaque_bind_group(
            device,
            &glass_opaque_bgl,
            opaque_copy_view,
            &glass_opaque_sampler,
        );

        let glass_shader_src = shaders::glass_3d_wgsl();
        let glass_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-glass-3d-shader"),
            source: wgpu::ShaderSource::Wgsl(glass_shader_src.into()),
        });
        let glass_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tessel-glass-pipeline-layout"),
                bind_group_layouts: &[
                    &bgl,
                    &shadow_sample_bgl,
                    transform_pool.model_bgl(),
                    &glass_opaque_bgl,
                ],
                push_constant_ranges: &[],
            });
        let glass_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-glass-3d-pipeline"),
            layout: Some(&glass_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &glass_shader,
                entry_point: Some("vs_main"),
                buffers: &studio_vb_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &glass_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        });

        let outline_shader_src = shaders::outline_hull_wgsl();
        let outline_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-outline-hull-shader"),
            source: wgpu::ShaderSource::Wgsl(outline_shader_src.into()),
        });
        let outline_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-outline-hull-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &outline_shader,
                entry_point: Some("vs_main"),
                buffers: &studio_vb_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &outline_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Front),
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        });

        // Dedicated zero-texture Structural Clay pipeline (`A6`, `B4`).
        let clay_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-structural-clay-uniform"),
            contents: bytemuck::bytes_of(&ClayUniform::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let clay_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-structural-clay-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let clay_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-structural-clay-bg"),
            layout: &clay_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: clay_uniform_buffer.as_entire_binding(),
                },
            ],
        });
        let clay_shader_src = shaders::structural_clay_wgsl();
        let clay_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-structural-clay-shader"),
            source: wgpu::ShaderSource::Wgsl(clay_shader_src.into()),
        });
        let clay_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-structural-clay-pipeline-layout"),
            bind_group_layouts: &[&clay_bgl, transform_pool.model_bgl()],
            push_constant_ranges: &[],
        });
        let clay_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-structural-clay-pipeline"),
            layout: Some(&clay_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &clay_shader,
                entry_point: Some("vs_main"),
                buffers: &structural_vb_layouts,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &clay_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                front_face: wgpu::FrontFace::Ccw,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview: None,
            cache: None,
        });
        let clay_pipeline_double_sided =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("tessel-structural-clay-double-sided-pipeline"),
                layout: Some(&clay_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &clay_shader,
                    entry_point: Some("vs_main"),
                    buffers: &structural_vb_layouts,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &clay_shader,
                    entry_point: Some("fs_main"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: color_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    front_face: wgpu::FrontFace::Ccw,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: depth_format,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview: None,
                cache: None,
            });

        let human_clay_mesh = build_unit_human_clay_mesh();
        let human_clay_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-human-clay-vb"),
            contents: bytemuck::cast_slice(&human_clay_mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let human_clay_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-human-clay-ib"),
            contents: bytemuck::cast_slice(&human_clay_mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let human_clay_part_ranges = human_clay_mesh.part_ranges;
        let default_clay_instances = [InstanceRaw::default(); HUMAN_CLAY_PART_COUNT];
        let human_clay_instance_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-human-clay-instance-vb"),
                contents: bytemuck::cast_slice(&default_clay_instances),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
        let human_clay_model_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-human-clay-model-ssbo"),
                contents: bytemuck::bytes_of(&GpuModelMatrix::default()),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let human_clay_model_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-human-clay-model-bg"),
            layout: transform_pool.model_bgl(),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: human_clay_model_buffer.as_entire_binding(),
            }],
        });

        let voxel_char_mesh = build_unit_voxel_character_mesh();
        let voxel_char_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-voxel-char-vb"),
            contents: bytemuck::cast_slice(&voxel_char_mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let voxel_char_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-voxel-char-ib"),
            contents: bytemuck::cast_slice(&voxel_char_mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let voxel_char_part_ranges = voxel_char_mesh.part_ranges;
        let default_voxel_char_instances = [InstanceRaw::default(); VOXEL_CHAR_PART_COUNT];
        let voxel_char_instance_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-voxel-char-instance-vb"),
                contents: bytemuck::cast_slice(&default_voxel_char_instances),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });

        let indirect_pool = IndirectDrawPool::new(device);

        Self {
            pipeline,
            pipeline_double_sided,
            pipeline_planar_reflection,
            blend_pipeline,
            glass_pipeline,
            outline_pipeline,
            shadow_depth_pipeline,
            shadow_depth_pipeline_double_sided,
            shadow_depth_dissolve_pipeline,
            shadow_depth_dissolve_pipeline_double_sided,
            clay_pipeline,
            clay_pipeline_double_sided,
            bgl,
            glass_opaque_bgl,
            glass_opaque_sampler,
            glass_opaque_bg,
            camera_buffer,
            clay_uniform_buffer,
            clay_bg,
            _default_material_buffer: default_material_buffer,
            palette_texture,
            palette_view,
            palette_mat_texture,
            palette_mat_view,
            _default_normal_texture: default_normal_texture,
            default_normal_view,
            _default_white_texture: default_white_texture,
            default_white_view,
            sampler,
            aniso_sampler,
            aniso_repeat_sampler,
            reflection_sampler,
            bind_group,
            _shadow_depth_texture: shadow_depth_texture,
            shadow_depth_array_view,
            shadow_depth_c0_view,
            shadow_depth_c1_view,
            shadow_sampler,
            shadow_sample_bgl,
            shadow_uniform_buffer,
            shadow_c1_uniform_buffer,
            refl_shadow_uniform_buffer,
            scene_lights_buffer,
            shadow_depth_bg,
            shadow_depth_c1_bg,
            shadow_sample_bg,
            shadow_sample_refl_pass_bg,
            transform_pool,
            human_clay_vb,
            human_clay_ib,
            human_clay_part_ranges,
            human_clay_instance_buffer,
            _human_clay_model_buffer: human_clay_model_buffer,
            human_clay_model_bg,
            voxel_char_vb,
            voxel_char_ib,
            voxel_char_part_ranges,
            voxel_char_instance_buffer,
            group_arenas: GroupArenaPool::new(),
            indirect_pool,
            indirect_cmd_scratch: std::cell::RefCell::new(Vec::new()),
            textured_draws: Vec::new(),
            geometry_generation: 1,
            cached_shadow_key: Cell::new(None),
            shadow_map_render_count: Cell::new(0),
            shadow_cascade_render_count: Cell::new(0),
            last_shadow_frustum_radius_m: Cell::new(0.0),
            custom_mesh_upload_count: 0,
            last_draw_call_count: Cell::new(0),
            last_instanced_count: Cell::new(0),
            arena_frustum_culled_count: Cell::new(0),
            structural_clay_draw_count: Cell::new(0),
            defaults_uploaded: Cell::new(false),
            last_palette_hash: Cell::new(None),
            palette_has_dissolve: Cell::new(false),
            palette_dissolve_hash: Cell::new(0),
            translucent_sort_scratch: std::cell::RefCell::new(Vec::new()),
        }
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

    pub fn upload_palette(&self, queue: &wgpu::Queue, palette: &Palette) {
        if !self.defaults_uploaded.get() {
            // Initialize 1x1 flat tangent-space normal map (0, 0, 1) -> [128, 128, 255, 255] once.
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self._default_normal_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &[128u8, 128, 255, 255],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self._default_white_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &[255u8, 255, 255, 255],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4),
                    rows_per_image: Some(1),
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            self.defaults_uploaded.set(true);
        }

        let mut rgba = [255u8; 256 * 4];
        let mut lut_f16 = [0u16; 256 * 4 * 4];
        // Initialize default matte material values across all 256 slots.
        let def_rough = f32_to_f16_bits(0.85);
        let def_ior = f32_to_f16_bits(1.5);
        let def_sss_r = f32_to_f16_bits(1.0);
        let def_sss_g = f32_to_f16_bits(0.35);
        let def_sss_b = f32_to_f16_bits(0.2);
        let def_dissolve_scale = f32_to_f16_bits(6.0);
        for slot in 0..256usize {
            lut_f16[slot * 4] = def_rough;
            lut_f16[(256 + slot) * 4] = def_ior;
            let row2 = (512 + slot) * 4;
            lut_f16[row2] = def_sss_r;
            lut_f16[row2 + 1] = def_sss_g;
            lut_f16[row2 + 2] = def_sss_b;
            lut_f16[row2 + 3] = def_dissolve_scale;
        }
        let mut any_palette_dissolve = false;
        let mut pal_dissolve_hash = 0xcbf2_9ce4_8422_2325u64;
        for raw in 1u8..=255 {
            if let Ok(idx) = PaletteIndex::new(raw) {
                if let Some(entry) = palette.get(idx) {
                    let slot = usize::from(raw);
                    let base = slot * 4;
                    rgba[base] = entry.color.r;
                    rgba[base + 1] = entry.color.g;
                    rgba[base + 2] = entry.color.b;
                    rgba[base + 3] = entry.color.a;
                    lut_f16[base] = f32_to_f16_bits(entry.roughness.clamp(0.05, 1.0));
                    lut_f16[base + 1] = f32_to_f16_bits(entry.metallic.clamp(0.0, 1.0));
                    lut_f16[base + 2] = f32_to_f16_bits(entry.emissive.clamp(0.0, 20.0));
                    lut_f16[base + 3] = f32_to_f16_bits(entry.transmission.clamp(0.0, 1.0));
                    let row1 = (256 + slot) * 4;
                    let d_thresh = finite_or(entry.dissolve_threshold, 0.0).clamp(0.0, 1.0);
                    let d_scale = finite_or(entry.dissolve_noise_scale, 6.0).clamp(0.5, 64.0);
                    lut_f16[row1] = f32_to_f16_bits(entry.ior.clamp(1.0, 2.5));
                    lut_f16[row1 + 1] = f32_to_f16_bits(entry.wrap_sss_strength.clamp(0.0, 1.0));
                    lut_f16[row1 + 2] = f32_to_f16_bits(entry.fresnel_fade_power.clamp(0.0, 8.0));
                    lut_f16[row1 + 3] = f32_to_f16_bits(d_thresh);
                    let row2 = (512 + slot) * 4;
                    lut_f16[row2] = f32_to_f16_bits(entry.sss_tint[0].clamp(0.0, 1.0));
                    lut_f16[row2 + 1] = f32_to_f16_bits(entry.sss_tint[1].clamp(0.0, 1.0));
                    lut_f16[row2 + 2] = f32_to_f16_bits(entry.sss_tint[2].clamp(0.0, 1.0));
                    lut_f16[row2 + 3] = f32_to_f16_bits(d_scale);
                    // Row 3 (v=0.875): linear HDR dissolve burn-edge color*intensity (.rgb) + width (.a) (`AR3.2`)
                    let edge_lin = srgb_rgb_to_linear(entry.dissolve_edge_color, [1.0, 0.35, 0.05]);
                    let edge_int = finite_or(entry.dissolve_edge_intensity, 0.0).clamp(0.0, 20.0);
                    let edge_w = finite_or(entry.dissolve_edge_width, 0.0).clamp(0.0, 0.5);
                    let row3 = (768 + slot) * 4;
                    lut_f16[row3] = f32_to_f16_bits(edge_lin[0] * edge_int);
                    lut_f16[row3 + 1] = f32_to_f16_bits(edge_lin[1] * edge_int);
                    lut_f16[row3 + 2] = f32_to_f16_bits(edge_lin[2] * edge_int);
                    lut_f16[row3 + 3] = f32_to_f16_bits(edge_w);
                    if d_thresh > 1e-4 {
                        any_palette_dissolve = true;
                        pal_dissolve_hash = shadow_hash_u64(
                            pal_dissolve_hash,
                            (u64::from(raw) << 48)
                                | (u64::from(d_thresh.to_bits()) << 16)
                                    ^ u64::from(d_scale.to_bits()),
                        );
                    }
                }
            }
        }
        self.palette_has_dissolve.set(any_palette_dissolve);
        self.palette_dissolve_hash.set(if any_palette_dissolve {
            pal_dissolve_hash
        } else {
            0
        });
        let mut pal_hash = 0xcbf2_9ce4_8422_2325u64;
        for &b in &rgba {
            pal_hash ^= u64::from(b);
            pal_hash = pal_hash.wrapping_mul(0x1000_0000_01b3);
        }
        for &w in &lut_f16 {
            for b in w.to_le_bytes() {
                pal_hash ^= u64::from(b);
                pal_hash = pal_hash.wrapping_mul(0x1000_0000_01b3);
            }
        }
        if self.last_palette_hash.get() == Some(pal_hash) {
            return;
        }
        self.last_palette_hash.set(Some(pal_hash));

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.palette_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256 * 4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.palette_mat_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&lut_f16),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256 * 8),
                rows_per_image: Some(4),
            },
            wgpu::Extent3d {
                width: 256,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
    }

    pub(crate) fn group_arena_matches(
        &self,
        key: &GroupArenaKey,
        geometry_fingerprint: u64,
    ) -> bool {
        self.group_arenas
            .matches_geometry(key, geometry_fingerprint)
    }

    pub(crate) fn update_group_arena_sub_draws(
        &mut self,
        key: &GroupArenaKey,
        sub_draws: Vec<ArenaSubDraw>,
        world_aabb: ([f32; 3], [f32; 3]),
    ) {
        self.group_arenas
            .update_sub_draws(key, sub_draws, world_aabb);
    }

    pub(crate) fn clear_group_arena_sub_draws(&mut self, key: &GroupArenaKey) {
        self.group_arenas.clear_sub_draws(key);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upload_group_arena(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: GroupArenaKey,
        geometry_fingerprint: u64,
        studio_vertices: &[StudioVertex3D],
        structural_vertices: &[StructuralVertex],
        indices: &[u32],
        sub_draws: Vec<ArenaSubDraw>,
        world_aabb: ([f32; 3], [f32; 3]),
    ) {
        self.group_arenas.upload_group(
            device,
            queue,
            key,
            geometry_fingerprint,
            studio_vertices,
            structural_vertices,
            indices,
            sub_draws,
            world_aabb,
        );
        self.geometry_generation = self.geometry_generation.saturating_add(1);
    }

    pub(crate) fn retain_group_arenas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        live_keys: &HashSet<GroupArenaKey>,
    ) {
        if self.group_arenas.retain_groups(device, queue, live_keys) {
            self.geometry_generation = self.geometry_generation.saturating_add(1);
        }
    }

    pub(crate) fn clear_group_arenas(&mut self) {
        if self.group_arenas.has_any_draws() || self.group_arenas.len() > 0 {
            self.group_arenas.clear();
            self.geometry_generation = self.geometry_generation.saturating_add(1);
        }
    }

    /// Uploads the GPU `ModelMatrix` storage buffer (`O2`) and `InstanceRaw` instance buffer (`B5`)
    /// only when transform bytes actually change.
    pub(crate) fn upload_transforms(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        model_matrices: &[GpuModelMatrix],
        instances: &[InstanceRaw],
    ) {
        if self
            .transform_pool
            .upload(device, queue, model_matrices, instances)
        {
            self.geometry_generation = self.geometry_generation.saturating_add(1);
        }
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

    /// Returns `true` when `textured_draws` already holds an up-to-date GPU draw for `(cache_id, cache_fingerprint)`.
    pub(crate) fn has_custom_mesh(&self, cache_id: u64, cache_fingerprint: u64) -> bool {
        cache_id != 0
            && self
                .textured_draws
                .iter()
                .any(|d| d.cache_id == cache_id && d.cache_fingerprint == cache_fingerprint)
    }

    /// Synchronizes custom/textured GPU draws while reusing existing GPU textures & local-space
    /// vertex buffers for any draw whose `(cache_id, cache_fingerprint)` is unchanged (`A3`, `O2`).
    pub fn upload_custom_meshes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        items: &[CustomMeshUpload<'_>],
    ) {
        let mut existing: HashMap<u64, TexturedMeshDraw> = self
            .textured_draws
            .drain(..)
            .map(|d| (d.cache_id, d))
            .collect();
        let mut next_draws = Vec::with_capacity(items.len());
        let mut any_changed = false;

        for item in items {
            if item.cache_id != 0 {
                if let Some(mut prev) = existing.remove(&item.cache_id) {
                    if prev.cache_fingerprint == item.cache_fingerprint {
                        prev.arena_key = item.arena_key.clone();
                        prev.world_aabb = item.world_aabb;
                        prev.instance_start = item.instance_start;
                        prev.instance_count = item.instance_count;
                        prev.centroid = item.world_centroid;
                        prev.double_sided = prev.base_double_sided || item.flipped_winding;
                        if let Some((vb, svb)) = &item.preallocated_buffers {
                            prev.vertex_buffer = vb.clone();
                            prev.structural_vb = svb.clone();
                        }
                        next_draws.push(prev);
                        continue;
                    }
                    // Previous draw existed and its fingerprint changed; even if the replacement
                    // is now empty, geometry_generation must advance so stale shadows invalidate (`F4`).
                    any_changed = true;
                }
            }
            let (opt_tex, mat, vertices, indices) =
                (item.texture, item.material, &item.vertices, &item.indices);
            if (item.preallocated_buffers.is_none() && vertices.is_empty())
                || indices.is_empty()
                || item.instance_count == 0
            {
                continue;
            }
            any_changed = true;
            self.custom_mesh_upload_count = self.custom_mesh_upload_count.saturating_add(1);
            let alpha_cutoff = match mat.alpha_mode {
                AlphaMode::Mask { cutoff } => cutoff.clamp(1e-4, 1.0),
                _ => 0.0,
            };
            let (gpu_matcap_tex, custom_matcap_view) = upload_optional_rgba_texture(
                device,
                queue,
                "tessel-lowpoly-matcap-tex",
                wgpu::TextureFormat::Rgba8UnormSrgb,
                item.matcap_map,
                Some(MipmapFilter::SrgbColor),
            );
            let (gpu_sdf_tex, custom_sdf_view) = upload_optional_rgba_texture(
                device,
                queue,
                "tessel-lowpoly-facesdf-tex",
                wgpu::TextureFormat::Rgba8Unorm,
                item.face_sdf_map,
                Some(MipmapFilter::LinearData),
            );
            let (gpu_hatch_tex, custom_hatch_view) = upload_optional_rgba_texture(
                device,
                queue,
                "tessel-lowpoly-hatching-tex",
                wgpu::TextureFormat::Rgba8Unorm,
                item.hatching_ramp_map,
                Some(MipmapFilter::LinearData),
            );

            let (sdf_lx, sdf_ly, sdf_lz, has_sdf_override) = match mat.face_sdf_light_override {
                Some([x, y, z]) => (x, y, z, 1.0),
                None => (0.0, 0.0, 1.0, 0.0),
            };
            let has_ov_c2b = item.node_override.has_c2b_shading();
            let has_mat_c2b = mat.has_c2b_shading();
            let has_c2b_override = has_ov_c2b || has_mat_c2b;
            let (
                wrap_sss,
                sss_tint,
                fresnel_fade,
                dissolve_scale,
                dissolve_thresh,
                dissolve_edge_w,
                dissolve_edge_col,
                dissolve_edge_int,
            ) = if has_ov_c2b {
                (
                    finite_or(item.node_override.wrap_sss_strength, 0.0).clamp(0.0, 1.0),
                    [
                        finite_or(item.node_override.sss_tint[0], 1.0).clamp(0.0, 1.0),
                        finite_or(item.node_override.sss_tint[1], 0.35).clamp(0.0, 1.0),
                        finite_or(item.node_override.sss_tint[2], 0.2).clamp(0.0, 1.0),
                    ],
                    finite_or(item.node_override.fresnel_fade_power, 0.0).clamp(0.0, 8.0),
                    finite_or(item.node_override.dissolve_noise_scale, 6.0).clamp(0.5, 64.0),
                    finite_or(item.node_override.dissolve_threshold, 0.0).clamp(0.0, 1.0),
                    finite_or(item.node_override.dissolve_edge_width, 0.0).clamp(0.0, 0.5),
                    srgb_rgb_to_linear(item.node_override.dissolve_edge_color, [1.0, 0.35, 0.05]),
                    finite_or(item.node_override.dissolve_edge_intensity, 0.0).clamp(0.0, 20.0),
                )
            } else {
                (
                    finite_or(mat.wrap_sss_strength, 0.0).clamp(0.0, 1.0),
                    [
                        finite_or(mat.sss_tint[0], 1.0).clamp(0.0, 1.0),
                        finite_or(mat.sss_tint[1], 0.35).clamp(0.0, 1.0),
                        finite_or(mat.sss_tint[2], 0.2).clamp(0.0, 1.0),
                    ],
                    finite_or(mat.fresnel_fade_power, 0.0).clamp(0.0, 8.0),
                    finite_or(mat.dissolve_noise_scale, 6.0).clamp(0.5, 64.0),
                    finite_or(mat.dissolve_threshold, 0.0).clamp(0.0, 1.0),
                    finite_or(mat.dissolve_edge_width, 0.0).clamp(0.0, 0.5),
                    srgb_rgb_to_linear(mat.dissolve_edge_color, [1.0, 0.35, 0.05]),
                    finite_or(mat.dissolve_edge_intensity, 0.0).clamp(0.0, 20.0),
                )
            };
            let albedo_mip_filter = if item.pixel_art_nearest {
                None
            } else {
                Some(MipmapFilter::SrgbColor)
            };
            let (gpu_tex, custom_view) = upload_optional_rgba_texture(
                device,
                queue,
                "tessel-lowpoly-rgba-tex",
                wgpu::TextureFormat::Rgba8UnormSrgb,
                opt_tex,
                albedo_mip_filter,
            );
            let (gpu_norm_tex, custom_norm_view) = upload_optional_rgba_texture(
                device,
                queue,
                "tessel-lowpoly-normal-tex",
                wgpu::TextureFormat::Rgba8Unorm,
                item.normal_map,
                Some(MipmapFilter::NormalMap),
            );
            let (gpu_ao_tex, custom_ao_view) = upload_optional_rgba_texture(
                device,
                queue,
                "tessel-lowpoly-ao-tex",
                wgpu::TextureFormat::Rgba8Unorm,
                item.ao_map,
                Some(MipmapFilter::LinearData),
            );
            let hdr_lm_range = finite_or(mat.lightmap_hdr_range, 0.0).clamp(0.0, 64.0);
            let (gpu_lightmap_tex, custom_lightmap_view) = if hdr_lm_range > 0.0 {
                upload_optional_hdr_rgbm_lightmap_texture(
                    device,
                    queue,
                    "tessel-lowpoly-hdr-lightmap-tex",
                    item.lightmap,
                    hdr_lm_range,
                )
            } else {
                upload_optional_rgba_texture(
                    device,
                    queue,
                    "tessel-lowpoly-lightmap-tex",
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                    item.lightmap,
                    Some(MipmapFilter::SrgbColor),
                )
            };

            let tri_scale = if mat.triplanar_mapping {
                finite_or(mat.triplanar_scale, 1.0).clamp(0.05, 64.0)
            } else {
                0.0
            };
            let tri_sharpness = finite_or(mat.triplanar_sharpness, 4.0).clamp(1.0, 16.0);
            let use_palette_mat_lut = item.force_palette_lut
                || (custom_view.is_none()
                    && mat.metallic == 0.0
                    && (mat.roughness - 0.85).abs() < 1e-4
                    && mat.emissive == [0.0, 0.0, 0.0]
                    && mat.transmission == 0.0
                    && (mat.ior - 1.5).abs() < 1e-4
                    && !has_mat_c2b);
            let mat_uniform = MaterialUniform {
                pbr: [
                    mat.metallic,
                    mat.roughness,
                    if mat.receive_shadow { 1.0 } else { 0.0 },
                    alpha_cutoff,
                ],
                emissive: [
                    mat.emissive[0],
                    mat.emissive[1],
                    mat.emissive[2],
                    if mat.unlit { 1.0 } else { 0.0 },
                ],
                npr_slots: [
                    if custom_matcap_view.is_some() {
                        mat.matcap_strength.clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    if custom_sdf_view.is_some() { 1.0 } else { 0.0 },
                    if custom_hatch_view.is_some() {
                        1.0
                    } else {
                        0.0
                    },
                    mat.hatching_scale.clamp(0.1, 64.0),
                ],
                face_sdf_light: [sdf_lx, sdf_ly, sdf_lz, has_sdf_override],
                hdr_flags: [
                    mat.emissive_intensity.clamp(0.0, 20.0),
                    if use_palette_mat_lut { 1.0 } else { 0.0 },
                    mat.transmission.clamp(0.0, 1.0),
                    mat.ior.clamp(1.0, 2.5),
                ],
                node_override: [
                    finite_or(item.node_override.color_tint[0], 1.0).clamp(0.0, 2.0),
                    finite_or(item.node_override.color_tint[1], 1.0).clamp(0.0, 2.0),
                    finite_or(item.node_override.color_tint[2], 1.0).clamp(0.0, 2.0),
                    finite_or(item.node_override.roughness_offset, 0.0).clamp(-1.0, 1.0),
                ],
                sss_params: [sss_tint[0], sss_tint[1], sss_tint[2], wrap_sss],
                dissolve_params: [
                    fresnel_fade,
                    dissolve_scale,
                    dissolve_thresh,
                    if has_c2b_override { 1.0 } else { 0.0 },
                ],
                triplanar_params: [
                    tri_scale,
                    tri_sharpness,
                    if custom_view.is_some() { 1.0 } else { 0.0 },
                    if custom_norm_view.is_some() { 1.0 } else { 0.0 },
                ],
                billboard_params: [
                    mat.billboard_mode.shader_code(),
                    if mat.triplanar_mapping && mat.triplanar_local_space {
                        1.0
                    } else {
                        0.0
                    },
                    0.0,
                    0.0,
                ],
                lightmap_params: [
                    if custom_lightmap_view.is_some() {
                        1.0
                    } else {
                        0.0
                    },
                    finite_or(mat.lightmap_intensity, 1.0).clamp(0.0, 4.0),
                    if custom_lightmap_view.is_some() && hdr_lm_range > 0.0 {
                        1.0
                    } else {
                        0.0
                    },
                    hdr_lm_range,
                ],
                dissolve_edge_params: [
                    dissolve_edge_col[0] * dissolve_edge_int,
                    dissolve_edge_col[1] * dissolve_edge_int,
                    dissolve_edge_col[2] * dissolve_edge_int,
                    dissolve_edge_w,
                ],
            };
            let material_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-custom-material-uniform"),
                contents: bytemuck::bytes_of(&mat_uniform),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

            let tex_view_ref = custom_view.as_ref().unwrap_or(&self.palette_view);
            let surface_sampler_ref = if mat.triplanar_mapping {
                &self.aniso_repeat_sampler
            } else {
                &self.aniso_sampler
            };
            let albedo_sampler_ref = if custom_view.is_some() && !item.pixel_art_nearest {
                surface_sampler_ref
            } else {
                &self.sampler
            };
            let norm_view_ref = custom_norm_view
                .as_ref()
                .unwrap_or(&self.default_normal_view);
            let ao_view_ref = custom_ao_view.as_ref().unwrap_or(&self.default_white_view);
            let lightmap_view_ref = custom_lightmap_view
                .as_ref()
                .unwrap_or(&self.default_white_view);
            let matcap_view_ref = custom_matcap_view
                .as_ref()
                .unwrap_or(&self.default_white_view);
            let sdf_view_ref = custom_sdf_view.as_ref().unwrap_or(&self.default_white_view);
            let hatch_view_ref = custom_hatch_view
                .as_ref()
                .unwrap_or(&self.default_white_view);
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("tessel-lowpoly-custom-bg"),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.camera_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(tex_view_ref),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(albedo_sampler_ref),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: material_buffer.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(norm_view_ref),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::TextureView(matcap_view_ref),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(sdf_view_ref),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: wgpu::BindingResource::TextureView(hatch_view_ref),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: wgpu::BindingResource::TextureView(&self.palette_mat_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 9,
                        resource: wgpu::BindingResource::TextureView(ao_view_ref),
                    },
                    wgpu::BindGroupEntry {
                        binding: 10,
                        resource: wgpu::BindingResource::Sampler(surface_sampler_ref),
                    },
                    wgpu::BindGroupEntry {
                        binding: 11,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 12,
                        resource: wgpu::BindingResource::TextureView(lightmap_view_ref),
                    },
                ],
            });
            let (vertex_buffer, structural_vb) = if let Some((vb, svb)) = &item.preallocated_buffers
            {
                (vb.clone(), svb.clone())
            } else {
                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("tessel-custom-mesh-vb"),
                    contents: bytemuck::cast_slice(vertices),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let structural_verts: Vec<StructuralVertex> = vertices
                    .iter()
                    .copied()
                    .map(|v| {
                        StructuralVertex::from_studio(
                            v,
                            item.structural_tint,
                            item.structural_flags,
                        )
                    })
                    .collect();
                let svb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("tessel-custom-mesh-structural-vb"),
                    contents: bytemuck::cast_slice(&structural_verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (vb, svb)
            };
            let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-custom-mesh-ib"),
                contents: bytemuck::cast_slice(indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            let is_glass = item.force_palette_lut || mat.transmission > 0.0;
            let has_alpha_mask = alpha_cutoff > 0.0;
            let has_dissolve = dissolve_thresh > 1e-4;
            next_draws.push(TexturedMeshDraw {
                cache_id: item.cache_id,
                cache_fingerprint: item.cache_fingerprint,
                arena_key: item.arena_key.clone(),
                world_aabb: item.world_aabb,
                _texture: gpu_tex,
                _normal_texture: gpu_norm_tex,
                _ao_texture: gpu_ao_tex,
                _lightmap_texture: gpu_lightmap_tex,
                _matcap_texture: gpu_matcap_tex,
                _face_sdf_texture: gpu_sdf_tex,
                _hatching_texture: gpu_hatch_tex,
                _material_buffer: material_buffer,
                bind_group,
                vertex_buffer,
                structural_vb,
                index_buffer,
                index_count: indices.len() as u32,
                instance_start: item.instance_start,
                instance_count: item.instance_count,
                cast_shadow: mat.cast_shadow && !is_glass,
                has_alpha_mask,
                has_dissolve,
                base_double_sided: mat.double_sided,
                double_sided: mat.double_sided || item.flipped_winding,
                is_glass,
                alpha_blend: !is_glass
                    && (mat.alpha_mode == AlphaMode::Blend || fresnel_fade > 1e-4),
                centroid: item.world_centroid,
            });
        }
        if any_changed || !existing.is_empty() {
            self.geometry_generation = self.geometry_generation.saturating_add(1);
        }
        self.textured_draws = next_draws;
    }

    /// Rebinds `opaque_copy_view` for Pass 2.5 screen-space glass refraction after viewport resize.
    pub fn rebind_opaque_copy(
        &mut self,
        device: &wgpu::Device,
        opaque_copy_view: &wgpu::TextureView,
    ) {
        self.glass_opaque_bg = create_glass_opaque_bind_group(
            device,
            &self.glass_opaque_bgl,
            opaque_copy_view,
            &self.glass_opaque_sampler,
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
        self.shadow_sample_bg = create_shadow_sample_bind_group(
            device,
            &self.shadow_sample_bgl,
            "tessel-shadow-sample-bg",
            &self.shadow_uniform_buffer,
            &self.shadow_depth_array_view,
            &self.shadow_sampler,
            &self.scene_lights_buffer,
            env_cubemap_view,
            planar_refl_view,
            &self.reflection_sampler,
            ssao_ao_view,
        );
        self.shadow_sample_refl_pass_bg = create_shadow_sample_bind_group(
            device,
            &self.shadow_sample_bgl,
            "tessel-shadow-sample-refl-pass-bg",
            &self.refl_shadow_uniform_buffer,
            &self.shadow_depth_array_view,
            &self.shadow_sampler,
            &self.scene_lights_buffer,
            env_cubemap_view,
            dummy_planar_view,
            &self.reflection_sampler,
            &self.default_white_view,
        );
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

    pub fn update_camera(&self, queue: &wgpu::Queue, uniform: &CameraUniform) {
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(uniform));
    }

    /// Renders all shadow-casting 3D meshes into the 2048x2048 directional depth shadow map
    /// and updates the active NPR/PBR shading mode, forward fog, dynamic lighting, environment sky,
    /// and look-dev lighting uniform.
    #[allow(clippy::too_many_arguments)]
    pub fn render_shadow_map(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light_dir: glam::Vec3,
        min: [f32; 3],
        max: [f32; 3],
        shading_mode: ViewportShadingMode,
        post_process: &PostProcessSettings,
        sumie: &SumieSettings,
        environment: &EnvironmentSettings,
        lighting: &LightingSettings,
        lookdev_preset: LookDevPreset,
    ) {
        self.render_shadow_map_with_options(
            queue,
            encoder,
            light_dir,
            min,
            max,
            shading_mode,
            post_process,
            sumie,
            environment,
            lighting,
            lookdev_preset,
            false,
        );
    }

    /// Updates lighting/fog/NPR uniforms and optionally skips the 2048x2048 directional shadow pass
    /// when `skip_shadow_pass` is `true` (used by lightweight Draft screenshot mode).
    #[allow(clippy::too_many_arguments)]
    pub fn render_shadow_map_with_options(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light_dir: glam::Vec3,
        min: [f32; 3],
        max: [f32; 3],
        shading_mode: ViewportShadingMode,
        post_process: &PostProcessSettings,
        sumie: &SumieSettings,
        environment: &EnvironmentSettings,
        lighting: &LightingSettings,
        lookdev_preset: LookDevPreset,
        skip_shadow_pass: bool,
    ) {
        self.render_shadow_map_with_culling(
            queue,
            encoder,
            light_dir,
            Some((min, max)),
            shading_mode,
            post_process,
            sumie,
            environment,
            lighting,
            lookdev_preset,
            skip_shadow_pass,
            None,
        );
    }

    /// Updates lighting/fog/NPR uniforms and executes the Near+Mid focused 2048×2048 directional
    /// shadow depth pass (`O6`, `MF4c`), filtering out groups excluded by unified culling or outside
    /// `shadow_bounds`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_shadow_map_with_culling(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light_dir: glam::Vec3,
        shadow_bounds: Option<([f32; 3], [f32; 3])>,
        shading_mode: ViewportShadingMode,
        post_process: &PostProcessSettings,
        sumie: &SumieSettings,
        environment: &EnvironmentSettings,
        lighting: &LightingSettings,
        lookdev_preset: LookDevPreset,
        skip_shadow_pass: bool,
        culling: Option<&CullingFrameResult>,
    ) {
        self.render_shadow_map_with_culling_and_reflections(
            queue,
            encoder,
            light_dir,
            shadow_bounds,
            shading_mode,
            post_process,
            sumie,
            environment,
            lighting,
            lookdev_preset,
            skip_shadow_pass,
            culling,
            ReflectionFrameParams::default(),
        );
    }

    /// Updates lighting/fog/NPR/reflection uniforms and executes the Near+Mid focused 2048×2048 directional
    /// shadow depth pass (`O6`, `MF4c`, `C2d`).
    #[allow(clippy::too_many_arguments)]
    pub fn render_shadow_map_with_culling_and_reflections(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light_dir: glam::Vec3,
        shadow_bounds: Option<([f32; 3], [f32; 3])>,
        shading_mode: ViewportShadingMode,
        post_process: &PostProcessSettings,
        sumie: &SumieSettings,
        environment: &EnvironmentSettings,
        lighting: &LightingSettings,
        lookdev_preset: LookDevPreset,
        skip_shadow_pass: bool,
        culling: Option<&CullingFrameResult>,
        reflections: ReflectionFrameParams,
    ) {
        let (min, max, has_valid_shadow_bounds) = match shadow_bounds {
            Some((bmin, bmax)) if is_valid_aabb_arr((bmin, bmax)) => (bmin, bmax, true),
            _ => ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3], false),
        };

        let mut caster_fingerprint = 0xcbf2_9ce4_8422_2325u64;
        let mut has_shadow_casters = false;
        if !skip_shadow_pass && has_valid_shadow_bounds {
            for (key, arena) in self.group_arenas.iter() {
                if !culling_allows_shadow(culling, key)
                    || !aabbs_overlap(arena.world_aabb(), (min, max))
                {
                    continue;
                }
                let mut arena_contributed = false;
                for d in arena.sub_draws() {
                    if !d.cast_shadow || d.index_count == 0 || d.instance_count == 0 {
                        continue;
                    }
                    if !arena_contributed {
                        caster_fingerprint =
                            shadow_hash_u64(caster_fingerprint, arena.geometry_fingerprint());
                        arena_contributed = true;
                        has_shadow_casters = true;
                    }
                    caster_fingerprint = shadow_hash_u64(
                        caster_fingerprint,
                        (u64::from(d.index_start) << 32) | u64::from(d.index_count),
                    );
                    caster_fingerprint = shadow_hash_u64(
                        caster_fingerprint,
                        (u64::from(d.instance_start) << 32)
                            | (u64::from(d.instance_count) << 1)
                            | u64::from(d.double_sided),
                    );
                }
            }
            for draw in &self.textured_draws {
                if !draw.cast_shadow
                    || draw.instance_count == 0
                    || !culling_allows_shadow(culling, &draw.arena_key)
                    || !aabbs_overlap(draw.world_aabb, (min, max))
                {
                    continue;
                }
                has_shadow_casters = true;
                caster_fingerprint = shadow_hash_u64(caster_fingerprint, draw.cache_id);
                caster_fingerprint = shadow_hash_u64(caster_fingerprint, draw.cache_fingerprint);
                caster_fingerprint = shadow_hash_u64(
                    caster_fingerprint,
                    (u64::from(draw.instance_start) << 32)
                        | (u64::from(draw.instance_count) << 1)
                        | u64::from(draw.double_sided),
                );
            }
        }

        let has_geo = !skip_shadow_pass && has_valid_shadow_bounds && has_shadow_casters;
        let near_bounds = reflections
            .near_cascade_bounds
            .filter(|b| is_valid_aabb_arr(*b));
        let cascade_enabled = has_geo && near_bounds.is_some();
        let (c0_min, c0_max) = if let Some((nmin, nmax)) = near_bounds {
            if cascade_enabled {
                (nmin, nmax)
            } else {
                (min, max)
            }
        } else {
            (min, max)
        };
        let light_vp_c0 = compute_light_view_proj(light_dir, c0_min, c0_max);
        let light_vp_mid = compute_light_view_proj(light_dir, min, max);
        let (_, c0_radius) = scene_bounds_sphere(c0_min, c0_max);
        let (_, mid_radius) = scene_bounds_sphere(min, max);
        self.last_shadow_frustum_radius_m
            .set(if has_geo { c0_radius } else { 0.0 });
        let normal_bias_scale = finite_or(environment.shadow_normal_bias, 1.0).clamp(0.0, 4.0);
        let extra_depth_bias = finite_or(environment.shadow_bias, 0.0005).clamp(0.0, 0.02);
        let compute_biases = |radius: f32| -> (f32, f32) {
            let texel_world = (2.5 * radius) / SHADOW_MAP_SIZE as f32;
            let nb = (texel_world * 1.6 * normal_bias_scale).clamp(0.0, 2.0);
            let depth_span = (radius * 5.5 - 0.05).max(1.0);
            let db = (((texel_world * 0.5) / depth_span) + extra_depth_bias).clamp(0.0, 0.02);
            (nb, db)
        };
        let (normal_bias, depth_bias) = compute_biases(c0_radius);
        let (mid_normal_bias, mid_depth_bias) = compute_biases(mid_radius);
        let cascade_split_m = finite_or(reflections.cascade_split_m, 10.0).clamp(2.0, 30.0);
        let shadow_softness = finite_or(environment.shadow_softness, 1.0).clamp(0.0, 4.0);
        let mode_id = match shading_mode {
            ViewportShadingMode::Pbr => 0.0,
            ViewportShadingMode::NprSumie => 1.0,
            ViewportShadingMode::SilhouetteCheck => 2.0,
            ViewportShadingMode::LuminanceValueCheck => 3.0,
        };
        let preset_tint = match lookdev_preset {
            LookDevPreset::Daylight => [1.0, 1.0, 1.0, 1.0],
            LookDevPreset::Night => [0.55, 0.70, 1.05, 0.45],
            LookDevPreset::Indoor => [1.05, 0.96, 0.86, 0.90],
            LookDevPreset::Sunset => [1.18, 0.78, 0.56, 0.82],
        };
        let key_col = srgb_rgb_to_linear(lighting.key_light_color, [1.0, 1.0, 1.0]);
        let fog_col = srgb_rgb_to_linear(post_process.fog_color, [0.08, 0.10, 0.14]);
        let ink_col = srgb_rgb_to_linear(sumie.ink_color, [0.06, 0.055, 0.07]);
        let sky_hor_col = srgb_rgb_to_linear(environment.sky_horizon_color, [0.05, 0.08, 0.13]);
        let sky_zen_col = srgb_rgb_to_linear(environment.sky_zenith_color, [0.45, 0.60, 0.85]);
        let hemi_sky_col = srgb_rgb_to_linear(environment.hemisphere_sky_color, [0.76, 0.84, 0.96]);
        let hemi_ground_col =
            srgb_rgb_to_linear(environment.hemisphere_ground_color, [0.54, 0.49, 0.45]);
        let hemi_intensity = finite_or(environment.hemisphere_intensity, 1.0).clamp(0.0, 3.0);
        let ibl_intensity = if environment.ibl_enabled {
            finite_or(environment.ibl_intensity, 0.45).clamp(0.0, 3.0)
        } else {
            0.0
        };
        let ibl_rot_rad = finite_or(environment.ibl_rotation_deg, 0.0)
            .clamp(-360.0, 360.0)
            .to_radians();
        let (ibl_rot_sin, ibl_rot_cos) = ibl_rot_rad.sin_cos();
        let sky_sun_glow = finite_or(environment.sky_sun_glow, 0.35).clamp(0.0, 2.0);
        let amb_mult = finite_or(lighting.ambient_intensity, 1.0).clamp(0.0, 2.0);
        let lookdev_tint = [
            preset_tint[0] * key_col[0],
            preset_tint[1] * key_col[1],
            preset_tint[2] * key_col[2],
            preset_tint[3] * amb_mult,
        ];
        let shadow_strength = if skip_shadow_pass {
            0.0
        } else {
            finite_or(lighting.shadow_strength, 0.55).clamp(0.0, 1.0)
        };
        let band_lo = finite_or(sumie.band_thresholds[0], 0.22).clamp(0.0, 1.0);
        let band_hi = finite_or(sumie.band_thresholds[1], 0.58).clamp(band_lo, 1.0);
        let plane_n = if reflections.planar_normal.is_finite()
            && reflections.planar_normal.length_squared() > 1e-6
        {
            reflections.planar_normal.normalize()
        } else {
            glam::Vec3::Y
        };
        let uniform = ShadowMapUniform {
            light_view_proj: light_vp_c0.to_cols_array_2d(),
            bias_params: [
                normal_bias,
                depth_bias,
                shadow_strength,
                if has_geo { 1.0 } else { 0.0 },
            ],
            npr_params: [
                mode_id,
                finite_or(sumie.outline_width, 0.014).clamp(0.0, 0.06),
                finite_or(sumie.ink_rim_strength, 0.45).clamp(0.0, 1.0),
                finite_or(sumie.paper_grain, 0.06).clamp(0.0, 0.25),
            ],
            fog_color_density: [
                fog_col[0],
                fog_col[1],
                fog_col[2],
                finite_or(post_process.fog_density, 0.02).clamp(0.0, 1.0),
            ],
            fog_params: [
                if !skip_shadow_pass && post_process.fog_enabled {
                    1.0
                } else {
                    0.0
                },
                finite_or(post_process.fog_start, 8.0).clamp(0.0, 5000.0),
                finite_or(post_process.fog_height_falloff, 0.25).clamp(0.0, 5.0),
                0.0,
            ],
            lookdev_tint,
            npr_ink_spec: [
                ink_col[0],
                ink_col[1],
                ink_col[2],
                finite_or(sumie.specular_strength, 0.22).clamp(0.0, 0.6),
            ],
            lighting_params: [
                finite_or(lighting.fill_intensity, 0.28).clamp(0.0, 2.0),
                finite_or(lighting.rim_intensity, 0.12).clamp(0.0, 2.0),
                finite_or(lighting.key_intensity, 1.0).clamp(0.0, 3.0),
                0.0,
            ],
            npr_extra: [
                band_lo,
                band_hi,
                finite_or(sumie.paper_grain_scale, 24.0).clamp(2.0, 120.0),
                finite_or(sumie.ink_rim_power, 2.8).clamp(0.5, 8.0),
            ],
            sky_horizon_outline: [
                sky_hor_col[0],
                sky_hor_col[1],
                sky_hor_col[2],
                finite_or(sumie.outline_distance_scale, 0.08).clamp(0.0, 0.5),
            ],
            sky_zenith: [
                sky_zen_col[0],
                sky_zen_col[1],
                sky_zen_col[2],
                shadow_softness,
            ],
            hemi_sky: [
                hemi_sky_col[0],
                hemi_sky_col[1],
                hemi_sky_col[2],
                hemi_intensity,
            ],
            hemi_ground_ibl: [
                hemi_ground_col[0],
                hemi_ground_col[1],
                hemi_ground_col[2],
                ibl_intensity,
            ],
            ibl_params: [
                ibl_rot_cos,
                ibl_rot_sin,
                sky_sun_glow,
                if reflections.ssao_ambient_active {
                    1.0
                } else {
                    0.0
                },
            ],
            planar_view_proj: reflections.planar_view_proj.to_cols_array_2d(),
            planar_params: [
                finite_or(environment.planar_reflection_height, 0.0).clamp(-1000.0, 1000.0),
                if reflections.planar_active {
                    finite_or(environment.planar_reflection_intensity, 0.85).clamp(0.0, 2.0)
                } else {
                    0.0
                },
                finite_or(environment.planar_reflection_roughness_cutoff, 0.45).clamp(0.05, 1.0),
                0.0,
            ],
            planar_viewport: [
                reflections.viewport_size.0.max(1) as f32,
                reflections.viewport_size.1.max(1) as f32,
                if reflections.reflection_probe_active {
                    1.0
                } else {
                    0.0
                },
                finite_or(environment.reflection_probe_intensity, 1.0).clamp(0.0, 3.0),
            ],
            light_view_proj_mid: light_vp_mid.to_cols_array_2d(),
            cascade_params: [
                if cascade_enabled { 1.0 } else { 0.0 },
                cascade_split_m,
                mid_normal_bias,
                mid_depth_bias,
            ],
            planar_plane: [
                plane_n.x,
                plane_n.y,
                plane_n.z,
                finite_or(reflections.planar_max_mip_lod, 0.0).clamp(0.0, 4.0),
            ],
        };
        queue.write_buffer(&self.shadow_uniform_buffer, 0, bytemuck::bytes_of(&uniform));
        if cascade_enabled {
            let mut c1_uniform = uniform;
            c1_uniform.light_view_proj = light_vp_mid.to_cols_array_2d();
            queue.write_buffer(
                &self.shadow_c1_uniform_buffer,
                0,
                bytemuck::bytes_of(&c1_uniform),
            );
        }
        if reflections.planar_active {
            let mut refl_uniform = uniform;
            refl_uniform.planar_params[3] = 1.0;
            refl_uniform.ibl_params[3] = 0.0;
            queue.write_buffer(
                &self.refl_shadow_uniform_buffer,
                0,
                bytemuck::bytes_of(&refl_uniform),
            );
        }

        if skip_shadow_pass || !has_valid_shadow_bounds {
            return;
        }

        let near_bits = if cascade_enabled {
            [
                c0_min[0].to_bits(),
                c0_min[1].to_bits(),
                c0_min[2].to_bits(),
                c0_max[0].to_bits(),
                c0_max[1].to_bits(),
                c0_max[2].to_bits(),
            ]
        } else {
            [0u32; 6]
        };
        let shadow_key = ShadowCacheKey {
            caster_fingerprint,
            transform_upload_count: self.transform_pool.upload_count(),
            skinning_pose_generation: reflections.skinning_pose_generation,
            palette_dissolve_hash: self.palette_dissolve_hash.get(),
            light_dir_bits: [
                light_dir.x.to_bits(),
                light_dir.y.to_bits(),
                light_dir.z.to_bits(),
            ],
            bounds_bits: [
                min[0].to_bits(),
                min[1].to_bits(),
                min[2].to_bits(),
                max[0].to_bits(),
                max[1].to_bits(),
                max[2].to_bits(),
            ],
            cascade_enabled,
            near_bounds_bits: near_bits,
        };
        if self.cached_shadow_key.get() == Some(shadow_key) {
            return;
        }
        self.cached_shadow_key.set(Some(shadow_key));
        self.shadow_map_render_count
            .set(self.shadow_map_render_count.get().saturating_add(1));

        // Cascade 0 (Near cascade when split is enabled, else full Near+Mid frustum)
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-dir-shadow-depth-c0-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_depth_c0_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            if has_geo {
                self.draw_shadow_cascade_pass(
                    queue,
                    &mut pass,
                    &self.shadow_depth_bg,
                    (c0_min, c0_max),
                    culling,
                );
            }
        }

        // Cascade 1 (Mid 0..45m cascade when 2-cascade split is enabled, `AR3.1`)
        if cascade_enabled {
            self.shadow_cascade_render_count
                .set(self.shadow_cascade_render_count.get().saturating_add(1));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-dir-shadow-depth-c1-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_depth_c1_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            self.draw_shadow_cascade_pass(
                queue,
                &mut pass,
                &self.shadow_depth_c1_bg,
                (min, max),
                culling,
            );
        }
    }

    fn draw_shadow_cascade_pass<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        shadow_depth_bg: &'a wgpu::BindGroup,
        bounds: ([f32; 3], [f32; 3]),
        culling: Option<&CullingFrameResult>,
    ) {
        let pal_dissolve = self.palette_has_dissolve.get();

        // 1. Solid opaque shadow casters (fast zero-fragment path, indirect multi-draw for arenas)
        pass.set_pipeline(&self.shadow_depth_pipeline);
        pass.set_bind_group(0, shadow_depth_bg, &[]);
        pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        if !pal_dissolve {
            if let Some((svb, ib)) = self.group_arenas.structural_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_shadow(culling, key)
                        || !aabbs_overlap(arena.world_aabb(), bounds)
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if !d.cast_shadow
                            || d.double_sided
                            || d.index_count == 0
                            || d.instance_count == 0
                        {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                }
            }
        }
        for draw in &self.textured_draws {
            if !draw.cast_shadow
                || draw.double_sided
                || draw.has_alpha_mask
                || draw.has_dissolve
                || draw.instance_count == 0
                || !culling_allows_shadow(culling, &draw.arena_key)
                || !aabbs_overlap(draw.world_aabb, bounds)
            {
                continue;
            }
            pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }

        let mut bound_ds_shadow = false;
        if !pal_dissolve {
            if let Some((svb, ib)) = self.group_arenas.structural_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_shadow(culling, key)
                        || !aabbs_overlap(arena.world_aabb(), bounds)
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if !d.cast_shadow
                            || !d.double_sided
                            || d.index_count == 0
                            || d.instance_count == 0
                        {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_pipeline(&self.shadow_depth_pipeline_double_sided);
                    pass.set_bind_group(0, shadow_depth_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                    bound_ds_shadow = true;
                }
            }
        }
        for draw in &self.textured_draws {
            if !draw.cast_shadow
                || !draw.double_sided
                || draw.has_alpha_mask
                || draw.has_dissolve
                || draw.instance_count == 0
                || !culling_allows_shadow(culling, &draw.arena_key)
                || !aabbs_overlap(draw.world_aabb, bounds)
            {
                continue;
            }
            if !bound_ds_shadow {
                pass.set_pipeline(&self.shadow_depth_pipeline_double_sided);
                pass.set_bind_group(0, shadow_depth_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound_ds_shadow = true;
            }
            pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }

        // 2. Dissolve & Alpha-Mask cutout shadow casters (`AR3.2` perforated shadows)
        let mut bound_dissolve = false;
        if pal_dissolve {
            if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_shadow(culling, key)
                        || !aabbs_overlap(arena.world_aabb(), bounds)
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if !d.cast_shadow
                            || d.double_sided
                            || d.index_count == 0
                            || d.instance_count == 0
                        {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_pipeline(&self.shadow_depth_dissolve_pipeline);
                    pass.set_bind_group(0, shadow_depth_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_bind_group(2, &self.bind_group, &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                    bound_dissolve = true;
                }
            }
        }
        for draw in &self.textured_draws {
            if !draw.cast_shadow
                || draw.double_sided
                || (!draw.has_alpha_mask && !draw.has_dissolve)
                || draw.instance_count == 0
                || !culling_allows_shadow(culling, &draw.arena_key)
                || !aabbs_overlap(draw.world_aabb, bounds)
            {
                continue;
            }
            if !bound_dissolve {
                pass.set_pipeline(&self.shadow_depth_dissolve_pipeline);
                pass.set_bind_group(0, shadow_depth_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound_dissolve = true;
            }
            pass.set_bind_group(2, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }

        let mut bound_ds_dissolve = false;
        if pal_dissolve {
            if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_shadow(culling, key)
                        || !aabbs_overlap(arena.world_aabb(), bounds)
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if !d.cast_shadow
                            || !d.double_sided
                            || d.index_count == 0
                            || d.instance_count == 0
                        {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_pipeline(&self.shadow_depth_dissolve_pipeline_double_sided);
                    pass.set_bind_group(0, shadow_depth_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_bind_group(2, &self.bind_group, &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                    bound_ds_dissolve = true;
                }
            }
        }
        for draw in &self.textured_draws {
            if !draw.cast_shadow
                || !draw.double_sided
                || (!draw.has_alpha_mask && !draw.has_dissolve)
                || draw.instance_count == 0
                || !culling_allows_shadow(culling, &draw.arena_key)
                || !aabbs_overlap(draw.world_aabb, bounds)
            {
                continue;
            }
            if !bound_ds_dissolve {
                pass.set_pipeline(&self.shadow_depth_dissolve_pipeline_double_sided);
                pass.set_bind_group(0, shadow_depth_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound_ds_dissolve = true;
            }
            pass.set_bind_group(2, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }
    }

    /// Uploads active scene lights (`Point`, `Spot`, `Rim`) into the GPU multi-light uniform buffer (`C1b`).
    pub fn update_scene_lights(&self, queue: &wgpu::Queue, scene: &tessel_core::SceneState) {
        let uniform = SceneLightsUniform::from_scene(scene);
        queue.write_buffer(&self.scene_lights_buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// Exposes the shared GPU `ModelMatrix` storage bind-group layout for prepass pipelines (`C1c`).
    pub(crate) fn model_bgl(&self) -> &wgpu::BindGroupLayout {
        self.transform_pool.model_bgl()
    }

    /// Draws all opaque 3D geometry (excluding glass & alpha-blend draws) into a caller-supplied
    /// depth+normal prepass pipeline (used by `SsaoPass`, `C1c`, `AR3.2`), routing alpha-mask &
    /// dissolve draws through the cutout prepass pipeline so foliage/dissolve edges produce exact AO.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_opaque_structural_prepass<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        pipeline_culled: &'a wgpu::RenderPipeline,
        pipeline_double_sided: &'a wgpu::RenderPipeline,
        pipeline_cutout: &'a wgpu::RenderPipeline,
        pipeline_cutout_double_sided: &'a wgpu::RenderPipeline,
        prepass_bg: &'a wgpu::BindGroup,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
    ) {
        let pal_dissolve = self.palette_has_dissolve.get();

        // 1. Solid opaque geometry (zero-texture 24B StructuralVertex + indirect multi-draw)
        pass.set_pipeline(pipeline_culled);
        pass.set_bind_group(0, prepass_bg, &[]);
        pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        if !pal_dissolve {
            if let Some((svb, ib)) = self.group_arenas.structural_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_visible(culling, key)
                        || !frustum_allows_aabb(frustum, arena.world_aabb())
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                }
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || draw.double_sided
                || draw.has_alpha_mask
                || draw.has_dissolve
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }

        let mut bound_ds = false;
        if !pal_dissolve {
            if let Some((svb, ib)) = self.group_arenas.structural_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_visible(culling, key)
                        || !frustum_allows_aabb(frustum, arena.world_aabb())
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if !d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_pipeline(pipeline_double_sided);
                    pass.set_bind_group(0, prepass_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                    bound_ds = true;
                }
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || !draw.double_sided
                || draw.has_alpha_mask
                || draw.has_dissolve
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            if !bound_ds {
                pass.set_pipeline(pipeline_double_sided);
                pass.set_bind_group(0, prepass_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound_ds = true;
            }
            pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }

        // 2. Alpha-mask cutout & dissolve prepass geometry (`AR3.2`, StudioVertex3D + material @group(2))
        let mut bound_cutout = false;
        if pal_dissolve {
            if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_visible(culling, key)
                        || !frustum_allows_aabb(frustum, arena.world_aabb())
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_pipeline(pipeline_cutout);
                    pass.set_bind_group(0, prepass_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_bind_group(2, &self.bind_group, &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                    bound_cutout = true;
                }
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || draw.double_sided
                || (!draw.has_alpha_mask && !draw.has_dissolve)
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            if !bound_cutout {
                pass.set_pipeline(pipeline_cutout);
                pass.set_bind_group(0, prepass_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound_cutout = true;
            }
            pass.set_bind_group(2, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }

        let mut bound_ds_cutout = false;
        if pal_dissolve {
            if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_visible(culling, key)
                        || !frustum_allows_aabb(frustum, arena.world_aabb())
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if !d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_pipeline(pipeline_cutout_double_sided);
                    pass.set_bind_group(0, prepass_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_bind_group(2, &self.bind_group, &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                    bound_ds_cutout = true;
                }
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || !draw.double_sided
                || (!draw.has_alpha_mask && !draw.has_dissolve)
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            if !bound_ds_cutout {
                pass.set_pipeline(pipeline_cutout_double_sided);
                pass.set_bind_group(0, prepass_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound_ds_cutout = true;
            }
            pass.set_bind_group(2, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }
    }

    /// Pass 2 (`.tesselstudio` Structural Clay Mode, `A6`): draws all geometry using the lightweight
    /// zero-texture `structural_clay.wgsl` pipeline and 24-byte `StructuralVertex` buffers.
    pub fn draw_structural_clay<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
    ) {
        self.draw_structural_clay_culled(queue, pass, None, None);
    }

    /// Pass 2 Structural Clay Mode with unified per-group culling, per-arena frustum culling, and
    /// indirect multi-draw (`A6`, `MF4c`, `AR3.1`).
    pub fn draw_structural_clay_culled<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
    ) {
        let mut draw_calls = 0u64;
        let mut instances_drawn = 0u64;
        let mut frustum_culled = 0u64;

        pass.set_pipeline(&self.clay_pipeline);
        pass.set_bind_group(0, &self.clay_bg, &[]);
        pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        if let Some((svb, ib)) = self.group_arenas.structural_buffers() {
            let mut cmds = self.indirect_cmd_scratch.borrow_mut();
            cmds.clear();
            for (key, arena) in self.group_arenas.iter() {
                if !culling_allows_visible(culling, key) {
                    continue;
                }
                if !frustum_allows_aabb(frustum, arena.world_aabb()) {
                    if arena.has_draws() {
                        frustum_culled += 1;
                    }
                    continue;
                }
                let base_v = arena.vertex_offset() as i32;
                let base_i = arena.index_offset();
                for d in arena.sub_draws() {
                    if d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                        continue;
                    }
                    cmds.push(DrawIndexedIndirectArgs {
                        index_count: d.index_count,
                        instance_count: d.instance_count,
                        first_index: base_i + d.index_start,
                        base_vertex: base_v,
                        first_instance: d.instance_start,
                    });
                }
            }
            if !cmds.is_empty() {
                pass.set_vertex_buffer(0, svb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                let (dc, inst) = self.indirect_pool.submit_batch(queue, pass, &cmds);
                draw_calls += dc;
                instances_drawn += inst;
            }
        }
        for draw in &self.textured_draws {
            if draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
            draw_calls += 1;
            instances_drawn += u64::from(draw.instance_count);
        }

        let mut bound_ds_clay = false;
        if let Some((svb, ib)) = self.group_arenas.structural_buffers() {
            let mut cmds = self.indirect_cmd_scratch.borrow_mut();
            cmds.clear();
            for (key, arena) in self.group_arenas.iter() {
                if !culling_allows_visible(culling, key)
                    || !frustum_allows_aabb(frustum, arena.world_aabb())
                {
                    continue;
                }
                let base_v = arena.vertex_offset() as i32;
                let base_i = arena.index_offset();
                for d in arena.sub_draws() {
                    if !d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                        continue;
                    }
                    cmds.push(DrawIndexedIndirectArgs {
                        index_count: d.index_count,
                        instance_count: d.instance_count,
                        first_index: base_i + d.index_start,
                        base_vertex: base_v,
                        first_instance: d.instance_start,
                    });
                }
            }
            if !cmds.is_empty() {
                pass.set_pipeline(&self.clay_pipeline_double_sided);
                pass.set_bind_group(0, &self.clay_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                pass.set_vertex_buffer(0, svb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                let (dc, inst) = self.indirect_pool.submit_batch(queue, pass, &cmds);
                draw_calls += dc;
                instances_drawn += inst;
                bound_ds_clay = true;
            }
        }
        for draw in &self.textured_draws {
            if !draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            if !bound_ds_clay {
                pass.set_pipeline(&self.clay_pipeline_double_sided);
                pass.set_bind_group(0, &self.clay_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound_ds_clay = true;
            }
            pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
            draw_calls += 1;
            instances_drawn += u64::from(draw.instance_count);
        }

        self.arena_frustum_culled_count.set(frustum_culled);
        self.last_draw_call_count.set(draw_calls);
        self.last_instanced_count.set(instances_drawn);
        self.structural_clay_draw_count.set(
            self.structural_clay_draw_count
                .get()
                .saturating_add(draw_calls),
        );
    }

    /// Pass 2: Draws all opaque and alpha-mask 3D geometry plus NPR inverted-hull outlines.
    pub fn draw_opaque<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
    ) {
        self.draw_opaque_culled(queue, pass, shading_mode, None, None);
    }

    /// Pass 2 Opaque & NPR outline pass with unified per-group culling, per-arena frustum culling,
    /// and indirect multi-draw (`MF4c`, `AR3.1`).
    pub fn draw_opaque_culled<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
    ) {
        let mut draw_calls = 0u64;
        let mut instances_drawn = 0u64;
        let mut frustum_culled = 0u64;

        // 1. Opaque & Alpha-Mask geometry pass (back-face culled by default)
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
        pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
            let mut cmds = self.indirect_cmd_scratch.borrow_mut();
            cmds.clear();
            for (key, arena) in self.group_arenas.iter() {
                if !culling_allows_visible(culling, key) {
                    continue;
                }
                if !frustum_allows_aabb(frustum, arena.world_aabb()) {
                    if arena.has_draws() {
                        frustum_culled += 1;
                    }
                    continue;
                }
                let base_v = arena.vertex_offset() as i32;
                let base_i = arena.index_offset();
                for d in arena.sub_draws() {
                    if d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                        continue;
                    }
                    cmds.push(DrawIndexedIndirectArgs {
                        index_count: d.index_count,
                        instance_count: d.instance_count,
                        first_index: base_i + d.index_start,
                        base_vertex: base_v,
                        first_instance: d.instance_start,
                    });
                }
            }
            if !cmds.is_empty() {
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                let (dc, inst) = self.indirect_pool.submit_batch(queue, pass, &cmds);
                draw_calls += dc;
                instances_drawn += inst;
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            pass.set_bind_group(0, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
            draw_calls += 1;
            instances_drawn += u64::from(draw.instance_count);
        }

        let mut bound_ds_opaque = false;
        if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
            let mut cmds = self.indirect_cmd_scratch.borrow_mut();
            cmds.clear();
            for (key, arena) in self.group_arenas.iter() {
                if !culling_allows_visible(culling, key)
                    || !frustum_allows_aabb(frustum, arena.world_aabb())
                {
                    continue;
                }
                let base_v = arena.vertex_offset() as i32;
                let base_i = arena.index_offset();
                for d in arena.sub_draws() {
                    if !d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                        continue;
                    }
                    cmds.push(DrawIndexedIndirectArgs {
                        index_count: d.index_count,
                        instance_count: d.instance_count,
                        first_index: base_i + d.index_start,
                        base_vertex: base_v,
                        first_instance: d.instance_start,
                    });
                }
            }
            if !cmds.is_empty() {
                pass.set_pipeline(&self.pipeline_double_sided);
                pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
                pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                let (dc, inst) = self.indirect_pool.submit_batch(queue, pass, &cmds);
                draw_calls += dc;
                instances_drawn += inst;
                bound_ds_opaque = true;
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || !draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            if !bound_ds_opaque {
                pass.set_pipeline(&self.pipeline_double_sided);
                pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
                pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound_ds_opaque = true;
            }
            pass.set_bind_group(0, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
            draw_calls += 1;
            instances_drawn += u64::from(draw.instance_count);
        }

        // 2. Inverted-hull ink outline pass when NPR Sumi-e mode is active
        if shading_mode == ViewportShadingMode::NprSumie {
            pass.set_pipeline(&self.outline_pipeline);
            pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
            pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
            pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

            if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
                let mut cmds = self.indirect_cmd_scratch.borrow_mut();
                cmds.clear();
                for (key, arena) in self.group_arenas.iter() {
                    if !culling_allows_visible(culling, key)
                        || !frustum_allows_aabb(frustum, arena.world_aabb())
                    {
                        continue;
                    }
                    let base_v = arena.vertex_offset() as i32;
                    let base_i = arena.index_offset();
                    for d in arena.sub_draws() {
                        if d.index_count == 0 || d.instance_count == 0 {
                            continue;
                        }
                        cmds.push(DrawIndexedIndirectArgs {
                            index_count: d.index_count,
                            instance_count: d.instance_count,
                            first_index: base_i + d.index_start,
                            base_vertex: base_v,
                            first_instance: d.instance_start,
                        });
                    }
                }
                if !cmds.is_empty() {
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                }
            }
            for draw in &self.textured_draws {
                if draw.is_glass
                    || draw.alpha_blend
                    || draw.instance_count == 0
                    || !culling_allows_visible(culling, &draw.arena_key)
                    || !frustum_allows_aabb(frustum, draw.world_aabb)
                {
                    continue;
                }
                pass.set_bind_group(0, &draw.bind_group, &[]);
                pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
                pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(
                    0..draw.index_count,
                    0,
                    draw.instance_start..(draw.instance_start + draw.instance_count),
                );
            }
        }

        self.arena_frustum_culled_count.set(frustum_culled);
        self.last_draw_call_count.set(draw_calls);
        self.last_instanced_count.set(instances_drawn);
    }

    /// Renders opaque 3D meshes mirrored across the configured arbitrary reflection plane into
    /// mip 0 of the 1x half-resolution planar reflection target (`C2d`, `AR3.2`).
    pub fn draw_planar_reflection_culled<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        _shading_mode: ViewportShadingMode,
        culling: Option<&CullingFrameResult>,
        frustum: Option<&FrustumPlanes>,
    ) {
        pass.set_pipeline(&self.pipeline_planar_reflection);
        pass.set_bind_group(1, &self.shadow_sample_refl_pass_bg, &[]);
        pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        if let Some((vb, ib)) = self.group_arenas.studio_buffers() {
            let mut cmds = self.indirect_cmd_scratch.borrow_mut();
            cmds.clear();
            for (key, arena) in self.group_arenas.iter() {
                if !culling_allows_visible(culling, key)
                    || !frustum_allows_aabb(frustum, arena.world_aabb())
                {
                    continue;
                }
                let base_v = arena.vertex_offset() as i32;
                let base_i = arena.index_offset();
                for d in arena.sub_draws() {
                    if d.index_count == 0 || d.instance_count == 0 {
                        continue;
                    }
                    cmds.push(DrawIndexedIndirectArgs {
                        index_count: d.index_count,
                        instance_count: d.instance_count,
                        first_index: base_i + d.index_start,
                        base_vertex: base_v,
                        first_instance: d.instance_start,
                    });
                }
            }
            if !cmds.is_empty() {
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
                || !frustum_allows_aabb(frustum, draw.world_aabb)
            {
                continue;
            }
            pass.set_bind_group(0, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }
    }

    /// Pass 2.5: Draws all refractive glass (voxel & low-poly) and `AlphaMode::Blend` meshes
    /// sorted strictly back-to-front against `camera_pos`.
    pub fn draw_translucent<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        camera_pos: glam::Vec3,
    ) {
        self.draw_translucent_with_draft(pass, shading_mode, camera_pos, false);
    }

    /// Pass 2.5 with Draft Mode support: when `draft_mode` is `true`, skips heavy screen-space
    /// refraction shader (`glass_pipeline`) and renders translucent surfaces with `blend_pipeline` (`A3`).
    pub fn draw_translucent_with_draft<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        camera_pos: glam::Vec3,
        draft_mode: bool,
    ) {
        self.draw_translucent_culled(pass, shading_mode, camera_pos, draft_mode, None);
    }

    /// Pass 2.5 Translucent & Glass pass with unified per-group culling (`A3`, `MF4c`).
    pub fn draw_translucent_culled<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        camera_pos: glam::Vec3,
        draft_mode: bool,
        culling: Option<&CullingFrameResult>,
    ) {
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
        if scratch.is_empty() {
            return;
        }
        scratch.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
        let mut extra_calls = 0u64;
        let mut extra_instances = 0u64;
        for &(draw_idx, _) in scratch.iter() {
            let draw = &self.textured_draws[draw_idx];
            if !draft_mode && draw.is_glass && shading_mode == ViewportShadingMode::Pbr {
                pass.set_pipeline(&self.glass_pipeline);
                pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
                pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
                pass.set_bind_group(3, &self.glass_opaque_bg, &[]);
            } else {
                pass.set_pipeline(&self.blend_pipeline);
                pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
                pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
            }
            pass.set_bind_group(0, &draw.bind_group, &[]);
            pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
            extra_calls += 1;
            extra_instances += u64::from(draw.instance_count);
        }
        self.last_draw_call_count
            .set(self.last_draw_call_count.get().saturating_add(extra_calls));
        self.last_instanced_count.set(
            self.last_instanced_count
                .get()
                .saturating_add(extra_instances),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn create_shadow_sample_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    shadow_uniform_buffer: &wgpu::Buffer,
    shadow_depth_view: &wgpu::TextureView,
    shadow_sampler: &wgpu::Sampler,
    scene_lights_buffer: &wgpu::Buffer,
    env_cubemap_view: &wgpu::TextureView,
    planar_refl_view: &wgpu::TextureView,
    reflection_sampler: &wgpu::Sampler,
    ssao_ao_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: shadow_uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(shadow_depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: scene_lights_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(env_cubemap_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(planar_refl_view),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(reflection_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(ssao_ao_view),
            },
        ],
    })
}

fn create_glass_opaque_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    opaque_copy_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-glass-opaque-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(opaque_copy_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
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

fn upload_optional_hdr_rgbm_lightmap_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    opt_tex: Option<&MeshTexture>,
    hdr_max_range: f32,
) -> (Option<wgpu::Texture>, Option<wgpu::TextureView>) {
    let Some(tex) = opt_tex else {
        return (None, None);
    };
    let expected = (tex.width as usize)
        .saturating_mul(tex.height as usize)
        .saturating_mul(4);
    if tex.width == 0 || tex.height == 0 || tex.rgba.len() < expected {
        return (None, None);
    }
    let mip_level_count = compute_mip_level_count(tex.width, tex.height);
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: tex.width,
            height: tex.height,
            depth_or_array_layers: 1,
        },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });

    let mut cur_w = tex.width as usize;
    let mut cur_h = tex.height as usize;
    let mut cur_linear: Vec<[f32; 3]> = Vec::with_capacity(cur_w * cur_h);
    for &px in tex.rgba[..expected].as_chunks::<4>().0 {
        let lin = tessel_core::decode_rgbm_hdr(px, hdr_max_range);
        cur_linear.push([lin.x, lin.y, lin.z]);
    }
    let one_f16 = f32_to_f16_bits(1.0);
    for level in 0..mip_level_count {
        let mut f16_pixels: Vec<u16> = Vec::with_capacity(cur_w * cur_h * 4);
        for rgb in &cur_linear {
            f16_pixels.push(f32_to_f16_bits(rgb[0]));
            f16_pixels.push(f32_to_f16_bits(rgb[1]));
            f16_pixels.push(f32_to_f16_bits(rgb[2]));
            f16_pixels.push(one_f16);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&f16_pixels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some((cur_w as u32) * 8),
                rows_per_image: Some(cur_h as u32),
            },
            wgpu::Extent3d {
                width: cur_w as u32,
                height: cur_h as u32,
                depth_or_array_layers: 1,
            },
        );
        if level + 1 < mip_level_count {
            let next_w = (cur_w / 2).max(1);
            let next_h = (cur_h / 2).max(1);
            let mut next_linear = vec![[0.0f32; 3]; next_w * next_h];
            for ny in 0..next_h {
                let sy0 = (ny * 2).min(cur_h - 1);
                let sy1 = (sy0 + 1).min(cur_h - 1);
                for nx in 0..next_w {
                    let sx0 = (nx * 2).min(cur_w - 1);
                    let sx1 = (sx0 + 1).min(cur_w - 1);
                    let c00 = cur_linear[sy0 * cur_w + sx0];
                    let c10 = cur_linear[sy0 * cur_w + sx1];
                    let c01 = cur_linear[sy1 * cur_w + sx0];
                    let c11 = cur_linear[sy1 * cur_w + sx1];
                    next_linear[ny * next_w + nx] = [
                        (c00[0] + c10[0] + c01[0] + c11[0]) * 0.25,
                        (c00[1] + c10[1] + c01[1] + c11[1]) * 0.25,
                        (c00[2] + c10[2] + c01[2] + c11[2]) * 0.25,
                    ];
                }
            }
            cur_w = next_w;
            cur_h = next_h;
            cur_linear = next_linear;
        }
    }
    let view = t.create_view(&wgpu::TextureViewDescriptor::default());
    (Some(t), Some(view))
}

fn upload_optional_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    format: wgpu::TextureFormat,
    opt_tex: Option<&MeshTexture>,
    mipmap_filter: Option<MipmapFilter>,
) -> (Option<wgpu::Texture>, Option<wgpu::TextureView>) {
    let Some(tex) = opt_tex else {
        return (None, None);
    };
    let expected = (tex.width as usize)
        .saturating_mul(tex.height as usize)
        .saturating_mul(4);
    if tex.width == 0 || tex.height == 0 || tex.rgba.len() < expected {
        return (None, None);
    }
    let mip_level_count = if mipmap_filter.is_some() {
        compute_mip_level_count(tex.width, tex.height)
    } else {
        1
    };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: tex.width,
            height: tex.height,
            depth_or_array_layers: 1,
        },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &t,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &tex.rgba[..expected],
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(tex.width * 4),
            rows_per_image: Some(tex.height),
        },
        wgpu::Extent3d {
            width: tex.width,
            height: tex.height,
            depth_or_array_layers: 1,
        },
    );
    if let Some(filter) = mipmap_filter {
        let mips = generate_rgba_mip_chain(tex.width, tex.height, &tex.rgba[..expected], filter);
        for (idx, (mw, mh, bytes)) in mips.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &t,
                    mip_level: (idx as u32) + 1,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mw * 4),
                    rows_per_image: Some(*mh),
                },
                wgpu::Extent3d {
                    width: *mw,
                    height: *mh,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    let v = t.create_view(&wgpu::TextureViewDescriptor::default());
    (Some(t), Some(v))
}

#[cfg(test)]
mod tests {
    use super::*;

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
