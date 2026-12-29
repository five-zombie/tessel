use serde_json::{json, Value};

pub(super) fn voxel_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "voxel_create_volume",
            "description": "Create a new empty 3D voxel volume node and make it active.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "voxel_set_voxels",
            "description": "Place or erase individual 3D voxels in the active or specified voxel node. Omit palette_index or pass null to erase. Supports optional X/Y/Z mirror symmetry.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "voxels": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 50000,
                        "items": {
                            "type": "object",
                            "properties": {
                                "x": { "type": "integer" },
                                "y": { "type": "integer" },
                                "z": { "type": "integer" },
                                "palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255 }
                            },
                            "required": ["x", "y", "z"]
                        }
                    },
                    "mirror_x": { "type": "boolean" },
                    "mirror_y": { "type": "boolean" },
                    "mirror_z": { "type": "boolean" }
                },
                "required": ["voxels"]
            }
        }),
        json!({
            "name": "voxel_inspect",
            "description": "Inspect a voxel volume node (voxel count, chunk count, and inclusive min/max bounds) without mutating the scene.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "voxel_import",
            "description": "Import a MagicaVoxel .vox file from inside the allowed exports directory as a new voxel volume node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string", "description": "Relative .vox filename inside exports/" },
                    "name": { "type": "string" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "voxel_fill_box",
            "description": "Fill or carve an axis-aligned 3D voxel box (solid or hollow) in the active or specified voxel node. Pass palette_index: null to erase/carve. Supports mirror_x/y/z.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "min": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "max": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255 },
                    "hollow": { "type": "boolean" },
                    "mirror_x": { "type": "boolean" },
                    "mirror_y": { "type": "boolean" },
                    "mirror_z": { "type": "boolean" }
                },
                "required": ["min", "max"]
            }
        }),
        json!({
            "name": "voxel_fill_ellipsoid",
            "description": "Fill or carve a 3D voxel ellipsoid for organic parts (head, torso, boulders). Pass palette_index: null to erase/carve. Supports mirror_x/y/z.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "center": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "radii": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255 },
                    "mirror_x": { "type": "boolean" },
                    "mirror_y": { "type": "boolean" },
                    "mirror_z": { "type": "boolean" }
                },
                "required": ["center", "radii"]
            }
        }),
        json!({
            "name": "voxel_convert_to_lowpoly",
            "description": "Convert a voxel volume into a Poly mesh (type_file: low-poly | low-mid-poly | mid-poly | mid-high-poly) via blocky 'greedy' meshing (default) or organic smooth remeshing ('dual_contouring' Surface Nets or 'laplacian' manifold quad smoothing with optional volume-preserving Taubin smoothing) (Phase D2b; alias for voxel_convert_to_poly).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "target_type_file": { "type": "string", "enum": ["low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"], "description": "Target polygonal tier (defaults to target_group_path's tier if existing, else 'low-poly')" },
                    "target_group_path": { "type": "string", "description": "Optional registered .tesselstudio Child Group ('group-scenes/<main>/<child>') or Main Group ('group-scenes/<main>') destination" },
                    "mode": { "type": "string", "enum": ["greedy", "dual_contouring", "laplacian"], "description": "Conversion strategy: 'greedy' (default blocky), 'dual_contouring' (organic Surface Nets isosurface), or 'laplacian' (manifold per-voxel smooth)" },
                    "method": { "type": "string", "enum": ["greedy", "dual_contouring", "laplacian"], "description": "Alias for 'mode'" },
                    "smooth_iterations": { "type": "integer", "minimum": 0, "maximum": 32, "description": "Taubin/Laplacian smoothing iterations (defaults: 0 greedy, 2 dual_contouring, 3 laplacian)" },
                    "smooth_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Smoothing step strength lambda (0.0..=1.0, default 0.5)" },
                    "preserve_volume": { "type": "boolean", "description": "Use volume-preserving Taubin smoothing instead of shrinking Laplacian (default true)" },
                    "smooth_shading": { "type": "boolean", "description": "Enable smooth vertex normals on output mesh (defaults false for greedy, true for organic modes)" },
                    "auto_smooth_angle_deg": { "type": "number", "minimum": 0.0, "maximum": 180.0, "description": "Optional auto-smooth dihedral angle threshold in degrees (e.g. 45.0)" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (clamped to target_type_file cap)" },
                    "sharp_features": { "type": "boolean", "description": "Preserve sharp creases via QEF Dual Contouring" },
                    "qef_threshold": { "type": "number", "minimum": 0.0001, "maximum": 1.0, "description": "QEF singular-value threshold for sharp_features" }
                }
            }
        }),
        json!({
            "name": "voxel_convert_to_poly",
            "description": "Convert a voxel volume into a Poly mesh targeting an explicit polygonal tier ('low-poly' | 'low-mid-poly' | 'mid-poly' | 'mid-high-poly') and optional .tesselstudio destination group ('target_group_path'), enforcing the target tier's triangle budget atomically (DT3, #21).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "target_type_file": { "type": "string", "enum": ["low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"], "description": "Target polygonal tier (defaults to target_group_path's tier if existing, else 'low-poly')" },
                    "target_group_path": { "type": "string", "description": "Optional registered .tesselstudio Child Group ('group-scenes/<main>/<child>') or Main Group ('group-scenes/<main>') destination" },
                    "mode": { "type": "string", "enum": ["greedy", "dual_contouring", "laplacian"], "description": "Conversion strategy: 'greedy' (default blocky), 'dual_contouring' (organic Surface Nets isosurface), or 'laplacian' (manifold per-voxel smooth)" },
                    "method": { "type": "string", "enum": ["greedy", "dual_contouring", "laplacian"], "description": "Alias for 'mode'" },
                    "smooth_iterations": { "type": "integer", "minimum": 0, "maximum": 32, "description": "Taubin/Laplacian smoothing iterations (defaults: 0 greedy, 2 dual_contouring, 3 laplacian)" },
                    "smooth_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Smoothing step strength lambda (0.0..=1.0, default 0.5)" },
                    "preserve_volume": { "type": "boolean", "description": "Use volume-preserving Taubin smoothing instead of shrinking Laplacian (default true)" },
                    "smooth_shading": { "type": "boolean", "description": "Enable smooth vertex normals on output mesh (defaults false for greedy, true for organic modes)" },
                    "auto_smooth_angle_deg": { "type": "number", "minimum": 0.0, "maximum": 180.0, "description": "Optional auto-smooth dihedral angle threshold in degrees (e.g. 45.0)" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (clamped to target_type_file cap)" },
                    "sharp_features": { "type": "boolean", "description": "Preserve sharp creases via QEF Dual Contouring" },
                    "qef_threshold": { "type": "number", "minimum": 0.0001, "maximum": 1.0, "description": "QEF singular-value threshold for sharp_features" }
                }
            }
        }),
        json!({
            "name": "voxel_read_voxels",
            "description": "Read occupied voxels inside an optional inclusive [min, max] 3D region without mutating the scene.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "min": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "max": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50000 }
                }
            }
        }),
        json!({
            "name": "voxel_sample_slice",
            "description": "Sample occupied voxels on a 2D orthogonal slice plane (axis='x'|'y'|'z' at integer coordinate 'slice') without mutating the scene.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "axis": { "type": "string", "enum": ["x", "y", "z"] },
                    "slice": { "type": "integer" },
                    "u_range": { "type": "array", "items": { "type": "integer" }, "minItems": 2, "maxItems": 2 },
                    "v_range": { "type": "array", "items": { "type": "integer" }, "minItems": 2, "maxItems": 2 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50000 }
                },
                "required": ["axis", "slice"]
            }
        }),
        json!({
            "name": "voxel_fill_cylinder",
            "description": "Fill or carve a 3D voxel cylinder (solid or hollow) along X, Y (default), or Z axis. Pass palette_index: null to carve. Supports mirror_x/y/z.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "center": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "axis": { "type": "string", "enum": ["x", "y", "z"] },
                    "radius": { "type": "number", "exclusiveMinimum": 0, "maximum": 128.0 },
                    "height": { "type": "integer", "minimum": 1, "maximum": 256 },
                    "palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255 },
                    "hollow": { "type": "boolean" },
                    "mirror_x": { "type": "boolean" },
                    "mirror_y": { "type": "boolean" },
                    "mirror_z": { "type": "boolean" }
                },
                "required": ["center", "radius", "height"]
            }
        }),
        json!({
            "name": "voxel_fill_cone",
            "description": "Fill or carve a 3D voxel cone or frustum (solid or hollow) along X, Y (default), or Z axis. Pass palette_index: null to erase/carve. Supports mirror_x/y/z.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "base_center": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "axis": { "type": "string", "enum": ["x", "y", "z"] },
                    "base_radius": { "type": "number", "minimum": 0.0, "maximum": 128.0 },
                    "top_radius": { "type": "number", "minimum": 0.0, "maximum": 128.0 },
                    "height": { "type": "integer", "minimum": 1, "maximum": 256 },
                    "palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255 },
                    "hollow": { "type": "boolean" },
                    "mirror_x": { "type": "boolean" },
                    "mirror_y": { "type": "boolean" },
                    "mirror_z": { "type": "boolean" }
                },
                "required": ["base_center", "base_radius", "top_radius", "height"]
            }
        }),
        json!({
            "name": "voxel_crop",
            "description": "Crop a voxel volume to an inclusive 3D bounding box [min, max], erasing all occupied voxels strictly outside the box (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "min": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "max": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["min", "max"]
            }
        }),
        json!({
            "name": "voxel_boolean",
            "description": "Apply a 3D boolean operation ('union', 'subtract', or 'intersect') to a target voxel volume using an operand voxel volume shifted by an optional integer offset [dx, dy, dz] (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "description": "Target VoxelVolume node ID (defaults to active voxel volume)" },
                    "operand_node_id": { "type": "integer", "minimum": 1, "description": "Operand VoxelVolume node ID" },
                    "op": { "type": "string", "enum": ["union", "subtract", "intersect"] },
                    "offset": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3, "description": "Integer [dx, dy, dz] offset applied to operand voxels (default [0, 0, 0])" }
                },
                "required": ["operand_node_id", "op"]
            }
        }),
        json!({
            "name": "voxel_draw_line",
            "description": "Draw or carve a 3D Bresenham voxel line between start and end (inclusive) with optional brush radius (0..=8) and mirror_x/y/z.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "start": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "end": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "radius": { "type": "integer", "minimum": 0, "maximum": 8 },
                    "palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255 },
                    "mirror_x": { "type": "boolean" },
                    "mirror_y": { "type": "boolean" },
                    "mirror_z": { "type": "boolean" }
                },
                "required": ["start", "end"]
            }
        }),
        json!({
            "name": "voxel_flood_fill",
            "description": "6-connected 3D flood fill starting at seed [x,y,z]. Replaces connected matching color (or enclosed cavity) with palette_index (or null to erase).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "seed": { "type": "array", "items": { "type": "integer" }, "minItems": 3, "maxItems": 3 },
                    "palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50000 }
                },
                "required": ["seed"]
            }
        }),
        json!({
            "name": "voxel_replace_color",
            "description": "Replace all voxels matching from_palette_index with to_palette_index (or null to erase) in a voxel volume.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "from_palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "to_palette_index": { "type": ["integer", "null"], "minimum": 1, "maximum": 255 }
                },
                "required": ["from_palette_index"]
            }
        }),
        json!({
            "name": "voxel_hollow",
            "description": "Hollow out strictly interior voxels of a volume, preserving an outer shell of the specified wall thickness (1..=8, default 1).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "thickness": { "type": "integer", "minimum": 1, "maximum": 8 }
                }
            }
        }),
        json!({
            "name": "voxel_mirror_volume",
            "description": "Mirror a voxel volume across axis ('x'|'y'|'z'). Set copy=true to keep originals and mirror across origin/pivot, or copy=false (default) to flip in place.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "axis": { "type": "string", "enum": ["x", "y", "z"] },
                    "copy": { "type": "boolean" },
                    "pivot": { "type": "integer" }
                },
                "required": ["axis"]
            }
        }),
        json!({
            "name": "voxel_rotate_90",
            "description": "Rotate a voxel volume in 90-degree increments (right-handed) around axis ('x'|'y'|'z') about its bounding-box center.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "axis": { "type": "string", "enum": ["x", "y", "z"] },
                    "steps": { "type": "integer", "description": "Number of 90-degree turns (positive or negative, default 1)" }
                },
                "required": ["axis"]
            }
        }),
        json!({
            "name": "voxel_export",
            "description": "Export a specific voxel volume node directly to a MagicaVoxel .vox file inside the allowed exports/workspace directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "filename": { "type": "string", "description": "Relative .vox filename inside exports/ or active workspace" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "voxel_split_by_rig",
            "description": "Auto-split a monolithic VoxelVolume into rigid per-bone child VoxelVolume parts and rigidly bind each part to its assigned bone on the active CharacterRig (supports optional explicit per-region AABB overrides).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "hide_source": { "type": "boolean", "description": "Hide original unsplit VoxelVolume after splitting (default true)" },
                    "regions": {
                        "type": "array",
                        "description": "Optional explicit region-to-bone overrides [{bone_id, min:[x,y,z], max:[x,y,z]}]",
                        "items": {
                            "type": "object",
                            "properties": {
                                "bone_id": { "type": "integer" },
                                "min": { "type": "array", "items": { "type": "integer" } },
                                "max": { "type": "array", "items": { "type": "integer" } }
                            },
                            "required": ["bone_id", "min", "max"]
                        }
                    }
                }
            }
        }),
        json!({
            "name": "voxel_flipbook_add_frame",
            "description": "Add a blank or duplicated frame to a VoxelVolume's stop-motion flipbook / frame-swap animation and activate it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "duplicate_current": { "type": "boolean", "description": "Copy voxels from the active frame (default false)" }
                }
            }
        }),
        json!({
            "name": "voxel_flipbook_set_frame",
            "description": "Switch the active frame of a VoxelVolume's flipbook, persisting current volume edits to the outgoing frame.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "frame_index": { "type": "integer", "minimum": 0 }
                },
                "required": ["frame_index"]
            }
        }),
        json!({
            "name": "voxel_flipbook_set_fps",
            "description": "Configure playback FPS (1..=60) and looping mode on a VoxelVolume's flipbook.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "fps": { "type": "number", "minimum": 1.0, "maximum": 60.0 },
                    "looping": { "type": "boolean" }
                },
                "required": ["fps"]
            }
        }),
    ]
}
