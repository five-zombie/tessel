//! Screen-space depth-reconstructed Projected Decal pass (`C2e`).
//!
//! Renders back-faces of decal projection cubes (`[-1, 1]^3`) against the shared 1x `Depth32Float`
//! and view-space normal prepass textures without displacing or coplanar-layering geometry
//! (*zero z-fighting*), supporting `Alpha`, `Multiply`, and `Additive` blend modes in both 1x and
//! 4x MSAA HDR render passes.

use std::cell::Cell;
use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use tessel_core::{
    ActiveSceneDecal, DecalBlendMode, MeshTexture, NodeId, SceneState, MAX_ACTIVE_SCENE_DECALS,
};
use wgpu::util::DeviceExt;

use crate::camera::OrbitCamera;
use crate::shaders;
use crate::vertex::{finite_or, srgb_rgb_to_linear};

/// GPU uniform for the projected decal pass (240 bytes, 16-byte aligned).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct DecalCameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub inv_view_proj: [[f32; 4]; 4],
    pub inv_view: [[f32; 4]; 4],
    /// `[width, height, 1.0 / width, 1.0 / height]`
    pub viewport: [f32; 4],
    /// `[light_dir.x, light_dir.y, light_dir.z, 0.0]`
    pub light_dir: [f32; 4],
    /// `[ambient_intensity, key_intensity, 0.0, 0.0]`
    pub lighting_params: [f32; 4],
}

/// GPU storage record for one active projected decal (192 bytes, 16-byte aligned, `C2e`/`AR3.3`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct GpuDecalEntry {
    pub box_world: [[f32; 4]; 4],
    pub inv_box_world: [[f32; 4]; 4],
    /// `[linear_r, linear_g, linear_b, opacity]`
    pub color_opacity: [f32; 4],
    /// `[world_proj_axis.x, world_proj_axis.y, world_proj_axis.z, normal_fade]`
    pub proj_axis_fade: [f32; 4],
    /// `[preset_id, blend_id, seed, 0]`
    pub params: [u32; 4],
    /// `[has_custom_albedo (1/0), has_custom_normal (1/0), normal_strength (0..2), 0.0]` (`AR3.3`)
    pub normal_params: [f32; 4],
}

impl Default for GpuDecalEntry {
    fn default() -> Self {
        Self {
            box_world: glam::Mat4::IDENTITY.to_cols_array_2d(),
            inv_box_world: glam::Mat4::IDENTITY.to_cols_array_2d(),
            color_opacity: [0.0; 4],
            proj_axis_fade: [0.0, 0.0, 1.0, 0.25],
            params: [0; 4],
            normal_params: [0.0; 4],
        }
    }
}

impl GpuDecalEntry {
    pub fn from_active(
        active: &ActiveSceneDecal,
        has_custom_albedo: bool,
        has_custom_normal: bool,
    ) -> Self {
        let lin = srgb_rgb_to_linear(active.decal.color, [0.15, 0.15, 0.15]);
        let opacity = finite_or(active.decal.opacity, 0.85).clamp(0.0, 1.0);
        let normal_fade = finite_or(active.decal.normal_fade, 0.25).clamp(0.0, 0.99);
        let normal_strength = finite_or(active.decal.normal_strength, 0.0).clamp(0.0, 2.0);
        Self {
            box_world: active.box_world_matrix.to_cols_array_2d(),
            inv_box_world: active.inv_box_world_matrix.to_cols_array_2d(),
            color_opacity: [lin[0], lin[1], lin[2], opacity],
            proj_axis_fade: [
                active.world_projection_axis.x,
                active.world_projection_axis.y,
                active.world_projection_axis.z,
                normal_fade,
            ],
            params: [
                active.decal.preset.gpu_preset_id(),
                active.decal.blend_mode.gpu_blend_id(),
                active.decal.seed,
                0,
            ],
            normal_params: [
                if has_custom_albedo { 1.0 } else { 0.0 },
                if has_custom_normal { 1.0 } else { 0.0 },
                normal_strength,
                0.0,
            ],
        }
    }
}

