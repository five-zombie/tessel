pub mod command_palette;
pub mod converter_dialog;
pub mod export_dialog;
pub mod icons;
pub mod inspector;
pub mod inspector_mesh_bake;
pub mod inspector_rig;
pub mod inspector_rig_parity;
pub mod mcp_dialog;
pub mod pixel_preview;
pub mod quick_start;
pub mod rotate_gizmo;
pub mod settings_dialog;
pub mod shortcuts_dialog;
pub mod status_bar;
pub mod studio_panel;
pub mod tab_bar;
pub mod theme;
pub mod timeline;
pub mod timeline_curve;
pub mod toolbar;
pub mod top_bar;
pub mod view_renderer_bar;
pub mod viewport;
pub mod virtual_studio_bar;

use std::sync::mpsc::{self, Receiver, TryRecvError};
use tessel_core::{AppMode, Command, HistoryStack, SceneState, SkyPreset, ViewportBackgroundMode};

use crate::settings::DefaultStudioBgPreset;

/// Non-blocking single-slot background task handle polled once per frame.
pub struct AsyncJobSlot<T: Send + 'static> {
    rx: Option<Receiver<T>>,
}

impl<T: Send + 'static> Default for AsyncJobSlot<T> {
    fn default() -> Self {
        Self { rx: None }
    }
}

impl<T: Send + 'static> AsyncJobSlot<T> {
    pub fn is_busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Spawns `job` on a background thread if no job is currently in flight.
    pub fn spawn(&mut self, job: impl FnOnce() -> T + Send + 'static) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(job());
        });
    }

    /// Non-blocking poll; returns `Ok(Some(value))` on completion, `Ok(None)` while running,
    /// or `Err(...)` if the background thread panicked/disconnected without sending a result.
    pub fn poll(&mut self) -> Result<Option<T>, &'static str> {
        let Some(rx) = self.rx.as_ref() else {
            return Ok(None);
        };
        match rx.try_recv() {
            Ok(val) => {
                self.rx = None;
                Ok(Some(val))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                Err("Background task failed unexpectedly.")
            }
        }
    }
}

const UI_LAST_ERROR_ID: &str = "tessel_ui_last_error";
const UI_WARNING_TOAST_ID: &str = "tessel_ui_warning_toast";
const UI_PAINT_BRUSH_SETTINGS_ID: &str = "tessel_lowpoly_paint_brush_settings";
const UI_VOXEL_CONVERT_SETTINGS_ID: &str = "tessel_voxel_convert_settings";
const UI_VOXEL_BOX_TOOL_SETTINGS_ID: &str = "tessel_voxel_box_tool_settings";
const UI_PIXEL_TO_VOXEL_DEPTH_ID: &str = "tessel_pixel_to_voxel_depth";
const UI_BILLBOARD_DIALOG_ID: &str = "tessel_ux4_billboard_dialog";
const UI_AUTO_UNWRAP_DIALOG_ID: &str = "tessel_ux4_auto_unwrap_dialog";
const UI_RIG_STATUS_ID: &str = "tessel_ui_rig_status";
const UI_ACTIVE_DEBOUNCES_ID: &str = "tessel_active_debounces";
const UI_VIRTUAL_STUDIO_REQ_ID: &str = "tessel_virtual_studio_open_req";
const UI_ACTIVE_TAB_IS_VS_ID: &str = "tessel_active_tab_is_virtual_studio";
const UI_ACTIVE_TAB_IS_STUDIO_ID: &str = "tessel_active_tab_is_studio_workspace";
const UI_CONVERTER_DIALOG_OPEN_ID: &str = "tessel_converter_dialog_open";
const UI_CHAR_VIEWPORT_GIZMO_PREFS_ID: &str = "tessel_char_viewport_gizmo_prefs";

/// Shared Character viewport gizmo & overlay state synchronized between `toolbar.rs`,
/// `inspector_rig.rs`, and `viewport.rs` (`CH-06`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterViewportGizmoPrefs {
    pub ik_handles_enabled: bool,
    pub onion_skin_enabled: bool,
    pub onion_frames: u8,
    pub motion_trail_enabled: bool,
    pub ik_root: Option<tessel_core::BoneId>,
    pub ik_mid: Option<tessel_core::BoneId>,
    pub ik_end: Option<tessel_core::BoneId>,
    pub ik_target: [f32; 3],
    pub ik_pole: [f32; 3],
}

impl Default for CharacterViewportGizmoPrefs {
    fn default() -> Self {
        Self {
            ik_handles_enabled: false,
            onion_skin_enabled: false,
            onion_frames: 1,
            motion_trail_enabled: false,
            ik_root: None,
            ik_mid: None,
            ik_end: None,
            ik_target: [0.11, 0.25, 0.25],
            ik_pole: [0.0, 0.0, 1.0],
        }
    }
}

pub fn character_viewport_gizmo_prefs(
    ctx: &egui::Context,
    scene_uid: u64,
) -> CharacterViewportGizmoPrefs {
    ctx.data(|d| {
        d.get_temp::<CharacterViewportGizmoPrefs>(egui::Id::new((
            UI_CHAR_VIEWPORT_GIZMO_PREFS_ID,
            scene_uid,
        )))
    })
    .unwrap_or_default()
}

