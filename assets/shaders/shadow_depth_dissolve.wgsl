// Composed by `tessel-render::shaders::shadow_depth_dissolve_wgsl` with:
// `common/shadow_map_uniform.wgsl`, `common/material_uniform.wgsl`,
// `common/wrap_sss_and_dissolve.wgsl`, `common/model_transform.wgsl`.
//
// Directional shadow depth pass with alpha-mask cutout & 3D procedural noise dissolve (`AR3.2`),
// ensuring dissolving and foliage-cutout meshes cast accurate perforated shadows.

@group(0) @binding(0)
var<uniform> shadow_map: ShadowMapUniform;

@group(1) @binding(0)
var<storage, read> model_matrices: array<GpuModelMatrix>;

@group(2) @binding(1)
var palette_tex: texture_2d<f32>;

@group(2) @binding(2)
var palette_sampler: sampler;

@group(2) @binding(3)
var<uniform> material: MaterialUniform;

@group(2) @binding(8)
var palette_mat_tex: texture_2d<f32>;

@group(2) @binding(11)
var palette_lut_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(4) palette_uv: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) palette_uv: vec2<f32>,
};

@vertex
fn vs_main(in: VertexIn, inst: InstanceIn) -> VertexOut {
    let base_model = model_matrices[inst.model_index].model;
    let world_mat = compose_instance_world_matrix(base_model, inst);
    let world_pos = (world_mat * vec4<f32>(in.position, 1.0)).xyz;
    var out: VertexOut;
    out.clip_pos = shadow_map.light_view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.palette_uv = in.palette_uv;
    return out;
}

@fragment
fn fs_main(in: VertexOut) {
    let alpha_cutoff = material.pbr.w;
    if (alpha_cutoff > 0.0) {
        let sampled_alpha = textureSampleLevel(palette_tex, palette_sampler, in.palette_uv, 0.0).a;
        if (sampled_alpha < alpha_cutoff) {
            discard;
        }
    }

    let use_lut = material.hdr_flags.y > 0.5;
    let lut1 = textureSampleLevel(palette_mat_tex, palette_lut_sampler, vec2<f32>(in.palette_uv.x, 0.375), 0.0);
    let lut2 = textureSampleLevel(palette_mat_tex, palette_lut_sampler, vec2<f32>(in.palette_uv.x, 0.625), 0.0);
    let use_c2b_lut = use_lut && material.dissolve_params.w < 0.5;
    let dissolve_noise_scale = clamp(select(material.dissolve_params.y, lut2.a, use_c2b_lut), 0.5, 64.0);
    let dissolve_threshold = clamp(select(material.dissolve_params.z, lut1.a, use_c2b_lut), 0.0, 1.0);

    if (dissolve_threshold > 1e-4) {
        let noise_val = fbm_dissolve_noise(in.world_pos, dissolve_noise_scale);
        if (dissolve_threshold >= 0.9999 || noise_val < dissolve_threshold) {
            discard;
        }
    }
}
