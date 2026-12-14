use std::path::PathBuf;

use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use tessel_core::GroupTypeFile;
use tessel_io::{BundleKind, LegacyConversionReport};

use super::theme::tokens;

/// Result of converting a single legacy `.tessel` v1/v2 archive to a modular v3 bundle.
#[derive(Debug, Clone)]
pub struct ConverterFileOutcome {
    pub source_path: PathBuf,
    pub result: Result<LegacyConversionReport, String>,
}

/// UI state for the Legacy `.tessel` (v1/v2 -> v3) Converter modal (`MF5c`).
#[derive(Debug, Clone)]
pub struct ConverterDialogState {
    pub open: bool,
    pub source_paths: Vec<PathBuf>,
    pub detected_schema_version: Option<u32>,
    pub output_dir: Option<PathBuf>,
    pub create_backup: bool,
    pub cleanup_palette: bool,
    pub replace_in_place: bool,
    pub asset_type_override: Option<GroupTypeFile>,
    pub auto_open_converted: bool,
    pub is_running: bool,
    pub results: Vec<ConverterFileOutcome>,
}

impl Default for ConverterDialogState {
    fn default() -> Self {
        Self {
            open: false,
            source_paths: Vec::new(),
            detected_schema_version: None,
            output_dir: None,
            create_backup: true,
            cleanup_palette: true,
            replace_in_place: true,
            asset_type_override: None,
            auto_open_converted: true,
            is_running: false,
            results: Vec::new(),
        }
    }
}

impl ConverterDialogState {
    /// Opens the converter pre-populated with a legacy v1/v2 file detected during Open.
    pub fn open_for_legacy_file(&mut self, path: PathBuf, schema_version: u32) {
        self.open = true;
        self.source_paths = vec![path];
        self.detected_schema_version = Some(schema_version);
        self.results.clear();
        self.is_running = false;
        self.auto_open_converted = true;
    }

    /// Opens the converter in interactive / batch mode.
    pub fn open_batch_dialog(&mut self) {
        self.open = true;
        if self.source_paths.is_empty() {
            self.detected_schema_version = None;
        }
    }

    /// Appends unique legacy `.tessel` paths into the conversion queue.
    pub fn add_source_paths(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if !self.source_paths.contains(&path) {
                self.source_paths.push(path);
            }
        }
    }

    /// Builds `tessel_io::LegacyConversionOptions` matching the current dialog toggles.
    pub fn to_conversion_options(&self) -> tessel_io::LegacyConversionOptions {
        tessel_io::LegacyConversionOptions {
            create_backup: self.create_backup,
            zstd_level: tessel_io::DEFAULT_ZSTD_LEVEL,
            asset_type_file: self.asset_type_override,
            cleanup_palette: self.cleanup_palette,
            replace_in_place: self.output_dir.is_none() && self.replace_in_place,
        }
    }
}

/// Actions emitted by `show_converter_dialog` for `app.rs` to dispatch on background threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConverterAction {
    None,
    BrowseFiles,
    BrowseOutputDir,
    RunConversion,
    OpenConverted(PathBuf),
}

fn asset_type_label(choice: Option<GroupTypeFile>) -> &'static str {
    match choice {
        None => "Auto-detect",
        Some(GroupTypeFile::Pixel) => "Pixel",
        Some(GroupTypeFile::Voxel) => "Voxel",
        Some(GroupTypeFile::LowPoly) => "Low-Poly",
        Some(GroupTypeFile::LowMidPoly) => "Low-Mid-Poly",
        Some(GroupTypeFile::MidPoly) => "Mid-Poly",
        Some(GroupTypeFile::MidHighPoly) => "Mid-High-Poly",
    }
}

fn bundle_kind_badge(kind: BundleKind) -> &'static str {
    match kind {
        BundleKind::Asset => ".tessel (Standalone Asset v3)",
        BundleKind::Studio => ".tesselstudio (Modular Studio v3)",
    }
}

