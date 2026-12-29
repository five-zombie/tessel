use std::cell::Cell;

use wgpu::util::DeviceExt;

use crate::arena::{GpuTransformPool, GroupArenaPool, IndirectDrawPool};
use crate::human_clay::{build_unit_human_clay_mesh, HUMAN_CLAY_PART_COUNT};
use crate::shaders;
use crate::vertex::{
    CameraUniform, ClayUniform, GpuModelMatrix, InstanceRaw, MaterialUniform, SceneLightsUniform,
    ShadowMapUniform, StructuralVertex, StudioVertex3D,
};
use crate::voxel_character::{build_unit_voxel_character_mesh, VOXEL_CHAR_PART_COUNT};

use super::{MeshPass, SHADOW_MAP_SIZE};

pub(super) struct MeshPassInitArgs<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) color_format: wgpu::TextureFormat,
    pub(super) depth_format: wgpu::TextureFormat,
    pub(super) sample_count: u32,
    pub(super) opaque_copy_view: &'a wgpu::TextureView,
    pub(super) env_cubemap_view: &'a wgpu::TextureView,
    pub(super) planar_refl_view: &'a wgpu::TextureView,
    pub(super) dummy_planar_view: &'a wgpu::TextureView,
}

pub(super) struct ShadowSampleBindGroupArgs<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) layout: &'a wgpu::BindGroupLayout,
    pub(super) label: &'a str,
    pub(super) shadow_uniform_buffer: &'a wgpu::Buffer,
    pub(super) shadow_depth_view: &'a wgpu::TextureView,
    pub(super) shadow_sampler: &'a wgpu::Sampler,
    pub(super) scene_lights_buffer: &'a wgpu::Buffer,
    pub(super) env_cubemap_view: &'a wgpu::TextureView,
    pub(super) planar_refl_view: &'a wgpu::TextureView,
    pub(super) reflection_sampler: &'a wgpu::Sampler,
    pub(super) ssao_ao_view: &'a wgpu::TextureView,
}

struct DefaultSurfaceResources {
    camera_buffer: wgpu::Buffer,
    default_material_buffer: wgpu::Buffer,
    palette_texture: wgpu::Texture,
    palette_view: wgpu::TextureView,
    palette_mat_texture: wgpu::Texture,
    palette_mat_view: wgpu::TextureView,
    default_normal_texture: wgpu::Texture,
    default_normal_view: wgpu::TextureView,
    default_white_texture: wgpu::Texture,
    default_white_view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    aniso_sampler: wgpu::Sampler,
    aniso_repeat_sampler: wgpu::Sampler,
    reflection_sampler: wgpu::Sampler,
    bgl: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
}

struct ShadowResources {
    depth_texture: wgpu::Texture,
    depth_array_view: wgpu::TextureView,
    depth_c0_view: wgpu::TextureView,
    depth_c1_view: wgpu::TextureView,
    sampler: wgpu::Sampler,
    depth_bgl: wgpu::BindGroupLayout,
    sample_bgl: wgpu::BindGroupLayout,
    uniform_buffer: wgpu::Buffer,
    c1_uniform_buffer: wgpu::Buffer,
    refl_uniform_buffer: wgpu::Buffer,
    scene_lights_buffer: wgpu::Buffer,
    depth_bg: wgpu::BindGroup,
    depth_c1_bg: wgpu::BindGroup,
    sample_bg: wgpu::BindGroup,
    sample_refl_pass_bg: wgpu::BindGroup,
}

struct MainPipelines {
    pipeline: wgpu::RenderPipeline,
    pipeline_double_sided: wgpu::RenderPipeline,
    pipeline_planar_reflection: wgpu::RenderPipeline,
    blend_pipeline: wgpu::RenderPipeline,
    outline_pipeline: wgpu::RenderPipeline,
}

struct ShadowPipelines {
    depth: wgpu::RenderPipeline,
    depth_double_sided: wgpu::RenderPipeline,
    dissolve: wgpu::RenderPipeline,
    dissolve_double_sided: wgpu::RenderPipeline,
}

struct GlassResources {
    opaque_bgl: wgpu::BindGroupLayout,
    opaque_sampler: wgpu::Sampler,
    default_depth_texture: wgpu::Texture,
    default_depth_view: wgpu::TextureView,
    opaque_bg: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
}

