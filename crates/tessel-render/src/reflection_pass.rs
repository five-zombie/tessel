//! Sky/Environment HDR Cubemap Reflection Probe & Real-Time Planar Reflection Pass (`C2d`).

use std::cell::Cell;

use bytemuck::{Pod, Zeroable};
use tessel_core::{CullingFrameResult, EnvironmentSettings, ViewportShadingMode};
use wgpu::util::DeviceExt;

use crate::mesh_pass::MeshPass;
use crate::vertex::{finite_or, srgb_rgb_to_linear};
use crate::viewport::{DEPTH_FORMAT, HDR_VIEWPORT_FORMAT};

const REFLECTION_CUBE_WGSL: &str = include_str!("../../../assets/shaders/reflection_cube.wgsl");

/// Cubemap face resolution (64×64×6 with 5 prefiltered roughness mip levels).
pub const REFLECTION_CUBE_SIZE: u32 = 64;
/// Number of prefiltered roughness mip levels in the reflection probe cubemap (`64 -> 4`).
pub const REFLECTION_CUBE_MIPS: u32 = 5;
const CUBE_FACES: u32 = 6;

/// GPU uniform for rendering one face × mip slice of the reflection probe cubemap (64 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct ReflectionCubeUniform {
    /// `[sky_horizon_r, sky_horizon_g, sky_horizon_b, sky_sun_glow]` (linear)
    pub sky_horizon: [f32; 4],
    /// `[sky_zenith_r, sky_zenith_g, sky_zenith_b, roughness]` (linear)
    pub sky_zenith_rough: [f32; 4],
    /// `[hemi_ground_r, hemi_ground_g, hemi_ground_b, face_index (0..5)]` (linear)
    pub ground_face: [f32; 4],
    /// `[sun_dir_x, sun_dir_y, sun_dir_z, 0.0]`
    pub sun_dir: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ReflectionCubeUniform>() == 64);

/// Builds the 4×4 reflection matrix across the horizontal world plane `y = plane_height`.
#[inline]
pub fn compute_planar_reflection_matrix(plane_height: f32) -> glam::Mat4 {
    let h = finite_or(plane_height, 0.0).clamp(-1000.0, 1000.0);
    glam::Mat4::from_cols(
        glam::Vec4::new(1.0, 0.0, 0.0, 0.0),
        glam::Vec4::new(0.0, -1.0, 0.0, 0.0),
        glam::Vec4::new(0.0, 0.0, 1.0, 0.0),
        glam::Vec4::new(0.0, 2.0 * h, 0.0, 1.0),
    )
}

fn hash_cubemap_env(env: &EnvironmentSettings, light_dir: glam::Vec3) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut mix_f32 = |v: f32| {
        for b in finite_or(v, 0.0).to_bits().to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x1000_0000_01b3);
        }
    };
    for v in [
        env.sky_horizon_color[0],
        env.sky_horizon_color[1],
        env.sky_horizon_color[2],
        env.sky_zenith_color[0],
        env.sky_zenith_color[1],
        env.sky_zenith_color[2],
        env.sky_sun_glow,
        env.hemisphere_ground_color[0],
        env.hemisphere_ground_color[1],
        env.hemisphere_ground_color[2],
        light_dir.x,
        light_dir.y,
        light_dir.z,
    ] {
        mix_f32(v);
    }
    h
}

struct PlanarTargets {
    _color_tex: wgpu::Texture,
    color_view: wgpu::TextureView,
    _depth_tex: wgpu::Texture,
    depth_view: wgpu::TextureView,
}

fn create_planar_targets(device: &wgpu::Device, viewport_size: (u32, u32)) -> PlanarTargets {
    let w = (viewport_size.0 / 2).max(1);
    let h = (viewport_size.1 / 2).max(1);
    let extent = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-planar-reflection-hdr"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_VIEWPORT_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-planar-reflection-depth"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
    PlanarTargets {
        _color_tex: color_tex,
        color_view,
        _depth_tex: depth_tex,
        depth_view,
    }
}