pub fn set_character_viewport_gizmo_prefs(
    ctx: &egui::Context,
    scene_uid: u64,
    prefs: CharacterViewportGizmoPrefs,
) {
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new((UI_CHAR_VIEWPORT_GIZMO_PREFS_ID, scene_uid)),
            prefs,
        );
    });
}

/// Shared label lookup for optional `BoneId` combos.
pub(crate) fn bone_label_or(
    bones: &[(tessel_core::BoneId, String)],
    id: Option<tessel_core::BoneId>,
    empty_label: &str,
) -> String {
    id.and_then(|bid| {
        bones
            .iter()
            .find(|(i, _)| *i == bid)
            .map(|(_, n)| n.clone())
    })
    .unwrap_or_else(|| empty_label.to_string())
}

/// Shared 3-axis `DragValue` row with configurable optional range.
pub(crate) fn drag_vec3_row_range(
    ui: &mut egui::Ui,
    label: &str,
    v: &mut [f32; 3],
    speed: f32,
    range: Option<std::ops::RangeInclusive<f32>>,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .size(10.5)
                .color(theme::tokens::ON_SURFACE_VARIANT),
        );
        for (prefix, val) in ["X ", "Y ", "Z "].into_iter().zip(v.iter_mut()) {
            let mut dv = egui::DragValue::new(val)
                .speed(speed)
                .prefix(prefix)
                .fixed_decimals(2);
            if let Some(ref r) = range {
                dv = dv.range(r.clone());
            }
            let r = ui.add(dv);
            changed |= r.changed();
        }
    });
    changed
}

/// Shared unbounded 3-axis `DragValue` row.
pub(crate) fn drag_vec3_row(ui: &mut egui::Ui, label: &str, v: &mut [f32; 3], speed: f32) -> bool {
    drag_vec3_row_range(ui, label, v, speed, None)
}

/// egui 0.31's linear-RGB `color_edit_button_rgb` never double-gamma-encodes sRGB scene colors.
pub(crate) fn color_edit_srgb_f32(ui: &mut egui::Ui, rgb: &mut [f32; 3]) -> egui::Response {
    let mut srgb = [
        (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ];
    let resp = ui.color_edit_button_srgb(&mut srgb);
    if resp.changed() {
        *rgb = [
            f32::from(srgb[0]) / 255.0,
            f32::from(srgb[1]) / 255.0,
            f32::from(srgb[2]) / 255.0,
        ];
    }
    resp
}

/// Shared Viewport Background controls (mode, studio/sky presets, colors, sun glow)
/// used by both the Viewport HUD quick-switcher popover and the Inspector Environment panel (`B3`).
pub(crate) fn show_background_controls(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    debounce_id_salt: &str,
) {
    let is_pixel = scene.active_mode == AppMode::Pixel;
    let modes: &[(&str, ViewportBackgroundMode)] = if is_pixel {
        &[
            ("Solid", ViewportBackgroundMode::Solid),
            ("Gradient", ViewportBackgroundMode::Gradient),
            ("Checker", ViewportBackgroundMode::Checkerboard),
        ]
    } else {
        &[
            ("Solid", ViewportBackgroundMode::Solid),
            ("Gradient", ViewportBackgroundMode::Gradient),
            ("Checker", ViewportBackgroundMode::Checkerboard),
            ("Sky", ViewportBackgroundMode::Sky),
        ]
    };

    ui.horizontal_wrapped(|ui| {
        for &(label, mode) in modes {
            let selected = scene.environment.background_mode == mode;
            if ui.selectable_label(selected, label).clicked() && !selected {
                let mut next = scene.environment;
                next.background_mode = mode;
                if mode == ViewportBackgroundMode::Sky && next.sky_preset != SkyPreset::Custom {
                    next.apply_sky_preset(next.sky_preset);
                }
                exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetEnvironmentSettings(next),
                );
            }
        }
    });

    let mut env = scene.environment;
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
        r.changed()
    };

    if !is_pixel && env.background_mode == ViewportBackgroundMode::Sky {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (label, preset) in [
                ("Pagi", SkyPreset::Morning),
                ("Siang", SkyPreset::Daylight),
                ("Sore", SkyPreset::Afternoon),
                ("Senja", SkyPreset::Sunset),
                ("Malam", SkyPreset::Night),
                ("Custom", SkyPreset::Custom),
            ] {
                let selected = scene.environment.sky_preset == preset;
                if ui.selectable_label(selected, label).clicked() && !selected {
                    let mut next = scene.environment;
                    next.apply_sky_preset(preset);
                    exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetEnvironmentSettings(next),
                    );
                    env = scene.environment;
                }
            }
        });

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Sky Horizon")
                    .size(11.0)
                    .color(theme::tokens::ON_SURFACE_VARIANT),
            );
            if track(color_edit_srgb_f32(ui, &mut env.sky_horizon_color)) {
                env.sky_preset = SkyPreset::Custom;
            }
            ui.label(
                egui::RichText::new("Zenith")
                    .size(11.0)
                    .color(theme::tokens::ON_SURFACE_VARIANT),
            );
            if track(color_edit_srgb_f32(ui, &mut env.sky_zenith_color)) {
                env.sky_preset = SkyPreset::Custom;
            }
        });

        let _ = track(
            ui.add(
                egui::Slider::new(&mut env.sky_sun_glow, 0.0..=2.0)
                    .step_by(0.05)
                    .text("Sun Glow"),
            ),
        );
    } else {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for preset_kind in DefaultStudioBgPreset::ALL {
                let preset = preset_kind.to_environment_settings();
                if ui.small_button(preset_kind.label()).clicked() {
                    let mut next = scene.environment;
                    next.background_color = preset.background_color;
                    next.background_secondary_color = preset.background_secondary_color;
                    next.sky_preset = preset.sky_preset;
                    next.sky_horizon_color = preset.sky_horizon_color;
                    next.sky_zenith_color = preset.sky_zenith_color;
                    next.sky_sun_glow = preset.sky_sun_glow;
                    next.ibl_intensity = preset.ibl_intensity;
                    next.hemisphere_sky_color = preset.hemisphere_sky_color;
                    next.hemisphere_ground_color = preset.hemisphere_ground_color;
                    next.hemisphere_intensity = preset.hemisphere_intensity;
                    next.grid_color = preset.grid_color;
                    next.grid_opacity = preset.grid_opacity;
                    next.ground_shadow_opacity = preset.ground_shadow_opacity;
                    next.pedestal_color = preset.pedestal_color;
                    exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetEnvironmentSettings(next),
                    );
                    env = scene.environment;
                }
            }
        });

        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Background")
                    .size(11.0)
                    .color(theme::tokens::ON_SURFACE_VARIANT),
            );
            let _ = track(color_edit_srgb_f32(ui, &mut env.background_color));
            if matches!(
                env.background_mode,
                ViewportBackgroundMode::Gradient | ViewportBackgroundMode::Checkerboard
            ) {
                ui.label(
                    egui::RichText::new("Secondary")
                        .size(11.0)
                        .color(theme::tokens::ON_SURFACE_VARIANT),
                );
                let _ = track(color_edit_srgb_f32(ui, &mut env.background_secondary_color));
            }
        });
    }

    if changed || drag_stopped {
        commit_debounced_command(
            ui.ctx(),
            egui::Id::new(debounce_id_salt),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| Some(Command::SetEnvironmentSettings(s.environment)),
            Command::SetEnvironmentSettings(env),
        );
    }
}

