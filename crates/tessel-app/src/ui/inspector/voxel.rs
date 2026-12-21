use egui::RichText;
use tessel_core::{AppMode, Command, HistoryStack, NodeId, SceneState};

use crate::ui::icons::ToolIcon;
use crate::ui::theme::tokens;

#[derive(Debug, Clone, Copy)]
pub(super) struct VoxelVolumeOpsUiState {
    hollow_thickness: u32,
    mirror_copy: bool,
    replace_from: u8,
    flood_seed: [i32; 3],
    region_min: [i32; 3],
    region_max: [i32; 3],
    extrude_axis: tessel_core::VoxelAxis,
    extrude_distance: i32,
    move_offset: [i32; 3],
    move_copy: bool,
}

impl Default for VoxelVolumeOpsUiState {
    fn default() -> Self {
        Self {
            hollow_thickness: 1,
            mirror_copy: false,
            replace_from: 1,
            flood_seed: [0, 0, 0],
            region_min: [0, 0, 0],
            region_max: [3, 3, 3],
            extrude_axis: tessel_core::VoxelAxis::Y,
            extrude_distance: 2,
            move_offset: [2, 0, 0],
            move_copy: false,
        }
    }
}

pub(super) fn show_voxel_volume_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(node_id) = scene.active_voxel_node() else {
        ui.label(
            RichText::new("Select or create a Voxel Volume to inspect stats and volume tools.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    };
    let Some(vol) = scene.voxel_volumes.get(&node_id) else {
        return;
    };

    let voxel_count = vol.voxel_count();
    let chunk_count = vol.chunks().len();
    let bounds = vol.bounds();
    let span = tessel_core::voxel::ops::volume_span(vol);
    let used_colors = tessel_core::voxel::ops::volume_used_palette_count(vol);

    egui::Grid::new("voxel_volume_stats_grid")
        .num_columns(2)
        .spacing([8.0, 2.0])
        .show(ui, |ui| {
            ui.label(
                RichText::new("Voxels")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.label(
                RichText::new(format!("{voxel_count}"))
                    .monospace()
                    .size(11.0),
            );
            ui.end_row();

            ui.label(
                RichText::new("Chunks")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.label(
                RichText::new(format!("{chunk_count}"))
                    .monospace()
                    .size(11.0),
            );
            ui.end_row();

            ui.label(
                RichText::new("Colors")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.label(
                RichText::new(format!("{used_colors}"))
                    .monospace()
                    .size(11.0),
            );
            ui.end_row();

            ui.label(
                RichText::new("Bounds")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            if let Some((mn, mx)) = bounds {
                ui.label(
                    RichText::new(format!(
                        "[{},{},{}]..[{},{},{}]",
                        mn.x, mn.y, mn.z, mx.x, mx.y, mx.z
                    ))
                    .monospace()
                    .size(10.5),
                );
            } else {
                ui.label(
                    RichText::new("Empty")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
            }
            ui.end_row();

            ui.label(
                RichText::new("Span")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            if let Some([dx, dy, dz]) = span {
                ui.label(
                    RichText::new(format!("{dx} × {dy} × {dz}"))
                        .monospace()
                        .size(11.0),
                );
            } else {
                ui.label(RichText::new("0 × 0 × 0").monospace().size(11.0));
            }
            ui.end_row();
        });

    if let Some(s) = span {
        let max_dim = s[0].max(s[1]).max(s[2]);
        if max_dim > tessel_core::GREEDY_MESH_MAX_SPAN {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "⚠ Span ({max_dim}) exceeds Greedy Mesher limit ({}) — viewport mesh will render empty!",
                    tessel_core::GREEDY_MESH_MAX_SPAN
                ))
                .size(10.5)
                .color(tokens::ERROR),
            );
        } else if max_dim > tessel_core::VOX_MAX_DIM {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "⚠ Span ({max_dim}) exceeds MagicaVoxel .vox limit ({}) — .vox export unavailable.",
                    tessel_core::VOX_MAX_DIM
                ))
                .size(10.5)
                .color(egui::Color32::from_rgb(0xE5, 0x9C, 0x3C)),
            );
        }
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        RichText::new("Volume Operations")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    ui.add_space(3.0);

    let state_id = egui::Id::new(("tessel_dp3_voxel_ops_ui", scene.scene_uid(), node_id));
    let mut ops_ui = ui
        .ctx()
        .data(|d| d.get_temp::<VoxelVolumeOpsUiState>(state_id))
        .unwrap_or_default();

    // 1. Hollow Shell
    ui.horizontal(|ui| {
        ui.add(
            egui::DragValue::new(&mut ops_ui.hollow_thickness)
                .range(1..=8)
                .prefix("Wall "),
        )
        .on_hover_text("Outer shell wall thickness in voxels (1..=8)");
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Hollow Shell"))
            .on_hover_text("Erase interior voxels while keeping the outer shell")
            .clicked()
        {
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                let edits = tessel_core::voxel::ops::hollow_volume_edits(
                    v,
                    ops_ui.hollow_thickness,
                    tessel_core::MAX_VOXEL_OP_EDITS,
                );
                if !edits.is_empty() {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetVoxels { node_id, edits },
                    );
                }
            }
        }
    });

    // 2. Mirror Volume
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Mirror")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.checkbox(&mut ops_ui.mirror_copy, "Copy")
            .on_hover_text("Keep originals and mirror across origin (unchecked = flip in place)");
        for (lbl, axis) in [
            ("X", tessel_core::VoxelAxis::X),
            ("Y", tessel_core::VoxelAxis::Y),
            ("Z", tessel_core::VoxelAxis::Z),
        ] {
            if ui
                .add_enabled(voxel_count > 0, egui::Button::new(lbl))
                .clicked()
            {
                if let Some(v) = scene.voxel_volumes.get(&node_id) {
                    let edits = tessel_core::voxel::ops::mirror_volume_edits(
                        v,
                        axis,
                        ops_ui.mirror_copy,
                        None,
                        tessel_core::MAX_VOXEL_OP_EDITS,
                    );
                    if !edits.is_empty() {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                }
            }
        }
    });

    // 3. Rotate 90°
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Rotate 90°")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (lbl, axis) in [
            ("X", tessel_core::VoxelAxis::X),
            ("Y", tessel_core::VoxelAxis::Y),
            ("Z", tessel_core::VoxelAxis::Z),
        ] {
            if ui
                .add_enabled(voxel_count > 0, egui::Button::new(lbl))
                .on_hover_text(format!("Rotate volume +90° around {lbl} axis"))
                .clicked()
            {
                if let Some(v) = scene.voxel_volumes.get(&node_id) {
                    let edits = tessel_core::voxel::ops::rotate_volume_90_edits(
                        v,
                        axis,
                        1,
                        tessel_core::MAX_VOXEL_OP_EDITS,
                    );
                    if !edits.is_empty() {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                }
            }
        }
    });

    // 4. Replace Color
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Replace")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.replace_from)
                .range(1..=255)
                .prefix("#"),
        )
        .on_hover_text("Source palette slot index (1..=255)");
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("-> Active"))
            .on_hover_text("Replace all voxels of source slot with the active palette color")
            .clicked()
        {
            if let Ok(from_idx) = tessel_core::PaletteIndex::new(ops_ui.replace_from) {
                if let Some(v) = scene.voxel_volumes.get(&node_id) {
                    let edits = tessel_core::voxel::ops::replace_color_edits(
                        v,
                        from_idx,
                        Some(scene.active_color),
                        tessel_core::MAX_VOXEL_OP_EDITS,
                    );
                    if !edits.is_empty() {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                }
            }
        }
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Erase"))
            .on_hover_text("Erase all voxels using the source palette slot")
            .clicked()
        {
            if let Ok(from_idx) = tessel_core::PaletteIndex::new(ops_ui.replace_from) {
                if let Some(v) = scene.voxel_volumes.get(&node_id) {
                    let edits = tessel_core::voxel::ops::replace_color_edits(
                        v,
                        from_idx,
                        None,
                        tessel_core::MAX_VOXEL_OP_EDITS,
                    );
                    if !edits.is_empty() {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                }
            }
        }
    });

    ui.add_space(4.0);
    // 5. Flood Fill 3D (`VX-05`)
    ui.label(
        RichText::new("Flood Fill 3D")
            .size(11.0)
            .strong()
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut ops_ui.flood_seed[0])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("X "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.flood_seed[1])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Y "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.flood_seed[2])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Z "),
        );
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Fill Active").small())
            .on_hover_text("6-connected 3D flood fill from seed with active palette color")
            .clicked()
        {
            let seed = tessel_core::VoxelCoord::new(
                ops_ui.flood_seed[0],
                ops_ui.flood_seed[1],
                ops_ui.flood_seed[2],
            );
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                let edits = tessel_core::voxel::ops::flood_fill_3d_edits(
                    v,
                    seed,
                    Some(scene.active_color),
                    tessel_core::MAX_VOXEL_OP_EDITS,
                );
                if edits.is_empty() {
                    crate::ui::push_ui_error(
                        ui.ctx(),
                        "Flood Fill 3D produced no edits (seed already matches color or is outside volume bounds).",
                    );
                } else {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetVoxels { node_id, edits },
                    );
                }
            }
        }
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Erase").small())
            .on_hover_text("6-connected 3D flood erase starting at seed")
            .clicked()
        {
            let seed = tessel_core::VoxelCoord::new(
                ops_ui.flood_seed[0],
                ops_ui.flood_seed[1],
                ops_ui.flood_seed[2],
            );
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                let edits = tessel_core::voxel::ops::flood_fill_3d_edits(
                    v,
                    seed,
                    None,
                    tessel_core::MAX_VOXEL_OP_EDITS,
                );
                if edits.is_empty() {
                    crate::ui::push_ui_error(
                        ui.ctx(),
                        "Flood Fill 3D erase produced no edits (seed voxel is already empty).",
                    );
                } else {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetVoxels { node_id, edits },
                    );
                }
            }
        }
    });

    ui.add_space(4.0);
    // 6. Region AABB (shared by Extrude Region & Move / Copy Region, `VX-05`)
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Region Bounds")
                .size(11.0)
                .strong()
                .color(tokens::ON_SURFACE),
        );
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Fit Bounds").small())
            .on_hover_text("Populate Region Min/Max from occupied volume bounds")
            .clicked()
        {
            if let Some((mn, mx)) = scene.voxel_volumes.get(&node_id).and_then(|v| v.bounds()) {
                ops_ui.region_min = [mn.x, mn.y, mn.z];
                ops_ui.region_max = [mx.x, mx.y, mx.z];
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Min")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_min[0])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("X "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_min[1])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Y "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_min[2])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Z "),
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Max")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_max[0])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("X "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_max[1])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Y "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.region_max[2])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("Z "),
        );
    });

    // 6a. Extrude Region (`VX-05`)
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Extrude")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (lbl, axis) in [
            ("X", tessel_core::VoxelAxis::X),
            ("Y", tessel_core::VoxelAxis::Y),
            ("Z", tessel_core::VoxelAxis::Z),
        ] {
            if ui
                .selectable_label(ops_ui.extrude_axis == axis, lbl)
                .clicked()
            {
                ops_ui.extrude_axis = axis;
            }
        }
        let prev_dist = ops_ui.extrude_distance;
        if ui
            .add(
                egui::DragValue::new(&mut ops_ui.extrude_distance)
                    .range(-64..=64)
                    .prefix("Dist "),
            )
            .on_hover_text("Extrude distance in voxels (-64..=64, non-zero)")
            .changed()
            && ops_ui.extrude_distance == 0
        {
            ops_ui.extrude_distance = if prev_dist > 0 { -1 } else { 1 };
        }
        if ops_ui.extrude_distance == 0 {
            ops_ui.extrude_distance = 1;
        }
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Extrude").small())
            .on_hover_text("Extrude the leading face of occupied voxels inside Region Bounds")
            .clicked()
        {
            let min = tessel_core::VoxelCoord::new(
                ops_ui.region_min[0],
                ops_ui.region_min[1],
                ops_ui.region_min[2],
            );
            let max = tessel_core::VoxelCoord::new(
                ops_ui.region_max[0],
                ops_ui.region_max[1],
                ops_ui.region_max[2],
            );
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                match tessel_core::extrude_region_edits(
                    v,
                    min,
                    max,
                    ops_ui.extrude_axis,
                    ops_ui.extrude_distance,
                    tessel_core::MAX_VOXEL_OP_EDITS,
                ) {
                    Ok(edits) if !edits.is_empty() => {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                    Ok(_) => {
                        crate::ui::push_ui_error(
                            ui.ctx(),
                            "Extrude Region produced no edits (no occupied voxels inside region).",
                        );
                    }
                    Err(err) => {
                        crate::ui::push_ui_error(ui.ctx(), format!("Extrude Region failed: {err}"));
                    }
                }
            }
        }
    });

    // 6b. Move / Copy Region (`VX-05`)
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Move/Copy")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.move_offset[0])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("dX "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.move_offset[1])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("dY "),
        );
        ui.add(
            egui::DragValue::new(&mut ops_ui.move_offset[2])
                .range(-tessel_core::MAX_VOXEL_COORD_ABS..=tessel_core::MAX_VOXEL_COORD_ABS)
                .prefix("dZ "),
        );
        ui.checkbox(&mut ops_ui.move_copy, "Copy")
            .on_hover_text("Keep original voxels (unchecked = move region)");
        if ui
            .add_enabled(voxel_count > 0, egui::Button::new("Apply").small())
            .on_hover_text("Move or copy occupied voxels inside Region Bounds by offset")
            .clicked()
        {
            let min = tessel_core::VoxelCoord::new(
                ops_ui.region_min[0],
                ops_ui.region_min[1],
                ops_ui.region_min[2],
            );
            let max = tessel_core::VoxelCoord::new(
                ops_ui.region_max[0],
                ops_ui.region_max[1],
                ops_ui.region_max[2],
            );
            let offset = tessel_core::VoxelCoord::new(
                ops_ui.move_offset[0],
                ops_ui.move_offset[1],
                ops_ui.move_offset[2],
            );
            if let Some(v) = scene.voxel_volumes.get(&node_id) {
                match tessel_core::move_or_copy_region_edits(
                    v,
                    min,
                    max,
                    offset,
                    ops_ui.move_copy,
                    tessel_core::MAX_VOXEL_OP_EDITS,
                ) {
                    Ok(edits) if !edits.is_empty() => {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetVoxels { node_id, edits },
                        );
                    }
                    Ok(_) => {
                        crate::ui::push_ui_error(
                            ui.ctx(),
                            "Move/Copy Region produced no edits (empty region or zero offset).",
                        );
                    }
                    Err(err) => {
                        crate::ui::push_ui_error(
                            ui.ctx(),
                            format!("Move/Copy Region failed: {err}"),
                        );
                    }
                }
            }
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, ops_ui));

    // 5. Voxel Flipbook / Frame-Swap Animation (`RV-02`)
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        RichText::new("Voxel Flipbook / Frame-Swap")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    ui.add_space(3.0);

    // Tick ephemeral preview playback only when not locked in read-only View Renderer (`D25-01`).
    let dt = ui.input(|i| i.stable_dt);
    if let Some(period_ms) = tick_voxel_flipbook_preview(scene, node_id, dt) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(period_ms));
    }

    let (fb_frame_count, fb_active, mut fb_fps, mut fb_looping, fb_playing, fb_names) = scene
        .voxel_flipbooks
        .get(&node_id)
        .map(|fb| {
            (
                fb.frames.len(),
                fb.active_frame,
                fb.fps,
                fb.looping,
                fb.playing,
                fb.frames
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (i, f.name.clone()))
                    .collect::<Vec<_>>(),
            )
        })
        .unwrap_or_else(|| (1, 0, 8.0, true, false, vec![(0, "Frame 1".to_string())]));

    ui.horizontal_wrapped(|ui| {
        if ui
            .small_button("+ Empty")
            .on_hover_text("Add a blank voxel flipbook frame")
            .clicked()
        {
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddVoxelFlipbookFrame {
                    node_id,
                    name: None,
                    duplicate_current: false,
                },
            );
        }
        if ui
            .small_button("+ Dup")
            .on_hover_text("Duplicate current voxel frame into a new flipbook frame")
            .clicked()
        {
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddVoxelFlipbookFrame {
                    node_id,
                    name: None,
                    duplicate_current: true,
                },
            );
        }
        if ui
            .add_enabled(fb_frame_count > 1, egui::Button::new("Del Frame").small())
            .on_hover_text("Remove the active flipbook frame")
            .clicked()
        {
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::RemoveVoxelFlipbookFrame {
                    node_id,
                    frame_index: fb_active,
                },
            );
        }
        if ui
            .add_enabled(
                fb_frame_count > 1,
                egui::Button::new(if fb_playing { "Stop" } else { "Play" }).small(),
            )
            .on_hover_text("Preview stop-motion voxel flipbook animation")
            .clicked()
        {
            if let Some(fb) = scene.voxel_flipbooks.get_mut(&node_id) {
                fb.playing = !fb.playing;
                fb.playback_accum_secs = 0.0;
                if fb.playing {
                    ui.ctx().request_repaint();
                }
            }
        }
    });

    if fb_frame_count > 1 {
        ui.horizontal_wrapped(|ui| {
            for (idx, fname) in &fb_names {
                if ui
                    .selectable_label(*idx == fb_active, format!("{} ({})", idx + 1, fname))
                    .clicked()
                    && *idx != fb_active
                {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetVoxelFlipbookFrame {
                            node_id,
                            frame_index: *idx,
                        },
                    );
                }
            }
        });
        let fps_resp = ui
            .horizontal(|ui| {
                let r1 = ui.add(
                    egui::DragValue::new(&mut fb_fps)
                        .speed(0.5)
                        .range(
                            tessel_core::MIN_VOXEL_FLIPBOOK_FPS
                                ..=tessel_core::MAX_VOXEL_FLIPBOOK_FPS,
                        )
                        .prefix("FPS "),
                );
                let r2 = ui.checkbox(&mut fb_looping, "Loop");
                r1.changed() || r2.changed()
            })
            .inner;
        if fps_resp {
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetVoxelFlipbookFps {
                    node_id,
                    fps: fb_fps,
                    looping: fb_looping,
                },
            );
        }
    }

    // 6. Rigid Voxel Rig Auto-Split shortcut when a CharacterRig exists (`RV-02`).
    if scene
        .character_rig
        .as_ref()
        .is_some_and(|r| !r.bones.is_empty())
    {
        ui.add_space(4.0);
        if ui
            .add_enabled(
                voxel_count > 0,
                egui::Button::new("Auto-Split by Rig (Rigid Parts)").small(),
            )
            .on_hover_text(
                "Split this VoxelVolume into per-bone rigid child VoxelVolume parts bound to the active CharacterRig",
            )
            .clicked()
        {
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SplitVoxelVolumeByRig {
                    node_id,
                    regions: Vec::new(),
                    hide_source: true,
                },
            );
        }
    }
}

