use serde_json::{json, Value};

use super::ToolMode;
use crate::translator::dispatch::actions_for_group;

/// Maps each of the 16 public grouped domain tools to its owning [`ToolMode`].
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

fn merge_json_objects<const N: usize>(objects: [Value; N]) -> Value {
    let mut merged = serde_json::Map::new();
    for obj in objects {
        if let Value::Object(map) = obj {
            for (k, v) in map {
                merged.insert(k, v);
            }
        }
    }
    Value::Object(merged)
}

fn grouped_tool(
    name: &str,
    description: &str,
    action_desc: &str,
    require_action: bool,
    extra_props: Value,
) -> Value {
    let actions = actions_for_group(name);
    let mut props = serde_json::Map::new();
    props.insert(
        "action".to_string(),
        json!({
            "type": "string",
            "enum": actions,
            "description": action_desc
        }),
    );
    if let Value::Object(map) = extra_props {
        for (k, v) in map {
            props.insert(k, v);
        }
    }
    let mut schema = json!({
        "type": "object",
        "properties": Value::Object(props)
    });
    if require_action {
        schema["required"] = json!(["action"]);
    }
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema
    })
}

/// Returns the 16 public action-dispatched domain tool definitions shared by MCP `tools/list`
/// and Direct AI.
pub fn grouped_tool_definitions() -> Vec<Value> {
    vec![
        // ---------------------------------------------------------------------
        // MG2: 9 Domain Tools (project, workspace, camera, viewport, palette,
        //      scene_node, scene_lighting, scene_spatial, tessel_change)
        // ---------------------------------------------------------------------
        grouped_tool(
            "project",
            "Project lifecycle, file I/O, export (.glb/.obj/.stl/.vox/.png/.gif), checkpoints, prefabs, and undo/redo history. Use `action` to select the operation (`new`, `save`, `open`, `import_module`, `convert_legacy`, `export`, `checkpoint` [pass `checkpoint_action`: save|list|delete], `restore`, `prefab_save`, `prefab_load`, `prefab_list`, `undo`, `redo`).",
            "Project or history operation to execute.",
            true,
            json!({
                "filename": { "type": "string", "description": "Relative filename or path inside the export/workspace root" },
                "name": { "type": "string", "description": "Project, checkpoint, or prefab name" },
                "format": { "type": "string", "description": "Export format (glb, obj, stl, vox, png, gif) or project format (tessel, tesselstudio)" },
                "type_file": { "type": "string", "description": "Poly-tier or asset type for `new` (pixel, voxel, low_poly, mid_poly, high_poly, ultra_poly, character, studio)" },
                "preset": { "type": "string", "description": "Export preset (unity, godot, unreal, blender)" },
                "checkpoint_action": { "type": "string", "enum": ["save", "list", "delete"], "description": "Sub-action when action='checkpoint' (default 'save')" },
                "group_path": { "type": "string", "description": "Target modular studio group path for import_module" },
                "node_id": { "type": "integer", "description": "Target node ID (e.g. for prefab_save)" },
                "node_ids": { "type": "array", "items": { "type": "integer" }, "description": "Node IDs for prefab_save" },
                "position": { "type": "array", "items": { "type": "number" }, "description": "World position [x,y,z] for prefab_load" },
                "open_after": { "type": "boolean", "description": "Open converted project immediately (convert_legacy)" },
                "generate_lods": { "type": "boolean", "description": "Generate LODs during GLB export" },
                "merge_texture_atlas": { "type": "boolean", "description": "Merge textures into atlas during GLB export" },
                "preserve_instances": { "type": "boolean", "description": "Preserve GPU/glTF instancing during export" },
                "split_palette_materials": { "type": "boolean", "description": "Split palette slots into separate glTF materials" }
            }),
        ),
        grouped_tool(
            "workspace",
            "Sandboxed MCP workspace filesystem operations (requires authorized `workspace_id` via HTTP header or arguments): `verify`, `mkdir`, `move_file`, `list_files`, and `load_to_gui`.",
            "Workspace filesystem or GUI-tab operation.",
            true,
            json!({
                "path": { "type": "string", "description": "Relative directory or file path inside the workspace root" },
                "from": { "type": "string", "description": "Source relative path for move_file" },
                "to": { "type": "string", "description": "Destination relative path for move_file" },
                "recursive": { "type": "boolean", "description": "List files recursively (list_files)" },
                "overwrite": { "type": "boolean", "description": "Allow overwriting existing destination (move_file)" }
            }),
        ),
        grouped_tool(
            "camera",
            "Live GUI viewport & scene camera navigation and bookmarks: `get`, `set_pose`, `list_bookmarks`, `apply_bookmark`, `focus`, `look_at`, `zoom`, `orbit`, `pan`, `reset`, `preset`.",
            "Camera navigation or bookmark operation.",
            true,
            json!({
                "camera": { "type": "string", "enum": ["viewport", "scene"], "description": "Target camera (default 'viewport')" },
                "node_id": { "type": "integer", "description": "Node ID to focus or frame" },
                "name": { "type": "string", "description": "Bookmark name (apply_bookmark)" },
                "preset": { "type": "string", "description": "Camera preset view (front, back, left, right, top, bottom, iso, three_quarter)" },
                "yaw_deg": { "type": "number", "description": "Camera yaw angle in degrees" },
                "pitch_deg": { "type": "number", "description": "Camera pitch angle in degrees" },
                "distance": { "type": "number", "description": "Orbit distance in meters" },
                "target": { "type": "array", "items": { "type": "number" }, "description": "Look-at target [x,y,z]" },
                "position": { "type": "array", "items": { "type": "number" }, "description": "Camera world position [x,y,z]" },
                "delta_yaw_deg": { "type": "number", "description": "Relative yaw delta in degrees (orbit)" },
                "delta_pitch_deg": { "type": "number", "description": "Relative pitch delta in degrees (orbit)" },
                "delta": { "type": "array", "items": { "type": "number" }, "description": "Pan offset [dx,dy] or [dx,dy,dz]" },
                "factor": { "type": "number", "description": "Zoom multiplier (zoom)" },
                "fov_deg": { "type": "number", "description": "Vertical field of view in degrees" }
            }),
        ),
        grouped_tool(
            "viewport",
            "Viewport shading, grid, background, View Renderer read-only walkthrough mode, live preview, and offscreen rendering (`screenshot`, `screenshot_grid`, `render_bookmarks`, `screenshot_read_chunk`, `render_turntable_gif`).",
            "Viewport display or rendering operation.",
            true,
            json!({
                "mode": { "type": "string", "description": "Shading mode (pbr, npr_sumie, silhouette_check, luminance_value_check) or background mode (solid, gradient, checkerboard, sky)" },
                "draft_mode": { "type": "boolean", "description": "Fast draft preview rendering" },
                "visible": { "type": "boolean", "description": "Grid visibility (set_grid) or preview visibility" },
                "active": { "type": "boolean", "description": "Enable/disable strict read-only View Renderer mode (set_view_renderer)" },
                "camera_walk_noclip": { "type": "boolean", "description": "Allow noclip walkthrough in View Renderer" },
                "spawn_character_helper": { "type": "boolean", "description": "Spawn scale-reference human clay helper in View Renderer" },
                "preset": { "type": "string", "description": "Background/sky preset" },
                "color": { "type": "array", "items": { "type": "number" }, "description": "RGB color [r,g,b]" },
                "format": { "type": "string", "enum": ["png", "jpeg", "webp"], "description": "Screenshot image encoding" },
                "quality": { "type": "integer", "description": "JPEG/WebP quality (1..=100)" },
                "width": { "type": "integer", "description": "Output width in pixels" },
                "height": { "type": "integer", "description": "Output height in pixels" },
                "render_scale": { "type": "number", "description": "Resolution scale multiplier" },
                "yaw_deg": { "type": "number", "description": "Camera yaw angle in degrees" },
                "pitch_deg": { "type": "number", "description": "Camera pitch angle in degrees" },
                "distance": { "type": "number", "description": "Camera distance in meters" },
                "target": { "type": "array", "items": { "type": "number" }, "description": "Camera target [x,y,z]" },
                "bookmark_name": { "type": "string", "description": "Saved camera bookmark to render" },
                "chunked": { "type": "boolean", "description": "Return chunked base64 job handle for large screenshots" },
                "job_id": { "type": "string", "description": "Chunked screenshot job ID (screenshot_read_chunk)" },
                "chunk_index": { "type": "integer", "description": "0-based chunk index (screenshot_read_chunk)" },
                "filename": { "type": "string", "description": "Output filename (render_turntable_gif / render_bookmarks)" },
                "frames": { "type": "integer", "description": "Frame count for turntable GIF" },
                "fps": { "type": "integer", "description": "Playback FPS for turntable GIF" }
            }),
        ),
        grouped_tool(
            "palette",
            "Scene color & PBR material palette management (slots 1..=255): `set_color`, `set_material`, `remap`, `prune`, `list_presets`.",
            "Palette operation to execute.",
            true,
            json!({
                "palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Target palette slot (1..=255)" },
                "name": { "type": "string", "description": "Optional slot label" },
                "hex": { "type": "string", "description": "Hex color #RRGGBB or #RRGGBBAA" },
                "rgb": { "type": "array", "items": { "type": "integer" }, "description": "RGB [0..255, 0..255, 0..255]" },
                "alpha": { "type": "integer", "description": "Alpha 0..=255" },
                "roughness": { "type": "number", "description": "PBR roughness (0..=1)" },
                "metallic": { "type": "number", "description": "PBR metallic (0..=1)" },
                "emissive": { "type": "number", "description": "HDR emissive intensity (0..=20)" },
                "transmission": { "type": "number", "description": "Glass/crystal transmission (0..=1)" },
                "ior": { "type": "number", "description": "Index of refraction (1.0..=2.5)" },
                "from_index": { "type": "integer", "description": "Source slot for remap" },
                "to_index": { "type": "integer", "description": "Destination slot for remap" },
                "node_id": { "type": "integer", "description": "Optional node scope for remap" }
            }),
        ),
        grouped_tool(
            "scene_node",
            "Scene graph, hierarchy, transforms, studio modular groups, visibility, metadata, and inspection: `set_mode`, `inspect`, `delete_node`, `rename_node`, `clear`, `select_node`, `duplicate_node`, `instance_node`, `set_node_transform`, `set_parent`, `set_node_visibility`, `set_node_metadata`, `set_node_tint`, `set_node_shading`, `diff`, `create_group`, `create_studio_group`, `set_group_type_file`.",
            "Scene node or hierarchy operation.",
            true,
            json!({
                "node_id": { "type": ["integer", "null"], "description": "Target node ID (or null to deselect; or use node_name)" },
                "parent_id": { "type": ["integer", "null"], "description": "Parent node ID (null for root)" },
                "name": { "type": "string", "description": "New node or group name" },
                "mode": { "type": "string", "description": "Active studio mode (pixel, voxel, low_poly, character) or instance mode (instance, linked_node)" },
                "group_path": { "type": "string", "description": "Canonical modular studio group path (e.g. props/chair)" },
                "type_file": { "type": "string", "description": "Group type_file contract (pixel, voxel, low_poly, mid_poly, high_poly, ultra_poly, character)" },
                "position": { "type": "array", "items": { "type": "number" }, "description": "Translation [x,y,z]" },
                "rotation_deg": { "type": "array", "items": { "type": "number" }, "description": "Euler rotation in degrees [rx,ry,rz]" },
                "scale": { "type": "array", "items": { "type": "number" }, "description": "Scale [sx,sy,sz]" },
                "space": { "type": "string", "enum": ["world", "local"], "description": "Transform coordinate space" },
                "visible": { "type": "boolean", "description": "Node visibility flag" },
                "tint": { "type": "array", "items": { "type": "number" }, "description": "RGBA tint [r,g,b,a]" },
                "metadata": { "type": "object", "description": "Arbitrary key/value metadata" },
                "summary_only": { "type": "boolean", "description": "Compact inspection output" },
                "include_bounds": { "type": "boolean", "description": "Include per-node world AABBs (inspect)" },
                "include_palette": { "type": "boolean", "description": "Include palette summary (inspect)" },
                "limit": { "type": "integer", "description": "Pagination limit (inspect)" },
                "offset": { "type": "integer", "description": "Pagination offset (inspect)" },
                "checkpoint": { "type": "string", "description": "Checkpoint name for scene diff" }
            }),
        ),
        grouped_tool(
            "scene_lighting",
            "Scene lighting, multi-light rigs, decals, sky/IBL environment, lookdev, post-processing, and Sumi-e NPR settings: `set_lighting`, `add_light`, `update_light`, `list_lights`, `add_decal`, `set_environment`, `set_lookdev`, `set_post_process`, `set_sumie_settings`, `apply_three_point_lighting`.",
            "Lighting, environment, decal, or post-process operation.",
            true,
            json!({
                "node_id": { "type": "integer", "description": "Target light/subject node ID" },
                "name": { "type": "string", "description": "Light or decal name" },
                "kind": { "type": "string", "description": "Light kind (point, spot, rim, directional)" },
                "position": { "type": "array", "items": { "type": "number" }, "description": "World position [x,y,z]" },
                "target": { "type": "array", "items": { "type": "number" }, "description": "Aim target [x,y,z]" },
                "color": { "type": "array", "items": { "type": "number" }, "description": "Linear RGB color [r,g,b]" },
                "intensity": { "type": "number", "description": "Light or effect intensity" },
                "range": { "type": "number", "description": "Point/spot light range in meters" },
                "azimuth_deg": { "type": "number", "description": "Key light azimuth angle in degrees" },
                "elevation_deg": { "type": "number", "description": "Key light elevation angle in degrees" },
                "preset": { "type": "string", "description": "Environment/lookdev/decal preset" },
                "exposure": { "type": "number", "description": "Post-process HDR exposure" },
                "bloom_enabled": { "type": "boolean", "description": "Enable HDR bloom" },
                "ssao_enabled": { "type": "boolean", "description": "Enable realtime SSAO" },
                "enabled": { "type": "boolean", "description": "Enable/disable light or decal" }
            }),
        ),
        grouped_tool(
            "scene_spatial",
            "Spatial queries, grounding, snapping, alignment, overlap detection, scattering, causal tracing, modular sockets, and environment dynamics: `raycast`, `snap_to_surface`, `ground_node`, `align_to_node`, `check_overlaps`, `scatter`, `causal_trace`, `causal_impact`, `snap_modular_socket`, `evaluate_environment_dynamics`.",
            "Spatial layout or analysis operation.",
            true,
            json!({
                "node_id": { "type": "integer", "description": "Subject node ID" },
                "target_node_id": { "type": "integer", "description": "Reference/target node ID" },
                "origin": { "type": "array", "items": { "type": "number" }, "description": "Ray origin [x,y,z]" },
                "direction": { "type": "array", "items": { "type": "number" }, "description": "Ray direction [dx,dy,dz]" },
                "max_distance": { "type": "number", "description": "Maximum raycast/snap distance" },
                "count": { "type": "integer", "description": "Scatter instance count" },
                "seed": { "type": "integer", "description": "Deterministic RNG seed" },
                "margin": { "type": "number", "description": "Clearance/overlap margin in meters" },
                "axis": { "type": "string", "description": "Alignment axis (x, y, z)" },
                "socket_name": { "type": "string", "description": "Modular socket identifier" }
            }),
        ),
        grouped_tool(
            "tessel_change",
            "Paginated transactional change engine, two-tier history, and batched tool execution: `apply` (default when `action` is omitted — executes `targets` with cursor/budget/dry_run/Delta-Journal rollback), `history` (pass `history_action`: inspect|undo|redo), and `batch` (`scene_batch` up to 512 chained calls with `$N.field`).",
            "Change engine operation ('apply' default when omitted, 'history', or 'batch').",
            false,
            json!({
                "targets": { "type": "array", "items": { "type": "object" }, "description": "Ordered tool calls for action='apply'" },
                "calls": { "type": "array", "maxItems": 512, "items": { "type": "object" }, "description": "Ordered tool calls for action='batch' (supports '$N.field' chaining)" },
                "dry_run": { "type": "boolean", "description": "Validate without mutating scene/disk" },
                "cursor": { "type": "integer", "description": "Pagination cursor offset (apply)" },
                "max_targets": { "type": "integer", "description": "Max targets per page (apply)" },
                "execution_deadline_ms": { "type": "integer", "description": "Soft time budget in ms (apply)" },
                "gpu_rebuild_budget": { "type": "integer", "description": "Max heavy rebuilds per page (apply)" },
                "session_id": { "type": "string", "description": "Paginated change session ID (apply)" },
                "continue_on_error": { "type": "boolean", "description": "Continue remaining calls on error (batch)" },
                "history_action": { "type": "string", "enum": ["inspect", "undo", "redo"], "description": "Sub-action when action='history' (default 'inspect')" },
                "group_path": { "type": "string", "description": "Optional group scope for history/apply" },
                "steps": { "type": "integer", "description": "Undo/redo step count (history)" },
                "limit": { "type": "integer", "description": "Max history entries to inspect" }
            }),
        ),
        // ---------------------------------------------------------------------
        // MG3: 5 Domain Tools (pixel, voxel, mesh_create, mesh_edit, mesh_material)
        // ---------------------------------------------------------------------
        grouped_tool(
            "pixel",
            "2D Pixel Canvas creation, layers, drawing primitives, animation frames, onion skinning, sprite sheet export, and voxel conversion: `create_canvas`, `resize_canvas`, `add_layer`, `draw`, `set_layer`, `set_onion_skin`, `flood_fill`, `draw_line`, `draw_rect`, `convert_to_voxel`, `add_frame`, `set_active_frame`, `set_fps`, `inspect`, `export_sprite_sheet`.",
            "Pixel canvas operation to execute.",
            true,
            json!({
                "node_id": { "type": "integer", "description": "Target PixelCanvas node ID" },
                "name": { "type": "string", "description": "Canvas or layer name" },
                "width": { "type": "integer", "description": "Canvas width in pixels (1..=4096)" },
                "height": { "type": "integer", "description": "Canvas height in pixels (1..=4096)" },
                "pixels": { "type": "array", "items": { "type": "object" }, "description": "Pixel edits [{x, y, palette_index}]" },
                "x": { "type": "integer", "description": "X pixel coordinate (Top-Left origin)" },
                "y": { "type": "integer", "description": "Y pixel coordinate (Top-Left origin)" },
                "x0": { "type": "integer", "description": "Start X (draw_line/draw_rect)" },
                "y0": { "type": "integer", "description": "Start Y (draw_line/draw_rect)" },
                "x1": { "type": "integer", "description": "End X (draw_line/draw_rect)" },
                "y1": { "type": "integer", "description": "End Y (draw_line/draw_rect)" },
                "palette_index": { "type": ["integer", "null"], "description": "Palette slot 1..=255 or null to erase" },
                "layer_index": { "type": "integer", "description": "0-based layer index" },
                "frame_index": { "type": "integer", "description": "0-based animation frame index" },
                "visible": { "type": "boolean", "description": "Layer visibility" },
                "opacity": { "type": "number", "description": "Layer opacity (0..=1)" },
                "mirror_x": { "type": "boolean", "description": "Horizontal symmetry" },
                "mirror_y": { "type": "boolean", "description": "Vertical symmetry" },
                "filled": { "type": "boolean", "description": "Fill rectangle interior (draw_rect)" },
                "fps": { "type": "number", "description": "Animation playback FPS" },
                "filename": { "type": "string", "description": "Output sprite sheet PNG filename" },
                "depth": { "type": "integer", "description": "Extrusion depth in voxels (convert_to_voxel)" }
            }),
        ),
        grouped_tool(
            "voxel",
            "3D Voxel Volume creation, sculpting, primitives, reading, slicing, volume ops, rigid rig auto-split, flipbook frame-swap, volumetric SDF cutout, `.vox` import/export, and Low-Poly conversion: `create_volume`, `set_voxels`, `inspect`, `read_voxels`, `sample_slice`, `import`, `export`, `fill_box`, `fill_ellipsoid`, `fill_cylinder`, `draw_line`, `flood_fill`, `replace_color`, `hollow`, `mirror_volume`, `rotate_90`, `split_by_rig`, `flipbook_add_frame`, `flipbook_set_frame`, `flipbook_set_fps`, `sdf_cutout`, `convert_to_lowpoly`.",
            "Voxel volume or volumetric SDF operation to execute.",
            true,
            merge_json_objects([
                json!({
                    "node_id": { "type": "integer", "description": "Target VoxelVolume node ID" },
                    "name": { "type": "string", "description": "Volume name" },
                    "voxels": { "type": "array", "items": { "type": "object" }, "description": "Voxel list [{x, y, z, palette_index}]" },
                    "min": { "type": "array", "items": { "type": "integer" }, "description": "Box or query min corner [x,y,z]" },
                    "max": { "type": "array", "items": { "type": "integer" }, "description": "Box or query max corner [x,y,z]" },
                    "hollow": { "type": "boolean", "description": "If true, fill only the 1-voxel outer shell (fill_box, fill_cylinder)" },
                    "center": { "type": "array", "items": { "type": "integer" }, "description": "Ellipsoid or cylinder base center [x,y,z]" },
                    "radii": { "type": "array", "items": { "type": "number" }, "description": "Ellipsoid radii [rx,ry,rz]" },
                    "radius": { "type": "number", "description": "Cylinder radius (>0) or 3D line brush radius (0..=8)" },
                    "height": { "type": "integer", "minimum": 1, "maximum": 256, "description": "Cylinder height in voxels (fill_cylinder)" },
                    "axis": { "type": "string", "enum": ["x", "y", "z"], "description": "Axis for sample_slice, fill_cylinder, mirror_volume, or rotate_90" },
                    "slice": { "type": "integer", "description": "Slice coordinate along axis (sample_slice)" },
                    "u_range": { "type": "array", "items": { "type": "integer" }, "description": "Optional [u_min, u_max] filter (sample_slice)" },
                    "v_range": { "type": "array", "items": { "type": "integer" }, "description": "Optional [v_min, v_max] filter (sample_slice)" },
                    "start": { "type": "array", "items": { "type": "integer" }, "description": "3D line start [x,y,z] (draw_line)" },
                    "end": { "type": "array", "items": { "type": "integer" }, "description": "3D line end [x,y,z] (draw_line)" },
                    "seed": { "type": "array", "items": { "type": "integer" }, "description": "3D flood fill seed [x,y,z] (flood_fill)" },
                    "palette_index": { "type": ["integer", "null"], "description": "Palette slot 1..=255 or null to carve/erase" },
                    "from_palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Source palette slot to replace (replace_color)" }
                }),
                json!({
                    "to_palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255, "description": "Target palette slot or null to erase (replace_color)" },
                    "thickness": { "type": "integer", "minimum": 1, "maximum": 8, "description": "Preserved outer shell wall thickness in voxels (hollow)" },
                    "copy": { "type": "boolean", "description": "Keep originals when mirroring (mirror_volume)" },
                    "pivot": { "type": "integer", "description": "Optional mirror reflection plane coordinate (mirror_volume)" },
                    "steps": { "type": "integer", "description": "Number of 90-degree turns (rotate_90, default 1)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50000, "description": "Maximum returned/modified voxels (read_voxels, sample_slice, flood_fill)" },
                    "mirror_x": { "type": "boolean", "description": "Mirror across X=0" },
                    "mirror_y": { "type": "boolean", "description": "Mirror across Y=0" },
                    "mirror_z": { "type": "boolean", "description": "Mirror across Z=0" },
                    "filename": { "type": "string", "description": "Relative .vox filename (import, export)" },
                    "method": { "type": "string", "enum": ["greedy", "dual_contouring", "laplacian"], "description": "Meshing method for convert_to_lowpoly (alias: mode)" },
                    "mode": { "type": "string", "enum": ["greedy", "dual_contouring", "laplacian"], "description": "Meshing mode for convert_to_lowpoly (alias: method)" },
                    "smooth_iterations": { "type": "integer", "minimum": 0, "maximum": 32, "description": "Taubin/Laplacian smoothing passes (convert_to_lowpoly)" },
                    "smooth_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Smoothing step strength lambda 0.0..=1.0 (convert_to_lowpoly)" },
                    "preserve_volume": { "type": "boolean", "description": "Use volume-preserving Taubin smoothing instead of shrinking Laplacian (convert_to_lowpoly)" },
                    "smooth_shading": { "type": "boolean", "description": "Enable smooth vertex normals on output mesh (convert_to_lowpoly)" },
                    "auto_smooth_angle_deg": { "type": "number", "minimum": 0.0, "maximum": 180.0, "description": "Optional auto-smooth dihedral angle threshold in degrees (convert_to_lowpoly)" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (convert_to_lowpoly)" },
                    "sharp_features": { "type": "boolean", "description": "Preserve sharp creases via QEF Dual Contouring (convert_to_lowpoly)" },
                    "qef_threshold": { "type": "number", "minimum": 0.0001, "maximum": 1.0, "description": "QEF singular-value threshold for sharp_features (convert_to_lowpoly)" },
                    "hide_source": { "type": "boolean", "description": "Hide original VoxelVolume after rigid bone split (split_by_rig)" },
                    "regions": { "type": "array", "items": { "type": "object" }, "description": "Explicit per-region bone overrides [{bone_id, min, max}] (split_by_rig)" },
                    "duplicate_current": { "type": "boolean", "description": "Copy active frame voxels into new flipbook frame (flipbook_add_frame)" },
                    "frame_index": { "type": "integer", "minimum": 0, "description": "0-based flipbook frame index (flipbook_set_frame)" },
                    "fps": { "type": "number", "minimum": 1.0, "maximum": 60.0, "description": "Flipbook playback FPS (flipbook_set_fps)" },
                    "looping": { "type": "boolean", "description": "Loop flipbook playback (flipbook_set_fps)" },
                    "kind": { "type": "string", "description": "Volumetric SDF cutout kind (box, cylinder_fraction, sphere_fraction, organic, thin_slit)" },
                    "resolution": { "type": "integer", "description": "Local SDF grid resolution (sdf_cutout)" }
                }),
            ]),
        ),
        grouped_tool(
            "mesh_create",
            "Create or import 3D meshes (primitives, terrain, lathe, extruded polygon, loft, raw geometry, curve tubes, sweeps, ribbons, billboards, surface deform/relief, blades, math curves, stairs, OBJ/GLB import): `primitive`, `terrain`, `lathe`, `extruded_polygon`, `loft`, `raw`, `curve_tube`, `sweep`, `ribbon`, `billboard`, `surface_deform`, `surface_relief`, `blade`, `math_curve`, `blondel_stairs`, `import`.",
            "Mesh creation or import operation.",
            true,
            json!({
                "name": { "type": "string", "description": "New mesh node name" },
                "kind": { "type": "string", "description": "Primitive kind (cube, plane, cylinder, cone, sphere, torus, capsule)" },
                "size": { "description": "Scalar size or [sx, sy, sz] dimensions" },
                "anchor": { "type": "string", "enum": ["bottom", "center", "top"], "description": "Vertical anchor (default 'bottom')" },
                "position": { "type": "array", "items": { "type": "number" }, "description": "World position [x,y,z]" },
                "rotation_deg": { "type": "array", "items": { "type": "number" }, "description": "Euler rotation in degrees [rx,ry,rz]" },
                "scale": { "type": "array", "items": { "type": "number" }, "description": "Scale [sx,sy,sz]" },
                "palette_index": { "type": "integer", "description": "Default palette slot (1..=255)" },
                "segments": { "type": "integer", "description": "Radial or curve segment count" },
                "vertices": { "type": "array", "description": "Raw vertex positions [[x,y,z], ...]" },
                "faces": { "type": "array", "description": "Raw face definitions" },
                "profile": { "type": "array", "description": "2D profile points for lathe/sweep" },
                "points": { "type": "array", "description": "2D/3D points for extruded_polygon, curve_tube, or ribbon" },
                "sections": { "type": "array", "description": "Cross-section rings for loft" },
                "depth": { "type": "number", "description": "Extrusion or terrain depth" },
                "width": { "type": "number", "description": "Terrain/ribbon/billboard width" },
                "height": { "type": "number", "description": "Billboard/stair height" },
                "filename": { "type": "string", "description": "Relative .glb/.obj filename for import" },
                "group_path": { "type": "string", "description": "Optional target studio group path" }
            }),
        ),
        grouped_tool(
            "mesh_edit",
            "Mesh geometry, topology, sculpting, CSG booleans, remeshing, modifiers, deformations, arrays, morph targets, and vertex/face editing (`subdivide_face`, `extrude_face`, `inset_face`, `list_vertices`, `translate_face`, `move_vertices`, `set_vertex`, `set_vertices`, `join`, `mirror`, `taper`, `bend`, `set_origin`, `apply_transform`, `weld_vertices`, `flip_normals`, `set_vertex_weights`, `clear_vertex_weights`, `morph_delta`, `morph_clear`, `morph_set_deltas`, `morph_set_weight`, `bevel`, `smooth_subdivide`, `decimate`, `proxy_cage_deform`, `cleanup`, `add_modifier`, `list_modifiers`, `remove_modifier`, `apply_modifiers`, `sculpt_stroke`, `array_linear`, `array_radial`, `loop_cut`, `displace_noise`, `boolean`, `bridge`, `engrave_knife_cut`, `deform_nonlinear`, `solidify_shell`, `apply_foliage_sway`, `fracture_voronoi`).",
            "Mesh geometry, topology, sculpt, or modifier operation.",
            true,
            json!({
                "node_id": { "type": "integer", "description": "Target LowPolyMesh node ID" },
                "other_node_id": { "type": "integer", "description": "Secondary mesh node ID (boolean, bridge, join)" },
                "node_ids": { "type": "array", "items": { "type": "integer" }, "description": "Multiple mesh node IDs (join)" },
                "face_index": { "type": "integer", "description": "Target face index" },
                "face_indices": { "type": "array", "items": { "type": "integer" }, "description": "Target face indices" },
                "vertex_id": { "type": "integer", "description": "Target vertex index" },
                "vertex_ids": { "type": "array", "items": { "type": "integer" }, "description": "Target vertex indices" },
                "delta": { "type": "array", "items": { "type": "number" }, "description": "3D offset [dx,dy,dz]" },
                "amount": { "type": "number", "description": "Bevel/inset/extrude/thickness amount" },
                "iterations": { "type": "integer", "description": "Subdivision or smoothing iterations" },
                "axis": { "type": "string", "description": "Operation axis (x, y, z)" },
                "mirror_x": { "type": "boolean", "description": "Enable X symmetry" },
                "operation": { "type": "string", "description": "CSG boolean op (union, difference, intersection) or mode" },
                "brush": { "type": "string", "description": "Sculpt brush (smooth, inflate, grab, crease, flatten, pinch, draw_sharp)" },
                "center": { "type": "array", "items": { "type": "number" }, "description": "Brush/deform center [x,y,z]" },
                "radius": { "type": "number", "description": "Brush/falloff radius" },
                "strength": { "type": "number", "description": "Sculpt/displace/deform strength" },
                "ratio": { "type": "number", "description": "Target triangle ratio (decimate)" },
                "threshold": { "type": "number", "description": "Weld distance threshold" },
                "name": { "type": "string", "description": "Morph target or modifier name" },
                "weight": { "type": "number", "description": "Morph weight (0..=1)" },
                "count": { "type": "integer", "description": "Array/fracture count" }
            }),
        ),
        grouped_tool(
            "mesh_material",
            "Mesh UV mapping, seams, auto-unwrap, 3D texture painting, paint layers, smart materials, PBR/NPR materials, map baking (AO/Curvature/GI/VAT), vertex colors, shading, inspection, topology validation, and preflight (`fill_texture`, `fill_smart_material`, `fill_pattern`, `load_texture`, `load_normal_map`, `clear_texture`, `bake_maps`, `bake_vat`, `layer_add`, `layer_set`, `layer_delete`, `layer_list`, `paint_spot`, `paint_line`, `paint_rect`, `paint_gradient`, `project_uvs`, `set_face_uvs`, `set_uv_seams`, `unwrap_auto`, `normalize_texel_density`, `analyze_curvature_uv`, `set_face_material`, `set_material`, `set_shading`, `set_npr_slot`, `set_vertex_colors`, `set_crease_edges`, `set_proxy_normals`, `inspect`, `validate_topology`, `preflight`).",
            "Mesh UV, texture, painting, baking, material, or inspection operation.",
            true,
            json!({
                "node_id": { "type": "integer", "description": "Target LowPolyMesh node ID" },
                "palette_index": { "type": "integer", "description": "Palette slot (1..=255)" },
                "filename": { "type": "string", "description": "Texture/normal map image path" },
                "roughness": { "type": "number", "description": "PBR roughness (0..=1)" },
                "metallic": { "type": "number", "description": "PBR metallic (0..=1)" },
                "emissive": { "type": "array", "items": { "type": "number" }, "description": "Emissive RGB [r,g,b]" },
                "emissive_intensity": { "type": "number", "description": "HDR emissive intensity (0..=20)" },
                "transmission": { "type": "number", "description": "Transmission factor (0..=1)" },
                "ior": { "type": "number", "description": "Index of refraction (1.0..=2.5)" },
                "smooth": { "type": "boolean", "description": "Smooth vs flat shading (set_shading)" },
                "alpha_mode": { "type": "string", "description": "Alpha mode (opaque, mask, blend)" },
                "slot": { "type": "string", "description": "NPR slot (matcap, hatching, face_sdf, etc.)" },
                "point": { "type": "array", "items": { "type": "number" }, "description": "3D paint hit point [x,y,z]" },
                "normal": { "type": "array", "items": { "type": "number" }, "description": "3D surface normal [nx,ny,nz]" },
                "radius": { "type": "number", "description": "Brush radius" },
                "opacity": { "type": "number", "description": "Brush or layer opacity (0..=1)" },
                "mirror_x": { "type": "boolean", "description": "Symmetrical X painting" },
                "maps": { "type": "array", "items": { "type": "string" }, "description": "Maps to bake (ao, curvature, thickness, normal, lightmap, vertex_gi)" },
                "texture_size": { "type": "integer", "description": "Texture resolution in pixels" },
                "angle_limit_deg": { "type": "number", "description": "Auto-unwrap island angle limit" },
                "layer_index": { "type": "integer", "description": "Paint layer index" },
                "name": { "type": "string", "description": "Layer or pattern/smart-material name" }
            }),
        ),
        // ---------------------------------------------------------------------
        // DP5 (CH-01): Dedicated Scene Animation Domain Tool (scene_anim)
        // ---------------------------------------------------------------------
        grouped_tool(
            "scene_anim",
            "Standalone non-rig scene animation clips (`SceneClip`) independent of `CharacterRig`: node TRS keyframes, visibility toggles, morph target weights, camera keyframes, event markers, and playback (`create_clip`, `update_clip`, `remove_clip`, `inspect_clip`, `set_active_clip`, `set_playback_time`, `set_node_keyframe`, `remove_node_keyframe`, `set_visibility_keyframe`, `remove_visibility_keyframe`, `set_morph_weight`, `remove_morph_weight`, `set_camera_keyframe`, `remove_camera_keyframe`, `add_event`, `remove_event`).",
            "Standalone scene animation clip, track keyframe, camera track, event, or playback operation.",
            true,
            json!({
                "clip_index": { "type": "integer", "minimum": 0, "description": "0-based scene clip index" },
                "clip_name": { "type": "string", "description": "Target scene clip name" },
                "name": { "type": "string", "description": "Clip or event name" },
                "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0, "description": "Clip duration in seconds" },
                "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0, "description": "Keyframe or playback timestamp in seconds" },
                "node_id": { "type": "integer", "minimum": 1, "description": "Target scene node ID" },
                "translation": { "type": "array", "items": { "type": "number" }, "description": "Local delta translation [dx,dy,dz]" },
                "rotation_deg": { "type": "array", "items": { "type": "number" }, "description": "Local delta Euler rotation [rx,ry,rz] degrees" },
                "scale": { "type": "array", "items": { "type": "number" }, "description": "Local scale multiplier [sx,sy,sz]" },
                "keyframes": { "type": "array", "items": { "type": "object" }, "description": "Bulk node transform keyframes for set_node_keyframe" },
                "interpolation": { "type": "string", "enum": ["linear", "step", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"], "description": "Keyframe easing curve" },
                "bezier": { "type": "array", "items": { "type": "number" }, "description": "Cubic bezier [p1x,p1y,p2x,p2y]" },
                "visible": { "type": "boolean", "description": "Visibility state for set_visibility_keyframe" },
                "target": { "description": "Morph target name (string) or camera orbit target [x,y,z] (array)" },
                "weight": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Morph target weight" },
                "yaw_deg": { "type": "number", "description": "Camera yaw angle in degrees (set_camera_keyframe)" },
                "pitch_deg": { "type": "number", "description": "Camera pitch angle in degrees (set_camera_keyframe)" },
                "distance": { "type": "number", "minimum": 0.05, "description": "Camera orbit distance (set_camera_keyframe)" },
                "payload": { "type": "string", "description": "Optional event payload string" },
                "event_index": { "type": "integer", "minimum": 0, "description": "0-based event index (remove_event)" },
                "looping": { "type": "boolean", "description": "Loop clip playback" },
                "stepped_fps": { "type": ["number", "null"], "description": "Optional stepped quantization FPS (null to disable)" },
                "playing": { "type": "boolean", "description": "Toggle live playback (set_playback_time)" },
                "activate": { "type": "boolean", "description": "Activate created clip" },
                "overwrite": { "type": "boolean", "description": "Overwrite existing clip with same name" }
            }),
        ),
        // ---------------------------------------------------------------------
        // MG4: 2 Domain Tools (character_rig, character_anim)
        // ---------------------------------------------------------------------
        grouped_tool(
            "character_rig",
            "Character skeleton, bones, biped/humanoid rig presets, node binding, skinning/weights, constraints, sockets, cloth/spring/rope physics, anatomical limits, balance evaluation, and rig import/export (`apply_biped_rig`, `add_bone`, `remove_bone`, `rename_bone`, `reparent_bone`, `list_bones`, `set_bone_rest_position`, `set_bone_scale`, `set_bone_properties`, `create_bone_grid`, `bind_node`, `set_node_bone_mask`, `set_node_skinned`, `inspect_weights`, `set_constraint`, `set_socket`, `apply_anatomical_limits`, `evaluate_balance`, `bake_cloth_wind`, `bake_spring_bones`, `simulate_rope_whip`, `export_rig`, `import_rig`).",
            "Character rigging, bone, skinning, or rig I/O operation.",
            true,
            json!({
                "preset": { "type": "string", "description": "Rig preset ('starter' 7-bone or 'humanoid' 19-bone)" },
                "bone_id": { "type": "integer", "description": "Target bone index" },
                "parent_id": { "type": ["integer", "null"], "description": "Parent bone index (null for root)" },
                "name": { "type": "string", "description": "Bone, socket, or rig template name" },
                "node_id": { "type": "integer", "description": "Mesh/prop node ID for bind/mask/skinned/inspect_weights" },
                "position": { "type": "array", "items": { "type": "number" }, "description": "Bone rest position [x,y,z]" },
                "scale": { "type": "array", "items": { "type": "number" }, "description": "Bone scale [sx,sy,sz]" },
                "skinned": { "type": "boolean", "description": "Enable/disable smooth skinning for node" },
                "bone_ids": { "type": "array", "items": { "type": "integer" }, "description": "Allowed bone indices for bone mask" },
                "deform": { "type": "boolean", "description": "Whether bone deforms skinned meshes" },
                "append": { "type": "boolean", "description": "Append multi-character rig without replacing existing bones" },
                "prefix": { "type": "string", "description": "Bone name prefix for multi-character rigs" },
                "offset": { "type": "array", "items": { "type": "number" }, "description": "World offset [x,y,z] for appended rig" },
                "filename": { "type": "string", "description": "Relative .tesselrig.json or .glb filename (export_rig/import_rig)" }
            }),
        ),
        grouped_tool(
            "character_anim",
            "Character skeleton animation clips, bone keyframes, pose/IK solving, pose presets, procedural gait/action clips, Mixamo retargeting, floor clamping, clip layers, parent switches, events, morph weights, and playback (`create_clip`, `update_clip`, `remove_clip`, `inspect_clip`, `set_active_clip`, `set_clip_layer`, `bake_clip_layers`, `set_clip_stepped_fps`, `clamp_clip_to_floor`, `generate_gait_clip`, `generate_action_clip` [pass `clip_action`], `retarget_mixamo`, `set_keyframe`, `remove_keyframe`, `set_parent_switch_keyframe`, `remove_parent_switch_keyframe`, `set_visibility_keyframe`, `remove_visibility_keyframe`, `set_morph_weight`, `remove_morph_weight`, `add_event`, `remove_event`, `set_bone_pose`, `reset_pose`, `sample_pose`, `pose_preset` [pass `preset_action`: save|apply|mirror|delete], `stick_gizmo_pose`, `snapshot_pose_to_keyframe`, `solve_ik`, `solve_chain_ik`, `clamp_to_floor`, `apply_foot_roll`, `set_playback_time`).",
            "Character animation clip, keyframe, Mixamo retarget, pose, IK, or playback operation.",
            true,
            json!({
                "clip_name": { "type": "string", "description": "Animation clip name" },
                "name": { "type": "string", "description": "Clip, preset, or event name" },
                "duration_secs": { "type": "number", "description": "Clip duration in seconds" },
                "time_secs": { "type": "number", "description": "Keyframe or playback timestamp in seconds" },
                "bone_id": { "type": "integer", "description": "Target bone index" },
                "node_id": { "type": "integer", "description": "Target scene/mesh node ID (parent switch, visibility, morph)" },
                "rotation_deg": { "type": "array", "items": { "type": "number" }, "description": "Bone rotation [pitch, yaw, roll] in degrees" },
                "translation": { "type": "array", "items": { "type": "number" }, "description": "Bone translation [x,y,z]" },
                "scale": { "type": "array", "items": { "type": "number" }, "description": "Scale [sx,sy,sz]" },
                "target": { "type": "array", "items": { "type": "number" }, "description": "IK end-effector target [x,y,z]" },
                "pole_target": { "type": "array", "items": { "type": "number" }, "description": "2-bone IK pole vector target [x,y,z]" },
                "interpolation": { "type": "string", "description": "Keyframe interpolation (linear, step, cubic_bezier)" },
                "preset_action": { "type": "string", "enum": ["save", "apply", "mirror", "delete"], "description": "Sub-action when action='pose_preset'" },
                "clip_action": { "type": "string", "enum": ["jump", "side_hop", "power_slide", "kinetic_strike", "landing_roll", "vault_mantle"], "description": "Dynamic action type when action='generate_action_clip'" },
                "tracks": { "type": "array", "items": { "type": "object" }, "description": "Mixamo bone tracks [{bone, keyframes}] for retarget_mixamo" },
                "source_clip_name": { "type": "string", "description": "Source clip name for retarget_mixamo" },
                "source_clip_index": { "type": "integer", "minimum": 0, "description": "Source clip index for retarget_mixamo" },
                "filename": { "type": "string", "description": "Relative .glb or .tesselrig.json Mixamo animation file for retarget_mixamo" },
                "height_scale": { "type": "number", "minimum": 0.01, "maximum": 100.0, "description": "Hip/root translation scale multiplier for retarget_mixamo (alias: hip_scale)" },
                "fps": { "type": "integer", "description": "Stepped or baked clip FPS" },
                "weight": { "type": "number", "description": "Morph target or clip layer weight" },
                "visible": { "type": "boolean", "description": "Visibility keyframe value" },
                "looping": { "type": "boolean", "description": "Clip loop flag" }
            }),
        ),
    ]
}
