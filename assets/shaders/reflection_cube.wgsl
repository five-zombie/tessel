// Prefiltered procedural Sky/Environment HDR Cubemap Reflection Probe generator (`C2d`).
// Renders one face (0..5 = +X, -X, +Y, -Y, +Z, -Z) at one roughness mip level (0..4)
// into a `64x64x6` `Rgba16Float` cubemap texture.

struct ReflectionCubeUniform {
    /// `[sky_horizon_r, sky_horizon_g, sky_horizon_b, sky_sun_glow]` (linear)
    sky_horizon: vec4<f32>,
    /// `[sky_zenith_r, sky_zenith_g, sky_zenith_b, roughness]` (linear)
    sky_zenith_rough: vec4<f32>,
    /// `[hemi_ground_r, hemi_ground_g, hemi_ground_b, face_index (0..5)]` (linear)
    ground_face: vec4<f32>,
    /// `[sun_dir_x, sun_dir_y, sun_dir_z, 0.0]` (normalized world direction)
    sun_dir: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> cube_params: ReflectionCubeUniform;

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

fn cubemap_face_dir(face: u32, uv: vec2<f32>) -> vec3<f32> {
    let s = uv.x * 2.0 - 1.0;
    let t = uv.y * 2.0 - 1.0;
    switch (face) {
        case 0u: { return normalize(vec3<f32>(1.0, -t, -s)); }  // +X
        case 1u: { return normalize(vec3<f32>(-1.0, -t, s)); }  // -X
        case 2u: { return normalize(vec3<f32>(s, 1.0, t)); }    // +Y
        case 3u: { return normalize(vec3<f32>(s, -1.0, -t)); }  // -Y
        case 4u: { return normalize(vec3<f32>(s, -t, 1.0)); }   // +Z
        default: { return normalize(vec3<f32>(-s, -t, -1.0)); } // -Z
    }
}

fn eval_sky_radiance(d: vec3<f32>, roughness: f32) -> vec3<f32> {
    let horizon = cube_params.sky_horizon.rgb;
    let zenith = cube_params.sky_zenith_rough.rgb;
    let ground = mix(horizon * 0.28, cube_params.ground_face.rgb * 0.45, 0.5);

    let r = clamp(roughness, 0.02, 1.0);
    let sharp_sky = select(
        mix(horizon, ground, pow(clamp(-d.y, 0.0, 1.0), 0.65)),
        mix(horizon, zenith, pow(clamp(d.y, 0.0, 1.0), 0.55)),
        d.y >= 0.0,
    );
    // Crisp horizon reflection band visible on low-roughness metals and water.
    let horizon_band = exp(-abs(d.y) * mix(16.0, 2.0, r)) * (1.0 - r * 0.75) * 0.22;
    let avg_upper = mix(horizon, zenith, 0.45);
    let avg_lower = mix(horizon, ground, 0.55);
    let rough_env = mix(avg_lower, avg_upper, clamp(d.y * 0.5 + 0.5, 0.0, 1.0));
    var env_col = mix(sharp_sky + horizon * horizon_band, rough_env, r * r);

    let sun_raw = cube_params.sun_dir.xyz;
    let sun_len = length(sun_raw);
    let sun_dir = select(vec3<f32>(0.4, 0.8, 0.4), sun_raw / max(sun_len, 1e-5), sun_len > 1e-5);
    let sun_glow = max(cube_params.sky_horizon.w, 0.0);
    let sun_dot = clamp(dot(d, sun_dir), 0.0, 1.0);
    let lobe_exp = mix(128.0, 3.0, r * r);
    let lobe_norm = mix(1.65, 0.18, r);
    let sun_tint = mix(
        vec3<f32>(1.0, 0.72, 0.45),
        vec3<f32>(1.0, 0.96, 0.88),
        clamp(sun_dir.y * 1.5, 0.0, 1.0),
    );
    let rim_raw = vec3<f32>(-sun_dir.x, 0.42, -sun_dir.z);
    let rim_len = length(rim_raw);
    let rim_dir = select(vec3<f32>(0.0, 1.0, 0.0), rim_raw / max(rim_len, 1e-5), rim_len > 1e-5);
    let rim_dot = clamp(dot(d, rim_dir), 0.0, 1.0);
    let studio_fill = mix(horizon, zenith, 0.6)
        * pow(rim_dot, mix(24.0, 2.0, r))
        * mix(0.45, 0.12, r);

    env_col = env_col
        + sun_tint * pow(sun_dot, lobe_exp) * lobe_norm * (0.35 + sun_glow)
        + studio_fill;
    return max(env_col, vec3<f32>(0.0));
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let face = u32(round(clamp(cube_params.ground_face.w, 0.0, 5.0)));
    let roughness = clamp(cube_params.sky_zenith_rough.w, 0.0, 1.0);
    let dir = cubemap_face_dir(face, in.uv);
    let rgb = eval_sky_radiance(dir, roughness);
    return vec4<f32>(rgb, 1.0);
}
