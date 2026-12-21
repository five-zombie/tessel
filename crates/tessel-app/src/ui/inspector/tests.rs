use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc;

use super::character_rig::{
    next_bone_name, rename_bone_if_changed, toggle_bone_in_mask, valid_bone_parent_candidates,
};
use super::direct_ai::apply_provider_selection;
use super::outliner::{
    apply_group_checkbox_toggle, build_outliner_tree_rows, create_outliner_group_command,
    create_outliner_node_command, create_studio_outliner_light_command,
    create_studio_outliner_node_command, rename_node_if_changed, valid_parent_candidates,
    MAX_OUTLINER_DEPTH, OUTLINER_SCROLL_RIGHT_PAD_PX, OUTLINER_SLOT_PX,
};
use super::voxel::tick_voxel_flipbook_preview;
use super::world::{show_scene_lights_subsection, show_selected_light_properties_section};
use crate::ui::icons::ToolIcon;
use tessel_ai::direct::{DirectAiResponse, PlannedToolCall};
use tessel_ai::AiProviderKind;
use tessel_core::{
    AppMode, BoneId, Command, HistoryStack, NodeId, PaletteIndex, Rgba8, SceneState,
    ViewportShadingMode,
};
use tessel_core::{CameraBookmark, EnvironmentSettings, PaletteEntry, PostProcessSettings};

use super::*;

/// Regression test: with enough swatches to force the vertical scrollbar
/// (which steals panel width), no painted shape may extend past the panel
/// edge — i.e. the swatch grid truly fits instead of clipping.
#[test]
fn palette_grid_never_overflows_panel() {
    let mut scene = SceneState::default();
    for raw in 9u8..=48 {
        if let Ok(idx) = PaletteIndex::new(raw) {
            scene.palette.set(
                idx,
                PaletteEntry::matte(format!("Test {raw}"), Rgba8::rgb(raw, raw, 200)),
            );
        }
    }
    let mut history = HistoryStack::new();

    let ctx = egui::Context::default();
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 600.0),
        )),
        ..Default::default()
    };
    let out = ctx.run(raw_input, |ctx| {
        egui::SidePanel::right("test_inspector")
            .exact_width(256.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show_palette_section(ui, &mut scene, &mut history);
                });
            });
    });
    let right_edge = 1280.0;
    let mut max_x = 0.0f32;
    for s in &out.shapes {
        max_x = max_x.max(s.shape.visual_bounding_rect().max.x);
    }
    assert!(
        max_x <= right_edge + 0.5,
        "palette paints past the panel edge: max_x={max_x}"
    );
}

#[test]
fn toggle_bone_in_mask_adds_removes_and_clears_to_none() {
    let b1 = BoneId(1);
    let b2 = BoneId(2);
    let m1 = toggle_bone_in_mask(None, b1);
    assert_eq!(m1, Some(vec![b1]));

    let m2 = toggle_bone_in_mask(m1.as_deref(), b2);
    assert_eq!(m2, Some(vec![b1, b2]));

    let m3 = toggle_bone_in_mask(m2.as_deref(), b1);
    assert_eq!(m3, Some(vec![b2]));

    let m4 = toggle_bone_in_mask(m3.as_deref(), b2);
    assert_eq!(m4, None);
}

#[test]
fn rename_node_if_changed_commits_trimmed_and_ignores_blank_or_same() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Helmet".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();

    assert!(!rename_node_if_changed(
        &mut scene,
        &mut history,
        node_id,
        "   "
    ));
    assert!(!rename_node_if_changed(
        &mut scene,
        &mut history,
        node_id,
        "Helmet"
    ));
    assert!(rename_node_if_changed(
        &mut scene,
        &mut history,
        node_id,
        "  AltynHelmet  "
    ));
    assert_eq!(scene.nodes[&node_id].name, "AltynHelmet");

    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes[&node_id].name, "Helmet");
}

#[test]
fn inspector_renders_outliner_and_character_rig_without_panic() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Torso".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    history
        .execute(&mut scene, Command::ApplyHumanoidRig)
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetNodeVisibility {
                node_id,
                visible: false,
            },
        )
        .unwrap();

    let ctx = egui::Context::default();
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 720.0),
        )),
        ..Default::default()
    };
    let out = ctx.run(raw_input, |ctx| {
        egui::SidePanel::right("test_inspector_v23")
            .exact_width(256.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show_character_rig_section(ui, &mut scene, &mut history);
                    let mut rename_state = OutlinerRenameState::default();
                    show_outliner_section(ui, &mut scene, &mut history, &mut rename_state);
                });
            });
    });
    assert!(!out.shapes.is_empty());
}

#[test]
fn c1_gui_parity_controls_render_and_dispatch_commands() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let default_material = scene.active_color;
    history
        .execute(
            &mut scene,
            Command::CreateTerrainMesh {
                name: "ParityTerrain".into(),
                params: tessel_core::TerrainParams {
                    width: 8.0,
                    depth: 8.0,
                    subdiv_x: 8,
                    subdiv_z: 8,
                    height_scale: 1.5,
                    seed: 42,
                    octaves: 3,
                    frequency: 0.35,
                    island_falloff: 0.3,
                    heights: None,
                    palette_bands: Vec::new(),
                    default_material,
                    smooth_shading: false,
                },
                transform: tessel_core::Transform::default(),
            },
        )
        .unwrap();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetShadingMode(tessel_core::ViewportShadingMode::NprSumie),
        )
        .unwrap();
    assert_eq!(
        scene.shading_mode,
        tessel_core::ViewportShadingMode::NprSumie
    );

    let ctx = egui::Context::default();
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 720.0),
        )),
        ..Default::default()
    };
    let out = ctx.run(raw_input, |ctx| {
        egui::SidePanel::right("test_inspector_c1")
            .exact_width(256.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut show_gizmo = true;
                    let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
                    let mut free_view = false;
                    let mut render_preview = false;
                    let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
                    show_transform_section(
                        ui,
                        &mut scene,
                        &mut history,
                        &mut show_gizmo,
                        &mut gizmo_mode,
                        &mut free_view,
                        &mut render_preview,
                        &mut tool,
                    );
                });
            });
    });
    assert!(!out.shapes.is_empty());
}

fn find_text_center_in_shape(shape: &egui::epaint::Shape, target: &str) -> Option<egui::Pos2> {
    match shape {
        egui::epaint::Shape::Text(t) if t.galley.job.text == target => {
            Some(t.pos + t.galley.size() * 0.5)
        }
        egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| find_text_center_in_shape(s, target)),
        _ => None,
    }
}

fn find_label_center(shapes: &[egui::epaint::ClippedShape], target: &str) -> Option<egui::Pos2> {
    shapes
        .iter()
        .find_map(|cs| find_text_center_in_shape(&cs.shape, target))
}

fn click_at(ctx: &egui::Context, pos: egui::Pos2, mut draw: impl FnMut(&egui::Context)) {
    let screen_h = (pos.y + 400.0).max(1600.0);
    let press = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, screen_h),
        )),
        events: vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    let _ = ctx.run(press, &mut draw);
    let release = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, screen_h),
        )),
        events: vec![egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        ..Default::default()
    };
    let _ = ctx.run(release, &mut draw);
}

#[test]
fn c1_click_simulation_bake_smart_mat_validate_and_floor() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "ClickCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();

    let ctx = egui::Context::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 720.0),
        )),
        ..Default::default()
    };
    let draw_inspector =
        |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
            egui::SidePanel::right("test_click_c1")
                .exact_width(256.0)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let mut show_gizmo = true;
                        let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
                        let mut free_view = false;
                        let mut render_preview = false;
                        let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
                        show_transform_section(
                            ui,
                            scene,
                            history,
                            &mut show_gizmo,
                            &mut gizmo_mode,
                            &mut free_view,
                            &mut render_preview,
                            &mut tool,
                        );
                        if scene.active_mode != AppMode::Pixel {
                            show_inspector_group(
                                ui,
                                "inspector_group_lighting_atmosphere",
                                "Lighting & Atmosphere",
                                false,
                                |ui| {
                                    show_lighting_and_atmosphere_section(ui, scene, history);
                                },
                            );
                        }
                    });
                });
        };

    let wait_async_bake =
        |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while crate::ui::inspector_mesh_bake::is_async_bake_busy(ctx) {
                crate::ui::inspector_mesh_bake::poll_async_bake_job(ctx, scene, history);
                if !crate::ui::inspector_mesh_bake::is_async_bake_busy(ctx) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "async bake job timed out"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            crate::ui::inspector_mesh_bake::poll_async_bake_job(ctx, scene, history);
        };

    let out = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    let bake_pos = find_label_center(&out.shapes, "Bake AO").unwrap();
    click_at(&ctx, bake_pos, |c| {
        draw_inspector(c, &mut scene, &mut history)
    });
    wait_async_bake(&ctx, &mut scene, &mut history);
    assert!(scene.lowpoly_meshes[&node_id].ao_map.is_some());

    // Re-render frame so Smart Mat button is enabled again after Bake AO finishes.
    let out_after_ao = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    let smart_pos = find_label_center(&out_after_ao.shapes, "Smart Mat").unwrap();
    click_at(&ctx, smart_pos, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    wait_async_bake(&ctx, &mut scene, &mut history);
    assert!(scene.lowpoly_meshes[&node_id].texture.is_some());
    assert!(scene.lowpoly_meshes[&node_id].ao_map.is_some());

    let val_pos = find_label_center(&out.shapes, "Validate").unwrap();
    click_at(&ctx, val_pos, |c| {
        draw_inspector(c, &mut scene, &mut history)
    });
    let msg = ctx
        .data(|d| d.get_temp::<String>(egui::Id::new(("topo_report", scene.scene_uid(), node_id))));
    assert!(msg.unwrap().contains("Topology OK"));

    // Character Floor clamp click simulation
    history
        .execute(&mut scene, Command::ApplyHumanoidRig)
        .unwrap();
    let root_id = scene.character_rig.as_ref().unwrap().bones[0].id;
    history
        .execute(
            &mut scene,
            Command::SetBoneTranslation {
                bone_id: root_id,
                translation: glam::Vec3::new(0.0, 2.0, 0.0),
            },
        )
        .unwrap();
    let draw_rig = |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
        egui::SidePanel::right("test_click_floor")
            .exact_width(256.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show_character_rig_section(ui, scene, history);
                });
            });
    };
    let rig_out = ctx.run(base_input, |c| draw_rig(c, &mut scene, &mut history));
    let floor_pos = find_label_center(&rig_out.shapes, "Floor").unwrap();
    click_at(&ctx, floor_pos, |c| draw_rig(c, &mut scene, &mut history));
    let root_y = scene.character_rig.as_ref().unwrap().bones[0]
        .pose_local
        .translation
        .y;
    assert!(root_y < 1.0, "Floor click must lower root y, got {root_y}");
}

