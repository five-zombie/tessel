// Composed by `tessel-render::shaders::glass_3d_wgsl` with:
// `common/camera_uniform.wgsl`, `common/shadow_map_uniform.wgsl`,
// `common/mesh_bindings_and_shadow.wgsl`, `common/model_transform.wgsl`.

@group(2) @binding(0)
var<storage, read> model_matrices: array<GpuModelMatrix>;

@group(3) @binding(0)
var opaque_copy_tex: texture_2d<f32>;

@group(3) @binding(1)
var opaque_sampler: sampler;

@group(3) @binding(2)
var opaque_depth_tex: texture_2d<f32>;

fn decode_depth_rgba8(packed: vec4<f32>) -> f32 {
    let b = vec4<u32>(round(clamp(packed, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    let bits = b.x | (b.y << 8u) | (b.z << 16u) | (b.w << 24u);
    return select(bitcast<f32>(bits), 1.0, bits == 0u);
}

fn sample_min_opaque_depth(uv: vec2<f32>) -> f32 {
    let dims_i = vec2<i32>(textureDimensions(opaque_depth_tex));
    let max_coord = max(dims_i - vec2<i32>(1), vec2<i32>(0));
    let fpos = uv * vec2<f32>(dims_i) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(fpos));
    let p00 = clamp(base, vec2<i32>(0), max_coord);
    let p10 = clamp(base + vec2<i32>(1, 0), vec2<i32>(0), max_coord);
    let p01 = clamp(base + vec2<i32>(0, 1), vec2<i32>(0), max_coord);
    let p11 = clamp(base + vec2<i32>(1, 1), vec2<i32>(0), max_coord);
    let d00 = decode_depth_rgba8(textureLoad(opaque_depth_tex, p00, 0));
    let d10 = decode_depth_rgba8(textureLoad(opaque_depth_tex, p10, 0));
    let d01 = decode_depth_rgba8(textureLoad(opaque_depth_tex, p01, 0));
    let d11 = decode_depth_rgba8(textureLoad(opaque_depth_tex, p11, 0));
    return min(min(d00, d10), min(d01, d11));
}

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal_ao: vec4<f32>,
    @location(2) tangent: vec4<f32>,
    @location(4) palette_uv: vec2<f32>,
    @location(5) surface_uv: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) palette_uv: vec2<f32>,
    @location(3) ao: f32,
    @location(4) tangent: vec4<f32>,
    @location(5) surface_uv: vec2<f32>,
    @location(6) det_negative: f32,
    @location(7) local_pos: vec3<f32>,
    @location(8) local_normal: vec3<f32>,
    @location(9) @interpolate(flat) local_axis_x: vec3<f32>,
    @location(10) @interpolate(flat) local_axis_y: vec3<f32>,
    @location(11) @interpolate(flat) local_axis_z: vec3<f32>,
};

