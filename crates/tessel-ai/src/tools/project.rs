use serde_json::{json, Value};

pub(super) fn project_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "viewport_set_shading_mode",
            "description": "Switch 3D viewport & screenshot shading preview mode ('pbr', 'npr_sumie', 'silhouette_check', 'luminance_value_check'), toggle lightweight Draft/Solid modeling mode, and/or toggle TesselStudio 'structural_clay_only' white-clay proxy override. Provide 'mode', 'draft_mode', and/or 'structural_clay_only'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["pbr", "npr_sumie", "silhouette_check", "luminance_value_check"]
                    },
                    "draft_mode": {
                        "type": "boolean",
                        "description": "Toggle 3D Draft/Solid mode to bypass heavy HDR/bloom/glass/shadow/MSAA passes during modeling"
                    },
                    "structural_clay_only": {
                        "type": "boolean",
                        "description": "Toggle studio_render_config.structural_clay_only (true = matte clay assembly proxy, false = full PBR/Voxel materials & lights)"
                    }
                }
            }
        }),
        json!({
            "name": "viewport_set_grid",
            "description": "Configure 3D ground reference grid visibility, spacing, opacity, and color, plus optional ground shadow visibility/opacity/pedestal color (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "show_grid": { "type": "boolean" },
                    "grid_spacing": { "type": "number", "minimum": 0.1, "maximum": 10.0 },
                    "grid_opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "grid_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "show_ground_shadow": { "type": "boolean" },
                    "ground_shadow_opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "shadow_opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Alias for ground_shadow_opacity" },
                    "pedestal_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3 },
                    "reset": { "type": "boolean", "description": "Reset grid and ground shadow settings to defaults before applying overrides" }
                }
            }
        }),
        json!({
            "name": "viewport_set_view_renderer",
            "description": "Enable or disable strict read-only View Renderer walkthrough mode (renders full PBR/Voxel/Pixel materials bypassing white structural clay and blocks all scene/geometry/transform mutations until disabled), select the active walkthrough helper ('camera_walk_noclip' or 'spawn_character_helper'), and/or update 'structural_clay_only'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "active": {
                        "type": "boolean",
                        "description": "Enable (true) or exit (false) strict read-only View Renderer walkthrough mode"
                    },
                    "helper": {
                        "type": "string",
                        "enum": ["camera_walk_noclip", "spawn_character_helper"],
                        "description": "Walkthrough helper active during View Renderer mode ('camera_walk_noclip' free-cam noclip or 'spawn_character_helper' grounded physics capsule)"
                    },
                    "structural_clay_only": {
                        "type": "boolean",
                        "description": "Optional override for studio_render_config.structural_clay_only (when active=true, View Renderer automatically renders full PBR/Voxel materials regardless of structural_clay_only)"
                    }
                }
            }
        }),
        json!({
            "name": "viewport_get_walkthrough_state",
            "description": "Read the current View Renderer walkthrough physics capsule telemetry (position, eye_position, yaw_deg, pitch_deg, velocity, capsule_radius_m, capsule_height_m, step_up_height_m, is_grounded, standing_on_node_id, ground_slope_deg, blocked_by_node_id, headroom_clearance_m, crouching). Strictly read-only against scene geometry (allowed in View Renderer mode; never bumps scene.revision).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "viewport_walkthrough_teleport",
            "description": "Teleport the View Renderer walkthrough physics capsule to a world-space position with optional yaw_deg, pitch_deg, snap_to_ground (default true), and capsule dimension overrides (capsule_radius_m, capsule_height_m, step_up_height_m). Strictly read-only against scene geometry (allowed in View Renderer mode; never bumps scene.revision).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "position": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 3,
                        "maxItems": 3,
                        "description": "Target feet world position [x, y, z] in meters"
                    },
                    "yaw_deg": {
                        "type": "number",
                        "description": "Optional horizontal facing yaw in degrees"
                    },
                    "pitch_deg": {
                        "type": "number",
                        "minimum": -85.0,
                        "maximum": 85.0,
                        "description": "Optional first-person camera pitch in degrees (-85..=85)"
                    },
                    "snap_to_ground": {
                        "type": "boolean",
                        "description": "Probe downward and snap feet onto the nearest walkable floor below position (default true)"
                    },
                    "capsule_radius_m": {
                        "type": "number",
                        "minimum": 0.10,
                        "maximum": 1.50,
                        "description": "Optional capsule radius in meters (0.10..=1.50, default 0.30)"
                    },
                    "capsule_height_m": {
                        "type": "number",
                        "minimum": 0.25,
                        "maximum": 5.0,
                        "description": "Optional standing capsule height in meters (0.25..=5.0, default 1.75)"
                    },
                    "step_up_height_m": {
                        "type": "number",
                        "minimum": 0.0,
                        "maximum": 1.0,
                        "description": "Optional maximum automatic stair step-up riser height in meters (0.0..=1.0, default 0.35)"
                    }
                },
                "required": ["position"]
            }
        }),
        json!({
            "name": "viewport_walkthrough_move",
            "description": "Advance the View Renderer walkthrough physics capsule deterministically per physics tick using either distance-based forward_m/strafe_m OR stick-based move_input [forward, right] + duration_secs (+ optional sprint, turn_yaw_deg, pitch_deg, jump, crouch). Reports start/end position, distance_traveled_m, was_blocked, blocked_by_node_id, max_step_climbed_m, fell_into_void, headroom_clearance_m, and optional post-move first-person preview screenshot (include_screenshot=true). Strictly read-only against scene geometry (allowed in View Renderer mode; never bumps scene.revision).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "forward_m": {
                        "type": "number",
                        "minimum": -200.0,
                        "maximum": 200.0,
                        "description": "Forward/backward target travel distance in meters (+forward, -backward; mutually exclusive with move_input)"
                    },
                    "strafe_m": {
                        "type": "number",
                        "minimum": -200.0,
                        "maximum": 200.0,
                        "description": "Right/left strafe target travel distance in meters (+right, -left; mutually exclusive with move_input)"
                    },
                    "move_input": {
                        "type": "array",
                        "items": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                        "minItems": 2,
                        "maxItems": 2,
                        "description": "Normalized movement input [forward, strafe] in [-1.0, 1.0] paired with duration_secs (mutually exclusive with forward_m/strafe_m)"
                    },
                    "duration_secs": {
                        "type": "number",
                        "minimum": 0.0,
                        "maximum": 60.0,
                        "description": "Simulated movement duration in seconds (0.0..=60.0) when using move_input or jump"
                    },
                    "sprint": {
                        "type": "boolean",
                        "description": "Multiply walking speed by sprint_multiplier (default false)"
                    },
                    "turn_yaw_deg": {
                        "type": "number",
                        "minimum": -3600.0,
                        "maximum": 3600.0,
                        "description": "Relative horizontal yaw delta in degrees applied before moving"
                    },
                    "pitch_deg": {
                        "type": "number",
                        "minimum": -85.0,
                        "maximum": 85.0,
                        "description": "Optional first-person camera pitch in degrees (-85..=85)"
                    },
                    "jump": {
                        "type": "boolean",
                        "description": "Trigger a jump impulse on the first tick if grounded (default false)"
                    },
                    "crouch": {
                        "type": "boolean",
                        "description": "Set crouch state (true lowers capsule height to ~62%; false stands up when overhead headroom permits)"
                    },
                    "include_screenshot": {
                        "type": "boolean",
                        "description": "Capture a first-person eye-level viewport screenshot after moving (requires offscreen GPU renderer; default false)"
                    },
                    "width": { "type": "integer", "minimum": 16, "maximum": 1024 },
                    "height": { "type": "integer", "minimum": 16, "maximum": 1024 },
                    "fov_deg": { "type": "number", "minimum": 15.0, "maximum": 110.0 },
                    "preview": { "type": "boolean" },
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"] },
                    "quality": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "render_scale": { "type": "number", "minimum": 0.25, "maximum": 1.0 },
                    "draft_mode": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "viewport_walkthrough_follow_path",
            "description": "Walk the View Renderer physics capsule sequentially across waypoints [[x, y, z], ...] and report per-segment reachability diagnostics (passed, stuck_position, blocking_node_id/name, riser_exceeds_step_limit, headroom_clearance_m, headroom_below_capsule, max_step_climbed_m, fell_into_void, failure_reason), with optional 2x2 waypoint eye-level contact-sheet screenshot (include_contact_sheet=true). Strictly read-only against scene geometry (allowed in View Renderer mode; never bumps scene.revision).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "waypoints": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 64,
                        "items": {
                            "type": "array",
                            "items": { "type": "number" },
                            "minItems": 3,
                            "maxItems": 3
                        },
                        "description": "Ordered world-space waypoint coordinates [[x, y, z], ...] in meters (1..=64)"
                    },
                    "include_contact_sheet": {
                        "type": "boolean",
                        "description": "Render a 2x2 first-person contact-sheet screenshot across up to 4 sampled waypoints (requires offscreen GPU renderer; default false)"
                    },
                    "cell_width": { "type": "integer", "minimum": 64, "maximum": 512 },
                    "cell_height": { "type": "integer", "minimum": 64, "maximum": 512 },
                    "fov_deg": { "type": "number", "minimum": 15.0, "maximum": 110.0 },
                    "preview": { "type": "boolean" },
                    "draw_labels": { "type": "boolean", "description": "Overlay waypoint pass/fail labels onto contact-sheet quadrants (default true)" },
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"] },
                    "quality": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "render_scale": { "type": "number", "minimum": 0.25, "maximum": 1.0 },
                    "draft_mode": { "type": "boolean" }
                },
                "required": ["waypoints"]
            }
        }),
        json!({
            "name": "project_describe_tiers",
            "description": "Return the authoritative capability and limit matrix for all 6 Tessel type_file contracts (pixel, voxel, low-poly, low-mid-poly, mid-poly, mid-high-poly), or filter to a single type_file. Read-only; mirrors tessel://tiers and is always allowed in View Renderer mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type_file": {
                        "type": "string",
                        "enum": ["pixel", "voxel", "low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"],
                        "description": "Optional specific type_file to inspect (omit to return the full 6-tier capability matrix)"
                    }
                }
            }
        }),
        json!({
            "name": "project_new",
            "description": "Reset the active scene and undo history to a fresh empty standalone '.tessel' asset or modular '.tesselstudio' assembly workspace (optionally setting starting mode, medium/polygon-tier type_file lock, and initial studio MainGroup/ChildGroup).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["pixel", "voxel", "poly", "character"],
                        "description": "Starting workspace mode (defaults from type_file if given, 'poly' for tesselstudio, or 'voxel' for standalone tessel)"
                    },
                    "workspace_kind": {
                        "type": "string",
                        "enum": ["tessel", "tesselstudio"],
                        "description": "Project workspace container: 'tessel' standalone asset (default) or 'tesselstudio' modular assembly"
                    },
                    "type_file": {
                        "type": "string",
                        "enum": ["pixel", "voxel", "low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"],
                        "description": "Medium and polygon-tier lock (rejects high-poly; defaults from mode, e.g. poly -> low-poly)"
                    },
                    "group_name": {
                        "type": "string",
                        "description": "Optional initial Main Group name when workspace_kind is 'tesselstudio' (creates 'group-scenes/<group_name>')"
                    },
                    "child_group_name": {
                        "type": "string",
                        "description": "Optional initial Child Group name under group_name when workspace_kind is 'tesselstudio' (creates 'group-scenes/<group_name>/<child_group_name>')"
                    }
                }
            }
        }),
        json!({
            "name": "project_save",
            "description": "Atomically save the current editable scene to a modular .tessel or .tesselstudio bundle inside exports/ (or active authorized workspace). For .tesselstudio bundles, performs atomic dirty-group incremental writes by default and emits a deterministic Git-friendly studio/manifest.json.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string" },
                    "full_rewrite": { "type": "boolean", "description": "Force full content-hash scan instead of O(1) dirty-group fast path (default false)" },
                    "workspace_id": { "type": "string", "description": "Optional authorized workspace ID (optional when X-Tessel-Workspace-Id HTTP header is provided)" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "project_studio_doctor",
            "description": "Diagnose and optionally auto-repair a .tesselstudio scene or on-disk bundle: checks orphaned/misplaced nodes, dangling render_refs, type_file mismatches, duplicate sibling names, missing external links, corrupt bundle files, and studio/manifest.json drift. With repair=true, salvages orphans into group-scenes/_recovered/orphans and repairs invariants atomically (undoable on active scene).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repair": { "type": "boolean", "description": "Auto-repair detected structural/bundle issues (default false; read-only diagnostics allowed in View Renderer mode)" },
                    "filename": { "type": "string", "description": "Optional relative path to an on-disk .tesselstudio bundle directory (omit to diagnose/repair the active in-memory scene)" },
                    "workspace_id": { "type": "string", "description": "Optional authorized workspace ID (optional when X-Tessel-Workspace-Id HTTP header is provided)" }
                }
            }
        }),
        json!({
            "name": "project_open",
            "description": "Load an editable .tessel or .tesselstudio project (v3 modular bundle directory or project archive) from the allowed export directory (or active authorized workspace root), replacing the active scene and resetting undo history.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string" },
                    "workspace_id": { "type": "string", "description": "Optional authorized workspace ID (optional when X-Tessel-Workspace-Id HTTP header is provided)" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "project_import_module",
            "description": "Contextually import a modular .tessel (v3), .glb, or .obj asset from exports/ or active authorized workspace. In 'studio' mode (.tesselstudio), strictly enforces MainGroup -> ChildGroup -> Object: 'main_group' creates a new Main Group (group-scenes/<main>) plus a Child Group (group-scenes/<main>/<child>) wrapping all imported objects/internal groups; 'child_of' creates a new Child Group beneath an existing top-level Main Group (group-scenes/<main>); 'auto' targets the selected node's enclosing Main Group or creates a new Main Group + Child Group. In 'standalone_asset' mode (.tessel), imports freely into group-scene (ungrouped or group -> item). Strictly rejects nested .tesselstudio bundles, remaps NodeIds/palette/rig atomically with Undo/Redo, and enforces type_file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": {
                        "type": "string",
                        "description": "Relative path to a .tessel (v3 bundle directory), .glb, or .obj module inside exports/ or active workspace root"
                    },
                    "target": {
                        "type": "string",
                        "enum": ["studio", "standalone_asset"],
                        "description": "Target workspace container ('studio' for .tesselstudio strict MainGroup -> ChildGroup -> Object, 'standalone_asset' for free single group-scene .tessel; auto-detected when omitted)"
                    },
                    "placement": {
                        "type": "string",
                        "enum": ["auto", "main_group", "child_of"],
                        "description": "Studio placement: 'auto' (new Child Group under selected node's enclosing Main Group, or new Main Group + Child Group), 'main_group' (new Main Group + Child Group), or 'child_of' (new Child Group under existing top-level Main Group parent_group_path)"
                    },
                    "parent_group_path": {
                        "type": "string",
                        "description": "Existing top-level studio Main Group path (e.g. 'group-scenes/zona_f_showroom') when placement is 'child_of'"
                    },
                    "group_name": {
                        "type": "string",
                        "description": "Optional name override for the new Main Group (when creating a Main Group) or fallback Child Group name (when placement is 'child_of')"
                    },
                    "child_group_name": {
                        "type": "string",
                        "description": "Optional explicit segment/node name override for the created studio Child Group (group-scenes/<main>/<child>)"
                    },
                    "type_file": {
                        "type": "string",
                        "enum": ["pixel", "voxel", "low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"],
                        "description": "Optional GroupTypeFile override (rejects high-poly; must be compatible with imported node kinds)"
                    },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "replace_existing_rig": {
                        "type": "boolean",
                        "description": "Allow an imported .tessel/.glb rig to replace an existing CharacterRig (default false)"
                    },
                    "workspace_id": { "type": "string", "description": "Optional authorized workspace ID (optional when X-Tessel-Workspace-Id HTTP header is provided)" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "project_link_module",
            "description": "Link an external modular .tessel (v3) bundle into a .tesselstudio Child Group without mutating the source asset, preserving non-destructive local overrides (position/rotation_deg/scale, visible, color_tint, roughness_offset, wrap_sss_strength, variant) across reloads (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string", "description": "Relative path to an external .tessel (v3) asset bundle inside exports/ or active workspace root" },
                    "placement": { "type": "string", "enum": ["auto", "main_group", "child_of"] },
                    "parent_group_path": { "type": "string", "description": "Existing top-level Main Group path when placement='child_of'" },
                    "group_name": { "type": "string" },
                    "child_group_name": { "type": "string" },
                    "type_file": { "type": "string", "enum": ["pixel", "voxel", "low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"] },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "visible": { "type": "boolean" },
                    "color_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 2.0 }, "minItems": 3, "maxItems": 3 },
                    "roughness_offset": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                    "wrap_sss_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "variant": { "type": "string", "minLength": 1, "maxLength": 64 },
                    "replace_existing_rig": { "type": "boolean" },
                    "workspace_id": { "type": "string" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "project_reload_linked_modules",
            "description": "Reload one or all linked external .tessel Child Groups from disk when their source hash changed (or force=true), preserving non-destructive local placement, visibility, material tint/shading, and variant overrides atomically (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group_path": { "type": "string", "description": "Optional specific linked Child Group path ('group-scenes/<main>/<child>') to reload (omit to reload all linked groups)" },
                    "force": { "type": "boolean", "description": "Reload even when source content hash is unchanged (default false)" },
                    "workspace_id": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "project_localize_module",
            "description": "Detach a linked external .tessel Child Group into independent local editable studio nodes while keeping its current geometry, transforms, visibility, and material overrides (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group_path": { "type": "string", "description": "Linked studio Child Group path ('group-scenes/<main>/<child>') to localize" },
                    "workspace_id": { "type": "string" }
                },
                "required": ["group_path"]
            }
        }),
        json!({
            "name": "project_convert_legacy",
            "description": "Convert a legacy v1/v2 .tessel (ZIP+JSON) archive inside exports/ or active authorized workspace into a modular v3 .tessel asset bundle (or split mixed-medium scenes into a .tesselstudio bundle), with automatic .bak backup and palette cleanup.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": {
                        "type": "string",
                        "description": "Relative path to the legacy v1/v2 .tessel archive inside exports/ or active workspace root"
                    },
                    "output_filename": {
                        "type": "string",
                        "description": "Optional relative destination path inside exports/ or active workspace root"
                    },
                    "create_backup": {
                        "type": "boolean",
                        "description": "Create an automatic .bak copy of the legacy archive before conversion (default true)"
                    },
                    "cleanup_palette": {
                        "type": "boolean",
                        "description": "Repair dangling palette indices and prune unused slots during conversion (default true)"
                    },
                    "replace_in_place": {
                        "type": "boolean",
                        "description": "Replace the legacy regular file when output_filename is omitted or matches filename (default true)"
                    },
                    "type_file": {
                        "type": "string",
                        "enum": ["pixel", "voxel", "low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"],
                        "description": "Optional GroupTypeFile override for single-medium .tessel conversion"
                    },
                    "zstd_level": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 22,
                        "description": "Zstd compression level 1..=22 (default 3)"
                    },
                    "open_after": {
                        "type": "boolean",
                        "description": "Load the converted v3 bundle into the active scene immediately after conversion (default false; blocked while View Renderer lock is active)"
                    },
                    "workspace_id": { "type": "string", "description": "Optional authorized workspace ID (optional when X-Tessel-Workspace-Id HTTP header is provided)" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "project_export",
            "description": "Export the current scene inside the allowed export directory (or active authorized workspace root when workspace_id / X-Tessel-Workspace-Id is supplied). Format matrix: glb/obj/stl export 3D geometry (Voxel/Poly/Character) with optional custom_scale, up_axis (y_up/z_up), pivot (keep/bottom_center/center/min_corner), and selected_only; glb also supports generate_lods (e.g. [1.0, 0.5, 0.25] emitting MSFT_lod + sibling _lodN.glb files), merge_texture_atlas (atlas_max_size/atlas_padding), preserve_instances (default true), split_palette_materials (default true, consistent Palette_NNN_Name materials), deduplicate_vertices, and quantize_mesh (Phase D3b); vox exports the active VoxelVolume; png/gif export the active PixelCanvas (gif supports gif_quality 1..=100 and gif_loop_count).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string" },
                    "format": { "type": "string", "enum": ["glb", "obj", "stl", "vox", "png", "gif"] },
                    "preset": { "type": "string", "enum": ["godot4", "unity", "unreal", "threejs", "print3d"] },
                    "custom_scale": { "type": "number", "minimum": 0.001, "maximum": 10000.0 },
                    "up_axis": { "type": "string", "enum": ["y_up", "z_up"] },
                    "pivot": { "type": "string", "enum": ["keep", "bottom_center", "center", "min_corner"] },
                    "selected_only": { "type": "boolean" },
                    "generate_lods": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 6,
                        "description": "Optional Auto-LOD triangle ratios for .glb export (e.g. [1.0, 0.5, 0.25]); embeds MSFT_lod in primary .glb and writes standalone _lodN.glb siblings (Phase D3b)",
                        "items": { "type": "number", "minimum": 0.05, "maximum": 1.0 }
                    },
                    "merge_texture_atlas": {
                        "type": "boolean",
                        "description": "Merge compatible textured meshes into shared RGBA8 texture atlases (albedo + companion normal/AO/lightmap) on .glb export (default false, Phase D3b)"
                    },
                    "atlas_max_size": {
                        "type": "integer",
                        "minimum": 128,
                        "maximum": 4096,
                        "description": "Maximum texture atlas width/height in pixels when merge_texture_atlas is true (default 2048)"
                    },
                    "atlas_padding": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 16,
                        "description": "Gutter padding pixels extruded around each tile in the merged atlas (default 2)"
                    },
                    "preserve_instances": {
                        "type": "boolean",
                        "description": "Preserve shared Arc<PolyMesh> links and mesh_instances as shared glTF mesh nodes (default true, Phase D3b)"
                    },
                    "split_palette_materials": {
                        "type": "boolean",
                        "description": "Export each used palette slot with its own consistent material name Palette_NNN_Name (default true, Phase D3b)"
                    },
                    "deduplicate_vertices": {
                        "type": "boolean",
                        "description": "Weld identical vertices into compact indexed .glb buffers (default true)"
                    },
                    "quantize_mesh": {
                        "type": "boolean",
                        "description": "Emit KHR_mesh_quantization compact vertex buffers in .glb (default false)"
                    },
                    "gif_quality": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "gif_loop_count": { "type": ["integer", "null"], "minimum": 0, "maximum": 65535 },
                    "workspace_id": { "type": "string", "description": "Optional authorized workspace ID (optional when X-Tessel-Workspace-Id HTTP header is provided)" }
                },
                "required": ["filename", "format"]
            }
        }),
        json!({
            "name": "project_checkpoint",
            "description": "Manage lightweight named in-memory scene checkpoints (save, list, or delete) for safe multi-step AI iteration.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["save", "list", "delete"], "description": "Operation to perform (default 'save')" },
                    "name": { "type": "string", "minLength": 1, "maxLength": 64, "description": "Checkpoint identifier (required for 'save' and 'delete')" }
                }
            }
        }),
        json!({
            "name": "project_restore",
            "description": "Restore a previously saved named checkpoint via the single Command Bus (100% undoable with history_undo).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1, "maxLength": 64 }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "history_undo",
            "description": "Undo the most recent command or AI transaction.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "history_redo",
            "description": "Redo the most recently undone command.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "camera_get",
            "description": "Read the live viewport and scene/projector camera state (target, yaw, pitch, distance) plus frustum framing diagnostics against the selected node, specified node_id/node_name, or full visible scene bounds. Requires the live GUI viewport; unavailable headless.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] },
                    "node_id": { "type": "integer", "minimum": 1, "description": "Optional node_id to evaluate frustum framing against" },
                    "node_name": { "type": "string", "description": "Optional node name to evaluate frustum framing against" },
                    "aspect": { "type": "number", "minimum": 0.1, "maximum": 10.0, "description": "Optional viewport aspect ratio override for frustum framing check" }
                }
            }
        }),
        json!({
            "name": "camera_set_pose",
            "description": "Set target, yaw_deg (or yaw), pitch_deg (or pitch), and/or distance of the live viewport or scene/projector camera in one smooth call, returning updated pose and frustum framing diagnostics. Requires the live GUI viewport (HTTP bridge); fails in headless MCP sessions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "yaw_deg": { "type": "number" },
                    "pitch_deg": { "type": "number" },
                    "yaw": { "type": "number" },
                    "pitch": { "type": "number" },
                    "distance": { "type": "number", "minimum": 0.25 },
                    "fov_deg": { "type": "number", "minimum": 15.0, "maximum": 110.0, "description": "Vertical field of view in degrees (15..=110; overrides 'telephoto' when both are provided)" },
                    "orthographic": { "type": "boolean", "description": "Use orthographic projection (flat perspective for NPR/turnarounds)" },
                    "telephoto": { "type": "boolean", "description": "Use narrow 22-degree telephoto FOV (false resets to 45 deg)" },
                    "node_id": { "type": "integer", "minimum": 1, "description": "Optional node_id to evaluate frustum framing against" },
                    "node_name": { "type": "string", "description": "Optional node name to evaluate frustum framing against" },
                    "aspect": { "type": "number", "minimum": 0.1, "maximum": 10.0, "description": "Optional viewport aspect ratio override for frustum framing check" }
                }
            }
        }),
        json!({
            "name": "camera_list_bookmarks",
            "description": "List all saved camera bookmarks in the current scene (name, target, yaw/yaw_deg, pitch/pitch_deg, distance). Works in both headless and live GUI MCP.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "camera_apply_bookmark",
            "description": "Switch the live viewport or scene/projector camera smoothly to a saved camera bookmark by name and return framing diagnostics. Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1 },
                    "camera": { "type": "string", "enum": ["viewport", "scene"] },
                    "node_id": { "type": "integer", "minimum": 1, "description": "Optional node_id to evaluate frustum framing against" },
                    "node_name": { "type": "string", "description": "Optional node name to evaluate frustum framing against" },
                    "aspect": { "type": "number", "minimum": 0.1, "maximum": 10.0, "description": "Optional viewport aspect ratio override for frustum framing check" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "camera_focus",
            "description": "Frame the currently selected node (or full visible scene bounds) by fitting target and distance on the live viewport or scene camera. Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] }
                }
            }
        }),
        json!({
            "name": "camera_look_at",
            "description": "Point the live viewport or scene/projector camera at an absolute world position [x, y, z]. Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["target"]
            }
        }),
        json!({
            "name": "camera_zoom",
            "description": "Zoom the live viewport or scene/projector camera. Pass factor (> 0, < 1 zooms in) or an absolute distance (> 0). Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] },
                    "factor": { "type": "number" },
                    "distance": { "type": "number", "minimum": 0 }
                }
            }
        }),
        json!({
            "name": "camera_orbit",
            "description": "Orbit the live viewport or scene/projector camera by pixel deltas (dx turns yaw, dy turns pitch). Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] },
                    "dx": { "type": "number" },
                    "dy": { "type": "number" }
                },
                "required": ["dx", "dy"]
            }
        }),
        json!({
            "name": "camera_pan",
            "description": "Pan the live viewport or scene/projector camera target by pixel deltas. Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] },
                    "dx": { "type": "number" },
                    "dy": { "type": "number" }
                },
                "required": ["dx", "dy"]
            }
        }),
        json!({
            "name": "camera_reset",
            "description": "Reset the live viewport or scene/projector camera to its default view. Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] }
                }
            }
        }),
        json!({
            "name": "camera_preset",
            "description": "Move the live viewport or scene/projector camera to a named preset view. Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["viewport", "scene"] },
                    "name": { "type": "string", "enum": ["iso", "front", "back", "right", "left", "top"] }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "camera_snap",
            "description": "Snap the live viewport camera pose to the scene/showcase camera (from='scene', default) or snap the scene camera to the viewport camera (from='viewport') in one call. Requires the live GUI viewport; unavailable headless.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from": {
                        "type": "string",
                        "enum": ["scene", "viewport"],
                        "description": "Source camera to copy pose from: 'scene' (default, snaps viewport to scene camera) or 'viewport' (snaps scene camera to viewport)"
                    }
                }
            }
        }),
        json!({
            "name": "viewport_set_preview",
            "description": "Toggle clean Render Preview mode (hides wireframe overlay and editor gizmos in the live GUI viewport and tessel://viewport/preview). Requires the live GUI viewport.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "preview": { "type": "boolean" }
                },
                "required": ["preview"]
            }
        }),
        json!({
            "name": "viewport_screenshot",
            "description": "Capture the current scene as PNG, JPEG, or WebP (lossy VP8 for quality 1..=99, lossless VP8L for quality=100). When chunked=false (default), returns two MCP content blocks: content[0].text is plain non-JSON summary text (e.g. 'viewport 640x480 sRGB PNG', NOT JSON) paired with an 'image' content block (base64 data + mimeType). In Live GUI mode with no camera override, mirrors the active viewport camera asynchronously offscreen so the UI thread stays non-blocking; offscreen renders support automatic 0.5x draft fallback on readback timeout, draft_mode, render_scale, bookmark_name, and chunked transfer (chunked=true returns JSON job_id for viewport_screenshot_read_chunk).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "width": { "type": "integer", "minimum": 16, "maximum": 1024 },
                    "height": { "type": "integer", "minimum": 16, "maximum": 1024 },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "yaw_deg": { "type": "number", "description": "Camera yaw in degrees (e.g. 25)" },
                    "pitch_deg": { "type": "number", "description": "Camera pitch in degrees (e.g. 15)" },
                    "yaw": { "type": "number", "description": "Camera yaw in radians (use yaw_deg for degrees)" },
                    "pitch": { "type": "number", "description": "Camera pitch in radians (use pitch_deg for degrees)" },
                    "distance": { "type": "number", "minimum": 0.25 },
                    "fov_deg": { "type": "number", "minimum": 15.0, "maximum": 110.0, "description": "Vertical field of view in degrees (15..=110; overrides 'telephoto' when both are provided)" },
                    "bookmark_name": { "type": "string", "description": "Optional saved camera bookmark name to render from" },
                    "preview": { "type": "boolean" },
                    "orthographic": { "type": "boolean", "description": "Render with orthographic projection" },
                    "telephoto": { "type": "boolean", "description": "Render with narrow 22-degree telephoto FOV" },
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"], "description": "Image encoding format (default 'png'; 'jpeg' and 'webp' support lossy quality 1..=99 compression, 'webp' quality=100 uses lossless VP8L)" },
                    "quality": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Encoding quality 1..=100 (default 85; controls JPEG/WebP quality and PNG compression level; WebP quality=100 selects lossless VP8L)" },
                    "render_scale": { "type": "number", "minimum": 0.25, "maximum": 1.0, "description": "Internal render resolution multiplier (0.25..=1.0, default 1.0)" },
                    "draft_mode": { "type": "boolean", "description": "Skip 4x MSAA, shadow map pass, and bloom for fast lightweight preview renders (defaults to scene.draft_mode)" },
                    "use_live_framebuffer": { "type": "boolean", "description": "In live GUI mode, mirror the active viewport camera asynchronously offscreen when no camera override is given so the UI thread stays non-blocking (default true when no camera args)" },
                    "chunked": { "type": "boolean", "description": "Store encoded base64 payload in chunk store and return a job_id for viewport_screenshot_read_chunk (default false)" },
                    "chunk_size_bytes": { "type": "integer", "minimum": 4096, "maximum": 524288, "description": "Chunk size in base64 bytes when chunked=true (default 65536)" }
                }
            }
        }),
        json!({
            "name": "viewport_screenshot_grid",
            "description": "Render a 2x2 multi-angle contact sheet (default: Front, Right, 3/4 Iso, Top — auto-framed to visible scene bounds if target/distance omitted, or custom 'views' array of 1..=4 camera poses) into a single image. Supports draw_labels=true to overlay quadrant label badges, returns resolved camera pose metadata (target, distance, world_aabb, view_poses), and supports format/quality/render_scale/draft_mode/chunked.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cell_width": { "type": "integer", "minimum": 64, "maximum": 512, "description": "Width of each quadrant cell (default 320 -> 640px total)" },
                    "cell_height": { "type": "integer", "minimum": 64, "maximum": 512, "description": "Height of each quadrant cell (default 240 -> 480px total)" },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "distance": { "type": "number", "minimum": 0.25 },
                    "fov_deg": { "type": "number", "minimum": 15.0, "maximum": 110.0 },
                    "orthographic": { "type": "boolean" },
                    "telephoto": { "type": "boolean" },
                    "preview": { "type": "boolean", "description": "Hide editor overlays/grid (default true)" },
                    "draw_labels": { "type": "boolean", "description": "Overlay crisp quadrant label badges onto each contact-sheet cell (default false)" },
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"] },
                    "quality": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "render_scale": { "type": "number", "minimum": 0.25, "maximum": 1.0 },
                    "draft_mode": { "type": "boolean" },
                    "chunked": { "type": "boolean" },
                    "chunk_size_bytes": { "type": "integer", "minimum": 4096, "maximum": 524288 },
                    "views": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 4,
                        "description": "Optional custom camera poses (up to 4) overriding the default Front/Right/Iso/Top layout",
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": { "type": "string" },
                                "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "yaw_deg": { "type": "number" },
                                "pitch_deg": { "type": "number" },
                                "yaw": { "type": "number" },
                                "pitch": { "type": "number" },
                                "distance": { "type": "number", "minimum": 0.25 },
                                "fov_deg": { "type": "number", "minimum": 15.0, "maximum": 110.0 },
                                "orthographic": { "type": "boolean" },
                                "telephoto": { "type": "boolean" }
                            }
                        }
                    }
                }
            }
        }),
        json!({
            "name": "viewport_render_bookmarks",
            "description": "Batch-render all saved camera bookmarks (or a subset via bookmark_names) in one call. Optionally writes images safely inside exports/ (or active workspace root) using 'prefix' and/or returns inline MCP image blocks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bookmark_names": { "type": "array", "items": { "type": "string" }, "description": "Optional subset of bookmark names to render (default: all saved bookmarks)" },
                    "width": { "type": "integer", "minimum": 32, "maximum": 1024 },
                    "height": { "type": "integer", "minimum": 32, "maximum": 1024 },
                    "preview": { "type": "boolean" },
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"] },
                    "quality": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "render_scale": { "type": "number", "minimum": 0.25, "maximum": 1.0 },
                    "draft_mode": { "type": "boolean" },
                    "prefix": { "type": "string", "minLength": 1, "description": "Optional non-empty relative filename prefix inside exports/ or active workspace root (e.g. 'shots/scene' -> 'shots/scene_<bookmark>.png'); colliding sanitized names receive _2/_3 suffixes" },
                    "include_images": { "type": "boolean", "description": "Include inline base64 image blocks (max 4 bookmarks and 8 MiB combined; defaults to true when prefix is omitted and <= 4 bookmarks; required true if prefix is omitted)" }
                }
            }
        }),
        json!({
            "name": "viewport_screenshot_read_chunk",
            "description": "Read a single base64 chunk from a chunked screenshot job created by viewport_screenshot(chunked=true) or viewport_screenshot_grid(chunked=true).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string", "minLength": 1 },
                    "chunk_index": { "type": "integer", "minimum": 0 }
                },
                "required": ["job_id", "chunk_index"]
            }
        }),
        json!({
            "name": "viewport_render_turntable_gif",
            "description": "Render a 360-degree 3D turntable animated .gif (optionally playing clip_name/clip_index across the loop) and save it inside the allowed export directory (or active authorized workspace root). Prefer yaw_deg/pitch_deg (degrees); yaw/pitch are in radians.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string", "description": "Relative filename inside exports/ or active workspace root (e.g. 'turntable.gif')" },
                    "width": { "type": "integer", "minimum": 64, "maximum": 512 },
                    "height": { "type": "integer", "minimum": 64, "maximum": 512 },
                    "frames": { "type": "integer", "minimum": 4, "maximum": 36 },
                    "fps": { "type": "integer", "minimum": 2, "maximum": 30 },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "yaw_deg": { "type": "number", "description": "Starting camera yaw in degrees" },
                    "pitch_deg": { "type": "number", "description": "Camera pitch in degrees" },
                    "yaw": { "type": "number", "description": "Starting camera yaw in radians (use yaw_deg for degrees)" },
                    "pitch": { "type": "number", "description": "Camera pitch in radians (use pitch_deg for degrees)" },
                    "distance": { "type": "number", "minimum": 0.25 },
                    "fov_deg": { "type": "number", "minimum": 15.0, "maximum": 110.0, "description": "Vertical field of view in degrees (15..=110; overrides 'telephoto' when both are provided)" },
                    "preview": { "type": "boolean" },
                    "orthographic": { "type": "boolean", "description": "Render turntable with orthographic projection" },
                    "telephoto": { "type": "boolean", "description": "Render turntable with narrow 22-degree telephoto FOV" },
                    "clip_name": { "type": "string" },
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "gif_quality": { "type": "integer", "minimum": 1, "maximum": 100, "description": "GIF quantization quality (1..=100, default 85)" },
                    "gif_loop_count": { "type": ["integer", "null"], "minimum": 0, "maximum": 65535, "description": "GIF repeat count (0 or null = infinite loop, default 0)" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "viewport_solo_group",
            "description": "Non-destructively isolate a studio MainGroup or ChildGroup in the viewport for inspection without mutating authored node visibility (TS7; pass group_path=null or omit to clear solo; allowed in View Renderer mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group_path": { "type": ["string", "null"], "description": "Canonical GroupPath to solo (e.g. 'group-scenes/city' or 'group-scenes/city/tower'), or null/empty to show all groups" }
                }
            }
        }),
        json!({
            "name": "viewport_set_section_plane",
            "description": "Configure the real-time world-space GPU architectural section clipping plane (TS7; allowed in View Renderer mode). Fragments with dot(world_pos - origin, normal) >= 0 are kept; pass axis ('x'|'-x'|'y'|'-y'|'z'|'-z') + offset OR explicit origin + normal.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "enabled": { "type": "boolean", "description": "Enable or disable the section clipping plane (defaults to true when origin/normal/axis is provided)" },
                    "axis": { "type": "string", "enum": ["x", "-x", "y", "-y", "z", "-z"], "description": "Optional cardinal cut normal direction shortcut (e.g. '-y' cuts away geometry above offset)" },
                    "offset": { "type": "number", "description": "Plane offset in meters along 'axis' (default 0.0)" },
                    "origin": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space point [x, y, z] on the clipping plane" },
                    "normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space unit normal [nx, ny, nz] pointing toward the kept half-space" }
                }
            }
        }),
        json!({
            "name": "viewport_render_queue",
            "description": "Deterministic batch View Renderer review queue (TS7; allowed in View Renderer mode): renders camera bookmarks x Studio Scenarios x per-MainGroup solo turntables safely inside exports/ (or active workspace root) without mutating live scene state. Supports dry_run=true to preview the exact job matrix without GPU.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prefix": { "type": "string", "minLength": 1, "description": "Relative output filename prefix inside exports/ or active workspace root (e.g. 'review/shot')" },
                    "bookmark_names": { "type": "array", "items": { "type": "string" }, "description": "Optional subset of saved camera bookmark names (default: all saved bookmarks when turntable_groups is omitted)" },
                    "scenarios": { "type": "array", "items": { "type": "string" }, "description": "Optional Studio Scenario names to iterate across (pass ['*'] for all saved scenarios; omit for current lighting only)" },
                    "turntable_groups": { "type": "array", "items": { "type": "string" }, "description": "Optional studio GroupPaths to solo-isolate and render as multi-angle turntables (pass ['*'] for all MainGroups)" },
                    "turntable_angles": { "type": "integer", "minimum": 1, "maximum": 16, "description": "Number of evenly-spaced yaw angles per solo turntable group (default 4 -> 0/90/180/270 deg)" },
                    "width": { "type": "integer", "minimum": 32, "maximum": 1024 },
                    "height": { "type": "integer", "minimum": 32, "maximum": 1024 },
                    "format": { "type": "string", "enum": ["png", "jpeg", "webp"] },
                    "quality": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "render_scale": { "type": "number", "minimum": 0.25, "maximum": 1.0 },
                    "draft_mode": { "type": "boolean" },
                    "preview": { "type": "boolean" },
                    "dry_run": { "type": "boolean", "description": "When true, validates paths and returns the planned render matrix without running GPU renders (default false)" }
                },
                "required": ["prefix"]
            }
        }),
        json!({
            "name": "project_prefab_save",
            "description": "Save a scene node and its entire descendant subtree (meshes, voxels, pixels, overrides, extras, and used palette entries) as a reusable local .tesselprefab.json file inside exports/prefabs/ (or <workspace>/prefabs/ when workspace_id is active).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1, "description": "Prefab name (saved as prefabs/<name>.tesselprefab.json)" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string", "description": "Exact name or unique glob pattern of the root node to save" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "project_prefab_load",
            "description": "Load a local .tesselprefab.json prefab from exports/ (or active workspace root) into the active scene as a fresh node subtree (undoable), with optional target Child Group ('group_path' in .tesselstudio), root position, rotation_deg, scale, and overwrite_palette. Deduplicates colliding node names automatically.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "minLength": 1, "description": "Prefab name (loads prefabs/<name>.tesselprefab.json) or relative path inside exports/ or workspace root" },
                    "group_path": { "type": "string", "description": "Optional registered studio Child Group path ('group-scenes/<main>/<child>') in .tesselstudio workspaces (defaults to selected node's Child Group)" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "overwrite_palette": { "type": "boolean", "description": "Overwrite existing palette slots with prefab colors (default false: only fills missing slots)" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "project_prefab_list",
            "description": "List all saved local .tesselprefab.json prefabs in exports/prefabs/ (or <workspace>/prefabs/ when workspace_id is active).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "workspace_verify",
            "description": "Verify an opaque workspace_id (passed via X-Tessel-Workspace-Id HTTP header or workspace_id argument) and return its validity and workspace name. Blind ID model: never lists other workspaces.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string", "description": "Opaque workspace ID provided by the user (optional when X-Tessel-Workspace-Id header is sent)" }
                }
            }
        }),
        json!({
            "name": "workspace_mkdir",
            "description": "Create a subdirectory strictly inside the authorized workspace root. Requires a valid workspace_id (header or body); rejected with WORKSPACE_REQUIRED in default mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "minLength": 1, "description": "Relative subdirectory path to create inside the workspace root" },
                    "workspace_id": { "type": "string", "description": "Opaque workspace ID (optional when X-Tessel-Workspace-Id header is sent)" }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "workspace_move_file",
            "description": "Move or rename a file or directory strictly within the authorized workspace root. Requires a valid workspace_id (header or body); rejected with WORKSPACE_REQUIRED in default mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from": { "type": "string", "minLength": 1, "description": "Relative source path inside the workspace root" },
                    "to": { "type": "string", "minLength": 1, "description": "Relative destination path inside the workspace root" },
                    "overwrite": { "type": "boolean", "description": "Allow replacing an existing non-symlink file at destination (default false)" },
                    "workspace_id": { "type": "string", "description": "Opaque workspace ID (optional when X-Tessel-Workspace-Id header is sent)" }
                },
                "required": ["from", "to"]
            }
        }),
        json!({
            "name": "workspace_list_files",
            "description": "List files and subdirectories strictly inside the authorized workspace root (deterministic, non-symlink, bounded). Requires a valid workspace_id (header or body); rejected with WORKSPACE_REQUIRED in default mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative subdirectory inside workspace (default '.')" },
                    "recursive": { "type": "boolean", "description": "Recursively list subdirectories up to depth 8 (default false)" },
                    "max_entries": { "type": "integer", "minimum": 1, "maximum": 1000, "description": "Maximum entries to return (default 1000)" },
                    "workspace_id": { "type": "string", "description": "Opaque workspace ID (optional when X-Tessel-Workspace-Id header is sent)" }
                }
            }
        }),
        json!({
            "name": "workspace_load_to_gui",
            "description": "Open and display a .tessel project file from the authorized workspace in a GUI tab scoped exclusively to that workspace_id (never touches other workspace tabs). Requires live GUI and valid workspace_id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "minLength": 1, "description": "Relative path to a .tessel file inside the workspace root" },
                    "new_tab": { "type": "boolean", "description": "Open in a fresh tab owned by this workspace even when an existing clean workspace tab is open (default false)" },
                    "workspace_id": { "type": "string", "description": "Opaque workspace ID (optional when X-Tessel-Workspace-Id header is sent)" }
                },
                "required": ["path"]
            }
        }),
    ]
}
