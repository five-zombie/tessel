mod character;
pub mod grouped;
mod mesh;
mod pixel;
mod project;
mod scene;
pub mod schema_registry;
mod voxel;

use serde_json::Value;
use tessel_core::GroupTypeFile;

use crate::error::AiError;

/// Mode-scoped toolset categories for filtering `tools/list` and saving LLM context tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolMode {
    Scene,
    Pixel,
    Voxel,
    Poly,
    Character,
    Camera,
    Viewport,
    Project,
}

impl ToolMode {
    pub const ALL: [Self; 8] = [
        Self::Scene,
        Self::Pixel,
        Self::Voxel,
        Self::Poly,
        Self::Character,
        Self::Camera,
        Self::Viewport,
        Self::Project,
    ];

    pub fn parse_token(raw: &str) -> Option<Vec<Self>> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" | "*" => Some(Self::ALL.to_vec()),
            "scene" | "palette" | "history" => Some(vec![Self::Scene]),
            "pixel" | "2d" => Some(vec![Self::Pixel]),
            "voxel" => Some(vec![Self::Voxel]),
            "poly" | "lowpoly" | "low-poly" | "low_poly" | "mesh" => Some(vec![Self::Poly]),
            "character" | "rig" | "anim" | "animation" => Some(vec![Self::Character]),
            "camera" => Some(vec![Self::Camera]),
            "viewport" | "render" => Some(vec![Self::Viewport]),
            "project" | "io" | "export" | "workspace" => Some(vec![Self::Project]),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scene => "scene",
            Self::Pixel => "pixel",
            Self::Voxel => "voxel",
            Self::Poly => "poly",
            Self::Character => "character",
            Self::Camera => "camera",
            Self::Viewport => "viewport",
            Self::Project => "project",
        }
    }
}

/// Parses a comma-separated `--modes=...` string into a deduplicated list of [`ToolMode`]s.
/// Rejects empty or unknown tokens so CLI/config errors fail fast.
pub fn parse_tool_modes(raw: &str) -> Result<Vec<ToolMode>, AiError> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        let parsed = ToolMode::parse_token(token).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unknown toolset mode '{token}'; valid modes: all, scene, pixel, voxel, poly, character, camera, viewport, project"
            ))
        })?;
        for m in parsed {
            if !out.contains(&m) {
                out.push(m);
            }
        }
    }
    if out.is_empty() {
        return Err(AiError::InvalidArguments(
            "at least one toolset mode must be specified (e.g. poly,scene,camera)".into(),
        ));
    }
    Ok(out)
}

/// Classifies a tool name (grouped domain tool or legacy alias) into its owning [`ToolMode`] category.
pub fn tool_mode_for_name(name: &str) -> ToolMode {
    if let Some(mode) = grouped::grouped_tool_mode(name) {
        return mode;
    }
    if name.starts_with("pixel_") {
        ToolMode::Pixel
    } else if name.starts_with("voxel_") {
        ToolMode::Voxel
    } else if name.starts_with("mesh_") {
        ToolMode::Poly
    } else if name.starts_with("character_") {
        ToolMode::Character
    } else if name.starts_with("camera_") {
        ToolMode::Camera
    } else if name.starts_with("viewport_") {
        ToolMode::Viewport
    } else if name.starts_with("project_") || name.starts_with("workspace_") {
        ToolMode::Project
    } else {
        ToolMode::Scene
    }
}

/// Returns `true` when `name` matches any registered grouped MCP tool, legacy tool definition,
/// or supported legacy alias.
pub fn is_known_tool_name(name: &str) -> bool {
    use std::collections::HashSet;
    use std::sync::OnceLock;

    static KNOWN: OnceLock<HashSet<String>> = OnceLock::new();
    let set = KNOWN.get_or_init(|| {
        let mut s: HashSet<String> = crate::translator::dispatch::GROUPED_TOOL_NAMES
            .iter()
            .map(|n| (*n).to_string())
            .collect();
        for def in legacy_tool_definitions() {
            if let Some(n) = def.get("name").and_then(Value::as_str) {
                s.insert(n.to_string());
            }
        }
        s.insert("scene_list_nodes".to_string());
        s.insert("set_node_transform".to_string());
        s
    });
    set.contains(name)
}

/// Enriches every tool schema that accepts `node_id` so strict JSON-Schema MCP clients also see
/// the `node_name` alternative handled centrally by `maybe_resolve_node_name_arg` (`B2`).
fn enrich_node_name_schemas(tools: &mut [Value]) {
    for tool in tools {
        let Some(schema) = tool.get_mut("inputSchema").and_then(Value::as_object_mut) else {
            continue;
        };
        let has_node_id = schema
            .get("properties")
            .and_then(Value::as_object)
            .is_some_and(|p| p.contains_key("node_id"));
        if !has_node_id {
            continue;
        }
        if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            props.entry("node_name".to_string()).or_insert_with(|| {
                serde_json::json!({
                    "type": "string",
                    "description": "Exact node name or unique glob pattern alternative to node_id"
                })
            });
        }
        let remove_required =
            if let Some(req) = schema.get_mut("required").and_then(Value::as_array_mut) {
                req.retain(|v| v.as_str() != Some("node_id"));
                req.is_empty()
            } else {
                false
            };
        if remove_required {
            schema.remove("required");
        }
    }
}

/// Returns `true` when legacy tool `name` supports an optional direct `group_path` argument
/// to target a registered `.tesselstudio` Child Group without requiring `tessel_change` (`DT2`, `#21`).
pub fn supports_direct_group_path_arg(name: &str) -> bool {
    matches!(
        name,
        "pixel_create_canvas"
            | "voxel_create_volume"
            | "voxel_import"
            | "mesh_import"
            | "mesh_sdf_cutout"
            | "mesh_simulate_rope_whip"
            | "scene_add_light"
            | "scene_apply_three_point_lighting"
            | "scene_add_decal"
    ) || name.starts_with("mesh_create_")
}

/// Enriches direct creation tool schemas with optional `group_path` for `.tesselstudio` Child Group
/// targeting (`DT2`, `#21`).
fn enrich_direct_creation_group_path_schemas(tools: &mut [Value]) {
    for tool in tools {
        let Some(name) = tool.get("name").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        if !supports_direct_group_path_arg(&name) {
            continue;
        }
        let Some(props) = tool
            .get_mut("inputSchema")
            .and_then(Value::as_object_mut)
            .and_then(|s| s.get_mut("properties"))
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        props.entry("group_path".to_string()).or_insert_with(|| {
            serde_json::json!({
                "type": "string",
                "description": "Optional registered studio Child Group path ('group-scenes/<main>/<child>') in .tesselstudio workspaces (defaults to parent_node's or selected node's Child Group)"
            })
        });
    }
}

/// Enriches every MCP tool schema with the optional `workspace_id` argument so strict JSON-Schema
/// MCP clients can target an authorized workspace via body/arguments (required in stdio mode)
/// in addition to the `X-Tessel-Workspace-Id` HTTP header (`API-01`).
fn enrich_workspace_id_schemas(tools: &mut [Value]) {
    for tool in tools {
        let Some(props) = tool
            .get_mut("inputSchema")
            .and_then(Value::as_object_mut)
            .and_then(|s| s.get_mut("properties"))
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        props
            .entry("workspace_id".to_string())
            .or_insert_with(|| {
                serde_json::json!({
                    "type": "string",
                    "description": "Optional authorized workspace ID (optional when X-Tessel-Workspace-Id HTTP header is provided)"
                })
            });
    }
}

/// Returns strict MCP `ToolAnnotations` boolean hints (`readOnlyHint`, `destructiveHint`,
/// `idempotentHint`, `openWorldHint`) for any grouped or legacy Tessel MCP tool.
pub fn tool_annotations_for_name(name: &str) -> Value {
    if grouped::grouped_tool_mode(name).is_some() {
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
        return serde_json::json!({
            "readOnlyHint": false,
            "destructiveHint": destructive,
            "idempotentHint": false,
            "openWorldHint": false
        });
    }

    let read_only = matches!(
        name,
        "scene_inspect"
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
            | "voxel_inspect"
            | "voxel_read_voxels"
            | "voxel_sample_slice"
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
            | "character_evaluate_balance"
            | "camera_get"
            | "camera_list_bookmarks"
            | "viewport_get_walkthrough_state"
            | "viewport_screenshot_read_chunk"
            | "project_describe_tiers"
            | "project_prefab_list"
            | "workspace_verify"
            | "workspace_list_files"
    );

    let destructive = !read_only
        && (name.contains("delete")
            || name.contains("remove")
            || name.contains("clear")
            || name.contains("prune")
            || name.contains("reset")
            || name.contains("restore")
            || name.contains("overwrite")
            || name.contains("replace")
            || name.contains("move_file")
            || name.contains("boolean")
            || name.contains("decimate")
            || name.contains("fracture")
            || name.contains("join")
            || name == "project_new"
            || name == "project_open"
            || name == "project_close"
            || name == "project_convert_legacy");

    let idempotent = read_only
        || name.contains("_set_")
        || name.starts_with("camera_")
            && !matches!(name, "camera_orbit" | "camera_pan" | "camera_zoom")
        || matches!(
            name,
            "mesh_project_uvs"
                | "mesh_unwrap_auto"
                | "mesh_normalize_texel_density"
                | "mesh_recalculate_normals"
                | "mesh_clear_texture"
                | "mesh_clear_vertex_weights"
                | "mesh_morph_clear"
                | "viewport_set_shading"
                | "viewport_set_grid"
                | "viewport_set_sky"
                | "viewport_set_preview"
                | "viewport_set_view_renderer"
                | "viewport_walkthrough_teleport"
                | "viewport_solo_group"
                | "viewport_set_section_plane"
                | "character_apply_anatomical_limits"
                | "character_clamp_floor"
                | "project_studio_doctor"
                | "project_reload_linked_modules"
                | "project_localize_module"
                | "scene_scenario"
                | "workspace_mkdir"
        );

    serde_json::json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": false
    })
}

/// Ensures every tool definition carries all four boolean MCP `annotations` hints.
fn enrich_tool_annotations(tools: &mut [Value]) {
    for tool in tools {
        let Some(name) = tool.get("name").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        if let Some(obj) = tool.as_object_mut() {
            obj.entry("annotations".to_string())
                .or_insert_with(|| tool_annotations_for_name(&name));
        }
    }
}

/// Returns all 329 flat legacy tool schemas (retained internally for backward-compatibility
/// validation and parity testing).
pub fn legacy_tool_definitions() -> Vec<Value> {
    let mut tools = Vec::with_capacity(329);
    tools.extend(scene::scene_tools());
    tools.extend(voxel::voxel_tools());
    tools.extend(pixel::pixel_tools());
    tools.extend(mesh::mesh_tools());
    tools.extend(character::character_tools());
    tools.extend(project::project_tools());
    enrich_node_name_schemas(&mut tools);
    enrich_direct_creation_group_path_schemas(&mut tools);
    enrich_workspace_id_schemas(&mut tools);
    enrich_tool_annotations(&mut tools);
    tools
}

/// Single source of truth for public tool schemas shared by both Direct AI and MCP `tools/list`.
/// Exposes the 17 action-dispatched domain tools while all 301 legacy tool names remain
/// transparently callable via `tools/call`, `tessel_change`, and `scene_batch`.
pub fn tool_definitions() -> Vec<Value> {
    let mut tools = grouped::grouped_tool_definitions();
    enrich_node_name_schemas(&mut tools);
    enrich_direct_creation_group_path_schemas(&mut tools);
    enrich_workspace_id_schemas(&mut tools);
    enrich_tool_annotations(&mut tools);
    tools
}

/// Returns only tool definitions belonging to `modes` (when `modes` is empty, returns all tools).
pub fn tool_definitions_for_modes(modes: &[ToolMode]) -> Vec<Value> {
    let all = tool_definitions();
    if modes.is_empty() || ToolMode::ALL.iter().all(|m| modes.contains(m)) {
        return all;
    }
    all.into_iter()
        .filter(|def| {
            def.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| modes.contains(&tool_mode_for_name(n)))
        })
        .collect()
}

/// Applies active [`GroupTypeFile`] polygon-tier filtering and annotations to Layer-1 grouped
/// domain router schemas (`PL-08`, `#17`):
/// - Removes prohibited actions from `mesh_edit`'s `action` enum (e.g. `sculpt_stroke`,
///   `smooth_subdivide`, and morph actions on `low-poly`) and `create_bone_grid` from `character_rig`.
/// - Keeps `sdf_cutout` available on `mesh_edit` across all poly tiers (subject to each tier's
///   `max_triangles` ceiling).
/// - Annotates `mesh_create`, `mesh_edit`, `mesh_material`, and `character_rig` descriptions with
///   active poly tier caps (never pollutes `voxel` or `pixel` domain tools, `DT2`, `#21`).
///   Per-parameter constraints (`max_triangles`, `bridge.mode`, `smooth_subdivide`
///   `iterations`/`levels`) are applied on Layer-2 schemas in [`schema_registry::describe_action`].
pub fn apply_tier_constraints(tools: &mut [Value], tier: GroupTypeFile) {
    if !tier.is_poly() {
        return;
    }
    let max_tris = tier.max_triangles_per_mesh();
    let max_subdiv = tier.max_smooth_subdivide_levels();
    let allow_dense = tier.allows_dense_sculpt_or_smooth_subdivide();
    let allow_morphs = tier.allows_morph_targets();
    let allow_cloth_bone_grid = tier.allows_cloth_bone_grid();
    let tier_label = tier.as_str();

    for tool in tools {
        let Some(name) = tool.get("name").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        if !matches!(
            name.as_str(),
            "mesh_create" | "mesh_edit" | "mesh_material" | "character_rig"
        ) {
            continue;
        }

        let note = match name.as_str() {
            "mesh_create" => {
                format!(" [Active tier: {tier_label} | max_triangles_per_mesh: {max_tris}]")
            }
            "mesh_edit" => {
                if allow_dense {
                    format!(
                        " [Active tier: {tier_label} | max_triangles_per_mesh: {max_tris} | max_smooth_subdivide_levels: {max_subdiv}]"
                    )
                } else {
                    format!(
                        " [Active tier: {tier_label} | max_triangles_per_mesh: {max_tris} | sculpt_stroke/smooth_subdivide/morph/voxel_remesh: disabled]"
                    )
                }
            }
            "mesh_material" => {
                if allow_dense {
                    format!(
                        " [Active tier: {tier_label} | max_triangles_per_mesh: {max_tris} | smooth shading & map baking enabled]"
                    )
                } else {
                    format!(
                        " [Active tier: {tier_label} | max_triangles_per_mesh: {max_tris} | crisp flat/faceted shading recommended]"
                    )
                }
            }
            "character_rig" => {
                if allow_cloth_bone_grid {
                    format!(" [Active tier: {tier_label}]")
                } else {
                    format!(" [Active tier: {tier_label} | create_bone_grid: disabled]")
                }
            }
            _ => continue,
        };

        if let Some(desc) = tool
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string)
        {
            tool["description"] = Value::String(format!("{desc}{note}"));
        }

        let Some(props) = tool
            .get_mut("inputSchema")
            .and_then(Value::as_object_mut)
            .and_then(|s| s.get_mut("properties"))
            .and_then(Value::as_object_mut)
        else {
            continue;
        };

        if name == "mesh_edit" {
            if let Some(action_enum) = props
                .get_mut("action")
                .and_then(Value::as_object_mut)
                .and_then(|a| a.get_mut("enum"))
                .and_then(Value::as_array_mut)
            {
                action_enum.retain(|v| {
                    let Some(act) = v.as_str() else {
                        return true;
                    };
                    if !allow_dense && matches!(act, "sculpt_stroke" | "smooth_subdivide") {
                        return false;
                    }
                    if !allow_morphs
                        && matches!(
                            act,
                            "morph_delta" | "morph_clear" | "morph_set_deltas" | "morph_set_weight"
                        )
                    {
                        return false;
                    }
                    true
                });
            }
        } else if name == "character_rig" && !allow_cloth_bone_grid {
            if let Some(action_enum) = props
                .get_mut("action")
                .and_then(Value::as_object_mut)
                .and_then(|a| a.get_mut("enum"))
                .and_then(Value::as_array_mut)
            {
                action_enum.retain(|v| v.as_str() != Some("create_bone_grid"));
            }
        }
    }
}