struct CubeSlice {
    face: u32,
    mip: u32,
    target_view: wgpu::TextureView,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

/// Manages both the prefiltered HDR Sky/Environment Cubemap Reflection Probe and the half-res
/// real-time Planar Reflection render pass (`C2d`).
pub struct ReflectionPass {
    _cubemap_tex: wgpu::Texture,
    cubemap_view: wgpu::TextureView,
    cube_pipeline: wgpu::RenderPipeline,
    cube_slices: Vec<CubeSlice>,
    cached_cube_hash: Cell<Option<u64>>,
    cubemap_bake_count: Cell<u64>,
    planar_targets: PlanarTargets,
    dummy_planar_tex: wgpu::Texture,
    dummy_planar_view: wgpu::TextureView,
    dummy_initialized: Cell<bool>,
    planar_render_count: Cell<u64>,
}

impl ReflectionPass {
    pub fn new(device: &wgpu::Device, viewport_size: (u32, u32)) -> Self {
        let cubemap_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-env-reflection-cubemap"),
            size: wgpu::Extent3d {
                width: REFLECTION_CUBE_SIZE,
                height: REFLECTION_CUBE_SIZE,
                depth_or_array_layers: CUBE_FACES,
            },
            mip_level_count: REFLECTION_CUBE_MIPS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_VIEWPORT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let cubemap_view = cubemap_tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some("tessel-env-reflection-cubemap-view"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            base_mip_level: 0,
            mip_level_count: Some(REFLECTION_CUBE_MIPS),
            base_array_layer: 0,
            array_layer_count: Some(CUBE_FACES),
            ..Default::default()
        });

