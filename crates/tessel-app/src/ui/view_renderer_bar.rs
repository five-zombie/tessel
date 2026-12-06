use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use tessel_core::{ViewRendererHelper, ViewRendererState, WalkthroughCharacterState};

use super::theme::tokens;

/// Actions emitted by the `View Renderer` read-only walkthrough top bar (`MF5c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewRendererBarAction {
    None,
    SetHelper(ViewRendererHelper),
    RespawnCharacter,
    ExitViewRenderer,
}

/// Top inspection bar shown while `View Renderer` (`Rendered`, Poly + Voxel + Pixel,
/// 100% read-only lock) is active.
pub fn show_view_renderer_bar(
    ctx: &egui::Context,
    view_state: ViewRendererState,
    character: Option<&WalkthroughCharacterState>,
) -> ViewRendererBarAction {
    if !view_state.active {
        return ViewRendererBarAction::None;
    }

    let mut action = ViewRendererBarAction::None;
    let frame = Frame::NONE
        .fill(tokens::SURFACE_HIGH)
        .inner_margin(Margin::symmetric(12, 4))
        .stroke(Stroke::new(1.0_f32, tokens::PRIMARY));

    egui::TopBottomPanel::top("tessel_view_renderer_bar")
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
                            RichText::new("VIEW RENDERER · READ-ONLY")
                                .strong()
                                .monospace()
                                .size(10.5)
                                .color(tokens::ON_PRIMARY),
                        );
                    });

                ui.label(
                    RichText::new("Poly + Voxel + Pixel")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.separator();

                for (helper, label, tip) in [
                    (
                        ViewRendererHelper::CameraWalkNoclip,
                        "Camera Walk (Noclip)",
                        "Free-cam 3D noclip flythrough: WASD / Arrows horizontal, Q/E down/up, Shift sprint",
                    ),
                    (
                        ViewRendererHelper::SpawnCharacterHelper,
                        "Spawn Character Helper",
                        "Physical human test capsule (1.75m, r=0.30m, step<=0.35m, slope<=45deg): WASD + Space jump",
                    ),
                ] {
                    let active = view_state.active_helper == helper;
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
                    if ui.add(btn).on_hover_text(tip).clicked() && !active {
                        action = ViewRendererBarAction::SetHelper(helper);
                    }
                }

                if view_state.active_helper == ViewRendererHelper::SpawnCharacterHelper {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Respawn")
                                    .size(11.0)
                                    .color(tokens::ON_SURFACE),
                            )
                            .fill(tokens::SURFACE_LOW)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text("Respawn character capsule at current camera focus XZ")
                        .clicked()
                    {
                        action = ViewRendererBarAction::RespawnCharacter;
                    }
                    if let Some(ch) = character {
                        ui.separator();
                        let state_text = if ch.blocked_by_wall {
                            "WALL BLOCKED"
                        } else if ch.grounded {
                            "GROUNDED"
                        } else {
                            "AIRBORNE"
                        };
                        let state_color = if ch.blocked_by_wall {
                            tokens::ERROR
                        } else {
                            tokens::PRIMARY
                        };
                        ui.label(
                            RichText::new(state_text)
                                .strong()
                                .monospace()
                                .size(10.5)
                                .color(state_color),
                        );
                        ui.label(
                            RichText::new(format!(
                                "pos: ({:.1}, {:.2}, {:.1}) · h={:.2}m",
                                ch.feet_position.x,
                                ch.feet_position.y,
                                ch.feet_position.z,
                                ch.config.height
                            ))
                            .monospace()
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                        );
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Exit View Renderer (Esc)")
                                    .strong()
                                    .size(11.0)
                                    .color(tokens::ON_SURFACE),
                            )
                            .fill(tokens::SURFACE_LOW)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .clicked()
                    {
                        action = ViewRendererBarAction::ExitViewRenderer;
                    }
                });
            });
        });

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;
    use tessel_core::WalkthroughCharacterConfig;

    #[test]
    fn view_renderer_bar_renders_noclip_and_character_helper_telemetry() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let state = ViewRendererState {
            active: true,
            active_helper: ViewRendererHelper::SpawnCharacterHelper,
        };
        let ch = WalkthroughCharacterState::new(
            Vec3::new(1.0, 0.0, -2.0),
            0.0,
            WalkthroughCharacterConfig::default(),
        );
        let mut act = ViewRendererBarAction::None;
        let out = ctx.run(raw, |ctx| {
            act = show_view_renderer_bar(ctx, state, Some(&ch));
        });
        assert_eq!(act, ViewRendererBarAction::None);
        assert!(!out.shapes.is_empty());
    }
}