/// Returns tool definitions filtered by `modes` and optionally constrained/annotated for an
/// active standalone [`GroupTypeFile`] tier (`PL-08`).
pub fn tool_definitions_for_modes_and_tier(
    modes: &[ToolMode],
    tier: Option<GroupTypeFile>,
) -> Vec<Value> {
    let mut tools = tool_definitions_for_modes(modes);
    if let Some(t) = tier {
        apply_tier_constraints(&mut tools, t);
    }
    tools
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use serde_json::json;
    use tessel_core::{HistoryStack, SceneState};

    use super::tool_definitions;
    use crate::error::AiError;
    use crate::mcp::dispatch_mcp_message;
    use crate::translator::execute_tool_call;

    #[test]
    fn tool_definitions_has_17_grouped_and_299_legacy_unique_tools() {
        let defs = tool_definitions();
        assert_eq!(defs.len(), 17);
        let names: HashSet<&str> = defs
            .iter()
            .filter_map(|d| d.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(names.len(), defs.len());
        // Blind ID security invariant: workspace_list must never exist.
        assert!(!names.contains("workspace_list"));

        let legacy_defs = super::legacy_tool_definitions();
        assert_eq!(legacy_defs.len(), 329);
        let legacy_names: HashSet<&str> = legacy_defs
            .iter()
            .filter_map(|d| d.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(legacy_names.len(), legacy_defs.len());
        assert!(!legacy_names.contains("workspace_list"));
    }

    #[test]
    fn mcp_schema_to_handler_parity_for_all_tools() {
        let defs = tool_definitions();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_j3_parity_test");

        // Verify tools/list returns exact parity with tool_definitions()
        let list_resp = dispatch_mcp_message(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("tools/list must reply");
        let listed = list_resp["result"]["tools"]
            .as_array()
            .expect("tools array");
        assert_eq!(listed.len(), defs.len());

        for def in &defs {
            let name = def["name"]
                .as_str()
                .expect("every tool definition must have a string name");
            let desc = def["description"]
                .as_str()
                .expect("every tool definition must have a description");
            assert!(
                !desc.trim().is_empty(),
                "tool '{name}' has empty description"
            );
            let schema = &def["inputSchema"];
            assert_eq!(
                schema["type"].as_str(),
                Some("object"),
                "tool '{name}' inputSchema.type must be 'object'"
            );
            let props = schema["properties"]
                .as_object()
                .unwrap_or_else(|| panic!("tool '{name}' missing inputSchema.properties object"));
            if let Some(req) = schema.get("required").and_then(|v| v.as_array()) {
                for r in req {
                    let key = r
                        .as_str()
                        .unwrap_or_else(|| panic!("tool '{name}' non-string required entry"));
                    assert!(
                        props.contains_key(key),
                        "tool '{name}' required key '{key}' is missing from inputSchema.properties"
                    );
                }
            }

            // Every defined tool must be recognized by execute_tool_call (never UnknownTool).
            let mut local_scene = SceneState::new();
            let mut local_history = HistoryStack::new();
            let res = execute_tool_call(
                name,
                &json!({}),
                &mut local_scene,
                &mut local_history,
                &export_dir,
            );
            assert!(
                !matches!(res, Err(AiError::UnknownTool(_))),
                "tool '{name}' is listed in tool_definitions() but returned UnknownTool in translator"
            );
        }
    }

    #[test]
    fn phase_l_and_m_mcp_tools_roundtrip_and_undo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_lm_roundtrip_test");

        // Create cube mesh
        let created = execute_tool_call(
            "mesh_create_primitive",
            &json!({"name": "SculptHead", "kind": "cube", "size": 1.0}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create cube");
        let node_id = created["node_id"].as_u64().expect("node_id");

        // L2: mesh_set_npr_slot (tune params + reject bad type)
        let bad_npr = execute_tool_call(
            "mesh_set_npr_slot",
            &json!({"node_id": node_id, "slot": "matcap", "matcap_strength": "bad"}),
            &mut scene,
            &mut history,
            &export_dir,
        );
        assert!(bad_npr.is_err());

        let npr_ok = execute_tool_call(
            "mesh_set_npr_slot",
            &json!({
                "node_id": node_id,
                "slot": "face_sdf",
                "matcap_strength": 0.4,
                "hatching_scale": 3.0,
                "face_sdf_light_override": [0.5, 0.2, 0.8]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_set_npr_slot");
        assert_eq!(npr_ok["ok"], json!(true));
        let mat = scene.lowpoly_meshes[&tessel_core::NodeId(node_id)].material;
        assert!((mat.matcap_strength - 0.4).abs() < 1e-4);
        assert!((mat.hatching_scale - 3.0).abs() < 1e-4);
        assert!(mat.face_sdf_light_override.is_some());

        // M1: mesh_set_uv_seams + unwrap + mesh_normalize_texel_density + undo
        let seam_res = execute_tool_call(
            "mesh_set_uv_seams",
            &json!({"node_id": node_id, "edges": [[0, 1], [1, 2]], "replace": true, "unwrap": true}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_set_uv_seams");
        assert_eq!(seam_res["seam_count"], json!(2));

        let td_res = execute_tool_call(
            "mesh_normalize_texel_density",
            &json!({"node_id": node_id, "texture_size": 256, "padding_uv": 0.01}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_normalize_texel_density");
        assert_eq!(td_res["ok"], json!(true));

        // M2: mesh_sculpt_stroke + undo restores exact vertices
        let verts_before = scene.lowpoly_meshes[&tessel_core::NodeId(node_id)]
            .vertices
            .clone();
        let sculpt_res = execute_tool_call(
            "mesh_sculpt_stroke",
            &json!({
                "node_id": node_id,
                "brush": "inflate",
                "center": [0.5, 0.5, 0.5],
                "radius": 0.8,
                "strength": 0.5,
                "mirror_x": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_sculpt_stroke");
        assert_eq!(sculpt_res["ok"], json!(true));
        assert_ne!(
            scene.lowpoly_meshes[&tessel_core::NodeId(node_id)].vertices,
            verts_before
        );

        history.undo(&mut scene).expect("undo sculpt stroke");
        assert_eq!(
            scene.lowpoly_meshes[&tessel_core::NodeId(node_id)].vertices,
            verts_before
        );
    }

    #[test]
    fn g1_character_set_node_skinned_roundtrip_and_inspect_weights() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_g1_skinned_test");

        let created = execute_tool_call(
            "mesh_create_primitive",
            &json!({"name": "Ground", "kind": "cube", "size": 2.0}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create ground mesh");
        let node_id = created["node_id"].as_u64().expect("node_id");
        execute_tool_call(
            "character_apply_biped_rig",
            &json!({"preset": "starter"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply biped rig");

        let set_false = execute_tool_call(
            "character_set_node_skinned",
            &json!({"node_id": node_id, "skinned": false}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("set skinned=false");
        assert_eq!(set_false["ok"], json!(true));
        assert_eq!(set_false["skinned"], json!(false));

        let inspected = execute_tool_call(
            "character_inspect_weights",
            &json!({"node_id": node_id}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("inspect weights");
        assert_eq!(inspected["skinned"], json!(false));
        assert_eq!(inspected["influences"], json!([]));

        history.undo(&mut scene).expect("undo set_node_skinned");
        assert!(scene
            .character_rig
            .as_ref()
            .unwrap()
            .should_skin_node(tessel_core::NodeId(node_id)));

        // Validation guards: node_id=0 and nonexistent/invalid node_id must return InvalidArguments.
        assert!(matches!(
            execute_tool_call(
                "character_set_node_skinned",
                &json!({"node_id": 0, "skinned": false}),
                &mut scene,
                &mut history,
                &export_dir,
            ),
            Err(AiError::InvalidArguments(_))
        ));
        assert!(matches!(
            execute_tool_call(
                "character_inspect_weights",
                &json!({"node_id": 99999}),
                &mut scene,
                &mut history,
                &export_dir,
            ),
            Err(AiError::InvalidArguments(_))
        ));
        assert!(matches!(
            execute_tool_call(
                "character_inspect_weights",
                &json!({"node_id": "bad", "point": [0.0, 1.0, 0.0]}),
                &mut scene,
                &mut history,
                &export_dir,
            ),
            Err(AiError::InvalidArguments(_))
        ));

        // All bones deform=false should report skinned=false & empty influences instead of "has no bones".
        if let Some(rig) = scene.character_rig.as_mut() {
            for b in &mut rig.bones {
                b.deform = false;
            }
        }
        let non_deform_res = execute_tool_call(
            "character_inspect_weights",
            &json!({"node_id": node_id}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("inspect weights on all-non-deform rig");
        assert_eq!(non_deform_res["skinned"], json!(false));
        assert_eq!(non_deform_res["influences"], json!([]));
    }

    #[test]
    fn g3_character_export_and_import_rig_mcp_roundtrip_undo_and_path_guard() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_g3_rig_io_mcp_test");
        let _ = std::fs::remove_dir_all(&export_dir);
        std::fs::create_dir_all(&export_dir).unwrap();

        // Create static terrain mesh (unrigged) + humanoid rig
        let ground = execute_tool_call(
            "mesh_create_primitive",
            &json!({"name": "Ground", "kind": "cube", "size": 2.0}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create ground");
        let ground_id = ground["node_id"].as_u64().unwrap();
        execute_tool_call(
            "character_apply_biped_rig",
            &json!({"preset": "humanoid"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply humanoid rig");
        execute_tool_call(
            "character_set_node_skinned",
            &json!({"node_id": ground_id, "skinned": false}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("opt ground out");

        // Export standalone .tesselrig.json
        let exp = execute_tool_call(
            "character_export_rig",
            &json!({"filename": "hero.tesselrig.json", "name": "HeroHumanoid"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("export rig json");
        assert_eq!(exp["ok"], json!(true));
        assert_eq!(exp["bone_count"], json!(19));

        // Path traversal, non-json extension, and directory-root targets (even on fresh dir) must be blocked
        assert!(execute_tool_call(
            "character_export_rig",
            &json!({"filename": "../evil.tesselrig.json"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "character_export_rig",
            &json!({"filename": "."}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "character_export_rig",
            &json!({"filename": "hero.glb"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        let fresh_export_dir = export_dir.join("nonexistent_subdir");
        assert!(execute_tool_call(
            "character_export_rig",
            &json!({"filename": "."}),
            &mut scene,
            &mut history,
            &fresh_export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "character_import_rig",
            &json!({"filename": "../evil.tesselrig.json"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // Switch to 7-bone starter rig, then import the 19-bone template back via MCP
        execute_tool_call(
            "character_apply_biped_rig",
            &json!({"preset": "starter"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply starter rig");
        assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 7);

        let imp = execute_tool_call(
            "character_import_rig",
            &json!({"filename": "hero.tesselrig.json"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("import rig json");
        assert_eq!(imp["ok"], json!(true));
        assert_eq!(imp["bone_count"], json!(19));
        assert!(!scene
            .character_rig
            .as_ref()
            .unwrap()
            .should_skin_node(tessel_core::NodeId(ground_id)));

        // Undo reverts imported 19-bone rig back to 7-bone starter rig
        history.undo(&mut scene).expect("undo import rig");
        assert_eq!(scene.character_rig.as_ref().unwrap().bones.len(), 7);

        // Also test importing skeleton from exported .glb
        execute_tool_call(
            "character_set_node_skinned",
            &json!({"node_id": ground_id, "skinned": true}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("re-enable ground skinning for glb");
        execute_tool_call(
            "project_export",
            &json!({"filename": "hero.glb", "format": "glb"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("export glb");
        let imp_glb = execute_tool_call(
            "character_import_rig",
            &json!({"filename": "hero.glb"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("import glb rig");
        assert_eq!(imp_glb["ok"], json!(true));
        assert_eq!(imp_glb["bone_count"], json!(7));

        let _ = std::fs::remove_dir_all(&export_dir);
    }

    #[test]
    fn h4a_mcp_hdr_post_process_materials_validation_and_headless_parity() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_h4a_hdr_mcp_test");
        let _ = std::fs::remove_dir_all(&export_dir);
        std::fs::create_dir_all(&export_dir).unwrap();

        // 1. palette_set_color supports emissive (0..=20), transmission (0..=1), ior (1..=2.5)
        // and rejects out-of-range values strictly.
        for bad in [
            json!({"palette_index": 20, "hex": "#66DDFF", "emissive": 25.0}),
            json!({"palette_index": 20, "hex": "#66DDFF", "transmission": 1.2}),
            json!({"palette_index": 20, "hex": "#66DDFF", "ior": 0.8}),
            json!({"palette_index": 20, "hex": "#66DDFF", "ior": 3.0}),
            json!({"palette_index": 20, "hex": "#66DDFF", "transmission": "glass"}),
        ] {
            assert!(
                matches!(
                    execute_tool_call(
                        "palette_set_color",
                        &bad,
                        &mut scene,
                        &mut history,
                        &export_dir
                    ),
                    Err(AiError::InvalidArguments(_))
                ),
                "expected InvalidArguments for {bad}"
            );
        }

        let pal_res = execute_tool_call(
            "palette_set_color",
            &json!({
                "palette_index": 20,
                "name": "CrystalNeon",
                "hex": "#66DDFF",
                "roughness": 0.15,
                "metallic": 0.1,
                "emissive": 8.0,
                "transmission": 0.85,
                "ior": 1.48
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("palette_set_color with H4a params");
        assert_eq!(pal_res["ok"], json!(true));
        assert!((pal_res["transmission"].as_f64().unwrap() - 0.85).abs() < 1e-4);
        assert!((pal_res["ior"].as_f64().unwrap() - 1.48).abs() < 1e-4);

        let pal_summary = crate::translator::palette_summary_json(&scene);
        let slot20 = pal_summary["colors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["index"] == json!(20))
            .expect("palette slot 20 in summary");
        assert!((slot20["transmission"].as_f64().unwrap() - 0.85).abs() < 1e-4);
        assert!((slot20["ior"].as_f64().unwrap() - 1.48).abs() < 1e-4);
        assert!((slot20["emissive"].as_f64().unwrap() - 8.0).abs() < 1e-4);

        // 2. mesh_set_material supports emissive_intensity, transmission, ior with strict bounds.
        let created = execute_tool_call(
            "mesh_create_primitive",
            &json!({"name": "Prism", "kind": "cube", "size": 1.0}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create cube");
        let mesh_id = created["node_id"].as_u64().unwrap();

        for bad in [
            json!({"node_id": mesh_id, "emissive_intensity": -0.5}),
            json!({"node_id": mesh_id, "emissive_intensity": 25.0}),
            json!({"node_id": mesh_id, "transmission": -0.1}),
            json!({"node_id": mesh_id, "ior": 0.9}),
            json!({"node_id": mesh_id, "ior": 2.9}),
        ] {
            assert!(
                matches!(
                    execute_tool_call(
                        "mesh_set_material",
                        &bad,
                        &mut scene,
                        &mut history,
                        &export_dir
                    ),
                    Err(AiError::InvalidArguments(_))
                ),
                "expected InvalidArguments for {bad}"
            );
        }

        let mat_res = execute_tool_call(
            "mesh_set_material",
            &json!({
                "node_id": mesh_id,
                "emissive": [0.2, 0.8, 1.0],
                "emissive_intensity": 6.5,
                "transmission": 0.8,
                "ior": 1.52
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_set_material with H4a params");
        assert!((mat_res["emissive_intensity"].as_f64().unwrap() - 6.5).abs() < 1e-4);
        assert!((mat_res["transmission"].as_f64().unwrap() - 0.8).abs() < 1e-4);
        assert!((mat_res["ior"].as_f64().unwrap() - 1.52).abs() < 1e-4);

        // 3. scene_set_post_process validates ranges, exposes status in scene_summary_json, and undoes.
        for bad in [
            json!({"exposure": 0.0}),
            json!({"exposure": 10.0}),
            json!({"bloom_intensity": -1.0}),
            json!({"fog_color": [1.5, 0.0, 0.0]}),
            json!({"fog_density": 2.0}),
            json!({"bloom_enabled": "yes"}),
            json!({"ssao_enabled": "on"}),
            json!({"ssao_radius": 0.01}),
            json!({"ssao_radius": 9.0}),
            json!({"ssao_intensity": -0.5}),
            json!({"ssao_intensity": 5.0}),
            json!({"ssao_bias": -0.1}),
            json!({"ssao_bias": 1.0}),
            json!({"contrast": 0.1}),
            json!({"contrast": 3.0}),
            json!({"saturation": -0.1}),
            json!({"saturation": 3.0}),
            json!({"shadow_tint": [1.5, 0.5, 0.5]}),
            json!({"highlight_tint": [-0.2, 1.0, 1.0]}),
            json!({"vignette_strength": -0.1}),
            json!({"vignette_strength": 1.5}),
            json!({"dof_enabled": "yes"}),
            json!({"dof_focus_distance": 0.01}),
            json!({"dof_focus_distance": 900.0}),
            json!({"dof_aperture": -0.1}),
            json!({"dof_aperture": 1.5}),
        ] {
            assert!(
                matches!(
                    execute_tool_call(
                        "scene_set_post_process",
                        &bad,
                        &mut scene,
                        &mut history,
                        &export_dir
                    ),
                    Err(AiError::InvalidArguments(_))
                ),
                "expected InvalidArguments for {bad}"
            );
        }

        let pp_res = execute_tool_call(
            "scene_set_post_process",
            &json!({
                "ssao_enabled": true,
                "ssao_radius": 0.85,
                "ssao_intensity": 1.5,
                "ssao_bias": 0.03,
                "bloom_enabled": true,
                "bloom_threshold": 0.9,
                "bloom_intensity": 0.8,
                "exposure": 1.2,
                "aces_enabled": true,
                "contrast": 1.25,
                "saturation": 1.35,
                "shadow_tint": [0.82, 0.90, 1.0],
                "highlight_tint": [1.0, 0.92, 0.80],
                "vignette_strength": 0.4,
                "dof_enabled": true,
                "dof_focus_distance": 12.0,
                "dof_aperture": 0.55,
                "fog_enabled": true,
                "fog_color": [0.1, 0.15, 0.2],
                "fog_density": 0.03,
                "fog_start": 3.0,
                "fog_height_falloff": 0.3
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_post_process");
        assert_eq!(pp_res["ok"], json!(true));
        let summary = crate::translator::scene_summary_json(&scene);
        assert_eq!(summary["post_process"]["ssao_enabled"], json!(true));
        assert!((summary["post_process"]["ssao_radius"].as_f64().unwrap() - 0.85).abs() < 1e-4);
        assert!((summary["post_process"]["ssao_intensity"].as_f64().unwrap() - 1.5).abs() < 1e-4);
        assert!((summary["post_process"]["ssao_bias"].as_f64().unwrap() - 0.03).abs() < 1e-4);
        assert_eq!(summary["post_process"]["bloom_enabled"], json!(true));
        assert_eq!(summary["post_process"]["fog_enabled"], json!(true));
        assert!((summary["post_process"]["exposure"].as_f64().unwrap() - 1.2).abs() < 1e-4);
        assert!((summary["post_process"]["contrast"].as_f64().unwrap() - 1.25).abs() < 1e-4);
        assert!((summary["post_process"]["saturation"].as_f64().unwrap() - 1.35).abs() < 1e-4);
        assert!(
            (summary["post_process"]["vignette_strength"]
                .as_f64()
                .unwrap()
                - 0.4)
                .abs()
                < 1e-4
        );
        assert_eq!(summary["post_process"]["dof_enabled"], json!(true));
        assert!(
            (summary["post_process"]["dof_focus_distance"]
                .as_f64()
                .unwrap()
                - 12.0)
                .abs()
                < 1e-4
        );
        assert!((summary["post_process"]["dof_aperture"].as_f64().unwrap() - 0.55).abs() < 1e-4);

        history.undo(&mut scene).expect("undo post_process");
        assert!(!scene.post_process.ssao_enabled);
        assert!(!scene.post_process.dof_enabled);
        assert!((scene.post_process.contrast - 1.0).abs() < 1e-6);
        assert!((scene.post_process.vignette_strength - 0.0).abs() < 1e-6);
        assert!(!scene.post_process.bloom_enabled);
        assert!(!scene.post_process.fog_enabled);

        // 3a. C2d scene_set_environment reflection probe & planar reflection validation + roundtrip + undo.
        for bad_env in [
            json!({"reflection_probe_enabled": "yes"}),
            json!({"reflection_probe_intensity": -0.1}),
            json!({"reflection_probe_intensity": 5.0}),
            json!({"planar_reflection_enabled": 1}),
            json!({"planar_reflection_height": 2000.0}),
            json!({"planar_reflection_intensity": 3.0}),
            json!({"planar_reflection_roughness_cutoff": 0.01}),
            json!({"planar_reflection_roughness_cutoff": 1.5}),
        ] {
            assert!(
                matches!(
                    execute_tool_call(
                        "scene_set_environment",
                        &bad_env,
                        &mut scene,
                        &mut history,
                        &export_dir
                    ),
                    Err(AiError::InvalidArguments(_))
                ),
                "expected InvalidArguments for {bad_env}"
            );
        }
        let env_refl_res = execute_tool_call(
            "scene_set_environment",
            &json!({
                "reflection_probe_enabled": true,
                "reflection_probe_intensity": 1.4,
                "planar_reflection_enabled": true,
                "planar_reflection_height": 0.25,
                "planar_reflection_intensity": 1.1,
                "planar_reflection_roughness_cutoff": 0.35
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_environment reflections");
        assert_eq!(env_refl_res["ok"], json!(true));
        assert!(scene.environment.reflection_probe_enabled);
        assert!((scene.environment.reflection_probe_intensity - 1.4).abs() < 1e-5);
        assert!(scene.environment.planar_reflection_enabled);
        assert!((scene.environment.planar_reflection_height - 0.25).abs() < 1e-5);
        assert!((scene.environment.planar_reflection_intensity - 1.1).abs() < 1e-5);
        assert!((scene.environment.planar_reflection_roughness_cutoff - 0.35).abs() < 1e-5);
        history.undo(&mut scene).expect("undo env reflections");
        assert!(!scene.environment.planar_reflection_enabled);

        // 3b. S1 MCP parity tools: scene_set_sumie_settings, character_rename_bone,
        // character_reparent_bone, and project_new.
        let sumie_res = execute_tool_call(
            "scene_set_sumie_settings",
            &json!({
                "outline_width": 0.03,
                "paper_grain": 0.12,
                "ink_rim_strength": 0.75,
                "specular_strength": 0.35,
                "ink_color": [0.1, 0.2, 0.3]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_sumie_settings");
        assert_eq!(sumie_res["ok"], json!(true));
        let sumie_summary = crate::translator::scene_summary_json(&scene);
        assert!((sumie_summary["sumie"]["outline_width"].as_f64().unwrap() - 0.03).abs() < 1e-5);
        history.undo(&mut scene).expect("undo sumie");
        assert_eq!(scene.sumie, tessel_core::SumieSettings::default());

        // Bone rename + reparent via MCP.
        execute_tool_call(
            "character_add_bone",
            &json!({ "name": "Root", "position": [0.0, 0.0, 0.0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("add root bone");
        execute_tool_call(
            "character_add_bone",
            &json!({ "name": "Child", "position": [0.0, 1.0, 0.0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("add child bone");
        execute_tool_call(
            "character_rename_bone",
            &json!({ "bone_id": 1, "name": "Spine" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("rename bone");
        execute_tool_call(
            "character_reparent_bone",
            &json!({ "bone_id": 1, "parent_bone_id": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("reparent bone");
        let rig = scene.character_rig.as_ref().unwrap();
        assert_eq!(rig.bones[1].name, "Spine");
        assert_eq!(rig.bones[1].parent, Some(tessel_core::BoneId(0)));

        // project_new resets scene and undo history.
        let mut tmp_scene = scene.clone();
        let mut tmp_hist = HistoryStack::new();
        let new_res = execute_tool_call(
            "project_new",
            &json!({ "mode": "lowpoly" }),
            &mut tmp_scene,
            &mut tmp_hist,
            &export_dir,
        )
        .expect("project_new");
        assert_eq!(new_res["ok"], json!(true));
        assert_eq!(tmp_scene.active_mode, tessel_core::AppMode::Poly);
        assert!(tmp_scene.nodes.is_empty());
        assert!(crate::direct::is_destructive_or_file_write_tool(
            "project_new"
        ));

        // 4. Headless PNG / GIF parity check across PBR HDR, NprSumie bypass, and Pixel bypass.
        #[cfg(feature = "gpu-render")]
        if let Ok(mut renderer) = crate::headless::HeadlessRenderer::new(64, 64) {
            let cam = crate::headless::screenshot_camera(&json!({"distance": 2.5})).unwrap();

            // PBR HDR with Bloom + Glass + Fog produces a valid PNG.
            scene.active_mode = tessel_core::AppMode::Poly;
            scene.shading_mode = tessel_core::ViewportShadingMode::Pbr;
            scene.post_process.bloom_enabled = true;
            scene.post_process.fog_enabled = true;
            let pbr_png = renderer
                .render_png(&scene, &cam, 64, 64, true)
                .expect("headless HDR PBR PNG");
            assert!(pbr_png.starts_with(b"\x89PNG\r\n\x1a\n"));

            // Turntable GIF (2 frames) succeeds over the HDR pipeline.
            let gif_args = crate::headless::parse_turntable_args(
                &export_dir,
                &json!({
                    "filename": "hdr_turntable.gif",
                    "frames": 4,
                    "width": 64,
                    "height": 64
                }),
            )
            .expect("parse turntable args");
            let gif_res = renderer
                .render_turntable_gif(&scene, &gif_args)
                .expect("headless HDR turntable GIF");
            assert_eq!(gif_res["frames"], json!(4));
            assert!(export_dir.join("hdr_turntable.gif").exists());

            // NPR Sumi-e mode bypasses Bloom & Exposure bit-identically.
            scene.shading_mode = tessel_core::ViewportShadingMode::NprSumie;
            scene.post_process.bloom_enabled = false;
            scene.post_process.exposure = 1.0;
            let npr_a = renderer.render_png(&scene, &cam, 64, 64, true).unwrap();
            scene.post_process.bloom_enabled = true;
            scene.post_process.exposure = 3.0;
            let npr_b = renderer.render_png(&scene, &cam, 64, 64, true).unwrap();
            assert_eq!(
                npr_a, npr_b,
                "headless NPR Sumi-e must bypass HDR post-process"
            );

            // Pixel 2D mode bypasses 3D/HDR post-process bit-identically.
            execute_tool_call(
                "pixel_create_canvas",
                &json!({"name": "Sprite", "width": 16, "height": 16}),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .expect("create pixel canvas");
            scene.active_mode = tessel_core::AppMode::Pixel;
            scene.post_process.bloom_enabled = false;
            scene.post_process.exposure = 1.0;
            let px_a = renderer.render_png(&scene, &cam, 64, 64, true).unwrap();
            scene.post_process.bloom_enabled = true;
            scene.post_process.exposure = 4.0;
            let px_b = renderer.render_png(&scene, &cam, 64, 64, true).unwrap();
            assert_eq!(
                px_a, px_b,
                "headless Pixel mode must bypass HDR post-process"
            );
        }

        let _ = std::fs::remove_dir_all(&export_dir);
    }

    #[test]
    fn s1_mcp_tools_validation_and_edge_cases() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_s1_edge_cases_test");

        // scene_set_sumie_settings: reject bad types and out-of-range values
        for bad in [
            json!({ "reset": "yes" }),
            json!({ "outline_width": 0.5 }),
            json!({ "outline_width": -0.01 }),
            json!({ "paper_grain": 0.5 }),
            json!({ "ink_rim_strength": 1.5 }),
            json!({ "specular_strength": 0.9 }),
            json!({ "ink_color": [0.1, 0.2] }),
            json!({ "ink_color": [0.1, 0.2, 1.5] }),
            json!({ "ink_color": [0.1, "bad", 0.3] }),
        ] {
            assert!(
                execute_tool_call(
                    "scene_set_sumie_settings",
                    &bad,
                    &mut scene,
                    &mut history,
                    &export_dir
                )
                .is_err(),
                "scene_set_sumie_settings must reject {bad}"
            );
        }

        // scene_set_sumie_settings: reset=true combined with partial override
        execute_tool_call(
            "scene_set_sumie_settings",
            &json!({ "outline_width": 0.05, "paper_grain": 0.2 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("set sumie");
        execute_tool_call(
            "scene_set_sumie_settings",
            &json!({ "reset": true, "paper_grain": 0.1 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("reset + override sumie");
        assert!(
            (scene.sumie.outline_width - tessel_core::SumieSettings::default().outline_width).abs()
                < 1e-6
        );
        assert!((scene.sumie.paper_grain - 0.1).abs() < 1e-6);

        // character_rename_bone: missing rig, empty/whitespace, trimmed response parity
        assert!(execute_tool_call(
            "character_rename_bone",
            &json!({ "bone_id": 0, "name": "Root" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        execute_tool_call(
            "character_add_bone",
            &json!({ "name": "Root", "position": [0.0, 0.0, 0.0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("add root");
        execute_tool_call(
            "character_add_bone",
            &json!({ "name": "Child", "parent_bone_id": 0, "position": [0.0, 1.0, 0.0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("add child");

        for bad_name in ["", "   "] {
            assert!(execute_tool_call(
                "character_rename_bone",
                &json!({ "bone_id": 1, "name": bad_name }),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .is_err());
        }
        assert!(execute_tool_call(
            "character_rename_bone",
            &json!({ "bone_id": 999, "name": "Ghost" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        let renamed = execute_tool_call(
            "character_rename_bone",
            &json!({ "bone_id": 1, "name": "  Spine  " }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("trimmed rename");
        assert_eq!(renamed["name"], json!("Spine"));
        assert_eq!(scene.character_rig.as_ref().unwrap().bones[1].name, "Spine");

        // character_reparent_bone: self-parent, cycle, invalid parent, reparent to root (null & omitted)
        assert!(execute_tool_call(
            "character_reparent_bone",
            &json!({ "bone_id": 0, "parent_bone_id": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "character_reparent_bone",
            &json!({ "bone_id": 0, "parent_bone_id": 1 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "character_reparent_bone",
            &json!({ "bone_id": 1, "parent_bone_id": 999 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        execute_tool_call(
            "character_reparent_bone",
            &json!({ "bone_id": 1, "parent_bone_id": null }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("reparent to root via null");
        assert_eq!(scene.character_rig.as_ref().unwrap().bones[1].parent, None);
        execute_tool_call(
            "character_reparent_bone",
            &json!({ "bone_id": 1, "parent_bone_id": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("reparent back to 0");
        execute_tool_call(
            "character_reparent_bone",
            &json!({ "bone_id": 1 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("reparent to root via omitted parent_bone_id");
        assert_eq!(scene.character_rig.as_ref().unwrap().bones[1].parent, None);

        // project_new: reject invalid modes, default omitted mode to Voxel
        for bad in [json!({ "mode": "invalid" }), json!({ "mode": 123 })] {
            assert!(
                execute_tool_call("project_new", &bad, &mut scene, &mut history, &export_dir,)
                    .is_err()
            );
        }
        let prev_uid = scene.scene_uid();
        execute_tool_call(
            "project_new",
            &json!({}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("project_new default mode");
        assert_eq!(scene.active_mode, tessel_core::AppMode::Voxel);
        assert_ne!(scene.scene_uid(), prev_uid);
        assert!(scene.nodes.is_empty());
    }

    #[test]
    fn phase_s3_and_s4_mcp_tools_roundtrip_validation_and_undo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_s3_s4_mcp_test");
        let _ = std::fs::remove_dir_all(&export_dir);
        std::fs::create_dir_all(&export_dir).unwrap();

        // S3: scene_set_environment (preset + custom override + undo + reject bad preset)
        assert!(execute_tool_call(
            "scene_set_environment",
            &json!({ "preset": "invalid_preset" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        let env_res = execute_tool_call(
            "scene_set_environment",
            &json!({
                "preset": "washi_paper",
                "sky_zenith_color": [0.9, 0.85, 0.8],
                "ground_shadow_opacity": 0.4
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_environment");
        assert_eq!(env_res["ok"], json!(true));
        assert!((scene.environment.ground_shadow_opacity - 0.4).abs() < 1e-5);
        assert_eq!(scene.environment.sky_zenith_color, [0.9, 0.85, 0.8]);
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.environment,
            tessel_core::EnvironmentSettings::default()
        );

        // S3: viewport_set_grid + undo
        let grid_res = execute_tool_call(
            "viewport_set_grid",
            &json!({
                "show_grid": false,
                "grid_spacing": 2.5,
                "grid_opacity": 0.65,
                "grid_color": [0.4, 0.5, 0.6]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("viewport_set_grid");
        assert_eq!(grid_res["ok"], json!(true));
        assert!(!scene.environment.show_grid);
        assert!((scene.environment.grid_spacing - 2.5).abs() < 1e-5);
        history.undo(&mut scene).unwrap();
        assert!(scene.environment.show_grid);

        // B2: viewport_set_background (modes, studio presets, sky presets, custom colors, reset, undo)
        assert!(execute_tool_call(
            "viewport_set_background",
            &json!({ "mode": "invalid_mode" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "viewport_set_background",
            &json!({ "sky_preset": "midnight" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "viewport_set_background",
            &json!({ "sky_sun_glow": 5.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        for (name, expected) in [
            ("morning", tessel_core::SkyPreset::Morning),
            ("daylight", tessel_core::SkyPreset::Daylight),
            ("afternoon", tessel_core::SkyPreset::Afternoon),
            ("sunset", tessel_core::SkyPreset::Sunset),
            ("night", tessel_core::SkyPreset::Night),
            ("custom", tessel_core::SkyPreset::Custom),
        ] {
            let res = execute_tool_call(
                "viewport_set_background",
                &json!({ "sky_preset": name }),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .expect("viewport_set_background sky_preset");
            assert_eq!(res["ok"], json!(true));
            assert_eq!(
                scene.environment.background_mode,
                tessel_core::ViewportBackgroundMode::Sky
            );
            assert_eq!(scene.environment.sky_preset, expected);
        }

        // Custom sky colors switch sky_preset to Custom and preserve sun glow
        let custom_sky = execute_tool_call(
            "viewport_set_background",
            &json!({
                "mode": "sky",
                "sky_horizon_color": [0.8, 0.5, 0.3],
                "sky_zenith_color": [0.1, 0.2, 0.5],
                "sky_sun_glow": 1.25
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("viewport_set_background custom sky");
        assert_eq!(custom_sky["sky_preset"], json!("custom"));
        assert_eq!(scene.environment.sky_horizon_color, [0.8, 0.5, 0.3]);
        assert_eq!(scene.environment.sky_zenith_color, [0.1, 0.2, 0.5]);
        assert!((scene.environment.sky_sun_glow - 1.25).abs() < 1e-5);

        // Gradient + slate preset + custom secondary_color + undo
        let grad_res = execute_tool_call(
            "viewport_set_background",
            &json!({
                "mode": "gradient",
                "preset": "slate",
                "secondary_color": [0.25, 0.3, 0.4]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("viewport_set_background gradient");
        assert_eq!(grad_res["background_mode"], json!("gradient"));
        assert_eq!(scene.environment.background_color, [0.11, 0.13, 0.17]);
        assert_eq!(
            scene.environment.background_secondary_color,
            [0.25, 0.3, 0.4]
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.environment.background_mode,
            tessel_core::ViewportBackgroundMode::Sky
        );

        // Applying a studio preset while in Sky mode without explicit mode/sky_preset switches to Solid
        // and resets stale sky_preset (F-01 regression).
        execute_tool_call(
            "viewport_set_background",
            &json!({ "preset": "washi_paper" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("viewport_set_background preset from sky");
        assert_eq!(
            scene.environment.background_mode,
            tessel_core::ViewportBackgroundMode::Solid
        );
        assert_eq!(
            scene.environment.sky_preset,
            tessel_core::SkyPreset::Daylight
        );
        history.undo(&mut scene).unwrap();

        // Reset restores background fields without clobbering grid settings
        execute_tool_call(
            "viewport_set_grid",
            &json!({ "show_grid": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        execute_tool_call(
            "viewport_set_background",
            &json!({ "reset": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(
            scene.environment.background_mode,
            tessel_core::ViewportBackgroundMode::Solid
        );
        assert!(!scene.environment.show_grid);
        history.undo(&mut scene).unwrap();
        history.undo(&mut scene).unwrap();

        // B2: scene_set_environment extended fields (background_mode, background_secondary_color, sky_preset, sky_sun_glow)
        let ext_env = execute_tool_call(
            "scene_set_environment",
            &json!({
                "background_mode": "checkerboard",
                "background_color": [0.1, 0.1, 0.1],
                "background_secondary_color": [0.2, 0.2, 0.2],
                "sky_sun_glow": 0.9
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_environment extended");
        assert_eq!(ext_env["ok"], json!(true));
        assert_eq!(
            scene.environment.background_mode,
            tessel_core::ViewportBackgroundMode::Checkerboard
        );
        assert_eq!(
            scene.environment.background_secondary_color,
            [0.2, 0.2, 0.2]
        );
        assert!((scene.environment.sky_sun_glow - 0.9).abs() < 1e-5);
        history.undo(&mut scene).unwrap();

        // S3: extended scene_set_lighting (direction + intensities in 1 atomic undo step)
        assert!(execute_tool_call(
            "scene_set_lighting",
            &json!({ "azimuth_deg": "bad" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        let light_res = execute_tool_call(
            "scene_set_lighting",
            &json!({
                "azimuth_deg": 45.0,
                "elevation_deg": 60.0,
                "shadow_strength": 0.8,
                "key_light_color": [1.0, 0.95, 0.9],
                "key_intensity": 1.3,
                "ambient_intensity": 0.8,
                "fill_intensity": 0.4,
                "rim_intensity": 0.25
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_lighting");
        assert_eq!(light_res["ok"], json!(true));
        assert!((scene.lighting.shadow_strength - 0.8).abs() < 1e-5);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.lighting, tessel_core::LightingSettings::default());

        // S3: extended scene_set_sumie_settings & scene_set_post_process
        assert!(execute_tool_call(
            "scene_set_sumie_settings",
            &json!({ "band_thresholds": [0.7, 0.3] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        execute_tool_call(
            "scene_set_sumie_settings",
            &json!({
                "band_thresholds": [0.2, 0.65],
                "paper_grain_scale": 40.0,
                "ink_rim_power": 3.5,
                "outline_distance_scale": 0.12
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_sumie_settings");
        assert_eq!(scene.sumie.band_thresholds, [0.2, 0.65]);
        assert!((scene.sumie.paper_grain_scale - 40.0).abs() < 1e-5);

        execute_tool_call(
            "scene_set_post_process",
            &json!({
                "bloom_enabled": true,
                "bloom_radius": 2.0,
                "allow_post_process_in_npr": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_post_process");
        assert!((scene.post_process.bloom_radius - 2.0).abs() < 1e-5);
        assert!(scene.post_process.allow_post_process_in_npr);

        // S4: pixel_set_onion_skin (prev/next colors, opacity, range) + pixel_export_sprite_sheet (padding/columns)
        let pix = execute_tool_call(
            "pixel_create_canvas",
            &json!({ "name": "S4Sprite", "width": 8, "height": 8 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("pixel_create_canvas");
        let pix_id = pix["node_id"].as_u64().unwrap();
        execute_tool_call(
            "pixel_add_frame",
            &json!({ "node_id": pix_id }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("pixel_add_frame");
        execute_tool_call(
            "pixel_set_onion_skin",
            &json!({
                "node_id": pix_id,
                "enabled": true,
                "prev_color": [50, 100, 250],
                "next_color": [50, 240, 100],
                "opacity": 0.45,
                "prev_frames": 2,
                "next_frames": 1
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("pixel_set_onion_skin");
        let canvas = &scene.pixel_canvases[&tessel_core::NodeId(pix_id)];
        assert!(canvas.onion_skin);
        assert_eq!(canvas.onion_skin_settings.prev_color, [50, 100, 250]);
        assert_eq!(canvas.onion_skin_settings.next_frames, 1);

        let sheet = execute_tool_call(
            "pixel_export_sprite_sheet",
            &json!({ "node_id": pix_id, "filename": "s4_grid.png", "padding_px": 2, "columns": 1 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("pixel_export_sprite_sheet");
        assert_eq!(sheet["sheet_width"], json!(8));
        assert_eq!(sheet["sheet_height"], json!(18));

        // S4: mesh_sculpt_stroke with falloff + mesh_bake_maps with normal + project_export with options
        let m = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": "S4Mesh", "kind": "cube", "size": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_create_primitive");
        let mid = m["node_id"].as_u64().unwrap();
        execute_tool_call(
            "mesh_sculpt_stroke",
            &json!({
                "node_id": mid,
                "brush": "inflate",
                "falloff": "sharp",
                "center": [0.5, 0.5, 0.5],
                "radius": 0.8,
                "strength": 0.4
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_sculpt_stroke with falloff");

        let bake = execute_tool_call(
            "mesh_bake_maps",
            &json!({
                "node_id": mid,
                "maps": ["ao", "normal"],
                "resolution": 64,
                "samples": 4,
                "attach_ao": true,
                "attach_normal": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_bake_maps with normal");
        assert_eq!(bake["ao_attached"], json!(true));
        assert_eq!(bake["normal_attached"], json!(true));
        assert!(scene.lowpoly_meshes[&tessel_core::NodeId(mid)]
            .normal_map
            .is_some());

        // Regression CRITICAL-2 + H9: 2048px Normal bake attaches cleanly, and bad types are rejected.
        let bake_2k = execute_tool_call(
            "mesh_bake_maps",
            &json!({
                "node_id": mid,
                "maps": ["normal"],
                "resolution": 2048,
                "samples": 4,
                "dilation_px": 2,
                "attach_normal": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("2048px mesh_bake_maps with attach_normal must succeed");
        assert_eq!(bake_2k["normal_attached"], json!(true));
        assert_eq!(
            scene.lowpoly_meshes[&tessel_core::NodeId(mid)]
                .normal_map
                .as_ref()
                .map(|t| t.width),
            Some(2048)
        );
        assert!(execute_tool_call(
            "mesh_bake_maps",
            &json!({ "node_id": mid, "resolution": "2048" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "mesh_bake_maps",
            &json!({ "node_id": mid, "resolution": 99999 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "pixel_set_onion_skin",
            &json!({ "node_id": pix_id, "enabled": null }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        let p_insp = execute_tool_call(
            "pixel_inspect",
            &json!({ "node_id": pix_id }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("pixel_inspect exposes onion_skin_settings");
        assert!(p_insp.get("onion_skin_settings").is_some());

        let exp = execute_tool_call(
            "project_export",
            &json!({
                "filename": "s4_export.glb",
                "format": "glb",
                "custom_scale": 2.0,
                "up_axis": "z_up",
                "pivot": "bottom_center",
                "selected_only": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("project_export with S4 options");
        assert!(exp["file_size_bytes"].as_u64().unwrap() > 0);

        // Backward-compatible serde deserialization of partial legacy S3/S4 structs fills defaults.
        let legacy_pp: tessel_core::PostProcessSettings =
            serde_json::from_str(r#"{"bloom_enabled":true}"#).unwrap();
        assert!((legacy_pp.bloom_radius - 1.0).abs() < 1e-6);
        assert!(!legacy_pp.allow_post_process_in_npr);
        assert!(!legacy_pp.ssao_enabled);
        assert!((legacy_pp.ssao_radius - 0.5).abs() < 1e-6);
        assert!((legacy_pp.ssao_intensity - 1.0).abs() < 1e-6);
        assert!((legacy_pp.ssao_bias - 0.025).abs() < 1e-6);
        assert!((legacy_pp.contrast - 1.0).abs() < 1e-6);
        assert!((legacy_pp.saturation - 1.0).abs() < 1e-6);
        assert_eq!(legacy_pp.shadow_tint, [1.0, 1.0, 1.0]);
        assert_eq!(legacy_pp.highlight_tint, [1.0, 1.0, 1.0]);
        assert!((legacy_pp.vignette_strength - 0.0).abs() < 1e-6);
        assert!(!legacy_pp.dof_enabled);
        assert!((legacy_pp.dof_focus_distance - 8.0).abs() < 1e-6);
        assert!((legacy_pp.dof_aperture - 0.35).abs() < 1e-6);
        let legacy_sumie: tessel_core::SumieSettings =
            serde_json::from_str(r#"{"outline_width":0.02}"#).unwrap();
        assert_eq!(legacy_sumie.band_thresholds, [0.22, 0.58]);
        assert!((legacy_sumie.paper_grain_scale - 24.0).abs() < 1e-6);
        assert!((legacy_sumie.ink_rim_power - 2.8).abs() < 1e-6);
        assert!((legacy_sumie.outline_distance_scale - 0.08).abs() < 1e-6);
        let legacy_env: tessel_core::EnvironmentSettings = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(legacy_env, tessel_core::EnvironmentSettings::default());
        let legacy_light: tessel_core::LightingSettings = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(legacy_light, tessel_core::LightingSettings::default());
        let legacy_onion: tessel_core::OnionSkinSettings = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(legacy_onion, tessel_core::OnionSkinSettings::default());

        let _ = std::fs::remove_dir_all(&export_dir);
    }

    #[test]
    fn phase_s5_character_mcp_parity_and_validation() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_s5_mcp_parity_test");
        let _ = std::fs::remove_dir_all(&export_dir);

        // Apply humanoid rig + mesh prop
        execute_tool_call(
            "character_apply_biped_rig",
            &json!({ "preset": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("humanoid rig");
        let prop = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": "Prop", "kind": "cube", "size": 0.3 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("prop mesh");
        let prop_id = prop["node_id"].as_u64().unwrap();

        // 1. Chain IK with pole_vector + strict validation
        let ik_res = execute_tool_call(
            "character_solve_chain_ik",
            &json!({
                "bone_ids": [0, 1, 2, 3, 4],
                "target": [0.0, 1.4, 0.35],
                "max_iterations": 28,
                "tolerance": 0.002,
                "pole_vector": [0.0, 0.0, 1.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("chain IK with pole_vector");
        assert_eq!(ik_res["solved_bones"], json!(4));
        assert_eq!(ik_res["pole_vector"], json!([0.0, 0.0, 1.0]));
        assert!(execute_tool_call(
            "character_solve_chain_ik",
            &json!({
                "bone_ids": [0, 1, 2],
                "target": [0.0, 1.0, 0.0],
                "max_iterations": 999
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // 2. Bone properties: limits + clear_rotation_limits + physics_collider
        execute_tool_call(
            "character_set_bone_properties",
            &json!({
                "bone_id": 1,
                "min_deg": [-30.0, -45.0, -20.0],
                "max_deg": [30.0, 45.0, 20.0],
                "spring_stiffness": 15.0,
                "spring_damping": 2.5,
                "lod_level": 1,
                "physics_collider": { "shape": "capsule", "radius": 0.12, "height": 0.35 }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("set bone properties with collider");
        let b1 = scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(tessel_core::BoneId(1))
            .unwrap();
        assert!(b1.rotation_limits_deg.is_some());
        assert!(b1.physics_collider.is_some());
        execute_tool_call(
            "character_set_bone_properties",
            &json!({ "bone_id": 1, "clear_rotation_limits": true, "physics_collider": null }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("clear bone limits & collider");
        let b1_after = scene
            .character_rig
            .as_ref()
            .unwrap()
            .bone(tessel_core::BoneId(1))
            .unwrap();
        assert!(b1_after.rotation_limits_deg.is_none());
        assert!(b1_after.physics_collider.is_none());

        // 3. Constraint upsert + remove; Socket upsert + remove; Pose preset save/apply/delete
        execute_tool_call(
            "character_set_constraint",
            &json!({ "name": "HeadLook", "kind": "look_at", "bone_id": 4, "target": [0.0, 1.6, 2.0], "up": [0.0, 1.0, 0.0], "weight": 0.8 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("upsert look_at constraint");
        assert_eq!(scene.character_rig.as_ref().unwrap().constraints.len(), 1);
        execute_tool_call(
            "character_set_constraint",
            &json!({ "name": "HeadLook", "remove": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("remove constraint");
        assert!(scene.character_rig.as_ref().unwrap().constraints.is_empty());

        execute_tool_call(
            "character_set_socket",
            &json!({ "name": "HandGrip", "bone_id": 12, "position": [0.0, -0.05, 0.04], "rotation_deg": [0.0, 90.0, 0.0], "scale": [1.0, 1.0, 1.0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("upsert socket");
        assert_eq!(scene.character_rig.as_ref().unwrap().sockets.len(), 1);
        execute_tool_call(
            "character_set_socket",
            &json!({ "name": "HandGrip", "remove": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("remove socket");
        assert!(scene.character_rig.as_ref().unwrap().sockets.is_empty());

        execute_tool_call(
            "character_pose_preset",
            &json!({ "action": "save", "name": "Guard" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("save pose preset");
        assert!(scene
            .character_rig
            .as_ref()
            .unwrap()
            .pose_library
            .contains_key("Guard"));
        execute_tool_call(
            "character_pose_preset",
            &json!({ "action": "delete", "name": "Guard" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("delete pose preset");
        assert!(!scene
            .character_rig
            .as_ref()
            .unwrap()
            .pose_library
            .contains_key("Guard"));

        // 4. Cloth grid + dynamic cloth wind bake (stiffness, wave_freq, flutter, interpolation)
        execute_tool_call(
            "character_create_bone_grid",
            &json!({ "prefix": "Cape", "cols": 3, "rows": 3, "parent_bone": 2 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create cloth bone grid");
        execute_tool_call(
            "character_bake_cloth_wind",
            &json!({
                "bone_prefix": "Cape",
                "clip_name": "CapeWave",
                "stiffness": 0.35,
                "wave_freq": 2.0,
                "flutter": 1.4,
                "ik_iterations": 16,
                "ik_tolerance": 0.002,
                "interpolation": "ease_in_out",
                "duration_secs": 1.0,
                "fps": 6.0
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("bake cloth wind with S5 params");
        assert!(execute_tool_call(
            "character_bake_cloth_wind",
            &json!({ "bone_prefix": "Cape", "stiffness": 2.5 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // 5. Additive + Override Clip Layers & Bake + Inspect tracks/events
        let layer_res = execute_tool_call(
            "character_set_clip_layer",
            &json!({ "clip_name": "Walk", "bone_prefix": "", "blend_mode": "additive", "weight": 0.5 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("set additive clip layer");
        assert_eq!(layer_res["blend_mode"], json!("additive"));
        assert_eq!(layer_res["weight"], json!(0.5));
        assert!(execute_tool_call(
            "character_set_clip_layer",
            &json!({ "clip_name": "Walk", "weight": 1.5 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        execute_tool_call(
            "character_set_visibility_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.5, "visible": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("vis key");
        execute_tool_call(
            "character_set_parent_switch_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.25, "bone_id": 12 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("parent switch key");
        execute_tool_call(
            "scene_set_node_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.4, "translation": [0.0, 0.5, 0.0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("node transform key");
        execute_tool_call(
            "character_add_event",
            &json!({ "clip_index": 0, "time_secs": 0.6, "name": "FootstepL", "payload": "dirt" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("event key");

        let insp = execute_tool_call(
            "character_inspect_clip",
            &json!({ "clip_index": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("inspect clip with S5 tracks");
        assert_eq!(insp["visibility_tracks"].as_array().unwrap().len(), 1);
        assert_eq!(insp["parent_switch_tracks"].as_array().unwrap().len(), 1);
        assert_eq!(insp["events"].as_array().unwrap().len(), 1);
        let scene_insp = execute_tool_call(
            "scene_inspect_clip",
            &json!({ "clip_index": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("inspect standalone SceneClip with node_transform_tracks");
        assert_eq!(
            scene_insp["node_transform_tracks"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        // Backward-compatible serde deserialization of legacy S5 structs missing new fields.
        let legacy_cloth: tessel_core::ClothWindParams = serde_json::from_str(
            r#"{
                "clip_name": "Legacy",
                "wind_dir": [0.0, 0.0, -1.0],
                "wind_strength": 0.4,
                "gravity": 0.1,
                "turbulence": 0.2,
                "duration_secs": 1.0,
                "fps": 6.0
            }"#,
        )
        .unwrap();
        assert_eq!(legacy_cloth.stiffness, 0.0);
        assert_eq!(legacy_cloth.wave_freq, 1.0);
        assert_eq!(legacy_cloth.flutter, 1.0);
        assert_eq!(legacy_cloth.ik_iterations, 12);
        assert_eq!(
            legacy_cloth.interpolation,
            tessel_core::KeyframeInterpolation::Linear
        );
        let legacy_layer: tessel_core::ClipLayer =
            serde_json::from_str(r#"{"clip_index": 1, "bone_prefix": "P2_"}"#).unwrap();
        assert_eq!(
            legacy_layer.blend_mode,
            tessel_core::ClipLayerBlendMode::Override
        );
        assert!((legacy_layer.weight - 1.0).abs() < 1e-6);

        let _ = std::fs::remove_dir_all(&export_dir);
    }

    #[test]
    fn audit_s5_mcp_removals_atomicity_scale_and_strict_validation() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_audit_s5_mcp_test");
        let _ = std::fs::remove_dir_all(&export_dir);

        execute_tool_call(
            "character_apply_biped_rig",
            &json!({ "preset": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let prop = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": "Prop", "kind": "cube", "size": 0.4 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let prop_id = prop["node_id"].as_u64().unwrap();

        // 1. Atomic rollback when auto-creating a clip with an invalid target/node_id leaves 0 orphan clips!
        let clips_before = scene.character_rig.as_ref().unwrap().animations.len();
        assert!(execute_tool_call(
            "character_set_visibility_keyframe",
            &json!({ "clip_name": "ShouldNotExist", "node_id": 99999, "time_secs": 0.5, "visible": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations.len(),
            clips_before,
            "failed auto-create visibility keyframe must not leave an orphan clip"
        );
        assert!(execute_tool_call(
            "scene_set_node_keyframe",
            &json!({ "clip_name": "ShouldNotExist2", "node_id": 99999, "time_secs": 0.2 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations.len(),
            clips_before
        );

        // 2. All 4 new S5 removal MCP tools work + undo cleanly
        execute_tool_call(
            "character_set_visibility_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.5, "visible": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        execute_tool_call(
            "character_remove_visibility_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.5 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert!(scene.character_rig.as_ref().unwrap().animations[0]
            .visibility_tracks
            .is_empty());

        execute_tool_call(
            "character_set_parent_switch_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.25, "bone_id": 12 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        execute_tool_call(
            "character_remove_parent_switch_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.25 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert!(scene.character_rig.as_ref().unwrap().animations[0]
            .parent_switch_tracks
            .is_empty());

        execute_tool_call(
            "scene_set_node_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.4, "translation": [0.0, 0.5, 0.0], "interpolation": "ease_out" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let insp = execute_tool_call(
            "scene_inspect_clip",
            &json!({ "clip_index": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert!(insp["node_transform_tracks"][0]["keyframes"][0]
            .get("interpolation")
            .is_some());
        execute_tool_call(
            "scene_remove_node_keyframe",
            &json!({ "clip_index": 0, "node_id": prop_id, "time_secs": 0.4 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert!(scene.scene_animation.clips[0]
            .node_transform_tracks
            .is_empty());

        execute_tool_call(
            "character_add_event",
            &json!({ "clip_index": 0, "time_secs": 0.6, "name": "Hit" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        execute_tool_call(
            "character_remove_event",
            &json!({ "clip_index": 0, "event_index": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert!(scene.character_rig.as_ref().unwrap().animations[0]
            .events
            .is_empty());

        // 3. Snapshot preserves bone scale delta & strict validation rejects wrong types
        execute_tool_call(
            "character_set_bone_scale",
            &json!({ "bone_id": 1, "scale": [1.5, 0.75, 1.25] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        execute_tool_call(
            "character_snapshot_pose_to_keyframe",
            &json!({ "clip_name": "ScaleSnap", "time_secs": 0.0, "bone_ids": [1] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let snap_clip = scene
            .character_rig
            .as_ref()
            .unwrap()
            .animations
            .iter()
            .find(|c| c.name == "ScaleSnap")
            .unwrap();
        assert!((snap_clip.channels[0].keyframes[0].scale.x - 1.5).abs() < 1e-4);

        // Wrong type on bind_node bone_id rejected (no silent unbind)
        assert!(execute_tool_call(
            "character_bind_node",
            &json!({ "node_id": prop_id, "bone_id": "invalid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // Conflicting clear_rotation_limits + min_deg rejected, empty update rejected
        assert!(execute_tool_call(
            "character_set_bone_properties",
            &json!({ "bone_id": 1, "clear_rotation_limits": true, "min_deg": [-10, -10, -10], "max_deg": [10, 10, 10] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "character_set_bone_properties",
            &json!({ "bone_id": 1 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // Duplicate clip creation rejected without overwrite=true, succeeds with overwrite=true
        assert!(execute_tool_call(
            "character_create_clip",
            &json!({ "name": "ScaleSnap", "duration_secs": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        execute_tool_call(
            "character_create_clip",
            &json!({ "name": "ScaleSnap", "duration_secs": 1.5, "overwrite": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();

        // Stepped bake with stepped_fps=null reports actual persisted Some(12.0)
        let stepped = execute_tool_call(
            "character_set_clip_stepped_fps",
            &json!({ "clip_name": "ScaleSnap", "stepped_fps": null, "bake_stepped": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(stepped["stepped_fps"], json!(12.0));

        // Single clip layer remove=true
        execute_tool_call(
            "character_set_clip_layer",
            &json!({ "clip_index": 0, "bone_prefix": "L1", "blend_mode": "additive", "weight": 0.5 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let rm_layer = execute_tool_call(
            "character_set_clip_layer",
            &json!({ "bone_prefix": "L1", "remove": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(rm_layer["removed"], json!(1));
        assert_eq!(rm_layer["layers"], json!(0));

        let _ = std::fs::remove_dir_all(&export_dir);
    }

    #[test]
    fn all_node_id_tools_expose_node_name_and_never_hard_require_node_id() {
        let defs = tool_definitions();
        let mut checked = 0usize;
        for def in &defs {
            let name = def["name"].as_str().unwrap();
            let props = def["inputSchema"]["properties"].as_object().unwrap();
            if props.contains_key("node_id") {
                checked += 1;
                assert!(
                    props.contains_key("node_name"),
                    "tool '{name}' exposes node_id but is missing node_name in inputSchema.properties"
                );
                if let Some(req) = def["inputSchema"]
                    .get("required")
                    .and_then(|v| v.as_array())
                {
                    assert!(
                        !req.iter().any(|r| r.as_str() == Some("node_id")),
                        "tool '{name}' must not hard-require 'node_id' when 'node_name' is accepted"
                    );
                }
            }
        }
        assert!(
            checked >= 10,
            "expected >= 10 grouped node_id tools, got {checked}"
        );

        let legacy_defs = super::legacy_tool_definitions();
        let mut legacy_checked = 0usize;
        for def in &legacy_defs {
            let name = def["name"].as_str().unwrap();
            let props = def["inputSchema"]["properties"].as_object().unwrap();
            if props.contains_key("node_id") {
                legacy_checked += 1;
                assert!(
                    props.contains_key("node_name"),
                    "legacy tool '{name}' exposes node_id but is missing node_name"
                );
            }
        }
        assert!(
            legacy_checked >= 90,
            "expected >= 90 legacy node_id tools, got {legacy_checked}"
        );
    }

    #[test]
    fn b2_parent_node_name_mesh_join_glob_and_a3_draft_mode_mcp_roundtrip() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_b2_a3_roundtrip");

        // 1. scene_create_group with parent_node_name
        let root = execute_tool_call(
            "scene_create_group",
            &json!({ "name": "CityRoot" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let root_id = root["node_id"].as_u64().unwrap();
        let child = execute_tool_call(
            "scene_create_group",
            &json!({ "name": "WallsGroup", "parent_node_name": "CityRoot" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(child["parent_node_id"], json!(root_id));

        // 2. mesh_join with target_node_name and source_node_name glob
        for name in ["Wall_Main", "Wall_Seg1", "Wall_Seg2"] {
            execute_tool_call(
                "mesh_create_primitive",
                &json!({ "name": name, "kind": "cube", "size": 1.0 }),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .unwrap();
        }
        let joined = execute_tool_call(
            "mesh_join",
            &json!({ "target_node_name": "Wall_Main", "source_node_name": "Wall_*" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(joined["joined_sources"], json!(2));
        assert_eq!(joined["faces"], json!(18));

        // 3. viewport_set_shading_mode with draft_mode toggle + undo
        let draft_on = execute_tool_call(
            "viewport_set_shading_mode",
            &json!({ "draft_mode": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(draft_on["draft_mode"], json!(true));
        assert!(scene.draft_mode);
        let inspected = execute_tool_call(
            "scene_inspect",
            &json!({ "include_palette": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(inspected["scene"]["draft_mode"], json!(true));
        history.undo(&mut scene).unwrap();
        assert!(!scene.draft_mode);
    }

    #[test]
    fn b4_viewport_background_mcp_schema_translator_and_undo_redo() {
        let defs = super::legacy_tool_definitions();

        // 1. Verify MCP JSON schema contracts for both `viewport_set_background` and `scene_set_environment`.
        let vp_bg = defs
            .iter()
            .find(|t| t.get("name").and_then(|v| v.as_str()) == Some("viewport_set_background"))
            .expect("viewport_set_background must be registered");
        let vp_props = &vp_bg["inputSchema"]["properties"];
        assert_eq!(
            vp_props["mode"]["enum"],
            json!(["solid", "gradient", "checkerboard", "sky"])
        );
        assert_eq!(
            vp_props["preset"]["enum"],
            json!(["dark_studio", "slate", "neutral_gray", "washi_paper"])
        );
        assert_eq!(
            vp_props["sky_preset"]["enum"],
            json!([
                "morning",
                "daylight",
                "afternoon",
                "sunset",
                "night",
                "custom"
            ])
        );
        for key in [
            "color",
            "secondary_color",
            "sky_horizon_color",
            "sky_zenith_color",
            "sky_sun_glow",
            "reset",
        ] {
            assert!(
                vp_props.get(key).is_some(),
                "viewport_set_background schema missing property '{key}'"
            );
        }

        let scene_env = defs
            .iter()
            .find(|t| t.get("name").and_then(|v| v.as_str()) == Some("scene_set_environment"))
            .expect("scene_set_environment must be registered");
        let env_props = &scene_env["inputSchema"]["properties"];
        assert_eq!(
            env_props["background_mode"]["enum"],
            json!(["solid", "gradient", "checkerboard", "sky"])
        );
        assert_eq!(
            env_props["preset"]["enum"],
            json!(["dark_studio", "slate", "neutral_gray", "washi_paper"])
        );
        assert_eq!(
            env_props["sky_preset"]["enum"],
            json!([
                "morning",
                "daylight",
                "afternoon",
                "sunset",
                "night",
                "custom"
            ])
        );
        for key in [
            "background_color",
            "background_secondary_color",
            "sky_horizon_color",
            "sky_zenith_color",
            "sky_sun_glow",
            "show_ground_shadow",
            "ground_shadow_opacity",
            "pedestal_color",
            "reset",
        ] {
            assert!(
                env_props.get(key).is_some(),
                "scene_set_environment schema missing property '{key}'"
            );
        }

        // 2. Translator coverage: Solid, Gradient, Checkerboard, all SkyPresets, Custom,
        //    legacy `scene_set_environment` compatibility, validation rejections, and Undo/Redo.
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_b4_bg_mcp_test");

        // Invalid RGB lengths / out-of-range values rejected cleanly.
        for bad_args in [
            json!({ "color": [0.1, 0.2] }),
            json!({ "secondary_color": [1.5, 0.0, 0.0] }),
            json!({ "sky_horizon_color": [-0.1, 0.2, 0.3] }),
            json!({ "sky_zenith_color": "blue" }),
            json!({ "preset": "unknown_preset" }),
        ] {
            assert!(
                execute_tool_call(
                    "viewport_set_background",
                    &bad_args,
                    &mut scene,
                    &mut history,
                    &export_dir,
                )
                .is_err(),
                "expected invalid viewport_set_background args to fail: {bad_args}"
            );
        }

        // Solid with custom color
        let solid_res = execute_tool_call(
            "viewport_set_background",
            &json!({ "mode": "solid", "color": [0.2, 0.3, 0.4] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(solid_res["background_mode"], json!("solid"));
        assert_eq!(scene.environment.background_color, [0.2, 0.3, 0.4]);

        // Checkerboard with explicit primary + secondary colors
        let check_res = execute_tool_call(
            "viewport_set_background",
            &json!({
                "mode": "checkerboard",
                "color": [0.15, 0.15, 0.15],
                "secondary_color": [0.85, 0.85, 0.85]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(check_res["background_mode"], json!("checkerboard"));
        assert_eq!(
            scene.environment.background_mode,
            tessel_core::ViewportBackgroundMode::Checkerboard
        );
        assert_eq!(
            scene.environment.background_secondary_color,
            [0.85, 0.85, 0.85]
        );

        // `scene_set_environment` sky_preset + custom override + Undo/Redo
        let env_sunset = execute_tool_call(
            "scene_set_environment",
            &json!({ "sky_preset": "sunset" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(env_sunset["environment"]["background_mode"], json!("sky"));
        assert_eq!(env_sunset["environment"]["sky_preset"], json!("sunset"));
        assert_eq!(
            scene.environment.sky_horizon_color,
            tessel_core::EnvironmentSettings::from_sky_preset(tessel_core::SkyPreset::Sunset)
                .sky_horizon_color
        );

        // Legacy caller using only pre-B2 `scene_set_environment` fields remains backward-compatible.
        let legacy_call = execute_tool_call(
            "scene_set_environment",
            &json!({ "preset": "washi_paper", "show_ground_shadow": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(legacy_call["ok"], json!(true));
        assert_eq!(
            scene.environment.background_mode,
            tessel_core::ViewportBackgroundMode::Solid
        );
        assert!(!scene.environment.show_ground_shadow);
        assert_eq!(
            scene.environment.background_color,
            tessel_core::EnvironmentSettings::washi_paper().background_color
        );
        assert!(
            (scene.environment.sky_sun_glow
                - tessel_core::EnvironmentSettings::washi_paper().sky_sun_glow)
                .abs()
                < 1e-6,
            "applying studio preset after Sunset sky must reset stale sky_sun_glow"
        );

        // Undo & Redo roundtrip restores Sunset sky and then Washi paper again.
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.environment.background_mode,
            tessel_core::ViewportBackgroundMode::Sky
        );
        assert_eq!(scene.environment.sky_preset, tessel_core::SkyPreset::Sunset);
        assert!(scene.environment.show_ground_shadow);

        history.redo(&mut scene).unwrap();
        assert_eq!(
            scene.environment.background_mode,
            tessel_core::ViewportBackgroundMode::Solid
        );
        assert!(!scene.environment.show_ground_shadow);
    }

    #[test]
    fn c1a_ibl_and_hemisphere_mcp_schema_translator_and_undo_redo() {
        let defs = super::legacy_tool_definitions();

        for tool_name in ["scene_set_environment", "scene_set_lookdev"] {
            let def = defs
                .iter()
                .find(|t| t.get("name").and_then(|v| v.as_str()) == Some(tool_name))
                .unwrap_or_else(|| panic!("{tool_name} must be registered"));
            let props = &def["inputSchema"]["properties"];
            for key in [
                "sky_preset",
                "sky_horizon_color",
                "sky_zenith_color",
                "sky_sun_glow",
                "ibl_enabled",
                "ibl_intensity",
                "ibl_rotation_deg",
                "hemisphere_sky_color",
                "hemisphere_ground_color",
                "hemisphere_intensity",
            ] {
                assert!(
                    props.get(key).is_some(),
                    "{tool_name} schema missing C1a property '{key}'"
                );
            }
        }

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_c1a_ibl_hemi_mcp_test");

        // Invalid C1a arguments must fail cleanly without mutating scene or history.
        for bad_args in [
            json!({ "ibl_enabled": "yes" }),
            json!({ "ibl_intensity": 3.5 }),
            json!({ "ibl_intensity": -0.1 }),
            json!({ "ibl_rotation_deg": 400.0 }),
            json!({ "hemisphere_sky_color": [0.1, 0.2] }),
            json!({ "hemisphere_ground_color": [0.0, 1.5, 0.0] }),
            json!({ "hemisphere_intensity": 4.0 }),
            json!({ "sky_preset": "invalid_sky" }),
        ] {
            assert!(
                execute_tool_call(
                    "scene_set_lookdev",
                    &bad_args,
                    &mut scene,
                    &mut history,
                    &export_dir,
                )
                .is_err(),
                "expected invalid scene_set_lookdev args to fail: {bad_args}"
            );
            assert!(
                execute_tool_call(
                    "scene_set_environment",
                    &bad_args,
                    &mut scene,
                    &mut history,
                    &export_dir,
                )
                .is_err(),
                "expected invalid scene_set_environment args to fail: {bad_args}"
            );
        }
        assert!(!history.can_undo());

        // `scene_set_lookdev` atomically sets LookDevPreset + Sky/HDRI IBL + Hemisphere Light.
        let lookdev_res = execute_tool_call(
            "scene_set_lookdev",
            &json!({
                "preset": "sunset",
                "sky_preset": "sunset",
                "ibl_enabled": true,
                "ibl_intensity": 1.35,
                "ibl_rotation_deg": 90.0,
                "hemisphere_sky_color": [0.92, 0.55, 0.38],
                "hemisphere_ground_color": [0.40, 0.24, 0.18],
                "hemisphere_intensity": 1.25
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(lookdev_res["ok"], json!(true));
        assert_eq!(lookdev_res["lookdev_preset"], json!("sunset"));
        assert_eq!(lookdev_res["environment"]["sky_preset"], json!("sunset"));
        assert_eq!(scene.lookdev_preset, tessel_core::LookDevPreset::Sunset);
        assert!(scene.environment.ibl_enabled);
        assert!((scene.environment.ibl_intensity - 1.35).abs() < 1e-6);
        assert!((scene.environment.ibl_rotation_deg - 90.0).abs() < 1e-6);
        assert_eq!(scene.environment.hemisphere_sky_color, [0.92, 0.55, 0.38]);
        assert_eq!(
            scene.environment.hemisphere_ground_color,
            [0.40, 0.24, 0.18]
        );
        assert!((scene.environment.hemisphere_intensity - 1.25).abs() < 1e-6);

        // Single Undo reverts BOTH LookDevPreset and EnvironmentSettings from `scene_set_lookdev`.
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.lookdev_preset, tessel_core::LookDevPreset::Daylight);
        assert_eq!(
            scene.environment,
            tessel_core::EnvironmentSettings::dark_studio()
        );
        history.redo(&mut scene).unwrap();
        assert_eq!(scene.lookdev_preset, tessel_core::LookDevPreset::Sunset);
        assert!((scene.environment.ibl_rotation_deg - 90.0).abs() < 1e-6);

        // `scene_set_environment` overrides IBL & Hemisphere directly and resets stale sunset colors on studio preset.
        let env_res = execute_tool_call(
            "scene_set_environment",
            &json!({
                "ibl_enabled": false,
                "ibl_intensity": 2.2,
                "ibl_rotation_deg": -120.0,
                "hemisphere_sky_color": [0.3, 0.5, 0.9],
                "hemisphere_ground_color": [0.25, 0.2, 0.15],
                "hemisphere_intensity": 0.8
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(env_res["ok"], json!(true));
        assert!(!scene.environment.ibl_enabled);
        assert!((scene.environment.ibl_intensity - 2.2).abs() < 1e-6);
        assert!((scene.environment.ibl_rotation_deg - (-120.0)).abs() < 1e-6);
        assert_eq!(scene.environment.hemisphere_sky_color, [0.3, 0.5, 0.9]);
        assert_eq!(scene.environment.hemisphere_ground_color, [0.25, 0.2, 0.15]);
        assert!((scene.environment.hemisphere_intensity - 0.8).abs() < 1e-6);

        // Switching to a studio preset clears stale sunset/custom hemisphere & IBL intensity.
        execute_tool_call(
            "scene_set_environment",
            &json!({ "preset": "neutral_gray" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let ng = tessel_core::EnvironmentSettings::neutral_gray();
        assert_eq!(
            scene.environment.hemisphere_sky_color,
            ng.hemisphere_sky_color
        );
        assert_eq!(
            scene.environment.hemisphere_ground_color,
            ng.hemisphere_ground_color
        );
        assert!((scene.environment.ibl_intensity - ng.ibl_intensity).abs() < 1e-6);
        assert!((scene.environment.hemisphere_intensity - ng.hemisphere_intensity).abs() < 1e-6);

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.environment.hemisphere_sky_color, [0.3, 0.5, 0.9]);

        // F-01 regression: `viewport_set_background` with `reset: true` after Sunset sky
        // resets stale Sunset hemisphere & IBL intensity back to Dark Studio defaults.
        execute_tool_call(
            "viewport_set_background",
            &json!({ "sky_preset": "sunset" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        execute_tool_call(
            "viewport_set_background",
            &json!({ "reset": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let def = tessel_core::EnvironmentSettings::dark_studio();
        assert_eq!(
            scene.environment.hemisphere_sky_color,
            def.hemisphere_sky_color
        );
        assert_eq!(
            scene.environment.hemisphere_ground_color,
            def.hemisphere_ground_color
        );
        assert!((scene.environment.ibl_intensity - def.ibl_intensity).abs() < 1e-6);
        assert!((scene.environment.hemisphere_intensity - def.hemisphere_intensity).abs() < 1e-6);
    }

    #[test]
    fn c1b_multi_light_mcp_schema_translator_aiming_and_undo_redo() {
        let defs = super::legacy_tool_definitions();
        for tool_name in ["scene_add_light", "scene_update_light", "scene_list_lights"] {
            assert!(
                defs.iter()
                    .any(|t| t.get("name").and_then(|v| v.as_str()) == Some(tool_name)),
                "missing expected C1b MCP tool '{tool_name}'"
            );
        }

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_c1b_multi_light_mcp_test");

        // 1. Add a warm Spot light aimed at origin using `target` + `hex`.
        let add_res = execute_tool_call(
            "scene_add_light",
            &json!({
                "name": "StreetLamp",
                "kind": "spot",
                "position": [0.0, 4.0, 0.0],
                "target": [0.0, 0.0, 0.0],
                "hex": "#ffaa44",
                "intensity": 7.5,
                "range": 16.0,
                "inner_cone_deg": 18.0,
                "outer_cone_deg": 32.0
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(add_res["ok"], json!(true));
        let lamp_id = tessel_core::NodeId(add_res["node_id"].as_u64().unwrap());
        assert_eq!(add_res["kind"], json!("spot"));
        let wdir = add_res["world_direction"].as_array().unwrap();
        assert!(
            (wdir[1].as_f64().unwrap() - (-1.0)).abs() < 1e-4,
            "spot aimed from [0,4,0] to [0,0,0] must point along -Y (got {wdir:?})"
        );
        assert_eq!(
            scene.scene_lights[&lamp_id].kind,
            tessel_core::SceneLightKind::Spot
        );
        assert!((scene.scene_lights[&lamp_id].intensity - 7.5).abs() < 1e-5);

        // 2. Add a Rim light via `direction`.
        let rim_res = execute_tool_call(
            "scene_add_light",
            &json!({
                "name": "BlueRim",
                "kind": "rim",
                "position": [3.0, 2.0, -3.0],
                "direction": [-1.0, 0.0, 1.0],
                "color": [0.2, 0.5, 1.0],
                "intensity": 2.2
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        let rim_id = tessel_core::NodeId(rim_res["node_id"].as_u64().unwrap());
        assert_eq!(
            scene.scene_lights[&rim_id].kind,
            tessel_core::SceneLightKind::Rim
        );

        // 3. `scene_update_light` by `node_name` updates properties + position + visibility atomically (1 Undo step).
        let upd_res = execute_tool_call(
            "scene_update_light",
            &json!({
                "node_name": "StreetLamp",
                "kind": "point",
                "position": [1.0, 3.0, 2.0],
                "intensity": 12.0,
                "range": 22.0,
                "enabled": false,
                "visible": false
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(upd_res["kind"], json!("point"));
        assert_eq!(upd_res["enabled"], json!(false));
        assert_eq!(upd_res["visible"], json!(false));
        assert_eq!(upd_res["active_in_shader"], json!(false));
        assert_eq!(
            scene.scene_lights[&lamp_id].kind,
            tessel_core::SceneLightKind::Point
        );
        assert!(!scene.nodes[&lamp_id].visible);

        // Single Undo reverts light fields, transform, and visibility together.
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.scene_lights[&lamp_id].kind,
            tessel_core::SceneLightKind::Spot
        );
        assert!(scene.scene_lights[&lamp_id].enabled);
        assert!(scene.nodes[&lamp_id].visible);
        assert!((scene.nodes[&lamp_id].transform.translation.y - 4.0).abs() < 1e-5);
        history.redo(&mut scene).unwrap();
        assert_eq!(
            scene.scene_lights[&lamp_id].kind,
            tessel_core::SceneLightKind::Point
        );

        // 4. `scene_list_lights` filters by kind, enabled_only, and name_glob.
        let list_all = execute_tool_call(
            "scene_list_lights",
            &json!({}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(list_all["count"], json!(2));
        assert_eq!(list_all["active_in_shader_count"], json!(1));
        assert_eq!(list_all["max_active_lights"], json!(16));

        let list_enabled = execute_tool_call(
            "scene_list_lights",
            &json!({ "enabled_only": true, "kind": "rim", "name_glob": "Blue*" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(list_enabled["count"], json!(1));
        assert_eq!(list_enabled["lights"][0]["name"], json!("BlueRim"));

        // 5. Validation rejections fail closed cleanly.
        for bad_add in [
            json!({ "kind": "laser" }),
            json!({ "color": [1.0, 0.0, 0.0], "hex": "#ff0000" }),
            json!({ "hex": "notahex" }),
            json!({ "direction": [0.0, 0.0, 0.0] }),
            json!({ "position": [1.0, 2.0, 3.0], "target": [1.0, 2.0, 3.0] }),
            json!({ "direction": [0.0, -1.0, 0.0], "target": [0.0, 0.0, 0.0] }),
            json!({ "inner_cone_deg": 50.0, "outer_cone_deg": 20.0 }),
            json!({ "intensity": 99.0 }),
        ] {
            assert!(
                execute_tool_call(
                    "scene_add_light",
                    &bad_add,
                    &mut scene,
                    &mut history,
                    &export_dir
                )
                .is_err(),
                "expected invalid scene_add_light args to fail: {bad_add}"
            );
        }

        // Updating a non-light node fails closed.
        let grp = execute_tool_call(
            "scene_create_group",
            &json!({ "name": "NotALight" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert!(execute_tool_call(
            "scene_update_light",
            &json!({ "node_id": grp["node_id"], "intensity": 5.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // 6. `scene_batch` chaining (`scene_add_light` -> "$0.node_id" -> `scene_update_light`)
        //    and consistent `active_in_shader_count` response envelope across all 3 tools.
        let batch_res = execute_tool_call(
            "scene_batch",
            &json!({
                "calls": [
                    {
                        "name": "scene_add_light",
                        "arguments": {
                            "name": "BatchSpot",
                            "kind": "spot",
                            "position": [0.0, 5.0, 0.0],
                            "target": [0.0, 0.0, 0.0],
                            "intensity": 6.0
                        }
                    },
                    {
                        "name": "scene_update_light",
                        "arguments": {
                            "node_id": "$0.node_id",
                            "intensity": 9.5,
                            "outer_cone_deg": 42.0
                        }
                    }
                ]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap();
        assert_eq!(batch_res["ok"], json!(true));
        let chained_id = tessel_core::NodeId(batch_res["results"][0]["node_id"].as_u64().unwrap());
        assert_eq!(batch_res["results"][1]["active_in_shader_count"], json!(2));
        assert!((scene.scene_lights[&chained_id].intensity - 9.5).abs() < 1e-5);
        assert!((scene.scene_lights[&chained_id].outer_cone_deg - 42.0).abs() < 1e-5);
    }

    #[test]
    fn c2b_mcp_palette_set_material_and_scene_set_node_shading_parity() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_c2b_mcp_test");

        // 1. palette_set_material rejects empty slot and out-of-range values.
        assert!(matches!(
            execute_tool_call(
                "palette_set_material",
                &json!({ "palette_index": 200, "wrap_sss_strength": 0.5 }),
                &mut scene,
                &mut history,
                &export_dir,
            ),
            Err(AiError::InvalidArguments(_))
        ));

        // Create slot 20 with palette_set_color, then update material-only via palette_set_material.
        execute_tool_call(
            "palette_set_color",
            &json!({
                "palette_index": 20,
                "name": "WaxPeach",
                "rgb": [240, 195, 165],
                "roughness": 0.7
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("palette_set_color");

        for bad in [
            json!({ "palette_index": 20, "wrap_sss_strength": 1.5 }),
            json!({ "palette_index": 20, "sss_tint": [1.2, 0.2, 0.1] }),
            json!({ "palette_index": 20, "fresnel_fade_power": -0.5 }),
            json!({ "palette_index": 20, "dissolve_noise_scale": 0.1 }),
            json!({ "palette_index": 20, "dissolve_threshold": 1.5 }),
        ] {
            assert!(
                matches!(
                    execute_tool_call(
                        "palette_set_material",
                        &bad,
                        &mut scene,
                        &mut history,
                        &export_dir
                    ),
                    Err(AiError::InvalidArguments(_))
                ),
                "expected InvalidArguments for {bad}"
            );
        }

        let pal_res = execute_tool_call(
            "palette_set_material",
            &json!({
                "palette_index": 20,
                "wrap_sss_strength": 0.68,
                "sss_tint": [1.0, 0.32, 0.18],
                "fresnel_fade_power": 1.8,
                "dissolve_noise_scale": 9.5,
                "dissolve_threshold": 0.22
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("palette_set_material");
        assert_eq!(pal_res["ok"], json!(true));
        let idx20 = tessel_core::PaletteIndex::new(20).unwrap();
        let stored_pal = scene.palette.get(idx20).unwrap();
        assert_eq!(stored_pal.color, tessel_core::Rgba8::rgb(240, 195, 165));
        assert!((stored_pal.wrap_sss_strength - 0.68).abs() < 1e-5);
        assert!((stored_pal.fresnel_fade_power - 1.8).abs() < 1e-5);
        assert!((stored_pal.dissolve_noise_scale - 9.5).abs() < 1e-5);
        assert!((stored_pal.dissolve_threshold - 0.22).abs() < 1e-5);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.palette.get(idx20).unwrap().wrap_sss_strength, 0.0);

        // 2. scene_set_node_shading via node_name + reset + undo.
        let mesh_res = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "kind": "sphere", "name": "SteamPuff", "size": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_create_primitive");
        let node_id = tessel_core::NodeId(mesh_res["node_id"].as_u64().unwrap());

        for bad in [
            json!({ "node_name": "SteamPuff", "wrap_sss_strength": -0.2 }),
            json!({ "node_name": "SteamPuff", "fresnel_fade_power": 9.0 }),
            json!({ "node_name": "SteamPuff", "dissolve_noise_scale": 100.0 }),
            json!({ "node_name": "SteamPuff", "dissolve_threshold": -0.1 }),
        ] {
            assert!(
                matches!(
                    execute_tool_call(
                        "scene_set_node_shading",
                        &bad,
                        &mut scene,
                        &mut history,
                        &export_dir
                    ),
                    Err(AiError::InvalidArguments(_))
                ),
                "expected InvalidArguments for {bad}"
            );
        }

        let shade_res = execute_tool_call(
            "scene_set_node_shading",
            &json!({
                "node_name": "SteamPuff",
                "wrap_sss_strength": 0.45,
                "sss_tint": [1.0, 0.4, 0.25],
                "fresnel_fade_power": 3.2,
                "dissolve_noise_scale": 12.0,
                "dissolve_threshold": 0.35
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_node_shading");
        assert_eq!(shade_res["ok"], json!(true));
        let ov = scene.node_material_overrides.get(&node_id).unwrap();
        assert!((ov.wrap_sss_strength - 0.45).abs() < 1e-5);
        assert!((ov.fresnel_fade_power - 3.2).abs() < 1e-5);
        assert!((ov.dissolve_threshold - 0.35).abs() < 1e-5);

        execute_tool_call(
            "scene_set_node_shading",
            &json!({ "node_name": "SteamPuff", "reset": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_set_node_shading reset");
        assert!(!scene.node_material_overrides.contains_key(&node_id));
        history.undo(&mut scene).unwrap();
        assert!(scene.node_material_overrides.contains_key(&node_id));

        // 3. mesh_set_material C2b fields parity.
        let mat_res = execute_tool_call(
            "mesh_set_material",
            &json!({
                "node_id": node_id.0,
                "wrap_sss_strength": 0.8,
                "sss_tint": [0.95, 0.3, 0.15],
                "fresnel_fade_power": 2.2,
                "dissolve_noise_scale": 10.0,
                "dissolve_threshold": 0.15
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_set_material with C2b params");
        assert!((mat_res["wrap_sss_strength"].as_f64().unwrap() - 0.8).abs() < 1e-4);
        assert!((mat_res["fresnel_fade_power"].as_f64().unwrap() - 2.2).abs() < 1e-4);
        assert!((mat_res["dissolve_threshold"].as_f64().unwrap() - 0.15).abs() < 1e-4);

        // 4. Backward-compatible serde defaults for legacy JSON without C2b fields.
        let legacy_pal: tessel_core::PaletteEntry = serde_json::from_str(
            r#"{"name":"Old","color":{"r":200,"g":150,"b":100,"a":255},"roughness":0.8,"metallic":0.0,"emissive":0.0}"#,
        )
        .unwrap();
        assert_eq!(legacy_pal.wrap_sss_strength, 0.0);
        assert_eq!(legacy_pal.sss_tint, [1.0, 0.35, 0.2]);
        assert_eq!(legacy_pal.fresnel_fade_power, 0.0);
        assert_eq!(legacy_pal.dissolve_noise_scale, 6.0);
        assert_eq!(legacy_pal.dissolve_threshold, 0.0);

        let legacy_ov: tessel_core::NodeMaterialOverride =
            serde_json::from_str(r#"{"color_tint":[1.0,1.0,1.0]}"#).unwrap();
        assert!(legacy_ov.is_identity());
    }

    #[test]
    fn c2e_scene_add_decal_presets_normal_alignment_validation_and_undo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_c2e_decal_test");

        let crack_res = execute_tool_call(
            "scene_add_decal",
            &json!({
                "name": "WallCrack_01",
                "preset": "crack",
                "position": [0.0, 1.5, 0.5],
                "normal": [0.0, 0.0, 1.0],
                "box_extents": [0.8, 0.6, 0.25],
                "opacity": 0.9,
                "blend_mode": "alpha",
                "seed": 7
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_add_decal crack");
        assert_eq!(crack_res["ok"], json!(true));
        assert_eq!(crack_res["preset"], json!("crack"));
        assert_eq!(crack_res["blend_mode"], json!("alpha"));
        assert_eq!(crack_res["active_decal_count"], json!(1));
        let crack_id = tessel_core::NodeId(crack_res["node_id"].as_u64().unwrap());
        assert_eq!(scene.nodes[&crack_id].kind, tessel_core::NodeKind::Decal);
        assert_eq!(scene.decals[&crack_id].seed, 7);

        let stain_res = execute_tool_call(
            "scene_add_decal",
            &json!({
                "texture_id": "stain",
                "position": [1.0, 0.2, 0.0],
                "normal": [0.0, 1.0, 0.0],
                "hex": "#3B3126"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_add_decal stain via texture_id");
        assert_eq!(stain_res["preset"], json!("stain"));
        assert_eq!(stain_res["blend_mode"], json!("multiply"));
        assert_eq!(stain_res["active_decal_count"], json!(2));

        // Inspect must surface decal details cleanly.
        let inspected = execute_tool_call(
            "scene_inspect",
            &json!({ "name_glob": "WallCrack_01", "include_palette": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_inspect decal");
        assert_eq!(inspected["scene"]["nodes"][0]["kind"], json!("Decal"));
        assert_eq!(
            inspected["scene"]["nodes"][0]["stats"]["preset"],
            json!("crack")
        );

        // Invalid args must fail cleanly.
        assert!(execute_tool_call(
            "scene_add_decal",
            &json!({ "preset": "invalid_preset" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "scene_add_decal",
            &json!({ "rotation_deg": [0, 0, 0], "normal": [0, 1, 0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // Undo/Redo roundtrip.
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.decals.len(), 1);
        history.redo(&mut scene).unwrap();
        assert_eq!(scene.decals.len(), 2);
    }

    #[test]
    fn phase_m2_and_m3_mcp_tools_roundtrip_and_undo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_m2_m3_mcp_test");

        // 1. M2: mesh_create_surface_deform (quad_sphere, half_cylinder, beveled_cube)
        let qs = execute_tool_call(
            "mesh_create_surface_deform",
            &json!({
                "name": "HeroSphere",
                "kind": "quad_sphere",
                "radius": 0.6,
                "subdivisions": 4,
                "morph": 1.0,
                "palette_index": 4
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("quad_sphere");
        assert_eq!(qs["ok"], json!(true));
        assert_eq!(qs["triangles"], json!(192));
        assert_eq!(qs["is_watertight"], json!(true));

        let hc = execute_tool_call(
            "mesh_create_surface_deform",
            &json!({
                "name": "ArchHalfCyl",
                "kind": "half_cylinder",
                "radius": 0.5,
                "height": 1.2,
                "subdivisions": 6
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("half_cylinder");
        assert_eq!(hc["is_watertight"], json!(true));

        let bc = execute_tool_call(
            "mesh_create_surface_deform",
            &json!({
                "name": "ChamferBox",
                "kind": "beveled_cube",
                "half_extents": [0.5, 0.5, 0.5],
                "bevel_radius": 0.1,
                "profile_k": 1.0,
                "edge_segments": 1
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("beveled_cube");
        assert_eq!(bc["triangles"], json!(44));
        assert_eq!(bc["is_watertight"], json!(true));
        let box_id = bc["node_id"].as_u64().unwrap();

        // 2. M2: mesh_sdf_cutout (sphere_fraction) + Undo restore
        let cut = execute_tool_call(
            "mesh_sdf_cutout",
            &json!({
                "name": "CutoutBlock",
                "cutout_kind": "sphere_fraction",
                "host_half_extents": [2.0, 2.0, 2.0],
                "radius": 0.6,
                "fraction": 0.5,
                "resolution": 10
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_sdf_cutout");
        assert_eq!(cut["ok"], json!(true));
        assert_eq!(cut["is_watertight"], json!(true));
        assert!((cut["opening_metric"].as_f64().unwrap() - 0.6).abs() < 1e-4);

        // 3. M2: mesh_engrave_knife_cut (S-curve V-Groove)
        let knife = execute_tool_call(
            "mesh_engrave_knife_cut",
            &json!({
                "name": "EngravedStone",
                "host_half_extents": [0.8, 0.8, 0.4],
                "points_2d": [[-0.4, -0.2], [0.0, 0.2], [0.4, -0.2]],
                "profile": "v_groove",
                "max_depth": 0.05,
                "blade_angle_deg": 60.0
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_engrave_knife_cut");
        assert_eq!(knife["ok"], json!(true));
        assert!(knife["crease_edges"].as_u64().unwrap() > 0);

        // 4. M2: mesh_create_surface_relief (creeping_roots on ChamferBox + weld_seam)
        let roots = execute_tool_call(
            "mesh_create_surface_relief",
            &json!({
                "name": "BoxRoots",
                "kind": "creeping_roots",
                "target_node_id": box_id,
                "start_point": [0.0, 0.5, 0.5],
                "direction": [0.0, 1.0, 0.0],
                "steps": 10,
                "branch_depth": 2
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_create_surface_relief roots");
        assert!(roots["branch_count"].as_u64().unwrap() >= 3);

        // 5. M2: mesh_create_blade (hollow tanto + fuller + guard + handle)
        let blade = execute_tool_call(
            "mesh_create_blade",
            &json!({
                "name": "TacticalBlade",
                "grind": "hollow",
                "tip": "tanto",
                "fuller": true,
                "serration": true,
                "include_guard": true,
                "include_handle": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_create_blade");
        assert_eq!(blade["ok"], json!(true));
        let blade_tris = blade["triangles"].as_u64().unwrap();
        assert!((250..=1200).contains(&blade_tris));
        let blade_id = blade["node_id"].as_u64().unwrap();

        // Undo removes blade cleanly, Redo restores it.
        history.undo(&mut scene).expect("undo blade");
        assert!(!scene.nodes.contains_key(&tessel_core::NodeId(blade_id)));
        history.redo(&mut scene).expect("redo blade");
        assert!(scene.nodes.contains_key(&tessel_core::NodeId(blade_id)));

        // 6. M3: Add a Point light illuminating HeroSphere and query scene_causal_trace + scene_causal_impact
        let light = execute_tool_call(
            "scene_add_light",
            &json!({
                "name": "KeyPoint",
                "kind": "point",
                "position": [0.0, 1.5, 1.5],
                "range": 10.0
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_add_light");
        let light_id = light["node_id"].as_u64().unwrap();

        let trace = execute_tool_call(
            "scene_causal_trace",
            &json!({ "entity": "material:4", "direction": "in", "max_hops": 2 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_causal_trace material:4");
        assert_eq!(trace["ok"], json!(true));
        assert_eq!(trace["mode"], json!("trace"));
        assert!(!trace["edges"].as_array().unwrap().is_empty());

        let impact = execute_tool_call(
            "scene_causal_impact",
            &json!({ "node_id": light_id }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_causal_impact light");
        assert_eq!(impact["ok"], json!(true));
        assert_eq!(impact["has_cycles"], json!(false));
        assert!(impact["dirty_nodes"].as_array().unwrap().len() >= 2);

        // M3 tools must remain permitted while read-only View Renderer is active.
        execute_tool_call(
            "viewport_set_view_renderer",
            &json!({ "active": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("enable view renderer");
        assert!(execute_tool_call(
            "scene_causal_trace",
            &json!({}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_ok());
        assert!(execute_tool_call(
            "scene_causal_impact",
            &json!({ "entity": "material:4" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_ok());
        // Mutating M2 tool must be blocked in View Renderer mode.
        assert!(execute_tool_call(
            "mesh_create_blade",
            &json!({ "name": "BlockedBlade" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
    }

    #[test]
    fn phases_m4_m5_m6_mcp_tools_roundtrip_undo_and_view_renderer_guards() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_m4_m5_m6_mcp_test");

        // Create base cube mesh for M4/M6 tests.
        let cube = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": "BaseBox", "kind": "cube", "size": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create base cube");
        let box_id = cube["node_id"].as_u64().unwrap();

        // M4: mesh_deform_nonlinear (bend + twist + taper + ffd_lattice) + Undo
        let orig_verts = scene.lowpoly_meshes[&tessel_core::NodeId(box_id)]
            .vertices
            .clone();
        let bend = execute_tool_call(
            "mesh_deform_nonlinear",
            &json!({ "node_id": box_id, "kind": "bend", "axis": "y", "curve_axis": "x", "angle_deg": 45.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("bend deform");
        assert_eq!(bend["ok"], json!(true));
        history.undo(&mut scene).expect("undo bend");
        assert_eq!(
            scene.lowpoly_meshes[&tessel_core::NodeId(box_id)].vertices,
            orig_verts
        );

        let ffd = execute_tool_call(
            "mesh_deform_nonlinear",
            &json!({
                "node_id": box_id,
                "kind": "ffd_lattice",
                "lattice_dims": [2, 2, 2],
                "control_offsets": [{ "index": [1, 1, 1], "delta": [0.25, 0.1, 0.0] }]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("ffd deform");
        assert_eq!(ffd["ok"], json!(true));

        // M4: mesh_solidify_shell
        let shell = execute_tool_call(
            "mesh_solidify_shell",
            &json!({ "node_id": box_id, "thickness": 0.08, "offset": -1.0, "miter_limit": 2.5 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("solidify shell");
        assert_eq!(shell["ok"], json!(true));
        assert!(shell["inner_faces"].as_u64().unwrap() >= 6);

        // M4: mesh_create_math_curve (catenary + helix + phyllotaxis)
        for kind in ["catenary", "helix", "phyllotaxis"] {
            let curve = execute_tool_call(
                "mesh_create_math_curve",
                &json!({ "name": format!("Curve_{kind}"), "kind": kind }),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .expect("create math curve");
            assert_eq!(curve["ok"], json!(true));
            assert!(curve["triangles"].as_u64().unwrap() > 0);
        }

        // M4: mesh_analyze_curvature_uv
        let analysis = execute_tool_call(
            "mesh_analyze_curvature_uv",
            &json!({ "node_id": box_id, "texture_resolution": 512 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("analyze curvature & uv");
        assert_eq!(analysis["ok"], json!(true));
        assert!(analysis["curvature"]["vertex_count"].as_u64().unwrap() > 0);
        // IM-31: un-UV'd cube must report uniformity_ratio == 0.0 (never false-positive 1.0).
        assert_eq!(analysis["uv_texel_density"]["uniformity_ratio"], json!(0.0));

        // M4: scene_apply_three_point_lighting + Undo
        let lights_before = scene.scene_lights.len();
        let lighting = execute_tool_call(
            "scene_apply_three_point_lighting",
            &json!({ "node_id": box_id, "preset": "dramatic_rembrandt" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply 3-point lighting");
        assert_eq!(lighting["ok"], json!(true));
        assert_eq!(scene.scene_lights.len(), lights_before + 3);
        history.undo(&mut scene).expect("undo 3-point lighting");
        assert_eq!(scene.scene_lights.len(), lights_before);

        // M5: Character rig anatomical limits, balance, gait clip & action clip
        execute_tool_call(
            "character_apply_biped_rig",
            &json!({ "preset": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply humanoid rig");

        let limits = execute_tool_call(
            "character_apply_anatomical_limits",
            &json!({ "species": "humanoid", "clamp_current_pose": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply anatomical limits");
        assert_eq!(limits["ok"], json!(true));
        assert!(limits["matched_bones"].as_u64().unwrap() > 0);

        let balance = execute_tool_call(
            "character_evaluate_balance",
            &json!({ "species": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("evaluate balance");
        assert_eq!(balance["ok"], json!(true));
        assert_eq!(balance["is_balanced"], json!(true));
        assert!(
            balance["signed_margin_m"].as_f64().unwrap() > 0.02,
            "balanced humanoid rig must report positive signed_margin_m > 0.02, got {}",
            balance["signed_margin_m"]
        );

        let gait = execute_tool_call(
            "character_generate_gait_clip",
            &json!({ "name": "SprintTest", "species": "humanoid", "speed_mps": 7.5, "duration_secs": 1.0, "fps": 12 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("generate gait clip");
        assert_eq!(gait["ok"], json!(true));
        assert_eq!(gait["gait_mode"], json!("sprint_gallop"));
        // IM-31 / IM-26: verify LeftCalf & RightCalf knees actually rotate in SprintTest.
        {
            let rig = scene.character_rig.as_ref().expect("humanoid rig");
            let clip = rig
                .animations
                .iter()
                .find(|c| c.name == "SprintTest")
                .expect("SprintTest clip");
            for knee_name in ["LeftCalf", "RightCalf"] {
                let bone_id = rig
                    .bones
                    .iter()
                    .find(|b| b.name == knee_name)
                    .expect(knee_name)
                    .id;
                let ch = clip
                    .channels
                    .iter()
                    .find(|c| c.bone_id == bone_id)
                    .unwrap_or_else(|| panic!("missing channel for {knee_name}"));
                let max_knee_rot = ch
                    .keyframes
                    .iter()
                    .map(|k| k.rotation.angle_between(glam::Quat::IDENTITY))
                    .fold(0.0f32, f32::max);
                assert!(
                    max_knee_rot > 0.1,
                    "{knee_name} must animate non-trivially in SprintTest, got max_rot={max_knee_rot}"
                );
            }
        }

        let action = execute_tool_call(
            "character_generate_action_clip",
            &json!({ "action": "jump", "name": "JumpTest", "apex_height_m": 0.6, "horizontal_speed_mps": 3.2, "fps": 12 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("generate action clip");
        assert_eq!(action["ok"], json!(true));
        assert!(
            action["telemetry"]["horizontal_distance_m"]
                .as_f64()
                .unwrap()
                > 1.0
        );

        // M6: Rope/Whip simulation, Foliage sway, Voronoi shatter, Blondel stairs, Modular socket snap, Env dynamics
        let rope = execute_tool_call(
            "mesh_simulate_rope_whip",
            &json!({
                "name": "WhipRope",
                "particle_count": 16,
                "steps": 12,
                "tree_cylinders": [{ "a": [1.0, 0.0, 0.0], "b": [1.0, 3.0, 0.0], "radius": 0.25 }]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("simulate rope whip");
        assert_eq!(rope["ok"], json!(true));
        assert!(rope["triangles"].as_u64().unwrap() > 0);

        let pre_sway_verts = scene.lowpoly_meshes[&tessel_core::NodeId(box_id)]
            .vertices
            .clone();
        let sway = execute_tool_call(
            "mesh_apply_foliage_sway",
            &json!({ "node_id": box_id, "time_s": 1.25 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply foliage sway");
        assert_eq!(sway["ok"], json!(true));
        let max_sway_disp = scene.lowpoly_meshes[&tessel_core::NodeId(box_id)]
            .vertices
            .iter()
            .zip(pre_sway_verts.iter())
            .map(|(a, b)| a.distance(*b))
            .fold(0.0f32, f32::max);
        assert!(
            max_sway_disp > 1e-3,
            "mesh_apply_foliage_sway must displace elevated vertices, got {max_sway_disp}"
        );

        let convex_block = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": "FractureCube", "kind": "cube", "size": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create convex cube for voronoi");
        let convex_id = convex_block["node_id"].as_u64().unwrap();
        let shatter = execute_tool_call(
            "mesh_fracture_voronoi",
            &json!({ "node_id": convex_id, "seed_count": 6, "impact_point": [0.1, 0.5, 0.1] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("voronoi fracture");
        assert_eq!(shatter["ok"], json!(true));
        assert_eq!(shatter["shard_count"], json!(6));
        assert_eq!(shatter["watertight_shard_count"], json!(6));

        let stairs = execute_tool_call(
            "mesh_create_blondel_stairs",
            &json!({ "name": "LobbyStairs", "total_rise_m": 2.72, "width_m": 1.4 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("blondel stairs");
        assert_eq!(stairs["ok"], json!(true));
        assert_eq!(stairs["spec"]["walkable_by_character"], json!(true));
        let stair_id = stairs["node_id"].as_u64().unwrap();
        let stair_topo = tessel_core::validate_mesh_topology(
            &scene.lowpoly_meshes[&tessel_core::NodeId(stair_id)],
        );
        assert!(
            stair_topo.is_clean,
            "Blondel stair mesh must pass topology validation: {stair_topo:?}"
        );

        let snap = execute_tool_call(
            "scene_snap_modular_socket",
            &json!({
                "node_id": stair_id,
                "oppose_forward": true,
                "source_socket": { "position": [0.0, 0.0, 0.0], "forward": [0.0, 0.0, -1.0], "up": [0.0, 1.0, 0.0] },
                "target_socket": { "position": [3.0, 0.0, 2.0], "forward": [1.0, 0.0, 0.0], "up": [0.0, 1.0, 0.0] }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("socket snap");
        assert_eq!(snap["ok"], json!(true));
        assert!(snap["gap_distance_m"].as_f64().unwrap() < 1e-4);

        let buoy = execute_tool_call(
            "scene_evaluate_environment_dynamics",
            &json!({ "mode": "gerstner_buoyancy", "time_s": 0.5 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("gerstner buoyancy");
        assert_eq!(buoy["ok"], json!(true));
        assert_eq!(buoy["is_floating"], json!(true));

        let facial = execute_tool_call(
            "scene_evaluate_environment_dynamics",
            &json!({ "mode": "facial_micro_motion", "time_s": 0.035, "viseme": "a", "viseme_strength": 0.8 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("facial micro motion");
        assert_eq!(facial["ok"], json!(true));
        assert!(facial["jaw_pitch_deg"].as_f64().unwrap() > 10.0);

        // View Renderer read-only guards: M4/M5/M6 read-only tools permitted, mutating blocked.
        execute_tool_call(
            "viewport_set_view_renderer",
            &json!({ "active": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("enable view renderer");
        assert!(execute_tool_call(
            "mesh_analyze_curvature_uv",
            &json!({ "node_id": stair_id }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_ok());
        assert!(execute_tool_call(
            "character_evaluate_balance",
            &json!({}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_ok());
        assert!(execute_tool_call(
            "scene_evaluate_environment_dynamics",
            &json!({ "mode": "facial_micro_motion", "time_s": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_ok());
        assert!(execute_tool_call(
            "mesh_create_blondel_stairs",
            &json!({ "total_rise_m": 2.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
    }

    #[test]
    fn mg5_grouped_tools_list_payload_shrinks_by_over_75_percent() {
        use std::collections::BTreeMap;

        use crate::translator::dispatch::GROUPED_TOOL_DISPATCH;

        let grouped = tool_definitions();
        let legacy = super::legacy_tool_definitions();

        assert_eq!(grouped.len(), 17);
        assert_eq!(legacy.len(), 329);

        let grouped_bytes = serde_json::to_vec(&grouped)
            .expect("serialize grouped tools")
            .len();
        let legacy_bytes = serde_json::to_vec(&legacy)
            .expect("serialize legacy tools")
            .len();

        println!(
            "GS5 payload telemetry: layer1={} B ({:.2}% of legacy {} B, ~{} tok)",
            grouped_bytes,
            (grouped_bytes as f64 / legacy_bytes as f64) * 100.0,
            legacy_bytes,
            grouped_bytes / 4
        );
        // GS5 Layer-1 budget: Progressive Disclosure thin routers must stay <= 25 KB (< 9% of legacy).
        assert!(
            grouped_bytes <= 25_000,
            "expected Layer-1 grouped payload ({grouped_bytes} B) to be <= 25,000 B (legacy={legacy_bytes} B)"
        );
        assert!(
            grouped_bytes * 10 < legacy_bytes,
            "expected Layer-1 grouped payload ({grouped_bytes} B) to be >90% smaller than legacy ({legacy_bytes} B)"
        );

        // Verify MCP tool annotation completeness across all 17 grouped tools and all 301 legacy tools.
        for (label, list) in [("grouped", &grouped), ("legacy", &legacy)] {
            for def in list {
                let name = def["name"].as_str().expect("tool name");
                let ann = def
                    .get("annotations")
                    .and_then(|v| v.as_object())
                    .unwrap_or_else(|| panic!("{label} tool '{name}' missing annotations object"));
                for hint in [
                    "readOnlyHint",
                    "destructiveHint",
                    "idempotentHint",
                    "openWorldHint",
                ] {
                    assert!(
                        ann.get(hint).and_then(|v| v.as_bool()).is_some(),
                        "{label} tool '{name}' missing boolean annotation '{hint}'"
                    );
                }
                assert_eq!(
                    ann["openWorldHint"],
                    serde_json::json!(false),
                    "{label} tool '{name}' operates locally and must set openWorldHint=false"
                );
                if ann["readOnlyHint"] == serde_json::json!(true) {
                    assert_eq!(
                        ann["destructiveHint"],
                        serde_json::json!(false),
                        "read-only tool '{name}' must have destructiveHint=false"
                    );
                }
            }
        }

        // GS5 Layer-2 lossless parity gate across ALL 301 dispatch entries:
        // 0 missing keys, 0 JSON type conflicts, 0 missing enum values.
        let legacy_map: BTreeMap<&str, &serde_json::Value> = legacy
            .iter()
            .filter_map(|d| d.get("name").and_then(|n| n.as_str()).map(|n| (n, d)))
            .collect();
        assert_eq!(GROUPED_TOOL_DISPATCH.len(), 329);

        for entry in GROUPED_TOOL_DISPATCH {
            let desc = super::schema_registry::describe_action(entry.group, entry.action, None)
                .unwrap_or_else(|e| {
                    panic!(
                        "describe_action({}, {}) failed: {e}",
                        entry.group, entry.action
                    )
                });
            let d_props = desc["parameters"]["properties"]
                .as_object()
                .expect("describe_action properties");
            let l_props = legacy_map[entry.legacy_name]["inputSchema"]["properties"]
                .as_object()
                .expect("legacy properties");

            for (l_key, l_spec) in l_props {
                let expected_key = if l_key == "action" {
                    entry.inner_action_key.unwrap_or("action")
                } else {
                    l_key.as_str()
                };
                let d_spec = d_props.get(expected_key).unwrap_or_else(|| {
                    panic!(
                        "Layer-2 {}.{} (legacy '{}') missing key '{}' (legacy '{}')",
                        entry.group, entry.action, entry.legacy_name, expected_key, l_key
                    )
                });
                assert_eq!(
                    d_spec.get("type"),
                    l_spec.get("type"),
                    "JSON type conflict on Layer-2 {}.{} key '{}'",
                    entry.group,
                    entry.action,
                    expected_key
                );
                assert_eq!(
                    d_spec.get("enum"),
                    l_spec.get("enum"),
                    "enum mismatch on Layer-2 {}.{} key '{}'",
                    entry.group,
                    entry.action,
                    expected_key
                );
            }

            // node_id -> node_name invariant also holds on every Layer-2 schema.
            if d_props.contains_key("node_id") {
                assert!(
                    d_props.contains_key("node_name"),
                    "Layer-2 {}.{} exposes node_id without node_name",
                    entry.group,
                    entry.action
                );
                if let Some(req) = desc["required"].as_array() {
                    assert!(
                        !req.iter().any(|r| r.as_str() == Some("node_id")),
                        "Layer-2 {}.{} must not hard-require node_id",
                        entry.group,
                        entry.action
                    );
                }
            }
            assert!(
                d_props.contains_key("workspace_id"),
                "Layer-2 {}.{} missing workspace_id",
                entry.group,
                entry.action
            );
        }

        let mut mode_filtered_names = HashSet::new();
        for mode in super::ToolMode::ALL {
            for def in super::tool_definitions_for_modes(&[mode]) {
                let name = def["name"].as_str().expect("tool name");
                assert_ne!(name, "workspace_list");
                mode_filtered_names.insert(name.to_string());
            }
        }
        assert_eq!(mode_filtered_names.len(), 17);
    }

    #[test]
    fn mg5_all_299_legacy_tools_have_unique_1_to_1_grouped_mapping() {
        use crate::translator::dispatch::{
            is_grouped_tool_name, legacy_to_grouped, resolve_grouped_tool_call,
            GROUPED_TOOL_DISPATCH, GROUPED_TOOL_NAMES,
        };

        let legacy_defs = super::legacy_tool_definitions();
        let legacy_names: HashSet<&str> = legacy_defs
            .iter()
            .filter_map(|d| d.get("name").and_then(|v| v.as_str()))
            .collect();
        assert_eq!(legacy_names.len(), 329);
        assert_eq!(GROUPED_TOOL_DISPATCH.len(), 329);

        let mut seen_group_actions = HashSet::new();
        let mut seen_legacy = HashSet::new();

        for entry in GROUPED_TOOL_DISPATCH {
            assert!(
                is_grouped_tool_name(entry.group),
                "unknown group '{}' in dispatch table",
                entry.group
            );
            assert!(
                seen_group_actions.insert((entry.group, entry.action)),
                "duplicate (group, action) pair: ({}, {})",
                entry.group,
                entry.action
            );
            assert!(
                seen_legacy.insert(entry.legacy_name),
                "duplicate legacy_name '{}' in dispatch table",
                entry.legacy_name
            );
            assert!(
                legacy_names.contains(entry.legacy_name),
                "dispatch entry legacy_name '{}' is missing from legacy_tool_definitions()",
                entry.legacy_name
            );
            assert_eq!(
                legacy_to_grouped(entry.legacy_name),
                Some((entry.group, entry.action)),
                "legacy_to_grouped mismatch for '{}'",
                entry.legacy_name
            );

            let resolved = resolve_grouped_tool_call(
                entry.group,
                &json!({ "action": entry.action, "dummy": 1 }),
            )
            .expect("valid grouped action must resolve")
            .expect("grouped tool must return Some");
            assert_eq!(resolved.0, entry.legacy_name);
            assert_eq!(resolved.1["dummy"], json!(1));
        }

        assert_eq!(seen_legacy, legacy_names);

        for group in GROUPED_TOOL_NAMES {
            if group != "tessel_change" {
                let err = resolve_grouped_tool_call(group, &json!({})).unwrap_err();
                assert!(matches!(err, AiError::InvalidArguments(_)));
            }
            let unknown_err =
                resolve_grouped_tool_call(group, &json!({ "action": "__nonexistent__" }))
                    .unwrap_err();
            assert!(matches!(unknown_err, AiError::InvalidArguments(_)));
        }

        // Backward-compat default for `tessel_change` without `action`.
        let tc = resolve_grouped_tool_call("tessel_change", &json!({ "targets": [] }))
            .expect("tessel_change default")
            .expect("Some");
        assert_eq!(tc.0, "tessel_change");
    }

    #[test]
    fn dp6_pl04_grouped_mesh_create_and_mesh_edit_schemas_include_specific_params() {
        // GS5: Verify all domain-specific parameters losslessly via Layer-2 describe_action and auto-merged fallback.
        let mc_merged = super::schema_registry::auto_merged_group_schema("mesh_create", None)
            .expect("mesh_create merged schema");
        let mc_props = mc_merged["properties"]
            .as_object()
            .expect("mesh_create merged properties");
        for required_key in [
            "subdiv_x",
            "subdiv_z",
            "cap_ends",
            "path",
            "style",
            "preset",
            "half_extents",
            "bevel_radius",
            "profile_k",
            "grind",
            "tip",
            "total_rise_m",
            "target_blondel_m",
            "max_triangles",
        ] {
            assert!(
                mc_props.contains_key(required_key),
                "mesh_create Layer-2 schema missing '{required_key}'"
            );
        }

        let me_merged = super::schema_registry::auto_merged_group_schema("mesh_edit", None)
            .expect("mesh_edit merged schema");
        let me_props = me_merged["properties"]
            .as_object()
            .expect("mesh_edit merged properties");
        for required_key in [
            "mode",
            "resolution",
            "blend_radius",
            "smooth_iterations",
            "kind",
            "angle_deg",
            "curve_axis",
            "lattice_dims",
            "control_offsets",
            "thickness",
            "miter_limit",
            "rim_bridge",
            "points_2d",
            "profile",
            "max_depth",
            "blade_angle_deg",
            "time_s",
            "wind_dir",
            "seed",
            "seed_count",
            "impact_point",
            "explode_offset",
            "iterations",
            "max_triangles",
        ] {
            assert!(
                me_props.contains_key(required_key),
                "mesh_edit Layer-2 schema missing '{required_key}'"
            );
        }
    }

    #[test]
    fn dp6_pl08_tier_aware_tool_filtering_and_annotations() {
        use tessel_core::{GroupPath, GroupTypeFile, RenderRefEntry};

        // Low-Poly tier filters out sculpt_stroke, smooth_subdivide, morph_*, and voxel_remesh.
        let low_poly_tools =
            super::tool_definitions_for_modes_and_tier(&[], Some(GroupTypeFile::LowPoly));
        let lp_edit = low_poly_tools
            .iter()
            .find(|t| t["name"] == "mesh_edit")
            .expect("mesh_edit");
        let lp_actions: Vec<&str> = lp_edit["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(!lp_actions.contains(&"sculpt_stroke"));
        assert!(!lp_actions.contains(&"smooth_subdivide"));
        assert!(!lp_actions.contains(&"morph_delta"));
        assert!(lp_actions.contains(&"extrude_face"));
        assert!(lp_actions.contains(&"bridge"));

        assert!(lp_edit["description"]
            .as_str()
            .unwrap()
            .contains("Active tier: low-poly"));

        // Layer-2 describe_action enforces LowPoly constraints on bridge mode & max_triangles.
        let lp_bridge = super::schema_registry::describe_action(
            "mesh_edit",
            "bridge",
            Some(GroupTypeFile::LowPoly),
        )
        .expect("bridge schema on LowPoly");
        let lp_modes: Vec<&str> = lp_bridge["parameters"]["properties"]["mode"]["enum"]
            .as_array()
            .expect("mode enum")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(!lp_modes.contains(&"voxel_remesh"));
        assert!(lp_modes.contains(&"edge_loop"));
        assert_eq!(
            lp_bridge["parameters"]["properties"]["max_triangles"]["maximum"],
            json!(10_000)
        );

        // Low-Mid-Poly tier keeps sculpt/smooth and clamps iterations to 1 and max_triangles to 30_000.
        let lmp_tools =
            super::tool_definitions_for_modes_and_tier(&[], Some(GroupTypeFile::LowMidPoly));
        let lmp_edit = lmp_tools
            .iter()
            .find(|t| t["name"] == "mesh_edit")
            .expect("mesh_edit");
        let lmp_actions: Vec<&str> = lmp_edit["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(lmp_actions.contains(&"sculpt_stroke"));
        assert!(lmp_actions.contains(&"smooth_subdivide"));
        let lmp_sub = super::schema_registry::describe_action(
            "mesh_edit",
            "smooth_subdivide",
            Some(GroupTypeFile::LowMidPoly),
        )
        .expect("smooth_subdivide schema on LowMidPoly");
        assert_eq!(
            lmp_sub["parameters"]["properties"]["iterations"]["maximum"],
            json!(1)
        );
        assert_eq!(
            lmp_sub["parameters"]["properties"]["max_triangles"]["maximum"],
            json!(30_000)
        );

        // MCP tools/list automatically reflects a standalone LowPoly-locked scene.
        let mut scene = SceneState::new();
        scene.render_refs.insert(
            GroupPath::single_asset_root(),
            RenderRefEntry::new(GroupPath::single_asset_root(), GroupTypeFile::LowPoly),
        );
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_dp6_pl08_mcp_test");
        let resp = dispatch_mcp_message(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("tools/list reply");
        let tools = resp["result"]["tools"].as_array().expect("tools");
        let mcp_edit = tools
            .iter()
            .find(|t| t["name"] == "mesh_edit")
            .expect("mcp mesh_edit");
        let mcp_actions: Vec<&str> = mcp_edit["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .expect("enum")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(!mcp_actions.contains(&"sculpt_stroke"));
        assert!(!mcp_actions.contains(&"smooth_subdivide"));

        // Explicit `tier` parameter override in MCP tools/list.
        let mut unlocked_scene = SceneState::new();
        let resp_override = dispatch_mcp_message(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": { "tier": "mid-high-poly" }}),
            &mut unlocked_scene,
            &mut history,
            &export_dir,
        )
        .expect("tools/list override reply");
        let mhp_edit = resp_override["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .find(|t| t["name"] == "mesh_edit")
            .expect("mesh_edit");
        assert!(mhp_edit["description"]
            .as_str()
            .unwrap()
            .contains("Active tier: mid-high-poly | max_triangles_per_mesh: 250000 | max_smooth_subdivide_levels: 2"));
        let mhp_sub = execute_tool_call(
            "mesh_edit",
            &json!({ "action": "describe", "target_action": "smooth_subdivide", "tier": "mid-high-poly" }),
            &mut unlocked_scene,
            &mut history,
            &export_dir,
        )
        .expect("describe smooth_subdivide mid-high-poly");
        assert_eq!(
            mhp_sub["parameters"]["properties"]["max_triangles"]["maximum"],
            json!(250_000)
        );
        assert_eq!(
            mhp_sub["parameters"]["properties"]["iterations"]["maximum"],
            json!(2)
        );
    }

    #[test]
    fn px3_pixel_layer_frame_circle_ellipse_and_global_fill_mcp_parity() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_px3_mcp_parity_test");

        let created = execute_tool_call(
            "pixel",
            &json!({ "action": "create_canvas", "name": "PX3Sprite", "width": 16, "height": 16 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create_canvas");
        let node_id = created["node_id"].as_u64().expect("node_id");
        let l1 = created["layers"][0]["id"].as_u64().expect("l1");

        // Add second layer, rename, reorder, draw circle & ellipse, merge down, delete
        let added = execute_tool_call(
            "pixel",
            &json!({ "action": "add_layer", "node_id": node_id, "name": "Temp" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("add_layer");
        let l2 = added["layer_id"].as_u64().expect("l2");

        let renamed = execute_tool_call(
            "pixel",
            &json!({ "action": "rename_layer", "node_id": node_id, "layer_id": l2, "name": "FX" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("rename_layer");
        assert_eq!(renamed["name"], json!("FX"));

        execute_tool_call(
            "pixel",
            &json!({ "action": "reorder_layer", "node_id": node_id, "from_index": 1, "to_index": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("reorder_layer");
        execute_tool_call(
            "pixel",
            &json!({ "action": "reorder_layer", "node_id": node_id, "from_index": 0, "to_index": 1 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("reorder_layer back");

        let circ = execute_tool_call(
            "pixel",
            &json!({ "action": "draw_circle", "node_id": node_id, "layer_id": l2, "center": [8, 8], "radius": 3, "palette_index": 2, "filled": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("draw_circle");
        assert!(circ["pixels_painted"].as_u64().unwrap_or(0) >= 12);

        let ell = execute_tool_call(
            "pixel",
            &json!({ "action": "draw_ellipse", "node_id": node_id, "layer_id": l1, "min": [0, 0], "max": [4, 2], "palette_index": 1, "filled": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("draw_ellipse");
        assert!(ell["pixels_painted"].as_u64().unwrap_or(0) >= 9);

        // Global flood fill replaces all disconnected slot-1 pixels on l1
        execute_tool_call(
            "pixel",
            &json!({ "action": "draw", "node_id": node_id, "layer_id": l1, "pixels": [{ "x": 15, "y": 15, "palette_index": 1 }] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("draw disconnected pixel");
        let gfill = execute_tool_call(
            "pixel",
            &json!({ "action": "flood_fill", "node_id": node_id, "layer_id": l1, "x": 15, "y": 15, "palette_index": 4, "global": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("global flood_fill");
        assert_eq!(gfill["global"], json!(true));
        assert!(gfill["pixels_filled"].as_u64().unwrap_or(0) >= 10);

        // Merge l2 down into l1
        let merged = execute_tool_call(
            "pixel",
            &json!({ "action": "merge_layer_down", "node_id": node_id, "layer_id": l2 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("merge_layer_down");
        assert_eq!(merged["layers"].as_array().map(Vec::len), Some(1));

        // Add another layer and delete it
        let added3 = execute_tool_call(
            "pixel",
            &json!({ "action": "add_layer", "node_id": node_id, "name": "Scratch" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("add_layer 3");
        let l3 = added3["layer_id"].as_u64().expect("l3");
        let deleted = execute_tool_call(
            "pixel",
            &json!({ "action": "delete_layer", "node_id": node_id, "layer_id": l3 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("delete_layer");
        assert_eq!(deleted["layers"].as_array().map(Vec::len), Some(1));

        // Frame ops: duplicate, reorder, delete
        let dup = execute_tool_call(
            "pixel",
            &json!({ "action": "duplicate_frame", "node_id": node_id, "frame": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("duplicate_frame");
        assert_eq!(dup["frame_count"], json!(2));
        let reordered = execute_tool_call(
            "pixel",
            &json!({ "action": "reorder_frame", "node_id": node_id, "from_index": 1, "to_index": 0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("reorder_frame");
        assert_eq!(reordered["active_frame"], json!(0));
        let del_frame = execute_tool_call(
            "pixel",
            &json!({ "action": "delete_frame", "node_id": node_id, "frame": 1 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("delete_frame");
        assert_eq!(del_frame["frame_count"], json!(1));
    }

    #[test]
    fn r0_m2_to_m6_grouped_vs_legacy_schema_parity_and_tier_filter() {
        use std::collections::BTreeMap;
        use tessel_core::GroupTypeFile;

        use crate::translator::dispatch::{
            grouped_key_for_legacy_param, resolve_grouped_tool_call, GROUPED_TOOL_DISPATCH,
        };

        const M2_M6_TOOLS: [&str; 22] = [
            "mesh_create_surface_deform",
            "mesh_sdf_cutout",
            "mesh_engrave_knife_cut",
            "mesh_create_surface_relief",
            "mesh_create_blade",
            "scene_causal_trace",
            "scene_causal_impact",
            "mesh_deform_nonlinear",
            "mesh_solidify_shell",
            "mesh_create_math_curve",
            "mesh_analyze_curvature_uv",
            "scene_apply_three_point_lighting",
            "character_apply_anatomical_limits",
            "character_evaluate_balance",
            "character_generate_gait_clip",
            "character_generate_action_clip",
            "mesh_simulate_rope_whip",
            "mesh_apply_foliage_sway",
            "mesh_fracture_voronoi",
            "mesh_create_blondel_stairs",
            "scene_snap_modular_socket",
            "scene_evaluate_environment_dynamics",
        ];

        let legacy_defs = super::legacy_tool_definitions();
        let legacy_map: BTreeMap<&str, &serde_json::Value> = legacy_defs
            .iter()
            .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(|n| (n, t)))
            .collect();

        // SP-01 & SP-02 regression guards via Layer-2 describe_action: removed phantom / wrong-named keys.
        let snap_desc =
            super::schema_registry::describe_action("scene_spatial", "snap_modular_socket", None)
                .expect("snap_modular_socket schema");
        let snap_props = snap_desc["parameters"]["properties"]
            .as_object()
            .expect("snap_modular_socket properties");
        assert!(
            !snap_props.contains_key("socket_name"),
            "phantom key 'socket_name' must not exist in scene_spatial.snap_modular_socket"
        );
        assert!(snap_props.contains_key("source_socket"));
        assert!(snap_props.contains_key("target_socket"));
        assert!(snap_props.contains_key("oppose_forward"));

        let sdf_desc = super::schema_registry::describe_action("voxel", "sdf_cutout", None)
            .expect("sdf_cutout schema");
        let sdf_props = sdf_desc["parameters"]["properties"]
            .as_object()
            .expect("sdf_cutout properties");
        assert!(
            !sdf_props.contains_key("kind"),
            "wrong key 'kind' must not exist in voxel.sdf_cutout properties (use 'cutout_kind')"
        );
        assert!(sdf_props.contains_key("cutout_kind"));

        // Full field-by-field parity across all 22 M2-M6 tools via Layer-2 describe_action (SP-01..SP-04, GS5).
        for legacy_name in M2_M6_TOOLS {
            let entry = GROUPED_TOOL_DISPATCH
                .iter()
                .find(|e| e.legacy_name == legacy_name)
                .unwrap_or_else(|| panic!("missing dispatch entry for {legacy_name}"));
            let desc = super::schema_registry::describe_action(entry.group, entry.action, None)
                .expect("describe_action");
            let g_props = desc["parameters"]["properties"]
                .as_object()
                .expect("describe_action properties");
            let l_props = legacy_map[legacy_name]["inputSchema"]["properties"]
                .as_object()
                .expect("legacy properties");

            for (l_key, l_spec) in l_props {
                let g_key: &str = if l_key == "action" {
                    entry.inner_action_key.unwrap_or("action")
                } else {
                    l_key.as_str()
                };

                let g_spec = g_props.get(g_key).unwrap_or_else(|| {
                    panic!(
                        "Layer-2 {}.{} (legacy='{}') is missing property '{}' (legacy '{}')",
                        entry.group, entry.action, legacy_name, g_key, l_key
                    )
                });
                assert_eq!(
                    g_spec.get("type"),
                    l_spec.get("type"),
                    "JSON type conflict on {}.{} ({})",
                    entry.group,
                    g_key,
                    legacy_name
                );
                assert_eq!(
                    g_spec.get("enum"),
                    l_spec.get("enum"),
                    "enum mismatch on {}.{} ({})",
                    entry.group,
                    g_key,
                    legacy_name
                );
            }
        }
        // Also verify grouped_key_for_legacy_param remains active for auto-merged flat schemas.
        assert_eq!(
            grouped_key_for_legacy_param("mesh_sdf_cutout", "seed"),
            Some("rng_seed")
        );

        // Verify alias remaps in resolve_grouped_tool_call (SP-01, SP-03, SP-04).
        let (lname, largs) = resolve_grouped_tool_call(
            "voxel",
            &json!({ "action": "sdf_cutout", "kind": "box", "rng_seed": 7 }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(lname, "mesh_sdf_cutout");
        assert_eq!(largs["cutout_kind"], json!("box"));
        assert_eq!(largs["seed"], json!(7));

        let (lname, largs) = resolve_grouped_tool_call(
            "scene_spatial",
            &json!({ "action": "causal_trace", "traversal_direction": "in", "max_hops": 2 }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(lname, "scene_causal_trace");
        assert_eq!(largs["direction"], json!("in"));

        let (lname, largs) = resolve_grouped_tool_call(
            "mesh_edit",
            &json!({ "action": "engrave_knife_cut", "points_2d": [[-0.2, 0.0], [0.2, 0.0]], "transform_scale": [1.0, 2.0, 1.0] }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(lname, "mesh_engrave_knife_cut");
        assert_eq!(largs["scale"], json!([1.0, 2.0, 1.0]));

        let (lname, largs) = resolve_grouped_tool_call(
            "mesh_material",
            &json!({ "action": "analyze_curvature_uv", "texture_size": 1024 }),
        )
        .unwrap()
        .unwrap();
        assert_eq!(lname, "mesh_analyze_curvature_uv");
        assert_eq!(largs["texture_resolution"], json!(1024));

        // Live grouped roundtrip using exact schema-conformant keys for previously un-callable tools.
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_r0_schema_parity_test");

        let sdf = execute_tool_call(
            "voxel",
            &json!({
                "action": "sdf_cutout",
                "name": "GroupedSdfBox",
                "cutout_kind": "box",
                "host_half_extents": [1.0, 1.0, 1.0],
                "cutout_center": [0.0, 0.0, 0.9],
                "cutout_half_extents": [0.25, 0.25, 0.25],
                "resolution": 8
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("grouped voxel(sdf_cutout) with cutout_kind");
        assert_eq!(sdf["ok"], json!(true));
        let sdf_id = sdf["node_id"].as_u64().unwrap();

        let snapped = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "snap_modular_socket",
                "node_id": sdf_id,
                "oppose_forward": true,
                "source_socket": { "position": [0.0, 0.0, -1.0], "forward": [0.0, 0.0, -1.0], "up": [0.0, 1.0, 0.0] },
                "target_socket": { "position": [2.0, 0.0, 0.0], "forward": [1.0, 0.0, 0.0], "up": [0.0, 1.0, 0.0] }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("grouped scene_spatial(snap_modular_socket)");
        assert_eq!(snapped["ok"], json!(true));

        let traced = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "causal_trace",
                "node_id": sdf_id,
                "traversal_direction": "out",
                "max_hops": 2
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("grouped scene_spatial(causal_trace) with traversal_direction");
        assert_eq!(traced["ok"], json!(true));

        let curv = execute_tool_call(
            "mesh_material",
            &json!({
                "action": "analyze_curvature_uv",
                "node_id": sdf_id,
                "texture_resolution": 256,
                "include_samples": false
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("grouped mesh_material(analyze_curvature_uv)");
        assert_eq!(curv["ok"], json!(true));
        assert_eq!(curv["uv_texel_density"]["texture_resolution"], json!(256));

        // SP-05 / #17: `sdf_cutout` is canonically routed on `mesh_edit` and permitted across
        // both `LowPoly` (under its 10k triangle ceiling) and `LowMidPoly`, while `voxel(sdf_cutout)`
        // remains a backward-compatible hidden alias.
        let lp_tools =
            super::tool_definitions_for_modes_and_tier(&[], Some(GroupTypeFile::LowPoly));
        let lp_voxel = lp_tools
            .iter()
            .find(|t| t["name"] == "voxel")
            .expect("voxel tool in LowPoly");
        let lp_voxel_actions: Vec<&str> = lp_voxel["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .expect("voxel action enum")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            !lp_voxel_actions.contains(&"sdf_cutout"),
            "voxel action enum must no longer advertise sdf_cutout (moved to mesh_edit)"
        );
        let lp_mesh_edit = lp_tools
            .iter()
            .find(|t| t["name"] == "mesh_edit")
            .expect("mesh_edit tool in LowPoly");
        let lp_mesh_edit_actions: Vec<&str> = lp_mesh_edit["inputSchema"]["properties"]["action"]
            ["enum"]
            .as_array()
            .expect("mesh_edit action enum")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            lp_mesh_edit_actions.contains(&"sdf_cutout"),
            "LowPoly tier must expose sdf_cutout in mesh_edit action enum"
        );
        assert!(
            !lp_mesh_edit_actions.contains(&"smooth_subdivide"),
            "LowPoly tier must still filter smooth_subdivide from mesh_edit action enum"
        );

        let lmp_tools =
            super::tool_definitions_for_modes_and_tier(&[], Some(GroupTypeFile::LowMidPoly));
        let lmp_mesh_edit = lmp_tools
            .iter()
            .find(|t| t["name"] == "mesh_edit")
            .expect("mesh_edit tool in LowMidPoly");
        let lmp_mesh_edit_actions: Vec<&str> = lmp_mesh_edit["inputSchema"]["properties"]["action"]
            ["enum"]
            .as_array()
            .expect("mesh_edit action enum")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            lmp_mesh_edit_actions.contains(&"sdf_cutout"),
            "LowMidPoly tier must retain sdf_cutout in mesh_edit action enum"
        );
        let lp_sdf_alias = super::schema_registry::describe_action(
            "voxel",
            "sdf_cutout",
            Some(GroupTypeFile::LowPoly),
        )
        .expect("LowPoly tier must allow sdf_cutout via backward-compatible voxel alias");
        assert_eq!(lp_sdf_alias["group"], json!("mesh_edit"));
        assert_eq!(
            lp_sdf_alias["parameters"]["properties"]["max_triangles"]["maximum"],
            json!(10_000)
        );
        assert!(
            super::schema_registry::describe_action(
                "mesh_edit",
                "sdf_cutout",
                Some(GroupTypeFile::LowMidPoly)
            )
            .is_ok(),
            "LowMidPoly tier must allow describe_action for mesh_edit.sdf_cutout"
        );
    }

    #[test]
    fn gs3_gs4_progressive_disclosure_describe_resources_args_flatten_and_self_healing_errors() {
        use tessel_core::{GroupPath, GroupTypeFile, RenderRefEntry};

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_gs3_gs4_test");

        // 1. `<group>(action="describe")` supports group summary, single target_action, and batch actions.
        let summary = execute_tool_call(
            "project",
            &json!({ "action": "describe" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("project describe group");
        assert_eq!(summary["ok"], json!(true));
        assert_eq!(summary["action_count"], json!(18));

        let single = execute_tool_call(
            "project",
            &json!({ "action": "describe", "target_action": "export" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("project describe export");
        assert_eq!(single["legacy_name"], json!("project_export"));
        // GS-02 verified: generate_lods is "array", matching translator/project.rs handler.
        assert_eq!(
            single["parameters"]["properties"]["generate_lods"]["type"],
            json!("array")
        );

        let batch = execute_tool_call(
            "mesh_edit",
            &json!({ "action": "describe", "actions": ["set_origin", "add_modifier"] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_edit batch describe");
        assert_eq!(batch["count"], json!(2));
        // GS-03 verified: missing enum values are preserved losslessly.
        let origin_modes = batch["schemas"]["set_origin"]["parameters"]["properties"]["mode"]
            ["enum"]
            .as_array()
            .expect("set_origin mode enum");
        assert!(origin_modes.contains(&json!("center")));
        assert!(origin_modes.contains(&json!("bottom")));
        let mod_kinds = batch["schemas"]["add_modifier"]["parameters"]["properties"]["kind"]
            ["enum"]
            .as_array()
            .expect("add_modifier kind enum");
        for k in ["mirror", "bevel", "solidify", "decimate"] {
            assert!(mod_kinds.contains(&json!(k)));
        }

        // 2. `args` object and `args_json` string flatten without overwriting explicit top-level keys.
        let created_via_args = execute_tool_call(
            "mesh_create",
            &json!({
                "action": "primitive",
                "name": "TopLevelWins",
                "args": { "name": "IgnoredInner", "kind": "cube", "size": 1.0 }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_create with args object");
        let nid1 = created_via_args["node_id"].as_u64().unwrap();
        assert_eq!(scene.nodes[&tessel_core::NodeId(nid1)].name, "TopLevelWins");

        let created_via_json = execute_tool_call(
            "mesh_create",
            &json!({
                "action": "primitive",
                "args_json": "{\"name\":\"GeminiCarrier\",\"kind\":\"cube\",\"size\":0.5}"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_create with args_json");
        let nid2 = created_via_json["node_id"].as_u64().unwrap();
        assert_eq!(
            scene.nodes[&tessel_core::NodeId(nid2)].name,
            "GeminiCarrier"
        );

        // 3. MCP resources: `resources/list`, `resources/templates/list`, `tessel://tools/...`.
        let list_res = dispatch_mcp_message(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "resources/list"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resources/list");
        let resources = list_res["result"]["resources"].as_array().unwrap();
        assert!(resources.iter().any(|r| r["uri"] == "tessel://tools"));

        let tmpl_res = dispatch_mcp_message(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "resources/templates/list"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resources/templates/list");
        let templates = tmpl_res["result"]["resourceTemplates"].as_array().unwrap();
        assert!(templates
            .iter()
            .any(|t| t["uriTemplate"] == "tessel://tools/{group}/{action}"));

        let read_export = dispatch_mcp_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "resources/read",
                "params": { "uri": "tessel://tools/project/export" }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resources/read tessel://tools/project/export");
        let export_doc: serde_json::Value = serde_json::from_str(
            read_export["result"]["contents"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .expect("valid json");
        assert_eq!(export_doc["legacy_name"], json!("project_export"));
        assert_eq!(
            export_doc["parameters"]["properties"]["generate_lods"]["type"],
            json!("array")
        );

        // Tier lock is also enforced on `tessel://tools/{group}/{action}`.
        scene.render_refs.insert(
            GroupPath::single_asset_root(),
            RenderRefEntry::new(GroupPath::single_asset_root(), GroupTypeFile::LowPoly),
        );
        let blocked_res = dispatch_mcp_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "resources/read",
                "params": { "uri": "tessel://tools/mesh_edit/smooth_subdivide" }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resources/read blocked by tier");
        assert!(blocked_res.get("error").is_some());

        let allowed_sdf_res = dispatch_mcp_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 41,
                "method": "resources/read",
                "params": { "uri": "tessel://tools/mesh_edit/sdf_cutout" }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resources/read mesh_edit/sdf_cutout allowed on LowPoly");
        assert!(allowed_sdf_res.get("error").is_none());

        // 4. GS4 Self-healing InvalidArguments error includes compact signature + describe hint.
        let err = execute_tool_call(
            "project",
            &json!({ "action": "export", "format": "invalid_fmt", "filename": "x.glb" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .unwrap_err();
        let err_msg = err.to_string();
        assert!(
            err_msg.contains("Schema: project(action=\"export\"):"),
            "expected self-healing schema signature in error, got: {err_msg}"
        );
        assert!(
            err_msg.contains("project(action=\"describe\", target_action=\"export\")"),
            "expected describe hint in error, got: {err_msg}"
        );
    }

    #[test]
    fn r2_im10_im11_im12_m2_m3_mcp_regressions() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_r2_mcp_regressions");

        // IM-10a: Atomic 1-step Undo when creating M2 mesh with position/rotation_deg/scale.
        let sphere = execute_tool_call(
            "mesh_create_surface_deform",
            &json!({
                "name": "MovedSphere",
                "kind": "quad_sphere",
                "radius": 0.5,
                "subdivisions": 3,
                "position": [2.0, 1.0, -3.0],
                "rotation_deg": [0.0, 45.0, 0.0],
                "scale": [1.0, 1.5, 1.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create moved quad_sphere");
        let sphere_id = tessel_core::NodeId(sphere["node_id"].as_u64().unwrap());
        assert!((scene.nodes[&sphere_id].transform.translation.x - 2.0).abs() < 1e-4);
        history
            .undo(&mut scene)
            .expect("single undo must remove node + transform");
        assert!(
            !scene.nodes.contains_key(&sphere_id),
            "1x Undo must revert create + transform atomically"
        );
        history
            .redo(&mut scene)
            .expect("redo restores node + transform");
        assert!((scene.nodes[&sphere_id].transform.translation.x - 2.0).abs() < 1e-4);

        // IM-10b: Non-destructive host guard refuses overwriting non-box geometry (QuadSphere).
        let err_sdf = execute_tool_call(
            "mesh_sdf_cutout",
            &json!({
                "node_id": sphere_id.0,
                "cutout_kind": "box",
                "cutout_half_extents": [0.2, 0.2, 0.2],
                "resolution": 8
            }),
            &mut scene,
            &mut history,
            &export_dir,
        );
        assert!(
            err_sdf.is_err(),
            "mesh_sdf_cutout must refuse destructive overwrite of a QuadSphere"
        );
        let err_knife = execute_tool_call(
            "mesh_engrave_knife_cut",
            &json!({
                "node_id": sphere_id.0,
                "points_2d": [[-0.2, 0.0], [0.2, 0.0]]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        );
        assert!(
            err_knife.is_err(),
            "mesh_engrave_knife_cut must refuse destructive overwrite of a QuadSphere"
        );

        // Replacing an axis-aligned Cube host IS allowed and atomic on Undo.
        let cube = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": "HostCube", "kind": "cube", "size": 2.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create host cube");
        let cube_id = cube["node_id"].as_u64().unwrap();
        let cut_ok = execute_tool_call(
            "mesh_sdf_cutout",
            &json!({
                "node_id": cube_id,
                "cutout_kind": "box",
                "cutout_center": [0.0, 0.0, 0.9],
                "cutout_half_extents": [0.25, 0.25, 0.25],
                "resolution": 8,
                "position": [5.0, 0.0, 0.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_sdf_cutout on box host succeeds");
        assert_eq!(cut_ok["ok"], json!(true));
        history
            .undo(&mut scene)
            .expect("single undo restores box + position");
        assert!(
            scene.nodes[&tessel_core::NodeId(cube_id)]
                .transform
                .translation
                .x
                .abs()
                < 1e-4
        );

        // IM-12: Surface relief veins + emboss max_triangles guard.
        let veins = execute_tool_call(
            "mesh_create_surface_relief",
            &json!({
                "name": "StoneVeins",
                "kind": "veins",
                "target_node_id": cube_id,
                "start_point": [0.0, 0.0, 1.0],
                "direction": [0.0, 1.0, 0.0],
                "steps": 8,
                "branch_depth": 1
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("surface veins");
        assert_eq!(veins["ok"], json!(true));
        let emboss_over = execute_tool_call(
            "mesh_create_surface_relief",
            &json!({
                "kind": "emboss",
                "target_node_id": sphere_id.0,
                "height": 0.02,
                "max_triangles": 10
            }),
            &mut scene,
            &mut history,
            &export_dir,
        );
        assert!(
            emboss_over.is_err(),
            "emboss must enforce max_triangles guard"
        );

        // IM-11: Multi-source scene_causal_impact filters lineage strictly to requested sources.
        let extra = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": "UnrelatedCube", "kind": "cube", "size": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("unrelated cube");
        let extra_id = extra["node_id"].as_u64().unwrap();
        execute_tool_call(
            "scene_set_node_visibility",
            &json!({ "node_id": extra_id, "visible": false }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("hide unrelated cube");

        let impact = execute_tool_call(
            "scene_causal_impact",
            &json!({ "node_ids": [sphere_id.0, cube_id], "include_lineage": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("multi-source causal impact");
        let unrelated_key = format!("node:{extra_id}");
        for entry in impact["lineage"].as_array().expect("lineage array") {
            let ents = entry["entities"].as_array().expect("entities");
            assert!(
                !ents.iter().any(|v| v.as_str() == Some(&unrelated_key)),
                "multi-source lineage must not leak unrelated node {unrelated_key}: {entry}"
            );
        }
    }

    #[test]
    fn r3_im26_im30_m4_m5_mcp_regressions() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_r3_mcp_regressions");

        // IM-30a: mesh_create_math_curve with position is atomic (1x Undo removes node + transform)
        // and phyllotaxis petals carry valid UVs.
        let phyllo = execute_tool_call(
            "mesh_create_math_curve",
            &json!({
                "name": "Sunflower",
                "kind": "phyllotaxis",
                "count": 12,
                "position": [3.0, 0.5, -1.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("phyllotaxis curve");
        let pid = tessel_core::NodeId(phyllo["node_id"].as_u64().unwrap());
        assert!((scene.nodes[&pid].transform.translation.x - 3.0).abs() < 1e-4);
        let mesh = &scene.lowpoly_meshes[&pid];
        assert!(mesh.faces.iter().all(|f| f.uvs.len() == f.vertices.len()));
        history
            .undo(&mut scene)
            .expect("single undo must remove phyllotaxis + transform");
        assert!(!scene.nodes.contains_key(&pid));

        // IM-30b: character_generate_gait_clip reports clamped duration_secs & case-insensitive side_hop.
        execute_tool_call(
            "character_apply_biped_rig",
            &json!({ "preset": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply humanoid rig");

        let gait = execute_tool_call(
            "character_generate_gait_clip",
            &json!({ "name": "ClampedWalk", "speed_mps": 1.4, "duration_secs": 0.01 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("clamped gait");
        assert!((gait["duration_secs"].as_f64().unwrap() - 0.2).abs() < 1e-5);

        let hop_left = execute_tool_call(
            "character_generate_action_clip",
            &json!({ "action": "side_hop", "direction": "Left" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("case-insensitive Left side_hop");
        assert_eq!(hop_left["telemetry"]["direction_sign"], json!(-1.0));

        // IM-25 & IM-26: evaluate_balance reports non-zero signed_margin_m and valid CoM/hull telemetry.
        let bal = execute_tool_call(
            "character_evaluate_balance",
            &json!({ "species": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("evaluate balance");
        assert!(bal["support_polygon_vertices"].as_u64().unwrap() >= 3);
        assert!(bal["signed_margin_m"].as_f64().unwrap().abs() > 0.0);
    }

    #[test]
    fn r4_im16_im22_m6_mcp_regressions() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_r4_m6_mcp_test");

        // IM-16 + IM-22a: Fracture translated QuadSphere -> inherits transform, single atomic Undo.
        let sph = execute_tool_call(
            "mesh_create_surface_deform",
            &json!({ "name": "FragSphere", "kind": "quad_sphere", "radius": 1.0, "subdivisions": 2, "position": [3.0, 1.0, -2.0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create quad sphere");
        let sph_id = tessel_core::NodeId(sph["node_id"].as_u64().unwrap());
        let frac = execute_tool_call(
            "mesh_fracture_voronoi",
            &json!({ "node_id": sph_id.0, "seed_count": 6, "explode_offset": 0.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("fracture quad sphere");
        let shard_ids: Vec<tessel_core::NodeId> = frac["shard_node_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| tessel_core::NodeId(v.as_u64().unwrap()))
            .collect();
        assert_eq!(shard_ids.len(), 6);
        assert!(!scene.nodes[&sph_id].visible);
        for &sid in &shard_ids {
            let tr = scene.nodes[&sid].transform;
            assert!((tr.translation - glam::Vec3::new(3.0, 1.0, -2.0)).length() < 1e-4);
        }
        // Single Undo must remove ALL shards AND restore source visibility!
        history.undo(&mut scene).expect("single undo for fracture");
        assert!(scene.nodes[&sph_id].visible);
        for &sid in &shard_ids {
            assert!(!scene.nodes.contains_key(&sid));
        }

        // IM-16 + IM-22d: Blondel stairs with position -> single atomic Undo, and non-convex stairs rejected by Voronoi.
        let stairs = execute_tool_call(
            "mesh_create_blondel_stairs",
            &json!({ "name": "PosStairs", "total_rise_m": 2.0, "position": [1.5, 0.0, 2.5] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create positioned stairs");
        let stairs_id = tessel_core::NodeId(stairs["node_id"].as_u64().unwrap());
        assert!((scene.nodes[&stairs_id].transform.translation.x - 1.5).abs() < 1e-4);
        assert!(execute_tool_call(
            "mesh_fracture_voronoi",
            &json!({ "node_id": stairs_id.0, "seed_count": 4 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        history
            .undo(&mut scene)
            .expect("single undo removes stairs + position");
        assert!(!scene.nodes.contains_key(&stairs_id));

        // IM-22b: Modular socket snap preserves non-uniform scale AND lands flush (gap < 1e-4).
        let module = execute_tool_call(
            "mesh_create_primitive",
            &json!({ "name": "ScaledModule", "kind": "cube", "size": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create module");
        let mod_id = tessel_core::NodeId(module["node_id"].as_u64().unwrap());
        execute_tool_call(
            "scene_set_node_transform",
            &json!({ "node_id": mod_id.0, "scale": [2.0, 1.5, 3.0] }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scale module");
        let snap = execute_tool_call(
            "scene_snap_modular_socket",
            &json!({
                "node_id": mod_id.0,
                "oppose_forward": true,
                "source_socket": { "position": [0.5, 0.2, -0.5], "forward": [0.0, 0.0, -1.0], "up": [0.0, 1.0, 0.0] },
                "target_socket": { "position": [4.0, 1.0, 2.0], "forward": [1.0, 0.0, 0.0], "up": [0.0, 1.0, 0.0] }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("snap scaled module");
        assert!(snap["gap_distance_m"].as_f64().unwrap() < 1e-4);
        let tr = scene.nodes[&mod_id].transform;
        assert!((tr.scale - glam::Vec3::new(2.0, 1.5, 3.0)).length() < 1e-4);
        let world_mat =
            glam::Mat4::from_scale_rotation_translation(tr.scale, tr.rotation, tr.translation);
        let snapped_pt = world_mat.transform_point3(glam::Vec3::new(0.5, 0.2, -0.5));
        assert!(snapped_pt.distance(glam::Vec3::new(4.0, 1.0, 2.0)) < 1e-4);

        // IM-22c: simulate_rope_whip(bake_to_rig=true) merges into existing CharacterRig & reverts in 1 Undo.
        execute_tool_call(
            "character_apply_biped_rig",
            &json!({ "preset": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply humanoid rig");
        let orig_bone_count = scene.character_rig.as_ref().unwrap().bones.len();
        let orig_anim_count = scene.character_rig.as_ref().unwrap().animations.len();
        let rope = execute_tool_call(
            "mesh_simulate_rope_whip",
            &json!({
                "name": "MergedWhip",
                "particle_count": 8,
                "steps": 6,
                "bake_to_rig": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("simulate rope with rig merge");
        let rope_id = tessel_core::NodeId(rope["node_id"].as_u64().unwrap());
        let rig = scene.character_rig.as_ref().unwrap();
        assert_eq!(rig.bones.len(), orig_bone_count + 7);
        assert!(rig.bones.iter().any(|b| b.name == "LeftCalf"));
        assert!(rig.bones.iter().any(|b| b.name == "Rope_0"));
        assert_eq!(rig.animations.len(), orig_anim_count + 1);
        // Single Undo removes rope mesh AND restores pre-merge CharacterRig!
        history
            .undo(&mut scene)
            .expect("single undo for rope + rig merge");
        assert!(!scene.nodes.contains_key(&rope_id));
        assert_eq!(
            scene.character_rig.as_ref().unwrap().bones.len(),
            orig_bone_count
        );
    }
    #[test]
    fn r5_im23_im31_all_22_m2_to_m6_grouped_api_e2e_and_anti_tautology() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_r5_22_grouped_e2e");

        // 1. mesh_create(surface_deform): quad_sphere watertight convex mesh
        let qsphere = execute_tool_call(
            "mesh_create",
            &json!({ "action": "surface_deform", "kind": "quad_sphere", "name": "R5Sphere", "radius": 0.6, "subdivisions": 4 }),
            &mut scene, &mut history, &export_dir,
        ).expect("1: mesh_create.surface_deform");
        let sphere_id = qsphere["node_id"].as_u64().unwrap();
        assert!(
            tessel_core::validate_mesh_topology(
                &scene.lowpoly_meshes[&tessel_core::NodeId(sphere_id)]
            )
            .is_clean
        );

        // 2. voxel(sdf_cutout): thin_slit cutout
        let sdf = execute_tool_call(
            "voxel",
            &json!({
                "action": "sdf_cutout", "name": "R5Sdf", "cutout_kind": "thin_slit",
                "host_half_extents": [1.0, 1.0, 1.0],
                "points_2d": [[-0.4, 0.0], [0.4, 0.0]],
                "slit_width": 0.12, "depth": 0.25, "resolution": 16
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("2: voxel.sdf_cutout");
        let sdf_id = sdf["node_id"].as_u64().unwrap();
        assert!(
            tessel_core::validate_mesh_topology(
                &scene.lowpoly_meshes[&tessel_core::NodeId(sdf_id)]
            )
            .is_clean
        );

        // 3. mesh_edit(engrave_knife_cut): S-curve groove watertight
        let knife = execute_tool_call(
            "mesh_edit",
            &json!({
                "action": "engrave_knife_cut", "name": "R5Knife",
                "host_half_extents": [1.0, 1.0, 1.0],
                "points_2d": [[-0.4, -0.2], [-0.1, 0.2], [0.1, -0.2], [0.4, 0.2]],
                "max_depth": 0.06, "blade_angle_deg": 60.0
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("3: mesh_edit.engrave_knife_cut");
        let knife_id = knife["node_id"].as_u64().unwrap();
        let knife_topo = tessel_core::validate_mesh_topology(
            &scene.lowpoly_meshes[&tessel_core::NodeId(knife_id)],
        );
        assert!(
            knife_topo.is_clean,
            "knife_cut topology not clean: {knife_topo:?}"
        );

        // 4. mesh_create(surface_relief): veins over sphere
        let relief = execute_tool_call(
            "mesh_create",
            &json!({
                "action": "surface_relief", "kind": "veins", "name": "R5Veins",
                "target_node_id": sphere_id, "start_point": [0.0, 0.0, 0.6],
                "direction": [0.0, 1.0, 0.0], "steps": 8, "branch_depth": 1
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("4: mesh_create.surface_relief");
        assert!(relief["triangles"].as_u64().unwrap() >= 24);

        // 5. mesh_create(blade): parametric saber blade with fuller
        let blade = execute_tool_call(
            "mesh_create",
            &json!({ "action": "blade", "name": "R5Blade", "length": 0.8, "grind": "saber", "fuller": true, "include_guard": true, "include_handle": true }),
            &mut scene, &mut history, &export_dir,
        ).expect("5: mesh_create.blade");
        assert!(blade["triangles"].as_u64().unwrap() >= 40);

        // 6 & 7. scene_spatial(causal_trace) & scene_spatial(causal_impact)
        let trace = execute_tool_call(
            "scene_spatial",
            &json!({ "action": "causal_trace", "node_id": sphere_id, "traversal_direction": "both", "max_hops": 2 }),
            &mut scene, &mut history, &export_dir,
        ).expect("6: scene_spatial.causal_trace");
        assert_eq!(trace["ok"], json!(true));
        let impact = execute_tool_call(
            "scene_spatial",
            &json!({ "action": "causal_impact", "node_id": sphere_id }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("7: scene_spatial.causal_impact");
        assert_eq!(impact["ok"], json!(true));

        // 8. mesh_edit(deform_nonlinear): bend actually moves vertices
        let pre_bend = scene.lowpoly_meshes[&tessel_core::NodeId(sdf_id)]
            .vertices
            .clone();
        execute_tool_call(
            "mesh_edit",
            &json!({ "action": "deform_nonlinear", "node_id": sdf_id, "kind": "bend", "axis": "y", "curve_axis": "x", "angle_deg": 30.0 }),
            &mut scene, &mut history, &export_dir,
        ).expect("8: mesh_edit.deform_nonlinear");
        let bend_disp = scene.lowpoly_meshes[&tessel_core::NodeId(sdf_id)]
            .vertices
            .iter()
            .zip(pre_bend.iter())
            .map(|(a, b)| a.distance(*b))
            .fold(0.0f32, f32::max);
        assert!(
            bend_disp > 0.05,
            "bend must visibly deform mesh, disp={bend_disp}"
        );

        // 9. mesh_edit(solidify_shell): plane -> closed box with inner & rim faces
        let plane = execute_tool_call(
            "mesh_create",
            &json!({ "action": "primitive", "name": "R5Plane", "kind": "plane", "size": 1.0 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create plane");
        let plane_id = plane["node_id"].as_u64().unwrap();
        let shell = execute_tool_call(
            "mesh_edit",
            &json!({ "action": "solidify_shell", "node_id": plane_id, "thickness": 0.1, "rim_bridge": true }),
            &mut scene, &mut history, &export_dir,
        ).expect("9: mesh_edit.solidify_shell");
        assert!(shell["rim_faces"].as_u64().unwrap() >= 4);

        // 10. mesh_create(math_curve): sloped catenary
        let cat = execute_tool_call(
            "mesh_create",
            &json!({ "action": "math_curve", "kind": "catenary", "name": "R5Cable", "start": [0.0, 1.0, 0.0], "end": [2.0, 2.0, 0.0], "sag": 0.4 }),
            &mut scene, &mut history, &export_dir,
        ).expect("10: mesh_create.math_curve");
        assert!(cat["triangles"].as_u64().unwrap() >= 48);

        // 11. mesh_material(analyze_curvature_uv): UV'd sphere curvature/UV + un-UV'd mesh uniformity 0.0
        let curv = execute_tool_call(
            "mesh_material",
            &json!({ "action": "analyze_curvature_uv", "node_id": sphere_id, "texture_resolution": 512, "include_samples": true }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("11: mesh_material.analyze_curvature_uv");
        assert!(curv["curvature"]["mean_abs_curvature"].as_f64().unwrap() > 0.5);
        assert!(curv["curvature"]["convex_vertex_count"].as_u64().unwrap() > 0);
        assert!(!curv["curvature"]["samples"].as_array().unwrap().is_empty());
        assert!(
            curv["uv_texel_density"]["uniformity_ratio"]
                .as_f64()
                .unwrap()
                > 0.85
        );
        let no_uv = execute_tool_call(
            "mesh_material",
            &json!({ "action": "analyze_curvature_uv", "node_id": sdf_id, "texture_resolution": 512 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("11b: analyze_curvature_uv on un-UVd mesh");
        assert_eq!(no_uv["uv_texel_density"]["uniformity_ratio"], json!(0.0));

        // 12. scene_lighting(apply_three_point_lighting)
        let lights_before = scene.scene_lights.len();
        execute_tool_call(
            "scene_lighting",
            &json!({ "action": "apply_three_point_lighting", "node_id": sphere_id, "preset": "neutral_studio" }),
            &mut scene, &mut history, &export_dir,
        ).expect("12: scene_lighting.apply_three_point_lighting");
        assert_eq!(scene.scene_lights.len(), lights_before + 3);

        // Setup humanoid rig for M5 tools (13..16)
        execute_tool_call(
            "character_rig",
            &json!({ "action": "apply_biped_rig", "preset": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply humanoid rig");

        // 13. character_rig(apply_anatomical_limits)
        let lim = execute_tool_call(
            "character_rig",
            &json!({ "action": "apply_anatomical_limits", "species": "humanoid", "clamp_current_pose": true }),
            &mut scene, &mut history, &export_dir,
        ).expect("13: character_rig.apply_anatomical_limits");
        assert!(lim["matched_bones"].as_u64().unwrap() >= 8);

        // 14. character_rig(evaluate_balance)
        let bal = execute_tool_call(
            "character_rig",
            &json!({ "action": "evaluate_balance", "species": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("14: character_rig.evaluate_balance");
        assert_eq!(bal["is_balanced"], json!(true));
        assert!(bal["signed_margin_m"].as_f64().unwrap() > 0.02);

        // 15. character_anim(generate_gait_clip)
        let gait = execute_tool_call(
            "character_anim",
            &json!({ "action": "generate_gait_clip", "name": "R5Jog", "species": "humanoid", "speed_mps": 3.2, "duration_secs": 0.8, "fps": 12 }),
            &mut scene, &mut history, &export_dir,
        ).expect("15: character_anim.generate_gait_clip");
        assert_eq!(gait["gait_mode"], json!("jog_trot"));

        // 16. character_anim(generate_action_clip): power_slide moves forward (+Z)
        let slide = execute_tool_call(
            "character_anim",
            &json!({ "action": "generate_action_clip", "clip_action": "power_slide", "name": "R5Slide", "initial_speed_mps": 5.0, "fps": 12 }),
            &mut scene, &mut history, &export_dir,
        ).expect("16: character_anim.generate_action_clip");
        assert_eq!(slide["ok"], json!(true));
        let rig = scene.character_rig.as_ref().unwrap();
        let slide_clip = rig
            .animations
            .iter()
            .find(|c| c.name == "R5Slide")
            .expect("R5Slide");
        let root_z_end = slide_clip.channels[0]
            .keyframes
            .last()
            .unwrap()
            .translation
            .z;
        assert!(
            root_z_end > 0.05,
            "PowerSlide must move forward along +Z, got {root_z_end}"
        );

        // 17. character_rig(simulate_rope_whip)
        let rope = execute_tool_call(
            "character_rig",
            &json!({ "action": "simulate_rope_whip", "name": "R5Rope", "particle_count": 10, "steps": 8 }),
            &mut scene, &mut history, &export_dir,
        ).expect("17: character_rig.simulate_rope_whip");
        assert!(rope["triangles"].as_u64().unwrap() >= 100);

        // 18. mesh_edit(apply_foliage_sway)
        let pre_f = scene.lowpoly_meshes[&tessel_core::NodeId(plane_id)]
            .vertices
            .clone();
        execute_tool_call(
            "mesh_edit",
            &json!({ "action": "apply_foliage_sway", "node_id": plane_id, "time_s": 0.9 }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("18: mesh_edit.apply_foliage_sway");
        let f_disp = scene.lowpoly_meshes[&tessel_core::NodeId(plane_id)]
            .vertices
            .iter()
            .zip(pre_f.iter())
            .map(|(a, b)| a.distance(*b))
            .fold(0.0f32, f32::max);
        assert!(
            f_disp > 1e-3,
            "foliage sway must displace shell top, disp={f_disp}"
        );

        // 19. mesh_edit(fracture_voronoi) on QuadSphere (non-cubic convex mesh!)
        let frac = execute_tool_call(
            "mesh_edit",
            &json!({ "action": "fracture_voronoi", "node_id": sphere_id, "seed_count": 6, "seed": 42 }),
            &mut scene, &mut history, &export_dir,
        ).expect("19: mesh_edit.fracture_voronoi on QuadSphere");
        assert_eq!(frac["shard_count"], json!(6));
        assert_eq!(frac["watertight_shard_count"], json!(6));

        // 20. mesh_create(blondel_stairs)
        let stairs = execute_tool_call(
            "mesh_create",
            &json!({ "action": "blondel_stairs", "name": "R5Stairs", "total_rise_m": 2.4, "width_m": 1.2 }),
            &mut scene, &mut history, &export_dir,
        ).expect("20: mesh_create.blondel_stairs");
        let stair_id = stairs["node_id"].as_u64().unwrap();
        assert!(
            tessel_core::validate_mesh_topology(
                &scene.lowpoly_meshes[&tessel_core::NodeId(stair_id)]
            )
            .is_clean
        );

        // 21. scene_spatial(snap_modular_socket)
        let snap = execute_tool_call(
            "scene_spatial",
            &json!({
                "action": "snap_modular_socket", "node_id": stair_id, "oppose_forward": true,
                "source_socket": { "position": [0.0, 0.0, 0.0], "forward": [0.0, 0.0, -1.0], "up": [0.0, 1.0, 0.0] },
                "target_socket": { "position": [2.0, 0.0, 1.0], "forward": [1.0, 0.0, 0.0], "up": [0.0, 1.0, 0.0] }
            }),
            &mut scene, &mut history, &export_dir,
        ).expect("21: scene_spatial.snap_modular_socket");
        assert!(snap["gap_distance_m"].as_f64().unwrap() < 1e-4);

        // 22. scene_spatial(evaluate_environment_dynamics): sinking heavy body + facial blink
        let sink = execute_tool_call(
            "scene_spatial",
            &json!({ "action": "evaluate_environment_dynamics", "mode": "gerstner_buoyancy", "time_s": 0.5, "body_mass_kg": 10000.0, "body_volume_m3": 0.5 }),
            &mut scene, &mut history, &export_dir,
        ).expect("22: scene_spatial.evaluate_environment_dynamics");
        assert_eq!(sink["is_floating"], json!(false));
    }

    #[test]
    fn issue24_mcp_surface_relief_emboss_sdf_cutout_blade_and_idle_gait() {
        let mut scene = SceneState::default();
        let mut history = HistoryStack::default();
        let export_dir = std::env::temp_dir().join("tessel_issue24_mcp_test");

        // 1. mesh_create_surface_relief(kind="emboss") localizes around points_3d (world & local)
        // and preserves the target mesh's world transform when in_place=false.
        let target = execute_tool_call(
            "mesh_create_surface_deform",
            &json!({
                "name": "Math_SquircleCube",
                "kind": "beveled_cube",
                "half_extents": [0.6, 0.6, 0.6],
                "bevel_radius": 0.15,
                "profile_k": 4.0,
                "edge_segments": 6,
                "position": [26.0, 0.0, -20.0]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create Math_SquircleCube");
        let target_id = target["node_id"].as_u64().unwrap();

        let emboss_world = execute_tool_call(
            "mesh_create_surface_relief",
            &json!({
                "name": "EmbossWorld",
                "kind": "emboss",
                "target_node_id": target_id,
                "height": 0.08,
                "points_3d": [[25.6, 0.6, -19.4], [26.0, 0.6, -19.4], [26.4, 0.6, -19.4]]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("emboss with world-space points_3d");
        let world_id = tessel_core::NodeId(emboss_world["node_id"].as_u64().unwrap());

        let emboss_local = execute_tool_call(
            "mesh_create_surface_relief",
            &json!({
                "name": "EmbossLocal",
                "kind": "emboss",
                "target_node_id": target_id,
                "height": 0.08,
                "points_3d": [[-0.4, 0.6, 0.6], [0.0, 0.6, 0.6], [0.4, 0.6, 0.6]]
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("emboss with local-space points_3d");
        let local_id = tessel_core::NodeId(emboss_local["node_id"].as_u64().unwrap());

        for nid in [world_id, local_id] {
            let pos = scene.nodes[&nid].transform.translation;
            assert!(
                (pos - glam::Vec3::new(26.0, 0.0, -20.0)).length() < 1e-4,
                "spawned emboss node must inherit target world position, got {pos:?}"
            );
            let m = &scene.lowpoly_meshes[&nid];
            let (lo, hi) = m.bounds();
            assert!((lo.x - (-0.6)).abs() < 1e-5, "lo.x={}", lo.x);
            assert!((hi.x - 0.6).abs() < 1e-5, "hi.x={}", hi.x);
            assert!(lo.y.abs() < 1e-5, "lo.y={}", lo.y);
            assert!((hi.y - 1.2).abs() < 1e-5, "hi.y={}", hi.y);
            assert!((lo.z - (-0.6)).abs() < 1e-5, "lo.z={}", lo.z);
            assert!(
                (hi.z - 0.68).abs() < 5e-3,
                "expected localized +Z emboss peak ~0.68, got {}",
                hi.z
            );
            let rep = tessel_core::validate_mesh_topology(m);
            assert!(
                rep.is_clean,
                "embossed node must pass topology check: {rep:?}"
            );
        }

        // Single undo removes the second embossed node cleanly.
        history.undo(&mut scene).expect("undo emboss");
        assert!(!scene.nodes.contains_key(&local_id));

        // 2. mesh_sdf_cutout(cutout_kind="thin_slit") enforces Nyquist cell_size <= slit_width / 2.
        let slit = execute_tool_call(
            "mesh_sdf_cutout",
            &json!({
                "cutout_kind": "thin_slit",
                "face_axis": "+z",
                "host_half_extents": [1.0, 1.0, 0.5],
                "slit_width": 0.03,
                "depth": 0.3,
                "resolution": 24
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("thin_slit cutout");
        assert!(
            slit["local_cell_size"].as_f64().unwrap() <= 0.015 + 1e-6,
            "thin_slit local_cell_size violated Nyquist: {slit}"
        );
        assert_eq!(slit["is_watertight"], json!(true));
        let slit_id = tessel_core::NodeId(slit["node_id"].as_u64().unwrap());
        assert!(tessel_core::validate_mesh_topology(&scene.lowpoly_meshes[&slit_id]).is_clean);

        // 3. mesh_sdf_cutout(cutout_kind="organic") noise & swept-spline modes are watertight & clean.
        let organic_noise = execute_tool_call(
            "mesh_sdf_cutout",
            &json!({
                "cutout_kind": "organic",
                "host_half_extents": [1.0, 1.0, 0.5],
                "radius": 0.45,
                "noise_amplitude": 0.12,
                "noise_frequency": 3.0,
                "octaves": 3,
                "smooth_k": 0.06,
                "resolution": 20,
                "seed": 42
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("organic noise cutout");
        assert_eq!(organic_noise["is_watertight"], json!(true));
        let org_id = tessel_core::NodeId(organic_noise["node_id"].as_u64().unwrap());
        let org_rep = tessel_core::validate_mesh_topology(&scene.lowpoly_meshes[&org_id]);
        assert!(
            org_rep.is_clean,
            "organic noise cutout must be clean: {org_rep:?}"
        );

        let organic_spline = execute_tool_call(
            "mesh_sdf_cutout",
            &json!({
                "cutout_kind": "organic",
                "host_half_extents": [1.0, 1.0, 0.5],
                "curve_points": [[-0.5, -0.1, 0.48], [0.0, 0.2, 0.45], [0.5, -0.1, 0.48]],
                "radii": [0.22, 0.28, 0.20],
                "noise_amplitude": 0.0,
                "smooth_k": 0.05,
                "resolution": 20
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("organic spline cutout");
        assert_eq!(organic_spline["is_watertight"], json!(true));
        let sp_id = tessel_core::NodeId(organic_spline["node_id"].as_u64().unwrap());
        let sp_rep = tessel_core::validate_mesh_topology(&scene.lowpoly_meshes[&sp_id]);
        assert!(
            sp_rep.is_clean,
            "organic spline cutout must be clean: {sp_rep:?}"
        );

        // 4a. mesh_create_blade(grind="hollow", tip="tanto") has 0 slivers and bounded texel density.
        let blade = execute_tool_call(
            "mesh_create_blade",
            &json!({
                "grind": "hollow",
                "tip": "tanto",
                "fuller": true,
                "distal_taper_beta": 1.5,
                "handle_superellipse_k": 3.5,
                "length": 0.75,
                "include_guard": true,
                "include_handle": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create hollow tanto blade");
        let blade_id = tessel_core::NodeId(blade["node_id"].as_u64().unwrap());
        let blade_rep = tessel_core::validate_mesh_topology(&scene.lowpoly_meshes[&blade_id]);
        assert!(blade_rep.is_clean, "blade must be clean: {blade_rep:?}");
        assert_eq!(blade_rep.sliver_triangles, 0);
        assert!(
            blade_rep.texel_density_ratio < 5.0,
            "blade texel_density_ratio must be bounded, got {}",
            blade_rep.texel_density_ratio
        );

        // 4b. character_generate_gait_clip(speed_mps=0.0) reports stride_length_m: 0.0.
        execute_tool_call(
            "character_apply_biped_rig",
            &json!({ "preset": "humanoid" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("apply biped rig");
        let idle = execute_tool_call(
            "character_generate_gait_clip",
            &json!({
                "species": "humanoid",
                "speed_mps": 0.0,
                "leg_length_m": 0.9,
                "duration_secs": 1.0,
                "fps": 12
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("generate idle gait clip");
        assert_eq!(idle["gait_mode"], json!("idle"));
        assert_eq!(idle["froude_number"], json!(0.0));
        assert_eq!(idle["duty_factor"], json!(1.0));
        assert_eq!(idle["stride_length_m"], json!(0.0));
    }

    #[test]
    fn dt1_mcp_tiers_resource_describe_tiers_and_describe_metadata() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_dt1_mcp_test");

        // 1. `resources/list` exposes `tessel://tiers`.
        let list_res = dispatch_mcp_message(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "resources/list"}),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resources/list");
        let resources = list_res["result"]["resources"].as_array().unwrap();
        assert!(resources.iter().any(|r| r["uri"] == "tessel://tiers"));

        // 2. `resources/read` on `tessel://tiers` returns all 6 authoritative tiers.
        let tiers_res = dispatch_mcp_message(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "resources/read",
                "params": { "uri": "tessel://tiers" }
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("resources/read tessel://tiers");
        let tiers_doc: serde_json::Value =
            serde_json::from_str(tiers_res["result"]["contents"][0]["text"].as_str().unwrap())
                .expect("valid tiers json");
        assert_eq!(tiers_doc["ok"], json!(true));
        assert_eq!(tiers_doc["tier_count"], json!(6));
        assert_eq!(
            tiers_doc["by_type_file"]["low-poly"]["max_triangles_per_mesh"],
            json!(10_000)
        );
        assert_eq!(
            tiers_doc["by_type_file"]["mid-high-poly"]["max_triangles_per_mesh"],
            json!(250_000)
        );
        assert_eq!(tiers_doc["rejected_type_files"], json!(["high-poly"]));

        // 3. `project(action="describe_tiers")` works both unfiltered and filtered, even in View Renderer mode.
        scene.view_renderer.active = true;
        let full_tool = execute_tool_call(
            "project",
            &json!({ "action": "describe_tiers" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("project(describe_tiers) allowed in View Renderer");
        assert_eq!(full_tool["tier_count"], json!(6));

        let single_tool = execute_tool_call(
            "project",
            &json!({ "action": "describe_tiers", "type_file": "mid-poly" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("project(describe_tiers, mid-poly)");
        assert_eq!(single_tool["type_file"], json!("mid-poly"));
        assert_eq!(
            single_tool["spec"]["max_triangles_per_mesh"],
            json!(100_000)
        );
        assert!(execute_tool_call(
            "project",
            &json!({ "action": "describe_tiers", "type_file": "high-poly" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // 4. `<group>(action="describe", target_action=...)` includes domain, allowed_type_files, tier_limits.
        let desc_sculpt = execute_tool_call(
            "mesh_edit",
            &json!({ "action": "describe", "target_action": "sculpt_stroke" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("describe mesh_edit.sculpt_stroke");
        assert_eq!(desc_sculpt["domain"], json!("poly"));
        assert_eq!(
            desc_sculpt["allowed_type_files"],
            json!(["low-mid-poly", "mid-poly", "mid-high-poly"])
        );
        assert!(desc_sculpt["tier_limits"]["mid-poly"]["max_triangles_per_mesh"] == json!(100_000));

        let desc_voxel = execute_tool_call(
            "voxel",
            &json!({ "action": "describe", "target_action": "fill_box" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("describe voxel.fill_box");
        assert_eq!(desc_voxel["domain"], json!("voxel"));
        assert_eq!(desc_voxel["allowed_type_files"], json!(["voxel"]));
        assert!(desc_voxel["tier_limits"]["voxel"]["max_voxel_coord_abs"].is_number());
    }

    #[test]
    fn dt2_clean_banners_router_ownership_rope_routing_and_direct_group_path() {
        use tessel_core::{GroupPath, GroupTypeFile};

        // 1. Voxel and Pixel tool descriptions NEVER contain poly tier banners across all 4 poly tiers.
        for tier in [
            GroupTypeFile::LowPoly,
            GroupTypeFile::LowMidPoly,
            GroupTypeFile::MidPoly,
            GroupTypeFile::MidHighPoly,
        ] {
            let tools = super::tool_definitions_for_modes_and_tier(&[], Some(tier));
            for domain_tool in ["voxel", "pixel"] {
                let def = tools
                    .iter()
                    .find(|t| t["name"] == domain_tool)
                    .unwrap_or_else(|| panic!("missing tool '{domain_tool}'"));
                let desc = def["description"].as_str().unwrap_or("");
                assert!(
                    !desc.contains("Active tier:") && !desc.contains("max_triangles_per_mesh"),
                    "tool '{domain_tool}' must not carry poly tier banner on {:?}, got: {desc}",
                    tier
                );
            }
            let mc_desc = tools.iter().find(|t| t["name"] == "mesh_create").unwrap()["description"]
                .as_str()
                .unwrap();
            assert!(mc_desc.contains(&format!("Active tier: {}", tier.as_str())));
        }

        // 2. Deprecated alias metadata on voxel(sdf_cutout) and clean poly routing on simulate_rope_whip.
        let vx_sdf_desc =
            super::schema_registry::describe_action("voxel", "sdf_cutout", None).unwrap();
        assert_eq!(vx_sdf_desc["deprecated_alias"], json!(true));
        assert_eq!(
            vx_sdf_desc["canonical_router"],
            json!("mesh_edit(action=\"sdf_cutout\")")
        );
        assert_eq!(vx_sdf_desc["domain"], json!("poly"));

        let mc_rope_desc =
            super::schema_registry::describe_action("mesh_create", "simulate_rope_whip", None)
                .unwrap();
        assert_eq!(mc_rope_desc["domain"], json!("poly"));
        assert_eq!(
            mc_rope_desc["allowed_type_files"],
            json!(["low-poly", "low-mid-poly", "mid-poly", "mid-high-poly"])
        );
        assert!(mc_rope_desc["routing_note"].as_str().is_some());

        // 3. Direct `group_path` on pixel, voxel, mesh_create, simulate_rope_whip(bake_to_rig=false),
        //    and scene_lighting(add_light) inside a mixed `.tesselstudio` scene.
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_dt2_direct_group_path");

        execute_tool_call(
            "project",
            &json!({ "action": "new", "workspace_kind": "tesselstudio" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("new tesselstudio");

        for (child_name, tf) in [
            ("sprites", "pixel"),
            ("voxels", "voxel"),
            ("props", "mid-poly"),
        ] {
            execute_tool_call(
                "scene_node",
                &json!({
                    "action": "create_studio_group",
                    "main_group_name": "world",
                    "child_group_name": child_name,
                    "type_file": tf
                }),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .unwrap_or_else(|e| panic!("create studio group world/{child_name}: {e}"));
        }

        // Clear selection so direct creation MUST rely purely on explicit `group_path`.
        scene.selected_node = None;

        let px_res = execute_tool_call(
            "pixel",
            &json!({
                "action": "create_canvas",
                "name": "DirectSprite",
                "width": 16,
                "height": 16,
                "group_path": "group-scenes/world/sprites"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("pixel create_canvas with direct group_path");
        assert_eq!(px_res["group_path"], json!("group-scenes/world/sprites"));
        let px_id = tessel_core::NodeId(px_res["node_id"].as_u64().unwrap());
        assert_eq!(
            scene.group_path_for_node(px_id),
            Some(&GroupPath::new("group-scenes/world/sprites").unwrap())
        );

        let vx_res = execute_tool_call(
            "voxel",
            &json!({
                "action": "create_volume",
                "name": "DirectVoxel",
                "group_path": "group-scenes/world/voxels"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("voxel create_volume with direct group_path");
        assert_eq!(vx_res["group_path"], json!("group-scenes/world/voxels"));
        let vx_id = tessel_core::NodeId(vx_res["node_id"].as_u64().unwrap());
        assert_eq!(
            scene.group_path_for_node(vx_id),
            Some(&GroupPath::new("group-scenes/world/voxels").unwrap())
        );

        let mc_res = execute_tool_call(
            "mesh_create",
            &json!({
                "action": "primitive",
                "kind": "cube",
                "name": "DirectCrate",
                "group_path": "group-scenes/world/props"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_create primitive with direct group_path");
        assert_eq!(mc_res["group_path"], json!("group-scenes/world/props"));
        let mc_id = tessel_core::NodeId(mc_res["node_id"].as_u64().unwrap());
        assert_eq!(
            scene.group_path_for_node(mc_id),
            Some(&GroupPath::new("group-scenes/world/props").unwrap())
        );

        // Static rope via mesh_create(simulate_rope_whip, bake_to_rig=false) works with direct group_path and leaves rig None.
        let rope_res = execute_tool_call(
            "mesh_create",
            &json!({
                "action": "simulate_rope_whip",
                "name": "DirectStaticRope",
                "particle_count": 8,
                "steps": 4,
                "bake_to_rig": false,
                "group_path": "group-scenes/world/props"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_create simulate_rope_whip static with direct group_path");
        assert_eq!(rope_res["group_path"], json!("group-scenes/world/props"));
        assert_eq!(rope_res["baked_bone_count"], json!(0));
        assert!(scene.character_rig.is_none());

        // Direct `group_path` on scene_lighting(add_light).
        let light_res = execute_tool_call(
            "scene_lighting",
            &json!({
                "action": "add_light",
                "kind": "point",
                "name": "DirectLamp",
                "group_path": "group-scenes/world/props"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("scene_lighting add_light with direct group_path");
        assert_eq!(light_res["group_path"], json!("group-scenes/world/props"));
        let light_id = tessel_core::NodeId(light_res["node_id"].as_u64().unwrap());
        assert_eq!(
            scene.group_path_for_node(light_id),
            Some(&GroupPath::new("group-scenes/world/props").unwrap())
        );

        // Type mismatch & MainGroup violation must be rejected cleanly.
        assert!(execute_tool_call(
            "mesh_create",
            &json!({
                "action": "primitive",
                "kind": "cube",
                "group_path": "group-scenes/world/voxels"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "scene_lighting",
            &json!({
                "action": "add_light",
                "kind": "point",
                "group_path": "group-scenes/world/sprites"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "mesh_create",
            &json!({
                "action": "primitive",
                "kind": "cube",
                "group_path": "group-scenes/world"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
    }

    #[test]
    fn dt3_voxel_convert_to_poly_mesh_convert_poly_tier_and_preflight_tier_group_budgets() {
        use tessel_core::{GroupPath, GroupTypeFile};

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let export_dir = std::env::temp_dir().join("tessel_dt3_mcp_test");

        // 1. Setup mixed `.tesselstudio` scene with pixel, voxel, low-poly, and mid-poly Child Groups.
        execute_tool_call(
            "project",
            &json!({ "action": "new", "workspace_kind": "tesselstudio" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("new tesselstudio");

        for (child, tf) in [
            ("voxels", "voxel"),
            ("low_props", "low-poly"),
            ("mid_hero", "mid-poly"),
            ("sprites", "pixel"),
        ] {
            execute_tool_call(
                "scene_node",
                &json!({
                    "action": "create_studio_group",
                    "main_group_name": "world",
                    "child_group_name": child,
                    "type_file": tf
                }),
                &mut scene,
                &mut history,
                &export_dir,
            )
            .unwrap_or_else(|e| panic!("create child {child}: {e}"));
        }

        // Create voxel volume and fill a 3x3x3 block.
        let vx = execute_tool_call(
            "voxel",
            &json!({
                "action": "create_volume",
                "name": "SculptBlock",
                "group_path": "group-scenes/world/voxels"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create voxel");
        let vx_id = vx["node_id"].as_u64().unwrap();
        execute_tool_call(
            "voxel",
            &json!({
                "action": "fill_box",
                "node_id": vx_id,
                "min": [0, 0, 0],
                "max": [2, 2, 2],
                "palette_index": 4
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("fill voxel box");

        // 2. `voxel(action="convert_to_poly")` targeting an explicit mid-poly Child Group.
        let conv = execute_tool_call(
            "voxel",
            &json!({
                "action": "convert_to_poly",
                "node_id": vx_id,
                "name": "HeroMidMesh",
                "target_type_file": "mid-poly",
                "target_group_path": "group-scenes/world/mid_hero",
                "mode": "greedy"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("voxel.convert_to_poly -> mid-poly Child Group");
        assert_eq!(conv["target_type_file"], json!("mid-poly"));
        assert_eq!(conv["max_triangles_per_mesh"], json!(100_000));
        assert_eq!(conv["group_path"], json!("group-scenes/world/mid_hero"));
        let hero_id = conv["new_node_id"].as_u64().unwrap();
        assert_eq!(
            scene.group_path_for_node(tessel_core::NodeId(hero_id)),
            Some(&GroupPath::new("group-scenes/world/mid_hero").unwrap())
        );

        // Reject mismatched target_type_file vs target_group_path and reject non-poly targets.
        assert!(execute_tool_call(
            "voxel",
            &json!({
                "action": "convert_to_poly",
                "node_id": vx_id,
                "target_type_file": "low-poly",
                "target_group_path": "group-scenes/world/mid_hero"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        assert!(execute_tool_call(
            "voxel",
            &json!({
                "action": "convert_to_poly",
                "node_id": vx_id,
                "target_type_file": "high-poly"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());

        // 3. `mesh_edit(action="convert_poly_tier")` migrating across Child Groups + Undo/Redo.
        let migrated = execute_tool_call(
            "mesh_edit",
            &json!({
                "action": "convert_poly_tier",
                "node_id": hero_id,
                "target_type_file": "low-poly",
                "target_group_path": "group-scenes/world/low_props",
                "update_shading": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_edit.convert_poly_tier mid-poly -> low-poly Child Group");
        assert_eq!(migrated["from_type_file"], json!("mid-poly"));
        assert_eq!(migrated["to_type_file"], json!("low-poly"));
        assert_eq!(
            migrated["group_path"],
            json!("group-scenes/world/low_props")
        );
        assert_eq!(
            scene.group_path_for_node(tessel_core::NodeId(hero_id)),
            Some(&GroupPath::new("group-scenes/world/low_props").unwrap())
        );

        // Undo restores original group membership cleanly.
        history.undo(&mut scene).expect("undo convert_poly_tier");
        assert_eq!(
            scene.group_path_for_node(tessel_core::NodeId(hero_id)),
            Some(&GroupPath::new("group-scenes/world/mid_hero").unwrap())
        );
        history.redo(&mut scene).expect("redo convert_poly_tier");
        assert_eq!(
            scene.group_path_for_node(tessel_core::NodeId(hero_id)),
            Some(&GroupPath::new("group-scenes/world/low_props").unwrap())
        );

        // 4. `mesh_edit(action="convert_poly_tier")` budget gate & `auto_decimate=true` on a dense mid-poly mesh.
        let dense = execute_tool_call(
            "mesh_create",
            &json!({
                "action": "terrain",
                "name": "DenseHill",
                "subdiv_x": 80,
                "subdiv_z": 80,
                "group_path": "group-scenes/world/mid_hero"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create 12800-tri terrain in mid_hero");
        let dense_id = dense["node_id"].as_u64().unwrap();
        assert!(
            scene.lowpoly_meshes[&tessel_core::NodeId(dense_id)].triangle_count() > 10_000,
            "expected > 10k tris on dense terrain"
        );
        // Without auto_decimate, downgrading 12,800 tris to low-poly (10k cap) MUST fail.
        assert!(execute_tool_call(
            "mesh_edit",
            &json!({
                "action": "convert_poly_tier",
                "node_id": dense_id,
                "target_type_file": "low-poly",
                "target_group_path": "group-scenes/world/low_props"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .is_err());
        // With auto_decimate=true, manifold-safe decimation brings it <= 10,000 tris and succeeds!
        let decimated_mig = execute_tool_call(
            "mesh_edit",
            &json!({
                "action": "convert_poly_tier",
                "node_id": dense_id,
                "target_type_file": "low-poly",
                "target_group_path": "group-scenes/world/low_props",
                "auto_decimate": true
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("convert_poly_tier with auto_decimate=true");
        assert_eq!(decimated_mig["decimated"], json!(true));
        let after_tris = decimated_mig["triangles_after"].as_u64().unwrap();
        assert!(
            after_tris <= 10_000,
            "expected <= 10000 tris, got {after_tris}"
        );

        // 5. Add a pixel canvas and inspect `mesh_material(action="preflight")` per-tier & per-ChildGroup budgets.
        execute_tool_call(
            "pixel",
            &json!({
                "action": "create_canvas",
                "name": "Badge",
                "width": 16,
                "height": 16,
                "group_path": "group-scenes/world/sprites"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create pixel canvas");
        // Also put a fresh mid-poly cube in mid_hero so both tiers are non-zero.
        execute_tool_call(
            "mesh_create",
            &json!({
                "action": "primitive",
                "kind": "sphere",
                "name": "MidOrb",
                "group_path": "group-scenes/world/mid_hero"
            }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("create mid orb");

        let preflight = execute_tool_call(
            "mesh_material",
            &json!({ "action": "preflight" }),
            &mut scene,
            &mut history,
            &export_dir,
        )
        .expect("mesh_material preflight");
        let tb = &preflight["budget"]["tier_budgets"];
        assert!(tb["low_poly"]["triangles"].as_u64().unwrap() > 0);
        assert!(tb["mid_poly"]["triangles"].as_u64().unwrap() > 0);
        assert!(tb["voxel"]["triangles"].as_u64().unwrap() > 0);
        assert_eq!(tb["pixel"]["canvas_pixels"], json!(256));
        assert_eq!(tb["low_mid_poly"]["triangles"], json!(0));
        assert_eq!(tb["mid_high_poly"]["triangles"], json!(0));

        let gbs = preflight["budget"]["group_budgets"]
            .as_array()
            .expect("group_budgets array");
        assert_eq!(gbs.len(), 4);
        let low_g = gbs
            .iter()
            .find(|g| g["group_path"] == "group-scenes/world/low_props")
            .unwrap();
        assert_eq!(low_g["type_file"], json!(GroupTypeFile::LowPoly.as_str()));
        assert_eq!(low_g["exceeds_tier_cap"], json!(false));
    }
}
