use std::sync::atomic::Ordering;
use std::time::Duration;

use tessel_core::ViewRendererHelper;
use tessel_render::{RenderError, WalkthroughCapsuleOverlay};

use crate::ui;

use super::render_jobs::process_post_ui_actions;
use super::render_ui::{run_egui_frame, FrameUiOutputs};
use super::state::{active_reference_plane_root, StudioState};
use super::{compute_next_repaint_delay, format_window_title, GpuState, RenderOutcome};

impl GpuState {
    pub(super) fn render(
        &mut self,
        studio: &mut StudioState,
    ) -> Result<RenderOutcome, RenderError> {
        if self.device_lost.load(Ordering::SeqCst) {
            return Err(RenderError::SurfaceTexture(wgpu::SurfaceError::Lost));
        }

        let (full_output, ui_out) = run_egui_frame(self, studio);
        let desired_viewport = ui_out.desired_viewport;
        let hover_voxel = ui_out.hover_voxel;
        let active_gizmo_axis = ui_out.active_gizmo_axis;
        let placement_ghost = ui_out.placement_ghost;
        let poly_face_handle = ui_out.poly_face_handle;
        let character_overlay = ui_out.character_overlay;
        let pixels_per_point = full_output.pixels_per_point;

        let ui_dirty_post_ui = process_post_ui_actions(self, studio, ui_out, pixels_per_point);
        if ui_dirty_post_ui {
            self.egui_ctx.request_repaint();
        }

        let desired_title = format_window_title(
            studio.tabs.active().project_files.current_path.as_deref(),
            studio.tabs.active().is_dirty(),
        );
        if desired_title != self.last_window_title {
            self.window.set_title(&desired_title);
            self.last_window_title = desired_title;
        }

        self.egui_state
            .handle_platform_output(&self.window, full_output.platform_output);

        if self
            .viewport_renderer
            .resize(&self.device, desired_viewport.0, desired_viewport.1)
        {
            self.egui_renderer.update_egui_texture_from_wgpu_texture(
                &self.device,
                self.viewport_renderer.color_view(),
                wgpu::FilterMode::Linear,
                self.viewport_texture_id,
            );
        }

        let autosave_paused =
            studio.dialogs.quick_start.open && studio.dialogs.quick_start.has_recovery;
        for tab in studio.tabs.tabs_mut() {
            tab.project_files.set_autosave_paused(autosave_paused);
            tab.project_files.tick_autosave(&tab.scene);
        }

        let has_pending_gpu_rebuilds = self.sync_viewport_and_overlays(
            studio,
            ViewportOverlayInputs {
                hover_voxel,
                active_gizmo_axis,
                placement_ghost,
                poly_face_handle,
                character_overlay,
            },
        );
        if has_pending_gpu_rebuilds {
            self.egui_ctx.request_repaint();
        }

        let egui_repaint = if ui_dirty_post_ui || has_pending_gpu_rebuilds {
            Duration::ZERO
        } else {
            full_output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|v| v.repaint_delay)
                .unwrap_or(Duration::MAX)
        };
        let next_autosave = studio
            .tabs
            .tabs()
            .iter()
            .filter_map(|t| t.project_files.next_autosave_wakeup(t.scene.revision))
            .min();
        let any_jobs_busy = studio.jobs.any_busy()
            || studio
                .tabs
                .tabs()
                .iter()
                .any(|t| t.project_files.is_autosave_busy());
        let next_repaint = compute_next_repaint_delay(egui_repaint, any_jobs_busy, next_autosave);