struct ClayAndProxyResources {
    clay_pipeline: wgpu::RenderPipeline,
    clay_pipeline_double_sided: wgpu::RenderPipeline,
    clay_uniform_buffer: wgpu::Buffer,
    clay_bg: wgpu::BindGroup,
    human_clay_vb: wgpu::Buffer,
    human_clay_ib: wgpu::Buffer,
    human_clay_part_ranges: [std::ops::Range<u32>; HUMAN_CLAY_PART_COUNT],
    human_clay_instance_buffer: wgpu::Buffer,
    human_clay_model_buffer: wgpu::Buffer,
    human_clay_model_bg: wgpu::BindGroup,
    voxel_char_vb: wgpu::Buffer,
    voxel_char_ib: wgpu::Buffer,
    voxel_char_part_ranges: [std::ops::Range<u32>; VOXEL_CHAR_PART_COUNT],
    voxel_char_instance_buffer: wgpu::Buffer,
}

pub(super) fn build_mesh_pass(args: MeshPassInitArgs<'_>) -> MeshPass {
    let device = args.device;
    let surfaces = create_default_surface_resources(device);
    let shadow_res = create_shadow_resources(
        device,
        args.env_cubemap_view,
        args.planar_refl_view,
        args.dummy_planar_view,
        &surfaces.reflection_sampler,
        &surfaces.default_white_view,
    );
    let transform_pool = GpuTransformPool::new(device);

    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("tessel-mesh-pipeline-layout"),
        bind_group_layouts: &[
            &surfaces.bgl,
            &shadow_res.sample_bgl,
            transform_pool.model_bgl(),
        ],
        push_constant_ranges: &[],
    });

    let main_pipelines = create_main_pipelines(
        device,
        &pipeline_layout,
        args.color_format,
        args.depth_format,
        args.sample_count,
    );
    let shadow_pipelines = create_shadow_pipelines(
        device,
        &shadow_res.depth_bgl,
        &surfaces.bgl,
        &transform_pool,
    );
    let glass = create_glass_resources(GlassInitArgs {
        device,
        mesh_bgl: &surfaces.bgl,
        shadow_sample_bgl: &shadow_res.sample_bgl,
        model_bgl: transform_pool.model_bgl(),
        opaque_copy_view: args.opaque_copy_view,
        color_format: args.color_format,
        depth_format: args.depth_format,
        sample_count: args.sample_count,
    });
    let clay = create_clay_and_proxy_resources(
        device,
        &surfaces.camera_buffer,
        transform_pool.model_bgl(),
        args.color_format,
        args.depth_format,
        args.sample_count,
    );

    MeshPass {
        pipeline: main_pipelines.pipeline,
        pipeline_double_sided: main_pipelines.pipeline_double_sided,
        pipeline_planar_reflection: main_pipelines.pipeline_planar_reflection,
        blend_pipeline: main_pipelines.blend_pipeline,
        glass_pipeline: glass.pipeline,
        outline_pipeline: main_pipelines.outline_pipeline,
        shadow_depth_pipeline: shadow_pipelines.depth,
        shadow_depth_pipeline_double_sided: shadow_pipelines.depth_double_sided,
        shadow_depth_dissolve_pipeline: shadow_pipelines.dissolve,
        shadow_depth_dissolve_pipeline_double_sided: shadow_pipelines.dissolve_double_sided,
        clay_pipeline: clay.clay_pipeline,
        clay_pipeline_double_sided: clay.clay_pipeline_double_sided,
        bgl: surfaces.bgl,
        glass_opaque_bgl: glass.opaque_bgl,
        glass_opaque_sampler: glass.opaque_sampler,
        _default_glass_depth_texture: glass.default_depth_texture,
        default_glass_depth_view: glass.default_depth_view,
        glass_opaque_bg: glass.opaque_bg,
        camera_buffer: surfaces.camera_buffer,
        clay_uniform_buffer: clay.clay_uniform_buffer,
        clay_bg: clay.clay_bg,
        _default_material_buffer: surfaces.default_material_buffer,
        palette_texture: surfaces.palette_texture,
        palette_view: surfaces.palette_view,
        palette_mat_texture: surfaces.palette_mat_texture,
        palette_mat_view: surfaces.palette_mat_view,
        _default_normal_texture: surfaces.default_normal_texture,
        default_normal_view: surfaces.default_normal_view,
        _default_white_texture: surfaces.default_white_texture,
        default_white_view: surfaces.default_white_view,
        sampler: surfaces.sampler,
        aniso_sampler: surfaces.aniso_sampler,
        aniso_repeat_sampler: surfaces.aniso_repeat_sampler,
        reflection_sampler: surfaces.reflection_sampler,
        bind_group: surfaces.bind_group,
        _shadow_depth_texture: shadow_res.depth_texture,
        shadow_depth_array_view: shadow_res.depth_array_view,
        shadow_depth_c0_view: shadow_res.depth_c0_view,
        shadow_depth_c1_view: shadow_res.depth_c1_view,
        shadow_sampler: shadow_res.sampler,
        shadow_sample_bgl: shadow_res.sample_bgl,
        shadow_uniform_buffer: shadow_res.uniform_buffer,
        shadow_c1_uniform_buffer: shadow_res.c1_uniform_buffer,
        refl_shadow_uniform_buffer: shadow_res.refl_uniform_buffer,
        scene_lights_buffer: shadow_res.scene_lights_buffer,
        shadow_depth_bg: shadow_res.depth_bg,
        shadow_depth_c1_bg: shadow_res.depth_c1_bg,
        shadow_sample_bg: shadow_res.sample_bg,
        shadow_sample_refl_pass_bg: shadow_res.sample_refl_pass_bg,
        transform_pool,
        human_clay_vb: clay.human_clay_vb,
        human_clay_ib: clay.human_clay_ib,
        human_clay_part_ranges: clay.human_clay_part_ranges,
        human_clay_instance_buffer: clay.human_clay_instance_buffer,
        _human_clay_model_buffer: clay.human_clay_model_buffer,
        human_clay_model_bg: clay.human_clay_model_bg,
        voxel_char_vb: clay.voxel_char_vb,
        voxel_char_ib: clay.voxel_char_ib,
        voxel_char_part_ranges: clay.voxel_char_part_ranges,
        voxel_char_instance_buffer: clay.voxel_char_instance_buffer,
        group_arenas: GroupArenaPool::new(),
        indirect_pool: IndirectDrawPool::new(device),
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

fn create_2d_texture(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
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
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

fn create_default_surface_resources(device: &wgpu::Device) -> DefaultSurfaceResources {
    let initial_cam = CameraUniform {
        view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
        inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
        camera_pos: [0.0, 5.0, 5.0, 1.0],
        light_dir: [0.55, 0.82, 0.45, 0.0],
        section_plane: [0.0, 0.0, 0.0, 0.0],
    };
    let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-mesh-camera-uniform"),
        contents: bytemuck::bytes_of(&initial_cam),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let (palette_texture, palette_view) = create_2d_texture(
        device,
        "tessel-palette-256x1",
        256,
        1,
        wgpu::TextureFormat::Rgba8UnormSrgb,
    );
    let (palette_mat_texture, palette_mat_view) = create_2d_texture(
        device,
        "tessel-palette-mat-lut-256x4",
        256,
        4,
        wgpu::TextureFormat::Rgba16Float,
    );
    let (default_normal_texture, default_normal_view) = create_2d_texture(
        device,
        "tessel-default-flat-normal-1x1",
        1,
        1,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let (default_white_texture, default_white_view) = create_2d_texture(
        device,
        "tessel-default-white-1x1",
        1,
        1,
        wgpu::TextureFormat::Rgba8Unorm,
    );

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

    let default_material_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-default-material-uniform"),
        contents: bytemuck::bytes_of(&MaterialUniform::default()),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });

    let bgl = create_mesh_bgl(device);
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

    DefaultSurfaceResources {
        camera_buffer,
        default_material_buffer,
        palette_texture,
        palette_view,
        palette_mat_texture,
        palette_mat_view,
        default_normal_texture,
        default_normal_view,
        default_white_texture,
        default_white_view,
        sampler,
        aniso_sampler,
        aniso_repeat_sampler,
        reflection_sampler,
        bgl,
        bind_group,
    }
}

fn tex_2d_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn create_mesh_bgl(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tessel-mesh-bgl"),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
            tex_2d_entry(1, true),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            uniform_entry(3, wgpu::ShaderStages::VERTEX_FRAGMENT),
            tex_2d_entry(4, true),
            tex_2d_entry(5, true),
            tex_2d_entry(6, true),
            tex_2d_entry(7, true),
            tex_2d_entry(8, false),
            tex_2d_entry(9, true),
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
            tex_2d_entry(12, true),
        ],
    })
}

