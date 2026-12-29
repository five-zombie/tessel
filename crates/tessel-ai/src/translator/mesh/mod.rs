mod create;
mod create_geom;
mod deform_weights;
mod edit;
mod material_uv;
mod paint_bake;
mod texture;

use std::path::Path;

use serde_json::Value;
use tessel_core::{GroupPath, HistoryStack, SceneState};

use crate::error::AiError;

/// Shared execution context passed across mesh translator sub-modules (`SR1`).
pub(super) struct MeshTranslateCtx<'a> {
    pub scene: &'a mut SceneState,
    pub history: &'a mut HistoryStack,
    pub allowed_export_dir: &'a Path,
    pub active_workspace: Option<&'a tessel_io::WorkspaceEntry>,
    pub target_group: Option<&'a GroupPath>,
}

pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let mut ctx = MeshTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        active_workspace,
        target_group,
    };
    match name {
        "mesh_create_primitive"
        | "mesh_create_terrain"
        | "mesh_create_lathe"
        | "mesh_create_extruded_polygon"
        | "mesh_create_loft"
        | "mesh_create_ribbon" => create::execute(name, args, &mut ctx),
        "mesh_create_raw" | "mesh_create_curve_tube" | "mesh_create_sweep" | "mesh_import" => {
            create_geom::execute(name, args, &mut ctx)
        }
        "mesh_fill_texture"
        | "mesh_fill_smart_material"
        | "mesh_fill_pattern"
        | "mesh_load_texture"
        | "mesh_load_normal_map"
        | "mesh_set_npr_slot"
        | "mesh_clear_texture" => texture::execute(name, args, &mut ctx),
        "mesh_bake_maps"
        | "mesh_layer_add"
        | "mesh_layer_set"
        | "mesh_layer_delete"
        | "mesh_layer_list"
        | "mesh_paint_spot"
        | "mesh_paint_line"
        | "mesh_paint_rect"
        | "mesh_paint_gradient" => paint_bake::execute(name, args, &mut ctx),
        "mesh_set_uv_seams"
        | "mesh_normalize_texel_density"
        | "mesh_project_uvs"
        | "mesh_set_face_uvs"
        | "mesh_set_face_material"
        | "mesh_set_shading"
        | "mesh_set_material"
        | "mesh_set_vertex_colors"
        | "mesh_set_proxy_normals"
        | "mesh_set_crease_edges" => material_uv::execute(name, args, &mut ctx),
        "mesh_sculpt_stroke"
        | "mesh_subdivide_face"
        | "mesh_inspect"
        | "mesh_list_vertices"
        | "mesh_extrude_face"
        | "mesh_inset_face"
        | "mesh_translate_face"
        | "mesh_move_vertices"
        | "mesh_set_vertex"
        | "mesh_set_vertices"
        | "mesh_join"
        | "mesh_mirror"
        | "mesh_taper"
        | "mesh_bend"
        | "mesh_set_origin"
        | "mesh_apply_transform"
        | "mesh_weld_vertices"
        | "mesh_flip_normals"
        | "mesh_recalculate_normals"
        | "mesh_bevel"
        | "mesh_smooth_subdivide"
        | "mesh_decimate"
        | "mesh_convert_poly_tier"
        | "mesh_cleanup"
        | "mesh_add_modifier"
        | "mesh_validate_topology"
        | "mesh_preflight" => edit::execute(name, args, &mut ctx),
        "mesh_set_vertex_weights"
        | "mesh_clear_vertex_weights"
        | "mesh_morph_delta"
        | "mesh_morph_clear"
        | "mesh_morph_set_deltas"
        | "mesh_morph_set_weight"
        | "mesh_proxy_cage_deform"
        | "mesh_bake_vat" => deform_weights::execute(name, args, &mut ctx),
        other => execute_delegated(other, args, ctx),
    }
}

fn execute_delegated(
    name: &str,
    args: &Value,
    ctx: MeshTranslateCtx<'_>,
) -> Result<Value, AiError> {
    let MeshTranslateCtx {
        scene,
        history,
        target_group,
        ..
    } = ctx;
    match name {
        "mesh_array_linear" => super::mesh_topology::execute_array_linear(args, scene, history),
        "mesh_array_radial" => super::mesh_topology::execute_array_radial(args, scene, history),
        "mesh_loop_cut" => super::mesh_topology::execute_loop_cut(args, scene, history),
        "mesh_displace_noise" => super::mesh_topology::execute_displace_noise(args, scene, history),
        "mesh_list_modifiers" => super::mesh_topology::execute_list_modifiers(args, scene),
        "mesh_remove_modifier" => {
            super::mesh_topology::execute_remove_modifier(args, scene, history)
        }
        "mesh_apply_modifiers" => {
            super::mesh_topology::execute_apply_modifiers(args, scene, history)
        }
        "mesh_boolean" => super::mesh_csg_uv::execute_boolean(args, scene, history),
        "mesh_bridge" => super::mesh_csg_uv::execute_bridge(args, scene, history),
        "mesh_create_billboard" => {
            super::mesh_csg_uv::execute_create_billboard(args, scene, history, target_group)
        }
        "mesh_unwrap_auto" => super::mesh_csg_uv::execute_unwrap_auto(args, scene, history),
        "mesh_create_surface_deform" => super::mesh_sculpt_sdf::execute_create_surface_deform(
            args,
            scene,
            history,
            target_group,
        ),
        "mesh_sdf_cutout" => {
            super::mesh_sculpt_sdf::execute_sdf_cutout(args, scene, history, target_group)
        }
        "mesh_engrave_knife_cut" => {
            super::mesh_sculpt_sdf::execute_engrave_knife_cut(args, scene, history, target_group)
        }
        "mesh_create_surface_relief" => super::mesh_sculpt_sdf::execute_create_surface_relief(
            args,
            scene,
            history,
            target_group,
        ),
        "mesh_create_blade" => {
            super::mesh_sculpt_sdf::execute_create_blade(args, scene, history, target_group)
        }
        "mesh_deform_nonlinear" => {
            super::mesh_deform_curve::execute_deform_nonlinear(args, scene, history)
        }
        "mesh_solidify_shell" => {
            super::mesh_deform_curve::execute_solidify_shell(args, scene, history)
        }
        "mesh_create_math_curve" => {
            super::mesh_deform_curve::execute_create_math_curve(args, scene, history, target_group)
        }
        "mesh_analyze_curvature_uv" => {
            super::mesh_deform_curve::execute_analyze_curvature_uv(args, scene)
        }
        "mesh_simulate_rope_whip" => {
            super::dynamics::execute_simulate_rope_whip(args, scene, history, target_group)
        }
        "mesh_apply_foliage_sway" => {
            super::dynamics::execute_apply_foliage_sway(args, scene, history)
        }
        "mesh_fracture_voronoi" => {
            super::dynamics::execute_fracture_voronoi(args, scene, history, target_group)
        }
        "mesh_create_blondel_stairs" => {
            super::dynamics::execute_create_blondel_stairs(args, scene, history, target_group)
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
