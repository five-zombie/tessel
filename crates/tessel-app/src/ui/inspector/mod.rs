use std::path::Path;

use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use tessel_core::{AppMode, HistoryStack, SceneState, ViewportShadingMode};

use super::theme::tokens;

mod character_rig;
mod direct_ai;
mod outliner;
mod palette_pixel;
mod transform;
mod voxel;
mod world;

#[cfg(test)]
mod tests;

pub use direct_ai::DirectAiUiState;
pub use outliner::OutlinerRenameState;

use character_rig::show_character_rig_section;
use direct_ai::show_direct_ai_section;
use outliner::show_outliner_section;
use palette_pixel::{show_palette_section, show_pixel_layers_section};
use transform::{
    show_array_and_scatter_section, show_scene_budget_section, show_transform_section,
};
use voxel::{show_voxel_convert_to_lowpoly_section, show_voxel_volume_section};
use world::{
    show_camera_section, show_environment_and_grid_section, show_lighting_and_atmosphere_section,
    show_reference_planes_section, show_sumie_style_section,
};

/// Mutable camera references passed from `StudioState` into the right sidebar inspector.
pub struct InspectorCameraRefs<'a> {
    pub camera_3d: &'a mut tessel_render::OrbitCamera,
    pub camera_3d_target: &'a mut Option<tessel_render::OrbitCamera>,
    pub showcase_camera: &'a mut tessel_render::OrbitCamera,
    pub showcase_camera_target: &'a mut Option<tessel_render::OrbitCamera>,
}

