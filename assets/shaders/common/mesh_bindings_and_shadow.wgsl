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

@group(0) @binding(12)
var lightmap_tex: texture_2d<f32>;

@group(1) @binding(0)
var<uniform> shadow_map: ShadowMapUniform;

@group(1) @binding(1)
var shadow_depth_tex: texture_depth_2d_array;

@group(1) @binding(2)
var shadow_sampler: sampler_comparison;

@group(1) @binding(4)
var env_cubemap_tex: texture_cube<f32>;

@group(1) @binding(5)
var planar_refl_tex: texture_2d<f32>;

@group(1) @binding(6)
var reflection_sampler: sampler;

@group(1) @binding(7)
var ssao_ao_tex: texture_2d<f32>;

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

fn sample_shadow_layer_pcf(
    world_pos: vec3<f32>,
    geom_n: vec3<f32>,
    clamped_ndl: f32,
    frag_xy: vec2<f32>,
    light_vp: mat4x4<f32>,
    normal_bias_base: f32,
    depth_bias_base: f32,
    layer_idx: i32,
) -> vec2<f32> {
    let normal_bias = normal_bias_base * (1.0 - clamped_ndl * 0.65);
    let offset_pos = world_pos + geom_n * normal_bias;
    let ls = light_vp * vec4<f32>(offset_pos, 1.0);
    let valid_w = ls.w > 1e-6;
    let inv_w = 1.0 / select(1.0, ls.w, valid_w);
    let proj = ls.xyz * inv_w;
    let uv = vec2<f32>(proj.x * 0.5 + 0.5, 0.5 - proj.y * 0.5);
    let in_bounds = valid_w && uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0 && proj.z >= 0.0 && proj.z <= 1.0;
    if (!in_bounds) {
        return vec2<f32>(1.0, 0.0);
    }
    let depth_cmp = clamp(proj.z - depth_bias_base, 0.0, 1.0);
    let shadow_strength = clamp(shadow_map.bias_params.z, 0.0, 1.0);
    let softness = clamp(shadow_map.sky_zenith.w, 0.0, 4.0);
    if (softness < 0.01) {
        let single = textureSampleCompareLevel(
            shadow_depth_tex,
            shadow_sampler,
            clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)),
            layer_idx,
            depth_cmp,
        );
        return vec2<f32>(mix(1.0 - shadow_strength, 1.0, single), 1.0);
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
        vis = vis + textureSampleCompareLevel(shadow_depth_tex, shadow_sampler, sample_uv, layer_idx, depth_cmp);
    }
    let pcf = vis / 16.0;
    return vec2<f32>(mix(1.0 - shadow_strength, 1.0, pcf), 1.0);
}

fn sample_shadow_pcf(world_pos: vec3<f32>, geom_n: vec3<f32>, ndl: f32, frag_xy: vec2<f32>) -> f32 {
    // Fail-closed guard (handles NaN safely); early-out is uniformity-safe because all shadow
    // reads use explicit mip-0 `textureSampleCompareLevel`.
    if (!(shadow_map.bias_params.w >= 0.5 && material.pbr.z >= 0.5 && ndl > 0.0)) {
        return 1.0;
    }
    let clamped_ndl = clamp(ndl, 0.0, 1.0);
    // Single-frustum fast path when 2-cascade split is disabled.
    if (shadow_map.cascade_params.x < 0.5) {
        return sample_shadow_layer_pcf(
            world_pos,
            geom_n,
            clamped_ndl,
            frag_xy,
            shadow_map.light_view_proj,
            shadow_map.bias_params.x,
            shadow_map.bias_params.y,
            0,
        ).x;
    }

    // 2-cascade Near (`0..split_m`, layer 0) + Mid (`0..45m`, layer 1) split with smooth blend band (`AR3.1`).
    let cam_dist = length(camera.camera_pos.xyz - world_pos);
    let split_m = max(shadow_map.cascade_params.y, 1.0);
    let blend_start = split_m * 0.82;
    if (cam_dist <= split_m) {
        let near_res = sample_shadow_layer_pcf(
            world_pos,
            geom_n,
            clamped_ndl,
            frag_xy,
            shadow_map.light_view_proj,
            shadow_map.bias_params.x,
            shadow_map.bias_params.y,
            0,
        );
        if (near_res.y > 0.5) {
            if (cam_dist > blend_start) {
                let mid_res = sample_shadow_layer_pcf(
                    world_pos,
                    geom_n,
                    clamped_ndl,
                    frag_xy,
                    shadow_map.light_view_proj_mid,
                    shadow_map.cascade_params.z,
                    shadow_map.cascade_params.w,
                    1,
                );
                let t = smoothstep(blend_start, split_m, cam_dist);
                return mix(near_res.x, mid_res.x, t * mid_res.y);
            }
            return near_res.x;
        }
    }
    return sample_shadow_layer_pcf(
        world_pos,
        geom_n,
        clamped_ndl,
        frag_xy,
        shadow_map.light_view_proj_mid,
        shadow_map.cascade_params.z,
        shadow_map.cascade_params.w,
        1,
    ).x;
}

