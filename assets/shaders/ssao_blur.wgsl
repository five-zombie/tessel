// Separable edge-preserving bilateral blur pass for real-time SSAO (`C1c`).
// Preserves sharp geometric edges using view-space normal similarity and linear depth falloff.

struct SsaoBlurUniform {
    inv_proj: mat4x4<f32>,
    /// `[dir_x, dir_y, depth_sigma, normal_power]`
    params: vec4<f32>,
    /// `[width, height, 1.0 / width, 1.0 / height]`
    viewport: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> blur: SsaoBlurUniform;

@group(0) @binding(1)
var ssao_tex: texture_2d<f32>;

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
    let view_h = blur.inv_proj * ndc;
    let safe_w = select(1.0, view_h.w, abs(view_h.w) > 1e-6);
    return view_h.z / safe_w;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(max(i32(blur.viewport.x), 1), max(i32(blur.viewport.y), 1));
    let full_dims_u = max(textureDimensions(depth_tex), vec2<u32>(1u));
    let full_dims = vec2<i32>(full_dims_u);
    let full_dims_f = vec2<f32>(full_dims_u);
    let full_inv_dims = vec2<f32>(1.0) / full_dims_f;

    let px = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), dims - vec2<i32>(1));
    let center_out_uv = (vec2<f32>(px) + vec2<f32>(0.5)) * blur.viewport.zw;
    let center_full_px = clamp(
        vec2<i32>(floor(center_out_uv * full_dims_f)),
        vec2<i32>(0),
        full_dims - vec2<i32>(1),
    );
    let center_n_sample = textureLoad(normal_tex, center_full_px, 0);
    if (center_n_sample.w < 0.5) {
        return vec4<f32>(1.0, 0.0, 0.0, 1.0);
    }

    let center_ao = textureLoad(ssao_tex, px, 0).r;
    let center_depth = decode_depth_rgba8(textureLoad(depth_tex, center_full_px, 0));
    let center_uv = (vec2<f32>(center_full_px) + vec2<f32>(0.5)) * full_inv_dims;
    let center_z = reconstruct_view_z(center_uv, center_depth);
    let cn_len = length(center_n_sample.xyz);
    let center_n = select(
        vec3<f32>(0.0, 0.0, 1.0),
        center_n_sample.xyz / max(cn_len, 1e-5),
        cn_len > 1e-5,
    );

    let step_dir = vec2<i32>(i32(round(blur.params.x)), i32(round(blur.params.y)));
    let depth_sigma = max(blur.params.z, 0.02);
    let normal_power = max(blur.params.w, 1.0);

    var spatial_weights = array<f32, 5>(0.15, 0.22, 0.26, 0.22, 0.15);
    var ao_sum = center_ao * spatial_weights[2];
    var w_sum = spatial_weights[2];

    for (var idx = 0; idx < 5; idx = idx + 1) {
        let offset = idx - 2;
        if (offset == 0) {
            continue;
        }
        let sample_px = clamp(px + step_dir * offset, vec2<i32>(0), dims - vec2<i32>(1));
        let sample_out_uv = (vec2<f32>(sample_px) + vec2<f32>(0.5)) * blur.viewport.zw;
        let sample_full_px = clamp(
            vec2<i32>(floor(sample_out_uv * full_dims_f)),
            vec2<i32>(0),
            full_dims - vec2<i32>(1),
        );
        let sn_sample = textureLoad(normal_tex, sample_full_px, 0);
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

        let sample_depth = decode_depth_rgba8(textureLoad(depth_tex, sample_full_px, 0));
        let sample_uv = (vec2<f32>(sample_full_px) + vec2<f32>(0.5)) * full_inv_dims;
        let sample_z = reconstruct_view_z(sample_uv, sample_depth);
        let depth_w = exp(-abs(center_z - sample_z) / depth_sigma);

        let w = spatial_weights[idx] * normal_w * depth_w;
        let sample_ao = textureLoad(ssao_tex, sample_px, 0).r;
        ao_sum = ao_sum + sample_ao * w;
        w_sum = w_sum + w;
    }

    let final_ao = clamp(ao_sum / max(w_sum, 1e-4), 0.0, 1.0);
    return vec4<f32>(final_ao, 0.0, 0.0, 1.0);
}
