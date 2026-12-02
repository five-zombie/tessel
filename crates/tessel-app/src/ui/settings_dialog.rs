use std::collections::BTreeMap;
use std::path::PathBuf;

use egui::RichText;
use tessel_ai::{AiProviderKind, DirectAiConfig, LiveMcpServerHandle};
use tessel_core::{SkyPreset, ViewportBackgroundMode};
use tessel_io::MAX_ACTIVE_WORKSPACES;

use crate::settings::{
    load_api_key_from_keyring, save_api_key_to_keyring, AppPaths, AppSettings,
    DefaultStudioBgPreset, DefaultViewportBackground, ProviderProfile,
};

use super::icons::{self, ToolIcon};
use super::theme::tokens;

pub struct SettingsDialogState {
    pub open: bool,
    pub active_provider: AiProviderKind,
    pub profiles: BTreeMap<AiProviderKind, ProviderProfile>,
    pub api_keys: BTreeMap<AiProviderKind, String>,
    pub export_dir_text: String,
    pub default_viewport_background: DefaultViewportBackground,
    pub status_message: Option<Result<String, String>>,
    pub folder_picker: super::AsyncJobSlot<Option<PathBuf>>,
    pub workspace_picker: super::AsyncJobSlot<Option<PathBuf>>,
}

impl SettingsDialogState {
    pub fn from_settings(settings: &AppSettings) -> Self {
        let mut profiles = BTreeMap::new();
        let mut api_keys = BTreeMap::new();
        for kind in AiProviderKind::ALL {
            profiles.insert(kind, settings.profile_for(kind));
            api_keys.insert(kind, load_api_key_from_keyring(kind));
        }
        Self {
            open: false,
            active_provider: settings.ai_provider,
            profiles,
            api_keys,
            export_dir_text: settings.allowed_export_dir.display().to_string(),
            default_viewport_background: settings.default_viewport_background,
            status_message: None,
            folder_picker: super::AsyncJobSlot::default(),
            workspace_picker: super::AsyncJobSlot::default(),
        }
    }
}

pub struct SettingsDialogContext<'a> {
    pub state: &'a mut SettingsDialogState,
    pub settings: &'a mut AppSettings,
    pub paths: &'a AppPaths,
    pub ai_config: &'a mut DirectAiConfig,
    pub export_dir: &'a mut PathBuf,
    pub live_mcp: Option<&'a LiveMcpServerHandle>,
    pub mcp_dialog_open: &'a mut bool,
}

