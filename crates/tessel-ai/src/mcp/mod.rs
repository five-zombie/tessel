pub mod http;
pub mod workspace;

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use tessel_core::{GroupTypeFile, HistoryStack, SceneState};
use tessel_io::WorkspaceEntry;

use crate::change_session_store::TesselChangeSessionStore;
use crate::chunk_store::ScreenshotChunkStore;
use crate::tools::{
    parse_tool_modes, tool_definitions_for_modes_and_tier, tool_mode_for_name, ToolMode,
};
use crate::translator::{
    canonical_export_dir_string, execute_tool_call_with_runtime, palette_summary_json,
    TranslatorRuntime,
};
use crate::walkthrough_session::WalkthroughSessionStore;

pub use http::{LiveMcpRequest, LiveMcpServerHandle, McpProgressUpdate};
pub use workspace::{
    extract_body_workspace_id, resolve_workspace, validate_workspace_load_path, WORKSPACE_ID_HEADER,
};

const MCP_SERVER_INSTRUCTIONS: &str = "\
Tessel is a 3D & 2D asset creation studio (Pixel, Voxel, Poly, Character) using a Right-Handed +Y Up, +Z Front coordinate system (1 voxel = 0.1m; Left = +X, Right = -X; all `rotation_deg` use intrinsic Euler XYZ order `Rx * Ry * Rz`, NOT YXZ).
Recommended workflow:
0. Progressive Disclosure: `tools/list` exposes 17 compact domain routers. For exact parameter schemas of any action (including `domain`, `allowed_type_files`, and `tier_limits`), call `<group>(action=\"describe\", target_action=\"<action>\")` (add `compact: true` for concise signatures, or batch `actions: [...]`) or read `tessel://tools/{group}/{action}` (all legacy tool names also work directly). Read `tessel://tiers` or call `project(action=\"describe_tiers\")` for the authoritative 6-tier domain & poly capability matrix.
1. Call `scene_inspect` (supports `group_path`, `limit`/`offset` pagination, `include_bounds: false` to read O(1) `studio/ref` `world_aabb`, `summary_only`, and `include_palette: false`) or read `tessel://scene/summary`, `tessel://palette/current`, and `tessel://recipes/scene_batch` before editing, or call `scene_clear` to start fresh. Add custom colors to slots 1..=255 with `palette_set_color` (`rgb` or `hex` `#RRGGBB`/`#RRGGBBAA`, optional `alpha`/`roughness`/`metallic`/`emissive`). Use `tessel_change` (paginated `max_targets` 250–500, `execution_deadline_ms` 2500ms, `gpu_rebuild_budget <= 32`, `cursor`/`next_cursor`, `dry_run`, zero-clone Delta-Journal rollback) or `tessel_change(action=\"batch\")` / `scene_batch` (up to 512 calls, accepts both `{ \"name\", \"arguments\" }` and grouped `{ \"tool\", \"action\", \"arguments\" }`, `\"$N.field\"` chaining, true coplanar `z_fighting` warnings + optional `include_overlapping_bounds: true`) for fast multi-step builds, `project_import_module` (contextual `.tessel`/`.glb`/`.obj` import rejecting nested `.tesselstudio`), `project_convert_legacy` (legacy v1/v2 `.tessel` converter with `.bak`), `viewport_set_view_renderer` (strict read-only walkthrough lock + `camera_walk_noclip`/`spawn_character_helper`), `scene_select_node` to focus a node, `scene_rename_node` to label parts, `scene_set_node_transform` to pose nodes, `scene_set_parent` to group, `scene_set_lighting` for studio key light, and `scene_add_light` / `scene_update_light` / `scene_list_lights` for multi-light `point` / `spot` / `rim` nodes, and `scene_add_decal` for screen-space depth-projected surface decals (`crack`/`moss`/`stain`/`custom`).
2. Pixel & Voxel modes: in Pixel mode use `pixel_create_canvas` (default 32×32, up to 4096×4096, Top-Left origin), `pixel_resize_canvas`, `pixel_add_layer`, `pixel_set_layer` (`visible`/`opacity`), `pixel_delete_layer`, `pixel_rename_layer`, `pixel_reorder_layer`, `pixel_merge_layer_down`, `pixel_set_onion_skin`, `pixel_draw` (`mirror_x`/`mirror_y`, `palette_index: null` to erase), `pixel_draw_line`, `pixel_draw_rect`, `pixel_draw_circle`, `pixel_draw_ellipse`, `pixel_flood_fill` (contiguous or `global: true`), `pixel_add_frame`, `pixel_set_active_frame`, `pixel_delete_frame`, `pixel_duplicate_frame`, `pixel_reorder_frame`, `pixel_set_fps`, `pixel_inspect`, `pixel_export_sprite_sheet`, and `pixel_convert_to_voxel`. In Voxel mode use `voxel_create_volume`, `voxel_set_voxels`, `voxel_fill_box`, `voxel_fill_ellipsoid` (bounds ±256, `palette_index: null` to carve, `mirror_x`/`mirror_y`/`mirror_z`), `voxel_inspect`, `voxel_import` (`.vox`), and `voxel_convert_to_lowpoly` (blocky `greedy` or organic `dual_contouring`/`laplacian` smooth remesh).
3. Poly mode (low-poly through mid-high-poly): build rotational shapes (helmets, visors, boots, domes) with `mesh_create_lathe` (`profile`, `segments`, `angle_deg`, `cap_ends`), build flat/extruded silhouettes (neckties, armor plates, buckles, weapons) with `mesh_create_extruded_polygon` (`points`, `depth`), build tapered organic shapes (torsos, limbs, backpacks, stocks) with `mesh_create_loft` (`sections`, `cap_ends`), generate poly heightmap/fBm terrains with `mesh_create_terrain` (`width`, `depth`, `subdiv_x`, `subdiv_z`, `height_scale`, `heights`, `palette_bands`), create bespoke geometry via `mesh_create_raw` (`vertices`, `faces` with per-face `palette_index` & optional `uvs`), compose primitives via `mesh_create_primitive` (`cube`, `plane`, `cylinder`, `cone`, `sphere`, `torus`, `capsule`; `size` accepts scalar >= 0.0005 or `[sx, sy, sz]`; optional `segments`, `smooth_shading`, `auto_smooth_angle_deg`; `anchor`: `\"bottom\"` default, `\"center\"`, or `\"top\"`), generate curved straps/cables with `mesh_create_curve_tube`, create alpha-textured crossed-plane or camera-facing cards (steam, foliage, flame, glow) with `mesh_create_billboard`, join parts with `mesh_join`, run manifold-safe CSG Booleans (`union`/`difference`/`intersection`) with `mesh_boolean`, bridge edge loops or run local SDF smooth-min voxel-remesh unions (`edge_loop`/`voxel_remesh`) with `mesh_bridge`, bake transforms before mirroring/bending via `mesh_apply_transform`, mirror symmetrically with `mesh_mirror`, collapse center seams with `mesh_weld_vertices`, fix inside-out faces with `mesh_flip_normals`, deform with `mesh_taper` / `mesh_bend`, shift pivots with `mesh_set_origin`, subdivide locally with `mesh_subdivide_face`, paint per-face colors with `mesh_set_face_material`, batch-update vertices with `mesh_set_vertices`, inspect with `mesh_inspect`, bevel/inset/extrude (`mesh_inset_face` & `mesh_extrude_face` with `mirror_x: true`, `mesh_bevel`), sculpt (`mesh_sculpt_stroke` with `smooth`/`inflate`/`grab`/`crease`/`flatten`/`pinch`/`draw_sharp`, `mesh_translate_face`, `mesh_move_vertices` with `mirror_x: true` & proportional falloff, `mesh_set_vertex`), author blend shapes (`mesh_morph_delta` with `vertex_ids` or spatial `bounds_min`/`bounds_max`), project UVs (`mesh_project_uvs`), auto-unwrap organic meshes into overlap-free packed islands (`mesh_unwrap_auto` with `angle_limit_deg`, LSCM `conformal`, `island_margin`, `normalize_texel_density`, `write_seams`), bake CPU AO/Curvature/Thickness/Normal & Single-Bounce GI Lightmap / Vertex Bounce maps (`mesh_bake_maps` with `maps: [\"lightmap\"|\"vertex_gi\"]`, `direct_intensity`, `bounce_intensity`, `sky_intensity`, `include_scene_occluders`, auto-attaches glTF `occlusionTexture`/`COLOR_0`/lightmap preview, Polycount Guard protected), generate procedural wear/dirt textures (`mesh_fill_smart_material`), manage non-destructive paint layers (`mesh_layer_add`, `mesh_layer_set`, `mesh_layer_delete`, `mesh_layer_list`), paint 3D textures (`mesh_fill_texture`, `mesh_paint_spot` with soft `falloff`/`hardness`/`opacity`, `mirror_x: true`, `across_seams: true`, `radius_world`, and `camera_pos` visibility culling, `mesh_paint_line`, `mesh_paint_rect`, `mesh_load_texture` & `mesh_load_normal_map` supporting `.png`/`.jpg`/`.tga`/`.tiff`/`.exr`), author NPR data (`mesh_set_vertex_colors` for `COLOR_0`, `mesh_set_crease_edges`, `mesh_validate_topology`), tune PBR/NPR (`mesh_set_material` with `cast_shadow`, `receive_shadow`, `alpha_mode`, `alpha_cutoff`, `unlit`), and smooth (`mesh_smooth_subdivide` with Polycount Guard & structured warnings, `mesh_set_shading`).
4. Character & Prop Rigging mode: call `character_apply_biped_rig` (`preset: \"starter\"` 7-bone or `preset: \"humanoid\"` 19-bone with built-in Idle & Walk; Left=+X, Right=-X; pass `append: true`, `prefix`, `offset`, `yaw_deg`, `include_default_clips: true` for multi-character scenes), edit bones (`character_add_bone`, `character_rename_bone`, `character_reparent_bone`, `character_set_bone_rest_position`), isolate limbs (`character_set_node_bone_mask`), bind rigid gear (`character_bind_node`), inspect weights (`character_inspect_weights`), pose (`character_set_bone_pose` with `rotation_deg` and/or `translation`, `character_clamp_to_floor` with `surface_node_ids`, `solve_foot_ik`, `align_foot_normal`, `pelvis_tilt`, `step_up_clearance`, `contact_chains`, `character_solve_ik` (`pole_target`, `end_world_rotation_deg`) for 2-bone analytic IK, `character_solve_chain_ik` for 2..=32 multi-bone CCD chains), bake live/IK poses into keyframes (`character_snapshot_pose_to_keyframe` with `interpolation` including `cubic_bezier`), configure stepped playback FPS (`character_set_clip_stepped_fps`), clamp in-between clip frames to floor or terrain (`character_clamp_clip_to_floor`), layer per-character clips (`character_set_clip_layer`) and bake them into one exportable clip (`character_bake_clip_layers`), dynamically switch/detach props or drop weapons mid-clip (`character_set_parent_switch_keyframe`), toggle prop/muzzle visibility over time (`character_set_visibility_keyframe`), scrub live animations (`character_set_playback_time`, `character_reset_pose`), author keyframes (`character_set_keyframe`), and animate blend shapes (`character_set_morph_weight`). Both live viewport rendering and `viewport_screenshot` deform meshes in real time.
5. Spatial layout, checkpoints & visual verification: use `node_name` (exact or glob like `\"Tree_*\"`) across scene/transform/spatial tools; use `space: \"local\"` + `delta_*` on `scene_set_node_transform`; create linked shared-mesh instances with `scene_instance_node` (`mode: \"instance\"` GPU/glTF instancing or `\"linked_node\"`); ground, snap, align, raycast, check overlaps, and run exact computational geometry queries/resolutions with `scene_raycast`, `scene_snap_to_surface`, `scene_ground_node`, `scene_align_to_node`, `scene_check_overlaps`, `scene_measure_distance`, `scene_check_collision`, `scene_resolve_collision`, `scene_measure_angle`, `scene_align_angle`, `scene_measure_corners`, `scene_sweep_collision`, and `scene_measure_geometry`; bookmark states and diff changes with `project_checkpoint`, `project_restore`, and `scene_diff`; inspect polycount, unique draw calls, texture memory, and top heavy nodes with `mesh_preflight`. Verify visually with `viewport_set_shading_mode` (`pbr` | `npr_sumie` | `silhouette_check` | `luminance_value_check`, plus optional `draft_mode` and `structural_clay_only`), `viewport_set_background` (`solid` | `gradient` | `checkerboard` | `sky` + studio/time-of-day sky presets), `scene_set_lookdev` / `scene_set_environment` (Sky/HDRI IBL reflections & Hemisphere sky-ground bounce light), `scene_set_sumie_settings`, `viewport_screenshot` (`format`: `png|jpeg|webp`, `quality`, `render_scale`, `draft_mode`, `bookmark_name`, `chunked: true` + `viewport_screenshot_read_chunk`), `viewport_screenshot_grid` (2×2 multi-angle contact sheet), `viewport_render_bookmarks`, or `viewport_render_turntable_gif`. Filter tool schemas with `tessel mcp --modes <scene,poly,...>` or `tools/list` `modes`. Manage projects with `project_new` / `project_save` / `project_open` (`.tessel`) and export with `project_export` (`.glb` with `generate_lods`, `merge_texture_atlas`, `preserve_instances`, `split_palette_materials`; `.obj`/`.stl` for 3D; `.vox` for active `VoxelVolume`; `.png`/`.gif` for active `PixelCanvas` ONLY).
6. Live GUI viewport only: frame subjects smoothly with `camera_get`, `camera_set_pose`, `camera_list_bookmarks`, `camera_apply_bookmark`, `camera_focus`, `camera_look_at`, `camera_zoom`, `camera_orbit`, `camera_pan`, `camera_preset`, `camera_snap`, `camera_reset` (pass `camera: \"viewport\" | \"scene\"`), and `viewport_set_preview`.
7. Sandboxed MCP Workspaces (optional): when the user provides an opaque `workspace_id`, pass it via the `X-Tessel-Workspace-Id` HTTP header (making body `workspace_id` optional) or in tool arguments. Valid workspaces redirect `project_save`/`project_export` into the workspace root and unlock `workspace_verify`, `workspace_mkdir`, `workspace_move_file`, `workspace_list_files`, and `workspace_load_to_gui` (GUI tab scoped exclusively to that workspace). Without a `workspace_id`, default `exports/` mode applies and workspace organize/load tools return `WORKSPACE_REQUIRED`.";

