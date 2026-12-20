use std::collections::BTreeSet;

use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use glam::Vec3;
use tessel_core::{
    compute_ground_node_transform, BatchingMode, CollisionProfile, Command, GroupPath,
    GroupTypeFile, HistoryStack, OccluderRole, RenderRefEntry, SceneState, Transform,
};
use tessel_render::TransformGizmoMode;

use super::theme::tokens;
use super::viewport::ViewportInteractionTool;

const STUDIO_SELECTED_GROUP_KEY: &str = "tessel_studio_selected_group_path";

/// Actions triggered by the dedicated `Tessel Studio` left assembly toolbar (`MF5d`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StudioToolbarActions {
    pub import_tessel_folder: bool,
    pub import_mesh_module: bool,
    pub toggle_view_renderer: bool,
}

/// Dedicated left toolbar for `.tesselstudio` Assembly workspaces (`MF5d`).
///
/// Replaces standalone asset authoring brushes (`Pixel`/`Voxel`/`LowPoly`/`Character`)
/// with modular assembly helpers: Import Asset, Assembly Transform & Snap, Group creation,
/// and `View Renderer` walkthrough entry.
#[allow(clippy::too_many_arguments)]
pub fn show_studio_left_toolbar(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    show_transform_gizmo: &mut bool,
    gizmo_mode: &mut TransformGizmoMode,
    free_view: &mut bool,
    compact: &mut bool,
) -> StudioToolbarActions {
    let mut actions = StudioToolbarActions::default();
    let view_locked = scene.is_view_renderer_locked();

    let frame = Frame::NONE
        .fill(tokens::SURFACE_LOW)
        .inner_margin(Margin::symmetric(6, 10))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    let panel_id = if *compact {
        "tessel_toolbar_slim"
    } else {
        "tessel_toolbar"
    };
    egui::SidePanel::left(panel_id)
        .default_width(if *compact { 56.0 } else { 118.0 })
        .width_range(48.0..=220.0)
        .resizable(true)
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                if !*compact {
                    ui.label(
                        RichText::new(if view_locked {
                            "READ-ONLY"
                        } else {
                            "STUDIO"
                        })
                        .strong()
                        .monospace()
                        .size(9.5)
                        .color(tokens::PRIMARY),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let toggle_label = if *compact { "»" } else { "«" };
                    let toggle_tip = if *compact {
                        "Expand Studio Left Toolbar"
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

            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_enabled_ui(!view_locked, |ui| {
                if !*compact {
                    ui.label(
                        RichText::new("IMPORT")
                            .strong()
                            .size(9.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                }
                if studio_action_button(
                    ui,
                    if *compact { "+Tes" } else { "+ .tessel" },
                    false,
                    "Import standalone .tessel asset folder into main group-scene or selected child-group",
                ) {
                    actions.import_tessel_folder = true;
                }
                if studio_action_button(
                    ui,
                    if *compact { "+3D" } else { "+ .glb / .obj" },
                    false,
                    "Import .glb or .obj module into main group-scene or selected child-group",
                ) {
                    actions.import_mesh_module = true;
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                if !*compact {
                    ui.label(
                        RichText::new("ASSEMBLY")
                            .strong()
                            .size(9.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                }
                if studio_action_button(
                    ui,
                    if *compact { "Sel" } else { "Select" },
                    *interaction_tool == ViewportInteractionTool::Select && !*show_transform_gizmo,
                    "Select group or object without gizmo",
                ) {
                    *interaction_tool = ViewportInteractionTool::Select;
                    *show_transform_gizmo = false;
                    *free_view = false;
                }
                if studio_action_button(
                    ui,
                    if *compact { "Mov" } else { "Move" },
                    *show_transform_gizmo && *gizmo_mode == TransformGizmoMode::Move,
                    "Translate selected module (W)",
                ) {
                    *interaction_tool = ViewportInteractionTool::Select;
                    *show_transform_gizmo = true;
                    *gizmo_mode = TransformGizmoMode::Move;
                    *free_view = false;
                }
                if studio_action_button(
                    ui,
                    if *compact { "Rot" } else { "Rotate" },
                    *show_transform_gizmo && *gizmo_mode == TransformGizmoMode::Rotate,
                    "Rotate selected module (E)",
                ) {
                    *interaction_tool = ViewportInteractionTool::Select;
                    *show_transform_gizmo = true;
                    *gizmo_mode = TransformGizmoMode::Rotate;
                    *free_view = false;
                }
                if studio_action_button(
                    ui,
                    if *compact { "Scl" } else { "Scale" },
                    *show_transform_gizmo && *gizmo_mode == TransformGizmoMode::Scale,
                    "Scale selected module (R)",
                ) {
                    *interaction_tool = ViewportInteractionTool::Select;
                    *show_transform_gizmo = true;
                    *gizmo_mode = TransformGizmoMode::Scale;
                    *free_view = false;
                }

                let has_selection = scene.selected_node.is_some();
                ui.add_enabled_ui(has_selection, |ui| {
                    if studio_action_button(
                        ui,
                        if *compact { "Snap" } else { "Snap Grid" },
                        false,
                        "Snap selected node translation to studio grid spacing",
                    ) {
                        snap_selected_node_to_grid(ui.ctx(), scene, history);
                    }
                    if studio_action_button(
                        ui,
                        if *compact { "Y=0" } else { "Ground Y=0" },
                        false,
                        "Drop selected node onto the Y=0 ground plane",
                    ) {
                        ground_selected_node(ui.ctx(), scene, history);
                    }
                });

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                if !*compact {
                    ui.label(
                        RichText::new("GROUPS")
                            .strong()
                            .size(9.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                }
                if studio_action_button(
                    ui,
                    if *compact { "+Grp" } else { "+ Main Group" },
                    false,
                    "Create a new top-level group-scenes/<name> entry",
                ) {
                    create_studio_group(ui.ctx(), scene, history, None);
                }
                let active_main = resolve_active_studio_main_group(ui.ctx(), scene);
                ui.add_enabled_ui(active_main.is_some(), |ui| {
                    if studio_action_button(
                        ui,
                        if *compact { "+Sub" } else { "+ Child Group" },
                        false,
                        "Create a Child Group under the selected Main Group (MainGroup -> ChildGroup -> Object)",
                    ) {
                        if let Some(parent_gp) = active_main {
                            create_studio_group(ui.ctx(), scene, history, Some(&parent_gp));
                        }
                    }
                });
            });

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            if !*compact {
                ui.label(
                    RichText::new("WALKTHROUGH")
                        .strong()
                        .size(9.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
            }
            if studio_action_button(
                ui,
                if *compact {
                    if view_locked { "Exit" } else { "Walk" }
                } else if view_locked {
                    "Exit Renderer"
                } else {
                    "View Renderer"
                },
                view_locked,
                "Toggle read-only View Renderer walkthrough (Camera Walk Noclip & Spawn Character Helper)",
            ) {
                actions.toggle_view_renderer = true;
            }
            });
        });

    actions
}

/// Standalone `.tessel` asset poly-tier badge and 1-click upgrade control (`MF5d`).
///
/// Shown in the Inspector when editing a standalone `.tessel` polygonal asset:
/// - `Low-Poly` -> 1-click `Upgrade to Low-Mid-Poly`
/// - `Mid-Poly` -> 1-click `Upgrade to Mid-High-Poly`
pub fn show_asset_poly_tier_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let current = scene.single_asset_type_file();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("type_file:")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut next_tf = current;
        egui::ComboBox::from_id_salt("asset_poly_tier_selector")
            .width(ui.available_width().max(120.0))
            .selected_text(format!("{} ({})", current.label(), current.as_str()))
            .show_ui(ui, |ui| {
                for tf in GroupTypeFile::ALL
                    .into_iter()
                    .filter(|tf| tf.is_poly())
                {
                    let cap = tf.max_triangles_per_mesh();
                    let over_cap = scene
                        .lowpoly_meshes
                        .values()
                        .map(|m| m.triangle_count())
                        .max()
                        .unwrap_or(0)
                        > cap;
                    let label = if over_cap {
                        format!("{} ({} tris cap — over)", tf.label(), cap)
                    } else {
                        format!("{} ({} tris cap)", tf.label(), cap)
                    };
                    ui.add_enabled_ui(!over_cap, |ui| {
                        if ui.selectable_label(next_tf == tf, label).clicked() {
                            next_tf = tf;
                        }
                    });
                }
            });
        if next_tf != current {
            let cap = next_tf.max_triangles_per_mesh();
            let max_mesh_tris = scene
                .lowpoly_meshes
                .values()
                .map(|m| m.triangle_count())
                .max()
                .unwrap_or(0);
            if max_mesh_tris > cap {
                super::push_ui_error(
                    ui.ctx(),
                    format!(
                        "Cannot switch to {} ({cap} tris cap): mesh has {max_mesh_tris} triangles. Decimate first.",
                        next_tf.label()
                    ),
                );
            } else {
                apply_single_asset_type_file(ui.ctx(), scene, history, next_tf);
            }
        }
    });

    if let (Some(target), Some(btn_label)) =
        (current.upgrade_target(), current.upgrade_button_label())
    {
        ui.add_space(4.0);
        let upgrade_btn = egui::Button::new(
            RichText::new(btn_label)
                .strong()
                .size(11.0)
                .color(tokens::ON_PRIMARY),
        )
        .fill(tokens::PRIMARY_CONTAINER)
        .corner_radius(CornerRadius::same(4));
        if ui
            .add_sized([ui.available_width(), 24.0], upgrade_btn)
            .on_hover_text(format!(
                "One-click tier upgrade: {} -> {}",
                current.as_str(),
                target.as_str()
            ))
            .clicked()
        {
            apply_single_asset_type_file(ui.ctx(), scene, history, target);
        }
    } else if current.is_poly() {
        ui.add_space(2.0);
        ui.label(
            RichText::new(format!(
                "{} tier active ({} tris/mesh cap, max {}x smooth subdiv).",
                current.label(),
                current.max_triangles_per_mesh(),
                current.max_smooth_subdivide_levels()
            ))
            .size(10.0)
            .color(tokens::ON_SURFACE_VARIANT),
        );
    }
}

/// Dedicated Inspector section for `.tesselstudio` Assembly workspaces (`MF5d`):
/// edits `studio/config` (`StudioRenderConfig`) and per-group `studio/ref` (`RenderRefEntry`).
pub fn show_studio_assembly_inspector_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    // 1. Global Studio Pipeline (`studio/config`)
    let mut cfg = scene.studio_render_config;
    let mut cfg_changed = false;

    ui.label(
        RichText::new("Studio Render Pipeline (studio/config)")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    cfg_changed |= ui
        .checkbox(&mut cfg.structural_clay_only, "Structural Clay Pass")
        .on_hover_text("Bypass heavy textures, glass refraction, and bloom for high-FPS assembly")
        .changed();

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Rings (m)")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        cfg_changed |= ui
            .add(
                egui::DragValue::new(&mut cfg.near_max_m)
                    .speed(0.5)
                    .range(1.0..=500.0)
                    .prefix("N "),
            )
            .changed();
        cfg_changed |= ui
            .add(
                egui::DragValue::new(&mut cfg.mid_max_m)
                    .speed(0.5)
                    .range(1.0..=1000.0)
                    .prefix("M "),
            )
            .changed();
        cfg_changed |= ui
            .add(
                egui::DragValue::new(&mut cfg.far_max_m)
                    .speed(1.0)
                    .range(1.0..=2000.0)
                    .prefix("F "),
            )
            .changed();
    });
    cfg.mid_max_m = cfg.mid_max_m.max(cfg.near_max_m);
    cfg.far_max_m = cfg.far_max_m.max(cfg.mid_max_m);
    cfg.cull_beyond_m = cfg.cull_beyond_m.max(cfg.far_max_m);

    cfg_changed |= ui.checkbox(&mut cfg.fog_enabled, "V-Fog Sync").changed();
    if cfg.fog_enabled {
        ui.horizontal(|ui| {
            cfg_changed |= ui
                .add(
                    egui::DragValue::new(&mut cfg.fog_start_m)
                        .speed(0.5)
                        .range(0.0..=1000.0)
                        .prefix("Start "),
                )
                .changed();
            cfg_changed |= ui
                .add(
                    egui::DragValue::new(&mut cfg.fog_density)
                        .speed(0.002)
                        .range(0.0..=1.0)
                        .fixed_decimals(3)
                        .prefix("Dens "),
                )
                .changed();
        });
    }

    if cfg_changed && cfg != scene.studio_render_config {
        super::exec_history(
            ui.ctx(),
            history,
            scene,
            Command::SetStudioRenderConfig(cfg),
        );
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // 2. Per-Group Render & `type_file` Policy (`studio/ref`)
    ui.label(
        RichText::new("Group & Render Policy (studio/ref)")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );

    let studio_groups: Vec<GroupPath> = scene
        .render_refs
        .keys()
        .filter(|gp| !gp.is_single_asset_root())
        .cloned()
        .collect();

    if studio_groups.is_empty() {
        ui.label(
            RichText::new(
                "No studio groups yet. Import a .tessel/.glb/.obj module or click '+ Main Group'.",
            )
            .size(10.5)
            .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    }

    let mut active_gp = resolve_active_studio_group(ui.ctx(), scene)
        .filter(|gp| scene.render_refs.contains_key(gp))
        .unwrap_or_else(|| studio_groups[0].clone());

    egui::ComboBox::from_id_salt("studio_group_selector")
        .width(ui.available_width())
        .selected_text(active_gp.as_str())
        .show_ui(ui, |ui| {
            for gp in &studio_groups {
                if ui.selectable_label(*gp == active_gp, gp.as_str()).clicked() {
                    active_gp = gp.clone();
                    store_selected_studio_group(ui.ctx(), &active_gp);
                }
            }
        });
    store_selected_studio_group(ui.ctx(), &active_gp);

    let Some(entry) = scene.render_refs.get(&active_gp).cloned() else {
        return;
    };

    // Group `type_file` selector + 1-click poly upgrade
    ui.add_space(4.0);
    let mut type_file_changed = false;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("type_file")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let mut next_tf = entry.type_file;
        egui::ComboBox::from_id_salt("studio_group_type_file")
            .width(120.0)
            .selected_text(next_tf.label())
            .show_ui(ui, |ui| {
                for tf in GroupTypeFile::ALL {
                    if ui
                        .selectable_label(
                            next_tf == tf,
                            format!("{} ({})", tf.label(), tf.as_str()),
                        )
                        .clicked()
                    {
                        next_tf = tf;
                    }
                }
            });
        if next_tf != entry.type_file {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetGroupTypeFile {
                    group_path: active_gp.clone(),
                    type_file: next_tf,
                },
            );
            type_file_changed = true;
        }
    });
    if type_file_changed {
        return;
    }

    if let (Some(target), Some(btn_label)) = (
        entry.type_file.upgrade_target(),
        entry.type_file.upgrade_button_label(),
    ) {
        if ui.small_button(btn_label).clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetGroupTypeFile {
                    group_path: active_gp.clone(),
                    type_file: target,
                },
            );
            return;
        }
    }

    let mut updated = entry.clone();
    let mut entry_changed = false;

    // Zone ID (Block Rendering)
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Zone ID")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let resp = ui.add(
            egui::TextEdit::singleline(&mut updated.zone_id)
                .desired_width(130.0)
                .hint_text("e.g. floor_1_atrium"),
        );
        if resp.lost_focus() && updated.zone_id != entry.zone_id {
            entry_changed = true;
        }
    });

    // Connected portal zones (comma-separated)
    let mut portals_text = entry
        .connected_zones
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Portals")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let resp = ui.add(
            egui::TextEdit::singleline(&mut portals_text)
                .desired_width(130.0)
                .hint_text("zone_a, zone_b"),
        );
        if resp.lost_focus() {
            let parsed: BTreeSet<String> = portals_text
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if parsed != entry.connected_zones {
                updated.connected_zones = parsed;
                entry_changed = true;
            }
        }
    });

    // Occluder role
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Occlusion")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        egui::ComboBox::from_id_salt("studio_group_occluder_role")
            .width(126.0)
            .selected_text(occluder_role_label(updated.occluder_role))
            .show_ui(ui, |ui| {
                for role in [
                    OccluderRole::Occluder,
                    OccluderRole::TransparentDivider,
                    OccluderRole::Occludee,
                    OccluderRole::IgnoreOcclusion,
                ] {
                    if ui
                        .selectable_label(updated.occluder_role == role, occluder_role_label(role))
                        .clicked()
                    {
                        updated.occluder_role = role;
                        entry_changed = true;
                    }
                }
            });
    });

    // Collision profile
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Collision")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        egui::ComboBox::from_id_salt("studio_group_collision_profile")
            .width(126.0)
            .selected_text(collision_profile_label(updated.collision_profile))
            .show_ui(ui, |ui| {
                for profile in [
                    CollisionProfile::None,
                    CollisionProfile::StaticTrimesh,
                    CollisionProfile::ConvexOrBox,
                ] {
                    if ui
                        .selectable_label(
                            updated.collision_profile == profile,
                            collision_profile_label(profile),
                        )
                        .clicked()
                    {
                        updated.collision_profile = profile;
                        entry_changed = true;
                    }
                }
            });
    });

    // Batching mode
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Batching")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        egui::ComboBox::from_id_salt("studio_group_batching_mode")
            .width(126.0)
            .selected_text(batching_mode_label(updated.batching_mode))
            .show_ui(ui, |ui| {
                for mode in [
                    BatchingMode::None,
                    BatchingMode::StaticBatch,
                    BatchingMode::Instanced,
                ] {
                    if ui
                        .selectable_label(updated.batching_mode == mode, batching_mode_label(mode))
                        .clicked()
                    {
                        updated.batching_mode = mode;
                        entry_changed = true;
                    }
                }
            });
    });

    ui.horizontal(|ui| {
        entry_changed |= ui
            .checkbox(&mut updated.macro_landmark, "Landmark")
            .changed();
        entry_changed |= ui.checkbox(&mut updated.cast_shadow, "Shadow").changed();
    });

    // Optional per-group view-range override
    let mut has_override = updated.view_range_override.is_some();
    if ui
        .checkbox(&mut has_override, "View-Range Override")
        .changed()
    {
        updated.view_range_override = if has_override {
            Some([
                scene.studio_render_config.near_max_m,
                scene.studio_render_config.mid_max_m,
                scene.studio_render_config.far_max_m,
            ])
        } else {
            None
        };
        entry_changed = true;
    }
    if let Some([ref mut n, ref mut m, ref mut f]) = updated.view_range_override {
        ui.horizontal(|ui| {
            entry_changed |= ui
                .add(
                    egui::DragValue::new(n)
                        .speed(0.5)
                        .range(1.0..=500.0)
                        .prefix("N "),
                )
                .changed();
            entry_changed |= ui
                .add(
                    egui::DragValue::new(m)
                        .speed(0.5)
                        .range(1.0..=1000.0)
                        .prefix("M "),
                )
                .changed();
            entry_changed |= ui
                .add(
                    egui::DragValue::new(f)
                        .speed(1.0)
                        .range(1.0..=2000.0)
                        .prefix("F "),
                )
                .changed();
        });
        *m = (*m).max(*n);
        *f = (*f).max(*m);
    }

    if entry_changed && updated != entry {
        updated.dirty = true;
        super::exec_history(ui.ctx(), history, scene, Command::UpsertRenderRef(updated));
    }
}

