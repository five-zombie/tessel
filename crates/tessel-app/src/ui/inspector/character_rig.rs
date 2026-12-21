use std::collections::BTreeSet;

use crate::ui::icons::{self, ToolIcon};
use egui::{CornerRadius, RichText};
use tessel_core::{BoneId, Command, HistoryStack, Keyframe, NodeId, SceneState};

use crate::ui::theme::tokens;

#[derive(Clone)]
struct BoneRowSnapshot {
    id: BoneId,
    name: String,
    rest_pos: glam::Vec3,
    rest_rot: glam::Quat,
    pose_rot: glam::Quat,
}

#[derive(Clone)]
struct RigTargetSnapshot {
    id: NodeId,
    name: String,
    kind: tessel_core::NodeKind,
    active_in_rig: bool,
    bound_bone: Option<BoneId>,
    voxel_smooth: bool,
}

pub(super) fn next_bone_name(rig: &tessel_core::CharacterRig, base: &str) -> String {
    if !rig.bones.iter().any(|b| b.name == base) {
        return base.to_string();
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base} {idx}");
        if !rig.bones.iter().any(|b| b.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

fn is_bone_or_descendant(
    rig: &tessel_core::CharacterRig,
    candidate_id: BoneId,
    bone_id: BoneId,
) -> bool {
    let mut curr = Some(candidate_id);
    let mut visited = BTreeSet::new();
    let max_hops = rig.bones.len().saturating_add(1);
    for _ in 0..max_hops {
        let Some(id) = curr else {
            return false;
        };
        if id == bone_id || !visited.insert(id) {
            return true;
        }
        curr = rig.bone(id).and_then(|b| b.parent);
    }
    curr.is_some()
}

pub(super) fn valid_bone_parent_candidates(
    rig: &tessel_core::CharacterRig,
    bone_id: BoneId,
) -> Vec<(BoneId, String)> {
    rig.bones
        .iter()
        .filter(|b| !is_bone_or_descendant(rig, b.id, bone_id))
        .map(|b| (b.id, b.name.clone()))
        .collect()
}

pub(super) fn rename_bone_if_changed(
    scene: &mut SceneState,
    history: &mut HistoryStack,
    bone_id: BoneId,
    draft: &str,
) -> Result<bool, String> {
    let trimmed = draft.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    if scene
        .character_rig
        .as_ref()
        .and_then(|r| r.bone(bone_id))
        .is_some_and(|b| b.name == trimmed)
    {
        return Ok(false);
    }
    history
        .execute(
            scene,
            Command::RenameBone {
                bone_id,
                name: trimmed.to_string(),
            },
        )
        .map(|()| true)
        .map_err(|e| e.to_string())
}

fn rig_builder_button(
    ui: &mut egui::Ui,
    label: &str,
    tooltip: &str,
    enabled: bool,
    danger: bool,
) -> bool {
    let ink = if danger && enabled {
        tokens::ERROR
    } else if enabled {
        tokens::ON_SURFACE
    } else {
        tokens::ON_SURFACE_VARIANT
    };
    let btn = egui::Button::new(RichText::new(label).size(11.5).color(ink))
        .fill(tokens::SURFACE_HIGH)
        .corner_radius(CornerRadius::same(4));
    ui.add_enabled(enabled, btn)
        .on_hover_text(tooltip)
        .clicked()
}

pub(super) fn show_character_rig_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> crate::ui::RigIoRequests {
    let mut rig_io = crate::ui::RigIoRequests::default();
    ui.add_space(2.0);

    let Some(rig) = &scene.character_rig else {
        ui.label(
            RichText::new("No rig applied yet.")
                .size(11.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if rig_builder_button(ui, "Apply Biped", "Apply Biped Skeleton", true, false) {
                crate::ui::clear_rig_status(ui.ctx());
                crate::ui::exec_history(ui.ctx(), history, scene, Command::ApplyBipedRig);
            }
            if rig_builder_button(
                ui,
                "New Empty Rig",
                "Create an empty custom character rig",
                true,
                false,
            ) {
                crate::ui::clear_rig_status(ui.ctx());
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetCharacterRig {
                        rig: Some(tessel_core::CharacterRig::default()),
                    },
                );
            }
            if rig_builder_button(
                ui,
                "Import Rig",
                "Import rig template (.tesselrig.json / .glb)",
                true,
                false,
            ) {
                rig_io.import_rig = true;
            }
        });
        if let Some(status) = crate::ui::rig_status(ui.ctx()) {
            ui.add_space(4.0);
            ui.label(RichText::new(status).size(10.5).color(tokens::PRIMARY));
        }
        return rig_io;
    };

    let bones: Vec<BoneRowSnapshot> = rig
        .bones
        .iter()
        .map(|b| BoneRowSnapshot {
            id: b.id,
            name: b.name.clone(),
            rest_pos: b.rest_local.translation,
            rest_rot: b.rest_local.rotation,
            pose_rot: b.pose_local.rotation,
        })
        .collect();
    let next_root_name = next_bone_name(rig, "Root");
    let next_child_name = next_bone_name(rig, "Bone");
    let active_bone = scene
        .selected_bone
        .and_then(|bid| bones.iter().find(|b| b.id == bid))
        .or_else(|| bones.first())
        .cloned();
    let active_clip = rig.active_animation;
    let has_clips = !rig.animations.is_empty();
    let playback_time = rig.active_clip_time();
    let current_binding = scene.selected_node.and_then(|nid| {
        rig.bindings
            .iter()
            .find(|b| b.node_id == nid)
            .map(|b| b.bone_id)
    });
    let current_mask = scene
        .selected_node
        .and_then(|nid| rig.node_bone_masks.get(&nid).cloned());
    let rig_targets_cache_id = egui::Id::new("inspector_rig_targets_cache_v2");
    let rig_targets_key = (scene.scene_uid(), scene.revision);
    let rig_targets: std::sync::Arc<Vec<RigTargetSnapshot>> = ui
        .ctx()
        .data(|d| {
            d.get_temp::<((u64, u64), std::sync::Arc<Vec<RigTargetSnapshot>>)>(rig_targets_cache_id)
                .and_then(|(cached_key, cached_targets)| {
                    (cached_key == rig_targets_key).then_some(cached_targets)
                })
        })
        .unwrap_or_else(|| {
            let built = std::sync::Arc::new(
                scene
                    .nodes
                    .values()
                    .filter(|n| {
                        matches!(
                            n.kind,
                            tessel_core::NodeKind::VoxelVolume | tessel_core::NodeKind::LowPolyMesh
                        )
                    })
                    .map(|n| {
                        let bound_bone = rig
                            .bindings
                            .iter()
                            .find(|b| b.node_id == n.id)
                            .map(|b| b.bone_id);
                        RigTargetSnapshot {
                            id: n.id,
                            name: n.name.clone(),
                            kind: n.kind,
                            active_in_rig: rig.should_skin_node_with_kind(n.id, n.kind),
                            bound_bone,
                            voxel_smooth: rig.is_voxel_smooth_skinned(n.id),
                        }
                    })
                    .collect::<Vec<_>>(),
            );
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    rig_targets_cache_id,
                    (rig_targets_key, std::sync::Arc::clone(&built)),
                );
            });
            built
        });

    ui.horizontal_wrapped(|ui| {
        if rig_builder_button(
            ui,
            "New Empty Rig",
            "Replace rig with an empty custom rig",
            true,
            false,
        ) {
            crate::ui::clear_rig_status(ui.ctx());
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetCharacterRig {
                    rig: Some(tessel_core::CharacterRig::default()),
                },
            );
        }
        if rig_builder_button(
            ui,
            "Import Rig",
            "Import rig template (.tesselrig.json / .glb)",
            true,
            false,
        ) {
            rig_io.import_rig = true;
        }
        if rig_builder_button(
            ui,
            "Export Rig",
            "Export rig template (.tesselrig.json)",
            true,
            false,
        ) {
            rig_io.export_rig = true;
        }
    });
    if let Some(status) = crate::ui::rig_status(ui.ctx()) {
        ui.add_space(4.0);
        ui.label(RichText::new(status).size(10.5).color(tokens::PRIMARY));
    }
    ui.add_space(6.0);

    ui.label(
        RichText::new("Rig Target Objects")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    if rig_targets.is_empty() {
        ui.label(
            RichText::new("No 3D objects in scene.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    } else {
        let poly_targets: Vec<&RigTargetSnapshot> = rig_targets
            .iter()
            .filter(|t| t.kind == tessel_core::NodeKind::LowPolyMesh)
            .collect();
        let voxel_targets: Vec<&RigTargetSnapshot> = rig_targets
            .iter()
            .filter(|t| t.kind == tessel_core::NodeKind::VoxelVolume)
            .collect();
        egui::ScrollArea::vertical()
            .id_salt("rig_targets_scroll")
            .max_height(180.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if !poly_targets.is_empty() {
                    ui.label(
                        RichText::new("Poly Meshes (Smooth Skinning)")
                            .size(10.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    for target in &poly_targets {
                        let target_id = target.id;
                        let mut is_skinned = target.active_in_rig;
                        ui.push_id(("poly_target", target_id), |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .checkbox(&mut is_skinned, &target.name)
                                    .on_hover_text(
                                        "Include this Poly mesh in character rig skinning deformation",
                                    )
                                    .changed()
                                {
                                    crate::ui::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SetNodeRigSkinned {
                                            node_id: target_id,
                                            skinned: is_skinned,
                                        },
                                    );
                                }
                                if let Some(bid) = target.bound_bone {
                                    let bname = bones
                                        .iter()
                                        .find(|b| b.id == bid)
                                        .map(|b| b.name.as_str())
                                        .unwrap_or("Bone");
                                    ui.label(
                                        RichText::new(format!("[Rigid: {bname}]"))
                                            .size(9.5)
                                            .color(tokens::PRIMARY),
                                    );
                                }
                            });
                        });
                    }
                }
                if !voxel_targets.is_empty() {
                    if !poly_targets.is_empty() {
                        ui.add_space(4.0);
                    }
                    ui.label(
                        RichText::new("Voxel Volumes (Rigid Segment Default)")
                            .size(10.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    for target in &voxel_targets {
                        let target_id = target.id;
                        let mut smooth_opt_in = target.voxel_smooth;
                        let status_tag = if let Some(bid) = target.bound_bone {
                            let bname = bones
                                .iter()
                                .find(|b| b.id == bid)
                                .map(|b| b.name.as_str())
                                .unwrap_or("Bone");
                            format!("Rigid -> {bname}")
                        } else if smooth_opt_in {
                            "Smooth Opt-In".to_string()
                        } else {
                            "Static (Bind Bone)".to_string()
                        };
                        ui.push_id(("voxel_target", target_id), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                let selected = scene.selected_node == Some(target_id);
                                if ui
                                    .selectable_label(selected, &target.name)
                                    .on_hover_text(
                                        "Select voxel volume to assign rigid bone or auto-split",
                                    )
                                    .clicked()
                                {
                                    scene.selected_node = Some(target_id);
                                }
                                ui.label(
                                    RichText::new(format!("[{status_tag}]"))
                                        .size(9.5)
                                        .color(if target.bound_bone.is_some() {
                                            tokens::PRIMARY
                                        } else {
                                            tokens::ON_SURFACE_VARIANT
                                        }),
                                );
                                if ui
                                    .checkbox(&mut smooth_opt_in, "Smooth")
                                    .on_hover_text(
                                        "Opt-in smooth vertex skinning (may distort voxel cubes; custom weights & morphs require Poly conversion)",
                                    )
                                    .changed()
                                {
                                    crate::ui::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SetNodeRigSkinned {
                                            node_id: target_id,
                                            skinned: smooth_opt_in,
                                        },
                                    );
                                }
                            });
                        });
                    }
                }
            });
    }
    ui.add_space(6.0);

    if let Some(selected_id) = scene.selected_node {
        if let Some((node_name, node_kind)) = scene
            .nodes
            .get(&selected_id)
            .map(|node| (node.name.clone(), node.kind))
        {
            if node_kind == tessel_core::NodeKind::VoxelVolume {
                let mut voxel_smooth = scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.is_voxel_smooth_skinned(selected_id));
                ui.label(
                    RichText::new(format!("Voxel Rig ('{node_name}'): Rigid Segment Binding"))
                        .strong()
                        .size(11.0)
                        .color(tokens::ON_SURFACE),
                );
                if !bones.is_empty() {
                    ui.label(
                        RichText::new("Rigid Bind to Bone (default — keeps cubes crisp):")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_label(current_binding.is_none(), "None (Static)")
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::BindNodeToBone {
                                    node_id: selected_id,
                                    bone_id: None,
                                },
                            );
                        }
                        for bone in &bones {
                            if ui
                                .selectable_label(current_binding == Some(bone.id), &bone.name)
                                .clicked()
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::BindNodeToBone {
                                        node_id: selected_id,
                                        bone_id: Some(bone.id),
                                    },
                                );
                            }
                        }
                    });
                    ui.add_space(4.0);
                    let hide_src_id =
                        egui::Id::new(("dp4_split_voxel_hide_src", scene.scene_uid(), selected_id));
                    let mut hide_source = ui
                        .ctx()
                        .data(|d| d.get_temp::<bool>(hide_src_id))
                        .unwrap_or(true);
                    let regions_id =
                        egui::Id::new(("dp4_split_voxel_regions", scene.scene_uid(), selected_id));
                    let mut regions = ui
                        .ctx()
                        .data(|d| d.get_temp::<Vec<tessel_core::VoxelBoneRegion>>(regions_id))
                        .unwrap_or_default();
                    regions.retain(|r| bones.iter().any(|b| b.id == r.bone_id));
                    let non_empty = scene
                        .voxel_volumes
                        .get(&selected_id)
                        .is_some_and(|v| !v.is_empty());
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                non_empty,
                                egui::Button::new("Auto-Split to Rigid Bone Parts").small(),
                            )
                            .on_hover_text(
                                "Partition this VoxelVolume into rigid child VoxelVolume parts using explicit bone regions (if any) plus nearest-bone fallback",
                            )
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SplitVoxelVolumeByRig {
                                    node_id: selected_id,
                                    regions: regions.clone(),
                                    hide_source,
                                },
                            );
                        }
                        if ui
                            .add_enabled(
                                !bones.is_empty(),
                                egui::Button::new("+ Region").small(),
                            )
                            .on_hover_text(
                                "Add an explicit voxel-space AABB bone region override for splitting",
                            )
                            .clicked()
                        {
                            if let Some(first_bone) = bones.first() {
                                let (min, max) = scene
                                    .voxel_volumes
                                    .get(&selected_id)
                                    .and_then(|v| v.bounds())
                                    .unwrap_or((
                                        tessel_core::VoxelCoord::new(0, 0, 0),
                                        tessel_core::VoxelCoord::new(4, 4, 4),
                                    ));
                                regions.push(tessel_core::VoxelBoneRegion {
                                    bone_id: first_bone.id,
                                    min,
                                    max,
                                });
                            }
                        }
                        ui.checkbox(&mut hide_source, "Hide original");
                    });
                    if !regions.is_empty() {
                        let mut remove_idx: Option<usize> = None;
                        for (idx, reg) in regions.iter_mut().enumerate() {
                            ui.push_id(("voxel_bone_region_row", selected_id, idx), |ui| {
                                let bone_lbl = bones
                                    .iter()
                                    .find(|b| b.id == reg.bone_id)
                                    .map(|b| b.name.as_str())
                                    .unwrap_or("Bone");
                                ui.horizontal_wrapped(|ui| {
                                    egui::ComboBox::from_id_salt((
                                        "voxel_bone_region_combo",
                                        selected_id,
                                        idx,
                                    ))
                                    .width(96.0)
                                    .selected_text(bone_lbl)
                                    .show_ui(ui, |ui| {
                                        for bone in &bones {
                                            ui.selectable_value(
                                                &mut reg.bone_id,
                                                bone.id,
                                                &bone.name,
                                            );
                                        }
                                    });
                                    if ui
                                        .small_button("×")
                                        .on_hover_text("Remove bone region override")
                                        .clicked()
                                    {
                                        remove_idx = Some(idx);
                                    }
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("Min")
                                            .size(9.5)
                                            .color(tokens::ON_SURFACE_VARIANT),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.min.x)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("X "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.min.y)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("Y "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.min.z)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("Z "),
                                    );
                                });
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("Max")
                                            .size(9.5)
                                            .color(tokens::ON_SURFACE_VARIANT),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.max.x)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("X "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.max.y)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("Y "),
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut reg.max.z)
                                            .range(
                                                -tessel_core::MAX_VOXEL_COORD_ABS
                                                    ..=tessel_core::MAX_VOXEL_COORD_ABS,
                                            )
                                            .prefix("Z "),
                                    );
                                });
                            });
                        }
                        if let Some(idx) = remove_idx {
                            if idx < regions.len() {
                                regions.remove(idx);
                            }
                        }
                    }
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(hide_src_id, hide_source);
                        d.insert_temp(regions_id, regions);
                    });
                }
                ui.add_space(4.0);
                if ui
                    .checkbox(&mut voxel_smooth, "Opt-in Smooth Vertex Skinning")
                    .on_hover_text(
                        "Explicitly enable smooth multi-bone vertex skinning on this VoxelVolume (may stretch/distort cubes)",
                    )
                    .changed()
                {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetNodeRigSkinned {
                            node_id: selected_id,
                            skinned: voxel_smooth,
                        },
                    );
                }
                ui.label(
                    RichText::new(
                        "Note: Voxel volumes use rigid segments by default and do not support custom vertex weights or morph targets.",
                    )
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.add_space(6.0);
            } else if node_kind == tessel_core::NodeKind::LowPolyMesh {
                let selected_skinned = scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.should_skin_node_with_kind(selected_id, node_kind));
                let node_tier = scene
                    .render_ref_for_node(selected_id)
                    .map(|r| r.type_file)
                    .unwrap_or_else(|| scene.single_asset_type_file());
                let allows_adv_weights =
                    !node_tier.is_poly() || node_tier.allows_advanced_weight_paint();
                let max_inf = if node_tier.is_poly() {
                    node_tier.max_skin_influences().max(1)
                } else {
                    4
                };
                let mut skinned_toggle = selected_skinned;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .checkbox(&mut skinned_toggle, "Skinned by Rig")
                        .on_hover_text(
                            "Toggle whether the selected Poly mesh is deformed by this rig",
                        )
                        .changed()
                    {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetNodeRigSkinned {
                                node_id: selected_id,
                                skinned: skinned_toggle,
                            },
                        );
                    }
                    let tier_tag = if allows_adv_weights {
                        format!("Smooth {max_inf}-Bone")
                    } else {
                        format!("Low-Poly Hard {max_inf}-Bone")
                    };
                    ui.label(
                        RichText::new(format!("[{tier_tag}]"))
                            .size(9.5)
                            .color(tokens::PRIMARY),
                    );
                });
                if !selected_skinned {
                    ui.label(
                        RichText::new("Excluded from rig deformation.")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.add_space(6.0);
                } else if !bones.is_empty() {
                    ui.label(
                        RichText::new(format!("Bind '{node_name}' to Bone (Rigid):"))
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_label(current_binding.is_none(), "None (Auto/Weights)")
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::BindNodeToBone {
                                    node_id: selected_id,
                                    bone_id: None,
                                },
                            );
                        }
                        for bone in &bones {
                            if ui
                                .selectable_label(current_binding == Some(bone.id), &bone.name)
                                .clicked()
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::BindNodeToBone {
                                        node_id: selected_id,
                                        bone_id: Some(bone.id),
                                    },
                                );
                            }
                        }
                    });
                    ui.add_space(4.0);

                    let painted_count = scene
                        .lowpoly_meshes
                        .get(&selected_id)
                        .map_or(0, |m| m.skin_weights.len());
                    ui.label(
                        RichText::new(format!(
                            "Weight Paint Utilities ({painted_count} painted verts):"
                        ))
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                painted_count > 0,
                                egui::Button::new(format!("Normalize ({max_inf}B)")).small(),
                            )
                            .on_hover_text(format!(
                                "Normalize painted weights and cap to {max_inf} bone influences per vertex"
                            ))
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ProcessMeshSkinWeights {
                                    node_id: selected_id,
                                    op: tessel_core::MeshWeightOp::Normalize {
                                        max_influences: max_inf,
                                    },
                                },
                            );
                        }
                        if ui
                            .add_enabled(
                                painted_count > 0 && allows_adv_weights,
                                egui::Button::new("Smooth").small(),
                            )
                            .on_hover_text(if allows_adv_weights {
                                "Smooth painted weights across neighboring vertices"
                            } else {
                                "Smooth weight blending requires Low-Mid-Poly or higher tier"
                            })
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ProcessMeshSkinWeights {
                                    node_id: selected_id,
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
                                painted_count > 0 && allows_adv_weights,
                                egui::Button::new("Mirror L→R").small(),
                            )
                            .on_hover_text(if allows_adv_weights {
                                "Mirror painted vertex weights from +X (Left) to -X (Right) swapping Left/Right bones"
                            } else {
                                "Mirror X weights requires Low-Mid-Poly or higher tier"
                            })
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ProcessMeshSkinWeights {
                                    node_id: selected_id,
                                    op: tessel_core::MeshWeightOp::MirrorX {
                                        left_to_right: true,
                                    },
                                },
                            );
                        }
                        if ui
                            .add_enabled(
                                painted_count > 0 && allows_adv_weights,
                                egui::Button::new("Mirror R→L").small(),
                            )
                            .on_hover_text(if allows_adv_weights {
                                "Mirror painted vertex weights from -X (Right) to +X (Left) swapping Right/Left bones"
                            } else {
                                "Mirror X weights requires Low-Mid-Poly or higher tier"
                            })
                            .clicked()
                        {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ProcessMeshSkinWeights {
                                    node_id: selected_id,
                                    op: tessel_core::MeshWeightOp::MirrorX {
                                        left_to_right: false,
                                    },
                                },
                            );
                        }
                    });
                    if !allows_adv_weights {
                        ui.label(
                            RichText::new(
                                "Low-Poly tier uses Rigid Bone Binding / Hard 1–2 Bone skinning. Upgrade to Low-Mid-Poly+ for 4-bone Smooth & Mirror X weights.",
                            )
                            .size(9.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                        );
                    }
                    ui.add_space(6.0);

                    ui.label(
                        RichText::new(format!("Bone Mask ('{node_name}'):"))
                            .size(11.0)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui.selectable_label(current_mask.is_none(), "All").clicked() {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::SetNodeBoneMask {
                                    node_id: selected_id,
                                    bone_ids: None,
                                },
                            );
                        }
                        for bone in &bones {
                            let in_mask = current_mask
                                .as_ref()
                                .is_some_and(|list| list.contains(&bone.id));
                            if ui.selectable_label(in_mask, &bone.name).clicked() {
                                let next_mask =
                                    toggle_bone_in_mask(current_mask.as_deref(), bone.id);
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SetNodeBoneMask {
                                        node_id: selected_id,
                                        bone_ids: next_mask,
                                    },
                                );
                            }
                        }
                    });
                    ui.add_space(6.0);
                }
            }
        }
    }

    if !bones.is_empty() {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Pose Editor (Degrees)")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::hud_icon_button(
                    ui,
                    ToolIcon::Reset,
                    "Reset all bones to rest pose",
                    false,
                ) {
                    crate::ui::exec_history(ui.ctx(), history, scene, Command::ResetCharacterPose);
                }
                if icons::text_icon_button(ui, "Floor", "Clamp rig to floor (y=0)", false) {
                    if let Some(rig_ref) = &scene.character_rig {
                        let mut clamped = rig_ref.clone();
                        let bounds = tessel_core::SkinnedBoundsCache::from_scene(scene, rig_ref);
                        match clamped.clamp_sub_skeleton_to_floor_with_bounds(
                            "",
                            0.0,
                            bounds.as_ref(),
                        ) {
                            None => {
                                crate::ui::push_ui_error(
                                    ui.ctx(),
                                    "Floor clamp found no bones to adjust.",
                                );
                            }
                            Some((root_id, _, _)) => {
                                if let Some(root) = clamped.bone(root_id) {
                                    crate::ui::exec_history(
                                        ui.ctx(),
                                        history,
                                        scene,
                                        Command::SetBoneTranslation {
                                            bone_id: root_id,
                                            translation: root.pose_local.translation,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            for bone in &bones {
                ui.push_id(bone.id, |ui| {
                    let selected = active_bone.as_ref().is_some_and(|ab| ab.id == bone.id);
                    if ui.selectable_label(selected, &bone.name).clicked() {
                        scene.selected_bone = Some(bone.id);
                    }
                });
            }
        });
        ui.add_space(6.0);
    }

    ui.label(
        RichText::new("Bone Builder")
            .strong()
            .size(11.5)
            .color(tokens::ON_SURFACE),
    );
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        if rig_builder_button(
            ui,
            "+ Root Bone",
            "Add a new root bone to the rig",
            true,
            false,
        ) {
            let prev_len = scene.character_rig.as_ref().map_or(0, |r| r.bones.len());
            crate::ui::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddBone {
                    name: next_root_name,
                    parent: None,
                    position: glam::Vec3::new(0.0, 0.8, 0.0),
                },
            );
            if scene
                .character_rig
                .as_ref()
                .is_some_and(|r| r.bones.len() > prev_len)
            {
                scene.selected_bone = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.bones.last().map(|b| b.id));
            }
        }
        if rig_builder_button(
            ui,
            "+ Child Bone",
            "Add a child bone under the selected bone",
            active_bone.is_some(),
            false,
        ) {
            if let Some(ref parent_bone) = active_bone {
                let prev_len = scene.character_rig.as_ref().map_or(0, |r| r.bones.len());
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::AddBone {
                        name: next_child_name,
                        parent: Some(parent_bone.id),
                        position: glam::Vec3::new(0.0, 0.25, 0.0),
                    },
                );
                if scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.bones.len() > prev_len)
                {
                    scene.selected_bone = scene
                        .character_rig
                        .as_ref()
                        .and_then(|r| r.bones.last().map(|b| b.id));
                }
            }
        }
        if rig_builder_button(
            ui,
            "Delete",
            "Remove the selected bone and its descendants",
            active_bone.is_some(),
            true,
        ) {
            if let Some(ref target_bone) = active_bone {
                crate::ui::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::RemoveBone {
                        bone_id: target_bone.id,
                    },
                );
                scene.selected_bone = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.bones.first().map(|b| b.id));
            }
        }
    });

    if bones.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new("No bones yet. Click + Root Bone to add one.")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    } else if let Some(ref bone) = active_bone {
        ui.add_space(4.0);
        let draft_id = egui::Id::new(("bone_builder_rename_draft", scene.scene_uid()));
        let mut draft =
            ui.ctx()
                .data_mut(|d| match d.get_temp::<(BoneId, String, String)>(draft_id) {
                    Some((cached_id, seen_name, cached_draft))
                        if cached_id == bone.id && seen_name == bone.name =>
                    {
                        cached_draft
                    }
                    _ => bone.name.clone(),
                });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Name")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            let edit = ui.add(
                egui::TextEdit::singleline(&mut draft)
                    .desired_width(118.0)
                    .hint_text("Bone name"),
            );
            let apply_clicked = ui.small_button("Apply").clicked();
            let enter_pressed = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape_pressed = edit.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape));
            if escape_pressed {
                draft = bone.name.clone();
            } else if apply_clicked || enter_pressed || edit.lost_focus() {
                if let Err(err) = rename_bone_if_changed(scene, history, bone.id, &draft) {
                    crate::ui::push_ui_error(ui.ctx(), err);
                }
                if let Some(updated_name) = scene
                    .character_rig
                    .as_ref()
                    .and_then(|r| r.bone(bone.id))
                    .map(|b| b.name.clone())
                {
                    draft = updated_name;
                }
            }
        });
        let latest_name = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.bone(bone.id))
            .map_or_else(|| bone.name.clone(), |b| b.name.clone());
        ui.ctx()
            .data_mut(|d| d.insert_temp(draft_id, (bone.id, latest_name, draft)));

        let current_parent = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.bone(bone.id))
            .and_then(|b| b.parent);
        let current_parent_label = current_parent
            .and_then(|pid| bones.iter().find(|b| b.id == pid).map(|b| b.name.as_str()))
            .unwrap_or("None (Root)")
            .to_string();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Parent")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            egui::ComboBox::from_id_salt(("bone_parent_selector", bone.id))
                .width(ui.available_width().max(96.0))
                .selected_text(current_parent_label)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(current_parent.is_none(), "None (Root)")
                        .clicked()
                        && current_parent.is_some()
                    {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::ReparentBone {
                                bone_id: bone.id,
                                parent: None,
                            },
                        );
                    }
                    let parent_candidates = scene
                        .character_rig
                        .as_ref()
                        .map(|r| valid_bone_parent_candidates(r, bone.id))
                        .unwrap_or_default();
                    for (cand_id, cand_name) in &parent_candidates {
                        ui.push_id(*cand_id, |ui| {
                            if ui
                                .selectable_label(current_parent == Some(*cand_id), cand_name)
                                .clicked()
                                && current_parent != Some(*cand_id)
                            {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::ReparentBone {
                                        bone_id: bone.id,
                                        parent: Some(*cand_id),
                                    },
                                );
                            }
                        });
                    }
                });
        });

        let mut rest_pos = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.bone(bone.id))
            .map_or(bone.rest_pos, |b| b.rest_local.translation);
        let mut rest_changed = false;
        let mut rest_dragging = false;
        let mut rest_drag_stopped = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Rest Pos")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            for (prefix, val) in [
                ("X ", &mut rest_pos.x),
                ("Y ", &mut rest_pos.y),
                ("Z ", &mut rest_pos.z),
            ] {
                let resp = ui.add(
                    egui::DragValue::new(val)
                        .speed(0.02)
                        .prefix(prefix)
                        .fixed_decimals(2),
                );
                rest_changed |= resp.changed();
                rest_dragging |= resp.dragged();
                rest_drag_stopped |= resp.drag_stopped();
            }
        });
        if rest_changed || rest_drag_stopped {
            let bone_id = bone.id;
            crate::ui::commit_debounced_command(
                ui.ctx(),
                egui::Id::new(("bone_rest_pos_debounce", bone_id)),
                history,
                scene,
                rest_changed,
                rest_dragging,
                rest_drag_stopped,
                |s| {
                    s.character_rig
                        .as_ref()
                        .and_then(|r| r.bone(bone_id))
                        .map(|b| Command::SetBoneRestPosition {
                            bone_id,
                            position: b.rest_local.translation,
                        })
                },
                Command::SetBoneRestPosition {
                    bone_id,
                    position: rest_pos,
                },
            );
        }
    }
    ui.add_space(6.0);

    if let Some(bone) = active_bone {
        ui.add_space(4.0);

        let bone_id = bone.id;
        let name = bone.name;
        let rest_rot = bone.rest_rot;
        let pose_rot = bone.pose_rot;
        let delta_rot = rest_rot.inverse() * pose_rot;
        let (rx, ry, rz) = delta_rot.to_euler(glam::EulerRot::XYZ);
        let mut rx_deg = rx.to_degrees();
        let mut ry_deg = ry.to_degrees();
        let mut rz_deg = rz.to_degrees();

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("Bone: {name}"))
                    .strong()
                    .size(11.5)
                    .color(tokens::PRIMARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_enabled_ui(has_clips, |ui| {
                    if icons::hud_icon_button(ui, ToolIcon::Keyframe, "Key", false) {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetAnimationKeyframe {
                                clip_index: active_clip,
                                bone_id,
                                keyframe: Keyframe::rotation_only(playback_time, delta_rot),
                            },
                        );
                    }
                });
                if icons::hud_icon_button(ui, ToolIcon::Reset, "Reset bone pose", false) {
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetBoneRotation {
                            bone_id,
                            rotation: rest_rot,
                        },
                    );
                }
            });
        });

        let mut changed = false;
        let mut dragging = false;
        let mut drag_stopped = false;
        for resp in [
            ui.add(egui::Slider::new(&mut rx_deg, -180.0..=180.0).text("Pitch")),
            ui.add(egui::Slider::new(&mut ry_deg, -180.0..=180.0).text("Yaw")),
            ui.add(egui::Slider::new(&mut rz_deg, -180.0..=180.0).text("Roll")),
        ] {
            changed |= resp.changed();
            dragging |= resp.dragged();
            drag_stopped |= resp.drag_stopped();
        }
        if changed || drag_stopped {
            let next_delta = glam::Quat::from_euler(
                glam::EulerRot::XYZ,
                rx_deg.to_radians(),
                ry_deg.to_radians(),
                rz_deg.to_radians(),
            );
            crate::ui::commit_debounced_command(
                ui.ctx(),
                egui::Id::new(("bone_pose_debounce", bone_id)),
                history,
                scene,
                changed,
                dragging,
                drag_stopped,
                |s| {
                    s.character_rig
                        .as_ref()
                        .and_then(|r| r.bone(bone_id))
                        .map(|b| Command::SetBoneRotation {
                            bone_id,
                            rotation: b.pose_local.rotation,
                        })
                },
                Command::SetBoneRotation {
                    bone_id,
                    rotation: rest_rot * next_delta,
                },
            );
        }

        ui.add_space(6.0);
        ui.label(
            RichText::new("Stick Gizmo (Octahedral)")
                .strong()
                .size(12.0)
                .color(tokens::ON_SURFACE),
        );
        ui.horizontal(|ui| {
            if ui
                .checkbox(&mut scene.stick_gizmo.enabled, "Octahedral")
                .changed()
            {
                scene.dirty_viewport = true;
            }
            ui.checkbox(&mut scene.stick_gizmo.mirror_lr, "Mirror L/R");
        });
        ui.horizontal_wrapped(|ui| {
            for (mode, lbl) in [
                (tessel_core::StickGizmoMode::Roll, "Roll"),
                (tessel_core::StickGizmoMode::Pitch, "Pitch"),
                (tessel_core::StickGizmoMode::Yaw, "Yaw"),
                (tessel_core::StickGizmoMode::Twist, "Twist"),
                (tessel_core::StickGizmoMode::RollTwist, "R+T"),
            ] {
                if ui
                    .selectable_label(scene.stick_gizmo.mode == mode, lbl)
                    .clicked()
                {
                    scene.stick_gizmo.mode = mode;
                    scene.dirty_viewport = true;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Snap:")
                    .size(11.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            for (snap, lbl) in [(0.0f32, "Off"), (5.0, "5°"), (15.0, "15°"), (45.0, "45°")] {
                if ui
                    .selectable_label((scene.stick_gizmo.snap_deg - snap).abs() < 1e-3, lbl)
                    .clicked()
                {
                    scene.stick_gizmo.snap_deg = snap;
                }
            }
        });
        ui.horizontal(|ui| {
            let step = if scene.stick_gizmo.snap_deg > 0.0 {
                scene.stick_gizmo.snap_deg
            } else {
                15.0
            };
            for (lbl, delta_deg) in [
                (&format!("-{step:.0}°"), -step),
                (&format!("+{step:.0}°"), step),
            ] {
                if ui.small_button(lbl).clicked() {
                    let params = tessel_core::StickGizmoParams {
                        bone_id,
                        mode: scene.stick_gizmo.mode,
                        angle_deg: delta_deg,
                        chain_len: scene.stick_gizmo.twist_chain_len,
                        snap_deg: scene.stick_gizmo.snap_deg,
                        mirror_lr: scene.stick_gizmo.mirror_lr,
                        axis_lock: scene.stick_gizmo.axis_lock,
                    };
                    crate::ui::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::ApplyStickGizmoPose { params },
                    );
                }
            }
        });
    }

    rig_io
}

pub(super) fn toggle_bone_in_mask(
    current: Option<&[BoneId]>,
    bone_id: BoneId,
) -> Option<Vec<BoneId>> {
    let mut next = current.map(ToOwned::to_owned).unwrap_or_default();
    if let Some(pos) = next.iter().position(|b| *b == bone_id) {
        next.remove(pos);
    } else {
        next.push(bone_id);
    }
    if next.is_empty() {
        None
    } else {
        Some(next)
    }
}
