mod character;
mod helpers;
mod mesh;
mod pixel;
mod project;
mod scene;
mod spatial;
#[cfg(test)]
mod tests;
mod voxel;

use std::path::Path;

use serde_json::{json, Value};
use tessel_core::{HistoryStack, SceneState};

use crate::error::AiError;

pub(crate) use helpers::canonical_export_dir_string;
pub use helpers::glob_match;

/// Tools that natively handle `node_name` / glob patterns directly (e.g. bulk operations or filters).
fn handles_node_name_natively(name: &str) -> bool {
    matches!(
        name,
        "scene_inspect"
            | "scene_list_nodes"
            | "scene_set_node_transform"
            | "set_node_transform"
            | "scene_delete_node"
            | "scene_set_node_visibility"
            | "scene_set_parent"
            | "scene_raycast"
            | "scene_snap_to_surface"
            | "scene_ground_node"
            | "scene_align_to_node"
            | "scene_check_overlaps"
            | "scene_set_node_tint"
            | "project_prefab_save"
    )
}

/// Resolves `node_name` into `node_id` centrally so all single-node tools across
/// scene/mesh/voxel/pixel/character seamlessly accept `node_name` (exact or unique glob).
fn maybe_resolve_node_name_arg(
    tool_name: &str,
    args: &Value,
    scene: &SceneState,
) -> Result<Option<Value>, AiError> {
    if handles_node_name_natively(tool_name) {
        return Ok(None);
    }
    let Some(obj) = args.as_object() else {
        return Ok(None);
    };
    if !obj.get("node_name").is_some_and(|v| !v.is_null()) {
        return Ok(None);
    }
    let resolved = helpers::resolve_optional_single_node_id(args, "node_id", "node_name", scene)?;
    if let Some(id) = resolved {
        let mut patched = obj.clone();
        patched.insert("node_id".into(), json!(id.0));
        return Ok(Some(Value::Object(patched)));
    }
    Ok(None)
}

/// Translates an AI / MCP tool invocation into deterministic `Command` executions on `SceneState`.
pub fn execute_tool_call(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
) -> Result<Value, AiError> {
    execute_tool_call_with_modes(name, args, scene, history, allowed_export_dir, &[])
}

/// Translates an AI / MCP tool invocation with active `tool_modes` enforcement propagated into
/// composite tools such as `scene_batch`.
pub fn execute_tool_call_with_modes(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[crate::tools::ToolMode],
) -> Result<Value, AiError> {
    execute_tool_call_with_context(
        name,
        args,
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        None,
    )
}

