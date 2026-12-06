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
    /// `[near, far, is_ortho (1.0/0.0), 0.0]` (`C2c`)
    dof_clip: vec4<f32>,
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
var depth_tex: texture_depth_2d;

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
    let center_ndc = textureLoad(depth_tex, center_px, 0);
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
        let tap_ndc = textureLoad(depth_tex, tap_px, 0);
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

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let hdr_rgba = textureSampleLevel(hdr_tex, linear_sampler, in.uv, 0.0);
    if (params.tone.w > 0.5) {
        // Bypass DoF, SSAO, Exposure, Bloom, ACES, Color Grading, and Vignette for NPR Sumi-e & analysis modes.
        return vec4<f32>(clamp(hdr_rgba.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), hdr_rgba.a);
    }

    var color = max(hdr_rgba.rgb, vec3<f32>(0.0));

    // 1. Lightweight Depth-Aware Depth of Field in linear HDR space (`C2c`)
    if (params.dof.x > 0.5) {
        color = eval_dof_hdr(in.uv, color);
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
