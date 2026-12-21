use std::cell::Cell;

use bytemuck::{Pod, Zeroable};
use tessel_core::{CullingFrameResult, FrustumPlanes, PostProcessSettings};
use wgpu::util::DeviceExt;

use crate::camera::OrbitCamera;
use crate::mesh_pass::MeshPass;
use crate::shaders;
use crate::vertex::{finite_or, InstanceRaw, StructuralVertex, StudioVertex3D};
use crate::viewport::DEPTH_FORMAT;

const SSAO_WGSL: &str = include_str!("../../../assets/shaders/ssao.wgsl");
const SSAO_BLUR_WGSL: &str = include_str!("../../../assets/shaders/ssao_blur.wgsl");
const SSAO_UPSAMPLE_WGSL: &str = include_str!("../../../assets/shaders/ssao_upsample.wgsl");

const SSAO_NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Companion `Rgba8Unorm` color attachment packing exact IEEE-754 `f32` `Depth32Float` bits
/// across 4 linear 8-bit channels (`4 bytes/px`), avoiding both `naga` GLSL backend's unsupported
/// `textureLoad` on `texture_depth_2d` and non-renderable `R32Float` on Linux GLES/llvmpipe CI.
const SSAO_DEPTH_COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SSAO_DEPTH_COLOR_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.0,
    g: 0.0,
    b: 128.0 / 255.0,
    a: 63.0 / 255.0,
};
const SSAO_AO_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const SSAO_KERNEL_LEN: usize = 32;
const SSAO_NOISE_DIM: u32 = 4;

/// GPU uniform for the SSAO depth + view-space normal prepass (128 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SsaoGbufferUniform {
    pub view_proj: [[f32; 4]; 4],
    pub view: [[f32; 4]; 4],
}

/// GPU uniform for the 32-sample hemisphere SSAO pass (672 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SsaoUniform {
    pub proj: [[f32; 4]; 4],
    pub inv_proj: [[f32; 4]; 4],
    /// `[radius, bias, intensity, reserved]`
    pub params: [f32; 4],
    /// `[width, height, 1.0 / width, 1.0 / height]`
    pub viewport: [f32; 4],
    pub kernel: [[f32; 4]; SSAO_KERNEL_LEN],
}

/// GPU uniform for each separable horizontal/vertical bilateral blur pass (96 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SsaoBlurUniform {
    pub inv_proj: [[f32; 4]; 4],
    /// `[dir_x, dir_y, depth_sigma, normal_power]`
    pub params: [f32; 4],
    /// `[width, height, 1.0 / width, 1.0 / height]`
    pub viewport: [f32; 4],
}

fn halton(mut index: u32, base: u32) -> f32 {
    let mut f = 1.0f32;
    let mut r = 0.0f32;
    let base_f = base as f32;
    while index > 0 {
        f /= base_f;
        r += f * (index % base) as f32;
        index /= base;
    }
    r
}

/// Generates 32 deterministic tangent-space hemisphere kernel samples biased close to the origin.
pub(crate) fn build_ssao_kernel() -> [[f32; 4]; SSAO_KERNEL_LEN] {
    let mut kernel = [[0.0f32; 4]; SSAO_KERNEL_LEN];
    for (i, slot) in kernel.iter_mut().enumerate() {
        let idx = (i as u32) + 1;
        let u1 = halton(idx, 2);
        let u2 = halton(idx, 3);
        let phi = u1 * std::f32::consts::TAU;
        // Keep z >= 0.15 so samples never graze coplanar triangles and trigger self-occlusion.
        let z = 0.15 + 0.85 * u2;
        let sin_theta = (1.0 - z * z).max(0.0).sqrt();
        let dir = glam::Vec3::new(phi.cos() * sin_theta, phi.sin() * sin_theta, z).normalize();
        let t = (i as f32 + 0.5) / (SSAO_KERNEL_LEN as f32);
        let scale = 0.1 + 0.9 * t * t;
        let sample = dir * scale;
        *slot = [sample.x, sample.y, sample.z, 0.0];
    }
    kernel
}

/// Generates a 4×4 repeating tangent-plane rotation noise pattern distributed via a Bayer matrix.
fn build_ssao_noise_texels() -> [[f32; 4]; (SSAO_NOISE_DIM * SSAO_NOISE_DIM) as usize] {
    const BAYER_4X4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let mut texels = [[0.0f32; 4]; 16];
    for (i, &rank) in BAYER_4X4.iter().enumerate() {
        let angle = (f32::from(rank) + 0.5) / 16.0 * std::f32::consts::TAU;
        texels[i] = [angle.cos(), angle.sin(), 0.0, 0.0];
    }
    texels
}

