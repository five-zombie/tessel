use std::path::Path;

use egui::RichText;
use tessel_core::{
    AppMode, CameraBookmark, Command, EnvironmentSettings, HistoryStack, LightingSettings,
    LookDevPreset, NodeId, PostProcessSettings, SceneState, SumieSettings, ViewportShadingMode,
};

use super::outliner::{create_outliner_light_command, outliner_icon_button};
use super::{get_active_reference_plane_root, InspectorCameraRefs};
use crate::ui::color_edit_srgb_f32;
use crate::ui::icons::{self, ToolIcon};
use crate::ui::theme::tokens;

pub(super) fn show_sumie_style_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Ink & Paper")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset Sumi-e style to defaults")
                .clicked()
            {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetSumieSettings(SumieSettings::default()),
                );
            }
        });
    });

    let mut sumie = scene.sumie;
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Ink Color")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        track(color_edit_srgb_f32(ui, &mut sumie.ink_color));
    });
    track(
        ui.add(
            egui::Slider::new(&mut sumie.outline_width, 0.0..=0.06)
                .step_by(0.001)
                .text("Outline Width"),
        ),
    );
    track(
        ui.add(
            egui::Slider::new(&mut sumie.outline_distance_scale, 0.0..=0.5)
                .step_by(0.005)
                .text("Outline Dist Scale"),
        ),
    );
    track(ui.add(egui::Slider::new(&mut sumie.paper_grain, 0.0..=0.25).text("Paper Grain")));
    track(ui.add(egui::Slider::new(&mut sumie.paper_grain_scale, 2.0..=120.0).text("Grain Scale")));
    track(ui.add(egui::Slider::new(&mut sumie.ink_rim_strength, 0.0..=1.0).text("Ink Rim")));
    track(ui.add(egui::Slider::new(&mut sumie.ink_rim_power, 0.5..=8.0).text("Rim Power")));
    track(ui.add(egui::Slider::new(&mut sumie.specular_strength, 0.0..=0.6).text("Specular Step")));
    let r_lo = ui.add(
        egui::Slider::new(&mut sumie.band_thresholds[0], 0.0..=1.0)
            .step_by(0.01)
            .text("Band Low"),
    );
    if r_lo.changed() && sumie.band_thresholds[0] > sumie.band_thresholds[1] {
        sumie.band_thresholds[1] = sumie.band_thresholds[0];
    }
    track(r_lo);
    let r_hi = ui.add(
        egui::Slider::new(&mut sumie.band_thresholds[1], 0.0..=1.0)
            .step_by(0.01)
            .text("Band High"),
    );
    if r_hi.changed() && sumie.band_thresholds[1] < sumie.band_thresholds[0] {
        sumie.band_thresholds[0] = sumie.band_thresholds[1];
    }
    track(r_hi);

    if changed || drag_stopped {
        crate::ui::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("sumie_style_debounce"),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| Some(Command::SetSumieSettings(s.sumie)),
            Command::SetSumieSettings(sumie),
        );
    }
}

