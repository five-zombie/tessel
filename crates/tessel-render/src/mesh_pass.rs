use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use tessel_core::{
    AlphaMode, CullingFrameResult, EnvironmentSettings, LightingSettings, LookDevPreset,
    MeshMaterial, MeshTexture, NodeMaterialOverride, Palette, PaletteIndex, PostProcessSettings,
    StudioRenderConfig, SumieSettings, ViewportShadingMode,
};
use wgpu::util::DeviceExt;

use crate::arena::{ArenaSubDraw, GpuTransformPool, GroupArenaKey, GroupArenaPool};
use crate::human_clay::{
    build_unit_human_clay_mesh, human_clay_part_world_matrices, human_clay_status_tint,
    HUMAN_CLAY_PART_COUNT,
};
use crate::mipmap::{compute_mip_level_count, generate_rgba_mip_chain, MipmapFilter};
use crate::overlay_pass::WalkthroughCapsuleOverlay;
use crate::shaders;
use crate::vertex::{
    finite_or, srgb_rgb_to_linear, CameraUniform, ClayUniform, GpuModelMatrix, InstanceRaw,
    MaterialUniform, SceneLightsUniform, ShadowMapUniform, StructuralVertex, StudioVertex3D,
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
    light_dir_bits: [u32; 3],
    bounds_bits: [u32; 6],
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
    a.0[0] <= b.1[0]
        && a.1[0] >= b.0[0]
        && a.0[1] <= b.1[1]
        && a.1[1] >= b.0[1]
        && a.0[2] <= b.1[2]
        && a.1[2] >= b.0[2]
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
    base_double_sided: bool,
    double_sided: bool,
    is_glass: bool,
    alpha_blend: bool,
    centroid: [f32; 3],
}

/// Per-frame cubemap & planar reflection parameters forwarded into `ShadowMapUniform` (`C2d`).
#[derive(Debug, Clone, Copy)]
pub struct ReflectionFrameParams {
    pub viewport_size: (u32, u32),
    pub reflection_probe_active: bool,
    pub planar_active: bool,
    pub planar_view_proj: glam::Mat4,
}

impl Default for ReflectionFrameParams {
    fn default() -> Self {
        Self {
            viewport_size: (1, 1),
            reflection_probe_active: false,
            planar_active: false,
            planar_view_proj: glam::Mat4::IDENTITY,
        }
    }
}

