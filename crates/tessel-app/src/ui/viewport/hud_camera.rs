use super::bounds::selected_node_geometry_bounds;
use super::*;
use crate::ui::icons::{self, ToolIcon};
use crate::ui::theme::tokens;
use egui::{CornerRadius, Frame, Margin, Stroke};
use tessel_core::voxel::ops as voxel_ops;
use tessel_core::{AppMode, Command, HistoryStack, SceneState, VoxelCoord, VoxelTool};
use tessel_render::{
    CameraPreset, OrbitCamera, PanAxisLock, PanBounds, PixelCamera2D, TransformGizmoMode,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn show_viewport_hud(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera_3d: &mut OrbitCamera,
    camera_3d_target: &mut Option<OrbitCamera>,
    showcase_camera: &OrbitCamera,
    camera_2d: &mut PixelCamera2D,
    interaction_tool: &mut ViewportInteractionTool,
    gizmo_mode: &mut TransformGizmoMode,
    show_viewport_gizmo: &mut bool,
    free_view: &mut bool,
    pan_view: &mut bool,
    walk_view: &mut bool,
    render_preview: &mut bool,
    gadget_visibility: &mut ViewportGadgetVisibility,
) {
    let view_locked = scene.is_view_renderer_locked();
    let is_pixel_2d = scene.active_mode == AppMode::Pixel && !view_locked;
    let hud_pos = rect.right_top() + egui::vec2(-10.0, 10.0);
    let max_hud_width = (rect.width() - 28.0).max(180.0);
    egui::Area::new(egui::Id::new("tessel_viewport_hud"))
        .anchor(
            egui::Align2::RIGHT_TOP,
            egui::vec2(hud_pos.x - ui.ctx().screen_rect().right(), hud_pos.y),
        )
        .show(ui.ctx(), |ui| {
            Frame::NONE
                .fill(tokens::SURFACE_LOW)
                .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.set_max_width(max_hud_width);
                    ui.horizontal_wrapped(|ui| {
                        if icons::hud_icon_button(ui, ToolIcon::ZoomOut, "Zoom Out", false) {
                            if is_pixel_2d {
                                camera_2d.zoom_step(0.8);
                            } else {
                                *camera_3d_target = None;
                                camera_3d.zoom_step(1.2);
                            }
                        }
                        if icons::hud_icon_button(
                            ui,
                            ToolIcon::ResetCamera,
                            "Focus Selected / Scene (F) — Shift+click or Shift+F to Reset",
                            false,
                        ) {
                            if is_pixel_2d {
                                camera_2d.fit_active_canvas([rect.width(), rect.height()], scene);
                            } else if ui.input(|i| i.modifiers.shift) {
                                *camera_3d_target = Some(OrbitCamera::new());
                            } else {
                                let mut goal = *camera_3d;
                                focus_camera_on_selection_or_scene(scene, &mut goal);
                                *camera_3d_target = Some(goal);
                            }
                        }
                        if icons::hud_icon_button(ui, ToolIcon::ZoomIn, "Zoom In", false) {
                            if is_pixel_2d {
                                camera_2d.zoom_step(1.25);
                            } else {
                                *camera_3d_target = None;
                                camera_3d.zoom_step(0.82);
                            }
                        }

                        if !view_locked {
                            ui.separator();
                            let bg_btn = ui.menu_button(
                                egui::RichText::new(ToolIcon::Picture.glyph())
                                    .size(15.0)
                                    .color(tokens::ON_SURFACE),
                                |ui| {
                                    ui.set_min_width(240.0);
                                    ui.label(
                                        egui::RichText::new("Viewport Background")
                                            .strong()
                                            .size(11.5)
                                            .color(tokens::ON_SURFACE),
                                    );
                                    ui.add_space(4.0);
                                    crate::ui::show_background_controls(
                                        ui,
                                        scene,
                                        history,
                                        "viewport_hud_bg_debounce",
                                    );
                                },
                            );
                            let bg_tip = if is_pixel_2d {
                                "Viewport Background (Solid / Gradient / Checkerboard)"
                            } else {
                                "Viewport Background (Solid / Gradient / Checkerboard / Sky)"
                            };
                            bg_btn.response.on_hover_text(bg_tip);
                        }

                        if !is_pixel_2d {
                            if !view_locked {
                                ui.separator();
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::Select,
                                    "Move Gizmo (W): drag X/Y/Z arrows or XY/XZ/YZ planes",
                                    !*free_view
                                        && is_transform_gizmo_enabled(
                                            scene,
                                            *interaction_tool,
                                            *free_view,
                                            *render_preview,
                                            *show_viewport_gizmo,
                                        )
                                        && *gizmo_mode == TransformGizmoMode::Move,
                                ) {
                                    activate_transform_gizmo(
                                        scene,
                                        show_viewport_gizmo,
                                        free_view,
                                        render_preview,
                                        interaction_tool,
                                    );
                                    *pan_view = false;
                                    *walk_view = false;
                                    *gizmo_mode = TransformGizmoMode::Move;
                                }
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::RotateButton,
                                    "Rotate Gizmo (E): drag floating disc (Free / X / Y / Z, Shift snap 15°)",
                                    !*free_view
                                        && is_transform_gizmo_enabled(
                                            scene,
                                            *interaction_tool,
                                            *free_view,
                                            *render_preview,
                                            *show_viewport_gizmo,
                                        )
                                        && *gizmo_mode == TransformGizmoMode::Rotate,
                                ) {
                                    activate_transform_gizmo(
                                        scene,
                                        show_viewport_gizmo,
                                        free_view,
                                        render_preview,
                                        interaction_tool,
                                    );
                                    *pan_view = false;
                                    *walk_view = false;
                                    *gizmo_mode = TransformGizmoMode::Rotate;
                                }
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::ScaleButton,
                                    "Scale Gizmo (R): drag X/Y/Z handles to resize object (Shift for uniform)",
                                    !*free_view
                                        && is_transform_gizmo_enabled(
                                            scene,
                                            *interaction_tool,
                                            *free_view,
                                            *render_preview,
                                            *show_viewport_gizmo,
                                        )
                                        && *gizmo_mode == TransformGizmoMode::Scale,
                                ) {
                                    activate_transform_gizmo(
                                        scene,
                                        show_viewport_gizmo,
                                        free_view,
                                        render_preview,
                                        interaction_tool,
                                    );
                                    *pan_view = false;
                                    *walk_view = false;
                                    *gizmo_mode = TransformGizmoMode::Scale;
                                }
                                if let ViewportInteractionTool::PlacePrimitive(kind) =
                                    *interaction_tool
                                {
                                    if ui
                                        .button(
                                            egui::RichText::new(format!(
                                                "Placing {} (Esc)",
                                                kind.label()
                                            ))
                                            .size(10.5)
                                            .color(tokens::PRIMARY),
                                        )
                                        .on_hover_text(
                                            "Click viewport to place (Shift+click to repeat, Esc to cancel)",
                                        )
                                        .clicked()
                                    {
                                        *interaction_tool = ViewportInteractionTool::Select;
                                    }
                                }
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::Walk,
                                    "Camera Walk Mode: WASD / Arrow keys to walk, Shift to sprint, Drag to look, Esc to exit",
                                    *walk_view,
                                ) {
                                    *walk_view = !*walk_view;
                                    if *walk_view {
                                        *free_view = true;
                                        *pan_view = false;
                                        *interaction_tool = ViewportInteractionTool::Select;
                                        scene.lowpoly_paint_mode = false;
                                        scene.sculpt_mode = false;
                                        scene.weight_paint_mode = false;
                                    } else {
                                        *free_view = false;
                                    }
                                }
                                if icons::hud_icon_button(
                                    ui,
                                    ToolIcon::Preview,
                                    "Render Preview: hide grid, wireframe, gizmo, and compass (Sun gadget stays toggleable)",
                                    *render_preview,
                                ) {
                                    *render_preview = !*render_preview;
                                }
                            } else {
                                ui.separator();
                            }
                            let views_btn = ui.menu_button(
                                egui::RichText::new(ToolIcon::SceneCamera.glyph())
                                    .size(15.0)
                                    .color(tokens::ON_SURFACE),
                                |ui| {
                                    ui.set_min_width(175.0);
                                    for (icon, label, preset) in [
                                        (ToolIcon::ViewIso, "Iso View", CameraPreset::Iso),
                                        (ToolIcon::ViewFront, "Front View", CameraPreset::Front),
                                        (ToolIcon::ViewRight, "Right View", CameraPreset::Right),
                                        (ToolIcon::ViewTop, "Top View", CameraPreset::Top),
                                    ] {
                                        if ui
                                            .button(format!("{} {label}", icon.glyph()))
                                            .clicked()
                                        {
                                            let mut goal = camera_3d_target.unwrap_or(*camera_3d);
                                            goal.set_preset(preset);
                                            *camera_3d_target = Some(goal);
                                            ui.close_menu();
                                        }
                                    }
                                    if ui
                                        .button(format!(
                                            "{} Snap to Scene Camera",
                                            ToolIcon::SceneCamera.glyph()
                                        ))
                                        .clicked()
                                    {
                                        *camera_3d_target = Some(*showcase_camera);
                                        ui.close_menu();
                                    }
                                    if !view_locked {
                                        ui.separator();
                                        ui.checkbox(
                                            &mut gadget_visibility.camera,
                                            format!(
                                                "{} Camera Gizmo",
                                                ToolIcon::CameraGizmo.glyph()
                                            ),
                                        );
                                        ui.checkbox(
                                            &mut gadget_visibility.sun,
                                            format!("{} Sun Gizmo", ToolIcon::Sun.glyph()),
                                        );
                                    }
                                },
                            );
                            views_btn.response.on_hover_text("Camera Views & Gizmos");
                        }
                    });
                });
        });
}