struct SsaoTargets {
    half_size: (u32, u32),
    _normal_tex: wgpu::Texture,
    normal_view: wgpu::TextureView,
    _depth_tex: wgpu::Texture,
    depth_view: wgpu::TextureView,
    _depth_color_tex: wgpu::Texture,
    depth_color_view: wgpu::TextureView,
    _raw_ao_tex: wgpu::Texture,
    raw_ao_view: wgpu::TextureView,
    _blur_h_tex: wgpu::Texture,
    blur_h_view: wgpu::TextureView,
    _blur_v_tex: wgpu::Texture,
    blur_v_view: wgpu::TextureView,
    _half_raw_ao_tex: wgpu::Texture,
    half_raw_ao_view: wgpu::TextureView,
    _half_blur_h_tex: wgpu::Texture,
    half_blur_h_view: wgpu::TextureView,
    _half_blur_v_tex: wgpu::Texture,
    half_blur_v_view: wgpu::TextureView,
}

fn create_ssao_targets(device: &wgpu::Device, width: u32, height: u32) -> SsaoTargets {
    let w = width.max(1);
    let h = height.max(1);
    let hw = (w / 2).max(1);
    let hh = (h / 2).max(1);
    let extent = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let half_extent = wgpu::Extent3d {
        width: hw,
        height: hh,
        depth_or_array_layers: 1,
    };

    let normal_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-ssao-view-normal"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SSAO_NORMAL_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let normal_view = normal_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-ssao-depth"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let depth_color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-ssao-depth-color"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SSAO_DEPTH_COLOR_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth_color_view = depth_color_tex.create_view(&wgpu::TextureViewDescriptor::default());

    let make_ao_tex = |label: &str, size: wgpu::Extent3d| {
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SSAO_AO_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        (tex, view)
    };

    let (raw_ao_tex, raw_ao_view) = make_ao_tex("tessel-ssao-raw-ao", extent);
    let (blur_h_tex, blur_h_view) = make_ao_tex("tessel-ssao-blur-h", extent);
    let (blur_v_tex, blur_v_view) = make_ao_tex("tessel-ssao-blur-v", extent);
    let (half_raw_ao_tex, half_raw_ao_view) = make_ao_tex("tessel-ssao-half-raw-ao", half_extent);
    let (half_blur_h_tex, half_blur_h_view) = make_ao_tex("tessel-ssao-half-blur-h", half_extent);
    let (half_blur_v_tex, half_blur_v_view) = make_ao_tex("tessel-ssao-half-blur-v", half_extent);

    SsaoTargets {
        half_size: (hw, hh),
        _normal_tex: normal_tex,
        normal_view,
        _depth_tex: depth_tex,
        depth_view,
        _depth_color_tex: depth_color_tex,
        depth_color_view,
        _raw_ao_tex: raw_ao_tex,
        raw_ao_view,
        _blur_h_tex: blur_h_tex,
        blur_h_view,
        _blur_v_tex: blur_v_tex,
        blur_v_view,
        _half_raw_ao_tex: half_raw_ao_tex,
        half_raw_ao_view,
        _half_blur_h_tex: half_blur_h_tex,
        half_blur_h_view,
        _half_blur_v_tex: half_blur_v_tex,
        half_blur_v_view,
    }
}

fn create_gbuffer_pipelines(
    device: &wgpu::Device,
    gbuffer_shader: &wgpu::ShaderModule,
    gbuffer_bgl: &wgpu::BindGroupLayout,
    model_bgl: &wgpu::BindGroupLayout,
) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("tessel-ssao-gbuffer-pipeline-layout"),
        bind_group_layouts: &[gbuffer_bgl, model_bgl],
        push_constant_ranges: &[],
    });

    let build = |label: &str, cull_mode: Option<wgpu::Face>| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: gbuffer_shader,
                entry_point: Some("vs_main"),
                buffers: &[
                    StructuralVertex::vertex_layout(),
                    InstanceRaw::vertex_layout(),
                ],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: gbuffer_shader,
                entry_point: Some("fs_main"),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: SSAO_NORMAL_FORMAT,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: SSAO_DEPTH_COLOR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    };

    (
        build("tessel-ssao-gbuffer-culled", Some(wgpu::Face::Back)),
        build("tessel-ssao-gbuffer-double-sided", None),
    )
}

