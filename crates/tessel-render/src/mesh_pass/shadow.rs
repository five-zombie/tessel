use tessel_core::{
    CullingFrameResult, EnvironmentSettings, LightingSettings, LookDevPreset, PostProcessSettings,
    SumieSettings, ViewportShadingMode,
};

use crate::arena::DrawIndexedIndirectArgs;
use crate::vertex::{finite_or, srgb_rgb_to_linear, ShadowMapUniform};

use super::{
    aabbs_overlap, compute_light_view_proj, culling_allows_shadow, is_valid_aabb_arr,
    scene_bounds_sphere, shadow_hash_u64, MeshPass, ReflectionFrameParams, ShadowCacheKey,
    SHADOW_MAP_SIZE,
};

struct ShadowPassInput<'a> {
    light_dir: glam::Vec3,
    min: [f32; 3],
    max: [f32; 3],
    c0_min: [f32; 3],
    c0_max: [f32; 3],
    has_geo: bool,
    cascade_enabled: bool,
    shading_mode: ViewportShadingMode,
    post_process: &'a PostProcessSettings,
    sumie: &'a SumieSettings,
    environment: &'a EnvironmentSettings,
    lighting: &'a LightingSettings,
    lookdev_preset: LookDevPreset,
    skip_shadow_pass: bool,
    reflections: ReflectionFrameParams,
}

