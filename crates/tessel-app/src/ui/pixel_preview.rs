use std::time::Duration;

use egui::{
    pos2, Color32, ColorImage, CornerRadius, Rect, RichText, Sense, Stroke, TextureHandle,
    TextureOptions, Vec2,
};
use tessel_core::{AppMode, SceneState};

use super::theme::tokens;

/// Zoom preset for the read-only 2D Pixel Preview window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PixelPreviewZoom {
    OneToOne,
    TwoX,
    FourX,
    #[default]
    Fit,
}

impl PixelPreviewZoom {
    pub const ALL: [Self; 4] = [Self::OneToOne, Self::TwoX, Self::FourX, Self::Fit];

    pub fn label(self) -> &'static str {
        match self {
            Self::OneToOne => "1:1",
            Self::TwoX => "2x",
            Self::FourX => "4x",
            Self::Fit => "Fit",
        }
    }
}

/// Backdrop swatch behind transparent pixels in the 2D Pixel Preview window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PixelPreviewBackdrop {
    #[default]
    Checkerboard,
    Dark,
    Light,
}

impl PixelPreviewBackdrop {
    pub const ALL: [Self; 3] = [Self::Checkerboard, Self::Dark, Self::Light];

    pub fn label(self) -> &'static str {
        match self {
            Self::Checkerboard => "Checker",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

/// Local UI state for the read-only 2D Pixel Preview window (never mutates `SceneState`).
pub struct PixelPreviewState {
    pub open: bool,
    pub zoom: PixelPreviewZoom,
    pub playing: bool,
    pub tiled_3x3: bool,
    pub backdrop: PixelPreviewBackdrop,
    pub preview_frame: usize,
    last_step_time: Option<f64>,
    texture: Option<TextureHandle>,
    rgba_scratch: Vec<u8>,
    last_upload_key: Option<(u64, u64, Option<tessel_core::NodeId>, usize, u32, u32)>,
}

impl Default for PixelPreviewState {
    fn default() -> Self {
        Self {
            open: false,
            zoom: PixelPreviewZoom::Fit,
            playing: false,
            tiled_3x3: false,
            backdrop: PixelPreviewBackdrop::Checkerboard,
            preview_frame: 0,
            last_step_time: None,
            texture: None,
            rgba_scratch: Vec::new(),
            last_upload_key: None,
        }
    }
}

fn active_pixel_canvas(scene: &SceneState) -> Option<&tessel_core::PixelCanvas> {
    scene
        .active_pixel_node()
        .and_then(|id| scene.pixel_canvases.get(&id))
}

impl PixelPreviewState {
    /// Returns true only when the 2D Pixel Preview is eligible to display.
    pub fn is_visible_for(scene: &SceneState, is_studio_workspace: bool, open: bool) -> bool {
        open && !is_studio_workspace && scene.active_mode == AppMode::Pixel
    }

    fn advance_playback(
        &mut self,
        now: f64,
        frame_count: usize,
        active_frame: usize,
        fps: u16,
    ) -> Option<Duration> {
        let count = frame_count.max(1);
        if !self.playing || count <= 1 {
            self.preview_frame = active_frame.min(count - 1);
            self.last_step_time = None;
            return None;
        }
        let clamped_fps = f64::from(fps.max(1));
        let frame_dt = 1.0 / clamped_fps;
        match self.last_step_time {
            None => {
                self.last_step_time = Some(now);
            }
            Some(prev) => {
                let elapsed = (now - prev).max(0.0);
                if elapsed >= frame_dt {
                    let steps = (elapsed / frame_dt).floor() as usize;
                    self.preview_frame = (self.preview_frame + steps.max(1)) % count;
                    self.last_step_time = Some(now);
                }
            }
        }
        if self.preview_frame >= count {
            self.preview_frame = 0;
        }
        Some(Duration::from_secs_f64(frame_dt))
    }

    fn ensure_texture(
        &mut self,
        ctx: &egui::Context,
        scene: &SceneState,
        frame_idx: usize,
    ) -> Option<(egui::TextureId, [u32; 2])> {
        let canvas = active_pixel_canvas(scene)?;
        let w = canvas.width.max(1);
        let h = canvas.height.max(1);
        let key = (
            scene.scene_uid(),
            scene.revision,
            scene.active_pixel_node(),
            frame_idx,
            w,
            h,
        );
        if self.last_upload_key != Some(key) || self.texture.is_none() {
            canvas.composite_frame_rgba_into(frame_idx, &scene.palette, &mut self.rgba_scratch);
            let expected_len = (w as usize).saturating_mul(h as usize).saturating_mul(4);
            if self.rgba_scratch.len() != expected_len {
                self.rgba_scratch.resize(expected_len, 0);
            }
            let image =
                ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &self.rgba_scratch);
            match self.texture.as_mut() {
                Some(handle) => handle.set(image, TextureOptions::NEAREST),
                None => {
                    self.texture = Some(ctx.load_texture(
                        "tessel_pixel_2d_preview",
                        image,
                        TextureOptions::NEAREST,
                    ));
                }
            }
            self.last_upload_key = Some(key);
        }
        self.texture.as_ref().map(|t| (t.id(), [w, h]))
    }
}

/// Computes the display size (in logical points) of a single tile for the chosen zoom preset.
pub fn compute_tile_display_size(
    canvas_w: u32,
    canvas_h: u32,
    zoom: PixelPreviewZoom,
    tiled_3x3: bool,
    available: Vec2,
) -> Vec2 {
    let w = (canvas_w.max(1)) as f32;
    let h = (canvas_h.max(1)) as f32;
    match zoom {
        PixelPreviewZoom::OneToOne => Vec2::new(w, h),
        PixelPreviewZoom::TwoX => Vec2::new(w * 2.0, h * 2.0),
        PixelPreviewZoom::FourX => Vec2::new(w * 4.0, h * 4.0),
        PixelPreviewZoom::Fit => {
            let tiles = if tiled_3x3 { 3.0 } else { 1.0 };
            let avail_w = (available.x - 16.0).max(32.0) / tiles;
            let avail_h = (available.y - 16.0).max(32.0) / tiles;
            let scale = (avail_w / w).min(avail_h / h).max(0.1);
            Vec2::new((w * scale).floor().max(1.0), (h * scale).floor().max(1.0))
        }
    }
}

fn paint_backdrop(painter: &egui::Painter, rect: Rect, backdrop: PixelPreviewBackdrop) {
    match backdrop {
        PixelPreviewBackdrop::Dark => {
            painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(24, 26, 30));
        }
        PixelPreviewBackdrop::Light => {
            painter.rect_filled(rect, CornerRadius::ZERO, Color32::from_rgb(232, 234, 238));
        }
        PixelPreviewBackdrop::Checkerboard => {
            let visible = rect.intersect(painter.clip_rect());
            if !visible.is_positive() {
                return;
            }
            let clipped = painter.with_clip_rect(visible);
            let cell = 10.0_f32;
            let c0 = Color32::from_rgb(56, 58, 64);
            let c1 = Color32::from_rgb(42, 44, 49);
            clipped.rect_filled(visible, CornerRadius::ZERO, c0);
            let c_start = ((visible.min.x - rect.min.x) / cell).floor().max(0.0) as i32;
            let c_end = ((visible.max.x - rect.min.x) / cell).ceil().max(0.0) as i32;
            let r_start = ((visible.min.y - rect.min.y) / cell).floor().max(0.0) as i32;
            let r_end = ((visible.max.y - rect.min.y) / cell).ceil().max(0.0) as i32;
            for r in r_start..r_end {
                for c in c_start..c_end {
                    if (r + c) % 2 == 0 {
                        continue;
                    }
                    let min = pos2(rect.min.x + c as f32 * cell, rect.min.y + r as f32 * cell);
                    let max = pos2(
                        (min.x + cell).min(visible.max.x),
                        (min.y + cell).min(visible.max.y),
                    );
                    clipped.rect_filled(Rect::from_min_max(min, max), CornerRadius::ZERO, c1);
                }
            }
        }
    }
}

