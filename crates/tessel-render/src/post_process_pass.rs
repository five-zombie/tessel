use std::cell::Cell;

use bytemuck::{Pod, Zeroable};
use tessel_core::{ColorGradingLut3D, PostProcessSettings, ViewportShadingMode};
use wgpu::util::DeviceExt;

use crate::camera::OrbitCamera;
use crate::vertex::{f32_to_f16_bits, finite_or, srgb_rgb_to_linear};

const POST_COMPOSITE_WGSL: &str = include_str!("../../../assets/shaders/post_composite.wgsl");
const BLOOM_DOWNSAMPLE_WGSL: &str = include_str!("../../../assets/shaders/bloom_downsample.wgsl");
const BLOOM_UPSAMPLE_WGSL: &str = include_str!("../../../assets/shaders/bloom_upsample.wgsl");
const DOF_HALF_WGSL: &str = include_str!("../../../assets/shaders/dof_half.wgsl");

const BLOOM_MIP_COUNT: usize = 5;
const BLOOM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// GPU uniform for Pass 4 HDR composite including SSAO (`C1c`), Color Grading, Vignette, DoF (`C2c`),
/// half-res DoF bilateral upsample, and 3D `.cube` Color Grading LUT (`AR3.2`) (144 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct PostProcessUniform {
    /// `[exposure, bloom_intensity, aces_enabled, bypass_flag]`
    pub tone: [f32; 4],
    /// `[ssao_active (1.0/0.0), 0.0, 0.0, 0.0]`
    pub ssao: [f32; 4],
    /// `[contrast, saturation, vignette_strength, 0.0]` (`C2c`)
    pub grading: [f32; 4],
    /// `[shadow_tint_r, shadow_tint_g, shadow_tint_b, 0.0]` (linear, `C2c`)
    pub shadow_tint: [f32; 4],
    /// `[highlight_tint_r, highlight_tint_g, highlight_tint_b, 0.0]` (linear, `C2c`)
    pub highlight_tint: [f32; 4],
    /// `[dof_active (1.0/0.0), focus_distance, aperture, max_blur_px]` (`C2c`)
    pub dof: [f32; 4],
    /// `[near, far, is_ortho (1.0/0.0), dof_half_res (1.0/0.0)]` (`C2c`, `AR3.2`)
    pub dof_clip: [f32; 4],
    /// `[domain_min_r, domain_min_g, domain_min_b, lut_blend]` (`AR3.2`)
    pub lut_domain_min: [f32; 4],
    /// `[domain_max_r, domain_max_g, domain_max_b, lut_size]` (`AR3.2`)
    pub lut_domain_max: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<PostProcessUniform>() == 144);

impl Default for PostProcessUniform {
    fn default() -> Self {
        Self {
            tone: [1.0, 0.0, 1.0, 0.0],
            ssao: [0.0, 0.0, 0.0, 0.0],
            grading: [1.0, 1.0, 0.0, 0.0],
            shadow_tint: [1.0, 1.0, 1.0, 0.0],
            highlight_tint: [1.0, 1.0, 1.0, 0.0],
            dof: [0.0, 8.0, 0.35, 0.0],
            dof_clip: [0.05, 200.0, 0.0, 0.0],
            lut_domain_min: [0.0, 0.0, 0.0, 0.0],
            lut_domain_max: [1.0, 1.0, 1.0, 0.0],
        }
    }
}

/// GPU uniform for the half-resolution DoF bokeh gather pass (`AR3.2`, 32 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct DofHalfUniform {
    dof: [f32; 4],
    dof_clip: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<DofHalfUniform>() == 32);

/// GPU uniform for each Dual-Kawase bloom downsample/upsample step (16 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct BloomStepUniform {
    params: [f32; 4],
}