/// Pending async file-dialog actions requested by character rig UI controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RigIoRequests {
    pub import_rig: bool,
    pub export_rig: bool,
}

impl RigIoRequests {
    pub fn merge(&mut self, other: Self) {
        self.import_rig |= other.import_rig;
        self.export_rig |= other.export_rig;
    }
}

/// Records a non-error character rig lifecycle status message in egui temporary storage.
pub fn set_rig_status(ctx: &egui::Context, msg: impl Into<String>) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(UI_RIG_STATUS_ID), msg.into()));
}

/// Reads the current character rig status message, if any.
pub fn rig_status(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<String>(egui::Id::new(UI_RIG_STATUS_ID)))
}

/// Clears any character rig status message (e.g. when switching to a brand-new rig).
pub fn clear_rig_status(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::new(UI_RIG_STATUS_ID)));
}

/// Records a UI-triggered command/history error in egui temporary storage so `app.rs`
/// can surface it in the shared error banner.
pub fn push_ui_error(ctx: &egui::Context, err: impl std::fmt::Display) {
    let msg = err.to_string();
    tracing::warn!("UI command error: {msg}");
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(UI_LAST_ERROR_ID), msg));
}

/// Records whether the currently rendered tab is a Virtual Studio tab so nested UI panels
/// (such as the Outliner) can disable recursive Virtual Studio isolation.
pub fn set_active_tab_is_virtual_studio(ctx: &egui::Context, is_vs: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(UI_ACTIVE_TAB_IS_VS_ID), is_vs));
}

/// Reads whether the currently rendered tab is a Virtual Studio tab.
pub fn active_tab_is_virtual_studio(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(UI_ACTIVE_TAB_IS_VS_ID)))
        .unwrap_or(false)
}

/// Records whether the currently rendered tab is a `.tesselstudio` Assembly workspace (`MF5d`).
pub fn set_active_tab_is_studio_workspace(ctx: &egui::Context, is_studio: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(UI_ACTIVE_TAB_IS_STUDIO_ID), is_studio));
}

/// Reads whether the currently rendered tab is a `.tesselstudio` Assembly workspace (`MF5d`).
pub fn active_tab_is_studio_workspace(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(UI_ACTIVE_TAB_IS_STUDIO_ID)))
        .unwrap_or(false)
}

/// Records whether the Legacy `.tessel` Converter modal is currently open (`ARP2`).
pub fn set_converter_dialog_open(ctx: &egui::Context, open: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(UI_CONVERTER_DIALOG_OPEN_ID), open));
}

/// Reads whether the Legacy `.tessel` Converter modal is currently open (`ARP2`).
pub fn is_converter_dialog_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(UI_CONVERTER_DIALOG_OPEN_ID)))
        .unwrap_or(false)
}

/// Returns `true` when external files are currently being dragged over the egui context (`ARP2`).
pub fn has_hovered_files(ctx: &egui::Context) -> bool {
    ctx.input(|i| !i.raw.hovered_files.is_empty())
}

/// Requests opening the given `NodeId` (and its owning Studio group, if any) in Virtual Studio.
pub fn request_open_virtual_studio(ctx: &egui::Context, node_id: tessel_core::NodeId) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(UI_VIRTUAL_STUDIO_REQ_ID), node_id.0));
}