/// Applies `target` as the standalone `.tessel` `group-scene` `type_file` via the Single Command Bus.
pub fn apply_single_asset_type_file(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target: GroupTypeFile,
) {
    let root = GroupPath::single_asset_root();
    let cmd = if scene.render_refs.contains_key(&root) {
        Command::SetGroupTypeFile {
            group_path: root,
            type_file: target,
        }
    } else {
        Command::UpsertRenderRef(RenderRefEntry::new(root, target))
    };
    super::exec_history(ctx, history, scene, cmd);
}

fn studio_action_button(ui: &mut egui::Ui, label: &str, active: bool, tip: &str) -> bool {
    let btn = egui::Button::new(RichText::new(label).strong().size(10.5).color(if active {
        tokens::ON_PRIMARY
    } else {
        tokens::ON_SURFACE
    }))
    .fill(if active {
        tokens::PRIMARY_CONTAINER
    } else {
        tokens::SURFACE_HIGH
    })
    .corner_radius(CornerRadius::same(4));
    ui.add_sized([ui.available_width(), 24.0], btn)
        .on_hover_text(tip)
        .clicked()
}

fn store_selected_studio_group(ctx: &egui::Context, gp: &GroupPath) {
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new(STUDIO_SELECTED_GROUP_KEY),
            gp.as_str().to_string(),
        );
    });
}

