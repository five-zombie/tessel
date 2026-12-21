use std::sync::{Arc, Mutex};

use egui::{Frame, Margin, RichText, Stroke};
use tessel_core::{AppMode, Command, HistoryStack, NodeId, SceneState};

use super::theme::tokens;
use super::viewport::ViewportInteractionTool;
use super::AsyncJobSlot;

mod actions;
mod character;
mod lowpoly;
mod pixel_voxel;

#[cfg(test)]
mod tests;

pub(super) type TextureLoadResult = Option<(
    u64,
    NodeId,
    String,
    bool,
    Result<tessel_core::MeshTexture, String>,
)>;

pub fn active_poly_tier(scene: &SceneState) -> tessel_core::GroupTypeFile {
    scene
        .active_lowpoly_node()
        .and_then(|node_id| scene.render_ref_for_node(node_id))
        .map(|entry| entry.type_file)
        .unwrap_or_else(|| scene.single_asset_type_file())
}

fn active_poly_allows_dense(scene: &SceneState) -> bool {
    let tier = active_poly_tier(scene);
    !tier.is_poly() || tier.allows_dense_sculpt_or_smooth_subdivide()
}

fn get_decimate_ratio(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp::<f32>(egui::Id::new("toolbar_decimate_ratio")))
        .unwrap_or(0.5)
        .clamp(0.1, 0.95)
}

fn set_decimate_ratio(ctx: &egui::Context, ratio: f32) {
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new("toolbar_decimate_ratio"),
            ratio.clamp(0.1, 0.95),
        );
    });
}

/// Per-session overrides for placing curved Poly primitives from the toolbar (`au-057` / `TE3`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrimitiveToolbarOptions {
    /// Radial segment override (`0` = tier default, otherwise `3..=128`).
    pub segments: u32,
    /// Auto-smooth dihedral angle threshold in degrees (`0.0` = tier default, `> 0.0` enables auto-smooth on eligible tiers).
    pub auto_smooth_angle_deg: f32,
}

impl Default for PrimitiveToolbarOptions {
    fn default() -> Self {
        Self {
            segments: 0,
            auto_smooth_angle_deg: 0.0,
        }
    }
}

pub fn get_primitive_toolbar_options(ctx: &egui::Context) -> PrimitiveToolbarOptions {
    ctx.data(|d| d.get_temp::<PrimitiveToolbarOptions>(egui::Id::new("toolbar_primitive_options")))
        .unwrap_or_default()
}

pub fn set_primitive_toolbar_options(ctx: &egui::Context, mut opts: PrimitiveToolbarOptions) {
    if opts.segments > 0 {
        opts.segments = opts.segments.clamp(
            tessel_core::mesh::ops::MIN_PRIMITIVE_SEGMENTS,
            tessel_core::mesh::ops::MAX_PRIMITIVE_SEGMENTS,
        );
    }
    opts.auto_smooth_angle_deg = if opts.auto_smooth_angle_deg.is_finite() {
        opts.auto_smooth_angle_deg.clamp(0.0, 180.0)
    } else {
        0.0
    };
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("toolbar_primitive_options"), opts);
    });
}

pub fn build_toolbar_primitive_mesh(
    ctx: &egui::Context,
    scene: &SceneState,
    kind: tessel_core::PrimitiveKind,
    size: f32,
) -> tessel_core::LowPolyMesh {
    let opts = get_primitive_toolbar_options(ctx);
    let tier = active_poly_tier(scene);
    let allows_smooth = !tier.is_poly() || tier.allows_dense_sculpt_or_smooth_subdivide();
    let segments = (opts.segments >= tessel_core::mesh::ops::MIN_PRIMITIVE_SEGMENTS).then_some(
        opts.segments.clamp(
            tessel_core::mesh::ops::MIN_PRIMITIVE_SEGMENTS,
            tessel_core::mesh::ops::MAX_PRIMITIVE_SEGMENTS,
        ),
    );
    let (smooth_shading, auto_smooth_angle_deg) =
        if allows_smooth && opts.auto_smooth_angle_deg > 0.0 {
            (
                Some(true),
                Some(Some(opts.auto_smooth_angle_deg.clamp(0.0, 180.0))),
            )
        } else {
            (None, None)
        };
    tessel_core::mesh::ops::create_primitive_with_options(
        kind,
        size,
        scene.active_color,
        tier,
        tessel_core::mesh::ops::PrimitiveOptions {
            segments,
            rings: None,
            smooth_shading,
            auto_smooth_angle_deg,
        },
    )
}

