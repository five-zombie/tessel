use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use tessel_core::{AppMode, Command, GroupTypeFile, HistoryStack, SceneState, ViewportShadingMode};

use crate::settings::{UiVisibilitySettings, UiWorkspacePreset};

use super::icons::{self, ToolIcon};
use super::theme::tokens;

#[derive(Default)]
pub struct TopBarActions {
    pub open_mcp: bool,
    pub save_project: bool,
    pub save_as_project: bool,
    pub open_project: bool,
    pub open_bundle_folder: bool,
    pub open_converter: bool,
    pub toggle_view_renderer: bool,
    pub new_project: bool,
    pub new_studio_project: bool,
    pub import_mesh: bool,
    pub import_vox: bool,
    pub import_studio_tessel_folder: bool,
    pub import_studio_mesh_module: bool,
    pub open_settings: bool,
    pub open_welcome: bool,
    pub open_about: bool,
    pub open_shortcuts: bool,
    pub request_mode_switch: Option<AppMode>,
    pub request_poly_entry: Option<GroupTypeFile>,
    pub ui_visibility_changed: bool,
    pub grid_toggled: Option<bool>,
}

#[allow(clippy::too_many_arguments)]
pub fn show_top_bar(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    software_fallback: bool,
    export_open: &mut bool,
    mcp_port: Option<u16>,
    is_studio_workspace: bool,
    ui_vis: &mut UiVisibilitySettings,
    pixel_preview_open: bool,
) -> TopBarActions {
    let mut actions = TopBarActions::default();
    let frame = Frame::NONE
        .fill(tokens::SURFACE_LOW)
        .inner_margin(Margin::symmetric(12, 6))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    egui::TopBottomPanel::top("tessel_top_bar")
        .exact_height(40.0)
        .frame(frame)
        .show(ctx, |ui| {
            let view_locked = scene.is_view_renderer_locked();
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new(if is_studio_workspace {
                        "TESSEL STUDIO"
                    } else {
                        "TESSEL"
                    })
                    .strong()
                    .size(13.5)
                    .color(if is_studio_workspace {
                        tokens::PRIMARY
                    } else {
                        tokens::ON_SURFACE
                    }),
                );
                ui.separator();
                show_menu_bar(
                    ui,
                    scene,
                    history,
                    export_open,
                    is_studio_workspace,
                    view_locked,
                    pixel_preview_open,
                    ui_vis,
                    &mut actions,
                );
                ui.separator();

                if is_studio_workspace {
                    // Tessel Studio: no Pixel/Voxel/Poly switcher; all mediums render together
                    // and each group-scene/child-group carries its own `type_file`.
                    ui.label(
                        RichText::new("ASSEMBLY · ALL MEDIUMS")
                            .strong()
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.add_enabled_ui(!view_locked, |ui| {
                        let clay_active = scene.studio_render_config.structural_clay_only;
                        let clay_btn = egui::Button::new(
                            RichText::new("Clay Pass")
                                .strong()
                                .size(11.0)
                                .color(if clay_active {
                                    tokens::ON_PRIMARY
                                } else {
                                    tokens::ON_SURFACE_VARIANT
                                }),
                        )
                        .fill(if clay_active {
                            tokens::PRIMARY_CONTAINER
                        } else {
                            tokens::SURFACE_HIGH
                        })
                        .corner_radius(CornerRadius::same(4));
                        if ui
                            .add(clay_btn)
                            .on_hover_text(
                                "Structural Clay Pass — bypasses heavy textures, glass refraction, and bloom for high-FPS modular assembly",
                            )
                            .clicked()
                        {
                            let mut next = scene.studio_render_config;
                            next.structural_clay_only = !clay_active;
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SetStudioRenderConfig(next),
                            );
                        }
                    });
                } else {
                    // Standalone Tessel: Pixel | Voxel | Poly ▾ (Low-Poly / Mid-Poly) | Character
                    let pixel_selected = scene.active_mode == AppMode::Pixel;
                    if icons::hud_icon_button_enabled(
                        ui,
                        ToolIcon::ModePixel,
                        "Pixel",
                        pixel_selected,
                        !view_locked,
                    ) && !pixel_selected
                    {
                        actions.request_mode_switch = Some(AppMode::Pixel);
                    }

                    let voxel_selected = scene.active_mode == AppMode::Voxel;
                    if icons::hud_icon_button_enabled(
                        ui,
                        ToolIcon::ModeVoxel,
                        "Voxel",
                        voxel_selected,
                        !view_locked,
                    ) && !voxel_selected
                    {
                        actions.request_mode_switch = Some(AppMode::Voxel);
                    }

                    let poly_selected = scene.active_mode == AppMode::LowPoly;
                    let active_tier = scene.single_asset_type_file();
                    let poly_tooltip = if poly_selected {
                        format!(
                            "Poly ({}) — Click to switch between Low-Poly and Mid-Poly",
                            active_tier.label()
                        )
                    } else {
                        "Poly — Start in Low-Poly or Mid-Poly (1-click upgrade available in Inspector)"
                            .to_string()
                    };
                    ui.add_enabled_ui(!view_locked, |ui| {
                        let poly_btn = ui.menu_button(
                            RichText::new(ToolIcon::ModeLowPoly.glyph())
                                .size(15.0)
                                .color(if poly_selected {
                                    tokens::PRIMARY
                                } else {
                                    tokens::ON_SURFACE
                                }),
                            |ui| {
                                ui.set_min_width(185.0);
                                for tier in GroupTypeFile::POLY_ENTRY_TIERS {
                                    let is_cur = poly_selected && active_tier == tier;
                                    let returning_from_character = scene.active_mode
                                        == AppMode::Character
                                        && match tier {
                                            GroupTypeFile::LowPoly => matches!(
                                                active_tier,
                                                GroupTypeFile::LowPoly | GroupTypeFile::LowMidPoly
                                            ),
                                            GroupTypeFile::MidPoly => matches!(
                                                active_tier,
                                                GroupTypeFile::MidPoly | GroupTypeFile::MidHighPoly
                                            ),
                                            _ => false,
                                        };
                                    let desc = if returning_from_character {
                                        "Return to this project's Poly editing mode"
                                    } else {
                                        match tier {
                                            GroupTypeFile::LowPoly => {
                                                "Hard-edge & low-polygon silhouette (upgradeable to Low-Mid-Poly)"
                                            }
                                            GroupTypeFile::MidPoly => {
                                                "Smooth bevels & normal control (upgradeable to Mid-High-Poly)"
                                            }
                                            _ => "",
                                        }
                                    };
                                    if ui
                                        .selectable_label(is_cur, tier.label())
                                        .on_hover_text(desc)
                                        .clicked()
                                    {
                                        if returning_from_character {
                                            actions.request_mode_switch = Some(AppMode::LowPoly);
                                        } else {
                                            actions.request_poly_entry = Some(tier);
                                        }
                                        ui.close_menu();
                                    }
                                }
                            },
                        );
                        poly_btn.response.on_hover_text(poly_tooltip);
                    });

                    let char_selected = scene.active_mode == AppMode::Character;
                    if icons::hud_icon_button_enabled(
                        ui,
                        ToolIcon::ModeCharacter,
                        "Character",
                        char_selected,
                        !view_locked,
                    ) && !char_selected
                    {
                        actions.request_mode_switch = Some(AppMode::Character);
                    }
                }

                ui.separator();

                if icons::hud_icon_button_enabled(
                    ui,
                    ToolIcon::Undo,
                    "Undo",
                    false,
                    !view_locked && history.can_undo(),
                ) {
                    super::undo_history(ui.ctx(), history, scene);
                }

                if icons::hud_icon_button_enabled(
                    ui,
                    ToolIcon::Redo,
                    "Redo",
                    false,
                    !view_locked && history.can_redo(),
                ) {
                    super::redo_history(ui.ctx(), history, scene);
                }

                if !is_studio_workspace && scene.active_mode != AppMode::Pixel {
                    ui.separator();
                    ui.add_enabled_ui(!view_locked, |ui| {
                        let cur = scene.shading_mode;
                        egui::ComboBox::from_id_salt("top_bar_shading_mode")
                            .width(96.0)
                            .selected_text(shading_mode_label(cur))
                            .show_ui(ui, |ui| {
                                for mode in [
                                    ViewportShadingMode::Pbr,
                                    ViewportShadingMode::NprSumie,
                                    ViewportShadingMode::SilhouetteCheck,
                                    ViewportShadingMode::LuminanceValueCheck,
                                ] {
                                    if ui
                                        .selectable_label(cur == mode, shading_mode_label(mode))
                                        .clicked()
                                        && cur != mode
                                    {
                                        super::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::SetShadingMode(mode),
                                        );
                                    }
                                }
                            });
                        let draft_active = scene.draft_mode;
                        let draft_btn = egui::Button::new(
                            RichText::new("Draft")
                                .strong()
                                .size(11.0)
                                .color(if draft_active {
                                    tokens::ON_PRIMARY
                                } else {
                                    tokens::ON_SURFACE_VARIANT
                                }),
                        )
                        .fill(if draft_active {
                            tokens::PRIMARY_CONTAINER
                        } else {
                            tokens::SURFACE_HIGH
                        })
                        .corner_radius(CornerRadius::same(4));
                        if ui
                            .add(draft_btn)
                            .on_hover_text(
                                "Draft / Solid Mode — bypasses 4× MSAA, shadow map, glass refraction, fog & bloom for cooler/faster 3D modeling",
                            )
                            .clicked()
                        {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SetDraftMode(!draft_active),
                            );
                        }
                    });
                }

                ui.separator();
                let is_standalone_pixel =
                    !is_studio_workspace && scene.active_mode == AppMode::Pixel;
                let preview_active = if is_standalone_pixel {
                    pixel_preview_open
                } else {
                    view_locked
                };
                let preview_label = if is_standalone_pixel {
                    "2D Preview"
                } else {
                    "View Renderer"
                };
                let preview_tooltip = if is_standalone_pixel {
                    "2D Pixel Preview — 1:1 / 2x / 4x / Fit, animation loop, 3×3 tile wrap & backdrop (read-only)"
                } else {
                    "View Renderer — unified Poly + Voxel + Pixel 3D walkthrough (100% read-only lock, Camera Walk Noclip & Spawn Character Helper)"
                };
                let vr_btn = egui::Button::new(
                    RichText::new(preview_label)
                        .strong()
                        .size(11.0)
                        .color(if preview_active {
                            tokens::ON_PRIMARY
                        } else {
                            tokens::ON_SURFACE
                        }),
                )
                .fill(if preview_active {
                    tokens::PRIMARY_CONTAINER
                } else {
                    tokens::SURFACE_HIGH
                })
                .corner_radius(CornerRadius::same(4));
                if ui.add(vr_btn).on_hover_text(preview_tooltip).clicked() {
                    actions.toggle_view_renderer = true;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let export_btn = egui::Button::new(
                        RichText::new("Export .glb")
                            .strong()
                            .size(11.5)
                            .color(tokens::ON_PRIMARY),
                    )
                    .fill(tokens::PRIMARY_CONTAINER)
                    .corner_radius(CornerRadius::same(4));
                    if ui.add(export_btn).clicked() {
                        *export_open = true;
                    }
                    let help_btn = ui.menu_button(
                        RichText::new(egui_phosphor::regular::QUESTION)
                            .size(16.0)
                            .color(tokens::ON_SURFACE),
                        |ui| {
                            ui.set_min_width(140.0);
                            if ui.button("Welcome").clicked() {
                                actions.open_welcome = true;
                                ui.close_menu();
                            }
                            if ui.button("About Tessel").clicked() {
                                actions.open_about = true;
                                ui.close_menu();
                            }
                        },
                    );
                    help_btn.response.on_hover_text("Help (Welcome & About)");
                    if icons::hud_icon_button(ui, ToolIcon::Keyboard, "Shortcut Keys (?)", false) {
                        actions.open_shortcuts = true;
                    }
                    if icons::hud_icon_button(ui, ToolIcon::Settings, "Settings", false) {
                        actions.open_settings = true;
                    }
                    ui.separator();
                    let mcp_label = match mcp_port {
                        Some(port) => format!("MCP: 127.0.0.1:{port}"),
                        None => "MCP: Offline".into(),
                    };
                    let mcp_color = if mcp_port.is_some() {
                        tokens::PRIMARY
                    } else {
                        tokens::ON_SURFACE_VARIANT
                    };
                    if ui
                        .add(
                            egui::Button::new(RichText::new(mcp_label).size(11.5).color(mcp_color))
                                .fill(tokens::SURFACE_HIGH)
                                .corner_radius(CornerRadius::same(4)),
                        )
                        .clicked()
                    {
                        actions.open_mcp = true;
                    }
                    if software_fallback {
                        ui.separator();
                        ui.label(
                            RichText::new("Software GPU Fallback")
                                .size(11.5)
                                .color(tokens::ERROR),
                        );
                    }
                });
            });
        });

    actions
}