/// Renders the read-only 2D Pixel Preview window when in standalone `AppMode::Pixel`.
pub fn show_pixel_preview(
    ctx: &egui::Context,
    scene: &SceneState,
    is_studio_workspace: bool,
    state: &mut PixelPreviewState,
) {
    if !PixelPreviewState::is_visible_for(scene, is_studio_workspace, state.open) {
        return;
    }

    let Some(canvas) = active_pixel_canvas(scene) else {
        return;
    };
    let now = ctx.input(|i| i.time);
    let frame_count = canvas.frames.len().max(1);
    let active_frame = canvas.active_frame;
    let fps = canvas.fps.max(1);
    if let Some(repaint_after) = state.advance_playback(now, frame_count, active_frame, fps) {
        ctx.request_repaint_after(repaint_after);
    }

    let mut window_open = state.open;
    egui::Window::new("2D Pixel Preview")
        .open(&mut window_open)
        .collapsible(false)
        .resizable(true)
        .default_size([400.0, 440.0])
        .min_size([280.0, 260.0])
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for preset in PixelPreviewZoom::ALL {
                    if ui
                        .selectable_label(state.zoom == preset, preset.label())
                        .clicked()
                    {
                        state.zoom = preset;
                    }
                }
                ui.separator();
                let play_label = if state.playing { "Pause" } else { "Play" };
                if ui
                    .add_enabled(
                        frame_count > 1,
                        egui::Button::new(RichText::new(play_label).size(11.5)),
                    )
                    .on_hover_text("Play/Pause local 2D animation loop (read-only)")
                    .clicked()
                {
                    state.playing = !state.playing;
                }
                ui.label(
                    RichText::new(format!(
                        "F{}/{} · {}fps",
                        state.preview_frame + 1,
                        frame_count,
                        fps
                    ))
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
                );
            });

            ui.horizontal_wrapped(|ui| {
                let tile_label = if state.tiled_3x3 {
                    "Tile 3×3"
                } else {
                    "Tile 1×1"
                };
                if ui
                    .selectable_label(state.tiled_3x3, tile_label)
                    .on_hover_text("Toggle 1×1 vs 3×3 tiled wrap for seamless tileset check")
                    .clicked()
                {
                    state.tiled_3x3 = !state.tiled_3x3;
                }
                ui.separator();
                for bg in PixelPreviewBackdrop::ALL {
                    if ui
                        .selectable_label(state.backdrop == bg, bg.label())
                        .clicked()
                    {
                        state.backdrop = bg;
                    }
                }
            });

            ui.separator();

            let Some((tex_id, [w, h])) = state.ensure_texture(ctx, scene, state.preview_frame)
            else {
                return;
            };
            let avail = ui.available_size();
            let tile_size = compute_tile_display_size(w, h, state.zoom, state.tiled_3x3, avail);
            let grid_count = if state.tiled_3x3 { 3 } else { 1 };
            let total_size = tile_size * (grid_count as f32);

            egui::ScrollArea::both()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let container_size = Vec2::new(
                        total_size.x.max(ui.available_width()),
                        total_size.y.max(ui.available_height()),
                    );
                    let (container_rect, _) =
                        ui.allocate_exact_size(container_size, Sense::hover());
                    let origin = pos2(
                        container_rect.center().x - total_size.x * 0.5,
                        container_rect.center().y - total_size.y * 0.5,
                    );
                    let full_rect = Rect::from_min_size(origin, total_size);
                    paint_backdrop(ui.painter(), full_rect, state.backdrop);

                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    for row in 0..grid_count {
                        for col in 0..grid_count {
                            let tile_min = pos2(
                                origin.x + col as f32 * tile_size.x,
                                origin.y + row as f32 * tile_size.y,
                            );
                            let tile_rect = Rect::from_min_size(tile_min, tile_size);
                            ui.painter().image(tex_id, tile_rect, uv, Color32::WHITE);
                        }
                    }

                    ui.painter().rect_stroke(
                        full_rect,
                        CornerRadius::ZERO,
                        Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
                        egui::StrokeKind::Outside,
                    );
                    if state.tiled_3x3 {
                        let center_rect = Rect::from_min_size(
                            pos2(origin.x + tile_size.x, origin.y + tile_size.y),
                            tile_size,
                        );
                        ui.painter().rect_stroke(
                            center_rect,
                            CornerRadius::ZERO,
                            Stroke::new(1.0_f32, tokens::PRIMARY),
                            egui::StrokeKind::Inside,
                        );
                    }
                });
        });

    state.open = window_open;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::{create_project_scene, NewProjectKind};

    #[test]
    fn pv1_mode_gating_allows_only_standalone_pixel() {
        let (pixel_scene, _) = create_project_scene(NewProjectKind::Pixel).unwrap();
        assert!(PixelPreviewState::is_visible_for(&pixel_scene, false, true));
        assert!(!PixelPreviewState::is_visible_for(&pixel_scene, true, true));
        assert!(!PixelPreviewState::is_visible_for(
            &pixel_scene,
            false,
            false
        ));

        let (voxel_scene, _) = create_project_scene(NewProjectKind::Voxel).unwrap();
        assert!(!PixelPreviewState::is_visible_for(
            &voxel_scene,
            false,
            true
        ));
    }

    #[test]
    fn pv1_zoom_presets_and_fit_respect_tiled_3x3() {
        let avail = Vec2::new(320.0, 320.0);
        assert_eq!(
            compute_tile_display_size(16, 16, PixelPreviewZoom::OneToOne, false, avail),
            Vec2::new(16.0, 16.0)
        );
        assert_eq!(
            compute_tile_display_size(16, 16, PixelPreviewZoom::TwoX, false, avail),
            Vec2::new(32.0, 32.0)
        );
        assert_eq!(
            compute_tile_display_size(16, 16, PixelPreviewZoom::FourX, false, avail),
            Vec2::new(64.0, 64.0)
        );
        let fit_single = compute_tile_display_size(16, 16, PixelPreviewZoom::Fit, false, avail);
        let fit_tiled = compute_tile_display_size(16, 16, PixelPreviewZoom::Fit, true, avail);
        assert!(fit_single.x > fit_tiled.x * 2.5);
    }

    #[test]
    fn pv1_playback_advances_frames_without_mutating_scene() {
        let mut state = PixelPreviewState {
            playing: true,
            ..Default::default()
        };
        let dt = state.advance_playback(1.0, 4, 0, 10).unwrap();
        assert_eq!(dt, Duration::from_millis(100));
        assert_eq!(state.preview_frame, 0);

        state.advance_playback(1.15, 4, 0, 10);
        assert_eq!(state.preview_frame, 1);

        state.playing = false;
        assert!(state.advance_playback(1.25, 4, 2, 10).is_none());
        assert_eq!(state.preview_frame, 2);
    }

    #[test]
    fn pv1_window_renders_headless_in_standalone_pixel() {
        let (scene, _) = create_project_scene(NewProjectKind::Pixel).unwrap();
        let mut state = PixelPreviewState {
            open: true,
            tiled_3x3: true,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            show_pixel_preview(ctx, &scene, false, &mut state);
        });
        assert!(state.texture.is_some());
    }

    #[test]
    fn pv4_pixel_preview_backdrops_and_zero_dim_safety() {
        let (scene, _) = create_project_scene(NewProjectKind::Pixel).unwrap();
        let ctx = egui::Context::default();
        for backdrop in PixelPreviewBackdrop::ALL {
            let mut state = PixelPreviewState {
                open: true,
                backdrop,
                zoom: PixelPreviewZoom::TwoX,
                ..Default::default()
            };
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                show_pixel_preview(ctx, &scene, false, &mut state);
            });
            assert!(!out.shapes.is_empty());
            assert!(state.texture.is_some());
        }

        // Zero canvas dimensions must clamp cleanly to >= 1.0 without NaN or panic.
        let safe_fit =
            compute_tile_display_size(0, 0, PixelPreviewZoom::Fit, true, Vec2::new(10.0, 10.0));
        assert!(safe_fit.x >= 1.0 && safe_fit.x.is_finite());
        assert!(safe_fit.y >= 1.0 && safe_fit.y.is_finite());
    }

    #[test]
    fn pv4_pixel_preview_invalidates_texture_on_revision_change() {
        let (mut scene, mut history) = create_project_scene(NewProjectKind::Pixel).unwrap();
        let node_id = scene.active_pixel_node().unwrap();
        let layer_id = scene.pixel_canvases.get(&node_id).unwrap().frames[0]
            .active_layer_id()
            .unwrap();
        let mut state = PixelPreviewState {
            open: true,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            show_pixel_preview(ctx, &scene, false, &mut state);
        });
        let first_key = state.last_upload_key.unwrap();
        assert_eq!(first_key.1, scene.revision);
        assert_eq!(first_key.2, Some(node_id));

        // Mutate a pixel via CommandHistory so scene.revision increments.
        let color_idx = tessel_core::PaletteIndex::new(2).unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::DrawPixels {
                    node_id,
                    frame: tessel_core::FrameIndex(0),
                    layer_id,
                    edits: vec![tessel_core::PixelEdit {
                        coord: tessel_core::PixelCoord::new(0, 0),
                        color: Some(color_idx),
                    }],
                },
            )
            .unwrap();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            show_pixel_preview(ctx, &scene, false, &mut state);
        });
        let second_key = state.last_upload_key.unwrap();
        assert_ne!(second_key, first_key);
        assert_eq!(second_key.1, scene.revision);
        let c = scene.palette.get(color_idx).unwrap().color;
        assert_eq!(&state.rgba_scratch[0..4], &[c.r, c.g, c.b, c.a]);
    }
}
