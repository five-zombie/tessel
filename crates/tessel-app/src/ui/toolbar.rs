use std::sync::{Arc, Mutex};

use egui::{Frame, Margin, RichText, Stroke};
use tessel_core::{AppMode, Command, FaceId, HistoryStack, NodeId, SceneState};

use super::icons::{self, IconItem, ToolbarAction};
use super::theme::tokens;
use super::viewport::{PolyInteractiveTool, ViewportInteractionTool};
use super::AsyncJobSlot;

type TextureLoadResult = Option<(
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
                        let items: Vec<IconItem> = tessel_core::PixelTool::ALL
                            .iter()
                            .map(|tool| {
                                let (icon, tip) = icons::pixel_tool_icon(*tool);
                                IconItem {
                                    icon,
                                    tip,
                                    active: scene.pixel_tool == *tool,
                                    action: ToolbarAction::PixelTool(*tool),
                                }
                            })
                            .collect();
                        if let Some(action) = icons::icon_group(ui, "pixel_tools", "TOOLS", &items)
                        {
                            fire_toolbar_action(
                                ui.ctx(),
                                action,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        match scene.pixel_tool {
                            tessel_core::PixelTool::Pencil | tessel_core::PixelTool::Eraser => {
                                let mut brush_sz = scene.pixel_brush_size;
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut brush_sz)
                                            .range(1..=tessel_core::MAX_PIXEL_BRUSH_SIZE)
                                            .prefix("Sz "),
                                    )
                                    .on_hover_text("Brush size in pixels (1..=16, shortcuts [ / ])")
                                    .changed()
                                {
                                    scene.set_pixel_brush_size(brush_sz);
                                }
                            }
                            tessel_core::PixelTool::Rect | tessel_core::PixelTool::Circle => {
                                ui.checkbox(&mut scene.pixel_shape_filled, "Filled")
                                    .on_hover_text(
                                        "Fill shape interior instead of drawing a 1px outline",
                                    );
                            }
                            tessel_core::PixelTool::Fill => {
                                ui.checkbox(&mut scene.pixel_fill_global, "Global")
                                    .on_hover_text(
                                        "Replace matching color across the entire layer (non-contiguous)",
                                    );
                            }
                            _ => {}
                        }
                        if scene.pixel_tool == tessel_core::PixelTool::Select
                            || scene.pixel_selection.is_some()
                        {
                            ui.separator();
                            ui.label(
                                RichText::new("SELECT")
                                    .size(9.5)
                                    .color(tokens::ON_SURFACE_VARIANT),
                            );
                            if let Some(sel) = scene.pixel_selection {
                                ui.label(
                                    RichText::new(format!("{}×{}", sel.width, sel.height))
                                        .monospace()
                                        .size(9.5)
                                        .color(tokens::PRIMARY),
                                );
                            }
                            let active_target = scene.active_pixel_node().and_then(|nid| {
                                scene.pixel_canvases.get(&nid).and_then(|c| {
                                    c.current_frame().and_then(|f| {
                                        f.active_layer_id()
                                            .map(|lid| (nid, tessel_core::FrameIndex(c.active_frame), lid))
                                    })
                                })
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if ui
                                    .add_enabled(
                                        scene.pixel_selection.is_some() && active_target.is_some(),
                                        egui::Button::new("Copy").small(),
                                    )
                                    .on_hover_text("Copy selection to clipboard (Ctrl/Cmd+C)")
                                    .clicked()
                                {
                                    if let (Some(sel), Some((nid, frame, lid))) =
                                        (scene.pixel_selection, active_target)
                                    {
                                        if let Some(clip) = scene
                                            .pixel_canvases
                                            .get(&nid)
                                            .and_then(|c| c.frame(frame))
                                            .and_then(|f| f.layer(lid))
                                            .and_then(|l| tessel_core::pixel::ops::copy_pixel_rect(l, sel))
                                        {
                                            scene.pixel_clipboard = Some(clip);
                                        }
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        scene.pixel_clipboard.is_some() && active_target.is_some(),
                                        egui::Button::new("Paste").small(),
                                    )
                                    .on_hover_text("Paste clipboard at selection origin (Ctrl/Cmd+V)")
                                    .clicked()
                                {
                                    if let (Some(clip), Some((nid, frame, lid))) =
                                        (scene.pixel_clipboard.clone(), active_target)
                                    {
                                        let dest = scene
                                            .pixel_selection
                                            .map(|r| tessel_core::PixelCoord::new(r.x, r.y))
                                            .unwrap_or(tessel_core::PixelCoord::new(0, 0));
                                        if super::exec_history_ok(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::PastePixelClipboard {
                                                node_id: nid,
                                                frame,
                                                layer_id: lid,
                                                dest,
                                                width: clip.width,
                                                height: clip.height,
                                                pixels: clip.pixels,
                                            },
                                        ) {
                                            if let Some(c) = scene.pixel_canvases.get(&nid) {
                                                scene.set_pixel_selection(
                                                    tessel_core::PixelRect::new(
                                                        dest.x,
                                                        dest.y,
                                                        clip.width,
                                                        clip.height,
                                                    )
                                                    .clamp_to(c.width, c.height),
                                                );
                                            }
                                        }
                                    }
                                }
                            });
                            if let (Some(sel), Some((nid, frame, lid))) =
                                (scene.pixel_selection, active_target)
                            {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    if ui
                                        .small_button("Flip H")
                                        .on_hover_text("Flip selected area horizontally")
                                        .clicked()
                                    {
                                        super::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::FlipPixelRect {
                                                node_id: nid,
                                                frame,
                                                layer_id: lid,
                                                rect: sel,
                                                axis: tessel_core::PixelFlipAxis::Horizontal,
                                            },
                                        );
                                    }
                                    if ui
                                        .small_button("Flip V")
                                        .on_hover_text("Flip selected area vertically")
                                        .clicked()
                                    {
                                        super::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::FlipPixelRect {
                                                node_id: nid,
                                                frame,
                                                layer_id: lid,
                                                rect: sel,
                                                axis: tessel_core::PixelFlipAxis::Vertical,
                                            },
                                        );
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    if ui
                                        .small_button("Del")
                                        .on_hover_text("Clear pixels inside selection (Delete)")
                                        .clicked()
                                    {
                                        super::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::ClearPixelRect {
                                                node_id: nid,
                                                frame,
                                                layer_id: lid,
                                                rect: sel,
                                            },
                                        );
                                    }
                                    if ui
                                        .small_button("Clr")
                                        .on_hover_text("Deselect marquee (Esc)")
                                        .clicked()
                                    {
                                        scene.set_pixel_selection(None);
                                    }
                                });
                            }
                        }
                        ui.separator();
                        let sym = [
                            IconItem {
                                icon: icons::ToolIcon::AxisX,
                                tip: "Mirror X",
                                active: scene.pixel_symmetry.x,
                                action: ToolbarAction::TogglePixelSymX,
                            },
                            IconItem {
                                icon: icons::ToolIcon::AxisY,
                                tip: "Mirror Y",
                                active: scene.pixel_symmetry.y,
                                action: ToolbarAction::TogglePixelSymY,
                            },
                        ];
                        if let Some(action) = icons::icon_group(ui, "pixel_sym", "SYM", &sym) {
                            fire_toolbar_action(
                                ui.ctx(),
                                action,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        ui.separator();
                        if scene.active_pixel_node().is_some() {
                            let mut depth = super::get_pixel_to_voxel_depth(ui.ctx());
                            if ui
                                .add(
                                    egui::DragValue::new(&mut depth)
                                        .range(1..=32)
                                        .prefix("D "),
                                )
                                .on_hover_text("Voxel extrusion depth in voxels (1..=32)")
                                .changed()
                            {
                                super::set_pixel_to_voxel_depth(ui.ctx(), depth);
                            }
                            let convert = [IconItem {
                                icon: icons::ToolIcon::ToVoxel,
                                tip: "To Voxel (using configured depth)",
                                active: false,
                                action: ToolbarAction::ConvertToVoxel,
                            }];
                            if let Some(action) =
                                icons::icon_group(ui, "pixel_convert", "CONVERT", &convert)
                            {
                                fire_toolbar_action(
                                    ui.ctx(),
                                    action,
                                    scene,
                                    history,
                                    interaction_tool,
                                    free_view,
                                );
                            }
                        }
                    }
                    AppMode::Voxel => {
                        let select_group = [IconItem {
                            icon: icons::ToolIcon::Select,
                            tip: "Select / Transform Object (no voxel edit)",
                            active: !*free_view && *interaction_tool == ViewportInteractionTool::Select,
                            action: ToolbarAction::SelectObject,
                        }];
                        if let Some(action) =
                            icons::icon_group(ui, "voxel_select", "OBJECT", &select_group)
                        {
                            fire_toolbar_action(
                                ui.ctx(),
                                action,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        ui.separator();
                        let items: Vec<IconItem> = tessel_core::VoxelTool::ALL
                            .iter()
                            .map(|tool| {
                                let (icon, tip) = icons::voxel_tool_icon(*tool);
                                IconItem {
                                    icon,
                                    tip,
                                    active: *interaction_tool == ViewportInteractionTool::Edit
                                        && scene.voxel_tool == *tool,
                                    action: ToolbarAction::VoxelTool(*tool),
                                }
                            })
                            .collect();
                        if let Some(action) = icons::icon_group(ui, "voxel_tools", "VOXEL", &items)
                        {
                            fire_toolbar_action(
                                ui.ctx(),
                                action,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        if scene.voxel_tool == tessel_core::VoxelTool::BoxFill {
                            let mut box_cfg = super::get_voxel_box_tool_settings(ui.ctx());
                            ui.label(
                                RichText::new("BOX")
                                    .size(9.5)
                                    .color(tokens::ON_SURFACE_VARIANT),
                            );
                            let mut changed = false;
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut box_cfg.size[0])
                                        .range(1..=32)
                                        .prefix("X "),
                                )
                                .on_hover_text("Box stamp width X (1..=32); or drag in viewport")
                                .changed();
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut box_cfg.size[1])
                                        .range(1..=32)
                                        .prefix("Y "),
                                )
                                .on_hover_text("Box stamp height Y (1..=32); or drag in viewport")
                                .changed();
                            changed |= ui
                                .add(
                                    egui::DragValue::new(&mut box_cfg.size[2])
                                        .range(1..=32)
                                        .prefix("Z "),
                                )
                                .on_hover_text("Box stamp depth Z (1..=32); or drag in viewport")
                                .changed();
                            changed |= ui
                                .checkbox(&mut box_cfg.hollow, "Hollow")
                                .on_hover_text("Fill only the 1-voxel outer shell")
                                .changed();
                            if changed {
                                super::set_voxel_box_tool_settings(ui.ctx(), box_cfg);
                            }
                        }
                        if scene.voxel_tool == tessel_core::VoxelTool::EllipsoidFill {
                            ui.add(
                                egui::DragValue::new(&mut scene.voxel_ellipsoid_radius)
                                    .range(1..=8)
                                    .prefix("R "),
                            )
                            .on_hover_text("Ellipsoid fill radius in voxels (1..=8)");
                        }
                        ui.separator();
                        let mirror = [
                            IconItem {
                                icon: icons::ToolIcon::AxisX,
                                tip: "Mirror X (X)",
                                active: scene.voxel_symmetry.x,
                                action: ToolbarAction::ToggleVoxelSymX,
                            },
                            IconItem {
                                icon: icons::ToolIcon::AxisY,
                                tip: "Mirror Y (Y)",
                                active: scene.voxel_symmetry.y,
                                action: ToolbarAction::ToggleVoxelSymY,
                            },
                            IconItem {
                                icon: icons::ToolIcon::AxisZ,
                                tip: "Mirror Z (Z)",
                                active: scene.voxel_symmetry.z,
                                action: ToolbarAction::ToggleVoxelSymZ,
                            },
                        ];
                        if let Some(action) =
                            icons::icon_group(ui, "voxel_mirror", "MIRROR", &mirror)
                        {
                            fire_toolbar_action(
                                ui.ctx(),
                                action,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                    }
                    AppMode::LowPoly => {
                        let has_mesh = scene.active_lowpoly_node().is_some();
                        let edit_active = scene.is_mesh_edit_active();
                        ui.label(
                            RichText::new("MODE")
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                        );
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            if ui
                                .selectable_label(!edit_active, "Obj")
                                .on_hover_text("Object Mode (Tab): select & transform whole mesh")
                                .clicked()
                            {
                                scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Object);
                                *interaction_tool = ViewportInteractionTool::Select;
                                *free_view = false;
                            }
                            ui.add_enabled_ui(has_mesh, |ui| {
                                if ui
                                    .selectable_label(edit_active, "Edit")
                                    .on_hover_text(
                                        "Edit Mode (Tab): select & transform Vertex / Edge / Face",
                                    )
                                    .clicked()
                                {
                                    if scene
                                        .selected_node
                                        .is_none_or(|id| !scene.lowpoly_meshes.contains_key(&id))
                                    {
                                        if let Some(nid) = scene.active_lowpoly_node() {
                                            super::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SelectNode(Some(nid)),
                                            );
                                        }
                                    }
                                    scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Edit);
                                    *interaction_tool = ViewportInteractionTool::Select;
                                    *free_view = false;
                                }
                            });
                        });
                        if edit_active {
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (idx, sub_mode) in
                                    tessel_core::SubElementMode::ALL.into_iter().enumerate()
                                {
                                    if ui
                                        .selectable_label(
                                            scene.mesh_sub_element_mode == sub_mode,
                                            sub_mode.short_label(),
                                        )
                                        .on_hover_text(format!(
                                            "{} Selection (Key {})",
                                            sub_mode.label(),
                                            idx + 1
                                        ))
                                        .clicked()
                                    {
                                        scene.set_sub_element_mode(sub_mode);
                                    }
                                }
                            });
                            let sel_count = scene
                                .mesh_selection
                                .count_for_mode(scene.mesh_sub_element_mode);
                            ui.label(
                                RichText::new(format!(
                                    "{sel_count} {} sel",
                                    scene.mesh_sub_element_mode.short_label()
                                ))
                                .monospace()
                                .size(9.5)
                                .color(if sel_count > 0 {
                                    tokens::PRIMARY
                                } else {
                                    tokens::ON_SURFACE_VARIANT
                                }),
                            );
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if ui
                                    .small_button("All")
                                    .on_hover_text("Select all sub-elements (A)")
                                    .clicked()
                                {
                                    scene.select_all_sub_elements_ui();
                                }
                                if ui
                                    .small_button("Clr")
                                    .on_hover_text("Clear sub-element selection (Esc)")
                                    .clicked()
                                {
                                    scene.clear_mesh_selection_ui();
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if ui
                                    .selectable_label(scene.lowpoly_mirror_x, "Sym X")
                                    .on_hover_text("Live X-symmetry during sub-element transforms")
                                    .clicked()
                                {
                                    scene.lowpoly_mirror_x = !scene.lowpoly_mirror_x;
                                    scene.dirty_viewport = true;
                                }
                                if ui
                                    .selectable_label(scene.proportional_edit_enabled, "Prop")
                                    .on_hover_text("Proportional Editing falloff (O)")
                                    .clicked()
                                {
                                    scene.proportional_edit_enabled =
                                        !scene.proportional_edit_enabled;
                                    scene.dirty_viewport = true;
                                }
                            });
                            if scene.proportional_edit_enabled {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    for (lbl, curve) in [
                                        ("Sm", tessel_core::ProportionalFalloff::Smooth),
                                        ("Lin", tessel_core::ProportionalFalloff::Linear),
                                        ("Shp", tessel_core::ProportionalFalloff::Sharp),
                                    ] {
                                        if ui
                                            .selectable_label(
                                                scene.proportional_edit_falloff == curve,
                                                lbl,
                                            )
                                            .on_hover_text(format!(
                                                "Proportional falloff: {}",
                                                curve.as_str()
                                            ))
                                            .clicked()
                                        {
                                            scene.proportional_edit_falloff = curve;
                                            scene.dirty_viewport = true;
                                        }
                                    }
                                });
                                ui.label(
                                    RichText::new(format!(
                                        "R:{:.2}",
                                        scene.proportional_edit_radius
                                    ))
                                    .monospace()
                                    .size(9.5)
                                    .color(tokens::ON_SURFACE_VARIANT),
                                );
                                if ui
                                    .add(
                                        egui::Slider::new(
                                            &mut scene.proportional_edit_radius,
                                            0.05..=5.0,
                                        )
                                        .show_value(false),
                                    )
                                    .changed()
                                {
                                    scene.dirty_viewport = true;
                                }
                            }
                            ui.separator();
                        }
                        let select_group = [IconItem {
                            icon: icons::ToolIcon::Select,
                            tip: "Select / Transform Object",
                            active: !*free_view
                                && *interaction_tool == ViewportInteractionTool::Select
                                && !edit_active
                                && !scene.lowpoly_paint_mode
                                && !scene.sculpt_mode,
                            action: ToolbarAction::SelectObject,
                        }];
                        if let Some(action) =
                            icons::icon_group(ui, "lowpoly_select", "OBJECT", &select_group)
                        {
                            fire_toolbar_action(
                                ui.ctx(),
                                action,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        ui.separator();
                        let shapes: Vec<IconItem> = tessel_core::PrimitiveKind::ALL
                            .iter()
                            .map(|kind| {
                                let (icon, tip) = icons::primitive_icon(*kind);
                                IconItem {
                                    icon,
                                    tip,
                                    active: *interaction_tool
                                        == ViewportInteractionTool::PlacePrimitive(*kind),
                                    action: ToolbarAction::Primitive(*kind),
                                }
                            })
                            .collect();
                        if let Some(action) = icons::icon_group(ui, "prim_shapes", "PLACE", &shapes)
                        {
                            fire_toolbar_action(
                                ui.ctx(),
                                action,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        {
                            let mut prim_opts = get_primitive_toolbar_options(ui.ctx());
                            let prev_segs = prim_opts.segments;
                            let mut prim_opts_changed = false;
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Seg")
                                        .size(9.5)
                                        .color(tokens::ON_SURFACE_VARIANT),
                                );
                                let resp = ui
                                    .add(
                                        egui::DragValue::new(&mut prim_opts.segments)
                                            .range(
                                                0..=tessel_core::mesh::ops::MAX_PRIMITIVE_SEGMENTS,
                                            )
                                            .custom_formatter(|v, _| {
                                                let n = v.round() as u32;
                                                if n == 0 {
                                                    "Auto".to_string()
                                                } else {
                                                    n.to_string()
                                                }
                                            }),
                                    )
                                    .on_hover_text(
                                        "Curved primitive radial segments (0/Auto = tier default, 3..=128)",
                                    );
                                if resp.changed() {
                                    if prim_opts.segments > 0
                                        && prim_opts.segments
                                            < tessel_core::mesh::ops::MIN_PRIMITIVE_SEGMENTS
                                    {
                                        prim_opts.segments = if prev_segs == 0 {
                                            tessel_core::mesh::ops::MIN_PRIMITIVE_SEGMENTS
                                        } else {
                                            0
                                        };
                                    }
                                    prim_opts_changed = true;
                                }
                            });
                            let allows_smooth_prim = active_poly_allows_dense(scene);
                            ui.add_enabled_ui(allows_smooth_prim, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Sm°")
                                            .size(9.5)
                                            .color(tokens::ON_SURFACE_VARIANT),
                                    );
                                    let resp = ui
                                        .add(
                                            egui::DragValue::new(
                                                &mut prim_opts.auto_smooth_angle_deg,
                                            )
                                            .speed(1.0)
                                            .range(0.0..=180.0)
                                            .fixed_decimals(0)
                                            .suffix("°"),
                                        )
                                        .on_hover_text(if allows_smooth_prim {
                                            "Auto-smooth angle for new primitives (0° = tier default)"
                                        } else {
                                            "Auto-smooth shading requires Low-Mid-Poly or higher tier"
                                        });
                                    if resp.changed() {
                                        prim_opts_changed = true;
                                    }
                                });
                            });
                            if prim_opts_changed {
                                set_primitive_toolbar_options(ui.ctx(), prim_opts);
                            }
                        }
                        if icons::text_icon_button(
                            ui,
                            "Terrain",
                            "Create Low-Poly Terrain (v4.1)",
                            false,
                        ) {
                            fire_toolbar_action(
                                ui.ctx(),
                                ToolbarAction::CreateTerrain,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        if icons::text_icon_button(
                            ui,
                            "Billboard",
                            "Create crossed/camera-facing alpha Billboard card",
                            false,
                        ) {
                            fire_toolbar_action(
                                ui.ctx(),
                                ToolbarAction::BillboardDialog,
                                scene,
                                history,
                                interaction_tool,
                                free_view,
                            );
                        }
                        ui.separator();
                        if scene.active_lowpoly_node().is_some() {
                            let mut paint: Vec<IconItem> = vec![
                                IconItem {
                                    icon: icons::ToolIcon::Brush,
                                    tip: "Paint",
                                    active: scene.lowpoly_paint_mode,
                                    action: ToolbarAction::TogglePaint,
                                },
                                IconItem {
                                    icon: icons::ToolIcon::Picture,
                                    tip: "Load Tex",
                                    active: false,
                                    action: ToolbarAction::LoadTexture { normal: false },
                                },
                                IconItem {
                                    icon: icons::ToolIcon::PictureWave,
                                    tip: "Load Norm",
                                    active: false,
                                    action: ToolbarAction::LoadTexture { normal: true },
                                },
                            ];
                            if scene.lowpoly_paint_mode {
                                paint.push(IconItem {
                                    icon: icons::ToolIcon::PaintBucket,
                                    tip: "Fill Tex",
                                    active: false,
                                    action: ToolbarAction::FillTexture,
                                });
                                paint.push(IconItem {
                                    icon: icons::ToolIcon::AxisX,
                                    tip: "Mirror X",
                                    active: scene.lowpoly_mirror_x,
                                    action: ToolbarAction::ToggleMirrorX,
                                });
                            }
                            if let Some(action) =
                                icons::icon_group(ui, "mesh_paint", "PAINT", &paint)
                            {
                                fire_toolbar_action(
                                    ui.ctx(),
                                    action,
                                    scene,
                                    history,
                                    interaction_tool,
                                    free_view,
                                );
                            }
                            ui.separator();
                            let allows_dense = active_poly_allows_dense(scene);
                            if !allows_dense && scene.sculpt_mode {
                                scene.sculpt_mode = false;
                                if *interaction_tool == ViewportInteractionTool::Edit {
                                    *interaction_tool = ViewportInteractionTool::Select;
                                }
                            }
                            let is_smooth = scene
                                .active_lowpoly_node()
                                .and_then(|id| scene.lowpoly_meshes.get(&id))
                                .is_some_and(|m| m.smooth_shading);
                            let mut edit = vec![
                                IconItem {
                                    icon: icons::ToolIcon::Extrude,
                                    tip: "Interactive Extrude (drag in viewport)",
                                    active: *interaction_tool
                                        == ViewportInteractionTool::PolyTool(
                                            PolyInteractiveTool::Extrude,
                                        ),
                                    action: ToolbarAction::Extrude,
                                },
                                IconItem {
                                    icon: icons::ToolIcon::Inset,
                                    tip: "Interactive Inset (drag in viewport)",
                                    active: *interaction_tool
                                        == ViewportInteractionTool::PolyTool(
                                            PolyInteractiveTool::Inset,
                                        ),
                                    action: ToolbarAction::Inset,
                                },
                                IconItem {
                                    icon: icons::ToolIcon::Bevel,
                                    tip: "Interactive Bevel (drag in viewport)",
                                    active: *interaction_tool
                                        == ViewportInteractionTool::PolyTool(
                                            PolyInteractiveTool::Bevel,
                                        ),
                                    action: ToolbarAction::Bevel,
                                },
                                IconItem {
                                    icon: icons::ToolIcon::LoopCut,
                                    tip: "Interactive Loop Cut (hover edge & click/drag)",
                                    active: *interaction_tool
                                        == ViewportInteractionTool::PolyTool(
                                            PolyInteractiveTool::LoopCut,
                                        ),
                                    action: ToolbarAction::LoopCut,
                                },
                                IconItem {
                                    icon: icons::ToolIcon::Decimate,
                                    tip: "Decimate (uses ratio below)",
                                    active: false,
                                    action: ToolbarAction::Decimate,
                                },
                                IconItem {
                                    icon: icons::ToolIcon::AxisX,
                                    tip: "Mirror Mesh X",
                                    active: false,
                                    action: ToolbarAction::MirrorMeshX,
                                },
                                IconItem {
                                    icon: icons::ToolIcon::Reset,
                                    tip: "Apply Xform",
                                    active: false,
                                    action: ToolbarAction::ApplyTransform,
                                },
                                IconItem {
                                    icon: icons::ToolIcon::Picture,
                                    tip: "Project UVs",
                                    active: false,
                                    action: ToolbarAction::ProjectUvs,
                                },
                            ];
                            if allows_dense {
                                edit.insert(
                                    4,
                                    IconItem {
                                        icon: icons::ToolIcon::Smooth,
                                        tip: "Smooth Subdivide (with Polycount Guard)",
                                        active: false,
                                        action: ToolbarAction::Smooth,
                                    },
                                );
                                edit.insert(
                                    6,
                                    IconItem {
                                        icon: icons::ToolIcon::ShadeSmooth,
                                        tip: "Shade Smooth",
                                        active: is_smooth,
                                        action: ToolbarAction::ToggleShade,
                                    },
                                );
                                edit.insert(
                                    7,
                                    IconItem {
                                        icon: icons::ToolIcon::BoxFill,
                                        tip: "Subdiv Face",
                                        active: false,
                                        action: ToolbarAction::SubdivideFace,
                                    },
                                );
                            }
                            if let Some(action) = icons::icon_group(ui, "mesh_edit", "EDIT", &edit)
                            {
                                fire_toolbar_action(
                                    ui.ctx(),
                                    action,
                                    scene,
                                    history,
                                    interaction_tool,
                                    free_view,
                                );
                            }
                            let mut dec_ratio = get_decimate_ratio(ui.ctx());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Dec")
                                        .size(9.5)
                                        .color(tokens::ON_SURFACE_VARIANT),
                                );
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut dec_ratio)
                                            .speed(0.02)
                                            .range(0.1..=0.95)
                                            .fixed_decimals(2),
                                    )
                                    .on_hover_text("Target triangle ratio for Decimate (0.10..=0.95)")
                                    .changed()
                                {
                                    set_decimate_ratio(ui.ctx(), dec_ratio);
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                if ui
                                    .selectable_label(scene.lowpoly_mirror_x, "Live Sym X")
                                    .on_hover_text(
                                        "Live Mirror-X for Edit, Extrude, Inset, Paint & Sculpt (M)",
                                    )
                                    .clicked()
                                {
                                    scene.lowpoly_mirror_x = !scene.lowpoly_mirror_x;
                                    scene.dirty_viewport = true;
                                }
                            });
                            if icons::text_icon_button(
                                ui,
                                "Auto-UV",
                                "Open Auto-Unwrap UV dialog (angle limit, margin, LSCM)",
                                false,
                            ) {
                                fire_toolbar_action(
                                    ui.ctx(),
                                    ToolbarAction::AutoUnwrapDialog,
                                    scene,
                                    history,
                                    interaction_tool,
                                    free_view,
                                );
                            }
                            if scene.lowpoly_paint_mode {
                                let mut brush = super::get_paint_brush_settings(ui.ctx());
                                ui.label(
                                    RichText::new(format!("R: {:.0}", scene.lowpoly_brush_radius))
                                        .monospace()
                                        .size(10.0)
                                        .color(tokens::ON_SURFACE_VARIANT),
                                );
                                ui.add(
                                    egui::Slider::new(&mut scene.lowpoly_brush_radius, 2.0..=40.0)
                                        .show_value(false),
                                );
                                ui.label(
                                    RichText::new("FALLOFF")
                                        .size(9.0)
                                        .color(tokens::ON_SURFACE_VARIANT),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.0;
                                    for (lbl, curve) in [
                                        ("Sm", tessel_core::SculptFalloff::Smooth),
                                        ("Lin", tessel_core::SculptFalloff::Linear),
                                        ("Shp", tessel_core::SculptFalloff::Sharp),
                                        ("Cst", tessel_core::SculptFalloff::Constant),
                                    ] {
                                        if ui
                                            .selectable_label(brush.falloff == curve, lbl)
                                            .on_hover_text(format!(
                                                "Soft-paint falloff: {}",
                                                curve.label()
                                            ))
                                            .clicked()
                                        {
                                            brush.falloff = curve;
                                        }
                                    }
                                });
                                ui.label(
                                    RichText::new(format!("H:{:.2} O:{:.2}", brush.hardness, brush.opacity))
                                        .monospace()
                                        .size(9.5)
                                        .color(tokens::ON_SURFACE_VARIANT),
                                );
                                ui.add(
                                    egui::Slider::new(&mut brush.hardness, 0.05..=1.0)
                                        .show_value(false),
                                )
                                .on_hover_text("Brush hardness");
                                ui.add(
                                    egui::Slider::new(&mut brush.opacity, 0.05..=1.0)
                                        .show_value(false),
                                )
                                .on_hover_text("Brush opacity");
                                super::set_paint_brush_settings(ui.ctx(), brush);
                            }
                            ui.separator();
                            let sculpt_tip = if allows_dense {
                                "Toggle organic sculpting brush (Smooth/Inflate/Grab/Crease/Flatten/Pinch/Draw Sharp)"
                            } else {
                                "Sculpt disabled on Low-Poly tier; upgrade to Low-Mid-Poly or higher"
                            };
                            if ui
                                .add_enabled(
                                    allows_dense,
                                    egui::Button::new("Sculpt").selected(scene.sculpt_mode),
                                )
                                .on_hover_text(sculpt_tip)
                                .clicked()
                            {
                                scene.sculpt_mode = !scene.sculpt_mode;
                                if scene.sculpt_mode {
                                    scene.lowpoly_paint_mode = false;
                                    scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Object);
                                    *interaction_tool = ViewportInteractionTool::Edit;
                                    *free_view = false;
                                } else {
                                    *interaction_tool = ViewportInteractionTool::Select;
                                }
                            }
                            if scene.sculpt_mode {
                                for brush in tessel_core::SculptBrushKind::ALL {
                                    if ui
                                        .selectable_label(
                                            scene.sculpt_brush == brush,
                                            brush.label(),
                                        )
                                        .clicked()
                                    {
                                        scene.sculpt_brush = brush;
                                    }
                                }
                                ui.label(
                                    RichText::new(format!("R:{:.2}", scene.sculpt_radius))
                                        .monospace()
                                        .size(10.0)
                                        .color(tokens::ON_SURFACE_VARIANT),
                                );
                                ui.add(
                                    egui::Slider::new(&mut scene.sculpt_radius, 0.05..=2.0)
                                        .show_value(false),
                                );
                                ui.label(
                                    RichText::new(format!("S:{:.2}", scene.sculpt_strength))
                                        .monospace()
                                        .size(10.0)
                                        .color(tokens::ON_SURFACE_VARIANT),
                                );
                                ui.add(
                                    egui::Slider::new(&mut scene.sculpt_strength, 0.05..=1.0)
                                        .show_value(false),
                                );
                                ui.label(
                                    RichText::new("FALLOFF")
                                        .size(9.5)
                                        .color(tokens::ON_SURFACE_VARIANT),
                                );
                                for curve in tessel_core::SculptFalloff::ALL {
                                    if ui
                                        .selectable_label(
                                            scene.sculpt_falloff == curve,
                                            curve.label(),
                                        )
                                        .clicked()
                                    {
                                        scene.sculpt_falloff = curve;
                                    }
                                }
                                if ui
                                    .selectable_label(scene.lowpoly_mirror_x, "Sym X")
                                    .on_hover_text("Toggle X-mirror symmetry during sculpting")
                                    .clicked()
                                {
                                    scene.lowpoly_mirror_x = !scene.lowpoly_mirror_x;
                                }
                            }
                            if ui
                                .button("TD")
                                .on_hover_text("Normalize UV Texel Density")
                                .clicked()
                            {
                                if let Some(node_id) = scene.active_lowpoly_node() {
                                    super::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::NormalizeMeshTexelDensity {
                                            node_id,
                                            texture_size: tessel_core::DEFAULT_MESH_TEX_SIZE,
                                            target_px_per_unit: None,
                                            padding_uv: 0.01,
                                        },
                                    );
                                }
                            }
                        }
                    }
                    AppMode::Character => {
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
                                super::exec_history(ui.ctx(), history, scene, cmd);
                            }

                            ui.separator();
                            let mut char_prefs =
                                super::character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid());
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
                                .on_hover_text(
                                    "Toggle 3D Onion Skinning ghost poses (prev=red, next=mint) in viewport",
                                )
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
                                super::set_character_viewport_gizmo_prefs(
                                    ui.ctx(),
                                    scene.scene_uid(),
                                    char_prefs,
                                );
                                scene.dirty_viewport = true;
                            }
                        }
                        if scene.character_rig.is_some() && scene.active_lowpoly_node().is_some() {
                            let lp_id = scene.active_lowpoly_node();
                            let poly_tier = active_poly_tier(scene);
                            let allows_adv_weights = !poly_tier.is_poly()
                                || poly_tier.allows_advanced_weight_paint();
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
                            if let Some(action) =
                                icons::icon_group(ui, "char_weights", "WEIGHT", &weight_tools)
                            {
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
                                    super::exec_history(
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
                                    super::exec_history(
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
                                    super::exec_history(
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
                                ui.add(
                                    egui::Slider::new(&mut scene.weight_brush_radius, 0.05..=2.0)
                                        .show_value(false),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "S: {:.0}%",
                                        scene.weight_brush_strength * 100.0
                                    ))
                                    .monospace()
                                    .size(10.0)
                                    .color(tokens::ON_SURFACE_VARIANT),
                                );
                                ui.add(
                                    egui::Slider::new(&mut scene.weight_brush_strength, 0.05..=1.0)
                                        .show_value(false),
                                );
                            }
                        }
                    }
                });
            });
            });
        });
    rig_io
}

