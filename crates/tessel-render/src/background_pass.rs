use bytemuck::{Pod, Zeroable};
use tessel_core::{EnvironmentSettings, ViewportBackgroundMode};
use wgpu::util::DeviceExt;

use crate::vertex::{srgb_rgb_to_linear, CameraUniform};

const BACKGROUND_SHADER_WGSL: &str = include_str!("../../../assets/shaders/background.wgsl");

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct BackgroundUniform {
    inv_view_proj: [[f32; 4]; 4],
    camera_pos: [f32; 4],
    light_dir: [f32; 4],
    /// `[primary_r, primary_g, primary_b, mode_id]`
    primary_color: [f32; 4],
    /// `[secondary_r, secondary_g, secondary_b, sky_sun_glow]`
    secondary_color: [f32; 4],
    /// `[sky_horizon_r, sky_horizon_g, sky_horizon_b, viewport_width]`
    sky_horizon: [f32; 4],
    /// `[sky_zenith_r, sky_zenith_g, sky_zenith_b, viewport_height]`
    sky_zenith: [f32; 4],
}

/// Fullscreen triangle background pass supporting `Gradient`, `Checkerboard`, and procedural `Sky` (`B1`).
///
/// `ViewportBackgroundMode::Solid` uses the hardware `wgpu::LoadOp::Clear` fast path and skips this pass.
pub struct BackgroundPass {
    hdr_pipeline: wgpu::RenderPipeline,
    ldr_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

impl BackgroundPass {
    pub fn new(
        device: &wgpu::Device,
        hdr_format: wgpu::TextureFormat,
        ldr_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        sample_count: u32,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-background-shader"),
            source: wgpu::ShaderSource::Wgsl(BACKGROUND_SHADER_WGSL.into()),
        });

        let initial = BackgroundUniform {
            inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 5.0, 5.0, 1.0],
            light_dir: [0.55, 0.82, 0.45, 0.0],
            primary_color: [0.0431, 0.0549, 0.0784, 0.0],
            secondary_color: [0.09, 0.12, 0.18, 0.35],
            sky_horizon: [0.05, 0.08, 0.13, 1.0],
            sky_zenith: [0.45, 0.60, 0.85, 1.0],
        };
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-background-uniform"),
            contents: bytemuck::bytes_of(&initial),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-background-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-background-bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-background-pipeline-layout"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });

        let hdr_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-background-hdr-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: hdr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth_format,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: sample_count.max(1),
                ..Default::default()
            },
            multiview: None,
            cache: None,
        });

        let ldr_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-background-ldr-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: ldr_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        Self {
            hdr_pipeline,
            ldr_pipeline,
            uniform_buffer,
            bind_group,
        }
    }

    /// Updates background uniforms for 3D HDR rendering (`Gradient`, `Checkerboard`, or `Sky`).
    pub fn update_3d(
        &self,
        queue: &wgpu::Queue,
        camera: &CameraUniform,
        env: &EnvironmentSettings,
        viewport_size: (u32, u32),
    ) {
        let mode_id = match env.background_mode {
            ViewportBackgroundMode::Solid => 0.0,
            ViewportBackgroundMode::Gradient => 1.0,
            ViewportBackgroundMode::Checkerboard => 2.0,
            ViewportBackgroundMode::Sky => 3.0,
        };
        let primary = srgb_rgb_to_linear(env.background_color, [0.0431, 0.0549, 0.0784]);
        let secondary = srgb_rgb_to_linear(env.background_secondary_color, [0.09, 0.12, 0.18]);
        let horizon = srgb_rgb_to_linear(env.sky_horizon_color, [0.05, 0.08, 0.13]);
        let zenith = srgb_rgb_to_linear(env.sky_zenith_color, [0.45, 0.60, 0.85]);
        let sun_glow = if env.sky_sun_glow.is_finite() {
            env.sky_sun_glow.clamp(0.0, 2.0)
        } else {
            0.35
        };
        let uniform = BackgroundUniform {
            inv_view_proj: camera.inv_view_proj,
            camera_pos: camera.camera_pos,
            light_dir: camera.light_dir,
            primary_color: [primary[0], primary[1], primary[2], mode_id],
            secondary_color: [secondary[0], secondary[1], secondary[2], sun_glow],
            sky_horizon: [
                horizon[0],
                horizon[1],
                horizon[2],
                viewport_size.0.max(1) as f32,
            ],
            sky_zenith: [
                zenith[0],
                zenith[1],
                zenith[2],
                viewport_size.1.max(1) as f32,
            ],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// Updates background uniforms for 2D Pixel mode (`Gradient` or `Checkerboard`; `Sky` falls back to `Solid`).
    pub fn update_2d(
        &self,
        queue: &wgpu::Queue,
        env: &EnvironmentSettings,
        viewport_size: (u32, u32),
    ) {
        let mode_id = match env.background_mode {
            ViewportBackgroundMode::Gradient => 1.0,
            ViewportBackgroundMode::Checkerboard => 2.0,
            ViewportBackgroundMode::Solid | ViewportBackgroundMode::Sky => 0.0,
        };
        let primary = srgb_rgb_to_linear(env.background_color, [0.0431, 0.0549, 0.0784]);
        let secondary = srgb_rgb_to_linear(env.background_secondary_color, [0.09, 0.12, 0.18]);
        let uniform = BackgroundUniform {
            inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 0.0, 1.0, 1.0],
            light_dir: [0.0, 1.0, 0.0, 0.0],
            primary_color: [primary[0], primary[1], primary[2], mode_id],
            secondary_color: [secondary[0], secondary[1], secondary[2], 0.0],
            sky_horizon: [0.0, 0.0, 0.0, viewport_size.0.max(1) as f32],
            sky_zenith: [0.0, 0.0, 0.0, viewport_size.1.max(1) as f32],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// Draws the fullscreen background triangle into an active 3D HDR render pass.
    pub fn draw_hdr<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_pipeline(&self.hdr_pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Draws the fullscreen background triangle into an active 2D Pixel LDR render pass.
    pub fn draw_ldr<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>) {
        pass.set_pipeline(&self.ldr_pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
