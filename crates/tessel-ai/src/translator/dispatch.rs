use serde_json::{Map, Value};

use crate::error::AiError;

/// Canonical mapping from a grouped domain tool `(group, action)` to its underlying legacy tool
/// handler name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupedActionEntry {
    pub group: &'static str,
    pub action: &'static str,
    pub legacy_name: &'static str,
    /// Optional grouped argument key forwarded to the legacy tool's own `"action"` parameter
    /// (for legacy tools whose schema already defines `"action"`).
    pub inner_action_key: Option<&'static str>,
}

/// Canonical parameter-name remap for grouped domain tool actions whose underlying legacy key
/// collides in JSON type or naming with another action in the same grouped tool (`R0` / `SP-01`–`SP-04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupedParamAlias {
    pub legacy_name: &'static str,
    pub grouped_key: &'static str,
    pub legacy_key: &'static str,
}

/// Parameter alias table applied when resolving grouped tool calls to legacy handlers.
pub const GROUPED_PARAM_ALIASES: &[GroupedParamAlias] = &[
    // SP-01 backward-compat alias (`voxel(sdf_cutout)` historically advertised `kind`).
    GroupedParamAlias {
        legacy_name: "mesh_sdf_cutout",
        grouped_key: "kind",
        legacy_key: "cutout_kind",
    },
    // SP-03: avoid JSON type conflict with `voxel(flood_fill).seed` ([x,y,z] array).
    GroupedParamAlias {
        legacy_name: "mesh_sdf_cutout",
        grouped_key: "rng_seed",
        legacy_key: "seed",
    },
    // SP-03: avoid JSON type conflict with `scene_spatial(raycast).direction` ([dx,dy,dz] array).
    GroupedParamAlias {
        legacy_name: "scene_causal_trace",
        grouped_key: "traversal_direction",
        legacy_key: "direction",
    },
    // SP-03: avoid JSON type conflict with `mesh_edit(displace_noise).scale` (number).
    GroupedParamAlias {
        legacy_name: "mesh_engrave_knife_cut",
        grouped_key: "transform_scale",
        legacy_key: "scale",
    },
    GroupedParamAlias {
        legacy_name: "mesh_sdf_cutout",
        grouped_key: "transform_scale",
        legacy_key: "scale",
    },
    // SP-04 backward-compat alias (`mesh_material.texture_size` -> `texture_resolution`).
    GroupedParamAlias {
        legacy_name: "mesh_analyze_curvature_uv",
        grouped_key: "texture_size",
        legacy_key: "texture_resolution",
    },
];

/// Returns the canonical grouped schema property name for `(legacy_name, legacy_key)` when a
/// type-conflict disambiguation alias is registered (`R0` / `SP-03`).
pub fn grouped_key_for_legacy_param(legacy_name: &str, legacy_key: &str) -> Option<&'static str> {
    GROUPED_PARAM_ALIASES
        .iter()
        .find(|a| {
            a.legacy_name == legacy_name
                && a.legacy_key == legacy_key
                && !matches!(a.grouped_key, "kind" | "texture_size")
        })
        .map(|a| a.grouped_key)
}

/// The 17 public grouped MCP & Direct AI domain tools.
pub const GROUPED_TOOL_NAMES: [&str; 17] = [
    "project",
    "workspace",
    "camera",
    "viewport",
    "palette",
    "scene_node",
    "scene_lighting",
    "scene_spatial",
    "scene_anim",
    "tessel_change",
    "pixel",
    "voxel",
    "mesh_create",
    "mesh_edit",
    "mesh_material",
    "character_rig",
    "character_anim",
];