struct BloomMip {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

/// Pass 3 & 4: Dual-Kawase 5-level HDR Bloom + Half-Res DoF + Exposure, ACES Filmic, 3D LUT & Composite into `Rgba8UnormSrgb`.
pub struct PostProcessPass {
    hdr_size: (u32, u32),
    composite_pipeline: wgpu::RenderPipeline,
    composite_bgl: wgpu::BindGroupLayout,
    downsample_pipeline: wgpu::RenderPipeline,
    upsample_pipeline: wgpu::RenderPipeline,
    bloom_step_bgl: wgpu::BindGroupLayout,
    dof_half_pipeline: wgpu::RenderPipeline,
    dof_half_bgl: wgpu::BindGroupLayout,
    dof_half_uniform_buffer: wgpu::Buffer,
    _dof_half_tex: wgpu::Texture,
    dof_half_view: wgpu::TextureView,
    dof_half_bg: wgpu::BindGroup,
    _lut_3d_tex: wgpu::Texture,
    lut_3d_view: wgpu::TextureView,
    lut_active: bool,
    lut_size: u32,
    lut_domain_min: [f32; 3],
    lut_domain_max: [f32; 3],
    lut_fingerprint: Option<u64>,
    lut_3d_upload_count: u64,
    dof_half_res_count: Cell<u64>,
    uniform_buffer: wgpu::Buffer,
    downsample_uniforms: Vec<wgpu::Buffer>,
    upsample_uniforms: Vec<wgpu::Buffer>,
    linear_sampler: wgpu::Sampler,
    bloom_mips: Vec<BloomMip>,
    downsample_bgs: Vec<wgpu::BindGroup>,
    upsample_bgs: Vec<wgpu::BindGroup>,
    composite_bg: wgpu::BindGroup,
}

impl PostProcessPass {
    pub fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        hdr_size: (u32, u32),
        hdr_view: &wgpu::TextureView,
        ssao_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
    ) -> Self {
        let safe_size = (hdr_size.0.max(1), hdr_size.1.max(1));

        let composite_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-post-composite-shader"),
            source: wgpu::ShaderSource::Wgsl(POST_COMPOSITE_WGSL.into()),
        });
        let downsample_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-bloom-downsample-shader"),
            source: wgpu::ShaderSource::Wgsl(BLOOM_DOWNSAMPLE_WGSL.into()),
        });
        let upsample_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-bloom-upsample-shader"),
            source: wgpu::ShaderSource::Wgsl(BLOOM_UPSAMPLE_WGSL.into()),
        });
        let dof_half_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-dof-half-shader"),
            source: wgpu::ShaderSource::Wgsl(DOF_HALF_WGSL.into()),
        });

        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-post-composite-uniform"),
            contents: bytemuck::bytes_of(&PostProcessUniform::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let dof_half_uniform_buffer =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tessel-dof-half-uniform"),
                contents: bytemuck::bytes_of(&DofHalfUniform {
                    dof: [0.0, 8.0, 0.35, 0.0],
                    dof_clip: [0.05, 200.0, 0.0, 0.0],
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-post-linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let bloom_step_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-bloom-step-bgl"),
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

        let bloom_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tessel-bloom-pipeline-layout"),
                bind_group_layouts: &[&bloom_step_bgl],
                push_constant_ranges: &[],
            });

        let downsample_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-bloom-downsample-pipeline"),
            layout: Some(&bloom_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &downsample_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &downsample_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: BLOOM_FORMAT,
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

        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let upsample_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-bloom-upsample-pipeline"),
            layout: Some(&bloom_pipeline_layout),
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
                    format: BLOOM_FORMAT,
                    blend: Some(additive_blend),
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

        let dof_half_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-dof-half-bgl"),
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
        let dof_half_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tessel-dof-half-pipeline-layout"),
                bind_group_layouts: &[&dof_half_bgl],
                push_constant_ranges: &[],
            });
        let dof_half_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-dof-half-pipeline"),
            layout: Some(&dof_half_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &dof_half_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &dof_half_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: BLOOM_FORMAT,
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

        let composite_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-post-composite-bgl"),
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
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
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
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
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let composite_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("tessel-post-composite-pipeline-layout"),
                bind_group_layouts: &[&composite_bgl],
                push_constant_ranges: &[],
            });

        let composite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-post-composite-pipeline"),
            layout: Some(&composite_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &composite_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &composite_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: output_format,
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

        let zero_step = BloomStepUniform { params: [0.0; 4] };
        let downsample_uniforms: Vec<wgpu::Buffer> = (0..BLOOM_MIP_COUNT)
            .map(|i| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(&format!("tessel-bloom-down-uniform-{i}")),
                    contents: bytemuck::bytes_of(&zero_step),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                })
            })
            .collect();
        let upsample_uniforms: Vec<wgpu::Buffer> = (0..(BLOOM_MIP_COUNT - 1))
            .map(|i| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(&format!("tessel-bloom-up-uniform-{i}")),
                    contents: bytemuck::bytes_of(&zero_step),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                })
            })
            .collect();

        let bloom_mips = create_bloom_mip_chain(device, safe_size.0, safe_size.1);
        let (dof_half_tex, dof_half_view) =
            create_dof_half_target(device, safe_size.0, safe_size.1);
        let (lut_3d_tex, lut_3d_view) = create_placeholder_lut_3d(device);
        let dof_half_bg = build_dof_half_bind_group(
            device,
            &dof_half_bgl,
            &dof_half_uniform_buffer,
            hdr_view,
            &linear_sampler,
            depth_view,
        );
        let (downsample_bgs, upsample_bgs, composite_bg) = build_post_bind_groups(
            device,
            &bloom_step_bgl,
            &composite_bgl,
            &uniform_buffer,
            &downsample_uniforms,
            &upsample_uniforms,
            hdr_view,
            ssao_view,
            depth_view,
            &dof_half_view,
            &lut_3d_view,
            &bloom_mips,
            &linear_sampler,
        );

        Self {
            hdr_size: safe_size,
            composite_pipeline,
            composite_bgl,
            downsample_pipeline,
            upsample_pipeline,
            bloom_step_bgl,
            dof_half_pipeline,
            dof_half_bgl,
            dof_half_uniform_buffer,
            _dof_half_tex: dof_half_tex,
            dof_half_view,
            dof_half_bg,
            _lut_3d_tex: lut_3d_tex,
            lut_3d_view,
            lut_active: false,
            lut_size: 2,
            lut_domain_min: [0.0, 0.0, 0.0],
            lut_domain_max: [1.0, 1.0, 1.0],
            lut_fingerprint: None,
            lut_3d_upload_count: 0,
            dof_half_res_count: Cell::new(0),
            uniform_buffer,
            downsample_uniforms,
            upsample_uniforms,
            linear_sampler,
            bloom_mips,
            downsample_bgs,
            upsample_bgs,
            composite_bg,
        }
    }

    /// Number of half-resolution DoF gather passes executed (`AR3.2` telemetry/tests).
    pub fn dof_half_res_count(&self) -> u64 {
        self.dof_half_res_count.get()
    }

    /// Number of 3D `.cube` color grading LUT uploads performed (`AR3.2` telemetry/tests).
    pub const fn lut_3d_upload_count(&self) -> u64 {
        self.lut_3d_upload_count
    }

    /// Uploads or clears the active 3D `.cube` Color Grading LUT (`AR3.2`), skipping GPU upload when
    /// the LUT fingerprint is unchanged.
    #[allow(clippy::too_many_arguments)]
    pub fn set_color_grading_lut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: Option<&ColorGradingLut3D>,
        hdr_view: &wgpu::TextureView,
        ssao_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
    ) {
        let next_fp = lut.map(ColorGradingLut3D::fingerprint);
        if next_fp == self.lut_fingerprint {
            return;
        }
        self.lut_fingerprint = next_fp;
        if let Some(table) = lut {
            if table.validate().is_ok() {
                let (tex, view) = upload_lut_3d_texture(device, queue, table);
                self._lut_3d_tex = tex;
                self.lut_3d_view = view;
                self.lut_active = true;
                self.lut_size = table.size;
                self.lut_domain_min = table.domain_min;
                self.lut_domain_max = table.domain_max;
                self.lut_3d_upload_count = self.lut_3d_upload_count.saturating_add(1);
            } else {
                self.lut_active = false;
            }
        } else {
            self.lut_active = false;
        }
        self.composite_bg = build_composite_bind_group(
            device,
            &self.composite_bgl,
            &self.uniform_buffer,
            hdr_view,
            &self.bloom_mips[0].view,
            &self.linear_sampler,
            ssao_view,
            depth_view,
            &self.dof_half_view,
            &self.lut_3d_view,
        );
    }

    /// Reallocates the 5-level Dual-Kawase bloom mip chain and half-res DoF target and rebinds passes on resize.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        hdr_size: (u32, u32),
        hdr_view: &wgpu::TextureView,
        ssao_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
    ) {
        let safe_size = (hdr_size.0.max(1), hdr_size.1.max(1));
        self.hdr_size = safe_size;
        self.bloom_mips = create_bloom_mip_chain(device, safe_size.0, safe_size.1);
        let (dof_tex, dof_view) = create_dof_half_target(device, safe_size.0, safe_size.1);
        self._dof_half_tex = dof_tex;
        self.dof_half_view = dof_view;
        self.dof_half_bg = build_dof_half_bind_group(
            device,
            &self.dof_half_bgl,
            &self.dof_half_uniform_buffer,
            hdr_view,
            &self.linear_sampler,
            depth_view,
        );
        let (down_bgs, up_bgs, comp_bg) = build_post_bind_groups(
            device,
            &self.bloom_step_bgl,
            &self.composite_bgl,
            &self.uniform_buffer,
            &self.downsample_uniforms,
            &self.upsample_uniforms,
            hdr_view,
            ssao_view,
            depth_view,
            &self.dof_half_view,
            &self.lut_3d_view,
            &self.bloom_mips,
            &self.linear_sampler,
        );
        self.downsample_bgs = down_bgs;
        self.upsample_bgs = up_bgs;
        self.composite_bg = comp_bg;
    }

    /// Executes Pass 3 (Dual-Kawase Bloom when active in PBR or opt-in NPR mode) and Pass 4
    /// (HDR + DoF + SSAO + Bloom -> Exposure + ACES + Color Grading + Vignette -> LDR `output_view`).
    #[allow(clippy::too_many_arguments)]
    pub fn execute(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        settings: &PostProcessSettings,
        shading_mode: ViewportShadingMode,
        ssao_active: bool,
        dof_active: bool,
        camera_3d: &OrbitCamera,
        output_view: &wgpu::TextureView,
    ) {
        let bypass = match shading_mode {
            ViewportShadingMode::Pbr => false,
            ViewportShadingMode::NprSumie => !settings.allow_post_process_in_npr,
            ViewportShadingMode::SilhouetteCheck | ViewportShadingMode::LuminanceValueCheck => true,
        };
        let bloom_intensity = if !bypass && settings.bloom_enabled {
            finite_or(settings.bloom_intensity, 0.0).clamp(0.0, 4.0)
        } else {
            0.0
        };
        let run_bloom = bloom_intensity > 0.0;
        let bloom_radius = finite_or(settings.bloom_radius, 1.0).clamp(0.25, 4.0);

        if run_bloom {
            let threshold = finite_or(settings.bloom_threshold, 1.0).clamp(0.0, 10.0);
            // Pass 3a: Prefilter + 5-level downsample chain (HDR -> mip 0 -> ... -> mip 4)
            for i in 0..BLOOM_MIP_COUNT {
                let src_size = if i == 0 {
                    self.hdr_size
                } else {
                    self.bloom_mips[i - 1].size
                };
                let step = BloomStepUniform {
                    params: [
                        1.0 / src_size.0.max(1) as f32,
                        1.0 / src_size.1.max(1) as f32,
                        threshold,
                        if i == 0 { 1.0 } else { 0.0 },
                    ],
                };
                queue.write_buffer(&self.downsample_uniforms[i], 0, bytemuck::bytes_of(&step));

                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tessel-bloom-downsample-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.bloom_mips[i].view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.downsample_pipeline);
                pass.set_bind_group(0, &self.downsample_bgs[i], &[]);
                pass.draw(0..3, 0..1);
            }

            // Pass 3b: 4-level additive 9-tap tent upsample (mip 4 -> mip 3 -> ... -> mip 0)
            for target_idx in (0..(BLOOM_MIP_COUNT - 1)).rev() {
                let src_size = self.bloom_mips[target_idx + 1].size;
                let step = BloomStepUniform {
                    params: [
                        1.0 / src_size.0.max(1) as f32,
                        1.0 / src_size.1.max(1) as f32,
                        bloom_radius,
                        0.0,
                    ],
                };
                queue.write_buffer(
                    &self.upsample_uniforms[target_idx],
                    0,
                    bytemuck::bytes_of(&step),
                );

                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tessel-bloom-upsample-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.bloom_mips[target_idx].view,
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
                pass.set_pipeline(&self.upsample_pipeline);
                pass.set_bind_group(0, &self.upsample_bgs[target_idx], &[]);
                pass.draw(0..3, 0..1);
            }
        }

        // Pass 3c (optional): Half-resolution Depth of Field gather pass (`AR3.2`)
        let dof_focus = finite_or(settings.dof_focus_distance, 8.0).clamp(0.1, 500.0);
        let dof_aperture = finite_or(settings.dof_aperture, 0.35).clamp(0.0, 1.0);
        let min_dim = self.hdr_size.0.min(self.hdr_size.1).max(1) as f32;
        let max_blur_px = (min_dim * 0.025).clamp(3.5, 10.0);
        let (eff_near, eff_far) = camera_3d.effective_clip_planes();
        let (clip_near, clip_far, is_ortho) = if camera_3d.orthographic {
            (-eff_far * 0.5, eff_far, 1.0)
        } else {
            (eff_near, eff_far, 0.0)
        };
        let run_dof = !bypass && dof_active && dof_aperture > 0.0;
        let run_dof_half = run_dof && settings.dof_half_res;
        if run_dof_half {
            self.dof_half_res_count
                .set(self.dof_half_res_count.get().saturating_add(1));
            let dof_half_u = DofHalfUniform {
                dof: [1.0, dof_focus, dof_aperture, max_blur_px],
                dof_clip: [clip_near, clip_far, is_ortho, 1.0],
            };
            queue.write_buffer(
                &self.dof_half_uniform_buffer,
                0,
                bytemuck::bytes_of(&dof_half_u),
            );
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-dof-half-gather-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.dof_half_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.dof_half_pipeline);
            pass.set_bind_group(0, &self.dof_half_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Pass 4: Final HDR + DoF + SSAO + Bloom -> Exposure + ACES + Color Grading + 3D LUT + Vignette -> LDR output_view
        let exposure = finite_or(settings.exposure, 1.0).clamp(0.05, 8.0);
        let contrast = finite_or(settings.contrast, 1.0).clamp(0.5, 2.0);
        let saturation = finite_or(settings.saturation, 1.0).clamp(0.0, 2.0);
        let vignette = finite_or(settings.vignette_strength, 0.0).clamp(0.0, 1.0);
        let shadow_lin = srgb_rgb_to_linear(settings.shadow_tint, [1.0, 1.0, 1.0]);
        let highlight_lin = srgb_rgb_to_linear(settings.highlight_tint, [1.0, 1.0, 1.0]);
        let lut_blend = if !bypass && self.lut_active {
            finite_or(settings.lut_intensity, 1.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let uniform = PostProcessUniform {
            tone: [
                exposure,
                bloom_intensity,
                if settings.aces_enabled { 1.0 } else { 0.0 },
                if bypass { 1.0 } else { 0.0 },
            ],
            ssao: [
                if !bypass && ssao_active { 1.0 } else { 0.0 },
                0.0,
                0.0,
                0.0,
            ],
            grading: [contrast, saturation, vignette, 0.0],
            shadow_tint: [shadow_lin[0], shadow_lin[1], shadow_lin[2], 0.0],
            highlight_tint: [highlight_lin[0], highlight_lin[1], highlight_lin[2], 0.0],
            dof: [
                if run_dof { 1.0 } else { 0.0 },
                dof_focus,
                dof_aperture,
                max_blur_px,
            ],
            dof_clip: [
                clip_near,
                clip_far,
                is_ortho,
                if run_dof_half { 1.0 } else { 0.0 },
            ],
            lut_domain_min: [
                self.lut_domain_min[0],
                self.lut_domain_min[1],
                self.lut_domain_min[2],
                lut_blend,
            ],
            lut_domain_max: [
                self.lut_domain_max[0],
                self.lut_domain_max[1],
                self.lut_domain_max[2],
                if self.lut_active {
                    self.lut_size as f32
                } else {
                    0.0
                },
            ],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniform));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tessel-post-composite-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.composite_pipeline);
        pass.set_bind_group(0, &self.composite_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn create_bloom_mip_chain(device: &wgpu::Device, width: u32, height: u32) -> Vec<BloomMip> {
    (0..BLOOM_MIP_COUNT)
        .map(|i| {
            let w = (width >> (i + 1)).max(1);
            let h = (height >> (i + 1)).max(1);
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(&format!("tessel-bloom-mip-{i}")),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: BLOOM_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            BloomMip {
                _texture: texture,
                view,
                size: (w, h),
            }
        })
        .collect()
}

fn create_dof_half_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-dof-half-hdr"),
        size: wgpu::Extent3d {
            width: (width / 2).max(1),
            height: (height / 2).max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: BLOOM_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_placeholder_lut_3d(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-color-grading-lut-3d-placeholder"),
        size: wgpu::Extent3d {
            width: 2,
            height: 2,
            depth_or_array_layers: 2,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: BLOOM_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    });
    (tex, view)
}

fn upload_lut_3d_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    lut: &ColorGradingLut3D,
) -> (wgpu::Texture, wgpu::TextureView) {
    let size = lut.size.max(2);
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-color-grading-lut-3d"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: BLOOM_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let one_f16 = f32_to_f16_bits(1.0);
    let mut f16_data = Vec::with_capacity(lut.data.len() * 4);
    for &[r, g, b] in &lut.data {
        f16_data.push(f32_to_f16_bits(r.max(0.0)));
        f16_data.push(f32_to_f16_bits(g.max(0.0)));
        f16_data.push(f32_to_f16_bits(b.max(0.0)));
        f16_data.push(one_f16);
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&f16_data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size * 8),
            rows_per_image: Some(size),
        },
        wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        },
    );
    let view = tex.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    });
    (tex, view)
}

