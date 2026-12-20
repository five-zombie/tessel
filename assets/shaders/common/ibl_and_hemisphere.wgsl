// Shared procedural Sky/HDRI IBL, Cubemap Reflection Probe, Planar Reflection, & Hemisphere Light (`C1a`, `C2d`).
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

/// Samples the prefiltered HDR Sky/Environment Cubemap Reflection Probe (`C2d`) when active,
/// falling back cleanly to the analytical `sample_ibl_env` model otherwise.
fn sample_reflection_probe(dir: vec3<f32>, roughness: f32, sun_dir: vec3<f32>) -> vec3<f32> {
    if (shadow_map.planar_viewport.z > 0.5) {
        let rot_raw = rotate_y_ibl(dir);
        let rot_len = length(rot_raw);
        let d = select(vec3<f32>(0.0, 1.0, 0.0), rot_raw / max(rot_len, 1e-5), rot_len > 1e-5);
        let lod = clamp(roughness, 0.0, 1.0) * 4.0;
        let cube_rgb = textureSampleLevel(env_cubemap_tex, reflection_sampler, d, lod).rgb;
        return max(cube_rgb, vec3<f32>(0.0)) * max(shadow_map.planar_viewport.w, 0.0);
    }
    return sample_ibl_env(dir, roughness, sun_dir);
}

/// Evaluates real-time planar reflections (`C2d`, `AR3.2`) for smooth surfaces aligned with the
/// configured arbitrary reflection plane (`dot(plane_n, P) = plane_h`) with multi-mip roughness blur.
/// Returns `vec4(reflected_rgb, blend_weight)` where `blend_weight == 0.0` when inactive or outside plane bounds.
fn eval_planar_reflection(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    roughness: f32,
    clip_xy: vec2<f32>,
) -> vec4<f32> {
    let is_planar_pass = shadow_map.planar_params.w > 0.5;
    let planar_intensity = max(shadow_map.planar_params.y, 0.0);
    let raw_pn = shadow_map.planar_plane.xyz;
    let pn_len = length(raw_pn);
    let plane_n = select(vec3<f32>(0.0, 1.0, 0.0), raw_pn / max(pn_len, 1e-5), pn_len > 1e-5);
    let align = dot(n, plane_n);
    if (is_planar_pass || planar_intensity <= 1e-4 || align <= 0.5) {
        return vec4<f32>(0.0);
    }
    let plane_h = shadow_map.planar_params.x;
    let rough_cut = max(shadow_map.planar_params.z, 0.05);
    let dist_from_plane = abs(dot(world_pos, plane_n) - plane_h);
    let height_mask = 1.0 - smoothstep(0.15, 0.75, dist_from_plane);
    let up_mask = smoothstep(0.5, 0.85, align);
    let rough_mask = 1.0 - smoothstep(rough_cut * 0.45, rough_cut, roughness);
    let planar_mask = height_mask * up_mask * rough_mask;
    if (planar_mask <= 1e-4) {
        return vec4<f32>(0.0);
    }

    let vp_dims = max(shadow_map.planar_viewport.xy, vec2<f32>(1.0));
    let screen_uv = clip_xy / vp_dims;
    let tangent_n = n - plane_n * align;
    let ripple = vec2<f32>(tangent_n.x, -(tangent_n.z + tangent_n.y * 0.5)) * 0.02;
    let refl_uv = clamp(screen_uv + ripple, vec2<f32>(0.002), vec2<f32>(0.998));
    // Multi-mip roughness blur (`AR3.2`): smooth mirrors sample mip 0, rougher surfaces sample blurred mips.
    let rough_norm = clamp((roughness - 0.05) / max(rough_cut - 0.05, 0.05), 0.0, 1.0);
    let mip_lod = clamp(rough_norm * max(shadow_map.planar_plane.w, 0.0), 0.0, 4.0);
    let sampled = textureSampleLevel(planar_refl_tex, reflection_sampler, refl_uv, mip_lod);
    let blend = clamp(sampled.a * planar_mask * planar_intensity, 0.0, 1.0);
    return vec4<f32>(max(sampled.rgb, vec3<f32>(0.0)), blend);
}

fn eval_pbr_ibl(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    view_dir: vec3<f32>,
    key_dir: vec3<f32>,
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    clip_xy: vec2<f32>,
) -> vec3<f32> {
    let ibl_intensity = max(shadow_map.hemi_ground_ibl.w, 0.0);
    let planar = eval_planar_reflection(world_pos, n, roughness, clip_xy);
    if (ibl_intensity <= 1e-5 && planar.w <= 1e-5) {
        return vec3<f32>(0.0);
    }
    let f0 = mix(vec3<f32>(0.04), base_color, metallic);
    let ndv = clamp(dot(n, view_dir), 0.0, 1.0);
    let f_ibl = f0 + (max(vec3<f32>(1.0 - roughness), f0) - f0) * pow(1.0 - ndv, 5.0);
    let refl_dir = reflect(-view_dir, n);

    var ibl_diffuse = vec3<f32>(0.0);
    var ibl_spec_rad = vec3<f32>(0.0);
    if (ibl_intensity > 1e-5) {
        let ibl_diffuse_rad = sample_reflection_probe(n, 1.0, key_dir);
        ibl_spec_rad = sample_reflection_probe(refl_dir, roughness, key_dir) * (0.85 * ibl_intensity);
        let kd_ibl = (vec3<f32>(1.0) - f_ibl) * (1.0 - metallic);
        // When a baked GI lightmap is bound (`D2d`), skip diffuse IBL to avoid double-lighting diffuse sky.
        let diff_ibl_weight = select(1.0, 0.0, material.lightmap_params.x > 0.5);
        ibl_diffuse = base_color * kd_ibl * ibl_diffuse_rad * (0.45 * ibl_intensity * diff_ibl_weight);
    }

    var spec_out = ibl_spec_rad * f_ibl;
    if (planar.w > 1e-4) {
        let planar_fresnel = max(f_ibl, vec3<f32>(planar.w * 0.55 * (1.0 - roughness * 0.6)));
        let planar_spec = planar.rgb * planar_fresnel;
        spec_out = mix(spec_out, planar_spec, planar.w);
    }
    return ibl_diffuse + spec_out;
}
