struct PostProcessUniform {
    /// `[exposure, bloom_intensity, aces_enabled (1.0/0.0), bypass_flag (1.0/0.0)]`
    tone: vec4<f32>,
    /// `[ssao_active (1.0/0.0), 0.0, 0.0, 0.0]`
    ssao: vec4<f32>,
    /// `[contrast, saturation, vignette_strength, 0.0]` (`C2c`)
    grading: vec4<f32>,
    /// `[shadow_tint_r, shadow_tint_g, shadow_tint_b, 0.0]` (linear, `C2c`)
    shadow_tint: vec4<f32>,
    /// `[highlight_tint_r, highlight_tint_g, highlight_tint_b, 0.0]` (linear, `C2c`)
    highlight_tint: vec4<f32>,
    /// `[dof_active (1.0/0.0), focus_distance, aperture, max_blur_px]` (`C2c`)
    dof: vec4<f32>,
    /// `[near, far, is_ortho (1.0/0.0), dof_half_res (1.0/0.0)]` (`C2c`, `AR3.2`)
    dof_clip: vec4<f32>,
    /// `[domain_min_r, domain_min_g, domain_min_b, lut_blend (0.0=off, >0=active)]` (`AR3.2`)
    lut_domain_min: vec4<f32>,
    /// `[domain_max_r, domain_max_g, domain_max_b, lut_size]` (`AR3.2`)
    lut_domain_max: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> params: PostProcessUniform;

@group(0) @binding(1)
var hdr_tex: texture_2d<f32>;

@group(0) @binding(2)
var bloom_tex: texture_2d<f32>;

@group(0) @binding(3)
var linear_sampler: sampler;

@group(0) @binding(4)
var ssao_tex: texture_2d<f32>;

@group(0) @binding(5)
var depth_tex: texture_2d<f32>;

@group(0) @binding(6)
var dof_half_tex: texture_2d<f32>;

@group(0) @binding(7)
var lut_3d_tex: texture_3d<f32>;

const DOF_DISK: array<vec2<f32>, 12> = array<vec2<f32>, 12>(
    vec2<f32>(0.288675, 0.000000),
    vec2<f32>(-0.301645, 0.275645),
    vec2<f32>(0.043723, -0.498085),
    vec2<f32>(0.369221, 0.443902),
    vec2<f32>(-0.635267, -0.114449),
    vec2<f32>(0.593691, -0.382213),
    vec2<f32>(-0.237186, 0.725982),
    vec2<f32>(-0.340144, -0.742142),
    vec2<f32>(0.822687, 0.270804),
    vec2<f32>(-0.858613, 0.309457),
    vec2<f32>(0.422749, -0.861731),
    vec2<f32>(0.296637, 0.954990),
);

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

fn aces_film(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn decode_depth_rgba8(packed: vec4<f32>) -> f32 {
    let b = vec4<u32>(round(clamp(packed, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    let bits = b.x | (b.y << 8u) | (b.z << 16u) | (b.w << 24u);
    return bitcast<f32>(bits);
}

fn linearize_dof_depth(ndc_z: f32) -> f32 {
    let z_near = params.dof_clip.x;
    let z_far = params.dof_clip.y;
    if (params.dof_clip.z > 0.5) {
        return max(mix(z_near, z_far, ndc_z), 0.05);
    }
    let denom = max(z_far - ndc_z * (z_far - z_near), 1e-4);
    return clamp((z_near * z_far) / denom, z_near, z_far);
}

fn compute_dof_coc(linear_depth: f32) -> f32 {
    let focus_dist = max(params.dof.y, 0.1);
    let aperture = clamp(params.dof.z, 0.0, 1.0);
    let rel = abs(linear_depth - focus_dist) / max(linear_depth, focus_dist * 0.5);
    return clamp(rel * aperture * 1.6, 0.0, 1.0);
}

fn eval_dof_hdr(uv: vec2<f32>, center_rgb: vec3<f32>) -> vec3<f32> {
    let dims_u = max(textureDimensions(depth_tex), vec2<u32>(1u));
    let dims_f = vec2<f32>(dims_u);
    let max_coord = vec2<i32>(dims_u) - vec2<i32>(1, 1);
    let center_px = clamp(vec2<i32>(uv * dims_f), vec2<i32>(0, 0), max_coord);
    let center_ndc = decode_depth_rgba8(textureLoad(depth_tex, center_px, 0));
    let center_depth = linearize_dof_depth(center_ndc);
    let center_coc = compute_dof_coc(center_depth);
    let max_blur_px = max(params.dof.w, 0.0);
    let radius_px = center_coc * max_blur_px;
    if (radius_px < 0.25) {
        return center_rgb;
    }

    let inv_dims = vec2<f32>(1.0) / dims_f;
    var disk = DOF_DISK;
    var accum = center_rgb;
    var total_w = 1.0;

    for (var i: u32 = 0u; i < 12u; i = i + 1u) {
        let tap_uv = clamp(uv + disk[i] * radius_px * inv_dims, vec2<f32>(0.0), vec2<f32>(1.0));
        let tap_px = clamp(vec2<i32>(tap_uv * dims_f), vec2<i32>(0, 0), max_coord);
        let tap_ndc = decode_depth_rgba8(textureLoad(depth_tex, tap_px, 0));
        let tap_depth = linearize_dof_depth(tap_ndc);
        let tap_coc = compute_dof_coc(tap_depth);

        var w = 1.0;
        if (tap_depth > center_depth + 0.15) {
            w = smoothstep(0.0, 0.35, center_coc);
        } else if (tap_depth + 0.15 < center_depth) {
            w = smoothstep(0.0, 0.35, tap_coc);
        }
        let tap_rgb = max(textureSampleLevel(hdr_tex, linear_sampler, tap_uv, 0.0).rgb, vec3<f32>(0.0));
        accum = accum + tap_rgb * w;
        total_w = total_w + w;
    }
    return accum / max(total_w, 1e-4);
}

/// Depth-aware bilateral upsample from the half-resolution DoF buffer (`AR3.2`).
fn eval_dof_half_bilateral_upsample(uv: vec2<f32>, center_rgb: vec3<f32>) -> vec3<f32> {
    let full_u = max(textureDimensions(depth_tex), vec2<u32>(1u));
    let full_f = vec2<f32>(full_u);
    let full_max = vec2<i32>(full_u) - vec2<i32>(1, 1);
    let center_px = clamp(vec2<i32>(uv * full_f), vec2<i32>(0, 0), full_max);
    let center_depth = linearize_dof_depth(decode_depth_rgba8(textureLoad(depth_tex, center_px, 0)));
    let center_coc = compute_dof_coc(center_depth);

    let half_u = max(textureDimensions(dof_half_tex), vec2<u32>(1u));
    let half_f = vec2<f32>(half_u);
    let half_max = vec2<i32>(half_u) - vec2<i32>(1, 1);
    let half_pos = uv * half_f - vec2<f32>(0.5);
    let base_i = vec2<i32>(floor(half_pos));
    let frac = clamp(half_pos - vec2<f32>(base_i), vec2<f32>(0.0), vec2<f32>(1.0));
    let depth_sigma = max(center_depth * 0.12, 0.15);

    var accum_rgb = vec3<f32>(0.0);
    var accum_coc = 0.0;
    var w_sum = 0.0;
    for (var dy: i32 = 0; dy <= 1; dy = dy + 1) {
        let wy = select(1.0 - frac.y, frac.y, dy == 1);
        for (var dx: i32 = 0; dx <= 1; dx = dx + 1) {
            let wx = select(1.0 - frac.x, frac.x, dx == 1);
            let hpx = clamp(base_i + vec2<i32>(dx, dy), vec2<i32>(0, 0), half_max);
            let tap_uv = (vec2<f32>(hpx) + vec2<f32>(0.5)) / half_f;
            let fpx = clamp(vec2<i32>(floor(tap_uv * full_f)), vec2<i32>(0, 0), full_max);
            let tap_depth = linearize_dof_depth(decode_depth_rgba8(textureLoad(depth_tex, fpx, 0)));
            let tap_dof = textureLoad(dof_half_tex, hpx, 0);
            let depth_w = exp(-abs(center_depth - tap_depth) / depth_sigma);
            let w = wx * wy * max(depth_w, 1e-4);
            accum_rgb = accum_rgb + max(tap_dof.rgb, vec3<f32>(0.0)) * w;
            accum_coc = accum_coc + clamp(tap_dof.a, 0.0, 1.0) * w;
            w_sum = w_sum + w;
        }
    }
    let up_rgb = accum_rgb / max(w_sum, 1e-4);
    let up_coc = accum_coc / max(w_sum, 1e-4);
    let blend = smoothstep(0.02, 0.18, max(center_coc, up_coc * 0.65));
    return mix(center_rgb, up_rgb, blend);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let hdr_rgba = textureSampleLevel(hdr_tex, linear_sampler, in.uv, 0.0);
    if (params.tone.w > 0.5) {
        // Bypass DoF, SSAO, Exposure, Bloom, ACES, Color Grading, and Vignette for NPR Sumi-e & analysis modes.
        return vec4<f32>(clamp(hdr_rgba.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), hdr_rgba.a);
    }

    var color = max(hdr_rgba.rgb, vec3<f32>(0.0));

    // 1. Lightweight Depth-Aware Depth of Field in linear HDR space (`C2c`, `AR3.2` half-res bilateral upsample)
    if (params.dof.x > 0.5) {
        if (params.dof_clip.w > 0.5) {
            color = eval_dof_half_bilateral_upsample(in.uv, color);
        } else {
            color = eval_dof_hdr(in.uv, color);
        }
    }

    // 2. Real-Time SSAO contact-shadow modulation with emissive preservation (`C1c`)
    if (params.ssao.x > 0.5) {
        let ao = clamp(textureSampleLevel(ssao_tex, linear_sampler, in.uv, 0.0).r, 0.0, 1.0);
        let lum = max(color.r, max(color.g, color.b));
        let emissive_keep = smoothstep(1.0, 2.5, lum);
        color = color * mix(ao, 1.0, emissive_keep);
    }

    // 3. Dual-Kawase HDR Bloom + Exposure + ACES Filmic tone mapping
    if (params.tone.y > 0.0) {
        let bloom_rgb = textureSampleLevel(bloom_tex, linear_sampler, in.uv, 0.0).rgb;
        color = color + max(bloom_rgb, vec3<f32>(0.0)) * params.tone.y;
    }
    color = color * params.tone.x;

    if (params.tone.z > 0.5) {
        color = aces_film(color);
    } else {
        color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    // 4. Filmic power Contrast around photographic mid-gray (0.18) & Saturation (`C2c`)
    let contrast = clamp(params.grading.x, 0.5, 2.0);
    if (abs(contrast - 1.0) > 1e-4) {
        color = vec3<f32>(0.18) * pow(max(color / vec3<f32>(0.18), vec3<f32>(0.0)), vec3<f32>(contrast));
    }
    color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));

    let saturation = clamp(params.grading.y, 0.0, 2.0);
    let luma_sat = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    color = max(mix(vec3<f32>(luma_sat), color, saturation), vec3<f32>(0.0));

    // 5. Perceptual Split-Toning (shadow & highlight tints balanced around perceptual mid-gray, `C2c`)
    let luma_split = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let perc_luma = sqrt(clamp(luma_split, 0.0, 1.0));
    let shadow_w = pow(clamp(1.0 - perc_luma, 0.0, 1.0), 1.5);
    let highlight_w = pow(perc_luma, 1.5);
    let split_tint = mix(vec3<f32>(1.0), params.shadow_tint.rgb, shadow_w)
        * mix(vec3<f32>(1.0), params.highlight_tint.rgb, highlight_w);
    color = max(color * split_tint, vec3<f32>(0.0));

    // 5b. Optional 3D Color Grading LUT (`.cube`, half-texel corrected trilinear sample, `AR3.2`)
    let lut_blend = clamp(params.lut_domain_min.w, 0.0, 1.0);
    let lut_size = params.lut_domain_max.w;
    if (lut_blend > 1e-4 && lut_size >= 2.0) {
        let dmin = params.lut_domain_min.xyz;
        let dmax = max(params.lut_domain_max.xyz, dmin + vec3<f32>(1e-5));
        let norm = clamp((color - dmin) / (dmax - dmin), vec3<f32>(0.0), vec3<f32>(1.0));
        let uvw = (norm * (lut_size - 1.0) + vec3<f32>(0.5)) / lut_size;
        let graded = max(textureSampleLevel(lut_3d_tex, linear_sampler, uvw, 0.0).rgb, vec3<f32>(0.0));
        color = mix(color, graded, lut_blend);
    }

    // 6. Subtle radial Vignette darkening (`C2c`)
    let vignette = clamp(params.grading.z, 0.0, 1.0);
    if (vignette > 1e-4) {
        let centered = (in.uv - vec2<f32>(0.5)) * 2.0;
        let dist_sq = dot(centered, centered);
        let falloff = smoothstep(0.35, 1.95, dist_sq);
        color = color * (1.0 - vignette * falloff * 0.78);
    }

    return vec4<f32>(clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)), hdr_rgba.a);
}