/// Runtime host mode for an MCP session (`live_gui` vs `headless`) exposed in `scene_inspect`
/// and `tessel://scene/summary` (`ER3`, `#11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpSessionMode {
    #[default]
    Headless,
    LiveGui,
}

impl McpSessionMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Headless => "headless",
            Self::LiveGui => "live_gui",
        }
    }
}

/// Optional dispatch configuration for MCP message handling (preview PNG, mode-scoped toolsets,
/// workspaces, server-side `tessel_change` sessions, and optional SSE progress channel).
#[derive(Debug, Default)]
pub struct McpDispatchOptions<'a> {
    pub preview_png: Option<&'a [u8]>,
    pub tool_modes: &'a [ToolMode],
    pub workspaces: &'a [WorkspaceEntry],
    pub header_workspace_id: Option<&'a str>,
    pub is_background_tab: bool,
    pub change_sessions: Option<&'a Mutex<TesselChangeSessionStore>>,
    pub progress_tx: Option<&'a mpsc::SyncSender<McpProgressUpdate>>,
    pub session_mode: McpSessionMode,
}

/// Emits a rate-limited `tracing::warn!` on workspace authentication/authorization failures
/// without ever logging raw workspace tokens (`OBS-01`).
pub fn log_workspace_auth_failure(err: &crate::error::AiError) {
    let key: &'static str = match err {
        crate::error::AiError::WorkspaceNotFound => "workspace_not_found",
        crate::error::AiError::WorkspaceMismatch => "workspace_mismatch",
        crate::error::AiError::WorkspaceRequired => "workspace_required",
        _ => return,
    };
    static AUTH_LIMITER: OnceLock<crate::observability::LogRateLimiter> = OnceLock::new();
    let limiter = AUTH_LIMITER
        .get_or_init(|| crate::observability::LogRateLimiter::new(Duration::from_secs(60), 10));
    if let crate::observability::LogDecision::Emit { suppressed } = limiter.check(key) {
        tracing::warn!(
            reason = key,
            suppressed,
            "MCP workspace authorization rejected"
        );
    }
}

/// Validates that `tool_name` is permitted under the active `tool_modes` filter (`B2`).
/// When `tool_modes` is empty, all tools are allowed.
/// Unknown tool names return `AiError::UnknownTool` instead of a misleading mode error.
pub fn check_tool_mode_allowed(
    tool_name: &str,
    tool_modes: &[ToolMode],
) -> Result<(), crate::error::AiError> {
    if tool_modes.is_empty() || tool_name.is_empty() {
        return Ok(());
    }
    if !crate::tools::is_known_tool_name(tool_name) {
        return Err(crate::error::AiError::UnknownTool(tool_name.to_string()));
    }
    let mode = tool_mode_for_name(tool_name);
    if tool_modes.contains(&mode) {
        return Ok(());
    }
    let active: Vec<&str> = tool_modes.iter().map(|m| m.as_str()).collect();
    Err(crate::error::AiError::InvalidArguments(format!(
        "tool '{tool_name}' belongs to mode '{}' which is disabled under active tool modes [{}]",
        mode.as_str(),
        active.join(", ")
    )))
}

/// Processes a single JSON-RPC 2.0 MCP request directly against any live `SceneState` & `HistoryStack`.
pub fn dispatch_mcp_message(
    request: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &std::path::Path,
) -> Option<Value> {
    dispatch_mcp_message_with_options(
        request,
        scene,
        history,
        allowed_export_dir,
        McpDispatchOptions::default(),
    )
}

/// Processes a single JSON-RPC 2.0 MCP request with an optional PNG viewport snapshot for `tessel://viewport/preview`.
pub fn dispatch_mcp_message_with_preview(
    request: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &std::path::Path,
    preview_png: Option<&[u8]>,
) -> Option<Value> {
    dispatch_mcp_message_with_options(
        request,
        scene,
        history,
        allowed_export_dir,
        McpDispatchOptions {
            preview_png,
            tool_modes: &[],
            workspaces: &[],
            header_workspace_id: None,
            is_background_tab: false,
            change_sessions: None,
            progress_tx: None,
            session_mode: if preview_png.is_some() {
                McpSessionMode::LiveGui
            } else {
                McpSessionMode::Headless
            },
        },
    )
}

/// Processes a single JSON-RPC 2.0 MCP request with preview snapshot and mode-scoped toolset filtering.
pub fn dispatch_mcp_message_with_options(
    request: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &std::path::Path,
    options: McpDispatchOptions<'_>,
) -> Option<Value> {
    dispatch_mcp_message_with_renderer(request, scene, history, allowed_export_dir, options, None)
}

/// Processes a single JSON-RPC 2.0 MCP request with optional viewport render callback so
/// composite batches (`tessel_change(action="batch")` / `scene_batch`) can route GPU-backed
/// viewport tools like `viewport_render_turntable_gif` cleanly.
pub fn dispatch_mcp_message_with_renderer(
    request: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &std::path::Path,
    options: McpDispatchOptions<'_>,
    viewport_render: Option<&mut crate::translator::ViewportRenderFn<'_>>,
) -> Option<Value> {
    dispatch_mcp_message_with_walkthrough(
        request,
        scene,
        history,
        allowed_export_dir,
        options,
        None,
        viewport_render,
    )
}

