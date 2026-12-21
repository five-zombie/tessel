use egui::RichText;
use tessel_core::{Command, HistoryStack, SceneState};

use super::actions::fire_toolbar_action;
use super::{
    active_poly_allows_dense, get_decimate_ratio, get_primitive_toolbar_options,
    set_decimate_ratio, set_primitive_toolbar_options,
};
use crate::ui::icons::{self, IconItem, ToolbarAction};
use crate::ui::theme::tokens;
use crate::ui::viewport::{PolyInteractiveTool, ViewportInteractionTool};

pub(super) fn show_lowpoly_toolbar(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
) {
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
                .on_hover_text("Edit Mode (Tab): select & transform Vertex / Edge / Face")
                .clicked()
            {
                if scene
                    .selected_node
                    .is_none_or(|id| !scene.lowpoly_meshes.contains_key(&id))
                {
                    if let Some(nid) = scene.active_lowpoly_node() {
                        crate::ui::exec_history(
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
            for (idx, sub_mode) in tessel_core::SubElementMode::ALL.into_iter().enumerate() {
                if ui
                    .selectable_label(
                        scene.mesh_sub_element_mode == sub_mode,
                        sub_mode.short_label(),
                    )
                    .on_hover_text(format!("{} Selection (Key {})", sub_mode.label(), idx + 1))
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
                scene.proportional_edit_enabled = !scene.proportional_edit_enabled;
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
                        .selectable_label(scene.proportional_edit_falloff == curve, lbl)
                        .on_hover_text(format!("Proportional falloff: {}", curve.as_str()))
                        .clicked()
                    {
                        scene.proportional_edit_falloff = curve;
                        scene.dirty_viewport = true;
                    }
                }
            });
            ui.label(
                RichText::new(format!("R:{:.2}", scene.proportional_edit_radius))
                    .monospace()
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            if ui
                .add(
                    egui::Slider::new(&mut scene.proportional_edit_radius, 0.05..=5.0)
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
    if let Some(action) = icons::icon_group(ui, "lowpoly_select", "OBJECT", &select_group) {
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
                active: *interaction_tool == ViewportInteractionTool::PlacePrimitive(*kind),
                action: ToolbarAction::Primitive(*kind),
            }
        })
        .collect();
    if let Some(action) = icons::icon_group(ui, "prim_shapes", "PLACE", &shapes) {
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
                        .range(0..=tessel_core::mesh::ops::MAX_PRIMITIVE_SEGMENTS)
                        .custom_formatter(|v, _| {
                            let n = v.round() as u32;
                            if n == 0 {
                                "Auto".to_string()
                            } else {
                                n.to_string()
                            }
                        }),
                )
                .on_hover_text("Curved primitive radial segments (0/Auto = tier default, 3..=128)");
            if resp.changed() {
                if prim_opts.segments > 0
                    && prim_opts.segments < tessel_core::mesh::ops::MIN_PRIMITIVE_SEGMENTS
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
                        egui::DragValue::new(&mut prim_opts.auto_smooth_angle_deg)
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
    if icons::text_icon_button(ui, "Terrain", "Create Low-Poly Terrain (v4.1)", false) {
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
        if let Some(action) = icons::icon_group(ui, "mesh_paint", "PAINT", &paint) {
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
                    == ViewportInteractionTool::PolyTool(PolyInteractiveTool::Extrude),
                action: ToolbarAction::Extrude,
            },
            IconItem {
                icon: icons::ToolIcon::Inset,
                tip: "Interactive Inset (drag in viewport)",
                active: *interaction_tool
                    == ViewportInteractionTool::PolyTool(PolyInteractiveTool::Inset),
                action: ToolbarAction::Inset,
            },
            IconItem {
                icon: icons::ToolIcon::Bevel,
                tip: "Interactive Bevel (drag in viewport)",
                active: *interaction_tool
                    == ViewportInteractionTool::PolyTool(PolyInteractiveTool::Bevel),
                action: ToolbarAction::Bevel,
            },
            IconItem {
                icon: icons::ToolIcon::LoopCut,
                tip: "Interactive Loop Cut (hover edge & click/drag)",
                active: *interaction_tool
                    == ViewportInteractionTool::PolyTool(PolyInteractiveTool::LoopCut),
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
        if let Some(action) = icons::icon_group(ui, "mesh_edit", "EDIT", &edit) {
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
                .on_hover_text("Live Mirror-X for Edit, Extrude, Inset, Paint & Sculpt (M)")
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
            let mut brush = crate::ui::get_paint_brush_settings(ui.ctx());
            ui.label(
                RichText::new(format!("R: {:.0}", scene.lowpoly_brush_radius))
                    .monospace()
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::Slider::new(&mut scene.lowpoly_brush_radius, 2.0..=40.0).show_value(false),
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
                        .on_hover_text(format!("Soft-paint falloff: {}", curve.label()))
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
            ui.add(egui::Slider::new(&mut brush.hardness, 0.05..=1.0).show_value(false))
                .on_hover_text("Brush hardness");
            ui.add(egui::Slider::new(&mut brush.opacity, 0.05..=1.0).show_value(false))
                .on_hover_text("Brush opacity");
            crate::ui::set_paint_brush_settings(ui.ctx(), brush);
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
                    .selectable_label(scene.sculpt_brush == brush, brush.label())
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
            ui.add(egui::Slider::new(&mut scene.sculpt_radius, 0.05..=2.0).show_value(false));
            ui.label(
                RichText::new(format!("S:{:.2}", scene.sculpt_strength))
                    .monospace()
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::Slider::new(&mut scene.sculpt_strength, 0.05..=1.0).show_value(false));
            ui.label(
                RichText::new("FALLOFF")
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            for curve in tessel_core::SculptFalloff::ALL {
                if ui
                    .selectable_label(scene.sculpt_falloff == curve, curve.label())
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
                crate::ui::exec_history(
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
