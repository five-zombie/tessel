use egui::RichText;
use tessel_core::{AppMode, CollisionHull, Command, HistoryStack, NodeId, SceneState};

use super::outliner::valid_parent_candidates;
use super::world::show_selected_light_properties_section;
use crate::ui::icons::{self, ToolIcon};
use crate::ui::theme::tokens;

#[allow(clippy::too_many_arguments)]
pub(super) fn show_transform_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    show_viewport_gizmo: &mut bool,
    gizmo_mode: &mut tessel_render::TransformGizmoMode,
    free_view: &mut bool,
    render_preview: &mut bool,
    interaction_tool: &mut crate::ui::viewport::ViewportInteractionTool,
) {
    if let Some(node_id) = scene.selected_node {
        if let Some((node_name, mut tx)) = scene
            .nodes
            .get(&node_id)
            .map(|n| (n.name.clone(), n.transform))
        {
            let (mut rx, mut ry, mut rz) = tx.rotation.to_euler(glam::EulerRot::XYZ);
            let mut rx_deg = rx.to_degrees();
            let mut ry_deg = ry.to_degrees();
            let mut rz_deg = rz.to_degrees();

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Transform ({node_name})"))
                        .strong()
                        .size(12.5)
                        .color(tokens::ON_SURFACE),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icons::hud_icon_button(ui, ToolIcon::Reset, "Reset transform", false) {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetNodeTransform {
                                node_id,
                                transform: tessel_core::Transform::default(),
                            },
                        );
                    }
                });
            });
            let is_studio_ws =
                crate::ui::active_tab_is_studio_workspace(ui.ctx()) || scene.is_studio_workspace();
            let is_studio_anchor = is_studio_ws
                && (tessel_core::is_node_studio_main_group_root(scene, node_id).is_some()
                    || tessel_core::is_node_studio_child_group_root(scene, node_id).is_some());
            let current_parent = scene.nodes.get(&node_id).and_then(|n| n.parent);
            let current_parent_label = current_parent
                .and_then(|pid| scene.nodes.get(&pid).map(|n| n.name.as_str()))
                .unwrap_or("None (Root)")
                .to_string();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Parent")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.add_enabled_ui(!is_studio_anchor, |ui| {
                    let combo_resp =
                        egui::ComboBox::from_id_salt(("node_parent_selector", node_id))
                            .width(ui.available_width().max(96.0))
                            .selected_text(current_parent_label)
                            .show_ui(ui, |ui| {
                                if !is_studio_ws
                                    && ui
                                        .selectable_label(current_parent.is_none(), "None (Root)")
                                        .clicked()
                                    && current_parent.is_some()
                                {
                                    crate::ui::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SetNodeParent {
                                            node_id,
                                            parent: None,
                                        },
                                    );
                                }
                                let parent_candidates = if is_studio_ws {
                                    tessel_core::valid_studio_parent_candidates(scene, node_id)
                                } else {
                                    valid_parent_candidates(scene, node_id)
                                };
                                for (cand_id, cand_name) in &parent_candidates {
                                    ui.push_id(*cand_id, |ui| {
                                        if ui
                                            .selectable_label(
                                                current_parent == Some(*cand_id),
                                                cand_name,
                                            )
                                            .clicked()
                                            && current_parent != Some(*cand_id)
                                        {
                                            crate::ui::exec_history(
                                                ui.ctx(),
                                                history,
                                                scene,
                                                Command::SetNodeParent {
                                                    node_id,
                                                    parent: Some(*cand_id),
                                                },
                                            );
                                        }
                                    });
                                }
                            });
                    if is_studio_anchor {
                        combo_resp.response.on_disabled_hover_text(
                            "Studio Main/Child Group anchors preserve strict MainGroup -> ChildGroup -> Object hierarchy",
                        );
                    }
                });
            });
            if scene.active_mode != AppMode::Pixel {
                let mut gizmo_active = crate::ui::viewport::is_transform_gizmo_enabled(
                    scene,
                    *interaction_tool,
                    *free_view,
                    *render_preview,
                    *show_viewport_gizmo,
                );
                if ui
                    .checkbox(&mut gizmo_active, "Viewport Gizmo")
                    .on_hover_text(
                        "Show interactive Move / Rotate / Scale gizmo in the 3D viewport",
                    )
                    .changed()
                {
                    if gizmo_active {
                        crate::ui::viewport::activate_transform_gizmo(
                            scene,
                            show_viewport_gizmo,
                            free_view,
                            render_preview,
                            interaction_tool,
                        );
                    } else {
                        *show_viewport_gizmo = false;
                    }
                }
                if gizmo_active {
                    ui.horizontal(|ui| {
                        for (mode, label) in [
                            (tessel_render::TransformGizmoMode::Move, "Move"),
                            (tessel_render::TransformGizmoMode::Rotate, "Rotate"),
                            (tessel_render::TransformGizmoMode::Scale, "Scale"),
                        ] {
                            if ui.radio_value(gizmo_mode, mode, label).clicked() {
                                crate::ui::viewport::activate_transform_gizmo(
                                    scene,
                                    show_viewport_gizmo,
                                    free_view,
                                    render_preview,
                                    interaction_tool,
                                );
                            }
                        }
                    });
                }
                if scene.active_mode != AppMode::Character {
                    let kind_opt = scene.nodes.get(&node_id).map(|n| n.kind);
                    if kind_opt == Some(tessel_core::NodeKind::PolyMesh) {
                        if let Some(mut skinned) = scene
                            .character_rig
                            .as_ref()
                            .map(|r| r.should_skin_node_in_scene(scene, node_id))
                        {
                            if ui
                                .checkbox(&mut skinned, "Skinned by Rig")
                                .on_hover_text(
                                    "Toggle whether this Poly mesh is deformed by the active character rig",
                                )
                                .changed()
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SetNodeRigSkinned { node_id, skinned },
                                );
                            }
                        }
                    } else if kind_opt == Some(tessel_core::NodeKind::VoxelVolume) {
                        if let Some((rigid_bone_name, mut voxel_smooth)) =
                            scene.character_rig.as_ref().map(|r| {
                                let bname = r
                                    .bindings
                                    .iter()
                                    .find(|b| b.node_id == node_id)
                                    .and_then(|b| r.bone(b.bone_id))
                                    .map(|b| b.name.clone());
                                (bname, r.is_voxel_smooth_skinned(node_id))
                            })
                        {
                            let status = match rigid_bone_name {
                                Some(bn) => format!("Voxel Rig: Rigid -> {bn}"),
                                None if voxel_smooth => "Voxel Rig: Smooth Opt-In".to_string(),
                                None => "Voxel Rig: Static (Rigid Default)".to_string(),
                            };
                            ui.label(
                                RichText::new(status)
                                    .size(10.5)
                                    .color(tokens::ON_SURFACE_VARIANT),
                            );
                            if ui
                                .checkbox(&mut voxel_smooth, "Opt-in Smooth Voxel Skinning")
                                .on_hover_text(
                                    "Voxel volumes default to Rigid Segment Binding so cubes stay blocky; smooth vertex skinning is opt-in and does not support custom weights or morphs",
                                )
                                .changed()
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SetNodeRigSkinned {
                                        node_id,
                                        skinned: voxel_smooth,
                                    },
                                );
                            }
                        }
                    }
                }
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
                    RichText::new("Pos")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.translation.x)
                            .speed(0.05)
                            .prefix("X "),
                    ),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.translation.y)
                            .speed(0.05)
                            .prefix("Y "),
                    ),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.translation.z)
                            .speed(0.05)
                            .prefix("Z "),
                    ),
                );
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Rot")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(ui.add(egui::DragValue::new(&mut rx_deg).speed(1.0).prefix("X ")));
                track(ui.add(egui::DragValue::new(&mut ry_deg).speed(1.0).prefix("Y ")));
                track(ui.add(egui::DragValue::new(&mut rz_deg).speed(1.0).prefix("Z ")));
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Scale")
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.scale.x)
                            .speed(0.02)
                            .range(0.005..=100.0)
                            .prefix("X "),
                    ),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.scale.y)
                            .speed(0.02)
                            .range(0.005..=100.0)
                            .prefix("Y "),
                    ),
                );
                track(
                    ui.add(
                        egui::DragValue::new(&mut tx.scale.z)
                            .speed(0.02)
                            .range(0.005..=100.0)
                            .prefix("Z "),
                    ),
                );
            });

            if changed || drag_stopped {
                rx = rx_deg.to_radians();
                ry = ry_deg.to_radians();
                rz = rz_deg.to_radians();
                tx.rotation = glam::Quat::from_euler(glam::EulerRot::XYZ, rx, ry, rz);
                crate::ui::commit_debounced_command(
                    ui.ctx(),
                    egui::Id::new(("node_transform_debounce", node_id)),
                    history,
                    scene,
                    changed,
                    dragging,
                    drag_stopped,
                    |s| {
                        s.nodes.get(&node_id).map(|n| Command::SetNodeTransform {
                            node_id,
                            transform: n.transform,
                        })
                    },
                    Command::SetNodeTransform {
                        node_id,
                        transform: tx,
                    },
                );
            }
            if scene.active_mode == AppMode::Character {
                ui.add_space(4.0);
                crate::ui::inspector_rig::show_node_transform_quick_key(
                    ui, scene, history, node_id,
                );
            }
            if scene.active_mode != AppMode::Pixel {
                if matches!(scene.active_mode, AppMode::Poly) {
                    ui.add_space(4.0);
                }
                show_selected_light_properties_section(ui, scene, history, node_id);
            }
            ui.add_space(6.0);
        }
    }

    if scene.active_mode == AppMode::Poly {
        if let Some(node_id) = scene.active_lowpoly_node() {
            if let Some(mut mat) = scene.lowpoly_meshes.get(&node_id).map(|m| m.material) {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("PBR Material")
                            .strong()
                            .size(12.5)
                            .color(tokens::ON_SURFACE),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if icons::hud_icon_button(ui, ToolIcon::Reset, "Reset material", false) {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SetMeshMaterial {
                                    node_id,
                                    material: tessel_core::MeshMaterial::default(),
                                },
                            );
                        }
                    });
                });
                let mut changed = false;
                let mut dragging = false;
                let mut drag_stopped = false;
                for r in [
                    ui.add(egui::Slider::new(&mut mat.metallic, 0.0..=1.0).text("Metallic")),
                    ui.add(egui::Slider::new(&mut mat.roughness, 0.05..=1.0).text("Roughness")),
                ] {
                    changed |= r.changed();
                    dragging |= r.dragged();
                    drag_stopped |= r.drag_stopped();
                }
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Emissive Glow")
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    changed |= ui.color_edit_button_rgb(&mut mat.emissive).changed();
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("PBR Preset:")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    for preset in tessel_core::PbrMaterialPreset::ALL {
                        if ui.small_button(preset.as_str()).clicked() {
                            preset.apply_to_mesh_material(&mut mat);
                            changed = true;
                        }
                    }
                });
                for r in [
                    ui.add(
                        egui::Slider::new(&mut mat.emissive_intensity, 0.0..=20.0)
                            .text("Emissive Intensity"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.transmission, 0.0..=1.0).text("Transmission"),
                    ),
                    ui.add(egui::Slider::new(&mut mat.ior, 1.0..=2.5).text("IOR")),
                    ui.add(
                        egui::Slider::new(&mut mat.wrap_sss_strength, 0.0..=1.0).text("Wrap / SSS"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.fresnel_fade_power, 0.0..=8.0)
                            .text("Fresnel Fade"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.dissolve_threshold, 0.0..=1.0).text("Dissolve"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.dissolve_noise_scale, 0.5..=64.0)
                            .text("Dissolve Scale"),
                    ),
                    ui.add(
                        egui::Slider::new(&mut mat.lightmap_intensity, 0.0..=4.0)
                            .text("Lightmap Intensity"),
                    ),
                ] {
                    changed |= r.changed();
                    dragging |= r.dragged();
                    drag_stopped |= r.drag_stopped();
                }
                changed |= ui
                    .checkbox(&mut mat.triplanar_mapping, "GPU Triplanar Mapping")
                    .changed();
                if mat.triplanar_mapping {
                    let r1 = ui.add(
                        egui::Slider::new(&mut mat.triplanar_scale, 0.05..=64.0).text("Tri Scale"),
                    );
                    let r2 = ui.add(
                        egui::Slider::new(&mut mat.triplanar_sharpness, 1.0..=16.0)
                            .text("Tri Sharp"),
                    );
                    changed |= r1.changed() || r2.changed();
                    dragging |= r1.dragged() || r2.dragged();
                    drag_stopped |= r1.drag_stopped() || r2.drag_stopped();
                }
                changed |= ui.checkbox(&mut mat.double_sided, "Double Sided").changed();
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut mat.cast_shadow, "Cast Shadow").changed();
                    changed |= ui.checkbox(&mut mat.receive_shadow, "Receive").changed();
                });
                changed |= ui
                    .checkbox(&mut mat.unlit, "Unlit (KHR_materials_unlit)")
                    .changed();
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Alpha Mode")
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    let is_opaque = matches!(mat.alpha_mode, tessel_core::AlphaMode::Opaque);
                    if ui.selectable_label(is_opaque, "Opaque").clicked() && !is_opaque {
                        mat.alpha_mode = tessel_core::AlphaMode::Opaque;
                        changed = true;
                    }
                    let is_mask = matches!(mat.alpha_mode, tessel_core::AlphaMode::Mask { .. });
                    if ui.selectable_label(is_mask, "Mask").clicked() && !is_mask {
                        mat.alpha_mode = tessel_core::AlphaMode::Mask { cutoff: 0.5 };
                        changed = true;
                    }
                    let is_blend = matches!(mat.alpha_mode, tessel_core::AlphaMode::Blend);
                    if ui.selectable_label(is_blend, "Blend").clicked() && !is_blend {
                        mat.alpha_mode = tessel_core::AlphaMode::Blend;
                        changed = true;
                    }
                });
                if let tessel_core::AlphaMode::Mask { ref mut cutoff } = mat.alpha_mode {
                    let r = ui.add(egui::Slider::new(cutoff, 0.0..=1.0).text("Cutoff"));
                    changed |= r.changed();
                    dragging |= r.dragged();
                    drag_stopped |= r.drag_stopped();
                }
                if changed || drag_stopped {
                    crate::ui::commit_debounced_command(
                        ui.ctx(),
                        egui::Id::new(("mesh_material_debounce", node_id)),
                        history,
                        scene,
                        changed,
                        dragging,
                        drag_stopped,
                        |s| {
                            s.lowpoly_meshes
                                .get(&node_id)
                                .map(|m| Command::SetMeshMaterial {
                                    node_id,
                                    material: m.material,
                                })
                        },
                        Command::SetMeshMaterial {
                            node_id,
                            material: mat,
                        },
                    );
                }
                if let Some((mut smooth, mut auto_angle)) = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .map(|m| (m.smooth_shading, m.auto_smooth_angle_deg))
                {
                    let node_tier = scene
                        .render_ref_for_node(node_id)
                        .map(|entry| entry.type_file)
                        .unwrap_or_else(|| scene.single_asset_type_file());
                    let allows_smooth_shading =
                        !node_tier.is_poly() || node_tier.allows_dense_sculpt_or_smooth_subdivide();
                    let mut sh_changed = false;
                    let mut sh_dragging = false;
                    let mut sh_stopped = false;
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let smooth_tip = if allows_smooth_shading {
                            "Toggle smooth vertex normals"
                        } else {
                            "Flat shading only on Low-Poly tier; upgrade to Low-Mid-Poly+"
                        };
                        sh_changed |= ui
                            .add_enabled(
                                allows_smooth_shading,
                                egui::Checkbox::new(&mut smooth, "Smooth Shading"),
                            )
                            .on_hover_text(smooth_tip)
                            .changed();
                        let mut auto_on = auto_angle.is_some();
                        if ui
                            .add_enabled(
                                allows_smooth_shading && smooth,
                                egui::Checkbox::new(&mut auto_on, "Auto-Smooth"),
                            )
                            .on_hover_text("Split normals across edges sharper than dihedral angle")
                            .changed()
                        {
                            auto_angle = if auto_on { Some(45.0) } else { None };
                            sh_changed = true;
                        }
                    });
                    if smooth {
                        if let Some(ref mut deg) = auto_angle {
                            let r = ui.add(
                                egui::Slider::new(deg, 0.0..=180.0)
                                    .suffix("°")
                                    .text("Split Angle"),
                            );
                            sh_changed |= r.changed();
                            sh_dragging |= r.dragged();
                            sh_stopped |= r.drag_stopped();
                        }
                    }
                    if sh_changed || sh_stopped {
                        crate::ui::commit_debounced_command(
                            ui.ctx(),
                            egui::Id::new(("mesh_shading_debounce", node_id)),
                            history,
                            scene,
                            sh_changed,
                            sh_dragging,
                            sh_stopped,
                            |s| {
                                s.lowpoly_meshes.get(&node_id).map(|m| {
                                    Command::SetMeshSmoothShading {
                                        node_id,
                                        smooth: m.smooth_shading,
                                        auto_smooth_angle_deg: m.auto_smooth_angle_deg,
                                    }
                                })
                            },
                            Command::SetMeshSmoothShading {
                                node_id,
                                smooth,
                                auto_smooth_angle_deg: if smooth { auto_angle } else { None },
                            },
                        );
                    }
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let bake_busy = crate::ui::inspector_mesh_bake::is_async_bake_busy(ui.ctx());
                    if ui
                        .add_enabled(
                            !bake_busy,
                            egui::Button::new(if bake_busy { "Baking…" } else { "Bake AO" }),
                        )
                        .on_hover_text("Bake CPU AO map in background (v4.2)")
                        .clicked()
                    {
                        let params = tessel_core::BakeParams {
                            maps: vec![tessel_core::BakeMapKind::Ao],
                            ..tessel_core::BakeParams::default()
                        };
                        crate::ui::inspector_mesh_bake::spawn_async_bake_job(ui.ctx(), scene, node_id, params);
                    }
                    if ui
                        .add_enabled(!bake_busy, egui::Button::new("Smart Mat"))
                        .on_hover_text(
                            "Generate procedural edge-wear/dirt texture & AO map in background (v4.4)",
                        )
                        .clicked()
                    {
                        let base_rgba = scene
                            .palette
                            .get(scene.active_color)
                            .map_or(tessel_core::Rgba8::rgba(180, 180, 180, 255), |e| e.color);
                        let params = tessel_core::SmartMaterialParams::from_base(base_rgba);
                        crate::ui::inspector_mesh_bake::spawn_async_smart_mat_job(
                            ui.ctx(),
                            scene,
                            node_id,
                            params,
                        );
                    }
                    if icons::text_icon_button(
                        ui,
                        "Validate",
                        "Check mesh topology (sliver/non-manifold, v5.2)",
                        false,
                    ) {
                        if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                            let report = tessel_core::validate_mesh_topology(mesh);
                            let msg = if report.is_clean {
                                format!("Topology OK ({} tris)", report.triangle_count)
                            } else {
                                format!(
                                    "Issues: {} sliver, {} non-manifold, {} deg-norm, {} bad-wind, {} inv-shell",
                                    report.sliver_triangles,
                                    report.non_manifold_edges,
                                    report.degenerate_normals,
                                    report.inconsistent_winding_edges,
                                    report.inverted_shell_count
                                )
                            };
                            ui.ctx().data_mut(|d| {
                                d.insert_temp(
                                    egui::Id::new(("topo_report", scene.scene_uid(), node_id)),
                                    msg,
                                );
                            });
                        }
                    }
                });
                if let Some(msg) = ui.ctx().data(|d| {
                    d.get_temp::<String>(egui::Id::new(("topo_report", scene.scene_uid(), node_id)))
                }) {
                    ui.label(
                        RichText::new(msg)
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                }
                if scene.is_mesh_edit_active() && scene.edit_mode_mesh_node() == Some(node_id) {
                    let (sel_count, resolved_verts, single_face, centroid) = scene
                        .lowpoly_meshes
                        .get(&node_id)
                        .map(|mesh| {
                            let count = scene
                                .mesh_selection
                                .count_for_mode(scene.mesh_sub_element_mode);
                            let verts = scene
                                .mesh_selection
                                .resolved_vertex_indices(mesh, scene.mesh_sub_element_mode);
                            let faces = scene.mesh_selection.resolved_faces(mesh);
                            let single = if scene.mesh_sub_element_mode
                                == tessel_core::SubElementMode::Face
                                && faces.len() == 1
                                && !scene.lowpoly_mirror_x
                                && !scene.proportional_edit_enabled
                            {
                                Some(faces[0])
                            } else {
                                None
                            };
                            let c = scene
                                .mesh_selection
                                .local_centroid(mesh, scene.mesh_sub_element_mode);
                            (count, verts, single, c)
                        })
                        .unwrap_or((0, Vec::new(), None, None));
                    if !resolved_verts.is_empty() {
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "Move {} ({sel_count})",
                                scene.mesh_sub_element_mode.label()
                            ))
                            .strong()
                            .size(11.5)
                            .color(tokens::PRIMARY),
                        );
                        if let Some(c) = centroid {
                            ui.label(
                                RichText::new(format!(
                                    "Pivot: ({:.2}, {:.2}, {:.2})",
                                    c.x, c.y, c.z
                                ))
                                .monospace()
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                            );
                        }
                        let step = 0.05;
                        ui.horizontal(|ui| {
                            for (lbl, d) in [
                                ("-X", glam::Vec3::new(-step, 0.0, 0.0)),
                                ("+X", glam::Vec3::new(step, 0.0, 0.0)),
                                ("-Y", glam::Vec3::new(0.0, -step, 0.0)),
                                ("+Y", glam::Vec3::new(0.0, step, 0.0)),
                                ("-Z", glam::Vec3::new(0.0, 0.0, -step)),
                                ("+Z", glam::Vec3::new(0.0, 0.0, step)),
                            ] {
                                if icons::text_icon_button(
                                    ui,
                                    lbl,
                                    &format!("Nudge selection {lbl}"),
                                    false,
                                ) {
                                    let cmd = if let Some(face_id) = single_face {
                                        Command::TranslateMeshFace {
                                            node_id,
                                            face_id,
                                            delta: d,
                                        }
                                    } else {
                                        Command::MoveMeshVertices {
                                            node_id,
                                            vertex_ids: resolved_verts.clone(),
                                            delta: d,
                                            falloff_radius: scene.proportional_edit_enabled.then(
                                                || scene.proportional_edit_radius.clamp(0.05, 50.0),
                                            ),
                                            falloff_type: scene.proportional_edit_falloff,
                                            mirror_x: scene.lowpoly_mirror_x,
                                        }
                                    };
                                    crate::ui::exec_history(ui.ctx(), history, scene, cmd);
                                }
                            }
                        });
                    }
                } else if let Some(face_id) = scene.selected_face {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Move Face #{}", face_id.0))
                            .strong()
                            .size(11.5)
                            .color(tokens::ON_SURFACE),
                    );
                    let step = 0.05;
                    ui.horizontal(|ui| {
                        for (lbl, d) in [
                            ("-X", glam::Vec3::new(-step, 0.0, 0.0)),
                            ("+X", glam::Vec3::new(step, 0.0, 0.0)),
                            ("-Y", glam::Vec3::new(0.0, -step, 0.0)),
                            ("+Y", glam::Vec3::new(0.0, step, 0.0)),
                            ("-Z", glam::Vec3::new(0.0, 0.0, -step)),
                            ("+Z", glam::Vec3::new(0.0, 0.0, step)),
                        ] {
                            if icons::text_icon_button(ui, lbl, &format!("Nudge face {lbl}"), false)
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::TranslateMeshFace {
                                        node_id,
                                        face_id,
                                        delta: d,
                                    },
                                );
                            }
                        }
                    });
                }
                ui.add_space(6.0);
            }
            let explicit_morph_tier = scene
                .render_ref_for_node(node_id)
                .map(|r| r.type_file)
                .or_else(|| {
                    scene
                        .render_refs
                        .get(&tessel_core::GroupPath::single_asset_root())
                        .map(|r| r.type_file)
                });
            let allows_morphs =
                explicit_morph_tier.is_none_or(|t| !t.is_poly() || t.allows_morph_targets());
            let is_lowpoly_mesh = scene.lowpoly_meshes.contains_key(&node_id);
            let mesh_vertex_count = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.vertices.len());
            let morph_entries: Vec<(String, f32)> = scene
                .lowpoly_meshes
                .get(&node_id)
                .map(|m| {
                    m.morphs
                        .iter()
                        .map(|t| (t.name.clone(), t.default_weight))
                        .collect()
                })
                .unwrap_or_default();
            if is_lowpoly_mesh {
                ui.label(
                    RichText::new("Morph Targets / Blend Shapes")
                        .strong()
                        .size(12.0)
                        .color(tokens::ON_SURFACE),
                );
                if !allows_morphs {
                    ui.label(
                        RichText::new(
                            "Morph Targets require Low-Mid-Poly or higher tier (Low-Poly uses rigid/hard-weight animation).",
                        )
                        .size(10.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                    );
                }
                let can_key_morph = allows_morphs
                    && scene
                        .character_rig
                        .as_ref()
                        .is_some_and(|r| !r.animations.is_empty());
                let has_any_morph = !morph_entries.is_empty();
                ui.add_enabled_ui(allows_morphs, |ui| {
                    for (m_name, cur_w) in &morph_entries {
                        let cur_w = *cur_w;
                        ui.push_id(m_name, |ui| {
                            let mut w = cur_w;
                            let has_key_at_playhead =
                                scene.character_rig.as_ref().is_some_and(|rig| {
                                    let play_t = rig.active_clip_time();
                                    rig.animations
                                        .get(rig.active_animation)
                                        .is_some_and(|clip| {
                                            clip.morph_tracks.iter().any(|tr| {
                                                tr.node == node_id
                                                    && tr.target == *m_name
                                                    && tr.keys.iter().any(|k| {
                                                        (k.time_secs - play_t).abs() <= 1e-3
                                                    })
                                            })
                                        })
                                });
                            ui.horizontal(|ui| {
                                let resp =
                                    ui.add(egui::Slider::new(&mut w, 0.0..=1.0).text(m_name));
                                if resp.changed() || resp.drag_stopped() {
                                    let target_name = m_name.clone();
                                    crate::ui::commit_debounced_command(
                                        ui.ctx(),
                                        egui::Id::new(("morph_weight_debounce", node_id, m_name)),
                                        history,
                                        scene,
                                        resp.changed(),
                                        resp.dragged(),
                                        resp.drag_stopped(),
                                        |_| {
                                            Some(Command::SetMorphDefaultWeight {
                                                node_id,
                                                name: target_name.clone(),
                                                weight: cur_w,
                                            })
                                        },
                                        Command::SetMorphDefaultWeight {
                                            node_id,
                                            name: m_name.clone(),
                                            weight: w,
                                        },
                                    );
                                }
                                if ui
                                    .add_enabled(can_key_morph, egui::Button::new("Key").small())
                                    .on_hover_text("Keyframe morph weight")
                                    .clicked()
                                {
                                    if let Some(rig) = &scene.character_rig {
                                        let clip_index = rig.active_animation;
                                        let time_secs = rig.active_clip_time();
                                        crate::ui::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::SetMorphWeightKeyframe {
                                                clip_index,
                                                node_id,
                                                target: m_name.clone(),
                                                time_secs,
                                                weight: w,
                                            },
                                        );
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        has_key_at_playhead,
                                        egui::Button::new("-Key").small(),
                                    )
                                    .on_hover_text("Remove morph weight keyframe at playhead")
                                    .clicked()
                                {
                                    if let Some(rig) = &scene.character_rig {
                                        let clip_index = rig.active_animation;
                                        let time_secs = rig.active_clip_time();
                                        crate::ui::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::RemoveMorphWeightKeyframe {
                                                clip_index,
                                                node_id,
                                                target: m_name.clone(),
                                                time_secs,
                                            },
                                        );
                                    }
                                }
                            });
                        });
                    }

                    // Morph Target Authoring (`PL-07`)
                    let author_id = egui::Id::new(("morph_author_ui", scene.scene_uid(), node_id));
                    let mut author = ui
                        .ctx()
                        .data(|d| d.get_temp::<MorphAuthorUiState>(author_id))
                        .unwrap_or_default();
                    let max_vert = mesh_vertex_count.saturating_sub(1);
                    if author.vertex_index > max_vert {
                        author.vertex_index = max_vert;
                    }
                    ui.add_space(3.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut author.target_name)
                                .desired_width(96.0)
                                .hint_text("Morph name"),
                        );
                        ui.add(
                            egui::DragValue::new(&mut author.vertex_index)
                                .range(0..=max_vert)
                                .prefix("Vert #"),
                        )
                        .on_hover_text("Target vertex index on this mesh");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut author.delta[0])
                                .speed(0.01)
                                .range(-10.0..=10.0)
                                .prefix("dX "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut author.delta[1])
                                .speed(0.01)
                                .range(-10.0..=10.0)
                                .prefix("dY "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut author.delta[2])
                                .speed(0.01)
                                .range(-10.0..=10.0)
                                .prefix("dZ "),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        let target_trimmed = author.target_name.trim();
                        let can_add = !target_trimmed.is_empty() && mesh_vertex_count > 0;
                        if ui
                            .add_enabled(can_add, egui::Button::new("Add Morph Delta").small())
                            .on_hover_text(
                                "Add/accumulate a vertex delta onto the named morph target",
                            )
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::AddMorphDelta {
                                    node_id,
                                    name: target_trimmed.to_string(),
                                    vertex_ids: vec![author.vertex_index],
                                    delta: glam::Vec3::from_array(author.delta),
                                },
                            );
                        }
                        if ui
                            .add_enabled(has_any_morph, egui::Button::new("Clear Morphs").small())
                            .on_hover_text("Clear all morph targets on this mesh")
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ClearMorphs {
                                    node_id,
                                    name: None,
                                },
                            );
                        }
                    });
                    ui.ctx().data_mut(|d| d.insert_temp(author_id, author));
                });
                ui.add_space(6.0);
            }
            show_decal_properties_section(ui, scene, history, node_id);
            show_metadata_and_collision_section(ui, scene, history, node_id);
        }
    } else {
        ui.label(
            RichText::new("No node selected.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    }
}

pub(super) fn show_decal_properties_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    let Some(mut decal) = scene.decals.get(&node_id).cloned() else {
        return;
    };
    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    ui.label(
        RichText::new("Decal Properties")
            .strong()
            .size(12.0)
            .color(tokens::PRIMARY),
    );
    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    changed |= ui.checkbox(&mut decal.enabled, "Enabled").changed();
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Preset:")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for preset in [
            tessel_core::DecalPreset::Crack,
            tessel_core::DecalPreset::Moss,
            tessel_core::DecalPreset::Stain,
            tessel_core::DecalPreset::Custom,
        ] {
            if ui
                .selectable_label(decal.preset == preset, format!("{preset:?}"))
                .clicked()
                && decal.preset != preset
            {
                let mut next = tessel_core::DecalNode::default_for_preset(preset);
                next.box_extents = decal.box_extents;
                next.enabled = decal.enabled;
                decal = next;
                changed = true;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new("Blend:")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for mode in [
            tessel_core::DecalBlendMode::Alpha,
            tessel_core::DecalBlendMode::Multiply,
            tessel_core::DecalBlendMode::Additive,
        ] {
            if ui
                .selectable_label(decal.blend_mode == mode, format!("{mode:?}"))
                .clicked()
                && decal.blend_mode != mode
            {
                decal.blend_mode = mode;
                changed = true;
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Tint")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        changed |= ui.color_edit_button_rgb(&mut decal.color).changed();
    });
    for r in [
        ui.add(egui::Slider::new(&mut decal.opacity, 0.0..=1.0).text("Opacity")),
        ui.add(egui::Slider::new(&mut decal.normal_fade, 0.0..=1.0).text("Normal Fade")),
    ] {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    }
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Extents")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for (idx, pfx) in [(0, "W "), (1, "H "), (2, "D ")] {
            let r = ui.add(
                egui::DragValue::new(&mut decal.box_extents[idx])
                    .speed(0.02)
                    .range(0.01..=100.0)
                    .prefix(pfx),
            );
            changed |= r.changed();
            dragging |= r.dragged();
            drag_stopped |= r.drag_stopped();
        }
    });
    let r_seed = ui.add(
        egui::DragValue::new(&mut decal.seed)
            .speed(1.0)
            .prefix("Seed "),
    );
    changed |= r_seed.changed();
    dragging |= r_seed.dragged();
    drag_stopped |= r_seed.drag_stopped();

    if changed || drag_stopped {
        crate::ui::commit_debounced_command(
            ui.ctx(),
            egui::Id::new(("decal_props_debounce", node_id)),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| {
                s.decals
                    .get(&node_id)
                    .cloned()
                    .map(|d| Command::UpdateDecalNode { node_id, decal: d })
            },
            Command::UpdateDecalNode { node_id, decal },
        );
    }
}