/// Processes a single JSON-RPC 2.0 MCP request with an optional persistent
/// [`WalkthroughSessionStore`] (for read-only View Renderer walkthrough telemetry, teleport,
/// move, and waypoint path validation) and optional offscreen viewport render callback (`WT2`).
pub fn dispatch_mcp_message_with_walkthrough(
    request: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &std::path::Path,
    options: McpDispatchOptions<'_>,
    walkthrough_sessions: Option<&Mutex<WalkthroughSessionStore>>,
    viewport_render: Option<&mut crate::translator::ViewportRenderFn<'_>>,
) -> Option<Value> {
    let preview_png = options.preview_png;
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);

    if method.starts_with("notifications/") {
        return None;
    }

    let resolved_workspace = if method != "tools/call" {
        match extract_body_workspace_id(request).and_then(|body_ws| {
            resolve_workspace(
                options.header_workspace_id,
                body_ws.as_deref(),
                options.workspaces,
            )
        }) {
            Ok(ws) => ws,
            Err(err) => {
                log_workspace_auth_failure(&err);
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id.unwrap_or(Value::Null),
                    "error": {
                        "code": -32002,
                        "message": err.to_string(),
                        "data": err.to_structured_json()
                    }
                }));
            }
        }
    } else {
        None
    };

    let result = match method {
        "initialize" => {
            let mut init_obj = json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": {},
                    "prompts": {}
                },
                "serverInfo": {
                    "name": "tessel-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "export_dir": if resolved_workspace.is_some() {
                    ".".to_string()
                } else {
                    canonical_export_dir_string(allowed_export_dir)
                },
                "active_tool_modes": if options.tool_modes.is_empty() {
                    ToolMode::ALL.iter().map(|m| m.as_str()).collect::<Vec<_>>()
                } else {
                    options.tool_modes.iter().map(|m| m.as_str()).collect::<Vec<_>>()
                },
                "instructions": MCP_SERVER_INSTRUCTIONS
            });
            if let Some(ws) = resolved_workspace {
                init_obj["workspace_name"] = json!(ws.name);
            }
            Ok(init_obj)
        }
        "tools/list" => {
            let requested_modes: Result<Option<Vec<ToolMode>>, (i64, String)> = match params
                .get("modes")
                .or_else(|| params.get("toolsets"))
            {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => parse_tool_modes(s)
                    .map(Some)
                    .map_err(|e| (-32602, e.to_string())),
                Some(Value::Array(arr)) => {
                    let mut parts = Vec::with_capacity(arr.len());
                    for item in arr {
                        let Some(tok) = item.as_str() else {
                            return Some(json!({
                                "jsonrpc": "2.0",
                                "id": id.unwrap_or(Value::Null),
                                "error": { "code": -32602, "message": "'modes' entries must be strings" }
                            }));
                        };
                        parts.push(tok);
                    }
                    if parts.is_empty() {
                        Ok(None)
                    } else {
                        parse_tool_modes(&parts.join(","))
                            .map(Some)
                            .map_err(|e| (-32602, e.to_string()))
                    }
                }
                Some(_) => Err((
                    -32602,
                    "'modes' must be a comma-separated string or array of strings".into(),
                )),
            };
            let requested_tier: Result<Option<GroupTypeFile>, (i64, String)> =
                match params.get("tier").or_else(|| params.get("type_file")) {
                    None | Some(Value::Null) => Ok(scene.standalone_asset_type_file_lock()),
                    Some(Value::String(s)) => GroupTypeFile::parse(s)
                        .map(Some)
                        .map_err(|e| (-32602, e.to_string())),
                    Some(_) => Err((-32602, "'tier' must be a GroupTypeFile string".into())),
                };
            match (requested_modes, requested_tier) {
                (Ok(Some(mut modes)), Ok(tier)) => {
                    if !options.tool_modes.is_empty() {
                        modes.retain(|m| options.tool_modes.contains(m));
                        let tools = if modes.is_empty() {
                            Vec::new()
                        } else {
                            tool_definitions_for_modes_and_tier(&modes, tier)
                        };
                        Ok(json!({ "tools": tools }))
                    } else {
                        Ok(json!({
                            "tools": tool_definitions_for_modes_and_tier(&modes, tier)
                        }))
                    }
                }
                (Ok(None), Ok(tier)) => Ok(json!({
                    "tools": tool_definitions_for_modes_and_tier(options.tool_modes, tier)
                })),
                (Err(e), _) | (_, Err(e)) => Err(e),
            }
        }
        "tools/call" => {
            let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let active_workspace = match extract_body_workspace_id(request).and_then(|body_ws| {
                resolve_workspace(
                    options.header_workspace_id,
                    body_ws.as_deref(),
                    options.workspaces,
                )
            }) {
                Ok(ws) => ws,
                Err(err) => {
                    log_workspace_auth_failure(&err);
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": {
                            "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                            "isError": true
                        }
                    }));
                }
            };
            let grouped_ctx =
                crate::translator::dispatch::extract_normalized_grouped_ctx(&params, tool_name);
            let mode_check_name = grouped_ctx.as_ref().map(|(g, _)| *g).unwrap_or(tool_name);
            if let Err(err) = check_tool_mode_allowed(mode_check_name, options.tool_modes) {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": id.unwrap_or(Value::Null),
                    "result": {
                        "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                        "isError": true
                    }
                }));
            }
            let args = match params.get("arguments") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "error": { "code": -32602, "message": "'arguments' must be a JSON object" }
                    }));
                }
            };
            let safe_tool = crate::observability::sanitize_log_label(tool_name, 64);
            let started = std::time::Instant::now();
            match execute_tool_call_with_runtime(
                tool_name,
                &args,
                scene,
                history,
                allowed_export_dir,
                options.tool_modes,
                active_workspace,
                None,
                TranslatorRuntime {
                    change_sessions: options.change_sessions,
                    walkthrough_sessions,
                    progress_tx: options.progress_tx,
                    grouped_call_ctx: grouped_ctx.as_ref().map(|(g, a)| (*g, a.as_str())),
                    viewport_render,
                    session_mode: options.session_mode,
                },
            ) {
                Ok(mut val) => {
                    let elapsed_ms = started.elapsed().as_millis() as u64;
                    if elapsed_ms >= 100 {
                        tracing::info!(
                            tool = %safe_tool,
                            elapsed_ms,
                            slow = true,
                            is_error = false,
                            "MCP tool call succeeded (slow)"
                        );
                    } else {
                        tracing::debug!(
                            tool = %safe_tool,
                            elapsed_ms,
                            is_error = false,
                            "MCP tool call succeeded"
                        );
                    }
                    let extra_blocks = val
                        .as_object_mut()
                        .and_then(|obj| {
                            obj.remove(crate::translator::walkthrough::MCP_EXTRA_CONTENT_KEY)
                        })
                        .and_then(|v| v.as_array().cloned())
                        .unwrap_or_default();
                    let mut content = Vec::with_capacity(1 + extra_blocks.len());
                    content.push(json!({ "type": "text", "text": val.to_string() }));
                    content.extend(extra_blocks);
                    Ok(json!({
                        "content": content,
                        "isError": false
                    }))
                }
                Err(err) => {
                    log_workspace_auth_failure(&err);
                    let safe_err = crate::observability::redact_sensitive_text(&err.to_string());
                    tracing::warn!(
                        tool = %safe_tool,
                        elapsed_ms = started.elapsed().as_millis() as u64,
                        error = %safe_err,
                        "MCP tool call failed"
                    );
                    Ok(json!({
                        "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                        "isError": true
                    }))
                }
            }
        }
        "resources/list" => Ok(json!({
            "resources": [
                {
                    "uri": "tessel://scene/summary",
                    "name": "Scene Summary",
                    "mimeType": "application/json"
                },
                {
                    "uri": "tessel://palette/current",
                    "name": "Active Palette",
                    "mimeType": "application/json"
                },
                {
                    "uri": "tessel://viewport/preview",
                    "name": "Viewport Preview Snapshot",
                    "mimeType": "image/png"
                },
                {
                    "uri": "tessel://recipes/scene_batch",
                    "name": "Curated scene_batch Recipes",
                    "mimeType": "application/json"
                },
                {
                    "uri": "tessel://tools",
                    "name": "Grouped Tool Schema Catalog",
                    "mimeType": "application/json"
                },
                {
                    "uri": "tessel://tiers",
                    "name": "Authoritative Domain & Poly Tier Capability Matrix",
                    "mimeType": "application/json"
                }
            ]
        })),
        "resources/templates/list" => Ok(json!({
            "resourceTemplates": [
                {
                    "uriTemplate": "tessel://tools/{group}",
                    "name": "Tool Group Action Summary",
                    "mimeType": "application/json"
                },
                {
                    "uriTemplate": "tessel://tools/{group}/{action}",
                    "name": "Exact Per-Action Tool Schema",
                    "mimeType": "application/json"
                }
            ]
        })),
        "resources/read" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            match uri {
                "tessel://scene/summary" => {
                    let owner_ws = resolved_workspace.map(|w| w.id.as_str());
                    let walkthrough_summary = walkthrough_sessions.and_then(|store| {
                        let guard = store
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.summary_json(owner_ws, scene)
                    });
                    let summary = crate::translator::scene_summary_json_with_options(
                        scene,
                        crate::translator::SceneInspectOptions {
                            session_mode: options.session_mode,
                            walkthrough_summary,
                            ..Default::default()
                        },
                    );
                    Ok(json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": summary.to_string()
                        }]
                    }))
                }
                "tessel://palette/current" => Ok(json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": palette_summary_json(scene).to_string()
                    }]
                })),
                "tessel://viewport/preview" => match preview_png {
                    Some(bytes) => Ok(json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "image/png",
                            "blob": base64::engine::general_purpose::STANDARD.encode(bytes)
                        }]
                    })),
                    None => Err((
                        -32603,
                        if options.is_background_tab {
                            "viewport preview is only available for the active GUI tab; use viewport_screenshot for background workspace tabs".into()
                        } else {
                            "viewport preview is only available when the Tessel GUI is running"
                                .into()
                        },
                    )),
                },
                "tessel://recipes/scene_batch" => Ok(json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": curated_scene_batch_recipes_json().to_string()
                    }]
                })),
                "tessel://tools" => {
                    let catalog = crate::tools::schema_registry::describe_catalog(
                        options.tool_modes,
                        scene.standalone_asset_type_file_lock(),
                    );
                    Ok(json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": catalog.to_string()
                        }]
                    }))
                }
                "tessel://tiers" => {
                    let wk = if scene.is_studio_workspace() {
                        "tesselstudio"
                    } else {
                        "tessel"
                    };
                    let doc = crate::tools::schema_registry::describe_tiers_json(
                        Some(scene.active_type_file()),
                        Some(wk),
                        None,
                    );
                    Ok(json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": doc.to_string()
                        }]
                    }))
                }
                other if other.starts_with("tessel://tools/") => {
                    let rest = &other["tessel://tools/".len()..];
                    let parts: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
                    let tier = scene.standalone_asset_type_file_lock();
                    match parts.as_slice() {
                        [group] => {
                            if let Err(err) = check_tool_mode_allowed(group, options.tool_modes) {
                                Err((-32602, err.to_string()))
                            } else {
                                crate::tools::schema_registry::describe_group(group, tier)
                                    .map(|doc| {
                                        json!({
                                            "contents": [{
                                                "uri": uri,
                                                "mimeType": "application/json",
                                                "text": doc.to_string()
                                            }]
                                        })
                                    })
                                    .map_err(|e| (-32602, e.to_string()))
                            }
                        }
                        [group, action] => {
                            if let Err(err) = check_tool_mode_allowed(group, options.tool_modes) {
                                Err((-32602, err.to_string()))
                            } else {
                                crate::tools::schema_registry::describe_action(group, action, tier)
                                    .map(|doc| {
                                        json!({
                                            "contents": [{
                                                "uri": uri,
                                                "mimeType": "application/json",
                                                "text": doc.to_string()
                                            }]
                                        })
                                    })
                                    .map_err(|e| (-32602, e.to_string()))
                            }
                        }
                        _ => Err((-32602, format!("unknown resource URI '{uri}'"))),
                    }
                }
                _ => Err((-32602, format!("unknown resource URI '{uri}'"))),
            }
        }
        "prompts/list" => Ok(json!({
            "prompts": [
                {
                    "name": "create-lowpoly-character",
                    "description": "Skill: Build a 1:1 Poly humanoid character (type_file: low-poly | low-mid-poly | mid-poly | mid-high-poly) using mesh_create_raw, mesh_apply_transform + mesh_mirror + mesh_weld_vertices, 19-bone humanoid rig, bone masks, live animation scrubbing, and .tessel/.glb export.",
                    "arguments": [
                        { "name": "character_concept", "description": "Character theme (e.g. tactical survivor, sci-fi trooper)", "required": false }
                    ]
                },
                {
                    "name": "create-voxel-character",
                    "description": "Skill: Build a proportional voxel humanoid character, apply biped rig, inspect preview, and export .glb.",
                    "arguments": [
                        { "name": "character_concept", "description": "Character theme (e.g. knight, robot, mage)", "required": false }
                    ]
                },
                {
                    "name": "create-lowpoly-prop",
                    "description": "Skill: Compose a game-ready Poly prop (type_file: low-poly | low-mid-poly | mid-poly | mid-high-poly) using positioned primitives/modeling, PBR materials/textures, and export .glb.",
                    "arguments": [
                        { "name": "prop_name", "description": "Prop description", "required": false }
                    ]
                },
                {
                    "name": "inspect-and-refine",
                    "description": "Skill: Inspect active scene summary, palette, and viewport PNG before refining.",
                    "arguments": []
                },
                {
                    "name": "paint-and-smooth-lowpoly",
                    "description": "Skill: Paint symmetrical 3D textures or load custom albedo/normal maps, tune PBR material, smooth subdivide + Shade Smooth (on low-mid-poly | mid-poly | mid-high-poly tiers), and export .glb.",
                    "arguments": [
                        { "name": "pattern_description", "description": "Desired surface pattern or colors", "required": false }
                    ]
                },
                {
                    "name": "rig-and-animate-character",
                    "description": "Skill: Attach the biped skeleton, pose bones, author custom keyframe animations, and export a smooth-skinned .glb for Unity/Godot/Unreal/Blender.",
                    "arguments": [
                        { "name": "animation_style", "description": "Desired animation (e.g. wave, attack, run, idle)", "required": false }
                    ]
                },
                {
                    "name": "create-pixel-sprite",
                    "description": "Skill: Create a 2D pixel art sprite or frame-by-frame animation with layers, symmetry, onion skinning, pixel inspection, and PNG/GIF sprite sheet export.",
                    "arguments": [
                        { "name": "sprite_concept", "description": "Sprite theme and animation style (e.g. 32x32 knight idle/walk cycle, glowing potion icon)", "required": false }
                    ]
                }
            ]
        })),
        "prompts/get" => {
            let prompt_name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(Value::Null);
            match prompt_name {
                "create-lowpoly-character" => {
                    let concept = args
                        .get("character_concept")
                        .and_then(Value::as_str)
                        .unwrap_or("1:1 tactical Poly character");
                    Ok(json!({
                        "description": "Tessel 1:1 Poly Character Creation Skill (type_file: low-poly | low-mid-poly | mid-poly | mid-high-poly)",
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": format!(
                                    "Create a 1:1 Poly '{concept}' in Tessel (select appropriate type_file: low-poly | low-mid-poly | mid-poly | mid-high-poly; ~1.82m tall, Right-Handed +Y Up, +Z Front, Left=+X, Right=-X).\n\
                                     1. Call `scene_clear` and populate custom palette colors with `palette_set_color` (batch up to 512 calls with `scene_batch`).\n\
                                     2. Build helmets/visors/boots with `mesh_create_lathe`, neckties/plates/weapons with `mesh_create_extruded_polygon`, scaled primitives with `mesh_create_primitive` (`size: [sx, sy, sz]`), and bespoke anatomy with `mesh_create_raw` (per-face `palette_index`); build left limbs once, then run `mesh_join` -> `mesh_apply_transform` -> `mesh_mirror` (`axis: \"x\"`) -> `mesh_weld_vertices`.\n\
                                     3. Apply `character_apply_biped_rig` (`preset: \"humanoid\"`, 19 bones with built-in Idle & Walk), rigidly bind helmets/props via `character_bind_node`, isolate trousers/torso from arms via `character_set_node_bone_mask`, and pose/bake IK with `character_solve_ik` (`pole_target`, `end_world_rotation_deg`) + `character_snapshot_pose_to_keyframe`.\n\
                                     4. Scrub `character_set_playback_time` (e.g. `Walk` at `0.25`) and verify visually with `viewport_screenshot` (`yaw_deg`, `pitch_deg`, `preview: true`) or export a 360° showcase via `viewport_render_turntable_gif`.\n\
                                     5. Save editable `.tessel` via `project_save` and export game-ready `.glb` via `project_export`."
                                )
                            }
                        }]
                    }))
                }
                "create-voxel-character" => {
                    let concept = args
                        .get("character_concept")
                        .and_then(Value::as_str)
                        .unwrap_or("stylized voxel adventurer");
                    Ok(json!({
                        "description": "Tessel Voxel Character Creation Skill",
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": format!(
                                    "Create a '{concept}' in Tessel.\n\
                                     Rules:\n\
                                     1. Coordinate system is Right-Handed, +Y Up, +Z Front, 1 voxel = 0.1m.\n\
                                     2. Read `tessel://palette/current` first so colors match the active palette.\n\
                                     3. Use `voxel_fill_box` and `voxel_fill_ellipsoid` to build legs (y=0..6), torso (y=7..13), arms, and head (y=14..18) facing +Z.\n\
                                     4. Call `character_apply_biped_rig` to attach the starter skeleton, and optionally pose/animate with `character_set_bone_pose` and `character_set_keyframe`.\n\
                                     5. Inspect `tessel://viewport/preview` if running in GUI, then call `project_export` with format `glb` (auto-weight smooth skinning `skins` + `JOINTS_0`/`WEIGHTS_0` is embedded automatically)."
                                )
                            }
                        }]
                    }))
                }
                "create-lowpoly-prop" => {
                    let prop = args
                        .get("prop_name")
                        .and_then(Value::as_str)
                        .unwrap_or("game prop");
                    Ok(json!({
                        "description": "Tessel Poly Prop Skill (type_file: low-poly | low-mid-poly | mid-poly | mid-high-poly)",
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": format!(
                                    "Build a Poly '{prop}' in Tessel (choose type_file: low-poly | low-mid-poly | mid-poly | mid-high-poly).\n\
                                     1. Read `tessel://palette/current` and delete unwanted starter nodes with `scene_delete_node`.\n\
                                     2. Compose multi-part primitives with `mesh_create_primitive` using `position`, `rotation_deg`, and `scale` (or adjust existing nodes with `scene_set_node_transform` and sculpt faces with `mesh_translate_face`), or import `.obj`/`.glb` via `mesh_import`.\n\
                                     3. Tune PBR finish via `mesh_set_material` (`metallic`, `roughness`, `emissive`), optionally generate edge-wear/cavity-dirt with `mesh_fill_smart_material` or load `.png`/`.jpg`/`.tga`/`.tiff`/`.exr` textures/normal maps via `mesh_load_texture` / `mesh_load_normal_map`.\n\
                                     4. Export via `project_export` (.glb) — all node transforms are baked cleanly into the exported mesh."
                                )
                            }
                        }]
                    }))
                }
                "inspect-and-refine" => Ok(json!({
                    "description": "Tessel Scene Inspection Skill",
                    "messages": [{
                        "role": "user",
                        "content": {
                            "type": "text",
                            "text": "Read `tessel://scene/summary`, `tessel://palette/current`, and `tessel://viewport/preview`. Summarize proportions and suggest or apply targeted voxel/mesh refinements."
                        }
                    }]
                })),
                "paint-and-smooth-lowpoly" => {
                    let pattern = args
                        .get("pattern_description")
                        .and_then(Value::as_str)
                        .unwrap_or("custom painted surface pattern");
                    Ok(json!({
                        "description": "Tessel Poly 3D Texture Painting & Smoothing Skill (smooth subdivision requires low-mid-poly | mid-poly | mid-high-poly)",
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": format!(
                                    "Paint and smooth the active Poly mesh with '{pattern}' (use type_file low-mid-poly | mid-poly | mid-high-poly for smooth subdivision & Shade Smooth):\n\
                                     1. Read `tessel://scene/summary` and `tessel://palette/current` to get the target `node_id` and palette indices.\n\
                                     2. Call `mesh_fill_texture` or `mesh_fill_smart_material` for a base coat (or `mesh_load_texture` / `mesh_load_normal_map` for custom `.png`/`.jpg`/`.tga`/`.tiff`/`.exr` PBR maps), and use `mesh_layer_add` / `mesh_layer_set` for non-destructive decal/wear layers.\n\
                                     3. Call `mesh_paint_spot` with 3D `point` + outward `normal`, `across_seams: true`, `camera_pos` visibility culling, and `mirror_x: true` for symmetrical markings, stripes, or eyes, and `mesh_bake_maps` for AO/Curvature/Thickness.\n\
                                     4. Tune `mesh_set_material` (`metallic`, `roughness`, `emissive`), then call `mesh_smooth_subdivide` (1-2 iterations) and `mesh_set_shading` (`smooth: true`).\n\
                                     5. Call `project_export` with `format: \"glb\"` to embed the painted PNG texture and PBR maps."
                                )
                            }
                        }]
                    }))
                }
                "rig-and-animate-character" => {
                    let style = args
                        .get("animation_style")
                        .and_then(Value::as_str)
                        .unwrap_or("idle and wave");
                    Ok(json!({
                        "description": "Tessel Character Rigging & Smooth Skinning Animation Skill",
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": format!(
                                    "Rig and animate the active character with '{style}' in Tessel:\n\
                                     1. Read `tessel://scene/summary` to confirm the character mesh stands on y=0 facing +Z (adjust with `scene_set_node_transform` if needed).\n\
                                     2. Call `character_apply_biped_rig` to attach the 7-bone skeleton (0:Root, 1:Torso, 2:Head, 3:LeftArm, 4:RightArm, 5:LeftLeg, 6:RightLeg).\n\
                                     3. Use `character_set_bone_pose` to verify joint angles in degrees `[pitch, yaw, roll]`.\n\
                                     4. Author custom keyframes with `character_set_keyframe` (`clip_name`, `duration_secs`, `bone_id`, `time_secs`, `rotation_deg`).\n\
                                     5. Inspect `tessel://viewport/preview` and export via `project_export` (`format: \"glb\"`), which automatically embeds smooth auto-weight skinning (`skins`, `JOINTS_0`, `WEIGHTS_0`, `inverseBindMatrices`) and animation clips."
                                )
                            }
                        }]
                    }))
                }
                "create-pixel-sprite" => {
                    let concept = args
                        .get("sprite_concept")
                        .and_then(Value::as_str)
                        .unwrap_or("32x32 pixel art character sprite with idle animation");
                    Ok(json!({
                        "description": "Tessel 2D Pixel Art & Sprite Animation Skill",
                        "messages": [{
                            "role": "user",
                            "content": {
                                "type": "text",
                                "text": format!(
                                    "Create a 2D pixel sprite for '{concept}' in Tessel (Top-Left origin (0, 0), +X Right, +Y Down).\n\
                                     1. Call `palette` (`action: \"set_color\"`) to set up a cohesive ramp of palette indices 1..=255 (outline, shadow, midtone, highlight, accent).\n\
                                     2. Call `pixel` (`action: \"create_canvas\"`, e.g. `width: 32, height: 32`) and organize details across layers with `pixel` (`action: \"add_layer\"`, `action: \"set_layer\"` with `visible`/`opacity`).\n\
                                     3. Block silhouettes and details with `pixel` (`action: \"draw\"`, `action: \"draw_line\"` using `start: [x, y]` & `end: [x, y]`, `action: \"draw_rect\"` using `min: [x, y]` & `max: [x, y]` & `filled`, and `action: \"flood_fill\"`); use `mirror_x: true` for symmetrical front sprites and `palette_index: null` to erase.\n\
                                     4. For animation, add frames with `pixel` (`action: \"add_frame\"`, `action: \"set_active_frame\"`, `action: \"set_fps\"`) and enable reference ghosting with `pixel` (`action: \"set_onion_skin\"`, `enabled: true`).\n\
                                     5. Verify pixel placement via `pixel` (`action: \"inspect\"`, `include_pixels: true`, optional `min`/`max` crop) and export with `pixel` (`action: \"export_sprite_sheet\"`, `padding_px`, `columns`) or `project` (`action: \"export\"`, `format: \"png\"` or `\"gif\"`)."
                                )
                            }
                        }]
                    }))
                }
                other => Err((-32602, format!("unknown prompt '{other}'"))),
            }
        }
        other => Err((-32601, format!("method not found: '{other}'"))),
    };

    let response = match result {
        Ok(res) => json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": res
        }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": { "code": code, "message": message }
        }),
    };

    Some(response)
}

