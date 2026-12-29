use tessel_core::{
    compute_cascade_shadow_bounds, compute_near_mid_shadow_bounds, evaluate_unified_culling,
    ActiveSceneDecal, AppMode, CullingCameraInput, CullingFrameResult, CullingStats, FrustumPlanes,
    SceneState, ViewportBackgroundMode, ViewportShadingMode,
};

use crate::camera::OrbitCamera;
use crate::human_clay::WalkthroughHelperVisual;
use crate::mesh_pass::ReflectionFrameParams;
use crate::overlay_pass::WalkthroughCapsuleOverlay;
use crate::pixel_pass::PixelCamera2D;
use crate::reflection_pass::compute_arbitrary_planar_reflection_matrix;
use crate::shadow_pass::ShadowUniform;
use crate::vertex::CameraUniform;

use super::cache::{
    fnv1a_f32, hash_camera_2d, hash_camera_3d, srgb_rgb_to_wgpu_clear_color, ViewportFrameCacheKey,
};
use super::{ViewportRenderOptions, ViewportRenderer};

struct Render3DFrameInput<'a> {
    scene: &'a SceneState,
    camera_3d: &'a OrbitCamera,
    options: ViewportRenderOptions,
    light_azimuth: f32,
    light_elevation: f32,
    clear_color: wgpu::Color,
}

struct Render3DFrameFlags {
    render_preview: bool,
    draft_mode: bool,
    structural_clay_only: bool,
    draw_3d_bg: bool,
    draw_ref_planes: bool,
    composite_shading_mode: ViewportShadingMode,
    post_process_bypassed: bool,
    run_ssao: bool,
    ssao_in_mesh: bool,
    ssao_in_post: bool,
    run_dof: bool,
    active_solid_helper: Option<WalkthroughCapsuleOverlay>,
}

struct Render3DContext<'a> {
    scene: &'a SceneState,
    camera_3d: &'a OrbitCamera,
    clear_color: wgpu::Color,
    eff_lighting: tessel_core::LightingSettings,
    eff_environment: tessel_core::EnvironmentSettings,
    eff_post_process: tessel_core::PostProcessSettings,
    uniform: CameraUniform,
    cam_pos: glam::Vec3,
    cam_forward: glam::Vec3,
    view_proj: glam::Mat4,
    camera_frustum: FrustumPlanes,
    culling: Option<CullingFrameResult>,
    active_decals: Vec<ActiveSceneDecal>,
    flags: Render3DFrameFlags,
}