        self.submit_surface_frame(
            studio,
            desired_viewport,
            pixels_per_point,
            full_output.shapes,
            full_output.textures_delta,
            next_repaint,
        )
    }

    fn sync_viewport_and_overlays(
        &mut self,
        studio: &mut StudioState,
        inputs: ViewportOverlayInputs,
    ) -> bool {
        let show_3d_gizmo = ui::viewport::is_transform_gizmo_enabled(
            &studio.tabs.active().scene,
            studio.interaction.interaction_tool,
            studio.interaction.free_view,
            studio.tabs.active().render_preview,
            studio.interaction.show_transform_gizmo,
        );
        let gizmo_origin_override = resolve_gizmo_origin_override(studio);
        let walkthrough_capsule = resolve_walkthrough_capsule(studio);

        self.viewport_renderer
            .set_overlay_camera(studio.tabs.active().camera_3d);
        self.viewport_renderer
            .set_gizmo_mode(studio.interaction.gizmo_mode);
        self.viewport_renderer
            .set_show_gizmo(show_3d_gizmo || gizmo_origin_override.is_some());
        self.viewport_renderer.set_show_light_gizmos(
            studio.settings.ui_visibility.light_gizmos && !studio.tabs.active().render_preview,
        );
        self.viewport_renderer
            .set_gizmo_origin_override(gizmo_origin_override);
        self.viewport_renderer
            .set_placement_ghost(inputs.placement_ghost);
        self.viewport_renderer
            .set_poly_face_handle(inputs.poly_face_handle);
        self.viewport_renderer
            .set_character_overlay(inputs.character_overlay);
        self.viewport_renderer
            .set_walkthrough_capsule(walkthrough_capsule);
        self.sync_cursor_lock(studio);
        studio.mcp.debouncer.flush();
        let ref_plane_root = active_reference_plane_root(
            studio.tabs.active(),
            &studio.settings.workspaces,
            &studio.dialogs.export_dialog.output_dir,
        );
        self.viewport_renderer
            .set_reference_plane_root(ref_plane_root);
        {
            let tab = studio.tabs.active_mut();
            self.viewport_renderer.sync_scene_with_draft(
                &self.device,
                &self.queue,
                &tab.scene,
                inputs.hover_voxel,
                inputs.active_gizmo_axis,
                tab.scene.draft_mode,
            );
            tab.scene.dirty_viewport = false;
        }
        self.viewport_renderer.has_pending_gpu_rebuilds()
    }

    fn submit_surface_frame(
        &mut self,
        studio: &mut StudioState,
        desired_viewport: (u32, u32),
        pixels_per_point: f32,
        shapes: Vec<egui::epaint::ClippedShape>,
        textures_delta: egui::TexturesDelta,
        next_repaint: Option<Duration>,
    ) -> Result<RenderOutcome, RenderError> {
        let frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.surface_config);
                return Ok(RenderOutcome::SurfaceReconfigured);
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(RenderOutcome::Rendered(next_repaint)),
            Err(err) => return Err(RenderError::SurfaceTexture(err)),
        };

        let surface_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tessel-frame-encoder"),
            });

        {
            let tab = studio.tabs.active_mut();
            if tab.scene.active_mode == tessel_core::AppMode::Pixel
                && !tab.scene.is_view_renderer_locked()
            {
                let active_key = tab.scene.active_pixel_node().and_then(|nid| {
                    tab.scene
                        .pixel_canvases
                        .get(&nid)
                        .map(|c| (nid, c.width, c.height))
                });
                if active_key != tab.last_fitted_pixel_canvas {
                    if let Some((_nid, cw, ch)) = active_key {
                        let ppp = pixels_per_point.max(0.5);
                        let logical_vp = [
                            desired_viewport.0 as f32 / ppp,
                            desired_viewport.1 as f32 / ppp,
                        ];
                        if logical_vp[0] > 1.0 && logical_vp[1] > 1.0 {
                            tab.camera_2d.fit_canvas(logical_vp, (cw, ch));
                            tab.last_fitted_pixel_canvas = active_key;
                            self.egui_ctx.request_repaint();
                        }
                    } else {
                        tab.last_fitted_pixel_canvas = None;
                    }
                }
            } else {
                tab.last_fitted_pixel_canvas = None;
            }
            let is_voxel_vr = tab.scene.view_renderer.active
                && !tab.is_studio_workspace()
                && tab.scene.active_mode == tessel_core::AppMode::Voxel;
            let effective_draft_mode = if is_voxel_vr {
                !studio.walkthrough.look_dev.shadow_preview
            } else {
                tab.scene.draft_mode
            };
            self.viewport_renderer.render_with_options(
                &self.queue,
                &mut encoder,
                &tab.scene,
                &tab.camera_3d,
                &tab.camera_2d,
                pixels_per_point,
                tessel_render::ViewportRenderOptions {
                    render_preview: tab.render_preview,
                    draft_mode: effective_draft_mode,
                },
                tab.display_light_azimuth,
                tab.display_light_elevation,
            );
        }

        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.surface_config.width, self.surface_config.height],
            pixels_per_point,
        };
        let paint_jobs = self.egui_ctx.tessellate(shapes, pixels_per_point);
        for (id, image_delta) in &textures_delta.set {
            self.egui_renderer
                .update_texture(&self.device, &self.queue, *id, image_delta);
        }
        self.egui_renderer.update_buffers(
            &self.device,
            &self.queue,
            &mut encoder,
            &paint_jobs,
            &screen_descriptor,
        );
        {
            let render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("tessel-egui-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            self.egui_renderer.render(
                &mut render_pass.forget_lifetime(),
                &paint_jobs,
                &screen_descriptor,
            );
        }
        for id in &textures_delta.free {
            self.egui_renderer.free_texture(id);
        }

        self.queue.submit(Some(encoder.finish()));
        frame.present();
        Ok(RenderOutcome::Rendered(next_repaint))
    }
}

