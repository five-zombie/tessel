// Half-resolution 12-tap Golden-Angle Poisson bokeh Depth of Field gather pass (`AR3.2`).
// Outputs `vec4(blurred_hdr_rgb, normalized_coc)` into a half-res `Rgba16Float` target for
// depth-aware bilateral upsampling in `post_composite.wgsl`.

struct DofHalfUniform {
    /// `[dof_active (1.0/0.0), focus_distance, aperture, max_blur_px]`
    dof: vec4<f32>,
    /// `[near, far, is_ortho (1.0/0.0), 0.0]`
    dof_clip: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> params: DofHalfUniform;

@group(0) @binding(1)
var hdr_tex: texture_2d<f32>;

@group(0) @binding(2)
var linear_sampler: sampler;

@group(0) @binding(3)
var depth_tex: texture_2d<f32>;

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

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let dims_u = max(textureDimensions(depth_tex), vec2<u32>(1u));
    let dims_f = vec2<f32>(dims_u);
    let max_coord = vec2<i32>(dims_u) - vec2<i32>(1, 1);
    let center_px = clamp(vec2<i32>(in.uv * dims_f), vec2<i32>(0, 0), max_coord);
    let center_ndc = decode_depth_rgba8(textureLoad(depth_tex, center_px, 0));
    let center_depth = linearize_dof_depth(center_ndc);
    let center_coc = compute_dof_coc(center_depth);
    let center_rgb = max(textureSampleLevel(hdr_tex, linear_sampler, in.uv, 0.0).rgb, vec3<f32>(0.0));
    let max_blur_px = max(params.dof.w, 0.0);
    let radius_px = center_coc * max_blur_px;
    if (radius_px < 0.25) {
        return vec4<f32>(center_rgb, center_coc);
    }

    let inv_dims = vec2<f32>(1.0) / dims_f;
    var disk = DOF_DISK;
    var accum = center_rgb;
    var total_w = 1.0;

    for (var i: u32 = 0u; i < 12u; i = i + 1u) {
        let tap_uv = clamp(in.uv + disk[i] * radius_px * inv_dims, vec2<f32>(0.0), vec2<f32>(1.0));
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
    return vec4<f32>(accum / max(total_w, 1e-4), center_coc);
}