impl ViewportRenderer {
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        render_preview: bool,
    ) {
        self.render_with_light(
            queue,
            encoder,
            scene,
            camera_3d,
            camera_2d,
            pixels_per_point,
            render_preview,
            scene.light_azimuth,
            scene.light_elevation,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_with_light(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        render_preview: bool,
        light_azimuth: f32,
        light_elevation: f32,
    ) {
        self.render_with_options(
            queue,
            encoder,
            scene,
            camera_3d,
            camera_2d,
            pixels_per_point,
            ViewportRenderOptions {
                render_preview,
                draft_mode: false,
            },
            light_azimuth,
            light_elevation,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_with_options(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_3d: &OrbitCamera,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        options: ViewportRenderOptions,
        light_azimuth: f32,
        light_elevation: f32,
    ) {
        let structural_clay_only =
            scene.studio_render_config.structural_clay_only && !scene.view_renderer.active;
        let is_pixel_2d_mode = scene.active_mode == AppMode::Pixel && !scene.view_renderer.active;
        let camera_hash = if is_pixel_2d_mode {
            hash_camera_2d(camera_2d, pixels_per_point)
        } else {
            hash_camera_3d(camera_3d)
        };
        let (sc_az, sc_el, _, sc_env, _) = scene.effective_lighting_and_env();
        let eff_azimuth = if (light_azimuth - scene.light_azimuth).abs() <= 1e-6 {
            sc_az
        } else {
            light_azimuth
        };
        let eff_elevation = if (light_elevation - scene.light_elevation).abs() <= 1e-6 {
            sc_el
        } else {
            light_elevation
        };
        let mut light_hash = 0xcbf2_9ce4_8422_2325u64;
        light_hash = fnv1a_f32(light_hash, eff_azimuth);
        light_hash = fnv1a_f32(light_hash, eff_elevation);

        let frame_key = ViewportFrameCacheKey {
            size: self.size,
            active_mode: scene.active_mode,
            view_renderer_active: scene.view_renderer.active,
            has_active_pixel_canvas: self.has_active_pixel_canvas,
            geometry_sync_generation: self.geometry_sync_generation,
            skinning_pose_generation: self.skinning_pool.pose_generation(),
            overlay_generation: if is_pixel_2d_mode {
                0
            } else {
                self.overlay_generation
            },
            reference_plane_generation: if is_pixel_2d_mode {
                0
            } else {
                self.reference_plane_pass.generation()
            },
            render_preview: options.render_preview,
            draft_mode: options.draft_mode,
            structural_clay_only,
            shading_mode: scene.shading_mode,
            camera_hash,
            light_hash,
            render_settings_hash: self.resolve_render_settings_hash(scene),
        };
        if self.last_rendered_frame_key.get() == Some(frame_key) {
            return;
        }
        self.last_rendered_frame_key.set(Some(frame_key));
        self.viewport_render_count
            .set(self.viewport_render_count.get().saturating_add(1));

        let clear_color = srgb_rgb_to_wgpu_clear_color(sc_env.background_color);
        if is_pixel_2d_mode {
            self.render_pixel_2d_frame(
                queue,
                encoder,
                scene,
                camera_2d,
                pixels_per_point,
                clear_color,
            );
            return;
        }

        let ctx = self.prepare_3d_frame(
            queue,
            encoder,
            Render3DFrameInput {
                scene,
                camera_3d,
                options,
                light_azimuth: eff_azimuth,
                light_elevation: eff_elevation,
                clear_color,
            },
        );
        self.render_3d_shadows_and_reflections(queue, encoder, &ctx);
        self.render_3d_prepass_and_opaque(queue, encoder, &ctx);
        self.render_3d_translucent_and_post(queue, encoder, &ctx);
    }

    fn render_pixel_2d_frame(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        scene: &SceneState,
        camera_2d: &PixelCamera2D,
        pixels_per_point: f32,
        clear_color: wgpu::Color,
    ) {
        let draw_2d_bg = matches!(
            scene.environment.background_mode,
            ViewportBackgroundMode::Gradient | ViewportBackgroundMode::Checkerboard
        );
        if draw_2d_bg {
            self.background_pass
                .update_2d(queue, &scene.environment, self.size);
        }
        self.pixel_pass
            .update_view(queue, self.size, camera_2d, pixels_per_point);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("tessel-pixel-viewport-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        if draw_2d_bg {
            self.background_pass.draw_ldr(&mut pass);
        }
        if self.has_active_pixel_canvas {
            self.pixel_pass.draw(&mut pass);
        }
    }

    fn prepare_3d_frame<'a>(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        input: Render3DFrameInput<'a>,
    ) -> Render3DContext<'a> {
        let Render3DFrameInput {
            scene,
            camera_3d,
            options,
            light_azimuth,
            light_elevation,
            clear_color,
        } = input;
        self.mesh_pass.begin_frame();
        self.skinning_pool.dispatch_if_needed(encoder);

        let aspect = self.size.0 as f32 / self.size.1.max(1) as f32;
        let mut uniform = camera_3d.to_uniform(aspect, light_azimuth, light_elevation);
        uniform.section_plane = scene.section_plane.plane_equation();
        let cam_pos = glam::Vec3::new(
            uniform.camera_pos[0],
            uniform.camera_pos[1],
            uniform.camera_pos[2],
        );
        let cam_forward = (camera_3d.target - cam_pos).normalize_or_zero();
        let view_proj = camera_3d.view_proj(aspect);
        let camera_frustum = FrustumPlanes::from_view_proj(view_proj);

        let culling = if !scene.render_refs.is_empty() {
            let res = evaluate_unified_culling(
                &scene.render_refs,
                &scene.studio_render_config,
                CullingCameraInput {
                    position: cam_pos,
                    forward: cam_forward,
                    view_proj,
                    orthographic: camera_3d.orthographic,
                },
                |gp, _entry| self.live_group_world_bounds.get(gp.as_str()).copied(),
            );
            *self.last_culling_stats.borrow_mut() = res.stats.clone();
            Some(res)
        } else {
            *self.last_culling_stats.borrow_mut() = CullingStats::default();
            None
        };

        let (_, _, eff_lighting, eff_environment, eff_post_process) =
            scene.effective_lighting_and_env();
        let draw_3d_bg = eff_environment.background_mode != ViewportBackgroundMode::Solid;
        if draw_3d_bg {
            self.background_pass
                .update_3d(queue, &uniform, &eff_environment, self.size);
        }
        self.grid_pass.update_camera(queue, &uniform);
        self.grid_pass.update_settings(queue, &eff_environment);
        self.shadow_pass.update_camera(queue, &uniform);
        self.shadow_pass.update_bounds(
            queue,
            &ShadowUniform::from_bounds_with_env(
                self.scene_bounds.0,
                self.scene_bounds.1,
                &eff_environment,
            ),
        );
        self.mesh_pass.update_camera(queue, &uniform);
        self.overlay_pass.update_camera(queue, &uniform);

        let draw_ref_planes = !options.render_preview
            && !scene.view_renderer.active
            && self.reference_plane_pass.has_draws();
        if draw_ref_planes {
            self.reference_plane_pass.update_camera(queue, &uniform);
        }

        let structural_clay_only =
            scene.studio_render_config.structural_clay_only && !scene.view_renderer.active;
        let composite_shading_mode = if structural_clay_only {
            ViewportShadingMode::Pbr
        } else {
            scene.shading_mode
        };
        let post_process_bypassed = match composite_shading_mode {
            ViewportShadingMode::Pbr => false,
            ViewportShadingMode::NprSumie => !eff_post_process.allow_post_process_in_npr,
            ViewportShadingMode::SilhouetteCheck | ViewportShadingMode::LuminanceValueCheck => true,
        };
        let run_ssao = !options.draft_mode
            && !structural_clay_only
            && !post_process_bypassed
            && eff_post_process.ssao_enabled
            && eff_post_process.ssao_intensity.is_finite()
            && eff_post_process.ssao_intensity > 0.0;
        let ssao_in_mesh = run_ssao
            && eff_post_process.ssao_ambient_only
            && composite_shading_mode == ViewportShadingMode::Pbr;
        let ssao_in_post = run_ssao && !ssao_in_mesh;
        let run_dof = !options.draft_mode
            && !structural_clay_only
            && !post_process_bypassed
            && eff_post_process.dof_enabled
            && eff_post_process.dof_aperture.is_finite()
            && eff_post_process.dof_aperture > 0.0;
        let active_decals = if !structural_clay_only
            && !scene.decals.is_empty()
            && !matches!(
                composite_shading_mode,
                ViewportShadingMode::SilhouetteCheck | ViewportShadingMode::LuminanceValueCheck
            ) {
            tessel_core::select_active_scene_decals(scene)
        } else {
            Vec::new()
        };
        let active_solid_helper = self
            .walkthrough_capsule
            .filter(|c| scene.view_renderer.active && c.visual.is_solid());

        Render3DContext {
            scene,
            camera_3d,
            clear_color,
            eff_lighting,
            eff_environment,
            eff_post_process,
            uniform,
            cam_pos,
            cam_forward,
            view_proj,
            camera_frustum,
            culling,
            active_decals,
            flags: Render3DFrameFlags {
                render_preview: options.render_preview,
                draft_mode: options.draft_mode,
                structural_clay_only,
                draw_3d_bg,
                draw_ref_planes,
                composite_shading_mode,
                post_process_bypassed,
                run_ssao,
                ssao_in_mesh,
                ssao_in_post,
                run_dof,
                active_solid_helper,
            },
        }
    }

    fn render_3d_shadows_and_reflections(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &Render3DContext<'_>,
    ) {
        let scene = ctx.scene;
        if ctx.flags.structural_clay_only {
            self.mesh_pass
                .update_clay_uniform(queue, &scene.studio_render_config);
            return;
        }
        if ctx.flags.active_solid_helper.is_some() {
            self.mesh_pass
                .update_clay_uniform(queue, &tessel_core::StudioRenderConfig::default());
        }
        let light_dir = glam::Vec3::new(
            ctx.uniform.light_dir[0],
            ctx.uniform.light_dir[1],
            ctx.uniform.light_dir[2],
        );
        let effective_fog_pp = scene
            .studio_render_config
            .effective_fog_for_post_process(&ctx.eff_post_process);
        let cascade_split_m = if ctx.eff_environment.shadow_cascade_split_m.is_finite() {
            ctx.eff_environment.shadow_cascade_split_m.clamp(2.0, 30.0)
        } else {
            10.0
        };
        let (near_cascade_bounds, near_mid_shadow_bounds) =
            if ctx.eff_environment.shadow_cascade_enabled {
                match compute_cascade_shadow_bounds(
                    self.scene_bounds.0,
                    self.scene_bounds.1,
                    ctx.cam_pos,
                    ctx.cam_forward,
                    cascade_split_m,
                    scene.studio_render_config.mid_max_m,
                ) {
                    Some((near_b, mid_b)) => (Some(near_b), Some(mid_b)),
                    None => (None, None),
                }
            } else {
                (
                    None,
                    compute_near_mid_shadow_bounds(
                        self.scene_bounds.0,
                        self.scene_bounds.1,
                        ctx.cam_pos,
                        scene.studio_render_config.mid_max_m,
                    ),
                )
            };
        let run_reflection_probe = !ctx.flags.draft_mode
            && ctx.eff_environment.ibl_enabled
            && ctx.eff_environment.reflection_probe_enabled;
        if run_reflection_probe {
            self.reflection_pass.update_cubemap_if_needed(
                queue,
                encoder,
                &ctx.eff_environment,
                light_dir,
            );
        }
        let plane_h = if ctx.eff_environment.planar_reflection_height.is_finite() {
            ctx.eff_environment
                .planar_reflection_height
                .clamp(-1000.0, 1000.0)
        } else {
            0.0
        };
        let raw_pn = glam::Vec3::from_array(ctx.eff_environment.planar_reflection_normal);
        let plane_n = if raw_pn.is_finite() && raw_pn.length_squared() > 1e-6 {
            raw_pn.normalize()
        } else {
            glam::Vec3::Y
        };
        let run_planar_reflection = !ctx.flags.draft_mode
            && !ctx.flags.post_process_bypassed
            && ctx.eff_environment.planar_reflection_enabled
            && ctx.eff_environment.planar_reflection_intensity.is_finite()
            && ctx.eff_environment.planar_reflection_intensity > 0.0
            && (ctx.cam_pos.dot(plane_n) - plane_h) > 0.01;
        let planar_view_proj = if run_planar_reflection {
            ctx.view_proj * compute_arbitrary_planar_reflection_matrix(plane_n, plane_h)
        } else {
            glam::Mat4::IDENTITY
        };
        let planar_blur = if ctx.eff_environment.planar_reflection_blur.is_finite() {
            ctx.eff_environment.planar_reflection_blur.clamp(0.0, 2.0)
        } else {
            1.0
        };
        let max_planar_mip = self.reflection_pass.planar_mip_count().saturating_sub(1) as f32;
        let planar_max_mip_lod = (max_planar_mip * planar_blur.min(1.0)).clamp(0.0, 4.0);

        self.mesh_pass.update_scene_lights(queue, scene);
        self.mesh_pass
            .render_shadow_map_with_culling_and_reflections(
                queue,
                encoder,
                light_dir,
                near_mid_shadow_bounds,
                scene.shading_mode,
                &effective_fog_pp,
                &scene.sumie,
                &ctx.eff_environment,
                &ctx.eff_lighting,
                scene.lookdev_preset,
                ctx.flags.draft_mode,
                ctx.culling.as_ref(),
                ReflectionFrameParams {
                    viewport_size: self.size,
                    reflection_probe_active: run_reflection_probe,
                    planar_active: run_planar_reflection,
                    planar_view_proj,
                    planar_normal: plane_n,
                    planar_max_mip_lod,
                    ssao_ambient_active: ctx.flags.ssao_in_mesh,
                    skinning_pose_generation: self.skinning_pool.pose_generation(),
                    near_cascade_bounds,
                    cascade_split_m,
                },
            );
        if run_planar_reflection {
            let planar_frustum = FrustumPlanes::from_view_proj(planar_view_proj);
            self.reflection_pass.render_planar(
                queue,
                encoder,
                &self.mesh_pass,
                scene.shading_mode,
                ctx.culling.as_ref(),
                Some(&planar_frustum),
                planar_blur,
            );
        }
    }

    fn render_3d_prepass_and_opaque(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &Render3DContext<'_>,
    ) {
        let scene = ctx.scene;
        let need_glass_depth = !ctx.flags.structural_clay_only
            && !ctx.flags.draft_mode
            && self
                .mesh_pass
                .has_translucent_draws_culled(ctx.culling.as_ref());
        if ctx.flags.run_ssao {
            self.ssao_pass.execute(
                queue,
                encoder,
                ctx.camera_3d,
                &ctx.eff_post_process,
                &self.mesh_pass,
                ctx.culling.as_ref(),
            );
        } else if ctx.flags.run_dof
            || !ctx.active_decals.is_empty()
            || (ctx.flags.draw_ref_planes && self.sample_count > 1)
            || need_glass_depth
        {
            self.ssao_pass.execute_depth_prepass_only(
                queue,
                encoder,
                ctx.camera_3d,
                &self.mesh_pass,
                ctx.culling.as_ref(),
            );
        }

        if let Some(capsule) = ctx.flags.active_solid_helper {
            match capsule.visual {
                WalkthroughHelperVisual::HumanClay => {
                    self.mesh_pass.update_human_clay_instance(queue, &capsule);
                }
                WalkthroughHelperVisual::VoxelCharacter => {
                    self.mesh_pass
                        .update_voxel_character_instance(queue, &capsule);
                }
                WalkthroughHelperVisual::WireframeCapsule => {}
            }
        }

        let (hdr_target, resolve_target) =
            if let Some(msaa_view) = self.msaa_hdr_color_view.as_ref() {
                (msaa_view, Some(&self.hdr_color_view))
            } else {
                (&self.hdr_color_view, None)
            };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if ctx.flags.structural_clay_only {
                    "tessel-3d-structural-clay-pass"
                } else {
                    "tessel-3d-hdr-viewport-pass"
                }),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: hdr_target,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(ctx.clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            if ctx.flags.draw_3d_bg {
                self.background_pass.draw_hdr(&mut pass);
            }
            if !ctx.flags.render_preview && ctx.eff_environment.show_grid {
                self.grid_pass.draw(&mut pass);
            }
            if ctx.eff_environment.show_ground_shadow {
                self.shadow_pass.draw(&mut pass);
            }
            if ctx.flags.structural_clay_only {
                self.mesh_pass.draw_structural_clay_culled(
                    queue,
                    &mut pass,
                    ctx.culling.as_ref(),
                    Some(&ctx.camera_frustum),
                );
            } else {
                self.mesh_pass.draw_opaque_culled(
                    queue,
                    &mut pass,
                    scene.shading_mode,
                    ctx.culling.as_ref(),
                    Some(&ctx.camera_frustum),
                );
            }
            if let Some(capsule) = ctx.flags.active_solid_helper {
                match capsule.visual {
                    WalkthroughHelperVisual::HumanClay => {
                        self.mesh_pass.draw_human_clay(&mut pass);
                    }
                    WalkthroughHelperVisual::VoxelCharacter => {
                        self.mesh_pass.draw_voxel_character(&mut pass);
                    }
                    WalkthroughHelperVisual::WireframeCapsule => {}
                }
            }
        }

        if !ctx.active_decals.is_empty() {
            let decal_light_dir = glam::Vec3::new(
                ctx.uniform.light_dir[0],
                ctx.uniform.light_dir[1],
                ctx.uniform.light_dir[2],
            );
            let mut decal_render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-3d-projected-decals-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: hdr_target,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            self.decal_pass.execute(
                queue,
                &mut decal_render_pass,
                ctx.camera_3d,
                decal_light_dir,
                scene,
                &ctx.active_decals,
            );
        }
    }

    fn render_3d_translucent_and_post(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        ctx: &Render3DContext<'_>,
    ) {
        let scene = ctx.scene;
        let (hdr_target, resolve_target) =
            if let Some(msaa_view) = self.msaa_hdr_color_view.as_ref() {
                (msaa_view, Some(&self.hdr_color_view))
            } else {
                (&self.hdr_color_view, None)
            };

        if !ctx.flags.structural_clay_only
            && self
                .mesh_pass
                .has_translucent_draws_culled(ctx.culling.as_ref())
        {
            let copy_hdr_to_opaque = |enc: &mut wgpu::CommandEncoder| {
                enc.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.hdr_color_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.opaque_copy_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: self.size.0,
                        height: self.size.1,
                        depth_or_array_layers: 1,
                    },
                );
            };
            let multi_layer_split = if !ctx.flags.draft_mode
                && scene.shading_mode == tessel_core::ViewportShadingMode::Pbr
            {
                self.mesh_pass
                    .volumetric_glass_split_index(ctx.cam_pos, ctx.culling.as_ref())
            } else {
                None
            };
            if let Some((split, total)) = multi_layer_split {
                copy_hdr_to_opaque(encoder);
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("tessel-3d-glass-translucent-far-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: hdr_target,
                            resolve_target,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });
                    self.mesh_pass.draw_translucent_range_culled(
                        &mut pass,
                        scene.shading_mode,
                        ctx.cam_pos,
                        ctx.flags.draft_mode,
                        ctx.culling.as_ref(),
                        Some(0..split),
                    );
                }
                copy_hdr_to_opaque(encoder);
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("tessel-3d-glass-translucent-near-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: hdr_target,
                            resolve_target,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &self.depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });
                    self.mesh_pass.draw_translucent_range_culled(
                        &mut pass,
                        scene.shading_mode,
                        ctx.cam_pos,
                        ctx.flags.draft_mode,
                        ctx.culling.as_ref(),
                        Some(split..total),
                    );
                }
            } else {
                if !ctx.flags.draft_mode {
                    copy_hdr_to_opaque(encoder);
                }
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tessel-3d-glass-translucent-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: hdr_target,
                        resolve_target,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &self.depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                self.mesh_pass.draw_translucent_culled(
                    &mut pass,
                    scene.shading_mode,
                    ctx.cam_pos,
                    ctx.flags.draft_mode,
                    ctx.culling.as_ref(),
                );
            }
        }

        let effective_pp = if ctx.flags.draft_mode || ctx.flags.structural_clay_only {
            let mut pp = ctx.eff_post_process;
            pp.bloom_enabled = false;
            pp.bloom_intensity = 0.0;
            pp.ssao_enabled = false;
            pp.dof_enabled = false;
            pp
        } else {
            ctx.eff_post_process
        };
        self.post_process_pass.execute(
            queue,
            encoder,
            &effective_pp,
            ctx.flags.composite_shading_mode,
            ctx.flags.ssao_in_post,
            ctx.flags.run_dof,
            ctx.camera_3d,
            &self.color_view,
        );

        if ctx.flags.draw_ref_planes {
            let ref_depth_view = if self.sample_count > 1 {
                self.ssao_pass.depth_view()
            } else {
                &self.depth_view
            };
            let mut ref_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-3d-reference-planes-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: ref_depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            self.reference_plane_pass.draw(&mut ref_pass, ctx.cam_pos);
        }

        if !ctx.flags.render_preview {
            let mut overlay = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-3d-overlay-ldr-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            self.overlay_pass.draw(&mut overlay);
        }
    }
}
