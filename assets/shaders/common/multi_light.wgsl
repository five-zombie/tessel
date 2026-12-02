// Shared multi-light (`Point`, `Spot`, `Rim`) uniform layout & physical evaluation (`C1b`).
// Composed into `mesh_3d.wgsl` and `glass_3d.wgsl` by `tessel-render::shaders`.

struct GpuSceneLight {
    /// [world_pos_x, world_pos_y, world_pos_z, range]
    pos_range: vec4<f32>,
    /// [world_dir_x, world_dir_y, world_dir_z, kind (0=Point, 1=Spot, 2=Rim)]
    dir_kind: vec4<f32>,
    /// [linear_r, linear_g, linear_b, intensity]
    color_intensity: vec4<f32>,
    /// [cos_inner_cone, cos_outer_cone, 0.0, 0.0]
    cone_params: vec4<f32>,
};

struct SceneLightsUniform {
    /// [active_count (0..=16), 0, 0, 0]
    header: vec4<u32>,
    lights: array<GpuSceneLight, 16>,
};

@group(1) @binding(3)
var<uniform> scene_lights: SceneLightsUniform;

fn eval_local_light_atten(
    light: GpuSceneLight,
    world_pos: vec3<f32>,
    is_spot: bool,
) -> vec4<f32> {
    // Returns vec4(l_dir.x, l_dir.y, l_dir.z, attenuation)
    let to_light = light.pos_range.xyz - world_pos;
    let range = max(light.pos_range.w, 1e-4);
    let dist_sq = dot(to_light, to_light);
    let dist = sqrt(max(dist_sq, 1e-8));
    if (dist >= range) {
        return vec4<f32>(0.0, 1.0, 0.0, 0.0);
    }
    let l_dir = to_light / dist;
    let ratio = dist / range;
    let ratio2 = ratio * ratio;
    let window = clamp(1.0 - ratio2 * ratio2, 0.0, 1.0);
    var atten = (window * window) / (dist_sq + 0.5);

    if (is_spot) {
        let dir_raw = light.dir_kind.xyz;
        let dir_len = length(dir_raw);
        let light_fwd = select(vec3<f32>(0.0, 0.0, -1.0), dir_raw / max(dir_len, 1e-5), dir_len > 1e-5);
        let cos_theta = clamp(dot(-l_dir, light_fwd), -1.0, 1.0);
        let cos_inner = light.cone_params.x;
        let cos_outer = light.cone_params.y;
        let denom = max(cos_inner - cos_outer, 1e-4);
        let t = clamp((cos_theta - cos_outer) / denom, 0.0, 1.0);
        let spot_atten = t * t * (3.0 - 2.0 * t);
        atten = atten * spot_atten;
    }
    return vec4<f32>(l_dir, atten);
}

