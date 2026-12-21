use egui::RichText;
use tessel_core::{Command, HistoryStack, SceneState};

use super::actions::fire_toolbar_action;
use super::active_poly_tier;
use crate::ui::icons::{self, IconItem, ToolbarAction};
use crate::ui::theme::tokens;
use crate::ui::viewport::ViewportInteractionTool;

pub(super) fn show_character_toolbar(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
) -> crate::ui::RigIoRequests {
    let mut rig_io = crate::ui::RigIoRequests::default();
    let mut rig = vec![
        IconItem {
            icon: icons::ToolIcon::BipedRig,
            tip: "Biped 7",
            active: false,
            action: ToolbarAction::ApplyBipedRig,
        },
        IconItem {
            icon: icons::ToolIcon::ModeCharacter,
            tip: "Humanoid 19",
            active: false,
            action: ToolbarAction::ApplyHumanoidRig,
        },
        IconItem {
            icon: icons::ToolIcon::NewProject,
            tip: "New Empty Rig",
            active: false,
            action: ToolbarAction::NewEmptyRig,
        },
        IconItem {
            icon: icons::ToolIcon::Import,
            tip: "Import Rig (.tesselrig.json / .glb)",
            active: false,
            action: ToolbarAction::ImportRig,
        },
    ];
    if scene.character_rig.is_some() {
        rig.push(IconItem {
            icon: icons::ToolIcon::Export,
            tip: "Export Rig (.tesselrig.json)",
            active: false,
            action: ToolbarAction::ExportRig,
        });
    }
    if let Some(action) = icons::icon_group(ui, "char_rig", "RIG", &rig) {
        rig_io.merge(fire_toolbar_action(
            ui.ctx(),
            action,
            scene,
            history,
            interaction_tool,
            free_view,
        ));
    }
    if scene.character_rig.is_some() {
        ui.separator();
        let mut pose_cmds: Vec<Command> = Vec::new();
        let pose_names: Vec<String> = scene
            .character_rig
            .as_ref()
            .map(|r| r.pose_library.keys().cloned().collect())
            .unwrap_or_default();
        ui.label(
            RichText::new("POSE")
                .size(9.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        if ui
            .small_button("Mir L→R")
            .on_hover_text("Mirror left bone poses onto right side across X=0")
            .clicked()
        {
            pose_cmds.push(Command::MirrorRigPose {
                left_to_right: true,
            });
        }
        if ui
            .small_button("Mir R→L")
            .on_hover_text("Mirror right bone poses onto left side across X=0")
            .clicked()
        {
            pose_cmds.push(Command::MirrorRigPose {
                left_to_right: false,
            });
        }
        if ui
            .small_button("Swap L↔R")
            .on_hover_text("Swap left and right bone poses simultaneously across X=0")
            .clicked()
        {
            pose_cmds.push(Command::SwapRigPoseLR);
        }
        if ui
            .small_button("Reset")
            .on_hover_text("Reset all bone poses to rest pose")
            .clicked()
        {
            pose_cmds.push(Command::ResetCharacterPose);
        }
        if !pose_names.is_empty() {
            egui::ComboBox::from_id_salt("dp5_toolbar_pose_preset")
                .width(84.0)
                .selected_text("Presets")
                .show_ui(ui, |ui| {
                    for pname in &pose_names {
                        ui.horizontal(|ui| {
                            if ui.selectable_label(false, pname).clicked() {
                                pose_cmds.push(Command::ApplyPosePreset {
                                    name: pname.clone(),
                                    flipped: false,
                                });
                            }
                            if ui.small_button("Flip").clicked() {
                                pose_cmds.push(Command::ApplyPosePreset {
                                    name: pname.clone(),
                                    flipped: true,
                                });
                            }
                        });
                    }
                });
        }
        for cmd in pose_cmds {
            crate::ui::exec_history(ui.ctx(), history, scene, cmd);
        }

        ui.separator();
        let mut char_prefs = crate::ui::character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid());
        let mut prefs_changed = false;
        if ui
            .selectable_label(char_prefs.ik_handles_enabled, "IK Drag")
            .on_hover_text(
                "Show & drag 3D 2-Bone IK Target and Pole handles directly in the viewport",
            )
            .clicked()
        {
            char_prefs.ik_handles_enabled = !char_prefs.ik_handles_enabled;
            prefs_changed = true;
        }
        if ui
            .selectable_label(char_prefs.onion_skin_enabled, "Onion")
            .on_hover_text("Toggle 3D Onion Skinning ghost poses (prev=red, next=mint) in viewport")
            .clicked()
        {
            char_prefs.onion_skin_enabled = !char_prefs.onion_skin_enabled;
            prefs_changed = true;
        }
        if ui
            .selectable_label(char_prefs.motion_trail_enabled, "Trail")
            .on_hover_text(
                "Toggle 3D Motion Trail trajectory for the selected bone across the active clip",
            )
            .clicked()
        {
            char_prefs.motion_trail_enabled = !char_prefs.motion_trail_enabled;
            prefs_changed = true;
        }
        if prefs_changed {
            crate::ui::set_character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid(), char_prefs);
            scene.dirty_viewport = true;
        }
    }
    if scene.character_rig.is_some() && scene.active_lowpoly_node().is_some() {
        let lp_id = scene.active_lowpoly_node();
        let poly_tier = active_poly_tier(scene);
        let allows_adv_weights = !poly_tier.is_poly() || poly_tier.allows_advanced_weight_paint();
        let max_inf = if poly_tier.is_poly() {
            poly_tier.max_skin_influences().max(1)
        } else {
            4
        };
        ui.separator();
        let weight_tools = [
            IconItem {
                icon: icons::ToolIcon::Brush,
                tip: "Weight Paint",
                active: scene.weight_paint_mode,
                action: ToolbarAction::ToggleWeightPaint,
            },
            IconItem {
                icon: icons::ToolIcon::Eraser,
                tip: "Clear Weights",
                active: false,
                action: ToolbarAction::ClearMeshWeights,
            },
        ];
        if let Some(action) = icons::icon_group(ui, "char_weights", "WEIGHT", &weight_tools) {
            fire_toolbar_action(
                ui.ctx(),
                action,
                scene,
                history,
                interaction_tool,
                free_view,
            );
        }
        if let Some(node_id) = lp_id {
            let has_weights = scene
                .lowpoly_meshes
                .get(&node_id)
                .is_some_and(|m| !m.skin_weights.is_empty());
            if ui
                .add_enabled(has_weights, egui::Button::new("Norm").small())
                .on_hover_text(format!(
                    "Normalize weights (cap {max_inf} bone influences for {})",
                    poly_tier.as_str()
                ))
                .clicked()
            {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::ProcessMeshSkinWeights {
                        node_id,
                        op: tessel_core::MeshWeightOp::Normalize {
                            max_influences: max_inf,
                        },
                    },
                );
            }
            if ui
                .add_enabled(
                    has_weights && allows_adv_weights,
                    egui::Button::new("Smooth").small(),
                )
                .on_hover_text(if allows_adv_weights {
                    "Smooth painted weights across neighboring vertices"
                } else {
                    "Smooth weight blending requires Low-Mid-Poly or higher tier"
                })
                .clicked()
            {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::ProcessMeshSkinWeights {
                        node_id,
                        op: tessel_core::MeshWeightOp::Smooth {
                            iterations: 2,
                            factor: 0.45,
                            max_influences: max_inf,
                        },
                    },
                );
            }
            if ui
                .add_enabled(
                    has_weights && allows_adv_weights,
                    egui::Button::new("Mir X").small(),
                )
                .on_hover_text(if allows_adv_weights {
                    "Mirror painted weights across X=0 (Left -> Right)"
                } else {
                    "Mirror X weight painting requires Low-Mid-Poly or higher tier"
                })
                .clicked()
            {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::ProcessMeshSkinWeights {
                        node_id,
                        op: tessel_core::MeshWeightOp::MirrorX {
                            left_to_right: true,
                        },
                    },
                );
            }
        }
        if scene.weight_paint_mode {
            ui.label(
                RichText::new(format!("R: {:.2}m", scene.weight_brush_radius))
                    .monospace()
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::Slider::new(&mut scene.weight_brush_radius, 0.05..=2.0).show_value(false));
            ui.label(
                RichText::new(format!("S: {:.0}%", scene.weight_brush_strength * 100.0))
                    .monospace()
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::Slider::new(&mut scene.weight_brush_strength, 0.05..=1.0).show_value(false),
            );
        }
    }
    rig_io
}
