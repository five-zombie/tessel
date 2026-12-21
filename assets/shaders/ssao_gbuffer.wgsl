// Composed by `tessel-render::shaders::ssao_gbuffer_wgsl` with:
// `common/model_transform.wgsl`.
//
// Lightweight single-sample Depth + View-Space Normal prepass for real-time SSAO (`C1c`).
// Uses compact 24-byte `StructuralVertex` + GPU `ModelMatrix`/`InstanceRaw` buffers.

struct SsaoGbufferUniform {
    view_proj: mat4x4<f32>,
    view: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> gbuffer: SsaoGbufferUniform;

@group(1) @binding(0)
var<storage, read> model_matrices: array<GpuModelMatrix>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal_ao: vec4<f32>,
    @location(2) clay_tint: vec4<f32>,
    @location(3) structural_flags: u32,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) view_normal: vec3<f32>,
    @location(1) det_negative: f32,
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
