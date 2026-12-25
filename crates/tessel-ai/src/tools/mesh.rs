use serde_json::{json, Value};

pub(super) fn mesh_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "mesh_create_primitive",
            "description": "Create a tier-aware primitive mesh (cube, plane, cylinder, cone, sphere, torus, capsule) with optional segments, smooth_shading, auto_smooth_angle_deg, position, rotation_deg, scale, and vertical pivot anchor ('bottom' default, 'center', or 'top'). Canonical local axes (+Y Up, +Z Front): 'torus' lies in the XZ plane with its hole/symmetry axis along +Y (major_r=0.36*size, minor_r=0.14*size); 'capsule' & 'cylinder' extend vertically along +Y; 'cone' has its circular base in XZ at y=0 with apex along +Y; 'plane' lies in XZ with +Y normal. 'size' accepts either a scalar (>= 0.0005) or [sx, sy, sz] non-uniform dimensions.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": ["cube", "plane", "cylinder", "cone", "sphere", "torus", "capsule"], "description": "Primitive shape (canonical axes: torus=XZ ring with +Y hole axis; capsule/cylinder=+Y axis; cone=XZ base with +Y apex; plane=XZ with +Y normal)" },
                    "size": {
                        "oneOf": [
                            { "type": "number", "minimum": 0.0005 },
                            { "type": "array", "items": { "type": "number", "minimum": 0.0005 }, "minItems": 3, "maxItems": 3 }
                        ]
                    },
                    "segments": { "type": "integer", "minimum": 3, "maximum": 128, "description": "Radial segment count for curved primitives (cylinder, cone, sphere, torus, capsule); defaults to active Poly tier profile" },
                    "smooth_shading": { "type": "boolean", "description": "Enable smooth vertex normals; defaults to active Poly tier profile for curved primitives" },
                    "auto_smooth_angle_deg": { "type": ["number", "null"], "minimum": 0.0, "maximum": 180.0, "description": "Optional auto-smooth dihedral angle threshold in degrees (0..=180) or null to clear; defaults to active Poly tier profile" },
                    "anchor": { "type": "string", "enum": ["bottom", "center", "top"], "description": "Local vertical pivot anchor (default 'bottom': y in [0, size_y]; 'center': y in [-size_y/2, +size_y/2]; 'top': y in [-size_y, 0])" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Node position [x, y, z] of the selected pivot anchor (local to parent; world space when unparented)" },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local Euler rotation [rx, ry, rz] in degrees using intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ)" },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["kind"]
            }
        }),
        json!({
            "name": "mesh_create_terrain",
            "description": "Generate a faceted (or smooth) Poly terrain / diorama mesh centered on X/Z from either an explicit 'heights' grid ((subdiv_x+1)*(subdiv_z+1)) or deterministic seeded 2D fBm noise, with planar UVs, optional 'island_falloff', and elevation-banded 'palette_bands'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "width": { "type": "number", "minimum": 0.05, "description": "Terrain width along X (default 10.0)" },
                    "depth": { "type": "number", "minimum": 0.05, "description": "Terrain depth along Z (default 10.0)" },
                    "subdiv_x": { "type": "integer", "minimum": 1, "maximum": 128, "description": "Grid cells along X (default 16)" },
                    "subdiv_z": { "type": "integer", "minimum": 1, "maximum": 128, "description": "Grid cells along Z (default 16)" },
                    "height_scale": { "type": "number", "description": "Vertical amplitude multiplier (default 2.0)" },
                    "seed": { "type": "integer", "minimum": 0, "description": "Deterministic noise seed (default 42)" },
                    "octaves": { "type": "integer", "minimum": 1, "maximum": 8, "description": "fBm octaves (default 4)" },
                    "frequency": { "type": "number", "minimum": 0.001, "description": "Noise spatial frequency (default 0.35)" },
                    "island_falloff": { "type": "number", "minimum": 0.0, "description": "Radial edge attenuation for island dioramas (default 0.0)" },
                    "heights": { "type": "array", "items": { "type": "number" }, "description": "Optional explicit heightmap values of length (subdiv_x+1)*(subdiv_z+1)" },
                    "palette_bands": { "type": "array", "items": { "type": "integer", "minimum": 1, "maximum": 255 }, "description": "Optional elevation-ordered palette indices (low -> high)" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "smooth_shading": { "type": "boolean" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                }
            }
        }),
        json!({
            "name": "mesh_create_lathe",
            "description": "Create a surface-of-revolution (lathe) Poly mesh by revolving a 2D profile [[radius, y], ...] (bottom-to-top) around the +Y axis with automatic outward CCW winding and pole collapse. Use angle_deg=360 for domes/helmets/boots/props or partial arcs (e.g. 160-180) for curved visors and shields.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "profile": {
                        "type": "array",
                        "minItems": 2,
                        "maxItems": 128,
                        "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                    },
                    "segments": { "type": "integer", "minimum": 3, "maximum": 64 },
                    "angle_deg": { "type": "number", "minimum": 1.1, "maximum": 360.0 },
                    "cap_ends": { "type": "boolean" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["profile"]
            }
        }),
        json!({
            "name": "mesh_create_extruded_polygon",
            "description": "Create a 3D Poly mesh by extruding a 2D XY polygon [[x, y], ...] (3..=64 points) by 'depth' along Z (centered on [-depth/2, +depth/2]). Automatically normalizes CW/CCW winding so front/back caps and side walls always face outward. Ideal for neckties, armor plates, buckles, weapon silhouettes, blades, and emblems.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "points": {
                        "type": "array",
                        "minItems": 3,
                        "maxItems": 64,
                        "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                    },
                    "depth": { "type": "number", "minimum": 0.005 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["points", "depth"]
            }
        }),
        json!({
            "name": "mesh_create_loft",
            "description": "Create a lofted Poly mesh by connecting 2..=32 closed 3D cross-section rings of equal vertex count (3..=64) with automatic outward CCW winding and optional end caps. Ideal for tapered torsos, limbs, boots, backpacks, capes, and rifle stocks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "sections": {
                        "type": "array",
                        "description": "2..=32 closed cross-section rings, each an array of 3..=64 3D points [[x,y,z], ...]. Example (2 square rings): [[[-0.2, 0.0, -0.2], [0.2, 0.0, -0.2], [0.2, 0.0, 0.2], [-0.2, 0.0, 0.2]], [[-0.1, 1.0, -0.1], [0.1, 1.0, -0.1], [0.1, 1.0, 0.1], [-0.1, 1.0, 0.1]]].",
                        "minItems": 2,
                        "maxItems": 32,
                        "items": {
                            "type": "array",
                            "minItems": 3,
                            "maxItems": 64,
                            "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                        }
                    },
                    "cap_ends": { "type": "boolean" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["sections"]
            }
        }),
        json!({
            "name": "mesh_create_raw",
            "description": "Create a custom Poly mesh directly from explicit 3D vertices [[x,y,z], ...] and faces (triangles/quads/n-gons with optional per-face palette_index and per-corner uvs). Ideal for bespoke 1:1 character anatomy, helmets, clothing, and organic silhouettes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "vertices": {
                        "type": "array",
                        "minItems": 3,
                        "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                    },
                    "faces": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "vertices": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 3 },
                                "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                                "uvs": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }, "minItems": 3 }
                            },
                            "required": ["vertices"]
                        }
                    },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "smooth": { "type": "boolean" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["vertices", "faces"]
            }
        }),
        json!({
            "name": "mesh_create_curve_tube",
            "description": "Create a smooth curved strap, shoulder belt, cable, pipe, finger, or branch following 3D control points [[x,y,z], ...]. Supports uniform 'radius', per-point 'radii' array, or linear taper via 'radius_start'/'radius_end'. Set flatness=0.25 for flat straps or 1.0 for round tubes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "points": {
                        "type": "array",
                        "minItems": 2,
                        "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                    },
                    "radius": { "type": "number", "minimum": 0.0005 },
                    "radii": {
                        "type": "array",
                        "items": { "type": "number", "minimum": 0.0005 },
                        "description": "Optional per-point radius array (must match points length) for organic tapering (each >= 0.0005 m)"
                    },
                    "radius_start": { "type": "number", "minimum": 0.0005, "description": "Optional start radius for linear taper along path (>= 0.0005 m)" },
                    "radius_end": { "type": "number", "minimum": 0.0005, "description": "Optional end radius for linear taper along path (>= 0.0005 m)" },
                    "flatness": { "type": "number", "minimum": 0.1, "maximum": 1.0 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 }
                },
                "required": ["points"]
            }
        }),
        json!({
            "name": "mesh_create_sweep",
            "description": "Sweep/extrude a 2D cross-section profile [[x,y], ...] along a 3D path [[x,y,z], ...] using a minimized-twist parallel-transport frame (ideal for moldings, arches, beams, trims, and rails).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "profile": {
                        "type": "array",
                        "minItems": 2,
                        "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                    },
                    "path": {
                        "type": "array",
                        "minItems": 2,
                        "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                    },
                    "closed_profile": { "type": "boolean", "description": "Close the 2D profile loop (default true)" },
                    "cap_ends": { "type": "boolean", "description": "Cap start and end faces when closed_profile=true (default true)" },
                    "smooth_path": { "type": "boolean", "description": "Apply Chaikin smoothing to path with >=3 points (default false)" },
                    "scale_end": { "type": "number", "minimum": 0.01, "description": "Uniform profile scale multiplier at end of path (default 1.0)" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 }
                },
                "required": ["profile", "path"]
            }
        }),
        json!({
            "name": "mesh_import",
            "description": "Import a .obj, .glb, or .stl 3D mesh from the allowed workspace/export directory into Poly mode (type_file: low-poly | low-mid-poly | mid-poly | mid-high-poly), welding coincident vertices on .obj/.stl, preserving .glb PBR materials/textures/UVs, with optional height/pivot/up-axis normalization. For multi-node .glb scenes preserving full hierarchy, use project(action='import_module').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string" },
                    "name": { "type": "string" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "weld_vertices": { "type": "boolean", "description": "Weld coincident vertices on .obj/.stl import while preserving per-face UVs (default true)" },
                    "target_height": { "type": "number", "minimum": 0.001, "description": "Optional target Y height in meters; uniformly scales imported mesh to match" },
                    "center_pivot": { "type": ["string", "boolean"], "description": "Optional pivot alignment: 'bottom' (or true: center XZ, base Y=0), 'center' (center XYZ), or 'top'" },
                    "auto_up_axis": { "type": "boolean", "description": "When true, detects Z-up geometry and rotates -90 deg around +X to Tessel's +Y-up space (default false)" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "mesh_fill_texture",
            "description": "Fill the entire auto-UV RGBA texture of a Poly mesh with a solid palette color.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 }
                },
                "required": ["palette_index"]
            }
        }),
        json!({
            "name": "mesh_fill_smart_material",
            "description": "Generate and apply a procedural Smart Material RGBA texture (base color + curvature-driven convex edge wear + AO/concavity cavity dirt + optional procedural noise 'stone_grain'/'plaster'/'wood'/'organic_muscle', auto-normal/bump map, 3D triplanar projection, and built-in PBR preset) onto a Poly mesh in one atomic undoable command. Preserves existing paint layers by writing into the active layer (or explicit 'layer_id') unless 'overwrite_layers: true' is set.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "layer_id": { "type": "integer", "minimum": 1, "description": "Optional existing paint layer ID to write the smart material into (defaults to active paint layer when layers exist)" },
                    "overwrite_layers": { "type": "boolean", "description": "When true, explicitly clears existing paint layers before replacing the flat texture (default false: preserves paint layers)" },
                    "preset": { "type": "string", "enum": ["stone_weathered", "terracotta", "dark_iron", "organic_matte", "water"], "description": "Optional built-in PBR preset seeding base color, material properties, and default noise/bump" },
                    "base_palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "edge_palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "cavity_palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "edge_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "edge_threshold": { "type": "number", "minimum": 0.5, "maximum": 0.95 },
                    "cavity_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "cavity_threshold": { "type": "number", "minimum": 0.05, "maximum": 1.0 },
                    "ao_darken": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "noise_kind": { "type": "string", "enum": ["none", "stone_grain", "plaster", "wood", "organic_muscle"], "description": "Procedural micro-surface noise generator (default 'none' unless implied by preset)" },
                    "noise_scale": { "type": "number", "minimum": 0.25, "maximum": 128.0, "description": "Spatial frequency of procedural noise (default 8.0)" },
                    "noise_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Procedural noise albedo modulation strength (default 0.35)" },
                    "bump_strength": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Auto-generated tangent-space normal/bump intensity (0 disables; defaults to 0.65 when noise_kind != none)" },
                    "triplanar": { "type": "boolean", "description": "Project procedural noise in 3D mesh-local triplanar space to avoid UV stretching (defaults to true when noise_kind != none)" },
                    "triplanar_sharpness": { "type": "number", "minimum": 1.0, "maximum": 16.0, "description": "Triplanar axis blend sharpness exponent (default 4.0)" },
                    "enable_gpu_triplanar": { "type": "boolean", "description": "Also enable real-time GPU world-space triplanar mapping on the mesh material (default false)" },
                    "triplanar_scale": { "type": "number", "minimum": 0.05, "maximum": 64.0, "description": "World-space GPU triplanar tiling scale when enable_gpu_triplanar=true (default 1.0)" },
                    "roughness_variation": { "type": "number", "minimum": 0.0, "maximum": 0.5, "description": "Micro-surface roughness variation factor (default 0.0)" },
                    "seed": { "type": "integer", "minimum": 0, "description": "Deterministic procedural variation seed (default 0)" },
                    "resolution": { "type": "integer", "minimum": 16, "maximum": 4096 },
                    "samples": { "type": "integer", "minimum": 4, "maximum": 64 },
                    "dilation_px": { "type": "integer", "minimum": 0, "maximum": 16 },
                    "attach_ao": { "type": "boolean" },
                    "attach_normal": { "type": "boolean", "description": "Attach auto-generated normal/bump map to the mesh (default true when bump_strength > 0)" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (default 65536, max 250000)" }
                }
            }
        }),
        json!({
            "name": "mesh_fill_pattern",
            "description": "Generate and apply a procedural tiled pattern texture ('brick', 'shingles', 'cobblestone', or 'stripes') with auto-generated tangent-space normal/bump map and optional 3D triplanar bake or GPU world-space triplanar mapping onto a Poly mesh in one atomic undoable command.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "pattern": { "type": "string", "enum": ["brick", "shingles", "cobblestone", "stripes"], "description": "Procedural pattern kind" },
                    "primary_palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "secondary_palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "mortar_palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "primary_hex": { "type": "string", "description": "Optional '#RRGGBB' primary tile color alternative to primary_palette_index" },
                    "secondary_hex": { "type": "string", "description": "Optional '#RRGGBB' secondary tile color alternative to secondary_palette_index" },
                    "mortar_hex": { "type": "string", "description": "Optional '#RRGGBB' mortar/seam color alternative to mortar_palette_index" },
                    "repeat_x": { "type": "number", "minimum": 1.0, "maximum": 64.0, "description": "Horizontal tile repeats (default 6.0)" },
                    "repeat_y": { "type": "number", "minimum": 1.0, "maximum": 64.0, "description": "Vertical tile repeats (default 6.0)" },
                    "mortar_width": { "type": "number", "minimum": 0.0, "maximum": 0.45, "description": "Mortar/grout width fraction (default 0.08)" },
                    "color_variation": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Per-tile deterministic color variation (default 0.25)" },
                    "grain_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Surface micro-grain intensity inside tiles (default 0.15)" },
                    "bump_strength": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Auto-generated normal/bump intensity (0 disables, default 1.2)" },
                    "resolution": { "type": "integer", "minimum": 16, "maximum": 4096, "description": "Texture resolution in pixels (default 256)" },
                    "seed": { "type": "integer", "minimum": 0, "description": "Deterministic variation seed (default 0)" },
                    "angle_deg": { "type": "number", "minimum": -360.0, "maximum": 360.0, "description": "Pattern rotation angle in degrees (default 0.0)" },
                    "triplanar": { "type": "boolean", "description": "Bake pattern in 3D mesh-local triplanar space across UV islands (default false)" },
                    "gpu_triplanar": { "type": "boolean", "description": "Enable GPU world-space triplanar mapping on the mesh material so the seamless tile repeats without UV stretching (default false)" },
                    "triplanar_scale": { "type": "number", "minimum": 0.05, "maximum": 64.0, "description": "GPU triplanar tiling scale when gpu_triplanar=true (default 1.0)" },
                    "triplanar_sharpness": { "type": "number", "minimum": 1.0, "maximum": 16.0, "description": "Triplanar axis blend sharpness exponent (default 4.0)" },
                    "dilation_px": { "type": "integer", "minimum": 0, "maximum": 16, "description": "UV island border dilation when triplanar=true (default 4)" },
                    "attach_normal": { "type": "boolean", "description": "Attach auto-generated normal map to mesh (default true when bump_strength > 0)" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (default 65536, max 250000)" }
                },
                "required": ["pattern"]
            }
        }),
        json!({
            "name": "mesh_load_texture",
            "description": "Load a custom .png, .jpg/.jpeg, .tga, .tif/.tiff, or .exr image texture (e.g. from TextureCraft/Blender/Poly Haven) from the allowed export/workspace directory onto a Poly mesh.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "filename": { "type": "string" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "mesh_load_normal_map",
            "description": "Load a tangent-space Normal Map (.png, .jpg, .tga, .tif/.tiff, or .exr) from the allowed export/workspace directory onto a Poly mesh for micro surface detail (skin pores, fabric weave, metal scratches).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "filename": { "type": "string" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "mesh_bake_maps",
            "description": "Deterministically bake CPU surface maps (Ambient Occlusion, Curvature, Thickness, tangent-space Normal, and Phase D2d Single-Bounce GI 'lightmap' texture or per-vertex 'vertex_gi' COLOR_0) up to 4096px in UV space for a Poly mesh. Optionally saves PNGs to the export directory and attaches baked AO/Normal/Lightmap/VertexGI to the mesh.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "maps": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["ao", "curvature", "thickness", "normal", "lightmap", "vertex_gi"] }
                    },
                    "resolution": { "type": "integer", "minimum": 16, "maximum": 4096 },
                    "samples": { "type": "integer", "minimum": 4, "maximum": 64 },
                    "max_distance": { "type": "number", "minimum": 0.001, "maximum": 100.0 },
                    "bias": { "type": "number", "minimum": 0.00001, "maximum": 1.0 },
                    "dilation_px": { "type": "integer", "minimum": 0, "maximum": 16 },
                    "output_prefix": { "type": "string" },
                    "attach_ao": { "type": "boolean" },
                    "attach_normal": { "type": "boolean" },
                    "attach_lightmap": { "type": "boolean", "description": "Attach baked GI lightmap texture to mesh for live viewport preview & .glb export (default true)" },
                    "attach_vertex_gi": { "type": "boolean", "description": "Write baked per-vertex GI into mesh COLOR_0 vertex colors (default true)" },
                    "direct_intensity": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Direct sun + point/spot light multiplier for GI bake (default 1.0)" },
                    "bounce_intensity": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Single-bounce indirect diffuse & emissive color bleed multiplier for GI bake (default 1.0)" },
                    "sky_intensity": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Sky hemisphere visibility multiplier for GI bake (default 1.0)" },
                    "include_scene_occluders": { "type": "boolean", "description": "Include all visible scene meshes and voxel volumes as GI shadow casters and bounce reflectors (default true)" },
                    "lightmap_intensity": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Optional material lightmap preview intensity override applied when attaching lightmap" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (default 65536, max 250000)" }
                }
            }
        }),
        json!({
            "name": "mesh_layer_add",
            "description": "Add a non-destructive RGBA paint layer to a Poly mesh and make it active (promotes any existing mesh texture to a 'Base' layer automatically).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 }
                }
            }
        }),
        json!({
            "name": "mesh_layer_set",
            "description": "Update a non-destructive paint layer's visibility, opacity, name, or active target state and recomposite the mesh texture.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "layer_id": { "type": "integer", "minimum": 1 },
                    "name": { "type": "string" },
                    "visible": { "type": "boolean" },
                    "opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "active": { "type": "boolean" }
                },
                "required": ["layer_id"]
            }
        }),
        json!({
            "name": "mesh_layer_delete",
            "description": "Delete a non-destructive paint layer from a Poly mesh and recomposite the remaining layers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "layer_id": { "type": "integer", "minimum": 1 }
                },
                "required": ["layer_id"]
            }
        }),
        json!({
            "name": "mesh_layer_list",
            "description": "List all non-destructive paint layers on a Poly mesh with their id, name, visibility, opacity, and active state.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "mesh_paint_spot",
            "description": "Paint a circular spot onto a Poly mesh's RGBA texture at a 3D surface point+normal (in 'local' mesh space by default, or 'world' scene space via space='world') or direct UV, with optional soft radial falloff ('falloff', 'hardness', 'opacity'), X mirror symmetry, seam-crossing 3D brush ('across_seams'/'radius_world'), and camera-ray visibility culling ('camera_pos'). Persists auto-UVs on UV-less meshes and returns painted_pixels, covered_texels, hit, hit_face_id, active_layer_id, space, and zero-hit warnings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "space": { "type": "string", "enum": ["local", "world"], "description": "Coordinate space of 'point' and 'normal': 'local' (default, mesh-local coordinates) or 'world' (scene world coordinates transformed via node world matrix)" },
                    "point": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "uv": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                    "radius_px": { "type": "number", "minimum": 1.0, "maximum": 96.0 },
                    "radius_world": { "type": "number", "minimum": 0.0001, "maximum": 100.0 },
                    "across_seams": { "type": "boolean" },
                    "camera_pos": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "mirror_x": { "type": "boolean" },
                    "falloff": { "type": "string", "enum": ["constant", "smooth", "linear", "sharp"], "description": "Radial edge falloff curve: 'constant' (hard disc default), 'smooth' (airbrush), 'linear', or 'sharp'" },
                    "hardness": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Inner full-strength core ratio (0.0..=1.0; defaults to 1.0 for 'constant', 0.0 for soft falloff; setting <1.0 auto-enables smooth falloff)" },
                    "opacity": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Brush opacity multiplier (0.0..=1.0, default 1.0)" }
                },
                "required": ["palette_index"]
            }
        }),
        json!({
            "name": "mesh_paint_line",
            "description": "Paint a crisp line segment (seams, stitching, eyebrows, stripes) onto a Poly mesh's RGBA texture between uv_start and uv_end.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "uv_start": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                    "uv_end": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                    "width_px": { "type": "number", "minimum": 1.0, "maximum": 96.0 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 }
                },
                "required": ["uv_start", "uv_end", "palette_index"]
            }
        }),
        json!({
            "name": "mesh_paint_rect",
            "description": "Paint a solid axis-aligned UV rectangle (pockets, panels, camo blocks, visor frames) onto a Poly mesh's RGBA texture.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "uv_min": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                    "uv_max": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 }
                },
                "required": ["uv_min", "uv_max", "palette_index"]
            }
        }),
        json!({
            "name": "mesh_project_uvs",
            "description": "Automatically project per-corner UVs onto every face of a Poly mesh using 'box', 'planar_x', 'planar_y', 'planar_z', 'cylindrical', or 'spherical' projection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "mode": { "type": "string", "enum": ["box", "planar_x", "planar_y", "planar_z", "cylindrical", "spherical"] }
                },
                "required": ["mode"]
            }
        }),
        json!({
            "name": "mesh_subdivide_face",
            "description": "Locally subdivide one or more Poly faces into N quads around centroid and edge midpoints. Target via explicit 'face_id' OR spatial filter ('normal_dir', 'facing', 'y_range').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "face_id": { "type": "integer", "minimum": 0 },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Spatial filter: select faces whose outward normal aligns within 45° of [nx, ny, nz]" },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"], "description": "Spatial filter: cardinal normal direction" },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": "Spatial filter: inclusive local Y centroid range [y_min, y_max]" }
                }
            }
        }),
        json!({
            "name": "mesh_inspect",
            "description": "Inspect a Poly mesh's bounding box, shading/auto-smooth state, modifier count, attached texture/material/NPR/paint-layer metadata, UV status, and faces (optionally filtered by normal_dir, facing, or y_range).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"] },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                }
            }
        }),
        json!({
            "name": "mesh_extrude_face",
            "description": "Extrude one or more Poly faces outward (distance > 0) or inward (distance < 0) along face normal, with optional live X-symmetry ('mirror_x': true). Target via explicit 'face_id' OR spatial filter ('normal_dir', 'facing', 'y_range').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "face_id": { "type": "integer", "minimum": 0 },
                    "distance": { "type": "number" },
                    "mirror_x": { "type": "boolean", "description": "Live X-symmetry: simultaneously extrude each target face's X-mirrored counterpart across x=0 with shared center seams (default false)" },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"] },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                },
                "required": ["distance"]
            }
        }),
        json!({
            "name": "mesh_inset_face",
            "description": "Inset one or more Poly faces toward centroid by factor (0.05..0.9), with optional live X-symmetry ('mirror_x': true). Target via explicit 'face_id' OR spatial filter ('normal_dir', 'facing', 'y_range').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "face_id": { "type": "integer", "minimum": 0 },
                    "factor": { "type": "number", "minimum": 0.05, "maximum": 0.9 },
                    "mirror_x": { "type": "boolean", "description": "Live X-symmetry: simultaneously inset each target face's X-mirrored counterpart across x=0 (default false)" },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"] },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                },
                "required": ["factor"]
            }
        }),
        json!({
            "name": "mesh_list_vertices",
            "description": "List Poly vertex indices and positions (paginated; optionally filtered by normal_dir, facing, or y_range).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "offset": { "type": "integer", "minimum": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 512 },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"] },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                },
                "required": []
            }
        }),
        json!({
            "name": "mesh_translate_face",
            "description": "Translate all unique vertices of one or more Poly faces by a 3D delta [dx, dy, dz]. Target via explicit 'face_id' OR spatial filter ('normal_dir', 'facing', 'y_range').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "face_id": { "type": "integer", "minimum": 0 },
                    "delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"] },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                },
                "required": ["delta"]
            }
        }),
        json!({
            "name": "mesh_move_vertices",
            "description": "Move Poly vertices by a 3D delta [dx, dy, dz] with optional live X-symmetry ('mirror_x': true), spatial filter ('normal_dir', 'facing', 'y_range'), and proportional editing ('falloff_radius', 'falloff_type': smooth/linear/sharp) (Phase D1d/D2a).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "vertex_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1 },
                    "delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "mirror_x": { "type": "boolean", "description": "Live X-symmetry: move each vertex's X-mirrored counterpart by [-dx, dy, dz] and keep x=0 seam vertices centered (default false)" },
                    "falloff_radius": { "type": "number", "minimum": 0.0001, "description": "Optional proportional editing influence radius in local meters" },
                    "falloff_type": { "type": "string", "enum": ["smooth", "linear", "sharp"], "description": "Proportional editing distance curve (default 'smooth')" },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"] },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                },
                "required": ["delta"]
            }
        }),
        json!({
            "name": "mesh_set_vertex",
            "description": "Set one Poly vertex to an absolute 3D position [x, y, z] (precise 1:1 corner placement).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "vertex_id": { "type": "integer", "minimum": 0 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["vertex_id", "position"]
            }
        }),
        json!({
            "name": "mesh_set_vertices",
            "description": "Batch-update multiple Poly vertex positions in a single atomic undoable command.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "updates": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "vertex_id": { "type": "integer", "minimum": 0 },
                                "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                            },
                            "required": ["vertex_id", "position"]
                        }
                    }
                },
                "required": ["updates"]
            }
        }),
        json!({
            "name": "mesh_set_face_material",
            "description": "Assign a palette_index color to faces on a Poly mesh via explicit 'face_ids' OR spatial filter ('normal_dir', 'facing', 'y_range').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "face_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Target face normal vector [nx, ny, nz] in mesh-local space" },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"], "description": "Cardinal face normal direction in mesh-local space" },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": "Inclusive [y_min, y_max] face-centroid filter in mesh-local space (NOT world space)" }
                },
                "required": ["palette_index"]
            }
        }),
        json!({
            "name": "mesh_join",
            "description": "Merge source Poly meshes into target, baking world transforms into target local space, preserving per-face materials/UVs, and deleting source nodes. Provide 'target_node_id' or 'target_node_name', and 'source_node_ids' or 'source_node_name' (optionally filtered by 'exclude_pattern'). Returns matched source node IDs, names, and count.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target_node_id": { "type": "integer", "minimum": 1 },
                    "target_node_name": { "type": "string", "description": "Exact name or unique glob pattern of the target mesh node" },
                    "source_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "minItems": 1 },
                    "source_node_name": { "type": "string", "description": "Exact name or glob pattern (e.g. 'Wall_*') of source Poly mesh nodes to merge into target" },
                    "exclude_pattern": { "type": "string", "description": "Optional exact name or glob pattern (* / ?) excluded from matched source nodes" }
                }
            }
        }),
        json!({
            "name": "mesh_mirror",
            "description": "Mirror a Poly mesh across axis ('x', 'y', or 'z'), preserving outward normals. When merge_original=true (default), welds symmetry-plane seam vertices within merge_threshold and removes duplicate coplanar internal faces on the symmetry plane.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "axis": { "type": "string", "enum": ["x", "y", "z"] },
                    "merge_original": { "type": "boolean" },
                    "merge_threshold": { "type": "number", "minimum": 0.0, "description": "Symmetry-plane vertex weld epsilon in meters (default 0.0001)" },
                    "weld_seam": { "type": "boolean", "description": "Weld coincident vertices lying on the symmetry plane when merge_original=true (default true)" },
                    "remove_internal_faces": { "type": "boolean", "description": "Cull duplicate coplanar interior faces lying strictly on the symmetry plane when merge_original=true (default true)" }
                }
            }
        }),
        json!({
            "name": "mesh_taper",
            "description": "Linearly taper a Poly mesh along axis ('x', 'y', or 'z') from start_scale (min) to end_scale (max) — ideal for forearms, calves, thighs, and V-tapered torsos.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "axis": { "type": "string", "enum": ["x", "y", "z"] },
                    "start_scale": { "type": "number", "minimum": 0.05 },
                    "end_scale": { "type": "number", "minimum": 0.05 }
                },
                "required": ["start_scale", "end_scale"]
            }
        }),
        json!({
            "name": "mesh_bend",
            "description": "Smoothly bend a Poly mesh in mesh-local space along bend_axis ('x'|'y'|'z') around its bounding-box center, curving toward curve_axis ('x'|'y'|'z') by angle_deg. Sign convention: positive angle_deg (> 0) curves mesh endpoints toward +curve_axis; negative angle_deg (< 0) curves endpoints toward -curve_axis.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "bend_axis": { "type": "string", "enum": ["x", "y", "z"], "description": "Local longitudinal axis along which the mesh spans" },
                    "curve_axis": { "type": "string", "enum": ["x", "y", "z"], "description": "Local perpendicular axis toward which positive angle_deg bends endpoints (must differ from bend_axis)" },
                    "angle_deg": { "type": "number", "description": "Total bend angle in degrees: > 0 curves endpoints toward +curve_axis, < 0 curves endpoints toward -curve_axis" }
                },
                "required": ["bend_axis", "curve_axis", "angle_deg"]
            }
        }),
        json!({
            "name": "mesh_set_origin",
            "description": "Move a Poly mesh's local pivot/origin to 'center', 'bottom', or an explicit local point [x,y,z] while keeping its world position unchanged.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "mode": { "type": "string", "enum": ["center", "bottom"] },
                    "origin": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                }
            }
        }),
        json!({
            "name": "mesh_apply_transform",
            "description": "Bake a Poly node's position, rotation, and scale directly into its mesh vertices and reset the node transform to identity (use before mesh_mirror or mesh_bend for exact 1:1 world-space symmetry).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "mesh_weld_vertices",
            "description": "Merge coincident vertices within tolerance (default 0.001) and remap faces to remove center-seam shading creases after mesh_mirror or mesh_join.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "tolerance": { "type": "number", "minimum": 0.00001, "maximum": 0.5 }
                }
            }
        }),
        json!({
            "name": "mesh_flip_normals",
            "description": "Reverse face winding (flip outward normals) on all faces, explicit face_ids, or faces matched by spatial filter ('normal_dir', 'facing', 'y_range').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "face_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1 },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"] },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }
                }
            }
        }),
        json!({
            "name": "mesh_recalculate_normals",
            "description": "Flood-fill connected components to enforce consistent half-edge winding across shared edges, then orient closed shells outward by signed volume (or inward if inside=true) and open shells by radial centroid test.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "inside": { "type": "boolean", "description": "When true, orient normals inward instead of outward (default false)." }
                }
            }
        }),
        json!({
            "name": "mesh_set_face_uvs",
            "description": "Set manual per-corner UVs on a Poly face (manual UV unwrap; one [u, v] pair per face corner, finite coordinates in -64..=64 supporting tiled/repeat-wrap UVs, overrides auto box-atlas UV on export).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "face_id": { "type": "integer", "minimum": 0 },
                    "uvs": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }, "minItems": 3 }
                },
                "required": ["face_id", "uvs"]
            }
        }),
        json!({
            "name": "mesh_set_vertex_weights",
            "description": "Paint manual skin weights onto Poly vertices (weight paint for smooth skinning). joints is 4 bone indices, weights is 4 influences (normalized to sum 1, negatives rejected). Export prefers these over auto weights; bevel/subdivide/decimate clear them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "vertex_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1 },
                    "joints": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 4, "maxItems": 4 },
                    "weights": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 }
                },
                "required": ["vertex_ids", "joints", "weights"]
            }
        }),
        json!({
            "name": "mesh_morph_delta",
            "description": "Add (accumulate) a position delta [dx, dy, dz] onto a named morph target (blend shape), creating the target if missing. Select vertices either by explicit 'vertex_ids' OR by local-space bounding box ('bounds_min' + 'bounds_max'). Exports as glTF morph targets; bevel/subdivide/decimate clear them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "vertex_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1 },
                    "bounds_min": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local-space AABB min [x, y, z] for spatial vertex selection (alternative to vertex_ids)" },
                    "bounds_max": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local-space AABB max [x, y, z] for spatial vertex selection (alternative to vertex_ids)" },
                    "delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["name", "delta"]
            }
        }),
        json!({
            "name": "mesh_morph_clear",
            "description": "Clear morph targets on a Poly mesh (all when name is omitted, otherwise only the named target).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "name": { "type": "string" }
                },
                "required": []
            }
        }),
        json!({
            "name": "mesh_clear_vertex_weights",
            "description": "Clear manual skin-weight overrides on a Poly mesh (all when vertex_ids is omitted, otherwise only the listed vertices; falls back to auto weights).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "vertex_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1 }
                },
                "required": []
            }
        }),
        json!({
            "name": "mesh_bevel",
            "description": "Chamfer/bevel all shared edges and corners of a Poly mesh by amount (0.05..0.45, default 0.18) while keeping main surfaces flat (ideal for backpacks, pouches, weapons, hard-surface props).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "amount": { "type": "number", "minimum": 0.05, "maximum": 0.45 }
                }
            }
        }),
        json!({
            "name": "mesh_smooth_subdivide",
            "description": "Apply Catmull-Clark smooth subdivision to round sharp edges on a Poly mesh (1-3 iterations; requires type_file low-mid-poly | mid-poly | mid-high-poly), protected by the Polycount Guard (structured warnings and safe triangle cap).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "iterations": { "type": "integer", "minimum": 1, "maximum": 3 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (default 65536, max 250000; further bounded by active group type_file)" }
                }
            }
        }),
        json!({
            "name": "mesh_decimate",
            "description": "Simplify/decimate a Poly mesh for LOD reduction by target vertex ratio (0.1..0.9, default 0.5).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "ratio": { "type": "number", "minimum": 0.1, "maximum": 0.9 }
                }
            }
        }),
        json!({
            "name": "mesh_convert_poly_tier",
            "description": "Migrate a Poly mesh (or its owning group) to another polygonal tier ('low-poly' | 'low-mid-poly' | 'mid-poly' | 'mid-high-poly') with strict triangle budget validation, optional manifold-safe decimation ('auto_decimate' / 'decimate_ratio'), optional tier shading update, and optional .tesselstudio destination group ('target_group_path') in 1 atomic undoable transaction (DT3, #21).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "target_type_file": {
                        "type": "string",
                        "enum": ["low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"],
                        "description": "Destination polygonal tier (rejects pixel, voxel, and high-poly)"
                    },
                    "target_group_path": {
                        "type": "string",
                        "description": "Optional .tesselstudio destination Child Group ('group-scenes/<main>/<child>') or Main Group ('group-scenes/<main>') to move the mesh into (omit to update the owning group's type_file in place)"
                    },
                    "auto_decimate": {
                        "type": "boolean",
                        "description": "Automatically apply manifold-preserving decimation when the mesh exceeds the target tier's triangle ceiling (default false)"
                    },
                    "decimate_ratio": {
                        "type": "number",
                        "minimum": 0.05,
                        "maximum": 0.99,
                        "description": "Optional explicit decimation target ratio (0.05..=0.99) applied before validating the destination tier budget"
                    },
                    "update_shading": {
                        "type": "boolean",
                        "description": "Apply the destination tier's default smooth_shading and auto_smooth_angle_deg profile (default false)"
                    }
                },
                "required": ["target_type_file"]
            }
        }),
        json!({
            "name": "mesh_set_shading",
            "description": "Configure smooth/flat shading and optional angle-based Auto-Smooth normal splitting ('auto_smooth_angle_deg', e.g. 35..45 degrees) on a Poly mesh (Phase D1c).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "smooth": { "type": "boolean", "description": "Enable smooth vertex-normal shading (defaults to true when auto_smooth_angle_deg is supplied)" },
                    "auto_smooth_angle_deg": { "type": ["number", "null"], "minimum": 0.0, "maximum": 180.0, "description": "Optional dihedral angle threshold in degrees (e.g. 35..45); edges sharper than this split normals to stay crisp. Pass null to clear." }
                }
            }
        }),
        json!({
            "name": "mesh_set_material",
            "description": "Set PBR & optical material properties (optional built-in preset, metallic 0..1, roughness 0.05..1, emissive [r,g,b] 0..1, emissive_intensity 0..20, transmission 0..1, ior 1..2.5, double_sided, cast_shadow, receive_shadow, wrap/SSS, Fresnel/dissolve, and world-space triplanar mapping) on a Poly mesh.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "preset": { "type": "string", "enum": ["stone_weathered", "terracotta", "dark_iron", "organic_matte", "water"], "description": "Optional built-in PBR material preset applied before explicit field overrides" },
                    "metallic": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "roughness": { "type": "number", "minimum": 0.05, "maximum": 1.0 },
                    "emissive": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "emissive_intensity": { "type": "number", "minimum": 0.0, "maximum": 20.0, "description": "HDR emissive strength multiplier (0.0..=20.0, default 1.0; exports KHR_materials_emissive_strength)" },
                    "transmission": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Glass/dielectric transmission factor (0.0..=1.0, default 0.0; exports KHR_materials_transmission)" },
                    "ior": { "type": "number", "minimum": 1.0, "maximum": 2.5, "description": "Index of Refraction (1.0..=2.5, default 1.5; exports KHR_materials_ior)" },
                    "thin_walled": { "type": "boolean", "description": "Render transmissive glass as a thin flat architectural pane with zero lens refraction warping and unlimited multi-layer glass-behind-glass compositing (default false)" },
                    "double_sided": { "type": "boolean", "description": "Disable back-face culling on export (glTF doubleSided: true; ideal for thin grass blades, foliage, cloth)" },
                    "cast_shadow": { "type": "boolean", "description": "Whether this mesh casts shadows into the directional shadow map (default true)" },
                    "receive_shadow": { "type": "boolean", "description": "Whether this mesh receives shadows from the directional shadow map (default true)" },
                    "alpha_mode": { "type": "string", "enum": ["opaque", "mask", "blend"], "description": "glTF 2.0 alphaMode (default opaque)" },
                    "alpha_cutoff": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Alpha cutoff threshold when alpha_mode is 'mask' (default 0.5)" },
                    "unlit": { "type": "boolean", "description": "Export with glTF KHR_materials_unlit extension for stylized/NPR shading (default false)" },
                    "wrap_sss_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Wrap lighting / cheap subsurface scattering strength (0.0..=1.0)" },
                    "sss_tint": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 3, "description": "Warm subsurface tint RGB [r,g,b] in 0.0..=1.0" },
                    "fresnel_fade_power": { "type": "number", "minimum": 0.0, "maximum": 8.0, "description": "Fresnel soft-edge alpha falloff power (0.0 = disabled, 0.0..=8.0)" },
                    "dissolve_noise_scale": { "type": "number", "minimum": 0.5, "maximum": 64.0, "description": "3D procedural dissolve noise scale (0.5..=64.0, default 6.0)" },
                    "dissolve_threshold": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Procedural noise dissolve clip threshold (0.0..=1.0)" },
                    "triplanar_mapping": { "type": "boolean", "description": "Enable GPU world-space triplanar texture & normal projection on custom-textured meshes (default false)" },
                    "triplanar_scale": { "type": "number", "minimum": 0.05, "maximum": 64.0, "description": "World-space triplanar tiling frequency in cycles/meter (0.05..=64.0, default 1.0)" },
                    "triplanar_sharpness": { "type": "number", "minimum": 1.0, "maximum": 16.0, "description": "Triplanar axis blend sharpness exponent (1.0..=16.0, default 4.0)" },
                    "billboard_mode": { "type": "string", "enum": ["none", "cylindrical", "spherical"], "description": "GPU camera-facing billboard orientation mode: 'none' (default), 'cylindrical' (upright Y-axis), or 'spherical' (full 3D)" },
                    "lightmap_intensity": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Preview intensity multiplier for an attached GI lightmap texture (0.0..=4.0, default 1.0)" },
                    "clear_lightmap": { "type": "boolean", "description": "Remove any attached GI lightmap texture from this mesh (default false)" }
                }
            }
        }),
        json!({
            "name": "mesh_set_vertex_colors",
            "description": "Set or clear per-vertex RGBA attributes (glTF COLOR_0: R=outline weight, G=shadow bias, B=ink density, A=cavity) on a Poly mesh.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "clear": { "type": "boolean", "description": "Clear all COLOR_0 vertex colors on the mesh" },
                    "fill": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 4, "maxItems": 4 },
                    "updates": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "vertex_id": { "type": "integer", "minimum": 0 },
                                "rgba": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 }
                            },
                            "required": ["vertex_id", "rgba"]
                        }
                    }
                }
            }
        }),
        json!({
            "name": "mesh_paint_gradient",
            "description": "Paint a directional or vertical vertex-color (COLOR_0) gradient across a Poly mesh with Replace, Multiply, or Mix blending (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "node_name": { "type": "string" },
                    "axis": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Projection axis in mesh-local space (default [0, 1, 0] for vertical Y)" },
                    "start_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 4, "description": "Bottom/start RGB or RGBA color (0..=1)" },
                    "end_color": { "type": "array", "items": { "type": "number", "minimum": 0.0, "maximum": 1.0 }, "minItems": 3, "maxItems": 4, "description": "Top/end RGB or RGBA color (0..=1)" },
                    "min_t": { "type": "number", "description": "Optional explicit minimum projection along axis" },
                    "max_t": { "type": "number", "description": "Optional explicit maximum projection along axis" },
                    "power": { "type": "number", "minimum": 0.05, "maximum": 16.0, "description": "Gradient falloff exponent (default 1.0)" },
                    "blend_mode": { "type": "string", "enum": ["replace", "multiply", "mix"], "description": "Vertex color blending mode (default replace)" },
                    "blend_factor": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Mix weight when blend_mode='mix' (default 1.0)" }
                },
                "required": ["start_color", "end_color"]
            }
        }),
        json!({
            "name": "mesh_set_crease_edges",
            "description": "Tag explicit interior ink-crease edges [[v0, v1], ...] on a Poly mesh for NPR / stylized line-art authoring.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "edges": {
                        "type": "array",
                        "items": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 2, "maxItems": 2 }
                    }
                },
                "required": ["edges"]
            }
        }),
        json!({
            "name": "mesh_set_proxy_normals",
            "description": "Set or clear per-vertex transferred/proxy normals on a Poly mesh (for clean NPR/anime face shading and smooth outline normals).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "clear": { "type": "boolean", "description": "Clear existing proxy normals before applying 'normals'" },
                    "normals": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "vertex_id": { "type": "integer", "minimum": 0 },
                                "normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                            },
                            "required": ["vertex_id", "normal"]
                        }
                    }
                }
            }
        }),
        json!({
            "name": "mesh_validate_topology",
            "description": "Validate Poly mesh silhouette hygiene (sliver triangles, degenerate normals, non-manifold edges) and UV texel-density uniformity.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" }
                }
            }
        }),
        json!({
            "name": "mesh_clear_texture",
            "description": "Clear a Poly mesh's color texture, normal map, ao map, lightmap, roughness map, both (color+normal), or all (color+normal+ao+lightmap+roughness) (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer" },
                    "target": { "type": "string", "enum": ["color", "normal", "ao", "lightmap", "roughness", "both", "all"] }
                }
            }
        }),
        json!({
            "name": "mesh_morph_set_deltas",
            "description": "Author sparse per-vertex position_deltas and normal_deltas on a named MorphTarget (exported 1:1 to glTF targets[].POSITION & targets[].NORMAL).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "name": { "type": "string" },
                    "position_deltas": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "vertex": { "type": "integer", "minimum": 0 },
                                "delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                            },
                            "required": ["vertex", "delta"]
                        }
                    },
                    "normal_deltas": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "vertex": { "type": "integer", "minimum": 0 },
                                "delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                            },
                            "required": ["vertex", "delta"]
                        }
                    },
                    "replace": { "type": "boolean" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "mesh_morph_set_weight",
            "description": "Set the default rest weight (0.0..=1.0) and live viewport weight for a named MorphTarget (exported to glTF mesh.weights[]).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "name": { "type": "string" },
                    "weight": { "type": "number", "minimum": 0.0, "maximum": 1.0 }
                },
                "required": ["name", "weight"]
            }
        }),
        json!({
            "name": "mesh_proxy_cage_deform",
            "description": "Apply deterministic kinematic 3D FFD Proxy Cage deformation to a Poly mesh with optional floor_y clamp; optionally bake as a MorphTarget instead of mutating rest vertices.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "divisions": { "type": "array", "items": { "type": "integer", "minimum": 2, "maximum": 6 }, "minItems": 3, "maxItems": 3 },
                    "control_deltas": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "index": { "type": "integer", "minimum": 0 },
                                "delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                            },
                            "required": ["index", "delta"]
                        }
                    },
                    "floor_y": { "type": "number" },
                    "bake_as_morph": { "type": "string" }
                },
                "required": ["control_deltas"]
            }
        }),
        json!({
            "name": "mesh_bake_vat",
            "description": "Bake deterministic per-frame Vertex Animation Texture (position + normal RGBA8 PNGs and JSON metadata) for a Poly mesh across an animation clip into exports/.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "stem": { "type": "string", "description": "Output filename stem inside exports/ (e.g. 'cape_vat')" },
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "fps": { "type": "number", "minimum": 1.0, "maximum": 60.0 },
                    "max_frames": { "type": "integer", "minimum": 2, "maximum": 512 }
                },
                "required": ["stem"]
            }
        }),
        json!({
            "name": "mesh_create_ribbon",
            "description": "Generate a deterministic procedural ribbon/trail strip mesh following a bone/node animation trajectory or explicit_points, with optional STEP visibility track for glTF export.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "source_bone": { "type": "integer", "minimum": 0 },
                    "source_node": { "type": "integer", "minimum": 1 },
                    "explicit_points": {
                        "type": "array",
                        "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                    },
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "start_time": { "type": "number", "minimum": 0.0 },
                    "end_time": { "type": "number", "minimum": 0.01 },
                    "samples": { "type": "integer", "minimum": 2, "maximum": 128 },
                    "width_start": { "type": "number", "minimum": 0.0 },
                    "width_end": { "type": "number", "minimum": 0.0 },
                    "material": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "bake_visibility_track": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "mesh_cleanup",
            "description": "Run one-command mesh cleanup (weld near-duplicate vertices and remove degenerate faces, v5.8).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "weld_epsilon": { "type": "number", "minimum": 0.00001, "maximum": 1.0 }
                }
            }
        }),
        json!({
            "name": "mesh_add_modifier",
            "description": "Append a non-destructive modifier (mirror, bevel, solidify, decimate) to a PolyMesh modifier stack (v5.9).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "kind": { "type": "string", "enum": ["mirror", "bevel", "solidify", "decimate"] },
                    "axis": { "type": "integer", "minimum": 0, "maximum": 2 },
                    "width": { "type": "number", "minimum": 0.001, "maximum": 0.5 },
                    "thickness": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                    "ratio": { "type": "number", "minimum": 0.05, "maximum": 0.99 }
                },
                "required": ["kind"]
            }
        }),
        json!({
            "name": "mesh_preflight",
            "description": "Run unified pre-export QA gate (polycount budget, degenerate/non-manifold topology, missing UVs, texture resolution, duplicate node names) plus Scene Budget & Performance Report (total/lowpoly/voxel triangles, unique draw calls, unique materials/textures, estimated texture memory bytes, and top_heavy_nodes) returning pass/warn/fail (v5.9, Phase D3b).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional triangle budget ceiling (defaults to active tier cap: 10000/30000/100000/250000; max 250000)" },
                    "top_n": { "type": "integer", "minimum": 1, "maximum": 50, "description": "Maximum number of top_heavy_nodes to return in the budget report (default 10)" }
                }
            }
        }),
        json!({
            "name": "mesh_set_npr_slot",
            "description": "Attach or clear an NPR texture slot (matcap, face_sdf, hatching_ramp) on a PolyMesh and optionally tune matcap_strength, hatching_scale, or face_sdf_light_override (Phase L2).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "slot": { "type": "string", "enum": ["matcap", "face_sdf", "hatching_ramp"] },
                    "filename": { "type": "string", "description": "Image filename inside exports/ (.png/.jpg/.tga/.tiff/.exr)" },
                    "clear": { "type": "boolean" },
                    "matcap_strength": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "hatching_scale": { "type": "number", "minimum": 0.1, "maximum": 64.0 },
                    "face_sdf_light_override": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 3,
                        "maxItems": 3
                    }
                },
                "required": ["slot"]
            }
        }),
        json!({
            "name": "mesh_set_uv_seams",
            "description": "Mark or replace manual UV seam edges ([v0, v1]) on a PolyMesh and optionally unwrap UV islands along those seams (Phase M1).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "edges": {
                        "type": "array",
                        "items": {
                            "type": "array",
                            "items": { "type": "integer", "minimum": 0 },
                            "minItems": 2,
                            "maxItems": 2
                        }
                    },
                    "replace": { "type": "boolean" },
                    "unwrap": { "type": "boolean" }
                },
                "required": ["edges"]
            }
        }),
        json!({
            "name": "mesh_normalize_texel_density",
            "description": "Equalize UV island scales across a PolyMesh for uniform texel density and repack cleanly into [0, 1] (Phase M1).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "texture_size": { "type": "integer", "minimum": 16, "maximum": 4096 },
                    "target_px_per_unit": { "type": "number", "minimum": 0.1 },
                    "padding_uv": { "type": "number", "minimum": 0.0, "maximum": 0.05 }
                }
            }
        }),
        json!({
            "name": "mesh_sculpt_stroke",
            "description": "Apply a deterministic organic sculpting brush stroke (smooth, inflate, grab, crease, flatten, pinch, draw_sharp) with falloff curve (smooth, linear, sharp, constant), radius, strength, and optional mirror_x symmetry (Phase M2/S4/D2b).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "brush": { "type": "string", "enum": ["smooth", "inflate", "grab", "crease", "flatten", "pinch", "draw_sharp"] },
                    "falloff": { "type": "string", "enum": ["smooth", "linear", "sharp", "constant"] },
                    "center": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "drag_delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "radius": { "type": "number", "minimum": 0.001, "maximum": 50.0 },
                    "strength": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                    "mirror_x": { "type": "boolean" }
                },
                "required": ["brush", "center", "radius"]
            }
        }),
        json!({
            "name": "mesh_array_linear",
            "description": "Repeat a Poly mesh along a linear step (count, offset, optional rotation_step_deg and scale_step) using GPU 'instances' (default), separate shared-mesh 'nodes', or 'merge' baked geometry (Phase D1b).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "count": { "type": "integer", "minimum": 2, "maximum": 256, "description": "Total elements including the source element (2..=256)" },
                    "offset": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Step translation [dx, dy, dz] between consecutive elements" },
                    "rotation_step_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional incremental Euler rotation [rx, ry, rz] in degrees per step" },
                    "scale_step": { "type": "array", "items": { "type": "number", "minimum": 0.01 }, "minItems": 3, "maxItems": 3, "description": "Optional multiplicative scale step [sx, sy, sz] per copy (default [1, 1, 1])" },
                    "mode": { "type": "string", "enum": ["instances", "nodes", "merge"], "description": "Output mode: 'instances' (default, 1 GPU draw call), 'nodes' (duplicated scene nodes), or 'merge' (baked single mesh)" }
                },
                "required": ["count", "offset"]
            }
        }),
        json!({
            "name": "mesh_array_radial",
            "description": "Repeat a Poly mesh around a circle or arc (count, radius, center, start_angle_deg, angle_deg, axis, align_to_arc) using GPU 'instances' (default), separate 'nodes', or 'merge' baked geometry (Phase D1b).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "count": { "type": "integer", "minimum": 2, "maximum": 256, "description": "Total elements around the circle/arc (2..=256)" },
                    "radius": { "type": "number", "minimum": 0.0, "description": "Radius from center in meters" },
                    "center": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Center of the ring/arc [x, y, z] (default [0, 0, 0])" },
                    "start_angle_deg": { "type": "number", "description": "Starting angle in degrees (default 0.0)" },
                    "angle_deg": { "type": "number", "description": "Total angular sweep in degrees (default 360.0)" },
                    "axis": { "type": "string", "enum": ["x", "y", "z"], "description": "Rotation axis (default 'y')" },
                    "align_to_arc": { "type": "boolean", "description": "Rotate each copy to follow the arc orientation (default true)" },
                    "include_end": { "type": "boolean", "description": "Include endpoint at start+angle_deg even on a 360° sweep (default false)" },
                    "mode": { "type": "string", "enum": ["instances", "nodes", "merge"], "description": "Output mode: 'instances' (default, 1 GPU draw call), 'nodes' (duplicated scene nodes), or 'merge' (baked single mesh)" }
                },
                "required": ["count", "radius"]
            }
        }),
        json!({
            "name": "mesh_loop_cut",
            "description": "Insert one or more parallel loop cuts across a quad edge ring on a Poly mesh, preserving outward winding, materials, and UVs. Select the ring by 'edge' [v0, v1], 'face_id' + 'edge_index', or 'axis' ('x'|'y'|'z') with optional 'position' (Phase D1c).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "edge": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 2, "maxItems": 2, "description": "Explicit quad edge [v0, v1] seeding the loop cut ring" },
                    "face_id": { "type": "integer", "minimum": 0, "description": "Quad face index (paired with edge_index)" },
                    "edge_index": { "type": "integer", "minimum": 0, "maximum": 3, "description": "Edge slot 0..=3 within face_id (default 0)" },
                    "axis": { "type": "string", "enum": ["x", "y", "z"], "description": "Automatically pick the quad ring whose cut edges align with this axis" },
                    "position": { "type": "number", "description": "Optional coordinate along 'axis' to disambiguate among multiple parallel rings" },
                    "cuts": { "type": "integer", "minimum": 1, "maximum": 16, "description": "Number of parallel loop cuts (default 1)" },
                    "factor": { "type": "number", "minimum": 0.05, "maximum": 0.95, "description": "Slide factor along the cut edges (0.5 = centered)" }
                }
            }
        }),
        json!({
            "name": "mesh_displace_noise",
            "description": "Displace Poly mesh vertices using deterministic 3D Perlin or Simplex fBm noise for rocks, steam/clouds, and organic contours, with optional vertex/spatial filtering (Phase D1c).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "strength": { "type": "number", "minimum": -10.0, "maximum": 10.0, "description": "Displacement amplitude in local meters (default 0.15)" },
                    "scale": { "type": "number", "minimum": 0.01, "maximum": 100.0, "description": "Spatial noise frequency (default 2.0)" },
                    "octaves": { "type": "integer", "minimum": 1, "maximum": 6, "description": "fBm octave count (default 3)" },
                    "persistence": { "type": "number", "minimum": 0.1, "maximum": 1.0, "description": "Octave amplitude decay (default 0.5)" },
                    "lacunarity": { "type": "number", "minimum": 1.1, "maximum": 4.0, "description": "Octave frequency multiplier (default 2.0)" },
                    "seed": { "type": "integer", "minimum": 0, "description": "Deterministic noise seed (default 0)" },
                    "noise_type": { "type": "string", "enum": ["perlin", "simplex"], "description": "3D noise algorithm (default 'perlin')" },
                    "direction": { "type": "string", "enum": ["normal", "xyz", "x", "y", "z"], "description": "Displacement direction (default 'normal')" },
                    "vertex_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 1 },
                    "normal_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Target vertex/face normal vector [nx, ny, nz] in mesh-local space" },
                    "facing": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z", "top", "bottom", "front", "back", "left", "right"], "description": "Cardinal normal direction in mesh-local space" },
                    "y_range": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2, "description": "Inclusive [y_min, y_max] vertex Y filter in mesh-local space (NOT world space)" }
                }
            }
        }),
        json!({
            "name": "mesh_list_modifiers",
            "description": "List all non-destructive modifiers currently attached to a Poly mesh's modifier stack with indices and parameters (Phase D1d).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 }
                }
            }
        }),
        json!({
            "name": "mesh_remove_modifier",
            "description": "Remove one modifier at zero-based 'index' from a Poly mesh's non-destructive modifier stack (Phase D1d).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "index": { "type": "integer", "minimum": 0 }
                },
                "required": ["index"]
            }
        }),
        json!({
            "name": "mesh_apply_modifiers",
            "description": "Evaluate and permanently bake all enabled modifiers in a Poly mesh's stack into its base geometry, clearing the stack (undoable) (Phase D1d).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 }
                }
            }
        }),
        json!({
            "name": "mesh_boolean",
            "description": "Perform a manifold-safe CSG Boolean ('union', 'difference', or 'intersection') between target and operand Poly meshes in target local space, preserving per-face materials (undoable). Ideal for arched gates, doorway cutouts, and sculpted eye/mouth sockets (Phase D2a).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "operation": { "type": "string", "enum": ["union", "difference", "intersection"], "description": "Boolean solid operation: 'union' (A U B), 'difference' (A \\ B), or 'intersection' (A ∩ B)" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Primary mesh node ID (A)" },
                    "target_node_name": { "type": "string", "description": "Exact name or unique glob pattern of primary mesh A" },
                    "operand_node_id": { "type": "integer", "minimum": 1, "description": "Secondary/cutter mesh node ID (B)" },
                    "operand_node_name": { "type": "string", "description": "Exact name or unique glob pattern of cutter mesh B" },
                    "delete_operand": { "type": "boolean", "description": "Delete operand node after boolean (default true when mutating target in place, false when output_name is set)" },
                    "output_name": { "type": "string", "description": "Optional name for a newly created output node instead of replacing target_node_id in place" }
                },
                "required": ["operation"]
            }
        }),
        json!({
            "name": "mesh_bridge",
            "description": "Bridge/stitch two edge loops ('mode': 'edge_loop', explicit or auto-opened facing caps across two meshes or within one mesh) OR fuse two meshes with a local SDF smooth-min voxel-remesh union ('mode': 'voxel_remesh') for seamless organic head/neck/shoulder transitions (undoable) (Phase D2a).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["edge_loop", "voxel_remesh"], "description": "Stitching strategy: 'edge_loop' (default) or 'voxel_remesh' (organic smooth-min SDF Surface Nets union)" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Primary Poly mesh node ID" },
                    "target_node_name": { "type": "string", "description": "Exact name or unique glob pattern of primary mesh" },
                    "other_node_id": { "type": "integer", "minimum": 1, "description": "Second Poly mesh node ID (required for 'voxel_remesh'; optional for single-mesh 'edge_loop')" },
                    "other_node_name": { "type": "string", "description": "Exact name or unique glob pattern of second mesh" },
                    "loop_a": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 3, "description": "Optional ordered vertex indices for edge loop A on target mesh ('edge_loop' mode)" },
                    "loop_b": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 3, "description": "Optional ordered vertex indices for edge loop B on other mesh or target mesh ('edge_loop' mode)" },
                    "segments": { "type": "integer", "minimum": 1, "maximum": 16, "description": "Longitudinal quad ring subdivisions in 'edge_loop' mode (default 2)" },
                    "smoothness": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Hermite profile blend weight in 'edge_loop' mode (default 0.35)" },
                    "resolution": { "type": "integer", "minimum": 8, "maximum": 64, "description": "Voxel grid resolution along longest axis in 'voxel_remesh' mode (default 28)" },
                    "blend_radius": { "type": "number", "minimum": 0.0, "maximum": 5.0, "description": "Organic smooth-minimum fillet radius in meters in 'voxel_remesh' mode (default 0.08)" },
                    "smooth_iterations": { "type": "integer", "minimum": 0, "maximum": 10, "description": "Volume-preserving Taubin smoothing passes (default 2)" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Optional palette index override for bridge faces" },
                    "delete_other": { "type": "boolean", "description": "Delete other_node_id after bridging (default true when mutating target in place, false when output_name is set)" },
                    "output_name": { "type": "string", "description": "Optional name for a newly created output node instead of replacing target_node_id in place" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000, "description": "Optional Polycount Guard triangle safety ceiling (default 65536, max 250000)" }
                }
            }
        }),
        json!({
            "name": "mesh_create_billboard",
            "description": "Create a lightweight crossed-plane or camera-facing alpha-textured billboard card ('crossed', 'camera_cylindrical', 'camera_spherical') with procedural alpha presets ('soft_puff', 'foliage', 'flame', 'radial_glow', 'solid') for steam, dust, fire, or lush foliage (Phase D2b).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Node name (default 'Billboard')" },
                    "width": { "type": "number", "minimum": 0.01, "maximum": 100.0, "description": "Card width in meters (default 1.0)" },
                    "height": { "type": "number", "minimum": 0.01, "maximum": 100.0, "description": "Card height in meters (default 1.0)" },
                    "style": { "type": "string", "enum": ["crossed", "camera_cylindrical", "camera_spherical"], "description": "Geometry/facing mode: 'crossed' (default, 2-4 intersecting cards), 'camera_cylindrical' (upright Y-axis billboard), or 'camera_spherical' (full 3D camera-facing)" },
                    "planes": { "type": "integer", "minimum": 2, "maximum": 4, "description": "Number of intersecting vertical planes for 'crossed' style (default 2)" },
                    "anchor": { "type": "string", "enum": ["bottom", "center", "top"], "description": "Vertical pivot anchor (default 'bottom' for crossed/cylindrical, 'center' for spherical)" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Base palette color index (default 2)" },
                    "secondary_palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Optional secondary highlight/core palette color index" },
                    "preset": { "type": "string", "enum": ["soft_puff", "foliage", "flame", "radial_glow", "solid"], "description": "Procedural alpha texture preset (default 'soft_puff')" },
                    "texture_size": { "type": "integer", "minimum": 32, "maximum": 512, "description": "Generated alpha texture resolution in pixels (default 128)" },
                    "alpha_mode": { "type": "string", "enum": ["opaque", "mask", "blend"], "description": "Optional alpha mode override" },
                    "alpha_cutoff": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Alpha cutoff threshold when alpha_mode is 'mask' (default 0.45)" },
                    "opacity": { "type": "number", "minimum": 0.01, "maximum": 1.0, "description": "Texture alpha opacity multiplier (0.01..=1.0, default 1.0)" },
                    "unlit": { "type": "boolean", "description": "Optional unlit shading override (defaults true for flame/radial_glow)" },
                    "cast_shadow": { "type": "boolean", "description": "Optional shadow casting override (defaults true for crossed foliage, false for alpha-blend/camera billboards)" },
                    "seed": { "type": "integer", "minimum": 0, "description": "Deterministic procedural texture seed (default 0)" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional world placement position [x, y, z]" }
                }
            }
        }),
        json!({
            "name": "mesh_unwrap_auto",
            "description": "Automatically unwrap a Poly/organic mesh into non-overlapping UV islands using angle-based chart segmentation, LSCM conformal flattening (with foldover/self-overlap auto-splitting), optional uniform texel-density scaling, and Skyline island packing into [0, 1] for overlap-free Smart Material baking and 3D painting (undoable) (Phase D2c).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "angle_limit_deg": { "type": "number", "minimum": 5.0, "maximum": 175.0, "description": "Dihedral angle threshold in degrees separating UV islands (default 66.0)" },
                    "island_margin": { "type": "number", "minimum": 0.0, "maximum": 0.05, "description": "Padding margin between packed UV islands in [0, 1] UV units (default 0.01)" },
                    "conformal": { "type": "boolean", "description": "Use LSCM conformal flattening for curved charts instead of rigid tangent projection (default true)" },
                    "normalize_texel_density": { "type": "boolean", "description": "Equalize world-to-UV texel density across all islands before packing (default true)" },
                    "respect_manual_seams": { "type": "boolean", "description": "Honor existing manual mesh.uv_seams as additional chart cuts (default true)" },
                    "write_seams": { "type": "boolean", "description": "Persist detected chart boundary seams into mesh.uv_seams (default false)" }
                }
            }
        }),
        json!({
            "name": "mesh_create_surface_deform",
            "description": "Create an analytic deformed cube Low/Mid-Poly mesh: 'quad_sphere' (uniform all-quad sphere with analytic smooth normals and morph), 'half_cylinder' (all-quad elliptical half-disk cylinder with flat cut plane and hard/smooth split normals), or 'beveled_cube' (Inner-Core Clamp Lk Superellipse with edge-only subdivision, 44 tris at edge_segments=1) (Phase M2).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Optional node name" },
                    "kind": { "type": "string", "enum": ["quad_sphere", "half_cylinder", "beveled_cube"], "description": "Analytic deformation mode (default 'quad_sphere')" },
                    "radius": { "type": "number", "minimum": 0.001, "description": "Radius in meters for quad_sphere/half_cylinder (default 0.5)" },
                    "height": { "type": "number", "minimum": 0.001, "description": "Height in meters for half_cylinder (default 1.0)" },
                    "half_extents": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Box half-extents [ex, ey, ez] for beveled_cube (default [0.5, 0.5, 0.5])" },
                    "subdivisions": { "type": "integer", "minimum": 1, "maximum": 64, "description": "Per-face grid subdivisions for quad_sphere or radial grid for half_cylinder (default 8)" },
                    "height_subdivisions": { "type": "integer", "minimum": 1, "maximum": 64, "description": "Vertical subdivisions for half_cylinder (default 1)" },
                    "morph": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Blend factor 0.0 (cube) .. 1.0 (fully deformed) (default 1.0)" },
                    "bevel_radius": { "type": "number", "minimum": 0.0, "description": "Bevel radius in meters for beveled_cube (default 0.12)" },
                    "profile_k": { "type": "number", "minimum": 0.25, "maximum": 16.0, "description": "Lk Superellipse exponent: 1.0=45° chamfer, 2.0=round fillet, >2=squircle, <1=concave (default 2.0)" },
                    "edge_segments": { "type": "integer", "minimum": 0, "maximum": 32, "description": "Edge-only bevel strip segments for beveled_cube (default 3)" },
                    "smooth_shading": { "type": "boolean", "description": "Enable smooth analytic shading for quad_sphere (default true)" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Palette material slot (default 4)" },
                    "anchor": { "type": "string", "enum": ["bottom", "center", "top"], "description": "Vertical pivot anchor (default 'bottom')" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                }
            }
        }),
        json!({
            "name": "mesh_sdf_cutout",
            "description": "Generate or replace a host box mesh with an adaptive localized SDF subtraction cutout supporting 5 conditions: 'box' (sharp/rounded), 'cylinder_fraction' (exact W_open=4R*sqrt(f(1-f))), 'sphere_fraction' (exact r_open=2R*sqrt(f(1-f))), 'organic' (fBM noise or swept spline), and 'thin_slit' (shell/onioning SDF with local cell_size <= slit_width/2) (Phase M2).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Name for newly created mesh (ignored when node_id is provided)" },
                    "node_id": { "type": "integer", "minimum": 1, "description": "Optional existing Poly mesh node ID to replace in place" },
                    "cutout_kind": { "type": "string", "enum": ["box", "cylinder_fraction", "sphere_fraction", "organic", "thin_slit"], "description": "Parameterized SDF cutout condition" },
                    "host_center": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "host_half_extents": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "face_axis": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z"], "description": "Host face axis for cylinder_fraction/sphere_fraction (default '+z')" },
                    "cutout_center": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "cutout_half_extents": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "corner_radius": { "type": "number", "minimum": 0.0 },
                    "center_uv": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                    "radius": { "type": "number", "minimum": 0.001 },
                    "fraction": { "type": "number", "minimum": 0.02, "maximum": 0.98, "description": "Fractional penetration f (e.g. 0.5 = half, 0.333 = one-third)" },
                    "axis_length": { "type": "number", "minimum": 0.001 },
                    "smooth_k": { "type": "number", "minimum": 0.0, "description": "Smooth polynomial fillet blend k (0.0 = hard cut)" },
                    "noise_amplitude": { "type": "number", "minimum": 0.0 },
                    "noise_frequency": { "type": "number", "minimum": 0.01 },
                    "octaves": { "type": "integer", "minimum": 1, "maximum": 6 },
                    "seed": { "type": "integer", "minimum": 0 },
                    "curve_points": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }, "minItems": 2 },
                    "radii": { "type": "array", "items": { "type": "number" }, "minItems": 1 },
                    "slit_width": { "type": "number", "minimum": 0.002 },
                    "depth": { "type": "number", "minimum": 0.002 },
                    "resolution": { "type": "integer", "minimum": 8, "maximum": 48, "description": "Local cutout grid subdivisions along longest cutout axis (default 16)" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                },
                "required": ["cutout_kind"]
            }
        }),
        json!({
            "name": "mesh_engrave_knife_cut",
            "description": "Engrave a polygon-efficient localized Knife-Cut Ribbon ('v_groove' or 'u_groove') along a straight segment or smooth S-curve connected polyline with miter-clamped bends, tip tapering, optional lip micro-ridge, and hard-edge crease marking (Phase M2).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Name for newly created engraved mesh" },
                    "node_id": { "type": "integer", "minimum": 1, "description": "Optional existing Poly mesh node ID to replace in place" },
                    "host_center": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "host_half_extents": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "face_axis": { "type": "string", "enum": ["+x", "-x", "+y", "-y", "+z", "-z"], "description": "Host face axis to engrave (default '+z')" },
                    "points_2d": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 }, "minItems": 2, "description": "2D polyline control points [[u, v], ...] in host face-local coordinates" },
                    "profile": { "type": "string", "enum": ["v_groove", "u_groove"], "description": "Groove cross-section profile (default 'v_groove')" },
                    "max_depth": { "type": "number", "minimum": 0.001, "description": "Maximum groove depth D in meters (default 0.06)" },
                    "half_width": { "type": "number", "minimum": 0.001, "description": "Optional explicit half-width w (overrides blade_angle_deg)" },
                    "blade_angle_deg": { "type": "number", "minimum": 5.0, "maximum": 160.0, "description": "Blade bevel angle alpha in degrees when half_width is omitted (default 60.0)" },
                    "tip_taper": { "type": "number", "minimum": 0.0, "maximum": 0.49, "description": "Normalized start/end tip taper fraction tau (default 0.15)" },
                    "lip_ridge_height": { "type": "number", "minimum": 0.0, "description": "Optional subtle raised lip micro-ridge height at r~1.0 (default 0.0)" },
                    "subdivisions_per_segment": { "type": "integer", "minimum": 1, "maximum": 16, "description": "Catmull-Rom subdivisions per segment for S-curve smoothing (default 4)" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                },
                "required": ["points_2d"]
            }
        }),
        json!({
            "name": "mesh_create_surface_relief",
            "description": "Generate raised Low/Mid-Poly surface relief features: 'creeping_roots'/'veins' (surface-crawling tangent projection + closest-point re-projection + Murray's Law branching sweep tubes), 'weld_seam' (periodic modulated bead sweep tube), or 'emboss' (ridged-noise height displacement along target mesh normals) (Phase M2).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Node name" },
                    "kind": { "type": "string", "enum": ["creeping_roots", "veins", "weld_seam", "emboss"], "description": "Raised relief generator mode (default 'creeping_roots')" },
                    "target_node_id": { "type": "integer", "minimum": 1, "description": "Optional host Poly mesh ID for surface-crawling projection or emboss" },
                    "target_node_name": { "type": "string", "description": "Exact name or unique glob of host mesh" },
                    "start_point": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "direction": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "points_3d": { "type": "array", "items": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }, "minItems": 2, "description": "3D seam path for 'weld_seam' or localized curve path (world or target-local coordinates) for 'emboss'" },
                    "surface_normal": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "base_radius": { "type": "number", "minimum": 0.001 },
                    "taper_exponent": { "type": "number", "minimum": 0.05 },
                    "step_size": { "type": "number", "minimum": 0.002 },
                    "steps": { "type": "integer", "minimum": 1, "maximum": 128 },
                    "branch_depth": { "type": "integer", "minimum": 0, "maximum": 5 },
                    "branch_angle_deg": { "type": "number", "minimum": 5.0, "maximum": 80.0 },
                    "branch_ratio": { "type": "number", "minimum": 0.05, "maximum": 0.95, "description": "Murray's Law split ratio alpha (default 0.5)" },
                    "embed_fraction": { "type": "number", "minimum": 0.0, "maximum": 0.75 },
                    "radial_sides": { "type": "integer", "minimum": 4, "maximum": 12 },
                    "curl_strength": { "type": "number", "minimum": 0.0, "maximum": 1.5 },
                    "ripple_amplitude": { "type": "number", "minimum": 0.0, "maximum": 0.6 },
                    "ripple_frequency": { "type": "number", "minimum": 0.0 },
                    "height": { "type": "number", "description": "Displacement height for 'emboss'" },
                    "noise_frequency": { "type": "number", "minimum": 0.05 },
                    "ridge_power": { "type": "number", "minimum": 1.0, "maximum": 16.0 },
                    "in_place": { "type": "boolean", "description": "For 'emboss', mutate target_node_id in place instead of creating a copy (default false)" },
                    "seed": { "type": "integer", "minimum": 0 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                }
            }
        }),
        json!({
            "name": "mesh_create_blade",
            "description": "Construct a Low/Mid-Poly (~300-900 tris) parametric blade/knife mesh via cross-section loft with grind profile ('flat', 'saber', 'hollow', 'convex', 'dagger'), tip convergence ('drop_point', 'clip_point', 'tanto', 'spear_dagger'), distal taper, optional fuller U-groove, serration, beveled guard (k=2), and ergonomic Superellipse handle with finger choil and rivets (Phase M2).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Node name (default 'Blade')" },
                    "length": { "type": "number", "minimum": 0.02, "description": "Blade length in meters (default 0.24)" },
                    "width": { "type": "number", "minimum": 0.005, "description": "Blade height/width in meters (default 0.042)" },
                    "spine_thickness": { "type": "number", "minimum": 0.001, "description": "Spine thickness T0 in meters (default 0.006)" },
                    "distal_taper_beta": { "type": "number", "minimum": 0.1, "maximum": 3.0, "description": "Distal taper exponent beta (default 0.45)" },
                    "grind": { "type": "string", "enum": ["flat", "saber", "hollow", "convex", "dagger"], "description": "Cross-section grind profile (default 'saber')" },
                    "grind_power": { "type": "number", "minimum": 0.4, "maximum": 2.2, "description": "Profile power p (hollow: 1.3..2.2, convex: 0.4..0.8)" },
                    "bevel_ratio": { "type": "number", "minimum": 0.15, "maximum": 1.0, "description": "Normalized grind-line height v_bevel (default 0.55)" },
                    "tip": { "type": "string", "enum": ["drop_point", "clip_point", "tanto", "spear_dagger"], "description": "Tip convergence profile (default 'drop_point')" },
                    "length_segments": { "type": "integer", "minimum": 4, "maximum": 64, "description": "Longitudinal loft stations (default 14)" },
                    "width_segments": { "type": "integer", "minimum": 3, "maximum": 24, "description": "Cross-section stations (default 6)" },
                    "fuller": { "type": "boolean", "description": "Carve symmetric tapered U-groove fuller on both flats (default false)" },
                    "serration": { "type": "boolean", "description": "Add serrated teeth near cutting edge base (default false)" },
                    "include_guard": { "type": "boolean", "description": "Attach beveled guard/bolster at u=0 (default true)" },
                    "include_handle": { "type": "boolean", "description": "Attach ergonomic Superellipse handle with finger choil and rivets (default true)" },
                    "handle_length": { "type": "number", "minimum": 0.02, "description": "Handle length in meters (default 0.125)" },
                    "handle_superellipse_k": { "type": "number", "minimum": 1.5, "maximum": 4.0, "description": "Handle Superellipse exponent k (default 2.5)" },
                    "blade_palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Palette slot for blade (default 1)" },
                    "guard_palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Palette slot for guard & rivets (default 2)" },
                    "handle_palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Palette slot for handle (default 3)" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                }
            }
        }),
        json!({
            "name": "mesh_deform_nonlinear",
            "description": "Apply a non-linear math deformer ('bend' R=L/theta, 'twist', 'taper', or 'ffd_lattice' 3D Bernstein polynomial lattice) in-place in mesh-local space to a Poly mesh with full Undo/Redo (Phase M4). For 'bend': positive angle_deg (> 0) curves endpoints toward +curve_axis; negative angle_deg (< 0) curves toward -curve_axis.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "kind": { "type": "string", "enum": ["bend", "twist", "taper", "ffd_lattice"] },
                    "axis": { "type": "string", "enum": ["x", "y", "z"], "description": "Primary mesh-local longitudinal deform axis (default 'y')" },
                    "curve_axis": { "type": "string", "enum": ["x", "y", "z"], "description": "Mesh-local perpendicular arc bend axis for 'bend' (must differ from 'axis')" },
                    "angle_deg": { "type": "number", "description": "Bend or Twist angle in degrees (for 'bend': > 0 curves endpoints toward +curve_axis, < 0 toward -curve_axis)" },
                    "origin_fraction": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Normalized pivot fraction along axis (default 0.5)" },
                    "start_scale": { "type": "number", "minimum": 0.01, "maximum": 20.0, "description": "Taper start scale (default 1.0)" },
                    "end_scale": { "type": "number", "minimum": 0.01, "maximum": 20.0, "description": "Taper end scale (default 0.5)" },
                    "power": { "type": "number", "minimum": 0.1, "maximum": 8.0, "description": "Taper curve exponent (default 1.0)" },
                    "lattice_dims": { "type": "array", "items": { "type": "integer", "minimum": 2, "maximum": 5 }, "minItems": 3, "maxItems": 3, "description": "FFD lattice dimensions [nx, ny, nz] (2..=5)" },
                    "control_offsets": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "index": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 4 }, "minItems": 3, "maxItems": 3 },
                                "delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                            },
                            "required": ["index", "delta"]
                        }
                    }
                },
                "required": ["kind"]
            }
        }),
        json!({
            "name": "mesh_solidify_shell",
            "description": "Solidify a Poly mesh into a uniform-wall-thickness shell using angle-weighted miter-clamped normals and optional boundary rim bridging (Phase M4).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "thickness": { "type": "number", "minimum": 0.0001, "maximum": 50.0, "description": "Uniform wall thickness t in meters (default 0.08)" },
                    "offset": { "type": "number", "minimum": -1.0, "maximum": 1.0, "description": "-1=inward, 0=centered, +1=outward (default -1.0)" },
                    "miter_limit": { "type": "number", "minimum": 1.0, "maximum": 8.0, "description": "Maximum corner miter clamp multiplier (default 2.5)" },
                    "rim_bridge": { "type": "boolean", "description": "Stitch open boundary loops with quad rim walls (default true)" },
                    "inner_palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                }
            }
        }),
        json!({
            "name": "mesh_create_math_curve",
            "description": "Create natural or structural curve geometry: 'catenary' (y=a*cosh(x/a) hanging cable/chain), 'helix' (3D coil/spring/spiral), or 'phyllotaxis' (137.508° Golden-Angle disk/dome/cylinder organic distribution) (Phase M4).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": ["catenary", "helix", "phyllotaxis"], "description": "Curve/distribution kind (default 'catenary')" },
                    "start": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "end": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "sag": { "type": "number", "minimum": 0.0 },
                    "center": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "start_radius": { "type": "number", "minimum": 0.0 },
                    "end_radius": { "type": "number", "minimum": 0.0 },
                    "radius": { "type": "number", "minimum": 0.001 },
                    "height": { "type": "number" },
                    "turns": { "type": "number" },
                    "phase_deg": { "type": "number" },
                    "segments": { "type": "integer", "minimum": 2, "maximum": 512 },
                    "count": { "type": "integer", "minimum": 1, "maximum": 512 },
                    "surface": { "type": "string", "enum": ["disk", "dome", "cylinder"] },
                    "petal_size": { "type": "number", "minimum": 0.005, "maximum": 2.0 },
                    "tube_radius": { "type": "number", "minimum": 0.0005, "maximum": 10.0 },
                    "radial_sides": { "type": "integer", "minimum": 3, "maximum": 16 },
                    "cap_ends": { "type": "boolean" },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                }
            }
        }),
        json!({
            "name": "mesh_analyze_curvature_uv",
            "description": "Read-only diagnostic computing discrete per-vertex Mean Curvature (convexity edge-wear & concave cavity masks) and per-face UV Texel Density (texels/meter), Jacobian stretch distortion, flipped UVs, and [0,1] bounds (Phase M4).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "texture_resolution": { "type": "integer", "minimum": 16, "maximum": 16384, "description": "Reference texture resolution in pixels (default 512)" },
                    "include_samples": { "type": "boolean", "description": "Include full per-vertex curvature & per-face UV arrays (default false)" }
                }
            }
        }),
        json!({
            "name": "mesh_simulate_rope_whip",
            "description": "Simulate a Verlet/XPBD rope or whip chain with mass taper, bending constraints, capsule/tree-cylinder wrapping, and Capstan friction (T_hold = T_pull * exp(mu * theta)), generating a 6-8 sided swept tube mesh and optionally baking Rope_0..Rope_N bones + AnimationClip (Phase M6).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "origin": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "direction": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "wind_accel": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "particle_count": { "type": "integer", "minimum": 4, "maximum": 64 },
                    "total_length": { "type": "number", "minimum": 0.1, "maximum": 100.0 },
                    "mass_taper_gamma": { "type": "number", "minimum": 0.0, "maximum": 4.0 },
                    "substeps": { "type": "integer", "minimum": 4, "maximum": 8 },
                    "rope_radius": { "type": "number", "minimum": 0.002, "maximum": 1.0 },
                    "capstan_mu": { "type": "number", "minimum": 0.0, "maximum": 3.0 },
                    "steps": { "type": "integer", "minimum": 1, "maximum": 240 },
                    "dt": { "type": "number", "minimum": 0.002, "maximum": 0.05 },
                    "radial_sides": { "type": "integer", "minimum": 6, "maximum": 12 },
                    "bake_to_rig": { "type": "boolean", "description": "Bake simulated rope trajectory into Rope_0..Rope_N skeletal bones + AnimationClip (default false)" },
                    "tree_cylinders": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "a": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "b": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "radius": { "type": "number", "minimum": 0.01 }
                            }
                        }
                    },
                    "capsules": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "a": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "b": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "radius": { "type": "number", "minimum": 0.01 }
                            }
                        }
                    },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                }
            }
        }),
        json!({
            "name": "mesh_apply_foliage_sway",
            "description": "Apply multi-harmonic foliage/grass wind sway displacement anchored at the mesh base (w_pin in [0,1]) with full Undo/Redo (Phase M6).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "time_s": { "type": "number" },
                    "wind_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "amp_primary": { "type": "number" },
                    "freq_primary": { "type": "number" },
                    "amp_secondary": { "type": "number" },
                    "freq_secondary": { "type": "number" },
                    "seed": { "type": "integer", "minimum": 0 }
                }
            }
        }),
        json!({
            "name": "mesh_fracture_voronoi",
            "description": "Shatter a Poly mesh volume via 3D Voronoi half-space bisector partitioning with optional impact-point seed clustering, spawning closed watertight shard nodes atomically with full Undo/Redo (Phase M6).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "seed_count": { "type": "integer", "minimum": 2, "maximum": 48, "description": "Number of Voronoi shards (default 8)" },
                    "impact_point": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional local-space impact focal point for denser fragmentation" },
                    "impact_concentration": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "explode_offset": { "type": "number", "minimum": 0.0, "maximum": 10.0 },
                    "seed": { "type": "integer", "minimum": 0 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255, "description": "Interior fracture surface palette slot (default 2)" },
                    "hide_source": { "type": "boolean", "description": "Hide original intact mesh after shattering (default true)" },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                }
            }
        }),
        json!({
            "name": "mesh_create_blondel_stairs",
            "description": "Generate an ergonomic watertight staircase complying with Blondel's Law (2R + T ≈ 0.63m) and synchronized with View Renderer character step-up height (Phase M6). Local origin [0, 0, 0] is the bottom-front center of step 1 (risers face -Z); steps ascend along +Z (run = total_run_m) and +Y (rise = total_rise_m), centered on X in [-width_m/2, +width_m/2], with a vertical back wall at z = total_run_m facing +Z.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "total_rise_m": { "type": "number", "minimum": 0.05, "maximum": 100.0, "description": "Total vertical climb in meters (default 2.72)" },
                    "width_m": { "type": "number", "minimum": 0.1, "maximum": 50.0, "description": "Stair width in meters (default 1.2)" },
                    "target_blondel_m": { "type": "number", "minimum": 0.55, "maximum": 0.70, "description": "Blondel target 2R + T in meters (default 0.63)" },
                    "preferred_riser_m": { "type": "number", "minimum": 0.10, "maximum": 0.24, "description": "Preferred step riser height R (default 0.17)" },
                    "max_character_step_up_m": { "type": "number", "minimum": 0.10, "maximum": 0.50 },
                    "palette_index": { "type": "integer", "minimum": 1, "maximum": 255 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_triangles": { "type": "integer", "minimum": 1, "maximum": 250000 }
                }
            }
        }),
    ]
}
