// Shared procedural Sky/HDRI IBL & Hemisphere Light evaluation (`C1a`).
// Composed into `mesh_3d.wgsl` and `glass_3d.wgsl` by `tessel-render::shaders`.

fn rotate_y_ibl(v: vec3<f32>) -> vec3<f32> {
    let c = shadow_map.ibl_params.x;
    let s = shadow_map.ibl_params.y;
    return vec3<f32>(v.x * c + v.z * s, v.y, -v.x * s + v.z * c);
}

fn eval_hemisphere_light(n: vec3<f32>) -> vec3<f32> {
    let up_factor = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
    let hemi_color = mix(shadow_map.hemi_ground_ibl.rgb, shadow_map.hemi_sky.rgb, up_factor);
    let hemi_intensity = max(shadow_map.hemi_sky.w, 0.0);
    return hemi_color * (0.55 * hemi_intensity);
}

fn sample_ibl_env(dir: vec3<f32>, roughness: f32, sun_dir: vec3<f32>) -> vec3<f32> {
    let rot_raw = rotate_y_ibl(dir);
    let rot_len = length(rot_raw);
    let d = select(vec3<f32>(0.0, 1.0, 0.0), rot_raw / max(rot_len, 1e-5), rot_len > 1e-5);

    let horizon = shadow_map.sky_horizon_outline.rgb;
    let zenith = shadow_map.sky_zenith.rgb;
    let ground = mix(horizon * 0.28, shadow_map.hemi_ground_ibl.rgb * 0.45, 0.5);

    let r = clamp(roughness, 0.05, 1.0);
    let sharp_sky = select(
        mix(horizon, ground, pow(clamp(-d.y, 0.0, 1.0), 0.65)),
        mix(horizon, zenith, pow(clamp(d.y, 0.0, 1.0), 0.55)),
        d.y >= 0.0,
    );
    let avg_upper = mix(horizon, zenith, 0.45);
    let avg_lower = mix(horizon, ground, 0.55);
    let rough_env = mix(avg_lower, avg_upper, clamp(d.y * 0.5 + 0.5, 0.0, 1.0));
    var env_col = mix(sharp_sky, rough_env, r * r);

    let sun_glow = max(shadow_map.ibl_params.z, 0.0);
    let sun_dot = clamp(dot(d, sun_dir), 0.0, 1.0);
    let lobe_exp = mix(96.0, 3.0, r * r);
    let lobe_norm = mix(1.4, 0.18, r);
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

fn eval_pbr_ibl(
    n: vec3<f32>,
    view_dir: vec3<f32>,
    key_dir: vec3<f32>,
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
) -> vec3<f32> {
    let ibl_intensity = max(shadow_map.hemi_ground_ibl.w, 0.0);
    if (ibl_intensity <= 1e-5) {
        return vec3<f32>(0.0);
    }
    let f0 = mix(vec3<f32>(0.04), base_color, metallic);
    let ndv = clamp(dot(n, view_dir), 0.0, 1.0);
    let f_ibl = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - ndv, 5.0);
    let refl_dir = reflect(-view_dir, n);
    let ibl_diffuse_rad = sample_ibl_env(n, 1.0, key_dir);
    let ibl_spec_rad = sample_ibl_env(refl_dir, roughness, key_dir);
    let kd_ibl = (vec3<f32>(1.0) - f_ibl) * (1.0 - metallic);
    let ibl_diffuse = base_color * kd_ibl * ibl_diffuse_rad * (0.45 * ibl_intensity);
    let ibl_specular = ibl_spec_rad * f_ibl * (0.85 * ibl_intensity);
    return ibl_diffuse + ibl_specular;
}