pub(super) fn show_camera_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    cameras: InspectorCameraRefs<'_>,
) {
    // 1. Viewport Camera
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Viewport Camera")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset viewport camera to default")
                .clicked()
            {
                *cameras.camera_3d_target = Some(tessel_render::OrbitCamera::new());
            }
            if ui
                .small_button("Focus")
                .on_hover_text("Frame selected object or full scene (F)")
                .clicked()
            {
                let mut goal = *cameras.camera_3d;
                crate::ui::viewport::focus_camera_on_selection_or_scene(scene, &mut goal);
                *cameras.camera_3d_target = Some(goal);
            }
        });
    });

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Projection")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        if ui
            .selectable_label(!cameras.camera_3d.orthographic, "Persp")
            .clicked()
        {
            cameras.camera_3d.set_orthographic(false);
            *cameras.camera_3d_target = None;
        }
        if ui
            .selectable_label(cameras.camera_3d.orthographic, "Ortho")
            .clicked()
        {
            cameras.camera_3d.set_orthographic(true);
            *cameras.camera_3d_target = None;
        }
    });

    if !cameras.camera_3d.orthographic {
        let mut fov_deg = cameras
            .camera_3d
            .fov_y_radians
            .to_degrees()
            .clamp(15.0, 110.0);
        if ui
            .add(
                egui::Slider::new(&mut fov_deg, 15.0..=110.0)
                    .text("FOV")
                    .suffix("°"),
            )
            .changed()
            && fov_deg.is_finite()
        {
            cameras.camera_3d.fov_y_radians = fov_deg.to_radians();
            *cameras.camera_3d_target = None;
        }
    }

    let mut vp_dist = cameras.camera_3d.distance.clamp(
        tessel_render::MIN_CAMERA_DISTANCE,
        tessel_render::MAX_CAMERA_DISTANCE,
    );
    if ui
        .add(
            egui::Slider::new(
                &mut vp_dist,
                tessel_render::MIN_CAMERA_DISTANCE..=tessel_render::MAX_CAMERA_DISTANCE,
            )
            .logarithmic(true)
            .text("Distance")
            .suffix("m"),
        )
        .changed()
    {
        cameras.camera_3d.set_distance(vp_dist);
        *cameras.camera_3d_target = None;
    }

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Target")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut t = cameras.camera_3d.target;
        let rx = ui.add(egui::DragValue::new(&mut t.x).speed(0.1).prefix("X "));
        let ry = ui.add(egui::DragValue::new(&mut t.y).speed(0.1).prefix("Y "));
        let rz = ui.add(egui::DragValue::new(&mut t.z).speed(0.1).prefix("Z "));
        if (rx.changed() || ry.changed() || rz.changed()) && t.is_finite() {
            cameras.camera_3d.target = t;
            *cameras.camera_3d_target = None;
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // 2. Scene Camera (Projector)
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Scene Camera")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset Scene Camera gizmo to default")
                .clicked()
            {
                *cameras.showcase_camera_target =
                    Some(tessel_render::OrbitCamera::default_showcase());
            }
            if ui
                .small_button("Snap View")
                .on_hover_text("Align viewport to Scene Camera")
                .clicked()
            {
                *cameras.camera_3d_target = Some(*cameras.showcase_camera);
            }
        });
    });

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Projection")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        if ui
            .selectable_label(!cameras.showcase_camera.orthographic, "Persp")
            .clicked()
        {
            cameras.showcase_camera.set_orthographic(false);
            *cameras.showcase_camera_target = None;
        }
        if ui
            .selectable_label(cameras.showcase_camera.orthographic, "Ortho")
            .clicked()
        {
            cameras.showcase_camera.set_orthographic(true);
            *cameras.showcase_camera_target = None;
        }
    });

    if !cameras.showcase_camera.orthographic {
        let mut sc_fov = cameras
            .showcase_camera
            .fov_y_radians
            .to_degrees()
            .clamp(15.0, 110.0);
        if ui
            .add(
                egui::Slider::new(&mut sc_fov, 15.0..=110.0)
                    .text("FOV")
                    .suffix("°"),
            )
            .changed()
            && sc_fov.is_finite()
        {
            cameras.showcase_camera.fov_y_radians = sc_fov.to_radians();
            *cameras.showcase_camera_target = None;
        }
    }

    let mut sc_dist = cameras.showcase_camera.distance.clamp(
        tessel_render::MIN_CAMERA_DISTANCE,
        tessel_render::MAX_CAMERA_DISTANCE,
    );
    if ui
        .add(
            egui::Slider::new(
                &mut sc_dist,
                tessel_render::MIN_CAMERA_DISTANCE..=tessel_render::MAX_CAMERA_DISTANCE,
            )
            .logarithmic(true)
            .text("Distance")
            .suffix("m"),
        )
        .changed()
    {
        cameras.showcase_camera.set_distance(sc_dist);
        *cameras.showcase_camera_target = None;
    }

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Target")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut t = cameras.showcase_camera.target;
        let rx = ui.add(egui::DragValue::new(&mut t.x).speed(0.1).prefix("X "));
        let ry = ui.add(egui::DragValue::new(&mut t.y).speed(0.1).prefix("Y "));
        let rz = ui.add(egui::DragValue::new(&mut t.z).speed(0.1).prefix("Z "));
        if (rx.changed() || ry.changed() || rz.changed()) && t.is_finite() {
            cameras.showcase_camera.target = t;
            *cameras.showcase_camera_target = None;
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    show_camera_bookmarks_section(ui, scene, history, cameras);
}