pub fn show_settings_dialog(ctx: &egui::Context, d: SettingsDialogContext<'_>) -> Option<String> {
    let mut removed_workspace_id: Option<String> = None;
    let SettingsDialogContext {
        state,
        settings,
        paths,
        ai_config,
        export_dir,
        live_mcp,
        mcp_dialog_open,
    } = d;
    match state.folder_picker.poll() {
        Ok(Some(Some(folder))) => {
            state.export_dir_text = folder.display().to_string();
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => state.status_message = Some(Err(err.into())),
    }
    match state.workspace_picker.poll() {
        Ok(Some(Some(folder))) => match settings.add_workspace(folder) {
            Ok(entry) => {
                if let Err(err) = settings.save(paths) {
                    settings.remove_workspace(&entry.id);
                    state.status_message = Some(Err(format!(
                        "Failed to save settings; workspace not added: {err}"
                    )));
                } else {
                    state.status_message = Some(Ok(format!(
                        "Workspace '{}' added. Copy ID to share with your AI agent.",
                        entry.name
                    )));
                }
            }
            Err(err) => state.status_message = Some(Err(err)),
        },
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => state.status_message = Some(Err(err.into())),
    }
    if state.folder_picker.is_busy() || state.workspace_picker.is_busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    if !state.open {
        return None;
    }

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.open = false;
        return None;
    }

    let mut open = state.open;
    egui::Window::new("Settings — AI Providers, MCP & Export")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(480.0, 500.0))
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(430.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("AI Provider Profiles")
                            .strong()
                            .size(13.0)
                            .color(tokens::ON_SURFACE),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for kind in AiProviderKind::ALL {
                            if ui
                                .selectable_label(state.active_provider == kind, kind.label())
                                .clicked()
                            {
                                state.active_provider = kind;
                            }
                        }
                    });

                    ui.add_space(6.0);
                    let kind = state.active_provider;
                    let profile = state
                        .profiles
                        .entry(kind)
                        .or_insert_with(|| ProviderProfile::default_for(kind));
                    let key_buf = state.api_keys.entry(kind).or_default();

                    egui::Grid::new("settings_provider_grid")
                        .num_columns(2)
                        .spacing(egui::vec2(10.0, 8.0))
                        .show(ui, |ui| {
                            ui.label("Base URL:");
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut profile.base_url)
                                        .desired_width(250.0),
                                );
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::Reset,
                                    "Reset Base URL",
                                    false,
                                ) {
                                    profile.base_url = kind.default_base_url().into();
                                }
                            });
                            ui.end_row();

                            ui.label("Model:");
                            ui.add(
                                egui::TextEdit::singleline(&mut profile.model).desired_width(305.0),
                            );
                            ui.end_row();

                            ui.label("API Key:");
                            ui.add(
                                egui::TextEdit::singleline(key_buf)
                                    .password(true)
                                    .desired_width(305.0)
                                    .hint_text(if kind == AiProviderKind::Ollama {
                                        "Optional for local Ollama"
                                    } else {
                                        "Stored securely in OS Keyring"
                                    }),
                            );
                            ui.end_row();
                        });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    ui.label(
                        RichText::new("Export & MCP")
                            .strong()
                            .size(13.0)
                            .color(tokens::ON_SURFACE),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Allowed Export Dir:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.export_dir_text)
                                .desired_width(220.0),
                        );
                        if icons::hud_icon_button(ui, ToolIcon::Open, "Browse folders", false) {
                            state
                                .folder_picker
                                .spawn(|| rfd::FileDialog::new().pick_folder());
                        }
                    });

                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let status = match live_mcp {
                            Some(mcp) => format!("Live MCP: http://127.0.0.1:{}/mcp", mcp.port),
                            None => "Live MCP: Offline".into(),
                        };
                        ui.label(RichText::new(status).monospace().size(11.0).color(
                            if live_mcp.is_some() {
                                tokens::PRIMARY
                            } else {
                                tokens::ON_SURFACE_VARIANT
                            },
                        ));
                        if icons::hud_icon_button(ui, ToolIcon::Settings, "Open MCP Setup", false) {
                            *mcp_dialog_open = true;
                        }
                    });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "MCP Workspaces ({}/{MAX_ACTIVE_WORKSPACES})",
                                settings.workspaces.len()
                            ))
                            .strong()
                            .size(13.0)
                            .color(tokens::ON_SURFACE),
                        );
                        let can_add = settings.workspaces.len() < MAX_ACTIVE_WORKSPACES
                            && !state.workspace_picker.is_busy();
                        ui.add_enabled_ui(can_add, |ui| {
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::Add,
                                "Add Workspace Folder (max 3)",
                                false,
                            ) {
                                state
                                    .workspace_picker
                                    .spawn(|| rfd::FileDialog::new().pick_folder());
                            }
                        });
                    });
                    ui.add_space(4.0);
                    if settings.workspaces.is_empty() {
                        ui.label(
                            RichText::new(
                                "No workspaces authorized. Default export dir remains active.",
                            )
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                        );
                    } else {
                        let mut remove_id: Option<String> = None;
                        for ws in &settings.workspaces {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&ws.name)
                                        .strong()
                                        .size(11.5)
                                        .color(tokens::ON_SURFACE),
                                )
                                .on_hover_text(ws.root_dir.display().to_string());
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(ws.root_dir.display().to_string())
                                            .size(10.5)
                                            .color(tokens::ON_SURFACE_VARIANT),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if icons::hud_icon_button(
                                            ui,
                                            ToolIcon::Remove,
                                            "Remove Workspace",
                                            false,
                                        ) {
                                            remove_id = Some(ws.id.clone());
                                        }
                                        if icons::hud_icon_button(
                                            ui,
                                            ToolIcon::Copy,
                                            "Copy Workspace ID for AI Agent",
                                            false,
                                        ) {
                                            super::mcp_dialog::copy_text_reliable(ui.ctx(), &ws.id);
                                            state.status_message = Some(Ok(format!(
                                                "Copied Workspace ID for '{}'.",
                                                ws.name
                                            )));
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(id) = remove_id {
                            let prev_workspaces = settings.workspaces.clone();
                            if settings.remove_workspace(&id) {
                                if let Err(err) = settings.save(paths) {
                                    settings.workspaces = prev_workspaces;
                                    state.status_message = Some(Err(format!(
                                "Failed to save settings; workspace removal rolled back: {err}"
                            )));
                                } else {
                                    removed_workspace_id = Some(id);
                                    state.status_message = Some(Ok("Workspace removed.".into()));
                                }
                            }
                        }
                    }

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Default Viewport Background (New Scene)")
                            .strong()
                            .size(13.0)
                            .color(tokens::ON_SURFACE),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Mode:");
                        for (label, mode) in [
                            ("Solid", ViewportBackgroundMode::Solid),
                            ("Gradient", ViewportBackgroundMode::Gradient),
                            ("Checkerboard", ViewportBackgroundMode::Checkerboard),
                            ("Sky", ViewportBackgroundMode::Sky),
                        ] {
                            if ui
                                .selectable_label(
                                    state.default_viewport_background.mode == mode,
                                    label,
                                )
                                .clicked()
                            {
                                state.default_viewport_background.mode = mode;
                            }
                        }
                    });
                    if state.default_viewport_background.mode == ViewportBackgroundMode::Sky {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Sky Preset:");
                            for (label, preset) in [
                                ("Pagi", SkyPreset::Morning),
                                ("Siang", SkyPreset::Daylight),
                                ("Sore", SkyPreset::Afternoon),
                                ("Senja", SkyPreset::Sunset),
                                ("Malam", SkyPreset::Night),
                            ] {
                                if ui
                                    .selectable_label(
                                        state.default_viewport_background.sky_preset == preset,
                                        label,
                                    )
                                    .clicked()
                                {
                                    state.default_viewport_background.sky_preset = preset;
                                }
                            }
                        });
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Preset:");
                            for preset in DefaultStudioBgPreset::ALL {
                                if ui
                                    .selectable_label(
                                        state.default_viewport_background.studio_preset == preset,
                                        preset.label(),
                                    )
                                    .clicked()
                                {
                                    state.default_viewport_background.studio_preset = preset;
                                }
                            }
                        });
                    }
                }); // end ScrollArea

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if icons::hud_icon_button(ui, ToolIcon::Save, "Save Settings", false) {
                    let mut keyring_err: Option<String> = None;
                    for &p_kind in &AiProviderKind::ALL {
                        if let Some(prof) = state.profiles.get(&p_kind) {
                            settings.set_profile(p_kind, prof.clone());
                        }
                        if let Some(k) = state.api_keys.get(&p_kind) {
                            if let Err(err) = save_api_key_to_keyring(p_kind, k) {
                                keyring_err = Some(err);
                            }
                        }
                    }

                    settings.ai_provider = state.active_provider;
                    let active_prof = settings.profile_for(state.active_provider);
                    settings.ai_model = active_prof.model.clone();
                    settings.ai_base_url = active_prof.base_url.clone();

                    let next_export = PathBuf::from(state.export_dir_text.trim());
                    if !state.export_dir_text.trim().is_empty() {
                        settings.allowed_export_dir = next_export.clone();
                        *export_dir = next_export;
                    }
                    settings.default_viewport_background = state.default_viewport_background;
                    let save_err = settings.save(paths).err().map(|err| err.to_string());

                    ai_config.provider = settings.ai_provider;
                    ai_config.model = active_prof.model;
                    ai_config.base_url = active_prof.base_url;
                    ai_config.api_key = state
                        .api_keys
                        .get(&settings.ai_provider)
                        .cloned()
                        .unwrap_or_default();

                    state.status_message = match (save_err, keyring_err) {
                        (Some(s_err), Some(k_err)) => {
                            tracing::error!("{s_err}; OS Keyring: {k_err}");
                            Some(Err(format!("{s_err}; OS Keyring: {k_err}")))
                        }
                        (Some(s_err), None) => {
                            tracing::error!("{s_err}");
                            Some(Err(s_err))
                        }
                        (None, Some(k_err)) => Some(Err(format!(
                            "Settings saved, but OS Keyring returned: {k_err}"
                        ))),
                        (None, None) => Some(Ok("Settings & API keys saved.".into())),
                    };
                }

                if icons::hud_icon_button(ui, ToolIcon::Close, "Close", false) {
                    state.open = false;
                }
            });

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
    removed_workspace_id
}
