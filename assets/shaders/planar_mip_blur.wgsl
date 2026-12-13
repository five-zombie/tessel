// Multi-mip prefiltered roughness blur downsample pass for real-time planar reflections (`AR3.2`).
// Uses a 5-tap Kawase / tent downsample filter in linear HDR with alpha weighting to prevent dark
// sky borders bleeding into reflected geometry silhouettes.

struct PlanarBlurUniform {
    /// `[inv_src_w, inv_src_h, blur_radius, 0.0]`
    params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> blur: PlanarBlurUniform;

@group(0) @binding(1)
var src_tex: texture_2d<f32>;

@group(0) @binding(2)
var linear_sampler: sampler;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VertexOut {
    let x = f32((vid << 1u) & 2u);
    let y = f32(vid & 2u);
    var out: VertexOut;
    out.clip_pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let step = blur.params.xy * max(blur.params.z, 0.5);
    let c = textureSampleLevel(src_tex, linear_sampler, in.uv, 0.0);
    let tl = textureSampleLevel(src_tex, linear_sampler, clamp(in.uv + vec2<f32>(-step.x, -step.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
    let tr = textureSampleLevel(src_tex, linear_sampler, clamp(in.uv + vec2<f32>( step.x, -step.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
    let bl = textureSampleLevel(src_tex, linear_sampler, clamp(in.uv + vec2<f32>(-step.x,  step.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);
    let br = textureSampleLevel(src_tex, linear_sampler, clamp(in.uv + vec2<f32>( step.x,  step.y), vec2<f32>(0.0), vec2<f32>(1.0)), 0.0);

    let alpha_avg = clamp((c.a * 2.0 + tl.a + tr.a + bl.a + br.a) / 6.0, 0.0, 1.0);
    let w_sum = c.a * 2.0 + tl.a + tr.a + bl.a + br.a;
    var rgb = vec3<f32>(0.0);
    if (w_sum > 1e-4) {
        rgb = (c.rgb * (c.a * 2.0) + tl.rgb * tl.a + tr.rgb * tr.a + bl.rgb * bl.a + br.rgb * br.a) / w_sum;
    }
    return vec4<f32>(max(rgb, vec3<f32>(0.0)), alpha_avg);
}