/// Headless JSON-RPC 2.0 MCP Server driving `SceneState` through the single Command Bus.
pub struct McpServer {
    pub scene: SceneState,
    pub history: HistoryStack,
    pub allowed_export_dir: PathBuf,
    pub tool_modes: Vec<ToolMode>,
    pub workspaces: Vec<WorkspaceEntry>,
    pub chunk_store: ScreenshotChunkStore,
    pub change_sessions: Mutex<TesselChangeSessionStore>,
    pub walkthrough_sessions: Mutex<WalkthroughSessionStore>,
    workspace_sessions: BTreeMap<String, (SceneState, HistoryStack)>,
    workspace_loader: Option<Box<dyn Fn() -> Vec<WorkspaceEntry> + Send>>,
    renderer: Option<Box<dyn crate::headless::OffscreenRenderer>>,
}

impl McpServer {
    pub fn new(allowed_export_dir: PathBuf) -> Self {
        Self::with_tool_modes(allowed_export_dir, Vec::new())
    }

    pub fn with_tool_modes(allowed_export_dir: PathBuf, tool_modes: Vec<ToolMode>) -> Self {
        Self::with_tool_modes_and_workspaces(allowed_export_dir, tool_modes, Vec::new())
    }

    pub fn with_tool_modes_and_workspaces(
        allowed_export_dir: PathBuf,
        tool_modes: Vec<ToolMode>,
        workspaces: Vec<WorkspaceEntry>,
    ) -> Self {
        Self {
            scene: SceneState::new(),
            history: HistoryStack::new(),
            allowed_export_dir,
            tool_modes,
            workspaces,
            chunk_store: ScreenshotChunkStore::new(),
            change_sessions: Mutex::new(TesselChangeSessionStore::new()),
            walkthrough_sessions: Mutex::new(WalkthroughSessionStore::new()),
            workspace_sessions: BTreeMap::new(),
            workspace_loader: None,
            renderer: None,
        }
    }

    /// Injects a custom [`crate::headless::OffscreenRenderer`] implementation for viewport tools.
    pub fn with_renderer(mut self, renderer: Box<dyn crate::headless::OffscreenRenderer>) -> Self {
        self.renderer = Some(renderer);
        self
    }

    /// Replaces or clears the active [`crate::headless::OffscreenRenderer`] backend.
    pub fn set_renderer(&mut self, renderer: Option<Box<dyn crate::headless::OffscreenRenderer>>) {
        self.renderer = renderer;
    }