/// Complete 1:1 canonical dispatch table covering all 299 legacy tools across the 17 domain tools.
pub const GROUPED_TOOL_DISPATCH: &[GroupedActionEntry] = &[
    // -------------------------------------------------------------------------
    // 1. project (18) — ToolMode::Project
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "project",
        action: "describe_tiers",
        legacy_name: "project_describe_tiers",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "new",
        legacy_name: "project_new",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "save",
        legacy_name: "project_save",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "studio_doctor",
        legacy_name: "project_studio_doctor",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "open",
        legacy_name: "project_open",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "import_module",
        legacy_name: "project_import_module",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "link_module",
        legacy_name: "project_link_module",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "reload_linked_modules",
        legacy_name: "project_reload_linked_modules",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "localize_module",
        legacy_name: "project_localize_module",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "convert_legacy",
        legacy_name: "project_convert_legacy",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "export",
        legacy_name: "project_export",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "checkpoint",
        legacy_name: "project_checkpoint",
        inner_action_key: Some("checkpoint_action"),
    },
    GroupedActionEntry {
        group: "project",
        action: "restore",
        legacy_name: "project_restore",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "prefab_save",
        legacy_name: "project_prefab_save",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "prefab_load",
        legacy_name: "project_prefab_load",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "prefab_list",
        legacy_name: "project_prefab_list",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "undo",
        legacy_name: "history_undo",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "project",
        action: "redo",
        legacy_name: "history_redo",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 2. workspace (5) — ToolMode::Project
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "workspace",
        action: "verify",
        legacy_name: "workspace_verify",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "workspace",
        action: "mkdir",
        legacy_name: "workspace_mkdir",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "workspace",
        action: "move_file",
        legacy_name: "workspace_move_file",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "workspace",
        action: "list_files",
        legacy_name: "workspace_list_files",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "workspace",
        action: "load_to_gui",
        legacy_name: "workspace_load_to_gui",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 3. camera (12) — ToolMode::Camera
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "camera",
        action: "get",
        legacy_name: "camera_get",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "set_pose",
        legacy_name: "camera_set_pose",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "list_bookmarks",
        legacy_name: "camera_list_bookmarks",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "apply_bookmark",
        legacy_name: "camera_apply_bookmark",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "focus",
        legacy_name: "camera_focus",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "look_at",
        legacy_name: "camera_look_at",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "zoom",
        legacy_name: "camera_zoom",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "orbit",
        legacy_name: "camera_orbit",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "pan",
        legacy_name: "camera_pan",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "reset",
        legacy_name: "camera_reset",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "preset",
        legacy_name: "camera_preset",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "camera",
        action: "snap",
        legacy_name: "camera_snap",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 4. viewport (10) — ToolMode::Viewport
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "viewport",
        action: "set_shading_mode",
        legacy_name: "viewport_set_shading_mode",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "set_grid",
        legacy_name: "viewport_set_grid",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "set_view_renderer",
        legacy_name: "viewport_set_view_renderer",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "get_walkthrough_state",
        legacy_name: "viewport_get_walkthrough_state",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "walkthrough_teleport",
        legacy_name: "viewport_walkthrough_teleport",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "walkthrough_move",
        legacy_name: "viewport_walkthrough_move",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "walkthrough_follow_path",
        legacy_name: "viewport_walkthrough_follow_path",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "set_background",
        legacy_name: "viewport_set_background",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "set_preview",
        legacy_name: "viewport_set_preview",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "screenshot",
        legacy_name: "viewport_screenshot",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "screenshot_grid",
        legacy_name: "viewport_screenshot_grid",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "render_bookmarks",
        legacy_name: "viewport_render_bookmarks",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "screenshot_read_chunk",
        legacy_name: "viewport_screenshot_read_chunk",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "render_turntable_gif",
        legacy_name: "viewport_render_turntable_gif",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "solo_group",
        legacy_name: "viewport_solo_group",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "set_section_plane",
        legacy_name: "viewport_set_section_plane",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "viewport",
        action: "render_queue",
        legacy_name: "viewport_render_queue",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 5. palette (5) — ToolMode::Scene
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "palette",
        action: "set_color",
        legacy_name: "palette_set_color",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "palette",
        action: "set_material",
        legacy_name: "palette_set_material",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "palette",
        action: "remap",
        legacy_name: "palette_remap",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "palette",
        action: "prune",
        legacy_name: "palette_prune",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "palette",
        action: "list_presets",
        legacy_name: "palette_list_presets",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 6. scene_node (19) — ToolMode::Scene
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "scene_node",
        action: "set_mode",
        legacy_name: "scene_set_mode",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "inspect",
        legacy_name: "scene_inspect",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "delete_node",
        legacy_name: "scene_delete_node",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "rename_node",
        legacy_name: "scene_rename_node",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "clear",
        legacy_name: "scene_clear",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "select_node",
        legacy_name: "scene_select_node",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "duplicate_node",
        legacy_name: "scene_duplicate_node",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "instance_node",
        legacy_name: "scene_instance_node",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_node_transform",
        legacy_name: "scene_set_node_transform",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_parent",
        legacy_name: "scene_set_parent",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_node_visibility",
        legacy_name: "scene_set_node_visibility",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_node_locked",
        legacy_name: "scene_set_node_locked",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_group_locked",
        legacy_name: "scene_set_group_locked",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_group_load_state",
        legacy_name: "scene_set_group_load_state",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_node_metadata",
        legacy_name: "scene_set_node_metadata",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_node_tint",
        legacy_name: "scene_set_node_tint",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_node_shading",
        legacy_name: "scene_set_node_shading",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "diff",
        legacy_name: "scene_diff",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "create_group",
        legacy_name: "scene_create_group",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "create_studio_group",
        legacy_name: "scene_create_studio_group",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "set_group_type_file",
        legacy_name: "scene_set_group_type_file",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_node",
        action: "add_reference_plane",
        legacy_name: "scene_add_reference_plane",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 7. scene_lighting (10) — ToolMode::Scene
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "scene_lighting",
        action: "set_lighting",
        legacy_name: "scene_set_lighting",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "add_light",
        legacy_name: "scene_add_light",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "update_light",
        legacy_name: "scene_update_light",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "list_lights",
        legacy_name: "scene_list_lights",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "add_decal",
        legacy_name: "scene_add_decal",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "set_environment",
        legacy_name: "scene_set_environment",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "set_lookdev",
        legacy_name: "scene_set_lookdev",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "set_post_process",
        legacy_name: "scene_set_post_process",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "set_sumie_settings",
        legacy_name: "scene_set_sumie_settings",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "scenario",
        legacy_name: "scene_scenario",
        inner_action_key: Some("scenario_action"),
    },
    GroupedActionEntry {
        group: "scene_lighting",
        action: "apply_three_point_lighting",
        legacy_name: "scene_apply_three_point_lighting",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 8. scene_spatial (18) — ToolMode::Scene
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "scene_spatial",
        action: "raycast",
        legacy_name: "scene_raycast",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "snap_to_surface",
        legacy_name: "scene_snap_to_surface",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "ground_node",
        legacy_name: "scene_ground_node",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "align_to_node",
        legacy_name: "scene_align_to_node",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "check_overlaps",
        legacy_name: "scene_check_overlaps",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "measure_distance",
        legacy_name: "scene_measure_distance",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "check_collision",
        legacy_name: "scene_check_collision",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "resolve_collision",
        legacy_name: "scene_resolve_collision",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "measure_angle",
        legacy_name: "scene_measure_angle",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "align_angle",
        legacy_name: "scene_align_angle",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "measure_corners",
        legacy_name: "scene_measure_corners",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "sweep_collision",
        legacy_name: "scene_sweep_collision",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "measure_geometry",
        legacy_name: "scene_measure_geometry",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "scatter",
        legacy_name: "scene_scatter",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "causal_trace",
        legacy_name: "scene_causal_trace",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "causal_impact",
        legacy_name: "scene_causal_impact",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "snap_modular_socket",
        legacy_name: "scene_snap_modular_socket",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_spatial",
        action: "evaluate_environment_dynamics",
        legacy_name: "scene_evaluate_environment_dynamics",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 9. tessel_change (3) — ToolMode::Scene
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "tessel_change",
        action: "apply",
        legacy_name: "tessel_change",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "tessel_change",
        action: "history",
        legacy_name: "tessel_change_history",
        inner_action_key: Some("history_action"),
    },
    GroupedActionEntry {
        group: "tessel_change",
        action: "batch",
        legacy_name: "scene_batch",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 10. pixel (24) — ToolMode::Pixel
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "pixel",
        action: "create_canvas",
        legacy_name: "pixel_create_canvas",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "resize_canvas",
        legacy_name: "pixel_resize_canvas",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "add_layer",
        legacy_name: "pixel_add_layer",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "draw",
        legacy_name: "pixel_draw",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "set_layer",
        legacy_name: "pixel_set_layer",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "delete_layer",
        legacy_name: "pixel_delete_layer",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "rename_layer",
        legacy_name: "pixel_rename_layer",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "reorder_layer",
        legacy_name: "pixel_reorder_layer",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "merge_layer_down",
        legacy_name: "pixel_merge_layer_down",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "set_onion_skin",
        legacy_name: "pixel_set_onion_skin",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "flood_fill",
        legacy_name: "pixel_flood_fill",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "draw_line",
        legacy_name: "pixel_draw_line",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "draw_rect",
        legacy_name: "pixel_draw_rect",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "draw_circle",
        legacy_name: "pixel_draw_circle",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "draw_ellipse",
        legacy_name: "pixel_draw_ellipse",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "convert_to_voxel",
        legacy_name: "pixel_convert_to_voxel",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "add_frame",
        legacy_name: "pixel_add_frame",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "set_active_frame",
        legacy_name: "pixel_set_active_frame",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "delete_frame",
        legacy_name: "pixel_delete_frame",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "duplicate_frame",
        legacy_name: "pixel_duplicate_frame",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "reorder_frame",
        legacy_name: "pixel_reorder_frame",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "set_fps",
        legacy_name: "pixel_set_fps",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "inspect",
        legacy_name: "pixel_inspect",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "pixel",
        action: "export_sprite_sheet",
        legacy_name: "pixel_export_sprite_sheet",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 11. voxel (25) — ToolMode::Voxel
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "voxel",
        action: "create_volume",
        legacy_name: "voxel_create_volume",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "set_voxels",
        legacy_name: "voxel_set_voxels",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "inspect",
        legacy_name: "voxel_inspect",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "read_voxels",
        legacy_name: "voxel_read_voxels",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "sample_slice",
        legacy_name: "voxel_sample_slice",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "import",
        legacy_name: "voxel_import",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "export",
        legacy_name: "voxel_export",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "fill_box",
        legacy_name: "voxel_fill_box",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "fill_ellipsoid",
        legacy_name: "voxel_fill_ellipsoid",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "fill_cylinder",
        legacy_name: "voxel_fill_cylinder",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "fill_cone",
        legacy_name: "voxel_fill_cone",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "crop",
        legacy_name: "voxel_crop",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "boolean",
        legacy_name: "voxel_boolean",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "draw_line",
        legacy_name: "voxel_draw_line",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "flood_fill",
        legacy_name: "voxel_flood_fill",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "replace_color",
        legacy_name: "voxel_replace_color",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "hollow",
        legacy_name: "voxel_hollow",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "mirror_volume",
        legacy_name: "voxel_mirror_volume",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "rotate_90",
        legacy_name: "voxel_rotate_90",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "split_by_rig",
        legacy_name: "voxel_split_by_rig",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "flipbook_add_frame",
        legacy_name: "voxel_flipbook_add_frame",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "flipbook_set_frame",
        legacy_name: "voxel_flipbook_set_frame",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "flipbook_set_fps",
        legacy_name: "voxel_flipbook_set_fps",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "convert_to_lowpoly",
        legacy_name: "voxel_convert_to_lowpoly",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "voxel",
        action: "convert_to_poly",
        legacy_name: "voxel_convert_to_poly",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 12. mesh_create (16) — ToolMode::Poly
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "mesh_create",
        action: "primitive",
        legacy_name: "mesh_create_primitive",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "terrain",
        legacy_name: "mesh_create_terrain",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "lathe",
        legacy_name: "mesh_create_lathe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "extruded_polygon",
        legacy_name: "mesh_create_extruded_polygon",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "loft",
        legacy_name: "mesh_create_loft",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "raw",
        legacy_name: "mesh_create_raw",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "curve_tube",
        legacy_name: "mesh_create_curve_tube",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "sweep",
        legacy_name: "mesh_create_sweep",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "ribbon",
        legacy_name: "mesh_create_ribbon",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "billboard",
        legacy_name: "mesh_create_billboard",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "surface_deform",
        legacy_name: "mesh_create_surface_deform",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "surface_relief",
        legacy_name: "mesh_create_surface_relief",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "blade",
        legacy_name: "mesh_create_blade",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "math_curve",
        legacy_name: "mesh_create_math_curve",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "blondel_stairs",
        legacy_name: "mesh_create_blondel_stairs",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_create",
        action: "import",
        legacy_name: "mesh_import",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 13. mesh_edit (43) — ToolMode::Poly
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "mesh_edit",
        action: "subdivide_face",
        legacy_name: "mesh_subdivide_face",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "extrude_face",
        legacy_name: "mesh_extrude_face",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "inset_face",
        legacy_name: "mesh_inset_face",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "list_vertices",
        legacy_name: "mesh_list_vertices",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "translate_face",
        legacy_name: "mesh_translate_face",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "move_vertices",
        legacy_name: "mesh_move_vertices",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "set_vertex",
        legacy_name: "mesh_set_vertex",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "set_vertices",
        legacy_name: "mesh_set_vertices",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "join",
        legacy_name: "mesh_join",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "mirror",
        legacy_name: "mesh_mirror",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "taper",
        legacy_name: "mesh_taper",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "bend",
        legacy_name: "mesh_bend",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "set_origin",
        legacy_name: "mesh_set_origin",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "apply_transform",
        legacy_name: "mesh_apply_transform",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "weld_vertices",
        legacy_name: "mesh_weld_vertices",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "flip_normals",
        legacy_name: "mesh_flip_normals",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "recalculate_normals",
        legacy_name: "mesh_recalculate_normals",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "set_vertex_weights",
        legacy_name: "mesh_set_vertex_weights",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "clear_vertex_weights",
        legacy_name: "mesh_clear_vertex_weights",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "morph_delta",
        legacy_name: "mesh_morph_delta",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "morph_clear",
        legacy_name: "mesh_morph_clear",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "morph_set_deltas",
        legacy_name: "mesh_morph_set_deltas",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "morph_set_weight",
        legacy_name: "mesh_morph_set_weight",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "bevel",
        legacy_name: "mesh_bevel",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "smooth_subdivide",
        legacy_name: "mesh_smooth_subdivide",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "decimate",
        legacy_name: "mesh_decimate",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "convert_poly_tier",
        legacy_name: "mesh_convert_poly_tier",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "proxy_cage_deform",
        legacy_name: "mesh_proxy_cage_deform",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "cleanup",
        legacy_name: "mesh_cleanup",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "add_modifier",
        legacy_name: "mesh_add_modifier",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "list_modifiers",
        legacy_name: "mesh_list_modifiers",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "remove_modifier",
        legacy_name: "mesh_remove_modifier",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "apply_modifiers",
        legacy_name: "mesh_apply_modifiers",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "sculpt_stroke",
        legacy_name: "mesh_sculpt_stroke",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "array_linear",
        legacy_name: "mesh_array_linear",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "array_radial",
        legacy_name: "mesh_array_radial",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "loop_cut",
        legacy_name: "mesh_loop_cut",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "displace_noise",
        legacy_name: "mesh_displace_noise",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "boolean",
        legacy_name: "mesh_boolean",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "bridge",
        legacy_name: "mesh_bridge",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "sdf_cutout",
        legacy_name: "mesh_sdf_cutout",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "engrave_knife_cut",
        legacy_name: "mesh_engrave_knife_cut",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "deform_nonlinear",
        legacy_name: "mesh_deform_nonlinear",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "solidify_shell",
        legacy_name: "mesh_solidify_shell",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "apply_foliage_sway",
        legacy_name: "mesh_apply_foliage_sway",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_edit",
        action: "fracture_voronoi",
        legacy_name: "mesh_fracture_voronoi",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 14. mesh_material (32) — ToolMode::Poly
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "mesh_material",
        action: "fill_texture",
        legacy_name: "mesh_fill_texture",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "fill_smart_material",
        legacy_name: "mesh_fill_smart_material",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "fill_pattern",
        legacy_name: "mesh_fill_pattern",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "load_texture",
        legacy_name: "mesh_load_texture",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "load_normal_map",
        legacy_name: "mesh_load_normal_map",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "clear_texture",
        legacy_name: "mesh_clear_texture",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "bake_maps",
        legacy_name: "mesh_bake_maps",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "bake_vat",
        legacy_name: "mesh_bake_vat",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "layer_add",
        legacy_name: "mesh_layer_add",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "layer_set",
        legacy_name: "mesh_layer_set",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "layer_delete",
        legacy_name: "mesh_layer_delete",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "layer_list",
        legacy_name: "mesh_layer_list",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "paint_spot",
        legacy_name: "mesh_paint_spot",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "paint_line",
        legacy_name: "mesh_paint_line",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "paint_rect",
        legacy_name: "mesh_paint_rect",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "paint_gradient",
        legacy_name: "mesh_paint_gradient",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "project_uvs",
        legacy_name: "mesh_project_uvs",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_face_uvs",
        legacy_name: "mesh_set_face_uvs",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_uv_seams",
        legacy_name: "mesh_set_uv_seams",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "unwrap_auto",
        legacy_name: "mesh_unwrap_auto",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "normalize_texel_density",
        legacy_name: "mesh_normalize_texel_density",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "analyze_curvature_uv",
        legacy_name: "mesh_analyze_curvature_uv",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_face_material",
        legacy_name: "mesh_set_face_material",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_material",
        legacy_name: "mesh_set_material",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_shading",
        legacy_name: "mesh_set_shading",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_npr_slot",
        legacy_name: "mesh_set_npr_slot",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_vertex_colors",
        legacy_name: "mesh_set_vertex_colors",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_crease_edges",
        legacy_name: "mesh_set_crease_edges",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "set_proxy_normals",
        legacy_name: "mesh_set_proxy_normals",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "inspect",
        legacy_name: "mesh_inspect",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "validate_topology",
        legacy_name: "mesh_validate_topology",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "mesh_material",
        action: "preflight",
        legacy_name: "mesh_preflight",
        inner_action_key: None,
    },
    // -------------------------------------------------------------------------
    // 15. character_rig (23) — ToolMode::Character
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "character_rig",
        action: "apply_biped_rig",
        legacy_name: "character_apply_biped_rig",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "add_bone",
        legacy_name: "character_add_bone",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "remove_bone",
        legacy_name: "character_remove_bone",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "rename_bone",
        legacy_name: "character_rename_bone",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "reparent_bone",
        legacy_name: "character_reparent_bone",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "list_bones",
        legacy_name: "character_list_bones",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "set_bone_rest_position",
        legacy_name: "character_set_bone_rest_position",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "set_bone_scale",
        legacy_name: "character_set_bone_scale",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "set_bone_properties",
        legacy_name: "character_set_bone_properties",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "create_bone_grid",
        legacy_name: "character_create_bone_grid",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "bind_node",
        legacy_name: "character_bind_node",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "set_node_bone_mask",
        legacy_name: "character_set_node_bone_mask",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "set_node_skinned",
        legacy_name: "character_set_node_skinned",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "inspect_weights",
        legacy_name: "character_inspect_weights",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "set_constraint",
        legacy_name: "character_set_constraint",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "set_socket",
        legacy_name: "character_set_socket",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "apply_anatomical_limits",
        legacy_name: "character_apply_anatomical_limits",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "evaluate_balance",
        legacy_name: "character_evaluate_balance",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "bake_cloth_wind",
        legacy_name: "character_bake_cloth_wind",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "bake_spring_bones",
        legacy_name: "character_bake_spring_bones",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "simulate_rope_whip",
        legacy_name: "mesh_simulate_rope_whip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "export_rig",
        legacy_name: "character_export_rig",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "import_rig",
        legacy_name: "character_import_rig",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_rig",
        action: "scope_rig",
        legacy_name: "character_scope_rig",
        inner_action_key: Some("rig_action"),
    },
    // -------------------------------------------------------------------------
    // 16. scene_anim (16) — ToolMode::Scene (`CH-01`)
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "scene_anim",
        action: "create_clip",
        legacy_name: "scene_create_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "update_clip",
        legacy_name: "scene_update_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "remove_clip",
        legacy_name: "scene_remove_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "inspect_clip",
        legacy_name: "scene_inspect_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "set_active_clip",
        legacy_name: "scene_set_active_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "set_playback_time",
        legacy_name: "scene_set_playback_time",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "set_node_keyframe",
        legacy_name: "scene_set_node_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "remove_node_keyframe",
        legacy_name: "scene_remove_node_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "set_visibility_keyframe",
        legacy_name: "scene_set_visibility_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "remove_visibility_keyframe",
        legacy_name: "scene_remove_visibility_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "set_morph_weight",
        legacy_name: "scene_set_morph_weight",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "remove_morph_weight",
        legacy_name: "scene_remove_morph_weight",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "set_camera_keyframe",
        legacy_name: "scene_set_camera_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "remove_camera_keyframe",
        legacy_name: "scene_remove_camera_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "add_event",
        legacy_name: "scene_add_event",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "remove_event",
        legacy_name: "scene_remove_event",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "scene_anim",
        action: "sequencer",
        legacy_name: "scene_sequencer",
        inner_action_key: Some("sequencer_action"),
    },
    // -------------------------------------------------------------------------
    // 17. character_anim (33) — ToolMode::Character
    // -------------------------------------------------------------------------
    GroupedActionEntry {
        group: "character_anim",
        action: "create_clip",
        legacy_name: "character_create_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "update_clip",
        legacy_name: "character_update_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "remove_clip",
        legacy_name: "character_remove_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "inspect_clip",
        legacy_name: "character_inspect_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_active_clip",
        legacy_name: "character_set_active_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_clip_layer",
        legacy_name: "character_set_clip_layer",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "bake_clip_layers",
        legacy_name: "character_bake_clip_layers",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_clip_stepped_fps",
        legacy_name: "character_set_clip_stepped_fps",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "clamp_clip_to_floor",
        legacy_name: "character_clamp_clip_to_floor",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "generate_gait_clip",
        legacy_name: "character_generate_gait_clip",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "generate_action_clip",
        legacy_name: "character_generate_action_clip",
        inner_action_key: Some("clip_action"),
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_keyframe",
        legacy_name: "character_set_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "remove_keyframe",
        legacy_name: "character_remove_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_parent_switch_keyframe",
        legacy_name: "character_set_parent_switch_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "remove_parent_switch_keyframe",
        legacy_name: "character_remove_parent_switch_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_visibility_keyframe",
        legacy_name: "character_set_visibility_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "remove_visibility_keyframe",
        legacy_name: "character_remove_visibility_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_morph_weight",
        legacy_name: "character_set_morph_weight",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "remove_morph_weight",
        legacy_name: "character_remove_morph_weight",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "add_event",
        legacy_name: "character_add_event",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "remove_event",
        legacy_name: "character_remove_event",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_bone_pose",
        legacy_name: "character_set_bone_pose",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "reset_pose",
        legacy_name: "character_reset_pose",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "sample_pose",
        legacy_name: "character_sample_pose",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "get_live_pose",
        legacy_name: "character_get_live_pose",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "pose_preset",
        legacy_name: "character_pose_preset",
        inner_action_key: Some("preset_action"),
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "stick_gizmo_pose",
        legacy_name: "character_stick_gizmo_pose",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "snapshot_pose_to_keyframe",
        legacy_name: "character_snapshot_pose_to_keyframe",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "solve_ik",
        legacy_name: "character_solve_ik",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "solve_chain_ik",
        legacy_name: "character_solve_chain_ik",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "clamp_to_floor",
        legacy_name: "character_clamp_to_floor",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "apply_foot_roll",
        legacy_name: "character_apply_foot_roll",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "retarget_mixamo",
        legacy_name: "character_retarget_mixamo",
        inner_action_key: None,
    },
    GroupedActionEntry {
        group: "character_anim",
        action: "set_playback_time",
        legacy_name: "character_set_playback_time",
        inner_action_key: None,
    },
];