pub(super) fn resolve_active_studio_group(
    ctx: &egui::Context,
    scene: &SceneState,
) -> Option<GroupPath> {
    if let Some(nid) = scene.selected_node {
        if let Some(gp) = scene.group_path_for_node(nid) {
            if gp.is_studio_group() {
                return Some(gp.clone());
            }
        }
    }
    let stored = ctx.data(|d| d.get_temp::<String>(egui::Id::new(STUDIO_SELECTED_GROUP_KEY)))?;
    let gp = GroupPath::new(stored).ok()?;
    (gp.is_studio_group() && scene.render_refs.contains_key(&gp)).then_some(gp)
}

/// Resolves the active enclosing top-level studio `MainGroup` (`group-scenes/<main>`), normalizing
/// any selected `ChildGroup` or object back up to its owning `MainGroup` (`F2`).
pub(super) fn resolve_active_studio_main_group(
    ctx: &egui::Context,
    scene: &SceneState,
) -> Option<GroupPath> {
    resolve_active_studio_group(ctx, scene)
        .and_then(|gp| gp.studio_main_group())
        .filter(|mgp| scene.render_refs.contains_key(mgp))
}

/// Single atomic helper creating a studio `MainGroup` (`parent == None`) or `ChildGroup`
/// (`parent == Some(...)`, always normalized via [`GroupPath::studio_main_group`]) via
/// [`Command::CreateStudioGroup`] — shared by the Studio left panel and Scene Outliner (`F1`, `F2`).
pub(super) fn create_studio_group(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    parent: Option<&GroupPath>,
) {
    let normalized_main = match parent {
        Some(raw) => match raw.studio_main_group() {
            Some(mgp) if scene.render_refs.contains_key(&mgp) => Some(mgp),
            _ => {
                super::push_ui_error(
                    ctx,
                    tessel_core::CoreError::StudioHierarchyViolation(format!(
                        "parent '{}' is not a registered TesselStudio Main Group",
                        raw.as_str()
                    )),
                );
                return;
            }
        },
        None => None,
    };
    let base = if normalized_main.is_some() {
        "child"
    } else {
        "group"
    };
    let group_path =
        match tessel_core::next_unique_studio_group_path(scene, normalized_main.as_ref(), base) {
            Ok(gp) => gp,
            Err(err) => {
                super::push_ui_error(ctx, err);
                return;
            }
        };
    let label = group_path.leaf().to_string();
    let type_file = normalized_main
        .as_ref()
        .and_then(|mgp| scene.render_refs.get(mgp))
        .map(|e| e.type_file)
        .unwrap_or(GroupTypeFile::LowPoly);
    super::exec_history(
        ctx,
        history,
        scene,
        Command::CreateStudioGroup {
            group_path: group_path.clone(),
            name: label,
            type_file,
            transform: Transform::default(),
        },
    );
    store_selected_studio_group(ctx, &group_path);
}