fn create_shadow_resources(
    device: &wgpu::Device,
    env_cubemap_view: &wgpu::TextureView,
    planar_refl_view: &wgpu::TextureView,
    dummy_planar_view: &wgpu::TextureView,
    reflection_sampler: &wgpu::Sampler,
    default_white_view: &wgpu::TextureView,
) -> ShadowResources {
    let depth_texture = device.create_texture(&wgpu::TextureDescriptor {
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
    let depth_array_view = depth_texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("tessel-dir-shadow-depth-array-view"),
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        base_array_layer: 0,
        array_layer_count: Some(2),
        ..Default::default()
    });
    let depth_c0_view = depth_texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("tessel-dir-shadow-depth-c0-view"),
        dimension: Some(wgpu::TextureViewDimension::D2),
        base_array_layer: 0,
        array_layer_count: Some(1),
        ..Default::default()
    });
    let depth_c1_view = depth_texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("tessel-dir-shadow-depth-c1-view"),
        dimension: Some(wgpu::TextureViewDimension::D2),
        base_array_layer: 1,
        array_layer_count: Some(1),
        ..Default::default()
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("tessel-dir-shadow-cmp-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        compare: Some(wgpu::CompareFunction::LessEqual),
        ..Default::default()
    });
    let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-dir-shadow-uniform"),
        contents: bytemuck::bytes_of(&ShadowMapUniform::default()),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let c1_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-dir-shadow-c1-uniform"),
        contents: bytemuck::bytes_of(&ShadowMapUniform::default()),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let refl_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-planar-refl-shadow-uniform"),
        contents: bytemuck::bytes_of(&ShadowMapUniform::default()),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let scene_lights_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-scene-lights-uniform"),
        contents: bytemuck::bytes_of(&SceneLightsUniform::default()),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });

    let depth_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tessel-shadow-depth-bgl"),
        entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX)],
    });
    let depth_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-shadow-depth-bg"),
        layout: &depth_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform_buffer.as_entire_binding(),
        }],
    });
    let depth_c1_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-shadow-depth-c1-bg"),
        layout: &depth_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: c1_uniform_buffer.as_entire_binding(),
        }],
    });

    let sample_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tessel-shadow-sample-bgl"),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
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
            uniform_entry(3, wgpu::ShaderStages::FRAGMENT),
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
            tex_2d_entry(5, true),
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            tex_2d_entry(7, true),
        ],
    });
    let sample_bg = create_shadow_sample_bind_group(ShadowSampleBindGroupArgs {
        device,
        layout: &sample_bgl,
        label: "tessel-shadow-sample-bg",
        shadow_uniform_buffer: &uniform_buffer,
        shadow_depth_view: &depth_array_view,
        shadow_sampler: &sampler,
        scene_lights_buffer: &scene_lights_buffer,
        env_cubemap_view,
        planar_refl_view,
        reflection_sampler,
        ssao_ao_view: default_white_view,
    });
    let sample_refl_pass_bg = create_shadow_sample_bind_group(ShadowSampleBindGroupArgs {
        device,
        layout: &sample_bgl,
        label: "tessel-shadow-sample-refl-pass-bg",
        shadow_uniform_buffer: &refl_uniform_buffer,
        shadow_depth_view: &depth_array_view,
        shadow_sampler: &sampler,
        scene_lights_buffer: &scene_lights_buffer,
        env_cubemap_view,
        planar_refl_view: dummy_planar_view,
        reflection_sampler,
        ssao_ao_view: default_white_view,
    });

    ShadowResources {
        depth_texture,
        depth_array_view,
        depth_c0_view,
        depth_c1_view,
        sampler,
        depth_bgl,
        sample_bgl,
        uniform_buffer,
        c1_uniform_buffer,
        refl_uniform_buffer,
        scene_lights_buffer,
        depth_bg,
        depth_c1_bg,
        sample_bg,
        sample_refl_pass_bg,
    }
}