#[derive(Clone, Copy)]
pub(super) struct ArrayScatterUiState {
    linear_count: usize,
    linear_offset: [f32; 3],
    radial_count: usize,
    radial_radius: f32,
    radial_angle_deg: f32,
    scatter_count: usize,
    scatter_radius: f32,
    scatter_min_spacing: f32,
    scatter_seed: u64,
    scatter_snap: bool,
}

impl Default for ArrayScatterUiState {
    fn default() -> Self {
        Self {
            linear_count: 4,
            linear_offset: [1.2, 0.0, 0.0],
            radial_count: 6,
            radial_radius: 2.0,
            radial_angle_deg: 360.0,
            scatter_count: 12,
            scatter_radius: 4.0,
            scatter_min_spacing: 0.4,
            scatter_seed: 42,
            scatter_snap: true,
        }
    }
}

pub(super) fn show_array_and_scatter_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(node_id) = scene.active_lowpoly_node() else {
        ui.label(
            RichText::new("Select a Poly mesh node to run Array or Scatter.")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    };
    let state_id = egui::Id::new(("array_scatter_ui", scene.scene_uid()));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<ArrayScatterUiState>(state_id))
        .unwrap_or_default();

    ui.label(
        RichText::new("Linear Array")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.linear_count)
                .range(2..=256)
                .prefix("N "),
        );
        for (i, pfx) in [(0, "X "), (1, "Y "), (2, "Z ")] {
            ui.add(
                egui::DragValue::new(&mut st.linear_offset[i])
                    .speed(0.05)
                    .prefix(pfx),
            );
        }
        if ui.small_button("Apply Linear").clicked() {
            let params = tessel_core::LinearArrayParams {
                count: st.linear_count.clamp(2, 256),
                offset: glam::Vec3::from_array(st.linear_offset),
                rotation_step_deg: glam::Vec3::ZERO,
                scale_step: glam::Vec3::ONE,
            };
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::ArrayLinearMesh { node_id, params },
            );
        }
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new("Radial Array")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.radial_count)
                .range(2..=256)
                .prefix("N "),
        );
        ui.add(
            egui::DragValue::new(&mut st.radial_radius)
                .speed(0.05)
                .range(0.0..=100.0)
                .prefix("R "),
        );
        ui.add(
            egui::DragValue::new(&mut st.radial_angle_deg)
                .speed(1.0)
                .range(-3600.0..=3600.0)
                .suffix("°"),
        );
        if ui.small_button("Apply Radial").clicked() {
            let params = tessel_core::RadialArrayParams {
                count: st.radial_count.clamp(2, 256),
                radius: st.radial_radius.max(0.0),
                center: glam::Vec3::ZERO,
                start_angle_deg: 0.0,
                angle_deg: if st.radial_angle_deg.abs() < 1e-3 {
                    360.0
                } else {
                    st.radial_angle_deg
                },
                axis: 1,
                align_to_arc: true,
                include_end: false,
            };
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::ArrayRadialMesh { node_id, params },
            );
        }
    });

    ui.add_space(4.0);
    ui.label(
        RichText::new("Scatter (Instances)")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.scatter_count)
                .range(1..=512)
                .prefix("N "),
        );
        ui.add(
            egui::DragValue::new(&mut st.scatter_radius)
                .speed(0.1)
                .range(0.1..=200.0)
                .prefix("R "),
        );
        ui.add(
            egui::DragValue::new(&mut st.scatter_min_spacing)
                .speed(0.05)
                .range(0.0..=50.0)
                .prefix("Gap "),
        );
        ui.add(
            egui::DragValue::new(&mut st.scatter_seed)
                .speed(1.0)
                .prefix("Seed "),
        );
        ui.checkbox(&mut st.scatter_snap, "Snap");
        if ui.small_button("Scatter").clicked() {
            let center = scene
                .nodes
                .get(&node_id)
                .map(|n| n.transform.translation)
                .unwrap_or(glam::Vec3::ZERO);
            let params = tessel_core::ScatterParams {
                region: tessel_core::ScatterRegion::Disc {
                    center,
                    radius: st.scatter_radius.max(0.1),
                },
                count: st.scatter_count.clamp(1, 512),
                min_spacing: st.scatter_min_spacing.max(0.0),
                random_rotation: true,
                rotation_jitter_deg: glam::Vec3::ZERO,
                scale_jitter: 0.15,
                seed: st.scatter_seed,
                snap_to_surface: st.scatter_snap,
                surface_node_id: None,
                align_to_normal: false,
                color_tint_jitter: 0.0,
            };
            match tessel_core::generate_scatter_transforms(scene, node_id, &params) {
                Ok(res) if !res.transforms.is_empty() => {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetMeshInstances {
                            node_id,
                            transforms: res.transforms,
                        },
                    );
                }
                Ok(_) => {
                    crate::ui::push_ui_error(
                        ui.ctx(),
                        "Scatter placed 0 copies (try smaller Gap or larger Radius).",
                    );
                }
                Err(err) => {
                    crate::ui::push_ui_error(ui.ctx(), format!("Scatter failed: {err}"));
                }
            }
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));
}