pub(super) fn compute_hover_voxel(
    rect: egui::Rect,
    response: &egui::Response,
    scene: &SceneState,
    camera: &OrbitCamera,
) -> Option<VoxelCoord> {
    let pointer = response.hover_pos()?;
    let node_id = scene.active_voxel_node()?;
    let volume = scene.voxel_volumes.get(&node_id)?;
    let uv = [
        (pointer.x - rect.min.x) / rect.width().max(1.0),
        (pointer.y - rect.min.y) / rect.height().max(1.0),
    ];
    let aspect = rect.width() / rect.height().max(1.0);
    let (ray_origin, ray_dir) = camera.screen_ray(uv, aspect);
    let (_, local_origin, local_dir) =
        world_ray_to_local(scene.node_world_matrix(node_id), ray_origin, ray_dir)?;
    let hit = voxel_ops::raycast_voxels(volume, local_origin, local_dir, scene.unit_scale, 256);
    match scene.voxel_tool {
        VoxelTool::Place | VoxelTool::BoxFill | VoxelTool::EllipsoidFill => {
            hit.map(|h| h.adjacent())
        }
        VoxelTool::Erase | VoxelTool::Paint | VoxelTool::Eyedropper => hit.map(|h| h.voxel),
    }
}

/// Frames the currently selected node (or full visible scene bounds) by moving `camera.target`
/// and fitting `camera.distance`. Falls back to `OrbitCamera::reset()` on an empty scene and
/// returns `true` when finite bounds were framed (`false` on empty fallback).
pub fn focus_camera_on_selection_or_scene(scene: &SceneState, camera: &mut OrbitCamera) -> bool {
    let bounds = scene
        .selected_node
        .and_then(|id| selected_node_geometry_bounds(scene, id, 0))
        .or_else(|| scene_world_bounds(scene));
    let Some((wmin, wmax)) = bounds.filter(|(a, b)| a.is_finite() && b.is_finite()) else {
        camera.reset();
        return false;
    };
    let center = (wmin + wmax) * 0.5;
    let radius = ((wmax - wmin) * 0.5).length().max(0.25);
    let safe_fov = if camera.fov_y_radians.is_finite() {
        camera.fov_y_radians
    } else {
        OrbitCamera::DEFAULT_FOV_Y_RADIANS
    };
    let half_fov = (safe_fov * 0.5).clamp(0.1, 1.4);
    let fit_dist = (radius / half_fov.sin()) * 1.35;
    if center.is_finite() && fit_dist.is_finite() {
        camera.target = center;
        camera.set_distance(fit_dist.max(0.5));
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_3d_viewport_input(
    ui: &egui::Ui,
    response: &egui::Response,
    camera: &mut OrbitCamera,
    camera_target: &mut Option<OrbitCamera>,
    viewport_height_px: f32,
    pan_bounds: PanBounds,
    pan_axis_lock: PanAxisLock,
    allow_primary_orbit: bool,
    primary_pan_default: bool,
    allow_scroll_zoom: bool,
) {
    let middle_drag = response.dragged_by(egui::PointerButton::Middle);
    let primary_drag = response.dragged_by(egui::PointerButton::Primary)
        && (allow_primary_orbit || ui.input(|i| i.modifiers.alt));
    if response.dragged_by(egui::PointerButton::Secondary) || middle_drag || primary_drag {
        *camera_target = None;
        let delta = response.drag_delta();
        let shift = ui.input(|i| i.modifiers.shift);
        let use_pan =
            (primary_drag && allow_primary_orbit && primary_pan_default) || shift || middle_drag;
        if use_pan {
            camera.pan_bounded(
                delta.x,
                delta.y,
                viewport_height_px,
                pan_bounds,
                pan_axis_lock,
            );
        } else {
            camera.orbit(delta.x, delta.y);
        }
    }

    if allow_scroll_zoom && response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            *camera_target = None;
            camera.zoom(scroll);
        }
    }
}