fn build_shadow_uniform(
    input: &ShadowPassInput<'_>,
    light_vp_c0: glam::Mat4,
    light_vp_mid: glam::Mat4,
    c0_radius: f32,
    mid_radius: f32,
) -> ShadowMapUniform {
    let normal_bias_scale = finite_or(input.environment.shadow_normal_bias, 1.0).clamp(0.0, 4.0);
    let extra_depth_bias = finite_or(input.environment.shadow_bias, 0.0005).clamp(0.0, 0.02);
    let compute_biases = |radius: f32| -> (f32, f32) {
        let texel_world = (2.5 * radius) / SHADOW_MAP_SIZE as f32;
        let nb = (texel_world * 1.6 * normal_bias_scale).clamp(0.0, 2.0);
        let depth_span = (radius * 5.5 - 0.05).max(1.0);
        let db = (((texel_world * 0.5) / depth_span) + extra_depth_bias).clamp(0.0, 0.02);
        (nb, db)
    };
    let (normal_bias, depth_bias) = compute_biases(c0_radius);
    let (mid_normal_bias, mid_depth_bias) = compute_biases(mid_radius);
    let cascade_split_m = finite_or(input.reflections.cascade_split_m, 10.0).clamp(2.0, 30.0);
    let shadow_softness = finite_or(input.environment.shadow_softness, 1.0).clamp(0.0, 4.0);
    let mode_id = match input.shading_mode {
        ViewportShadingMode::Pbr => 0.0,
        ViewportShadingMode::NprSumie => 1.0,
        ViewportShadingMode::SilhouetteCheck => 2.0,
        ViewportShadingMode::LuminanceValueCheck => 3.0,
    };
    let preset_tint = match input.lookdev_preset {
        LookDevPreset::Daylight => [1.0, 1.0, 1.0, 1.0],
        LookDevPreset::Night => [0.55, 0.70, 1.05, 0.45],
        LookDevPreset::Indoor => [1.05, 0.96, 0.86, 0.90],
        LookDevPreset::Sunset => [1.18, 0.78, 0.56, 0.82],
    };
    let key_col = srgb_rgb_to_linear(input.lighting.key_light_color, [1.0, 1.0, 1.0]);
    let fog_col = srgb_rgb_to_linear(input.post_process.fog_color, [0.08, 0.10, 0.14]);
    let ink_col = srgb_rgb_to_linear(input.sumie.ink_color, [0.06, 0.055, 0.07]);
    let sky_hor_col = srgb_rgb_to_linear(input.environment.sky_horizon_color, [0.05, 0.08, 0.13]);
    let sky_zen_col = srgb_rgb_to_linear(input.environment.sky_zenith_color, [0.45, 0.60, 0.85]);
    let hemi_sky_col =
        srgb_rgb_to_linear(input.environment.hemisphere_sky_color, [0.76, 0.84, 0.96]);
    let hemi_ground_col = srgb_rgb_to_linear(
        input.environment.hemisphere_ground_color,
        [0.54, 0.49, 0.45],
    );
    let hemi_intensity = finite_or(input.environment.hemisphere_intensity, 1.0).clamp(0.0, 3.0);
    let ibl_intensity = if input.environment.ibl_enabled {
        finite_or(input.environment.ibl_intensity, 0.45).clamp(0.0, 3.0)
    } else {
        0.0
    };
    let (ibl_rot_sin, ibl_rot_cos) = finite_or(input.environment.ibl_rotation_deg, 0.0)
        .clamp(-360.0, 360.0)
        .to_radians()
        .sin_cos();
    let sky_sun_glow = finite_or(input.environment.sky_sun_glow, 0.35).clamp(0.0, 2.0);
    let amb_mult = finite_or(input.lighting.ambient_intensity, 1.0).clamp(0.0, 2.0);
    let lookdev_tint = [
        preset_tint[0] * key_col[0],
        preset_tint[1] * key_col[1],
        preset_tint[2] * key_col[2],
        preset_tint[3] * amb_mult,
    ];
    let shadow_strength = if input.skip_shadow_pass {
        0.0
    } else {
        finite_or(input.lighting.shadow_strength, 0.55).clamp(0.0, 1.0)
    };
    let band_lo = finite_or(input.sumie.band_thresholds[0], 0.22).clamp(0.0, 1.0);
    let band_hi = finite_or(input.sumie.band_thresholds[1], 0.58).clamp(band_lo, 1.0);
    let plane_n = if input.reflections.planar_normal.is_finite()
        && input.reflections.planar_normal.length_squared() > 1e-6
    {
        input.reflections.planar_normal.normalize()
    } else {
        glam::Vec3::Y
    };

    ShadowMapUniform {
        light_view_proj: light_vp_c0.to_cols_array_2d(),
        bias_params: [
            normal_bias,
            depth_bias,
            shadow_strength,
            if input.has_geo { 1.0 } else { 0.0 },
        ],
        npr_params: [
            mode_id,
            finite_or(input.sumie.outline_width, 0.014).clamp(0.0, 0.06),
            finite_or(input.sumie.ink_rim_strength, 0.45).clamp(0.0, 1.0),
            finite_or(input.sumie.paper_grain, 0.06).clamp(0.0, 0.25),
        ],
        fog_color_density: [
            fog_col[0],
            fog_col[1],
            fog_col[2],
            finite_or(input.post_process.fog_density, 0.02).clamp(0.0, 1.0),
        ],
        fog_params: [
            if !input.skip_shadow_pass && input.post_process.fog_enabled {
                1.0
            } else {
                0.0
            },
            finite_or(input.post_process.fog_start, 8.0).clamp(0.0, 5000.0),
            finite_or(input.post_process.fog_height_falloff, 0.25).clamp(0.0, 5.0),
            0.0,
        ],
        lookdev_tint,
        npr_ink_spec: [
            ink_col[0],
            ink_col[1],
            ink_col[2],
            finite_or(input.sumie.specular_strength, 0.22).clamp(0.0, 0.6),
        ],
        lighting_params: [
            finite_or(input.lighting.fill_intensity, 0.28).clamp(0.0, 2.0),
            finite_or(input.lighting.rim_intensity, 0.12).clamp(0.0, 2.0),
            finite_or(input.lighting.key_intensity, 1.0).clamp(0.0, 3.0),
            0.0,
        ],
        npr_extra: [
            band_lo,
            band_hi,
            finite_or(input.sumie.paper_grain_scale, 24.0).clamp(2.0, 120.0),
            finite_or(input.sumie.ink_rim_power, 2.8).clamp(0.5, 8.0),
        ],
        sky_horizon_outline: [
            sky_hor_col[0],
            sky_hor_col[1],
            sky_hor_col[2],
            finite_or(input.sumie.outline_distance_scale, 0.08).clamp(0.0, 0.5),
        ],
        sky_zenith: [
            sky_zen_col[0],
            sky_zen_col[1],
            sky_zen_col[2],
            shadow_softness,
        ],
        hemi_sky: [
            hemi_sky_col[0],
            hemi_sky_col[1],
            hemi_sky_col[2],
            hemi_intensity,
        ],
        hemi_ground_ibl: [
            hemi_ground_col[0],
            hemi_ground_col[1],
            hemi_ground_col[2],
            ibl_intensity,
        ],
        ibl_params: [
            ibl_rot_cos,
            ibl_rot_sin,
            sky_sun_glow,
            if input.reflections.ssao_ambient_active {
                1.0
            } else {
                0.0
            },
        ],
        planar_view_proj: input.reflections.planar_view_proj.to_cols_array_2d(),
        planar_params: [
            finite_or(input.environment.planar_reflection_height, 0.0).clamp(-1000.0, 1000.0),
            if input.reflections.planar_active {
                finite_or(input.environment.planar_reflection_intensity, 0.85).clamp(0.0, 2.0)
            } else {
                0.0
            },
            finite_or(input.environment.planar_reflection_roughness_cutoff, 0.45).clamp(0.05, 1.0),
            0.0,
        ],
        planar_viewport: [
            input.reflections.viewport_size.0.max(1) as f32,
            input.reflections.viewport_size.1.max(1) as f32,
            if input.reflections.reflection_probe_active {
                1.0
            } else {
                0.0
            },
            finite_or(input.environment.reflection_probe_intensity, 1.0).clamp(0.0, 3.0),
        ],
        light_view_proj_mid: light_vp_mid.to_cols_array_2d(),
        cascade_params: [
            if input.cascade_enabled { 1.0 } else { 0.0 },
            cascade_split_m,
            mid_normal_bias,
            mid_depth_bias,
        ],
        planar_plane: [
            plane_n.x,
            plane_n.y,
            plane_n.z,
            finite_or(input.reflections.planar_max_mip_lod, 0.0).clamp(0.0, 4.0),
        ],
    }
}