fn hash_decal_texture(tex: &MeshTexture) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mix = |acc: &mut u64, v: u64| {
        for b in v.to_le_bytes() {
            *acc ^= u64::from(b);
            *acc = acc.wrapping_mul(0x0100_0000_01b3);
        }
    };
    mix(&mut h, u64::from(tex.width));
    mix(&mut h, u64::from(tex.height));
    mix(&mut h, tex.rgba.len() as u64);
    for chunk in tex.rgba.chunks(8) {
        let mut word = 0u64;
        for (i, &b) in chunk.iter().enumerate() {
            word |= u64::from(b) << (i * 8);
        }
        mix(&mut h, word);
    }
    h.max(1)
}

fn upload_decal_rgba_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_decal_tex_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    albedo_view: &wgpu::TextureView,
    normal_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-decal-tex-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(albedo_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

struct CachedDecalTexEntry {
    _albedo_tex: Option<wgpu::Texture>,
    _normal_tex: Option<wgpu::Texture>,
    bind_group: wgpu::BindGroup,
}

/// Unit cube `[-1, 1]^3` vertices with CCW outward winding (drawn with `Face::Front` culled so
/// back-faces rasterize reliably even when the camera is inside the decal volume).
const UNIT_CUBE_VERTS: [[f32; 3]; 8] = [
    [-1.0, -1.0, -1.0],
    [1.0, -1.0, -1.0],
    [1.0, 1.0, -1.0],
    [-1.0, 1.0, -1.0],
    [-1.0, -1.0, 1.0],
    [1.0, -1.0, 1.0],
    [1.0, 1.0, 1.0],
    [-1.0, 1.0, 1.0],
];

const UNIT_CUBE_INDICES: [u16; 36] = [
    // +Z front
    4, 5, 6, 4, 6, 7, // -Z back
    1, 0, 3, 1, 3, 2, // +X right
    5, 1, 2, 5, 2, 6, // -X left
    0, 4, 7, 0, 7, 3, // +Y top
    7, 6, 2, 7, 2, 3, // -Y bottom
    0, 1, 5, 0, 5, 4,
];

fn create_decal_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    sample_count: u32,
    label: &str,
    blend: wgpu::BlendState,
) -> wgpu::RenderPipeline {
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<[f32; 3]>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        }],
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[vertex_layout],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            // Cull front faces so back faces rasterize even when the camera is inside the box.
            cull_mode: Some(wgpu::Face::Front),
            ..Default::default()
        },
        // Depth clipping is evaluated analytically in screen space from the 1x depth prepass.
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview: None,
        cache: None,
    })
}

fn build_decal_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    sample_count: u32,
) -> (
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
) {
    let alpha_blend = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    };
    let multiply_blend = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Dst,
            dst_factor: wgpu::BlendFactor::Zero,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    };
    let additive_blend = wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::SrcAlpha,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    };
    (
        create_decal_pipeline(
            device,
            shader,
            layout,
            color_format,
            sample_count,
            "tessel-decal-alpha-pipeline",
            alpha_blend,
        ),
        create_decal_pipeline(
            device,
            shader,
            layout,
            color_format,
            sample_count,
            "tessel-decal-multiply-pipeline",
            multiply_blend,
        ),
        create_decal_pipeline(
            device,
            shader,
            layout,
            color_format,
            sample_count,
            "tessel-decal-additive-pipeline",
            additive_blend,
        ),
    )
}

fn create_decal_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    camera_buffer: &wgpu::Buffer,
    decal_buffer: &wgpu::Buffer,
    depth_view: &wgpu::TextureView,
    normal_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-decal-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: decal_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(normal_view),
            },
        ],
    })
}

/// Deferred screen-space depth-reconstructed Projected Decal render pass (`C2e`, `AR3.3`).
pub struct DecalPass {
    size: (u32, u32),
    color_format: wgpu::TextureFormat,
    shader: wgpu::ShaderModule,
    bgl: wgpu::BindGroupLayout,
    tex_bgl: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    alpha_pipeline: wgpu::RenderPipeline,
    multiply_pipeline: wgpu::RenderPipeline,
    additive_pipeline: wgpu::RenderPipeline,
    camera_buffer: wgpu::Buffer,
    decal_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    default_white_tex: wgpu::Texture,
    default_white_view: wgpu::TextureView,
    default_normal_tex: wgpu::Texture,
    default_normal_view: wgpu::TextureView,
    default_textures_uploaded: Cell<bool>,
    decal_sampler: wgpu::Sampler,
    default_tex_bg: wgpu::BindGroup,
    custom_tex_cache: HashMap<(u64, u64), CachedDecalTexEntry>,
    prepared_node_keys: HashMap<NodeId, (u64, u64)>,
    cube_vb: wgpu::Buffer,
    cube_ib: wgpu::Buffer,
    render_count: Cell<u64>,
    last_decal_count: Cell<u32>,
}