/// Drains any pending Virtual Studio open request triggered during the current frame.
pub fn take_open_virtual_studio_request(ctx: &egui::Context) -> Option<tessel_core::NodeId> {
    ctx.data_mut(|d| d.remove_temp::<u64>(egui::Id::new(UI_VIRTUAL_STUDIO_REQ_ID)))
        .map(tessel_core::NodeId)
}

/// Drains any pending UI command error recorded during the current frame.
pub fn take_ui_error(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| d.remove_temp::<String>(egui::Id::new(UI_LAST_ERROR_ID)))
}

/// Non-blocking Polycount Guard / UX4 warning toast payload (`UX4`, `au-026`).
#[derive(Debug, Clone, Default)]
pub struct UiWarningToast {
    pub message: String,
    pub suggestion: Option<String>,
    pub expires_at: f64,
}

/// Records a non-blocking amber warning toast in egui temporary storage (`UX4`).
pub fn push_ui_warning(
    ctx: &egui::Context,
    message: impl Into<String>,
    suggestion: Option<String>,
) {
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new(UI_WARNING_TOAST_ID),
            UiWarningToast {
                message: message.into(),
                suggestion,
                expires_at: now + 6.5,
            },
        );
    });
}

/// Inspects a [`tessel_core::PolyGuardReport`] and surfaces any warning/blocker as a
/// visual toast (`au-026`). Returns `true` when `report.blocked` is set.
pub fn report_polyguard_warnings(
    ctx: &egui::Context,
    report: &tessel_core::PolyGuardReport,
) -> bool {
    if let Some(w) = report.warnings.first() {
        push_ui_warning(
            ctx,
            format!("Polycount Guard ({}): {}", w.operation, w.message),
            Some(w.suggestion.clone()),
        );
    }
    report.blocked
}

/// Renders any active non-blocking Polycount Guard warning toast (`au-026`).
pub fn show_ui_warning_toast(ctx: &egui::Context) {
    let id = egui::Id::new(UI_WARNING_TOAST_ID);
    let Some(toast) = ctx.data(|d| d.get_temp::<UiWarningToast>(id)) else {
        return;
    };
    let now = ctx.input(|i| i.time);
    if now > toast.expires_at {
        ctx.data_mut(|d| d.remove_temp::<UiWarningToast>(id));
        return;
    }
    let mut dismiss = false;
    let amber = egui::Color32::from_rgb(0xE5, 0x8A, 0x3C);
    egui::Area::new(egui::Id::new("tessel_polyguard_warning_toast_area"))
        .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 48.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(theme::tokens::SURFACE_HIGH)
                .stroke(egui::Stroke::new(1.2_f32, amber))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_max_width(480.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("POLYCOUNT GUARD")
                                .strong()
                                .monospace()
                                .size(10.5)
                                .color(amber),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").on_hover_text("Dismiss").clicked() {
                                dismiss = true;
                            }
                        });
                    });
                    ui.label(
                        egui::RichText::new(&toast.message)
                            .size(11.5)
                            .color(theme::tokens::ON_SURFACE),
                    );
                    if let Some(ref hint) = toast.suggestion {
                        ui.label(
                            egui::RichText::new(hint)
                                .size(10.5)
                                .color(theme::tokens::ON_SURFACE_VARIANT),
                        );
                    }
                });
        });
    if dismiss {
        ctx.data_mut(|d| d.remove_temp::<UiWarningToast>(id));
    }
}

/// Shared soft-paint brush parameters for Low-Poly 3D painting (`au-025`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LowPolyPaintBrushSettings {
    pub falloff: tessel_core::SculptFalloff,
    pub hardness: f32,
    pub opacity: f32,
}

impl Default for LowPolyPaintBrushSettings {
    fn default() -> Self {
        Self {
            falloff: tessel_core::SculptFalloff::Smooth,
            hardness: 0.85,
            opacity: 1.0,
        }
    }
}

pub fn get_paint_brush_settings(ctx: &egui::Context) -> LowPolyPaintBrushSettings {
    ctx.data(|d| d.get_temp::<LowPolyPaintBrushSettings>(egui::Id::new(UI_PAINT_BRUSH_SETTINGS_ID)))
        .unwrap_or_default()
}

pub fn set_paint_brush_settings(ctx: &egui::Context, settings: LowPolyPaintBrushSettings) {
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new(UI_PAINT_BRUSH_SETTINGS_ID),
            LowPolyPaintBrushSettings {
                falloff: settings.falloff,
                hardness: settings.hardness.clamp(0.05, 1.0),
                opacity: settings.opacity.clamp(0.05, 1.0),
            },
        );
    });
}

/// Shared Voxel-to-Mesh organic remesh options (`au-025`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct VoxelConvertSettings {
    pub remesh: tessel_core::VoxelRemeshParams,
}

pub fn get_voxel_convert_settings(ctx: &egui::Context) -> VoxelConvertSettings {
    ctx.data(|d| d.get_temp::<VoxelConvertSettings>(egui::Id::new(UI_VOXEL_CONVERT_SETTINGS_ID)))
        .unwrap_or_default()
}

pub fn set_voxel_convert_settings(ctx: &egui::Context, settings: VoxelConvertSettings) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(UI_VOXEL_CONVERT_SETTINGS_ID), settings));
}

