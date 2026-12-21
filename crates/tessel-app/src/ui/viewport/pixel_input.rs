use tessel_core::pixel::ops as pixel_ops;
use tessel_core::{
    Command, FrameIndex, HistoryStack, PixelCoord, PixelEdit, PixelRect, PixelTool, SceneState,
};
use tessel_render::PixelCamera2D;

pub(super) const PIXEL_SELECT_DRAG_ID: &str = "tessel_px3_pixel_select_drag";

#[derive(Clone, Copy)]
pub(super) enum PixelSelectDrag {
    Marquee {
        anchor: PixelCoord,
        current: PixelCoord,
    },
    Move {
        src: PixelRect,
        grab_offset: (i32, i32),
        dest: PixelCoord,
    },
}

pub(super) fn pixel_rect_to_screen(
    viewport_rect: egui::Rect,
    camera_2d: &PixelCamera2D,
    canvas_w: u32,
    canvas_h: u32,
    px_rect: PixelRect,
) -> egui::Rect {
    let zoom = if camera_2d.zoom.is_finite() {
        camera_2d.zoom.max(0.01)
    } else {
        1.0
    };
    let cx = viewport_rect.min.x + viewport_rect.width() * 0.5 + camera_2d.pan[0];
    let cy = viewport_rect.min.y + viewport_rect.height() * 0.5 + camera_2d.pan[1];
    let x0 = cx + (px_rect.x as f32 - canvas_w as f32 * 0.5) * zoom;
    let y0 = cy + (px_rect.y as f32 - canvas_h as f32 * 0.5) * zoom;
    let x1 = cx + ((px_rect.x + px_rect.width) as f32 - canvas_w as f32 * 0.5) * zoom;
    let y1 = cy + ((px_rect.y + px_rect.height) as f32 - canvas_h as f32 * 0.5) * zoom;
    egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1))
}

pub(super) fn pointer_to_clamped_pixel_coord(
    viewport_rect: egui::Rect,
    camera_2d: &PixelCamera2D,
    canvas_w: u32,
    canvas_h: u32,
    pos: egui::Pos2,
) -> Option<PixelCoord> {
    if canvas_w == 0 || canvas_h == 0 {
        return None;
    }
    let zoom = if camera_2d.zoom.is_finite() {
        camera_2d.zoom.max(0.01)
    } else {
        1.0
    };
    let cx = viewport_rect.width() * 0.5 + camera_2d.pan[0];
    let cy = viewport_rect.height() * 0.5 + camera_2d.pan[1];
    let local_x = pos.x - viewport_rect.min.x;
    let local_y = pos.y - viewport_rect.min.y;
    let px = ((local_x - cx) / zoom + canvas_w as f32 * 0.5)
        .floor()
        .clamp(0.0, (canvas_w - 1) as f32) as u32;
    let py = ((local_y - cy) / zoom + canvas_h as f32 * 0.5)
        .floor()
        .clamp(0.0, (canvas_h - 1) as f32) as u32;
    Some(PixelCoord::new(px, py))
}

pub(super) fn draw_pixel_marquee_overlay(
    painter: &egui::Painter,
    screen_rect: egui::Rect,
    accent: egui::Color32,
) {
    painter.rect_stroke(
        screen_rect,
        0.0_f32,
        egui::Stroke::new(2.5_f32, egui::Color32::from_rgba_unmultiplied(0, 0, 0, 190)),
        egui::StrokeKind::Outside,
    );
    painter.rect_stroke(
        screen_rect,
        0.0_f32,
        egui::Stroke::new(1.5_f32, accent),
        egui::StrokeKind::Inside,
    );
}