#[allow(clippy::too_many_arguments)]
fn show_menu_bar(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    export_open: &mut bool,
    is_studio_workspace: bool,
    view_locked: bool,
    pixel_preview_open: bool,
    ui_vis: &mut UiVisibilitySettings,
    actions: &mut TopBarActions,
) {
    let menu_label = |text: &str| RichText::new(text).size(12.0).color(tokens::ON_SURFACE);

    ui.menu_button(menu_label("File"), |ui| {
        ui.set_min_width(245.0);
        ui.add_enabled_ui(!view_locked, |ui| {
            if ui
                .button("New → Tessel (.tessel Asset)... (Ctrl+N)")
                .clicked()
            {
                actions.new_project = true;
                ui.close_menu();
            }
            if ui
                .button("New → Tessel Studio (.tesselstudio Assembly)")
                .clicked()
            {
                actions.new_studio_project = true;
                ui.close_menu();
            }
        });
        ui.separator();
        if ui
            .button("Open Bundle Folder (.tessel / .tesselstudio)... (Ctrl+O)")
            .clicked()
        {
            actions.open_bundle_folder = true;
            ui.close_menu();
        }
        if ui.button("Open Legacy .tessel File (v1/v2)...").clicked() {
            actions.open_project = true;
            ui.close_menu();
        }
        if ui
            .button("Convert Legacy .tessel (v1/v2 -> v3)...")
            .clicked()
        {
            actions.open_converter = true;
            ui.close_menu();
        }
        ui.separator();
        if ui.button("Save (Ctrl+S)").clicked() {
            actions.save_project = true;
            ui.close_menu();
        }
        if ui.button("Save As... (Ctrl+Shift+S)").clicked() {
            actions.save_as_project = true;
            ui.close_menu();
        }
        ui.separator();
        ui.add_enabled_ui(!view_locked, |ui| {
            ui.menu_button("Import", |ui| {
                ui.set_min_width(220.0);
                if is_studio_workspace {
                    if ui.button("Import .tessel Asset Folder...").clicked() {
                        actions.import_studio_tessel_folder = true;
                        ui.close_menu();
                    }
                    if ui.button("Import 3D Module (.glb / .obj)...").clicked() {
                        actions.import_studio_mesh_module = true;
                        ui.close_menu();
                    }
                } else {
                    if ui.button("Import 3D Mesh (.obj / .glb)").clicked() {
                        actions.import_mesh = true;
                        ui.close_menu();
                    }
                    if ui.button("Import Voxel (.vox)").clicked() {
                        actions.import_vox = true;
                        ui.close_menu();
                    }
                }
            });
        });
        if ui.button("Export .glb...").clicked() {
            *export_open = true;
            ui.close_menu();
        }
    });

    ui.menu_button(menu_label("Edit"), |ui| {
        ui.set_min_width(180.0);
        if ui
            .add_enabled(
                !view_locked && history.can_undo(),
                egui::Button::new("Undo (Ctrl+Z)"),
            )
            .clicked()
        {
            super::undo_history(ui.ctx(), history, scene);
            ui.close_menu();
        }
        if ui
            .add_enabled(
                !view_locked && history.can_redo(),
                egui::Button::new("Redo (Ctrl+Shift+Z)"),
            )
            .clicked()
        {
            super::redo_history(ui.ctx(), history, scene);
            ui.close_menu();
        }
        ui.separator();
        if ui.button("Settings...").clicked() {
            actions.open_settings = true;
            ui.close_menu();
        }
    });

    ui.menu_button(menu_label("View"), |ui| {
        ui.set_min_width(210.0);
        ui.menu_button("Panels", |ui| {
            ui.set_min_width(205.0);
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.left_toolbar, "Left Toolbar (T)")
                .changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.left_toolbar_compact, "Compact Left Rail")
                .changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.right_sidebar, "Right Sidebar (N)")
                .changed();
            ui.separator();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.panel_outliner, "Scene Outliner")
                .changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.panel_transform_material, "Transform & Material")
                .changed();
            actions.ui_visibility_changed |=
                ui.checkbox(&mut ui_vis.panel_palette, "Palette").changed();
            actions.ui_visibility_changed |=
                ui.checkbox(&mut ui_vis.panel_camera, "Camera").changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.panel_lighting, "Lighting & Atmosphere")
                .changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.panel_environment_grid, "Environment & Grid")
                .changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.panel_direct_ai, "Direct AI")
                .changed();
            ui.separator();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.animation_timeline, "Animation Timeline")
                .changed();
            actions.ui_visibility_changed |=
                ui.checkbox(&mut ui_vis.status_bar, "Status Bar").changed();
        });

        ui.menu_button("Viewport Overlays", |ui| {
            ui.set_min_width(205.0);
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.viewport_hud, "Top-Right HUD")
                .changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.camera_helper_dock, "Camera Helper Dock")
                .changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.transform_gizmo, "Transform Gizmo")
                .changed();
            if ui
                .checkbox(&mut ui_vis.grid_and_axis, "Grid & Axis")
                .changed()
            {
                actions.ui_visibility_changed = true;
                actions.grid_toggled = Some(ui_vis.grid_and_axis);
            }
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.sun_camera_gadgets, "Sun & Camera Gadgets")
                .changed();
            actions.ui_visibility_changed |= ui
                .checkbox(&mut ui_vis.light_gizmos, "Light Gizmos")
                .changed();
        });

        ui.menu_button("Workspace Presets", |ui| {
            ui.set_min_width(175.0);
            for preset in UiWorkspacePreset::ALL {
                let label = if preset == UiWorkspacePreset::CleanViewport {
                    "Clean Viewport (Ctrl+\\)"
                } else {
                    preset.label()
                };
                if ui.button(label).clicked() {
                    ui_vis.apply_preset(preset);
                    actions.ui_visibility_changed = true;
                    actions.grid_toggled = Some(ui_vis.grid_and_axis);
                    ui.close_menu();
                }
            }
        });

        ui.separator();
        let is_standalone_pixel = !is_studio_workspace && scene.active_mode == AppMode::Pixel;
        let (menu_preview_active, menu_preview_label) = if is_standalone_pixel {
            (pixel_preview_open, "2D Pixel Preview")
        } else {
            (view_locked, "View Renderer (Read-Only)")
        };
        if ui
            .selectable_label(menu_preview_active, menu_preview_label)
            .clicked()
        {
            actions.toggle_view_renderer = true;
            ui.close_menu();
        }
    });

    ui.menu_button(menu_label("Help"), |ui| {
        ui.set_min_width(170.0);
        if ui.button("Welcome").clicked() {
            actions.open_welcome = true;
            ui.close_menu();
        }
        if ui.button("Shortcut Keys (?)").clicked() {
            actions.open_shortcuts = true;
            ui.close_menu();
        }
        if ui.button("About Tessel").clicked() {
            actions.open_about = true;
            ui.close_menu();
        }
    });
}