#[test]
fn direct_ai_ui_state_poll_response_executes_tools_and_surfaces_errors() {
    let dir = std::env::temp_dir().join("tessel_c2_direct_ai_ui_test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let mut ai_state = DirectAiUiState::default();

    let (tx, rx) = mpsc::channel();
    ai_state.pending = Some(rx);
    tx.send(Ok(DirectAiResponse {
        reply: "Built a centered cube.".into(),
        tool_calls: vec![tessel_ai::direct::PlannedToolCall {
            name: "mesh_create_primitive".into(),
            arguments: serde_json::json!({
                "name": "AiCube",
                "kind": "cube",
                "size": 1.0,
                "anchor": "center"
            }),
        }],
    }))
    .unwrap();

    ai_state.poll_response(&mut scene, &mut history, &dir);
    assert!(ai_state.pending.is_none());
    assert_eq!(scene.lowpoly_meshes.len(), 1);
    let ok_msg = ai_state
        .last_result
        .as_ref()
        .unwrap()
        .as_ref()
        .unwrap()
        .as_str();
    assert!(ok_msg.contains("[OK] mesh_create_primitive"));
    assert!(ok_msg.contains("Built a centered cube."));

    // Error path surfaces directly to last_result without panicking or losing scene state.
    let (tx2, rx2) = mpsc::channel();
    ai_state.pending = Some(rx2);
    tx2.send(Err("provider status 401: <redacted>".into()))
        .unwrap();
    ai_state.poll_response(&mut scene, &mut history, &dir);
    assert!(matches!(
        &ai_state.last_result,
        Some(Err(msg)) if msg.contains("401")
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn apply_provider_selection_uses_saved_settings_profile() {
    let target_provider = AiProviderKind::ALL
        .into_iter()
        .find(|p| *p != AiProviderKind::Ollama)
        .unwrap();
    let mut settings = crate::settings::AppSettings::default();
    settings.set_profile(
        target_provider,
        crate::settings::ProviderProfile {
            model: "custom-model-v2".into(),
            base_url: "http://127.0.0.1:9999/v1".into(),
        },
    );
    let mut ai_state = DirectAiUiState::default();
    apply_provider_selection(&mut ai_state, &settings, target_provider);
    assert_eq!(ai_state.config.provider, target_provider);
    assert_eq!(ai_state.config.model, "custom-model-v2");
    assert_eq!(ai_state.config.base_url, "http://127.0.0.1:9999/v1");
}

#[test]
fn outliner_add_button_creates_unique_mode_appropriate_nodes() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // Voxel mode: adds unique VoxelVolume nodes.
    scene.active_mode = AppMode::Voxel;
    let cmd1 = create_outliner_node_command(&scene);
    history.execute(&mut scene, cmd1).unwrap();
    let cmd2 = create_outliner_node_command(&scene);
    history.execute(&mut scene, cmd2).unwrap();
    assert_eq!(scene.voxel_volumes.len(), 2);
    let names: Vec<&str> = scene.nodes.values().map(|n| n.name.as_str()).collect();
    assert!(names.contains(&"Voxel Volume"));
    assert!(names.contains(&"Voxel Volume 2"));

    // Character mode (`CH-07`): applies Humanoid rig when none exists, then adds child bones (never raw Mesh/Voxel).
    scene.active_mode = AppMode::Character;
    assert!(scene.character_rig.is_none());
    let cmd_ch_rig = create_outliner_node_command(&scene);
    assert!(matches!(cmd_ch_rig, Command::ApplyHumanoidRig));
    history.execute(&mut scene, cmd_ch_rig).unwrap();
    assert_eq!(scene.voxel_volumes.len(), 2);
    let bone_count_before = scene.character_rig.as_ref().unwrap().bones.len();

    let cmd_ch_bone = create_outliner_node_command(&scene);
    assert!(matches!(cmd_ch_bone, Command::AddBone { .. }));
    history.execute(&mut scene, cmd_ch_bone).unwrap();
    assert_eq!(
        scene.character_rig.as_ref().unwrap().bones.len(),
        bone_count_before + 1
    );

    // Pixel mode: adds PixelCanvas.
    scene.active_mode = AppMode::Pixel;
    let cmd_px = create_outliner_node_command(&scene);
    history.execute(&mut scene, cmd_px).unwrap();
    assert_eq!(scene.pixel_canvases.len(), 1);

    // LowPoly mode: adds LowPolyMesh.
    scene.active_mode = AppMode::LowPoly;
    let cmd_lp = create_outliner_node_command(&scene);
    history.execute(&mut scene, cmd_lp).unwrap();
    assert_eq!(scene.lowpoly_meshes.len(), 1);
}

#[test]
fn outliner_tree_orders_hierarchy_and_falls_back_for_orphans() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "RootGroup".into(),
                transform: tessel_core::Transform::default(),
                parent: None,
            },
        )
        .unwrap();
    let root_group_id = scene.selected_node.unwrap();

    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "SubGroup".into(),
                transform: tessel_core::Transform::default(),
                parent: Some(root_group_id),
            },
        )
        .unwrap();
    let sub_group_id = scene.selected_node.unwrap();

    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "LeafCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let leaf_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: leaf_id,
                parent: Some(sub_group_id),
            },
        )
        .unwrap();

    // Inject an orphan node pointing to a non-existent parent ID.
    let orphan_id = scene.allocate_node_id();
    scene.nodes.insert(
        orphan_id,
        tessel_core::SceneNode {
            id: orphan_id,
            name: "Orphan".into(),
            kind: tessel_core::NodeKind::Group,
            visible: true,
            parent: Some(NodeId(999_999)),
            transform: tessel_core::Transform::default(),
        },
    );

    let rows = build_outliner_tree_rows(&scene, &BTreeSet::new());
    let summary: Vec<(&str, usize, bool)> = rows
        .iter()
        .map(|r| (r.name.as_str(), r.depth, r.has_children))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("RootGroup", 0, true),
            ("SubGroup", 1, true),
            ("LeafCube", 2, false),
            ("Orphan", 0, false),
        ]
    );
}

#[test]
fn outliner_tree_collapse_hides_descendants_but_keeps_siblings() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "GroupA".into(),
                transform: tessel_core::Transform::default(),
                parent: None,
            },
        )
        .unwrap();
    let group_a = scene.selected_node.unwrap();

    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "ChildA1".into(),
                transform: tessel_core::Transform::default(),
                parent: Some(group_a),
            },
        )
        .unwrap();
    let child_a1 = scene.selected_node.unwrap();

    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "GrandChildA1".into(),
                transform: tessel_core::Transform::default(),
                parent: Some(child_a1),
            },
        )
        .unwrap();

    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "SiblingB".into(),
                transform: tessel_core::Transform::default(),
                parent: None,
            },
        )
        .unwrap();

    let mut collapsed = BTreeSet::new();
    collapsed.insert(group_a);
    let rows = build_outliner_tree_rows(&scene, &collapsed);
    let names: Vec<(&str, usize, bool, bool)> = rows
        .iter()
        .map(|r| (r.name.as_str(), r.depth, r.has_children, r.collapsed))
        .collect();
    assert_eq!(
        names,
        vec![("GroupA", 0, true, true), ("SiblingB", 0, false, false),]
    );
}

#[test]
fn outliner_tree_handles_cycles_with_16_hop_guard_without_dropping_nodes() {
    let mut scene = SceneState::new();
    let id1 = scene.allocate_node_id();
    let id2 = scene.allocate_node_id();
    let id3 = scene.allocate_node_id();
    scene.nodes.insert(
        id1,
        tessel_core::SceneNode {
            id: id1,
            name: "CycleA".into(),
            kind: tessel_core::NodeKind::Group,
            visible: true,
            parent: Some(id2),
            transform: tessel_core::Transform::default(),
        },
    );
    scene.nodes.insert(
        id2,
        tessel_core::SceneNode {
            id: id2,
            name: "CycleB".into(),
            kind: tessel_core::NodeKind::Group,
            visible: true,
            parent: Some(id1),
            transform: tessel_core::Transform::default(),
        },
    );
    scene.nodes.insert(
        id3,
        tessel_core::SceneNode {
            id: id3,
            name: "CycleChild".into(),
            kind: tessel_core::NodeKind::Group,
            visible: true,
            parent: Some(id2),
            transform: tessel_core::Transform::default(),
        },
    );

    let rows = build_outliner_tree_rows(&scene, &BTreeSet::new());
    assert_eq!(rows.len(), 3);
    let ids: BTreeSet<NodeId> = rows.iter().map(|r| r.id).collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.contains(&id1));
    assert!(ids.contains(&id2));
    assert!(ids.contains(&id3));
    assert_eq!(rows[0].depth, 0);

    // Also verify a chain deeper than MAX_OUTLINER_DEPTH terminates and renders every node once.
    let mut deep_scene = SceneState::new();
    let mut prev: Option<NodeId> = None;
    for idx in 0..=(MAX_OUTLINER_DEPTH + 4) {
        let nid = deep_scene.allocate_node_id();
        deep_scene.nodes.insert(
            nid,
            tessel_core::SceneNode {
                id: nid,
                name: format!("Deep{idx}"),
                kind: tessel_core::NodeKind::Group,
                visible: true,
                parent: prev,
                transform: tessel_core::Transform::default(),
            },
        );
        prev = Some(nid);
    }
    let deep_rows = build_outliner_tree_rows(&deep_scene, &BTreeSet::new());
    assert_eq!(deep_rows.len(), MAX_OUTLINER_DEPTH + 5);
    assert!(deep_rows.iter().all(|r| r.depth <= MAX_OUTLINER_DEPTH));
    let unique: BTreeSet<NodeId> = deep_rows.iter().map(|r| r.id).collect();
    assert_eq!(unique.len(), deep_rows.len());
}

#[test]
fn valid_parent_candidates_excludes_self_and_all_descendants() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    for name in ["Root", "Child", "GrandChild", "Other"] {
        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: name.into(),
                    transform: tessel_core::Transform::default(),
                    parent: None,
                },
            )
            .unwrap();
    }
    let ids: BTreeMap<String, NodeId> = scene
        .nodes
        .values()
        .map(|n| (n.name.clone(), n.id))
        .collect();
    let root_id = ids["Root"];
    let child_id = ids["Child"];
    let grandchild_id = ids["GrandChild"];
    let other_id = ids["Other"];

    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: child_id,
                parent: Some(root_id),
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: grandchild_id,
                parent: Some(child_id),
            },
        )
        .unwrap();

    let root_candidates: Vec<NodeId> = valid_parent_candidates(&scene, root_id)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(root_candidates, vec![other_id]);

    let child_candidates: Vec<NodeId> = valid_parent_candidates(&scene, child_id)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(child_candidates, vec![root_id, other_id]);
}

