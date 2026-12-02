use std::path::PathBuf;

use egui::{CornerRadius, RichText};
use tessel_ai::headless::TurntableArgs;
use tessel_core::{AppMode, SceneState};
use tessel_io::{
    export_scene_to_dir_with_options, resolve_safe_export_path, ExportFormat, ExportOptions,
    ExportPivot, ExportPreset, ExportUpAxis, GifExportOptions, IoError, SpriteSheetOptions,
};
use tessel_render::OrbitCamera;

use super::icons::{self, ToolIcon};
use super::theme::tokens;

pub enum ExportAction {
    None,
    TurntableGif(TurntableArgs),
    ViewportScreenshot(PathBuf),
    SpriteSheet(PathBuf, SpriteSheetOptions),
}

fn filename_stem<'a>(filename: &'a str, fallback: &'a str) -> &'a str {
    std::path::Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
}

pub struct ExportDialogState {
    pub open: bool,
    pub format: ExportFormat,
    pub preset: ExportPreset,
    pub use_custom_scale: bool,
    pub custom_scale: f32,
    pub up_axis: ExportUpAxis,
    pub pivot: ExportPivot,
    pub selected_only: bool,
    pub sprite_padding_px: u32,
    pub sprite_columns: u32,
    pub gif_quality: u8,
    pub gif_loop_count: u16,
    pub filename: String,
    pub output_dir: PathBuf,
    pub turntable_size: u32,
    pub turntable_frames: u32,
    pub turntable_fps: u32,
    pub turntable_clip: Option<usize>,
    pub status_message: Option<Result<String, String>>,
    pub folder_picker: super::AsyncJobSlot<Option<PathBuf>>,
}

impl Default for ExportDialogState {
    fn default() -> Self {
        Self {
            open: false,
            format: ExportFormat::Glb,
            preset: ExportPreset::Godot4,
            use_custom_scale: false,
            custom_scale: 1.0,
            up_axis: ExportUpAxis::YUp,
            pivot: ExportPivot::Keep,
            selected_only: false,
            sprite_padding_px: 0,
            sprite_columns: 0,
            gif_quality: GifExportOptions::default().quality,
            gif_loop_count: 0,
            filename: "asset.glb".into(),
            output_dir: crate::settings::default_export_dir(),
            turntable_size: 320,
            turntable_frames: 16,
            turntable_fps: 12,
            turntable_clip: None,
            status_message: None,
            folder_picker: super::AsyncJobSlot::default(),
        }
    }
}

impl ExportDialogState {
    pub fn build_export_options(&self) -> ExportOptions {
        ExportOptions {
            preset: self.preset,
            custom_scale: self.use_custom_scale.then(|| {
                if self.custom_scale.is_finite() {
                    self.custom_scale.clamp(0.001, 10_000.0)
                } else {
                    1.0
                }
            }),
            up_axis: self.up_axis,
            pivot: self.pivot,
            selected_only: self.selected_only,
            sprite_sheet: SpriteSheetOptions {
                padding_px: self.sprite_padding_px.min(64),
                columns: (self.sprite_columns > 0).then(|| self.sprite_columns.min(128)),
            },
            gif: GifExportOptions {
                quality: self.gif_quality.clamp(1, 100),
                loop_count: (self.gif_loop_count > 0).then_some(self.gif_loop_count),
            },
        }
    }
}

/// Returns true when `.gif` export should render a 3D turntable rather than a 2D pixel animation.
pub fn is_3d_turntable_gif(scene: &SceneState, format: ExportFormat) -> bool {
    format == ExportFormat::Gif
        && (scene.active_mode != AppMode::Pixel || scene.active_pixel_node().is_none())
}

/// Validates and builds [`TurntableArgs`] from the current dialog state and 3D viewport camera.
pub fn build_turntable_args(
    state: &ExportDialogState,
    camera: &OrbitCamera,
) -> Result<TurntableArgs, IoError> {
    let target_path = resolve_safe_export_path(&state.output_dir, &state.filename)?;
    let size = state.turntable_size.clamp(64, 512);
    Ok(TurntableArgs {
        allowed_export_dir: state.output_dir.clone(),
        target_path,
        is_workspace: false,
        workspace_root: None,
        width: size,
        height: size,
        frames: state.turntable_frames.clamp(4, 36),
        fps: state.turntable_fps.clamp(2, 30),
        preview: true,
        clip_name: None,
        clip_index: state.turntable_clip,
        camera: *camera,
        gif_quality: state.gif_quality.clamp(1, 100),
        gif_loop_count: state.gif_loop_count,
    })
}