pub(super) fn show_camera_bookmarks_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    cameras: InspectorCameraRefs<'_>,
) {
    ui.label(
        RichText::new("Camera Bookmarks")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    let draft_id = egui::Id::new(("camera_bookmark_draft_name", scene.scene_uid()));
    let mut draft_name = ui
        .ctx()
        .data(|d| d.get_temp::<String>(draft_id))
        .unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut draft_name)
                .desired_width(130.0)
                .hint_text("Bookmark name"),
        );
        if ui
            .small_button("Save")
            .on_hover_text("Save current viewport camera as bookmark")
            .clicked()
        {
            let name = if draft_name.trim().is_empty() {
                format!("View {}", scene.camera_bookmarks.len() + 1)
            } else {
                draft_name.trim().to_string()
            };
            let bookmark = CameraBookmark {
                name,
                target: cameras.camera_3d.target.to_array(),
                yaw: cameras.camera_3d.yaw,
                pitch: cameras.camera_3d.pitch,
                distance: cameras
                    .camera_3d
                    .distance
                    .max(tessel_render::MIN_CAMERA_DISTANCE),
            };
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SaveCameraBookmark { bookmark },
            );
            draft_name.clear();
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(draft_id, draft_name));

    if scene.camera_bookmarks.is_empty() {
        ui.label(
            RichText::new("No saved bookmarks.")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    }

    let mut delete_idx: Option<usize> = None;
    for (idx, bm) in scene.camera_bookmarks.iter().enumerate() {
        ui.push_id(idx, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .button(&bm.name)
                    .on_hover_text("Jump viewport camera to bookmark")
                    .clicked()
                    && bm.target.iter().all(|v| v.is_finite())
                    && bm.yaw.is_finite()
                    && bm.pitch.is_finite()
                    && bm.distance.is_finite()
                {
                    let mut goal = *cameras.camera_3d;
                    goal.target = glam::Vec3::from_array(bm.target);
                    goal.yaw = bm.yaw;
                    goal.pitch = bm.pitch;
                    goal.set_distance(bm.distance.max(tessel_render::MIN_CAMERA_DISTANCE));
                    *cameras.camera_3d_target = Some(goal);
                }
                if ui
                    .small_button("×")
                    .on_hover_text("Delete bookmark")
                    .clicked()
                {
                    delete_idx = Some(idx);
                }
            });
        });
    }
    if let Some(idx) = delete_idx {
        crate::ui::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::DeleteCameraBookmark { index: idx },
        );
    }
}

pub(super) fn lookdev_preset_label(preset: LookDevPreset) -> &'static str {
    match preset {
        LookDevPreset::Daylight => "Daylight",
        LookDevPreset::Night => "Night",
        LookDevPreset::Indoor => "Indoor",
        LookDevPreset::Sunset => "Sunset",
    }
}

pub(super) fn show_selected_light_properties_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    let Some(mut light) = scene.scene_lights.get(&node_id).copied() else {
        return;
    };
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Light Properties")
                .strong()
                .size(12.0)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::hud_icon_button(ui, ToolIcon::Reset, "Reset light properties", false) {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::UpdateLightNode {
                        node_id,
                        light: tessel_core::SceneLight::default_for_kind(light.kind),
                    },
                );
            }
        });
    });

    if ui.checkbox(&mut light.enabled, "Enabled").changed() {
        crate::ui::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::UpdateLightNode { node_id, light },
        );
    }

    let mut kind_changed = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Kind")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        egui::ComboBox::from_id_salt(("light_kind_combo", node_id))
            .width(96.0)
            .selected_text(light.kind.label())
            .show_ui(ui, |ui| {
                for candidate in tessel_core::SceneLightKind::ALL {
                    if ui
                        .selectable_label(light.kind == candidate, candidate.label())
                        .clicked()
                        && light.kind != candidate
                    {
                        light.kind = candidate;
                        kind_changed = true;
                    }
                }
            });
    });
    if kind_changed {
        crate::ui::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::UpdateLightNode { node_id, light },
        );
    }

    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Color")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut rgb = [
            light.color[0].clamp(0.0, 1.0),
            light.color[1].clamp(0.0, 1.0),
            light.color[2].clamp(0.0, 1.0),
        ];
        let r_col = color_edit_srgb_f32(ui, &mut rgb);
        if r_col.changed() {
            light.color = rgb;
        }
        track(r_col);
    });
    track(ui.add(egui::Slider::new(&mut light.intensity, 0.0..=50.0).text("Intensity")));
    if matches!(
        light.kind,
        tessel_core::SceneLightKind::Point | tessel_core::SceneLightKind::Spot
    ) {
        track(
            ui.add(
                egui::Slider::new(&mut light.range, 0.05..=500.0)
                    .logarithmic(true)
                    .text("Range (m)"),
            ),
        );
    }
    if light.kind == tessel_core::SceneLightKind::Spot {
        let r_inner =
            ui.add(egui::Slider::new(&mut light.inner_cone_deg, 0.0..=89.0).text("Inner Cone °"));
        if r_inner.changed() && light.inner_cone_deg > light.outer_cone_deg {
            light.outer_cone_deg = light.inner_cone_deg.clamp(1.0, 89.5);
        }
        track(r_inner);
        let r_outer =
            ui.add(egui::Slider::new(&mut light.outer_cone_deg, 1.0..=89.5).text("Outer Cone °"));
        if r_outer.changed() && light.inner_cone_deg > light.outer_cone_deg {
            light.inner_cone_deg = light.outer_cone_deg.min(89.0);
        }
        track(r_outer);
    }

    if changed || drag_stopped {
        crate::ui::commit_debounced_command(
            ui.ctx(),
            egui::Id::new(("scene_light_props_debounce", node_id)),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| {
                s.scene_lights
                    .get(&node_id)
                    .copied()
                    .map(|l| Command::UpdateLightNode { node_id, light: l })
            },
            Command::UpdateLightNode { node_id, light },
        );
    }
}