/// Renders shaded 3D Voxel & Low-Poly meshes using per-group local-space GPU arenas (`O1`),
/// GPU `ModelMatrix` storage buffer (`O2`), hardware GPU instancing (`B5`), packed 44B/24B vertices
/// (`B4`), and a dedicated zero-texture `structural_clay.wgsl` pipeline (`A6`), alongside full PBR,
/// NPR Sumi-e, Pass 2.5 glass refraction, directional shadow maps, mipmapped anisotropic filtering,
/// and cubemap/planar reflections (`C2d`).
pub struct MeshPass {
    pipeline: wgpu::RenderPipeline,
    pipeline_double_sided: wgpu::RenderPipeline,
    pipeline_planar_reflection: wgpu::RenderPipeline,
    blend_pipeline: wgpu::RenderPipeline,
    glass_pipeline: wgpu::RenderPipeline,
    outline_pipeline: wgpu::RenderPipeline,
    shadow_depth_pipeline: wgpu::RenderPipeline,
    shadow_depth_pipeline_double_sided: wgpu::RenderPipeline,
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
    shadow_depth_view: wgpu::TextureView,
    shadow_sampler: wgpu::Sampler,
    shadow_sample_bgl: wgpu::BindGroupLayout,
    shadow_uniform_buffer: wgpu::Buffer,
    refl_shadow_uniform_buffer: wgpu::Buffer,
    scene_lights_buffer: wgpu::Buffer,
    shadow_depth_bg: wgpu::BindGroup,
    shadow_sample_bg: wgpu::BindGroup,
    shadow_sample_refl_pass_bg: wgpu::BindGroup,
    transform_pool: GpuTransformPool,
    human_clay_vb: wgpu::Buffer,
    human_clay_ib: wgpu::Buffer,
    human_clay_part_ranges: [std::ops::Range<u32>; HUMAN_CLAY_PART_COUNT],
    human_clay_instance_buffer: wgpu::Buffer,
    _human_clay_model_buffer: wgpu::Buffer,
    human_clay_model_bg: wgpu::BindGroup,
    group_arenas: GroupArenaPool,
    textured_draws: Vec<TexturedMeshDraw>,
    geometry_generation: u64,
    cached_shadow_key: Cell<Option<ShadowCacheKey>>,
    shadow_map_render_count: Cell<u64>,
    last_shadow_frustum_radius_m: Cell<f32>,
    custom_mesh_upload_count: u64,
    last_draw_call_count: Cell<u64>,
    last_instanced_count: Cell<u64>,
    structural_clay_draw_count: Cell<u64>,
    defaults_uploaded: Cell<bool>,
    last_palette_hash: Cell<Option<u64>>,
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
            label: Some("tessel-dir-shadow-depth-2048"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_depth_view =
            shadow_depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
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
                        view_dimension: wgpu::TextureViewDimension::D2,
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
            ],
        });
        let shadow_sample_bg = create_shadow_sample_bind_group(
            device,
            &shadow_sample_bgl,
            "tessel-shadow-sample-bg",
            &shadow_uniform_buffer,
            &shadow_depth_view,
            &shadow_sampler,
            &scene_lights_buffer,
            env_cubemap_view,
            planar_refl_view,
            &reflection_sampler,
        );
        let shadow_sample_refl_pass_bg = create_shadow_sample_bind_group(
            device,
            &shadow_sample_bgl,
            "tessel-shadow-sample-refl-pass-bg",
            &refl_shadow_uniform_buffer,
            &shadow_depth_view,
            &shadow_sampler,
            &scene_lights_buffer,
            env_cubemap_view,
            dummy_planar_view,
            &reflection_sampler,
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

        Self {
            pipeline,
            pipeline_double_sided,
            pipeline_planar_reflection,
            blend_pipeline,
            glass_pipeline,
            outline_pipeline,
            shadow_depth_pipeline,
            shadow_depth_pipeline_double_sided,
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
            shadow_depth_view,
            shadow_sampler,
            shadow_sample_bgl,
            shadow_uniform_buffer,
            refl_shadow_uniform_buffer,
            scene_lights_buffer,
            shadow_depth_bg,
            shadow_sample_bg,
            shadow_sample_refl_pass_bg,
            transform_pool,
            human_clay_vb,
            human_clay_ib,
            human_clay_part_ranges,
            human_clay_instance_buffer,
            _human_clay_model_buffer: human_clay_model_buffer,
            human_clay_model_bg,
            group_arenas: GroupArenaPool::new(),
            textured_draws: Vec::new(),
            geometry_generation: 1,
            cached_shadow_key: Cell::new(None),
            shadow_map_render_count: Cell::new(0),
            last_shadow_frustum_radius_m: Cell::new(0.0),
            custom_mesh_upload_count: 0,
            last_draw_call_count: Cell::new(0),
            last_instanced_count: Cell::new(0),
            structural_clay_draw_count: Cell::new(0),
            defaults_uploaded: Cell::new(false),
            last_palette_hash: Cell::new(None),
            translucent_sort_scratch: std::cell::RefCell::new(Vec::new()),
        }
    }

    /// Number of `2048×2048` directional shadow depth passes actually executed (`A3` telemetry/tests).
    pub fn shadow_map_render_count(&self) -> u64 {
        self.shadow_map_render_count.get()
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

    /// Number of active per-group GPU arenas resident in VRAM (`O1` telemetry/tests).
    pub fn arena_count(&self) -> usize {
        self.group_arenas.len()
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
                    lut_f16[row1] = f32_to_f16_bits(entry.ior.clamp(1.0, 2.5));
                    lut_f16[row1 + 1] = f32_to_f16_bits(entry.wrap_sss_strength.clamp(0.0, 1.0));
                    lut_f16[row1 + 2] = f32_to_f16_bits(entry.fresnel_fade_power.clamp(0.0, 8.0));
                    lut_f16[row1 + 3] = f32_to_f16_bits(entry.dissolve_threshold.clamp(0.0, 1.0));
                    let row2 = (512 + slot) * 4;
                    lut_f16[row2] = f32_to_f16_bits(entry.sss_tint[0].clamp(0.0, 1.0));
                    lut_f16[row2 + 1] = f32_to_f16_bits(entry.sss_tint[1].clamp(0.0, 1.0));
                    lut_f16[row2 + 2] = f32_to_f16_bits(entry.sss_tint[2].clamp(0.0, 1.0));
                    lut_f16[row2 + 3] =
                        f32_to_f16_bits(entry.dissolve_noise_scale.clamp(0.5, 64.0));
                }
            }
        }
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

    pub(crate) fn retain_group_arenas(&mut self, live_keys: &HashSet<GroupArenaKey>) {
        if self.group_arenas.retain_groups(live_keys) {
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
            if vertices.is_empty() || indices.is_empty() || item.instance_count == 0 {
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
            let (wrap_sss, sss_tint, fresnel_fade, dissolve_scale, dissolve_thresh) = if has_ov_c2b
            {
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
            let (gpu_lightmap_tex, custom_lightmap_view) = upload_optional_rgba_texture(
                device,
                queue,
                "tessel-lowpoly-lightmap-tex",
                wgpu::TextureFormat::Rgba8UnormSrgb,
                item.lightmap,
                Some(MipmapFilter::SrgbColor),
            );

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
                billboard_params: [mat.billboard_mode.shader_code(), 0.0, 0.0, 0.0],
                lightmap_params: [
                    if custom_lightmap_view.is_some() {
                        1.0
                    } else {
                        0.0
                    },
                    finite_or(mat.lightmap_intensity, 1.0).clamp(0.0, 4.0),
                    0.0,
                    0.0,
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
            let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-custom-mesh-vb"),
                contents: bytemuck::cast_slice(vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let structural_verts: Vec<StructuralVertex> = vertices
                .iter()
                .copied()
                .map(|v| {
                    StructuralVertex::from_studio(v, item.structural_tint, item.structural_flags)
                })
                .collect();
            let structural_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-custom-mesh-structural-vb"),
                contents: bytemuck::cast_slice(&structural_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-custom-mesh-ib"),
                contents: bytemuck::cast_slice(indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            let is_glass = item.force_palette_lut || mat.transmission > 0.0;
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

    /// Rebinds cubemap and half-resolution planar reflection texture views after viewport resize (`C2d`).
    pub fn rebind_reflections(
        &mut self,
        device: &wgpu::Device,
        env_cubemap_view: &wgpu::TextureView,
        planar_refl_view: &wgpu::TextureView,
        dummy_planar_view: &wgpu::TextureView,
    ) {
        self.shadow_sample_bg = create_shadow_sample_bind_group(
            device,
            &self.shadow_sample_bgl,
            "tessel-shadow-sample-bg",
            &self.shadow_uniform_buffer,
            &self.shadow_depth_view,
            &self.shadow_sampler,
            &self.scene_lights_buffer,
            env_cubemap_view,
            planar_refl_view,
            &self.reflection_sampler,
        );
        self.shadow_sample_refl_pass_bg = create_shadow_sample_bind_group(
            device,
            &self.shadow_sample_bgl,
            "tessel-shadow-sample-refl-pass-bg",
            &self.refl_shadow_uniform_buffer,
            &self.shadow_depth_view,
            &self.shadow_sampler,
            &self.scene_lights_buffer,
            env_cubemap_view,
            dummy_planar_view,
            &self.reflection_sampler,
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
        let light_vp = compute_light_view_proj(light_dir, min, max);
        let (_, scene_radius) = scene_bounds_sphere(min, max);
        self.last_shadow_frustum_radius_m
            .set(if has_geo { scene_radius } else { 0.0 });
        let texel_world = (2.5 * scene_radius) / SHADOW_MAP_SIZE as f32;
        let normal_bias_scale = finite_or(environment.shadow_normal_bias, 1.0).clamp(0.0, 4.0);
        let normal_bias = (texel_world * 1.6 * normal_bias_scale).clamp(0.0, 2.0);
        let depth_span = (scene_radius * 5.5 - 0.05).max(1.0);
        let extra_depth_bias = finite_or(environment.shadow_bias, 0.0005).clamp(0.0, 0.02);
        let depth_bias = (((texel_world * 0.5) / depth_span) + extra_depth_bias).clamp(0.0, 0.02);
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
        let uniform = ShadowMapUniform {
            light_view_proj: light_vp.to_cols_array_2d(),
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
            ibl_params: [ibl_rot_cos, ibl_rot_sin, sky_sun_glow, 0.0],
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
        };
        queue.write_buffer(&self.shadow_uniform_buffer, 0, bytemuck::bytes_of(&uniform));
        if reflections.planar_active {
            let mut refl_uniform = uniform;
            refl_uniform.planar_params[3] = 1.0;
            queue.write_buffer(
                &self.refl_shadow_uniform_buffer,
                0,
                bytemuck::bytes_of(&refl_uniform),
            );
        }

        if skip_shadow_pass || !has_valid_shadow_bounds {
            return;
        }

        let shadow_key = ShadowCacheKey {
            caster_fingerprint,
            transform_upload_count: self.transform_pool.upload_count(),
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
        };
        if self.cached_shadow_key.get() == Some(shadow_key) {
            return;
        }
        self.cached_shadow_key.set(Some(shadow_key));
        self.shadow_map_render_count
            .set(self.shadow_map_render_count.get().saturating_add(1));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tessel-dir-shadow-depth-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.shadow_depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        if !has_geo {
            return;
        }
        pass.set_pipeline(&self.shadow_depth_pipeline);
        pass.set_bind_group(0, &self.shadow_depth_bg, &[]);
        pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_shadow(culling, key)
                || !aabbs_overlap(arena.world_aabb(), (min, max))
            {
                continue;
            }
            let Some((svb, ib)) = arena.structural_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if !d.cast_shadow || d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
            }
        }
        for draw in &self.textured_draws {
            if !draw.cast_shadow
                || draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_shadow(culling, &draw.arena_key)
                || !aabbs_overlap(draw.world_aabb, (min, max))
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
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_shadow(culling, key)
                || !aabbs_overlap(arena.world_aabb(), (min, max))
            {
                continue;
            }
            let Some((svb, ib)) = arena.structural_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if !d.cast_shadow || !d.double_sided || d.index_count == 0 || d.instance_count == 0
                {
                    continue;
                }
                if !bound_ds_shadow {
                    pass.set_pipeline(&self.shadow_depth_pipeline_double_sided);
                    pass.set_bind_group(0, &self.shadow_depth_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    bound_ds_shadow = true;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
            }
        }
        for draw in &self.textured_draws {
            if !draw.cast_shadow
                || !draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_shadow(culling, &draw.arena_key)
                || !aabbs_overlap(draw.world_aabb, (min, max))
            {
                continue;
            }
            if !bound_ds_shadow {
                pass.set_pipeline(&self.shadow_depth_pipeline_double_sided);
                pass.set_bind_group(0, &self.shadow_depth_bg, &[]);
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

    /// Draws all opaque 3D geometry (excluding glass & alpha-blend draws) using compact 24-byte
    /// `StructuralVertex` buffers into a caller-supplied prepass pipeline (used by `SsaoPass`, `C1c`).
    pub fn draw_opaque_structural_prepass<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        pipeline_culled: &'a wgpu::RenderPipeline,
        pipeline_double_sided: &'a wgpu::RenderPipeline,
        prepass_bg: &'a wgpu::BindGroup,
        culling: Option<&CullingFrameResult>,
    ) {
        pass.set_pipeline(pipeline_culled);
        pass.set_bind_group(0, prepass_bg, &[]);
        pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_visible(culling, key) {
                continue;
            }
            let Some((svb, ib)) = arena.structural_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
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
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_visible(culling, key) {
                continue;
            }
            let Some((svb, ib)) = arena.structural_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if !d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !bound_ds {
                    pass.set_pipeline(pipeline_double_sided);
                    pass.set_bind_group(0, prepass_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    bound_ds = true;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || !draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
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
    }

    /// Pass 2 (`.tesselstudio` Structural Clay Mode, `A6`): draws all geometry using the lightweight
    /// zero-texture `structural_clay.wgsl` pipeline and 24-byte `StructuralVertex` buffers.
    pub fn draw_structural_clay<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        self.draw_structural_clay_culled(pass, None);
    }

    /// Pass 2 Structural Clay Mode with unified per-group culling (`A6`, `MF4c`).
    pub fn draw_structural_clay_culled<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        culling: Option<&CullingFrameResult>,
    ) {
        let mut draw_calls = 0u64;
        let mut instances_drawn = 0u64;

        pass.set_pipeline(&self.clay_pipeline);
        pass.set_bind_group(0, &self.clay_bg, &[]);
        pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_visible(culling, key) {
                continue;
            }
            let Some((svb, ib)) = arena.structural_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
                draw_calls += 1;
                instances_drawn += u64::from(d.instance_count);
            }
        }
        for draw in &self.textured_draws {
            if draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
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
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_visible(culling, key) {
                continue;
            }
            let Some((svb, ib)) = arena.structural_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if !d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !bound_ds_clay {
                    pass.set_pipeline(&self.clay_pipeline_double_sided);
                    pass.set_bind_group(0, &self.clay_bg, &[]);
                    pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    bound_ds_clay = true;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, svb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
                draw_calls += 1;
                instances_drawn += u64::from(d.instance_count);
            }
        }
        for draw in &self.textured_draws {
            if !draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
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
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
    ) {
        self.draw_opaque_culled(pass, shading_mode, None);
    }

    /// Pass 2 Opaque & NPR outline pass with unified per-group culling (`MF4c`).
    pub fn draw_opaque_culled<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        shading_mode: ViewportShadingMode,
        culling: Option<&CullingFrameResult>,
    ) {
        let mut draw_calls = 0u64;
        let mut instances_drawn = 0u64;

        // 1. Opaque & Alpha-Mask geometry pass (back-face culled by default)
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
        pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        let mut bound_default_bg = false;
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_visible(culling, key) {
                continue;
            }
            let Some((vb, ib)) = arena.studio_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !bound_default_bg {
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    bound_default_bg = true;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
                draw_calls += 1;
                instances_drawn += u64::from(d.instance_count);
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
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
        let mut bound_ds_default_bg = false;
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_visible(culling, key) {
                continue;
            }
            let Some((vb, ib)) = arena.studio_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if !d.double_sided || d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !bound_ds_opaque {
                    pass.set_pipeline(&self.pipeline_double_sided);
                    pass.set_bind_group(1, &self.shadow_sample_bg, &[]);
                    pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
                    pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                    bound_ds_opaque = true;
                }
                if !bound_ds_default_bg {
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    bound_ds_default_bg = true;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
                draw_calls += 1;
                instances_drawn += u64::from(d.instance_count);
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || !draw.double_sided
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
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

            let mut bound_outline_default_bg = false;
            for (key, arena) in self.group_arenas.iter() {
                if !culling_allows_visible(culling, key) {
                    continue;
                }
                let Some((vb, ib)) = arena.studio_buffers() else {
                    continue;
                };
                let mut bound_arena = false;
                for d in arena.sub_draws() {
                    if d.index_count == 0 || d.instance_count == 0 {
                        continue;
                    }
                    if !bound_outline_default_bg {
                        pass.set_bind_group(0, &self.bind_group, &[]);
                        bound_outline_default_bg = true;
                    }
                    if !bound_arena {
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        bound_arena = true;
                    }
                    pass.draw_indexed(
                        d.index_start..(d.index_start + d.index_count),
                        0,
                        d.instance_start..(d.instance_start + d.instance_count),
                    );
                }
            }
            for draw in &self.textured_draws {
                if draw.is_glass
                    || draw.alpha_blend
                    || draw.instance_count == 0
                    || !culling_allows_visible(culling, &draw.arena_key)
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

        self.last_draw_call_count.set(draw_calls);
        self.last_instanced_count.set(instances_drawn);
    }

    /// Renders opaque 3D meshes mirrored across the configured horizontal reflection plane into
    /// the 1x half-resolution planar reflection target (`C2d`).
    pub fn draw_planar_reflection_culled<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        _shading_mode: ViewportShadingMode,
        culling: Option<&CullingFrameResult>,
    ) {
        pass.set_pipeline(&self.pipeline_planar_reflection);
        pass.set_bind_group(1, &self.shadow_sample_refl_pass_bg, &[]);
        pass.set_bind_group(2, self.transform_pool.model_bind_group(), &[]);
        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));

        let mut bound_default_bg = false;
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_visible(culling, key) {
                continue;
            }
            let Some((vb, ib)) = arena.studio_buffers() else {
                continue;
            };
            let mut bound_arena = false;
            for d in arena.sub_draws() {
                if d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !bound_default_bg {
                    pass.set_bind_group(0, &self.bind_group, &[]);
                    bound_default_bg = true;
                }
                if !bound_arena {
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    bound_arena = true;
                }
                pass.draw_indexed(
                    d.index_start..(d.index_start + d.index_count),
                    0,
                    d.instance_start..(d.instance_start + d.instance_count),
                );
            }
        }
        for draw in &self.textured_draws {
            if draw.is_glass
                || draw.alpha_blend
                || draw.instance_count == 0
                || !culling_allows_visible(culling, &draw.arena_key)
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

pub(crate) fn f32_to_f16_bits(val: f32) -> u16 {
    if !val.is_finite() {
        return 0;
    }
    let clamped = val.clamp(-65504.0, 65504.0);
    let bits = clamped.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x007f_ffff;
    if exp == 0 {
        return sign;
    }
    let new_exp = exp - 127 + 15;
    if new_exp >= 31 {
        return sign | 0x7bff;
    }
    if new_exp <= 0 {
        if new_exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - new_exp + 13);
        return sign | (m as u16);
    }
    let rounded = (mant + 0x0000_1000) >> 13;
    if rounded >= 0x0400 {
        let e = (new_exp + 1).min(30) as u16;
        return sign | (e << 10);
    }
    sign | ((new_exp as u16) << 10) | (rounded as u16)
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