/// Executes a toolbar action. To add a button, add one [`IconItem`] line to a
/// group above with either an existing action or a new [`ToolbarAction`]
/// variant handled here.
fn fire_toolbar_action(
    ctx: &egui::Context,
    action: ToolbarAction,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
) -> super::RigIoRequests {
    let mut rig_io = super::RigIoRequests::default();
    match action {
        ToolbarAction::SelectObject => {
            *interaction_tool = ViewportInteractionTool::Select;
            scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Object);
            scene.lowpoly_paint_mode = false;
            scene.sculpt_mode = false;
            *free_view = false;
        }
        ToolbarAction::PixelTool(tool) => scene.pixel_tool = tool,
        ToolbarAction::VoxelTool(tool) => {
            scene.voxel_tool = tool;
            *interaction_tool = ViewportInteractionTool::Edit;
            *free_view = false;
        }
        ToolbarAction::Primitive(kind) => {
            if *interaction_tool == ViewportInteractionTool::PlacePrimitive(kind) {
                *interaction_tool = ViewportInteractionTool::Select;
            } else {
                *interaction_tool = ViewportInteractionTool::PlacePrimitive(kind);
                scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Object);
                scene.lowpoly_paint_mode = false;
                scene.sculpt_mode = false;
                *free_view = false;
            }
        }
        ToolbarAction::CreateTerrain => {
            super::exec_history(
                ctx,
                history,
                scene,
                Command::CreateTerrainMesh {
                    name: "Terrain".into(),
                    params: tessel_core::TerrainParams {
                        width: 8.0,
                        depth: 8.0,
                        subdiv_x: 16,
                        subdiv_z: 16,
                        height_scale: 1.5,
                        seed: 42,
                        octaves: 3,
                        frequency: 0.35,
                        island_falloff: 0.3,
                        heights: None,
                        palette_bands: Vec::new(),
                        default_material: scene.active_color,
                        smooth_shading: false,
                    },
                    transform: tessel_core::Transform::default(),
                },
            );
        }
        ToolbarAction::ConvertToVoxel => {
            if let Some(pixel_node_id) = scene.active_pixel_node() {
                let depth = super::get_pixel_to_voxel_depth(ctx);
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::Transaction(vec![
                        Command::ConvertPixelToVoxel {
                            pixel_node_id,
                            depth,
                            name: "Voxelized Sprite".into(),
                        },
                        Command::SetMode(AppMode::Voxel),
                    ]),
                );
            }
        }
        ToolbarAction::TogglePaint => {
            scene.lowpoly_paint_mode = !scene.lowpoly_paint_mode;
            if scene.lowpoly_paint_mode {
                scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Object);
                scene.sculpt_mode = false;
                *interaction_tool = ViewportInteractionTool::Edit;
                *free_view = false;
            } else {
                *interaction_tool = ViewportInteractionTool::Select;
            }
        }
        ToolbarAction::LoadTexture { normal } => {
            let Some(node_id) = scene.active_lowpoly_node() else {
                return rig_io;
            };
            let Some(node_name) = scene.nodes.get(&node_id).map(|n| n.name.clone()) else {
                return rig_io;
            };
            let scene_uid = scene.scene_uid();
            let (kind, exts) = if normal {
                (
                    "Normal Map (.png, .jpg, .tga, .tif, .exr)",
                    &["png", "jpg", "jpeg", "tga", "tif", "tiff", "exr"][..],
                )
            } else {
                (
                    "Texture Image (.png, .jpg, .tga, .tif, .exr)",
                    &["png", "jpg", "jpeg", "tga", "tif", "tiff", "exr"][..],
                )
            };
            let slot_id = egui::Id::new("toolbar_texture_load_slot");
            let slot = ctx.data_mut(|d| {
                d.get_temp_mut_or_insert_with(slot_id, || {
                    Arc::new(Mutex::new(AsyncJobSlot::<TextureLoadResult>::default()))
                })
                .clone()
            });
            let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_busy() {
                super::push_ui_error(ctx, "A texture file dialog is already open.");
                return rig_io;
            }
            guard.spawn(move || {
                let path = rfd::FileDialog::new().add_filter(kind, exts).pick_file()?;
                let res =
                    tessel_io::import_mesh_texture_from_path(&path).map_err(|e| e.to_string());
                Some((scene_uid, node_id, node_name, normal, res))
            });
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        ToolbarAction::FillTexture => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let color = scene
                    .palette
                    .get(scene.active_color)
                    .map(|e| e.color)
                    .unwrap_or(tessel_core::Rgba8::rgb(225, 226, 235));
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::FillMeshTexture { node_id, color },
                );
            }
        }
        ToolbarAction::Extrude => {
            toggle_poly_interactive_tool(
                ctx,
                scene,
                interaction_tool,
                free_view,
                PolyInteractiveTool::Extrude,
            );
        }
        ToolbarAction::Inset => {
            toggle_poly_interactive_tool(
                ctx,
                scene,
                interaction_tool,
                free_view,
                PolyInteractiveTool::Inset,
            );
        }
        ToolbarAction::Bevel => {
            toggle_poly_interactive_tool(
                ctx,
                scene,
                interaction_tool,
                free_view,
                PolyInteractiveTool::Bevel,
            );
        }
        ToolbarAction::LoopCut => {
            toggle_poly_interactive_tool(
                ctx,
                scene,
                interaction_tool,
                free_view,
                PolyInteractiveTool::LoopCut,
            );
        }
        ToolbarAction::BillboardDialog => {
            super::open_billboard_dialog(ctx);
        }
        ToolbarAction::AutoUnwrapDialog => {
            super::open_auto_unwrap_dialog(ctx);
        }
        ToolbarAction::Smooth => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let tier = active_poly_tier(scene);
                if tier.is_poly()
                    && (!tier.allows_dense_sculpt_or_smooth_subdivide()
                        || tier.max_smooth_subdivide_levels() == 0)
                {
                    super::push_ui_error(
                        ctx,
                        format!(
                            "Smooth Subdivide is disabled on {} tier (upgrade to Low-Mid-Poly+).",
                            tier.label()
                        ),
                    );
                    return rig_io;
                }
                let tier_cap = tier.max_triangles_per_mesh();
                let max_triangles = (tier_cap > 0).then_some(tier_cap);
                if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                    let report =
                        tessel_core::evaluate_smooth_subdivide_guard(mesh, 1, max_triangles);
                    if super::report_polyguard_warnings(ctx, &report) {
                        return rig_io;
                    }
                }
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::SmoothSubdivideMesh {
                        node_id,
                        max_triangles,
                    },
                );
            }
        }
        ToolbarAction::Decimate => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let ratio = get_decimate_ratio(ctx);
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::DecimateMesh { node_id, ratio },
                );
            }
        }
        ToolbarAction::ToggleShade => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let tier = active_poly_tier(scene);
                if tier.is_poly() && !tier.allows_dense_sculpt_or_smooth_subdivide() {
                    super::push_ui_error(
                        ctx,
                        format!(
                            "Smooth Shading is disabled on {} tier; upgrade to Low-Mid-Poly+.",
                            tier.label()
                        ),
                    );
                    return rig_io;
                }
                let (smooth, existing_angle) = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .map_or((false, None), |m| {
                        (m.smooth_shading, m.auto_smooth_angle_deg)
                    });
                let next_smooth = !smooth;
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::SetMeshSmoothShading {
                        node_id,
                        smooth: next_smooth,
                        auto_smooth_angle_deg: if next_smooth { existing_angle } else { None },
                    },
                );
            }
        }
        ToolbarAction::SubdivideFace => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let tier = active_poly_tier(scene);
                if tier.is_poly() && !tier.allows_dense_sculpt_or_smooth_subdivide() {
                    super::push_ui_error(
                        ctx,
                        format!(
                            "Subdiv Face is disabled on {} tier; upgrade to Low-Mid-Poly+.",
                            tier.label()
                        ),
                    );
                    return rig_io;
                }
                let face_id = scene.selected_face.unwrap_or(FaceId(0));
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::SubdivideMeshFace { node_id, face_id },
                );
            }
        }
        ToolbarAction::MirrorMeshX => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::MirrorLowPolyMesh {
                        node_id,
                        axis: 0,
                        merge_original: true,
                    },
                );
            }
        }
        ToolbarAction::ApplyTransform => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                super::exec_history(ctx, history, scene, Command::ApplyMeshTransform { node_id });
            }
        }
        ToolbarAction::ProjectUvs => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::ProjectMeshUvs {
                        node_id,
                        mode: tessel_core::mesh::UvProjection::Box,
                    },
                );
            }
        }
        ToolbarAction::ApplyBipedRig => {
            super::clear_rig_status(ctx);
            super::exec_history(ctx, history, scene, Command::ApplyBipedRig);
        }
        ToolbarAction::ApplyHumanoidRig => {
            super::clear_rig_status(ctx);
            super::exec_history(ctx, history, scene, Command::ApplyHumanoidRig);
        }
        ToolbarAction::NewEmptyRig => {
            super::clear_rig_status(ctx);
            super::exec_history(
                ctx,
                history,
                scene,
                Command::SetCharacterRig {
                    rig: Some(tessel_core::CharacterRig::default()),
                },
            );
        }
        ToolbarAction::ImportRig => {
            rig_io.import_rig = true;
        }
        ToolbarAction::ExportRig => {
            rig_io.export_rig = true;
        }
        ToolbarAction::ToggleWeightPaint => {
            scene.weight_paint_mode = !scene.weight_paint_mode;
            if scene.weight_paint_mode {
                *free_view = false;
            }
        }
        ToolbarAction::ClearMeshWeights => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::ClearMeshVertexWeights {
                        node_id,
                        vertex_ids: None,
                    },
                );
            }
        }
        ToolbarAction::TogglePixelSymX => {
            scene.pixel_symmetry.x = !scene.pixel_symmetry.x;
        }
        ToolbarAction::TogglePixelSymY => {
            scene.pixel_symmetry.y = !scene.pixel_symmetry.y;
        }
        ToolbarAction::ToggleVoxelSymX => {
            scene.voxel_symmetry.x = !scene.voxel_symmetry.x;
        }
        ToolbarAction::ToggleVoxelSymY => {
            scene.voxel_symmetry.y = !scene.voxel_symmetry.y;
        }
        ToolbarAction::ToggleVoxelSymZ => {
            scene.voxel_symmetry.z = !scene.voxel_symmetry.z;
        }
        ToolbarAction::ToggleMirrorX => {
            scene.lowpoly_mirror_x = !scene.lowpoly_mirror_x;
        }
    }
    rig_io
}

