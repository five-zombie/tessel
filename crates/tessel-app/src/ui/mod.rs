pub mod command_palette;
pub mod converter_dialog;
pub mod export_dialog;
pub mod icons;
pub mod inspector;
pub mod inspector_s4;
pub mod inspector_s5;
pub mod mcp_dialog;
pub mod quick_start;
pub mod rotate_gizmo;
pub mod settings_dialog;
pub mod shortcuts_dialog;
pub mod status_bar;
pub mod studio_panel;
pub mod tab_bar;
pub mod theme;
pub mod timeline;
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
const UI_RIG_STATUS_ID: &str = "tessel_ui_rig_status";
const UI_ACTIVE_DEBOUNCES_ID: &str = "tessel_active_debounces";
const UI_VIRTUAL_STUDIO_REQ_ID: &str = "tessel_virtual_studio_open_req";
const UI_ACTIVE_TAB_IS_VS_ID: &str = "tessel_active_tab_is_virtual_studio";
const UI_ACTIVE_TAB_IS_STUDIO_ID: &str = "tessel_active_tab_is_studio_workspace";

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

/// Executes a `Command` through `HistoryStack`, surfacing any error to the UI banner.
pub fn exec_history(
    ctx: &egui::Context,
    history: &mut HistoryStack,
    scene: &mut SceneState,
    command: Command,
) {
    if let Err(err) = history.execute(scene, command) {
        push_ui_error(ctx, err);
    }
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