fn show_inspector_group<R>(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    default_open: bool,
    add_body: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<R> {
    egui::CollapsingHeader::new(
        RichText::new(title)
            .strong()
            .size(12.5)
            .color(tokens::ON_SURFACE),
    )
    .id_salt(id)
    .default_open(default_open)
    .show(ui, add_body)
    .body_returned
}

/// Stores the active reference-plane sandbox root directory for the current frame (`DP-01`).
pub fn set_active_reference_plane_root(ctx: &egui::Context, root: Option<&Path>) {
    let key = egui::Id::new("tessel_active_reference_plane_root");
    ctx.data_mut(|d| {
        d.insert_temp(key, root.map(Path::to_path_buf));
    });
}

fn get_active_reference_plane_root(ctx: &egui::Context) -> Option<std::path::PathBuf> {
    ctx.data(|d| {
        d.get_temp::<Option<std::path::PathBuf>>(egui::Id::new(
            "tessel_active_reference_plane_root",
        ))
    })
    .flatten()
}

#[allow(clippy::too_many_arguments)]
pub fn show_inspector(
    ctx: &egui::Context,
    active_tab_id: crate::tabs::TabId,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    ai_state: &mut DirectAiUiState,
    allowed_export_dir: &Path,
    settings: &crate::settings::AppSettings,
    cameras: InspectorCameraRefs<'_>,
    show_viewport_gizmo: &mut bool,
    gizmo_mode: &mut tessel_render::TransformGizmoMode,
    free_view: &mut bool,
    render_preview: &mut bool,
    interaction_tool: &mut super::viewport::ViewportInteractionTool,
    outliner_rename: &mut OutlinerRenameState,
    ui_vis: &mut crate::settings::UiVisibilitySettings,
) -> super::RigIoRequests {
    let view_locked = scene.is_view_renderer_locked();
    if !view_locked {
        ai_state.poll_response_for_tab(active_tab_id, scene, history, allowed_export_dir);
    }
    super::inspector_mesh_bake::set_active_export_dir(ctx, allowed_export_dir);
    let mut rig_io = super::RigIoRequests::default();

    let frame = Frame::NONE
        .fill(tokens::SURFACE_LOW)
        .inner_margin(Margin::same(10))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    egui::SidePanel::right("tessel_inspector")
        .default_width(304.0)
        .width_range(268.0..=480.0)
        .resizable(true)
        .frame(frame)
        .show(ctx, |ui| {
            if view_locked {
                Frame::NONE
                    .fill(tokens::SURFACE_HIGH)
                    .stroke(Stroke::new(1.0_f32, tokens::PRIMARY))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("View Renderer · Read-Only Lock")
                                .strong()
                                .size(11.0)
                                .color(tokens::PRIMARY),
                        );
                        ui.label(
                            RichText::new("Exit View Renderer (Esc) to edit scene properties.")
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                        );
                    });
                ui.add_space(6.0);
            }
            ui.horizontal(|ui| {
                for tab in crate::settings::InspectorTab::ALL {
                    let active = ui_vis.active_inspector_tab == tab;
                    if ui
                        .selectable_label(
                            active,
                            RichText::new(tab.label()).strong().size(11.5).color(if active {
                                tokens::PRIMARY
                            } else {
                                tokens::ON_SURFACE_VARIANT
                            }),
                        )
                        .clicked()
                    {
                        ui_vis.active_inspector_tab = tab;
                    }
                }
            });
            ui.separator();
            ui.add_space(4.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                let is_studio_workspace = super::active_tab_is_studio_workspace(ctx);
                ui.add_enabled_ui(!view_locked, |ui| match ui_vis.active_inspector_tab {
                    crate::settings::InspectorTab::Scene => {
                        if is_studio_workspace {
                            show_inspector_group(
                                ui,
                                "inspector_group_studio_assembly",
                                "Studio Assembly & Groups",
                                true,
                                |ui| {
                                    super::studio_panel::show_studio_assembly_inspector_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        } else if scene.active_mode == AppMode::LowPoly {
                            show_inspector_group(
                                ui,
                                "inspector_group_asset_poly_tier",
                                "Asset Poly Tier",
                                true,
                                |ui| {
                                    super::studio_panel::show_asset_poly_tier_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        if ui_vis.panel_outliner {
                            show_inspector_group(
                                ui,
                                "inspector_group_outliner",
                                "Scene Outliner",
                                true,
                                |ui| {
                                    show_outliner_section(ui, scene, history, outliner_rename);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        if !is_studio_workspace && scene.active_mode == AppMode::LowPoly {
                            show_inspector_group(
                                ui,
                                "inspector_group_array_scatter",
                                "Array & Scatter",
                                false,
                                |ui| {
                                    show_array_and_scatter_section(ui, scene, history);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        show_inspector_group(
                            ui,
                            "inspector_group_scene_budget",
                            "Scene Budget",
                            false,
                            |ui| {
                                show_scene_budget_section(ui, scene);
                            },
                        );
                    }
                    crate::settings::InspectorTab::Properties => {
                        if ui_vis.panel_transform_material
                            && (is_studio_workspace || scene.active_mode != AppMode::Pixel)
                        {
                            show_inspector_group(
                                ui,
                                "inspector_group_transform",
                                "Transform & Material",
                                true,
                                |ui| {
                                    show_transform_section(
                                        ui,
                                        scene,
                                        history,
                                        show_viewport_gizmo,
                                        gizmo_mode,
                                        free_view,
                                        render_preview,
                                        interaction_tool,
                                    );
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        if !is_studio_workspace && ui_vis.panel_palette {
                            show_inspector_group(
                                ui,
                                "inspector_group_palette",
                                "Palette",
                                true,
                                |ui| {
                                    show_palette_section(ui, scene, history);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                        }
                        if !is_studio_workspace && scene.active_mode == AppMode::Pixel {
                            show_inspector_group(
                                ui,
                                "inspector_group_pixel_layers",
                                "Pixel Layers",
                                true,
                                |ui| {
                                    show_pixel_layers_section(ui, scene, history);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            show_inspector_group(
                                ui,
                                "inspector_group_pixel_onion_skin",
                                "Onion Skin",
                                false,
                                |ui| {
                                    super::inspector_mesh_bake::show_pixel_onion_skin_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                        } else if !is_studio_workspace && scene.active_mode == AppMode::Character {
                            if let Some(io) = show_inspector_group(
                                ui,
                                "inspector_group_character_rig",
                                "Character Rig",
                                true,
                                |ui| show_character_rig_section(ui, scene, history),
                            ) {
                                rig_io = io;
                            }
                            if scene.character_rig.is_some() {
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                                show_inspector_group(
                                    ui,
                                    "inspector_group_s5_rigging_solvers",
                                    "Rigging & Solvers",
                                    false,
                                    |ui| {
                                        super::inspector_rig::show_rigging_and_solvers_section(
                                            ui, scene, history,
                                        );
                                    },
                                );
                            }
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            show_inspector_group(
                                ui,
                                "inspector_group_s5_cloth_secondary",
                                "Cloth & Secondary Motion",
                                false,
                                |ui| {
                                    super::inspector_rig::show_cloth_and_secondary_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                        } else if !is_studio_workspace && scene.active_mode == AppMode::LowPoly {
                            show_inspector_group(
                                ui,
                                "inspector_group_procedural_mesh",
                                "Procedural Mesh",
                                false,
                                |ui| {
                                    super::inspector_mesh_bake::show_procedural_mesh_section(
                                        ui, scene, history,
                                    );
                                },
                            );
                            if let Some(lp_id) = scene.active_lowpoly_node() {
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                                show_inspector_group(
                                    ui,
                                    "inspector_group_mesh_deformers",
                                    "Deformers & Pipeline",
                                    false,
                                    |ui| {
                                        super::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                                            ui, scene, history, lp_id,
                                        );
                                    },
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                                show_inspector_group(
                                    ui,
                                    "inspector_group_paint_bake",
                                    "Paint Layers & Bake Maps",
                                    false,
                                    |ui| {
                                        super::inspector_mesh_bake::show_paint_layers_and_bake_section(
                                            ui, scene, history, lp_id,
                                        );
                                    },
                                );
                            }
                        } else if !is_studio_workspace && scene.active_mode == AppMode::Voxel {
                            show_inspector_group(
                                ui,
                                "inspector_group_voxel_volume",
                                "Voxel Volume",
                                true,
                                |ui| {
                                    show_voxel_volume_section(ui, scene, history);
                                },
                            );
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            show_inspector_group(
                                ui,
                                "inspector_group_voxel_convert",
                                "Convert to Low-Poly",
                                false,
                                |ui| {
                                    show_voxel_convert_to_lowpoly_section(ui, scene, history);
                                },
                            );
                        }
                    }
                    crate::settings::InspectorTab::World => {
                        if scene.active_mode != AppMode::Pixel {
                            if scene.shading_mode == ViewportShadingMode::NprSumie {
                                show_inspector_group(
                                    ui,
                                    "inspector_group_sumie_style",
                                    "Sumi-e Style",
                                    true,
                                    |ui| {
                                        show_sumie_style_section(ui, scene, history);
                                    },
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                            if ui_vis.panel_camera {
                                show_inspector_group(
                                    ui,
                                    "inspector_group_camera",
                                    "Camera",
                                    false,
                                    |ui| {
                                        show_camera_section(ui, scene, history, cameras);
                                    },
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                            if ui_vis.panel_lighting {
                                show_inspector_group(
                                    ui,
                                    "inspector_group_lighting_atmosphere",
                                    "Lighting & Atmosphere",
                                    false,
                                    |ui| {
                                        show_lighting_and_atmosphere_section(ui, scene, history);
                                    },
                                );
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                        }
                        if ui_vis.panel_environment_grid {
                            show_inspector_group(
                                ui,
                                "inspector_group_environment_grid",
                                "Environment & Grid",
                                true,
                                |ui| {
                                    show_environment_and_grid_section(ui, scene, history);
                                },
                            );
                        }
                        if scene.active_mode != AppMode::Pixel {
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            show_inspector_group(
                                ui,
                                "inspector_group_reference_planes",
                                "Reference Planes",
                                false,
                                |ui| {
                                    show_reference_planes_section(
                                        ui,
                                        scene,
                                        history,
                                        allowed_export_dir,
                                    );
                                },
                            );
                        }
                    }
                    crate::settings::InspectorTab::Ai => {
                        if ui_vis.panel_direct_ai {
                            show_inspector_group(
                                ui,
                                "inspector_group_direct_ai",
                                "Direct AI",
                                true,
                                |ui| {
                                    show_direct_ai_section(
                                        ui,
                                        active_tab_id,
                                        scene,
                                        history,
                                        ai_state,
                                        allowed_export_dir,
                                        settings,
                                    );
                                },
                            );
                        }
                    }
                });
            });
        });
    rig_io
}
