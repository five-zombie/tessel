use egui::{Color32, CornerRadius, RichText, Stroke};
use tessel_core::{
    AppMode, Command, FrameIndex, HistoryStack, PaletteEntry, PaletteIndex, Rgba8, SceneState,
};

use crate::ui::icons::{self, ToolIcon};
use crate::ui::theme::tokens;

pub(super) fn show_palette_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Palette")
                .strong()
                .size(13.0)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::hud_icon_button(ui, ToolIcon::Add, "+ Color", false) {
                let next_raw = (1u8..=255).find(|&raw| {
                    PaletteIndex::new(raw)
                        .ok()
                        .is_some_and(|idx| scene.palette.get(idx).is_none())
                });
                if let Some(raw) = next_raw {
                    if let Ok(idx) = PaletteIndex::new(raw) {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetPaletteEntry {
                                index: idx,
                                entry: PaletteEntry::matte(
                                    format!("Custom {raw}"),
                                    Rgba8::rgb(180, 180, 190),
                                ),
                            },
                        );
                        scene.active_color = idx;
                    }
                }
            }
        });
    });
    ui.add_space(4.0);

    let entries: Vec<_> = scene
        .palette
        .iter()
        .map(|(idx, entry)| (*idx, entry.name.clone(), entry.color))
        .collect();

    // Compute column count from available width (24px cell + 6px gap = 30px per column,
    // leaving 12px slack for the vertical scrollbar) clamped to 5..=14 so resizing the
    // right sidebar reflows palette swatches smoothly without layout feedback.
    let cols = (((ui.available_width() - 12.0).max(150.0) + 6.0) / 30.0)
        .floor()
        .clamp(5.0, 14.0) as usize;
    egui::Grid::new("palette_swatches")
        .num_columns(cols)
        .min_col_width(24.0)
        .spacing(egui::vec2(6.0, 6.0))
        .show(ui, |ui| {
            for (i, (idx, name, rgba)) in entries.into_iter().enumerate() {
                let selected = scene.active_color == idx;
                let fill = Color32::from_rgba_unmultiplied(rgba.r, rgba.g, rgba.b, rgba.a);
                let stroke = if selected {
                    Stroke::new(2.0_f32, tokens::PRIMARY)
                } else {
                    Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT)
                };
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                ui.painter().rect(
                    rect,
                    CornerRadius::same(4),
                    fill,
                    stroke,
                    egui::StrokeKind::Inside,
                );
                if resp
                    .on_hover_text(format!("#{}: {}", idx.get(), name))
                    .clicked()
                {
                    scene.active_color = idx;
                }
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });

    if let Some(active_entry) = scene.palette.get(scene.active_color).cloned() {
        ui.add_space(6.0);
        let mut srgba = Color32::from_rgba_unmultiplied(
            active_entry.color.r,
            active_entry.color.g,
            active_entry.color.b,
            active_entry.color.a,
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Edit #{}: {}",
                    scene.active_color.get(),
                    active_entry.name
                ))
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
            );
            if ui.color_edit_button_srgba(&mut srgba).changed() {
                let mut updated = active_entry.clone();
                updated.color = Rgba8::rgba(srgba.r(), srgba.g(), srgba.b(), srgba.a());
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetPaletteEntry {
                        index: scene.active_color,
                        entry: updated,
                    },
                );
            }
        });
        if scene.active_mode != AppMode::Pixel {
            ui.add_space(4.0);
            egui::CollapsingHeader::new(
                RichText::new("Palette Material")
                    .size(11.5)
                    .color(tokens::ON_SURFACE),
            )
            .id_salt("palette_material_header")
            .default_open(false)
            .show(ui, |ui| {
                let active_idx = scene.active_color;
                if let Some(mut updated) = scene.palette.get(active_idx).cloned() {
                    let mut changed = false;
                    let mut dragging = false;
                    let mut drag_stopped = false;
                    for r in [
                        ui.add(
                            egui::Slider::new(&mut updated.roughness, 0.05..=1.0).text("Roughness"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.metallic, 0.0..=1.0).text("Metallic"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.emissive, 0.0..=20.0).text("Emissive"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.transmission, 0.0..=1.0)
                                .text("Transmission"),
                        ),
                        ui.add(egui::Slider::new(&mut updated.ior, 1.0..=2.5).text("IOR")),
                        ui.add(
                            egui::Slider::new(&mut updated.wrap_sss_strength, 0.0..=1.0)
                                .text("Wrap / SSS"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.fresnel_fade_power, 0.0..=8.0)
                                .text("Fresnel Fade"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.dissolve_threshold, 0.0..=1.0)
                                .text("Dissolve"),
                        ),
                        ui.add(
                            egui::Slider::new(&mut updated.dissolve_noise_scale, 0.5..=64.0)
                                .text("Dissolve Scale"),
                        ),
                    ] {
                        changed |= r.changed();
                        dragging |= r.dragged();
                        drag_stopped |= r.drag_stopped();
                    }
                    if changed || drag_stopped {
                        crate::ui::commit_debounced_command(
                            ui.ctx(),
                            egui::Id::new(("palette_material_debounce", active_idx)),
                            history,
                            scene,
                            changed,
                            dragging,
                            drag_stopped,
                            |s| {
                                s.palette.get(active_idx).cloned().map(|entry| {
                                    Command::SetPaletteEntry {
                                        index: active_idx,
                                        entry,
                                    }
                                })
                            },
                            Command::SetPaletteEntry {
                                index: active_idx,
                                entry: updated,
                            },
                        );
                    }
                }
            });
        }
    }
}