/// Returns `true` when `name` is one of the 17 public grouped domain tool names.
pub fn is_grouped_tool_name(name: &str) -> bool {
    GROUPED_TOOL_NAMES.contains(&name)
}

/// Returns all valid `action` names for a grouped domain tool.
pub fn actions_for_group(group: &str) -> Vec<&'static str> {
    GROUPED_TOOL_DISPATCH
        .iter()
        .filter(|e| e.group == group)
        .map(|e| e.action)
        .collect()
}

/// Maps a legacy tool name back to its canonical `(group, action)` pair, if any.
pub fn legacy_to_grouped(legacy_name: &str) -> Option<(&'static str, &'static str)> {
    GROUPED_TOOL_DISPATCH
        .iter()
        .find(|e| e.legacy_name == legacy_name)
        .map(|e| (e.group, e.action))
}

/// Extracts the effective grouped `"action"` string, checking top-level `"action"` first and
/// falling back to flattened `args`/`args_json` when top-level `"action"` is absent or null.
pub(crate) fn extract_grouped_action(args: &Value) -> Option<String> {
    if let Some(top) = args.get("action").filter(|v| !v.is_null()) {
        return top
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
    let obj = args.as_object()?;
    if !obj.contains_key("args") && !obj.contains_key("args_json") {
        return None;
    }
    let flat = flatten_grouped_args(obj).ok()?;
    flat.get("action")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Returns `true` when `(name, args)` is an on-demand schema introspection call
/// `<group>(action="describe", ...)` (`GS3`).
pub fn is_describe_action_call(name: &str, args: &Value) -> bool {
    is_grouped_tool_name(name) && extract_grouped_action(args).as_deref() == Some("describe")
}

/// Flattens optional `args` (JSON object) and `args_json` (stringified JSON object for strict
/// providers such as Gemini) into the top-level argument map without overwriting explicit
/// Merges nested `args` (object) and `args_json` (JSON-encoded object string) into the top-level
/// argument map so Gemini/OpenAI/Anthropic/MCP clients can pass action parameters either flat or
/// nested (`GS3`, `GS4`). Explicit non-null top-level keys always win over `args` / `args_json`,
/// while non-null values from `args` / `args_json` overwrite `Value::Null` placeholders (`MG-03`).
fn merge_fallback_arg(merged: &mut Map<String, Value>, key: String, val: Value) {
    if !val.is_null() {
        match merged.get(&key) {
            None | Some(Value::Null) => {
                merged.insert(key, val);
            }
            Some(_) => {}
        }
    } else {
        merged.entry(key).or_insert(val);
    }
}

pub(crate) fn flatten_grouped_args(
    obj: &Map<String, Value>,
) -> Result<Map<String, Value>, AiError> {
    let mut merged = obj.clone();

    if let Some(raw_args) = merged.remove("args") {
        match raw_args {
            Value::Null => {}
            Value::Object(inner) => {
                for (k, v) in inner {
                    merge_fallback_arg(&mut merged, k, v);
                }
            }
            _ => {
                return Err(AiError::InvalidArguments(
                    "'args' must be a JSON object".into(),
                ));
            }
        }
    }

    const MAX_ARGS_JSON_BYTES: usize = 2 * 1024 * 1024;
    if let Some(raw_args_json) = merged.remove("args_json") {
        match raw_args_json {
            Value::Null => {}
            Value::String(s) => {
                let trimmed = s.trim();
                if trimmed.len() > MAX_ARGS_JSON_BYTES {
                    return Err(AiError::InvalidArguments(format!(
                        "'args_json' exceeds maximum size of {MAX_ARGS_JSON_BYTES} bytes"
                    )));
                }
                if !trimmed.is_empty() {
                    let parsed: Value = serde_json::from_str(trimmed).map_err(|e| {
                        AiError::InvalidArguments(format!("'args_json' is not valid JSON: {e}"))
                    })?;
                    let Some(inner) = parsed.as_object() else {
                        return Err(AiError::InvalidArguments(
                            "'args_json' must decode to a JSON object".into(),
                        ));
                    };
                    for (k, v) in inner {
                        merge_fallback_arg(&mut merged, k.clone(), v.clone());
                    }
                }
            }
            _ => {
                return Err(AiError::InvalidArguments(
                    "'args_json' must be a JSON-encoded object string".into(),
                ));
            }
        }
    }

    Ok(merged)
}

/// Resolves a grouped domain tool invocation `(name, { "action": "...", ...params })` into its
/// underlying `(legacy_tool_name, normalized_params)` pair.
///
/// Returns:
/// - `Ok(None)` when `name` is not a grouped domain tool (e.g. a legacy alias).
/// - `Ok(Some((legacy_name, patched_args)))` when resolved successfully.
/// - `Err(AiError::InvalidArguments(_))` when `action` is missing, non-string, or unknown.
pub fn resolve_grouped_tool_call(
    name: &str,
    args: &Value,
) -> Result<Option<(&'static str, Value)>, AiError> {
    if !is_grouped_tool_name(name) {
        return Ok(None);
    }

    let obj: &Map<String, Value> = match args {
        Value::Object(m) => m,
        Value::Null => {
            static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
            EMPTY.get_or_init(Map::new)
        }
        _ => {
            return Err(AiError::InvalidArguments(format!(
                "arguments for tool '{name}' must be a JSON object"
            )));
        }
    };

    let flattened = flatten_grouped_args(obj)?;

    // Backward-compatibility fast path for `tessel_change`: when `action` is omitted or null
    // (the legacy flat `tessel_change` call shape with `targets`), resolve directly to `"tessel_change"`.
    if name == "tessel_change" {
        match flattened.get("action") {
            None | Some(Value::Null) => {
                return Ok(Some(("tessel_change", Value::Object(flattened))));
            }
            _ => {}
        }
    }

    let valid_actions_list = || {
        let mut acts = actions_for_group(name);
        acts.push("describe");
        acts.join(", ")
    };

    let action = match flattened.get("action") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.trim(),
        _ => {
            return Err(AiError::InvalidArguments(format!(
                "missing or invalid 'action' for tool '{name}'; valid actions: [{}]",
                valid_actions_list()
            )));
        }
    };

    if action == "describe" {
        return Err(AiError::InvalidArguments(format!(
            "action 'describe' on tool '{name}' is a top-level read-only schema introspection call and cannot be nested inside 'scene_batch' or 'tessel_change'; invoke '{name}' with action='describe' directly at top level or read 'tessel://tools/{name}/<action>'"
        )));
    }

    // Backward-compatible hidden aliases for domain-rehomed actions (`PL-06`, `CH-01`, `#17`).
    let entry_opt = GROUPED_TOOL_DISPATCH
        .iter()
        .find(|e| e.group == name && e.action == action)
        .or_else(|| match (name, action) {
            ("voxel", "sdf_cutout") | ("mesh_create", "sdf_cutout") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "mesh_sdf_cutout"),
            ("mesh_create", "simulate_rope_whip") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "mesh_simulate_rope_whip"),
            ("character_anim", "scene_create_clip") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "scene_create_clip"),
            ("character_anim", "set_node_keyframe") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "scene_set_node_keyframe"),
            ("character_anim", "remove_node_keyframe") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "scene_remove_node_keyframe"),
            _ => None,
        });
    let Some(entry) = entry_opt else {
        return Err(AiError::InvalidArguments(format!(
            "unknown action '{action}' for tool '{name}'; valid actions: [{}]",
            valid_actions_list()
        )));
    };

    let mut patched = flattened;
    patched.remove("action");
    if let Some(inner_key) = entry.inner_action_key {
        let forwarded = patched
            .remove(inner_key)
            .filter(|v| !v.is_null())
            .or_else(|| patched.remove("sub_action").filter(|v| !v.is_null()));
        if let Some(val) = forwarded {
            patched.insert("action".to_string(), val);
        }
    }

    for alias in GROUPED_PARAM_ALIASES {
        if alias.legacy_name == entry.legacy_name {
            let has_canonical = patched.get(alias.legacy_key).is_some_and(|v| !v.is_null());
            if !has_canonical {
                if let Some(val) = patched.remove(alias.grouped_key).filter(|v| !v.is_null()) {
                    patched.insert(alias.legacy_key.to_string(), val);
                }
            }
        }
    }

    Ok(Some((entry.legacy_name, Value::Object(patched))))
}