/// Shared `BoxFill` tool stamp dimensions and hollow toggle (`DP3` / `VX-04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoxelBoxToolSettings {
    pub size: [u8; 3],
    pub hollow: bool,
}

impl Default for VoxelBoxToolSettings {
    fn default() -> Self {
        Self {
            size: [3, 3, 3],
            hollow: false,
        }
    }
}

pub fn get_voxel_box_tool_settings(ctx: &egui::Context) -> VoxelBoxToolSettings {
    ctx.data(|d| d.get_temp::<VoxelBoxToolSettings>(egui::Id::new(UI_VOXEL_BOX_TOOL_SETTINGS_ID)))
        .unwrap_or_default()
}

pub fn set_voxel_box_tool_settings(ctx: &egui::Context, settings: VoxelBoxToolSettings) {
    let clamped = VoxelBoxToolSettings {
        size: [
            settings.size[0].clamp(1, 32),
            settings.size[1].clamp(1, 32),
            settings.size[2].clamp(1, 32),
        ],
        hollow: settings.hollow,
    };
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(UI_VOXEL_BOX_TOOL_SETTINGS_ID), clamped));
}

/// Configurable Z-extrusion depth (`1..=32`, default `3`) for `ConvertPixelToVoxel` (`DP3` / `VX-08`).
pub fn get_pixel_to_voxel_depth(ctx: &egui::Context) -> u32 {
    ctx.data(|d| d.get_temp::<u32>(egui::Id::new(UI_PIXEL_TO_VOXEL_DEPTH_ID)))
        .unwrap_or(3)
        .clamp(1, 32)
}

pub fn set_pixel_to_voxel_depth(ctx: &egui::Context, depth: u32) {
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new(UI_PIXEL_TO_VOXEL_DEPTH_ID),
            depth.clamp(1, 32),
        )
    });
}

#[derive(Debug, Clone)]
pub struct BillboardDialogState {
    pub open: bool,
    pub name: String,
    pub style: tessel_core::BillboardStyle,
    pub preset: tessel_core::BillboardTexturePreset,
    pub width: f32,
    pub height: f32,
    pub planes: u32,
    pub texture_size: u32,
    pub opacity: f32,
    pub unlit_override: Option<bool>,
}

impl Default for BillboardDialogState {
    fn default() -> Self {
        let p = tessel_core::BillboardParams::default();
        Self {
            open: false,
            name: "Billboard".into(),
            style: p.style,
            preset: p.preset,
            width: p.width,
            height: p.height,
            planes: p.planes,
            texture_size: p.texture_size,
            opacity: p.opacity,
            unlit_override: p.unlit,
        }
    }
}

pub fn open_billboard_dialog(ctx: &egui::Context) {
    let id = egui::Id::new(UI_BILLBOARD_DIALOG_ID);
    let mut st = ctx
        .data(|d| d.get_temp::<BillboardDialogState>(id))
        .unwrap_or_default();
    st.open = true;
    ctx.data_mut(|d| d.insert_temp(id, st));
}

#[derive(Debug, Clone, Default)]
pub struct AutoUnwrapDialogState {
    pub open: bool,
    pub params: tessel_core::AutoUnwrapParams,
    pub last_report: Option<String>,
}

pub fn open_auto_unwrap_dialog(ctx: &egui::Context) {
    let id = egui::Id::new(UI_AUTO_UNWRAP_DIALOG_ID);
    let mut st = ctx
        .data(|d| d.get_temp::<AutoUnwrapDialogState>(id))
        .unwrap_or_default();
    st.open = true;
    ctx.data_mut(|d| d.insert_temp(id, st));
}