fn build_dof_half_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform_buffer: &wgpu::Buffer,
    hdr_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    depth_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-dof-half-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(hdr_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(depth_view),
            },
        ],
    })
}

#[allow(clippy::too_many_arguments)]
fn build_composite_bind_group(
    device: &wgpu::Device,
    composite_bgl: &wgpu::BindGroupLayout,
    uniform_buffer: &wgpu::Buffer,
    hdr_view: &wgpu::TextureView,
    bloom0_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    ssao_view: &wgpu::TextureView,
    depth_view: &wgpu::TextureView,
    dof_half_view: &wgpu::TextureView,
    lut_3d_view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-post-composite-bg"),
        layout: composite_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(hdr_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(bloom0_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(ssao_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(dof_half_view),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(lut_3d_view),
            },
        ],
    })
}

#[allow(clippy::too_many_arguments)]
fn build_post_bind_groups(
    device: &wgpu::Device,
    bloom_step_bgl: &wgpu::BindGroupLayout,
    composite_bgl: &wgpu::BindGroupLayout,
    uniform_buffer: &wgpu::Buffer,
    downsample_uniforms: &[wgpu::Buffer],
    upsample_uniforms: &[wgpu::Buffer],
    hdr_view: &wgpu::TextureView,
    ssao_view: &wgpu::TextureView,
    depth_view: &wgpu::TextureView,
    dof_half_view: &wgpu::TextureView,
    lut_3d_view: &wgpu::TextureView,
    bloom_mips: &[BloomMip],
    sampler: &wgpu::Sampler,
) -> (Vec<wgpu::BindGroup>, Vec<wgpu::BindGroup>, wgpu::BindGroup) {
    let downsample_bgs = (0..BLOOM_MIP_COUNT)
        .map(|i| {
            let src_view = if i == 0 {
                hdr_view
            } else {
                &bloom_mips[i - 1].view
            };
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("tessel-bloom-down-bg-{i}")),
                layout: bloom_step_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: downsample_uniforms[i].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(src_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            })
        })
        .collect();

    let upsample_bgs = (0..(BLOOM_MIP_COUNT - 1))
        .map(|target_idx| {
            let src_view = &bloom_mips[target_idx + 1].view;
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(&format!("tessel-bloom-up-bg-{target_idx}")),
                layout: bloom_step_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: upsample_uniforms[target_idx].as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(src_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(sampler),
                    },
                ],
            })
        })
        .collect();

    let composite_bg = build_composite_bind_group(
        device,
        composite_bgl,
        uniform_buffer,
        hdr_view,
        &bloom_mips[0].view,
        sampler,
        ssao_view,
        depth_view,
        dof_half_view,
        lut_3d_view,
    );

    (downsample_bgs, upsample_bgs, composite_bg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_process_uniform_layout_matches_wgsl_and_defaults_are_neutral() {
        assert_eq!(std::mem::size_of::<PostProcessUniform>(), 144);
        assert_eq!(std::mem::size_of::<PostProcessUniform>() % 16, 0);
        let u = PostProcessUniform::default();
        assert_eq!(u.grading, [1.0, 1.0, 0.0, 0.0]);
        assert_eq!(u.shadow_tint, [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(u.highlight_tint, [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(u.dof[0], 0.0);
        assert_eq!(u.lut_domain_min[3], 0.0);
        assert_eq!(u.lut_domain_max[3], 0.0);
    }
}