fn create_gbuffer_cutout_pipelines(
    device: &wgpu::Device,
    cutout_shader: &wgpu::ShaderModule,
    gbuffer_bgl: &wgpu::BindGroupLayout,
    model_bgl: &wgpu::BindGroupLayout,
    mesh_bgl: &wgpu::BindGroupLayout,
) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("tessel-ssao-gbuffer-cutout-pipeline-layout"),
        bind_group_layouts: &[gbuffer_bgl, model_bgl, mesh_bgl],
        push_constant_ranges: &[],
    });

    let build = |label: &str, cull_mode: Option<wgpu::Face>| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: cutout_shader,
                entry_point: Some("vs_main"),
                buffers: &[
                    StudioVertex3D::vertex_layout(),
                    InstanceRaw::vertex_layout(),
                ],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: cutout_shader,
                entry_point: Some("fs_main"),
                targets: &[
                    Some(wgpu::ColorTargetState {
                        format: SSAO_NORMAL_FORMAT,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                    Some(wgpu::ColorTargetState {
                        format: SSAO_DEPTH_COLOR_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    };

    (
        build("tessel-ssao-gbuffer-cutout-culled", Some(wgpu::Face::Back)),
        build("tessel-ssao-gbuffer-cutout-double-sided", None),
    )
}

/// Real-Time Screen-Space Ambient Occlusion (`C1c`, `AR3.2`):
/// 1. Single-sample Depth + View-Space Normal prepass (`ssao_gbuffer.wgsl` + `ssao_gbuffer_cutout.wgsl`)
/// 2. Full- or half-resolution 32-sample hemisphere kernel + 4×4 rotation noise pass (`ssao.wgsl`)
/// 3. Separable horizontal & vertical edge-preserving bilateral blur (`ssao_blur.wgsl`)
/// 4. Joint depth/normal bilateral upsample when `ssao_half_res` is enabled (`ssao_upsample.wgsl`)
pub struct SsaoPass {
    size: (u32, u32),
    kernel: [[f32; 4]; SSAO_KERNEL_LEN],
    gbuffer_shader: wgpu::ShaderModule,
    gbuffer_cutout_shader: wgpu::ShaderModule,
    gbuffer_bgl: wgpu::BindGroupLayout,
    gbuffer_pipeline: wgpu::RenderPipeline,
    gbuffer_pipeline_double_sided: wgpu::RenderPipeline,
    gbuffer_cutout_pipeline: wgpu::RenderPipeline,
    gbuffer_cutout_pipeline_double_sided: wgpu::RenderPipeline,
    gbuffer_uniform_buffer: wgpu::Buffer,
    gbuffer_bg: wgpu::BindGroup,
    ssao_bgl: wgpu::BindGroupLayout,
    ssao_pipeline: wgpu::RenderPipeline,
    ssao_uniform_buffer: wgpu::Buffer,
    blur_bgl: wgpu::BindGroupLayout,
    blur_pipeline: wgpu::RenderPipeline,
    upsample_pipeline: wgpu::RenderPipeline,
    blur_h_uniform_buffer: wgpu::Buffer,
    blur_v_uniform_buffer: wgpu::Buffer,
    upsample_uniform_buffer: wgpu::Buffer,
    _noise_tex: wgpu::Texture,
    noise_view: wgpu::TextureView,
    noise_sampler: wgpu::Sampler,
    targets: SsaoTargets,
    ssao_bg: wgpu::BindGroup,
    blur_h_bg: wgpu::BindGroup,
    blur_v_bg: wgpu::BindGroup,
    half_blur_h_bg: wgpu::BindGroup,
    half_blur_v_bg: wgpu::BindGroup,
    upsample_bg: wgpu::BindGroup,
    render_count: Cell<u64>,
    half_res_render_count: Cell<u64>,
}

impl SsaoPass {
    pub fn new(
        device: &wgpu::Device,
        size: (u32, u32),
        model_bgl: &wgpu::BindGroupLayout,
        mesh_bgl: &wgpu::BindGroupLayout,
    ) -> Self {
        let safe_size = (size.0.max(1), size.1.max(1));
        let kernel = build_ssao_kernel();

        let gbuffer_src = shaders::ssao_gbuffer_wgsl();
        let gbuffer_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-ssao-gbuffer-shader"),
            source: wgpu::ShaderSource::Wgsl(gbuffer_src.into()),
        });
        let gbuffer_cutout_src = shaders::ssao_gbuffer_cutout_wgsl();
        let gbuffer_cutout_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-ssao-gbuffer-cutout-shader"),
            source: wgpu::ShaderSource::Wgsl(gbuffer_cutout_src.into()),
        });
        let ssao_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-ssao-kernel-shader"),
            source: wgpu::ShaderSource::Wgsl(SSAO_WGSL.into()),
        });
        let blur_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-ssao-blur-shader"),
            source: wgpu::ShaderSource::Wgsl(SSAO_BLUR_WGSL.into()),
        });
        let upsample_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-ssao-upsample-shader"),
            source: wgpu::ShaderSource::Wgsl(SSAO_UPSAMPLE_WGSL.into()),
        });

        let gbuffer_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-ssao-gbuffer-bgl"),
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

        let (gbuffer_pipeline, gbuffer_pipeline_double_sided) =
            create_gbuffer_pipelines(device, &gbuffer_shader, &gbuffer_bgl, model_bgl);
        let (gbuffer_cutout_pipeline, gbuffer_cutout_pipeline_double_sided) =
            create_gbuffer_cutout_pipelines(
                device,
                &gbuffer_cutout_shader,
                &gbuffer_bgl,
                model_bgl,
                mesh_bgl,
            );

        let gbuffer_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-ssao-gbuffer-uniform"),
            contents: bytemuck::bytes_of(&SsaoGbufferUniform {
                view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
                view: glam::Mat4::IDENTITY.to_cols_array_2d(),
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let gbuffer_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-ssao-gbuffer-bg"),
            layout: &gbuffer_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: gbuffer_uniform_buffer.as_entire_binding(),
            }],
        });

        let ssao_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-ssao-kernel-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });

        let ssao_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-ssao-kernel-pipeline-layout"),
            bind_group_layouts: &[&ssao_bgl],
            push_constant_ranges: &[],
        });
        let ssao_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-ssao-kernel-pipeline"),
            layout: Some(&ssao_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &ssao_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &ssao_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SSAO_AO_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-ssao-blur-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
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

        let blur_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-ssao-blur-pipeline-layout"),
            bind_group_layouts: &[&blur_bgl],
            push_constant_ranges: &[],
        });
        let blur_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-ssao-blur-pipeline"),
            layout: Some(&blur_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &blur_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &blur_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SSAO_AO_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let upsample_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-ssao-upsample-pipeline"),
            layout: Some(&blur_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &upsample_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &upsample_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: SSAO_AO_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let init_ssao_uniform = SsaoUniform {
            proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            inv_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            params: [0.5, 0.025, 1.0, 0.0],
            viewport: [
                safe_size.0 as f32,
                safe_size.1 as f32,
                1.0 / safe_size.0 as f32,
                1.0 / safe_size.1 as f32,
            ],
            kernel,
        };
        let ssao_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-ssao-kernel-uniform"),
            contents: bytemuck::bytes_of(&init_ssao_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let init_blur_uniform = SsaoBlurUniform {
            inv_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            params: [1.0, 0.0, 0.2, 8.0],
            viewport: [
                safe_size.0 as f32,
                safe_size.1 as f32,
                1.0 / safe_size.0 as f32,
                1.0 / safe_size.1 as f32,
            ],
        };
        let blur_h_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-ssao-blur-h-uniform"),
            contents: bytemuck::bytes_of(&init_blur_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let blur_v_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-ssao-blur-v-uniform"),
            contents: bytemuck::bytes_of(&init_blur_uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let upsample_uniform_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-ssao-upsample-uniform"),
                contents: bytemuck::bytes_of(&init_blur_uniform),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        let noise_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-ssao-noise-4x4"),
            size: wgpu::Extent3d {
                width: SSAO_NOISE_DIM,
                height: SSAO_NOISE_DIM,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let noise_view = noise_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let noise_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-ssao-noise-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let targets = create_ssao_targets(device, safe_size.0, safe_size.1);
        let bgs = build_ssao_bind_groups(
            device,
            &ssao_bgl,
            &blur_bgl,
            &ssao_uniform_buffer,
            &blur_h_uniform_buffer,
            &blur_v_uniform_buffer,
            &upsample_uniform_buffer,
            &targets,
            &noise_view,
            &noise_sampler,
        );

        Self {
            size: safe_size,
            kernel,
            gbuffer_shader,
            gbuffer_cutout_shader,
            gbuffer_bgl,
            gbuffer_pipeline,
            gbuffer_pipeline_double_sided,
            gbuffer_cutout_pipeline,
            gbuffer_cutout_pipeline_double_sided,
            gbuffer_uniform_buffer,
            gbuffer_bg,
            ssao_bgl,
            ssao_pipeline,
            ssao_uniform_buffer,
            blur_bgl,
            blur_pipeline,
            upsample_pipeline,
            blur_h_uniform_buffer,
            blur_v_uniform_buffer,
            upsample_uniform_buffer,
            _noise_tex: noise_tex,
            noise_view,
            noise_sampler,
            targets,
            ssao_bg: bgs.ssao_bg,
            blur_h_bg: bgs.blur_h_bg,
            blur_v_bg: bgs.blur_v_bg,
            half_blur_h_bg: bgs.half_blur_h_bg,
            half_blur_v_bg: bgs.half_blur_v_bg,
            upsample_bg: bgs.upsample_bg,
            render_count: Cell::new(0),
            half_res_render_count: Cell::new(0),
        }
    }

    /// Uploads the static 4×4 rotation noise texture once on first SSAO execution.
    fn upload_noise_if_needed(&self, queue: &wgpu::Queue) {
        if self.render_count.get() > 0 {
            return;
        }
        let texels = build_ssao_noise_texels();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self._noise_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SSAO_NOISE_DIM * 16),
                rows_per_image: Some(SSAO_NOISE_DIM),
            },
            wgpu::Extent3d {
                width: SSAO_NOISE_DIM,
                height: SSAO_NOISE_DIM,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Returns the final bilaterally-blurred `R8Unorm` ambient occlusion texture view.
    pub fn output_view(&self) -> &wgpu::TextureView {
        &self.targets.blur_v_view
    }

    /// Returns the single-sample `Depth32Float` prepass hardware depth-stencil view (`ref_pass`).
    pub fn depth_view(&self) -> &wgpu::TextureView {
        &self.targets.depth_view
    }

    /// Returns the single-sample `Rgba8Unorm` prepass color depth view (bit-packed `f32` depth)
    /// shared by SSAO, DoF, and Decals (100% renderable and GLSL/OpenGL-compatible across backends).
    pub fn depth_color_view(&self) -> &wgpu::TextureView {
        &self.targets.depth_color_view
    }

    /// Returns the single-sample `Rgba16Float` view-space normal prepass texture view shared by SSAO and Decals (`C1c`, `C2e`).
    pub fn normal_view(&self) -> &wgpu::TextureView {
        &self.targets.normal_view
    }

    /// Number of times the SSAO pipeline actually executed (0 when disabled or bypassed in Draft mode).
    pub fn render_count(&self) -> u64 {
        self.render_count.get()
    }

    /// Number of times half-resolution SSAO + depth/normal bilateral upsample executed (`AR3.2`).
    pub fn half_res_render_count(&self) -> u64 {
        self.half_res_render_count.get()
    }

    /// Rebuilds the depth+normal prepass pipelines when `MeshPass` recreates its `GpuTransformPool`.
    pub fn rebind_model_bgl(
        &mut self,
        device: &wgpu::Device,
        model_bgl: &wgpu::BindGroupLayout,
        mesh_bgl: &wgpu::BindGroupLayout,
    ) {
        let (culled, ds) =
            create_gbuffer_pipelines(device, &self.gbuffer_shader, &self.gbuffer_bgl, model_bgl);
        self.gbuffer_pipeline = culled;
        self.gbuffer_pipeline_double_sided = ds;
        let (cut_culled, cut_ds) = create_gbuffer_cutout_pipelines(
            device,
            &self.gbuffer_cutout_shader,
            &self.gbuffer_bgl,
            model_bgl,
            mesh_bgl,
        );
        self.gbuffer_cutout_pipeline = cut_culled;
        self.gbuffer_cutout_pipeline_double_sided = cut_ds;
    }

    /// Reallocates SSAO normal/depth/AO targets and rebinds pass bind groups on viewport resize.
    pub fn resize(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        let safe_size = (size.0.max(1), size.1.max(1));
        self.size = safe_size;
        self.targets = create_ssao_targets(device, safe_size.0, safe_size.1);
        let bgs = build_ssao_bind_groups(
            device,
            &self.ssao_bgl,
            &self.blur_bgl,
            &self.ssao_uniform_buffer,
            &self.blur_h_uniform_buffer,
            &self.blur_v_uniform_buffer,
            &self.upsample_uniform_buffer,
            &self.targets,
            &self.noise_view,
            &self.noise_sampler,
        );
        self.ssao_bg = bgs.ssao_bg;
        self.blur_h_bg = bgs.blur_h_bg;
        self.blur_v_bg = bgs.blur_v_bg;
        self.half_blur_h_bg = bgs.half_blur_h_bg;
        self.half_blur_v_bg = bgs.half_blur_v_bg;
        self.upsample_bg = bgs.upsample_bg;
    }

    /// Runs only Stage 1 (single-sample Depth + View-Space Normal prepass) so Depth of Field (`C2c`)
    /// can read exact 1x scene depth even when SSAO is disabled (skipping the 32-tap kernel and blurs).
    pub fn execute_depth_prepass_only(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera_3d: &OrbitCamera,
        mesh_pass: &MeshPass,
        culling: Option<&CullingFrameResult>,
    ) {
        let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
        let (view, proj) = camera_3d.view_and_projection(aspect);
        let view_proj = proj * view;
        let gbuffer_uniform = SsaoGbufferUniform {
            view_proj: view_proj.to_cols_array_2d(),
            view: view.to_cols_array_2d(),
        };
        queue.write_buffer(
            &self.gbuffer_uniform_buffer,
            0,
            bytemuck::bytes_of(&gbuffer_uniform),
        );

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tessel-dof-depth-prepass"),
            color_attachments: &[
                Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.normal_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                }),
                Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.depth_color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(SSAO_DEPTH_COLOR_CLEAR),
                        store: wgpu::StoreOp::Store,
                    },
                }),
            ],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.targets.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        let frustum = FrustumPlanes::from_view_proj(view_proj);
        mesh_pass.draw_opaque_structural_prepass(
            queue,
            &mut pass,
            &self.gbuffer_pipeline,
            &self.gbuffer_pipeline_double_sided,
            &self.gbuffer_cutout_pipeline,
            &self.gbuffer_cutout_pipeline_double_sided,
            &self.gbuffer_bg,
            culling,
            Some(&frustum),
        );
    }

    /// Executes the SSAO pipeline (Depth+Normal Prepass -> Full/Half-Res 32-tap Kernel -> Separable
    /// Bilateral Blur -> optional Joint Depth/Normal Bilateral Upsample, `C1c`, `AR3.2`).
    #[allow(clippy::too_many_arguments)]
    pub fn execute(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera_3d: &OrbitCamera,
        settings: &PostProcessSettings,
        mesh_pass: &MeshPass,
        culling: Option<&CullingFrameResult>,
    ) {
        self.upload_noise_if_needed(queue);
        self.render_count
            .set(self.render_count.get().saturating_add(1));

        let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
        let (view, proj) = camera_3d.view_and_projection(aspect);
        let view_proj = proj * view;
        let inv_proj = proj.inverse();
        let frustum = FrustumPlanes::from_view_proj(view_proj);

        let radius = finite_or(settings.ssao_radius, 0.5).clamp(0.05, 5.0);
        let intensity = finite_or(settings.ssao_intensity, 1.0).clamp(0.0, 4.0);
        let bias = finite_or(settings.ssao_bias, 0.025).clamp(0.0, 0.5);
        let half_res = settings.ssao_half_res;
        let (ao_w, ao_h) = if half_res {
            self.half_res_render_count
                .set(self.half_res_render_count.get().saturating_add(1));
            self.targets.half_size
        } else {
            self.size
        };
        let ao_viewport = [
            ao_w as f32,
            ao_h as f32,
            1.0 / ao_w.max(1) as f32,
            1.0 / ao_h.max(1) as f32,
        ];
        let full_viewport = [
            self.size.0 as f32,
            self.size.1 as f32,
            1.0 / self.size.0.max(1) as f32,
            1.0 / self.size.1.max(1) as f32,
        ];

        let gbuffer_uniform = SsaoGbufferUniform {
            view_proj: view_proj.to_cols_array_2d(),
            view: view.to_cols_array_2d(),
        };
        queue.write_buffer(
            &self.gbuffer_uniform_buffer,
            0,
            bytemuck::bytes_of(&gbuffer_uniform),
        );

        let ssao_uniform = SsaoUniform {
            proj: proj.to_cols_array_2d(),
            inv_proj: inv_proj.to_cols_array_2d(),
            params: [radius, bias, intensity, 0.0],
            viewport: ao_viewport,
            kernel: self.kernel,
        };
        queue.write_buffer(
            &self.ssao_uniform_buffer,
            0,
            bytemuck::bytes_of(&ssao_uniform),
        );

        let depth_sigma = (radius * 0.35).max(0.05);
        let blur_h_uniform = SsaoBlurUniform {
            inv_proj: inv_proj.to_cols_array_2d(),
            params: [1.0, 0.0, depth_sigma, 8.0],
            viewport: ao_viewport,
        };
        let blur_v_uniform = SsaoBlurUniform {
            inv_proj: inv_proj.to_cols_array_2d(),
            params: [0.0, 1.0, depth_sigma, 8.0],
            viewport: ao_viewport,
        };
        queue.write_buffer(
            &self.blur_h_uniform_buffer,
            0,
            bytemuck::bytes_of(&blur_h_uniform),
        );
        queue.write_buffer(
            &self.blur_v_uniform_buffer,
            0,
            bytemuck::bytes_of(&blur_v_uniform),
        );
        if half_res {
            let upsample_uniform = SsaoBlurUniform {
                inv_proj: inv_proj.to_cols_array_2d(),
                params: [ao_w as f32, ao_h as f32, depth_sigma, 8.0],
                viewport: full_viewport,
            };
            queue.write_buffer(
                &self.upsample_uniform_buffer,
                0,
                bytemuck::bytes_of(&upsample_uniform),
            );
        }

        // Stage 1: Depth + View-Space Normal prepass (full-res, alpha-mask & dissolve cutout aware)
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-ssao-gbuffer-pass"),
                color_attachments: &[
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.targets.normal_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                    Some(wgpu::RenderPassColorAttachment {
                        view: &self.targets.depth_color_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(SSAO_DEPTH_COLOR_CLEAR),
                            store: wgpu::StoreOp::Store,
                        },
                    }),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            mesh_pass.draw_opaque_structural_prepass(
                queue,
                &mut pass,
                &self.gbuffer_pipeline,
                &self.gbuffer_pipeline_double_sided,
                &self.gbuffer_cutout_pipeline,
                &self.gbuffer_cutout_pipeline_double_sided,
                &self.gbuffer_bg,
                culling,
                Some(&frustum),
            );
        }

        let (raw_ao_target, blur_h_target, blur_v_target, blur_h_bg, blur_v_bg) = if half_res {
            (
                &self.targets.half_raw_ao_view,
                &self.targets.half_blur_h_view,
                &self.targets.half_blur_v_view,
                &self.half_blur_h_bg,
                &self.half_blur_v_bg,
            )
        } else {
            (
                &self.targets.raw_ao_view,
                &self.targets.blur_h_view,
                &self.targets.blur_v_view,
                &self.blur_h_bg,
                &self.blur_v_bg,
            )
        };

        // Stage 2: 32-sample hemisphere SSAO kernel pass (full-res or half-res)
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-ssao-kernel-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: raw_ao_target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.ssao_pipeline);
            pass.set_bind_group(0, &self.ssao_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Stage 3a: Horizontal edge-preserving bilateral blur
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-ssao-blur-h-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: blur_h_target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.blur_pipeline);
            pass.set_bind_group(0, blur_h_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Stage 3b: Vertical edge-preserving bilateral blur
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-ssao-blur-v-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: blur_v_target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.blur_pipeline);
            pass.set_bind_group(0, blur_v_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Stage 4 (optional): Joint depth/normal-aware bilateral upsample back to full-res AO
        if half_res {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-ssao-bilateral-upsample-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.targets.blur_v_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.upsample_pipeline);
            pass.set_bind_group(0, &self.upsample_bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

struct SsaoBindGroups {
    ssao_bg: wgpu::BindGroup,
    blur_h_bg: wgpu::BindGroup,
    blur_v_bg: wgpu::BindGroup,
    half_blur_h_bg: wgpu::BindGroup,
    half_blur_v_bg: wgpu::BindGroup,
    upsample_bg: wgpu::BindGroup,
}

#[allow(clippy::too_many_arguments)]
fn build_ssao_bind_groups(
    device: &wgpu::Device,
    ssao_bgl: &wgpu::BindGroupLayout,
    blur_bgl: &wgpu::BindGroupLayout,
    ssao_uniform_buffer: &wgpu::Buffer,
    blur_h_uniform_buffer: &wgpu::Buffer,
    blur_v_uniform_buffer: &wgpu::Buffer,
    upsample_uniform_buffer: &wgpu::Buffer,
    targets: &SsaoTargets,
    noise_view: &wgpu::TextureView,
    noise_sampler: &wgpu::Sampler,
) -> SsaoBindGroups {
    let ssao_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-ssao-kernel-bg"),
        layout: ssao_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ssao_uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&targets.normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&targets.depth_color_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(noise_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(noise_sampler),
            },
        ],
    });

    let make_blur_bg = |label: &str, ubuf: &wgpu::Buffer, src_ao: &wgpu::TextureView| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: blur_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(src_ao),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&targets.normal_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&targets.depth_color_view),
                },
            ],
        })
    };

    let blur_h_bg = make_blur_bg(
        "tessel-ssao-blur-h-bg",
        blur_h_uniform_buffer,
        &targets.raw_ao_view,
    );
    let blur_v_bg = make_blur_bg(
        "tessel-ssao-blur-v-bg",
        blur_v_uniform_buffer,
        &targets.blur_h_view,
    );
    let half_blur_h_bg = make_blur_bg(
        "tessel-ssao-half-blur-h-bg",
        blur_h_uniform_buffer,
        &targets.half_raw_ao_view,
    );
    let half_blur_v_bg = make_blur_bg(
        "tessel-ssao-half-blur-v-bg",
        blur_v_uniform_buffer,
        &targets.half_blur_h_view,
    );
    let upsample_bg = make_blur_bg(
        "tessel-ssao-upsample-bg",
        upsample_uniform_buffer,
        &targets.half_blur_v_view,
    );

    SsaoBindGroups {
        ssao_bg,
        blur_h_bg,
        blur_v_bg,
        half_blur_h_bg,
        half_blur_v_bg,
        upsample_bg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssao_kernel_and_noise_are_deterministic_and_within_hemisphere() {
        let kernel = build_ssao_kernel();
        assert_eq!(kernel.len(), SSAO_KERNEL_LEN);
        for s in kernel {
            let v = glam::Vec3::new(s[0], s[1], s[2]);
            assert!(v.is_finite());
            assert!(v.z > 0.0, "hemisphere sample must point above surface (+Z)");
            let len = v.length();
            assert!(
                (0.09..=1.01).contains(&len),
                "sample length {len} out of expected [0.1, 1.0] range"
            );
        }
        let noise = build_ssao_noise_texels();
        for t in noise {
            let len = (t[0] * t[0] + t[1] * t[1]).sqrt();
            assert!((len - 1.0).abs() < 1e-5);
            assert_eq!(t[2], 0.0);
        }
    }

    #[test]
    fn ssao_uniform_layouts_match_wgsl_alignment() {
        assert_eq!(std::mem::size_of::<SsaoGbufferUniform>(), 128);
        assert_eq!(std::mem::size_of::<SsaoUniform>(), 672);
        assert_eq!(std::mem::size_of::<SsaoBlurUniform>(), 96);
    }

    #[test]
    fn ssao_depth_rgba8_pack_unpack_roundtrips_exact_f32_bits() {
        let clear_bytes = [
            (SSAO_DEPTH_COLOR_CLEAR.r * 255.0).round() as u32,
            (SSAO_DEPTH_COLOR_CLEAR.g * 255.0).round() as u32,
            (SSAO_DEPTH_COLOR_CLEAR.b * 255.0).round() as u32,
            (SSAO_DEPTH_COLOR_CLEAR.a * 255.0).round() as u32,
        ];
        let clear_bits = clear_bytes[0]
            | (clear_bytes[1] << 8)
            | (clear_bytes[2] << 16)
            | (clear_bytes[3] << 24);
        assert_eq!(f32::from_bits(clear_bits), 1.0);

        for &d in &[0.0_f32, 1e-6, 0.05, 0.25, 0.5, 0.875, 0.99999, 1.0] {
            let bits = d.clamp(0.0, 1.0).to_bits();
            let packed = [
                (bits & 0xFF) as f32 / 255.0,
                ((bits >> 8) & 0xFF) as f32 / 255.0,
                ((bits >> 16) & 0xFF) as f32 / 255.0,
                ((bits >> 24) & 0xFF) as f32 / 255.0,
            ];
            let b = packed.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u32);
            let unpacked = f32::from_bits(b[0] | (b[1] << 8) | (b[2] << 16) | (b[3] << 24));
            assert_eq!(unpacked.to_bits(), d.to_bits());
        }
    }
}