    fn ensure_renderer(
        &mut self,
        #[allow(unused_variables)] width: u32,
        #[allow(unused_variables)] height: u32,
    ) -> Result<&mut (dyn crate::headless::OffscreenRenderer + 'static), crate::error::AiError>
    {
        if self.renderer.is_none() {
            #[cfg(feature = "gpu-render")]
            {
                self.renderer = Some(Box::new(crate::headless::HeadlessRenderer::new(
                    width, height,
                )?));
            }
            #[cfg(not(feature = "gpu-render"))]
            {
                return Err(crate::error::AiError::RendererUnavailable(
                    "offscreen GPU renderer unavailable: build tessel-ai with the 'gpu-render' feature or inject a custom OffscreenRenderer".into(),
                ));
            }
        }
        self.renderer.as_deref_mut().ok_or_else(|| {
            crate::error::AiError::RendererUnavailable("offscreen GPU renderer unavailable".into())
        })
    }

    /// Registers a callback invoked before each request to reload authorized workspaces from disk
    /// so workspace additions/revocations made in the GUI take effect live (`F-12`).
    pub fn with_workspace_loader(
        mut self,
        loader: impl Fn() -> Vec<WorkspaceEntry> + Send + 'static,
    ) -> Self {
        self.workspace_loader = Some(Box::new(loader));
        self
    }

    fn refresh_workspaces(&mut self) {
        let Some(ref loader) = self.workspace_loader else {
            return;
        };
        let fresh = loader();
        let active_ids: std::collections::BTreeSet<&str> =
            fresh.iter().map(|w| w.id.as_str()).collect();
        let removed: Vec<String> = self
            .workspace_sessions
            .keys()
            .filter(|id| !active_ids.contains(id.as_str()))
            .cloned()
            .collect();
        for id in removed {
            self.workspace_sessions.remove(&id);
            self.chunk_store.purge_owner(&id);
            match self.change_sessions.lock() {
                Ok(mut s) => s.purge_owner(&id),
                Err(poisoned) => poisoned.into_inner().purge_owner(&id),
            }
            match self.walkthrough_sessions.lock() {
                Ok(mut s) => s.purge_owner(&id),
                Err(poisoned) => poisoned.into_inner().purge_owner(&id),
            }
        }
        self.workspaces = fresh;
    }

    /// Processes a single JSON-RPC 2.0 request and returns an optional response (`None` for notifications).
    pub fn handle_message(&mut self, request: &Value) -> Option<Value> {
        let normalized_req = crate::translator::dispatch::normalize_mcp_tools_call_request(request);
        let request = normalized_req.as_ref().unwrap_or(request);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        if method.starts_with("notifications/") {
            return None;
        }
        self.refresh_workspaces();

        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let active_workspace: Option<WorkspaceEntry> = match extract_body_workspace_id(request)
            .and_then(|b| resolve_workspace(None, b.as_deref(), &self.workspaces))
        {
            Ok(ws) => ws.cloned(),
            Err(err) => {
                log_workspace_auth_failure(&err);
                return if method == "tools/call" {
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                            "isError": true
                        }
                    }))
                } else {
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32002,
                            "message": err.to_string(),
                            "data": err.to_structured_json()
                        }
                    }))
                };
            }
        };

        if method == "tools/call" {
            let name_opt = request
                .get("params")
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str);
            if let Some(name) = name_opt {
                if matches!(
                    name,
                    "viewport_screenshot"
                        | "viewport_screenshot_grid"
                        | "viewport_render_bookmarks"
                        | "viewport_render_queue"
                        | "viewport_screenshot_read_chunk"
                        | "viewport_render_turntable_gif"
                ) {
                    let mode_check_name = request
                        .get("params")
                        .and_then(|p| {
                            crate::translator::dispatch::extract_normalized_grouped_ctx(p, name)
                        })
                        .map(|(g, _)| g)
                        .unwrap_or(name);
                    if let Err(err) = check_tool_mode_allowed(mode_check_name, &self.tool_modes) {
                        return Some(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                                "isError": true
                            }
                        }));
                    }
                    let effective_dir = active_workspace
                        .as_ref()
                        .map(|ws| ws.root_dir.clone())
                        .unwrap_or_else(|| self.allowed_export_dir.clone());
                    let ws_ref = active_workspace.as_ref();
                    match name {
                        "viewport_screenshot" => {
                            return Some(self.call_viewport_screenshot(request, ws_ref));
                        }
                        "viewport_screenshot_grid" => {
                            return Some(self.call_viewport_screenshot_grid(request, ws_ref));
                        }
                        "viewport_render_bookmarks" => {
                            return Some(self.call_viewport_render_bookmarks(
                                request,
                                &effective_dir,
                                ws_ref,
                            ));
                        }
                        "viewport_render_queue" => {
                            return Some(self.call_viewport_render_queue(
                                request,
                                &effective_dir,
                                ws_ref,
                            ));
                        }
                        "viewport_screenshot_read_chunk" => {
                            return Some(self.call_viewport_screenshot_read_chunk(request, ws_ref));
                        }
                        "viewport_render_turntable_gif" => {
                            return Some(self.call_viewport_turntable_gif(
                                request,
                                &effective_dir,
                                ws_ref,
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
        let options = McpDispatchOptions {
            preview_png: None,
            tool_modes: &self.tool_modes,
            workspaces: &self.workspaces,
            header_workspace_id: None,
            is_background_tab: false,
            change_sessions: Some(&self.change_sessions),
            progress_tx: None,
            session_mode: McpSessionMode::Headless,
        };
        let renderer_slot = &mut self.renderer;
        let chunk_store = &mut self.chunk_store;
        let mut render_hook = |tool_name: &str,
                               tool_args: &Value,
                               scene_ref: &SceneState,
                               export_dir: &std::path::Path,
                               ws_opt: Option<&WorkspaceEntry>|
         -> Result<Value, crate::error::AiError> {
            let owner_ws = ws_opt.map(|w| w.id.as_str());
            match tool_name {
                "viewport_screenshot" => {
                    crate::headless::validate_screenshot_args_headless(scene_ref, tool_args)?;
                    if renderer_slot.is_none() {
                        #[cfg(feature = "gpu-render")]
                        {
                            *renderer_slot =
                                Some(Box::new(crate::headless::HeadlessRenderer::new(640, 480)?));
                        }
                        #[cfg(not(feature = "gpu-render"))]
                        {
                            return Err(crate::error::AiError::RendererUnavailable(
                                "offscreen GPU renderer unavailable: build tessel-ai with the 'gpu-render' feature or inject a custom OffscreenRenderer".into(),
                            ));
                        }
                    }
                    let renderer = renderer_slot.as_deref_mut().ok_or_else(|| {
                        crate::error::AiError::RendererUnavailable(
                            "offscreen GPU renderer unavailable".into(),
                        )
                    })?;
                    renderer.render_screenshot_content(
                        scene_ref,
                        tool_args,
                        Some(chunk_store),
                        owner_ws,
                    )
                }
                "viewport_screenshot_grid" => {
                    crate::headless::validate_screenshot_grid_args_headless(scene_ref, tool_args)?;
                    if renderer_slot.is_none() {
                        #[cfg(feature = "gpu-render")]
                        {
                            *renderer_slot =
                                Some(Box::new(crate::headless::HeadlessRenderer::new(640, 480)?));
                        }
                        #[cfg(not(feature = "gpu-render"))]
                        {
                            return Err(crate::error::AiError::RendererUnavailable(
                                "offscreen GPU renderer unavailable: build tessel-ai with the 'gpu-render' feature or inject a custom OffscreenRenderer".into(),
                            ));
                        }
                    }
                    let renderer = renderer_slot.as_deref_mut().ok_or_else(|| {
                        crate::error::AiError::RendererUnavailable(
                            "offscreen GPU renderer unavailable".into(),
                        )
                    })?;
                    renderer.render_screenshot_grid_content(
                        scene_ref,
                        tool_args,
                        Some(chunk_store),
                        owner_ws,
                    )
                }
                "viewport_render_turntable_gif" => {
                    crate::headless::validate_turntable_args_headless(
                        export_dir, tool_args, ws_opt,
                    )?;
                    if renderer_slot.is_none() {
                        #[cfg(feature = "gpu-render")]
                        {
                            *renderer_slot =
                                Some(Box::new(crate::headless::HeadlessRenderer::new(320, 320)?));
                        }
                        #[cfg(not(feature = "gpu-render"))]
                        {
                            return Err(crate::error::AiError::RendererUnavailable(
                                "offscreen GPU renderer unavailable: build tessel-ai with the 'gpu-render' feature or inject a custom OffscreenRenderer".into(),
                            ));
                        }
                    }
                    let renderer = renderer_slot.as_deref_mut().ok_or_else(|| {
                        crate::error::AiError::RendererUnavailable(
                            "offscreen GPU renderer unavailable".into(),
                        )
                    })?;
                    renderer.render_turntable_gif(scene_ref, export_dir, tool_args, ws_opt)
                }
                "viewport_render_queue" => {
                    if tool_args.get("dry_run").and_then(Value::as_bool) == Some(true) {
                        return crate::headless::plan_render_queue_dry_run_json(
                            scene_ref, export_dir, tool_args, ws_opt,
                        );
                    }
                    let _ = crate::headless::plan_render_queue_headless(
                        scene_ref, export_dir, tool_args, ws_opt,
                    )?;
                    if renderer_slot.is_none() {
                        #[cfg(feature = "gpu-render")]
                        {
                            *renderer_slot =
                                Some(Box::new(crate::headless::HeadlessRenderer::new(512, 384)?));
                        }
                        #[cfg(not(feature = "gpu-render"))]
                        {
                            return Err(crate::error::AiError::RendererUnavailable(
                                "offscreen GPU renderer unavailable: build tessel-ai with the 'gpu-render' feature or inject a custom OffscreenRenderer".into(),
                            ));
                        }
                    }
                    let renderer = renderer_slot.as_deref_mut().ok_or_else(|| {
                        crate::error::AiError::RendererUnavailable(
                            "offscreen GPU renderer unavailable".into(),
                        )
                    })?;
                    renderer.render_queue_content(scene_ref, export_dir, tool_args, ws_opt)
                }
                _ => Err(crate::error::AiError::InvalidArguments(format!(
                    "viewport rendering tool '{tool_name}' is not supported inside batch execution"
                ))),
            }
        };
        if let Some(ws) = active_workspace.as_ref() {
            let (ws_scene, ws_history) = self
                .workspace_sessions
                .entry(ws.id.clone())
                .or_insert_with(|| (SceneState::new(), HistoryStack::new()));
            dispatch_mcp_message_with_walkthrough(
                request,
                ws_scene,
                ws_history,
                &self.allowed_export_dir,
                options,
                Some(&self.walkthrough_sessions),
                Some(&mut render_hook),
            )
        } else {
            dispatch_mcp_message_with_walkthrough(
                request,
                &mut self.scene,
                &mut self.history,
                &self.allowed_export_dir,
                options,
                Some(&self.walkthrough_sessions),
                Some(&mut render_hook),
            )
        }
    }

    fn scene_for_workspace(&mut self, active_workspace: Option<&WorkspaceEntry>) -> &SceneState {
        if let Some(ws) = active_workspace {
            let (scene, _) = self
                .workspace_sessions
                .entry(ws.id.clone())
                .or_insert_with(|| (SceneState::new(), HistoryStack::new()));
            scene
        } else {
            &self.scene
        }
    }

    fn extract_tool_args(request: &Value) -> Result<Value, Value> {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request.get("params").and_then(|p| p.get("arguments")) {
            None | Some(Value::Null) => Ok(json!({})),
            Some(v) if v.is_object() => Ok(v.clone()),
            Some(_) => Err(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32602, "message": "'arguments' must be a JSON object" }
            })),
        }
    }

    fn wrap_content_result(id: Value, result: Result<Value, crate::error::AiError>) -> Value {
        match result {
            Ok(content) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "content": content, "isError": false },
            }),
            Err(crate::error::AiError::Timeout {
                tool,
                timeout_secs,
                hint,
            }) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32001,
                    "message": format!("MCP tool '{tool}' timed out after {timeout_secs}s"),
                    "data": {
                        "ok": false,
                        "code": "TIMEOUT",
                        "tool": tool,
                        "timeout_secs": timeout_secs,
                        "hint": hint,
                    },
                },
            }),
            Err(err) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                    "isError": true,
                },
            }),
        }
    }

    /// Renders the current scene offscreen (headless GPU) and returns the encoded image
    /// (PNG/JPEG/WebP, quality, render_scale, draft_mode, 0.5x fallback, or chunked job).
    fn call_viewport_screenshot(
        &mut self,
        request: &Value,
        active_workspace: Option<&WorkspaceEntry>,
    ) -> Value {
        use crate::error::AiError;
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let args = match Self::extract_tool_args(request) {
            Ok(a) => a,
            Err(err_resp) => return err_resp,
        };
        let owner_ws = active_workspace.map(|w| w.id.as_str());
        let scene_snapshot = self.scene_for_workspace(active_workspace).clone();
        let result = (|| -> Result<Value, AiError> {
            // Validate arguments and bookmark resolution before initializing any renderer.
            crate::headless::validate_screenshot_args_headless(&scene_snapshot, &args)?;
            let _ = self.ensure_renderer(640, 480)?;
            let Some(renderer) = self.renderer.as_deref_mut() else {
                return Err(AiError::RendererUnavailable(
                    "offscreen GPU renderer unavailable".into(),
                ));
            };
            renderer.render_screenshot_content(
                &scene_snapshot,
                &args,
                Some(&mut self.chunk_store),
                owner_ws,
            )
        })();
        Self::wrap_content_result(id, result)
    }

    /// Renders a 2×2 multi-angle contact sheet offscreen.
    fn call_viewport_screenshot_grid(
        &mut self,
        request: &Value,
        active_workspace: Option<&WorkspaceEntry>,
    ) -> Value {
        use crate::error::AiError;
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let args = match Self::extract_tool_args(request) {
            Ok(a) => a,
            Err(err_resp) => return err_resp,
        };
        let owner_ws = active_workspace.map(|w| w.id.as_str());
        let scene_snapshot = self.scene_for_workspace(active_workspace).clone();
        let result = (|| -> Result<Value, AiError> {
            crate::headless::validate_screenshot_grid_args_headless(&scene_snapshot, &args)?;
            let _ = self.ensure_renderer(640, 480)?;
            let Some(renderer) = self.renderer.as_deref_mut() else {
                return Err(AiError::RendererUnavailable(
                    "offscreen GPU renderer unavailable".into(),
                ));
            };
            renderer.render_screenshot_grid_content(
                &scene_snapshot,
                &args,
                Some(&mut self.chunk_store),
                owner_ws,
            )
        })();
        Self::wrap_content_result(id, result)
    }

    /// Batch-renders saved camera bookmarks offscreen.
    fn call_viewport_render_bookmarks(
        &mut self,
        request: &Value,
        export_dir: &std::path::Path,
        active_workspace: Option<&WorkspaceEntry>,
    ) -> Value {
        use crate::error::AiError;
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let args = match Self::extract_tool_args(request) {
            Ok(a) => a,
            Err(err_resp) => return err_resp,
        };
        let scene_snapshot = self.scene_for_workspace(active_workspace).clone();
        let result = (|| -> Result<Value, AiError> {
            // Validate all bookmark args and pre-resolve export paths before touching any renderer.
            let effective_dir = active_workspace
                .map(|ws| ws.root_dir.as_path())
                .unwrap_or(export_dir);
            crate::headless::validate_render_bookmarks_args_headless(
                &scene_snapshot,
                effective_dir,
                &args,
                active_workspace.is_some(),
            )?;
            let renderer = self.ensure_renderer(512, 384)?;
            renderer.render_bookmarks_content(&scene_snapshot, export_dir, &args, active_workspace)
        })();
        Self::wrap_content_result(id, result)
    }

    /// Executes a deterministic View Renderer batch review queue (`bookmarks x scenarios x solo
    /// turntables`, `TS7`), supporting headless `dry_run=true` without initializing a GPU.
    fn call_viewport_render_queue(
        &mut self,
        request: &Value,
        export_dir: &std::path::Path,
        active_workspace: Option<&WorkspaceEntry>,
    ) -> Value {
        use crate::error::AiError;
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let args = match Self::extract_tool_args(request) {
            Ok(a) => a,
            Err(err_resp) => return err_resp,
        };
        let scene_snapshot = self.scene_for_workspace(active_workspace).clone();
        let result = (|| -> Result<Value, AiError> {
            let plan = crate::headless::plan_render_queue_headless(
                &scene_snapshot,
                export_dir,
                &args,
                active_workspace,
            )?;
            if plan.dry_run {
                let dry = crate::headless::plan_render_queue_dry_run_json(
                    &scene_snapshot,
                    export_dir,
                    &args,
                    active_workspace,
                )?;
                return Ok(json!([{ "type": "text", "text": dry.to_string() }]));
            }
            let renderer = self.ensure_renderer(512, 384)?;
            renderer.render_queue_content(&scene_snapshot, export_dir, &args, active_workspace)
        })();
        Self::wrap_content_result(id, result)
    }

    /// Reads one base64 chunk of a chunked screenshot job (no GPU needed).
    fn call_viewport_screenshot_read_chunk(
        &mut self,
        request: &Value,
        active_workspace: Option<&WorkspaceEntry>,
    ) -> Value {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let args = match Self::extract_tool_args(request) {
            Ok(a) => a,
            Err(err_resp) => return err_resp,
        };
        let owner_ws = active_workspace.map(|w| w.id.as_str());
        match self
            .chunk_store
            .execute_read_chunk_for_owner(&args, owner_ws)
        {
            Ok(val) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": val.to_string() }],
                    "isError": false,
                },
            }),
            Err(err) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                    "isError": true,
                },
            }),
        }
    }

    /// Renders a 360-degree animated turntable GIF offscreen and saves it inside `export_dir`.
    fn call_viewport_turntable_gif(
        &mut self,
        request: &Value,
        export_dir: &std::path::Path,
        active_workspace: Option<&WorkspaceEntry>,
    ) -> Value {
        use crate::error::AiError;
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let args = match Self::extract_tool_args(request) {
            Ok(a) => a,
            Err(err_resp) => return err_resp,
        };
        let scene_snapshot = self.scene_for_workspace(active_workspace).clone();
        let result = (|| -> Result<Value, AiError> {
            crate::headless::validate_turntable_args_headless(export_dir, &args, active_workspace)?;
            let renderer = self.ensure_renderer(320, 320)?;
            renderer.render_turntable_gif(&scene_snapshot, export_dir, &args, active_workspace)
        })();
        match result {
            Ok(val) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": val.to_string() }],
                    "isError": false,
                },
            }),
            Err(err) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
                    "isError": true,
                },
            }),
        }
    }

    /// Runs the line-delimited JSON-RPC stdio transport loop until EOF, enforcing
    /// [`MAX_STDIO_LINE_BYTES`] per request line (`MG-07`).
    pub fn run_stdio(&mut self) -> io::Result<()> {
        let stdin = io::stdin();
        let mut reader = stdin.lock();
        let mut stdout = io::stdout().lock();
        self.run_stdio_with_io(&mut reader, &mut stdout)
    }

    fn run_stdio_with_io<R: BufRead, W: Write>(
        &mut self,
        reader: &mut R,
        writer: &mut W,
    ) -> io::Result<()> {
        loop {
            let response = match read_bounded_line(reader, MAX_STDIO_LINE_BYTES)? {
                BoundedLine::Eof => break,
                BoundedLine::Oversized => Some(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32600,
                        "message": format!(
                            "request line exceeds maximum size of {} bytes",
                            MAX_STDIO_LINE_BYTES
                        )
                    }
                })),
                BoundedLine::Line(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<Value>(trimmed) {
                        Ok(req) => self.handle_message(&req),
                        Err(err) => Some(json!({
                            "jsonrpc": "2.0",
                            "id": Value::Null,
                            "error": { "code": -32700, "message": format!("parse error: {err}") }
                        })),
                    }
                }
            };
            if let Some(resp) = response {
                writeln!(writer, "{resp}")?;
                writer.flush()?;
            }
        }
        Ok(())
    }
}