fn shading_mode_label(mode: ViewportShadingMode) -> &'static str {
    match mode {
        ViewportShadingMode::Pbr => "PBR",
        ViewportShadingMode::NprSumie => "NPR Sumi-e",
        ViewportShadingMode::SilhouetteCheck => "Silhouette",
        ViewportShadingMode::LuminanceValueCheck => "Luminance",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::{create_project_scene, NewProjectKind};

    #[test]
    fn mf5d_top_bar_renders_both_tessel_and_tessel_studio_workspaces_cleanly() {
        let ctx = egui::Context::default();

        // 1. Standalone Tessel (Mid-Poly entry)
        let (mut asset_scene, mut asset_history) =
            create_project_scene(NewProjectKind::MidPoly).unwrap();
        let mut export_open = false;
        let mut ui_vis = UiVisibilitySettings::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let act = show_top_bar(
                ctx,
                &mut asset_scene,
                &mut asset_history,
                false,
                &mut export_open,
                None,
                false,
                &mut ui_vis,
                false,
            );
            assert!(!act.new_studio_project);
            assert_eq!(act.request_poly_entry, None);
            assert!(!act.ui_visibility_changed);
        });

        // 2. Tessel Studio workspace
        let (mut studio_scene, mut studio_history) =
            create_project_scene(NewProjectKind::TesselStudio).unwrap();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let act = show_top_bar(
                ctx,
                &mut studio_scene,
                &mut studio_history,
                false,
                &mut export_open,
                Some(8765),
                true,
                &mut ui_vis,
                false,
            );
            assert!(!act.import_studio_tessel_folder);
            assert!(!act.import_studio_mesh_module);
        });
    }
}
