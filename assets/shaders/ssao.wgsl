// Real-Time Screen-Space Ambient Occlusion (SSAO) hemisphere kernel pass (`C1c`).
// Supports both perspective and orthographic right-handed Y-up projections (`z in [0, 1]`).

struct SsaoUniform {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    /// `[radius, bias, intensity, reserved]`
    params: vec4<f32>,
    /// `[width, height, 1.0 / width, 1.0 / height]`
    viewport: vec4<f32>,
    /// 32 deterministic tangent-space hemisphere samples (`xyz`, `w = 0.0`).
    kernel: array<vec4<f32>, 32>,
};

@group(0) @binding(0)
var<uniform> ssao: SsaoUniform;

@group(0) @binding(1)
var normal_tex: texture_2d<f32>;

@group(0) @binding(2)
var depth_tex: texture_2d<f32>;

@group(0) @binding(3)
var noise_tex: texture_2d<f32>;

@group(0) @binding(4)
var noise_sampler: sampler;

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

fn reconstruct_view_pos(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let view_h = ssao.inv_proj * ndc;
    let safe_w = select(1.0, view_h.w, abs(view_h.w) > 1e-6);
    return view_h.xyz / safe_w;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let out_dims = vec2<i32>(max(i32(ssao.viewport.x), 1), max(i32(ssao.viewport.y), 1));
    let full_dims_u = max(textureDimensions(depth_tex), vec2<u32>(1u));
    let full_dims = vec2<i32>(full_dims_u);
    let full_dims_f = vec2<f32>(full_dims_u);
    let full_inv_dims = vec2<f32>(1.0) / full_dims_f;

    let out_px = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), out_dims - vec2<i32>(1));
    let out_uv = (vec2<f32>(out_px) + vec2<f32>(0.5)) * ssao.viewport.zw;
    let px = clamp(vec2<i32>(floor(out_uv * full_dims_f)), vec2<i32>(0), full_dims - vec2<i32>(1));
    let normal_sample = textureLoad(normal_tex, px, 0);
    let intensity = ssao.params.z;
    if (normal_sample.w < 0.5 || intensity <= 1e-4) {
        return vec4<f32>(1.0, 0.0, 0.0, 1.0);
    }

    let depth = decode_depth_rgba8(textureLoad(depth_tex, px, 0));
    if (depth >= 0.99999) {
        return vec4<f32>(1.0, 0.0, 0.0, 1.0);
    }

    let frag_uv = (vec2<f32>(px) + vec2<f32>(0.5)) * full_inv_dims;
    let frag_pos = reconstruct_view_pos(frag_uv, depth);
    let n_len = length(normal_sample.xyz);
    let normal = select(
        vec3<f32>(0.0, 0.0, 1.0),
        normal_sample.xyz / max(n_len, 1e-5),
        n_len > 1e-5,
    );

    // Tile 4x4 noise texture across output pixels using uniformity-safe explicit LOD 0.
    let noise_uv = in.clip_pos.xy * 0.25;
    let random_vec = textureSampleLevel(noise_tex, noise_sampler, noise_uv, 0.0).xyz;
    var tangent_raw = random_vec - normal * dot(random_vec, normal);
    if (dot(tangent_raw, tangent_raw) < 1e-6) {
        let fallback = select(
            vec3<f32>(1.0, 0.0, 0.0),
            vec3<f32>(0.0, 1.0, 0.0),
            abs(normal.x) > 0.9,
        );
        tangent_raw = fallback - normal * dot(fallback, normal);
    }
    let tangent = normalize(tangent_raw);
    let bitangent = cross(normal, tangent);
    let tbn = mat3x3<f32>(tangent, bitangent, normal);

    let radius = max(ssao.params.x, 0.01);
    let bias = max(ssao.params.y, 0.0);
    var occlusion = 0.0;
    var valid_samples = 0.0;

    for (var i = 0u; i < 32u; i = i + 1u) {
        let sample_dir = tbn * ssao.kernel[i].xyz;
        let sample_pos = frag_pos + sample_dir * radius;
        let offset_clip = ssao.proj * vec4<f32>(sample_pos, 1.0);
        if (offset_clip.w <= 1e-5) {
            continue;
        }
        let offset_ndc = offset_clip.xyz / offset_clip.w;
        let sample_uv = vec2<f32>(offset_ndc.x * 0.5 + 0.5, 0.5 - offset_ndc.y * 0.5);
        if (sample_uv.x < 0.0 || sample_uv.x > 1.0 || sample_uv.y < 0.0 || sample_uv.y > 1.0) {
            continue;
        }
        valid_samples = valid_samples + 1.0;

        let sample_px = clamp(
            vec2<i32>(floor(sample_uv * full_dims_f)),
            vec2<i32>(0),
            full_dims - vec2<i32>(1),
        );
        let sampled_depth = decode_depth_rgba8(textureLoad(depth_tex, sample_px, 0));
        if (sampled_depth >= 0.99999) {
            continue;
        }
        let sample_center_uv = (vec2<f32>(sample_px) + vec2<f32>(0.5)) * full_inv_dims;
        let occluder_pos = reconstruct_view_pos(sample_center_uv, sampled_depth);
        let dz = abs(frag_pos.z - occluder_pos.z);
        let range_check = smoothstep(0.0, 1.0, radius / max(dz, 1e-4));
        // Right-handed view space (-Z forward): larger Z is closer to the camera.
        if (occluder_pos.z >= sample_pos.z + bias) {
            occlusion = occlusion + range_check;
        }
    }

    let occ_ratio = occlusion / max(valid_samples, 1.0);
    let ao = clamp(pow(max(1.0 - occ_ratio, 1e-4), intensity), 0.0, 1.0);
    return vec4<f32>(ao, 0.0, 0.0, 1.0);
}