fn poll_texture_load_job(ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack) {
    let slot_id = egui::Id::new("toolbar_texture_load_slot");
    let Some(slot) =
        ctx.data(|d| d.get_temp::<Arc<Mutex<AsyncJobSlot<TextureLoadResult>>>>(slot_id))
    else {
        return;
    };
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    let polled = guard.poll();
    let busy = guard.is_busy();
    drop(guard);
    if busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    match polled {
        Ok(Some(Some((orig_scene_uid, node_id, node_name, normal, res)))) => {
            let same_node = scene.scene_uid() == orig_scene_uid
                && scene
                    .nodes
                    .get(&node_id)
                    .is_some_and(|n| n.name == node_name)
                && scene.lowpoly_meshes.contains_key(&node_id);
            if !same_node {
                super::push_ui_error(
                    ctx,
                    "Target mesh no longer exists in the current scene; texture load skipped.",
                );
                return;
            }
            match res {
                Ok(tex) => {
                    super::exec_history(
                        ctx,
                        history,
                        scene,
                        if normal {
                            Command::SetMeshNormalMap {
                                node_id,
                                normal_map: Some(tex),
                            }
                        } else {
                            Command::SetMeshTexture {
                                node_id,
                                texture: Some(tex),
                            }
                        },
                    );
                }
                Err(err) => {
                    super::push_ui_error(ctx, format!("Load custom texture failed: {err}"));
                }
            }
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => super::push_ui_error(ctx, err),
    }
}

pub fn show_toolbar(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    compact: &mut bool,
) -> super::RigIoRequests {
    let view_locked = scene.is_view_renderer_locked();
    if !view_locked {
        poll_texture_load_job(ctx, scene, history);
        super::inspector_mesh_bake::poll_async_bake_job(ctx, scene, history);
    }
    let mut rig_io = super::RigIoRequests::default();
    let frame = Frame::NONE
        .fill(tokens::SURFACE_LOW)
        .inner_margin(Margin::symmetric(6, 10))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    let panel_id = if *compact {
        "tessel_toolbar_slim"
    } else {
        "tessel_toolbar"
    };
    let default_w = if *compact { 54.0 } else { 116.0 };
    egui::SidePanel::left(panel_id)
        .default_width(default_w)
        .width_range(48.0..=220.0)
        .resizable(true)
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if !*compact {
                    ui.label(
                        RichText::new("TOOLS")
                            .strong()
                            .size(9.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let toggle_label = if *compact { "»" } else { "«" };
                    let toggle_tip = if *compact {
                        "Expand Left Toolbar"
                    } else {
                        "Collapse to Slim Icon Rail"
                    };
                    if ui
                        .small_button(toggle_label)
                        .on_hover_text(toggle_tip)
                        .clicked()
                    {
                        *compact = !*compact;
                    }
                });
            });
            ui.separator();
            if view_locked {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(if *compact { "LOCK" } else { "READ-ONLY" })
                            .strong()
                            .monospace()
                            .size(9.0)
                            .color(tokens::PRIMARY),
                    );
                });
                ui.separator();
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_enabled_ui(!view_locked, |ui| {
                    ui.vertical_centered(|ui| match scene.active_mode {
                        AppMode::Pixel => {
                            pixel_voxel::show_pixel_toolbar(
                                ui,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        AppMode::Voxel => {
                            pixel_voxel::show_voxel_toolbar(
                                ui,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        AppMode::LowPoly => {
                            lowpoly::show_lowpoly_toolbar(
                                ui,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        AppMode::Character => {
                            rig_io = character::show_character_toolbar(
                                ui,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                    });
                });
            });
        });
    rig_io
}