pub fn show_export_dialog(
    ctx: &egui::Context,
    scene: &SceneState,
    camera_3d: &OrbitCamera,
    state: &mut ExportDialogState,
) -> ExportAction {
    match state.folder_picker.poll() {
        Ok(Some(Some(chosen))) => {
            state.output_dir = chosen;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => state.status_message = Some(Err(err.into())),
    }
    if state.folder_picker.is_busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    if !state.open {
        return ExportAction::None;
    }

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.open = false;
        return ExportAction::None;
    }

    let mut action = ExportAction::None;
    let mut open = state.open;
    let turntable_mode = is_3d_turntable_gif(scene, state.format);

    egui::Window::new("Export Asset")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .min_width(390.0)
        .show(ctx, |ui| {
            ui.label(
                RichText::new("Format")
                    .size(11.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.horizontal_wrapped(|ui| {
                for fmt in ExportFormat::ALL {
                    let selected = state.format == fmt;
                    if ui
                        .selectable_label(selected, format!(".{}", fmt.extension()))
                        .clicked()
                    {
                        state.format = fmt;
                        let stem = filename_stem(&state.filename, "asset");
                        state.filename = format!("{stem}.{}", fmt.extension());
                    }
                }
            });

            ui.add_space(8.0);
            if turntable_mode {
                ui.label(
                    RichText::new("3D Turntable GIF")
                        .size(11.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.horizontal(|ui| {
                    ui.label("Resolution:");
                    for sz in [256u32, 320, 512] {
                        if ui
                            .selectable_label(state.turntable_size == sz, format!("{sz}px"))
                            .clicked()
                        {
                            state.turntable_size = sz;
                        }
                    }
                });
                ui.add(egui::Slider::new(&mut state.turntable_frames, 8..=36).text("Frames"));
                ui.add(egui::Slider::new(&mut state.turntable_fps, 4..=24).text("FPS"));
                ui.add(egui::Slider::new(&mut state.gif_quality, 1..=100).text("GIF Quality"));
                ui.horizontal(|ui| {
                    ui.label("Loop Count (0 = ∞):");
                    ui.add(
                        egui::DragValue::new(&mut state.gif_loop_count)
                            .range(0..=65535)
                            .speed(0.2),
                    );
                });
                if let Some(rig) = scene.character_rig.as_ref() {
                    if !rig.animations.is_empty() {
                        if let Some(ci) = state.turntable_clip {
                            if ci >= rig.animations.len() {
                                state.turntable_clip = None;
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Animation:");
                            if ui
                                .selectable_label(state.turntable_clip.is_none(), "Static")
                                .clicked()
                            {
                                state.turntable_clip = None;
                            }
                            for (idx, clip) in rig.animations.iter().enumerate() {
                                ui.push_id(idx, |ui| {
                                    if ui
                                        .selectable_label(
                                            state.turntable_clip == Some(idx),
                                            &clip.name,
                                        )
                                        .clicked()
                                    {
                                        state.turntable_clip = Some(idx);
                                    }
                                });
                            }
                        });
                    }
                }
            } else if matches!(
                state.format,
                ExportFormat::Glb | ExportFormat::Obj | ExportFormat::Stl
            ) {
                ui.label(
                    RichText::new("Engine Preset")
                        .size(11.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.horizontal_wrapped(|ui| {
                    for preset in ExportPreset::ALL {
                        if ui
                            .selectable_label(state.preset == preset, preset.label())
                            .clicked()
                        {
                            state.preset = preset;
                        }
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut state.use_custom_scale, "Custom Scale");
                    if state.use_custom_scale {
                        ui.add(
                            egui::DragValue::new(&mut state.custom_scale)
                                .speed(0.05)
                                .range(0.001..=10_000.0)
                                .suffix("×"),
                        );
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Up Axis:");
                    for axis in ExportUpAxis::ALL {
                        if ui
                            .selectable_label(state.up_axis == axis, axis.label())
                            .clicked()
                        {
                            state.up_axis = axis;
                        }
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Pivot:");
                    for pv in ExportPivot::ALL {
                        if ui
                            .selectable_label(state.pivot == pv, pv.label())
                            .clicked()
                        {
                            state.pivot = pv;
                        }
                    }
                });
                ui.checkbox(&mut state.selected_only, "Selected Node Only");
            } else if matches!(state.format, ExportFormat::Vox | ExportFormat::Png) {
                ui.checkbox(&mut state.selected_only, "Selected Node Only");
            } else if state.format == ExportFormat::Gif {
                ui.add(egui::Slider::new(&mut state.gif_quality, 1..=100).text("GIF Quality"));
                ui.horizontal(|ui| {
                    ui.label("Loop Count (0 = ∞):");
                    ui.add(
                        egui::DragValue::new(&mut state.gif_loop_count)
                            .range(0..=65535)
                            .speed(0.2),
                    );
                });
                ui.checkbox(&mut state.selected_only, "Selected Node Only");
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("Filename:");
                ui.text_edit_singleline(&mut state.filename);
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Output Dir:");
                let mut dir_text = state.output_dir.to_string_lossy().into_owned();
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut dir_text)
                        .desired_width(220.0)
                        .font(egui::TextStyle::Monospace),
                );
                if resp.changed() {
                    let trimmed = dir_text.trim();
                    if !trimmed.is_empty() {
                        state.output_dir = PathBuf::from(trimmed);
                    }
                }
                if ui.button("Browse…").clicked() {
                    let initial_dir = if state.output_dir.exists() {
                        Some(state.output_dir.clone())
                    } else {
                        state
                            .output_dir
                            .parent()
                            .filter(|p| p.exists())
                            .map(PathBuf::from)
                    };
                    state.folder_picker.spawn(move || {
                        let mut picker = rfd::FileDialog::new();
                        if let Some(dir) = initial_dir {
                            picker = picker.set_directory(&dir);
                        }
                        picker.pick_folder()
                    });
                }
            });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let export_btn = egui::Button::new(
                    RichText::new("Export Now")
                        .strong()
                        .color(tokens::ON_PRIMARY),
                )
                .fill(tokens::PRIMARY_CONTAINER)
                .corner_radius(CornerRadius::same(4));
                if ui.add(export_btn).clicked() {
                    if let Err(err) = std::fs::create_dir_all(&state.output_dir) {
                        state.status_message =
                            Some(Err(format!("Failed to create output dir: {err}")));
                    } else if turntable_mode {
                        match build_turntable_args(state, camera_3d) {
                            Ok(args) => {
                                action = ExportAction::TurntableGif(args);
                            }
                            Err(err) => {
                                state.status_message = Some(Err(err.to_string()));
                            }
                        }
                    } else {
                        let opts = state.build_export_options();
                        match export_scene_to_dir_with_options(
                            scene,
                            &state.output_dir,
                            &state.filename,
                            state.format,
                            opts,
                        ) {
                            Ok(report) => {
                                state.status_message = Some(Ok(format!(
                                    "Saved {} ({} bytes, {} tris)",
                                    report.output_path, report.file_size_bytes, report.triangles
                                )));
                            }
                            Err(err) => {
                                state.status_message = Some(Err(err.to_string()));
                            }
                        }
                    }
                }
                if icons::hud_icon_button(ui, ToolIcon::Close, "Close", false) {
                    state.open = false;
                }
            });

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button("Viewport Screenshot (PNG)")
                    .on_hover_text("Capture current viewport framebuffer as PNG into Output Dir")
                    .clicked()
                {
                    let stem = filename_stem(&state.filename, "viewport");
                    let shot_name = format!("{stem}_screenshot.png");
                    match resolve_safe_export_path(&state.output_dir, &shot_name) {
                        Ok(target_path) => {
                            action = ExportAction::ViewportScreenshot(target_path);
                        }
                        Err(err) => {
                            state.status_message = Some(Err(err.to_string()));
                        }
                    }
                }
                if let Some(pixel_id) = scene.active_pixel_node() {
                    if scene.pixel_canvases.contains_key(&pixel_id)
                        && ui
                            .button("Export Sprite Sheet")
                            .on_hover_text(
                                "Pack all pixel frames into a PNG sprite sheet (strip or grid with padding)",
                            )
                            .clicked()
                    {
                        let stem = filename_stem(&state.filename, "sprite");
                        let sheet_name = format!("{stem}_sheet.png");
                        match resolve_safe_export_path(&state.output_dir, &sheet_name) {
                            Ok(target_path) => {
                                let sheet_opts = state.build_export_options().sprite_sheet;
                                action = ExportAction::SpriteSheet(target_path, sheet_opts);
                            }
                            Err(err) => {
                                state.status_message = Some(Err(err.to_string()));
                            }
                        }
                    }
                }
            });
            if scene
                .active_pixel_node()
                .is_some_and(|id| scene.pixel_canvases.contains_key(&id))
            {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Sheet:")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.add(
                        egui::DragValue::new(&mut state.sprite_padding_px)
                            .range(0..=64)
                            .prefix("Pad ")
                            .suffix("px"),
                    );
                    ui.add(
                        egui::DragValue::new(&mut state.sprite_columns)
                            .range(0..=128)
                            .prefix("Cols "),
                    )
                    .on_hover_text("0 = single horizontal strip; >=1 = 2D grid columns");
                });
            }

            if let Some(msg) = &state.status_message {
                ui.add_space(6.0);
                match msg {
                    Ok(ok) => {
                        ui.label(RichText::new(ok).size(11.0).color(tokens::PRIMARY));
                    }
                    Err(err) => {
                        ui.label(RichText::new(err).size(11.0).color(tokens::ERROR));
                    }
                }
            }
        });
    state.open = open && state.open;
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::{Command, HistoryStack};

    #[test]
    fn is_3d_turntable_gif_routes_by_mode_and_canvas() {
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::LowPoly;
        assert!(is_3d_turntable_gif(&scene, ExportFormat::Gif));
        assert!(!is_3d_turntable_gif(&scene, ExportFormat::Glb));

        scene.active_mode = AppMode::Pixel;
        assert!(
            is_3d_turntable_gif(&scene, ExportFormat::Gif),
            "pixel mode without pixel canvas falls back to 3D turntable"
        );

        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePixelCanvas {
                    name: "Sprite".into(),
                    width: 16,
                    height: 16,
                },
            )
            .unwrap();
        assert!(
            !is_3d_turntable_gif(&scene, ExportFormat::Gif),
            "pixel mode with active pixel canvas uses 2D pixel GIF export"
        );
    }

    #[test]
    fn build_turntable_args_validates_path_and_clamps_values() {
        let cam = OrbitCamera::new();
        let mut state = ExportDialogState {
            output_dir: std::env::temp_dir(),
            filename: "../escape.gif".into(),
            ..Default::default()
        };
        assert!(build_turntable_args(&state, &cam).is_err());

        state.filename = "showcase.gif".into();
        state.turntable_size = 2048;
        state.turntable_frames = 99;
        state.turntable_fps = 1;
        state.turntable_clip = Some(1);
        let args = build_turntable_args(&state, &cam).unwrap();
        assert_eq!(args.width, 512);
        assert_eq!(args.height, 512);
        assert_eq!(args.frames, 36);
        assert_eq!(args.fps, 2);
        assert_eq!(args.clip_index, Some(1));
        assert!(args.preview);
    }

    #[test]
    fn default_export_dir_uses_os_home_tessel_project() {
        let dir = crate::settings::default_export_dir();
        assert_eq!(
            dir.file_name().and_then(|n| n.to_str()),
            Some("tessel-project")
        );
        if let Some(user_dirs) = directories::UserDirs::new() {
            assert_eq!(dir, user_dirs.home_dir().join("tessel-project"));
        }
    }

    #[test]
    fn filename_stem_preserves_multidot_names_and_uses_fallback() {
        assert_eq!(filename_stem("my.v2.glb", "asset"), "my.v2");
        assert_eq!(filename_stem("hero.png", "asset"), "hero");
        assert_eq!(filename_stem("", "viewport"), "viewport");
        assert_eq!(filename_stem(".hidden", "viewport"), ".hidden");
    }
}