pub(super) fn show_scene_lights_subsection(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let (_, active_count) = tessel_core::select_active_scene_lights(scene);
    let at_cap = scene.scene_lights.len() >= tessel_core::MAX_SCENE_LIGHT_NODES;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "Scene Lights ({active_count}/{})",
                tessel_core::MAX_ACTIVE_SCENE_LIGHTS
            ))
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
        );
    });
    ui.horizontal(|ui| {
        ui.add_enabled_ui(!at_cap, |ui| {
            for (label, kind) in [
                ("+ Point", tessel_core::SceneLightKind::Point),
                ("+ Spot", tessel_core::SceneLightKind::Spot),
                ("+ Rim", tessel_core::SceneLightKind::Rim),
            ] {
                if ui.small_button(label).clicked() {
                    let cmd = create_outliner_light_command(scene, kind);
                    crate::ui::exec_history(ui.ctx(), history, scene, cmd);
                }
            }
        });
    });

    if scene.scene_lights.is_empty() {
        ui.label(
            RichText::new("No local lights. Add Point, Spot, or Rim lights.")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    }

    let entries: Vec<(NodeId, String, tessel_core::SceneLight)> = scene
        .scene_lights
        .iter()
        .filter_map(|(&id, &light)| scene.nodes.get(&id).map(|n| (id, n.name.clone(), light)))
        .collect();

    for (id, name, mut light) in entries {
        let selected = scene.selected_node == Some(id);
        ui.push_id(("scene_light_row", id), |ui| {
            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut light.enabled, "")
                    .on_hover_text("Toggle light enabled")
                    .changed()
                {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::UpdateLightNode { node_id: id, light },
                    );
                }
                let row_label = format!("{name} [{}]", light.kind.label());
                if ui.selectable_label(selected, row_label).clicked() && !selected {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SelectNode(Some(id)),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if outliner_icon_button(ui, ToolIcon::Close, "Delete light", false, true) {
                        crate::ui::exec_history(ui.ctx(), history, scene, Command::DeleteNode(id));
                    }
                });
            });
        });
    }
}

pub(super) fn show_lighting_and_atmosphere_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    if scene.active_mode == AppMode::Pixel {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Studio Lighting")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset Light")
                .on_hover_text("Reset 3-point lighting intensities & key color")
                .clicked()
            {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetLightingSettings(LightingSettings::default()),
                );
            }
        });
    });
    let mut az_deg = scene.light_azimuth.to_degrees();
    let mut el_deg = scene.light_elevation.to_degrees();
    let r_az = ui.add(egui::Slider::new(&mut az_deg, -180.0..=180.0).text("Azimuth"));
    let r_el = ui.add(egui::Slider::new(&mut el_deg, 5.0..=85.0).text("Elevation"));
    let changed = r_az.changed() || r_el.changed();
    let dragging = r_az.dragged() || r_el.dragged();
    let drag_stopped = r_az.drag_stopped() || r_el.drag_stopped();
    if changed || drag_stopped {
        crate::ui::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("studio_lighting_debounce"),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| {
                Some(Command::SetLightDirection {
                    azimuth: s.light_azimuth,
                    elevation: s.light_elevation,
                })
            },
            Command::SetLightDirection {
                azimuth: az_deg.to_radians(),
                elevation: el_deg.to_radians(),
            },
        );
    }

    let mut light = scene.lighting;
    let mut l_changed = false;
    let mut l_dragging = false;
    let mut l_stopped = false;
    let mut track_l = |r: egui::Response| {
        l_changed |= r.changed();
        l_dragging |= r.dragged();
        l_stopped |= r.drag_stopped();
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Key Color")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut key_rgb = [
            light.key_light_color[0].clamp(0.0, 1.0),
            light.key_light_color[1].clamp(0.0, 1.0),
            light.key_light_color[2].clamp(0.0, 1.0),
        ];
        let r_col = color_edit_srgb_f32(ui, &mut key_rgb);
        if r_col.changed() {
            light.key_light_color = key_rgb;
        }
        track_l(r_col);
    });
    track_l(
        ui.add(egui::Slider::new(&mut light.shadow_strength, 0.0..=1.0).text("Shadow Strength")),
    );
    track_l(ui.add(egui::Slider::new(&mut light.key_intensity, 0.0..=3.0).text("Key Intensity")));
    track_l(ui.add(egui::Slider::new(&mut light.ambient_intensity, 0.0..=2.0).text("Ambient")));
    track_l(ui.add(egui::Slider::new(&mut light.fill_intensity, 0.0..=2.0).text("Fill")));
    track_l(ui.add(egui::Slider::new(&mut light.rim_intensity, 0.0..=2.0).text("Rim")));
    if l_changed || l_stopped {
        crate::ui::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("studio_lighting_settings_debounce"),
            history,
            scene,
            l_changed,
            l_dragging,
            l_stopped,
            |s| Some(Command::SetLightingSettings(s.lighting)),
            Command::SetLightingSettings(light),
        );
    }
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    show_scene_lights_subsection(ui, scene, history);

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    show_post_process_section(ui, scene, history);

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Look-Dev Preset")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        egui::ComboBox::from_id_salt("lookdev_preset_combo")
            .width(108.0)
            .selected_text(lookdev_preset_label(scene.lookdev_preset))
            .show_ui(ui, |ui| {
                for preset in [
                    LookDevPreset::Daylight,
                    LookDevPreset::Night,
                    LookDevPreset::Indoor,
                    LookDevPreset::Sunset,
                ] {
                    if ui
                        .selectable_label(
                            scene.lookdev_preset == preset,
                            lookdev_preset_label(preset),
                        )
                        .clicked()
                        && scene.lookdev_preset != preset
                    {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetLookDevPreset { preset },
                        );
                    }
                }
            });
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new("NPR Look")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    let mut npr = scene.npr_look;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("MSAA")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for samples in [1u32, 4u32] {
            if ui
                .selectable_label(npr.msaa_samples == samples, format!("{samples}×"))
                .clicked()
                && npr.msaa_samples != samples
            {
                let mut next = npr;
                next.msaa_samples = samples;
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetNprLookParams { params: next },
                );
            }
        }
    });
    let r_hatch =
        ui.add(egui::Slider::new(&mut npr.hatching_strength, 0.0..=1.0).text("Hatching Strength"));
    if r_hatch.changed() || r_hatch.drag_stopped() {
        crate::ui::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("npr_look_hatching_debounce"),
            history,
            scene,
            r_hatch.changed(),
            r_hatch.dragged(),
            r_hatch.drag_stopped(),
            |s| Some(Command::SetNprLookParams { params: s.npr_look }),
            Command::SetNprLookParams { params: npr },
        );
    }
}