/// Translates an AI / MCP tool invocation with active `tool_modes` and optional authorized
/// workspace context (`W2`).
pub fn execute_tool_call_with_context(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[crate::tools::ToolMode],
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<Value, AiError> {
    let effective_dir = active_workspace
        .map(|ws| ws.root_dir.as_path())
        .unwrap_or(allowed_export_dir);
    let resolved_buf = maybe_resolve_node_name_arg(name, args, scene)?;
    let args = resolved_buf.as_ref().unwrap_or(args);

    if name.starts_with("workspace_") {
        return crate::mcp::workspace::execute_workspace_tool(name, args, active_workspace);
    }
    if matches!(
        name,
        "scene_raycast"
            | "scene_snap_to_surface"
            | "scene_ground_node"
            | "scene_align_to_node"
            | "scene_check_overlaps"
    ) {
        return spatial::execute(name, args, scene, history, effective_dir);
    }
    if name.starts_with("voxel_") {
        return voxel::execute(name, args, scene, history, effective_dir, active_workspace);
    }
    if name.starts_with("pixel_") {
        return pixel::execute(name, args, scene, history, effective_dir, active_workspace);
    }
    if name.starts_with("mesh_") {
        return mesh::execute(name, args, scene, history, effective_dir, active_workspace);
    }
    if name.starts_with("character_") || name == "scene_create_clip" {
        return character::execute(name, args, scene, history, effective_dir, active_workspace);
    }
    if name.starts_with("project_") {
        return project::execute(name, args, scene, history, effective_dir, active_workspace);
    }
    if name.starts_with("scene_")
        || name.starts_with("palette_")
        || name.starts_with("history_")
        || name == "viewport_set_shading_mode"
        || name == "viewport_set_grid"
        || name == "viewport_set_background"
        || name == "set_node_transform"
        || name == "camera_list_bookmarks"
    {
        return scene::execute(
            name,
            args,
            scene,
            history,
            effective_dir,
            tool_modes,
            active_workspace,
        );
    }
    match name {
        other if other.starts_with("camera_") => Err(AiError::InvalidArguments(
            "camera tools need the live GUI viewport (HTTP bridge); this headless session has no camera".into(),
        )),
        "viewport_set_preview" => Err(AiError::InvalidArguments(
            "viewport_set_preview needs the live GUI viewport (HTTP bridge)".into(),
        )),
        "viewport_screenshot"
        | "viewport_screenshot_grid"
        | "viewport_render_bookmarks"
        | "viewport_screenshot_read_chunk"
        | "viewport_render_turntable_gif" => Err(AiError::InvalidArguments(
            "viewport rendering tools are served by the MCP server itself (needs its own GPU); the Direct AI path has no renderer".into(),
        )),
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

/// Filtering and verbosity options for `scene_inspect` / `scene_summary_json_with_options`.
#[derive(Debug, Clone, Default)]
pub struct SceneInspectOptions<'a> {
    /// `None` = all nodes, `Some(None)` = root-level nodes only, `Some(Some(pid))` = direct children of `pid`.
    pub parent_filter: Option<Option<tessel_core::NodeId>>,
    /// Optional exact name or glob pattern (`*`, `?`) to filter returned nodes.
    pub name_glob: Option<&'a str>,
    /// When `true`, returns compact per-node summaries and omits verbose scene environment/lighting blocks.
    pub summary_only: bool,
}

pub fn scene_summary_json(scene: &SceneState) -> Value {
    scene_summary_json_with_options(scene, SceneInspectOptions::default())
}

pub fn scene_summary_json_with_options(scene: &SceneState, opts: SceneInspectOptions<'_>) -> Value {
    let total_nodes = scene.nodes.len();
    let nodes: Vec<Value> = scene
        .nodes
        .values()
        .filter(|n| match opts.parent_filter {
            None => true,
            Some(expected_parent) => n.parent == expected_parent,
        })
        .filter(|n| match opts.name_glob {
            None => true,
            Some(pat) => {
                if pat.contains('*') || pat.contains('?') {
                    glob_match(pat, &n.name)
                } else {
                    n.name == pat
                }
            }
        })
        .map(|n| {
            let world_bounds = scene.node_world_bounds(n.id).map(|(wmin, wmax)| {
                json!({
                    "min": wmin.to_array(),
                    "max": wmax.to_array()
                })
            });
            if opts.summary_only {
                let mut obj = json!({
                    "id": n.id.0,
                    "name": n.name,
                    "kind": format!("{:?}", n.kind),
                    "visible": n.visible,
                    "parent": n.parent.map(|p| p.0),
                });
                if let Some(wb) = world_bounds {
                    obj["world_bounds"] = wb;
                }
                match n.kind {
                    tessel_core::NodeKind::VoxelVolume => {
                        obj["voxels"] = json!(scene
                            .voxel_volumes
                            .get(&n.id)
                            .map_or(0, |v| v.voxel_count()));
                    }
                    tessel_core::NodeKind::LowPolyMesh => {
                        obj["triangles"] = json!(scene
                            .lowpoly_meshes
                            .get(&n.id)
                            .map_or(0, |m| m.triangle_count()));
                    }
                    tessel_core::NodeKind::PixelCanvas => {
                        obj["frames"] = json!(scene
                            .pixel_canvases
                            .get(&n.id)
                            .map_or(0, |c| c.frames.len()));
                    }
                    tessel_core::NodeKind::Light => {
                        if let Some(light) = scene.scene_lights.get(&n.id) {
                            obj["light_kind"] = json!(light.kind.as_str());
                            obj["intensity"] = json!(light.intensity);
                            obj["enabled"] = json!(light.enabled);
                        }
                    }
                    _ => {}
                }
                return obj;
            }
            let detail = match n.kind {
                tessel_core::NodeKind::VoxelVolume => {
                    let count = scene
                        .voxel_volumes
                        .get(&n.id)
                        .map_or(0, |v| v.voxel_count());
                    json!({ "voxels": count })
                }
                tessel_core::NodeKind::LowPolyMesh => {
                    if let Some(m) = scene.lowpoly_meshes.get(&n.id) {
                        let (bmin, bmax) = m.bounds();
                        json!({
                            "triangles": m.triangle_count(),
                            "faces": m.faces.len(),
                            "bounds": { "min": bmin.to_array(), "max": bmax.to_array() }
                        })
                    } else {
                        json!({ "triangles": 0, "faces": 0 })
                    }
                }
                tessel_core::NodeKind::PixelCanvas => {
                    let frames = scene
                        .pixel_canvases
                        .get(&n.id)
                        .map_or(0, |c| c.frames.len());
                    json!({ "frames": frames })
                }
                tessel_core::NodeKind::Light => {
                    if let Some(light) = scene.scene_lights.get(&n.id) {
                        json!({
                            "light_kind": light.kind.as_str(),
                            "color": light.color,
                            "intensity": light.intensity,
                            "range": light.range,
                            "inner_cone_deg": light.inner_cone_deg,
                            "outer_cone_deg": light.outer_cone_deg,
                            "enabled": light.enabled
                        })
                    } else {
                        json!({})
                    }
                }
                _ => json!({}),
            };
            let skinned = scene.character_rig.as_ref().and_then(|rig| {
                matches!(
                    n.kind,
                    tessel_core::NodeKind::VoxelVolume | tessel_core::NodeKind::LowPolyMesh
                )
                .then(|| rig.should_skin_node(n.id))
            });
            let mut obj = json!({
                "id": n.id.0,
                "name": n.name,
                "kind": format!("{:?}", n.kind),
                "visible": n.visible,
                "skinned": skinned,
                "parent": n.parent.map(|p| p.0),
                "position": n.transform.translation.to_array(),
                "scale": n.transform.scale.to_array(),
                "stats": detail
            });
            if let Some(wb) = world_bounds {
                obj["world_bounds"] = wb;
            }
            obj
        })
        .collect();

    if opts.summary_only {
        return json!({
            "active_mode": scene.active_mode.label(),
            "revision": scene.revision,
            "selected_node": scene.selected_node.map(|n| n.0),
            "total_nodes": total_nodes,
            "filtered_nodes": nodes.len(),
            "nodes": nodes
        });
    }

    let animations: Vec<Value> = scene
        .character_rig
        .as_ref()
        .map(|rig| {
            rig.animations
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    json!({
                        "index": i,
                        "name": c.name,
                        "duration_secs": c.duration_secs,
                        "channels": c.channels.len()
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    json!({
        "active_mode": scene.active_mode.label(),
        "revision": scene.revision,
        "selected_node": scene.selected_node.map(|n| n.0),
        "shading_mode": scene.shading_mode,
        "draft_mode": scene.draft_mode,
        "light_azimuth_deg": scene.light_azimuth.to_degrees(),
        "light_elevation_deg": scene.light_elevation.to_degrees(),
        "environment": scene.environment,
        "lighting": scene.lighting,
        "post_process": scene.post_process,
        "sumie": scene.sumie,
        "has_character_rig": scene.character_rig.is_some(),
        "animations": animations,
        "nodes": nodes
    })
}

pub fn palette_summary_json(scene: &SceneState) -> Value {
    let colors: Vec<Value> = scene
        .palette
        .iter()
        .map(|(idx, e)| {
            json!({
                "index": idx.get(),
                "name": e.name,
                "hex": format!("#{:02X}{:02X}{:02X}", e.color.r, e.color.g, e.color.b),
                "roughness": e.roughness,
                "metallic": e.metallic,
                "emissive": e.emissive,
                "transmission": e.transmission,
                "ior": e.ior
            })
        })
        .collect();
    json!({ "colors": colors })
}