struct ColorPipelineConfig<'a> {
    label: &'a str,
    layout: &'a wgpu::PipelineLayout,
    shader: &'a wgpu::ShaderModule,
    buffers: &'a [wgpu::VertexBufferLayout<'a>],
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
    cull_mode: Option<wgpu::Face>,
    depth_write_enabled: bool,
    depth_compare: wgpu::CompareFunction,
    sample_count: u32,
}

fn create_color_pipeline(
    device: &wgpu::Device,
    cfg: ColorPipelineConfig<'_>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(cfg.label),
        layout: Some(cfg.layout),
        vertex: wgpu::VertexState {
            module: cfg.shader,
            entry_point: Some("vs_main"),
            buffers: cfg.buffers,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: cfg.shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: cfg.color_format,
                blend: Some(cfg.blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode: cfg.cull_mode,
            front_face: wgpu::FrontFace::Ccw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: cfg.depth_format,
            depth_write_enabled: cfg.depth_write_enabled,
            depth_compare: cfg.depth_compare,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: cfg.sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview: None,
        cache: None,
    })
}

fn create_main_pipelines(
    device: &wgpu::Device,
    pipeline_layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    sample_count: u32,
) -> MainPipelines {
    let mesh_shader_src = shaders::mesh_3d_wgsl();
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("tessel-mesh-3d-shader"),
        source: wgpu::ShaderSource::Wgsl(mesh_shader_src.into()),
    });
    let outline_shader_src = shaders::outline_hull_wgsl();
    let outline_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("tessel-outline-hull-shader"),
        source: wgpu::ShaderSource::Wgsl(outline_shader_src.into()),
    });
    let studio_vb_layouts = [
        StudioVertex3D::vertex_layout(),
        InstanceRaw::vertex_layout(),
    ];

    MainPipelines {
        pipeline: create_color_pipeline(
            device,
            ColorPipelineConfig {
                label: "tessel-mesh-3d-pipeline",
                layout: pipeline_layout,
                shader: &shader,
                buffers: &studio_vb_layouts,
                color_format,
                depth_format,
                blend: wgpu::BlendState::REPLACE,
                cull_mode: Some(wgpu::Face::Back),
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                sample_count,
            },
        ),
        pipeline_double_sided: create_color_pipeline(
            device,
            ColorPipelineConfig {
                label: "tessel-mesh-3d-double-sided-pipeline",
                layout: pipeline_layout,
                shader: &shader,
                buffers: &studio_vb_layouts,
                color_format,
                depth_format,
                blend: wgpu::BlendState::REPLACE,
                cull_mode: None,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                sample_count,
            },
        ),
        pipeline_planar_reflection: create_color_pipeline(
            device,
            ColorPipelineConfig {
                label: "tessel-mesh-3d-planar-reflection-pipeline",
                layout: pipeline_layout,
                shader: &shader,
                buffers: &studio_vb_layouts,
                color_format,
                depth_format,
                blend: wgpu::BlendState::REPLACE,
                cull_mode: None,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                sample_count: 1,
            },
        ),
        blend_pipeline: create_color_pipeline(
            device,
            ColorPipelineConfig {
                label: "tessel-mesh-3d-blend-pipeline",
                layout: pipeline_layout,
                shader: &shader,
                buffers: &studio_vb_layouts,
                color_format,
                depth_format,
                blend: wgpu::BlendState::ALPHA_BLENDING,
                cull_mode: None,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Less,
                sample_count,
            },
        ),
        outline_pipeline: create_color_pipeline(
            device,
            ColorPipelineConfig {
                label: "tessel-outline-hull-pipeline",
                layout: pipeline_layout,
                shader: &outline_shader,
                buffers: &studio_vb_layouts,
                color_format,
                depth_format,
                blend: wgpu::BlendState::REPLACE,
                cull_mode: Some(wgpu::Face::Front),
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                sample_count,
            },
        ),
    }
}