#[test]
fn outliner_create_group_and_reparent_commands_work_with_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // No selection -> creates root Group.
    let cmd1 = create_outliner_group_command(&scene);
    history.execute(&mut scene, cmd1).unwrap();
    let group1 = scene.selected_node.unwrap();
    assert_eq!(scene.nodes[&group1].kind, tessel_core::NodeKind::Group);
    assert_eq!(scene.nodes[&group1].parent, None);
    assert_eq!(scene.nodes[&group1].name, "Group");

    // Group selected -> nests new Group inside selected Group.
    let cmd2 = create_outliner_group_command(&scene);
    history.execute(&mut scene, cmd2).unwrap();
    let group2 = scene.selected_node.unwrap();
    assert_eq!(scene.nodes[&group2].parent, Some(group1));
    assert_eq!(scene.nodes[&group2].name, "Group 2");

    // Non-group selected -> creates root Group.
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Prop".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let prop_id = scene.selected_node.unwrap();
    let cmd3 = create_outliner_group_command(&scene);
    history.execute(&mut scene, cmd3).unwrap();
    let group3 = scene.selected_node.unwrap();
    assert_eq!(scene.nodes[&group3].parent, None);

    // Reparent Prop inside Group 2 and undo back to root.
    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: prop_id,
                parent: Some(group2),
            },
        )
        .unwrap();
    assert_eq!(scene.nodes[&prop_id].parent, Some(group2));
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.nodes[&prop_id].parent, None);
}

#[test]
fn outliner_click_group_button_and_parent_selector_render_cleanly() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let mut rename_state = OutlinerRenameState::default();

    let ctx = egui::Context::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 720.0),
        )),
        ..Default::default()
    };
    let draw_outliner = |ctx: &egui::Context,
                         scene: &mut SceneState,
                         history: &mut HistoryStack,
                         rename_state: &mut OutlinerRenameState| {
        egui::SidePanel::right("test_outliner_g2")
            .exact_width(256.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show_outliner_section(ui, scene, history, rename_state);
                    let mut show_gizmo = false;
                    let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
                    let mut free_view = false;
                    let mut render_preview = false;
                    let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
                    show_transform_section(
                        ui,
                        scene,
                        history,
                        &mut show_gizmo,
                        &mut gizmo_mode,
                        &mut free_view,
                        &mut render_preview,
                        &mut tool,
                    );
                });
            });
    };

    let out = ctx.run(base_input, |c| {
        draw_outliner(c, &mut scene, &mut history, &mut rename_state);
    });
    let add_group_pos = find_label_center(&out.shapes, "+ Group").unwrap();
    click_at(&ctx, add_group_pos, |c| {
        draw_outliner(c, &mut scene, &mut history, &mut rename_state);
    });
    assert_eq!(scene.nodes.len(), 1);
    let group_id = scene.selected_node.unwrap();
    assert_eq!(scene.nodes[&group_id].kind, tessel_core::NodeKind::Group);

    // Deleted node IDs are pruned from collapsed_nodes automatically.
    rename_state.collapsed_nodes.insert(NodeId(987_654));
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        },
        |c| {
            draw_outliner(c, &mut scene, &mut history, &mut rename_state);
        },
    );
    assert!(rename_state.collapsed_nodes.is_empty());
}

#[test]
fn next_bone_name_generates_unique_names() {
    let mut rig = tessel_core::CharacterRig::default();
    assert_eq!(next_bone_name(&rig, "Root"), "Root");
    assert_eq!(next_bone_name(&rig, "Bone"), "Bone");

    let add = |rig: &mut tessel_core::CharacterRig, id: u32, name: &str| {
        rig.bones.push(tessel_core::Bone::new(
            BoneId(id),
            name.to_string(),
            None,
            tessel_core::Transform::default(),
        ));
    };
    add(&mut rig, 0, "Root");
    assert_eq!(next_bone_name(&rig, "Root"), "Root 2");
    add(&mut rig, 1, "Root 2");
    assert_eq!(next_bone_name(&rig, "Root"), "Root 3");
    add(&mut rig, 2, "Bone");
    assert_eq!(next_bone_name(&rig, "Bone"), "Bone 2");
}

#[test]
fn valid_bone_parent_candidates_excludes_self_descendants_and_cycles() {
    let mut rig = tessel_core::CharacterRig::default();
    rig.bones.push(tessel_core::Bone::new(
        BoneId(0),
        "Root",
        None,
        tessel_core::Transform::default(),
    ));
    rig.bones.push(tessel_core::Bone::new(
        BoneId(1),
        "Spine",
        Some(BoneId(0)),
        tessel_core::Transform::default(),
    ));
    rig.bones.push(tessel_core::Bone::new(
        BoneId(2),
        "Head",
        Some(BoneId(1)),
        tessel_core::Transform::default(),
    ));
    rig.bones.push(tessel_core::Bone::new(
        BoneId(3),
        "Arm",
        None,
        tessel_core::Transform::default(),
    ));

    let root_cands: Vec<BoneId> = valid_bone_parent_candidates(&rig, BoneId(0))
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(root_cands, vec![BoneId(3)]);

    let spine_cands: Vec<BoneId> = valid_bone_parent_candidates(&rig, BoneId(1))
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(spine_cands, vec![BoneId(0), BoneId(3)]);

    // Cyclic parent links must terminate cleanly without hanging.
    let mut cyclic = tessel_core::CharacterRig::default();
    cyclic.bones.push(tessel_core::Bone::new(
        BoneId(10),
        "CycleA",
        Some(BoneId(11)),
        tessel_core::Transform::default(),
    ));
    cyclic.bones.push(tessel_core::Bone::new(
        BoneId(11),
        "CycleB",
        Some(BoneId(10)),
        tessel_core::Transform::default(),
    ));
    cyclic.bones.push(tessel_core::Bone::new(
        BoneId(12),
        "Free",
        None,
        tessel_core::Transform::default(),
    ));
    let cyclic_cands: Vec<BoneId> = valid_bone_parent_candidates(&cyclic, BoneId(12))
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert!(cyclic_cands.is_empty());
}

#[test]
fn custom_rig_builder_full_command_and_undo_flow() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();

    // 1. New Empty Rig
    history
        .execute(
            &mut scene,
            Command::SetCharacterRig {
                rig: Some(tessel_core::CharacterRig::default()),
            },
        )
        .unwrap();
    assert!(scene.character_rig.as_ref().unwrap().bones.is_empty());

    // 2. + Root Bone
    let root_name = next_bone_name(scene.character_rig.as_ref().unwrap(), "Root");
    history
        .execute(
            &mut scene,
            Command::AddBone {
                name: root_name,
                parent: None,
                position: glam::Vec3::new(0.0, 0.8, 0.0),
            },
        )
        .unwrap();
    let root_id = scene.character_rig.as_ref().unwrap().bones[0].id;

    // 3. + Child Bone
    let child_name = next_bone_name(scene.character_rig.as_ref().unwrap(), "Bone");
    history
        .execute(
            &mut scene,
            Command::AddBone {
                name: child_name,
                parent: Some(root_id),
                position: glam::Vec3::new(0.0, 0.25, 0.0),
            },
        )
        .unwrap();
    let child_id = scene.character_rig.as_ref().unwrap().bones[1].id;
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(child_id)
            .unwrap()
            .parent,
        Some(root_id)
    );

    // 4. RenameBone (empty/unchanged are no-ops)
    assert!(!rename_bone_if_changed(&mut scene, &mut history, child_id, "   ").unwrap());
    assert!(!rename_bone_if_changed(&mut scene, &mut history, child_id, "Bone").unwrap());
    assert!(rename_bone_if_changed(&mut scene, &mut history, child_id, "Pelvis").unwrap());
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(child_id)
            .unwrap()
            .name,
        "Pelvis"
    );

    // 5. ReparentBone (to None / root, then undo back to root_id)
    history
        .execute(
            &mut scene,
            Command::ReparentBone {
                bone_id: child_id,
                parent: None,
            },
        )
        .unwrap();
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(child_id)
            .unwrap()
            .parent,
        None
    );
    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(child_id)
            .unwrap()
            .parent,
        Some(root_id)
    );

    // 6. SetBoneRestPosition
    let target_pos = glam::Vec3::new(1.0, 2.0, -0.5);
    history
        .execute(
            &mut scene,
            Command::SetBoneRestPosition {
                bone_id: child_id,
                position: target_pos,
            },
        )
        .unwrap();
    assert_eq!(
        scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(child_id)
            .unwrap()
            .rest_local
            .translation,
        target_pos
    );

    // 7. RemoveBone removes root + child subtree, and Undo restores both.
    history
        .execute(&mut scene, Command::RemoveBone { bone_id: root_id })
        .unwrap();
    assert!(scene.character_rig.as_ref().unwrap().bones.is_empty());
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 2);
}

#[test]
fn show_character_rig_section_renders_none_empty_and_biped_cleanly() {
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Character;
    let mut history = HistoryStack::new();

    let ctx = egui::Context::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 720.0),
        )),
        ..Default::default()
    };
    let draw_rig = |ctx: &egui::Context,
                    scene: &mut SceneState,
                    history: &mut HistoryStack,
                    last_req: &mut super::super::RigIoRequests| {
        egui::SidePanel::right("test_rig_builder_g4")
            .exact_width(256.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    *last_req = show_character_rig_section(ui, scene, history);
                });
            });
    };

    // 1. None rig: renders Apply Biped, New Empty Rig, Import Rig.
    let mut req = super::super::RigIoRequests::default();
    let out_none = ctx.run(base_input.clone(), |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert!(find_label_center(&out_none.shapes, "Apply Biped").is_some());
    let new_empty_pos = find_label_center(&out_none.shapes, "New Empty Rig").unwrap();
    let import_pos = find_label_center(&out_none.shapes, "Import Rig").unwrap();

    // Click Import Rig -> requests.import_rig == true
    click_at(&ctx, import_pos, |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert!(req.import_rig);

    // Click New Empty Rig -> creates empty CharacterRig
    click_at(&ctx, new_empty_pos, |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert!(scene
        .character_rig
        .as_ref()
        .is_some_and(|r| r.bones.is_empty()));

    // 2. Empty rig: Bone Builder is visible; + Root Bone & + Child Bone work; Export Rig works.
    let out_empty = ctx.run(base_input.clone(), |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert!(find_label_center(&out_empty.shapes, "Bone Builder").is_some());
    let add_root_pos = find_label_center(&out_empty.shapes, "+ Root Bone").unwrap();
    let export_pos = find_label_center(&out_empty.shapes, "Export Rig").unwrap();

    click_at(&ctx, export_pos, |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert!(req.export_rig);

    click_at(&ctx, add_root_pos, |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 1);
    assert!(scene.selected_bone.is_some());

    let out_one = ctx.run(base_input.clone(), |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    let add_child_pos = find_label_center(&out_one.shapes, "+ Child Bone").unwrap();
    click_at(&ctx, add_child_pos, |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 2);

    let out_two = ctx.run(base_input.clone(), |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    let del_pos = find_label_center(&out_two.shapes, "Delete").unwrap();
    click_at(&ctx, del_pos, |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 1);

    // 3. Populated Biped rig renders cleanly without panic.
    history.execute(&mut scene, Command::ApplyBipedRig).unwrap();
    let out_biped = ctx.run(base_input, |c| {
        draw_rig(c, &mut scene, &mut history, &mut req);
    });
    assert!(!out_biped.shapes.is_empty());
}

#[test]
fn h4b_palette_material_inspector_expands_and_updates_entry_with_undo() {
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Voxel;
    let mut history = HistoryStack::new();
    let active_idx = scene.active_color;
    let original_entry = scene.palette.get(active_idx).cloned().unwrap();

    let ctx = egui::Context::default();
    ctx.style_mut(|s| s.animation_time = 0.0);
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 1200.0),
        )),
        ..Default::default()
    };
    let draw_palette = |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
        egui::SidePanel::right("test_h4b_palette")
            .exact_width(256.0)
            .resizable(false)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show_palette_section(ui, scene, history);
                });
            });
    };

    let out_closed = ctx.run(base_input.clone(), |c| {
        draw_palette(c, &mut scene, &mut history);
    });
    let header_pos = find_label_center(&out_closed.shapes, "Palette Material").unwrap();
    click_at(&ctx, header_pos, |c| {
        draw_palette(c, &mut scene, &mut history)
    });

    let out_open = ctx.run(base_input, |c| {
        draw_palette(c, &mut scene, &mut history);
    });
    for slider_label in ["Roughness", "Metallic", "Emissive", "Transmission", "IOR"] {
        assert!(
            find_label_center(&out_open.shapes, slider_label).is_some(),
            "expected palette material slider `{slider_label}` when expanded"
        );
    }

    let mut updated = original_entry.clone();
    updated.roughness = 0.2;
    updated.metallic = 0.75;
    updated.emissive = 4.5;
    updated.transmission = 0.8;
    updated.ior = 1.75;
    history
        .execute(
            &mut scene,
            Command::SetPaletteEntry {
                index: active_idx,
                entry: updated.clone(),
            },
        )
        .unwrap();
    assert_eq!(scene.palette.get(active_idx), Some(&updated));

    history.undo(&mut scene).unwrap();
    assert_eq!(scene.palette.get(active_idx), Some(&original_entry));
}

