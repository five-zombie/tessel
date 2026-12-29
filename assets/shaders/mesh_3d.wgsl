// Composed by `tessel-render::shaders::mesh_3d_wgsl` with:
// `common/camera_uniform.wgsl`, `common/shadow_map_uniform.wgsl`,
// `common/mesh_bindings_and_shadow.wgsl`, `common/model_transform.wgsl`.

@group(2) @binding(0)
var<storage, read> model_matrices: array<GpuModelMatrix>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal_ao: vec4<f32>,
    @location(2) tangent: vec4<f32>,
    @location(4) palette_uv: vec2<f32>,
    @location(5) surface_uv: vec2<f32>,
    @location(6) vertex_color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) palette_uv: vec2<f32>,
    @location(3) ao: f32,
    @location(4) tangent: vec4<f32>,
    @location(5) surface_uv: vec2<f32>,
    @location(6) vertex_color: vec4<f32>,
    @location(7) det_negative: f32,
    @location(8) local_pos: vec3<f32>,
    @location(9) local_normal: vec3<f32>,
    @location(10) @interpolate(flat) local_axis_x: vec3<f32>,
    @location(11) @interpolate(flat) local_axis_y: vec3<f32>,
    @location(12) @interpolate(flat) local_axis_z: vec3<f32>,
};