impl DecalPass {
    pub fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        size: (u32, u32),
        sample_count: u32,
        depth_view: &wgpu::TextureView,
        normal_view: &wgpu::TextureView,
    ) -> Self {
        let safe_size = (size.0.max(1), size.1.max(1));
        let shader_src = shaders::decal_3d_wgsl();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-decal-3d-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-decal-bgl"),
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
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<GpuDecalEntry>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-decal-tex-bgl"),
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
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-decal-pipeline-layout"),
            bind_group_layouts: &[&bgl, &tex_bgl],
            push_constant_ranges: &[],
        });

        let (alpha_pipeline, multiply_pipeline, additive_pipeline) = build_decal_pipelines(
            device,
            &shader,
            &pipeline_layout,
            color_format,
            sample_count,
        );

        let init_cam = DecalCameraUniform {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            inv_view: glam::Mat4::IDENTITY.to_cols_array_2d(),
            viewport: [
                safe_size.0 as f32,
                safe_size.1 as f32,
                1.0 / safe_size.0 as f32,
                1.0 / safe_size.1 as f32,
            ],
            light_dir: [0.55, 0.82, 0.45, 0.0],
            lighting_params: [0.35, 0.9, 0.0, 0.0],
        };
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-decal-camera-uniform"),
            contents: bytemuck::bytes_of(&init_cam),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let init_entries = vec![GpuDecalEntry::default(); MAX_ACTIVE_SCENE_DECALS];
        let decal_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-decal-storage-buf"),
            contents: bytemuck::cast_slice(&init_entries),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group = create_decal_bind_group(
            device,
            &bgl,
            &camera_buffer,
            &decal_buffer,
            depth_view,
            normal_view,
        );

        let default_white_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-decal-default-white"),
            size: wgpu::Extent3d {
                width: 1,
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
        let default_white_view =
            default_white_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let default_normal_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-decal-default-normal"),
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
            default_normal_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let decal_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-decal-tex-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let default_tex_bg = create_decal_tex_bind_group(
            device,
            &tex_bgl,
            &default_white_view,
            &default_normal_view,
            &decal_sampler,
        );

        let cube_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-decal-cube-vb"),
            contents: bytemuck::cast_slice(&UNIT_CUBE_VERTS),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let cube_ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-decal-cube-ib"),
            contents: bytemuck::cast_slice(&UNIT_CUBE_INDICES),
            usage: wgpu::BufferUsages::INDEX,
        });

        Self {
            size: safe_size,
            color_format,
            shader,
            bgl,
            tex_bgl,
            pipeline_layout,
            alpha_pipeline,
            multiply_pipeline,
            additive_pipeline,
            camera_buffer,
            decal_buffer,
            bind_group,
            default_white_tex,
            default_white_view,
            default_normal_tex,
            default_normal_view,
            default_textures_uploaded: Cell::new(false),
            decal_sampler,
            default_tex_bg,
            custom_tex_cache: HashMap::new(),
            prepared_node_keys: HashMap::new(),
            cube_vb,
            cube_ib,
            render_count: Cell::new(0),
            last_decal_count: Cell::new(0),
        }
    }

    pub fn render_count(&self) -> u64 {
        self.render_count.get()
    }

    pub fn last_decal_count(&self) -> u32 {
        self.last_decal_count.get()
    }

    /// Rebuilds MSAA-dependent decal pipelines when viewport `sample_count` switches (`1` <-> `4`).
    pub fn set_sample_count(&mut self, device: &wgpu::Device, sample_count: u32) {
        let (alpha, mul, add) = build_decal_pipelines(
            device,
            &self.shader,
            &self.pipeline_layout,
            self.color_format,
            sample_count,
        );
        self.alpha_pipeline = alpha;
        self.multiply_pipeline = mul;
        self.additive_pipeline = add;
    }

    /// Rebinds the 1x prepass depth and normal texture views after viewport resize.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        depth_view: &wgpu::TextureView,
        normal_view: &wgpu::TextureView,
    ) {
        self.size = (size.0.max(1), size.1.max(1));
        self.bind_group = create_decal_bind_group(
            device,
            &self.bgl,
            &self.camera_buffer,
            &self.decal_buffer,
            depth_view,
            normal_view,
        );
    }

    /// Uploads/caches custom decal albedo & tangent-space normal-map textures for all scene
    /// decals (`AR3.3`) during scene sync. Returns `true` when any decal texture binding changed.
    pub fn sync_scene_textures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &SceneState,
    ) -> bool {
        if scene.decals.is_empty() {
            let changed = !self.prepared_node_keys.is_empty() || !self.custom_tex_cache.is_empty();
            self.prepared_node_keys.clear();
            self.custom_tex_cache.clear();
            return changed;
        }
        let mut next_node_keys: HashMap<NodeId, (u64, u64)> =
            HashMap::with_capacity(scene.decals.len());
        let mut live_keys = std::collections::HashSet::with_capacity(scene.decals.len());
        for (&node_id, decal) in &scene.decals {
            let (opt_albedo, opt_normal) = scene.resolve_decal_textures(decal);
            let valid_albedo = opt_albedo.filter(|t| {
                t.width > 0
                    && t.height > 0
                    && t.rgba.len() == (t.width as usize) * (t.height as usize) * 4
            });
            let valid_normal = opt_normal.filter(|t| {
                t.width > 0
                    && t.height > 0
                    && t.rgba.len() == (t.width as usize) * (t.height as usize) * 4
            });
            let key = (
                valid_albedo.map_or(0, hash_decal_texture),
                valid_normal.map_or(0, hash_decal_texture),
            );
            next_node_keys.insert(node_id, key);
            if key == (0, 0) {
                continue;
            }
            live_keys.insert(key);
            if !self.custom_tex_cache.contains_key(&key) {
                let (albedo_tex, albedo_view) = match valid_albedo {
                    Some(t) => {
                        let (tex, view) = upload_decal_rgba_texture(
                            device,
                            queue,
                            "tessel-decal-custom-albedo",
                            wgpu::TextureFormat::Rgba8UnormSrgb,
                            t.width,
                            t.height,
                            &t.rgba,
                        );
                        (Some(tex), Some(view))
                    }
                    None => (None, None),
                };
                let (normal_tex, normal_view) = match valid_normal {
                    Some(t) => {
                        let (tex, view) = upload_decal_rgba_texture(
                            device,
                            queue,
                            "tessel-decal-custom-normal",
                            wgpu::TextureFormat::Rgba8Unorm,
                            t.width,
                            t.height,
                            &t.rgba,
                        );
                        (Some(tex), Some(view))
                    }
                    None => (None, None),
                };
                let bind_group = create_decal_tex_bind_group(
                    device,
                    &self.tex_bgl,
                    albedo_view.as_ref().unwrap_or(&self.default_white_view),
                    normal_view.as_ref().unwrap_or(&self.default_normal_view),
                    &self.decal_sampler,
                );
                self.custom_tex_cache.insert(
                    key,
                    CachedDecalTexEntry {
                        _albedo_tex: albedo_tex,
                        _normal_tex: normal_tex,
                        bind_group,
                    },
                );
            }
        }
        if self.custom_tex_cache.len() > 64 {
            self.custom_tex_cache.retain(|k, _| live_keys.contains(k));
        }
        let changed = self.prepared_node_keys != next_node_keys;
        self.prepared_node_keys = next_node_keys;
        changed
    }

    /// Uploads active decal transforms & camera matrices and draws all active decals onto the
    /// live HDR target in deterministic `NodeId` order, coalescing adjacent decals sharing a blend
    /// mode and texture binding (`C2e`, `AR3.3`).
    #[allow(clippy::too_many_arguments)]
    pub fn execute<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        camera_3d: &OrbitCamera,
        light_dir: glam::Vec3,
        scene: &SceneState,
        active_decals: &[ActiveSceneDecal],
    ) {
        if !self.default_textures_uploaded.get() {
            let layout = wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            };
            let size = wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            };
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.default_white_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &[255, 255, 255, 255],
                layout,
                size,
            );
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.default_normal_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &[128, 128, 255, 255],
                layout,
                size,
            );
            self.default_textures_uploaded.set(true);
        }
        let count = active_decals.len().min(MAX_ACTIVE_SCENE_DECALS);
        self.last_decal_count.set(count as u32);
        if count == 0 {
            return;
        }
        self.render_count
            .set(self.render_count.get().saturating_add(1));

        let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
        let (view, proj) = camera_3d.view_and_projection(aspect);
        let view_proj = proj * view;
        let inv_view_proj = view_proj.inverse();
        let inv_view = view.inverse();
        let ldir = if light_dir.is_finite() && light_dir.length_squared() > 1e-6 {
            light_dir.normalize()
        } else {
            glam::Vec3::new(0.55, 0.82, 0.45).normalize()
        };
        let cam_uniform = DecalCameraUniform {
            view_proj: view_proj.to_cols_array_2d(),
            inv_view_proj: inv_view_proj.to_cols_array_2d(),
            inv_view: inv_view.to_cols_array_2d(),
            viewport: [
                self.size.0 as f32,
                self.size.1 as f32,
                1.0 / self.size.0.max(1) as f32,
                1.0 / self.size.1.max(1) as f32,
            ],
            light_dir: [ldir.x, ldir.y, ldir.z, 0.0],
            lighting_params: [
                finite_or(scene.lighting.ambient_intensity, 0.35).clamp(0.0, 2.0),
                finite_or(scene.lighting.key_intensity, 0.9).clamp(0.0, 3.0),
                0.0,
                0.0,
            ],
        };
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&cam_uniform));

        let mut gpu_entries = Vec::with_capacity(count);
        for d in &active_decals[..count] {
            let key = self
                .prepared_node_keys
                .get(&d.node_id)
                .copied()
                .unwrap_or((0, 0));
            let has_tex = key != (0, 0) && self.custom_tex_cache.contains_key(&key);
            gpu_entries.push(GpuDecalEntry::from_active(
                d,
                has_tex && key.0 != 0,
                has_tex && key.1 != 0,
            ));
        }
        queue.write_buffer(&self.decal_buffer, 0, bytemuck::cast_slice(&gpu_entries));

        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_vertex_buffer(0, self.cube_vb.slice(..));
        pass.set_index_buffer(self.cube_ib.slice(..), wgpu::IndexFormat::Uint16);

        let mut i = 0usize;
        while i < count {
            let mode = active_decals[i].decal.blend_mode;
            let tex_key = self
                .prepared_node_keys
                .get(&active_decals[i].node_id)
                .copied()
                .unwrap_or((0, 0));
            let mut j = i + 1;
            while j < count
                && active_decals[j].decal.blend_mode == mode
                && self
                    .prepared_node_keys
                    .get(&active_decals[j].node_id)
                    .copied()
                    .unwrap_or((0, 0))
                    == tex_key
            {
                j += 1;
            }
            let pipeline = match mode {
                DecalBlendMode::Alpha => &self.alpha_pipeline,
                DecalBlendMode::Multiply => &self.multiply_pipeline,
                DecalBlendMode::Additive => &self.additive_pipeline,
            };
            let tex_bg = if tex_key == (0, 0) {
                &self.default_tex_bg
            } else {
                self.custom_tex_cache
                    .get(&tex_key)
                    .map_or(&self.default_tex_bg, |entry| &entry.bind_group)
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(1, tex_bg, &[]);
            pass.draw_indexed(0..UNIT_CUBE_INDICES.len() as u32, 0, (i as u32)..(j as u32));
            i = j;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decal_uniform_and_storage_layouts_are_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<DecalCameraUniform>(), 240);
        assert_eq!(std::mem::size_of::<DecalCameraUniform>() % 16, 0);
        assert_eq!(std::mem::size_of::<GpuDecalEntry>(), 192);
        assert_eq!(std::mem::size_of::<GpuDecalEntry>() % 16, 0);
    }
}