#[test]
fn h4b_post_process_and_lowpoly_material_inspector_modes_and_undo() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "H4bCube".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();

    let ctx = egui::Context::default();
    ctx.style_mut(|s| s.animation_time = 0.0);
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 2400.0),
        )),
        ..Default::default()
    };
    let draw_inspector =
        |ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack| {
            egui::SidePanel::right("test_h4b_inspector")
                .exact_width(256.0)
                .resizable(false)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let mut show_gizmo = false;
                        let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
                        let mut free_view = false;
                        let mut render_preview = false;
                        let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
                        show_transform_section(
                            ui,
                            scene,
                            history,
                            &mut show_gizmo,
                            &mut gizmo_mode,
                            &mut free_view,
                            &mut render_preview,
                            &mut tool,
                        );
                        if scene.active_mode != AppMode::Pixel {
                            show_inspector_group(
                                ui,
                                "inspector_group_lighting_atmosphere",
                                "Lighting & Atmosphere",
                                false,
                                |ui| {
                                    show_lighting_and_atmosphere_section(ui, scene, history);
                                },
                            );
                        }
                    });
                });
        };

    // 1. LowPoly renders new PBR Material sliders and Post-Processing header.
    let out_lp = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    for label in ["Emissive Intensity", "Transmission", "IOR"] {
        assert!(
            find_label_center(&out_lp.shapes, label).is_some(),
            "expected LowPoly PBR slider `{label}`"
        );
    }
    let pp_header_pos = find_label_center(&out_lp.shapes, "Lighting & Atmosphere").unwrap();

    // Verify Command::SetMeshMaterial updates & undo for the new H1/H4b fields.
    let orig_mat = scene.lowpoly_meshes[&node_id].material;
    let mut custom_mat = orig_mat;
    custom_mat.emissive_intensity = 6.5;
    custom_mat.transmission = 0.9;
    custom_mat.ior = 1.65;
    history
        .execute(
            &mut scene,
            Command::SetMeshMaterial {
                node_id,
                material: custom_mat,
            },
        )
        .unwrap();
    assert_eq!(scene.lowpoly_meshes[&node_id].material, custom_mat);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.lowpoly_meshes[&node_id].material, orig_mat);

    // 2. Expand "Post-Processing & Atmosphere" and toggle Bloom, Fog, ACES, Reset.
    click_at(&ctx, pp_header_pos, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    let out_open = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    let bloom_pos = find_label_center(&out_open.shapes, "Bloom").unwrap();
    assert!(find_label_center(&out_open.shapes, "Exposure").is_some());
    assert!(find_label_center(&out_open.shapes, "ACES Tone Mapping").is_some());
    assert!(find_label_center(&out_open.shapes, "Atmospheric Fog").is_some());
    assert!(find_label_center(&out_open.shapes, "Reset").is_some());

    click_at(&ctx, bloom_pos, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(scene.post_process.bloom_enabled);

    let out_bloom = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(find_label_center(&out_bloom.shapes, "Threshold").is_some());
    assert!(find_label_center(&out_bloom.shapes, "Intensity").is_some());

    let fog_pos = find_label_center(&out_bloom.shapes, "Atmospheric Fog").unwrap();
    click_at(&ctx, fog_pos, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(scene.post_process.fog_enabled);

    let out_fog = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    for fog_label in ["Fog Color", "Density", "Start", "Height Falloff"] {
        assert!(
            find_label_center(&out_fog.shapes, fog_label).is_some(),
            "expected fog control `{fog_label}`"
        );
    }

    let aces_pos = find_label_center(&out_fog.shapes, "ACES Tone Mapping").unwrap();
    click_at(&ctx, aces_pos, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(!scene.post_process.aces_enabled);

    let out_aces = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    let ssao_pos = find_label_center(&out_aces.shapes, "Screen-Space AO (SSAO)").unwrap();
    click_at(&ctx, ssao_pos, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(scene.post_process.ssao_enabled);

    let out_ssao = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(find_label_center(&out_ssao.shapes, "Radius (m)").is_some());
    assert!(find_label_center(&out_ssao.shapes, "Bias").is_some());
    assert!(find_label_center(&out_ssao.shapes, "Contrast").is_some());
    assert!(find_label_center(&out_ssao.shapes, "Saturation").is_some());
    assert!(find_label_center(&out_ssao.shapes, "Vignette").is_some());

    let dof_pos = find_label_center(&out_ssao.shapes, "Depth of Field (DoF)").unwrap();
    click_at(&ctx, dof_pos, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(scene.post_process.dof_enabled);
    let out_dof = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(find_label_center(&out_dof.shapes, "Focus Dist (m)").is_some());
    assert!(find_label_center(&out_dof.shapes, "Aperture").is_some());

    let reset_pos = find_label_center(&out_dof.shapes, "Reset").unwrap();
    click_at(&ctx, reset_pos, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert_eq!(scene.post_process, PostProcessSettings::default());

    // Undo Reset restores previous post-processing state.
    history.undo(&mut scene).unwrap();
    assert!(scene.post_process.dof_enabled);
    assert!(scene.post_process.ssao_enabled);
    assert!(scene.post_process.bloom_enabled);
    assert!(scene.post_process.fog_enabled);
    assert!(!scene.post_process.aces_enabled);

    // 3. Voxel + NprSumie renders Post-Processing section with NPR bypass hint.
    history
        .execute(&mut scene, Command::SetMode(AppMode::Voxel))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::SetShadingMode(ViewportShadingMode::NprSumie),
        )
        .unwrap();
    let out_voxel = ctx.run(base_input.clone(), |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(find_label_center(&out_voxel.shapes, "Post-Processing & Atmosphere").is_some());
    assert!(find_label_center(
        &out_voxel.shapes,
        "SSAO, Bloom, Exposure & ACES are bypassed in NPR / analysis modes; Fog applies to PBR & Sumi-e."
    )
    .is_some());

    // 4. Pixel mode hides "Lighting & Atmosphere".
    history
        .execute(&mut scene, Command::SetMode(AppMode::Pixel))
        .unwrap();
    let out_pixel = ctx.run(base_input, |c| {
        draw_inspector(c, &mut scene, &mut history);
    });
    assert!(find_label_center(&out_pixel.shapes, "Lighting & Atmosphere").is_none());
}

#[test]
fn right_sidebar_groups_are_collapsible_and_expose_camera_and_fog_controls() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Box".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 2.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();

    let mut ai_state = DirectAiUiState::default();
    let settings = crate::settings::AppSettings::default();
    let export_dir = std::path::PathBuf::from("/tmp");
    let mut camera_3d = tessel_render::OrbitCamera::new();
    let mut camera_3d_target = None;
    let mut showcase_camera = tessel_render::OrbitCamera::default_showcase();
    let mut showcase_camera_target = None;
    let mut show_gizmo = false;
    let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
    let mut free_view = false;
    let mut render_preview = false;
    let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
    let mut outliner_rename = OutlinerRenameState::default();
    let mut ui_vis = crate::settings::UiVisibilitySettings::default();

    let ctx = egui::Context::default();
    ctx.style_mut(|s| s.animation_time = 0.0);
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 2400.0),
        )),
        ..Default::default()
    };

    // 1. Scene tab shows Scene Outliner & Scene Budget
    ui_vis.active_inspector_tab = crate::settings::InspectorTab::Scene;
    let out_scene = ctx.run(base_input.clone(), |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });
    assert!(find_label_center(&out_scene.shapes, "Scene Outliner").is_some());

    // 2. Properties tab shows Palette & Transform & Material
    ui_vis.active_inspector_tab = crate::settings::InspectorTab::Properties;
    let out_props = ctx.run(base_input.clone(), |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });
    assert!(find_label_center(&out_props.shapes, "Palette").is_some());
    assert!(find_label_center(&out_props.shapes, "Transform & Material").is_some());

    // 3. AI tab shows Direct AI
    ui_vis.active_inspector_tab = crate::settings::InspectorTab::Ai;
    let out_ai = ctx.run(base_input.clone(), |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });
    assert!(find_label_center(&out_ai.shapes, "Direct AI").is_some());

    // 4. World tab shows Camera & Lighting & Atmosphere, and expanding Camera reveals controls
    ui_vis.active_inspector_tab = crate::settings::InspectorTab::World;
    let out = ctx.run(base_input.clone(), |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });

    for header in ["Camera", "Lighting & Atmosphere"] {
        assert!(
            find_label_center(&out.shapes, header).is_some(),
            "expected collapsible group `{header}` in World tab"
        );
    }

    let cam_header = find_label_center(&out.shapes, "Camera").unwrap();
    let click_input = |pos: egui::Pos2, pressed: bool| egui::RawInput {
        screen_rect: base_input.screen_rect,
        events: vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ],
        ..Default::default()
    };
    for pressed in [true, false] {
        let _ = ctx.run(click_input(cam_header, pressed), |c| {
            show_inspector(
                c,
                crate::tabs::TabId(1),
                &mut scene,
                &mut history,
                &mut ai_state,
                &export_dir,
                &settings,
                InspectorCameraRefs {
                    camera_3d: &mut camera_3d,
                    camera_3d_target: &mut camera_3d_target,
                    showcase_camera: &mut showcase_camera,
                    showcase_camera_target: &mut showcase_camera_target,
                },
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut render_preview,
                &mut tool,
                &mut outliner_rename,
                &mut ui_vis,
            );
        });
    }
    let out_cam = ctx.run(base_input, |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });
    for label in [
        "Viewport Camera",
        "Scene Camera",
        "Projection",
        "Ortho",
        "Snap View",
    ] {
        assert!(
            find_label_center(&out_cam.shapes, label).is_some(),
            "expected camera control `{label}` when Camera group is expanded"
        );
    }
}

