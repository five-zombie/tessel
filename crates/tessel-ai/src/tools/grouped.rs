use serde_json::{json, Value};

use super::{schema_registry, ToolMode};
use crate::translator::dispatch::actions_for_group;

/// Maps each of the 17 public grouped domain tools to its owning [`ToolMode`].
pub fn grouped_tool_mode(name: &str) -> Option<ToolMode> {
    match name {
        "project" | "workspace" => Some(ToolMode::Project),
        "camera" => Some(ToolMode::Camera),
        "viewport" => Some(ToolMode::Viewport),
        "palette" | "scene_node" | "scene_lighting" | "scene_spatial" | "scene_anim"
        | "tessel_change" => Some(ToolMode::Scene),
        "pixel" => Some(ToolMode::Pixel),
        "voxel" => Some(ToolMode::Voxel),
        "mesh_create" | "mesh_edit" | "mesh_material" => Some(ToolMode::Poly),
        "character_rig" | "character_anim" => Some(ToolMode::Character),
        _ => None,
    }
}

fn grouped_tool_annotations(name: &str) -> Value {
    let destructive = matches!(
        name,
        "project"
            | "workspace"
            | "palette"
            | "scene_node"
            | "scene_anim"
            | "tessel_change"
            | "pixel"
            | "voxel"
            | "mesh_edit"
            | "mesh_material"
            | "character_rig"
            | "character_anim"
    );
    json!({
        "readOnlyHint": false,
        "destructiveHint": destructive,
        "idempotentHint": false,
        "openWorldHint": false
    })
}

fn thin_grouped_tool(name: &str, summary: &str, action_desc: &str, require_action: bool) -> Value {
    let mut actions: Vec<&str> = actions_for_group(name);
    actions.push("describe");

    let mut props = serde_json::Map::new();
    props.insert(
        "action".to_string(),
        json!({
            "type": "string",
            "enum": actions,
            "description": action_desc
        }),
    );
    props.insert(
        "target_action".to_string(),
        json!({
            "type": "string",
            "description": "Describe action"
        }),
    );
    props.insert(
        "actions".to_string(),
        json!({
            "type": "array",
            "items": { "type": "string" },
            "description": "Describe actions"
        }),
    );
    props.insert(
        "compact".to_string(),
        json!({
            "type": "boolean",
            "description": "Compact describe"
        }),
    );
    props.insert(
        "args".to_string(),
        json!({
            "type": "object",
            "description": "Action args"
        }),
    );
    props.insert(
        "args_json".to_string(),
        json!({
            "type": "string",
            "description": "JSON args"
        }),
    );
    if schema_registry::group_has_node_id(name) {
        props.insert(
            "node_id".to_string(),
            json!({
                "type": ["integer", "null"],
                "description": "Target node ID"
            }),
        );
    }

    let mut schema = json!({
        "type": "object",
        "additionalProperties": true,
        "properties": Value::Object(props)
    });
    if require_action {
        schema["required"] = json!(["action"]);
    }

    let description = format!("{summary} Use action=\"describe\" for schemas.");

    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
        "annotations": grouped_tool_annotations(name)
    })
}

/// Returns the 17 Thin Domain Router definitions (Layer-1 Progressive Disclosure) shared by
/// MCP `tools/list` and Direct AI (`GS3`). Exact per-action parameter schemas live in
/// [`super::schema_registry`] backed 100% by `legacy_tool_definitions()`.
pub fn grouped_tool_definitions() -> Vec<Value> {
    vec![
        thin_grouped_tool(
            "project",
            "Project lifecycle, file I/O, export (.glb/.obj/.stl/.vox/.png/.gif), checkpoints, prefabs, and undo/redo.",
            "Project operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "workspace",
            "Sandboxed MCP workspace operations (verify, mkdir, move_file, list_files, load_to_gui).",
            "Workspace operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "camera",
            "Live GUI viewport & scene camera navigation, framing, orbit/pan/zoom, presets, and bookmarks.",
            "Camera operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "viewport",
            "Viewport shading, grid, sky/background, View Renderer walkthrough, live preview, screenshots, and turntable GIFs.",
            "Viewport operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "palette",
            "Scene color & PBR material palette management (slots 1..=255), remap, prune, and presets.",
            "Palette operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "scene_node",
            "Scene graph, hierarchy, transforms, studio groups, type_file, visibility, metadata, tint, shading, and inspection.",
            "Scene node operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "scene_lighting",
            "Scene lighting, multi-light rigs, three-point lighting, decals, sky/IBL environment, lookdev, post-process, and Sumi-e NPR.",
            "Lighting or lookdev operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "scene_spatial",
            "Spatial raycast, grounding, snapping, alignment, exact distance/collision/MTV/sweep/angle/OBB/geometry measurement, scatter, causal trace/impact, sockets, and environment dynamics.",
            "Spatial or dynamics operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "scene_anim",
            "Standalone non-rig scene animation clips: node TRS, visibility, morph weights, camera keyframes, events, and playback.",
            "Scene animation operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "tessel_change",
            "Paginated transactional change engine (default 'apply' when action omitted), two-tier history, and chained batch execution.",
            "Change engine operation ('apply', 'history', 'batch', or 'describe').",
            false,
        ),
        thin_grouped_tool(
            "pixel",
            "2D Pixel Canvas creation, resize, layers, drawing primitives, flood fill, animation frames, onion skin, sprite sheet export, and voxel conversion.",
            "Pixel canvas operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "voxel",
            "3D Voxel Volume sculpting, primitives, reading, slicing, volume ops, rig split, flipbook frames, .vox I/O, and Poly mesh conversion.",
            "Voxel volume operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "mesh_create",
            "3D mesh generators & import (primitive, terrain, lathe, extruded_polygon, loft, raw, curve_tube, sweep, ribbon, billboard, surface_deform, surface_relief, blade, math_curve, blondel_stairs, import; also accepts sdf_cutout and simulate_rope_whip for static bake_to_rig=false ropes).",
            "Mesh creation operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "mesh_edit",
            "Mesh geometry, topology, sculpting, CSG booleans, bridge/remesh, sdf_cutout, modifiers, non-linear deformers, arrays, morphs, knife cut, solidify, foliage sway, Voronoi fracture, and vertex/face edits.",
            "Mesh edit operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "mesh_material",
            "Mesh UV unwrap/seams, 3D texture painting, paint layers, smart materials, PBR/NPR materials, map/VAT baking, vertex colors, shading, curvature/UV analysis, topology validation, and preflight.",
            "Mesh UV/material/bake operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "character_rig",
            "Character skeleton, bones, biped/humanoid presets, node binding, skinning/weights, constraints, sockets, cloth/spring/rope physics, anatomical limits, balance evaluation, and rig I/O.",
            "Character rigging operation (or 'describe').",
            true,
        ),
        thin_grouped_tool(
            "character_anim",
            "Character animation clips, bone keyframes, IK solving, pose presets, procedural gait/action clips, Mixamo retargeting, floor clamping, clip layers, parent switches, events, morph weights, and playback.",
            "Character animation operation (or 'describe').",
            true,
        ),
    ]
}
