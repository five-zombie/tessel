// Screen-space depth-reconstructed Projected Decal shader (`C2e`, `AR3.3`).
// Renders back-faces of each decal's oriented bounding box (`[-1, 1]^3`) with depth test off,
// reconstructs exact world-space surface position from the 1x `Depth32Float` prepass texture,
// clips against the decal volume, fades grazing angles via view-space normal, supports both
// procedural weathering presets (`0=Crack, 1=Moss, 2=Stain, 3=Custom`) and custom uploaded
// RGBA image textures + tangent-space normal-map blending (`AR3.3`) with zero z-fighting.

struct DecalCameraUniform {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    inv_view: mat4x4<f32>,
    /// `[width, height, 1.0 / width, 1.0 / height]`
    viewport: vec4<f32>,
    /// `[light_dir.x, light_dir.y, light_dir.z, 0.0]`
    light_dir: vec4<f32>,
    /// `[ambient_intensity, key_intensity, 0.0, 0.0]`
    lighting_params: vec4<f32>,
};

struct GpuDecalEntry {
    box_world: mat4x4<f32>,
    inv_box_world: mat4x4<f32>,
    /// `[linear_r, linear_g, linear_b, opacity]`
    color_opacity: vec4<f32>,
    /// `[world_proj_axis.x, world_proj_axis.y, world_proj_axis.z, normal_fade]`
    proj_axis_fade: vec4<f32>,
    /// `[preset_id (0..=3), blend_id (0..=2), seed, 0]`
    params: vec4<u32>,
    /// `[has_custom_albedo (1/0), has_custom_normal (1/0), normal_strength (0..2), 0.0]` (`AR3.3`)
    normal_params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> decal_cam: DecalCameraUniform;

@group(0) @binding(1)
var<storage, read> decals: array<GpuDecalEntry>;

@group(0) @binding(2)
var depth_tex: texture_2d<f32>;

@group(0) @binding(3)
var normal_tex: texture_2d<f32>;

@group(1) @binding(0)
var decal_albedo_tex: texture_2d<f32>;

@group(1) @binding(1)
var decal_normal_tex: texture_2d<f32>;

@group(1) @binding(2)
var decal_sampler: sampler;

struct VertexIn {
    @location(0) local_pos: vec3<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) @interpolate(flat) decal_index: u32,
};

@vertex
fn vs_main(in: VertexIn, @builtin(instance_index) inst_idx: u32) -> VertexOut {
    let entry = decals[inst_idx];
    let world_pos = entry.box_world * vec4<f32>(in.local_pos, 1.0);
    var out: VertexOut;
    out.clip_pos = decal_cam.view_proj * world_pos;
    out.decal_index = inst_idx;
    return out;
}

fn hash21(p_in: vec2<f32>, seed: f32) -> f32 {
    let p = fract(p_in * vec2<f32>(123.34, 456.21) + vec2<f32>(seed * 0.137, seed * 0.293));
    let d = dot(p, p + vec2<f32>(45.32));
    return fract((p.x + d) * (p.y + d));
}

fn value_noise_2d(p: vec2<f32>, seed: f32) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = hash21(i, seed);
    let b = hash21(i + vec2<f32>(1.0, 0.0), seed);
    let c = hash21(i + vec2<f32>(0.0, 1.0), seed);
    let d = hash21(i + vec2<f32>(1.0, 1.0), seed);
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fbm_2d(p_in: vec2<f32>, seed: f32) -> f32 {
    var p = p_in;
    var sum = 0.0;
    var amp = 0.5;
    for (var i = 0u; i < 4u; i = i + 1u) {
        sum = sum + amp * value_noise_2d(p, seed + f32(i) * 17.3);
        p = p * 2.03 + vec2<f32>(13.1, 7.7);
        amp = amp * 0.5;
    }
    return sum;
}