/// Normalizes grouped `inner_action_key` aliases (`checkpoint_action`, `preset_action`,
/// `history_action`, `clip_action`, `sub_action`) and [`GROUPED_PARAM_ALIASES`] when a legacy tool
/// name is invoked directly or inside `tessel_change(action="batch" | "apply")` (`#18`).
///
/// Returns `Some(patched_args)` only when at least one key was rewritten.
pub fn normalize_legacy_tool_args(legacy_name: &str, args: &Value) -> Option<Value> {
    let obj = args.as_object()?;
    let mut patched: Option<Map<String, Value>> = None;

    if let Some(entry) = GROUPED_TOOL_DISPATCH
        .iter()
        .find(|e| e.legacy_name == legacy_name && e.inner_action_key.is_some())
    {
        let inner_key = entry.inner_action_key?;
        let has_action = obj.get("action").is_some_and(|v| !v.is_null());
        if !has_action {
            let has_inner = obj.get(inner_key).is_some_and(|v| !v.is_null());
            let has_sub = obj.get("sub_action").is_some_and(|v| !v.is_null());
            if has_inner || has_sub {
                let map = patched.get_or_insert_with(|| obj.clone());
                let forwarded = map
                    .remove(inner_key)
                    .filter(|v| !v.is_null())
                    .or_else(|| map.remove("sub_action").filter(|v| !v.is_null()));
                if let Some(val) = forwarded {
                    map.insert("action".to_string(), val);
                }
            }
        }
    }

    for alias in GROUPED_PARAM_ALIASES {
        if alias.legacy_name == legacy_name {
            let has_canonical = obj.get(alias.legacy_key).is_some_and(|v| !v.is_null());
            let has_grouped = obj.get(alias.grouped_key).is_some_and(|v| !v.is_null());
            if !has_canonical && has_grouped {
                let map = patched.get_or_insert_with(|| obj.clone());
                if let Some(val) = map.remove(alias.grouped_key).filter(|v| !v.is_null()) {
                    map.insert(alias.legacy_key.to_string(), val);
                }
            }
        }
    }

    patched.map(Value::Object)
}