/// Renders the Legacy `.tessel` v1/v2 -> Modular v3 Converter modal (`MF5c`).
pub fn show_converter_dialog(
    ctx: &egui::Context,
    state: &mut ConverterDialogState,
) -> ConverterAction {
    if !state.open {
        return ConverterAction::None;
    }

    if !state.is_running && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.open = false;
        return ConverterAction::None;
    }

    let mut action = ConverterAction::None;
    let mut open = state.open;
    let mut keep_open = true;

    egui::Window::new("Legacy .tessel Converter (v1/v2 -> Modular v3)")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_size(egui::vec2(560.0, 440.0))
        .show(ctx, |ui| {
            if let Some(ver) = state.detected_schema_version {
                Frame::NONE
                    .fill(tokens::SURFACE_HIGH)
                    .stroke(Stroke::new(1.0_f32, tokens::PRIMARY))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Detected Legacy .tessel v{ver} (ZIP+JSON archive). Convert it to modular v3 (.tessel or .tesselstudio) before opening."
                            ))
                            .size(11.5)
                            .color(tokens::ON_SURFACE),
                        );
                    });
                ui.add_space(6.0);
            } else {
                ui.label(
                    RichText::new(
                        "Upgrade single or multiple legacy v1/v2 .tessel files into modular v3 directory bundles (.tessel / .tesselstudio) with automatic .bak backups.",
                    )
                    .size(11.5)
                    .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.add_space(6.0);
            }

            // Source file queue
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Legacy Source Files ({})", state.source_paths.len()))
                        .strong()
                        .size(12.0)
                        .color(tokens::ON_SURFACE),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(!state.is_running, |ui| {
                        if ui.small_button("Clear").clicked() {
                            state.source_paths.clear();
                            state.detected_schema_version = None;
                            state.results.clear();
                        }
                        if ui.small_button("+ Add .tessel Files...").clicked() {
                            action = ConverterAction::BrowseFiles;
                        }
                    });
                });
            });

            let drop_hover = !state.is_running && super::has_hovered_files(ui.ctx());
            let (drop_fill, drop_stroke) = if drop_hover {
                (
                    tokens::PRIMARY.gamma_multiply(0.14),
                    Stroke::new(2.0_f32, tokens::PRIMARY),
                )
            } else {
                (
                    tokens::SURFACE_HIGH,
                    Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
                )
            };

            Frame::NONE
                .fill(drop_fill)
                .stroke(drop_stroke)
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    if drop_hover {
                        ui.label(
                            RichText::new(
                                "Drop legacy .tessel files here to add them to the conversion queue",
                            )
                            .strong()
                            .size(11.5)
                            .color(tokens::PRIMARY),
                        );
                    }
                    if state.source_paths.is_empty() {
                        if !drop_hover {
                            ui.label(
                                RichText::new("No legacy .tessel files selected yet. Drag & drop .tessel files here or click '+ Add .tessel Files...'.")
                                    .size(11.0)
                                    .color(tokens::ON_SURFACE_VARIANT),
                            );
                        }
                    } else {
                        let mut remove_idx: Option<usize> = None;
                        egui::ScrollArea::vertical()
                            .id_salt("converter_source_files")
                            .max_height(92.0)
                            .show(ui, |ui| {
                                for (idx, p) in state.source_paths.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(p.display().to_string())
                                                .monospace()
                                                .size(10.5)
                                                .color(tokens::ON_SURFACE),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.add_enabled_ui(!state.is_running, |ui| {
                                                    if ui.small_button("×").clicked() {
                                                        remove_idx = Some(idx);
                                                    }
                                                });
                                            },
                                        );
                                    });
                                }
                            });
                        if let Some(idx) = remove_idx {
                            state.source_paths.remove(idx);
                        }
                    }
                });

            ui.add_space(8.0);

            // Conversion options
            ui.add_enabled_ui(!state.is_running, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Output Folder:")
                            .size(11.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    let out_label = state
                        .output_dir
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "Same directory as source".into());
                    ui.label(
                        RichText::new(out_label)
                            .monospace()
                            .size(10.5)
                            .color(tokens::ON_SURFACE),
                    );
                    if ui.small_button("Choose...").clicked() {
                        action = ConverterAction::BrowseOutputDir;
                    }
                    if state.output_dir.is_some() && ui.small_button("Reset").clicked() {
                        state.output_dir = None;
                    }
                });

                ui.add_space(4.0);
                ui.checkbox(
                    &mut state.create_backup,
                    "Create automatic .bak backup before replacing legacy file",
                );
                ui.checkbox(
                    &mut state.cleanup_palette,
                    "Repair dangling palette references & prune unused palette slots",
                );
                ui.add_enabled_ui(state.output_dir.is_none(), |ui| {
                    ui.checkbox(
                        &mut state.replace_in_place,
                        "Replace legacy file in-place (mixed scenes auto-split to .tesselstudio)",
                    );
                });
                ui.checkbox(
                    &mut state.auto_open_converted,
                    "Open converted bundle automatically when single file succeeds",
                );

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Single-asset type_file:")
                            .size(11.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    egui::ComboBox::from_id_salt("converter_asset_type_override")
                        .width(120.0)
                        .selected_text(asset_type_label(state.asset_type_override))
                        .show_ui(ui, |ui| {
                            for choice in [
                                None,
                                Some(GroupTypeFile::Pixel),
                                Some(GroupTypeFile::Voxel),
                                Some(GroupTypeFile::LowPoly),
                                Some(GroupTypeFile::LowMidPoly),
                                Some(GroupTypeFile::MidPoly),
                                Some(GroupTypeFile::MidHighPoly),
                            ] {
                                if ui
                                    .selectable_label(
                                        state.asset_type_override == choice,
                                        asset_type_label(choice),
                                    )
                                    .clicked()
                                {
                                    state.asset_type_override = choice;
                                }
                            }
                        });
                });
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let can_run = !state.is_running && !state.source_paths.is_empty();
                let btn_text = if state.is_running {
                    "Converting...".to_string()
                } else {
                    format!(
                        "Convert {} File{}",
                        state.source_paths.len(),
                        if state.source_paths.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    )
                };
                let convert_btn = egui::Button::new(
                    RichText::new(btn_text)
                        .strong()
                        .size(12.0)
                        .color(tokens::ON_PRIMARY),
                )
                .fill(tokens::PRIMARY_CONTAINER)
                .corner_radius(CornerRadius::same(4));
                if ui.add_enabled(can_run, convert_btn).clicked() {
                    action = ConverterAction::RunConversion;
                }
                if ui
                    .add_enabled(!state.is_running, egui::Button::new("Close"))
                    .clicked()
                {
                    keep_open = false;
                }
            });

            if !state.results.is_empty() {
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Conversion Results")
                        .strong()
                        .size(12.0)
                        .color(tokens::ON_SURFACE),
                );
                egui::ScrollArea::vertical()
                    .id_salt("converter_results_scroll")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        for item in &state.results {
                            Frame::NONE
                                .fill(tokens::SURFACE_HIGH)
                                .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(ui, |ui| match &item.result {
                                    Ok(rep) => {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "OK · {}",
                                                    bundle_kind_badge(rep.target_kind)
                                                ))
                                                .strong()
                                                .size(11.0)
                                                .color(tokens::PRIMARY),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("Open Bundle").clicked() {
                                                        action = ConverterAction::OpenConverted(
                                                            rep.output_path.clone(),
                                                        );
                                                    }
                                                },
                                            );
                                        });
                                        ui.label(
                                            RichText::new(format!(
                                                "Output: {}",
                                                rep.output_path.display()
                                            ))
                                            .monospace()
                                            .size(10.5)
                                            .color(tokens::ON_SURFACE),
                                        );
                                        if let Some(bak) = &rep.backup_path {
                                            ui.label(
                                                RichText::new(format!(
                                                    "Backup: {}",
                                                    bak.display()
                                                ))
                                                .monospace()
                                                .size(10.0)
                                                .color(tokens::ON_SURFACE_VARIANT),
                                            );
                                        }
                                        let groups: Vec<String> = rep
                                            .assigned_groups
                                            .iter()
                                            .map(|(gp, tf)| format!("{gp} [{tf}]"))
                                            .collect();
                                        ui.label(
                                            RichText::new(format!(
                                                "v{} -> v3 · Groups: {} · Palette pruned: {}, repaired: {}",
                                                rep.source_schema_version,
                                                groups.join(", "),
                                                rep.pruned_palette_entries,
                                                rep.repaired_palette_entries
                                            ))
                                            .size(10.5)
                                            .color(tokens::ON_SURFACE_VARIANT),
                                        );
                                    }
                                    Err(err) => {
                                        ui.label(
                                            RichText::new(format!(
                                                "FAILED · {}",
                                                item.source_path.display()
                                            ))
                                            .strong()
                                            .size(11.0)
                                            .color(tokens::ERROR),
                                        );
                                        ui.label(
                                            RichText::new(err)
                                                .size(10.5)
                                                .color(tokens::ON_SURFACE_VARIANT),
                                        );
                                    }
                                });
                            ui.add_space(4.0);
                        }
                    });
            }
        });

    if !state.is_running {
        state.open = open && keep_open;
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::GroupPath;
    use tessel_io::BundleSaveReport;

    #[test]
    fn converter_dialog_prepopulates_legacy_file_and_renders_results() {
        let mut state = ConverterDialogState::default();
        state.open_for_legacy_file(PathBuf::from("/tmp/castle.tessel"), 2);
        assert!(state.open);
        assert_eq!(state.detected_schema_version, Some(2));
        assert_eq!(state.source_paths.len(), 1);
        assert!(state.to_conversion_options().create_backup);
        assert!(state.to_conversion_options().replace_in_place);

        state.results.push(ConverterFileOutcome {
            source_path: PathBuf::from("/tmp/castle.tessel"),
            result: Ok(LegacyConversionReport {
                source_path: PathBuf::from("/tmp/castle.tessel"),
                output_path: PathBuf::from("/tmp/castle.tesselstudio"),
                backup_path: Some(PathBuf::from("/tmp/castle.tessel.bak")),
                source_schema_version: 2,
                target_kind: BundleKind::Studio,
                assigned_groups: vec![(
                    GroupPath::new("group-scenes/poly_assets/poly_items").unwrap(),
                    GroupTypeFile::LowPoly,
                )],
                pruned_palette_entries: 4,
                repaired_palette_entries: 1,
                save_report: BundleSaveReport::default(),
            }),
        });

        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let mut act = ConverterAction::None;
        let out = ctx.run(raw, |ctx| {
            act = show_converter_dialog(ctx, &mut state);
        });
        assert_eq!(act, ConverterAction::None);
        assert!(!out.shapes.is_empty());
    }

    #[test]
    fn arp2_converter_dialog_highlights_drop_zone_on_hovered_files() {
        let mut state = ConverterDialogState {
            open: true,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let warmup = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(warmup.clone(), |c| {
            let _ = show_converter_dialog(c, &mut state);
        });
        let raw = egui::RawInput {
            hovered_files: vec![egui::HoveredFile {
                path: Some(PathBuf::from("/tmp/legacy_v2.tessel")),
                ..Default::default()
            }],
            ..warmup
        };
        let out = ctx.run(raw, |c| {
            let _ = show_converter_dialog(c, &mut state);
        });
        let text_dump = format!("{:?}", out.shapes);
        assert!(text_dump.contains("Drop legacy .tessel files here"));
    }
}