pub(super) fn show_post_process_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Post-Processing & Atmosphere")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset post-processing & atmosphere")
                .clicked()
            {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetPostProcess(PostProcessSettings::default()),
                );
            }
        });
    });
    if scene.shading_mode != ViewportShadingMode::Pbr {
        let note = if scene.shading_mode == ViewportShadingMode::NprSumie
            && scene.post_process.allow_post_process_in_npr
        {
            "SSAO, Bloom, Exposure & ACES active in Sumi-e (opt-in enabled)."
        } else {
            "SSAO, Bloom, Exposure & ACES are bypassed in NPR / analysis modes; Fog applies to PBR & Sumi-e."
        };
        ui.label(
            RichText::new(note)
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    }

    let mut pp = scene.post_process;
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    track(ui.checkbox(&mut pp.fog_enabled, "Atmospheric Fog"));
    if pp.fog_enabled {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Fog Color")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            track(color_edit_srgb_f32(ui, &mut pp.fog_color));
        });
        track(ui.add(egui::Slider::new(&mut pp.fog_density, 0.0..=1.0).text("Density")));
        track(
            ui.add(
                egui::Slider::new(&mut pp.fog_start, 0.0..=5000.0)
                    .logarithmic(true)
                    .smallest_positive(0.5)
                    .text("Start"),
            ),
        );
        track(
            ui.add(egui::Slider::new(&mut pp.fog_height_falloff, 0.0..=5.0).text("Height Falloff")),
        );
    }

    track(ui.checkbox(&mut pp.ssao_enabled, "Screen-Space AO (SSAO)"));
    if pp.ssao_enabled {
        track(ui.add(egui::Slider::new(&mut pp.ssao_radius, 0.05..=5.0).text("Radius (m)")));
        track(ui.add(egui::Slider::new(&mut pp.ssao_intensity, 0.0..=4.0).text("Intensity")));
        track(ui.add(egui::Slider::new(&mut pp.ssao_bias, 0.0..=0.5).text("Bias")));
    }

    track(ui.checkbox(&mut pp.bloom_enabled, "Bloom"));
    if pp.bloom_enabled {
        track(ui.add(egui::Slider::new(&mut pp.bloom_threshold, 0.0..=10.0).text("Threshold")));
        track(ui.add(egui::Slider::new(&mut pp.bloom_intensity, 0.0..=4.0).text("Intensity")));
        track(ui.add(egui::Slider::new(&mut pp.bloom_radius, 0.25..=4.0).text("Radius")));
    }

    track(ui.add(egui::Slider::new(&mut pp.exposure, 0.05..=8.0).text("Exposure")));
    track(ui.checkbox(&mut pp.aces_enabled, "ACES Tone Mapping"));

    ui.add_space(2.0);
    ui.label(
        RichText::new("Color Grading & Vignette")
            .size(11.0)
            .color(tokens::ON_SURFACE_VARIANT),
    );
    track(ui.add(egui::Slider::new(&mut pp.contrast, 0.5..=2.0).text("Contrast")));
    track(ui.add(egui::Slider::new(&mut pp.saturation, 0.0..=2.0).text("Saturation")));
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Shadow Tint")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        track(color_edit_srgb_f32(ui, &mut pp.shadow_tint));
        ui.label(
            RichText::new("Highlight")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        track(color_edit_srgb_f32(ui, &mut pp.highlight_tint));
    });
    track(ui.add(egui::Slider::new(&mut pp.vignette_strength, 0.0..=1.0).text("Vignette")));

    track(ui.checkbox(&mut pp.dof_enabled, "Depth of Field (DoF)"));
    if pp.dof_enabled {
        track(
            ui.add(
                egui::Slider::new(&mut pp.dof_focus_distance, 0.1..=500.0)
                    .logarithmic(true)
                    .text("Focus Dist (m)"),
            ),
        );
        track(ui.add(egui::Slider::new(&mut pp.dof_aperture, 0.0..=1.0).text("Aperture")));
    }

    track(ui.checkbox(
        &mut pp.allow_post_process_in_npr,
        "Allow Post-Process in Sumi-e",
    ));

    if changed || drag_stopped {
        crate::ui::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("post_process_debounce"),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| Some(Command::SetPostProcess(s.post_process)),
            Command::SetPostProcess(pp),
        );
    }
}