pub(super) fn show_pixel_layers_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Pixel Layers")
                .strong()
                .size(13.0)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(node_id) = scene.active_pixel_node() {
                if icons::hud_icon_button(ui, ToolIcon::Add, "+ Layer", false) {
                    let frame_idx = scene
                        .pixel_canvases
                        .get(&node_id)
                        .map(|c| c.active_frame)
                        .unwrap_or(0);
                    let layer_num = scene
                        .pixel_canvases
                        .get(&node_id)
                        .and_then(|c| c.frames.get(frame_idx))
                        .map(|f| f.layers.len() + 1)
                        .unwrap_or(1);
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::AddPixelLayer {
                            node_id,
                            frame: FrameIndex(frame_idx),
                            name: format!("Layer {layer_num}"),
                        },
                    );
                }
            }
        });
    });
    ui.add_space(4.0);

    let Some(node_id) = scene.active_pixel_node() else {
        ui.label(
            RichText::new("No pixel canvas yet. Create one below.")
                .size(11.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add_space(4.0);
        let size_id = egui::Id::new("new_canvas_size");
        let (mut w, mut h) = ui
            .ctx()
            .data_mut(|data| data.get_temp::<(u32, u32)>(size_id).unwrap_or((32, 32)));
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("W")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut w)
                    .range(1..=tessel_core::MAX_PIXEL_CANVAS_DIM)
                    .prefix("")
                    .suffix("px"),
            );
            ui.label(
                RichText::new("H")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut h)
                    .range(1..=tessel_core::MAX_PIXEL_CANVAS_DIM)
                    .prefix("")
                    .suffix("px"),
            );
        });
        ui.ctx().data_mut(|data| data.insert_temp(size_id, (w, h)));
        ui.add_space(4.0);
        let create_btn = egui::Button::new(
            RichText::new(format!("+ New Canvas ({w}×{h})"))
                .size(12.0)
                .color(tokens::ON_PRIMARY),
        )
        .fill(tokens::PRIMARY_CONTAINER)
        .corner_radius(egui::CornerRadius::same(4))
        .min_size(egui::vec2(ui.available_width(), 28.0));
        if ui.add(create_btn).clicked() {
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::CreatePixelCanvas {
                    name: format!("Sprite {w}x{h}"),
                    width: w,
                    height: h,
                },
            );
        }
        return;
    };

    if let Some((cur_w, cur_h)) = scene
        .pixel_canvases
        .get(&node_id)
        .map(|c| (c.width, c.height))
    {
        let draft_id = egui::Id::new(("pixel_resize_draft", scene.scene_uid(), node_id));
        let (last_w, last_h, mut draft_w, mut draft_h) = ui.ctx().data_mut(|data| {
            data.get_temp::<(u32, u32, u32, u32)>(draft_id)
                .unwrap_or((cur_w, cur_h, cur_w, cur_h))
        });
        if (last_w, last_h) != (cur_w, cur_h) {
            draft_w = cur_w;
            draft_h = cur_h;
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("W")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut draft_w)
                    .range(1..=tessel_core::MAX_PIXEL_CANVAS_DIM)
                    .suffix("px"),
            );
            ui.label(
                RichText::new("H")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut draft_h)
                    .range(1..=tessel_core::MAX_PIXEL_CANVAS_DIM)
                    .suffix("px"),
            );
            let changed = (draft_w, draft_h) != (cur_w, cur_h);
            let resize_btn =
                egui::Button::new(RichText::new("Resize").size(11.0).color(if changed {
                    tokens::ON_PRIMARY
                } else {
                    tokens::ON_SURFACE_VARIANT
                }))
                .fill(if changed {
                    tokens::PRIMARY_CONTAINER
                } else {
                    tokens::SURFACE_CONTAINER
                })
                .corner_radius(egui::CornerRadius::same(4));
            if ui.add_enabled(changed, resize_btn).clicked() {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::ResizePixelCanvas {
                        node_id,
                        width: draft_w,
                        height: draft_h,
                    },
                );
            }
        });
        ui.ctx()
            .data_mut(|data| data.insert_temp(draft_id, (cur_w, cur_h, draft_w, draft_h)));
        ui.add_space(4.0);
    }

    let snapshot = scene.pixel_canvases.get(&node_id).and_then(|c| {
        c.current_frame().map(|f| {
            (
                c.active_frame,
                f.active_layer,
                f.layers
                    .iter()
                    .enumerate()
                    .map(|(idx, l)| (idx, l.id, l.name.clone(), l.visible, l.opacity))
                    .collect::<Vec<_>>(),
            )
        })
    });

    if let Some((active_frame, active_layer, layers)) = snapshot {
        let layer_count = layers.len();
        if let Some((_, active_layer_id, _, _, active_opacity)) = layers.get(active_layer) {
            let mut opacity = active_opacity.clamp(0.0, 1.0);
            let active_layer_id = *active_layer_id;
            let op_resp = ui
                .add(
                    egui::Slider::new(&mut opacity, 0.0..=1.0)
                        .fixed_decimals(2)
                        .text("Opacity"),
                )
                .on_hover_text("Active layer opacity (0.0..=1.0)");
            if op_resp.changed() || op_resp.drag_stopped() {
                crate::ui::commit_debounced_command(
                    ui.ctx(),
                    egui::Id::new((
                        "pixel_layer_opacity_debounce",
                        node_id,
                        active_frame,
                        active_layer_id,
                    )),
                    history,
                    scene,
                    op_resp.changed(),
                    op_resp.dragged(),
                    op_resp.drag_stopped(),
                    |s| {
                        s.pixel_canvases
                            .get(&node_id)
                            .and_then(|c| c.frame(FrameIndex(active_frame)))
                            .and_then(|f| f.layer(active_layer_id))
                            .map(|l| Command::SetPixelLayerOpacity {
                                node_id,
                                frame: FrameIndex(active_frame),
                                layer_id: active_layer_id,
                                opacity: l.opacity,
                            })
                    },
                    Command::SetPixelLayerOpacity {
                        node_id,
                        frame: FrameIndex(active_frame),
                        layer_id: active_layer_id,
                        opacity,
                    },
                );
            }
            ui.add_space(4.0);
        }

        let rename_state_id = egui::Id::new(("pixel_layer_rename", scene.scene_uid(), node_id));
        let mut rename_state = ui
            .ctx()
            .data_mut(|d| {
                d.get_temp::<Option<(usize, tessel_core::LayerId, String)>>(rename_state_id)
            })
            .flatten();
        if rename_state.as_ref().is_some_and(|(rf, rlid, _)| {
            *rf != active_frame || !layers.iter().any(|(_, id, _, _, _)| id == rlid)
        }) {
            rename_state = None;
        }

        for (idx, layer_id, name, visible, _opacity) in layers.into_iter().rev() {
            ui.push_id(("pixel_layer_row", active_frame, layer_id), |ui| {
                ui.horizontal(|ui| {
                    let (vis_icon, vis_tip) = if visible {
                        (ToolIcon::EyeOpen, "Hide layer")
                    } else {
                        (ToolIcon::EyeClosed, "Show layer")
                    };
                    if icons::hud_icon_button(ui, vis_icon, vis_tip, false) {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetPixelLayerVisible {
                                node_id,
                                frame: FrameIndex(active_frame),
                                layer_id,
                                visible: !visible,
                            },
                        );
                    }

                    let is_renaming = rename_state
                        .as_ref()
                        .is_some_and(|(_, rlid, _)| *rlid == layer_id);
                    if is_renaming {
                        if let Some((_, _, ref mut draft)) = rename_state {
                            let edit_resp = ui.add(
                                egui::TextEdit::singleline(draft)
                                    .desired_width(92.0)
                                    .char_limit(64),
                            );
                            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                            if esc {
                                rename_state = None;
                            } else if enter || edit_resp.lost_focus() {
                                let trimmed = draft.trim().to_string();
                                if !trimmed.is_empty() && trimmed != name {
                                    crate::ui::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::RenamePixelLayer {
                                            node_id,
                                            frame: FrameIndex(active_frame),
                                            layer_id,
                                            name: trimmed,
                                        },
                                    );
                                }
                                rename_state = None;
                            }
                        }
                    } else {
                        let selected = idx == active_layer;
                        let lbl_resp = ui.selectable_label(selected, &name);
                        if lbl_resp.double_clicked() {
                            rename_state = Some((active_frame, layer_id, name.clone()));
                        } else if lbl_resp.clicked() && !selected {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SetActivePixelLayer {
                                    node_id,
                                    frame: FrameIndex(active_frame),
                                    layer_index: idx,
                                },
                            );
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(layer_count > 1, |ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text("Delete layer (undoable)")
                                .clicked()
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::DeletePixelLayer {
                                        node_id,
                                        frame: FrameIndex(active_frame),
                                        layer_id,
                                    },
                                );
                            }
                        });
                        ui.add_enabled_ui(idx > 0, |ui| {
                            if ui
                                .small_button("M")
                                .on_hover_text("Merge layer down into layer below (undoable)")
                                .clicked()
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::MergePixelLayerDown {
                                        node_id,
                                        frame: FrameIndex(active_frame),
                                        layer_id,
                                    },
                                );
                            }
                        });
                        ui.add_enabled_ui(idx > 0, |ui| {
                            if ui
                                .small_button("v")
                                .on_hover_text("Move layer down")
                                .clicked()
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::ReorderPixelLayer {
                                        node_id,
                                        frame: FrameIndex(active_frame),
                                        from_index: idx,
                                        to_index: idx - 1,
                                    },
                                );
                            }
                        });
                        ui.add_enabled_ui(idx + 1 < layer_count, |ui| {
                            if ui
                                .small_button("^")
                                .on_hover_text("Move layer up")
                                .clicked()
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::ReorderPixelLayer {
                                        node_id,
                                        frame: FrameIndex(active_frame),
                                        from_index: idx,
                                        to_index: idx + 1,
                                    },
                                );
                            }
                        });
                        if ui.small_button("R").on_hover_text("Rename layer").clicked() {
                            rename_state = Some((active_frame, layer_id, name.clone()));
                        }
                    });
                });
            });
        }
        ui.ctx()
            .data_mut(|d| d.insert_temp(rename_state_id, rename_state));
    }
}
