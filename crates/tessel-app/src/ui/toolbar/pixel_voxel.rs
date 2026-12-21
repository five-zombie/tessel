use egui::RichText;
use tessel_core::{Command, HistoryStack, SceneState};

use super::actions::fire_toolbar_action;
use crate::ui::icons::{self, IconItem, ToolbarAction};
use crate::ui::theme::tokens;
use crate::ui::viewport::ViewportInteractionTool;

pub(super) fn show_pixel_toolbar(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
) {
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
    if let Some(action) = icons::icon_group(ui, "pixel_tools", "TOOLS", &items) {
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
                .on_hover_text("Fill shape interior instead of drawing a 1px outline");
        }
        tessel_core::PixelTool::Fill => {
            ui.checkbox(&mut scene.pixel_fill_global, "Global")
                .on_hover_text("Replace matching color across the entire layer (non-contiguous)");
        }
        _ => {}
    }
    if scene.pixel_tool == tessel_core::PixelTool::Select || scene.pixel_selection.is_some() {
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
                if let (Some(sel), Some((nid, frame, lid))) = (scene.pixel_selection, active_target)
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
                    if crate::ui::exec_history_ok(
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
        if let (Some(sel), Some((nid, frame, lid))) = (scene.pixel_selection, active_target) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                if ui
                    .small_button("Flip H")
                    .on_hover_text("Flip selected area horizontally")
                    .clicked()
                {
                    crate::ui::exec_history(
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
                    crate::ui::exec_history(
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
                    crate::ui::exec_history(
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
        let mut depth = crate::ui::get_pixel_to_voxel_depth(ui.ctx());
        if ui
            .add(egui::DragValue::new(&mut depth).range(1..=32).prefix("D "))
            .on_hover_text("Voxel extrusion depth in voxels (1..=32)")
            .changed()
        {
            crate::ui::set_pixel_to_voxel_depth(ui.ctx(), depth);
        }
        let convert = [IconItem {
            icon: icons::ToolIcon::ToVoxel,
            tip: "To Voxel (using configured depth)",
            active: false,
            action: ToolbarAction::ConvertToVoxel,
        }];
        if let Some(action) = icons::icon_group(ui, "pixel_convert", "CONVERT", &convert) {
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

pub(super) fn show_voxel_toolbar(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
) {
    let select_group = [IconItem {
        icon: icons::ToolIcon::Select,
        tip: "Select / Transform Object (no voxel edit)",
        active: !*free_view && *interaction_tool == ViewportInteractionTool::Select,
        action: ToolbarAction::SelectObject,
    }];
    if let Some(action) = icons::icon_group(ui, "voxel_select", "OBJECT", &select_group) {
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
    if let Some(action) = icons::icon_group(ui, "voxel_tools", "VOXEL", &items) {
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
        let mut box_cfg = crate::ui::get_voxel_box_tool_settings(ui.ctx());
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
            crate::ui::set_voxel_box_tool_settings(ui.ctx(), box_cfg);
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
    if let Some(action) = icons::icon_group(ui, "voxel_mirror", "MIRROR", &mirror) {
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