/// Hard cap per JSON-RPC stdio request line (2 MiB, matching HTTP `/mcp` `Content-Length` cap).
const MAX_STDIO_LINE_BYTES: usize = 2 * 1024 * 1024;

enum BoundedLine {
    Eof,
    Line(String),
    Oversized,
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<BoundedLine> {
    let mut buf = Vec::new();
    let mut oversized = false;
    let mut saw_any = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            if !saw_any {
                return Ok(BoundedLine::Eof);
            }
            break;
        }
        saw_any = true;
        let (to_consume, found_newline) = match available.iter().position(|&b| b == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (available.len(), false),
        };
        if !oversized {
            let chunk = if found_newline {
                &available[..to_consume - 1]
            } else {
                &available[..to_consume]
            };
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                oversized = true;
                buf.clear();
                buf.shrink_to_fit();
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        reader.consume(to_consume);
        if found_newline {
            break;
        }
    }
    if oversized {
        return Ok(BoundedLine::Oversized);
    }
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(BoundedLine::Line)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Curated `scene_batch` recipes exposed via `tessel://recipes/scene_batch`.
fn curated_scene_batch_recipes_json() -> Value {
    json!({
        "max_calls_per_batch": 512,
        "chaining_syntax": "\"$N.field\" (e.g. \"$1.node_id\" references result of call index 1)",
        "conventions": {
            "mesh_create_primitive": "bottom-anchored: y in [0, size_y], centered in X/Z",
            "character_set_bone_pose": "Right-Handed +Y Up, +Z Front, +X Left; +X pitch tilts forward, +Y yaw turns toward +X (Left)",
            "png_export": "project_export format=png requires active PixelCanvas; use viewport_screenshot for 3D PNG"
        },
        "recipes": [
            {
                "id": "lowpoly-crate-prop",
                "title": "Low-Poly Crate Prop (Palette + Bottom-Anchored Primitive + Material + Bevel)",
                "calls": [
                    { "name": "scene_clear", "arguments": {} },
                    { "name": "palette_set_color", "arguments": { "palette_index": 10, "hex": "#8B5A2B", "roughness": 0.75, "metallic": 0.0 } },
                    { "name": "mesh_create_primitive", "arguments": { "name": "CrateBase", "kind": "cube", "size": [1.0, 1.0, 1.0], "palette_index": 10 } },
                    { "name": "mesh_set_material", "arguments": { "node_id": "$2.node_id", "roughness": 0.75, "metallic": 0.0 } },
                    { "name": "mesh_bevel", "arguments": { "node_id": "$2.node_id", "amount": 0.12 } }
                ]
            },
            {
                "id": "voxel-monolith",
                "title": "Voxel Monolith (Palette + Voxel Box + Lighting)",
                "calls": [
                    { "name": "scene_clear", "arguments": {} },
                    { "name": "palette_set_color", "arguments": { "palette_index": 12, "hex": "#3B82F6", "emissive": 0.5 } },
                    { "name": "voxel_fill_box", "arguments": { "min": [-2, 0, -2], "max": [2, 8, 2], "palette_index": 12 } },
                    { "name": "scene_set_lighting", "arguments": { "azimuth_deg": 40.0, "elevation_deg": 55.0 } }
                ]
            },
            {
                "id": "humanoid-rig-and-pose",
                "title": "Low-Poly Torso + Humanoid Rig + Bone Pose",
                "calls": [
                    { "name": "scene_clear", "arguments": {} },
                    { "name": "mesh_create_primitive", "arguments": { "name": "Body", "kind": "capsule", "size": [0.5, 1.8, 0.4], "palette_index": 4 } },
                    { "name": "character_apply_biped_rig", "arguments": { "preset": "humanoid" } },
                    { "name": "character_set_bone_pose", "arguments": { "bone_id": 2, "rotation_deg": [10.0, 15.0, 0.0] } }
                ]
            }
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_lifecycle_fill_box_and_export_glb() {
        let export_dir = std::env::temp_dir().join("tessel_mcp_test");
        let _ = std::fs::remove_dir_all(&export_dir);
        let mut server = McpServer::new(export_dir.clone());

        let init = server
            .handle_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }))
            .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "tessel-mcp");
        assert_eq!(
            init["result"]["export_dir"],
            canonical_export_dir_string(&export_dir)
        );

        let list = server
            .handle_message(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
            .unwrap();
        assert!(!list["result"]["tools"].as_array().unwrap().is_empty());

        let fill = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "voxel_fill_box",
                    "arguments": {
                        "min": [0, 0, 0],
                        "max": [2, 2, 2],
                        "palette_index": 4
                    }
                }
            }))
            .unwrap();
        assert_eq!(fill["result"]["isError"], false);

        let exp = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "project_export",
                    "arguments": {
                        "filename": "mcp_cube.glb",
                        "format": "glb",
                        "preset": "godot4"
                    }
                }
            }))
            .unwrap();
        assert_eq!(exp["result"]["isError"], false);
        assert!(export_dir.join("mcp_cube.glb").exists());

        // Path traversal must be rejected cleanly
        let denied = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "project_export",
                    "arguments": {
                        "filename": "../escape.glb",
                        "format": "glb"
                    }
                }
            }))
            .unwrap();
        assert_eq!(denied["result"]["isError"], true);
        assert!(denied["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("EXPORT_PATH_DENIED"));

        let _ = std::fs::remove_dir_all(&export_dir);
    }

    #[test]
    fn mcp_viewport_screenshot_needs_gpu_but_validates_args_first() {
        let export_dir = std::env::temp_dir().join("tessel_mcp_shot_test");
        let _ = std::fs::remove_dir_all(&export_dir);
        let mut server = McpServer::new(export_dir);

        // Bad camera args fail before any GPU is touched.
        let bad = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "viewport_screenshot",
                    "arguments": { "target": [0.0, 0.0] }
                }
            }))
            .unwrap();
        assert_eq!(bad["result"]["isError"], true);
        assert!(bad["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("target"));

        // A real render needs a GPU; CI sandboxes without one get a clear
        // error instead of a hang (run with a GPU, e.g. lavapipe, for pixels).
        let shot = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "viewport_screenshot",
                    "arguments": { "width": 64, "height": 64 }
                }
            }))
            .unwrap();
        if shot["result"]["isError"] == true {
            let msg = shot["result"]["content"][0]["text"].as_str().unwrap();
            assert!(
                msg.contains("GPU"),
                "GPU-less failure must say so, got: {msg}"
            );
            eprintln!("SKIP pixels: no GPU adapter in this environment");
            return;
        }
        let content = shot["result"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        let b64 = content[1]["data"].as_str().unwrap();
        assert_eq!(content[1]["mimeType"], "image/png");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap();
        assert_eq!(&bytes[1..4], b"PNG", "must be a real PNG file");
    }

    #[test]
    fn mcp_rejects_out_of_bounds_and_excessive_batches() {
        let mut server = McpServer::new(std::env::temp_dir());
        let oob = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "voxel_fill_box",
                    "arguments": {
                        "min": [0, 0, 0],
                        "max": [300, 1, 1],
                        "palette_index": 4
                    }
                }
            }))
            .unwrap();
        assert_eq!(oob["result"]["isError"], true);
        assert!(oob["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("OUT_OF_BOUNDS"));
    }

    #[test]
    fn mcp_viewport_preview_returns_base64_png_when_available() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let dir = std::env::temp_dir();
        let fake_png = [0x89u8, 0x50, 0x4E, 0x47];
        let resp = dispatch_mcp_message_with_preview(
            &json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "resources/read",
                "params": { "uri": "tessel://viewport/preview" }
            }),
            &mut scene,
            &mut history,
            &dir,
            Some(&fake_png),
        )
        .unwrap();
        assert_eq!(
            resp["result"]["contents"][0]["uri"],
            "tessel://viewport/preview"
        );
        assert_eq!(resp["result"]["contents"][0]["mimeType"], "image/png");
        assert_eq!(resp["result"]["contents"][0]["blob"], "iVBORw==");
        assert!(resp["result"]["contents"][0].get("text").is_none());
    }

    #[test]
    fn mcp_prompts_list_and_get_return_skills() {
        let mut server = McpServer::new(std::env::temp_dir());
        let list = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "prompts/list"
            }))
            .unwrap();
        let init = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "initialize"
            }))
            .unwrap();
        let instructions = init["result"]["instructions"].as_str().unwrap();
        assert!(instructions.contains("scene_set_node_transform"));
        assert!(instructions.contains("mesh_translate_face"));
        assert!(instructions.contains("mirror_x"));
        assert!(instructions.contains("mesh_paint_spot"));
        assert!(instructions.contains("mesh_smooth_subdivide"));
        assert!(instructions.contains("mesh_create_lathe"));
        assert!(instructions.contains("mesh_create_extruded_polygon"));
        assert!(instructions.contains("character_snapshot_pose_to_keyframe"));
        assert!(instructions.contains("end_world_rotation_deg"));
        assert!(instructions.contains("viewport_render_turntable_gif"));
        assert!(instructions.contains("512"));

        let prompts = list["result"]["prompts"].as_array().unwrap();
        assert_eq!(prompts.len(), 7);

        let lp_skill = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 13,
                "method": "prompts/get",
                "params": {
                    "name": "create-lowpoly-character",
                    "arguments": { "character_concept": "PUBG Lone Survivor" }
                }
            }))
            .unwrap();
        let lp_text = lp_skill["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(lp_text.contains("PUBG Lone Survivor"));
        assert!(lp_text.contains("mesh_create_raw"));
        assert!(lp_text.contains("mesh_create_lathe"));
        assert!(lp_text.contains("mesh_create_extruded_polygon"));
        assert!(lp_text.contains("character_snapshot_pose_to_keyframe"));
        assert!(lp_text.contains("viewport_render_turntable_gif"));
        assert!(lp_text.contains("character_set_node_bone_mask"));

        let rig_skill = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "prompts/get",
                "params": {
                    "name": "rig-and-animate-character",
                    "arguments": { "animation_style": "combat ready" }
                }
            }))
            .unwrap();
        let rig_text = rig_skill["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(rig_text.contains("combat ready"));
        assert!(rig_text.contains("character_set_keyframe"));

        let get = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "prompts/get",
                "params": {
                    "name": "create-voxel-character",
                    "arguments": { "character_concept": "cyber knight" }
                }
            }))
            .unwrap();
        let text = get["result"]["messages"][0]["content"]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("cyber knight"));
        assert!(text.contains("voxel_fill_box"));
    }

    #[test]
    fn b2_curated_scene_batch_recipes_resource_is_valid_and_executable() {
        let dir = std::env::temp_dir().join("tessel_b2_recipes_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut server = McpServer::new(dir.clone());

        let list = server
            .handle_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }))
            .unwrap();
        let resources = list["result"]["resources"].as_array().unwrap();
        assert!(resources
            .iter()
            .any(|r| r["uri"] == "tessel://recipes/scene_batch"));

        let read = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "resources/read",
                "params": { "uri": "tessel://recipes/scene_batch" }
            }))
            .unwrap();
        let text = read["result"]["contents"][0]["text"].as_str().unwrap();
        let doc: Value = serde_json::from_str(text).unwrap();
        let recipes = doc["recipes"].as_array().unwrap();
        assert!(recipes.len() >= 3);

        // Execute every curated recipe via scene_batch to verify all run atomically.
        for recipe in recipes {
            let calls = recipe["calls"].clone();
            let batch = server
                .handle_message(&json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "scene_batch",
                        "arguments": { "calls": calls }
                    }
                }))
                .unwrap();
            assert_eq!(
                batch["result"]["isError"], false,
                "recipe {} failed: {batch}",
                recipe["id"]
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn b2_mode_scoped_toolsets_enforce_tools_call_and_filter_tools_list() {
        let dir = std::env::temp_dir().join("tessel_b2_tool_modes_enforce");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut server =
            McpServer::with_tool_modes(dir.clone(), vec![ToolMode::Scene, ToolMode::Poly]);

        let list = server
            .handle_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
            .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "scene_node"));
        assert!(tools.iter().any(|t| t["name"] == "mesh_create"));
        assert!(!tools.iter().any(|t| t["name"] == "pixel"));
        assert!(!tools.iter().any(|t| t["name"] == "viewport"));

        // Allowed tool succeeds
        let ok_call = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "scene_inspect", "arguments": { "summary_only": true } }
            }))
            .unwrap();
        assert_eq!(ok_call["result"]["isError"], false);

        // Disallowed pixel tool is blocked with structured error
        let blocked_pixel = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "pixel_create_canvas", "arguments": { "width": 16, "height": 16 } }
            }))
            .unwrap();
        assert_eq!(blocked_pixel["result"]["isError"], true);
        let err_txt = blocked_pixel["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(err_txt.contains("disabled under active tool modes"));

        // Disallowed special viewport tool is also blocked by McpServer::handle_message
        let blocked_vp = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "viewport_screenshot", "arguments": {} }
            }))
            .unwrap();
        assert_eq!(blocked_vp["result"]["isError"], true);

        // C1: scene_batch must enforce server tool_modes on every sub-call (normal & dry_run)
        let blocked_batch = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "scene_batch",
                    "arguments": {
                        "calls": [
                            { "name": "pixel_create_canvas", "arguments": { "width": 16, "height": 16 } }
                        ]
                    }
                }
            }))
            .unwrap();
        assert_eq!(blocked_batch["result"]["isError"], true);
        assert!(blocked_batch["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("disabled under active tool modes"));

        // H1: tools/list params.modes must intersect with server tool_modes (never widen or fallback to all)
        let empty_intersect = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/list",
                "params": { "modes": ["pixel"] }
            }))
            .unwrap();
        assert!(empty_intersect["result"]["tools"]
            .as_array()
            .unwrap()
            .is_empty());

        let partial_intersect = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/list",
                "params": { "modes": ["scene", "pixel"] }
            }))
            .unwrap();
        let partial_tools = partial_intersect["result"]["tools"].as_array().unwrap();
        assert!(partial_tools.iter().any(|t| t["name"] == "scene_node"));
        assert!(!partial_tools.iter().any(|t| t["name"] == "pixel"));
        assert!(!partial_tools.iter().any(|t| t["name"] == "mesh_create"));

        // L2: initialize reports listChanged=false and unknown tool returns unknown_tool (not disabled mode)
        let init = server
            .handle_message(&json!({ "jsonrpc": "2.0", "id": 8, "method": "initialize" }))
            .unwrap();
        assert_eq!(
            init["result"]["capabilities"]["tools"]["listChanged"],
            false
        );

        let unknown_call = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": { "name": "nonexistent_magic_tool", "arguments": {} }
            }))
            .unwrap();
        assert_eq!(unknown_call["result"]["isError"], true);
        let unknown_txt = unknown_call["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(
            unknown_txt.contains("UNKNOWN_TOOL"),
            "expected UNKNOWN_TOOL error code, got: {unknown_txt}"
        );

        // H4: mesh_join excludes target_node_id from source_node_ids so joined_sources count is exact
        let c_a = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": { "name": "mesh_create_primitive", "arguments": { "name": "TargetMesh", "kind": "cube" } }
            }))
            .unwrap();
        let c_a_val: Value =
            serde_json::from_str(c_a["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let target_id = c_a_val["node_id"].as_u64().unwrap();
        let c_b = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": { "name": "mesh_create_primitive", "arguments": { "name": "SrcMesh", "kind": "cube" } }
            }))
            .unwrap();
        let c_b_val: Value =
            serde_json::from_str(c_b["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let src_id = c_b_val["node_id"].as_u64().unwrap();
        let joined = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 12,
                "method": "tools/call",
                "params": {
                    "name": "mesh_join",
                    "arguments": { "target_node_id": target_id, "source_node_ids": [target_id, src_id] }
                }
            }))
            .unwrap();
        assert_eq!(joined["result"]["isError"], false);
        let joined_val: Value =
            serde_json::from_str(joined["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(joined_val["joined_sources"], 1);

        // H3: screenshot draft_mode inherits scene.draft_mode and live FB eligibility checks draft match
        #[cfg(feature = "gpu-render")]
        {
            let mut draft_scene = SceneState::new();
            draft_scene.draft_mode = true;
            let parsed_default = crate::headless::parse_screenshot_args(&json!({})).unwrap();
            assert!(parsed_default.effective_draft_mode(&draft_scene));
            assert!(parsed_default.prefers_live_framebuffer_for_scene(&draft_scene));
            let parsed_hq =
                crate::headless::parse_screenshot_args(&json!({ "draft_mode": false })).unwrap();
            assert!(!parsed_hq.effective_draft_mode(&draft_scene));
            assert!(!parsed_hq.prefers_live_framebuffer_for_scene(&draft_scene));
            let grid_default =
                crate::headless::parse_screenshot_grid_args(&draft_scene, &json!({})).unwrap();
            assert!(grid_default.draft_mode);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ar5_tessel_change_session_token_paginates_without_resending_targets_and_isolates_workspaces()
    {
        let dir = std::env::temp_dir().join("tessel_ar5_session_token_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ws_a = WorkspaceEntry {
            id: "ws_ar5_alpha".into(),
            name: "Alpha".into(),
            root_dir: dir.join("alpha"),
        };
        let ws_b = WorkspaceEntry {
            id: "ws_ar5_beta".into(),
            name: "Beta".into(),
            root_dir: dir.join("beta"),
        };
        std::fs::create_dir_all(&ws_a.root_dir).unwrap();
        std::fs::create_dir_all(&ws_b.root_dir).unwrap();

        let mut server = McpServer::with_tool_modes_and_workspaces(
            dir.clone(),
            Vec::new(),
            vec![ws_a.clone(), ws_b.clone()],
        );

        let targets: Vec<Value> = (0..7)
            .map(|i| {
                json!({
                    "name": "mesh_create_primitive",
                    "arguments": {
                        "name": format!("Cube_{i}"),
                        "kind": "cube",
                        "size": 1.0
                    }
                })
            })
            .collect();

        // Page 1: send 7 targets with max_targets=3 -> receives session_token and next_cursor=3
        let p1 = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change",
                    "arguments": {
                        "workspace_id": "ws_ar5_alpha",
                        "targets": targets,
                        "max_targets": 3,
                        "compact": true
                    }
                }
            }))
            .unwrap();
        assert_eq!(p1["result"]["isError"], false, "p1 failed: {p1}");
        let p1_val: Value =
            serde_json::from_str(p1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(p1_val["applied_count"], 3);
        assert_eq!(p1_val["next_cursor"], 3);
        let token = p1_val["session_token"].as_str().unwrap().to_string();
        assert!(token.starts_with("tchg_"));

        // Cross-workspace resume must be rejected with identical not-found error
        let cross = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change",
                    "arguments": {
                        "workspace_id": "ws_ar5_beta",
                        "session_token": token,
                        "max_targets": 3
                    }
                }
            }))
            .unwrap();
        assert_eq!(cross["result"]["isError"], true);

        // Page 2: resume using ONLY session_token (no targets, no explicit cursor)
        let p2 = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change",
                    "arguments": {
                        "workspace_id": "ws_ar5_alpha",
                        "session_token": token,
                        "max_targets": 3,
                        "compact": true
                    }
                }
            }))
            .unwrap();
        assert_eq!(p2["result"]["isError"], false, "p2 failed: {p2}");
        let p2_val: Value =
            serde_json::from_str(p2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(p2_val["cursor"], 3);
        assert_eq!(p2_val["applied_count"], 3);
        assert_eq!(p2_val["next_cursor"], 6);
        assert_eq!(p2_val["session_token"], token);

        // Page 3: final target completes and retires the session automatically
        let p3 = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change",
                    "arguments": {
                        "workspace_id": "ws_ar5_alpha",
                        "session_token": token,
                        "max_targets": 3,
                        "compact": true
                    }
                }
            }))
            .unwrap();
        assert_eq!(p3["result"]["isError"], false, "p3 failed: {p3}");
        let p3_val: Value =
            serde_json::from_str(p3["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(p3_val["cursor"], 6);
        assert_eq!(p3_val["applied_count"], 1);
        assert!(p3_val["next_cursor"].is_null());
        assert_eq!(p3_val["session_completed"], true);

        // Retired session token cannot be reused
        let p4 = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change",
                    "arguments": {
                        "workspace_id": "ws_ar5_alpha",
                        "session_token": token
                    }
                }
            }))
            .unwrap();
        assert_eq!(p4["result"]["isError"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ar5_tessel_change_history_mcp_inspect_undo_redo_per_group_and_view_renderer_guard() {
        let dir = std::env::temp_dir().join("tessel_ar5_history_mcp_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut server = McpServer::new(dir.clone());
        let g_a_main = tessel_core::GroupPath::new("group-scenes/alpha").unwrap();
        let g_a = tessel_core::GroupPath::new("group-scenes/alpha/props").unwrap();
        let g_b_main = tessel_core::GroupPath::new("group-scenes/beta").unwrap();
        let g_b = tessel_core::GroupPath::new("group-scenes/beta/props").unwrap();
        for (gp, name) in [
            (g_a_main, "alpha"),
            (g_a, "props"),
            (g_b_main, "beta"),
            (g_b, "props"),
        ] {
            server
                .history
                .execute(
                    &mut server.scene,
                    tessel_core::Command::CreateStudioGroup {
                        group_path: gp,
                        name: name.into(),
                        type_file: tessel_core::GroupTypeFile::LowPoly,
                        transform: tessel_core::Transform::default(),
                    },
                )
                .unwrap();
        }

        let run = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change",
                    "arguments": {
                        "targets": [
                            {
                                "group_path": "group-scenes/alpha/props",
                                "name": "mesh_create_primitive",
                                "arguments": { "name": "AlphaBox", "kind": "cube" }
                            },
                            {
                                "group_path": "group-scenes/beta/props",
                                "name": "mesh_create_primitive",
                                "arguments": { "name": "BetaBox", "kind": "cube" }
                            }
                        ]
                    }
                }
            }))
            .unwrap();
        assert_eq!(
            run["result"]["isError"], false,
            "tessel_change failed: {run}"
        );

        let insp = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change_history",
                    "arguments": { "action": "inspect" }
                }
            }))
            .unwrap();
        assert_eq!(insp["result"]["isError"], false);
        let insp_val: Value =
            serde_json::from_str(insp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(insp_val["group_count"], 2);
        // TS1 unified TesselChangeHistory captures the 4 StudioGlobal CreateStudioGroup setup turns
        // plus the 2 per-group SceneBurst turns (1 in alpha/props, 1 in beta/props).
        assert_eq!(insp_val["active_turns"], 6);
        let groups_arr = insp_val["groups"].as_array().unwrap();
        assert_eq!(groups_arr.len(), 2);
        assert!(groups_arr.iter().all(|g| g["active_turns"] == 1));

        // Per-group undo on alpha removes AlphaBox while keeping BetaBox intact
        let undo_a = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change_history",
                    "arguments": {
                        "action": "undo",
                        "group_path": "group-scenes/alpha/props"
                    }
                }
            }))
            .unwrap();
        assert_eq!(
            undo_a["result"]["isError"], false,
            "undo_a failed: {undo_a}"
        );
        assert!(server.scene.nodes.values().all(|n| n.name != "AlphaBox"));
        assert!(server.scene.nodes.values().any(|n| n.name == "BetaBox"));

        // Per-group redo on alpha restores AlphaBox
        let redo_a = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change_history",
                    "arguments": {
                        "action": "redo",
                        "group_path": "group-scenes/alpha/props"
                    }
                }
            }))
            .unwrap();
        assert_eq!(
            redo_a["result"]["isError"], false,
            "redo_a failed: {redo_a}"
        );
        assert!(server.scene.nodes.values().any(|n| n.name == "AlphaBox"));

        // View Renderer allows read-only inspect but blocks undo/redo
        server.scene.view_renderer.active = true;
        let vr_insp = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change_history",
                    "arguments": { "action": "inspect" }
                }
            }))
            .unwrap();
        assert_eq!(vr_insp["result"]["isError"], false);

        let vr_undo = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "tessel_change_history",
                    "arguments": {
                        "action": "undo",
                        "group_path": "group-scenes/alpha/props"
                    }
                }
            }))
            .unwrap();
        assert_eq!(vr_undo["result"]["isError"], true);
        let vr_txt = vr_undo["result"]["content"][0]["text"].as_str().unwrap();
        assert!(vr_txt.contains("VIEW_RENDERER_READ_ONLY"), "got: {vr_txt}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ar5_project_export_and_convert_legacy_stream_sse_progress_notifications() {
        let dir = std::env::temp_dir().join("tessel_ar5_export_progress_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreatePrimitiveMesh {
                    name: "ExportCube".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();

        // 1. project_export emits monotonic SSE progress milestones (0..=3)
        let (ptx, prx) = mpsc::sync_channel::<McpProgressUpdate>(16);
        let resp = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "project_export",
                    "arguments": { "filename": "ar5_out.glb", "format": "glb" }
                }
            }),
            &mut scene,
            &mut history,
            &dir,
            McpDispatchOptions {
                progress_tx: Some(&ptx),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(resp["result"]["isError"], false, "export failed: {resp}");
        let export_events: Vec<McpProgressUpdate> = prx.try_iter().collect();
        assert!(
            export_events.len() >= 3,
            "expected >=3 progress milestones for project_export, got {}",
            export_events.len()
        );
        assert_eq!(export_events.first().unwrap().progress, 0.0);
        let last = export_events.last().unwrap();
        assert_eq!(Some(last.progress), last.total);

        // 2. project_convert_legacy emits monotonic SSE progress milestones (0..=3)
        let legacy_path = dir.join("legacy_v2.tessel");
        let legacy_bytes = tessel_io::encode_tessel_project(&scene).unwrap();
        std::fs::write(&legacy_path, legacy_bytes).unwrap();

        let (ptx2, prx2) = mpsc::sync_channel::<McpProgressUpdate>(16);
        let conv = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "project_convert_legacy",
                    "arguments": {
                        "filename": "legacy_v2.tessel",
                        "output_filename": "converted_v3.tessel",
                        "create_backup": false,
                        "replace_in_place": false
                    }
                }
            }),
            &mut scene,
            &mut history,
            &dir,
            McpDispatchOptions {
                progress_tx: Some(&ptx2),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(conv["result"]["isError"], false, "convert failed: {conv}");
        let conv_events: Vec<McpProgressUpdate> = prx2.try_iter().collect();
        assert!(
            conv_events.len() >= 3,
            "expected >=3 progress milestones for project_convert_legacy, got {}",
            conv_events.len()
        );
        assert_eq!(conv_events.first().unwrap().progress, 0.0);
        let last_conv = conv_events.last().unwrap();
        assert_eq!(Some(last_conv.progress), last_conv.total);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave2_mg07_stdio_rejects_oversized_line_and_continues() {
        let dir = std::env::temp_dir().join("tessel_wave2_mg07_stdio");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut server = McpServer::new(dir.clone());
        let mut input = vec![b'x'; MAX_STDIO_LINE_BYTES + 64];
        input.push(b'\n');
        input.extend_from_slice(br#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#);
        input.push(b'\n');

        let mut reader = io::Cursor::new(input);
        let mut output = Vec::new();
        server
            .run_stdio_with_io(&mut reader, &mut output)
            .expect("run_stdio_with_io");

        let out_str = String::from_utf8(output).expect("utf8 output");
        let lines: Vec<&str> = out_str.lines().collect();
        assert_eq!(lines.len(), 2, "expected 2 responses, got: {out_str}");

        let err_resp: Value = serde_json::from_str(lines[0]).expect("parse error json");
        assert_eq!(err_resp["error"]["code"], json!(-32600));
        assert!(err_resp["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("exceeds maximum size"));

        let ok_resp: Value = serde_json::from_str(lines[1]).expect("parse ping json");
        assert_eq!(ok_resp["id"], json!(7));
        assert!(ok_resp.get("result").is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