fn snap_selected_node_to_grid(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(node_id) = scene.selected_node else {
        return;
    };
    let Some(node) = scene.nodes.get(&node_id) else {
        return;
    };
    let step = scene.environment.grid_spacing.max(0.25);
    let mut next = node.transform;
    next.translation = Vec3::new(
        (next.translation.x / step).round() * step,
        (next.translation.y / step).round() * step,
        (next.translation.z / step).round() * step,
    );
    if next != node.transform {
        super::exec_history(
            ctx,
            history,
            scene,
            Command::SetNodeTransform {
                node_id,
                transform: next,
            },
        );
    }
}

fn ground_selected_node(ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack) {
    let Some(node_id) = scene.selected_node else {
        return;
    };
    if let Ok((transform, _)) = compute_ground_node_transform(scene, node_id, 0.0, None, 0.0) {
        super::exec_history(
            ctx,
            history,
            scene,
            Command::SetNodeTransform { node_id, transform },
        );
    }
}

const fn occluder_role_label(role: OccluderRole) -> &'static str {
    match role {
        OccluderRole::Occluder => "Occluder (Wall)",
        OccluderRole::TransparentDivider => "Transparent Divider",
        OccluderRole::Occludee => "Occludee (Prop)",
        OccluderRole::IgnoreOcclusion => "Ignore Occlusion",
    }
}

