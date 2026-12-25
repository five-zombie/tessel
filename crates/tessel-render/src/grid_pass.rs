use bytemuck::{Pod, Zeroable};
use tessel_core::EnvironmentSettings;
use wgpu::util::DeviceExt;

use crate::shaders;
use crate::vertex::{srgb_rgb_to_linear, CameraUniform};

/// GPU uniform controlling 3D ground grid color, opacity, spacing, and visibility (32 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct GridUniform {
    /// `[color_r, color_g, color_b, opacity]`
    pub color_opacity: [f32; 4],
    /// `[spacing, enabled (1.0/0.0), 0.0, 0.0]`
    pub params: [f32; 4],
}

impl Default for GridUniform {
    fn default() -> Self {
        Self::from_env(&EnvironmentSettings::default())
    }
}

impl GridUniform {
    pub fn from_env(env: &EnvironmentSettings) -> Self {
        let lin_rgb = srgb_rgb_to_linear(env.grid_color, [0.24, 0.26, 0.31]);
        let spacing = if env.grid_spacing.is_finite() {
            env.grid_spacing.clamp(0.1, 10.0)
        } else {
            1.0
        };
        let opacity = if env.grid_opacity.is_finite() {
            env.grid_opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        Self {
            color_opacity: [lin_rgb[0], lin_rgb[1], lin_rgb[2], opacity],
            params: [spacing, if env.show_grid { 1.0 } else { 0.0 }, 0.0, 0.0],
        }
    }
}

/// Renders the infinite procedural 3D ground grid and X/Z axis lines.
pub struct GridPass {
    pipeline: wgpu::RenderPipeline,
    camera_buffer: wgpu::Buffer,
    grid_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl GridPass {
    pub fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        sample_count: u32,
    ) -> Self {
        let grid_src = shaders::grid_wgsl();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-grid-shader"),
            source: wgpu::ShaderSource::Wgsl(grid_src.into()),
        });

        let initial = CameraUniform {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 5.0, 5.0, 1.0],
            light_dir: [0.55, 0.82, 0.45, 0.0],
            section_plane: [0.0, 0.0, 0.0, 0.0],
        };
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-camera-uniform"),
            contents: bytemuck::bytes_of(&initial),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let grid_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-grid-settings-uniform"),
            contents: bytemuck::bytes_of(&GridUniform::default()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-grid-bgl"),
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

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-grid-bg"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: grid_buffer.as_entire_binding(),
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-grid-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-grid-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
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
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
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

        Self {
            pipeline,
            camera_buffer,
            grid_buffer,
            bind_group,
        }
    }

    pub fn update_camera(&self, queue: &wgpu::Queue, uniform: &CameraUniform) {
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(uniform));
    }

    pub fn update_settings(&self, queue: &wgpu::Queue, env: &EnvironmentSettings) {
        let uniform = GridUniform::from_env(env);
        queue.write_buffer(&self.grid_buffer, 0, bytemuck::bytes_of(&uniform));
    }

    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
