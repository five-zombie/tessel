use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;
use tessel_core::{
    CoreError, GroupPath, GroupTypeFile, NodeId, NodeKind, RenderRefEntry, SceneState,
};

use super::helpers::resolve_optional_single_node_id;
use crate::error::AiError;

/// Returns `true` when `name` (with `args`) is a read-only inspection, navigation, export, or
/// View Renderer control tool permitted while strict read-only `View Renderer` mode is active (`MF6`, `§5.1`).
pub(super) fn is_allowed_in_view_renderer(name: &str, args: &Value) -> bool {
    if crate::translator::dispatch::is_describe_action_call(name, args) {
        return true;
    }
    match name {
        // Explicit View Renderer state/helper toggle (allows exiting read-only lock or switching helper).
        "viewport_set_view_renderer"
        // Read-only walkthrough physics capsule control & telemetry (Issue #34, WT2).
        | "viewport_get_walkthrough_state"
        | "viewport_walkthrough_teleport"
        | "viewport_walkthrough_move"
        | "viewport_walkthrough_follow_path"
        // Read-only scene, geometry, voxel, pixel, and character inspection tools.
        | "scene_inspect"
        | "scene_inspect_clip"
        | "scene_list_nodes"
        | "scene_list_lights"
        | "scene_raycast"
        | "scene_check_overlaps"
        | "scene_measure_distance"
        | "scene_check_collision"
        | "scene_measure_angle"
        | "scene_measure_corners"
        | "scene_sweep_collision"
        | "scene_measure_geometry"
        | "scene_diff"
        | "scene_causal_trace"
        | "scene_causal_impact"
        | "scene_evaluate_environment_dynamics"
        | "palette_list_presets"
        | "pixel_inspect"
        | "pixel_export_sprite_sheet"
        | "voxel_inspect"
        | "voxel_read_voxels"
        | "voxel_sample_slice"
        | "voxel_export"
        | "mesh_inspect"
        | "mesh_list_vertices"
        | "mesh_layer_list"
        | "mesh_list_modifiers"
        | "mesh_validate_topology"
        | "mesh_preflight"
        | "mesh_analyze_curvature_uv"
        | "character_list_bones"
        | "character_inspect_weights"
        | "character_inspect_clip"
        | "character_sample_pose"
        | "character_get_live_pose"
        | "character_export_rig"
        | "character_evaluate_balance"
        // Camera walkthrough & read-only viewport capture tools.
        | "camera_get"
        | "camera_set_pose"
        | "camera_list_bookmarks"
        | "camera_apply_bookmark"
        | "camera_focus"
        | "camera_look_at"
        | "camera_zoom"
        | "camera_orbit"
        | "camera_pan"
        | "camera_reset"
        | "camera_preset"
        | "camera_snap"
        | "viewport_set_preview"
        | "viewport_screenshot"
        | "viewport_screenshot_grid"
        | "viewport_render_bookmarks"
        | "viewport_screenshot_read_chunk"
        | "viewport_render_turntable_gif"
        | "viewport_solo_group"
        | "viewport_set_section_plane"
        | "viewport_render_queue"
        // Non-mutating project/workspace read or export tools.
        | "project_describe_tiers"
        | "project_save"
        | "project_export"
        | "project_prefab_save"
        | "project_prefab_list"
        | "workspace_verify"
        | "workspace_list_files"
        // Composite batch tools enforce the lock per inner call/target.
        | "scene_batch"
        | "tessel_change" => true,
        "project_checkpoint" => {
            args.get("action").and_then(Value::as_str) == Some("list")
        }
        "tessel_change_history" => {
            matches!(
                args.get("action").and_then(Value::as_str),
                None | Some("inspect")
            )
        }
        "project_convert_legacy" => {
            !args
                .get("open_after")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        }
        "project_studio_doctor" => !args
            .get("repair")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        "scene_scenario" => matches!(
            args.get("action")
                .or_else(|| args.get("scenario_action"))
                .and_then(Value::as_str),
            None | Some("list") | Some("apply") | Some("reset")
        ),
        "character_scope_rig" => matches!(
            args.get("action")
                .or_else(|| args.get("rig_action"))
                .and_then(Value::as_str),
            Some("list")
        ),
        "scene_sequencer" => matches!(
            args.get("action")
                .or_else(|| args.get("sequencer_action"))
                .and_then(Value::as_str),
            None | Some("inspect")
        ),
        _ => false,
    }
}

/// Centralized View Renderer read-only lock enforcement across all MCP tools (`MF6`, `§5.1`).
pub(super) fn enforce_view_renderer_guard(
    name: &str,
    args: &Value,
    scene: &SceneState,
) -> Result<(), AiError> {
    if !scene.view_renderer.active {
        return Ok(());
    }
    if !crate::tools::is_known_tool_name(name) {
        return Ok(());
    }
    if is_allowed_in_view_renderer(name, args) {
        return Ok(());
    }
    Err(AiError::Core(CoreError::ViewRendererReadOnly))
}

