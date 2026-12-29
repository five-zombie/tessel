use serde_json::{json, Value};

pub(super) fn character_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "character_create_clip",
            "description": "Create a new empty animation clip (auto-initializes an empty animation container if no character rig exists yet). Pass overwrite=true to replace an existing clip with the same name.",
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
            "name": "character_update_clip",
            "description": "Rename an existing animation clip and/or update its duration_secs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 }
                }
            }
        }),
        json!({
            "name": "character_apply_biped_rig",
            "description": "Apply a humanoid skeleton rig (Right-Handed +Y Up, +Z Front: Left=+X, Right=-X). Pass preset='starter' (default, 7 bones) or preset='humanoid' (19-bone 1:1 humanoid). Supports explicit skinning scoping via 'group_path', 'target_node_ids', and 'auto_skin' (default true). In .tesselstudio scenes, defaults to scoping auto-skinning to the active character's ChildGroup while automatically excluding static_trimesh and unrelated MainGroups. For multi-character scenes, pass append=true with prefix (e.g. 'P2_'), offset [x,y,z], and yaw_deg (e.g. 180) to spawn an additional prefixed skeleton into the active rig in 1 call and receive its bone_ids map.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "preset": { "type": "string", "enum": ["starter", "humanoid"] },
                    "append": { "type": "boolean", "description": "When true, append a new sub-skeleton into the existing CharacterRig instead of replacing it (ideal for 2+ character scenes)" },
                    "prefix": { "type": "string", "description": "Bone name prefix when append=true (e.g. 'P2_')" },
                    "offset": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space root translation [x, y, z] for appended sub-skeleton" },
                    "yaw_deg": { "type": "number", "description": "Yaw rotation in degrees around +Y applied to the appended sub-skeleton's Root rest orientation (so child rotations remain character-local)" },
                    "include_default_clips": { "type": "boolean", "description": "Include default Idle & Walk animation clips (default true). Pass false to start with 0 default clips (or skip remapping Idle & Walk when append=true)." },
                    "group_path": { "type": "string", "description": "Optional .tesselstudio ChildGroup or MainGroup path (e.g. 'group-scenes/qa_lab/mesh_tests') scoping auto-skinning strictly to meshes inside that group (excluding static_trimesh)." },
                    "target_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "minItems": 1, "description": "Optional explicit allowlist of scene node IDs to be skinned by this rig (marks all other PolyMesh nodes unrigged; excludes static_trimesh)." },
                    "auto_skin": { "type": "boolean", "description": "Enable automatic skinning for scoped character meshes (default true). Pass false to attach the skeleton without auto-skinning any meshes." }
                }
            }
        }),
        json!({
            "name": "character_set_bone_rest_position",
            "description": "Move an existing bone's local rest position [x, y, z] and/or rest rotation_deg [pitch, yaw, roll] without deleting its subtree.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["bone_id"]
            }
        }),
        json!({
            "name": "character_add_bone",
            "description": "Add a custom bone to the active rig (or initialize a custom prop rig for backpacks, chests, weapons) with optional parent_bone_id and rest position [x,y,z]. By default (space='local'), 'position' is parent-relative when parent_bone_id is set (and world space when root). Pass space='world' to supply world coordinates for child bones.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "parent_bone_id": { "type": ["integer", "null"], "minimum": 0 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Parent-relative local rest offset [x,y,z] when parent_bone_id is set (or world space if root or space='world')" },
                    "space": { "type": "string", "enum": ["local", "world"], "description": "Coordinate space of 'position': 'local' (default, parent-relative) or 'world' (converted automatically to parent-relative offset)" }
                },
                "required": ["name", "position"]
            }
        }),
        json!({
            "name": "character_bind_node",
            "description": "Bind a scene node (e.g. backpack flap, pouch, weapon part) rigidly to a bone_id (or null to unbind for smooth auto-weight skinning).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "bone_id": { "type": ["integer", "null"], "minimum": 0 }
                },
                "required": ["node_id"]
            }
        }),
        json!({
            "name": "character_set_node_bone_mask",
            "description": "Restrict which bones may auto-skin a scene node (e.g. allow only leg/root bones on trousers so hanging arms never pull the hips). Pass null or empty array to clear the mask.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "bone_ids": { "type": ["array", "null"], "items": { "type": "integer", "minimum": 0 } }
                },
                "required": ["node_id"]
            }
        }),
        json!({
            "name": "character_set_node_skinned",
            "description": "Enable or disable character rig skinning deformation for a scene node (pass skinned=false to keep terrain, floors, or static props undeformed across viewport, bounds, and .glb export).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "skinned": { "type": "boolean" }
                },
                "required": ["node_id", "skinned"]
            }
        }),
        json!({
            "name": "character_set_bone_pose",
            "description": "Set a bone's live pose rotation_deg [pitch, yaw, roll] and/or translation [dx, dy, dz] offset from rest pose on the active character rig (captured by character_snapshot_pose_to_keyframe). Right-Handed (+Y Up, +Z Front, +X Left): positive pitch (+X) tilts/falls FORWARD, negative pitch (-X) tilts/falls BACKWARD in character-local space. Pass dry_run=true to preview resulting orientation vectors and world position without mutating the rig.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local Euler degrees [pitch_x, yaw_y, roll_z] using intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ; Right-Handed +Y Up/+Z Front/+X Left: +X pitch tilts +Y forward/+Z, +Y yaw turns +Z toward +X/Left, +Z roll tilts +X toward +Y)" },
                    "translation": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional local translation offset [dx, dy, dz] relative to rest pose" },
                    "dry_run": { "type": "boolean", "description": "When true, returns resulting local/world orientation vectors and world position without mutating the scene or undo history (default false)" }
                },
                "required": ["bone_id"]
            }
        }),
        json!({
            "name": "character_set_clip_layer",
            "description": "Assign or remove an independent animation clip layer (override or additive with blend weight) on a bone prefix (e.g. P1 '' plays Walk while P2 'P2_' plays ShotFall simultaneously, or additive breathing/aim overlay). Pass remove=true to remove matching layer(s), or clear=true to remove all clip layers.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "bone_prefix": { "type": "string", "description": "Bone name prefix for this layer (e.g. 'P2_', or '' for base layer)" },
                    "time_offset": { "type": "number", "description": "Optional playback time offset in seconds" },
                    "blend_mode": { "type": "string", "enum": ["override", "additive"], "description": "Layer blend mode: 'override' (default) replaces matching bones, 'additive' composes deltas on top of active pose" },
                    "weight": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Layer blend weight in 0.0..=1.0 (default 1.0)" },
                    "remove": { "type": "boolean", "description": "When true, removes matching layer(s) by bone_prefix (and optional clip_index/clip_name or blend_mode)" },
                    "clear": { "type": "boolean", "description": "When true, clears all clip layers" }
                }
            }
        }),
        json!({
            "name": "character_bake_clip_layers",
            "description": "Bake the current multi-character clip_layers composition (including rotations, translations, morph weights, visibility, parent-switch, node transforms, and events) into a single permanent AnimationClip ready for .glb export and viewport_render_turntable_gif. Optionally clamps all characters to floor_y at every sampled frame.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Name of the baked clip (replaces existing clip with same name)" },
                    "fps": { "type": "number", "minimum": 1, "maximum": 120, "description": "Sampling frame rate (default 24)" },
                    "duration_secs": { "type": ["number", "null"], "minimum": 0.05, "maximum": 600.0, "description": "Optional duration override in seconds (defaults to max duration across active clip and layers)" },
                    "floor_y": { "type": ["number", "null"], "description": "Optional floor Y height to clamp every character onto at each baked sample" },
                    "activate": { "type": "boolean", "description": "Make the baked clip active (default true)" },
                    "clear_layers": { "type": "boolean", "description": "Clear clip_layers after baking (default false)" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "character_solve_chain_ik",
            "description": "Solve multi-bone chain IK (CCD) for any parent-child chain of 2..=32 bones (tails, spines, tentacles, limbs) so the end bone reaches target [x,y,z], with optional max_iterations, tolerance, and world-space pole_vector.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_ids": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 0 },
                        "minItems": 2,
                        "maxItems": 32
                    },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_iterations": { "type": "integer", "minimum": 1, "maximum": 64 },
                    "tolerance": { "type": "number", "minimum": 0.0001, "maximum": 1.0 },
                    "pole_vector": { "type": ["array", "null"], "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional world-space direction vector steering intermediate joints' bend plane" }
                },
                "required": ["bone_ids", "target"]
            }
        }),
        json!({
            "name": "character_set_clip_stepped_fps",
            "description": "Configure quantized stepped playback FPS (e.g. 8 or 12 FPS on-twos/on-threes) on an animation clip, and optionally bake STEP keyframes for glTF 2.0 export.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "stepped_fps": { "type": ["number", "null"], "minimum": 1.0, "maximum": 60.0 },
                    "bake_stepped": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "character_clamp_clip_to_floor",
            "description": "Sample in-between frames of an animation clip at fps and adjust the character Root bone's Y translation keyframes so the character stays flush on floor_y (default 0.0) or uneven surface meshes/voxels (surface_node_id / surface_node_ids, with overhang clearance, optional solve_foot_ik, align_foot_normal, pelvis_tilt, and custom contact_chains).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "bone_prefix": { "type": "string", "description": "Optional sub-skeleton prefix (e.g. 'P2_', default '' for primary character)" },
                    "floor_y": { "type": "number", "description": "Target flat floor Y height (default 0.0; fallback when outside surface)" },
                    "fps": { "type": "number", "minimum": 1, "maximum": 120, "description": "Sub-frame sampling rate (default 24)" },
                    "surface_node_id": { "type": "integer", "minimum": 1, "description": "Optional single terrain/surface mesh or voxel node_id for vertical -Y raycast grounding" },
                    "surface_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "description": "Optional list of multiple surface mesh/voxel node_ids queried simultaneously" },
                    "solve_foot_ik": { "type": "boolean", "description": "When true with surface target, solves two-bone leg IK on slopes (default false)" },
                    "align_foot_normal": { "type": "boolean", "description": "When true with surface target, tilts foot/end bones to match surface normal (default false)" },
                    "pelvis_tilt": { "type": "boolean", "description": "When true, rolls Root bone softly on steep left/right foot elevation deltas (default false)" },
                    "step_up_clearance": { "type": "number", "minimum": 0.05, "maximum": 20.0, "description": "Local raycast height above foot/root for overhangs/bridges/caves (default 1.0)" },
                    "footprint_half_length": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Half-length for heel+toe multi-ray footprint sweep (default 0.08; 0.0 = single ray)" },
                    "contact_chains": {
                        "type": "array",
                        "items": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 3, "maxItems": 3 },
                        "description": "Optional explicit [root_bone_id, mid_bone_id, end_bone_id] contact chains for quadruped/custom rigs"
                    }
                }
            }
        }),
        json!({
            "name": "character_clamp_to_floor",
            "description": "Automatically shift a character's Root bone Y position so its lowest skinned mesh vertex (or joint fallback) sits flush on floor_y (default 0.0) or uneven surface meshes/voxels (surface_node_id / surface_node_ids, with overhang clearance, optional solve_foot_ik, align_foot_normal, pelvis_tilt, and custom contact_chains).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "floor_y": { "type": "number", "description": "Target flat floor Y height (default 0.0; fallback when outside surface)" },
                    "bone_prefix": { "type": "string", "description": "Optional sub-skeleton prefix (e.g. 'P2_', default '' for primary character)" },
                    "surface_node_id": { "type": "integer", "minimum": 1, "description": "Optional single terrain/surface mesh or voxel node_id for vertical -Y raycast grounding" },
                    "surface_node_ids": { "type": "array", "items": { "type": "integer", "minimum": 1 }, "description": "Optional list of multiple surface mesh/voxel node_ids queried simultaneously" },
                    "solve_foot_ik": { "type": "boolean", "description": "When true with surface target, solves two-bone leg IK on slopes (default false)" },
                    "align_foot_normal": { "type": "boolean", "description": "When true with surface target, tilts foot/end bones to match surface normal (default false)" },
                    "pelvis_tilt": { "type": "boolean", "description": "When true, rolls Root bone softly on steep left/right foot elevation deltas (default false)" },
                    "step_up_clearance": { "type": "number", "minimum": 0.05, "maximum": 20.0, "description": "Local raycast height above foot/root for overhangs/bridges/caves (default 1.0)" },
                    "footprint_half_length": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Half-length for heel+toe multi-ray footprint sweep (default 0.08; 0.0 = single ray)" },
                    "contact_chains": {
                        "type": "array",
                        "items": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "minItems": 3, "maxItems": 3 },
                        "description": "Optional explicit [root_bone_id, mid_bone_id, end_bone_id] contact chains for quadruped/custom rigs"
                    }
                }
            }
        }),
        json!({
            "name": "character_set_parent_switch_keyframe",
            "description": "Dynamically attach, switch parent bone, or detach/drop a prop or weapon node in world space mid-clip (e.g. hold rifle in RightHand at t=0.0, detach to floor world_position at t=0.5, or switch to Torso holster). Exports as standard glTF 2.0 TRS animation channels.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "bone_id": { "type": ["integer", "null"], "description": "Bone ID to attach to, or null/omitted to detach into world space" },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space position [x,y,z] when detached (bone_id=null), or local offset when attached" },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Euler XYZ degrees in world space when detached, or local offset when attached" }
                },
                "required": ["node_id", "time_secs"]
            }
        }),
        json!({
            "name": "character_remove_parent_switch_keyframe",
            "description": "Remove a parent-switch keyframe matching time_secs (within 1ms) for a node from an animation clip.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 }
                },
                "required": ["node_id", "time_secs"]
            }
        }),
        json!({
            "name": "character_set_visibility_keyframe",
            "description": "Insert or update a step-interpolated visibility keyframe (visible: true/false) for a scene node in an animation clip (ideal for toggling muzzle flashes, tracers, or props during playback).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "visible": { "type": "boolean" }
                },
                "required": ["node_id", "time_secs", "visible"]
            }
        }),
        json!({
            "name": "character_remove_visibility_keyframe",
            "description": "Remove a visibility keyframe matching time_secs (within 1ms) for a node from an animation clip.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 }
                },
                "required": ["node_id", "time_secs"]
            }
        }),
        json!({
            "name": "character_set_keyframe",
            "description": "Insert or update one or many bone TRS keyframes in an animation clip (creates clip if clip_name is new). Pass either a single keyframe (bone_id, time_secs, rotation_deg) OR bulk 'keyframes': [{ bone_id, time_secs, rotation_deg, translation?, scale?, interpolation? }, ...] in one atomic transaction. +X pitch tilts FORWARD, -X tilts BACKWARD in character-local space.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local bone Euler degrees [pitch_x, yaw_y, roll_z] using intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ)" },
                    "translation": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Delta offset [dx, dy, dz] relative to the bone's rest position" },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "interpolation": { "type": "string", "enum": ["linear", "step", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"] },
                    "bezier": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4, "description": "Optional [p1x, p1y, p2x, p2y] control points when interpolation is 'cubic_bezier'" },
                    "keyframes": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 2048,
                        "description": "Optional bulk list of keyframes to upsert atomically into the target clip",
                        "items": {
                            "type": "object",
                            "properties": {
                                "bone_id": { "type": "integer", "minimum": 0 },
                                "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                                "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local bone Euler degrees [pitch_x, yaw_y, roll_z] using intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ)" },
                                "translation": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Delta offset [dx, dy, dz] relative to the bone's rest position" },
                                "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "interpolation": { "type": "string", "enum": ["linear", "step", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"] },
                                "bezier": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 }
                            },
                            "required": ["bone_id", "time_secs", "rotation_deg"]
                        }
                    }
                }
            }
        }),
        json!({
            "name": "character_solve_ik",
            "description": "Analytic two-bone IK: rotate root and mid bones so the end bone reaches target [x, y, z]. Use 'pole_target' for a world-space bend point OR 'pole_vector' for a world-space bend direction. Use 'end_world_rotation_deg' to orient end_bone_id in world space (auto-compensating forearm rotation) or 'end_rotation_deg' for local rotation. Returns reached position and resulting bone delta rotations_deg.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "root_bone_id": { "type": "integer", "minimum": 0 },
                    "mid_bone_id": { "type": "integer", "minimum": 0 },
                    "end_bone_id": { "type": "integer", "minimum": 0 },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space target position [x, y, z] for end_bone_id" },
                    "pole_target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space POINT [x, y, z] that the elbow/knee bends toward (auto-converted to direction from root_bone_id)" },
                    "pole_vector": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space DIRECTION vector (not a world point) steering the elbow/knee bend plane; e.g. [0, -1, -1] for elbow down-back, [0, 0, 1] for knee forward" },
                    "end_world_rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional WORLD-SPACE Euler XYZ degrees for end_bone_id after solving IK (automatically compensates for mid_bone_id world rotation)" },
                    "end_rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional LOCAL Euler XYZ degrees (relative to rest pose) applied to end_bone_id after solving IK" }
                },
                "required": ["root_bone_id", "mid_bone_id", "end_bone_id", "target"]
            }
        }),
        json!({
            "name": "character_snapshot_pose_to_keyframe",
            "description": "Bake/snapshot the current live bone pose (translation, rotation, and squash/stretch scale deltas after character_solve_ik, character_set_bone_scale, or character_clamp_to_floor) into an animation clip at time_secs as a single atomic transaction. Creates the clip automatically if clip_name is new. Supports optional interpolation ('linear'|'step'|'ease_in'|'ease_out'|'ease_in_out'|'cubic_bezier') and 'bezier': [p1x,p1y,p2x,p2y].",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "bone_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "description": "Optional subset of bone IDs to snapshot (defaults to all bones in the rig)" },
                    "interpolation": { "type": "string", "enum": ["linear", "step", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"] },
                    "bezier": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 }
                },
                "required": ["time_secs"]
            }
        }),
        json!({
            "name": "character_set_morph_weight",
            "description": "Insert or update a morph-target weight keyframe on a mesh node in an animation clip (creates clip if clip_name is new). Animate blend shapes over time; export writes glTF weight channels.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "target": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "weight": { "type": "number", "minimum": 0.0, "maximum": 1.0 }
                },
                "required": ["node_id", "target", "time_secs", "weight"]
            }
        }),
        json!({
            "name": "character_remove_morph_weight",
            "description": "Remove a morph-target weight keyframe matching time_secs (within 1ms) from an animation clip.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "node_id": { "type": "integer", "minimum": 1 },
                    "target": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 }
                },
                "required": ["node_id", "target", "time_secs"]
            }
        }),
        json!({
            "name": "character_list_bones",
            "description": "List all bones of the character rig (id, name, parent, local_rest_position, world_rest_position, and coordinate_space). Returns ok=true with has_rig=false, bones=[], and count=0 when the scene has no rig.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "character_inspect_weights",
            "description": "Inspect skinning bone influences at a 3D world point [x,y,z] and/or for a scene node_id (reports rigid binding, manual weight count, and resolved bone names + weights).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "node_id": { "type": "integer", "minimum": 1 },
                    "point": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                }
            }
        }),
        json!({
            "name": "character_inspect_clip",
            "description": "Inspect an animation clip in full: stepped_fps, bone channels (time, translation, rotation quat + degrees, scale, interpolation), morph_tracks, visibility_tracks, parent_switch_tracks, node_transform_tracks (with interpolation), and events.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "character_sample_pose",
            "description": "Sample an animation clip at time_secs without touching live pose. Returns per-bone world positions and local XYZ-euler degrees.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0 }
                },
                "required": ["time_secs"]
            }
        }),
        json!({
            "name": "character_get_live_pose",
            "description": "Read-only query of the active character rig's current live bone transforms (world positions, local positions/deltas, local rotation degrees & rest-relative deltas, and scale) without mutating the rig or requiring a clip.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_ids": { "type": "array", "items": { "type": "integer", "minimum": 0 }, "description": "Optional filter list of bone IDs (omit to return all bones)" },
                    "bone_names": { "type": "array", "items": { "type": "string" }, "description": "Optional filter list of bone names (case-insensitive)" }
                }
            }
        }),
        json!({
            "name": "character_set_active_clip",
            "description": "Set the active animation clip (viewport playback target).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "character_set_playback_time",
            "description": "Scrub an animation clip to time_secs and/or toggle live viewport play/pause (playing: true/false). Immediately applies bone poses and morph weights in all 3D modes (lowpoly, voxel, character) for live playback or viewport_screenshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0 },
                    "playing": { "type": "boolean", "description": "Optional live viewport play/pause state (defaults to false when scrubbing)" }
                }
            }
        }),
        json!({
            "name": "character_reset_pose",
            "description": "Reset all bones to their rest pose and clear live morph weights in a single undoable command.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "character_remove_keyframe",
            "description": "Remove a bone keyframe matching time_secs (within 1ms) from an animation clip.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "time_secs": { "type": "number", "minimum": 0.0 }
                },
                "required": ["bone_id", "time_secs"]
            }
        }),
        json!({
            "name": "character_remove_clip",
            "description": "Remove an animation clip by index or name (active clip index is repaired when needed).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "character_remove_bone",
            "description": "Remove a bone and its whole subtree (children, bindings, and bone channels referencing it). Reports counts of removed items.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_id": { "type": "integer", "minimum": 0 }
                },
                "required": ["bone_id"]
            }
        }),
        json!({
            "name": "character_create_bone_grid",
            "description": "Create an M x N multi-chain cloth bone grid (each column is a parent-child chain from pinned top row to free tip) and optionally assign its bone_mask to a mesh node.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prefix": { "type": "string", "description": "Bone name prefix (default 'Cloth')" },
                    "cols": { "type": "integer", "minimum": 2, "maximum": 16 },
                    "rows": { "type": "integer", "minimum": 2, "maximum": 16 },
                    "origin": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "width": { "type": "number", "minimum": 0.01 },
                    "height": { "type": "number", "minimum": 0.01 },
                    "axis_u": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "axis_v": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "pin_top_row": { "type": "boolean", "description": "Pin top row to parent_bone (default true)" },
                    "parent_bone": { "type": ["integer", "null"], "minimum": 0 },
                    "bind_node": { "type": ["integer", "string", "null"], "description": "Optional mesh node ID (positive integer) or exact/glob node name to assign the cloth bone mask to" },
                    "bind_node_name": { "type": "string", "description": "Optional exact or glob mesh node name alternative to bind_node" }
                }
            }
        }),
        json!({
            "name": "character_bake_cloth_wind",
            "description": "Deterministically bake kinematic wind/gravity ripple animation for an existing cloth bone grid (by prefix) into a glTF-exportable AnimationClip with configurable stiffness, wave_freq, flutter, IK iterations/tolerance, and keyframe interpolation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_prefix": { "type": "string", "description": "Prefix used in character_create_bone_grid (e.g. 'Cloth')" },
                    "clip_name": { "type": "string" },
                    "wind_dir": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "wind_strength": { "type": "number", "minimum": -50.0, "maximum": 50.0 },
                    "gravity": { "type": "number", "minimum": -50.0, "maximum": 50.0 },
                    "turbulence": { "type": "number", "minimum": 0.0, "maximum": 50.0 },
                    "phase_offset": { "type": "number" },
                    "stiffness": { "type": "number", "minimum": 0.0, "maximum": 1.0, "description": "Fabric stiffness in 0.0..=1.0 (default 0.0; higher reduces deflection)" },
                    "wave_freq": { "type": "number", "minimum": 0.1, "maximum": 10.0, "description": "Traveling wave cycles per clip duration (default 1.0)" },
                    "flutter": { "type": "number", "minimum": 0.0, "maximum": 4.0, "description": "Secondary high-frequency flutter multiplier (default 1.0)" },
                    "ik_iterations": { "type": "integer", "minimum": 1, "maximum": 64, "description": "Per-frame CCD IK max iterations (default 12)" },
                    "ik_tolerance": { "type": "number", "minimum": 0.0001, "maximum": 1.0, "description": "Per-frame CCD IK tolerance (default 0.001)" },
                    "interpolation": { "type": "string", "enum": ["linear", "step", "ease_in", "ease_out", "ease_in_out", "cubic_bezier"] },
                    "bezier": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 },
                    "duration_secs": { "type": "number", "minimum": 0.1, "maximum": 120.0 },
                    "fps": { "type": "number", "minimum": 1.0, "maximum": 60.0 }
                },
                "required": ["bone_prefix"]
            }
        }),
        json!({
            "name": "character_stick_gizmo_pose",
            "description": "Apply an octahedral Stick Gizmo bone pose operation (roll, pitch, yaw, twist, roll_twist) with optional snap_deg (5/15/45), mirror_lr, and axis_lock (0=X,1=Y,2=Z) via Command Bus.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "mode": { "type": "string", "enum": ["roll", "pitch", "yaw", "twist", "roll_twist"] },
                    "angle_deg": { "type": "number" },
                    "chain_len": { "type": "integer", "minimum": 1, "maximum": 32 },
                    "snap_deg": { "type": "number", "minimum": 0.0 },
                    "mirror_lr": { "type": "boolean" },
                    "axis_lock": { "type": "integer", "minimum": 0, "maximum": 2 }
                },
                "required": ["bone_id", "mode", "angle_deg"]
            }
        }),
        json!({
            "name": "character_set_bone_scale",
            "description": "Set a bone's local squash-and-stretch pose scale [sx, sy, sz] (each axis must be > 1e-6 and <= 1000.0, v5.5).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["bone_id", "scale"]
            }
        }),
        json!({
            "name": "character_set_bone_properties",
            "description": "Configure bone rotation limits (min_deg/max_deg or clear_rotation_limits), inherit_rotation, inherit_scale, connected, deform (false excludes helper bones from glTF skinning), spring_stiffness/damping, lod_level, or physics_collider (v5.5-v5.7).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "min_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "max_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "clear_rotation_limits": { "type": "boolean" },
                    "inherit_rotation": { "type": "boolean" },
                    "inherit_scale": { "type": "boolean" },
                    "connected": { "type": "boolean" },
                    "deform": { "type": "boolean" },
                    "spring_stiffness": { "type": "number", "minimum": 0.0, "maximum": 200.0 },
                    "spring_damping": { "type": "number", "minimum": 0.01, "maximum": 50.0 },
                    "lod_level": { "type": "integer", "minimum": 0, "maximum": 8 },
                    "physics_collider": {
                        "type": ["object", "null"],
                        "description": "Optional ragdoll/physics collider metadata: { shape: 'capsule', radius, height } or { shape: 'box', half_extents: [x,y,z] } or null to clear",
                        "properties": {
                            "shape": { "type": "string", "enum": ["capsule", "box"] },
                            "radius": { "type": "number", "minimum": 0.001, "maximum": 1000.0 },
                            "height": { "type": "number", "minimum": 0.001, "maximum": 1000.0 },
                            "half_extents": { "type": "array", "items": { "type": "number", "minimum": 0.001, "maximum": 1000.0 }, "minItems": 3, "maxItems": 3 }
                        }
                    }
                },
                "required": ["bone_id"]
            }
        }),
        json!({
            "name": "character_set_constraint",
            "description": "Upsert or remove a deterministic rig constraint (ik_fk_blend, look_at, or copy_transform) and evaluate it onto the active rig (v5.6).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "remove": { "type": "boolean", "description": "When true, removes the named constraint" },
                    "kind": { "type": "string", "enum": ["ik_fk_blend", "look_at", "copy_transform"] },
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "source_bone_id": { "type": "integer", "minimum": 0 },
                    "root": { "type": "integer", "minimum": 0 },
                    "mid": { "type": "integer", "minimum": 0 },
                    "end": { "type": "integer", "minimum": 0 },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "up": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "pole": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "weight": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "copy_rotation": { "type": "boolean", "description": "For copy_transform: copy rotation delta (default true)" },
                    "copy_position": { "type": "boolean", "description": "For copy_transform: copy translation delta (default true)" },
                    "copy_scale": { "type": "boolean", "description": "For copy_transform: copy scale ratio (default true)" },
                    "space": { "type": "string", "enum": ["local", "world"], "description": "For copy_transform: 'local' copies rest-relative pose deltas (default), 'world' copies world-space transform" }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "character_set_socket",
            "description": "Upsert or remove a named attachment socket on a bone with optional local offset position/rotation_deg/scale (exported in glTF extras, v5.6).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "remove": { "type": "boolean", "description": "When true, removes the named socket" },
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "position": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local bone Euler degrees [pitch_x, yaw_y, roll_z] using intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ)" },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "character_pose_preset",
            "description": "Save a named pose preset, apply a saved pose (optionally X-flipped), delete a saved pose, or mirror the current Left<->Right rig pose (v5.5/v5.7).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["save", "apply", "mirror", "delete"] },
                    "name": { "type": "string" },
                    "flipped": { "type": "boolean" },
                    "left_to_right": { "type": "boolean" }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "character_bake_spring_bones",
            "description": "Deterministically bake procedural spring/jiggle motion for all bones with spring_stiffness > 0 into an animation clip (v5.7).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "fps": { "type": "number", "minimum": 1.0, "maximum": 120.0 }
                }
            }
        }),
        json!({
            "name": "character_add_event",
            "description": "Add a timeline event/notify marker (e.g. footstep SFX or attack hitbox) to an animation clip (exported in glTF extras, v5.7).",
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
            "name": "character_remove_event",
            "description": "Remove a timeline event/notify marker by event_index from an animation clip.",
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
            "name": "character_apply_foot_roll",
            "description": "Apply single-control reverse foot roll across heel, ball, and toe bones (v5.7).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "heel_id": { "type": "integer", "minimum": 0 },
                    "ball_id": { "type": "integer", "minimum": 0 },
                    "toe_id": { "type": "integer", "minimum": 0 },
                    "roll_deg": { "type": "number", "minimum": -60.0, "maximum": 90.0 }
                },
                "required": ["heel_id", "ball_id", "toe_id", "roll_deg"]
            }
        }),
        json!({
            "name": "character_rename_bone",
            "description": "Rename an existing bone in the active character rig (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "name": { "type": "string" }
                },
                "required": ["bone_id", "name"]
            }
        }),
        json!({
            "name": "character_reparent_bone",
            "description": "Reparent an existing bone in the active character rig (pass parent_bone_id: null to make it a root bone; cycle-checked and undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "parent_bone_id": { "type": ["integer", "null"], "minimum": 0 }
                },
                "required": ["bone_id"]
            }
        }),
        json!({
            "name": "character_export_rig",
            "description": "Export the active character rig as a portable standalone .tesselrig.json (schema v1) template inside the allowed export directory, stripping scene-specific NodeId bindings/masks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string", "description": "Relative output path inside the export directory (e.g. 'hero.tesselrig.json')" },
                    "name": { "type": "string", "description": "Optional human-readable rig template name (defaults to file stem)" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "character_import_rig",
            "description": "Import a standalone character rig from a .tesselrig.json (schema v1) or .glb skeleton file inside the allowed export directory and apply it undoably via Command::SetCharacterRig.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filename": { "type": "string", "description": "Relative path inside the export directory to a .tesselrig.json or .glb file" },
                    "preserve_unrigged": { "type": "boolean", "description": "Preserve current scene unrigged_nodes exclusions when replacing the rig (default true)" }
                },
                "required": ["filename"]
            }
        }),
        json!({
            "name": "character_apply_anatomical_limits",
            "description": "Apply species-rational Swing-Twist anatomical joint constraints ('humanoid', 'quadruped', or 'avian') with 15% soft-limit spring clamping onto the active CharacterRig (undoable, Phase M5).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "species": { "type": "string", "enum": ["humanoid", "quadruped", "avian"], "description": "Anatomical joint constraint table (default 'humanoid')" },
                    "clamp_current_pose": { "type": "boolean", "description": "Clamp current bone pose rotations through Swing-Twist soft limits (default true)" }
                }
            }
        }),
        json!({
            "name": "character_evaluate_balance",
            "description": "Read-only physical stability check evaluating Center of Mass vs Foot Support Polygon and reporting any anatomical Swing-Twist joint limit violations on the active CharacterRig (Phase M5).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "species": { "type": "string", "enum": ["humanoid", "quadruped", "avian"], "description": "Anatomical reference species (default 'humanoid')" }
                }
            }
        }),
        json!({
            "name": "character_generate_gait_clip",
            "description": "Procedurally bake a Froude-number, distance-driven locomotion AnimationClip (Walk / Jog / Sprint / Trot / Gallop) with anti-foot-sliding phase and Swing-Twist clamped joints onto the active CharacterRig (undoable, Phase M5).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Clip name (default '<species>_gait')" },
                    "species": { "type": "string", "enum": ["humanoid", "quadruped", "avian"] },
                    "speed_mps": { "type": "number", "minimum": 0.0, "maximum": 25.0, "description": "Target locomotion speed in m/s (drives Froude gait classification)" },
                    "leg_length_m": { "type": "number", "minimum": 0.12, "maximum": 3.0, "description": "Character leg length in meters (default 0.90)" },
                    "duration_secs": { "type": "number", "minimum": 0.2, "maximum": 30.0, "description": "Clip duration in seconds (default 1.2)" },
                    "fps": { "type": "integer", "minimum": 6, "maximum": 60, "description": "Bake frame rate (default 24)" },
                    "activate": { "type": "boolean", "description": "Set newly baked clip as active clip (default true)" }
                }
            }
        }),
        json!({
            "name": "character_generate_action_clip",
            "description": "Procedurally bake a physics-driven dynamic action AnimationClip ('jump', 'side_hop', 'power_slide', 'kinetic_strike', 'landing_roll', or 'vault_mantle') with ballistics/friction telemetry onto the active CharacterRig (undoable, Phase M5).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["jump", "side_hop", "power_slide", "kinetic_strike", "landing_roll", "vault_mantle"] },
                    "name": { "type": "string" },
                    "fps": { "type": "integer", "minimum": 6, "maximum": 60 },
                    "activate": { "type": "boolean" },
                    "apex_height_m": { "type": "number", "minimum": 0.05 },
                    "horizontal_speed_mps": { "type": "number" },
                    "start_y": { "type": "number" },
                    "landing_y": { "type": "number" },
                    "gravity": { "type": "number", "minimum": 0.1 },
                    "direction": { "type": "string", "enum": ["left", "right"] },
                    "lateral_distance_m": { "type": "number", "minimum": 0.3 },
                    "hop_height_m": { "type": "number", "minimum": 0.05 },
                    "initial_speed_mps": { "type": "number", "minimum": 0.0 },
                    "slope_deg": { "type": "number", "minimum": -60.0, "maximum": 60.0 },
                    "surface": { "type": "string", "enum": ["ice", "dirt", "concrete"] },
                    "mu": { "type": "number", "minimum": 0.01, "maximum": 2.0 },
                    "duration_secs": { "type": "number", "minimum": 0.25, "maximum": 5.0 },
                    "segment_delay_secs": { "type": "number", "minimum": 0.02, "maximum": 0.12 },
                    "peak_omega_rad_s": { "type": "number", "minimum": 0.5 },
                    "lever_length_m": { "type": "number", "minimum": 0.1 },
                    "fall_height_m": { "type": "number", "minimum": 0.0 },
                    "forward_speed_mps": { "type": "number", "minimum": 0.0 },
                    "obstacle_height_m": { "type": "number", "minimum": 0.0 },
                    "character_height_m": { "type": "number", "minimum": 0.3 }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "character_retarget_mixamo",
            "description": "Retarget a Mixamo-named animation clip (from inline 'tracks', an existing clip via 'source_clip_name'/'source_clip_index', or a '.glb'/'.tesselrig.json' 'filename') onto the active Tessel CharacterRig using MIXAMO_TO_TESSEL_MAP (undoable, CH-04).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clip_name": { "type": "string", "description": "Output clip name on the target rig (default 'MixamoRetargeted')" },
                    "duration_secs": { "type": "number", "minimum": 0.05, "maximum": 600.0 },
                    "height_scale": { "type": "number", "minimum": 0.01, "maximum": 100.0, "description": "Hip/root translation height scale multiplier (default 1.0; alias: hip_scale)" },
                    "hip_scale": { "type": "number", "minimum": 0.01, "maximum": 100.0 },
                    "activate": { "type": "boolean", "description": "Activate retargeted clip (default true)" },
                    "filename": { "type": "string", "description": "Optional relative .glb or .tesselrig.json file containing a Mixamo skeleton + animation" },
                    "source_clip_name": { "type": "string" },
                    "source_clip_index": { "type": "integer", "minimum": 0 },
                    "tracks": {
                        "type": "array",
                        "description": "Inline Mixamo bone tracks [{bone, keyframes}]",
                        "items": {
                            "type": "object",
                            "properties": {
                                "bone": { "type": "string" },
                                "keyframes": { "type": "array", "items": { "type": "object" } }
                            },
                            "required": ["bone", "keyframes"]
                        }
                    }
                }
            }
        }),
        json!({
            "name": "character_scope_rig",
            "description": "Manage group-scoped isolated CharacterRigs (rig_id -> group_path) in .tesselstudio without cross-group skinning bleed (TS5). Actions: 'create_biped', 'create_humanoid', 'attach_current', 'list', 'remove', 'pose_bone', 'set_playback'.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create_biped", "create_humanoid", "attach_current", "list", "remove", "pose_bone", "set_playback"] },
                    "rig_id": { "type": "string", "description": "Unique ASCII rig identifier (1..=64 chars: [A-Za-z0-9_-])" },
                    "group_path": { "type": "string", "description": "Target .tesselstudio MainGroup or ChildGroup path" },
                    "offset": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional root bone world offset [x, y, z]" },
                    "include_default_clips": { "type": "boolean", "description": "Include default Idle/Walk clips (default true)" },
                    "bone_id": { "type": "integer", "minimum": 0 },
                    "bone_name": { "type": "string" },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Local bone Euler degrees [pitch_x, yaw_y, roll_z] using intrinsic XYZ order (Rx * Ry * Rz, NOT YXZ)" },
                    "clip_index": { "type": "integer", "minimum": 0 },
                    "clip_name": { "type": "string" },
                    "time_secs": { "type": "number", "minimum": 0.0, "maximum": 600.0 },
                    "playing": { "type": "boolean" }
                },
                "required": ["action"]
            }
        }),
    ]
}