/// Explicit navigation mode selected from the bottom-right Camera Helper Dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraHelperMode {
    FreePan,
    HorizontalPan,
    VerticalPan,
    Orbit,
}

/// Applies one of the 4 bottom-right Camera Helper Dock modes, clearing conflicting authoring modes.
pub fn apply_camera_helper_mode(
    scene: &mut SceneState,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    pan_view: &mut bool,
    pan_axis_lock: &mut PanAxisLock,
    walk_view: &mut bool,
    mode: CameraHelperMode,
) {
    *free_view = true;
    *walk_view = false;
    *interaction_tool = ViewportInteractionTool::Select;
    scene.lowpoly_paint_mode = false;
    scene.sculpt_mode = false;
    scene.weight_paint_mode = false;
    match mode {
        CameraHelperMode::FreePan => {
            *pan_view = true;
            *pan_axis_lock = PanAxisLock::Free;
        }
        CameraHelperMode::HorizontalPan => {
            *pan_view = true;
            *pan_axis_lock = PanAxisLock::Horizontal;
        }
        CameraHelperMode::VerticalPan => {
            *pan_view = true;
            *pan_axis_lock = PanAxisLock::Vertical;
        }
        CameraHelperMode::Orbit => {
            *pan_view = false;
        }
    }
}

/// Renders the bottom-right floating Camera Helper Dock:
/// `[Hand (Bounded Free Pan), Horizontal-Arrow (XZ Pan), Vertical-Arrow (Y Pan), Rotate (Orbit)]`.
/// - Clicking an active mode toggles back to `Select` so users are never trapped in `free_view` (`UX1`).
/// - Displays an amber corner indicator + `BOUND` pill whenever `camera_3d.target` reaches [`PanBounds`] (`au-009`).
/// - Displays a compact `[Cam: Pos | Target | ×]` switcher when `showcase_camera` is selected (`UX1`).
///
/// Automatically shifts upward when the Rotate Axis & Ruler HUD is visible so they never overlap.
#[allow(clippy::too_many_arguments)]
pub(super) fn show_camera_helper_dock(
    ui: &egui::Ui,
    rect: egui::Rect,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera_3d: &OrbitCamera,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    pan_view: &mut bool,
    pan_axis_lock: &mut PanAxisLock,
    walk_view: &mut bool,
    render_preview: bool,
    rotate_hud_visible: bool,
    at_pan_bounds: bool,
    selected_showcase_camera: &mut Option<ShowcaseCameraHandle>,
) {
    if rect.width() < 240.0 || rect.height() < 100.0 {
        return;
    }
    let screen = ui.ctx().screen_rect();
    let y_offset = if rotate_hud_visible { -96.0 } else { -12.0 };
    let target = rect.right_bottom() + egui::vec2(-12.0, y_offset);

    let free_pan_active =
        *free_view && *pan_view && !*walk_view && *pan_axis_lock == PanAxisLock::Free;
    let horiz_pan_active =
        *free_view && *pan_view && !*walk_view && *pan_axis_lock == PanAxisLock::Horizontal;
    let vert_pan_active =
        *free_view && *pan_view && !*walk_view && *pan_axis_lock == PanAxisLock::Vertical;
    let orbit_active = *free_view && !*pan_view && !*walk_view;
    let bound_amber = egui::Color32::from_rgb(245, 178, 66);

    egui::Area::new(egui::Id::new("tessel_camera_helper_dock"))
        .anchor(
            egui::Align2::RIGHT_BOTTOM,
            egui::vec2(target.x - screen.right(), target.y - screen.bottom()),
        )
        .show(ui.ctx(), |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;

                if let Some(active_handle) = *selected_showcase_camera {
                    Frame::NONE
                        .fill(egui::Color32::from_rgba_unmultiplied(0x16, 0x22, 0x2C, 232))
                        .stroke(Stroke::new(1.0_f32, egui::Color32::from_rgb(92, 196, 255)))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(
                                    egui::RichText::new("CAM")
                                        .strong()
                                        .monospace()
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(92, 196, 255)),
                                );
                                if ui
                                    .selectable_label(
                                        active_handle == ShowcaseCameraHandle::Position,
                                        "Rig",
                                    )
                                    .on_hover_text(
                                        "Move Camera Position + Target together using 3D Move Gizmo",
                                    )
                                    .clicked()
                                {
                                    *selected_showcase_camera = Some(ShowcaseCameraHandle::Position);
                                }
                                if ui
                                    .selectable_label(
                                        active_handle == ShowcaseCameraHandle::Target,
                                        "Target",
                                    )
                                    .on_hover_text(
                                        "Move Camera Look-At Target pivot directly using 3D Move Gizmo",
                                    )
                                    .clicked()
                                {
                                    *selected_showcase_camera = Some(ShowcaseCameraHandle::Target);
                                }
                                if ui
                                    .small_button("×")
                                    .on_hover_text("Deselect Showcase Camera (Esc)")
                                    .clicked()
                                {
                                    *selected_showcase_camera = None;
                                }
                            });
                        });
                } else if !render_preview {
                    if let Some(decal_id) = scene.selected_node {
                        if tessel_core::is_decal_node_effectively_visible(scene, decal_id) {
                            if let Some(decal_snapshot) = scene.decals.get(&decal_id).cloned() {
                                Frame::NONE
                                    .fill(egui::Color32::from_rgba_unmultiplied(
                                        0x18, 0x24, 0x24, 232,
                                    ))
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        egui::Color32::from_rgb(89, 217, 184),
                                    ))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(6, 3))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 3.0;
                                            ui.label(
                                                egui::RichText::new("DECAL")
                                                    .strong()
                                                    .monospace()
                                                    .size(10.0)
                                                    .color(egui::Color32::from_rgb(89, 217, 184)),
                                            );
                                            let presets: [(&str, glam::Vec3); 6] = [
                                                ("+Y", glam::Vec3::Y),
                                                ("-Y", glam::Vec3::NEG_Y),
                                                ("+X", glam::Vec3::X),
                                                ("-X", glam::Vec3::NEG_X),
                                                ("+Z", glam::Vec3::Z),
                                                ("-Z", glam::Vec3::NEG_Z),
                                            ];
                                            for (lbl, nrm) in presets {
                                                if ui
                                                    .small_button(lbl)
                                                    .on_hover_text(format!(
                                                        "Align decal outward normal (+Z) to {lbl}"
                                                    ))
                                                    .clicked()
                                                {
                                                    if let (Some(node), Ok(rot)) = (
                                                        scene.nodes.get(&decal_id),
                                                        tessel_core::quat_from_decal_normal(nrm),
                                                    ) {
                                                        let mut tx = node.transform;
                                                        tx.rotation = rot;
                                                        crate::ui::exec_history(
                                                            ui.ctx(),
                                                            history,
                                                            scene,
                                                            Command::SetNodeTransform {
                                                                node_id: decal_id,
                                                                transform: tx,
                                                            },
                                                        );
                                                    }
                                                }
                                            }
                                            if ui
                                                .small_button("View")
                                                .on_hover_text(
                                                    "Align decal outward normal (+Z) toward current camera",
                                                )
                                                .clicked()
                                            {
                                                let cam_nrm = (camera_3d.position()
                                                    - camera_3d.target)
                                                    .normalize_or_zero();
                                                if let (Some(node), Ok(rot)) = (
                                                    scene.nodes.get(&decal_id),
                                                    tessel_core::quat_from_decal_normal(cam_nrm),
                                                ) {
                                                    let mut tx = node.transform;
                                                    tx.rotation = rot;
                                                    crate::ui::exec_history(
                                                        ui.ctx(),
                                                        history,
                                                        scene,
                                                        Command::SetNodeTransform {
                                                            node_id: decal_id,
                                                            transform: tx,
                                                        },
                                                    );
                                                }
                                            }
                                            ui.separator();
                                            let mut ext = decal_snapshot.box_extents;
                                            let mut ext_changed = false;
                                            for (idx, lbl, rng) in [
                                                (0usize, "W", 0.05..=50.0_f32),
                                                (1usize, "H", 0.05..=50.0_f32),
                                                (2usize, "D", 0.02..=25.0_f32),
                                            ] {
                                                ui.label(
                                                    egui::RichText::new(lbl)
                                                        .monospace()
                                                        .size(10.0)
                                                        .color(tokens::ON_SURFACE_VARIANT),
                                                );
                                                if ui
                                                    .add(
                                                        egui::DragValue::new(&mut ext[idx])
                                                            .speed(0.02)
                                                            .range(rng)
                                                            .fixed_decimals(2),
                                                    )
                                                    .changed()
                                                {
                                                    ext_changed = true;
                                                }
                                            }
                                            if ext_changed {
                                                let mut updated = decal_snapshot;
                                                updated.box_extents = ext;
                                                crate::ui::exec_history(
                                                    ui.ctx(),
                                                    history,
                                                    scene,
                                                    Command::UpdateDecalNode {
                                                        node_id: decal_id,
                                                        decal: updated,
                                                    },
                                                );
                                            }
                                        });
                                    });
                            }
                        }
                    }
                }

                let dock_stroke = if at_pan_bounds {
                    Stroke::new(1.4_f32, bound_amber)
                } else {
                    Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT)
                };
                let dock_resp = Frame::NONE
                    .fill(egui::Color32::from_rgba_unmultiplied(0x19, 0x1C, 0x22, 225))
                    .stroke(dock_stroke)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(5, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::Hand,
                                "Bounded Free Pan (toggle): drag LMB within scene bounds, H/V locks axis",
                                free_pan_active,
                            ) {
                                if free_pan_active {
                                    *free_view = false;
                                    *pan_view = false;
                                    *pan_axis_lock = PanAxisLock::Free;
                                } else {
                                    apply_camera_helper_mode(
                                        scene,
                                        interaction_tool,
                                        free_view,
                                        pan_view,
                                        pan_axis_lock,
                                        walk_view,
                                        CameraHelperMode::FreePan,
                                    );
                                }
                            }
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::PanHorizontal,
                                "Horizontal XZ Pan (H): drag LMB across floor plane (Y locked)",
                                horiz_pan_active,
                            ) {
                                if horiz_pan_active {
                                    *free_view = false;
                                    *pan_view = false;
                                    *pan_axis_lock = PanAxisLock::Free;
                                } else {
                                    apply_camera_helper_mode(
                                        scene,
                                        interaction_tool,
                                        free_view,
                                        pan_view,
                                        pan_axis_lock,
                                        walk_view,
                                        CameraHelperMode::HorizontalPan,
                                    );
                                }
                            }
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::PanVertical,
                                "Vertical Y Pan (V): drag LMB up/down between floors (XZ locked)",
                                vert_pan_active,
                            ) {
                                if vert_pan_active {
                                    *free_view = false;
                                    *pan_view = false;
                                    *pan_axis_lock = PanAxisLock::Free;
                                } else {
                                    apply_camera_helper_mode(
                                        scene,
                                        interaction_tool,
                                        free_view,
                                        pan_view,
                                        pan_axis_lock,
                                        walk_view,
                                        CameraHelperMode::VerticalPan,
                                    );
                                }
                            }
                            if icons::hud_icon_button(
                                ui,
                                ToolIcon::Orbit,
                                "Camera Orbit (toggle): drag LMB to orbit (RMB always orbits)",
                                orbit_active,
                            ) {
                                if orbit_active {
                                    *free_view = false;
                                    *pan_view = false;
                                    *walk_view = false;
                                } else {
                                    apply_camera_helper_mode(
                                        scene,
                                        interaction_tool,
                                        free_view,
                                        pan_view,
                                        pan_axis_lock,
                                        walk_view,
                                        CameraHelperMode::Orbit,
                                    );
                                }
                            }
                            if at_pan_bounds {
                                ui.label(
                                    egui::RichText::new("BOUND")
                                        .strong()
                                        .monospace()
                                        .size(9.5)
                                        .color(bound_amber),
                                )
                                .on_hover_text(
                                    "Camera target reached PanBounds limit (press F to focus or Shift+F to reset)",
                                );
                            }
                        });
                    });
                if at_pan_bounds {
                    let corner = dock_resp.response.rect.right_top() + egui::vec2(-3.0, 3.0);
                    ui.painter().circle_filled(corner, 3.5, bound_amber);
                }
            });
        });
}