#[test]
fn sumie_style_group_appears_only_in_npr_sumie_mode() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::Voxel))
        .unwrap();

    let mut ai_state = DirectAiUiState::default();
    let settings = crate::settings::AppSettings::default();
    let export_dir = std::path::PathBuf::from("/tmp");
    let mut camera_3d = tessel_render::OrbitCamera::new();
    let mut camera_3d_target = None;
    let mut showcase_camera = tessel_render::OrbitCamera::default_showcase();
    let mut showcase_camera_target = None;
    let mut show_gizmo = false;
    let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
    let mut free_view = false;
    let mut render_preview = false;
    let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
    let mut outliner_rename = OutlinerRenameState::default();
    let mut ui_vis = crate::settings::UiVisibilitySettings {
        active_inspector_tab: crate::settings::InspectorTab::World,
        ..Default::default()
    };

    let ctx = egui::Context::default();
    ctx.style_mut(|s| s.animation_time = 0.0);
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 2400.0),
        )),
        ..Default::default()
    };

    // Hidden in PBR mode.
    let out_pbr = ctx.run(base_input.clone(), |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });
    assert!(find_label_center(&out_pbr.shapes, "Sumi-e Style").is_none());

    // Visible and expanded in NprSumie mode.
    history
        .execute(
            &mut scene,
            Command::SetShadingMode(ViewportShadingMode::NprSumie),
        )
        .unwrap();
    let out_sumie = ctx.run(base_input, |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });
    for label in [
        "Sumi-e Style",
        "Ink Color",
        "Outline Width",
        "Paper Grain",
        "Ink Rim",
        "Specular Step",
    ] {
        assert!(
            find_label_center(&out_sumie.shapes, label).is_some(),
            "expected Sumi-e control `{label}` in right sidebar"
        );
    }
}

#[test]
fn s2_controls_render_and_delete_camera_bookmark_is_undoable() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    let create_cmd = create_outliner_node_command(&scene);
    history.execute(&mut scene, create_cmd).unwrap();
    history
        .execute(
            &mut scene,
            Command::SaveCameraBookmark {
                bookmark: CameraBookmark {
                    name: "Hero".into(),
                    target: [0.0, 0.5, 0.0],
                    yaw: 0.5,
                    pitch: 0.3,
                    distance: 4.0,
                },
            },
        )
        .unwrap();
    assert_eq!(scene.camera_bookmarks.len(), 1);
    let rev_before = scene.revision;
    history
        .execute(&mut scene, Command::DeleteCameraBookmark { index: 0 })
        .unwrap();
    assert!(scene.camera_bookmarks.is_empty());
    assert!(scene.revision > rev_before);
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.camera_bookmarks.len(), 1);

    let ctx = egui::Context::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 960.0),
        )),
        ..Default::default()
    };
    let mut ai_state = DirectAiUiState::default();
    let mut camera_3d = tessel_render::OrbitCamera::new();
    let mut camera_3d_target = None;
    let mut showcase_camera = tessel_render::OrbitCamera::new();
    let mut showcase_camera_target = None;
    let mut show_gizmo = true;
    let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
    let mut free_view = false;
    let mut render_preview = false;
    let mut tool = crate::ui::viewport::ViewportInteractionTool::Select;
    let mut outliner_rename = OutlinerRenameState::default();
    let mut ui_vis = crate::settings::UiVisibilitySettings::default();
    let export_dir = std::env::temp_dir();
    let settings = crate::settings::AppSettings::default();

    let out = ctx.run(base_input.clone(), |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });
    assert!(find_label_center(&out.shapes, "Scene Outliner").is_some());
    assert!(find_label_center(&out.shapes, "Dup").is_none());
    ui_vis.active_inspector_tab = crate::settings::InspectorTab::Properties;
    let out_props = ctx.run(base_input, |c| {
        show_inspector(
            c,
            crate::tabs::TabId(1),
            &mut scene,
            &mut history,
            &mut ai_state,
            &export_dir,
            &settings,
            InspectorCameraRefs {
                camera_3d: &mut camera_3d,
                camera_3d_target: &mut camera_3d_target,
                showcase_camera: &mut showcase_camera,
                showcase_camera_target: &mut showcase_camera_target,
            },
            &mut show_gizmo,
            &mut gizmo_mode,
            &mut free_view,
            &mut render_preview,
            &mut tool,
            &mut outliner_rename,
            &mut ui_vis,
        );
    });
    assert!(find_label_center(&out_props.shapes, "Metadata & Collision").is_some());
}

#[test]
fn s3_s4_inspector_panels_render_and_trigger_commands() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "S4Target".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(3).unwrap(),
            },
        )
        .unwrap();
    let lp_id = scene.selected_node.unwrap();

    let ctx = egui::Context::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 2400.0),
        )),
        ..Default::default()
    };

    let out_env = ctx.run(base_input.clone(), |c| {
        egui::CentralPanel::default().show(c, |ui| {
            show_environment_and_grid_section(ui, &mut scene, &mut history);
        });
    });
    let washi_pos = find_label_center(&out_env.shapes, "Washi Paper").unwrap();
    click_at(&ctx, washi_pos, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            show_environment_and_grid_section(ui, &mut scene, &mut history);
        });
    });
    assert_eq!(
        scene.environment.background_color,
        EnvironmentSettings::washi_paper().background_color
    );

    let out_proc = ctx.run(base_input.clone(), |c| {
        egui::CentralPanel::default().show(c, |ui| {
            crate::ui::inspector_mesh_bake::show_procedural_mesh_section(
                ui,
                &mut scene,
                &mut history,
            );
        });
    });
    for label in ["Lathe", "Loft", "Extruded Polygon", "Curve Tube", "Ribbon"] {
        assert!(
            find_label_center(&out_proc.shapes, label).is_some(),
            "expected S4 procedural generator `{label}`"
        );
    }

    let out_def = ctx.run(base_input.clone(), |c| {
        egui::CentralPanel::default().show(c, |ui| {
            crate::ui::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                ui,
                &mut scene,
                &mut history,
                lp_id,
            );
        });
    });
    for label in ["Taper", "Bend", "Set Origin", "Cleanup", "Preflight"] {
        assert!(
            find_label_center(&out_def.shapes, label).is_some(),
            "expected S4 deformer/pipeline control `{label}`"
        );
    }

    let out_paint = ctx.run(base_input, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            crate::ui::inspector_mesh_bake::show_paint_layers_and_bake_section(
                ui,
                &mut scene,
                &mut history,
                lp_id,
            );
        });
    });
    assert!(find_label_center(&out_paint.shapes, "3D Paint Layers").is_some());
    assert!(find_label_center(&out_paint.shapes, "Bake Selected Maps").is_some());
}

#[test]
fn s5_character_rigging_solvers_and_cloth_panels_render_and_trigger_commands() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::Character))
        .unwrap();
    history
        .execute(&mut scene, Command::ApplyHumanoidRig)
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "HeroProp".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 0.4,
                material: PaletteIndex::new(2).unwrap(),
            },
        )
        .unwrap();
    let prop_id = scene.selected_node.unwrap();

    let ctx = egui::Context::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 1800.0),
        )),
        ..Default::default()
    };

    let out_solvers = ctx.run(base_input.clone(), |c| {
        egui::CentralPanel::default().show(c, |ui| {
            crate::ui::inspector_rig::show_rigging_and_solvers_section(
                ui,
                &mut scene,
                &mut history,
            );
        });
    });
    for label in [
        "2-Bone IK Solver",
        "Chain IK Solver (CCD)",
        "Constraints (0)",
        "Sockets (0)",
        "Pose Presets (0)",
        "Foot Roll",
    ] {
        assert!(
            find_label_center(&out_solvers.shapes, label).is_some(),
            "expected S5 Rigging & Solvers header `{label}`"
        );
    }

    let out_cloth = ctx.run(base_input.clone(), |c| {
        egui::CentralPanel::default().show(c, |ui| {
            crate::ui::inspector_rig::show_cloth_and_secondary_section(
                ui,
                &mut scene,
                &mut history,
            );
        });
    });
    for label in [
        "Cloth Bone Grid",
        "Cloth Wind Bake",
        "Bake Spring Bones (0 active)",
    ] {
        assert!(
            find_label_center(&out_cloth.shapes, label).is_some(),
            "expected S5 Cloth & Secondary header `{label}`"
        );
    }

    // Quick non-rig node transform keyframe button executes via Command Bus and is undoable
    let out_quick = ctx.run(base_input, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            crate::ui::inspector_rig::show_node_transform_quick_key(
                ui,
                &mut scene,
                &mut history,
                prop_id,
            );
        });
    });
    let btn_pos = find_label_center(&out_quick.shapes, "+ Node Transform Key").unwrap();
    click_at(&ctx, btn_pos, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            crate::ui::inspector_rig::show_node_transform_quick_key(
                ui,
                &mut scene,
                &mut history,
                prop_id,
            );
        });
    });
    assert_eq!(
        scene.character_rig.as_ref().unwrap().animations[0]
            .node_transform_tracks
            .len(),
        1
    );
    history.undo(&mut scene).unwrap();
    assert!(scene.character_rig.as_ref().unwrap().animations[0]
        .node_transform_tracks
        .is_empty());
}

#[test]
fn c1b_scene_lights_outliner_and_inspector_controls() {
    let ctx = egui::Context::default();
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::LowPoly;
    let mut history = HistoryStack::new();
    let mut outliner_rename = OutlinerRenameState::default();

    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(420.0, 900.0),
        )),
        ..Default::default()
    };

    // 1. Outliner "+ Light" adds a Point Light node via Command Bus.
    let out = ctx.run(base_input.clone(), |c| {
        egui::CentralPanel::default().show(c, |ui| {
            show_outliner_section(ui, &mut scene, &mut history, &mut outliner_rename);
        });
    });
    let add_light_pos =
        find_label_center(&out.shapes, "+ Light").expect("3D outliner must show + Light button");
    click_at(&ctx, add_light_pos, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            show_outliner_section(ui, &mut scene, &mut history, &mut outliner_rename);
        });
    });
    assert_eq!(scene.scene_lights.len(), 1);
    let pt_id = scene.selected_node.unwrap();
    assert_eq!(
        scene.scene_lights[&pt_id].kind,
        tessel_core::SceneLightKind::Point
    );

    // 2. Lighting & Atmosphere "+ Spot" and "+ Rim" quick buttons create Spot and Rim lights.
    let out_lights = ctx.run(base_input.clone(), |c| {
        egui::CentralPanel::default().show(c, |ui| {
            show_scene_lights_subsection(ui, &mut scene, &mut history);
        });
    });
    let add_spot_pos = find_label_center(&out_lights.shapes, "+ Spot")
        .expect("Scene Lights subsection must show + Spot");
    click_at(&ctx, add_spot_pos, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            show_scene_lights_subsection(ui, &mut scene, &mut history);
        });
    });
    let spot_id = scene.selected_node.unwrap();
    assert_eq!(
        scene.scene_lights[&spot_id].kind,
        tessel_core::SceneLightKind::Spot
    );

    // 3. Selected Spot Light displays Light Properties (Intensity, Range, Inner/Outer Cone).
    let out_props = ctx.run(base_input, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            show_selected_light_properties_section(ui, &mut scene, &mut history, spot_id);
        });
    });
    for expected in [
        "Light Properties",
        "Intensity",
        "Range (m)",
        "Inner Cone °",
        "Outer Cone °",
    ] {
        assert!(
            find_label_center(&out_props.shapes, expected).is_some(),
            "expected selected Spot light inspector control `{expected}`"
        );
    }

    // Undo removes Spot Light cleanly.
    history.undo(&mut scene).unwrap();
    assert_eq!(scene.scene_lights.len(), 1);
    assert!(!scene.scene_lights.contains_key(&spot_id));
}