fn eval_triplanar_weights(geom_n: vec3<f32>, sharpness: f32) -> vec3<f32> {
    let w = pow(max(abs(geom_n), vec3<f32>(1e-4)), vec3<f32>(max(sharpness, 1.0)));
    return w / max(w.x + w.y + w.z, 1e-5);
}

fn sample_triplanar_albedo(
    tri_pos: vec3<f32>,
    tri_w: vec3<f32>,
    dpdx_x: vec2<f32>,
    dpdy_x: vec2<f32>,
    dpdx_y: vec2<f32>,
    dpdy_y: vec2<f32>,
    dpdx_z: vec2<f32>,
    dpdy_z: vec2<f32>,
) -> vec4<f32> {
    let sx = textureSampleGrad(palette_tex, palette_sampler, tri_pos.zy, dpdx_x, dpdy_x);
    let sy = textureSampleGrad(palette_tex, palette_sampler, tri_pos.xz, dpdx_y, dpdy_y);
    let sz = textureSampleGrad(palette_tex, palette_sampler, tri_pos.xy, dpdx_z, dpdy_z);
    return sx * tri_w.x + sy * tri_w.y + sz * tri_w.z;
}

fn sample_triplanar_normal_whiteout(
    tri_pos: vec3<f32>,
    geom_n: vec3<f32>,
    tri_w: vec3<f32>,
    dpdx_x: vec2<f32>,
    dpdy_x: vec2<f32>,
    dpdx_y: vec2<f32>,
    dpdy_y: vec2<f32>,
    dpdx_z: vec2<f32>,
    dpdy_z: vec2<f32>,
) -> vec3<f32> {
    let tnx = textureSampleGrad(normal_tex, surface_sampler, tri_pos.zy, dpdx_x, dpdy_x).xyz * 2.0 - vec3<f32>(1.0);
    let tny = textureSampleGrad(normal_tex, surface_sampler, tri_pos.xz, dpdx_y, dpdy_y).xyz * 2.0 - vec3<f32>(1.0);
    let tnz = textureSampleGrad(normal_tex, surface_sampler, tri_pos.xy, dpdx_z, dpdy_z).xyz * 2.0 - vec3<f32>(1.0);
    let nx = vec3<f32>(abs(tnx.z) * geom_n.x, tnx.y + geom_n.y, tnx.x + geom_n.z);
    let ny = vec3<f32>(tny.x + geom_n.x, abs(tny.z) * geom_n.y, tny.y + geom_n.z);
    let nz = vec3<f32>(tnz.x + geom_n.x, tnz.y + geom_n.y, abs(tnz.z) * geom_n.z);
    let blended = nx * tri_w.x + ny * tri_w.y + nz * tri_w.z;
    let len = length(blended);
    return select(geom_n, blended / max(len, 1e-5), len > 1e-5);
}