/// Centralized locked node/group pre-guard (`TS1`), failing fast before expensive tool
/// computation when any targeted node, ancestor, or owning studio group is locked.
pub(super) fn enforce_locked_guard(
    name: &str,
    args: &Value,
    scene: &SceneState,
    explicit_group_path: Option<&GroupPath>,
) -> Result<(), AiError> {
    if !scene.has_any_locked_node_or_group() {
        return Ok(());
    }
    if is_allowed_in_view_renderer(name, args)
        || matches!(
            name,
            "scene_set_node_locked"
                | "scene_set_group_locked"
                | "scene_set_group_load_state"
                | "scene_select_node"
                | "project_new"
                | "project_open"
                | "project_restore"
                | "project_convert_legacy"
                | "project_studio_doctor"
                | "scene_scenario"
                | "history_undo"
                | "history_redo"
                | "tessel_change_history"
                | "tessel_change"
                | "scene_batch"
        )
    {
        return Ok(());
    }
    if name == "scene_clear" {
        return Err(AiError::Core(CoreError::LockedNodeOrGroup(
            "cannot clear scene while locked nodes or studio groups exist".into(),
        )));
    }
    if let Some(gp) = explicit_group_path {
        if scene.is_group_effectively_locked(gp) {
            return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                "studio group '{}' is locked",
                gp.as_str()
            ))));
        }
    }
    for key in ["group_path", "parent_group_path", "target_group_path"] {
        if let Some(raw) = args.get(key).and_then(Value::as_str) {
            if let Ok(gp) = GroupPath::new(raw.trim()) {
                if scene.is_group_effectively_locked(&gp) {
                    return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                        "studio group '{}' is locked",
                        gp.as_str()
                    ))));
                }
            }
        }
    }
    if name == "scene_resolve_collision" {
        if args.get("dry_run").and_then(Value::as_bool) == Some(true) {
            return Ok(());
        }
        let move_target = args
            .get("move_target")
            .and_then(Value::as_str)
            .unwrap_or("source")
            .trim()
            .to_ascii_lowercase();
        if matches!(move_target.as_str(), "source" | "split") {
            let locked_src = resolve_optional_single_node_id(args, "node_id", "node_name", scene)
                .ok()
                .flatten()
                .or(scene.selected_node)
                .filter(|&nid| scene.is_node_effectively_locked(nid));
            if let Some(nid) = locked_src {
                return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                    "node {} is locked",
                    nid.0
                ))));
            }
        }
        if matches!(move_target.as_str(), "target" | "split") {
            let locked_tgt =
                resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)
                    .ok()
                    .flatten()
                    .filter(|&tid| scene.is_node_effectively_locked(tid));
            if let Some(tid) = locked_tgt {
                return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                    "target node {} is locked",
                    tid.0
                ))));
            }
        }
        return Ok(());
    }
    if name == "scene_align_angle" && args.get("dry_run").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    if let Some(nid) = resolve_target_node_for_guard(args, scene) {
        if scene.is_node_effectively_locked(nid) {
            return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                "node {} is locked",
                nid.0
            ))));
        }
    }
    if let Ok(Some(pid)) =
        resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)
    {
        if scene.is_node_effectively_locked(pid) {
            return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                "parent node {} is locked",
                pid.0
            ))));
        }
    }
    if matches!(
        name,
        "scene_delete_node"
            | "scene_set_node_transform"
            | "set_node_transform"
            | "scene_set_parent"
            | "scene_set_node_visibility"
    ) {
        if let Ok(ids) = super::helpers::resolve_multi_node_ids(args, scene, false) {
            for nid in ids {
                if scene.is_node_effectively_locked(nid) {
                    return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                        "node {} is locked",
                        nid.0
                    ))));
                }
            }
        }
    }
    // Check default target ChildGroup for creation tools in `.tesselstudio`.
    let target_node = resolve_target_node_for_guard(args, scene);
    if matches!(
        classify_tool_type_requirement(name, target_node.is_some()),
        ToolTypeRequirement::CreateKind(_)
    ) && explicit_group_path.is_none()
        && scene.is_studio_workspace()
    {
        if let Some(sel_gp) = scene
            .selected_node
            .and_then(|nid| tessel_core::resolve_studio_child_group_for_node(scene, nid))
        {
            if scene.is_group_effectively_locked(&sel_gp) {
                return Err(AiError::Core(CoreError::LockedNodeOrGroup(format!(
                    "target studio Child Group '{}' is locked",
                    sel_gp.as_str()
                ))));
            }
        }
    }
    Ok(())
}

