// Composed by `tessel-render::shaders::ssao_gbuffer_cutout_wgsl` with:
// `common/material_uniform.wgsl`, `common/wrap_sss_and_dissolve.wgsl`, `common/model_transform.wgsl`.
//
// Alpha-mask cutout & dissolve-aware Depth + View-Space Normal prepass for SSAO, DoF, and Decals
// (`AR3.2`), preventing transparent foliage cards from projecting rectangular box AO shadows.

struct SsaoGbufferUniform {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> gbuffer: SsaoGbufferUniform;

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
    @location(1) normal_ao: vec4<f32>,
    @location(4) palette_uv: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) view_normal: vec3<f32>,
    @location(1) det_negative: f32,
    @location(2) world_pos: vec3<f32>,
    @location(3) palette_uv: vec2<f32>,
};

@vertex
fn vs_main(in: VertexIn, inst: InstanceIn) -> VertexOut {
    let base_model = model_matrices[inst.model_index].model;
    let world_mat = compose_instance_world_matrix(base_model, inst);
    let world_pos = (world_mat * vec4<f32>(in.position, 1.0)).xyz;
    let world_n = transform_world_normal(world_mat, in.normal_ao.xyz);
    let view_n = (gbuffer.view * vec4<f32>(world_n, 0.0)).xyz;

    var out: VertexOut;
    out.clip_pos = gbuffer.view_proj * vec4<f32>(world_pos, 1.0);
    out.view_normal = view_n;
    out.det_negative = world_matrix_det_negative(world_mat);
    out.world_pos = world_pos;
    out.palette_uv = in.palette_uv;
    return out;
}

struct GbufferOut {
    @location(0) normal: vec4<f32>,
    @location(1) depth: vec4<f32>,
};

fn encode_depth_rgba8(depth: f32) -> vec4<f32> {
    let bits = bitcast<u32>(clamp(depth, 0.0, 1.0));
    return vec4<f32>(
        f32(bits & 0xFFu),
        f32((bits >> 8u) & 0xFFu),
        f32((bits >> 16u) & 0xFFu),
        f32((bits >> 24u) & 0xFFu),
    ) / 255.0;
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front_facing: bool) -> GbufferOut {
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

    let raw_len = length(in.view_normal);
    let raw_n = select(
        vec3<f32>(0.0, 0.0, 1.0),
        in.view_normal / max(raw_len, 1e-5),
        raw_len > 1e-5,
    );
    let eff_front = select(front_facing, !front_facing, in.det_negative > 0.5);
    let n = select(-raw_n, raw_n, eff_front);
    return GbufferOut(vec4<f32>(n, 1.0), encode_depth_rgba8(in.clip_pos.z));
}