/// Internal `params` key populated by [`normalize_mcp_tools_call_request`] so downstream MCP
/// mode checks (`MG-02`) and `GS4` self-healing validation hints (`MG-01`) retain the original
/// grouped `(group, action)` identity across both stdio and HTTP transports.
const NORMALIZED_GROUPED_CTX_KEY: &str = "_tessel_grouped";

/// Looks up the canonical `&'static str` grouped tool name for `name`, if it is a grouped tool.
pub(crate) fn grouped_tool_static_name(name: &str) -> Option<&'static str> {
    GROUPED_TOOL_NAMES.iter().copied().find(|&g| g == name)
}

fn find_grouped_dispatch_legacy_name(group: &str, action: &str) -> Option<&'static str> {
    if group == "tessel_change" && action == "apply" {
        return Some("tessel_change");
    }
    GROUPED_TOOL_DISPATCH
        .iter()
        .find(|e| e.group == group && e.action == action)
        .or_else(|| match (group, action) {
            ("voxel", "sdf_cutout") | ("mesh_create", "sdf_cutout") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "mesh_sdf_cutout"),
            ("mesh_create", "simulate_rope_whip") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "mesh_simulate_rope_whip"),
            ("character_anim", "scene_create_clip") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "scene_create_clip"),
            ("character_anim", "set_node_keyframe") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "scene_set_node_keyframe"),
            ("character_anim", "remove_node_keyframe") => GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == "scene_remove_node_keyframe"),
            _ => None,
        })
        .map(|e| e.legacy_name)
}