fn create_shadow_depth_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    buffers: &[wgpu::VertexBufferLayout<'_>],
    with_fragment: bool,
    cull_mode: Option<wgpu::Face>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: with_fragment.then(|| wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            targets: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            cull_mode,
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
    })
}

fn create_shadow_pipelines(
    device: &wgpu::Device,
    shadow_depth_bgl: &wgpu::BindGroupLayout,
    mesh_bgl: &wgpu::BindGroupLayout,
    transform_pool: &GpuTransformPool,
) -> ShadowPipelines {
    let shadow_shader_src = shaders::shadow_depth_wgsl();
    let shadow_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("tessel-shadow-depth-shader"),
        source: wgpu::ShaderSource::Wgsl(shadow_shader_src.into()),
    });
    let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("tessel-shadow-depth-pipeline-layout"),
        bind_group_layouts: &[shadow_depth_bgl, transform_pool.model_bgl()],
        push_constant_ranges: &[],
    });
    let dissolve_shader_src = shaders::shadow_depth_dissolve_wgsl();
    let dissolve_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("tessel-shadow-depth-dissolve-shader"),
        source: wgpu::ShaderSource::Wgsl(dissolve_shader_src.into()),
    });
    let dissolve_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("tessel-shadow-depth-dissolve-pipeline-layout"),
        bind_group_layouts: &[shadow_depth_bgl, transform_pool.model_bgl(), mesh_bgl],
        push_constant_ranges: &[],
    });
    let structural_vb_layouts = [
        StructuralVertex::vertex_layout(),
        InstanceRaw::vertex_layout(),
    ];
    let studio_vb_layouts = [
        StudioVertex3D::vertex_layout(),
        InstanceRaw::vertex_layout(),
    ];

    ShadowPipelines {
        depth: create_shadow_depth_pipeline(
            device,
            "tessel-shadow-depth-pipeline",
            &shadow_layout,
            &shadow_shader,
            &structural_vb_layouts,
            false,
            Some(wgpu::Face::Back),
        ),
        depth_double_sided: create_shadow_depth_pipeline(
            device,
            "tessel-shadow-depth-double-sided-pipeline",
            &shadow_layout,
            &shadow_shader,
            &structural_vb_layouts,
            false,
            None,
        ),
        dissolve: create_shadow_depth_pipeline(
            device,
            "tessel-shadow-depth-dissolve-pipeline",
            &dissolve_layout,
            &dissolve_shader,
            &studio_vb_layouts,
            true,
            Some(wgpu::Face::Back),
        ),
        dissolve_double_sided: create_shadow_depth_pipeline(
            device,
            "tessel-shadow-depth-dissolve-double-sided-pipeline",
            &dissolve_layout,
            &dissolve_shader,
            &studio_vb_layouts,
            true,
            None,
        ),
    }
}