#[test]
fn mf5b_outliner_row_cache_invalidates_on_uid_revision_and_collapsed_hash() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let active_color = scene.active_color;
    history
        .execute(
            &mut scene,
            Command::CreateGroupNode {
                name: "RootGroup".into(),
                transform: tessel_core::Transform::default(),
                parent: None,
            },
        )
        .unwrap();
    let group_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "ChildMesh".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: active_color,
            },
        )
        .unwrap();
    let child_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::SetNodeParent {
                node_id: child_id,
                parent: Some(group_id),
            },
        )
        .unwrap();

    let mut rename_state = OutlinerRenameState::default();
    let rows_first = rename_state
        .row_cache
        .get_or_build(&scene, &rename_state.collapsed_nodes);
    let rows_second = rename_state
        .row_cache
        .get_or_build(&scene, &rename_state.collapsed_nodes);
    // Same (scene_uid, revision, collapsed_hash) reuses cached Arc allocation.
    assert!(std::sync::Arc::ptr_eq(&rows_first, &rows_second));
    assert_eq!(rows_first.len(), 2);

    // Collapsing a node changes collapsed_hash -> rebuilds rows.
    rename_state.collapsed_nodes.insert(group_id);
    let rows_collapsed = rename_state
        .row_cache
        .get_or_build(&scene, &rename_state.collapsed_nodes);
    assert!(!std::sync::Arc::ptr_eq(&rows_first, &rows_collapsed));
    assert_eq!(rows_collapsed.len(), 1);

    // Mutating scene bumps revision -> rebuilds rows.
    rename_state.collapsed_nodes.clear();
    let rows_expanded = rename_state
        .row_cache
        .get_or_build(&scene, &rename_state.collapsed_nodes);
    history
        .execute(
            &mut scene,
            Command::RenameNode {
                node_id: child_id,
                name: "RenamedChild".into(),
            },
        )
        .unwrap();
    let rows_renamed = rename_state
        .row_cache
        .get_or_build(&scene, &rename_state.collapsed_nodes);
    assert!(!std::sync::Arc::ptr_eq(&rows_expanded, &rows_renamed));
    assert_eq!(rows_renamed[1].name, "RenamedChild");

    // Switching to a different SceneState changes scene_uid -> rebuilds even at same revision.
    let mut other_scene = SceneState::new();
    other_scene.revision = scene.revision;
    let rows_other = rename_state
        .row_cache
        .get_or_build(&other_scene, &rename_state.collapsed_nodes);
    assert!(!std::sync::Arc::ptr_eq(&rows_renamed, &rows_other));
    assert!(rows_other.is_empty());

    rename_state.clear();
    assert!(rename_state.row_cache.key.is_none());
}

#[test]
fn mf5b_outliner_and_rig_targets_virtual_scroll_limits_visible_widgets() {
    let mut scene = SceneState::new();
    scene.active_mode = AppMode::Character;
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::SetCharacterRig {
                rig: Some(tessel_core::CharacterRig::default()),
            },
        )
        .unwrap();
    let active_color = scene.active_color;
    for idx in 0..300 {
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: format!("VirtNode_{idx:03}"),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 0.5,
                    material: active_color,
                },
            )
            .unwrap();
    }

    let ctx = egui::Context::default();
    let mut outliner_rename = OutlinerRenameState::default();
    let raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(360.0, 720.0),
        )),
        ..Default::default()
    };

    let out_outliner = ctx.run(raw_input.clone(), |c| {
        egui::CentralPanel::default().show(c, |ui| {
            show_outliner_section(ui, &mut scene, &mut history, &mut outliner_rename);
        });
    });
    assert_eq!(
        outliner_rename
            .row_cache
            .get_or_build(&scene, &outliner_rename.collapsed_nodes)
            .len(),
        300
    );
    // Virtual scrolling only renders the visible slice (~12 rows) inside the 280px scroll area,
    // so nodes deep in the list (e.g. VirtNode_250) are not tessellated.
    assert!(find_label_center(&out_outliner.shapes, "VirtNode_000 (LowPolyMesh)").is_some());
    assert!(find_label_center(&out_outliner.shapes, "VirtNode_250 (LowPolyMesh)").is_none());

    let out_rig = ctx.run(raw_input, |c| {
        egui::CentralPanel::default().show(c, |ui| {
            let _ = show_character_rig_section(ui, &mut scene, &mut history);
        });
    });
    assert!(find_label_center(&out_rig.shapes, "VirtNode_000").is_some());
    assert!(find_label_center(&out_rig.shapes, "VirtNode_250").is_none());
}

#[test]
fn s5_morph_weight_key_and_remove_key_are_undoable() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    history
        .execute(&mut scene, Command::ApplyHumanoidRig)
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "Head".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: PaletteIndex::new(1).unwrap(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::AddMorphDelta {
                node_id,
                name: "Blink".into(),
                vertex_ids: vec![0],
                delta: glam::Vec3::new(0.0, 0.1, 0.0),
            },
        )
        .unwrap();

    let ctx = egui::Context::default();
    let mut show_gizmo = false;
    let mut gizmo_mode = tessel_render::TransformGizmoMode::Move;
    let mut free_view = false;
    let mut render_preview = false;
    let mut interaction_tool = crate::ui::viewport::ViewportInteractionTool::Select;
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 1800.0),
        )),
        ..Default::default()
    };

    let mut render_tx = |c: &egui::Context, s: &mut SceneState, h: &mut HistoryStack| {
        egui::CentralPanel::default().show(c, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                show_transform_section(
                    ui,
                    s,
                    h,
                    &mut show_gizmo,
                    &mut gizmo_mode,
                    &mut free_view,
                    &mut render_preview,
                    &mut interaction_tool,
                );
            });
        });
    };

    let out0 = ctx.run(base_input.clone(), |c| {
        render_tx(c, &mut scene, &mut history)
    });
    let key_pos =
        find_label_center(&out0.shapes, "Key").expect("Morph target Key button should render");
    click_at(&ctx, key_pos, |c| render_tx(c, &mut scene, &mut history));
    assert_eq!(
        scene.character_rig.as_ref().unwrap().animations[0]
            .morph_tracks
            .len(),
        1
    );

    let out1 = ctx.run(base_input, |c| render_tx(c, &mut scene, &mut history));
    let rm_key_pos =
        find_label_center(&out1.shapes, "-Key").expect("Morph target -Key button should render");
    click_at(&ctx, rm_key_pos, |c| render_tx(c, &mut scene, &mut history));
    assert!(scene.character_rig.as_ref().unwrap().animations[0]
        .morph_tracks
        .is_empty());

    history.undo(&mut scene).unwrap();
    assert_eq!(
        scene.character_rig.as_ref().unwrap().animations[0]
            .morph_tracks
            .len(),
        1
    );
}