@vertex
fn vs_main(in: VertexIn, inst: InstanceIn) -> VertexOut {
    let base_model = model_matrices[inst.model_index].model;
    let world_mat = compose_instance_world_matrix(base_model, inst);
    let is_planar_pass = shadow_map.planar_params.w > 0.5;
    let bb_mode = material.billboard_params.x;

    var world_pos: vec3<f32>;
    var world_n: vec3<f32>;
    var world_t: vec3<f32>;
    var det_neg: f32;
    var local_axis_x: vec3<f32>;
    var local_axis_y: vec3<f32>;
    var local_axis_z: vec3<f32>;
    if (bb_mode > 0.5) {
        let raw_pn = shadow_map.planar_plane.xyz;
        let pn_len = length(raw_pn);
        let plane_n = select(vec3<f32>(0.0, 1.0, 0.0), raw_pn / max(pn_len, 1e-5), pn_len > 1e-5);
        let cam_dist_plane = dot(camera.camera_pos.xyz, plane_n) - shadow_map.planar_params.x;
        let mirrored_cam = camera.camera_pos.xyz - plane_n * (2.0 * cam_dist_plane);
        let active_cam = select(camera.camera_pos.xyz, mirrored_cam, is_planar_pass);
        let pivot = world_mat[3].xyz;
        let sx = max(length(world_mat[0].xyz), 1e-5);
        let sy = max(length(world_mat[1].xyz), 1e-5);
        let sz = max(length(world_mat[2].xyz), 1e-5);
        let basis = eval_billboard_basis(bb_mode, pivot, active_cam);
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
    if (is_planar_pass) {
        out.clip_pos = shadow_map.planar_view_proj * vec4<f32>(world_pos, 1.0);
    } else {
        out.clip_pos = camera.view_proj * vec4<f32>(world_pos, 1.0);
    }
    out.world_pos = world_pos;
    out.normal = world_n;
    out.palette_uv = in.palette_uv;
    out.ao = max(in.normal_ao.w, 0.0);
    out.tangent = vec4<f32>(world_t, handedness);
    out.surface_uv = in.surface_uv;
    out.vertex_color = in.vertex_color * inst.inst_color_tint;
    out.det_negative = det_neg;
    out.local_pos = in.position;
    out.local_normal = in.normal_ao.xyz;
    out.local_axis_x = local_axis_x;
    out.local_axis_y = local_axis_y;
    out.local_axis_z = local_axis_z;
    return out;
}

fn triplanar_paper_grain(world_pos: vec3<f32>, grain_scale: f32) -> f32 {
    let p = world_pos * max(grain_scale, 1.0);
    let g1 = fract(sin(dot(floor(p.xy), vec2<f32>(12.9898, 78.233))) * 43758.5453);
    let g2 = fract(sin(dot(floor(p.zy), vec2<f32>(39.346, 11.135))) * 24634.6345);
    return (g1 + g2) * 0.5 - 0.5;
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

    let is_planar_pass = shadow_map.planar_params.w > 0.5;
    let raw_pn = shadow_map.planar_plane.xyz;
    let pn_len = length(raw_pn);
    let plane_n = select(vec3<f32>(0.0, 1.0, 0.0), raw_pn / max(pn_len, 1e-5), pn_len > 1e-5);
    if (is_planar_pass && (dot(in.world_pos, plane_n) - shadow_map.planar_params.x) < 0.005) {
        discard;
    }

    let raw_n_len = length(in.normal);
    let raw_n = select(vec3<f32>(0.0, 1.0, 0.0), in.normal / max(raw_n_len, 1e-5), raw_n_len > 1e-5);
    let flip_winding = (in.det_negative > 0.5) != is_planar_pass;
    let eff_front = select(front_facing, !front_facing, flip_winding);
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
    let base_color = sampled_rgba.rgb * in.vertex_color.rgb * material.node_override.rgb;
    let shading_mode = i32(round(shadow_map.npr_params.x));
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

    let metallic = clamp(select(material.pbr.x, lut0.g, use_lut), 0.0, 1.0);
    let roughness = clamp(select(material.pbr.y, lut0.r, use_lut) + material.node_override.w, 0.05, 1.0);
    let emissive_rgb = select(
        material.emissive.rgb * max(material.hdr_flags.x, 0.0),
        base_color * max(lut0.b, 0.0),
        use_lut,
    ) + dissolve_burn_emissive;

    if (shading_mode == 2) {
        // Silhouette readability check mode (linear equivalent of sRGB ~#0F0E10 dark ink)
        return vec4<f32>(vec3<f32>(0.005, 0.0044, 0.0056), sampled_rgba.a);
    }

    let cam_dist_plane = dot(camera.camera_pos.xyz, plane_n) - shadow_map.planar_params.x;
    let mirrored_cam_pos = camera.camera_pos.xyz - plane_n * (2.0 * cam_dist_plane);
    let active_cam_pos = select(camera.camera_pos.xyz, mirrored_cam_pos, is_planar_pass);
    let view_vec = active_cam_pos - in.world_pos;
    let cam_dist = length(view_vec);
    let view_dir = view_vec / max(cam_dist, 1e-4);

    let surface_ao = in.ao * textureSampleGrad(ao_tex, surface_sampler, in.surface_uv, dpdx_surf, dpdy_surf).r;
    let has_lightmap = material.lightmap_params.x > 0.5;
    let lm_rgb = textureSampleGrad(lightmap_tex, surface_sampler, in.surface_uv, dpdx_surf, dpdy_surf).rgb * max(material.lightmap_params.y, 0.0);
    var shade_n = geom_n;
    var lit: vec3<f32>;
    if (material.emissive.w > 0.5) {
        // KHR_materials_unlit (still flows through fog & LuminanceValueCheck below)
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
        let fill_dir = normalize(vec3<f32>(-key_dir.x, 0.35, -key_dir.z));

        let raw_ndl = dot(n, key_dir);
        let ndl = max(raw_ndl, 0.0);
        let shadow_vis = sample_shadow_pcf(in.world_pos, geom_n, ndl, in.clip_pos.xy);
        let h_raw = key_dir + view_dir;
        let h_len = length(h_raw);
        let half_vec = select(n, h_raw / max(h_len, 1e-5), h_len > 1e-5);

        if (shading_mode == 1) {
            // NPR / Sumi-e Ink-Wash Preview: stepped 3-band ink ramp, optional Face SDF shadow map,
            // optional multi-level hatching ramp, optional MatCap, dark Fresnel ink rim,
            // stylized stepped specular, object-space washi paper grain, and atmospheric depth ink-fade.
            var lit_tone = ndl * shadow_vis;
            if (material.npr_slots.y > 0.5) {
                // Face SDF Shadow Map with optional light-direction override (anime / sumi-e face lighting)
                let override_len = length(material.face_sdf_light.xyz);
                let sdf_light = select(
                    key_dir,
                    material.face_sdf_light.xyz / max(override_len, 1e-5),
                    material.face_sdf_light.w > 0.5 && override_len > 1e-5,
                );
                let l_xz = normalize(vec2<f32>(sdf_light.x, sdf_light.z) + vec2<f32>(1e-5, 0.0));
                let flip_u = clamp(select(in.surface_uv.x, 1.0 - in.surface_uv.x, l_xz.x < 0.0), 0.0, 1.0);
                let sdf_sample = textureSampleLevel(face_sdf_tex, surface_sampler, vec2<f32>(flip_u, clamp(in.surface_uv.y, 0.0, 1.0)), 0.0).r;
                let sdf_threshold = clamp(1.0 - (l_xz.y * 0.5 + 0.5), 0.0, 1.0);
                let sdf_lit = select(0.15, 1.0, sdf_sample >= sdf_threshold);
                lit_tone = sdf_lit * shadow_vis;
            }
            let band_lo = shadow_map.npr_extra.x;
            let band_hi = max(shadow_map.npr_extra.y, band_lo);
            let band = select(select(0.32, 0.68, lit_tone > band_lo), 1.0, lit_tone > band_hi);
            let rim_power = max(shadow_map.npr_extra.w, 0.5);
            let dark_fresnel = pow(1.0 - max(dot(n, view_dir), 0.0), rim_power) * shadow_map.npr_params.z;
            let spec_step = select(0.0, shadow_map.npr_ink_spec.w, pow(max(dot(n, half_vec), 0.0), 32.0) * shadow_vis > 0.45);
            let grain = triplanar_paper_grain(in.world_pos, shadow_map.npr_extra.z) * shadow_map.npr_params.w;
            let ink_tint = shadow_map.npr_ink_spec.rgb;
            var sumi = base_color * band * surface_ao + vec3<f32>(spec_step + grain);

            if (material.npr_slots.z > 0.5) {
                // Multi-level hatching ramp: R=light hatch, G=mid hatch, B=dense shadow hatch
                let hatch_scale = max(material.npr_slots.w, 0.1);
                let hatch_uv = fract(in.surface_uv * hatch_scale);
                let hatch_rgb = textureSampleGrad(hatching_tex, surface_sampler, hatch_uv, dpdx_surf * hatch_scale, dpdy_surf * hatch_scale).rgb;
                let shade_density = clamp(1.0 - lit_tone, 0.0, 1.0);
                let hatch_mask = select(
                    select(hatch_rgb.r, hatch_rgb.g, shade_density > 0.35),
                    hatch_rgb.b,
                    shade_density > 0.70,
                );
                sumi = mix(sumi, sumi * hatch_mask, shade_density * 0.65);
            }

            if (material.npr_slots.x > 0.001) {
                // Custom MatCap spherical environment lookup in view-aligned basis
                let cam_up = vec3<f32>(0.0, 1.0, 0.0);
                let cam_right_raw = cross(cam_up, view_dir);
                let cam_right = select(
                    vec3<f32>(1.0, 0.0, 0.0),
                    normalize(cam_right_raw),
                    length(cam_right_raw) > 1e-4,
                );
                let cam_true_up = normalize(cross(view_dir, cam_right));
                let mc_u = clamp(dot(n, cam_right) * 0.5 + 0.5, 0.0, 1.0);
                let mc_v = clamp(0.5 - dot(n, cam_true_up) * 0.5, 0.0, 1.0);
                let matcap_col = textureSampleLevel(matcap_tex, surface_sampler, vec2<f32>(mc_u, mc_v), 0.0).rgb;
                sumi = mix(sumi, sumi * matcap_col * 1.4, clamp(material.npr_slots.x, 0.0, 1.0));
            }

            sumi = mix(sumi, ink_tint, dark_fresnel) + emissive_rgb;
            lit = sumi;
        } else {
            let fill_intensity = max(shadow_map.lighting_params.x, 0.0);
            let rim_intensity = max(shadow_map.lighting_params.y, 0.0);
            let key_intensity = max(shadow_map.lighting_params.z, 0.0);
            let fill = max(dot(n, fill_dir), 0.0) * fill_intensity;
            let hemi_rgb = eval_hemisphere_light(n);
            let rim = pow(1.0 - max(dot(n, view_dir), 0.0), 3.0) * rim_intensity;

            let spec_pow = mix(128.0, 4.0, roughness * roughness);
            let spec_strength = mix(0.04, 1.0, metallic) + (1.0 - roughness) * 0.45;
            let spec_color = mix(vec3<f32>(1.0), base_color, metallic);
            let key_tint = shadow_map.lookdev_tint.rgb;
            let amb_scale = shadow_map.lookdev_tint.w;
            let specular = spec_color * key_tint * key_intensity * pow(max(dot(n, half_vec), 0.0), spec_pow) * spec_strength * shadow_vis;

            // Physically separated ambient/IBL SSAO modulation (`AR3.2`): attenuates indirect
            // hemisphere/fill/IBL/rim terms while leaving direct sun & specular un-darkened.
            var screen_ssao = 1.0;
            if (!is_planar_pass && shadow_map.ibl_params.w > 0.5) {
                let vp_dims = max(shadow_map.planar_viewport.xy, vec2<f32>(1.0));
                let ao_uv = clamp(in.clip_pos.xy / vp_dims, vec2<f32>(0.0), vec2<f32>(1.0));
                screen_ssao = clamp(
                    textureSampleLevel(ssao_ao_tex, reflection_sampler, ao_uv, 0.0).r,
                    0.0,
                    1.0,
                );
            }

            let ibl = eval_pbr_ibl(
                in.world_pos,
                n,
                view_dir,
                key_dir,
                base_color,
                metallic,
                roughness,
                in.clip_pos.xy,
            ) * (amb_scale * screen_ssao);
            let live_indirect = base_color * (1.0 - metallic * 0.65) * ((hemi_rgb + vec3<f32>(fill)) * (amb_scale * screen_ssao));
            let live_direct = base_color * (1.0 - metallic * 0.65) * (key_tint * (ndl * 0.68 * key_intensity * shadow_vis));
            let live_diffuse = live_indirect + live_direct;
            let baked_diffuse = base_color * (1.0 - metallic * 0.65) * (lm_rgb * screen_ssao);
            let diffuse = select(live_diffuse, baked_diffuse, has_lightmap);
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
            let multi_light = select(
                eval_multi_lights(in.world_pos, n, view_dir, base_color, metallic, roughness),
                vec3<f32>(0.0),
                has_lightmap,
            );
            lit = (diffuse + wrap_sss + specular + ibl + multi_light) * surface_ao + vec3<f32>(rim * amb_scale * screen_ssao) + emissive_rgb;
        }
    }

    if ((shading_mode == 0 || shading_mode == 1) && shadow_map.fog_params.x > 0.5) {
        let dist_over = max(cam_dist - shadow_map.fog_params.y, 0.0);
        let height_atten = exp(-max(in.world_pos.y, 0.0) * shadow_map.fog_params.z);
        let fog_amount = 1.0 - exp(-dist_over * shadow_map.fog_color_density.w * height_atten);
        lit = mix(lit, shadow_map.fog_color_density.rgb, clamp(fog_amount, 0.0, 1.0));
    }

    let ndv_alpha = max(dot(shade_n, view_dir), 0.0);
    let out_alpha = eval_fresnel_soft_alpha(sampled_rgba.a * dissolve_alpha, ndv_alpha, fresnel_fade_power);

    if (shading_mode == 3) {
        let luma = dot(lit, vec3<f32>(0.2126, 0.7152, 0.0722));
        return vec4<f32>(vec3<f32>(luma), out_alpha);
    }

    if (is_planar_pass) {
        return vec4<f32>(lit, 1.0);
    }

    return vec4<f32>(lit, out_alpha);
}