impl MeshPass {
    /// Renders all shadow-casting 3D meshes into the 2048x2048 directional depth shadow map
    /// and updates the active NPR/PBR shading mode, forward fog, dynamic lighting, environment sky,
    /// and look-dev lighting uniform.
    #[allow(clippy::too_many_arguments)]
    pub fn render_shadow_map(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light_dir: glam::Vec3,
        min: [f32; 3],
        max: [f32; 3],
        shading_mode: ViewportShadingMode,
        post_process: &PostProcessSettings,
        sumie: &SumieSettings,
        environment: &EnvironmentSettings,
        lighting: &LightingSettings,
        lookdev_preset: LookDevPreset,
    ) {
        self.render_shadow_map_with_options(
            queue,
            encoder,
            light_dir,
            min,
            max,
            shading_mode,
            post_process,
            sumie,
            environment,
            lighting,
            lookdev_preset,
            false,
        );
    }

    /// Updates lighting/fog/NPR uniforms and optionally skips the 2048x2048 directional shadow pass
    /// when `skip_shadow_pass` is `true` (used by lightweight Draft screenshot mode).
    #[allow(clippy::too_many_arguments)]
    pub fn render_shadow_map_with_options(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light_dir: glam::Vec3,
        min: [f32; 3],
        max: [f32; 3],
        shading_mode: ViewportShadingMode,
        post_process: &PostProcessSettings,
        sumie: &SumieSettings,
        environment: &EnvironmentSettings,
        lighting: &LightingSettings,
        lookdev_preset: LookDevPreset,
        skip_shadow_pass: bool,
    ) {
        self.render_shadow_map_with_culling(
            queue,
            encoder,
            light_dir,
            Some((min, max)),
            shading_mode,
            post_process,
            sumie,
            environment,
            lighting,
            lookdev_preset,
            skip_shadow_pass,
            None,
        );
    }

