use serde_json::{json, Value};

pub(super) fn scene_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "scene_set_mode",
            "description": "Switch the active Tessel workspace mode (pixel, voxel, poly, character).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["pixel", "voxel", "poly", "character"] }
                },
                "required": ["mode"]
            }
        }),
        json!({
            "name": "scene_inspect",
            "description": "List and inspect scene nodes, active palette colors (1..=255), and modular studio/ref groups (with precomputed world_aabb, type_file, zone_id, occluder_role, collision_profile). Supports parent_id, name_glob/node_name, group_path scoping, limit/offset pagination, include_bounds toggle (false skips per-node vertex/voxel AABB computation and relies on O(1) studio/ref world_aabb), summary_only compact mode, include_groups, and include_palette.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "parent_id": {
                        "type": ["integer", "null"],
                        "minimum": 1,
                        "description": "Filter nodes to direct children of this parent node_id (pass null for root-level nodes; omit to return all nodes)"
                    },
                    "name_glob": {
                        "type": "string",
                        "description": "Filter nodes by exact name or glob pattern (* and ?), e.g. 'House_*'"
                    },
                    "node_name": {
                        "type": "string",
                        "description": "Alias for name_glob"
                    },
                    "group_path": {
                        "type": "string",
                        "description": "Scope inspection to a specific modular studio/ref GroupPath (e.g. 'group-scene' or 'group-scenes/zona_f_showroom')"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Maximum number of nodes returned in this page (1..=500); enables paginated output with next_offset/has_more"
                    },
                    "offset": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "0-based start offset into the filtered node list for pagination (default 0)"
                    },
                    "include_bounds": {
                        "type": "boolean",
                        "description": "When false, skips per-node world_bounds computation and reads group world_aabb directly from studio/ref in O(1) (default true)"
                    },
                    "include_groups": {
                        "type": "boolean",
                        "description": "Include modular studio/ref group summaries with precomputed world_aabb and type_file (defaults to true when studio/ref entries exist)"
                    },
                    "summary_only": {
                        "type": "boolean",
                        "description": "When true, returns compact per-node summaries and omits verbose scene environment/lighting settings (default false)"
                    },
                    "include_palette": {
                        "type": "boolean",
                        "description": "When false, omits the palette array from the response to save context tokens (default true)"
                    }
                }
            }
        }),
        json!({
            "name": "palette_set_color",
            "description": "Add or update a color in the 255-slot palette (1..=255) using a built-in PBR preset ('stone_weathered', 'terracotta', 'dark_iron', 'organic_matte', 'water'), rgb [r,g,b], or hex '#RRGGBB'/'#RRGGBBAA', with optional alpha, roughness, metallic, HDR emissive (0..20), glass transmission (0..1), IOR (1.0..2.5), wrap/SSS, and Fresnel/noise dissolve.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "group_path": { "type": "string", "description": "Optional studio MainGroup path ('group-scenes/<main>') to write into a per-MainGroup namespaced palette instead of global palette" },
                    "preset": { "type": "string", "enum": ["stone_weathered", "terracotta", "dark_iron", "organic_matte", "water"], "description": "Optional built-in PBR material preset seeding color, name, and physical PBR/optical properties (explicit fields override preset)" },
                    "name": { "type": "string" },
                    "rgb": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 255 }, "minItems": 3, "maxItems": 3 },
                    "hex": { "type": "string" },
                    "alpha": { "type": "integer", "minimum": 0, "maximum": 255 },
                    "roughness": { "type": "number", "minimum": 0.05, "maximum": 1.0 },
                    "metallic": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "emissive": { "type": "number", "minimum": 0.0, "maximum": 20.0 },
                    "transmission": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Glass/dielectric transmission factor (0.0..=1.0, default 0.0)" },
                    "ior": { "type": "number", "minimum": 1.0, "maximum": 2.5, "description": "Index of Refraction (1.0..=2.5, default 1.5)" },
                    "thin_walled": { "type": "boolean", "description": "Render transmissive glass as a thin flat architectural pane without refraction warping (default false)" },
                    "wrap_sss_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Wrap lighting / cheap subsurface scattering strength (0.0..=1.0, default 0.0)" },
                    "sss_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Warm subsurface tint RGB [r,g,b] in 0.0..=1.0 (default [1.0, 0.35, 0.2])" },
                    "fresnel_fade_power": { "type": "number", "minimum": 0.0, "maximum": 8.0, "description": "Fresnel soft-edge alpha falloff power (0.0 = disabled, 0.0..=8.0)" },
                    "dissolve_noise_scale": { "type": "number", "minimum": 0.5, "maximum": 64.0, "description": "3D procedural dissolve noise scale (0.5..=64.0, default 6.0)" },
                    "dissolve_threshold": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Procedural noise dissolve clip threshold (0.0 = solid, 1.0 = fully dissolved)" }
                },
                "required": ["palette_index"]
            }
        }),
        json!({
            "name": "palette_set_material",
            "description": "Update PBR, optical, wrap/SSS, and Fresnel/noise dissolve material properties on an existing palette slot (1..=255) directly or from a built-in PBR preset without altering its base RGB color (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "group_path": { "type": "string", "description": "Optional studio MainGroup path ('group-scenes/<main>') targeting a per-MainGroup namespaced palette" },
                    "preset": { "type": "string", "enum": ["stone_weathered", "terracotta", "dark_iron", "organic_matte", "water"], "description": "Optional built-in PBR preset applied before explicit field overrides" },
                    "roughness": { "type": "number", "minimum": 0.05, "maximum": 1.0 },
                    "metallic": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "emissive": { "type": "number", "minimum": 0.0, "maximum": 20.0 },
                    "transmission": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "ior": { "type": "number", "minimum": 1.0, "maximum": 2.5 },
                    "thin_walled": { "type": "boolean" },
                    "wrap_sss_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "sss_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "fresnel_fade_power": { "type": "number", "minimum": 0.0, "maximum": 8.0 },
                    "dissolve_noise_scale": { "type": "number", "minimum": 0.5, "maximum": 64.0 },
                    "dissolve_threshold": { "type": "number", "minimum": 0.0, "maximum": 1.0 }
                },
                "required": ["palette_index"]
            }
        }),
        json!({
            "name": "palette_remap",
            "description": "Remap all voxel, poly mesh face, and pixel references from one palette index to another across the entire scene (undoable). Optionally removes the source slot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "to": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "remove_source": { "type": "boolean", "description": "Remove the 'from' palette slot after remapping (default false)" }
                },
                "required": ["from", "to"]
            }
        }),
        json!({
            "name": "palette_prune",
            "description": "Remove all unused palette slots that are not referenced by any voxel, poly mesh face, pixel canvas, or active_color (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "palette_list_presets",
            "description": "List all built-in PBR material presets ('stone_weathered', 'terracotta', 'dark_iron', 'organic_matte', 'water') with their physical hex, roughness, metallic, transmission, IOR, wrap/SSS, and recommended Smart Material noise parameters.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "scene_scenario",
            "description": "Manage non-destructive Studio Scenarios / Variants (Day, Sunset, Night, Rain, Damaged, Layout_A, custom) capturing lighting, sky/environment, post-process, per-group visibility, and per-group material overrides without duplicating geometry (undoable; list/apply/reset allowed in View Renderer mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["save", "apply", "list", "delete", "reset"], "description": "Scenario operation (default 'list')" },
                    "name": { "type": "string", "minLength": 1, "maxLength": 64, "description": "Scenario name (required for save/apply/delete)" },
                    "preset": { "type": "string", "enum": ["day", "sunset", "night", "rain"], "description": "Optional built-in lighting/sky preset to seed when action='save'" },
                    "capture_current": { "type": "boolean", "description": "Capture current scene lighting/environment/post-process into the scenario when action='save'" },
                    "apply": { "type": "boolean", "description": "Activate the scenario immediately after saving (default false)" },
                    "azimuth_deg": { "type": "number" },
                    "elevation_deg": { "type": "number" },
                    "key_intensity": { "type": "number", "minimum": 0.0, "maximum": 3.0 },
                    "ambient_intensity": { "type": "number", "minimum": 0.0, "maximum": 2.0 },
                    "exposure": { "type": "number", "minimum": 0.1, "maximum": 4.0 },
                    "fog_enabled": { "type": "boolean" },
                    "group_visibility": { "type": "object", "description": "Map of GroupPath -> bool visibility overrides" },
                    "group_material_overrides": { "type": "object", "description": "Map of GroupPath -> { color_tint, roughness_offset, wrap_sss_strength, dissolve_threshold }" }
                }
            }
        }),
        json!({
            "name": "scene_set_node_tint",
            "description": "Set or clear per-node color_tint [r,g,b] (0.0..=2.0) and roughness_offset (-1.0..=1.0) without duplicating palette slots (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the target node" },
                    "color_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 2.0 }, "minItems": 3, "maxItems": 3 },
                    "roughness_offset": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                    "reset": { "type": "boolean", "description": "Clear per-node tint and roughness offset back to identity" }
                }
            }
        }),
        json!({
            "name": "scene_set_node_shading",
            "description": "Configure per-node Wrap/SSS shading (wrap_sss_strength, sss_tint), Fresnel soft-edge alpha falloff (fresnel_fade_power), and 3D procedural noise dissolve (dissolve_noise_scale, dissolve_threshold), plus optional color_tint/roughness_offset or reset (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the target node" },
                    "wrap_sss_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "sss_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "fresnel_fade_power": { "type": "number", "minimum": 0.0, "maximum": 8.0 },
                    "dissolve_noise_scale": { "type": "number", "minimum": 0.5, "maximum": 64.0 },
                    "dissolve_threshold": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "color_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 2.0 }, "minItems": 3, "maxItems": 3 },
                    "roughness_offset": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                    "reset": { "type": "boolean", "description": "Clear per-node shading overrides back to identity" }
                }
            }
        }),
        json!({
            "name": "scene_delete_node",
            "description": "Delete a scene node by node_id or node_name (supports * / ? glob for bulk atomic deletion; Undo/Redo supported). Pass recursive=true to also delete all descendants atomically.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact node name or glob pattern (e.g. 'Debris_*')" },
                    "recursive": {
                        "type": "boolean",
                        "description": "When true, deletes matched node(s) and their descendant subtrees atomically (default false)"
                    }
                }
            }
        }),
        json!({
            "name": "scene_rename_node",
            "description": "Rename an existing scene node by node_id or node_name (supports Undo/Redo).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the node to rename" },
                    "name": { "type": "string", "minLength": 1 }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "scene_clear",
            "description": "Remove all nodes and reset the active character rig to start a clean empty scene (undoable as a single transaction).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "scene_batch",
            "description": "Execute up to 512 tool calls in one MCP request with automatic scene warnings (true coplanar face-overlap z_fighting, negative_scale, out_of_bounds) and optional AABB overlapping_bounds info. Each call accepts either { \"name\", \"arguments\" } or grouped { \"tool\", \"action\", \"arguments\" }. Supports \"$N.field\" placeholders, continue_on_error (partial commit), compact response mode, and dry_run validation + polygon delta preview.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "calls": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 512,
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string", "description": "Legacy or grouped tool name (alternative to 'tool')" },
                                "tool": { "type": "string", "description": "Grouped domain tool name (e.g. 'mesh_create') paired with 'action'" },
                                "action": { "type": "string", "description": "Action name when using grouped { \"tool\", \"action\", \"arguments\" } format" },
                                "arguments": { "type": "object" }
                            }
                        }
                    },
                    "continue_on_error": {
                        "type": "boolean",
                        "description": "When true, continues executing remaining calls if a call fails instead of rolling back the batch; failed calls are returned in 'errors' (default false)"
                    },
                    "compact": {
                        "type": "boolean",
                        "description": "When true, omits verbose per-call 'results' and returns only ok, count, succeeded, failed, created_node_ids, errors, and warnings (default false)"
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "When true, validates arguments, \"$N.field\" references, and estimates triangle/node delta on an isolated copy without mutating the scene, undo history, or disk (default false)"
                    },
                    "include_overlapping_bounds": {
                        "type": "boolean",
                        "description": "When true, also returns non-coplanar AABB overlap pairs in an 'overlapping_bounds' info array separate from coplanar 'z_fighting' warnings (default false)"
                    }
                },
                "required": ["calls"]
            }
        }),
        json!({
            "name": "tessel_change",
            "description": "Execute paginated, deadline-bounded, group-aware mutations across a .tessel or .tesselstudio scene with zero-clone Delta-Journal page rollback, strict type_file & View Renderer guards, max_targets (default 250, ceiling 500), execution_deadline_ms (default 2500ms), gpu_rebuild_budget (max 32 dirty refs/page), cursor/next_cursor pagination, server-side session_token for multi-thousand target batches (up to 16384), and dry_run preview. Each target accepts { \"name\", \"arguments\" } or grouped { \"tool\", \"action\", \"arguments\" }.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "targets": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 16384,
                        "description": "Ordered list of target tool calls executed in paginated slices (omit when resuming via 'session_token')",
                        "items": {
                            "type": "object",
                            "properties": {
                                "group_path": {
                                    "type": "string",
                                    "description": "Optional canonical modular GroupPath (e.g. 'group-scene' or 'group-scenes/zona_f/car')"
                                },
                                "name": { "type": "string", "description": "Legacy or grouped tool name (alternative to 'tool')" },
                                "tool": { "type": "string", "description": "Grouped domain tool name paired with 'action'" },
                                "action": { "type": "string", "description": "Action name when using grouped { \"tool\", \"action\", \"arguments\" } format" },
                                "arguments": { "type": "object" }
                            }
                        }
                    },
                    "session_token": {
                        "type": "string",
                        "description": "Opaque server-side pagination session token returned by an earlier tessel_change call; resumes remaining pages without re-sending 'targets'"
                    },
                    "persist_session": {
                        "type": "boolean",
                        "description": "When true (default whenever next_cursor is returned), stores 'targets' server-side under a workspace-isolated session_token; set false to disable session creation"
                    },
                    "cursor": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "0-based start index into 'targets' to resume a paginated tessel_change sequence (default 0)"
                    },
                    "max_targets": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                        "description": "Maximum targets processed in this page (default 250, hard ceiling 500)"
                    },
                    "execution_deadline_ms": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 30000,
                        "description": "Soft execution time budget in milliseconds; stops cleanly before tunnel timeout and returns next_cursor (default 2500)"
                    },
                    "gpu_rebuild_budget": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 32,
                        "description": "Maximum distinct dirty RenderRefEntry groups touched in this page (default 32, hard ceiling 32)"
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "When true, validates View Renderer lock, tool modes, paths, and type_file rules and previews affected groups/target counts without mutating scene, history, or disk (default false)"
                    },
                    "continue_on_error": {
                        "type": "boolean",
                        "description": "When true, records per-target errors and continues remaining targets in the current page instead of rolling back atomically (default false)"
                    },
                    "compact": {
                        "type": "boolean",
                        "description": "When true, omits verbose per-target 'results' array (default false)"
                    },
                    "include_overlapping_bounds": {
                        "type": "boolean",
                        "description": "When true, also returns non-coplanar AABB overlap pairs in an 'overlapping_bounds' info array separate from coplanar 'z_fighting' warnings (default false)"
                    }
                }
            }
        }),
        json!({
            "name": "tessel_change_history",
            "description": "Inspect or perform per-group / global undo and redo on the two-tier TesselChangeHistory (scene_change per group + global StudioGlobal/SceneBurst timeline). Read-only 'inspect' is allowed in View Renderer mode; 'undo'/'redo' respect ViewRendererReadOnly.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["inspect", "undo", "redo"],
                        "description": "Operation to perform (default 'inspect')"
                    },
                    "group_path": {
                        "type": "string",
                        "description": "Optional canonical GroupPath to filter inspection or isolate per-group undo/redo (omit for global history)"
                    },
                    "steps": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "description": "Number of turns to undo or redo (default 1, max 50)"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Maximum recent turns/blocks returned by 'inspect' (default 50, max 200)"
                    }
                }
            }
        }),
        json!({
            "name": "scene_create_group",
            "description": "Create an empty Group / folder node for organizing scene hierarchies (e.g. Trees, Grass, Props) and animating entire subtrees without bones. Exports as a standard glTF 2.0 parent node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Display name for the group node (default 'Group')" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "parent_node_id": { "type": ["integer", "null"], "minimum": 1 },
                    "parent_node_name": { "type": "string", "description": "Optional parent node name or unique glob pattern alternative to parent_node_id" }
                }
            }
        }),
        json!({
            "name": "scene_add_reference_plane",
            "description": "Add a 3D viewport reference image plane from a PNG/JPEG/WebP/TGA/TIFF/EXR image file inside exports/ or the active authorized workspace (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1, "description": "Non-empty display name for the reference plane" },
                    "path": { "type": "string", "minLength": 1, "description": "Relative path to a PNG/JPEG/WebP/TGA/TIFF/EXR image file inside exports/ or active workspace root" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World position [x, y, z] in meters (default [0, 0, 0])" },
                    "size": { "type": "array", "items": { "type": "number", "exclusiveMinimum": 0.0 }, "minItems": 2, "maxItems": 2, "description": "Plane dimensions [width, height] in meters (both > 0)" },
                    "opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Plane opacity in 0.0..=1.0 (default 0.5)" }
                },
                "required": ["name", "path", "size"]
            }
        }),
        json!({
            "name": "scene_set_node_keyframe",
            "description": "Animate any scene node's local TRS (position/rotation/scale delta relative to its base transform) directly in an animation clip WITHOUT needing any CharacterRig bones (prevents auto-skinning static props). Supports single keyframe OR bulk 'keyframes': [{ node_id, time_secs, translation?, rotation_deg?, scale?, interpolation? }, ...] in 1 atomic transaction. Works on meshes, voxels, and Group folders; exports as standard glTF 2.0 TRS channels.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the target node" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "translation": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local delta offset [dx, dy, dz] added to the node's base position (NOT absolute world coordinates; use [0,0,0] to stay at base position)" },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local Euler rotation [rx, ry, rz] in degrees using intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ)" },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "interpolation": { "type": "string", "enum": ["linear", "step", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"] },
                    "bezier": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4, "description": "Optional [p1x, p1y, p2x, p2y] control points when interpolation is 'cubic_bezier'" },
                    "keyframes": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 2048,
                        "description": "Optional bulk list of per-node TRS keyframes to upsert atomically into the target clip",
                        "items": {
                            "type": "object",
                            "properties": {
                                "node_id": { "type": "integer", "minimum": 1 },
                                "node_name": { "type": "string" },
                                "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                                "translation": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Delta offset [dx, dy, dz] added to the node's base position (NOT absolute world coordinates; use [0,0,0] to stay at base position)" },
                                "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "interpolation": { "type": "string", "enum": ["linear", "step", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"] },
                                "bezier": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 }
                            },
                            "required": ["time_secs"]
                        }
                    }
                }
            }
        }),
        json!({
            "name": "scene_remove_node_keyframe",
            "description": "Remove a scene node TRS keyframe matching time_secs (within 1ms) from an animation clip.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the target node" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 }
                },
                "required": ["time_secs"]
            }
        }),
        json!({
            "name": "scene_set_node_transform",
            "description": "Set a node's local position/rotation_deg/scale (relative to its parent; equal to world space for root nodes) OR apply relative delta_position/delta_rotation_deg/delta_scale (in 'world' default or 'local' space). All Euler rotations use intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ) in degrees [pitch_x, yaw_y, roll_z]. Supports node_id or node_name (including * / ? glob for atomic bulk transforms). Pass dry_run=true to preview without mutating.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact node name or glob pattern (e.g. 'House_*') for bulk transform" },
                    "space": { "type": "string", "enum": ["world", "local"], "description": "Coordinate space for relative delta_position and delta_rotation_deg only (default 'world'; absolute position/rotation_deg/scale are always local to parent)" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Absolute local position [x, y, z] relative to parent (world space when unparented)" },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Absolute local Euler rotation [rx, ry, rz] in degrees using intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ)" },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Absolute local non-zero scale [sx, sy, sz]" },
                    "delta_position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Relative translation offset [dx, dy, dz] applied in 'space' ('world' default or 'local')" },
                    "delta_rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Relative intrinsic XYZ Euler rotation offset [dpitch_x, dyaw_y, droll_z] in degrees applied in 'space'" },
                    "delta_scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Relative additive local scale offset [dsx, dsy, dsz]" },
                    "dry_run": { "type": "boolean", "description": "When true, previews resulting transform, orientation vectors, and bounds without mutating the scene or undo history (default false)" }
                }
            }
        }),
        json!({
            "name": "scene_set_parent",
            "description": "Parent or group child node(s) (by node_id or node_name/glob) under parent_node_id / parent_node_name (or null to unparent). Glob expansion automatically skips the target parent (and its ancestors) to prevent accidental cycles; pass 'exclude_pattern' to omit additional matches. Returns matched node IDs, names, and count.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact node name or glob pattern (e.g. 'Pillar_*')" },
                    "exclude_pattern": { "type": "string", "description": "Optional exact name or glob pattern (* / ?) excluded from matched nodes" },
                    "parent_node_id": { "type": ["integer", "null"] },
                    "parent_node_name": { "type": ["string", "null"], "description": "Unique name of the parent node" }
                }
            }
        }),
        json!({
            "name": "scene_set_lighting",
            "description": "Configure studio directional key light direction (azimuth_deg, elevation_deg) and 3-point lighting & shadow intensities (shadow_strength, key_light_color, key_intensity, ambient_intensity, fill_intensity, rim_intensity; undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "azimuth_deg": { "type": "number" },
                    "elevation_deg": { "type": "number", "minimum": 5.0, "maximum": 85.0 },
                    "shadow_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "key_light_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "key_intensity": { "type": "number", "minimum": 0.0, "maximum": 3.0 },
                    "ambient_intensity": { "type": "number", "minimum": 0.0, "maximum": 2.0 },
                    "fill_intensity": { "type": "number", "minimum": 0.0, "maximum": 2.0 },
                    "rim_intensity": { "type": "number", "minimum": 0.0, "maximum": 2.0 },
                    "reset": { "type": "boolean", "description": "Reset lighting intensities/colors to defaults before applying overrides" }
                }
            }
        }),
        json!({
            "name": "scene_add_light",
            "description": "Add a local/accent light node ('point', 'spot', or 'rim') to the scene graph with physical attenuation, color/intensity, optional aiming via direction/target/rotation_deg, and optional parenting (undoable; up to 64 scene light nodes, top 16 active in shader).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Display name for the light node (defaults to 'Point Light', 'Spot Light', or 'Rim Light')" },
                    "kind": { "type": "string", "enum": ["point", "spot", "rim"], "description": "Light type: omnidirectional 'point', directional cone 'spot', or directional grazing 'rim' (default 'point')" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local position [x, y, z] in meters (default [0, 2, 0])" },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local Euler XYZ rotation in degrees (spot/rim emit along local -Z)" },
                    "direction": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space emission direction vector [dx, dy, dz] for spot/rim (alternative to rotation_deg/target)" },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space target point [tx, ty, tz] to aim the light toward from its position (alternative to rotation_deg/direction)" },
                    "color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Light sRGB color [r, g, b] in 0.0..=1.0 (default [1, 1, 1])" },
                    "hex": { "type": "string", "description": "Optional '#RRGGBB' sRGB hex color alternative to 'color'" },
                    "intensity": { "type": "number", "minimum": 0.0, "maximum": 50.0, "description": "Light radiance intensity (0.0..=50.0)" },
                    "range": { "type": "number", "minimum": 0.05, "maximum": 500.0, "description": "Attenuation cutoff radius in meters for 'point' and 'spot' lights (0.05..=500.0)" },
                    "inner_cone_deg": { "type": "number", "minimum": 0.0, "maximum": 89.0, "description": "Inner full-brightness half-cone angle in degrees for 'spot' lights (<= outer_cone_deg)" },
                    "outer_cone_deg": { "type": "number", "minimum": 1.0, "maximum": 89.5, "description": "Outer cutoff half-cone angle in degrees for 'spot' lights (1.0..=89.5)" },
                    "enabled": { "type": "boolean", "description": "Whether this light emits radiance (default true)" },
                    "parent_node_id": { "type": ["integer", "null"], "minimum": 1 },
                    "parent_node_name": { "type": "string", "description": "Optional parent node name or unique glob pattern alternative to parent_node_id" }
                }
            }
        }),
        json!({
            "name": "scene_update_light",
            "description": "Update an existing scene light node's kind, color/hex, intensity, range, cone angles, enabled/visible flags, or transform/aiming (position, rotation_deg, direction, target) by node_id or node_name in 1 atomic undoable step.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the target light node" },
                    "kind": { "type": "string", "enum": ["point", "spot", "rim"] },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "direction": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "hex": { "type": "string", "description": "Optional '#RRGGBB' sRGB hex color alternative to 'color'" },
                    "intensity": { "type": "number", "minimum": 0.0, "maximum": 50.0 },
                    "range": { "type": "number", "minimum": 0.05, "maximum": 500.0 },
                    "inner_cone_deg": { "type": "number", "minimum": 0.0, "maximum": 89.0 },
                    "outer_cone_deg": { "type": "number", "minimum": 1.0, "maximum": 89.5 },
                    "enabled": { "type": "boolean" },
                    "visible": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "scene_list_lights",
            "description": "List scene light nodes (point/spot/rim) with world position, world direction, attenuation/cone parameters, visibility, and shader active slot status (bounded top 16 active lights). Supports optional kind, enabled_only, and name_glob filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["point", "spot", "rim"], "description": "Optional filter by light kind" },
                    "enabled_only": { "type": "boolean", "description": "When true, returns only lights that are enabled and effectively visible (default false)" },
                    "name_glob": { "type": "string", "description": "Optional exact name or glob pattern (* and ?) filter" }
                }
            }
        }),
        json!({
            "name": "scene_add_decal",
            "description": "Add a screen-space depth-projected Decal node ('crack', 'moss', 'stain', or 'custom') to project surface weathering details onto underlying meshes/voxels with zero z-fighting (undoable; up to 256 decal nodes, 64 active per frame).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Display name for the decal node (defaults to 'Crack Decal', 'Moss Decal', 'Stain Decal', or 'Decal')" },
                    "preset": { "type": "string", "enum": ["crack", "moss", "stain", "custom"], "description": "Built-in procedural weathering preset (default 'crack')" },
                    "texture_id": { "type": "string", "description": "Optional texture ID or preset name ('crack', 'moss', 'stain', or custom asset identifier)" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local position [x, y, z] in meters (default [0, 0, 0])" },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local Euler XYZ rotation in degrees (projects along local -Z)" },
                    "normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space outward surface normal [nx, ny, nz] (e.g. from scene_raycast) to align the decal flush onto a surface (alternative to rotation_deg)" },
                    "box_extents": { "type": "array", "items": { "type": "number", "minimum": 0.01, "maximum": 100.0 }, "minItems": 3, "maxItems": 3, "description": "Projection box half-extents [hx, hy, hz] in meters (default preset-tuned, e.g. [0.5, 0.5, 0.25])" },
                    "color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Optional sRGB tint color [r, g, b] in 0.0..=1.0" },
                    "hex": { "type": "string", "description": "Optional '#RRGGBB' sRGB hex color alternative to 'color'" },
                    "opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Decal opacity multiplier (0.0..=1.0, default 0.85)" },
                    "blend_mode": { "type": "string", "enum": ["alpha", "multiply", "additive"], "description": "Screen-space compositing blend mode (default 'alpha', or 'multiply' for 'stain')" },
                    "normal_fade": { "type": "number", "minimum": 0.0, "maximum": 0.99, "description": "Grazing-angle normal fade cutoff preventing edge stretching (0.0..=0.99, default 0.25)" },
                    "seed": { "type": "integer", "minimum": 0, "description": "Deterministic procedural variation seed (default 0)" },
                    "enabled": { "type": "boolean", "description": "Whether this decal renders (default true)" },
                    "parent_node_id": { "type": ["integer", "null"], "minimum": 1 },
                    "parent_node_name": { "type": "string", "description": "Optional parent node name or unique glob pattern alternative to parent_node_id" }
                }
            }
        }),
        json!({
            "name": "scene_set_environment",
            "description": "Configure viewport background mode/colors (or preset dark_studio/slate/neutral_gray/washi_paper), procedural sky preset/horizon/zenith/sun glow, Sky/HDRI IBL & Cubemap Reflection Probe, Real-Time Planar Reflections, Hemisphere sky-ground bounce light, and studio ground/directional shadow settings (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "preset": { "type": "string", "enum": ["dark_studio", "slate", "neutral_gray", "washi_paper"] },
                    "background_mode": { "type": "string", "enum": ["solid", "gradient", "checkerboard", "sky"] },
                    "background_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "background_secondary_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "sky_preset": { "type": "string", "enum": ["morning", "daylight", "afternoon", "sunset", "night", "custom"] },
                    "sky_horizon_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "sky_zenith_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "sky_sun_glow": { "type": "number", "minimum": 0.0, "maximum": 2.0, "description": "Procedural sky sun disc & atmospheric glow intensity (0.0..=2.0, default 0.35)" },
                    "ibl_enabled": { "type": "boolean", "description": "Enable procedural Sky/HDRI IBL diffuse & specular environment reflections (default true)" },
                    "ibl_intensity": { "type": "number", "minimum": 0.0, "maximum": 3.0, "description": "Procedural Sky/HDRI IBL intensity multiplier (0.0..=3.0, default 0.45)" },
                    "ibl_rotation_deg": { "type": "number", "minimum": -360.0, "maximum": 360.0, "description": "Azimuthal Y-axis rotation of the IBL environment map in degrees (-360..=360, default 0.0)" },
                    "reflection_probe_enabled": { "type": "boolean", "description": "Enable prefiltered HDR Sky/Environment Cubemap reflection probe on metals & glossy surfaces (default true)" },
                    "reflection_probe_intensity": { "type": "number", "minimum": 0.0, "maximum": 3.0, "description": "Cubemap reflection probe intensity multiplier (0.0..=3.0, default 1.0)" },
                    "planar_reflection_enabled": { "type": "boolean", "description": "Enable real-time horizontal planar reflections for water and glossy floors (default false)" },
                    "planar_reflection_height": { "type": "number", "minimum": -1000.0, "maximum": 1000.0, "description": "World-space Y elevation of the horizontal planar reflection plane (default 0.0)" },
                    "planar_reflection_intensity": { "type": "number", "minimum": 0.0, "maximum": 2.0, "description": "Planar reflection blend strength on upward-facing smooth surfaces (0.0..=2.0, default 0.85)" },
                    "planar_reflection_roughness_cutoff": { "type": "number", "minimum": 0.05, "maximum": 1.0, "description": "Maximum surface roughness receiving planar reflections (0.05..=1.0, default 0.45)" },
                    "hemisphere_sky_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Hemisphere light upper sky bounce sRGB color [r, g, b] (0.0..=1.0)" },
                    "hemisphere_ground_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Hemisphere light lower ground bounce sRGB color [r, g, b] (0.0..=1.0)" },
                    "hemisphere_intensity": { "type": "number", "minimum": 0.0, "maximum": 3.0, "description": "Hemisphere sky-ground bounce intensity multiplier (0.0..=3.0, default 1.0)" },
                    "show_ground_shadow": { "type": "boolean" },
                    "ground_shadow_opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "pedestal_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "shadow_softness": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Directional shadow PCF/Poisson penumbra softness radius (0.0=crisp, 1.0=default, up to 4.0=soft)" },
                    "shadow_bias": { "type": "number", "minimum": 0.0, "maximum": 0.02, "description": "Additional directional shadow depth bias to prevent shadow acne (default 0.0005)" },
                    "shadow_normal_bias": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Normal-offset shadow bias multiplier to prevent peter-panning (default 1.0)" },
                    "reset": { "type": "boolean", "description": "Reset all environment settings to Dark Studio defaults before applying overrides" }
                }
            }
        }),
        json!({
            "name": "viewport_set_background",
            "description": "Configure viewport background mode (solid/gradient/checkerboard/sky), studio or time-of-day sky presets (morning/daylight/afternoon/sunset/night/custom), primary/secondary colors, sky horizon/zenith colors, and sun glow intensity (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["solid", "gradient", "checkerboard", "sky"] },
                    "preset": { "type": "string", "enum": ["dark_studio", "slate", "neutral_gray", "washi_paper"] },
                    "sky_preset": { "type": "string", "enum": ["morning", "daylight", "afternoon", "sunset", "night", "custom"] },
                    "color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Primary background sRGB color [r, g, b] (0.0..=1.0)" },
                    "secondary_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Secondary background sRGB color [r, g, b] for gradient top or checkerboard alt (0.0..=1.0)" },
                    "sky_horizon_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "sky_zenith_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "sky_sun_glow": { "type": "number", "minimum": 0.0, "maximum": 2.0, "description": "Procedural sky sun disc & atmospheric glow intensity (0.0..=2.0, default 0.35)" },
                    "reset": { "type": "boolean", "description": "Reset viewport background fields to Dark Studio defaults before applying overrides" }
                }
            }
        }),
        json!({
            "name": "scene_select_node",
            "description": "Select an active scene node by node_id or node_name (or omit/pass null to clear selection).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": ["integer", "null"], "minimum": 1 },
                    "node_name": { "type": ["string", "null"], "description": "Exact name or unique glob pattern of the node to select" }
                }
            }
        }),
        json!({
            "name": "scene_create_clip",
            "description": "Create a new empty animation clip for node TRS or character animations (works even before any bones or character rig exist). Pass overwrite=true to replace an existing clip with the same name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "activate": { "type": "boolean" },
                    "overwrite": { "type": "boolean", "description": "When true, replaces an existing clip with the same name (default false)" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "scene_duplicate_node",
            "description": "Duplicate a scene node by node_id or node_name (mesh/voxel/pixel payload plus material, inheriting rig bindings). Defaults to a +0.5 X offset unless position is provided; supports optional position, rotation_deg, and scale in one atomic call. Selects the copy.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the node to duplicate" },
                    "name": { "type": "string" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                }
            }
        }),
        json!({
            "name": "scene_instance_node",
            "description": "Create linked shared-mesh instance(s) of a Poly node (Phase D3b). Default mode 'instance' appends GPU/glTF-instanced transforms to SceneState::mesh_instances (1 draw call, edits to the master mesh update all instances, exported as shared glTF mesh nodes); mode 'linked_node' creates a separate named Outliner node sharing the same Arc<PolyMesh> until edited. Supports single placement (position/rotation_deg/scale), batch 'transforms', 'replace', 'clear', and 'space' ('parent' default or 'local'). Undoable.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the source Poly node" },
                    "mode": { "type": "string", "enum": ["instance", "linked_node"], "description": "Instancing mode: 'instance' (default, GPU/glTF shared-mesh instances on the master node) or 'linked_node' (named Outliner node sharing the same mesh)" },
                    "space": { "type": "string", "enum": ["parent", "local"], "description": "Coordinate space for 'instance' placements: 'parent' (default, same space as node transform) or 'local' (offset relative to master node)" },
                    "name": { "type": "string", "description": "Optional node name when mode is 'linked_node'" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "transforms": {
                        "type": "array",
                        "maxItems": 512,
                        "description": "Optional batch list of instance placements ({ position?, rotation_deg?, scale? })",
                        "items": {
                            "type": "object",
                            "properties": {
                                "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                            }
                        }
                    },
                    "replace": { "type": "boolean", "description": "When true in 'instance' mode, replaces existing extra instances instead of appending (default false)" },
                    "clear": { "type": "boolean", "description": "When true in 'instance' mode, removes all extra instances from the node (default false)" }
                }
            }
        }),
        json!({
            "name": "scene_set_node_visibility",
            "description": "Show or hide scene node(s) by node_id or node_name (supports * / ? glob; undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact node name or glob pattern" },
                    "visible": { "type": "boolean" }
                },
                "required": ["visible"]
            }
        }),
        json!({
            "name": "scene_set_node_metadata",
            "description": "Attach glTF extras key-value metadata and/or a collision hull (box/capsule/none) to a scene node by node_id or node_name (v5.8).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the target node" },
                    "extras": { "type": "object", "additionalProperties": { "type": "string" } },
                    "collision_shape": { "type": "string", "enum": ["box", "capsule", "none"] },
                    "half_extents": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "radius": { "type": "number", "minimum": 0.01 },
                    "height": { "type": "number", "minimum": 0.01 }
                }
            }
        }),
        json!({
            "name": "scene_set_lookdev",
            "description": "Configure Look-Dev environment preset (daylight/night/indoor/sunset), Sky/HDRI IBL reflections & Hemisphere light bounce, save a camera bookmark, or tune NPR look parameters (v5.9/C1a).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "preset": { "type": "string", "enum": ["daylight", "night", "indoor", "sunset"] },
                    "sky_preset": { "type": "string", "enum": ["morning", "daylight", "afternoon", "sunset", "night", "custom"], "description": "Optional procedural sky/IBL preset synchronizing horizon, zenith, hemisphere, and IBL colors" },
                    "sky_horizon_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "sky_zenith_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "sky_sun_glow": { "type": "number", "minimum": 0.0, "maximum": 2.0 },
                    "ibl_enabled": { "type": "boolean", "description": "Enable procedural Sky/HDRI IBL diffuse & specular reflections (default true)" },
                    "ibl_intensity": { "type": "number", "minimum": 0.0, "maximum": 3.0, "description": "Procedural Sky/HDRI IBL intensity multiplier (0.0..=3.0, default 0.45)" },
                    "ibl_rotation_deg": { "type": "number", "minimum": -360.0, "maximum": 360.0, "description": "Azimuthal Y-axis rotation of the IBL environment map in degrees (-360..=360, default 0.0)" },
                    "hemisphere_sky_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Hemisphere light upper sky bounce sRGB color [r, g, b] (0.0..=1.0)" },
                    "hemisphere_ground_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Hemisphere light lower ground bounce sRGB color [r, g, b] (0.0..=1.0)" },
                    "hemisphere_intensity": { "type": "number", "minimum": 0.0, "maximum": 3.0, "description": "Hemisphere sky-ground bounce intensity multiplier (0.0..=3.0, default 1.0)" },
                    "bookmark_name": { "type": "string" },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "yaw": { "type": "number" },
                    "pitch": { "type": "number" },
                    "distance": { "type": "number", "minimum": 0.25 },
                    "hatching_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "bloom_strength": { "type": "number", "minimum": 0.0, "maximum": 2.0 },
                    "msaa_samples": { "type": "integer", "enum": [1, 4] }
                }
            }
        }),
        json!({
            "name": "scene_set_post_process",
            "description": "Configure Cinematic HDR post-processing (Real-Time SSAO, Dual-Kawase Bloom, Bloom Radius, Exposure, ACES Filmic tone mapping, Color Grading contrast/saturation/split-toning, Vignette, Depth of Field, optional NPR opt-in) and Forward Distance/Height Atmospheric Fog (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ssao_enabled": { "type": "boolean", "description": "Enable real-time Screen-Space Ambient Occlusion (automatically bypassed in Draft and Structural Clay modes)" },
                    "ssao_radius": { "type": "number", "minimum": 0.05, "maximum": 5.0 },
                    "ssao_intensity": { "type": "number", "minimum": 0.0, "maximum": 4.0 },
                    "ssao_bias": { "type": "number", "minimum": 0.0, "maximum": 0.5 },
                    "bloom_enabled": { "type": "boolean" },
                    "bloom_threshold": { "type": "number", "minimum": 0.0, "maximum": 10.0 },
                    "bloom_intensity": { "type": "number", "minimum": 0.0, "maximum": 4.0 },
                    "bloom_radius": { "type": "number", "minimum": 0.25, "maximum": 4.0 },
                    "allow_post_process_in_npr": { "type": "boolean", "description": "When true, applies SSAO/Bloom/Exposure/ACES/Grading/DoF in NPR Sumi-e mode instead of bypassing (default false)" },
                    "exposure": { "type": "number", "minimum": 0.05, "maximum": 8.0 },
                    "aces_enabled": { "type": "boolean" },
                    "contrast": { "type": "number", "minimum": 0.5, "maximum": 2.0, "description": "Post-tonemap contrast multiplier around mid-gray (0.5..=2.0, default 1.0)" },
                    "saturation": { "type": "number", "minimum": 0.0, "maximum": 2.0, "description": "Post-tonemap saturation multiplier (0.0=grayscale, 1.0=default, 2.0=vibrant)" },
                    "shadow_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Split-toning shadow tint sRGB color [r, g, b] (default [1, 1, 1])" },
                    "highlight_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Split-toning highlight tint sRGB color [r, g, b] (default [1, 1, 1])" },
                    "vignette_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Radial corner vignette darkening strength (0.0=off, 1.0=strong)" },
                    "dof_enabled": { "type": "boolean", "description": "Enable lightweight depth-aware Depth of Field blur (automatically bypassed in Draft and Structural Clay modes)" },
                    "dof_focus_distance": { "type": "number", "minimum": 0.1, "maximum": 500.0, "description": "Depth of Field focal plane distance from camera in world meters (default 8.0)" },
                    "dof_aperture": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Depth of Field normalized aperture / blur strength (0.0..=1.0, default 0.35)" },
                    "fog_enabled": { "type": "boolean" },
                    "fog_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "fog_density": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "fog_start": { "type": "number", "minimum": 0.0, "maximum": 5000.0 },
                    "fog_height_falloff": { "type": "number", "minimum": 0.0, "maximum": 5.0 }
                }
            }
        }),
        json!({
            "name": "scene_set_sumie_settings",
            "description": "Configure NPR Sumi-e ink-wash style parameters (outline width, paper grain, grain scale, band thresholds, ink rim strength & power, specular step, outline distance scale, ink color, or reset to defaults; undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "outline_width": { "type": "number", "minimum": 0.0, "maximum": 0.06 },
                    "paper_grain": { "type": "number", "minimum": 0.0, "maximum": 0.25 },
                    "paper_grain_scale": { "type": "number", "minimum": 2.0, "maximum": 120.0 },
                    "ink_rim_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "ink_rim_power": { "type": "number", "minimum": 0.5, "maximum": 8.0 },
                    "specular_strength": { "type": "number", "minimum": 0.0, "maximum": 0.6 },
                    "band_thresholds": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 2, "maxItems": 2, "description": "Two ascending shading band cutoffs [low, high] in 0.0..=1.0 (default [0.22, 0.58])" },
                    "outline_distance_scale": { "type": "number", "minimum": 0.0, "maximum": 0.5, "description": "Camera-distance outline scaling factor (0.0 = constant world-space width, default 0.08)" },
                    "ink_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "reset": { "type": "boolean", "description": "Reset all Sumi-e style settings to defaults before applying any overrides" }
                }
            }
        }),
        json!({
            "name": "scene_raycast",
            "description": "Cast a world-space ray against visible 3D meshes and voxel volumes, returning the closest hit point, outward world normal, distance, node_id, and face_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "origin": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "direction": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_distance": { "type": "number", "minimum": 0.001, "maximum": 100000.0 },
                    "node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 } },
                    "node_name": { "type": "string", "description": "Optional exact name or glob pattern to restrict raycast targets" },
                    "ignore_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 } },
                    "ignore_node_name": { "type": "string", "description": "Optional exact name or glob pattern to exclude from raycast" },
                    "include_hidden": { "type": "boolean" }
                },
                "required": ["origin", "direction"]
            }
        }),
        json!({
            "name": "scene_snap_to_surface",
            "description": "Snap a scene node flush onto the first surface hit along a ray direction (default downward [0,-1,0]), with optional clearance offset and surface-normal alignment (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string" },
                    "target_node_id": { "type": "integer", "minimum": 1 },
                    "target_node_name": { "type": "string" },
                    "target_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 } },
                    "target_node_glob": { "type": "string" },
                    "origin": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "direction": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_distance": { "type": "number", "minimum": 0.001, "maximum": 100000.0 },
                    "offset": { "type": "number", "description": "Clearance offset along hit normal in meters (default 0.0)" },
                    "align_normal": { "type": "boolean", "description": "Align node +Y axis to surface hit normal (default false)" },
                    "dry_run": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "scene_ground_node",
            "description": "Drop scene node(s) (by node_id or node_name/glob) so their world bounding box bottom rests flush on target_y (default 0.0) or onto surface_node_ids/surface_node_name terrain (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or glob pattern (e.g. 'House_*') to ground multiple nodes atomically" },
                    "target_y": { "type": "number", "description": "Target floor elevation when no surface_node_ids are specified (default 0.0)" },
                    "surface_node_id": { "type": "integer", "minimum": 1 },
                    "surface_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 } },
                    "surface_node_name": { "type": "string" },
                    "margin": { "type": "number", "description": "Optional vertical clearance above ground in meters (default 0.0)" },
                    "dry_run": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "scene_align_to_node",
            "description": "Place a scene node flush against a cardinal side (+x/-x/+y/-y/+z/-z or top/bottom/left/right/front/back) of a reference node with optional margin and orthogonal center-axis alignment (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string" },
                    "reference_node_id": { "type": "integer", "minimum": 1 },
                    "reference_node_name": { "type": "string" },
                    "side": {
                        "type": "string",
                        "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "left", "right", "front", "back"]
                    },
                    "margin": { "type": "number", "description": "Gap margin between bounds in meters (default 0.0)" },
                    "align_axes": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["x", "y", "z"] },
                        "description": "Optional orthogonal axes along which to center-align with the reference node"
                    },
                    "dry_run": { "type": "boolean" }
                },
                "required": ["side"]
            }
        }),
        json!({
            "name": "scene_check_overlaps",
            "description": "Detect world-space AABB intersections/clipping between visible 3D nodes, returning penetration vectors and overlap volumes sorted by severity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 } },
                    "node_name": { "type": "string", "description": "Optional exact name or glob pattern to filter checked nodes" },
                    "epsilon": { "type": "number", "minimum": 0.0, "maximum": 10.0, "description": "Minimum penetration depth in meters to flag (default 0.001)" },
                    "max_pairs": { "type": "integer", "minimum": 1, "maximum": 512 },
                    "ignore_parent_child": { "type": "boolean", "description": "Ignore ancestor/descendant pairs (default true)" }
                }
            }
        }),
        json!({
            "name": "scene_measure_distance",
            "description": "Measure exact Euclidean distance, signed_distance (> 0 gap, 0 flush touch, < 0 penetration), closest surface points, FaceId, VertexId, surface normals, and axis delta between two 3D nodes or from a world-space query point to a 3D node (read-only, SG3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Primary 3D node ID (defaults to selected node)" },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the primary 3D node" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Second 3D node ID for node-to-node distance (omit when passing 'point')" },
                    "target_node_name": { "type": "string", "description": "Exact name or unique glob pattern of the second 3D node" },
                    "point": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional world-space query point [x, y, z] for point-to-mesh signed distance" }
                }
            }
        }),
        json!({
            "name": "scene_check_collision",
            "description": "Detect exact OBB (15-axis SAT) or triangle-level BVH collisions between two 3D nodes or across visible scene nodes, eliminating tilted AABB false positives and returning colliding, touching, contact_points, penetration_depth, overlap_volume, and mtv (read-only, SG3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Primary 3D node ID (pairwise when target_node is given, or filter in scene-wide mode)" },
                    "node_name": { "type": "string", "description": "Exact name or glob pattern for primary node or scene-wide filter" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Optional second 3D node ID for direct pairwise collision detection" },
                    "target_node_name": { "type": "string", "description": "Optional exact name or unique glob pattern of the second 3D node" },
                    "node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "description": "Optional node ID filter list for scene-wide collision scan" },
                    "mode": { "type": "string", "enum": ["triangle_bvh", "obb"], "description": "Collision granularity: 'triangle_bvh' (default, exact triangle-level BVH) or 'obb' (tight PCA OBB SAT)" },
                    "max_pairs": { "type": "integer", "minimum": 1, "maximum": 256, "description": "Maximum colliding pairs returned in scene-wide mode (default 64)" },
                    "ignore_parent_child": { "type": "boolean", "description": "Ignore ancestor/descendant pairs in scene-wide mode (default true)" },
                    "include_touching": { "type": "boolean", "description": "Include flush touching pairs in scene-wide mode (default false)" }
                }
            }
        }),
        json!({
            "name": "scene_resolve_collision",
            "description": "Resolve overlap or enforce minimum surface clearance between two 3D nodes along the exact Minimum Translation Vector (MTV) via Command bus (undoable), with optional move_target ('source'|'target'|'split') and dry_run preview (SG3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Node A ID (moved by default; defaults to selected node)" },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of node A" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Node B obstacle/reference ID" },
                    "target_node_name": { "type": "string", "description": "Exact name or unique glob pattern of node B" },
                    "clearance": { "type": "number", "minimum": 0.0, "maximum": 1000.0, "description": "Minimum surface gap in meters after resolution (default 0.0)" },
                    "mode": { "type": "string", "enum": ["triangle_bvh", "obb"], "description": "Collision granularity: 'triangle_bvh' (default) or 'obb'" },
                    "move_target": { "type": "string", "enum": ["source", "target", "split"], "description": "Which node(s) to translate: 'source' (default, node A), 'target' (node B), or 'split' (50/50 atomic transaction)" },
                    "dry_run": { "type": "boolean", "description": "When true, computes and previews MTV and resulting transform(s) without mutating the scene or undo history (default false)" }
                }
            }
        }),
        json!({
            "name": "scene_measure_angle",
            "description": "Measure exact 3D angles in four modes: 'relative_orientation' (geodesic angle & axis between two nodes), 'face_dihedral' (face-to-face dihedral angle from mesh face IDs or normals), 'edge_to_edge' (between two 3D segments or vectors), or 'three_points' (angle A -> B -> C at vertex B) (read-only, SG3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["relative_orientation", "face_dihedral", "edge_to_edge", "three_points"], "description": "Angle measurement mode" },
                    "node_id": { "type": "integer", "minimum": 1, "description": "Primary node ID (for relative_orientation or face_dihedral; defaults to selected node)" },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the primary node" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Second node ID (required for relative_orientation; optional for face_dihedral when comparing two faces on the same node)" },
                    "target_node_name": { "type": "string", "description": "Exact name or unique glob pattern of the second node" },
                    "face_id_a": { "type": "integer", "minimum": 0, "description": "Face index on primary node for face_dihedral mode" },
                    "face_id_b": { "type": "integer", "minimum": 0, "description": "Face index on target node (or primary node if target omitted) for face_dihedral mode" },
                    "normal_a": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Explicit outward world normal A [nx, ny, nz] for face_dihedral mode" },
                    "normal_b": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Explicit outward world normal B [nx, ny, nz] for face_dihedral mode" },
                    "shared_edge_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional shared edge direction for signed dihedral angle" },
                    "edge_a_start": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Start point of edge A for edge_to_edge mode" },
                    "edge_a_end": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "End point of edge A for edge_to_edge mode" },
                    "edge_b_start": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Start point of edge B for edge_to_edge mode" },
                    "edge_b_end": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "End point of edge B for edge_to_edge mode" },
                    "vector_a": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Explicit direction vector A [dx, dy, dz] for edge_to_edge mode" },
                    "vector_b": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Explicit direction vector B [dx, dy, dz] for edge_to_edge mode" },
                    "point_a": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Point A for three_points angle A -> B -> C" },
                    "point_b": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Vertex B for three_points angle A -> B -> C" },
                    "point_c": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Point C for three_points angle A -> B -> C" },
                    "reference_normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional reference plane normal for signed angle in [-180, 180] deg" }
                },
                "required": ["mode"]
            }
        }),
        json!({
            "name": "scene_align_angle",
            "description": "Rotate a scene node via Command bus (undoable) to either match a plane/face normal ('match_plane', optional anti_parallel=true for flush mating) or form an exact target_angle_deg ('target_angle') relative to a target node face/axis or world vector, with optional pivot_point and dry_run preview (SG3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Node ID to rotate (defaults to selected node)" },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the node to rotate" },
                    "mode": { "type": "string", "enum": ["match_plane", "target_angle"], "description": "Alignment mode: 'match_plane' (default) or 'target_angle'" },
                    "source_face_id": { "type": "integer", "minimum": 0, "description": "Optional face index on source node whose world normal is aligned" },
                    "source_axis": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "x", "y", "z"], "description": "Optional local axis on source node to align (default '+y')" },
                    "source_normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional explicit world-space source direction/normal [x, y, z]" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Optional target reference node ID" },
                    "target_node_name": { "type": "string", "description": "Optional exact name or unique glob pattern of the target reference node" },
                    "target_face_id": { "type": "integer", "minimum": 0, "description": "Optional face index on target node whose world normal is matched" },
                    "target_axis": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "x", "y", "z"], "description": "Optional local axis on target node (default '+y' when target_node is given)" },
                    "target_normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional explicit world-space target direction/normal [x, y, z]" },
                    "anti_parallel": { "type": "boolean", "description": "In match_plane mode, align source normal to -target_normal for flush face-to-face mating (default false)" },
                    "target_angle_deg": { "type": "number", "minimum": 0.0, "maximum": 180.0, "description": "Desired angle in degrees [0..=180] in target_angle mode" },
                    "pivot_axis": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional world-space rotation axis [ax, ay, az] for target_angle mode" },
                    "pivot_point": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional world-space pivot point [px, py, pz] to rotate around instead of node origin" },
                    "dry_run": { "type": "boolean", "description": "When true, previews resulting transform and angles without mutating the scene or undo history (default false)" }
                }
            }
        }),
        json!({
            "name": "scene_measure_corners",
            "description": "Fit a tight PCA Oriented Bounding Box (OBB) to a 3D node, returning its 8 world-space corners, 12 edges, axes, volume, and—when target_node is also provided—exact closest/farthest corner-to-corner, edge-to-edge, and OBB SAT clearance distances (read-only, SG3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Primary 3D node ID (defaults to selected node)" },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the primary 3D node" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Optional second 3D node ID for corner-to-corner and edge-to-edge pair distances" },
                    "target_node_name": { "type": "string", "description": "Optional exact name or unique glob pattern of the second 3D node" }
                }
            }
        }),
        json!({
            "name": "scene_sweep_collision",
            "description": "Perform continuous translation, rotation, or combined rigid-body sweep collision detection for a moving 3D node against a target node or all visible scene obstacles, returning exact Time of Impact toi in 0.0..=1.0, safe_distance/safe_angle_deg, and first contact point/normal (read-only, SG3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Moving 3D node ID (defaults to selected node)" },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the moving 3D node" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Optional single static obstacle node ID (omit to sweep against all visible 3D scene obstacles)" },
                    "target_node_name": { "type": "string", "description": "Optional exact name or unique glob pattern of the static obstacle node" },
                    "target_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "description": "Optional list of obstacle node IDs to test when target_node is omitted" },
                    "target_node_glob": { "type": "string", "description": "Optional exact name or glob pattern restricting obstacle nodes when target_node is omitted" },
                    "ignore_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "description": "Optional obstacle node IDs to ignore during scene-wide sweep" },
                    "ignore_node_name": { "type": "string", "description": "Optional exact name or glob pattern of obstacle nodes to ignore during scene-wide sweep" },
                    "translation": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Total world-space linear displacement [dx, dy, dz] over t in 0.0..=1.0 (default [0, 0, 0])" },
                    "rotation_axis": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space rotation axis [ax, ay, az] (required when angle_deg is non-zero)" },
                    "angle_deg": { "type": "number", "minimum": -3600.0, "maximum": 3600.0, "description": "Total signed rotation sweep angle in degrees over t in 0.0..=1.0 (default 0.0)" },
                    "pivot": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional world-space rotation pivot [px, py, pz] (defaults to moving node world origin)" },
                    "clearance": { "type": "number", "minimum": 0.0, "maximum": 100.0, "description": "Minimum surface clearance buffer in meters (default 0.0)" },
                    "tolerance": { "type": "number", "minimum": 0.000001, "maximum": 0.1, "description": "Convergence tolerance in meters (default 0.0001)" },
                    "max_iterations": { "type": "integer", "minimum": 1, "maximum": 1024, "description": "Maximum conservative advancement iterations (default 256)" }
                }
            }
        }),
        json!({
            "name": "scene_measure_geometry",
            "description": "Measure world-space surface_area, signed/unsigned volume, watertightness, center_of_mass, PCA axes/eigenvalues, tight OBB, and XZ ground support-polygon stability check for a 3D node (read-only, SG3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Target 3D node ID (defaults to selected node)" },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the target 3D node" },
                    "support_tolerance": { "type": "number", "minimum": 0.0, "maximum": 10.0, "description": "Optional vertical contact band above min.y in meters for support-polygon hull (defaults to 1% of height clamped to [0.0001, 0.02])" }
                }
            }
        }),
        json!({
            "name": "scene_diff",
            "description": "Summarize added, removed, and modified scene nodes since a prior revision number (since_revision) or named checkpoint (since_checkpoint) without dumping the full scene.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since_revision": { "type": "integer", "minimum": 0 },
                    "since_checkpoint": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "scene_scatter",
            "description": "Procedurally scatter copies of a node inside a circular disc (center + radius), rectangular area (area_min + area_max), or along a 3D curve (curve_points + curve_width) with deterministic random_rotation, rotation_jitter_deg, scale_jitter, min_spacing, and optional surface snapping (Phase D1b).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Source template node ID (or use node_name)" },
                    "count": { "type": "integer", "minimum": 1, "maximum": 512, "description": "Target number of scattered copies (1..=512)" },
                    "center": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Disc center [x, y, z] (default [0, 0, 0])" },
                    "radius": { "type": "number", "minimum": 0.001, "description": "Disc scatter radius in meters (required unless area_min/area_max or curve_points is provided)" },
                    "area_min": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Axis-aligned scatter area minimum [x, y, z]" },
                    "area_max": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Axis-aligned scatter area maximum [x, y, z]" },
                    "curve_points": {
                        "type": "array",
                        "minItems": 2,
                        "maxItems": 256,
                        "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                        "description": "3D polyline control points [[x, y, z], ...] along which to scatter"
                    },
                    "curve_width": { "type": "number", "minimum": 0.0, "description": "Perpendicular lateral spread around curve_points in meters (default 0.0)" },
                    "min_spacing": { "type": "number", "minimum": 0.0, "description": "Minimum Euclidean spacing between placed centers in meters (default 0.0)" },
                    "random_rotation": { "type": "boolean", "description": "Assign random 0..360° Y yaw per copy (default true)" },
                    "rotation_jitter_deg": { "type": "array", "items": { "type": "number", "minimum": 0.0 }, "minItems": 3, "maxItems": 3, "description": "Optional symmetric XYZ tilt jitter [-deg, +deg] per axis" },
                    "scale_jitter": { "type": "number", "minimum": 0.0, "maximum": 0.95, "description": "Uniform scale jitter fraction (e.g. 0.2 -> 0.8x..1.2x; default 0.0)" },
                    "seed": { "type": "integer", "minimum": 0, "description": "Deterministic PRNG seed (default 42)" },
                    "snap_to_surface": { "type": "boolean", "description": "Raycast downward onto visible scene geometry to ground each copy (default false)" },
                    "surface_node_id": { "type": "integer", "minimum": 1, "description": "Optional target surface node ID when snap_to_surface is true" },
                    "align_to_normal": { "type": "boolean", "description": "Tilt each copy's +Y axis to match the snapped surface normal (default false)" },
                    "mode": { "type": "string", "enum": ["instances", "nodes"], "description": "Placement mode: 'instances' (default for PolyMesh, 1 GPU draw call via mesh_instances) or 'nodes' (individual duplicated nodes)" },
                    "keep_template_transform": { "type": "boolean", "description": "In 'instances' mode, preserve the source template node's authored transform and store all scattered placements in mesh_instances (default true); set false to relocate the source node to scattered placement 0" },
                    "name_prefix": { "type": "string", "description": "Optional name prefix for created nodes in 'nodes' mode" }
                },
                "required": ["count"]
            }
        }),
        json!({
            "name": "scene_causal_trace",
            "description": "Query the file-scoped internal Causal Graph (MainGroup -> ChildGroup -> Object, uses_material, instances_prefab, attached_to_bone, projects_onto, illuminates) with multi-hop traversal ('in', 'out', 'both') and optional relation filter, or summarize the entire scene graph when no target is supplied (read-only, Phase M3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Optional target scene node ID" },
                    "node_name": { "type": "string", "description": "Optional target scene node name or unique glob" },
                    "entity": { "type": "string", "description": "Optional canonical entity key (node:<id>, material:<1..255>, bone:<id>, main_group:<path>, child_group:<path>, prefab:<name>, decal_texture:<id>)" },
                    "direction": { "type": "string", "enum": ["in", "out", "both"], "description": "Edge traversal direction (default 'both')" },
                    "max_hops": { "type": "integer", "minimum": 1, "maximum": 16, "description": "Maximum BFS hop depth (default 2)" },
                    "relations": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["contains_group", "contains_object", "uses_material", "instances_prefab", "attached_to_bone", "projects_onto", "illuminates", "depends_on"]
                        },
                        "description": "Optional whitelist of causal relation kinds to follow"
                    }
                }
            }
        }),
        json!({
            "name": "scene_causal_impact",
            "description": "Compute causal blast radius and dirty propagation from one or more source entities/nodes (topological order, impacted nodes, affected modular render groups, lights, decals, cycle detection, and deterministic Command Bus lineage) before deleting, refactoring, or re-baking (read-only, Phase M3).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Single dirty source node ID" },
                    "node_name": { "type": "string", "description": "Single dirty source node name or unique glob" },
                    "node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "description": "Multiple dirty source node IDs" },
                    "entity": { "type": "string", "description": "Single canonical dirty source entity key (e.g. 'material:4', 'bone:1', 'child_group:group-scenes/a/b')" },
                    "entities": { "type": "array", "items": { "type": "string" }, "description": "Multiple canonical dirty source entity keys" },
                    "max_hops": { "type": "integer", "minimum": 1, "maximum": 16, "description": "Maximum causal propagation depth (default 16)" },
                    "include_lineage": { "type": "boolean", "description": "Include deterministic Command history lineage entries for the target (default true)" }
                }
            }
        }),
        json!({
            "name": "scene_apply_three_point_lighting",
            "description": "Solve and apply deterministic 3-Point Studio Lighting (Key, Fill, Rim) automatically from target node or scene AABB and camera position with full Undo/Redo (Phase M4).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Optional target node ID to light (defaults to visible scene bounds)" },
                    "preset": { "type": "string", "enum": ["neutral_studio", "dramatic_rembrandt", "soft_product", "rim_silhouette"], "description": "Studio lighting preset (default 'neutral_studio')" },
                    "camera_position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional reference camera world position [x, y, z]" },
                    "name_prefix": { "type": "string", "description": "Name prefix for Key/Fill/Rim light nodes (default 'Studio')" }
                }
            }
        }),
        json!({
            "name": "scene_snap_modular_socket",
            "description": "Snap a scene node cleanly onto a target architectural socket via exact 1-matrix Socket_A -> Socket_B alignment (position + forward + up) with zero gap (undoable, Phase M6).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1, "description": "Scene node to snap" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Optional target node whose world transform lifts target_socket from local to world space" },
                    "oppose_forward": { "type": "boolean", "description": "Align source forward to -target forward for flush face-to-face mating (default true)" },
                    "source_socket": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                            "forward": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                            "up": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                        },
                        "required": ["position", "forward"]
                    },
                    "target_socket": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                            "forward": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                            "up": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                        },
                        "required": ["position", "forward"]
                    }
                },
                "required": ["source_socket", "target_socket"]
            }
        }),
        json!({
            "name": "scene_evaluate_environment_dynamics",
            "description": "Read-only solver evaluating either 'gerstner_buoyancy' (Gerstner ocean waves + Archimedes buoyancy equilibrium & wave-normal tilt) or 'facial_micro_motion' (Natural Blink 3-6s, idle micro-saccades, jaw hinge & viseme blendshapes) (Phase M6).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["gerstner_buoyancy", "facial_micro_motion"], "description": "Dynamics evaluation mode (default 'gerstner_buoyancy')" },
                    "time_s": { "type": "number", "description": "Evaluation time in seconds (default 0.0)" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "wave_amplitude": { "type": "number", "minimum": 0.0 },
                    "wavelength": { "type": "number", "minimum": 0.1 },
                    "steepness": { "type": "number", "minimum": 0.0, "maximum": 0.95 },
                    "water_density_kg_m3": { "type": "number", "minimum": 100.0, "maximum": 2000.0 },
                    "body_mass_kg": { "type": "number", "minimum": 0.1 },
                    "viseme": { "type": "string", "enum": ["neutral", "a", "i", "u", "e", "o", "m"] },
                    "viseme_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "seed": { "type": "integer", "minimum": 0 }
                }
            }
        }),
        json!({
            "name": "scene_create_studio_group",
            "description": "Create a modular TesselStudio MainGroup ('group-scenes/<main>') and ChildGroup ('group-scenes/<main>/<child>') with an explicit medium/poly-tier type_file lock (reuses an existing MainGroup if already present; rejects standalone .tessel projects; undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "main_group_name": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Top-level studio Main Group name segment (creates or reuses 'group-scenes/<main_group_name>')"
                    },
                    "child_group_name": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Child Group name segment under the Main Group (creates 'group-scenes/<main_group_name>/<child_group_name>')"
                    },
                    "type_file": {
                        "type": "string",
                        "enum": ["pixel", "voxel", "low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"],
                        "description": "Medium and polygon-tier lock for the created Child Group (rejects high-poly)"
                    },
                    "zone_id": {
                        "type": "string",
                        "description": "Optional block rendering zone/floor identifier (e.g. 'floor_1_atrium')"
                    },
                    "occluder_role": {
                        "type": "string",
                        "enum": ["occluder", "transparent_divider", "occludee", "ignore_occlusion"],
                        "description": "Optional wall occlusion role for the Child Group (default 'occludee')"
                    },
                    "collision_profile": {
                        "type": "string",
                        "enum": ["none", "static_trimesh", "convex_or_box"],
                        "description": "Optional physics collider profile for the Child Group (default 'none')"
                    }
                },
                "required": ["main_group_name", "child_group_name", "type_file"]
            }
        }),
        json!({
            "name": "scene_set_group_type_file",
            "description": "Update the medium/polygon-tier type_file of a TesselStudio group ('group-scenes/<main>/<child>') or standalone '.tessel' root ('group-scene') after validating all member node kinds and mesh triangle ceilings (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type_file": {
                        "type": "string",
                        "enum": ["pixel", "voxel", "low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"],
                        "description": "Target medium/polygon tier (rejects high-poly; fails if existing nodes/meshes violate kind or max_triangles_per_mesh)"
                    },
                    "group_path": {
                        "type": "string",
                        "description": "Target group path (defaults to 'group-scene' for standalone .tessel projects; inferred from selected node if omitted in TesselStudio)"
                    }
                },
                "required": ["type_file"]
            }
        }),
        json!({
            "name": "scene_update_clip",
            "description": "Update metadata (name, duration_secs, looping, stepped_fps) of a standalone SceneClip without creating a CharacterRig (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "looping": { "type": "boolean" },
                    "stepped_fps": { "type": ["number", "null"], "minimum": 1.0, "maximum": 60.0 }
                }
            }
        }),
        json!({
            "name": "scene_remove_clip",
            "description": "Remove a standalone SceneClip by clip_index or clip_name (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "scene_inspect_clip",
            "description": "Inspect a standalone SceneClip (node transform tracks, visibility tracks, morph tracks, camera keys, events, playback time).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "scene_set_active_clip",
            "description": "Select the active standalone SceneClip by clip_index or clip_name (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "scene_set_playback_time",
            "description": "Scrub standalone SceneClip playback time and/or toggle live playing state without touching CharacterRig (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "playing": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "scene_set_visibility_keyframe",
            "description": "Insert or update a step visibility keyframe on a standalone SceneClip (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "visible": { "type": "boolean" }
                },
                "required": ["time_secs", "visible"]
            }
        }),
        json!({
            "name": "scene_remove_visibility_keyframe",
            "description": "Remove a visibility keyframe from a standalone SceneClip (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 }
                },
                "required": ["time_secs"]
            }
        }),
        json!({
            "name": "scene_set_morph_weight",
            "description": "Insert or update a mesh morph target weight keyframe on a standalone SceneClip (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "target": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "weight": { "type": "number", "minimum": 0.0, "maximum": 1.0 }
                },
                "required": ["target", "time_secs", "weight"]
            }
        }),
        json!({
            "name": "scene_remove_morph_weight",
            "description": "Remove a morph target weight keyframe from a standalone SceneClip (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "target": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 }
                },
                "required": ["target", "time_secs"]
            }
        }),
        json!({
            "name": "scene_set_camera_keyframe",
            "description": "Insert or update a camera orbit pose keyframe on a standalone SceneClip CameraTrack (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "yaw_deg": { "type": "number" },
                    "pitch_deg": { "type": "number" },
                    "yaw": { "type": "number" },
                    "pitch": { "type": "number" },
                    "distance": { "type": "number", "minimum": 0.05 },
                    "interpolation": { "type": "string", "enum": ["linear", "step", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"] },
                    "bezier": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 }
                },
                "required": ["time_secs"]
            }
        }),
        json!({
            "name": "scene_remove_camera_keyframe",
            "description": "Remove a camera pose keyframe from a standalone SceneClip CameraTrack (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 }
                },
                "required": ["time_secs"]
            }
        }),
        json!({
            "name": "scene_add_event",
            "description": "Add a named timeline event marker to a standalone SceneClip (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "name": { "type": "string" },
                    "payload": { "type": "string" }
                },
                "required": ["time_secs", "name"]
            }
        }),
        json!({
            "name": "scene_remove_event",
            "description": "Remove an event marker by index from a standalone SceneClip (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "event_index": { "type": "integer", "minimum": 0 }
                },
                "required": ["event_index"]
            }
        }),
        json!({
            "name": "scene_set_node_locked",
            "description": "Lock or unlock a scene node (and transitively its descendants) against edits, transforms, reparenting, and deletion (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact node name or glob pattern" },
                    "locked": { "type": "boolean", "description": "True to lock against mutations, false to unlock" }
                },
                "required": ["locked"]
            }
        }),
        json!({
            "name": "scene_set_group_locked",
            "description": "Lock or unlock a modular studio group (MainGroup or ChildGroup) against mutations and member edits (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group_path": { "type": "string", "description": "Canonical GroupPath (e.g. 'group-scenes/city' or 'group-scenes/city/buildings')" },
                    "locked": { "type": "boolean", "description": "True to lock group and its members, false to unlock" }
                },
                "required": ["group_path", "locked"]
            }
        }),
        json!({
            "name": "scene_set_group_load_state",
            "description": "Set streaming residency state ('loaded', 'proxy_bbox', 'unloaded') on a studio MainGroup or ChildGroup (TS6). Optionally evicts heavy geometry from RAM or streams payloads back from an existing .tesselstudio bundle while preserving world_aabb and CausalGraph.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group_path": { "type": "string", "description": "Canonical GroupPath (e.g. 'group-scenes/city' or 'group-scenes/city/buildings')" },
                    "load_state": { "type": "string", "enum": ["loaded", "proxy_bbox", "unloaded"], "description": "Target streaming residency state" },
                    "evict_payloads": { "type": "boolean", "description": "When true and load_state is 'proxy_bbox' or 'unloaded', also evicts heavy in-memory mesh/voxel/pixel payloads from RAM (default false)" },
                    "bundle_path": { "type": "string", "description": "Optional relative .tesselstudio bundle directory inside the export sandbox used to stream evicted payloads back when transitioning to 'loaded'" }
                },
                "required": ["group_path", "load_state"]
            }
        }),
        json!({
            "name": "scene_sequencer",
            "description": "Synchronize playback across multiple group-scoped CharacterRigs, optional global CharacterRig, and standalone SceneClips via the Master Sequencer (TS5). Actions: 'inspect', 'set_track', 'remove_track', 'evaluate', 'set_playback'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["inspect", "set_track", "remove_track", "evaluate", "set_playback"] },
                    "id": { "type": "string", "description": "Unique track identifier for set_track / remove_track" },
                    "target_kind": { "type": "string", "enum": ["scoped_rig", "global_rig", "scene_clip"] },
                    "rig_id": { "type": "string", "description": "Target scoped rig_id when target_kind='scoped_rig'" },
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "start_offset_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "time_scale": { "type": "number", "minimum": 0.05, "maximum": 10.0 },
                    "looping": { "type": "boolean" },
                    "muted": { "type": "boolean" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "playing": { "type": "boolean" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 }
                },
                "required": ["action"]
            }
        }),
    ]
}