const fn collision_profile_label(profile: CollisionProfile) -> &'static str {
    match profile {
        CollisionProfile::None => "None",
        CollisionProfile::StaticTrimesh => "Static Trimesh",
        CollisionProfile::ConvexOrBox => "Convex / Box",
    }
}

const fn batching_mode_label(mode: BatchingMode) -> &'static str {
    match mode {
        BatchingMode::None => "None",
        BatchingMode::StaticBatch => "Static Batch",
        BatchingMode::Instanced => "Instanced",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::{create_project_scene, NewProjectKind};

    #[test]
    fn mf5d_single_asset_one_click_poly_upgrade_roundtrips_with_undo_redo() {
        let ctx = egui::Context::default();
        let (mut scene, mut history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
        assert_eq!(scene.single_asset_type_file(), GroupTypeFile::LowPoly);

        apply_single_asset_type_file(&ctx, &mut scene, &mut history, GroupTypeFile::LowMidPoly);
        assert_eq!(scene.single_asset_type_file(), GroupTypeFile::LowMidPoly);
        assert_eq!(scene.single_asset_type_file().upgrade_target(), None);

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.single_asset_type_file(), GroupTypeFile::LowPoly);

        history.redo(&mut scene).unwrap();
        assert_eq!(scene.single_asset_type_file(), GroupTypeFile::LowMidPoly);

        // Mid-Poly -> Mid-High-Poly path
        let (mut mid_scene, mut mid_history) =
            create_project_scene(NewProjectKind::MidPoly).unwrap();
        assert_eq!(mid_scene.single_asset_type_file(), GroupTypeFile::MidPoly);
        apply_single_asset_type_file(
            &ctx,
            &mut mid_scene,
            &mut mid_history,
            GroupTypeFile::MidHighPoly,
        );
        assert_eq!(
            mid_scene.single_asset_type_file(),
            GroupTypeFile::MidHighPoly
        );
        assert_eq!(mid_scene.single_asset_type_file().upgrade_target(), None);
    }

    #[test]
    fn mf5d_studio_left_toolbar_and_inspector_render_cleanly_in_headless_egui() {
        let ctx = egui::Context::default();
        let (mut scene, mut history) = create_project_scene(NewProjectKind::TesselStudio).unwrap();
        assert!(scene.studio_render_config.structural_clay_only);
        let gp = GroupPath::studio_group("zone_a").unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: gp.clone(),
                    name: "zone_a".into(),
                    type_file: GroupTypeFile::MidPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        // F2: Calling create_studio_group with a ChildGroup selected normalizes to MainGroup (never depth 4).
        create_studio_group(&ctx, &mut scene, &mut history, Some(&gp));
        let first_child_gp = scene
            .selected_node
            .and_then(|nid| scene.group_path_for_node(nid).cloned())
            .expect("first child group");
        assert!(first_child_gp.is_studio_direct_child_group());
        create_studio_group(&ctx, &mut scene, &mut history, Some(&first_child_gp));
        let second_child_gp = scene
            .selected_node
            .and_then(|nid| scene.group_path_for_node(nid).cloned())
            .expect("second child group");
        assert!(second_child_gp.is_studio_direct_child_group());
        assert_eq!(second_child_gp.studio_main_group(), Some(gp));
        assert!(tessel_core::validate_studio_hierarchy(&scene).is_ok());

        let mut tool = ViewportInteractionTool::Select;
        let mut show_gizmo = true;
        let mut gizmo_mode = TransformGizmoMode::Move;
        let mut free_view = false;
        let mut compact = false;

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let actions = show_studio_left_toolbar(
                ctx,
                &mut scene,
                &mut history,
                &mut tool,
                &mut show_gizmo,
                &mut gizmo_mode,
                &mut free_view,
                &mut compact,
            );
            assert!(!actions.import_tessel_folder);
            assert!(!actions.import_mesh_module);
            assert!(!actions.toggle_view_renderer);

            egui::SidePanel::right("test_studio_inspector").show(ctx, |ui| {
                show_studio_assembly_inspector_section(ui, &mut scene, &mut history);
            });
        });
    }
}