@vertex
fn vs_main(in: VertexIn, inst: InstanceIn) -> VertexOut {
    let base_model = model_matrices[inst.model_index].model;
    let world_mat = compose_instance_world_matrix(base_model, inst);
    let bb_mode = material.billboard_params.x;

    var world_pos: vec3<f32>;
    var world_n: vec3<f32>;
    var world_t: vec3<f32>;
    var det_neg: f32;
    var local_axis_x: vec3<f32>;
    var local_axis_y: vec3<f32>;
    var local_axis_z: vec3<f32>;
    if (bb_mode > 0.5) {
        let pivot = world_mat[3].xyz;
        let sx = max(length(world_mat[0].xyz), 1e-5);
        let sy = max(length(world_mat[1].xyz), 1e-5);
        let sz = max(length(world_mat[2].xyz), 1e-5);
        let basis = eval_billboard_basis(bb_mode, pivot, camera.camera_pos.xyz);
        let scaled_local = vec3<f32>(in.position.x * sx, in.position.y * sy, in.position.z * sz);
        world_pos = pivot + basis * scaled_local;
        let n_raw = basis * in.normal_ao.xyz;
        let n_len = length(n_raw);
        world_n = select(basis[2], n_raw / max(n_len, 1e-5), n_len > 1e-5);
        let t_raw = basis * in.tangent.xyz;
        let t_len = length(t_raw);
        world_t = select(basis[0], t_raw / max(t_len, 1e-5), t_len > 1e-5);
        det_neg = 0.0;
        local_axis_x = basis[0];
        local_axis_y = basis[1];
        local_axis_z = basis[2];
    } else {
        world_pos = (world_mat * vec4<f32>(in.position, 1.0)).xyz;
        world_n = transform_world_normal(world_mat, in.normal_ao.xyz);
        det_neg = world_matrix_det_negative(world_mat);
        world_t = transform_world_tangent(world_mat, in.tangent.xyz);
        local_axis_x = transform_world_normal(world_mat, vec3<f32>(1.0, 0.0, 0.0));
        local_axis_y = transform_world_normal(world_mat, vec3<f32>(0.0, 1.0, 0.0));
        local_axis_z = transform_world_normal(world_mat, vec3<f32>(0.0, 0.0, 1.0));
    }
    let handedness = in.tangent.w * select(1.0, -1.0, det_neg > 0.5);

    var out: VertexOut;
    out.clip_pos = camera.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.normal = world_n;
    out.palette_uv = in.palette_uv;
    out.ao = max(in.normal_ao.w, 0.0);
    out.tangent = vec4<f32>(world_t, handedness);
    out.surface_uv = in.surface_uv;
    out.det_negative = det_neg;
    out.local_pos = in.position;
    out.local_normal = in.normal_ao.xyz;
    out.local_axis_x = local_axis_x;
    out.local_axis_y = local_axis_y;
    out.local_axis_z = local_axis_z;
    return out;
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    // Explicit screen-space UV & world-space triplanar derivatives computed in uniform control flow (`C2d`, `C3a`).
    let dpdx_pal = dpdx(in.palette_uv);
    let dpdy_pal = dpdy(in.palette_uv);
    let dpdx_surf = dpdx(in.surface_uv);
    let dpdy_surf = dpdy(in.surface_uv);
    let tri_scale = material.triplanar_params.x;
    let use_local_tri = material.billboard_params.y > 0.5;
    let tri_source_pos = select(in.world_pos, in.local_pos, use_local_tri);
    let tri_pos = tri_source_pos * max(tri_scale, 0.001);
    let dpdx_tri_x = dpdx(tri_pos.zy);
    let dpdy_tri_x = dpdy(tri_pos.zy);
    let dpdx_tri_y = dpdx(tri_pos.xz);
    let dpdy_tri_y = dpdy(tri_pos.xz);
    let dpdx_tri_z = dpdx(tri_pos.xy);
    let dpdy_tri_z = dpdy(tri_pos.xy);

    if (dot(camera.section_plane.xyz, camera.section_plane.xyz) > 0.25
        && dot(in.world_pos, camera.section_plane.xyz) + camera.section_plane.w < 0.0)
    {
        discard;
    }

    let raw_n_len = length(in.normal);
    let raw_n = select(vec3<f32>(0.0, 1.0, 0.0), in.normal / max(raw_n_len, 1e-5), raw_n_len > 1e-5);
    let eff_front = select(front_facing, !front_facing, in.det_negative > 0.5);
    let geom_n = select(-raw_n, raw_n, eff_front);
    let raw_ln_len = length(in.local_normal);
    let raw_ln = select(vec3<f32>(0.0, 1.0, 0.0), in.local_normal / max(raw_ln_len, 1e-5), raw_ln_len > 1e-5);
    let local_geom_n = select(-raw_ln, raw_ln, eff_front);
    let tri_basis_n = select(geom_n, local_geom_n, use_local_tri);
    let tri_w = eval_triplanar_weights(tri_basis_n, material.triplanar_params.y);

    var sampled_rgba: vec4<f32>;
    if (tri_scale > 0.0 && material.triplanar_params.z > 0.5) {
        sampled_rgba = sample_triplanar_albedo(
            tri_pos,
            tri_w,
            dpdx_tri_x,
            dpdy_tri_x,
            dpdx_tri_y,
            dpdy_tri_y,
            dpdx_tri_z,
            dpdy_tri_z,
        );
    } else {
        sampled_rgba = textureSampleGrad(palette_tex, palette_sampler, in.palette_uv, dpdx_pal, dpdy_pal);
    }
    let alpha_cutoff = material.pbr.w;
    if (alpha_cutoff > 0.0 && sampled_rgba.a < alpha_cutoff) {
        discard;
    }
    let base_color = sampled_rgba.rgb;

    let use_lut = material.hdr_flags.y > 0.5;
    let lut0 = textureSampleLevel(palette_mat_tex, palette_lut_sampler, vec2<f32>(in.palette_uv.x, 0.125), 0.0);
    let lut1 = textureSampleLevel(palette_mat_tex, palette_lut_sampler, vec2<f32>(in.palette_uv.x, 0.375), 0.0);
    let lut2 = textureSampleLevel(palette_mat_tex, palette_lut_sampler, vec2<f32>(in.palette_uv.x, 0.625), 0.0);
    let lut3 = textureSampleLevel(palette_mat_tex, palette_lut_sampler, vec2<f32>(in.palette_uv.x, 0.875), 0.0);
    let use_c2b_lut = use_lut && material.dissolve_params.w < 0.5;
    let wrap_sss_strength = clamp(select(material.sss_params.w, lut1.g, use_c2b_lut), 0.0, 1.0);
    let sss_tint = clamp(select(material.sss_params.rgb, lut2.rgb, use_c2b_lut), vec3<f32>(0.0), vec3<f32>(1.0));
    let fresnel_fade_power = clamp(select(material.dissolve_params.x, lut1.b, use_c2b_lut), 0.0, 8.0);
    let dissolve_noise_scale = clamp(select(material.dissolve_params.y, lut2.a, use_c2b_lut), 0.5, 64.0);
    let dissolve_threshold = clamp(select(material.dissolve_params.z, lut1.a, use_c2b_lut), 0.0, 1.0);
    let dissolve_edge_hdr = select(material.dissolve_edge_params.rgb, lut3.rgb, use_c2b_lut);
    let dissolve_edge_width = clamp(select(material.dissolve_edge_params.w, lut3.a, use_c2b_lut), 0.0, 0.5);

    var dissolve_alpha = 1.0;
    var dissolve_burn_emissive = vec3<f32>(0.0);
    if (dissolve_threshold > 1e-4) {
        let noise_val = fbm_dissolve_noise(in.world_pos, dissolve_noise_scale);
        if (dissolve_threshold >= 0.9999 || noise_val < dissolve_threshold) {
            discard;
        }
        dissolve_alpha = smoothstep(dissolve_threshold, min(dissolve_threshold + 0.08, 1.0), noise_val);
        dissolve_burn_emissive = eval_dissolve_burn_edge(
            noise_val,
            dissolve_threshold,
            dissolve_edge_width,
            dissolve_edge_hdr,
        );
    }

    let roughness = clamp(select(material.pbr.y, lut0.r, use_lut), 0.05, 1.0);
    let metallic = clamp(select(material.pbr.x, lut0.g, use_lut), 0.0, 1.0);
    let emissive_rgb = select(
        material.emissive.rgb * max(material.hdr_flags.x, 0.0),
        base_color * max(lut0.b, 0.0),
        use_lut,
    ) + dissolve_burn_emissive;
    let transmission = clamp(select(material.hdr_flags.z, lut0.a, use_lut), 0.0, 1.0);
    let lut_ior_raw = lut1.r;
    let ior = clamp(select(material.hdr_flags.w, abs(lut_ior_raw), use_lut), 1.0, 2.5);
    let thin_walled = select(material.billboard_params.z > 0.5, lut_ior_raw < 0.0, use_lut);

    let view_vec = camera.camera_pos.xyz - in.world_pos;
    let cam_dist = length(view_vec);
    let view_dir = view_vec / max(cam_dist, 1e-4);

    var shade_n = geom_n;

    let has_lightmap = material.lightmap_params.x > 0.5;
    let lm_rgb = textureSampleGrad(lightmap_tex, surface_sampler, in.surface_uv, dpdx_surf, dpdy_surf).rgb * max(material.lightmap_params.y, 0.0);

    var lit: vec3<f32>;
    var thin_alpha_scale = 1.0;
    if (material.emissive.w > 0.5) {
        let unlit_base = select(base_color, base_color * lm_rgb, has_lightmap);
        lit = unlit_base + emissive_rgb;
    } else {
        var n = geom_n;
        if (tri_scale > 0.0 && material.triplanar_params.w > 0.5) {
            let tri_n = sample_triplanar_normal_whiteout(
                tri_pos,
                tri_basis_n,
                tri_w,
                dpdx_tri_x,
                dpdy_tri_x,
                dpdx_tri_y,
                dpdy_tri_y,
                dpdx_tri_z,
                dpdy_tri_z,
            );
            if (use_local_tri) {
                let wn_raw = in.local_axis_x * tri_n.x + in.local_axis_y * tri_n.y + in.local_axis_z * tri_n.z;
                let wn_len = length(wn_raw);
                n = select(geom_n, wn_raw / max(wn_len, 1e-5), wn_len > 1e-5);
            } else {
                n = tri_n;
            }
        } else {
            let t_raw = in.tangent.xyz - geom_n * dot(geom_n, in.tangent.xyz);
            let t_len = length(t_raw);
            let sampled_n = textureSampleGrad(normal_tex, surface_sampler, in.surface_uv, dpdx_surf, dpdy_surf).xyz * 2.0 - vec3<f32>(1.0);
            if (t_len > 1e-5) {
                let t_dir = t_raw / t_len;
                let b_raw = cross(geom_n, t_dir);
                let b_len = length(b_raw);
                if (b_len > 1e-5) {
                    let b_dir = (b_raw / b_len) * in.tangent.w;
                    let n_raw = t_dir * sampled_n.x + b_dir * sampled_n.y + geom_n * sampled_n.z;
                    let n_len = length(n_raw);
                    if (n_len > 1e-5) {
                        n = n_raw / n_len;
                    }
                }
            }
        }
        shade_n = n;

        let raw_key_len = length(camera.light_dir.xyz);
        let key_dir = select(vec3<f32>(0.4, 0.8, 0.4), camera.light_dir.xyz / max(raw_key_len, 1e-5), raw_key_len > 1e-5);
        let h_raw = key_dir + view_dir;
        let h_len = length(h_raw);
        let half_vec = select(n, h_raw / max(h_len, 1e-5), h_len > 1e-5);

        // Build view-aligned screen basis for normal-driven screen-space refraction offset
        let world_up = vec3<f32>(0.0, 1.0, 0.0);
        let cam_right_raw = cross(world_up, view_dir);
        let cam_right = select(
            vec3<f32>(1.0, 0.0, 0.0),
            normalize(cam_right_raw),
            length(cam_right_raw) > 1e-4,
        );
        let cam_up = normalize(cross(view_dir, cam_right));

        let glass_depth = in.clip_pos.z;
        let depth_bias = 2e-4;
        let dims = vec2<f32>(textureDimensions(opaque_copy_tex));
        let screen_uv = clamp(in.clip_pos.xy / max(dims, vec2<f32>(1.0)), vec2<f32>(0.001), vec2<f32>(0.999));
        let dist_atten = 1.0 / max(cam_dist * 0.25, 1.0);
        let refract_scale = select(
            clamp((ior - 1.0) * 0.045 * transmission * dist_atten, 0.0, 0.08),
            0.0,
            thin_walled,
        );
        let refract_offset = vec2<f32>(dot(n, cam_right), -dot(n, cam_up)) * refract_scale;
        let candidate_uv = clamp(screen_uv + refract_offset, vec2<f32>(0.001), vec2<f32>(0.999));
        let candidate_depth = sample_min_opaque_depth(candidate_uv);
        let refract_occluded = !thin_walled && (candidate_depth < (glass_depth - depth_bias));
        let sample_uv = select(candidate_uv, screen_uv, refract_occluded);
        var bg_hdr = max(textureSampleLevel(opaque_copy_tex, opaque_sampler, sample_uv, 0.0).rgb, vec3<f32>(0.0));

        // Depth-rejected frosted background diffusion for rough volumetric glass (never bleeds foreground occluders).
        if (!thin_walled && roughness > 0.12 && transmission > 0.05) {
            let blur_px = clamp((roughness - 0.12) * 10.0, 0.0, 6.0);
            let texel = blur_px / max(dims, vec2<f32>(1.0));
            var accum = bg_hdr * 2.0;
            var w_sum = 2.0;
            var tap_offsets = array<vec2<f32>, 4>(
                vec2<f32>(texel.x, 0.0),
                vec2<f32>(-texel.x, 0.0),
                vec2<f32>(0.0, texel.y),
                vec2<f32>(0.0, -texel.y),
            );
            for (var ti = 0u; ti < 4u; ti = ti + 1u) {
                let tap_uv = clamp(sample_uv + tap_offsets[ti], vec2<f32>(0.001), vec2<f32>(0.999));
                let tap_depth = sample_min_opaque_depth(tap_uv);
                if (tap_depth >= (glass_depth - depth_bias)) {
                    accum = accum + max(textureSampleLevel(opaque_copy_tex, opaque_sampler, tap_uv, 0.0).rgb, vec3<f32>(0.0));
                    w_sum = w_sum + 1.0;
                }
            }
            bg_hdr = accum / max(w_sum, 1.0);
        }

        // Physically grounded Schlick Fresnel reflection from dielectric IOR (F0 ~= 0.04 at IOR=1.5)
        let r0_root = (ior - 1.0) / max(ior + 1.0, 1e-4);
        let f0 = clamp(r0_root * r0_root, 0.03, 0.98);
        let ndv = max(dot(n, view_dir), 0.0);
        let grazing_pow = pow(1.0 - ndv, 5.0);
        let fresnel = clamp(f0 + (1.0 - f0) * grazing_pow, f0, 0.96);

        // Transmission tint + smooth shadowed diffuse fallback for partial transmission
        let surface_ao = in.ao * textureSampleGrad(ao_tex, surface_sampler, in.surface_uv, dpdx_surf, dpdy_surf).r;
        let key_tint = shadow_map.lookdev_tint.rgb;
        let amb_scale = shadow_map.lookdev_tint.w;
        let key_intensity = max(shadow_map.lighting_params.z, 0.0);
        let raw_ndl = dot(n, key_dir);
        let ndl = max(raw_ndl, 0.0);
        let shadow_vis = sample_shadow_pcf(in.world_pos, geom_n, ndl, in.clip_pos.xy);
        let hemi_rgb = eval_hemisphere_light(n);
        let wrap_sss = eval_wrap_sss(
            raw_ndl,
            n,
            key_dir,
            view_dir,
            base_color,
            key_tint,
            key_intensity,
            shadow_vis,
            wrap_sss_strength,
            sss_tint,
        ) * (1.0 - metallic);
        let live_opaque_diff = base_color * (1.0 - metallic * 0.65) * (hemi_rgb * amb_scale + key_tint * (ndl * 0.68 * key_intensity * shadow_vis));
        let baked_opaque_diff = base_color * (1.0 - metallic * 0.65) * lm_rgb;
        let opaque_diffuse = (select(live_opaque_diff, baked_opaque_diff, has_lightmap) + wrap_sss) * surface_ao;
        let glass_tint = mix(vec3<f32>(1.0), base_color, 0.38 + 0.42 * (1.0 - transmission));

        let refl_dir = reflect(-view_dir, n);
        let ibl_intensity = max(shadow_map.hemi_ground_ibl.w, 0.0);
        // Grazing microfacet alignment keeps rim Fresnel reflections crisp even on frosted architectural glass.
        let grazing_rough = roughness * mix(1.0, 0.25, pow(1.0 - ndv, 2.5));
        let refl_scale = max(amb_scale * max(ibl_intensity, 0.65), 0.40);
        let probe_refl = sample_reflection_probe(refl_dir, grazing_rough, key_dir) * refl_scale;
        let hemi_refl = eval_hemisphere_light(refl_dir) * max(amb_scale, 0.45) * 0.85;
        let sky_refl = max(probe_refl, hemi_refl);
        let planar = eval_planar_reflection(in.world_pos, n, grazing_rough, in.clip_pos.xy);
        let env_refl = mix(sky_refl, planar.rgb, planar.w);
        let refl_fresnel = max(fresnel, planar.w * 0.55);
        let spec_pow = mix(256.0, 24.0, grazing_rough * grazing_rough);
        let spec_strength = mix(1.55, 0.45, grazing_rough);
        let sun_spec = key_tint * key_intensity * pow(max(dot(n, half_vec), 0.0), spec_pow) * spec_strength * shadow_vis;
        let multi_glass = eval_multi_lights_glass(in.world_pos, n, view_dir, base_color, metallic, grazing_rough, transmission);

        if (thin_walled) {
            // Thin flat architectural glass: zero refraction warping + optical alpha compositing
            // directly onto live HDR buffer so unlimited glass-behind-glass layers stay visible.
            let tint_luma = dot(glass_tint, vec3<f32>(0.2126, 0.7152, 0.0722));
            let transmit_keep = clamp(transmission * (1.0 - refl_fresnel) * (0.55 + 0.45 * tint_luma), 0.0, 0.94);
            let pane_alpha = clamp(1.0 - transmit_keep, 0.06, 0.98);
            let body_contrib = opaque_diffuse * (1.0 - transmission) * (1.0 - refl_fresnel);
            let refl_contrib = env_refl * refl_fresnel + sun_spec + multi_glass + emissive_rgb;
            lit = body_contrib + refl_contrib;
            thin_alpha_scale = pane_alpha;
        } else {
            let transmitted = bg_hdr * glass_tint;
            let body = mix(opaque_diffuse, transmitted, transmission);
            lit = body * (1.0 - refl_fresnel) + env_refl * refl_fresnel + sun_spec + multi_glass + emissive_rgb;
        }
    }

    // Forward Distance & Height Fog (matching mesh_3d.wgsl, 4x MSAA safe)
    if (shadow_map.fog_params.x > 0.5) {
        let dist_over = max(cam_dist - shadow_map.fog_params.y, 0.0);
        let height_atten = exp(-max(in.world_pos.y, 0.0) * shadow_map.fog_params.z);
        let fog_amount = 1.0 - exp(-dist_over * shadow_map.fog_color_density.w * height_atten);
        lit = mix(lit, shadow_map.fog_color_density.rgb * thin_alpha_scale, clamp(fog_amount, 0.0, 1.0));
    }

    if (thin_walled) {
        lit = lit / max(thin_alpha_scale, 0.06);
    }

    let ndv_alpha = max(dot(shade_n, view_dir), 0.0);
    let out_alpha = eval_fresnel_soft_alpha(
        sampled_rgba.a * dissolve_alpha * thin_alpha_scale,
        ndv_alpha,
        fresnel_fade_power,
    );

    let shading_mode = i32(round(shadow_map.npr_params.x));
    if (shading_mode == 3) {
        let luma = dot(lit, vec3<f32>(0.2126, 0.7152, 0.0722));
        return vec4<f32>(vec3<f32>(luma), out_alpha);
    }

    return vec4<f32>(lit, out_alpha);
}