/// Renders UX4 floating modal dialogs (`Create Billboard` & `Auto-Unwrap UV`) (`au-025`, `au-026`).
pub fn show_ux4_dialogs(ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack) {
    if scene.is_view_renderer_locked() {
        return;
    }

    let bb_id = egui::Id::new(UI_BILLBOARD_DIALOG_ID);
    let mut bb = ctx
        .data(|d| d.get_temp::<BillboardDialogState>(bb_id))
        .unwrap_or_default();
    if bb.open {
        let mut open = bb.open;
        let mut close_now = false;
        egui::Window::new("Create Billboard")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .fixed_size(egui::vec2(340.0, 260.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut bb.name);
                });
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Preset")
                        .size(11.0)
                        .color(theme::tokens::ON_SURFACE_VARIANT),
                );
                ui.horizontal_wrapped(|ui| {
                    for (lbl, preset) in [
                        ("Soft Puff", tessel_core::BillboardTexturePreset::SoftPuff),
                        ("Foliage", tessel_core::BillboardTexturePreset::Foliage),
                        ("Flame", tessel_core::BillboardTexturePreset::Flame),
                        ("Glow", tessel_core::BillboardTexturePreset::RadialGlow),
                        ("Solid", tessel_core::BillboardTexturePreset::Solid),
                    ] {
                        if ui.selectable_label(bb.preset == preset, lbl).clicked() {
                            bb.preset = preset;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Orientation Style")
                        .size(11.0)
                        .color(theme::tokens::ON_SURFACE_VARIANT),
                );
                ui.horizontal_wrapped(|ui| {
                    for (lbl, style) in [
                        ("Crossed", tessel_core::BillboardStyle::Crossed),
                        (
                            "Cylindrical",
                            tessel_core::BillboardStyle::CameraCylindrical,
                        ),
                        ("Spherical", tessel_core::BillboardStyle::CameraSpherical),
                    ] {
                        if ui.selectable_label(bb.style == style, lbl).clicked() {
                            bb.style = style;
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut bb.width)
                            .speed(0.05)
                            .range(0.05..=25.0)
                            .prefix("W "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut bb.height)
                            .speed(0.05)
                            .range(0.05..=25.0)
                            .prefix("H "),
                    );
                    if bb.style == tessel_core::BillboardStyle::Crossed {
                        ui.add(
                            egui::DragValue::new(&mut bb.planes)
                                .range(2..=4)
                                .prefix("Planes "),
                        );
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("Tex");
                    for sz in [64u32, 128, 256, 512] {
                        if ui
                            .selectable_label(bb.texture_size == sz, format!("{sz}"))
                            .clicked()
                        {
                            bb.texture_size = sz;
                        }
                    }
                });
                ui.add(egui::Slider::new(&mut bb.opacity, 0.05..=1.0).text("Opacity"));
                let mut force_unlit = bb.unlit_override.unwrap_or(false);
                if ui.checkbox(&mut force_unlit, "Force Unlit").changed() {
                    bb.unlit_override = if force_unlit { Some(true) } else { None };
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Create Billboard").clicked() {
                        let name = if bb.name.trim().is_empty() {
                            "Billboard".to_string()
                        } else {
                            bb.name.trim().to_string()
                        };
                        let params = tessel_core::BillboardParams {
                            width: bb.width,
                            height: bb.height,
                            style: bb.style,
                            planes: bb.planes,
                            material: scene.active_color,
                            preset: bb.preset,
                            texture_size: bb.texture_size,
                            opacity: bb.opacity,
                            unlit: bb.unlit_override,
                            ..tessel_core::BillboardParams::default()
                        };
                        exec_history(
                            ctx,
                            history,
                            scene,
                            Command::CreateBillboardMesh {
                                name,
                                params,
                                transform: tessel_core::Transform::default(),
                            },
                        );
                        close_now = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close_now = true;
                    }
                });
            });
        bb.open = open && !close_now;
        ctx.data_mut(|d| d.insert_temp(bb_id, bb));
    }

    let uv_id = egui::Id::new(UI_AUTO_UNWRAP_DIALOG_ID);
    let mut uv = ctx
        .data(|d| d.get_temp::<AutoUnwrapDialogState>(uv_id))
        .unwrap_or_default();
    if uv.open {
        let mut open = uv.open;
        let mut close_now = false;
        egui::Window::new("Auto-Unwrap UV")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .fixed_size(egui::vec2(340.0, 235.0))
            .show(ctx, |ui| {
                let target = scene.active_lowpoly_node();
                if let Some(node_id) = target {
                    let tris = scene
                        .lowpoly_meshes
                        .get(&node_id)
                        .map_or(0, |m| m.triangle_count());
                    ui.label(
                        egui::RichText::new(format!("Target: Node #{} ({tris} tris)", node_id.0))
                            .size(11.0)
                            .color(theme::tokens::ON_SURFACE_VARIANT),
                    );
                    if tris >= tessel_core::DEFAULT_POLYGUARD_WARN_TRIANGLES {
                        ui.label(
                            egui::RichText::new(format!(
                                "Warning: dense mesh ({tris} tris) — LSCM flatten may take longer."
                            ))
                            .size(10.5)
                            .color(egui::Color32::from_rgb(0xE5, 0x8A, 0x3C)),
                        );
                    }
                } else {
                    ui.label(
                        egui::RichText::new("Select a Low-Poly mesh first.")
                            .size(11.0)
                            .color(theme::tokens::ERROR),
                    );
                }
                ui.add_space(4.0);
                ui.add(
                    egui::Slider::new(
                        &mut uv.params.angle_limit_deg,
                        tessel_core::MIN_AUTO_UNWRAP_ANGLE_DEG
                            ..=tessel_core::MAX_AUTO_UNWRAP_ANGLE_DEG,
                    )
                    .text("Angle Limit (°)"),
                );
                ui.add(
                    egui::Slider::new(
                        &mut uv.params.island_margin,
                        0.0..=tessel_core::MAX_AUTO_UNWRAP_MARGIN,
                    )
                    .fixed_decimals(3)
                    .text("Island Margin"),
                );
                ui.checkbox(&mut uv.params.conformal, "LSCM Conformal Flattening");
                ui.checkbox(
                    &mut uv.params.normalize_texel_density,
                    "Normalize Texel Density",
                );
                ui.checkbox(&mut uv.params.respect_manual_seams, "Respect Manual Seams");
                ui.checkbox(&mut uv.params.write_seams, "Write Seams to Mesh");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(target.is_some(), egui::Button::new("Run Auto-Unwrap"))
                        .clicked()
                    {
                        if let Some(node_id) = target {
                            exec_history(
                                ctx,
                                history,
                                scene,
                                Command::AutoUnwrapMesh {
                                    node_id,
                                    params: uv.params,
                                },
                            );
                            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                                let audit = tessel_core::audit_mesh_uvs(mesh);
                                uv.last_report = Some(format!(
                                    "Unwrapped {} faces | overlaps: {} | coverage: {:.1}%",
                                    audit.face_count,
                                    audit.overlapping_triangles,
                                    audit.uv_coverage * 100.0
                                ));
                            }
                        }
                    }
                    if ui.button("Close").clicked() {
                        close_now = true;
                    }
                });
                if let Some(ref rep) = uv.last_report {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(rep)
                            .size(10.5)
                            .color(theme::tokens::PRIMARY),
                    );
                }
            });
        uv.open = open && !close_now;
        ctx.data_mut(|d| d.insert_temp(uv_id, uv));
    }
}