pub(super) fn show_environment_and_grid_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Viewport Background")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset environment, grid, and ground shadow to defaults")
                .clicked()
            {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetEnvironmentSettings(EnvironmentSettings::default()),
                );
            }
        });
    });

    crate::ui::show_background_controls(ui, scene, history, "inspector_env_bg_debounce");

    let mut env = scene.environment;
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    if scene.active_mode != AppMode::Pixel {
        if env.background_mode != tessel_core::ViewportBackgroundMode::Sky {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Sky Horizon")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                let r_hor = color_edit_srgb_f32(ui, &mut env.sky_horizon_color);
                if r_hor.changed() {
                    env.sky_preset = tessel_core::SkyPreset::Custom;
                }
                track(r_hor);
                ui.label(
                    RichText::new("Zenith")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                let r_zen = color_edit_srgb_f32(ui, &mut env.sky_zenith_color);
                if r_zen.changed() {
                    env.sky_preset = tessel_core::SkyPreset::Custom;
                }
                track(r_zen);
            });
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(
            RichText::new("Sky / HDRI IBL")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        track(ui.checkbox(&mut env.ibl_enabled, "Enable Sky/HDRI IBL"));
        if env.ibl_enabled {
            track(
                ui.add(
                    egui::Slider::new(&mut env.ibl_intensity, 0.0..=3.0)
                        .step_by(0.05)
                        .text("IBL Intensity"),
                ),
            );
            track(
                ui.add(
                    egui::Slider::new(&mut env.ibl_rotation_deg, -360.0..=360.0)
                        .step_by(1.0)
                        .suffix("°")
                        .text("IBL Rotation"),
                ),
            );
            track(ui.checkbox(
                &mut env.reflection_probe_enabled,
                "Cubemap Reflection Probe",
            ));
            if env.reflection_probe_enabled {
                track(
                    ui.add(
                        egui::Slider::new(&mut env.reflection_probe_intensity, 0.0..=3.0)
                            .step_by(0.05)
                            .text("Probe Intensity"),
                    ),
                );
            }
        }
        track(ui.checkbox(
            &mut env.planar_reflection_enabled,
            "Planar Reflections (Water/Floor)",
        ));
        if env.planar_reflection_enabled {
            track(
                ui.add(
                    egui::Slider::new(&mut env.planar_reflection_height, -100.0..=100.0)
                        .step_by(0.05)
                        .suffix("m")
                        .text("Plane Height"),
                ),
            );
            track(
                ui.add(
                    egui::Slider::new(&mut env.planar_reflection_intensity, 0.0..=2.0)
                        .step_by(0.05)
                        .text("Planar Intensity"),
                ),
            );
            track(
                ui.add(
                    egui::Slider::new(&mut env.planar_reflection_roughness_cutoff, 0.05..=1.0)
                        .step_by(0.05)
                        .text("Roughness Cutoff"),
                ),
            );
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(
            RichText::new("Hemisphere Light")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Sky")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            track(color_edit_srgb_f32(ui, &mut env.hemisphere_sky_color));
            ui.label(
                RichText::new("Ground")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            track(color_edit_srgb_f32(ui, &mut env.hemisphere_ground_color));
        });
        track(
            ui.add(
                egui::Slider::new(&mut env.hemisphere_intensity, 0.0..=3.0)
                    .step_by(0.05)
                    .text("Bounce Intensity"),
            ),
        );

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(
            RichText::new("Reference Grid")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        track(ui.checkbox(&mut env.show_grid, "Show Grid"));
        if env.show_grid {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Grid Color")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(color_edit_srgb_f32(ui, &mut env.grid_color));
            });
            track(
                ui.add(
                    egui::Slider::new(&mut env.grid_spacing, 0.1..=10.0)
                        .logarithmic(true)
                        .text("Spacing")
                        .suffix("m"),
                ),
            );
            track(ui.add(egui::Slider::new(&mut env.grid_opacity, 0.0..=1.0).text("Opacity")));
        }

        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ui.label(
            RichText::new("Ground Shadow & Pedestal")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        track(ui.checkbox(&mut env.show_ground_shadow, "Show Ground Shadow"));
        if env.show_ground_shadow {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Pedestal")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(color_edit_srgb_f32(ui, &mut env.pedestal_color));
            });
            track(ui.add(
                egui::Slider::new(&mut env.ground_shadow_opacity, 0.0..=1.0).text("Shadow Opacity"),
            ));
        }

        ui.add_space(4.0);
        ui.label(
            RichText::new("Directional Shadow Tuning")
                .strong()
                .size(11.5)
                .color(tokens::ON_SURFACE),
        );
        track(
            ui.add(
                egui::Slider::new(&mut env.shadow_softness, 0.0..=4.0)
                    .step_by(0.05)
                    .text("Softness (PCF)"),
            ),
        );
        track(
            ui.add(
                egui::Slider::new(&mut env.shadow_bias, 0.0..=0.02)
                    .fixed_decimals(4)
                    .text("Depth Bias"),
            ),
        );
        track(
            ui.add(
                egui::Slider::new(&mut env.shadow_normal_bias, 0.0..=4.0)
                    .step_by(0.05)
                    .text("Normal Bias"),
            ),
        );
    }

    if changed || drag_stopped {
        crate::ui::commit_debounced_command(
            ui.ctx(),
            egui::Id::new("environment_grid_debounce"),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| Some(Command::SetEnvironmentSettings(s.environment)),
            Command::SetEnvironmentSettings(env),
        );
    }
}