        let cube_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-reflection-cube-shader"),
            source: wgpu::ShaderSource::Wgsl(REFLECTION_CUBE_WGSL.into()),
        });
        let cube_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-reflection-cube-bgl"),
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
        let cube_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-reflection-cube-layout"),
            bind_group_layouts: &[&cube_bgl],
            push_constant_ranges: &[],
        });
        let cube_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("tessel-reflection-cube-pipeline"),
            layout: Some(&cube_layout),
            vertex: wgpu::VertexState {
                module: &cube_shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &cube_shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: HDR_VIEWPORT_FORMAT,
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

        let zero_uniform = ReflectionCubeUniform::zeroed();
        let mut cube_slices = Vec::with_capacity((CUBE_FACES * REFLECTION_CUBE_MIPS) as usize);
        for mip in 0..REFLECTION_CUBE_MIPS {
            for face in 0..CUBE_FACES {
                let target_view = cubemap_tex.create_view(&wgpu::TextureViewDescriptor {
                    label: Some(&format!("tessel-cube-f{face}-m{mip}")),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    base_array_layer: face,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(&format!("tessel-cube-u-f{face}-m{mip}")),
                    contents: bytemuck::bytes_of(&zero_uniform),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
                let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(&format!("tessel-cube-bg-f{face}-m{mip}")),
                    layout: &cube_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buffer.as_entire_binding(),
                    }],
                });
                cube_slices.push(CubeSlice {
                    face,
                    mip,
                    target_view,
                    uniform_buffer,
                    bind_group,
                });
            }
        }

        let planar_targets = create_planar_targets(device, viewport_size);
        let dummy_planar_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tessel-planar-reflection-dummy-1x1"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_VIEWPORT_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let dummy_planar_view =
            dummy_planar_tex.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            _cubemap_tex: cubemap_tex,
            cubemap_view,
            cube_pipeline,
            cube_slices,
            cached_cube_hash: Cell::new(None),
            cubemap_bake_count: Cell::new(0),
            planar_targets,
            dummy_planar_tex,
            dummy_planar_view,
            dummy_initialized: Cell::new(false),
            planar_render_count: Cell::new(0),
        }
    }

    /// Reallocates half-resolution planar reflection targets on viewport resize.
    pub fn resize(&mut self, device: &wgpu::Device, viewport_size: (u32, u32)) {
        self.planar_targets = create_planar_targets(device, viewport_size);
    }

    /// Returns the `TextureViewDimension::Cube` view of the prefiltered HDR environment probe.
    pub fn cubemap_view(&self) -> &wgpu::TextureView {
        &self.cubemap_view
    }

    /// Returns the half-resolution `Rgba16Float` planar reflection color texture view.
    pub fn planar_view(&self) -> &wgpu::TextureView {
        &self.planar_targets.color_view
    }

    /// Returns the 1×1 transparent dummy view bound during the planar reflection pass to prevent read/write hazards.
    pub fn dummy_planar_view(&self) -> &wgpu::TextureView {
        &self.dummy_planar_view
    }

    /// Number of cubemap prefilter bakes executed (cached across unchanged environment/sun states).
    pub fn cubemap_bake_count(&self) -> u64 {
        self.cubemap_bake_count.get()
    }

    /// Number of real-time planar reflection passes executed.
    pub fn planar_render_count(&self) -> u64 {
        self.planar_render_count.get()
    }

    fn ensure_dummy_initialized(&self, queue: &wgpu::Queue) {
        if self.dummy_initialized.get() {
            return;
        }
        // 1x1 Rgba16Float transparent black (8 zero bytes)
        let zeros = [0u8; 8];
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.dummy_planar_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &zeros,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        self.dummy_initialized.set(true);
    }

    /// Re-bakes the 64×64×6×5 mip HDR reflection probe cubemap only when environment sky or sun direction changes.
    pub fn update_cubemap_if_needed(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        env: &EnvironmentSettings,
        light_dir: glam::Vec3,
    ) {
        self.ensure_dummy_initialized(queue);
        let dir = light_dir.normalize_or_zero();
        let sun = if dir.length_squared() > 1e-6 {
            dir
        } else {
            glam::Vec3::new(0.55, 0.82, 0.45).normalize()
        };
        let key = hash_cubemap_env(env, sun);
        if self.cached_cube_hash.get() == Some(key) {
            return;
        }
        self.cached_cube_hash.set(Some(key));
        self.cubemap_bake_count
            .set(self.cubemap_bake_count.get().saturating_add(1));

        let sky_hor = srgb_rgb_to_linear(env.sky_horizon_color, [0.05, 0.08, 0.13]);
        let sky_zen = srgb_rgb_to_linear(env.sky_zenith_color, [0.45, 0.60, 0.85]);
        let ground = srgb_rgb_to_linear(env.hemisphere_ground_color, [0.54, 0.49, 0.45]);
        let sun_glow = finite_or(env.sky_sun_glow, 0.35).clamp(0.0, 2.0);
        let max_mip = (REFLECTION_CUBE_MIPS.saturating_sub(1)).max(1) as f32;

        for slice in &self.cube_slices {
            let roughness = slice.mip as f32 / max_mip;
            let uniform = ReflectionCubeUniform {
                sky_horizon: [sky_hor[0], sky_hor[1], sky_hor[2], sun_glow],
                sky_zenith_rough: [sky_zen[0], sky_zen[1], sky_zen[2], roughness],
                ground_face: [ground[0], ground[1], ground[2], slice.face as f32],
                sun_dir: [sun.x, sun.y, sun.z, 0.0],
            };
            queue.write_buffer(&slice.uniform_buffer, 0, bytemuck::bytes_of(&uniform));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-reflection-cube-bake-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &slice.target_view,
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
            pass.set_pipeline(&self.cube_pipeline);
            pass.set_bind_group(0, &slice.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Renders scene geometry above the configured horizontal reflection plane into the half-resolution
    /// planar reflection target (alpha=0 open sky falls back smoothly to the cubemap probe).
    pub fn render_planar(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        mesh_pass: &MeshPass,
        shading_mode: ViewportShadingMode,
        culling: Option<&CullingFrameResult>,
    ) {
        self.ensure_dummy_initialized(queue);
        self.planar_render_count
            .set(self.planar_render_count.get().saturating_add(1));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tessel-planar-reflection-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.planar_targets.color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.planar_targets.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        mesh_pass.draw_planar_reflection_culled(&mut pass, shading_mode, culling);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planar_reflection_matrix_mirrors_y_across_plane_height() {
        let m = compute_planar_reflection_matrix(1.5);
        let on_plane = m.transform_point3(glam::Vec3::new(3.0, 1.5, -2.0));
        assert!((on_plane - glam::Vec3::new(3.0, 1.5, -2.0)).length() < 1e-5);

        let above = m.transform_point3(glam::Vec3::new(3.0, 4.0, -2.0));
        assert!((above - glam::Vec3::new(3.0, -1.0, -2.0)).length() < 1e-5);
        assert!(m.determinant() < 0.0);
    }

    #[test]
    fn reflection_cube_uniform_layout_matches_wgsl_alignment() {
        assert_eq!(std::mem::size_of::<ReflectionCubeUniform>(), 64);
        assert_eq!(std::mem::size_of::<ReflectionCubeUniform>() % 16, 0);
    }
}