#[test]
fn so2_so3_outliner_distinguishes_studio_hierarchy_and_supports_checked_group_bulk_actions() {
    let mut scene = SceneState::default();
    let mut history = HistoryStack::default();

    let main_gp = tessel_core::GroupPath::new("group-scenes/city_block").unwrap();
    let child_gp = tessel_core::GroupPath::new("group-scenes/city_block/tower_unit").unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: main_gp,
                name: "city_block".into(),
                type_file: tessel_core::GroupTypeFile::LowPoly,
                transform: tessel_core::Transform::default(),
            },
        )
        .unwrap();
    let main_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateStudioGroup {
                group_path: child_gp.clone(),
                name: "tower_unit".into(),
                type_file: tessel_core::GroupTypeFile::LowPoly,
                transform: tessel_core::Transform::default(),
            },
        )
        .unwrap();
    let child_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::CreateInStudioChildGroup {
                child_group_path: child_gp,
                parent_node: None,
                command: Box::new(Command::CreatePrimitiveMesh {
                    name: "VeryLongTowerMeshNameThatShouldTruncateWithEllipsisInSidebar".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                }),
            },
        )
        .unwrap();

    let ctx = egui::Context::default();
    crate::ui::set_active_tab_is_studio_workspace(&ctx, true);
    let mut rename_state = OutlinerRenameState::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(480.0, 640.0),
        )),
        ..Default::default()
    };

    let render_outliner = |c: &egui::Context,
                           s: &mut SceneState,
                           h: &mut HistoryStack,
                           r: &mut OutlinerRenameState| {
        egui::SidePanel::right("test_so2_so3_outliner")
            .default_width(304.0)
            .show(c, |ui| {
                show_outliner_section(ui, s, h, r);
            });
    };

    let out0 = ctx.run(base_input.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(find_label_center(
        &out0.shapes,
        "TesselStudio · Main Group → Child Group → Object"
    )
    .is_some());
    assert!(find_label_center(&out0.shapes, "city_block [Main Group]").is_some());
    assert!(find_label_center(&out0.shapes, "tower_unit [Child Group]").is_some());

    // Check Main Group -> bulk bar renders and supports Move, Hide, and Delete with Undo.
    rename_state.checked_groups.insert(main_id);
    rename_state.checked_groups.insert(child_id);
    rename_state.group_move_delta = [2.0, 0.0, -1.0];

    let out1 = ctx.run(base_input.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(find_label_center(&out1.shapes, "Checked Groups (2)").is_some());

    // Trigger bulk Move (only top-most main_id should translate, avoiding double translation).
    let move_pos = find_label_center(&out1.shapes, "Move").expect("Move button");
    click_at(&ctx, move_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert_eq!(
        scene.nodes[&main_id].transform.translation,
        glam::Vec3::new(2.0, 0.0, -1.0)
    );
    assert_eq!(
        scene.nodes[&child_id].transform.translation,
        glam::Vec3::ZERO
    );

    // Trigger bulk Hide.
    let out2 = ctx.run(base_input.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let hide_pos = find_label_center(&out2.shapes, "Hide").expect("Hide button");
    click_at(&ctx, hide_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(!scene.nodes[&main_id].visible);
    assert!(!scene.nodes[&child_id].visible);

    // Trigger bulk Delete -> opens confirmation modal first (does NOT delete immediately).
    let out3 = ctx.run(base_input.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let del_pos = find_label_center(&out3.shapes, "Delete").expect("Delete button");
    click_at(&ctx, del_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(
        !scene.nodes.is_empty(),
        "Delete must wait for confirmation modal"
    );
    assert!(rename_state.pending_delete.is_some());

    // Render modal & click Confirm Delete -> removes whole subtree atomically, undoable.
    let out_modal = ctx.run(base_input, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let confirm_pos =
        find_label_center(&out_modal.shapes, "Confirm Delete").expect("Confirm Delete button");
    click_at(&ctx, confirm_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(scene.nodes.is_empty());
    assert!(rename_state.checked_groups.is_empty());
    assert!(rename_state.pending_delete.is_none());

    history.undo(&mut scene).unwrap();
    assert!(scene.nodes.contains_key(&main_id));
    assert!(scene.nodes.contains_key(&child_id));
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());
}

#[test]
fn f1_f5_studio_outliner_enforces_strict_main_child_object_creation_and_phosphor_toggle() {
    let mut scene = SceneState::default();
    let mut history = HistoryStack::default();
    history
        .execute(&mut scene, Command::SetStudioWorkspace(true))
        .unwrap();

    let ctx = egui::Context::default();
    crate::ui::theme::apply_tactile_precision_theme(&ctx);
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
    crate::ui::set_active_tab_is_studio_workspace(&ctx, true);

    let mut rename_state = OutlinerRenameState::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 640.0),
        )),
        ..Default::default()
    };
    let render_outliner = |c: &egui::Context,
                           s: &mut SceneState,
                           h: &mut HistoryStack,
                           r: &mut OutlinerRenameState| {
        egui::SidePanel::right("test_f1_studio_outliner")
            .default_width(304.0)
            .show(c, |ui| {
                show_outliner_section(ui, s, h, r);
            });
    };

    // 1. Studio Outliner shows "+ Main" and "+ Child" (not raw "+ Group").
    let out0 = ctx.run(base_input.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(find_label_center(&out0.shapes, "+ Group").is_none());
    let main_btn = find_label_center(&out0.shapes, "+ Main").expect("+ Main button");
    click_at(&ctx, main_btn, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert_eq!(scene.render_refs.len(), 1);
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // 2. Click "+ Child" while Main Group is selected -> creates direct Child Group (depth 3).
    let out1 = ctx.run(base_input.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let child_btn = find_label_center(&out1.shapes, "+ Child").expect("+ Child button");
    click_at(&ctx, child_btn, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let child_gp = scene
        .selected_node
        .and_then(|nid| scene.group_path_for_node(nid).cloned())
        .expect("selected child group");
    assert!(child_gp.is_studio_direct_child_group());
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // 3. Click "+ Child" again while Child Group is selected -> normalizes to Main Group (sibling Child Group, never depth 4!).
    let out2 = ctx.run(base_input.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let child_btn2 = find_label_center(&out2.shapes, "+ Child").expect("+ Child button 2");
    click_at(&ctx, child_btn2, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let sibling_gp = scene
        .selected_node
        .and_then(|nid| scene.group_path_for_node(nid).cloned())
        .expect("sibling child group");
    assert!(sibling_gp.is_studio_direct_child_group());
    assert_eq!(sibling_gp.studio_main_group(), child_gp.studio_main_group());
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // 4. Adding object & light inside active Child Group keeps strict 3-level hierarchy valid.
    let add_cmd = create_studio_outliner_node_command(&scene, &sibling_gp).unwrap();
    history.execute(&mut scene, add_cmd).unwrap();
    let light_cmd = create_studio_outliner_light_command(
        &scene,
        &sibling_gp,
        tessel_core::SceneLightKind::Point,
    )
    .unwrap();
    history.execute(&mut scene, light_cmd).unwrap();
    assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

    // 5. Render tree with children -> expand/collapse toggle uses Phosphor ToolIcon::Remove (not raw "▾"/"▸").
    let out3 = ctx.run(base_input, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(find_label_center(&out3.shapes, "▾").is_none());
    assert!(find_label_center(&out3.shapes, "▸").is_none());
    assert!(find_label_center(&out3.shapes, ToolIcon::Remove.glyph()).is_some());
    // Idle outliner row shows ONLY Eye and Delete (no Dup, no Pencil, no Save).
    assert!(find_label_center(&out3.shapes, "Dup").is_none());
    assert!(find_label_center(&out3.shapes, ToolIcon::Pencil.glyph()).is_none());
    assert!(find_label_center(&out3.shapes, "Save").is_none());
    assert!(find_label_center(&out3.shapes, ToolIcon::EyeOpen.glyph()).is_some());
    assert!(find_label_center(&out3.shapes, ToolIcon::Close.glyph()).is_some());

    // Strict 20px column grid alignment:
    // MainGroup:  [-] [ ] Text (col 2)
    // ChildGroup:     [-] [ ] Text (col 3 = MainGroup + 20px)
    // Object:             Text (col 3 = aligned directly under ChildGroup text, zero dead checkbox gap)
    let main_x = find_label_left_x(&out3.shapes, "[Main Group]").expect("main label");
    let child1_x = find_label_left_x(&out3.shapes, "child [Child Group]").expect("child");
    let child2_x = find_label_left_x(&out3.shapes, "child_2 [Child Group]").expect("child_2");
    let mesh_x = find_label_left_x(&out3.shapes, "Mesh (LowPolyMesh)").expect("mesh label");
    assert!(
        (child1_x - child2_x).abs() < 0.5,
        "Sibling ChildGroups must align identically (empty={child1_x}, non-empty={child2_x})"
    );
    assert!(
        ((child1_x - main_x) - OUTLINER_SLOT_PX).abs() < 0.5,
        "ChildGroup ({child1_x}) must indent by exactly {OUTLINER_SLOT_PX}px from MainGroup ({main_x})"
    );
    assert!(
        (mesh_x - child2_x).abs() < 0.5,
        "Object leaf ({mesh_x}) must align directly under its ChildGroup text ({child2_x})"
    );

    // Verify right scrollbar padding on normal rows: Delete icon stays >= 14px inside panel right edge (1280px).
    let del_pos = find_label_center(&out3.shapes, ToolIcon::Close.glyph()).expect("Delete");
    assert!(
        del_pos.x <= 1280.0 - OUTLINER_SCROLL_RIGHT_PAD_PX,
        "Delete icon ({}) must stay clear of right scrollbar padding",
        del_pos.x
    );

    // Enter rename mode on the mesh row: full-width input + floating Save icon (no "Save" text),
    // while Eye & Delete hide on that row.
    let mesh_id = scene.nodes.values().find(|n| n.name == "Mesh").unwrap().id;
    rename_state.active = Some((mesh_id, "RenamedMesh".into()));
    rename_state.request_focus = true;
    let out_edit = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 640.0),
            )),
            ..Default::default()
        },
        |c| render_outliner(c, &mut scene, &mut history, &mut rename_state),
    );
    assert!(find_label_center(&out_edit.shapes, "Save").is_none());
    let save_pos =
        find_label_center(&out_edit.shapes, ToolIcon::Save.glyph()).expect("Save icon button");
    let edit_text_x =
        find_label_left_x(&out_edit.shapes, "RenamedMesh").expect("full-width rename input");
    // Full-width input starts near panel left edge (well left of indented mesh text).
    assert!(
        edit_text_x < main_x,
        "Full-width rename input ({edit_text_x}) should span from left edge, left of MainGroup text ({main_x})"
    );
    assert!(
        save_pos.x <= 1280.0 - OUTLINER_SCROLL_RIGHT_PAD_PX,
        "Floating Save icon ({}) must leave clearance from right edge/scrollbar",
        save_pos.x
    );
    let row_y = save_pos.y;
    // On the renaming row (same y), Eye and Delete must be hidden.
    let eye_on_edit_row =
        find_label_on_same_row(&out_edit.shapes, ToolIcon::EyeOpen.glyph(), row_y);
    let del_on_edit_row = find_label_on_same_row(&out_edit.shapes, ToolIcon::Close.glyph(), row_y);
    assert!(
        eye_on_edit_row.is_none(),
        "Eye must be hidden while renaming"
    );
    assert!(
        del_on_edit_row.is_none(),
        "Delete must be hidden while renaming"
    );

    // Clicking floating Save icon commits the rename and exits rename mode.
    click_at(&ctx, save_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert_eq!(scene.nodes[&mesh_id].name, "RenamedMesh");
    assert!(rename_state.active.is_none());

    // Clicking single-row Delete '×' opens confirmation modal; Cancel preserves node, Confirm deletes it.
    let base_in = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 640.0),
        )),
        ..Default::default()
    };
    let out_idle = ctx.run(base_in.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let renamed_y = find_label_center(&out_idle.shapes, "RenamedMesh (LowPolyMesh)")
        .expect("RenamedMesh row")
        .y;
    let mesh_del_pos = find_label_on_same_row(&out_idle.shapes, ToolIcon::Close.glyph(), renamed_y)
        .expect("Delete icon on mesh row");
    click_at(&ctx, mesh_del_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(
        scene.nodes.contains_key(&mesh_id),
        "Clicking × must NOT delete node immediately without confirmation"
    );
    assert!(rename_state.pending_delete.is_some());

    // Cancel keeps the node intact.
    let out_confirm1 = ctx.run(base_in.clone(), |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let msg_pos = find_label_center(
        &out_confirm1.shapes,
        "Are you sure you want to delete 'RenamedMesh'?",
    )
    .expect("Confirm modal message");
    let cancel_pos = find_label_center(&out_confirm1.shapes, "Cancel").expect("Cancel button");
    assert!(
        cancel_pos.y > msg_pos.y && (cancel_pos.y - msg_pos.y) < 90.0,
        "Confirm Delete modal must stay vertically compact (msg_y={}, cancel_y={})",
        msg_pos.y,
        cancel_pos.y
    );
    click_at(&ctx, cancel_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(scene.nodes.contains_key(&mesh_id));
    assert!(rename_state.pending_delete.is_none());

    // Click × again and Confirm Delete -> deletes the node cleanly.
    click_at(&ctx, mesh_del_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let out_confirm2 = ctx.run(base_in, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    let confirm_pos =
        find_label_center(&out_confirm2.shapes, "Confirm Delete").expect("Confirm Delete button");
    click_at(&ctx, confirm_pos, |c| {
        render_outliner(c, &mut scene, &mut history, &mut rename_state)
    });
    assert!(!scene.nodes.contains_key(&mesh_id));
    assert!(rename_state.pending_delete.is_none());
}

fn find_label_left_x(shapes: &[egui::epaint::ClippedShape], needle: &str) -> Option<f32> {
    for clipped in shapes {
        if let egui::epaint::Shape::Text(text) = &clipped.shape {
            if text.galley.text().contains(needle) {
                return Some(text.pos.x);
            }
        }
    }
    None
}

fn find_label_on_same_row(
    shapes: &[egui::epaint::ClippedShape],
    needle: &str,
    target_y: f32,
) -> Option<egui::Pos2> {
    for clipped in shapes {
        if let egui::epaint::Shape::Text(text) = &clipped.shape {
            if text.galley.text().contains(needle) {
                let center = text.visual_bounding_rect().center();
                if (center.y - target_y).abs() < 10.0 {
                    return Some(center);
                }
            }
        }
    }
    None
}

#[test]
fn ux4_parity_controls_toolbar_modifiers_boolean_bridge_unwrap_and_polyguard() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "MeshA".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let node_a = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::CreatePrimitiveMesh {
                name: "MeshB".into(),
                kind: tessel_core::PrimitiveKind::Cube,
                size: 1.0,
                material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
            },
        )
        .unwrap();
    let node_b = scene.selected_node.unwrap();
    history
        .execute(&mut scene, Command::SelectNode(Some(node_a)))
        .unwrap();

    // Add two modifiers and verify native Command::MoveMeshModifier reorder + single-delta undo/redo.
    history
        .execute(
            &mut scene,
            Command::AddMeshModifier {
                node_id: node_a,
                modifier: tessel_core::MeshModifier::Bevel {
                    width: 0.1,
                    enabled: true,
                },
            },
        )
        .unwrap();
    history
        .execute(
            &mut scene,
            Command::AddMeshModifier {
                node_id: node_a,
                modifier: tessel_core::MeshModifier::Solidify {
                    thickness: 0.05,
                    enabled: true,
                },
            },
        )
        .unwrap();

    let ctx = egui::Context::default();
    let base_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 900.0),
        )),
        ..Default::default()
    };
    let mut tool = super::super::viewport::ViewportInteractionTool::Select;
    let mut free_view = false;
    let mut compact = false;
    let out_tb = ctx.run(base_input.clone(), |c| {
        super::super::toolbar::show_toolbar(
            c,
            &mut scene,
            &mut history,
            &mut tool,
            &mut free_view,
            &mut compact,
        );
        egui::SidePanel::right("ux4_test_deformers")
            .default_width(320.0)
            .show(c, |ui| {
                super::super::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                    ui,
                    &mut scene,
                    &mut history,
                    node_a,
                );
                super::super::inspector_mesh_bake::show_paint_layers_and_bake_section(
                    ui,
                    &mut scene,
                    &mut history,
                    node_a,
                );
            });
    });
    assert!(!out_tb.shapes.is_empty());
    assert!(find_label_center(&out_tb.shapes, "Live Sym X").is_some());
    assert!(find_label_center(&out_tb.shapes, "Auto-UV").is_some());
    assert!(find_label_center(&out_tb.shapes, "CSG Boolean").is_some());
    assert!(find_label_center(&out_tb.shapes, "Bridge / Stitch").is_some());
    assert!(find_label_center(&out_tb.shapes, "Modifier Stack").is_some());

    // Click the first modifier's move-down button ("↓") and verify native single-delta reorder + undo/redo.
    let down_pos =
        find_label_center(&out_tb.shapes, "↓").expect("move-down modifier button must exist");
    click_at(&ctx, down_pos, |c| {
        egui::SidePanel::right("ux4_test_deformers")
            .default_width(320.0)
            .show(c, |ui| {
                super::super::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                    ui,
                    &mut scene,
                    &mut history,
                    node_a,
                );
            });
    });
    assert!(matches!(
        scene.lowpoly_meshes[&node_a].modifiers.first(),
        Some(tessel_core::MeshModifier::Solidify { .. })
    ));
    history.undo(&mut scene).unwrap();
    assert!(matches!(
        scene.lowpoly_meshes[&node_a].modifiers.first(),
        Some(tessel_core::MeshModifier::Bevel { .. })
    ));
    history.redo(&mut scene).unwrap();
    assert!(matches!(
        scene.lowpoly_meshes[&node_a].modifiers.first(),
        Some(tessel_core::MeshModifier::Solidify { .. })
    ));
    // Click the second modifier's move-up button ("↑") to restore Bevel to index 0.
    let up_pos = out_tb
        .shapes
        .iter()
        .rev()
        .find_map(|cs| find_text_center_in_shape(&cs.shape, "↑"))
        .expect("second modifier move-up button must exist");
    click_at(&ctx, up_pos, |c| {
        egui::SidePanel::right("ux4_test_deformers")
            .default_width(320.0)
            .show(c, |ui| {
                super::super::inspector_mesh_bake::show_mesh_deformers_and_pipeline_section(
                    ui,
                    &mut scene,
                    &mut history,
                    node_a,
                );
            });
    });
    assert!(matches!(
        scene.lowpoly_meshes[&node_a].modifiers.first(),
        Some(tessel_core::MeshModifier::Bevel { .. })
    ));
    let cmd_wire = Command::MoveMeshModifier {
        node_id: node_a,
        from_index: 0,
        to_index: 1,
    };
    let encoded = serde_json::to_string(&cmd_wire).unwrap();
    let decoded: Command = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, cmd_wire);

    // Verify Polycount Guard warning toast + Billboard & Auto-Unwrap dialogs render cleanly.
    let pg = tessel_core::evaluate_texture_bake_guard("mesh_bake_maps", 20_000, 1024, 16, 1, None);
    assert!(!super::super::report_polyguard_warnings(&ctx, &pg));
    super::super::open_billboard_dialog(&ctx);
    super::super::open_auto_unwrap_dialog(&ctx);
    let _ = ctx.run(base_input.clone(), |c| {
        super::super::show_ux4_dialogs(c, &mut scene, &mut history);
        super::super::show_ui_warning_toast(c);
    });
    let out_dlg = ctx.run(base_input, |c| {
        super::super::show_ux4_dialogs(c, &mut scene, &mut history);
        super::super::show_ui_warning_toast(c);
    });
    assert!(find_label_center(&out_dlg.shapes, "Create Billboard").is_some());
    assert!(find_label_center(&out_dlg.shapes, "Auto-Unwrap UV").is_some());
    assert!(find_label_center(&out_dlg.shapes, "POLYCOUNT GUARD").is_some());
    assert!(scene.nodes.contains_key(&node_b));
}