/// Post-execution studio invariant verifier (`TS1`) run inside the centralized mutation gate
/// before committing any transaction.
pub(super) fn post_validate_studio_invariants(scene: &SceneState) -> Result<(), AiError> {
    if !scene.studio_workspace {
        return Ok(());
    }
    tessel_core::validate_studio_hierarchy(scene)?;
    tessel_core::validate_studio_unique_sibling_names(scene)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolTypeRequirement {
    None,
    CreateKind(NodeKind),
    MutateKind(NodeKind),
    CrossMediumConvert(NodeKind),
    Reparent,
    Duplicate,
}

fn classify_tool_type_requirement(name: &str, has_target_node: bool) -> ToolTypeRequirement {
    match name {
        "pixel_create_canvas" => ToolTypeRequirement::CreateKind(NodeKind::PixelCanvas),
        "voxel_create_volume" | "voxel_import" => {
            ToolTypeRequirement::CreateKind(NodeKind::VoxelVolume)
        }
        "pixel_convert_to_voxel" => ToolTypeRequirement::CrossMediumConvert(NodeKind::VoxelVolume),
        "voxel_convert_to_lowpoly" | "voxel_convert_to_poly" => {
            ToolTypeRequirement::CrossMediumConvert(NodeKind::PolyMesh)
        }
        "scene_create_group" => ToolTypeRequirement::CreateKind(NodeKind::Group),
        "scene_add_light" | "scene_apply_three_point_lighting" => {
            ToolTypeRequirement::CreateKind(NodeKind::Light)
        }
        "scene_add_decal" => ToolTypeRequirement::CreateKind(NodeKind::Decal),
        "scene_set_parent" => ToolTypeRequirement::Reparent,
        "scene_duplicate_node" | "scene_instance_node" | "scene_scatter" => {
            ToolTypeRequirement::Duplicate
        }
        "mesh_sdf_cutout" | "mesh_engrave_knife_cut" => {
            if has_target_node {
                ToolTypeRequirement::MutateKind(NodeKind::PolyMesh)
            } else {
                ToolTypeRequirement::CreateKind(NodeKind::PolyMesh)
            }
        }
        n if n.starts_with("mesh_create_")
            || n == "mesh_import"
            || n == "mesh_simulate_rope_whip" =>
        {
            ToolTypeRequirement::CreateKind(NodeKind::PolyMesh)
        }
        n if n.starts_with("pixel_")
            && !matches!(n, "pixel_inspect" | "pixel_export_sprite_sheet") =>
        {
            ToolTypeRequirement::MutateKind(NodeKind::PixelCanvas)
        }
        n if n.starts_with("voxel_")
            && !matches!(
                n,
                "voxel_inspect" | "voxel_read_voxels" | "voxel_sample_slice" | "voxel_export"
            ) =>
        {
            ToolTypeRequirement::MutateKind(NodeKind::VoxelVolume)
        }
        n if n.starts_with("mesh_")
            && !matches!(
                n,
                "mesh_inspect"
                    | "mesh_list_vertices"
                    | "mesh_layer_list"
                    | "mesh_list_modifiers"
                    | "mesh_validate_topology"
                    | "mesh_preflight"
                    | "mesh_analyze_curvature_uv"
            ) =>
        {
            ToolTypeRequirement::MutateKind(NodeKind::PolyMesh)
        }
        _ => ToolTypeRequirement::None,
    }
}

fn resolve_target_node_for_guard(args: &Value, scene: &SceneState) -> Option<NodeId> {
    if let Some(id) = args.get("node_id").and_then(Value::as_u64).map(NodeId) {
        if scene.nodes.contains_key(&id) {
            return Some(id);
        }
    }
    if let Ok(Some(id)) = resolve_optional_single_node_id(args, "node_id", "node_name", scene) {
        return Some(id);
    }
    if let Some(id) = args
        .get("target_node_id")
        .and_then(Value::as_u64)
        .map(NodeId)
    {
        if scene.nodes.contains_key(&id) {
            return Some(id);
        }
    }
    if let Ok(Some(id)) =
        resolve_optional_single_node_id(args, "target_node_id", "target_node_name", scene)
    {
        return Some(id);
    }
    None
}

fn validate_poly_tier_tool_limits(
    name: &str,
    args: &Value,
    scene: &SceneState,
    entry: &RenderRefEntry,
    target_node: Option<NodeId>,
) -> Result<(), AiError> {
    if !entry.type_file.is_poly() {
        return Ok(());
    }
    let max_tris = entry.type_file.max_triangles_per_mesh();
    let tier_err = || {
        AiError::Core(CoreError::GroupTypeMismatch {
            group_path: entry.group_path.to_string(),
            expected: entry.type_file.to_string(),
            kind: NodeKind::PolyMesh,
        })
    };
    let resolve_mesh = |nid_opt: Option<NodeId>| {
        nid_opt
            .or_else(|| scene.active_lowpoly_node())
            .and_then(|nid| scene.lowpoly_meshes.get(&nid).map(|mesh| (nid, mesh)))
    };

    match name {
        "mesh_sculpt_stroke" => {
            if !entry.type_file.allows_dense_sculpt_or_smooth_subdivide() {
                return Err(tier_err());
            }
        }
        "mesh_smooth_subdivide" => {
            if !entry.type_file.allows_dense_sculpt_or_smooth_subdivide() {
                return Err(tier_err());
            }
            let levels = args
                .get("iterations")
                .or_else(|| args.get("levels"))
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .min(u64::from(u32::MAX)) as u32;
            if levels > entry.type_file.max_smooth_subdivide_levels() {
                return Err(tier_err());
            }
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                let (_, est_tris) =
                    tessel_core::estimate_smooth_subdivide_counts(mesh, levels.clamp(1, 3));
                if est_tris > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_create_raw" => {
            if let Some(faces) = args.get("faces").and_then(Value::as_array) {
                let est_tris: usize = faces
                    .iter()
                    .map(|f| {
                        f.get("vertices")
                            .and_then(Value::as_array)
                            .map_or(1, |v| v.len().saturating_sub(2).max(1))
                    })
                    .sum();
                if est_tris > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_create_terrain" => {
            let subdiv_x = args
                .get("subdiv_x")
                .and_then(Value::as_u64)
                .unwrap_or(16)
                .clamp(1, 128) as usize;
            let subdiv_z = args
                .get("subdiv_z")
                .and_then(Value::as_u64)
                .unwrap_or(16)
                .clamp(1, 128) as usize;
            let est_tris = subdiv_x.saturating_mul(subdiv_z).saturating_mul(2);
            if est_tris > max_tris {
                return Err(tier_err());
            }
        }
        "mesh_create_lathe" => {
            let profile_len = args
                .get("profile")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let segments = args
                .get("segments")
                .and_then(Value::as_u64)
                .unwrap_or(16)
                .clamp(3, 64) as usize;
            let cap_ends = args
                .get("cap_ends")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let side_tris = profile_len
                .saturating_sub(1)
                .saturating_mul(segments)
                .saturating_mul(2);
            let cap_tris = if cap_ends {
                segments.saturating_mul(2)
            } else {
                0
            };
            if side_tris.saturating_add(cap_tris) > max_tris {
                return Err(tier_err());
            }
        }
        "mesh_create_loft" => {
            let sections = args.get("sections").and_then(Value::as_array);
            let sec_len = sections.map_or(0, Vec::len);
            let ring_len = sections
                .and_then(|s| s.first())
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let cap_ends = args
                .get("cap_ends")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let side_tris = sec_len
                .saturating_sub(1)
                .saturating_mul(ring_len)
                .saturating_mul(2);
            let cap_tris = if cap_ends {
                ring_len.saturating_sub(2).saturating_mul(2)
            } else {
                0
            };
            if side_tris.saturating_add(cap_tris) > max_tris {
                return Err(tier_err());
            }
        }
        "mesh_create_sweep" => {
            let prof_len = args
                .get("profile")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let path_len = args
                .get("path")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let closed_profile = args
                .get("closed_profile")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let cap_ends = args
                .get("cap_ends")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let smooth_path = args
                .get("smooth_path")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let pts_len = if smooth_path && path_len >= 3 {
                path_len.saturating_mul(2)
            } else {
                path_len
            };
            let spans = pts_len.saturating_sub(1);
            let seg_count = if closed_profile && prof_len >= 3 {
                prof_len
            } else {
                prof_len.saturating_sub(1)
            };
            let side_tris = spans.saturating_mul(seg_count).saturating_mul(2);
            let cap_tris = if cap_ends && closed_profile && prof_len >= 3 {
                prof_len.saturating_sub(2).saturating_mul(2)
            } else {
                0
            };
            if side_tris.saturating_add(cap_tris) > max_tris {
                return Err(tier_err());
            }
        }
        "mesh_create_curve_tube" => {
            let pts_len = args
                .get("points")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let est_tris = pts_len.saturating_sub(1).saturating_mul(16);
            if est_tris > max_tris {
                return Err(tier_err());
            }
        }
        "mesh_subdivide_face" => {
            if let Some((nid, mesh)) = resolve_mesh(target_node) {
                let cur_tris = mesh.triangle_count();
                let added_tris: usize = match super::mesh_topology::resolve_single_or_filtered_faces(
                    args, scene, nid,
                ) {
                    Ok(face_ids) => face_ids
                        .iter()
                        .filter_map(|fid| mesh.faces.get(fid.0))
                        .map(|f| f.vertices.len().saturating_add(2))
                        .sum(),
                    Err(_) => 6,
                };
                if cur_tris.saturating_add(added_tris) > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_extrude_face" => {
            if let Some((nid, mesh)) = resolve_mesh(target_node) {
                let cur_tris = mesh.triangle_count();
                let mirror_x = args
                    .get("mirror_x")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let base_added: usize = match super::mesh_topology::resolve_single_or_filtered_faces(
                    args, scene, nid,
                ) {
                    Ok(face_ids) => face_ids
                        .iter()
                        .filter_map(|fid| mesh.faces.get(fid.0))
                        .map(|f| f.vertices.len().saturating_mul(2))
                        .sum(),
                    Err(_) => 8,
                };
                let added_tris = if mirror_x {
                    base_added.saturating_mul(2)
                } else {
                    base_added
                };
                if cur_tris.saturating_add(added_tris) > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_bevel" => {
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                let cur_tris = mesh.triangle_count();
                let edge_quads_tris: usize = mesh.faces.iter().map(|f| f.vertices.len()).sum();
                let est_tris = cur_tris
                    .saturating_add(edge_quads_tris)
                    .saturating_add(mesh.vertices.len());
                if est_tris > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_boolean" => {
            let target_tris = resolve_mesh(target_node).map_or(0, |(_, m)| m.triangle_count());
            let operand_tris = resolve_optional_single_node_id(
                args,
                "operand_node_id",
                "operand_node_name",
                scene,
            )
            .ok()
            .flatten()
            .and_then(|oid| scene.lowpoly_meshes.get(&oid))
            .map_or(0, |m| m.triangle_count());
            if target_tris.saturating_add(operand_tris) > max_tris {
                return Err(tier_err());
            }
        }
        "mesh_bridge" => {
            let mode_str = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("edge_loop")
                .trim()
                .to_ascii_lowercase();
            if matches!(mode_str.as_str(), "voxel_remesh" | "remesh")
                && !entry.type_file.allows_volumetric_sdf_remesh()
            {
                return Err(tier_err());
            }
            let target_tris = resolve_mesh(target_node).map_or(0, |(_, m)| m.triangle_count());
            let other_tris =
                resolve_optional_single_node_id(args, "other_node_id", "other_node_name", scene)
                    .ok()
                    .flatten()
                    .and_then(|oid| scene.lowpoly_meshes.get(&oid))
                    .map_or(0, |m| m.triangle_count());
            if target_tris.saturating_add(other_tris) > max_tris {
                return Err(tier_err());
            }
        }
        "mesh_sdf_cutout" => {
            // Allowed across all polygonal tiers including `low-poly`; the actual triangle ceiling
            // (`10_000` for `low-poly`, `30_000` for `low-mid-poly`, etc.) is enforced accurately
            // via `effective_creation_max_triangles` / `PolycountGuardExceeded` inside `execute_sdf_cutout` (`#17`).
        }
        "mesh_morph_delta"
        | "mesh_morph_clear"
        | "mesh_morph_set_deltas"
        | "mesh_morph_set_weight" => {
            if !entry.type_file.allows_morph_targets() {
                return Err(tier_err());
            }
        }
        "mesh_proxy_cage_deform" => {
            let has_bake_morph = args.get("bake_as_morph").is_some_and(|v| !v.is_null());
            if has_bake_morph && !entry.type_file.allows_morph_targets() {
                return Err(tier_err());
            }
        }
        "mesh_mirror" => {
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                let merge_original = args
                    .get("merge_original")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let est_tris = if merge_original {
                    mesh.triangle_count().saturating_mul(2)
                } else {
                    mesh.triangle_count()
                };
                if est_tris > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_join" => {
            if let Some((target_nid, target_mesh)) = resolve_mesh(target_node) {
                let mut total_tris = target_mesh.triangle_count();
                let mut seen = std::collections::BTreeSet::new();
                seen.insert(target_nid);
                if let Some(arr) = args.get("source_node_ids").and_then(Value::as_array) {
                    for v in arr {
                        if let Some(id) = v.as_u64() {
                            let nid = NodeId(id);
                            if seen.insert(nid) {
                                if let Some(m) = scene.lowpoly_meshes.get(&nid) {
                                    total_tris = total_tris.saturating_add(m.triangle_count());
                                }
                            }
                        }
                    }
                }
                if let Some(sname) = args.get("source_node_name").and_then(Value::as_str) {
                    if let Ok(matched) =
                        super::helpers::match_node_ids_by_name_pattern(scene, sname)
                    {
                        for nid in matched {
                            if seen.insert(nid) {
                                if let Some(m) = scene.lowpoly_meshes.get(&nid) {
                                    total_tris = total_tris.saturating_add(m.triangle_count());
                                }
                            }
                        }
                    }
                }
                if total_tris > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_inset_face" => {
            if let Some((nid, mesh)) = resolve_mesh(target_node) {
                let cur_tris = mesh.triangle_count();
                let mirror_x = args
                    .get("mirror_x")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let base_added: usize = match super::mesh_topology::resolve_single_or_filtered_faces(
                    args, scene, nid,
                ) {
                    Ok(face_ids) => face_ids
                        .iter()
                        .filter_map(|fid| mesh.faces.get(fid.0))
                        .map(|f| f.vertices.len().saturating_mul(2))
                        .sum(),
                    Err(_) => 8,
                };
                let added_tris = if mirror_x {
                    base_added.saturating_mul(2)
                } else {
                    base_added
                };
                if cur_tris.saturating_add(added_tris) > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_loop_cut" => {
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                let cuts = args.get("cuts").and_then(Value::as_u64).unwrap_or(1).max(1) as usize;
                let cur_tris = mesh.triangle_count();
                if cur_tris.saturating_add(cuts.saturating_mul(2)) > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_apply_modifiers" => {
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                let evaluated = tessel_core::evaluate_modifier_stack(mesh, &mesh.modifiers);
                if evaluated.triangle_count() > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_set_vertex_weights" => {
            if !entry.type_file.allows_advanced_weight_paint() {
                let active_count = args
                    .get("weights")
                    .and_then(Value::as_array)
                    .map_or(0, |arr| {
                        arr.iter()
                            .filter(|v| v.as_f64().is_some_and(|w| w.is_finite() && w > 0.0))
                            .count()
                    });
                if active_count > entry.type_file.max_skin_influences() {
                    return Err(tier_err());
                }
            }
        }
        "mesh_array_linear" | "mesh_array_radial" => {
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                let count = args.get("count").and_then(Value::as_u64).unwrap_or(1) as usize;
                let mode = args
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("instances");
                let est_tris = if mode == "merge" {
                    mesh.triangle_count().saturating_mul(count.max(1))
                } else {
                    mesh.triangle_count()
                };
                if est_tris > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_solidify_shell" => {
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                let est_tris = mesh.triangle_count().saturating_mul(2);
                if est_tris > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_fracture_voronoi" => {
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                let seed_count =
                    args.get("seed_count").and_then(Value::as_u64).unwrap_or(8) as usize;
                let est_tris = mesh
                    .triangle_count()
                    .saturating_add(seed_count.saturating_mul(12));
                if est_tris > max_tris {
                    return Err(tier_err());
                }
            }
        }
        "mesh_displace_noise" => {
            if let Some((_, mesh)) = resolve_mesh(target_node) {
                if mesh.triangle_count() > max_tris {
                    return Err(tier_err());
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Validates `type_file` medium & polygon-tier invariants before executing an MCP tool (`MF6`, `§3`).
///
/// Returns `Ok(Some(group_path))` when newly created or mutated nodes should be registered/marked
/// dirty on `group_path` after execution.
pub(super) fn enforce_type_file_guard(
    name: &str,
    args: &Value,
    scene: &SceneState,
    explicit_group_path: Option<&GroupPath>,
) -> Result<Option<GroupPath>, AiError> {
    if scene.render_refs.is_empty() && explicit_group_path.is_none() {
        return Ok(None);
    }

    if let Some(gp) = explicit_group_path {
        if !matches!(
            name,
            "project_import_module"
                | "project_new"
                | "project_open"
                | "project_convert_legacy"
                | "scene_create_studio_group"
                | "viewport_set_view_renderer"
                | "scene_inspect"
                | "scene_list_nodes"
        ) && !scene.render_refs.contains_key(gp)
        {
            return Err(AiError::Core(CoreError::RenderRefNotFound(gp.to_string())));
        }
    }

    let target_node = resolve_target_node_for_guard(args, scene);
    let req = classify_tool_type_requirement(name, target_node.is_some());

    match req {
        ToolTypeRequirement::None => {
            if name == "character_create_bone_grid" {
                let bind_node = args.get("bind_node").and_then(Value::as_u64).map(NodeId);
                let target_entry = explicit_group_path
                    .and_then(|gp| scene.render_refs.get(gp))
                    .or_else(|| {
                        bind_node
                            .and_then(|nid| scene.group_path_for_node(nid))
                            .and_then(|gp| scene.render_refs.get(gp))
                    })
                    .or_else(|| scene.render_refs.get(&GroupPath::single_asset_root()));
                if let Some(entry) = target_entry {
                    if !entry.type_file.allows_cloth_bone_grid() {
                        return Err(AiError::Core(CoreError::GroupTypeMismatch {
                            group_path: entry.group_path.to_string(),
                            expected: entry.type_file.to_string(),
                            kind: NodeKind::PolyMesh,
                        }));
                    }
                }
            }
            let inferred = explicit_group_path.cloned().or_else(|| {
                target_node
                    .and_then(|nid| scene.group_path_for_node(nid))
                    .cloned()
            });
            Ok(inferred)
        }
        ToolTypeRequirement::CreateKind(kind) => {
            let is_studio = scene.is_studio_workspace();
            let target_group = if let Some(gp) = explicit_group_path {
                if is_studio && !gp.is_studio_direct_child_group() {
                    return Err(AiError::Core(CoreError::StudioHierarchyViolation(format!(
                        "cannot create {:?} in '{}'; TesselStudio requires targeting a Child Group ('group-scenes/<main>/<child>')",
                        kind,
                        gp.as_str()
                    ))));
                }
                Some(gp.clone())
            } else if let Ok(Some(pid)) =
                resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)
            {
                if is_studio {
                    let Some(cgp) = tessel_core::resolve_studio_child_group_for_node(scene, pid)
                    else {
                        return Err(AiError::Core(CoreError::StudioHierarchyViolation(format!(
                            "parent node {} is not inside a registered TesselStudio Child Group",
                            pid.0
                        ))));
                    };
                    Some(cgp)
                } else {
                    scene.group_path_for_node(pid).cloned()
                }
            } else if is_studio {
                scene
                    .selected_node
                    .and_then(|nid| tessel_core::resolve_studio_child_group_for_node(scene, nid))
            } else if scene.standalone_asset_type_file_lock().is_some() {
                Some(GroupPath::single_asset_root())
            } else {
                None
            };

            if let Some(gp) = &target_group {
                if let Some(entry) = scene.render_refs.get(gp) {
                    if !entry.type_file.allows_node_kind(kind) {
                        return Err(AiError::Core(CoreError::GroupTypeMismatch {
                            group_path: gp.to_string(),
                            expected: entry.type_file.to_string(),
                            kind,
                        }));
                    }
                    validate_poly_tier_tool_limits(name, args, scene, entry, None)?;
                }
            }
            Ok(target_group)
        }
        ToolTypeRequirement::CrossMediumConvert(dest_kind) => {
            // Standalone `.tessel` assets lock strictly 1 `type_file` and cannot mix mediums.
            if let Some(locked_tf) = scene.standalone_asset_type_file_lock() {
                if !locked_tf.allows_node_kind(dest_kind) {
                    return Err(AiError::Core(CoreError::GroupTypeMismatch {
                        group_path: GroupPath::single_asset_root().to_string(),
                        expected: locked_tf.to_string(),
                        kind: dest_kind,
                    }));
                }
            }
            if let Some(gp) = explicit_group_path {
                if scene.is_studio_workspace()
                    && !gp.is_studio_direct_child_group()
                    && !gp.is_studio_main_group()
                {
                    return Err(AiError::Core(CoreError::StudioHierarchyViolation(format!(
                        "cross-medium conversion target '{}' must be a registered Child Group ('group-scenes/<main>/<child>') or Main Group ('group-scenes/<main>')",
                        gp.as_str()
                    ))));
                }
                if gp.is_studio_direct_child_group() || gp.is_single_asset_root() {
                    if let Some(entry) = scene.render_refs.get(gp) {
                        if !entry.type_file.allows_node_kind(dest_kind) {
                            return Err(AiError::Core(CoreError::GroupTypeMismatch {
                                group_path: gp.to_string(),
                                expected: entry.type_file.to_string(),
                                kind: dest_kind,
                            }));
                        }
                    }
                }
            }
            Ok(explicit_group_path.cloned())
        }
        ToolTypeRequirement::MutateKind(kind) => {
            let fallback_node = target_node.or_else(|| match kind {
                NodeKind::PixelCanvas => scene.active_pixel_node(),
                NodeKind::VoxelVolume => scene.active_voxel_node(),
                NodeKind::PolyMesh => scene.active_lowpoly_node(),
                _ => scene.selected_node,
            });
            let owning_group = explicit_group_path.cloned().or_else(|| {
                fallback_node
                    .and_then(|nid| scene.group_path_for_node(nid))
                    .cloned()
            });
            let owning_group = owning_group.or_else(|| {
                scene
                    .standalone_asset_type_file_lock()
                    .map(|_| GroupPath::single_asset_root())
            });

            if let Some(gp) = &owning_group {
                if let Some(entry) = scene.render_refs.get(gp) {
                    if !entry.type_file.allows_node_kind(kind) {
                        return Err(AiError::Core(CoreError::GroupTypeMismatch {
                            group_path: gp.to_string(),
                            expected: entry.type_file.to_string(),
                            kind,
                        }));
                    }
                    validate_poly_tier_tool_limits(name, args, scene, entry, fallback_node)?;
                }
            }
            Ok(owning_group)
        }
        ToolTypeRequirement::Reparent => {
            if let Ok(Some(pid)) =
                resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)
            {
                if let Some(parent_entry) = scene.render_ref_for_node(pid) {
                    if let Ok(child_ids) =
                        super::helpers::resolve_multi_node_ids(args, scene, false)
                    {
                        for cid in child_ids {
                            if let Some(node) = scene.nodes.get(&cid) {
                                if !parent_entry.type_file.allows_node_kind(node.kind) {
                                    return Err(AiError::Core(CoreError::GroupTypeMismatch {
                                        group_path: parent_entry.group_path.to_string(),
                                        expected: parent_entry.type_file.to_string(),
                                        kind: node.kind,
                                    }));
                                }
                            }
                        }
                    }
                    return Ok(Some(parent_entry.group_path.clone()));
                }
            }
            Ok(explicit_group_path.cloned())
        }
        ToolTypeRequirement::Duplicate => {
            let src_node = target_node.or_else(|| scene.active_lowpoly_node());
            let owning_group = explicit_group_path.cloned().or_else(|| {
                src_node
                    .and_then(|nid| scene.group_path_for_node(nid))
                    .cloned()
            });
            if let (Some(gp), Some(nid)) = (&owning_group, src_node) {
                if let (Some(entry), Some(node)) =
                    (scene.render_refs.get(gp), scene.nodes.get(&nid))
                {
                    if !entry.type_file.allows_node_kind(node.kind) {
                        return Err(AiError::Core(CoreError::GroupTypeMismatch {
                            group_path: gp.to_string(),
                            expected: entry.type_file.to_string(),
                            kind: node.kind,
                        }));
                    }
                }
            }
            Ok(owning_group)
        }
    }
}

/// Synchronizes `scene.render_refs` after an MCP tool succeeds: registers newly created nodes into
/// `target_group` (or allocates a destination studio group on cross-medium conversions) and marks
/// touched groups dirty with refreshed `world_aabb` (`MF6`).
pub(super) fn sync_render_refs_after_tool(
    _name: &str,
    scene: &mut SceneState,
    before_node_ids: &BTreeSet<NodeId>,
    target_group: Option<&GroupPath>,
    explicit_touched_node: Option<NodeId>,
) -> Vec<GroupPath> {
    if scene.render_refs.is_empty() {
        return Vec::new();
    }
    let created_ids: Vec<NodeId> = scene
        .nodes
        .keys()
        .copied()
        .filter(|id| !before_node_ids.contains(id))
        .collect();

    let mut touched_groups = BTreeSet::new();

    if !created_ids.is_empty() {
        if let Some(gp) = target_group {
            if let Some(entry) = scene.render_refs.get_mut(gp) {
                for &cid in &created_ids {
                    if let Some(node) = scene.nodes.get(&cid) {
                        if entry.type_file.allows_node_kind(node.kind) {
                            entry.member_node_ids.insert(cid);
                            if entry.root_node_id.is_none() && gp.is_single_asset_root() {
                                entry.root_node_id = Some(cid);
                            }
                            entry.dirty = true;
                        }
                    }
                }
            }
            let _ = scene.recompute_render_ref_bounds(gp);
            touched_groups.insert(gp.clone());
        }
    }

    let mut dirty_nodes = created_ids;
    if let Some(nid) = explicit_touched_node {
        dirty_nodes.push(nid);
    }
    for gp in scene.mark_render_refs_dirty_for_nodes(&dirty_nodes) {
        touched_groups.insert(gp);
    }
    if let Some(gp) = target_group {
        if let Some(entry) = scene.render_refs.get_mut(gp) {
            entry.dirty = true;
        }
        let _ = scene.recompute_render_ref_bounds(gp);
        touched_groups.insert(gp.clone());
    }

    touched_groups.into_iter().collect()
}

/// Wraps a single-node creation `Command` in [`tessel_core::Command::CreateInStudioChildGroup`]
/// when `scene.is_studio_workspace()` is active, enforcing strict 3-level
/// `MainGroup -> ChildGroup -> Object` invariants.
pub(super) fn wrap_node_creation_command(
    scene: &SceneState,
    cmd: tessel_core::Command,
    target_group: Option<&GroupPath>,
    parent_node: Option<NodeId>,
) -> Result<tessel_core::Command, AiError> {
    if !scene.is_studio_workspace() {
        return Ok(cmd);
    }
    let resolved_child = target_group
        .filter(|gp| gp.is_studio_direct_child_group())
        .cloned()
        .or_else(|| {
            parent_node.and_then(|pid| tessel_core::resolve_studio_child_group_for_node(scene, pid))
        })
        .or_else(|| {
            scene
                .selected_node
                .and_then(|nid| tessel_core::resolve_studio_child_group_for_node(scene, nid))
        })
        .ok_or_else(|| {
            AiError::Core(CoreError::StudioHierarchyViolation(
                "TesselStudio requires creating objects inside a registered Child Group ('group-scenes/<main>/<child>'); select a Child Group or pass group_path directly (or via tessel_change)".into(),
            ))
        })?;
    Ok(tessel_core::Command::CreateInStudioChildGroup {
        child_group_path: resolved_child,
        parent_node,
        command: Box::new(cmd),
    })
}

/// Executes a single-node creation `Command` respecting `.tesselstudio` strict 3-level
/// `MainGroup -> ChildGroup -> Object` invariants when `scene.is_studio_workspace()` is active.
pub(super) fn execute_node_creation(
    history: &mut tessel_core::HistoryStack,
    scene: &mut SceneState,
    cmd: tessel_core::Command,
    target_group: Option<&GroupPath>,
    parent_node: Option<NodeId>,
) -> Result<(), AiError> {
    let wrapped = wrap_node_creation_command(scene, cmd, target_group, parent_node)?;
    history.execute(scene, wrapped)?;
    Ok(())
}

/// Executes a cross-medium conversion (`ConvertPixelToVoxel` / `ConvertVoxelToLowPoly`) in
/// `.tesselstudio`, creating a dedicated 3-level `MainGroup -> ChildGroup` when `target_group`
/// is not provided.
pub(super) fn execute_studio_conversion(
    history: &mut tessel_core::HistoryStack,
    scene: &mut SceneState,
    cmd: tessel_core::Command,
    target_group: Option<&GroupPath>,
    base_name: &str,
    dest_type_file: GroupTypeFile,
) -> Result<(), AiError> {
    if !scene.is_studio_workspace() {
        history.execute(scene, cmd)?;
        return Ok(());
    }
    if let Some(gp) = target_group.filter(|gp| gp.is_studio_direct_child_group()) {
        history.execute(
            scene,
            tessel_core::Command::CreateInStudioChildGroup {
                child_group_path: gp.clone(),
                parent_node: None,
                command: Box::new(cmd),
            },
        )?;
        return Ok(());
    }
    if let Some(main_gp) = target_group.filter(|gp| gp.is_studio_main_group()) {
        let child_gp = tessel_core::next_unique_studio_group_path(scene, Some(main_gp), base_name)?;
        history.execute(
            scene,
            tessel_core::Command::Transaction(vec![
                tessel_core::Command::CreateStudioGroup {
                    group_path: child_gp.clone(),
                    name: child_gp.leaf().to_string(),
                    type_file: dest_type_file,
                    transform: tessel_core::Transform::default(),
                },
                tessel_core::Command::CreateInStudioChildGroup {
                    child_group_path: child_gp,
                    parent_node: None,
                    command: Box::new(cmd),
                },
            ]),
        )?;
        return Ok(());
    }
    let main_gp = tessel_core::next_unique_studio_group_path(scene, None, base_name)?;
    let child_gp = tessel_core::next_unique_studio_group_path(scene, Some(&main_gp), "items")?;
    history.execute(
        scene,
        tessel_core::Command::Transaction(vec![
            tessel_core::Command::CreateStudioGroup {
                group_path: main_gp.clone(),
                name: main_gp.leaf().to_string(),
                type_file: dest_type_file,
                transform: tessel_core::Transform::default(),
            },
            tessel_core::Command::CreateStudioGroup {
                group_path: child_gp.clone(),
                name: child_gp.leaf().to_string(),
                type_file: dest_type_file,
                transform: tessel_core::Transform::default(),
            },
            tessel_core::Command::CreateInStudioChildGroup {
                child_group_path: child_gp,
                parent_node: None,
                command: Box::new(cmd),
            },
        ]),
    )?;
    Ok(())
}

/// Validates workspace auth & sandbox paths for disk-write tools during `dry_run` so security
/// denials are never bypassed (`SEC-10`, shared by `scene_batch` and `tessel_change`).
pub(super) fn validate_dry_run_disk_write(
    sub_name: &str,
    sub_args: &Value,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<(), AiError> {
    let is_ws = active_workspace.is_some();
    match sub_name {
        "workspace_mkdir" => {
            let ws = active_workspace.ok_or(AiError::WorkspaceRequired)?;
            let path = sub_args
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing string 'path'".into()))?;
            let _ = tessel_io::resolve_workspace_path(&ws.root_dir, path)?;
        }
        "workspace_move_file" => {
            let ws = active_workspace.ok_or(AiError::WorkspaceRequired)?;
            let from = sub_args
                .get("from")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing string 'from'".into()))?;
            let to = sub_args
                .get("to")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing string 'to'".into()))?;
            let _ = tessel_io::resolve_workspace_path(&ws.root_dir, from)?;
            let _ = tessel_io::resolve_workspace_path(&ws.root_dir, to)?;
        }
        "project_save"
        | "project_export"
        | "pixel_export_sprite_sheet"
        | "voxel_export"
        | "character_export_rig"
        | "viewport_render_turntable_gif" => {
            if let Some(filename) = sub_args.get("filename").and_then(Value::as_str) {
                let _ = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            }
        }
        "project_convert_legacy" => {
            if let Some(filename) = sub_args.get("filename").and_then(Value::as_str) {
                let _ = tessel_io::resolve_sandbox_file_path(allowed_export_dir, filename, is_ws)?;
            }
            if let Some(output_filename) = sub_args.get("output_filename").and_then(Value::as_str) {
                let _ = tessel_io::resolve_sandbox_file_path(
                    allowed_export_dir,
                    output_filename,
                    is_ws,
                )?;
            }
        }
        "project_prefab_save" => {
            if let Some(raw_name) = sub_args.get("name").and_then(Value::as_str) {
                let trimmed = raw_name.trim();
                let rel = if trimmed.ends_with(tessel_io::PREFAB_FILE_SUFFIX) {
                    format!("prefabs/{trimmed}")
                } else {
                    format!("prefabs/{trimmed}{}", tessel_io::PREFAB_FILE_SUFFIX)
                };
                let _ = tessel_io::resolve_sandbox_file_path(allowed_export_dir, &rel, is_ws)?;
            }
        }
        "mesh_bake_maps" => {
            if let Some(prefix) = sub_args.get("output_prefix").and_then(Value::as_str) {
                let _ = tessel_io::resolve_sandbox_file_path(
                    allowed_export_dir,
                    &format!("{prefix}_albedo.png"),
                    is_ws,
                )?;
            }
        }
        "mesh_bake_vat" => {
            if let Some(raw_stem) = sub_args.get("stem").and_then(Value::as_str) {
                let clean_stem = raw_stem
                    .trim()
                    .trim_end_matches(".png")
                    .trim_end_matches(".json");
                if clean_stem.is_empty() {
                    return Err(AiError::InvalidArguments("empty VAT stem".into()));
                }
                let _ = tessel_io::resolve_sandbox_file_path(
                    allowed_export_dir,
                    &format!("{clean_stem}_vat.json"),
                    is_ws,
                )?;
            }
        }
        "viewport_render_bookmarks" => {
            if let Some(prefix) = sub_args
                .get("prefix")
                .or_else(|| sub_args.get("output_prefix"))
                .and_then(Value::as_str)
            {
                let _ = tessel_io::resolve_sandbox_file_path(
                    allowed_export_dir,
                    &format!("{prefix}_bookmark.png"),
                    is_ws,
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}
