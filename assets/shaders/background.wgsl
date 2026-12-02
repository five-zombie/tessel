struct BackgroundUniform {
    inv_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    /// [primary_r, primary_g, primary_b, mode_id (0=Solid, 1=Gradient, 2=Checkerboard, 3=Sky)]
    primary_color: vec4<f32>,
    /// [secondary_r, secondary_g, secondary_b, sky_sun_glow]
    secondary_color: vec4<f32>,
    /// [sky_horizon_r, sky_horizon_g, sky_horizon_b, viewport_width]
    sky_horizon: vec4<f32>,
    /// [sky_zenith_r, sky_zenith_g, sky_zenith_b, viewport_height]
    sky_zenith: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> bg: BackgroundUniform;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VertexOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = pos[vid];
    var out: VertexOut;
    out.clip_pos = vec4<f32>(p, 0.99999, 1.0);
    out.ndc = p;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let mode = i32(round(bg.primary_color.w));
    if (mode == 1) {
        // Vertical gradient: bottom = primary_color, top = secondary_color
        let t = clamp(in.ndc.y * 0.5 + 0.5, 0.0, 1.0);
        let col = mix(bg.primary_color.rgb, bg.secondary_color.rgb, t);
        return vec4<f32>(col, 1.0);
    }
    if (mode == 2) {
        // Screen-space 16px checkerboard
        let cell = vec2<i32>(floor(in.clip_pos.xy / 16.0));
        let checker = ((cell.x + cell.y) & 1) != 0;
        let col = select(bg.primary_color.rgb, bg.secondary_color.rgb, checker);
        return vec4<f32>(col, 1.0);
    }
    if (mode == 3) {
        // Procedural 3D Sky: horizon-to-zenith gradient + directional sun glow
        let far_clip = bg.inv_view_proj * vec4<f32>(in.ndc.x, in.ndc.y, 1.0, 1.0);
        let world_far = far_clip.xyz / max(abs(far_clip.w), 1e-5) * sign(far_clip.w);
        let ray_raw = world_far - bg.camera_pos.xyz;
        let ray_len = length(ray_raw);
        let ray = select(vec3<f32>(0.0, 1.0, 0.0), ray_raw / max(ray_len, 1e-5), ray_len > 1e-5);

        let horizon = bg.sky_horizon.rgb;
        let zenith = bg.sky_zenith.rgb;
        let ground = horizon * 0.28;

        var sky: vec3<f32>;
        if (ray.y >= 0.0) {
            let t = pow(clamp(ray.y, 0.0, 1.0), 0.55);
            sky = mix(horizon, zenith, t);
        } else {
            let t = pow(clamp(-ray.y, 0.0, 1.0), 0.65);
            sky = mix(horizon, ground, t);
        }

        let sun_glow = max(bg.secondary_color.w, 0.0);
        if (sun_glow > 1e-4) {
            let l_len = length(bg.light_dir.xyz);
            let sun_dir = select(
                normalize(vec3<f32>(0.55, 0.82, 0.45)),
                bg.light_dir.xyz / max(l_len, 1e-5),
                l_len > 1e-5,
            );
            let sun_dot = max(dot(ray, sun_dir), 0.0);
            let halo = pow(sun_dot, 12.0) * 0.25 + pow(sun_dot, 96.0) * 0.95;
            let disc = smoothstep(0.9982, 0.9995, sun_dot) * 2.0;
            let sun_tint = mix(vec3<f32>(1.0, 0.72, 0.45), vec3<f32>(1.0, 0.96, 0.88), clamp(sun_dir.y * 1.5, 0.0, 1.0));
            sky = sky + sun_tint * (halo + disc) * sun_glow;
        }
        return vec4<f32>(sky, 1.0);
    }
    return vec4<f32>(bg.primary_color.rgb, 1.0);
}