struct ViewportOverlayInputs {
    hover_voxel: Option<tessel_core::VoxelCoord>,
    active_gizmo_axis: Option<tessel_render::GizmoAxis>,
    placement_ghost: Option<tessel_render::PlacementGhost>,
    poly_face_handle: Option<tessel_render::PolyFaceHandleOverlay>,
    character_overlay: tessel_render::CharacterViewportOverlay,
}

fn resolve_gizmo_origin_override(studio: &StudioState) -> Option<[f32; 3]> {
    let tab = studio.tabs.active();
    let eff_gadget_vis = ui::viewport::effective_gadget_visibility(
        studio.interaction.gadget_visibility,
        tab.render_preview,
    );
    let can_show_3d = !tab.scene.is_view_renderer_locked()
        && tab.scene.active_mode != tessel_core::AppMode::Pixel;
    let cam_override = (can_show_3d && !tab.render_preview && eff_gadget_vis.camera)
        .then_some(studio.interaction.selected_showcase_camera)
        .flatten()
        .map(|handle| {
            ui::viewport::showcase_camera_handle_world_pos(&tab.showcase_camera, handle).to_array()
        });
    let sun_override = (can_show_3d && eff_gadget_vis.sun)
        .then_some(studio.interaction.light_gizmo_selection.sun_handle)
        .flatten()
        .map(|handle| {
            let scene_bounds = ui::viewport::scene_world_bounds(&tab.scene);
            ui::viewport::sun_handle_world_pos(
                &tab.camera_3d,
                (tab.display_light_azimuth, tab.display_light_elevation),
                scene_bounds,
                handle,
            )
            .to_array()
        });
    let light_target_override =
        (can_show_3d && !tab.render_preview && studio.settings.ui_visibility.light_gizmos)
            .then_some(studio.interaction.light_gizmo_selection.spot_rim_target)
            .flatten()
            .filter(|&lid| tab.scene.selected_node == Some(lid))
            .and_then(|lid| ui::viewport::scene_light_target_world_pos(&tab.scene, lid))
            .map(|p| p.to_array());
    cam_override.or(sun_override).or(light_target_override)
}

fn resolve_walkthrough_capsule(studio: &StudioState) -> Option<WalkthroughCapsuleOverlay> {
    let vr = studio.tabs.active().scene.view_renderer;
    if vr.active
        && vr.active_helper == ViewRendererHelper::SpawnCharacterHelper
        && studio.walkthrough.camera_view
            == ui::view_renderer_bar::WalkthroughCameraView::ThirdPerson
    {
        studio
            .walkthrough
            .character
            .map(|ch| WalkthroughCapsuleOverlay {
                feet_position: ch.feet_position.to_array(),
                height: ch.config.height,
                radius: ch.config.radius,
                yaw: ch.yaw,
                grounded: ch.grounded,
                blocked_by_wall: ch.blocked_by_wall,
                visual: studio.walkthrough.helper_visual,
                walk_phase: studio.walkthrough.walk_phase,
                walk_blend: studio.walkthrough.walk_blend,
            })
    } else {
        None
    }
}

#[allow(dead_code)]
fn _assert_frame_ui_outputs_used(_: &FrameUiOutputs) {}