struct GlassInitArgs<'a> {
    device: &'a wgpu::Device,
    mesh_bgl: &'a wgpu::BindGroupLayout,
    shadow_sample_bgl: &'a wgpu::BindGroupLayout,
    model_bgl: &'a wgpu::BindGroupLayout,
    opaque_copy_view: &'a wgpu::TextureView,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    sample_count: u32,
}

fn create_glass_resources(args: GlassInitArgs<'_>) -> GlassResources {
    let device = args.device;
    let opaque_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tessel-glass-opaque-bgl"),
        entries: &[
            tex_2d_entry(0, true),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            tex_2d_entry(2, false),
        ],
    });
    let opaque_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("tessel-glass-opaque-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let (default_depth_texture, default_depth_view) = create_2d_texture(
        device,
        "tessel-glass-default-depth-1x1",
        1,
        1,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let opaque_bg = create_glass_opaque_bind_group(
        device,
        &opaque_bgl,
        args.opaque_copy_view,
        &opaque_sampler,
        &default_depth_view,
    );

    let glass_shader_src = shaders::glass_3d_wgsl();
    let glass_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("tessel-glass-3d-shader"),
        source: wgpu::ShaderSource::Wgsl(glass_shader_src.into()),
    });
    let glass_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("tessel-glass-pipeline-layout"),
        bind_group_layouts: &[
            args.mesh_bgl,
            args.shadow_sample_bgl,
            args.model_bgl,
            &opaque_bgl,
        ],
        push_constant_ranges: &[],
    });
    let studio_vb_layouts = [
        StudioVertex3D::vertex_layout(),
        InstanceRaw::vertex_layout(),
    ];
    let pipeline = create_color_pipeline(
        device,
        ColorPipelineConfig {
            label: "tessel-glass-3d-pipeline",
            layout: &glass_layout,
            shader: &glass_shader,
            buffers: &studio_vb_layouts,
            color_format: args.color_format,
            depth_format: args.depth_format,
            blend: wgpu::BlendState::ALPHA_BLENDING,
            cull_mode: None,
            depth_write_enabled: false,
            depth_compare: wgpu::CompareFunction::Less,
            sample_count: args.sample_count,
        },
    );

    GlassResources {
        opaque_bgl,
        opaque_sampler,
        default_depth_texture,
        default_depth_view,
        opaque_bg,
        pipeline,
    }
}