/// Executes a `Command` through `HistoryStack`, surfacing any error to the UI banner.
/// Returns `true` if the command succeeded.
pub fn exec_history_ok(
    ctx: &egui::Context,
    history: &mut HistoryStack,
    scene: &mut SceneState,
    command: Command,
) -> bool {
    if let Err(err) = history.execute(scene, command) {
        if let tessel_core::CoreError::PolycountGuardExceeded {
            operation, reason, ..
        } = &err
        {
            push_ui_warning(
                ctx,
                format!("Polycount Guard blocked '{operation}'"),
                Some(reason.clone()),
            );
        }
        push_ui_error(ctx, err);
        false
    } else {
        true
    }
}

/// Executes a `Command` through `HistoryStack`, surfacing any error to the UI banner.
pub fn exec_history(
    ctx: &egui::Context,
    history: &mut HistoryStack,
    scene: &mut SceneState,
    command: Command,
) {
    let _ = exec_history_ok(ctx, history, scene, command);
}

/// Undoes the last command in `HistoryStack`, surfacing any error to the UI banner.
pub fn undo_history(ctx: &egui::Context, history: &mut HistoryStack, scene: &mut SceneState) {
    if let Err(err) = history.undo(scene) {
        push_ui_error(ctx, err);
    }
}

/// Redoes the last undone command in `HistoryStack`, surfacing any error to the UI banner.
pub fn redo_history(ctx: &egui::Context, history: &mut HistoryStack, scene: &mut SceneState) {
    if let Err(err) = history.redo(scene) {
        push_ui_error(ctx, err);
    }
}

#[derive(Clone, Default)]
struct PendingDebounceEntry {
    restore: Option<Command>,
    restore_delta: Option<tessel_core::UndoDelta>,
    latest: Option<Command>,
}

/// Flushes any in-progress debounced slider/drag edits into `HistoryStack` (e.g. on window blur)
/// so interrupted drags never leave un-undoable scene mutations behind.
pub fn flush_debounced_commands(
    ctx: &egui::Context,
    history: &mut HistoryStack,
    scene: &mut SceneState,
) {
    let list_id = egui::Id::new(UI_ACTIVE_DEBOUNCES_ID);
    let ids = ctx
        .data_mut(|d| d.remove_temp::<Vec<egui::Id>>(list_id))
        .unwrap_or_default();
    for id in ids {
        if let Some(entry) = ctx.data_mut(|d| d.remove_temp::<PendingDebounceEntry>(id)) {
            if let Some(prev) = entry.restore {
                if let Err(err) = prev.apply(scene) {
                    push_ui_error(ctx, err);
                }
            } else if let Some(delta) = entry.restore_delta {
                if let Err(err) = delta.revert(scene) {
                    push_ui_error(ctx, err);
                }
            }
            if let Some(latest) = entry.latest {
                exec_history(ctx, history, scene, latest);
            }
        }
    }
}

/// Discards any orphaned debounced drag snapshots without mutating the active scene
/// (used when replacing/resetting the scene).
pub fn clear_debounced_commands(ctx: &egui::Context) {
    let list_id = egui::Id::new(UI_ACTIVE_DEBOUNCES_ID);
    let ids = ctx
        .data_mut(|d| d.remove_temp::<Vec<egui::Id>>(list_id))
        .unwrap_or_default();
    ctx.data_mut(|d| {
        for id in ids {
            d.remove_temp::<PendingDebounceEntry>(id);
        }
    });
}

