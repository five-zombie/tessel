// Shared Wrap Lighting / Cheap SSS, Fresnel Soft-Edge Falloff, and 3D Procedural Noise Dissolve (`C2b`).
// Composed into `mesh_3d.wgsl` and `glass_3d.wgsl` via `tessel-render::shaders`.

fn c2b_hash31(p: vec3<f32>) -> f32 {
    let p3 = fract(p * 0.1031);
    let d = dot(p3, p3.yzx + vec3<f32>(33.33));
    return fract((p3.x + p3.y) * d);
}

fn c2b_value_noise_3d(p: vec3<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (vec3<f32>(3.0) - 2.0 * f);

    let n000 = c2b_hash31(i + vec3<f32>(0.0, 0.0, 0.0));
    let n100 = c2b_hash31(i + vec3<f32>(1.0, 0.0, 0.0));
    let n010 = c2b_hash31(i + vec3<f32>(0.0, 1.0, 0.0));
    let n110 = c2b_hash31(i + vec3<f32>(1.0, 1.0, 0.0));
    let n001 = c2b_hash31(i + vec3<f32>(0.0, 0.0, 1.0));
    let n101 = c2b_hash31(i + vec3<f32>(1.0, 0.0, 1.0));
    let n011 = c2b_hash31(i + vec3<f32>(0.0, 1.0, 1.0));
    let n111 = c2b_hash31(i + vec3<f32>(1.0, 1.0, 1.0));

    let nx00 = mix(n000, n100, u.x);
    let nx10 = mix(n010, n110, u.x);
    let nx01 = mix(n001, n101, u.x);
    let nx11 = mix(n011, n111, u.x);
    let nxy0 = mix(nx00, nx10, u.y);
    let nxy1 = mix(nx01, nx11, u.y);
    return mix(nxy0, nxy1, u.z);
}

/// Deterministic 2-octave 3D world-space value noise in `[0.0, 1.0]` for seamless dissolve (`C2b`).
fn fbm_dissolve_noise(world_pos: vec3<f32>, scale: f32) -> f32 {
    let s = clamp(scale, 0.5, 64.0);
    let p = world_pos * s;
    let oct1 = c2b_value_noise_3d(p);
    let oct2 = c2b_value_noise_3d(p * 2.03 + vec3<f32>(17.1, 31.7, 11.3));
    return clamp(oct1 * 0.68 + oct2 * 0.32, 0.0, 1.0);
}

/// Evaluates wrap diffuse warm-shift along the terminator plus thin-surface back-scatter (`C2b`).
fn eval_wrap_sss(
    raw_ndl: f32,
    n: vec3<f32>,
    key_dir: vec3<f32>,
    view_dir: vec3<f32>,
    base_color: vec3<f32>,
    key_tint: vec3<f32>,
    key_intensity: f32,
    shadow_vis: f32,
    wrap_strength: f32,
    sss_tint: vec3<f32>,
) -> vec3<f32> {
    let w = clamp(wrap_strength, 0.0, 1.0);
    if (w <= 1e-4) {
        return vec3<f32>(0.0);
    }
    let ndl_clamped = max(raw_ndl, 0.0);
    let wrapped = clamp((raw_ndl + w) / (1.0 + w), 0.0, 1.0);
    let wrap_excess = max(wrapped - ndl_clamped, 0.0);
    let scatter_band = clamp(1.0 - abs(raw_ndl) / max(w, 0.15), 0.0, 1.0);
    let wrap_contrib = sss_tint * base_color * key_tint * key_intensity
        * (wrap_excess * 0.72 + scatter_band * w * 0.28)
        * mix(0.45, 1.0, shadow_vis);

    let back_raw = key_dir + n * 0.35;
    let back_len = length(back_raw);
    let back_dir = select(key_dir, back_raw / max(back_len, 1e-5), back_len > 1e-5);
    let back_lit = pow(clamp(dot(view_dir, -back_dir), 0.0, 1.0), 3.0);
    let back_contrib = sss_tint * base_color * key_tint * key_intensity * back_lit * w * 0.45;

    return wrap_contrib + back_contrib;
}

/// Evaluates Fresnel soft-edge alpha falloff so grazing silhouette edges fade smoothly (`C2b`).
fn eval_fresnel_soft_alpha(base_alpha: f32, ndv: f32, fresnel_fade_power: f32) -> f32 {
    if (fresnel_fade_power <= 1e-4) {
        return base_alpha;
    }
    let facing = clamp(ndv, 0.0, 1.0);
    let falloff = pow(facing, clamp(fresnel_fade_power, 0.0, 8.0));
    return clamp(base_alpha * falloff, 0.0, 1.0);
}

/// Evaluates HDR emissive dissolve burn-edge VFX radiance along the surviving rim just above
/// `dissolve_threshold` (`AR3.2`).
fn eval_dissolve_burn_edge(
    noise_val: f32,
    threshold: f32,
    edge_width: f32,
    edge_hdr_rgb: vec3<f32>,
) -> vec3<f32> {
    let w = clamp(edge_width, 0.0, 0.5);
    if (threshold <= 1e-4 || w <= 1e-4) {
        return vec3<f32>(0.0);
    }
    let dist = max(noise_val - threshold, 0.0);
    let rim = 1.0 - smoothstep(0.0, w, dist);
    return max(edge_hdr_rgb, vec3<f32>(0.0)) * (rim * rim);
}