fn toggle_poly_interactive_tool(
    ctx: &egui::Context,
    scene: &mut SceneState,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    tool: PolyInteractiveTool,
) {
    super::viewport::cancel_poly_tool_drag(ctx, scene);
    if *interaction_tool == ViewportInteractionTool::PolyTool(tool) {
        *interaction_tool = ViewportInteractionTool::Select;
    } else {
        *interaction_tool = ViewportInteractionTool::PolyTool(tool);
        scene.lowpoly_paint_mode = false;
        scene.sculpt_mode = false;
        *free_view = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::{create_project_scene, NewProjectKind};

    #[test]
    fn dp2_lowpoly_tier_blocks_smooth_subdivide_and_toggle_shade() {
        let ctx = egui::Context::default();
        let (mut scene, mut history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
        let mesh = tessel_core::mesh::ops::create_primitive_with_options(
            tessel_core::PrimitiveKind::Cube,
            1.0,
            tessel_core::PaletteIndex::new(1).unwrap(),
            active_poly_tier(&scene),
            tessel_core::mesh::ops::PrimitiveOptions::default(),
        );
        let init_tris = mesh.triangle_count();
        history
            .execute(
                &mut scene,
                Command::ImportLowPolyMesh {
                    name: "Cube".into(),
                    mesh: Box::new(mesh),
                },
            )
            .unwrap();
        let node_id = scene.active_lowpoly_node().unwrap();
        assert!(!active_poly_allows_dense(&scene));

        let mut tool = ViewportInteractionTool::Select;
        let mut free_view = false;
        fire_toolbar_action(
            &ctx,
            ToolbarAction::Smooth,
            &mut scene,
            &mut history,
            &mut tool,
            &mut free_view,
        );
        assert_eq!(
            scene.lowpoly_meshes.get(&node_id).unwrap().triangle_count(),
            init_tris,
            "Smooth must be blocked on Low-Poly tier"
        );

        fire_toolbar_action(
            &ctx,
            ToolbarAction::ToggleShade,
            &mut scene,
            &mut history,
            &mut tool,
            &mut free_view,
        );
        assert!(
            !scene.lowpoly_meshes.get(&node_id).unwrap().smooth_shading,
            "Smooth Shading must remain disabled on Low-Poly tier"
        );
    }

    #[test]
    fn dp2_decimate_ratio_is_clamped_and_persisted() {
        let ctx = egui::Context::default();
        assert!((get_decimate_ratio(&ctx) - 0.5).abs() < 1e-6);
        set_decimate_ratio(&ctx, 0.25);
        assert!((get_decimate_ratio(&ctx) - 0.25).abs() < 1e-6);
        set_decimate_ratio(&ctx, 0.01);
        assert!((get_decimate_ratio(&ctx) - 0.1).abs() < 1e-6);
        set_decimate_ratio(&ctx, 1.5);
        assert!((get_decimate_ratio(&ctx) - 0.95).abs() < 1e-6);
    }

    #[test]
    fn te3_primitive_toolbar_options_honor_tier_defaults_and_overrides() {
        let ctx = egui::Context::default();
        let (low_scene, _) = create_project_scene(NewProjectKind::LowPoly).unwrap();
        let (mid_scene, _) = create_project_scene(NewProjectKind::MidPoly).unwrap();

        // Default segments = 0 respects each tier's default profile.
        assert_eq!(
            get_primitive_toolbar_options(&ctx),
            PrimitiveToolbarOptions::default()
        );
        let low_cyl = build_toolbar_primitive_mesh(
            &ctx,
            &low_scene,
            tessel_core::PrimitiveKind::Cylinder,
            1.0,
        );
        let mid_cyl = build_toolbar_primitive_mesh(
            &ctx,
            &mid_scene,
            tessel_core::PrimitiveKind::Cylinder,
            1.0,
        );
        assert!(
            mid_cyl.triangle_count() > low_cyl.triangle_count(),
            "Mid-Poly default cylinder should have more triangles than Low-Poly default"
        );

        // Explicit segments override and auto-smooth angle.
        set_primitive_toolbar_options(
            &ctx,
            PrimitiveToolbarOptions {
                segments: 24,
                auto_smooth_angle_deg: 42.0,
            },
        );
        let custom_low = build_toolbar_primitive_mesh(
            &ctx,
            &low_scene,
            tessel_core::PrimitiveKind::Cylinder,
            1.0,
        );
        let custom_mid = build_toolbar_primitive_mesh(
            &ctx,
            &mid_scene,
            tessel_core::PrimitiveKind::Cylinder,
            1.0,
        );
        assert_eq!(custom_low.triangle_count(), custom_mid.triangle_count());
        assert!(custom_low.triangle_count() > low_cyl.triangle_count());
        assert!(!custom_low.smooth_shading);
        assert!(custom_mid.smooth_shading);
        assert_eq!(custom_mid.auto_smooth_angle_deg, Some(42.0));
    }
}