/// Debounces continuous slider / `DragValue` edits so an entire drag produces a single
/// `HistoryStack` entry instead of flooding undo history every frame.
#[allow(clippy::too_many_arguments)]
pub fn commit_debounced_command(
    ctx: &egui::Context,
    id: egui::Id,
    history: &mut HistoryStack,
    scene: &mut SceneState,
    changed: bool,
    dragging: bool,
    drag_stopped: bool,
    restore_cmd: impl FnOnce(&SceneState) -> Option<Command>,
    new_cmd: Command,
) {
    let id = id.with(scene.scene_uid());
    let list_id = egui::Id::new(UI_ACTIVE_DEBOUNCES_ID);
    let untrack = |ctx: &egui::Context, target: egui::Id| {
        ctx.data_mut(|d| {
            if let Some(mut list) = d.get_temp::<Vec<egui::Id>>(list_id) {
                list.retain(|&x| x != target);
                if list.is_empty() {
                    d.remove_temp::<Vec<egui::Id>>(list_id);
                } else {
                    d.insert_temp(list_id, list);
                }
            }
        });
    };

    if changed && dragging {
        let existing = ctx.data(|d| d.get_temp::<PendingDebounceEntry>(id));
        let (restore, existing_delta) = match existing {
            Some(entry) => (entry.restore, entry.restore_delta),
            None => (restore_cmd(scene), None),
        };
        let applied_delta = match new_cmd.apply(scene) {
            Ok(d) => Some(d),
            Err(err) => {
                push_ui_error(ctx, err);
                return;
            }
        };
        let restore_delta = if restore.is_some() {
            None
        } else {
            existing_delta.or(applied_delta)
        };
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                PendingDebounceEntry {
                    restore,
                    restore_delta,
                    latest: Some(new_cmd.clone()),
                },
            );
            let mut list = d.get_temp::<Vec<egui::Id>>(list_id).unwrap_or_default();
            if !list.contains(&id) {
                list.push(id);
                d.insert_temp(list_id, list);
            }
        });
        return;
    }

    if drag_stopped {
        let drag_entry = ctx.data_mut(|d| d.remove_temp::<PendingDebounceEntry>(id));
        untrack(ctx, id);
        let had_drag_change = drag_entry.is_some();
        if let Some(entry) = drag_entry {
            if let Some(prev) = entry.restore {
                if let Err(err) = prev.apply(scene) {
                    push_ui_error(ctx, err);
                }
            } else if let Some(delta) = entry.restore_delta {
                if let Err(err) = delta.revert(scene) {
                    push_ui_error(ctx, err);
                }
            }
        }
        if had_drag_change || changed {
            exec_history(ctx, history, scene, new_cmd);
        }
        return;
    }

    if changed {
        let drag_entry = ctx.data_mut(|d| d.remove_temp::<PendingDebounceEntry>(id));
        untrack(ctx, id);
        if let Some(entry) = drag_entry {
            if let Some(prev) = entry.restore {
                if let Err(err) = prev.apply(scene) {
                    push_ui_error(ctx, err);
                }
            } else if let Some(delta) = entry.restore_delta {
                if let Err(err) = delta.revert(scene) {
                    push_ui_error(ctx, err);
                }
            }
        }
        exec_history(ctx, history, scene, new_cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_history_surfaces_error_via_ctx() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::default();

        // Undo on empty history triggers an error that must be captured in ctx.
        undo_history(&ctx, &mut history, &mut scene);
        assert!(take_ui_error(&ctx).is_some());
        assert!(take_ui_error(&ctx).is_none());
    }

    #[test]
    fn commit_debounced_command_ignores_noop_drag_stop() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::default();
        let az = scene.light_azimuth;
        let el = scene.light_elevation;
        let id = egui::Id::new("test_noop_drag_stop");

        commit_debounced_command(
            &ctx,
            id,
            &mut history,
            &mut scene,
            false,
            false,
            true,
            |_| None,
            Command::SetLightDirection {
                azimuth: az,
                elevation: el,
            },
        );
        assert_eq!(history.undo_len(), 0);
        assert!(take_ui_error(&ctx).is_none());
    }

    #[test]
    fn commit_debounced_command_collapses_drag_to_single_undo_entry() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::default();
        let initial_az = scene.light_azimuth;
        let el = scene.light_elevation;
        let id = egui::Id::new("test_light_debounce");

        for az in [0.5_f32, 0.9, 1.25] {
            commit_debounced_command(
                &ctx,
                id,
                &mut history,
                &mut scene,
                true,
                true,
                false,
                |s| {
                    Some(Command::SetLightDirection {
                        azimuth: s.light_azimuth,
                        elevation: s.light_elevation,
                    })
                },
                Command::SetLightDirection {
                    azimuth: az,
                    elevation: el,
                },
            );
        }
        assert_eq!(history.undo_len(), 0);
        assert!((scene.light_azimuth - 1.25).abs() < 1e-6);

        commit_debounced_command(
            &ctx,
            id,
            &mut history,
            &mut scene,
            false,
            false,
            true,
            |s| {
                Some(Command::SetLightDirection {
                    azimuth: s.light_azimuth,
                    elevation: s.light_elevation,
                })
            },
            Command::SetLightDirection {
                azimuth: 1.25,
                elevation: el,
            },
        );
        assert_eq!(history.undo_len(), 1);
        assert!((scene.light_azimuth - 1.25).abs() < 1e-6);

        undo_history(&ctx, &mut history, &mut scene);
        assert!((scene.light_azimuth - initial_az).abs() < 1e-6);
    }

    #[test]
    fn async_job_slot_completes_without_duplicate_spawn() {
        let mut slot = AsyncJobSlot::<u32>::default();
        assert!(!slot.is_busy());
        slot.spawn(|| 42);
        assert!(slot.is_busy());
        // Duplicate spawn while busy must be ignored.
        slot.spawn(|| 99);

        let mut got = None;
        for _ in 0..100 {
            if let Ok(Some(v)) = slot.poll() {
                got = Some(v);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(got, Some(42));
        assert!(!slot.is_busy());
    }

    #[test]
    fn async_job_slot_surfaces_worker_panic_as_err() {
        let mut slot = AsyncJobSlot::<u32>::default();
        slot.spawn(|| panic!("boom"));
        let mut err = None;
        for _ in 0..100 {
            match slot.poll() {
                Err(msg) => {
                    err = Some(msg);
                    break;
                }
                Ok(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        assert!(err.is_some());
        assert!(!slot.is_busy());
    }
}