fn create_clay_and_proxy_resources(
    device: &wgpu::Device,
    camera_buffer: &wgpu::Buffer,
    model_bgl: &wgpu::BindGroupLayout,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    sample_count: u32,
) -> ClayAndProxyResources {
    let clay_uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-structural-clay-uniform"),
        contents: bytemuck::bytes_of(&ClayUniform::default()),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let clay_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("tessel-structural-clay-bgl"),
        entries: &[
            uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
            uniform_entry(1, wgpu::ShaderStages::FRAGMENT),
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
    let clay_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("tessel-structural-clay-pipeline-layout"),
        bind_group_layouts: &[&clay_bgl, model_bgl],
        push_constant_ranges: &[],
    });
    let structural_vb_layouts = [
        StructuralVertex::vertex_layout(),
        InstanceRaw::vertex_layout(),
    ];
    let clay_pipeline = create_color_pipeline(
        device,
        ColorPipelineConfig {
            label: "tessel-structural-clay-pipeline",
            layout: &clay_layout,
            shader: &clay_shader,
            buffers: &structural_vb_layouts,
            color_format,
            depth_format,
            blend: wgpu::BlendState::REPLACE,
            cull_mode: Some(wgpu::Face::Back),
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            sample_count,
        },
    );
    let clay_pipeline_double_sided = create_color_pipeline(
        device,
        ColorPipelineConfig {
            label: "tessel-structural-clay-double-sided-pipeline",
            layout: &clay_layout,
            shader: &clay_shader,
            buffers: &structural_vb_layouts,
            color_format,
            depth_format,
            blend: wgpu::BlendState::REPLACE,
            cull_mode: None,
            depth_write_enabled: true,
            depth_compare: wgpu::CompareFunction::Less,
            sample_count,
        },
    );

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
    let default_clay_instances = [InstanceRaw::default(); HUMAN_CLAY_PART_COUNT];
    let human_clay_instance_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-human-clay-instance-vb"),
        contents: bytemuck::cast_slice(&default_clay_instances),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
    });
    let human_clay_model_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-human-clay-model-ssbo"),
        contents: bytemuck::bytes_of(&GpuModelMatrix::default()),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let human_clay_model_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-human-clay-model-bg"),
        layout: model_bgl,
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
    let default_voxel_char_instances = [InstanceRaw::default(); VOXEL_CHAR_PART_COUNT];
    let voxel_char_instance_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("tessel-voxel-char-instance-vb"),
        contents: bytemuck::cast_slice(&default_voxel_char_instances),
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
    });

    ClayAndProxyResources {
        clay_pipeline,
        clay_pipeline_double_sided,
        clay_uniform_buffer,
        clay_bg,
        human_clay_vb,
        human_clay_ib,
        human_clay_part_ranges: human_clay_mesh.part_ranges,
        human_clay_instance_buffer,
        human_clay_model_buffer,
        human_clay_model_bg,
        voxel_char_vb,
        voxel_char_ib,
        voxel_char_part_ranges: voxel_char_mesh.part_ranges,
        voxel_char_instance_buffer,
    }
}

pub(super) fn create_shadow_sample_bind_group(
    args: ShadowSampleBindGroupArgs<'_>,
) -> wgpu::BindGroup {
    args.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(args.label),
        layout: args.layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: args.shadow_uniform_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(args.shadow_depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(args.shadow_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: args.scene_lights_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(args.env_cubemap_view),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(args.planar_refl_view),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(args.reflection_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(args.ssao_ao_view),
            },
        ],
    })
}

pub(super) fn create_glass_opaque_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    opaque_copy_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    opaque_depth_view: &wgpu::TextureView,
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
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(opaque_depth_view),
            },
        ],
    })
}