/// Extracts and verifies the preserved `(group_name, action_name)` context attached by
/// [`normalize_mcp_tools_call_request`]. Verifies that `(group, action)` actually maps to
/// `legacy_name` so spoofed metadata cannot bypass `ToolMode` checks (`MG-01`, `MG-02`).
pub(crate) fn extract_normalized_grouped_ctx(
    params: &Value,
    legacy_name: &str,
) -> Option<(&'static str, String)> {
    let ctx = params.get(NORMALIZED_GROUPED_CTX_KEY)?.as_object()?;
    let raw_group = ctx.get("group")?.as_str()?;
    let group = grouped_tool_static_name(raw_group)?;
    let action = ctx.get("action")?.as_str()?.trim();
    if action.is_empty() {
        return None;
    }
    if find_grouped_dispatch_legacy_name(group, action) != Some(legacy_name) {
        return None;
    }
    Some((group, action.to_string()))
}

/// Rewrites an incoming JSON-RPC `tools/call` request whose `params.name` is a grouped domain tool
/// into its resolved legacy `(name, arguments)` form so transport-level routers (HTTP timeouts,
/// live GUI camera/viewport bridge, and headless GPU screenshot dispatch) automatically support
/// both grouped and legacy tool calls through one path while preserving original grouped context
/// in `params._tessel_grouped` (`MG-01`, `MG-02`).
///
/// Returns `None` when the request is not a resolvable grouped `tools/call` (leaving invalid
/// actions to be surfaced as structured tool errors by the normal MCP dispatch path).
pub(crate) fn normalize_mcp_tools_call_request(request: &Value) -> Option<Value> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let params = request.get("params")?.as_object()?;
    let name = params.get("name")?.as_str()?;
    if !is_grouped_tool_name(name) {
        return None;
    }
    let raw_args = params.get("arguments").unwrap_or(&Value::Null);
    if is_describe_action_call(name, raw_args) {
        return None;
    }
    let grouped_action = extract_grouped_action(raw_args)
        .or_else(|| (name == "tessel_change").then(|| "apply".to_string()));
    let (legacy_name, legacy_args) = resolve_grouped_tool_call(name, raw_args).ok()??;

    let mut cloned = request.clone();
    if let Some(p) = cloned.get_mut("params").and_then(Value::as_object_mut) {
        p.insert("name".to_string(), Value::String(legacy_name.to_string()));
        p.insert("arguments".to_string(), legacy_args);
        if let Some(action) = grouped_action {
            p.insert(
                NORMALIZED_GROUPED_CTX_KEY.to_string(),
                serde_json::json!({ "group": name, "action": action }),
            );
        }
    }
    Some(cloned)
}
