use egui::{Frame, Margin, RichText, Stroke};
use tessel_core::{AppMode, HistoryStack, SceneState, ViewRendererHelper};
use tessel_render::{OrbitCamera, PanAxisLock, PixelCamera2D};

use super::theme::tokens;

/// Counts triangles across all visible low-poly meshes in the scene.
pub fn compute_scene_triangle_count(scene: &SceneState) -> usize {
    scene
        .lowpoly_meshes
        .iter()
        .filter(|(nid, _)| scene.nodes.get(nid).is_none_or(|n| n.visible))
        .map(|(_, mesh)| {
            mesh.faces
                .iter()
                .map(|f| f.vertices.len().saturating_sub(2))
                .sum::<usize>()
        })
        .sum()
}

/// Returns concise keyboard/mouse shortcut hints tailored to the active mode and navigation state.
pub fn status_bar_hints(
    mode: AppMode,
    free_view: bool,
    pan_view: bool,
    walk_view: bool,
) -> &'static str {
    match mode {
        AppMode::Pixel => {
            "LMB: Draw  |  RMB/MMB: Pan  |  Left/Right: Frame  |  B/E/G: Tools  |  ?: Shortcuts"
        }
        AppMode::Character => {
            if walk_view {
                "WASD / Arrows: Walk  |  Shift: Sprint  |  Drag: Look  |  Esc: Exit"
            } else if free_view && pan_view {
                "LMB: Pan  |  H/V: Axis Lock  |  RMB: Orbit  |  Space: Play/Pause  |  Esc: Select"
            } else if free_view {
                "LMB/RMB: Orbit  |  MMB / Shift+RMB: Pan  |  Space: Play/Pause  |  Esc: Select"
            } else {
                "LMB: Pick Bone/Gizmo  |  RMB: Orbit  |  W/E/R: Transform  |  Space: Play/Pause  |  ?: Shortcuts"
            }
        }
        AppMode::Voxel | AppMode::LowPoly => {
            if walk_view {
                "WASD / Arrows: Walk  |  Shift: Sprint  |  Drag: Look  |  Esc: Exit"
            } else if free_view && pan_view {
                "LMB: Pan  |  H/V: Axis Lock  |  RMB: Orbit  |  Scroll: Zoom  |  Esc: Select"
            } else if free_view {
                "LMB/RMB: Orbit  |  MMB / Shift+RMB: Pan  |  W/E/R: Transform  |  Esc: Select"
            } else {
                "LMB: Select/Gizmo  |  RMB: Orbit  |  MMB/Shift+RMB: Pan  |  W/E/R: Move/Rot/Scale  |  ?: Shortcuts"
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusBarAction {
    #[default]
    None,
    NewTessel,
    NewTesselStudio,
}

#[allow(clippy::too_many_arguments)]
pub fn show_status_bar(
    ctx: &egui::Context,
    scene: &SceneState,
    history: &HistoryStack,
    camera_3d: &OrbitCamera,
    camera_2d: &PixelCamera2D,
    free_view: bool,
    pan_view: bool,
    pan_axis_lock: PanAxisLock,
    walk_view: bool,
    unsaved: bool,
    is_studio_workspace: bool,
) -> StatusBarAction {
    let mut action = StatusBarAction::None;
    let frame = Frame::NONE
        .fill(tokens::SURFACE)
        .inner_margin(Margin::symmetric(12, 4))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    egui::TopBottomPanel::bottom("tessel_status_bar")
        .exact_height(24.0)
        .frame(frame)
        .show(ctx, |ui| {
            let view_locked = scene.is_view_renderer_locked();
            ui.horizontal_centered(|ui| {
                let ws_label = if is_studio_workspace {
                    "TESSEL STUDIO ▾"
                } else {
                    "TESSEL ▾"
                };
                let ws_color = if is_studio_workspace {
                    tokens::PRIMARY
                } else {
                    tokens::ON_SURFACE_VARIANT
                };
                ui.menu_button(
                    RichText::new(ws_label).strong().monospace().size(10.5).color(ws_color),
                    |ui| {
                        ui.set_min_width(210.0);
                        if ui
                            .selectable_label(!is_studio_workspace, "Tessel (.tessel Asset)")
                            .clicked()
                        {
                            action = StatusBarAction::NewTessel;
                            ui.close_menu();
                        }
                        if ui
                            .selectable_label(
                                is_studio_workspace,
                                "Tessel Studio (.tesselstudio Assembly)",
                            )
                            .clicked()
                        {
                            action = StatusBarAction::NewTesselStudio;
                            ui.close_menu();
                        }
                    },
                )
                .response
                .on_hover_text("Workspace Switcher (Tessel ↔ Tessel Studio)");
                ui.separator();
                if view_locked {
                    let badge = match scene.view_renderer.active_helper {
                        ViewRendererHelper::CameraWalkNoclip => "VIEW RENDERER · NOCLIP",
                        ViewRendererHelper::SpawnCharacterHelper => "VIEW RENDERER · CHARACTER",
                    };
                    ui.label(
                        RichText::new(badge)
                            .strong()
                            .monospace()
                            .size(10.5)
                            .color(tokens::PRIMARY),
                    );
                    ui.separator();
                } else if scene.active_mode != AppMode::Pixel {
                    let (badge, color) = if walk_view {
                        ("WALK (Esc)".to_string(), tokens::PRIMARY)
                    } else if free_view && pan_view {
                        let lbl = match pan_axis_lock {
                            PanAxisLock::Free => "PAN · FREE",
                            PanAxisLock::Horizontal => "PAN · XZ [H]",
                            PanAxisLock::Vertical => "PAN · Y [V]",
                        };
                        (lbl.to_string(), tokens::PRIMARY)
                    } else if free_view {
                        ("ORBIT (Esc)".to_string(), tokens::ON_SURFACE_VARIANT)
                    } else if scene.is_mesh_edit_active() {
                        let sel_count = scene
                            .mesh_selection
                            .count_for_mode(scene.mesh_sub_element_mode);
                        (
                            format!(
                                "EDIT · {} ({sel_count})",
                                scene.mesh_sub_element_mode.short_label().to_uppercase()
                            ),
                            tokens::PRIMARY,
                        )
                    } else {
                        ("SELECT".to_string(), tokens::PRIMARY)
                    };
                    ui.label(
                        RichText::new(badge)
                            .strong()
                            .monospace()
                            .size(10.5)
                            .color(color),
                    );
                    ui.separator();
                }

                let hints = if view_locked {
                    match scene.view_renderer.active_helper {
                        ViewRendererHelper::CameraWalkNoclip => {
                            "WASD / Arrows: Fly  |  Q / E: Down / Up  |  Shift: Sprint  |  Drag: Look  |  Esc: Exit View Renderer"
                        }
                        ViewRendererHelper::SpawnCharacterHelper => {
                            "WASD / Arrows: Walk  |  Space: Jump  |  C: 1st/3rd Eye-Cam  |  Shift: Sprint  |  Esc: Exit"
                        }
                    }
                } else if scene.is_mesh_edit_active() && !walk_view && !free_view {
                    "LMB / Shift+LMB: Select Sub-Elem  |  1/2/3: Vtx/Edge/Face  |  W/E/R: Transform  |  O: Prop  |  M: Sym X  |  A: All  |  Tab: Object"
                } else {
                    status_bar_hints(scene.active_mode, free_view, pan_view, walk_view)
                };
                ui.label(
                    RichText::new(hints)
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if unsaved {
                        ui.label(
                            RichText::new("Unsaved*")
                                .strong()
                                .monospace()
                                .size(10.5)
                                .color(tokens::ERROR),
                        );
                        ui.separator();
                    }

                    let right_text = if !view_locked && scene.active_mode == AppMode::Pixel {
                        let zoom_label = if camera_2d.zoom < 1.0 {
                            format!("{:.0}%", camera_2d.zoom * 100.0)
                        } else {
                            format!("{:.1}x", camera_2d.zoom)
                        };
                        format!(
                            "Mode: Pixel  |  Zoom: {zoom_label}  |  Nodes: {}  |  Undo: {}",
                            scene.nodes.len(),
                            history.undo_len()
                        )
                    } else {
                        let pos = camera_3d.position();
                        let tris = compute_scene_triangle_count(scene);
                        let mode_lbl = if view_locked {
                            "View Renderer (Read-Only)"
                        } else {
                            scene.active_mode.label()
                        };
                        format!(
                            "Mode: {mode_lbl}  |  Nodes: {}  |  Tris: {}  |  Undo: {}  |  Cam: ({:.1}, {:.1}, {:.1})",
                            scene.nodes.len(),
                            tris,
                            history.undo_len(),
                            pos.x,
                            pos.y,
                            pos.z
                        )
                    };
                    ui.label(
                        RichText::new(right_text)
                            .monospace()
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );

                    if let Some(name) = scene
                        .selected_node
                        .and_then(|nid| scene.nodes.get(&nid))
                        .map(|n| n.name.as_str())
                    {
                        ui.separator();
                        ui.label(
                            RichText::new(format!("[ {name} ]"))
                                .monospace()
                                .size(10.5)
                                .color(tokens::PRIMARY),
                        );
                    }
                });
            });
        });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::{Command, PaletteIndex, PrimitiveKind};

    #[test]
    fn triangle_count_counts_visible_lowpoly_meshes_only() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "BoxA".into(),
                    kind: PrimitiveKind::Cube,
                    size: 1.0,
                    material: PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let id_a = scene.selected_node.unwrap();
        // A cube has 6 quad faces = 12 triangles.
        assert_eq!(compute_scene_triangle_count(&scene), 12);

        history
            .execute(
                &mut scene,
                Command::SetNodeVisibility {
                    node_id: id_a,
                    visible: false,
                },
            )
            .unwrap();
        assert_eq!(compute_scene_triangle_count(&scene), 0);
    }

    #[test]
    fn status_bar_renders_telemetry_and_hints_cleanly() {
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::Character;
        let history = HistoryStack::new();
        let cam3d = OrbitCamera::new();
        let cam2d = PixelCamera2D::new();

        assert!(
            status_bar_hints(AppMode::Character, true, false, false).contains("Space: Play/Pause")
        );
        assert!(status_bar_hints(AppMode::LowPoly, false, false, false).contains("Select/Gizmo"));
        assert!(status_bar_hints(AppMode::LowPoly, true, true, false).contains("LMB: Pan"));
        assert!(status_bar_hints(AppMode::LowPoly, true, false, true).contains("WASD / Arrows"));

        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |ctx| {
            show_status_bar(
                ctx,
                &scene,
                &history,
                &cam3d,
                &cam2d,
                false,
                false,
                PanAxisLock::Free,
                false,
                true,
                false,
            );
        });
        assert!(!out.shapes.is_empty());
    }
}