pub(super) fn pixel_shape_points(
    tool: PixelTool,
    start: PixelCoord,
    end: PixelCoord,
    filled: bool,
) -> Vec<PixelCoord> {
    match tool {
        PixelTool::Line => pixel_ops::line_points(start, end),
        PixelTool::Rect => {
            if filled {
                pixel_ops::rect_filled_points(start, end)
            } else {
                pixel_ops::rect_outline_points(start, end)
            }
        }
        PixelTool::Circle => pixel_ops::ellipse_points(start, end, filled),
        _ => Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_pixel_viewport_input(
    ui: &egui::Ui,
    rect: egui::Rect,
    response: &egui::Response,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    camera_2d: &mut PixelCamera2D,
    pixel_drag_start: &mut Option<PixelCoord>,
) {
    let painter = ui.painter().with_clip_rect(rect);

    if response.dragged_by(egui::PointerButton::Middle)
        || response.dragged_by(egui::PointerButton::Secondary)
    {
        let delta = response.drag_delta();
        camera_2d.pan[0] += delta.x;
        camera_2d.pan[1] += delta.y;
        return;
    }

    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.01 {
            camera_2d.zoom_by(scroll);
        }
    }

    let Some(node_id) = scene.active_pixel_node() else {
        return;
    };
    let Some((canvas_w, canvas_h, active_frame, layer_id)) =
        scene.pixel_canvases.get(&node_id).and_then(|c| {
            c.current_frame()
                .and_then(|f| f.active_layer_id())
                .map(|lid| (c.width, c.height, c.active_frame, lid))
        })
    else {
        return;
    };

    // Clamp active selection if canvas was resized smaller.
    if let Some(sel) = scene.pixel_selection {
        scene.pixel_selection = sel.clamp_to(canvas_w, canvas_h);
    }

    let pointer_to_coord = |pos: egui::Pos2| -> Option<PixelCoord> {
        let local = [pos.x - rect.min.x, pos.y - rect.min.y];
        let viewport_size = [rect.width(), rect.height()];
        camera_2d
            .screen_to_canvas(local, viewport_size, (canvas_w, canvas_h))
            .map(|(px, py)| PixelCoord::new(px, py))
    };

    // Always render persistent active selection marquee on top of canvas.
    if let Some(sel) = scene.pixel_selection {
        let sr = pixel_rect_to_screen(rect, camera_2d, canvas_w, canvas_h, sel);
        draw_pixel_marquee_overlay(&painter, sr, egui::Color32::from_rgb(120, 225, 255));
    }

    // Cancel any active shape/selection drag on Esc or right-click.
    let cancel_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape))
        || response.clicked_by(egui::PointerButton::Secondary);
    let sel_drag_id = egui::Id::new(PIXEL_SELECT_DRAG_ID);
    if cancel_pressed {
        *pixel_drag_start = None;
        ui.ctx()
            .data_mut(|d| d.remove::<PixelSelectDrag>(sel_drag_id));
    }

    // Brush outline cursor preview when hovering with Pencil or Eraser.
    if matches!(scene.pixel_tool, PixelTool::Pencil | PixelTool::Eraser) {
        if let Some(hover_pos) = response.hover_pos() {
            if let Some(coord) = pointer_to_coord(hover_pos) {
                let pts = pixel_ops::brush_stamp_points(
                    coord,
                    scene.pixel_brush_size,
                    canvas_w,
                    canvas_h,
                );
                if let (Some(first), Some(last)) = (pts.first(), pts.last()) {
                    let b_rect = PixelRect::from_corners(*first, *last);
                    let sr = pixel_rect_to_screen(rect, camera_2d, canvas_w, canvas_h, b_rect);
                    painter.rect_stroke(
                        sr,
                        0.0_f32,
                        egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 180),
                        ),
                        egui::StrokeKind::Outside,
                    );
                }
            }
        }
    }

    // Marquee / Rect Selection tool (drag to select, drag inside selection to move).
    if scene.pixel_tool == PixelTool::Select {
        let active_drag: Option<PixelSelectDrag> = ui.ctx().data(|d| d.get_temp(sel_drag_id));
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                if let Some(coord) = pointer_to_coord(pos) {
                    let drag =
                        if let Some(sel) = scene.pixel_selection.filter(|s| s.contains(coord)) {
                            PixelSelectDrag::Move {
                                src: sel,
                                grab_offset: (
                                    coord.x as i32 - sel.x as i32,
                                    coord.y as i32 - sel.y as i32,
                                ),
                                dest: PixelCoord::new(sel.x, sel.y),
                            }
                        } else {
                            PixelSelectDrag::Marquee {
                                anchor: coord,
                                current: coord,
                            }
                        };
                    ui.ctx().data_mut(|d| d.insert_temp(sel_drag_id, drag));
                }
            }
            return;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some(mut drag), Some(pos)) = (active_drag, response.interact_pointer_pos()) {
                if let Some(coord) =
                    pointer_to_clamped_pixel_coord(rect, camera_2d, canvas_w, canvas_h, pos)
                {
                    match &mut drag {
                        PixelSelectDrag::Marquee { anchor, current } => {
                            *current = coord;
                            let preview_rect = PixelRect::from_corners(*anchor, *current);
                            let sr = pixel_rect_to_screen(
                                rect,
                                camera_2d,
                                canvas_w,
                                canvas_h,
                                preview_rect,
                            );
                            painter.rect_filled(
                                sr,
                                0.0,
                                egui::Color32::from_rgba_unmultiplied(120, 225, 255, 45),
                            );
                            draw_pixel_marquee_overlay(
                                &painter,
                                sr,
                                egui::Color32::from_rgb(255, 255, 255),
                            );
                        }
                        PixelSelectDrag::Move {
                            src,
                            grab_offset,
                            dest,
                        } => {
                            let dx = (coord.x as i32 - grab_offset.0)
                                .clamp(0, canvas_w.saturating_sub(1) as i32)
                                as u32;
                            let dy = (coord.y as i32 - grab_offset.1)
                                .clamp(0, canvas_h.saturating_sub(1) as i32)
                                as u32;
                            *dest = PixelCoord::new(dx, dy);
                            let moved_rect = PixelRect::new(dest.x, dest.y, src.width, src.height)
                                .clamp_to(canvas_w, canvas_h)
                                .unwrap_or(*src);
                            let sr = pixel_rect_to_screen(
                                rect, camera_2d, canvas_w, canvas_h, moved_rect,
                            );
                            painter.rect_filled(
                                sr,
                                0.0,
                                egui::Color32::from_rgba_unmultiplied(255, 210, 90, 55),
                            );
                            draw_pixel_marquee_overlay(
                                &painter,
                                sr,
                                egui::Color32::from_rgb(255, 210, 90),
                            );
                        }
                    }
                    ui.ctx().data_mut(|d| d.insert_temp(sel_drag_id, drag));
                }
            }
            return;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            ui.ctx()
                .data_mut(|d| d.remove::<PixelSelectDrag>(sel_drag_id));
            if let Some(drag) = active_drag {
                match drag {
                    PixelSelectDrag::Marquee { anchor, current } => {
                        let end = response
                            .interact_pointer_pos()
                            .and_then(|p| {
                                pointer_to_clamped_pixel_coord(
                                    rect, camera_2d, canvas_w, canvas_h, p,
                                )
                            })
                            .unwrap_or(current);
                        scene.set_pixel_selection(
                            PixelRect::from_corners(anchor, end).clamp_to(canvas_w, canvas_h),
                        );
                    }
                    PixelSelectDrag::Move {
                        src,
                        grab_offset,
                        dest,
                    } => {
                        let final_dest = response
                            .interact_pointer_pos()
                            .and_then(|p| {
                                pointer_to_clamped_pixel_coord(
                                    rect, camera_2d, canvas_w, canvas_h, p,
                                )
                            })
                            .map(|c| {
                                PixelCoord::new(
                                    (c.x as i32 - grab_offset.0)
                                        .clamp(0, canvas_w.saturating_sub(1) as i32)
                                        as u32,
                                    (c.y as i32 - grab_offset.1)
                                        .clamp(0, canvas_h.saturating_sub(1) as i32)
                                        as u32,
                                )
                            })
                            .unwrap_or(dest);
                        if (final_dest.x != src.x || final_dest.y != src.y)
                            && crate::ui::exec_history_ok(
                                ui.ctx(),
                                history,
                                scene,
                                Command::MovePixelRect {
                                    node_id,
                                    frame: FrameIndex(active_frame),
                                    layer_id,
                                    src,
                                    dest: final_dest,
                                },
                            )
                        {
                            scene.set_pixel_selection(
                                PixelRect::new(final_dest.x, final_dest.y, src.width, src.height)
                                    .clamp_to(canvas_w, canvas_h),
                            );
                        }
                    }
                }
            }
            return;
        }
        if response.clicked_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                let inside = pointer_to_coord(pos)
                    .is_some_and(|c| scene.pixel_selection.is_some_and(|s| s.contains(c)));
                if !inside {
                    scene.set_pixel_selection(None);
                }
            }
        }
        return;
    }

    // Shape tools with live viewport preview (`Line`, `Rect`, `Circle`).
    if matches!(
        scene.pixel_tool,
        PixelTool::Line | PixelTool::Rect | PixelTool::Circle
    ) {
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.interact_pointer_pos() {
                *pixel_drag_start = pointer_to_coord(pos);
            }
            return;
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some(start), Some(pos)) = (*pixel_drag_start, response.interact_pointer_pos()) {
                if let Some(end) =
                    pointer_to_clamped_pixel_coord(rect, camera_2d, canvas_w, canvas_h, pos)
                {
                    let rgba = scene
                        .palette
                        .get(scene.active_color)
                        .map(|e| e.color)
                        .unwrap_or_else(|| tessel_core::Rgba8::rgba(255, 255, 255, 255));
                    let fill_col = egui::Color32::from_rgba_unmultiplied(
                        rgba.r,
                        rgba.g,
                        rgba.b,
                        rgba.a.clamp(120, 220),
                    );
                    let bounds = PixelRect::from_corners(start, end);
                    let too_large_for_per_pixel = scene.pixel_shape_filled && bounds.area() > 4096;
                    if too_large_for_per_pixel {
                        let sr = pixel_rect_to_screen(rect, camera_2d, canvas_w, canvas_h, bounds);
                        painter.rect_filled(sr, 0.0, fill_col.gamma_multiply(0.55));
                        draw_pixel_marquee_overlay(&painter, sr, fill_col);
                    } else {
                        let base_pts = pixel_shape_points(
                            scene.pixel_tool,
                            start,
                            end,
                            scene.pixel_shape_filled,
                        );
                        let mut preview_pts = std::collections::BTreeSet::new();
                        for p in base_pts {
                            for sym in pixel_ops::expand_symmetry(
                                p,
                                canvas_w,
                                canvas_h,
                                scene.pixel_symmetry,
                            ) {
                                preview_pts.insert(sym);
                            }
                        }
                        for p in preview_pts {
                            let sr = pixel_rect_to_screen(
                                rect,
                                camera_2d,
                                canvas_w,
                                canvas_h,
                                PixelRect::from_point(p),
                            );
                            painter.rect_filled(sr, 0.0, fill_col);
                        }
                    }
                }
            }
            return;
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            if let (Some(start), Some(pos)) =
                (pixel_drag_start.take(), response.interact_pointer_pos())
            {
                if let Some(end) =
                    pointer_to_clamped_pixel_coord(rect, camera_2d, canvas_w, canvas_h, pos)
                {
                    const MAX_UI_PIXEL_SHAPE_EDITS: usize = 16_384;
                    let bounds = PixelRect::from_corners(start, end);
                    let exceeds_filled_cap = scene.pixel_shape_filled
                        && match scene.pixel_tool {
                            PixelTool::Rect => bounds.area() > MAX_UI_PIXEL_SHAPE_EDITS as u64,
                            PixelTool::Circle => {
                                bounds.area() > (MAX_UI_PIXEL_SHAPE_EDITS as u64) * 2
                            }
                            _ => false,
                        };
                    if exceeds_filled_cap {
                        crate::ui::push_ui_error(
                            ui.ctx(),
                            format!(
                                "Pixel shape exceeds the {MAX_UI_PIXEL_SHAPE_EDITS}-pixel single-edit limit. Draw a smaller shape or use Bucket Fill."
                            ),
                        );
                        return;
                    }
                    let base_pts =
                        pixel_shape_points(scene.pixel_tool, start, end, scene.pixel_shape_filled);
                    if base_pts.len() > MAX_UI_PIXEL_SHAPE_EDITS {
                        crate::ui::push_ui_error(
                            ui.ctx(),
                            format!(
                                "Pixel shape ({} pixels) exceeds the {MAX_UI_PIXEL_SHAPE_EDITS}-pixel single-edit limit. Draw a smaller shape or use Bucket Fill.",
                                base_pts.len()
                            ),
                        );
                        return;
                    }
                    let mut unique = std::collections::BTreeSet::new();
                    for p in base_pts {
                        for sym in
                            pixel_ops::expand_symmetry(p, canvas_w, canvas_h, scene.pixel_symmetry)
                        {
                            if !unique.contains(&sym) && unique.len() >= MAX_UI_PIXEL_SHAPE_EDITS {
                                crate::ui::push_ui_error(
                                    ui.ctx(),
                                    format!(
                                        "Pixel shape with symmetry exceeds the {MAX_UI_PIXEL_SHAPE_EDITS}-pixel single-edit limit. Draw a smaller shape or disable symmetry."
                                    ),
                                );
                                return;
                            }
                            unique.insert(sym);
                        }
                    }
                    let edits: Vec<PixelEdit> = unique
                        .into_iter()
                        .map(|coord| PixelEdit {
                            coord,
                            color: Some(scene.active_color),
                        })
                        .collect();
                    if !edits.is_empty() {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::DrawPixels {
                                node_id,
                                frame: FrameIndex(active_frame),
                                layer_id,
                                edits,
                            },
                        );
                    }
                }
            }
            return;
        }
    }

    let primary_active = response.clicked_by(egui::PointerButton::Primary)
        || response.dragged_by(egui::PointerButton::Primary);
    if !primary_active {
        return;
    }

    let Some(pointer) = response.interact_pointer_pos() else {
        return;
    };
    let Some(coord) = pointer_to_coord(pointer) else {
        return;
    };

    let alt = ui.input(|i| i.modifiers.alt);
    if alt || scene.pixel_tool == PixelTool::Eyedropper {
        if let Some(sampled) = scene
            .pixel_canvases
            .get(&node_id)
            .and_then(|c| c.sample_active_pixel(coord))
        {
            scene.set_active_color(sampled);
        }
        return;
    }

    let edits = match scene.pixel_tool {
        PixelTool::Pencil | PixelTool::Line | PixelTool::Rect | PixelTool::Circle => {
            let brush_sz = if scene.pixel_tool == PixelTool::Pencil {
                scene.pixel_brush_size
            } else {
                1
            };
            let mut unique = std::collections::BTreeSet::new();
            for p in pixel_ops::brush_stamp_points(coord, brush_sz, canvas_w, canvas_h) {
                for c in pixel_ops::expand_symmetry(p, canvas_w, canvas_h, scene.pixel_symmetry) {
                    unique.insert(c);
                }
            }
            unique
                .into_iter()
                .map(|coord| PixelEdit {
                    coord,
                    color: Some(scene.active_color),
                })
                .collect::<Vec<_>>()
        }
        PixelTool::Eraser => {
            let mut unique = std::collections::BTreeSet::new();
            for p in
                pixel_ops::brush_stamp_points(coord, scene.pixel_brush_size, canvas_w, canvas_h)
            {
                for c in pixel_ops::expand_symmetry(p, canvas_w, canvas_h, scene.pixel_symmetry) {
                    unique.insert(c);
                }
            }
            unique
                .into_iter()
                .map(|coord| PixelEdit { coord, color: None })
                .collect::<Vec<_>>()
        }
        PixelTool::Fill => {
            if !response.clicked_by(egui::PointerButton::Primary) {
                return;
            }
            let already_same = scene
                .pixel_canvases
                .get(&node_id)
                .and_then(|c| c.frame(FrameIndex(active_frame)))
                .and_then(|f| f.layer(layer_id))
                .is_some_and(|layer| layer.get(coord) == Some(scene.active_color));
            if !already_same {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::FloodFillPixels {
                        node_id,
                        frame: FrameIndex(active_frame),
                        layer_id,
                        start: coord,
                        color: Some(scene.active_color),
                        global: scene.pixel_fill_global,
                    },
                );
            }
            return;
        }
        PixelTool::Eyedropper | PixelTool::Select => return,
    };

    if !edits.is_empty() {
        crate::ui::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::DrawPixels {
                node_id,
                frame: FrameIndex(active_frame),
                layer_id,
                edits,
            },
        );
    }
}