#[test]
fn arp2_shift_click_group_checkbox_toggles_contiguous_range() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let mut g_ids = Vec::new();
    for idx in 0..4 {
        history
            .execute(
                &mut scene,
                Command::CreateGroupNode {
                    name: format!("Grp{idx}"),
                    parent: None,
                    transform: Default::default(),
                },
            )
            .unwrap();
        g_ids.push(scene.selected_node.unwrap());
    }
    let rows = build_outliner_tree_rows(&scene, &BTreeSet::new());
    let mut state = OutlinerRenameState::default();

    // First click sets anchor on g_ids[0], then Shift+Click on g_ids[2] checks 0..=2 only.
    apply_group_checkbox_toggle(&rows, &mut state, g_ids[0], true, false);
    apply_group_checkbox_toggle(&rows, &mut state, g_ids[2], true, true);
    assert!(state.checked_groups.contains(&g_ids[0]));
    assert!(state.checked_groups.contains(&g_ids[1]));
    assert!(state.checked_groups.contains(&g_ids[2]));
    assert!(!state.checked_groups.contains(&g_ids[3]));

    // Shift+Click uncheck from g_ids[2] back to g_ids[1] unchecks 1..=2 while keeping 0.
    apply_group_checkbox_toggle(&rows, &mut state, g_ids[1], false, true);
    assert!(state.checked_groups.contains(&g_ids[0]));
    assert!(!state.checked_groups.contains(&g_ids[1]));
    assert!(!state.checked_groups.contains(&g_ids[2]));
}

#[test]
fn d25_01_voxel_flipbook_preview_is_blocked_under_view_renderer_lock() {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::CreateVoxelVolume {
                name: "FlipVox".into(),
            },
        )
        .unwrap();
    let node_id = scene.selected_node.unwrap();
    history
        .execute(
            &mut scene,
            Command::AddVoxelFlipbookFrame {
                node_id,
                name: Some("F2".into()),
                duplicate_current: true,
            },
        )
        .unwrap();
    if let Some(fb) = scene.voxel_flipbooks.get_mut(&node_id) {
        fb.playing = true;
        fb.fps = 10.0;
    }
    let rev_before = scene.revision;

    // Under strict read-only View Renderer lock, preview ticker must NOT mutate scene or swap frames.
    scene.view_renderer.active = true;
    assert_eq!(tick_voxel_flipbook_preview(&mut scene, node_id, 0.12), None);
    assert_eq!(scene.revision, rev_before);
    assert_eq!(scene.voxel_flipbooks[&node_id].active_frame, 1);

    // Once unlocked, preview ticker advances one frame (10 fps * 0.12 s -> frame 0) and requests repaint.
    scene.view_renderer.active = false;
    assert!(tick_voxel_flipbook_preview(&mut scene, node_id, 0.12).is_some());
    assert_eq!(scene.voxel_flipbooks[&node_id].active_frame, 0);
    assert!(scene.revision > rev_before);
}

#[test]
fn direct_ai_records_project_save_and_open_for_legacy_and_grouped_tools() {
    let mut st = DirectAiUiState::default();

    // Legacy names
    st.record_project_tool_paths(
        &PlannedToolCall {
            name: "project_save".into(),
            arguments: serde_json::json!({}),
        },
        &serde_json::json!({ "output_path": "/tmp/legacy_save.tessel" }),
    );
    assert_eq!(
        st.last_saved_path.as_deref(),
        Some(std::path::Path::new("/tmp/legacy_save.tessel"))
    );
    st.record_project_tool_paths(
        &PlannedToolCall {
            name: "project_open".into(),
            arguments: serde_json::json!({}),
        },
        &serde_json::json!({ "path": "/tmp/legacy_open.tessel" }),
    );
    assert_eq!(
        st.last_opened_path.as_deref(),
        Some(std::path::Path::new("/tmp/legacy_open.tessel"))
    );

    // Grouped `project` with top-level `action`
    st.record_project_tool_paths(
        &PlannedToolCall {
            name: "project".into(),
            arguments: serde_json::json!({ "action": "save" }),
        },
        &serde_json::json!({ "output_path": "/tmp/grouped_save.tessel" }),
    );
    assert_eq!(
        st.last_saved_path.as_deref(),
        Some(std::path::Path::new("/tmp/grouped_save.tessel"))
    );

    // Grouped `project` with nested `args.action`
    st.record_project_tool_paths(
        &PlannedToolCall {
            name: "project".into(),
            arguments: serde_json::json!({ "args": { "action": "open" } }),
        },
        &serde_json::json!({ "path": "/tmp/grouped_open.tessel" }),
    );
    assert_eq!(
        st.last_opened_path.as_deref(),
        Some(std::path::Path::new("/tmp/grouped_open.tessel"))
    );

    // Non-save/open action must not overwrite recorded paths
    st.record_project_tool_paths(
        &PlannedToolCall {
            name: "project".into(),
            arguments: serde_json::json!({ "action": "new" }),
        },
        &serde_json::json!({ "output_path": "/tmp/ignored.tessel", "path": "/tmp/ignored.tessel" }),
    );
    assert_eq!(
        st.last_saved_path.as_deref(),
        Some(std::path::Path::new("/tmp/grouped_save.tessel"))
    );
    assert_eq!(
        st.last_opened_path.as_deref(),
        Some(std::path::Path::new("/tmp/grouped_open.tessel"))
    );
}