    /// Updates lighting/fog/NPR uniforms and executes the Near+Mid focused 2048×2048 directional
    /// shadow depth pass (`O6`, `MF4c`), filtering out groups excluded by unified culling or outside
    /// `shadow_bounds`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_shadow_map_with_culling(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light_dir: glam::Vec3,
        shadow_bounds: Option<([f32; 3], [f32; 3])>,
        shading_mode: ViewportShadingMode,
        post_process: &PostProcessSettings,
        sumie: &SumieSettings,
        environment: &EnvironmentSettings,
        lighting: &LightingSettings,
        lookdev_preset: LookDevPreset,
        skip_shadow_pass: bool,
        culling: Option<&CullingFrameResult>,
    ) {
        self.render_shadow_map_with_culling_and_reflections(
            queue,
            encoder,
            light_dir,
            shadow_bounds,
            shading_mode,
            post_process,
            sumie,
            environment,
            lighting,
            lookdev_preset,
            skip_shadow_pass,
            culling,
            ReflectionFrameParams::default(),
        );
    }

    /// Updates lighting/fog/NPR/reflection uniforms and executes the Near+Mid focused 2048×2048 directional
    /// shadow depth pass (`O6`, `MF4c`, `C2d`).
    #[allow(clippy::too_many_arguments)]
    pub fn render_shadow_map_with_culling_and_reflections(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        light_dir: glam::Vec3,
        shadow_bounds: Option<([f32; 3], [f32; 3])>,
        shading_mode: ViewportShadingMode,
        post_process: &PostProcessSettings,
        sumie: &SumieSettings,
        environment: &EnvironmentSettings,
        lighting: &LightingSettings,
        lookdev_preset: LookDevPreset,
        skip_shadow_pass: bool,
        culling: Option<&CullingFrameResult>,
        reflections: ReflectionFrameParams,
    ) {
        let (min, max, has_valid_shadow_bounds) = match shadow_bounds {
            Some((bmin, bmax)) if is_valid_aabb_arr((bmin, bmax)) => (bmin, bmax, true),
            _ => ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3], false),
        };
        let (caster_fingerprint, has_shadow_casters) =
            if !skip_shadow_pass && has_valid_shadow_bounds {
                self.compute_shadow_caster_fingerprint((min, max), culling)
            } else {
                (0xcbf2_9ce4_8422_2325u64, false)
            };

        let has_geo = !skip_shadow_pass && has_valid_shadow_bounds && has_shadow_casters;
        let near_bounds = reflections
            .near_cascade_bounds
            .filter(|b| is_valid_aabb_arr(*b));
        let cascade_enabled = has_geo && near_bounds.is_some();
        let (c0_min, c0_max) = near_bounds
            .filter(|_| cascade_enabled)
            .unwrap_or((min, max));

        let light_vp_c0 = compute_light_view_proj(light_dir, c0_min, c0_max);
        let light_vp_mid = compute_light_view_proj(light_dir, min, max);
        let (_, c0_radius) = scene_bounds_sphere(c0_min, c0_max);
        let (_, mid_radius) = scene_bounds_sphere(min, max);
        self.last_shadow_frustum_radius_m
            .set(if has_geo { c0_radius } else { 0.0 });

        let pass_input = ShadowPassInput {
            light_dir,
            min,
            max,
            c0_min,
            c0_max,
            has_geo,
            cascade_enabled,
            shading_mode,
            post_process,
            sumie,
            environment,
            lighting,
            lookdev_preset,
            skip_shadow_pass,
            reflections,
        };
        let uniform = build_shadow_uniform(
            &pass_input,
            light_vp_c0,
            light_vp_mid,
            c0_radius,
            mid_radius,
        );
        queue.write_buffer(&self.shadow_uniform_buffer, 0, bytemuck::bytes_of(&uniform));
        if cascade_enabled {
            let mut c1_uniform = uniform;
            c1_uniform.light_view_proj = light_vp_mid.to_cols_array_2d();
            queue.write_buffer(
                &self.shadow_c1_uniform_buffer,
                0,
                bytemuck::bytes_of(&c1_uniform),
            );
        }
        if reflections.planar_active {
            let mut refl_uniform = uniform;
            refl_uniform.planar_params[3] = 1.0;
            refl_uniform.ibl_params[3] = 0.0;
            queue.write_buffer(
                &self.refl_shadow_uniform_buffer,
                0,
                bytemuck::bytes_of(&refl_uniform),
            );
        }

        if skip_shadow_pass || !has_valid_shadow_bounds {
            return;
        }
        let shadow_key = self.make_shadow_cache_key(&pass_input, caster_fingerprint);
        if self.cached_shadow_key.get() == Some(shadow_key) {
            return;
        }
        self.cached_shadow_key.set(Some(shadow_key));
        self.shadow_map_render_count
            .set(self.shadow_map_render_count.get().saturating_add(1));

        self.execute_shadow_cascade_passes(queue, encoder, &pass_input, culling);
    }

    fn compute_shadow_caster_fingerprint(
        &self,
        bounds: ([f32; 3], [f32; 3]),
        culling: Option<&CullingFrameResult>,
    ) -> (u64, bool) {
        let mut fp = 0xcbf2_9ce4_8422_2325u64;
        let mut has_casters = false;
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_shadow(culling, key) || !aabbs_overlap(arena.world_aabb(), bounds) {
                continue;
            }
            let mut arena_contributed = false;
            for d in arena.sub_draws() {
                if !d.cast_shadow || d.index_count == 0 || d.instance_count == 0 {
                    continue;
                }
                if !arena_contributed {
                    fp = shadow_hash_u64(fp, arena.geometry_fingerprint());
                    arena_contributed = true;
                    has_casters = true;
                }
                fp = shadow_hash_u64(
                    fp,
                    (u64::from(d.index_start) << 32) | u64::from(d.index_count),
                );
                fp = shadow_hash_u64(
                    fp,
                    (u64::from(d.instance_start) << 32)
                        | (u64::from(d.instance_count) << 1)
                        | u64::from(d.double_sided),
                );
            }
        }
        for draw in &self.textured_draws {
            if !draw.cast_shadow
                || draw.instance_count == 0
                || !culling_allows_shadow(culling, &draw.arena_key)
                || !aabbs_overlap(draw.world_aabb, bounds)
            {
                continue;
            }
            has_casters = true;
            fp = shadow_hash_u64(fp, draw.cache_id);
            fp = shadow_hash_u64(fp, draw.cache_fingerprint);
            fp = shadow_hash_u64(
                fp,
                (u64::from(draw.instance_start) << 32)
                    | (u64::from(draw.instance_count) << 1)
                    | u64::from(draw.double_sided),
            );
        }
        (fp, has_casters)
    }

    fn make_shadow_cache_key(
        &self,
        input: &ShadowPassInput<'_>,
        caster_fingerprint: u64,
    ) -> ShadowCacheKey {
        let near_bits = if input.cascade_enabled {
            [
                input.c0_min[0].to_bits(),
                input.c0_min[1].to_bits(),
                input.c0_min[2].to_bits(),
                input.c0_max[0].to_bits(),
                input.c0_max[1].to_bits(),
                input.c0_max[2].to_bits(),
            ]
        } else {
            [0u32; 6]
        };
        ShadowCacheKey {
            caster_fingerprint,
            transform_upload_count: self.transform_pool.upload_count(),
            skinning_pose_generation: input.reflections.skinning_pose_generation,
            palette_dissolve_hash: self.palette_dissolve_hash.get(),
            light_dir_bits: [
                input.light_dir.x.to_bits(),
                input.light_dir.y.to_bits(),
                input.light_dir.z.to_bits(),
            ],
            bounds_bits: [
                input.min[0].to_bits(),
                input.min[1].to_bits(),
                input.min[2].to_bits(),
                input.max[0].to_bits(),
                input.max[1].to_bits(),
                input.max[2].to_bits(),
            ],
            cascade_enabled: input.cascade_enabled,
            near_bounds_bits: near_bits,
        }
    }

    fn execute_shadow_cascade_passes(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        input: &ShadowPassInput<'_>,
        culling: Option<&CullingFrameResult>,
    ) {
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-dir-shadow-depth-c0-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_depth_c0_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            if input.has_geo {
                self.draw_shadow_cascade_pass(
                    queue,
                    &mut pass,
                    &self.shadow_depth_bg,
                    (input.c0_min, input.c0_max),
                    culling,
                );
            }
        }

        if input.cascade_enabled {
            self.shadow_cascade_render_count
                .set(self.shadow_cascade_render_count.get().saturating_add(1));
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-dir-shadow-depth-c1-pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_depth_c1_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            self.draw_shadow_cascade_pass(
                queue,
                &mut pass,
                &self.shadow_depth_c1_bg,
                (input.min, input.max),
                culling,
            );
        }
    }

    fn collect_shadow_arena_cmds(
        &self,
        bounds: ([f32; 3], [f32; 3]),
        culling: Option<&CullingFrameResult>,
        double_sided: bool,
    ) -> std::cell::RefMut<'_, Vec<DrawIndexedIndirectArgs>> {
        let mut cmds = self.indirect_cmd_scratch.borrow_mut();
        cmds.clear();
        for (key, arena) in self.group_arenas.iter() {
            if !culling_allows_shadow(culling, key) || !aabbs_overlap(arena.world_aabb(), bounds) {
                continue;
            }
            let base_v = arena.vertex_offset() as i32;
            let base_i = arena.index_offset();
            for d in arena.sub_draws() {
                if !d.cast_shadow
                    || d.double_sided != double_sided
                    || d.index_count == 0
                    || d.instance_count == 0
                {
                    continue;
                }
                cmds.push(DrawIndexedIndirectArgs {
                    index_count: d.index_count,
                    instance_count: d.instance_count,
                    first_index: base_i + d.index_start,
                    base_vertex: base_v,
                    first_instance: d.instance_start,
                });
            }
        }
        cmds
    }

    fn draw_shadow_bucket<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        bucket: ShadowBucket<'a, '_>,
    ) {
        let pal_dissolve = self.palette_has_dissolve.get();
        let arena_eligible = if bucket.dissolve_path {
            pal_dissolve
        } else {
            !pal_dissolve
        };
        let mut bound = !bucket.dissolve_path && !bucket.double_sided;
        if bound {
            pass.set_pipeline(bucket.pipeline);
            pass.set_bind_group(0, bucket.shadow_depth_bg, &[]);
            pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
            pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
        }

        if arena_eligible {
            let buffers = if bucket.dissolve_path {
                self.group_arenas.studio_buffers()
            } else {
                self.group_arenas.structural_buffers()
            };
            if let Some((vb, ib)) = buffers {
                let cmds = self.collect_shadow_arena_cmds(
                    bucket.bounds,
                    bucket.culling,
                    bucket.double_sided,
                );
                if !cmds.is_empty() {
                    if !bound {
                        pass.set_pipeline(bucket.pipeline);
                        pass.set_bind_group(0, bucket.shadow_depth_bg, &[]);
                        pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                        pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                        bound = true;
                    }
                    if bucket.dissolve_path {
                        pass.set_bind_group(2, &self.bind_group, &[]);
                    }
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                    let _ = self.indirect_pool.submit_batch(queue, pass, &cmds);
                }
            }
        }

        for draw in &self.textured_draws {
            let is_cutout = draw.has_alpha_mask || draw.has_dissolve;
            if !draw.cast_shadow
                || draw.double_sided != bucket.double_sided
                || is_cutout != bucket.dissolve_path
                || draw.instance_count == 0
                || !culling_allows_shadow(bucket.culling, &draw.arena_key)
                || !aabbs_overlap(draw.world_aabb, bucket.bounds)
            {
                continue;
            }
            if !bound {
                pass.set_pipeline(bucket.pipeline);
                pass.set_bind_group(0, bucket.shadow_depth_bg, &[]);
                pass.set_bind_group(1, self.transform_pool.model_bind_group(), &[]);
                pass.set_vertex_buffer(1, self.transform_pool.instance_buffer().slice(..));
                bound = true;
            }
            if bucket.dissolve_path {
                pass.set_bind_group(2, &draw.bind_group, &[]);
                pass.set_vertex_buffer(0, draw.vertex_buffer.slice(..));
            } else {
                pass.set_vertex_buffer(0, draw.structural_vb.slice(..));
            }
            pass.set_index_buffer(draw.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(
                0..draw.index_count,
                0,
                draw.instance_start..(draw.instance_start + draw.instance_count),
            );
        }
    }

    fn draw_shadow_cascade_pass<'a>(
        &'a self,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'a>,
        shadow_depth_bg: &'a wgpu::BindGroup,
        bounds: ([f32; 3], [f32; 3]),
        culling: Option<&CullingFrameResult>,
    ) {
        let specs = [
            (&self.shadow_depth_pipeline, false, false),
            (&self.shadow_depth_pipeline_double_sided, true, false),
            (&self.shadow_depth_dissolve_pipeline, false, true),
            (
                &self.shadow_depth_dissolve_pipeline_double_sided,
                true,
                true,
            ),
        ];
        for (pipeline, double_sided, dissolve_path) in specs {
            self.draw_shadow_bucket(
                queue,
                pass,
                ShadowBucket {
                    pipeline,
                    shadow_depth_bg,
                    bounds,
                    culling,
                    double_sided,
                    dissolve_path,
                },
            );
        }
    }
}

struct ShadowBucket<'a, 'b> {
    pipeline: &'a wgpu::RenderPipeline,
    shadow_depth_bg: &'a wgpu::BindGroup,
    bounds: ([f32; 3], [f32; 3]),
    culling: Option<&'b CullingFrameResult>,
    double_sided: bool,
    dissolve_path: bool,
}