/// Evaluates cellular crack edge distance (returns 1.0 along sharp crack veins, 0.0 away).
fn eval_crack_pattern(uv: vec2<f32>, seed: f32) -> vec2<f32> {
    let centered = uv * 2.0 - vec2<f32>(1.0);
    let radial = 1.0 - smoothstep(0.35, 0.98, length(centered));
    if (radial <= 1e-4) {
        return vec2<f32>(0.0, 0.0);
    }

    // Domain-warp coordinates for jagged stone fracture lines.
    let warp = vec2<f32>(
        fbm_2d(uv * 4.5, seed + 1.0) - 0.5,
        fbm_2d(uv * 4.5 + vec2<f32>(5.2, 1.3), seed + 9.0) - 0.5,
    );
    let p = (uv + warp * 0.22) * 3.8;
    let ip = floor(p);
    let fp = fract(p);

    var d1 = 8.0;
    var d2 = 8.0;
    for (var oy = -1; oy <= 1; oy = oy + 1) {
        for (var ox = -1; ox <= 1; ox = ox + 1) {
            let cell = vec2<f32>(f32(ox), f32(oy));
            let rnd = vec2<f32>(
                hash21(ip + cell, seed + 3.1),
                hash21(ip + cell + vec2<f32>(19.7, 31.3), seed + 7.7),
            );
            let diff = cell + rnd - fp;
            let dist = length(diff);
            if (dist < d1) {
                d2 = d1;
                d1 = dist;
            } else if (dist < d2) {
                d2 = dist;
            }
        }
    }
    let ridge = d2 - d1;
    let main_crack = 1.0 - smoothstep(0.03, 0.12, ridge);
    let secondary = (1.0 - smoothstep(0.02, 0.16, abs(fbm_2d(uv * 9.0 + warp, seed + 21.0) - 0.5))) * 0.65;
    let mask = clamp(max(main_crack, secondary) * radial, 0.0, 1.0);
    let shade = mix(0.65, 1.0, main_crack);
    return vec2<f32>(mask, shade);
}

/// Evaluates organic blotchy moss/lichen coverage and color variation.
fn eval_moss_pattern(uv: vec2<f32>, seed: f32) -> vec2<f32> {
    let centered = uv * 2.0 - vec2<f32>(1.0);
    let radial = 1.0 - smoothstep(0.25, 0.98, length(centered));
    let n_coarse = fbm_2d(uv * 4.2, seed + 2.0);
    let n_fine = fbm_2d(uv * 11.5, seed + 19.0);
    let coverage = n_coarse * 0.72 + n_fine * 0.28;
    let mask = smoothstep(0.32, 0.64, coverage * (0.45 + 0.75 * radial)) * radial;
    let variation = clamp(0.75 + 0.5 * n_fine, 0.6, 1.25);
    return vec2<f32>(mask, variation);
}

/// Evaluates gravity-streaked water/grime stain with top concentration and drip trails.
fn eval_stain_pattern(uv: vec2<f32>, seed: f32) -> vec2<f32> {
    let edge_x = 1.0 - smoothstep(0.35, 0.98, abs(uv.x * 2.0 - 1.0));
    let top_fade = smoothstep(0.0, 0.16, uv.y);
    let drip_noise = fbm_2d(vec2<f32>(uv.x * 9.5, uv.y * 2.2), seed + 5.0);
    let fine_grime = fbm_2d(uv * 7.5, seed + 14.0);
    let bottom_limit = 0.45 + 0.52 * drip_noise;
    let bottom_fade = 1.0 - smoothstep(bottom_limit - 0.28, bottom_limit, uv.y);
    let streaks = smoothstep(0.25, 0.75, drip_noise * 0.65 + fine_grime * 0.35);
    let mask = clamp(edge_x * top_fade * bottom_fade * (0.45 + 0.55 * streaks), 0.0, 1.0);
    let variation = mix(0.8, 1.15, fine_grime);
    return vec2<f32>(mask, variation);
}

/// Evaluates soft-feathered custom weathering patch.
fn eval_custom_pattern(uv: vec2<f32>, seed: f32) -> vec2<f32> {
    let centered = uv * 2.0 - vec2<f32>(1.0);
    let box_dist = max(abs(centered.x), abs(centered.y));
    let edge = 1.0 - smoothstep(0.72, 0.99, box_dist);
    let grain = 0.88 + 0.24 * fbm_2d(uv * 6.0, seed + 3.0);
    return vec2<f32>(edge, grain);
}