fn eval_multi_lights(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    view_dir: vec3<f32>,
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
) -> vec3<f32> {
    let count = min(scene_lights.header.x, 16u);
    if (count == 0u) {
        return vec3<f32>(0.0);
    }

    let ndv = clamp(dot(n, view_dir), 0.0, 1.0);
    let spec_pow = mix(128.0, 4.0, roughness * roughness);
    let spec_strength = mix(0.04, 1.0, metallic) + (1.0 - roughness) * 0.45;
    let spec_color = mix(vec3<f32>(1.0), base_color, metallic);
    let diff_albedo = base_color * (1.0 - metallic * 0.65);

    var accum = vec3<f32>(0.0);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let light = scene_lights.lights[i];
        let intensity = max(light.color_intensity.w, 0.0);
        if (intensity <= 1e-5) {
            continue;
        }
        let light_color = max(light.color_intensity.rgb, vec3<f32>(0.0));
        let kind = i32(round(light.dir_kind.w));

        if (kind == 2) {
            // Directional grazing Rim light oriented along local -Z emission axis
            let dir_raw = light.dir_kind.xyz;
            let dir_len = length(dir_raw);
            let light_fwd = select(vec3<f32>(0.0, 0.0, -1.0), dir_raw / max(dir_len, 1e-5), dir_len > 1e-5);
            let l_dir = -light_fwd;
            let fresnel = pow(clamp(1.0 - ndv, 0.0, 1.0), 3.0);
            let wrap_ndl = clamp(dot(n, l_dir) * 0.65 + 0.35, 0.0, 1.0);
            let h_raw = l_dir + view_dir;
            let h_len = length(h_raw);
            let half_vec = select(n, h_raw / max(h_len, 1e-5), h_len > 1e-5);
            let ndh = clamp(dot(n, half_vec), 0.0, 1.0);
            let rim_spec = pow(ndh, mix(48.0, 8.0, roughness)) * (0.35 + 0.65 * (1.0 - roughness));
            let rim_tint = mix(vec3<f32>(1.0), base_color, metallic * 0.5);
            accum = accum + light_color * intensity * rim_tint * (fresnel * wrap_ndl * 0.85 + fresnel * rim_spec * 0.35);
            continue;
        }

        let la = eval_local_light_atten(light, world_pos, kind == 1);
        let atten = la.w;
        if (atten <= 1e-5) {
            continue;
        }
        let l_dir = la.xyz;
        let ndl = clamp(dot(n, l_dir), 0.0, 1.0);
        if (ndl <= 0.0) {
            continue;
        }
        let h_raw = l_dir + view_dir;
        let h_len = length(h_raw);
        let half_vec = select(n, h_raw / max(h_len, 1e-5), h_len > 1e-5);
        let ndh = clamp(dot(n, half_vec), 0.0, 1.0);

        let radiance = light_color * (intensity * atten);
        let diff = diff_albedo * (ndl * 0.68);
        let spec = spec_color * pow(ndh, spec_pow) * spec_strength;
        accum = accum + (diff + spec) * radiance;
    }
    return max(accum, vec3<f32>(0.0));
}

fn eval_multi_lights_glass(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    view_dir: vec3<f32>,
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    transmission: f32,
) -> vec3<f32> {
    let count = min(scene_lights.header.x, 16u);
    if (count == 0u) {
        return vec3<f32>(0.0);
    }

    let ndv = clamp(dot(n, view_dir), 0.0, 1.0);
    let spec_pow = mix(256.0, 16.0, roughness * roughness);
    let spec_strength = mix(1.35, 0.25, roughness);
    let diff_weight = clamp(1.0 - transmission, 0.0, 1.0) * (1.0 - metallic * 0.65);

    var accum = vec3<f32>(0.0);
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        let light = scene_lights.lights[i];
        let intensity = max(light.color_intensity.w, 0.0);
        if (intensity <= 1e-5) {
            continue;
        }
        let light_color = max(light.color_intensity.rgb, vec3<f32>(0.0));
        let kind = i32(round(light.dir_kind.w));

        if (kind == 2) {
            let dir_raw = light.dir_kind.xyz;
            let dir_len = length(dir_raw);
            let light_fwd = select(vec3<f32>(0.0, 0.0, -1.0), dir_raw / max(dir_len, 1e-5), dir_len > 1e-5);
            let l_dir = -light_fwd;
            let fresnel = pow(clamp(1.0 - ndv, 0.0, 1.0), 3.0);
            let wrap_ndl = clamp(dot(n, l_dir) * 0.65 + 0.35, 0.0, 1.0);
            accum = accum + light_color * intensity * fresnel * wrap_ndl * 0.85;
            continue;
        }

        let la = eval_local_light_atten(light, world_pos, kind == 1);
        let atten = la.w;
        if (atten <= 1e-5) {
            continue;
        }
        let l_dir = la.xyz;
        let ndl = clamp(dot(n, l_dir), 0.0, 1.0);
        if (ndl <= 0.0) {
            continue;
        }
        let h_raw = l_dir + view_dir;
        let h_len = length(h_raw);
        let half_vec = select(n, h_raw / max(h_len, 1e-5), h_len > 1e-5);
        let ndh = clamp(dot(n, half_vec), 0.0, 1.0);

        let radiance = light_color * (intensity * atten);
        let diff = base_color * diff_weight * (ndl * 0.68);
        let spec = pow(ndh, spec_pow) * spec_strength;
        accum = accum + (diff + vec3<f32>(spec)) * radiance;
    }
    return max(accum, vec3<f32>(0.0));
}
