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
            "description": "Convert a voxel volume into a Low-Poly/Mid-Poly mesh via blocky 'greedy' meshing (default) or organic smooth remeshing ('dual_contouring' Surface Nets or 'laplacian' manifold quad smoothing with optional volume-preserving Taubin smoothing) (Phase D2b).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "mode": { "type": "string", "enum": ["greedy", "dual_contouring", "laplacian"], "description": "Conversion strategy: 'greedy' (default blocky), 'dual_contouring' (organic Surface Nets isosurface), or 'laplacian' (manifold per-voxel smooth)" },
                    "method": { "type": "string", "enum": ["greedy", "dual_contouring", "laplacian"], "description": "Alias for 'mode'" },
                    "smooth_iterations": { "type": "integer", "minimum": 0, "maximum": 32, "description": "Taubin/Laplacian smoothing iterations (defaults: 0 greedy, 2 dual_contouring, 3 laplacian)" },
                    "smooth_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Smoothing step strength lambda (0.0..=1.0, default 0.5)" },
                    "preserve_volume": { "type": "boolean", "description": "Use volume-preserving Taubin smoothing instead of shrinking Laplacian (default true)" },
                    "smooth_shading": { "type": "boolean", "description": "Enable smooth vertex normals on output mesh (defaults false for greedy, true for organic modes)" },
                    "auto_smooth_angle_deg": { "type": "number", "minimum": 0.0, "maximum": 180.0, "description": "Optional auto-smooth dihedral angle threshold in degrees (e.g. 45.0)" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (default 65536, max 250000)" },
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
                    "radius": { "type": "number", "exclusiveMinimum": 0 },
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
    ]
}
