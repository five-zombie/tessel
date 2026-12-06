use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use tessel_io::WorkspaceEntry;

use crate::tabs::{TabId, TabSession, MAX_OPEN_TABS};

use super::theme::tokens;

#[derive(Debug, Default)]
pub struct TabBarActions {
    pub select_tab: Option<TabId>,
    pub close_tab: Option<TabId>,
    pub new_tab: Option<Option<String>>,
}

/// VS Code-style multi-tab bar displaying open `TabSession`s, workspace ownership badges,
/// dirty `*` indicators, close buttons, and new-tab / workspace quick-open controls (`W3b`).
pub fn show_tab_bar(
    ctx: &egui::Context,
    tabs: &[TabSession],
    active_tab_id: TabId,
    workspaces: &[WorkspaceEntry],
) -> TabBarActions {
    let mut actions = TabBarActions::default();

    let frame = Frame::NONE
        .fill(tokens::SURFACE)
        .inner_margin(Margin::symmetric(8, 2))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    egui::TopBottomPanel::top("tessel_tab_bar")
        .exact_height(28.0)
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("tessel_tab_bar_scroll")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for tab in tabs {
                            let is_active = tab.tab_id == active_tab_id;
                            let ws_name = tab.workspace_id().and_then(|wid| {
                                workspaces
                                    .iter()
                                    .find(|w| w.id == wid)
                                    .map(|w| w.name.as_str())
                            });
                            let base_title = tab.title();
                            let dirty_mark = if tab.is_dirty() { "*" } else { "" };
                            let studio_prefix = if tab.is_studio_workspace() {
                                "[Studio] "
                            } else {
                                ""
                            };
                            let label = match ws_name {
                                Some(wn) => {
                                    format!("[{wn}] {studio_prefix}{base_title}{dirty_mark}")
                                }
                                None => format!("{studio_prefix}{base_title}{dirty_mark}"),
                            };

                            let bg = if is_active {
                                tokens::SURFACE_HIGH
                            } else {
                                tokens::SURFACE_LOW
                            };
                            let border = if is_active {
                                Stroke::new(1.0_f32, tokens::PRIMARY)
                            } else {
                                Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT)
                            };
                            let text_color = if is_active {
                                tokens::ON_SURFACE
                            } else {
                                tokens::ON_SURFACE_VARIANT
                            };

                            Frame::NONE
                                .fill(bg)
                                .stroke(border)
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        let tab_resp = ui.add(
                                            egui::Button::new(
                                                RichText::new(&label).size(11.0).color(text_color),
                                            )
                                            .frame(false),
                                        );
                                        if let Some(p) = tab.file_path() {
                                            tab_resp.clone().on_hover_text(p.display().to_string());
                                        }
                                        if tab_resp.clicked() && !is_active {
                                            actions.select_tab = Some(tab.tab_id);
                                        }
                                        let close_resp = ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("×")
                                                        .size(11.5)
                                                        .color(tokens::ON_SURFACE_VARIANT),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text("Close Tab");
                                        if close_resp.clicked() {
                                            actions.close_tab = Some(tab.tab_id);
                                        }
                                    });
                                });
                        }

                        let can_add = tabs.len() < MAX_OPEN_TABS;
                        ui.add_enabled_ui(can_add, |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("+").size(12.5).color(tokens::ON_SURFACE),
                                    )
                                    .fill(tokens::SURFACE_LOW)
                                    .corner_radius(CornerRadius::same(4)),
                                )
                                .on_hover_text("New Tab")
                                .clicked()
                            {
                                actions.new_tab = Some(None);
                            }

                            if !workspaces.is_empty() {
                                ui.menu_button(
                                    RichText::new("Workspaces ▾")
                                        .size(11.0)
                                        .color(tokens::PRIMARY),
                                    |ui| {
                                        ui.set_min_width(180.0);
                                        for ws in workspaces {
                                            if ui
                                                .button(format!("New Tab: {}", ws.name))
                                                .on_hover_text(ws.root_dir.display().to_string())
                                                .clicked()
                                            {
                                                actions.new_tab = Some(Some(ws.id.clone()));
                                                ui.close_menu();
                                            }
                                        }
                                    },
                                );
                            }
                        });
                    });
            });
        });

    actions
}