pub(super) fn show_voxel_convert_to_lowpoly_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(voxel_node_id) = scene.active_voxel_node() else {
        ui.label(
            RichText::new("Select a Voxel Volume to convert to a Low-Poly mesh.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    };

    let mut vox_cfg = crate::ui::get_voxel_convert_settings(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Mode")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (lbl, mode) in [
            ("Greedy", tessel_core::VoxelRemeshMode::Greedy),
            (
                "Dual Contouring",
                tessel_core::VoxelRemeshMode::DualContouring,
            ),
            ("Laplacian", tessel_core::VoxelRemeshMode::Laplacian),
        ] {
            if ui
                .selectable_label(vox_cfg.remesh.mode == mode, lbl)
                .clicked()
            {
                vox_cfg.remesh.mode = mode;
            }
        }
    });

    if vox_cfg.remesh.mode != tessel_core::VoxelRemeshMode::Greedy {
        let mut iters = vox_cfg.remesh.effective_smooth_iterations();
        if ui
            .add(
                egui::Slider::new(
                    &mut iters,
                    0..=tessel_core::MAX_VOXEL_REMESH_SMOOTH_ITERATIONS,
                )
                .text("Smooth Iters"),
            )
            .changed()
        {
            vox_cfg.remesh.smooth_iterations = Some(iters);
        }
        ui.add(
            egui::Slider::new(&mut vox_cfg.remesh.smooth_strength, 0.0..=1.0)
                .fixed_decimals(2)
                .text("Strength"),
        );
        ui.checkbox(
            &mut vox_cfg.remesh.preserve_volume,
            "Preserve Volume (Taubin)",
        );
        if vox_cfg.remesh.mode == tessel_core::VoxelRemeshMode::DualContouring {
            ui.checkbox(&mut vox_cfg.remesh.sharp_features, "Sharp Features (QEF)")
                .on_hover_text("Preserve crisp creases and edges during Dual Contouring");
            if vox_cfg.remesh.sharp_features {
                ui.add(
                    egui::Slider::new(&mut vox_cfg.remesh.qef_threshold, 1e-4..=1.0)
                        .logarithmic(true)
                        .fixed_decimals(4)
                        .text("QEF Threshold"),
                );
            }
        }
    }

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Shading")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (lbl, val) in [
            ("Auto", None),
            ("Smooth", Some(true)),
            ("Flat", Some(false)),
        ] {
            if ui
                .selectable_label(vox_cfg.remesh.smooth_shading == val, lbl)
                .clicked()
            {
                vox_cfg.remesh.smooth_shading = val;
            }
        }
    });

    let mut auto_smooth_enabled = vox_cfg.remesh.auto_smooth_angle_deg.is_some();
    if ui
        .checkbox(&mut auto_smooth_enabled, "Auto-Smooth Angle")
        .changed()
    {
        vox_cfg.remesh.auto_smooth_angle_deg = if auto_smooth_enabled {
            Some(45.0)
        } else {
            None
        };
    }
    if let Some(ref mut deg) = vox_cfg.remesh.auto_smooth_angle_deg {
        ui.add(egui::Slider::new(deg, 0.0..=180.0).suffix("°"));
    }

    crate::ui::set_voxel_convert_settings(ui.ctx(), vox_cfg);

    ui.add_space(6.0);
    if ui
        .button(format!(
            "{} Convert to Low-Poly Mesh",
            ToolIcon::ToMesh.glyph()
        ))
        .clicked()
    {
        if let Some(vol) = scene.voxel_volumes.get(&voxel_node_id) {
            let report = tessel_core::evaluate_voxel_remesh_guard(vol, &vox_cfg.remesh, None);
            if crate::ui::report_polyguard_warnings(ui.ctx(), &report) {
                return;
            }
        }
        crate::ui::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::Transaction(vec![
                Command::ConvertVoxelToLowPoly {
                    voxel_node_id,
                    name: "LowPoly Mesh".into(),
                    remesh: vox_cfg.remesh,
                },
                Command::SetMode(AppMode::LowPoly),
            ]),
        );
    }
}

