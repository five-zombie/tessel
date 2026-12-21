// Joint Depth & Normal-Aware Bilateral Upsample pass for half-resolution SSAO (`AR3.2`).
// Upsamples blurred half-res `R8Unorm` AO to full viewport resolution while preserving sharp
// geometric silhouettes and depth discontinuities.

struct SsaoBlurUniform {
    inv_proj: mat4x4<f32>,
    /// `[half_w, half_h, depth_sigma, normal_power]`
    params: vec4<f32>,
    /// `[full_w, full_h, 1.0 / full_w, 1.0 / full_h]`
    viewport: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> up: SsaoBlurUniform;

@group(0) @binding(1)
var half_ssao_tex: texture_2d<f32>;

@group(0) @binding(2)
var normal_tex: texture_2d<f32>;

@group(0) @binding(3)
var depth_tex: texture_2d<f32>;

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

fn decode_depth_rgba8(packed: vec4<f32>) -> f32 {
    let b = vec4<u32>(round(clamp(packed, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    let bits = b.x | (b.y << 8u) | (b.z << 16u) | (b.w << 24u);
    return bitcast<f32>(bits);
}

fn reconstruct_view_z(uv: vec2<f32>, depth: f32) -> f32 {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let view_h = up.inv_proj * ndc;
    let safe_w = select(1.0, view_h.w, abs(view_h.w) > 1e-6);
    return view_h.z / safe_w;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let full_dims = vec2<i32>(max(i32(up.viewport.x), 1), max(i32(up.viewport.y), 1));
    let full_f = vec2<f32>(full_dims);
    let px = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), full_dims - vec2<i32>(1));
    let center_n_sample = textureLoad(normal_tex, px, 0);
    if (center_n_sample.w < 0.5) {
        return vec4<f32>(1.0, 0.0, 0.0, 1.0);
    }

    let center_depth = decode_depth_rgba8(textureLoad(depth_tex, px, 0));
    let center_uv = (vec2<f32>(px) + vec2<f32>(0.5)) * up.viewport.zw;
    let center_z = reconstruct_view_z(center_uv, center_depth);
    let cn_len = length(center_n_sample.xyz);
    let center_n = select(
        vec3<f32>(0.0, 0.0, 1.0),
        center_n_sample.xyz / max(cn_len, 1e-5),
        cn_len > 1e-5,
    );

    let half_dims = vec2<i32>(max(i32(up.params.x), 1), max(i32(up.params.y), 1));
    let half_f = vec2<f32>(half_dims);
    let half_max = half_dims - vec2<i32>(1);
    let half_pos = center_uv * half_f - vec2<f32>(0.5);
    let base_i = vec2<i32>(floor(half_pos));
    let frac = clamp(half_pos - vec2<f32>(base_i), vec2<f32>(0.0), vec2<f32>(1.0));
    let depth_sigma = max(up.params.z, 0.02);
    let normal_power = max(up.params.w, 1.0);

    var ao_sum = 0.0;
    var w_sum = 0.0;
    for (var dy: i32 = 0; dy <= 1; dy = dy + 1) {
        let wy = select(1.0 - frac.y, frac.y, dy == 1);
        for (var dx: i32 = 0; dx <= 1; dx = dx + 1) {
            let wx = select(1.0 - frac.x, frac.x, dx == 1);
            let hpx = clamp(base_i + vec2<i32>(dx, dy), vec2<i32>(0), half_max);
            let tap_uv = (vec2<f32>(hpx) + vec2<f32>(0.5)) / half_f;
            let fpx = clamp(vec2<i32>(floor(tap_uv * full_f)), vec2<i32>(0), full_dims - vec2<i32>(1));
            let sn_sample = textureLoad(normal_tex, fpx, 0);
            if (sn_sample.w < 0.5) {
                continue;
            }
            let sn_len = length(sn_sample.xyz);
            let sample_n = select(
                vec3<f32>(0.0, 0.0, 1.0),
                sn_sample.xyz / max(sn_len, 1e-5),
                sn_len > 1e-5,
            );
            let normal_w = pow(max(dot(center_n, sample_n), 0.0), normal_power);
            let sample_depth = decode_depth_rgba8(textureLoad(depth_tex, fpx, 0));
            let sample_z = reconstruct_view_z(tap_uv, sample_depth);
            let depth_w = exp(-abs(center_z - sample_z) / depth_sigma);
            let w = wx * wy * max(normal_w * depth_w, 1e-4);
            let tap_ao = textureLoad(half_ssao_tex, hpx, 0).r;
            ao_sum = ao_sum + tap_ao * w;
            w_sum = w_sum + w;
        }
    }

    if (w_sum <= 1e-5) {
        let fallback_px = clamp(vec2<i32>(floor(center_uv * half_f)), vec2<i32>(0), half_max);
        return vec4<f32>(textureLoad(half_ssao_tex, fallback_px, 0).r, 0.0, 0.0, 1.0);
    }
    return vec4<f32>(clamp(ao_sum / w_sum, 0.0, 1.0), 0.0, 0.0, 1.0);
}
