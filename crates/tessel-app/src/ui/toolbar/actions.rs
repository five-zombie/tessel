use std::sync::{Arc, Mutex};

use tessel_core::{AppMode, Command, FaceId, HistoryStack, SceneState};

use super::{active_poly_tier, get_decimate_ratio, TextureLoadResult};
use crate::ui::icons::ToolbarAction;
use crate::ui::viewport::{PolyInteractiveTool, ViewportInteractionTool};
use crate::ui::AsyncJobSlot;

/// Executes a toolbar action. To add a button, add one [`IconItem`] line to a
/// group above with either an existing action or a new [`ToolbarAction`]
/// variant handled here.
pub(super) fn fire_toolbar_action(
    ctx: &egui::Context,
    action: ToolbarAction,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
) -> crate::ui::RigIoRequests {
    let mut rig_io = crate::ui::RigIoRequests::default();
    match action {
        ToolbarAction::SelectObject => {
            *interaction_tool = ViewportInteractionTool::Select;
            scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Object);
            scene.lowpoly_paint_mode = false;
            scene.sculpt_mode = false;
            *free_view = false;
        }
        ToolbarAction::PixelTool(tool) => scene.pixel_tool = tool,
        ToolbarAction::VoxelTool(tool) => {
            scene.voxel_tool = tool;
            *interaction_tool = ViewportInteractionTool::Edit;
            *free_view = false;
        }
        ToolbarAction::Primitive(kind) => {
            if *interaction_tool == ViewportInteractionTool::PlacePrimitive(kind) {
                *interaction_tool = ViewportInteractionTool::Select;
            } else {
                *interaction_tool = ViewportInteractionTool::PlacePrimitive(kind);
                scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Object);
                scene.lowpoly_paint_mode = false;
                scene.sculpt_mode = false;
                *free_view = false;
            }
        }
        ToolbarAction::CreateTerrain => {
            crate::ui::exec_history(
                ctx,
                history,
                scene,
                Command::CreateTerrainMesh {
                    name: "Terrain".into(),
                    params: tessel_core::TerrainParams {
                        width: 8.0,
                        depth: 8.0,
                        subdiv_x: 16,
                        subdiv_z: 16,
                        height_scale: 1.5,
                        seed: 42,
                        octaves: 3,
                        frequency: 0.35,
                        island_falloff: 0.3,
                        heights: None,
                        palette_bands: Vec::new(),
                        default_material: scene.active_color,
                        smooth_shading: false,
                    },
                    transform: tessel_core::Transform::default(),
                },
            );
        }
        ToolbarAction::ConvertToVoxel => {
            if let Some(pixel_node_id) = scene.active_pixel_node() {
                let depth = crate::ui::get_pixel_to_voxel_depth(ctx);
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::Transaction(vec![
                        Command::ConvertPixelToVoxel {
                            pixel_node_id,
                            depth,
                            name: "Voxelized Sprite".into(),
                        },
                        Command::SetMode(AppMode::Voxel),
                    ]),
                );
            }
        }
        ToolbarAction::TogglePaint => {
            scene.lowpoly_paint_mode = !scene.lowpoly_paint_mode;
            if scene.lowpoly_paint_mode {
                scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Object);
                scene.sculpt_mode = false;
                *interaction_tool = ViewportInteractionTool::Edit;
                *free_view = false;
            } else {
                *interaction_tool = ViewportInteractionTool::Select;
            }
        }
        ToolbarAction::LoadTexture { normal } => {
            let Some(node_id) = scene.active_lowpoly_node() else {
                return rig_io;
            };
            let Some(node_name) = scene.nodes.get(&node_id).map(|n| n.name.clone()) else {
                return rig_io;
            };
            let scene_uid = scene.scene_uid();
            let (kind, exts) = if normal {
                (
                    "Normal Map (.png, .jpg, .tga, .tif, .exr)",
                    &["png", "jpg", "jpeg", "tga", "tif", "tiff", "exr"][..],
                )
            } else {
                (
                    "Texture Image (.png, .jpg, .tga, .tif, .exr)",
                    &["png", "jpg", "jpeg", "tga", "tif", "tiff", "exr"][..],
                )
            };
            let slot_id = egui::Id::new("toolbar_texture_load_slot");
            let slot = ctx.data_mut(|d| {
                d.get_temp_mut_or_insert_with(slot_id, || {
                    Arc::new(Mutex::new(AsyncJobSlot::<TextureLoadResult>::default()))
                })
                .clone()
            });
            let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_busy() {
                crate::ui::push_ui_error(ctx, "A texture file dialog is already open.");
                return rig_io;
            }
            guard.spawn(move || {
                let path = rfd::FileDialog::new().add_filter(kind, exts).pick_file()?;
                let res =
                    tessel_io::import_mesh_texture_from_path(&path).map_err(|e| e.to_string());
                Some((scene_uid, node_id, node_name, normal, res))
            });
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        ToolbarAction::FillTexture => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let color = scene
                    .palette
                    .get(scene.active_color)
                    .map(|e| e.color)
                    .unwrap_or(tessel_core::Rgba8::rgb(225, 226, 235));
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::FillMeshTexture { node_id, color },
                );
            }
        }
        ToolbarAction::Extrude => {
            toggle_poly_interactive_tool(
                ctx,
                scene,
                interaction_tool,
                free_view,
                PolyInteractiveTool::Extrude,
            );
        }
        ToolbarAction::Inset => {
            toggle_poly_interactive_tool(
                ctx,
                scene,
                interaction_tool,
                free_view,
                PolyInteractiveTool::Inset,
            );
        }
        ToolbarAction::Bevel => {
            toggle_poly_interactive_tool(
                ctx,
                scene,
                interaction_tool,
                free_view,
                PolyInteractiveTool::Bevel,
            );
        }
        ToolbarAction::LoopCut => {
            toggle_poly_interactive_tool(
                ctx,
                scene,
                interaction_tool,
                free_view,
                PolyInteractiveTool::LoopCut,
            );
        }
        ToolbarAction::BillboardDialog => {
            crate::ui::open_billboard_dialog(ctx);
        }
        ToolbarAction::AutoUnwrapDialog => {
            crate::ui::open_auto_unwrap_dialog(ctx);
        }
        ToolbarAction::Smooth => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let tier = active_poly_tier(scene);
                if tier.is_poly()
                    && (!tier.allows_dense_sculpt_or_smooth_subdivide()
                        || tier.max_smooth_subdivide_levels() == 0)
                {
                    crate::ui::push_ui_error(
                        ctx,
                        format!(
                            "Smooth Subdivide is disabled on {} tier (upgrade to Low-Mid-Poly+).",
                            tier.label()
                        ),
                    );
                    return rig_io;
                }
                let tier_cap = tier.max_triangles_per_mesh();
                let max_triangles = (tier_cap > 0).then_some(tier_cap);
                if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                    let report =
                        tessel_core::evaluate_smooth_subdivide_guard(mesh, 1, max_triangles);
                    if crate::ui::report_polyguard_warnings(ctx, &report) {
                        return rig_io;
                    }
                }
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::SmoothSubdivideMesh {
                        node_id,
                        max_triangles,
                    },
                );
            }
        }
        ToolbarAction::Decimate => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let ratio = get_decimate_ratio(ctx);
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::DecimateMesh { node_id, ratio },
                );
            }
        }
        ToolbarAction::ToggleShade => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let tier = active_poly_tier(scene);
                if tier.is_poly() && !tier.allows_dense_sculpt_or_smooth_subdivide() {
                    crate::ui::push_ui_error(
                        ctx,
                        format!(
                            "Smooth Shading is disabled on {} tier; upgrade to Low-Mid-Poly+.",
                            tier.label()
                        ),
                    );
                    return rig_io;
                }
                let (smooth, existing_angle) = scene
                    .lowpoly_meshes
                    .get(&node_id)
                    .map_or((false, None), |m| {
                        (m.smooth_shading, m.auto_smooth_angle_deg)
                    });
                let next_smooth = !smooth;
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::SetMeshSmoothShading {
                        node_id,
                        smooth: next_smooth,
                        auto_smooth_angle_deg: if next_smooth { existing_angle } else { None },
                    },
                );
            }
        }
        ToolbarAction::SubdivideFace => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                let tier = active_poly_tier(scene);
                if tier.is_poly() && !tier.allows_dense_sculpt_or_smooth_subdivide() {
                    crate::ui::push_ui_error(
                        ctx,
                        format!(
                            "Subdiv Face is disabled on {} tier; upgrade to Low-Mid-Poly+.",
                            tier.label()
                        ),
                    );
                    return rig_io;
                }
                let face_id = scene.selected_face.unwrap_or(FaceId(0));
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::SubdivideMeshFace { node_id, face_id },
                );
            }
        }
        ToolbarAction::MirrorMeshX => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::MirrorLowPolyMesh {
                        node_id,
                        axis: 0,
                        merge_original: true,
                    },
                );
            }
        }
        ToolbarAction::ApplyTransform => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::ApplyMeshTransform { node_id },
                );
            }
        }
        ToolbarAction::ProjectUvs => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::ProjectMeshUvs {
                        node_id,
                        mode: tessel_core::mesh::UvProjection::Box,
                    },
                );
            }
        }
        ToolbarAction::ApplyBipedRig => {
            crate::ui::clear_rig_status(ctx);
            crate::ui::exec_history(ctx, history, scene, Command::ApplyBipedRig);
        }
        ToolbarAction::ApplyHumanoidRig => {
            crate::ui::clear_rig_status(ctx);
            crate::ui::exec_history(ctx, history, scene, Command::ApplyHumanoidRig);
        }
        ToolbarAction::NewEmptyRig => {
            crate::ui::clear_rig_status(ctx);
            crate::ui::exec_history(
                ctx,
                history,
                scene,
                Command::SetCharacterRig {
                    rig: Some(tessel_core::CharacterRig::default()),
                },
            );
        }
        ToolbarAction::ImportRig => {
            rig_io.import_rig = true;
        }
        ToolbarAction::ExportRig => {
            rig_io.export_rig = true;
        }
        ToolbarAction::ToggleWeightPaint => {
            scene.weight_paint_mode = !scene.weight_paint_mode;
            if scene.weight_paint_mode {
                *free_view = false;
            }
        }
        ToolbarAction::ClearMeshWeights => {
            if let Some(node_id) = scene.active_lowpoly_node() {
                crate::ui::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::ClearMeshVertexWeights {
                        node_id,
                        vertex_ids: None,
                    },
                );
            }
        }
        ToolbarAction::TogglePixelSymX => {
            scene.pixel_symmetry.x = !scene.pixel_symmetry.x;
        }
        ToolbarAction::TogglePixelSymY => {
            scene.pixel_symmetry.y = !scene.pixel_symmetry.y;
        }
        ToolbarAction::ToggleVoxelSymX => {
            scene.voxel_symmetry.x = !scene.voxel_symmetry.x;
        }
        ToolbarAction::ToggleVoxelSymY => {
            scene.voxel_symmetry.y = !scene.voxel_symmetry.y;
        }
        ToolbarAction::ToggleVoxelSymZ => {
            scene.voxel_symmetry.z = !scene.voxel_symmetry.z;
        }
        ToolbarAction::ToggleMirrorX => {
            scene.lowpoly_mirror_x = !scene.lowpoly_mirror_x;
        }
    }
    rig_io
}

pub(super) fn toggle_poly_interactive_tool(
    ctx: &egui::Context,
    scene: &mut SceneState,
    interaction_tool: &mut ViewportInteractionTool,
    free_view: &mut bool,
    tool: PolyInteractiveTool,
) {
    crate::ui::viewport::cancel_poly_tool_drag(ctx, scene);
    if *interaction_tool == ViewportInteractionTool::PolyTool(tool) {
        *interaction_tool = ViewportInteractionTool::Select;
    } else {
        *interaction_tool = ViewportInteractionTool::PolyTool(tool);
        scene.lowpoly_paint_mode = false;
        scene.sculpt_mode = false;
        *free_view = false;
    }
}