/// Advances ephemeral voxel flipbook preview playback when the scene is NOT locked in
/// read-only `View Renderer` mode (`D25-01`). Returns an optional repaint delay in milliseconds.
pub(super) fn tick_voxel_flipbook_preview(
    scene: &mut SceneState,
    node_id: NodeId,
    dt: f32,
) -> Option<u64> {
    if scene.is_view_renderer_locked() {
        return None;
    }
    let mut repaint_ms: Option<u64> = None;
    let next_preview_frame = scene.voxel_flipbooks.get_mut(&node_id).and_then(|fb| {
        let next = fb.advance_playback(dt);
        if fb.playing && fb.frames.len() > 1 {
            let period_ms = (1000.0 / fb.clamped_fps()).clamp(16.0, 500.0) as u64;
            repaint_ms = Some(period_ms.min(33));
        }
        next
    });
    if let Some(next_idx) = next_preview_frame {
        if let Some(cur_vol) = scene.voxel_volumes.get(&node_id).cloned() {
            if let Some(fb) = scene.voxel_flipbooks.get_mut(&node_id) {
                if let Some(cur_f) = fb.frames.get_mut(fb.active_frame) {
                    cur_f.volume = cur_vol;
                }
                if let Some(target_f) = fb.frames.get(next_idx) {
                    let swapped = target_f.volume.clone();
                    fb.active_frame = next_idx;
                    scene.voxel_volumes.insert(node_id, swapped);
                    scene.mark_modified();
                }
            }
        }
    }
    repaint_ms
}