pub(super) fn show_scene_budget_section(ui: &mut egui::Ui, scene: &SceneState) {
    let is_studio_ws =
        crate::ui::active_tab_is_studio_workspace(ui.ctx()) || scene.is_studio_workspace();
    if !is_studio_ws && scene.active_mode == AppMode::Pixel {
        if let Some(canvas) = scene
            .active_pixel_node()
            .and_then(|id| scene.pixel_canvases.get(&id))
        {
            let layers = canvas.current_frame().map_or(0, |f| f.layers.len());
            ui.label(
                RichText::new(format!(
                    "Canvas: {}×{} px · Frames: {} · Layers: {}",
                    canvas.width,
                    canvas.height,
                    canvas.frames.len(),
                    layers
                ))
                .monospace()
                .size(10.5)
                .color(tokens::ON_SURFACE),
            );
            ui.label(
                RichText::new(format!(
                    "Active Frame: {} · FPS: {} · Palette: {} colors",
                    canvas.active_frame + 1,
                    canvas.fps,
                    scene.palette.iter().count()
                ))
                .monospace()
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
            );
        } else {
            ui.label(
                RichText::new("No active pixel canvas.")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }
        return;
    }
    let max_triangles = scene.active_preflight_max_triangles();
    let report = tessel_core::preflight_check_scene(scene, max_triangles);
    let b = &report.budget;
    ui.label(
        RichText::new(format!(
            "Triangles: {} / {} · Verts: {}",
            b.total_triangles, max_triangles, b.total_vertices
        ))
        .monospace()
        .size(10.5)
        .color(tokens::ON_SURFACE),
    );
    let tex_mb = (b.texture_memory_bytes as f64) / (1024.0 * 1024.0);
    ui.label(
        RichText::new(format!(
            "Textures: {} ({tex_mb:.2} MB) · Draw Calls: {}",
            b.unique_textures, b.unique_draw_calls
        ))
        .monospace()
        .size(10.5)
        .color(tokens::ON_SURFACE_VARIANT),
    );
    if !report.issues.is_empty() {
        ui.add_space(2.0);
        for issue in report.issues.iter().take(4) {
            let color = match issue.severity {
                tessel_core::PreflightSeverity::Fail => tokens::ERROR,
                tessel_core::PreflightSeverity::Warn => egui::Color32::from_rgb(245, 183, 59),
                tessel_core::PreflightSeverity::Pass => tokens::ON_SURFACE_VARIANT,
            };
            ui.label(RichText::new(&issue.message).size(10.0).color(color));
        }
    }
}

pub(super) fn show_metadata_and_collision_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    egui::CollapsingHeader::new(
        RichText::new("Metadata & Collision")
            .strong()
            .size(12.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt(("transform_metadata_collision", node_id))
    .default_open(false)
    .show(ui, |ui| {
        ui.label(
            RichText::new("Node Extras")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let extras = scene.node_extras.get(&node_id).cloned().unwrap_or_default();
        if extras.is_empty() {
            ui.label(
                RichText::new("No custom metadata.")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        } else {
            let mut remove_key: Option<String> = None;
            for (k, v) in &extras {
                ui.push_id(k, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{k}: {v}")).monospace().size(10.5));
                        if ui.small_button("×").on_hover_text("Remove key").clicked() {
                            remove_key = Some(k.clone());
                        }
                    });
                });
            }
            if let Some(key) = remove_key {
                let mut next = extras.clone();
                next.remove(&key);
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetNodeExtras {
                        node_id,
                        extras: next,
                    },
                );
            }
        }
        let draft_id = egui::Id::new(("node_extras_draft", scene.scene_uid(), node_id));
        let (mut draft_k, mut draft_v) = ui
            .ctx()
            .data(|d| d.get_temp::<(String, String)>(draft_id))
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut draft_k)
                    .desired_width(68.0)
                    .hint_text("key"),
            );
            ui.add(
                egui::TextEdit::singleline(&mut draft_v)
                    .desired_width(84.0)
                    .hint_text("value"),
            );
            if ui.small_button("Set").clicked() {
                let k = draft_k.trim().to_string();
                if !k.is_empty() {
                    let mut next = extras;
                    next.insert(k, draft_v.clone());
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetNodeExtras {
                            node_id,
                            extras: next,
                        },
                    );
                    draft_k.clear();
                    draft_v.clear();
                }
            }
        });
        ui.ctx()
            .data_mut(|d| d.insert_temp(draft_id, (draft_k, draft_v)));

        ui.add_space(6.0);
        ui.label(
            RichText::new("Collision Hull")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let current_hull = scene.collision_hulls.get(&node_id).cloned();
        let hull_label = match &current_hull {
            None => "None",
            Some(CollisionHull::Box { .. }) => "Box",
            Some(CollisionHull::Capsule { .. }) => "Capsule",
            Some(CollisionHull::ConvexHull { .. }) => "Convex Hull",
        };
        egui::ComboBox::from_id_salt(("collision_hull_kind", node_id))
            .width(120.0)
            .selected_text(hull_label)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current_hull.is_none(), "None")
                    .clicked()
                    && current_hull.is_some()
                {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetCollisionHull {
                            node_id,
                            hull: None,
                        },
                    );
                }
                if ui
                    .selectable_label(
                        matches!(current_hull, Some(CollisionHull::Box { .. })),
                        "Box",
                    )
                    .clicked()
                    && !matches!(current_hull, Some(CollisionHull::Box { .. }))
                {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::Box {
                                half_extents: [0.5, 0.5, 0.5],
                                offset: [0.0, 0.0, 0.0],
                            }),
                        },
                    );
                }
                if ui
                    .selectable_label(
                        matches!(current_hull, Some(CollisionHull::Capsule { .. })),
                        "Capsule",
                    )
                    .clicked()
                    && !matches!(current_hull, Some(CollisionHull::Capsule { .. }))
                {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::Capsule {
                                radius: 0.4,
                                height: 1.0,
                                offset: [0.0, 0.5, 0.0],
                            }),
                        },
                    );
                }
                if ui
                    .selectable_label(
                        matches!(current_hull, Some(CollisionHull::ConvexHull { .. })),
                        "Convex Hull",
                    )
                    .clicked()
                    && !matches!(current_hull, Some(CollisionHull::ConvexHull { .. }))
                {
                    let points = vec![
                        [-0.5, -0.5, -0.5],
                        [0.5, -0.5, -0.5],
                        [0.5, 0.5, -0.5],
                        [-0.5, 0.5, -0.5],
                        [-0.5, -0.5, 0.5],
                        [0.5, -0.5, 0.5],
                        [0.5, 0.5, 0.5],
                        [-0.5, 0.5, 0.5],
                    ];
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::ConvexHull { points }),
                        },
                    );
                }
            });

        match current_hull {
            Some(CollisionHull::Box {
                mut half_extents,
                mut offset,
            }) => {
                let mut changed = false;
                let mut dragging = false;
                let mut drag_stopped = false;
                ui.horizontal(|ui| {
                    ui.label("Half");
                    for v in &mut half_extents {
                        let r = ui.add(egui::DragValue::new(v).speed(0.02).range(0.01..=1000.0));
                        changed |= r.changed();
                        dragging |= r.dragged();
                        drag_stopped |= r.drag_stopped();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Offset");
                    for v in &mut offset {
                        let r = ui.add(egui::DragValue::new(v).speed(0.02).range(-1000.0..=1000.0));
                        changed |= r.changed();
                        dragging |= r.dragged();
                        drag_stopped |= r.drag_stopped();
                    }
                });
                if (changed || drag_stopped)
                    && half_extents.iter().all(|v| v.is_finite())
                    && offset.iter().all(|v| v.is_finite())
                {
                    crate::ui::commit_debounced_command(
                        ui.ctx(),
                        egui::Id::new(("collision_box_debounce", node_id)),
                        history,
                        scene,
                        changed,
                        dragging,
                        drag_stopped,
                        |s| {
                            Some(Command::SetCollisionHull {
                                node_id,
                                hull: s.collision_hulls.get(&node_id).cloned(),
                            })
                        },
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::Box {
                                half_extents,
                                offset,
                            }),
                        },
                    );
                }
            }
            Some(CollisionHull::Capsule {
                mut radius,
                mut height,
                mut offset,
            }) => {
                let mut changed = false;
                let mut dragging = false;
                let mut drag_stopped = false;
                ui.horizontal(|ui| {
                    let r_rad = ui.add(
                        egui::DragValue::new(&mut radius)
                            .speed(0.02)
                            .range(0.01..=1000.0)
                            .prefix("R "),
                    );
                    let r_h = ui.add(
                        egui::DragValue::new(&mut height)
                            .speed(0.02)
                            .range(0.01..=1000.0)
                            .prefix("H "),
                    );
                    changed |= r_rad.changed() || r_h.changed();
                    dragging |= r_rad.dragged() || r_h.dragged();
                    drag_stopped |= r_rad.drag_stopped() || r_h.drag_stopped();
                });
                ui.horizontal(|ui| {
                    ui.label("Offset");
                    for v in &mut offset {
                        let r = ui.add(egui::DragValue::new(v).speed(0.02).range(-1000.0..=1000.0));
                        changed |= r.changed();
                        dragging |= r.dragged();
                        drag_stopped |= r.drag_stopped();
                    }
                });
                if (changed || drag_stopped)
                    && radius.is_finite()
                    && height.is_finite()
                    && offset.iter().all(|v| v.is_finite())
                {
                    crate::ui::commit_debounced_command(
                        ui.ctx(),
                        egui::Id::new(("collision_capsule_debounce", node_id)),
                        history,
                        scene,
                        changed,
                        dragging,
                        drag_stopped,
                        |s| {
                            Some(Command::SetCollisionHull {
                                node_id,
                                hull: s.collision_hulls.get(&node_id).cloned(),
                            })
                        },
                        Command::SetCollisionHull {
                            node_id,
                            hull: Some(CollisionHull::Capsule {
                                radius,
                                height,
                                offset,
                            }),
                        },
                    );
                }
            }
            Some(CollisionHull::ConvexHull { points }) => {
                ui.label(
                    RichText::new(format!("{} hull vertices", points.len()))
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
            }
            None => {}
        }
    });
}

#[derive(Clone)]
pub(super) struct MorphAuthorUiState {
    target_name: String,
    vertex_index: usize,
    delta: [f32; 3],
}

impl Default for MorphAuthorUiState {
    fn default() -> Self {
        Self {
            target_name: "BlendShape".to_string(),
            vertex_index: 0,
            delta: [0.0, 0.1, 0.0],
        }
    }
}
