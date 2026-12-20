use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use tessel_core::VirtualStudioStage;

use crate::tabs::VirtualStudioSession;

use super::theme::tokens;

/// Actions emitted by the 3-stage Virtual Studio top bar (`MF5c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualStudioBarAction {
    None,
    SwitchStage(VirtualStudioStage),
    SaveAndClose,
    DiscardAndClose,
}

/// Top contextual strip shown while editing an isolated `group-scene` / `child-group`
/// in Virtual Studio (Stage 1 Modeling -> Stage 2 Color Studio -> Stage 3 Texturing Studio).
pub fn show_virtual_studio_bar(
    ctx: &egui::Context,
    session: &VirtualStudioSession,
    read_only_locked: bool,
) -> VirtualStudioBarAction {
    let mut action = VirtualStudioBarAction::None;
    let frame = Frame::NONE
        .fill(tokens::SURFACE_HIGH)
        .inner_margin(Margin::symmetric(12, 4))
        .stroke(Stroke::new(1.0_f32, tokens::PRIMARY));

    egui::TopBottomPanel::top("tessel_virtual_studio_bar")
        .exact_height(34.0)
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                Frame::NONE
                    .fill(tokens::PRIMARY_CONTAINER)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("VIRTUAL STUDIO")
                                .strong()
                                .monospace()
                                .size(10.5)
                                .color(tokens::ON_PRIMARY),
                        );
                    });

                let type_badge = session
                    .origin
                    .group_type_file
                    .map(|tf| format!(" [{tf}]"))
                    .unwrap_or_default();
                ui.label(
                    RichText::new(format!("{}{}", session.origin.group_label, type_badge))
                        .strong()
                        .size(11.5)
                        .color(tokens::ON_SURFACE),
                );

                ui.separator();

                ui.add_enabled_ui(!read_only_locked, |ui| {
                    for (idx, stage) in VirtualStudioStage::ALL.iter().enumerate() {
                        let active = session.stage == *stage;
                        let label = format!("{}. {}", idx + 1, stage.label());
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .strong()
                                .size(11.0)
                                .color(if active {
                                    tokens::ON_PRIMARY
                                } else {
                                    tokens::ON_SURFACE
                                }),
                        )
                        .fill(if active {
                            tokens::PRIMARY_CONTAINER
                        } else {
                            tokens::SURFACE_LOW
                        })
                        .corner_radius(CornerRadius::same(4));
                        if ui.add(btn).clicked() && !active {
                            action = VirtualStudioBarAction::SwitchStage(*stage);
                        }
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled_ui(!read_only_locked, |ui| {
                        let save_btn = egui::Button::new(
                            RichText::new("Save & Close to Studio")
                                .strong()
                                .size(11.0)
                                .color(tokens::ON_PRIMARY),
                        )
                        .fill(tokens::PRIMARY_CONTAINER)
                        .corner_radius(CornerRadius::same(4));
                        if ui
                            .add(save_btn)
                            .on_hover_text(
                                "Commit edits back into Main Studio (rebuilds only this group) and close Virtual Studio",
                            )
                            .clicked()
                        {
                            action = VirtualStudioBarAction::SaveAndClose;
                        }
                    });
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Discard & Close")
                                    .size(11.0)
                                    .color(tokens::ON_SURFACE_VARIANT),
                            )
                            .fill(tokens::SURFACE_LOW)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text("Discard Virtual Studio edits and return to Main Studio")
                        .clicked()
                    {
                        action = VirtualStudioBarAction::DiscardAndClose;
                    }
                });
            });
        });

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use tessel_core::{GroupPath, GroupTypeFile, NodeId, VirtualStudioOrigin};

    #[test]
    fn virtual_studio_bar_renders_all_three_stages() {
        let session = VirtualStudioSession {
            parent_tab_id: crate::tabs::TabId(1),
            origin: VirtualStudioOrigin {
                group_path: Some(GroupPath::studio_group("house").unwrap()),
                group_label: "house".into(),
                group_type_file: Some(GroupTypeFile::LowPoly),
                source_node_ids: BTreeSet::from([NodeId(1)]),
                original_parents: BTreeMap::new(),
                owns_rig: false,
            },
            stage: VirtualStudioStage::Modeling,
        };
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let mut act = VirtualStudioBarAction::None;
        let out = ctx.run(raw, |ctx| {
            act = show_virtual_studio_bar(ctx, &session, false);
        });
        assert_eq!(act, VirtualStudioBarAction::None);
        assert!(!out.shapes.is_empty());
    }
}
