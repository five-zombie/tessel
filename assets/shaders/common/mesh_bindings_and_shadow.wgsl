struct MaterialUniform {
    /// [metallic, roughness, receive_shadow, alpha_cutoff]
    pbr: vec4<f32>,
    /// [emissive_r, emissive_g, emissive_b, unlit_flag]
    emissive: vec4<f32>,
    /// [matcap_strength, has_face_sdf, has_hatching, hatching_scale]
    npr_slots: vec4<f32>,
    /// [light_x, light_y, light_z, has_face_sdf_light_override]
    face_sdf_light: vec4<f32>,
    /// [emissive_intensity, use_palette_mat_lut, transmission, ior]
    hdr_flags: vec4<f32>,
    /// Per-node [tint_r, tint_g, tint_b, roughness_offset]
    node_override: vec4<f32>,
    /// Wrap/SSS [sss_tint_r, sss_tint_g, sss_tint_b, wrap_sss_strength] (`C2b`)
    sss_params: vec4<f32>,
    /// Fresnel soft-edge & dissolve [fresnel_fade_power, dissolve_noise_scale, dissolve_threshold, has_c2b_override] (`C2b`)
    dissolve_params: vec4<f32>,
};

@group(0) @binding(1)
var palette_tex: texture_2d<f32>;

@group(0) @binding(2)
var palette_sampler: sampler;

@group(0) @binding(3)
var<uniform> material: MaterialUniform;

@group(0) @binding(4)
var normal_tex: texture_2d<f32>;

@group(0) @binding(5)
var matcap_tex: texture_2d<f32>;

@group(0) @binding(6)
var face_sdf_tex: texture_2d<f32>;

@group(0) @binding(7)
var hatching_tex: texture_2d<f32>;

@group(0) @binding(8)
var palette_mat_tex: texture_2d<f32>;

@group(0) @binding(9)
var ao_tex: texture_2d<f32>;

@group(0) @binding(10)
var surface_sampler: sampler;

@group(0) @binding(11)
var palette_lut_sampler: sampler;

@group(1) @binding(0)
var<uniform> shadow_map: ShadowMapUniform;

@group(1) @binding(1)
var shadow_depth_tex: texture_depth_2d;

@group(1) @binding(2)
var shadow_sampler: sampler_comparison;

@group(1) @binding(4)
var env_cubemap_tex: texture_cube<f32>;

@group(1) @binding(5)
var planar_refl_tex: texture_2d<f32>;

@group(1) @binding(6)
var reflection_sampler: sampler;

const POISSON_DISK: array<vec2<f32>, 16> = array<vec2<f32>, 16>(
    vec2<f32>(-0.94201624, -0.39906216),
    vec2<f32>(0.94558609, -0.76890725),
    vec2<f32>(-0.09418410, -0.92938870),
    vec2<f32>(0.34495938, 0.29387760),
    vec2<f32>(-0.91588581, 0.45771432),
    vec2<f32>(-0.81544232, -0.87912464),
    vec2<f32>(-0.38277543, 0.27676845),
    vec2<f32>(0.97484398, 0.75648379),
    vec2<f32>(0.44323325, -0.97511554),
    vec2<f32>(0.53742981, -0.47373420),
    vec2<f32>(-0.26496911, -0.41893023),
    vec2<f32>(0.79197514, 0.19090188),
    vec2<f32>(-0.24188840, 0.99706507),
    vec2<f32>(-0.81409955, 0.91437590),
    vec2<f32>(0.19984126, 0.78641367),
    vec2<f32>(0.14383161, -0.14100790),
);

fn sample_shadow_pcf(world_pos: vec3<f32>, geom_n: vec3<f32>, ndl: f32, frag_xy: vec2<f32>) -> f32 {
    // Fail-closed guard (handles NaN safely); early-out is uniformity-safe because all shadow
    // reads use explicit mip-0 `textureSampleCompareLevel`.
    if (!(shadow_map.bias_params.w >= 0.5 && material.pbr.z >= 0.5 && ndl > 0.0)) {
        return 1.0;
    }
    let clamped_ndl = clamp(ndl, 0.0, 1.0);
    let normal_bias = shadow_map.bias_params.x * (1.0 - clamped_ndl * 0.65);
    let offset_pos = world_pos + geom_n * normal_bias;
    let ls = shadow_map.light_view_proj * vec4<f32>(offset_pos, 1.0);
    let valid_w = ls.w > 1e-6;
    let inv_w = 1.0 / select(1.0, ls.w, valid_w);
    let proj = ls.xyz * inv_w;
    let uv = vec2<f32>(proj.x * 0.5 + 0.5, 0.5 - proj.y * 0.5);
    let in_bounds = valid_w && uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0 && proj.z >= 0.0 && proj.z <= 1.0;
    if (!in_bounds) {
        return 1.0;
    }
    let depth_cmp = clamp(proj.z - shadow_map.bias_params.y, 0.0, 1.0);
    let shadow_strength = clamp(shadow_map.bias_params.z, 0.0, 1.0);
    let softness = clamp(shadow_map.sky_zenith.w, 0.0, 4.0);
    if (softness < 0.01) {
        let single = textureSampleCompareLevel(
            shadow_depth_tex,
            shadow_sampler,
            clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)),
            depth_cmp,
        );
        return mix(1.0 - shadow_strength, 1.0, single);
    }
    // 16-tap rotated Poisson disk PCF with grazing-angle penumbra widening (`C2a` / `X3`)
    var poisson = POISSON_DISK;
    let ign = fract(52.9829189 * fract(dot(frag_xy, vec2<f32>(0.06711056, 0.00583715))));
    let angle = ign * 6.2831853;
    let ca = cos(angle);
    let sa = sin(angle);
    let grazing_boost = 1.0 + (1.0 - clamped_ndl) * 0.45;
    let shadow_dim = vec2<f32>(max(textureDimensions(shadow_depth_tex), vec2<u32>(1u)));
    let radius = (vec2<f32>(1.5) / shadow_dim) * softness * grazing_boost;
    var vis = 0.0;
    for (var i: u32 = 0u; i < 16u; i = i + 1u) {
        let p = poisson[i];
        let rot = vec2<f32>(p.x * ca - p.y * sa, p.x * sa + p.y * ca);
        let sample_uv = clamp(uv + rot * radius, vec2<f32>(0.0), vec2<f32>(1.0));
        vis = vis + textureSampleCompareLevel(shadow_depth_tex, shadow_sampler, sample_uv, depth_cmp);
    }
    let pcf = vis / 16.0;
    return mix(1.0 - shadow_strength, 1.0, pcf);
}