fn decode_depth_rgba8(packed: vec4<f32>) -> f32 {
    let b = vec4<u32>(round(clamp(packed, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    let bits = b.x | (b.y << 8u) | (b.z << 16u) | (b.w << 24u);
    return bitcast<f32>(bits);
}

fn reconstruct_world_pos(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let world_h = decal_cam.inv_view_proj * ndc;
    let safe_w = select(1.0, world_h.w, abs(world_h.w) > 1e-6);
    return world_h.xyz / safe_w;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(max(i32(decal_cam.viewport.x), 1), max(i32(decal_cam.viewport.y), 1));
    let px = clamp(vec2<i32>(in.clip_pos.xy), vec2<i32>(0), dims - vec2<i32>(1));

    let gbuf_n = textureLoad(normal_tex, px, 0);
    if (gbuf_n.w < 0.5) {
        discard;
    }
    let depth = decode_depth_rgba8(textureLoad(depth_tex, px, 0));
    if (depth >= 0.99999) {
        discard;
    }

    let entry = decals[in.decal_index];
    let screen_uv = (vec2<f32>(px) + vec2<f32>(0.5)) * decal_cam.viewport.zw;
    let world_pos = reconstruct_world_pos(screen_uv, depth);
    let local_p = (entry.inv_box_world * vec4<f32>(world_pos, 1.0)).xyz;

    if (abs(local_p.x) > 1.0 || abs(local_p.y) > 1.0 || abs(local_p.z) > 1.0) {
        discard;
    }

    // Reconstruct world-space surface normal from 1x view-space normal prepass.
    let view_n_len = length(gbuf_n.xyz);
    let view_n = select(
        vec3<f32>(0.0, 0.0, 1.0),
        gbuf_n.xyz / max(view_n_len, 1e-5),
        view_n_len > 1e-5,
    );
    let world_n_raw = (decal_cam.inv_view * vec4<f32>(view_n, 0.0)).xyz;
    let world_n_len = length(world_n_raw);
    let world_n = select(
        vec3<f32>(0.0, 1.0, 0.0),
        world_n_raw / max(world_n_len, 1e-5),
        world_n_len > 1e-5,
    );

    // Smooth depth fade at box +/-Z caps and normal-angle fade on grazing surfaces.
    let z_fade = 1.0 - smoothstep(0.72, 1.0, abs(local_p.z));
    let proj_axis = entry.proj_axis_fade.xyz;
    let normal_fade_cutoff = entry.proj_axis_fade.w;
    let ndot = abs(dot(world_n, proj_axis));
    let angle_fade = smoothstep(normal_fade_cutoff, min(normal_fade_cutoff + 0.25, 1.0), ndot);

    let uv = vec2<f32>(local_p.x * 0.5 + 0.5, 0.5 - local_p.y * 0.5);
    let preset_id = entry.params.x;
    let blend_id = entry.params.y;
    let seed = f32(entry.params.z % 4096u);
    let has_custom_albedo = entry.normal_params.x > 0.5;
    let has_custom_normal = entry.normal_params.y > 0.5;
    let normal_strength = clamp(entry.normal_params.z, 0.0, 2.0);

    var mask_val = 0.0;
    var base_col = entry.color_opacity.xyz;
    if (has_custom_albedo) {
        let tex_col = textureSampleLevel(decal_albedo_tex, decal_sampler, uv, 0.0);
        mask_val = clamp(tex_col.a, 0.0, 1.0);
        base_col = clamp(entry.color_opacity.xyz * tex_col.rgb, vec3<f32>(0.0), vec3<f32>(4.0));
    } else {
        var pat = vec2<f32>(0.0, 1.0);
        if (preset_id == 0u) {
            pat = eval_crack_pattern(uv, seed);
        } else if (preset_id == 1u) {
            pat = eval_moss_pattern(uv, seed);
        } else if (preset_id == 2u) {
            pat = eval_stain_pattern(uv, seed);
        } else {
            pat = eval_custom_pattern(uv, seed);
        }
        mask_val = pat.x;
        base_col = clamp(entry.color_opacity.xyz * pat.y, vec3<f32>(0.0), vec3<f32>(4.0));
    }

    let alpha = clamp(mask_val * entry.color_opacity.w * z_fade * angle_fade, 0.0, 1.0);
    if (alpha <= 1e-3) {
        discard;
    }

    // Tangent-space normal-map blending onto the reconstructed surface normal (`AR3.3`).
    var shade_n = world_n;
    if (normal_strength > 1e-4) {
        let raw_t = (entry.box_world * vec4<f32>(1.0, 0.0, 0.0, 0.0)).xyz;
        let ortho_t = raw_t - world_n * dot(world_n, raw_t);
        let fallback_up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(world_n.y) > 0.95);
        let fallback_t = cross(fallback_up, world_n);
        let t_len = length(ortho_t);
        let t_dir = select(
            normalize(fallback_t),
            ortho_t / max(t_len, 1e-5),
            t_len > 1e-4,
        );
        let b_dir = normalize(cross(world_n, t_dir));

        if (has_custom_normal) {
            let ts_raw = textureSampleLevel(decal_normal_tex, decal_sampler, uv, 0.0).xyz * 2.0 - vec3<f32>(1.0);
            let perturbed = t_dir * (ts_raw.x * normal_strength)
                + b_dir * (ts_raw.y * normal_strength)
                + world_n * max(ts_raw.z, 0.05);
            let p_len = length(perturbed);
            shade_n = select(world_n, perturbed / max(p_len, 1e-5), p_len > 1e-5);
        } else {
            // Procedural finite-difference height bump along decal UV axes.
            let eps = 0.012;
            let uv_u = clamp(uv + vec2<f32>(eps, 0.0), vec2<f32>(0.0), vec2<f32>(1.0));
            let uv_v = clamp(uv + vec2<f32>(0.0, eps), vec2<f32>(0.0), vec2<f32>(1.0));
            var hu = mask_val;
            var hv = mask_val;
            if (preset_id == 0u) {
                hu = eval_crack_pattern(uv_u, seed).x;
                hv = eval_crack_pattern(uv_v, seed).x;
            } else if (preset_id == 1u) {
                hu = eval_moss_pattern(uv_u, seed).x;
                hv = eval_moss_pattern(uv_v, seed).x;
            } else if (preset_id == 2u) {
                hu = eval_stain_pattern(uv_u, seed).x;
                hv = eval_stain_pattern(uv_v, seed).x;
            } else {
                hu = eval_custom_pattern(uv_u, seed).x;
                hv = eval_custom_pattern(uv_v, seed).x;
            }
            let dhu = clamp((mask_val - hu) * 2.2 * normal_strength, -1.5, 1.5);
            let dhv = clamp((mask_val - hv) * 2.2 * normal_strength, -1.5, 1.5);
            let perturbed = world_n + t_dir * dhu + b_dir * dhv;
            let p_len = length(perturbed);
            shade_n = select(world_n, perturbed / max(p_len, 1e-5), p_len > 1e-5);
        }
    }

    // Blend mode 1 (`Multiply`) uses hardware Dst*Src blend: return `mix(1.0, albedo, alpha)`.
    if (blend_id == 1u) {
        let mul_factor = mix(vec3<f32>(1.0), clamp(base_col, vec3<f32>(0.0), vec3<f32>(1.0)), alpha);
        return vec4<f32>(mul_factor, 1.0);
    }

    // Blend mode 2 (`Additive`): emit un-darkened glow/highlight scaled by alpha.
    if (blend_id == 2u) {
        return vec4<f32>(base_col, alpha);
    }

    // Blend mode 0 (`Alpha`): shade decal softly with scene key light + ambient using the
    // normal-blended surface normal so decal relief responds naturally to directional lighting.
    let light_dir = normalize(decal_cam.light_dir.xyz);
    let ndl = max(dot(shade_n, light_dir), 0.0);
    let ambient = max(decal_cam.lighting_params.x, 0.18);
    let key = max(decal_cam.lighting_params.y, 0.55);
    let lit = base_col * (ambient + key * ndl);
    return vec4<f32>(lit, alpha);
}