#[derive(Clone)]
pub(super) struct ReferencePlaneUiState {
    name: String,
    path: String,
    position: [f32; 3],
    size: [f32; 2],
    opacity: f32,
}

impl Default for ReferencePlaneUiState {
    fn default() -> Self {
        Self {
            name: "Reference".to_string(),
            path: String::new(),
            position: [0.0, 1.0, -2.0],
            size: [2.0, 2.0],
            opacity: 0.6,
        }
    }
}

pub(super) fn truncate_path_display(path: &str, max_chars: usize) -> String {
    let char_count = path.chars().count();
    if char_count <= max_chars {
        return path.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let tail: String = path
        .chars()
        .rev()
        .take(keep)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("…{tail}")
}

pub(super) fn show_reference_planes_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
) {
    if scene.active_mode == AppMode::Pixel {
        return;
    }
    let locked = scene.is_view_renderer_locked();
    let active_root = get_active_reference_plane_root(ui.ctx()).or_else(|| {
        (!allowed_export_dir.as_os_str().is_empty()).then(|| allowed_export_dir.to_path_buf())
    });
    let at_plane_limit = scene.reference_planes.len() >= tessel_core::MAX_REFERENCE_IMAGE_PLANES;
    let state_id = egui::Id::new(("tessel_ref_plane_ui", scene.scene_uid()));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<ReferencePlaneUiState>(state_id))
        .unwrap_or_default();

    ui.add_enabled_ui(!locked, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Name")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::TextEdit::singleline(&mut st.name)
                    .desired_width(130.0)
                    .hint_text("Front Ref"),
            );
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut st.path)
                    .desired_width(130.0)
                    .hint_text("Relative image path…"),
            );
            if ui
                .small_button("Browse...")
                .on_hover_text("Choose a reference image inside the active project or export folder")
                .clicked()
            {
                let mut dialog = rfd::FileDialog::new().add_filter(
                    "Images",
                    &["png", "jpg", "jpeg", "webp", "tga", "tif", "tiff", "exr"],
                );
                if let Some(root_dir) = active_root.as_deref() {
                    if root_dir.is_dir() {
                        dialog = dialog.set_directory(root_dir);
                    }
                }
                if let Some(picked) = dialog.pick_file() {
                    if let Some(root_dir) = active_root.as_deref() {
                        match (
                            std::fs::canonicalize(root_dir),
                            std::fs::canonicalize(&picked),
                        ) {
                            (Ok(canon_root), Ok(canon_picked)) => {
                                match canon_picked.strip_prefix(&canon_root) {
                                    Ok(rel) => {
                                        let rel_str = rel
                                            .components()
                                            .map(|c| c.as_os_str().to_string_lossy())
                                            .collect::<Vec<_>>()
                                            .join("/");
                                        if rel_str.is_empty() {
                                            crate::ui::push_ui_error(
                                                ui.ctx(),
                                                "Reference image path must be a file inside the active project or export folder.",
                                            );
                                        } else {
                                            if st.name.trim().is_empty() || st.name == "Reference" {
                                                if let Some(stem) =
                                                    picked.file_stem().and_then(|s| s.to_str())
                                                {
                                                    let trimmed = stem.trim();
                                                    if !trimmed.is_empty() {
                                                        st.name = trimmed.to_string();
                                                    }
                                                }
                                            }
                                            st.path = rel_str;
                                        }
                                    }
                                    Err(_) => {
                                        crate::ui::push_ui_error(
                                            ui.ctx(),
                                            format!(
                                                "Reference image must be inside '{}'. Copy it into the project or export folder first.",
                                                canon_root.display()
                                            ),
                                        );
                                    }
                                }
                            }
                            (Err(err), _) => {
                                crate::ui::push_ui_error(
                                    ui.ctx(),
                                    format!(
                                        "Reference image folder '{}' is not accessible: {err}",
                                        root_dir.display()
                                    ),
                                );
                            }
                            (_, Err(err)) => {
                                crate::ui::push_ui_error(
                                    ui.ctx(),
                                    format!("Selected reference image is not accessible: {err}"),
                                );
                            }
                        }
                    } else {
                        crate::ui::push_ui_error(
                            ui.ctx(),
                            "No active project or export directory is available for reference images.",
                        );
                    }
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Pos")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut st.position[0])
                    .speed(0.05)
                    .prefix("X "),
            );
            ui.add(
                egui::DragValue::new(&mut st.position[1])
                    .speed(0.05)
                    .prefix("Y "),
            );
            ui.add(
                egui::DragValue::new(&mut st.position[2])
                    .speed(0.05)
                    .prefix("Z "),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Size")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut st.size[0])
                    .speed(0.05)
                    .range(0.05..=200.0)
                    .prefix("W "),
            );
            ui.add(
                egui::DragValue::new(&mut st.size[1])
                    .speed(0.05)
                    .range(0.05..=200.0)
                    .prefix("H "),
            );
        });
        ui.add(egui::Slider::new(&mut st.opacity, 0.0..=1.0).text("Opacity"));
        let can_add =
            !at_plane_limit && !st.name.trim().is_empty() && !st.path.trim().is_empty();
        let add_tooltip = if at_plane_limit {
            format!(
                "Maximum {} reference planes reached. Remove a plane to add another.",
                tessel_core::MAX_REFERENCE_IMAGE_PLANES
            )
        } else {
            "Add a 3D viewport reference image plane".to_string()
        };
        if ui
            .add_enabled(can_add, egui::Button::new("Add Plane").small())
            .on_hover_text(add_tooltip)
            .clicked()
        {
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddReferenceImagePlane {
                    plane: tessel_core::ReferenceImagePlane {
                        name: st.name.trim().to_string(),
                        path: st.path.trim().to_string(),
                        position: st.position,
                        size: st.size,
                        opacity: st.opacity.clamp(0.0, 1.0),
                    },
                },
            );
        }
        if at_plane_limit {
            ui.label(
                RichText::new(format!(
                    "Limit reached ({}/{}).",
                    scene.reference_planes.len(),
                    tessel_core::MAX_REFERENCE_IMAGE_PLANES
                ))
                .size(9.5)
                .color(tokens::ON_SURFACE_VARIANT),
            );
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));

    ui.add_space(4.0);
    if scene.reference_planes.is_empty() {
        ui.label(
            RichText::new(format!(
                "No reference planes loaded (0/{}).",
                tessel_core::MAX_REFERENCE_IMAGE_PLANES
            ))
            .size(10.0)
            .color(tokens::ON_SURFACE_VARIANT),
        );
    } else {
        ui.label(
            RichText::new(format!(
                "Loaded Planes ({}/{})",
                scene.reference_planes.len(),
                tessel_core::MAX_REFERENCE_IMAGE_PLANES
            ))
            .strong()
            .size(10.5)
            .color(tokens::ON_SURFACE),
        );
        let mut remove_idx: Option<usize> = None;
        for (idx, plane) in scene.reference_planes.iter().enumerate() {
            ui.push_id(("ref_plane_item", idx), |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} ({:.2}×{:.2}, {:.0}%)",
                            plane.name,
                            plane.size[0],
                            plane.size[1],
                            plane.opacity * 100.0
                        ))
                        .size(10.5)
                        .color(tokens::ON_SURFACE),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(!locked, egui::Button::new("×").small())
                            .on_hover_text("Remove reference plane")
                            .clicked()
                        {
                            remove_idx = Some(idx);
                        }
                    });
                });
                let short_path = truncate_path_display(&plane.path, 32);
                ui.label(
                    RichText::new(short_path)
                        .monospace()
                        .size(9.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                )
                .on_hover_text(&plane.path);
            });
        }
        if let Some(index) = remove_idx {
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::RemoveReferenceImagePlane { index },
            );
        }
    }
}
