use std::path::Path;
use std::sync::Mutex;

use glam::Vec3;
use serde_json::{json, Map, Value};
use tessel_core::{
    probe_headroom_clearance, run_walkthrough_path, simulate_walkthrough_move,
    spawn_walkthrough_character, step_walkthrough_character, SceneState, WalkthroughCharacterState,
    WalkthroughInput, WalkthroughPathSegmentReport, DEFAULT_HEADROOM_PROBE_DISTANCE_M,
};

use super::helpers::{
    parse_opt_bool_default, parse_opt_bool_opt, parse_opt_f32_opt, parse_opt_vec3,
};
use super::{sanitize_f32_json_value, ViewportRenderFn};
use crate::error::AiError;
use crate::walkthrough_session::{
    eye_camera_pose_for, WalkthroughSessionState, WalkthroughSessionStore,
    WALKTHROUGH_EYE_CAMERA_DISTANCE_M, WALKTHROUGH_MAX_PITCH_DEG, WALKTHROUGH_MIN_PITCH_DEG,
};

/// Internal response key carrying extra MCP `content` blocks (e.g. post-move screenshot or
/// waypoint contact-sheet `image` blocks) unpacked at the MCP `tools/call` boundary.
pub(crate) const MCP_EXTRA_CONTENT_KEY: &str = "_mcp_extra_content";

const MAX_WALKTHROUGH_WAYPOINTS: usize = 64;
const MAX_MOVE_DISTANCE_M: f32 = 200.0;
const MAX_MOVE_DURATION_SECS: f32 = 60.0;
const DEFAULT_MOVE_INPUT_DURATION_SECS: f32 = 0.5;
const DEFAULT_JUMP_DURATION_SECS: f32 = 0.6;

pub(super) fn is_walkthrough_tool(name: &str) -> bool {
    matches!(
        name,
        "viewport_get_walkthrough_state"
            | "viewport_walkthrough_teleport"
            | "viewport_walkthrough_move"
            | "viewport_walkthrough_follow_path"
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &SceneState,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    walkthrough_sessions: Option<&Mutex<WalkthroughSessionStore>>,
    viewport_render: Option<&mut ViewportRenderFn<'_>>,
) -> Result<Value, AiError> {
    let owner_ws = active_workspace.map(|ws| ws.id.as_str());
    let mut ephemeral = WalkthroughSessionState::new();
    match walkthrough_sessions {
        Some(store_mutex) => {
            let mut guard = store_mutex
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let session = guard.get_or_default_mut(owner_ws);
            dispatch_with_session(
                name,
                args,
                scene,
                allowed_export_dir,
                active_workspace,
                session,
                viewport_render,
            )
        }
        None => dispatch_with_session(
            name,
            args,
            scene,
            allowed_export_dir,
            active_workspace,
            &mut ephemeral,
            viewport_render,
        ),
    }
}

fn dispatch_with_session(
    name: &str,
    args: &Value,
    scene: &SceneState,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    session: &mut WalkthroughSessionState,
    viewport_render: Option<&mut ViewportRenderFn<'_>>,
) -> Result<Value, AiError> {
    match name {
        "viewport_get_walkthrough_state" => execute_get_state(scene, session),
        "viewport_walkthrough_teleport" => execute_teleport(args, scene, session),
        "viewport_walkthrough_move" => execute_move(
            args,
            scene,
            allowed_export_dir,
            active_workspace,
            session,
            viewport_render,
        ),
        "viewport_walkthrough_follow_path" => execute_follow_path(
            args,
            scene,
            allowed_export_dir,
            active_workspace,
            session,
            viewport_render,
        ),
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

fn parse_bounded_f32_opt(
    args: &Value,
    field: &str,
    min: f32,
    max: f32,
) -> Result<Option<f32>, AiError> {
    let Some(v) = parse_opt_f32_opt(args, field)? else {
        return Ok(None);
    };
    if v < min || v > max {
        return Err(AiError::InvalidArguments(format!(
            "'{field}' must be between {min} and {max} (got {v})"
        )));
    }
    Ok(Some(v))
}

fn parse_opt_move_input(args: &Value) -> Result<Option<[f32; 2]>, AiError> {
    let Some(raw) = args.get("move_input") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let arr = raw.as_array().ok_or_else(|| {
        AiError::InvalidArguments(
            "'move_input' must be an array of 2 finite numbers [forward, strafe] in -1.0..=1.0"
                .into(),
        )
    })?;
    if arr.len() != 2 {
        return Err(AiError::InvalidArguments(
            "'move_input' must have exactly 2 numbers [forward, strafe]".into(),
        ));
    }
    let mut out = [0.0f32; 2];
    for (i, item) in arr.iter().enumerate() {
        let v = item.as_f64().ok_or_else(|| {
            AiError::InvalidArguments("'move_input' entries must be finite numbers".into())
        })? as f32;
        if !v.is_finite() || !(-1.0..=1.0).contains(&v) {
            return Err(AiError::InvalidArguments(format!(
                "'move_input[{i}]' must be finite in -1.0..=1.0"
            )));
        }
        out[i] = v;
    }
    Ok(Some(out))
}

fn parse_waypoints(args: &Value) -> Result<Vec<Vec3>, AiError> {
    let arr = args
        .get("waypoints")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            AiError::InvalidArguments(
                "missing required 'waypoints' array of [x, y, z] coordinates".into(),
            )
        })?;
    if arr.is_empty() || arr.len() > MAX_WALKTHROUGH_WAYPOINTS {
        return Err(AiError::InvalidArguments(format!(
            "'waypoints' must contain between 1 and {MAX_WALKTHROUGH_WAYPOINTS} coordinates"
        )));
    }
    let mut waypoints = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let coords = item.as_array().ok_or_else(|| {
            AiError::InvalidArguments(format!("'waypoints[{i}]' must be an array of 3 numbers"))
        })?;
        if coords.len() != 3 {
            return Err(AiError::InvalidArguments(format!(
                "'waypoints[{i}]' must have exactly 3 coordinates [x, y, z]"
            )));
        }
        let mut xyz = [0.0f32; 3];
        for (axis, c) in coords.iter().enumerate() {
            let v = c.as_f64().ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "'waypoints[{i}][{axis}]' must be a finite number"
                ))
            })? as f32;
            if !v.is_finite() {
                return Err(AiError::InvalidArguments(format!(
                    "'waypoints[{i}][{axis}]' must be finite"
                )));
            }
            xyz[axis] = v;
        }
        waypoints.push(Vec3::from_array(xyz));
    }
    Ok(waypoints)
}

fn execute_get_state(
    scene: &SceneState,
    session: &mut WalkthroughSessionState,
) -> Result<Value, AiError> {
    let _ = session.ensure_character(scene);
    session.refresh_telemetry(scene);
    let mut out = session.telemetry_json(scene).unwrap_or_else(|| json!({}));
    if let Some(obj) = out.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
    }
    sanitize_f32_json_value(&mut out);
    Ok(out)
}

fn execute_teleport(
    args: &Value,
    scene: &SceneState,
    session: &mut WalkthroughSessionState,
) -> Result<Value, AiError> {
    let pos = parse_opt_vec3(args, "position")?
        .ok_or_else(|| AiError::InvalidArguments("missing required 'position' [x, y, z]".into()))?;
    let snap_to_ground = parse_opt_bool_default(args, "snap_to_ground", true)?;
    let yaw_deg_opt = parse_opt_f32_opt(args, "yaw_deg")?;
    let pitch_deg_opt = parse_bounded_f32_opt(
        args,
        "pitch_deg",
        WALKTHROUGH_MIN_PITCH_DEG,
        WALKTHROUGH_MAX_PITCH_DEG,
    )?;
    let radius_opt = parse_bounded_f32_opt(args, "capsule_radius_m", 0.10, 1.50)?;
    let height_opt = parse_bounded_f32_opt(args, "capsule_height_m", 0.25, 5.0)?;
    let step_up_opt = parse_bounded_f32_opt(args, "step_up_height_m", 0.0, 1.0)?;

    let prev_cfg = session
        .character
        .map(|c| {
            let mut base = c.config;
            if session.crouching {
                base.height = session.standing_height_m;
                base.eye_height_ratio = session.standing_eye_height_ratio;
            }
            base
        })
        .unwrap_or_default();

    let mut cfg = prev_cfg;
    if let Some(r) = radius_opt {
        cfg.radius = r;
    }
    if let Some(h) = height_opt {
        cfg.height = h;
    }
    if let Some(s) = step_up_opt {
        cfg.step_up_height = s;
    }
    if (radius_opt.is_some() || height_opt.is_some()) && cfg.height + 1e-4 < cfg.radius * 2.0 + 0.05
    {
        return Err(AiError::InvalidArguments(format!(
            "'capsule_height_m' ({}) must be at least 2 * capsule_radius_m + 0.05 ({:.3})",
            cfg.height,
            cfg.radius * 2.0 + 0.05
        )));
    }
    let cfg = cfg.sanitized();

    let yaw_rad = match yaw_deg_opt {
        Some(deg) => deg.to_radians(),
        None => session.character.map_or(0.0, |c| c.yaw),
    };
    if let Some(pitch_deg) = pitch_deg_opt {
        session.pitch_deg = pitch_deg;
    }
    session.bvh.sync(scene);

    let mut next_state = if snap_to_ground {
        let spawned =
            spawn_walkthrough_character(scene, &session.bvh, [pos.x, pos.z], pos.y, yaw_rad, cfg);
        // Guard against snapping upward onto an overhead ceiling/roof slab when teleporting
        // beneath a low ceiling (< 2.5m above requested position.y).
        if spawned.feet_position.y > pos.y + cfg.step_up_height + 0.05 {
            let mut local = WalkthroughCharacterState::new(
                Vec3::new(pos.x, pos.y + cfg.step_up_height.min(0.25), pos.z),
                yaw_rad,
                cfg,
            );
            let idle = WalkthroughInput {
                yaw: yaw_rad,
                ..Default::default()
            };
            for _ in 0..12 {
                step_walkthrough_character(&mut local, scene, &session.bvh, idle, 1.0 / 60.0);
                if local.grounded {
                    break;
                }
            }
            if local.feet_position.y < pos.y - 2.0 && !local.grounded {
                local = WalkthroughCharacterState::new(pos, yaw_rad, cfg);
            }
            local.velocity = Vec3::ZERO;
            local.headroom_clearance_m = probe_headroom_clearance(
                &local,
                scene,
                &session.bvh,
                DEFAULT_HEADROOM_PROBE_DISTANCE_M,
            );
            local
        } else {
            spawned
        }
    } else {
        let mut exact = WalkthroughCharacterState::new(pos, yaw_rad, cfg);
        exact.headroom_clearance_m = probe_headroom_clearance(
            &exact,
            scene,
            &session.bvh,
            DEFAULT_HEADROOM_PROBE_DISTANCE_M,
        );
        exact
    };

    next_state.blocked_by_wall = false;
    next_state.blocked_by_node_id = None;

    session.standing_height_m = next_state.config.height;
    session.standing_eye_height_ratio = next_state.config.eye_height_ratio;
    session.crouching = false;
    session.character = Some(next_state);

    let mut out = session.telemetry_json(scene).unwrap_or_else(|| json!({}));
    if let Some(obj) = out.as_object_mut() {
        obj.insert("ok".to_string(), json!(true));
        obj.insert("snapped_to_ground".to_string(), json!(snap_to_ground));
    }
    sanitize_f32_json_value(&mut out);
    Ok(out)
}

fn copy_optional_render_arg(src: &Value, dst: &mut Map<String, Value>, key: &str) {
    if let Some(val) = src.get(key).filter(|v| !v.is_null()) {
        dst.insert(key.to_string(), val.clone());
    }
}

fn build_move_screenshot_args(
    args: &Value,
    target: [f32; 3],
    yaw_deg: f32,
    pitch_deg: f32,
    dist: f32,
    preview: bool,
) -> Value {
    let mut shot_map = Map::new();
    shot_map.insert("target".to_string(), json!(target));
    shot_map.insert("yaw_deg".to_string(), json!(yaw_deg));
    shot_map.insert("pitch_deg".to_string(), json!(pitch_deg));
    shot_map.insert("distance".to_string(), json!(dist));
    shot_map.insert("chunked".to_string(), json!(false));
    shot_map.insert("preview".to_string(), json!(preview));
    for key in [
        "width",
        "height",
        "fov_deg",
        "format",
        "quality",
        "render_scale",
        "draft_mode",
    ] {
        copy_optional_render_arg(args, &mut shot_map, key);
    }
    Value::Object(shot_map)
}

fn build_path_contact_sheet_args(
    args: &Value,
    views: Vec<Value>,
    preview: bool,
    draw_labels: bool,
) -> Value {
    let mut grid_map = Map::new();
    grid_map.insert("views".to_string(), Value::Array(views));
    grid_map.insert("chunked".to_string(), json!(false));
    grid_map.insert("preview".to_string(), json!(preview));
    grid_map.insert("draw_labels".to_string(), json!(draw_labels));
    for key in [
        "cell_width",
        "cell_height",
        "fov_deg",
        "format",
        "quality",
        "render_scale",
        "draft_mode",
    ] {
        copy_optional_render_arg(args, &mut grid_map, key);
    }
    Value::Object(grid_map)
}

fn extract_image_blocks(content_val: &Value) -> Vec<Value> {
    content_val
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|item| item.get("type").and_then(Value::as_str) == Some("image"))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn execute_move(
    args: &Value,
    scene: &SceneState,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    session: &mut WalkthroughSessionState,
    viewport_render: Option<&mut ViewportRenderFn<'_>>,
) -> Result<Value, AiError> {
    let forward_m =
        parse_bounded_f32_opt(args, "forward_m", -MAX_MOVE_DISTANCE_M, MAX_MOVE_DISTANCE_M)?;
    let strafe_m =
        parse_bounded_f32_opt(args, "strafe_m", -MAX_MOVE_DISTANCE_M, MAX_MOVE_DISTANCE_M)?;
    let move_input = parse_opt_move_input(args)?;
    let duration_opt = parse_bounded_f32_opt(args, "duration_secs", 0.0, MAX_MOVE_DURATION_SECS)?;
    let sprint = parse_opt_bool_default(args, "sprint", false)?;
    let turn_yaw_deg = parse_bounded_f32_opt(args, "turn_yaw_deg", -3600.0, 3600.0)?;
    let pitch_deg = parse_bounded_f32_opt(
        args,
        "pitch_deg",
        WALKTHROUGH_MIN_PITCH_DEG,
        WALKTHROUGH_MAX_PITCH_DEG,
    )?;
    let jump = parse_opt_bool_default(args, "jump", false)?;
    let crouch_opt = parse_opt_bool_opt(args, "crouch")?;
    let include_screenshot = parse_opt_bool_default(args, "include_screenshot", false)?;
    let preview = parse_opt_bool_default(args, "preview", true)?;

    let has_distance_move = forward_m.is_some() || strafe_m.is_some();
    if has_distance_move && move_input.is_some() {
        return Err(AiError::InvalidArguments(
            "specify either 'forward_m'/'strafe_m' or 'move_input', not both".into(),
        ));
    }
    if has_distance_move && duration_opt.is_some() {
        return Err(AiError::InvalidArguments(
            "'duration_secs' cannot be combined with 'forward_m'/'strafe_m' (duration is derived deterministically from distance / speed)".into(),
        ));
    }

    // Fail-fast screenshot validation & renderer check before mutating walkthrough session state.
    if include_screenshot {
        let probe_args = build_move_screenshot_args(
            args,
            [0.0, 0.0, -1.0],
            0.0,
            0.0,
            WALKTHROUGH_EYE_CAMERA_DISTANCE_M,
            preview,
        );
        crate::headless::validate_screenshot_args_headless(scene, &probe_args)?;
        if viewport_render.is_none() {
            return Err(AiError::RendererUnavailable(
                "walkthrough_move(include_screenshot=true) requires the MCP server offscreen GPU renderer".into(),
            ));
        }
    }

    let _ = session.ensure_character(scene);
    let mut crouch_blocked_by_ceiling = false;
    if let Some(want_crouch) = crouch_opt {
        if !session.set_crouch(scene, want_crouch) && !want_crouch {
            crouch_blocked_by_ceiling = true;
        }
    }
    if let Some(p) = pitch_deg {
        session.pitch_deg = p;
    }

    session.bvh.sync(scene);
    let _ = session.ensure_character(scene);
    let (
        report,
        eye_position,
        yaw_deg_out,
        velocity_out,
        is_grounded,
        standing_on_node_id,
        ground_slope_deg,
        capsule_radius_m,
        capsule_height_m,
        step_up_height_m,
    ) = {
        let Some(ch) = session.character.as_mut() else {
            return Err(AiError::InvalidArguments(
                "walkthrough character state unavailable".into(),
            ));
        };
        if let Some(dyaw) = turn_yaw_deg {
            ch.yaw += dyaw.to_radians();
        }
        let speed = ch.config.walk_speed
            * if sprint {
                ch.config.sprint_multiplier
            } else {
                1.0
            };
        let (move_forward, move_right, sim_duration) = if has_distance_move {
            let f = forward_m.unwrap_or(0.0);
            let s = strafe_m.unwrap_or(0.0);
            let dist = (f * f + s * s).sqrt();
            if dist > 1e-6 {
                (
                    f / dist,
                    s / dist,
                    (dist / speed.max(0.2)).min(MAX_MOVE_DURATION_SECS),
                )
            } else if jump {
                (0.0, 0.0, DEFAULT_JUMP_DURATION_SECS)
            } else {
                (0.0, 0.0, 0.0)
            }
        } else if let Some([f, s]) = move_input {
            let dur = duration_opt.unwrap_or(DEFAULT_MOVE_INPUT_DURATION_SECS);
            (f, s, dur)
        } else if let Some(dur) = duration_opt {
            (0.0, 0.0, dur)
        } else if jump {
            (0.0, 0.0, DEFAULT_JUMP_DURATION_SECS)
        } else {
            (0.0, 0.0, 0.0)
        };

        let input = WalkthroughInput {
            move_forward,
            move_right,
            sprint,
            jump_pressed: jump,
            yaw: ch.yaw,
        };
        let report = simulate_walkthrough_move(ch, scene, &session.bvh, input, sim_duration);
        (
            report,
            ch.eye_position().to_array(),
            ch.yaw.to_degrees(),
            ch.velocity.to_array(),
            ch.grounded,
            ch.standing_on_node_id,
            ch.ground_slope_deg(),
            ch.config.radius,
            ch.config.height,
            ch.config.step_up_height,
        )
    };

    let standing_on_node_name =
        standing_on_node_id.and_then(|id| scene.nodes.get(&id).map(|n| n.name.clone()));
    let blocked_by_node_name = report
        .blocked_by_node_id
        .and_then(|id| scene.nodes.get(&id).map(|n| n.name.clone()));

    let mut out = json!({
        "ok": true,
        "start_position": report.start_position.to_array(),
        "end_position": report.end_position.to_array(),
        "position": report.end_position.to_array(),
        "eye_position": eye_position,
        "yaw_deg": yaw_deg_out,
        "pitch_deg": session.pitch_deg,
        "velocity": velocity_out,
        "distance_traveled_m": report.distance_traveled_m,
        "simulated_duration_secs": report.simulated_duration_secs,
        "was_blocked": report.was_blocked,
        "blocked_by_node_id": report.blocked_by_node_id.map(|id| id.0),
        "blocked_by_node_name": blocked_by_node_name,
        "max_step_climbed_m": report.max_step_climbed_m,
        "fell_into_void": report.fell_into_void,
        "is_grounded": is_grounded,
        "standing_on_node_id": standing_on_node_id.map(|id| id.0),
        "standing_on_node_name": standing_on_node_name,
        "ground_slope_deg": ground_slope_deg,
        "headroom_clearance_m": report.headroom_clearance_m,
        "capsule_radius_m": capsule_radius_m,
        "capsule_height_m": capsule_height_m,
        "step_up_height_m": step_up_height_m,
        "crouching": session.crouching,
        "crouch_blocked_by_ceiling": crouch_blocked_by_ceiling,
        "view_renderer_active": scene.view_renderer.active,
        "active_helper": scene.view_renderer.active_helper,
    });

    if include_screenshot {
        let Some((target, yaw_deg, pitch_deg_clamped, dist)) = session.eye_camera_pose() else {
            return Err(AiError::InvalidArguments(
                "walkthrough character state unavailable for screenshot".into(),
            ));
        };
        let shot_args =
            build_move_screenshot_args(args, target, yaw_deg, pitch_deg_clamped, dist, preview);
        crate::headless::validate_screenshot_args_headless(scene, &shot_args)?;
        let hook = viewport_render.ok_or_else(|| {
            AiError::RendererUnavailable(
                "walkthrough_move(include_screenshot=true) requires the MCP server offscreen GPU renderer".into(),
            )
        })?;
        let rendered_content = hook(
            "viewport_screenshot",
            &shot_args,
            scene,
            allowed_export_dir,
            active_workspace,
        )?;
        let images = extract_image_blocks(&rendered_content);
        out["screenshot_captured"] = json!(!images.is_empty());
        if !images.is_empty() {
            out[MCP_EXTRA_CONTENT_KEY] = Value::Array(images);
        }
    }

    sanitize_f32_json_value(&mut out);
    Ok(out)
}

fn select_contact_sheet_indices(segments: &[WalkthroughPathSegmentReport]) -> Vec<usize> {
    let n = segments.len();
    if n <= 4 {
        return (0..n).collect();
    }
    let mut idxs = vec![0, n / 3, (2 * n) / 3, n - 1];
    idxs.sort_unstable();
    idxs.dedup();
    if let Some(first_fail) = segments.iter().position(|s| !s.passed) {
        if !idxs.contains(&first_fail) {
            if idxs.len() >= 4 {
                idxs[2] = first_fail;
            } else {
                idxs.push(first_fail);
            }
            idxs.sort_unstable();
            idxs.dedup();
        }
    }
    idxs.truncate(4);
    idxs
}

fn execute_follow_path(
    args: &Value,
    scene: &SceneState,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    session: &mut WalkthroughSessionState,
    viewport_render: Option<&mut ViewportRenderFn<'_>>,
) -> Result<Value, AiError> {
    let waypoints = parse_waypoints(args)?;
    let include_contact_sheet = parse_opt_bool_default(args, "include_contact_sheet", false)?;
    let preview = parse_opt_bool_default(args, "preview", true)?;
    let draw_labels = parse_opt_bool_default(args, "draw_labels", true)?;

    // Fail-fast contact-sheet validation & renderer check before simulating path.
    if include_contact_sheet {
        let probe_views = vec![json!({
            "label": "wp1 OK",
            "target": [0.0, 0.0, -1.0],
            "yaw_deg": 0.0,
            "pitch_deg": 0.0,
            "distance": WALKTHROUGH_EYE_CAMERA_DISTANCE_M,
        })];
        let probe_args = build_path_contact_sheet_args(args, probe_views, preview, draw_labels);
        crate::headless::validate_screenshot_grid_args_headless(scene, &probe_args)?;
        if viewport_render.is_none() {
            return Err(AiError::RendererUnavailable(
                "walkthrough_follow_path(include_contact_sheet=true) requires the MCP server offscreen GPU renderer".into(),
            ));
        }
    }

    session.bvh.sync(scene);
    let _ = session.ensure_character(scene);
    let (
        report,
        eye_position,
        eye_h,
        fallback_yaw,
        capsule_radius_m,
        capsule_height_m,
        step_up_height_m,
        is_grounded,
        standing_on_node_id,
        headroom_clearance_m,
    ) = {
        let Some(ch) = session.character.as_mut() else {
            return Err(AiError::InvalidArguments(
                "walkthrough character state unavailable".into(),
            ));
        };
        let report = run_walkthrough_path(ch, scene, &session.bvh, &waypoints);
        (
            report,
            ch.eye_position().to_array(),
            ch.config.eye_height_m(),
            ch.yaw,
            ch.config.radius,
            ch.config.height,
            ch.config.step_up_height,
            ch.grounded,
            ch.standing_on_node_id,
            ch.headroom_clearance_m,
        )
    };

    let failed_count = report.segments.iter().filter(|s| !s.passed).count();
    let segments_json: Vec<Value> = report
        .segments
        .iter()
        .map(|s| {
            json!({
                "segment_index": s.segment_index,
                "start": s.start.to_array(),
                "target": s.target.to_array(),
                "reached": s.reached.to_array(),
                "passed": s.passed,
                "stuck_position": s.stuck_position.map(|p| p.to_array()),
                "blocking_node_id": s.blocking_node_id.map(|id| id.0),
                "blocking_node_name": s.blocking_node_name,
                "riser_exceeds_step_limit": s.riser_exceeds_step_limit,
                "headroom_clearance_m": s.headroom_clearance_m,
                "headroom_below_capsule": s.headroom_below_capsule,
                "max_step_climbed_m": s.max_step_climbed_m,
                "fell_into_void": s.fell_into_void,
                "failure_reason": s.failure_reason,
            })
        })
        .collect();

    let standing_on_node_name =
        standing_on_node_id.and_then(|id| scene.nodes.get(&id).map(|n| n.name.clone()));

    let mut out = json!({
        "ok": true,
        "passed": report.passed,
        "segment_count": report.segments.len(),
        "failed_segment_count": failed_count,
        "final_position": report.final_position.to_array(),
        "position": report.final_position.to_array(),
        "eye_position": eye_position,
        "yaw_deg": fallback_yaw.to_degrees(),
        "pitch_deg": session.pitch_deg,
        "capsule_radius_m": capsule_radius_m,
        "capsule_height_m": capsule_height_m,
        "step_up_height_m": step_up_height_m,
        "is_grounded": is_grounded,
        "standing_on_node_id": standing_on_node_id.map(|id| id.0),
        "standing_on_node_name": standing_on_node_name,
        "headroom_clearance_m": headroom_clearance_m,
        "crouching": session.crouching,
        "view_renderer_active": scene.view_renderer.active,
        "active_helper": scene.view_renderer.active_helper,
        "segments": segments_json,
    });

    if include_contact_sheet {
        let sampled_indices = select_contact_sheet_indices(&report.segments);
        let pitch_deg = session.pitch_deg;

        let mut views = Vec::with_capacity(sampled_indices.len());
        for idx in sampled_indices {
            let seg = &report.segments[idx];
            let dx = seg.target.x - seg.start.x;
            let dz = seg.target.z - seg.start.z;
            let seg_yaw = if (dx * dx + dz * dz).sqrt() > 1e-4 {
                (-dx).atan2(-dz)
            } else {
                fallback_yaw
            };
            let eye_pos = seg.reached + Vec3::Y * eye_h;
            let (target, yaw_deg, pitch_clamped, dist) =
                eye_camera_pose_for(eye_pos, seg_yaw, pitch_deg);
            let status = if seg.passed { "OK" } else { "FAIL" };
            views.push(json!({
                "label": format!("wp{} {}", seg.segment_index + 1, status),
                "target": target,
                "yaw_deg": yaw_deg,
                "pitch_deg": pitch_clamped,
                "distance": dist,
            }));
        }

        let grid_args = build_path_contact_sheet_args(args, views, preview, draw_labels);
        crate::headless::validate_screenshot_grid_args_headless(scene, &grid_args)?;
        let hook = viewport_render.ok_or_else(|| {
            AiError::RendererUnavailable(
                "walkthrough_follow_path(include_contact_sheet=true) requires the MCP server offscreen GPU renderer".into(),
            )
        })?;
        let rendered_content = hook(
            "viewport_screenshot_grid",
            &grid_args,
            scene,
            allowed_export_dir,
            active_workspace,
        )?;
        let images = extract_image_blocks(&rendered_content);
        out["contact_sheet_captured"] = json!(!images.is_empty());
        if !images.is_empty() {
            out[MCP_EXTRA_CONTENT_KEY] = Value::Array(images);
        }
    }

    sanitize_f32_json_value(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use serde_json::{json, Value};
    use tessel_core::{EnvironmentSettings, HistoryStack, NodeId, SceneState};

    use crate::chunk_store::ScreenshotChunkStore;
    use crate::error::AiError;
    use crate::headless::OffscreenRenderer;
    use crate::mcp::McpServer;
    use crate::translator::execute_tool_call;

    fn add_box(
        scene: &mut SceneState,
        history: &mut HistoryStack,
        name: &str,
        size: [f32; 3],
        position: [f32; 3],
    ) -> NodeId {
        let dir = std::env::temp_dir().join("tessel_wt2_box_helper");
        let created = execute_tool_call(
            "mesh_create_primitive",
            &json!({
                "name": name,
                "kind": "cube",
                "size": size,
                "position": position,
                "anchor": "bottom"
            }),
            scene,
            history,
            &dir,
        )
        .expect("create box primitive");
        NodeId(created["node_id"].as_u64().expect("created box node_id"))
    }

    fn call_tool_json(
        server: &mut McpServer,
        id: u64,
        name: &str,
        arguments: Value,
    ) -> (Value, Value) {
        let resp = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }))
            .expect("MCP response");
        let result = resp["result"].clone();
        let text = result["content"][0]["text"]
            .as_str()
            .expect("text content block");
        let parsed: Value = serde_json::from_str(text).expect("valid JSON payload");
        (result, parsed)
    }

    struct RecordingRenderer {
        calls: Arc<Mutex<Vec<(String, Value)>>>,
    }

    impl OffscreenRenderer for RecordingRenderer {
        fn render_screenshot_content(
            &mut self,
            _scene: &SceneState,
            args: &Value,
            _chunk_store: Option<&mut ScreenshotChunkStore>,
            _owner_workspace_id: Option<&str>,
        ) -> Result<Value, AiError> {
            self.calls
                .lock()
                .unwrap()
                .push(("viewport_screenshot".to_string(), args.clone()));
            Ok(json!([
                { "type": "text", "text": "viewport 320x240 sRGB PNG" },
                { "type": "image", "data": "AAAA", "mimeType": "image/png" }
            ]))
        }

        fn render_screenshot_grid_content(
            &mut self,
            _scene: &SceneState,
            args: &Value,
            _chunk_store: Option<&mut ScreenshotChunkStore>,
            _owner_workspace_id: Option<&str>,
        ) -> Result<Value, AiError> {
            self.calls
                .lock()
                .unwrap()
                .push(("viewport_screenshot_grid".to_string(), args.clone()));
            Ok(json!([
                { "type": "text", "text": "contact sheet 640x480 sRGB PNG" },
                { "type": "image", "data": "BBBB", "mimeType": "image/png" }
            ]))
        }

        fn render_bookmarks_content(
            &mut self,
            _scene: &SceneState,
            _allowed_export_dir: &Path,
            _args: &Value,
            _active_workspace: Option<&tessel_io::WorkspaceEntry>,
        ) -> Result<Value, AiError> {
            Err(AiError::RendererUnavailable("unused".into()))
        }

        fn render_turntable_gif(
            &mut self,
            _scene: &SceneState,
            _allowed_export_dir: &Path,
            _args: &Value,
            _active_workspace: Option<&tessel_io::WorkspaceEntry>,
        ) -> Result<Value, AiError> {
            Err(AiError::RendererUnavailable("unused".into()))
        }

        fn render_queue_content(
            &mut self,
            _scene: &SceneState,
            _allowed_export_dir: &Path,
            _args: &Value,
            _active_workspace: Option<&tessel_io::WorkspaceEntry>,
        ) -> Result<Value, AiError> {
            Err(AiError::RendererUnavailable("unused".into()))
        }
    }

    #[test]
    fn wt2_allowed_in_view_renderer_and_preserves_scene_revision_and_history() {
        let export_dir = std::env::temp_dir().join("tessel_wt2_readonly_test");
        let mut server = McpServer::new(export_dir);

        let floor_id = add_box(
            &mut server.scene,
            &mut server.history,
            "MainFloor",
            [20.0, 0.2, 20.0],
            [0.0, -0.2, 0.0],
        );

        // Enable strict read-only View Renderer mode.
        let (vr_res, vr_json) = call_tool_json(
            &mut server,
            1,
            "viewport",
            json!({
                "action": "set_view_renderer",
                "active": true,
                "helper": "spawn_character_helper"
            }),
        );
        assert_eq!(vr_res["isError"], false);
        assert_eq!(vr_json["active"], true);
        assert_eq!(vr_json["read_only"], true);

        let rev_before = server.scene.revision;
        let undo_before = server.history.undo_len();

        // Mutating tools remain strictly blocked by ViewRendererReadOnly.
        let (mut_res, mut_err) = call_tool_json(
            &mut server,
            2,
            "mesh_create",
            json!({ "action": "primitive", "kind": "cube", "size": 1.0 }),
        );
        assert_eq!(mut_res["isError"], true);
        assert_eq!(mut_err["code"], "VIEW_RENDERER_READ_ONLY");

        // All 4 walkthrough actions succeed while view_renderer.active == true.
        let (r1, state0) = call_tool_json(
            &mut server,
            3,
            "viewport",
            json!({ "action": "get_walkthrough_state" }),
        );
        assert_eq!(r1["isError"], false);
        assert_eq!(state0["ok"], true);
        assert_eq!(state0["is_grounded"], true);
        assert_eq!(state0["standing_on_node_id"], floor_id.0);
        assert_eq!(state0["view_renderer_active"], true);

        let (r2, tp) = call_tool_json(
            &mut server,
            4,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [1.0, 0.0, 2.0],
                "yaw_deg": 0.0,
                "pitch_deg": -5.0,
                "snap_to_ground": true,
                "capsule_radius_m": 0.30,
                "capsule_height_m": 1.75,
                "step_up_height_m": 0.35
            }),
        );
        assert_eq!(r2["isError"], false);
        assert_eq!(tp["ok"], true);
        assert_eq!(tp["pitch_deg"], -5.0);
        assert_eq!(tp["standing_on_node_id"], floor_id.0);

        let (r3, mv) = call_tool_json(
            &mut server,
            5,
            "viewport",
            json!({
                "action": "walkthrough_move",
                "forward_m": 2.0,
                "turn_yaw_deg": 0.0
            }),
        );
        assert_eq!(r3["isError"], false);
        assert_eq!(mv["ok"], true);
        assert_eq!(mv["was_blocked"], false);
        assert!(mv["distance_traveled_m"].as_f64().unwrap() > 1.8);

        let (r4, path) = call_tool_json(
            &mut server,
            6,
            "viewport",
            json!({
                "action": "walkthrough_follow_path",
                "waypoints": [[1.0, 0.0, -2.0], [3.0, 0.0, -2.0]]
            }),
        );
        assert_eq!(r4["isError"], false);
        assert_eq!(path["passed"], true);
        assert_eq!(path["segment_count"], 2);
        assert_eq!(path["failed_segment_count"], 0);

        // Strictly read-only against scene state and history.
        assert_eq!(server.scene.revision, rev_before);
        assert_eq!(server.history.undo_len(), undo_before);
    }

    #[test]
    fn wt2_detects_blocking_wall_tall_riser_and_low_ceiling_with_crouch() {
        let export_dir = std::env::temp_dir().join("tessel_wt2_diagnostics_test");
        let mut server = McpServer::new(export_dir);

        // Ground floor spanning X in [-15, 15], Z in [-15, 15], top at y = 0.0.
        let floor_id = add_box(
            &mut server.scene,
            &mut server.history,
            "FloorSlab",
            [30.0, 0.2, 30.0],
            [0.0, -0.2, 0.0],
        );

        // 1) Solid blocking wall at X = 0, Z = -2.0 (thickness 0.4m, height 3.0m).
        let wall_id = add_box(
            &mut server.scene,
            &mut server.history,
            "WallBlocker",
            [4.0, 3.0, 0.4],
            [0.0, 0.0, -2.0],
        );

        // 2) Stair lane at X = 6.0: valid 0.25m step at Z = -2.0, tall 0.70m riser (> 0.35m) at Z = -4.5.
        let _good_step = add_box(
            &mut server.scene,
            &mut server.history,
            "GoodStep",
            [3.0, 0.25, 2.0],
            [6.0, 0.0, -2.0],
        );
        let tall_riser_id = add_box(
            &mut server.scene,
            &mut server.history,
            "TallRiser",
            [3.0, 0.95, 2.0],
            [6.0, 0.0, -4.5],
        );

        // 3) Low-ceiling doorway lane at X = -6.0: lintel bottom at y = 1.35m (< 1.75m standing, > 1.085m crouch).
        let ceiling_id = add_box(
            &mut server.scene,
            &mut server.history,
            "LowCeiling",
            [3.0, 0.4, 2.0],
            [-6.0, 1.35, -3.0],
        );

        // Lock View Renderer mode before running all walkthrough checks.
        let _ = call_tool_json(
            &mut server,
            1,
            "viewport_set_view_renderer",
            json!({ "active": true, "helper": "spawn_character_helper" }),
        );
        let rev_locked = server.scene.revision;

        // --- Case 1: Blocking wall detection ---
        let _ = call_tool_json(
            &mut server,
            10,
            "viewport_walkthrough_teleport",
            json!({ "position": [0.0, 0.0, 1.0], "yaw_deg": 0.0 }),
        );
        let (_, mv_wall) = call_tool_json(
            &mut server,
            11,
            "viewport_walkthrough_move",
            json!({ "forward_m": 5.0 }),
        );
        assert_eq!(mv_wall["was_blocked"], true);
        assert_eq!(mv_wall["blocked_by_node_id"], wall_id.0);
        assert_eq!(mv_wall["blocked_by_node_name"], "WallBlocker");
        assert_eq!(mv_wall["standing_on_node_id"], floor_id.0);

        let (_, state_after_wall) =
            call_tool_json(&mut server, 12, "viewport_get_walkthrough_state", json!({}));
        assert_eq!(state_after_wall["blocked_by_node_id"], wall_id.0);
        assert_eq!(state_after_wall["blocked_by_node_name"], "WallBlocker");

        // --- Case 2: Riser > step_up_height_m detection ---
        let _ = call_tool_json(
            &mut server,
            20,
            "viewport_walkthrough_teleport",
            json!({ "position": [6.0, 0.0, 0.5], "yaw_deg": 0.0 }),
        );
        let (_, path_stairs) = call_tool_json(
            &mut server,
            21,
            "viewport_walkthrough_follow_path",
            json!({ "waypoints": [[6.0, 0.25, -2.0], [6.0, 0.95, -4.5]] }),
        );
        assert_eq!(path_stairs["passed"], false);
        let segs = path_stairs["segments"].as_array().unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0]["passed"], true);
        assert!(segs[0]["max_step_climbed_m"].as_f64().unwrap() >= 0.20);
        assert_eq!(segs[1]["passed"], false);
        assert_eq!(segs[1]["riser_exceeds_step_limit"], true);
        assert_eq!(segs[1]["failure_reason"], "riser_exceeds_step_limit");
        assert_eq!(segs[1]["blocking_node_id"], tall_riser_id.0);
        assert_eq!(segs[1]["blocking_node_name"], "TallRiser");
        assert!(segs[1]["stuck_position"].is_array());

        // --- Case 3: Low ceiling detection & crouch pass-through ---
        let _ = call_tool_json(
            &mut server,
            30,
            "viewport_walkthrough_teleport",
            json!({ "position": [-6.0, 0.0, 0.5], "yaw_deg": 0.0 }),
        );
        let (_, path_low) = call_tool_json(
            &mut server,
            31,
            "viewport_walkthrough_follow_path",
            json!({ "waypoints": [[-6.0, 0.0, -5.5]] }),
        );
        assert_eq!(path_low["passed"], false);
        let low_seg = &path_low["segments"][0];
        assert_eq!(low_seg["headroom_below_capsule"], true);
        assert!(low_seg["headroom_clearance_m"].as_f64().unwrap() < 1.75);
        assert_eq!(low_seg["failure_reason"], "headroom_below_capsule");
        assert_eq!(low_seg["blocking_node_id"], ceiling_id.0);
        assert_eq!(low_seg["blocking_node_name"], "LowCeiling");

        // Now crouch and walk underneath the low ceiling cleanly.
        let _ = call_tool_json(
            &mut server,
            32,
            "viewport_walkthrough_teleport",
            json!({ "position": [-6.0, 0.0, 0.5], "yaw_deg": 0.0 }),
        );
        let (_, mv_under) = call_tool_json(
            &mut server,
            33,
            "viewport_walkthrough_move",
            json!({ "crouch": true, "forward_m": 3.5 }),
        );
        assert_eq!(mv_under["crouching"], true);
        assert_eq!(mv_under["was_blocked"], false);
        assert!(mv_under["capsule_height_m"].as_f64().unwrap() < 1.2);
        assert!(mv_under["headroom_clearance_m"].as_f64().unwrap() < 1.45);

        // Attempting to stand up while under the 1.35m lintel is blocked safely.
        let (_, stand_blocked) = call_tool_json(
            &mut server,
            34,
            "viewport_walkthrough_move",
            json!({ "crouch": false }),
        );
        assert_eq!(stand_blocked["crouching"], true);
        assert_eq!(stand_blocked["crouch_blocked_by_ceiling"], true);

        // Walk past the lintel, then stand up cleanly.
        let (_, mv_clear) = call_tool_json(
            &mut server,
            35,
            "viewport_walkthrough_move",
            json!({ "forward_m": 3.0 }),
        );
        assert_eq!(mv_clear["was_blocked"], false);
        let (_, stand_ok) = call_tool_json(
            &mut server,
            36,
            "viewport_walkthrough_move",
            json!({ "crouch": false }),
        );
        assert_eq!(stand_ok["crouching"], false);
        assert_eq!(stand_ok["crouch_blocked_by_ceiling"], false);
        assert!((stand_ok["capsule_height_m"].as_f64().unwrap() - 1.75).abs() < 1e-3);

        assert_eq!(server.scene.revision, rev_locked);
    }

    #[test]
    fn wt2_screenshots_contact_sheet_scene_summary_and_validation_contracts() {
        let export_dir = std::env::temp_dir().join("tessel_wt2_render_summary_test");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut server =
            McpServer::new(export_dir.clone()).with_renderer(Box::new(RecordingRenderer {
                calls: Arc::clone(&calls),
            }));
        add_box(
            &mut server.scene,
            &mut server.history,
            "Platform",
            [20.0, 0.2, 20.0],
            [0.0, -0.2, 0.0],
        );

        // Before walkthrough initialization, tessel://scene/summary omits 'walkthrough'.
        let sum0_resp = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "resources/read",
                "params": { "uri": "tessel://scene/summary" }
            }))
            .expect("summary read");
        let sum0: Value =
            serde_json::from_str(sum0_resp["result"]["contents"][0]["text"].as_str().unwrap())
                .unwrap();
        assert!(sum0.get("walkthrough").is_none());

        // Teleport + move with include_screenshot=true emits [text, image] blocks.
        let _ = call_tool_json(
            &mut server,
            2,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [0.0, 0.0, 2.0],
                "yaw_deg": 0.0,
                "pitch_deg": -8.0
            }),
        );
        let (mv_res, mv_json) = call_tool_json(
            &mut server,
            3,
            "viewport",
            json!({
                "action": "walkthrough_move",
                "move_input": [1.0, 0.0],
                "duration_secs": 0.5,
                "sprint": true,
                "include_screenshot": true,
                "width": 320,
                "height": 240
            }),
        );
        assert_eq!(mv_res["isError"], false);
        assert_eq!(mv_json["screenshot_captured"], true);
        assert!(mv_json.get("_mcp_extra_content").is_none());
        let content = mv_res["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[1]["type"], "image");
        assert_eq!(content[1]["mimeType"], "image/png");

        // Verify tessel://scene/summary now includes optional walkthrough telemetry.
        let sum1_resp = server
            .handle_message(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "resources/read",
                "params": { "uri": "tessel://scene/summary" }
            }))
            .expect("summary read");
        let sum1: Value =
            serde_json::from_str(sum1_resp["result"]["contents"][0]["text"].as_str().unwrap())
                .unwrap();
        assert!(sum1["walkthrough"]["position"].is_array());
        assert_eq!(sum1["walkthrough"]["pitch_deg"], -8.0);

        // Path with include_contact_sheet=true emits labeled 2x2 grid image block.
        let (path_res, path_json) = call_tool_json(
            &mut server,
            5,
            "viewport",
            json!({
                "action": "walkthrough_follow_path",
                "waypoints": [[0.0, 0.0, -1.0], [2.0, 0.0, -1.0]],
                "include_contact_sheet": true
            }),
        );
        assert_eq!(path_res["isError"], false);
        assert_eq!(path_json["contact_sheet_captured"], true);
        assert_eq!(path_res["content"].as_array().unwrap().len(), 2);
        assert_eq!(path_res["content"][1]["type"], "image");

        let recorded = calls.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].0, "viewport_screenshot");
        assert_eq!(recorded[0].1["pitch_deg"], -8.0);
        assert_eq!(recorded[1].0, "viewport_screenshot_grid");
        assert_eq!(recorded[1].1["draw_labels"], true);
        assert_eq!(recorded[1].1["views"].as_array().unwrap().len(), 2);
        assert_eq!(recorded[1].1["views"][0]["label"], "wp1 OK");
        drop(recorded);

        // Input validation & fail-closed checks.
        let (bad1, _) = call_tool_json(
            &mut server,
            6,
            "viewport",
            json!({
                "action": "walkthrough_move",
                "forward_m": 1.0,
                "move_input": [1.0, 0.0]
            }),
        );
        assert_eq!(bad1["isError"], true);

        let (bad2, _) = call_tool_json(
            &mut server,
            7,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [0.0, 0.0, 0.0],
                "capsule_radius_m": 1.0,
                "capsule_height_m": 0.5
            }),
        );
        assert_eq!(bad2["isError"], true);

        let (bad3, _) = call_tool_json(
            &mut server,
            8,
            "viewport",
            json!({ "action": "walkthrough_follow_path", "waypoints": [] }),
        );
        assert_eq!(bad3["isError"], true);

        // Void drop detection when grid floor is disabled.
        server.scene.environment = EnvironmentSettings {
            show_grid: false,
            ..Default::default()
        };
        let _ = call_tool_json(
            &mut server,
            9,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [0.0, 5.0, 50.0],
                "snap_to_ground": false
            }),
        );
        let (_, void_mv) = call_tool_json(
            &mut server,
            10,
            "viewport",
            json!({ "action": "walkthrough_move", "duration_secs": 1.5 }),
        );
        assert_eq!(void_mv["fell_into_void"], true);
        assert_eq!(void_mv["is_grounded"], false);

        // Direct translator call without renderer fails closed with RendererUnavailable.
        let mut s = SceneState::new();
        let mut h = HistoryStack::new();
        let err = execute_tool_call(
            "viewport_walkthrough_move",
            &json!({ "forward_m": 1.0, "include_screenshot": true }),
            &mut s,
            &mut h,
            &export_dir,
        )
        .unwrap_err();
        assert!(matches!(err, AiError::RendererUnavailable(_)));
    }

    #[test]
    fn wt3_multifloor_stairs_doorway_and_batch_integration() {
        let export_dir = std::env::temp_dir().join("tessel_wt3_multifloor_integration");
        let calls = Arc::new(Mutex::new(Vec::new()));
        let mut server = McpServer::new(export_dir).with_renderer(Box::new(RecordingRenderer {
            calls: Arc::clone(&calls),
        }));
        // Disable virtual grid so all floor grounding and void-drop telemetry rely on real geometry.
        server.scene.environment = EnvironmentSettings {
            show_grid: false,
            ..Default::default()
        };

        // Ground floor (top at y = 0.0, X in [-10, 10], Z in [-10, 10]).
        let floor1_id = add_box(
            &mut server.scene,
            &mut server.history,
            "Floor1",
            [20.0, 0.2, 20.0],
            [0.0, -0.2, 0.0],
        );

        // Standard passable doorway at z = 2.0 (1.4m wide, 2.2m clear height).
        let _entry_left = add_box(
            &mut server.scene,
            &mut server.history,
            "EntryWallLeft",
            [3.0, 3.0, 0.3],
            [-2.2, 0.0, 2.0],
        );
        let _entry_right = add_box(
            &mut server.scene,
            &mut server.history,
            "EntryWallRight",
            [3.0, 3.0, 0.3],
            [2.2, 0.0, 2.0],
        );
        let _entry_lintel = add_box(
            &mut server.scene,
            &mut server.history,
            "EntryLintel",
            [1.4, 0.8, 0.3],
            [0.0, 2.2, 2.0],
        );

        // Narrow doorway at x = -5.0, z = 2.0 (0.40m clear width < 0.60m capsule diameter).
        let narrow_left_id = add_box(
            &mut server.scene,
            &mut server.history,
            "NarrowJambLeft",
            [1.5, 3.0, 0.3],
            [-5.95, 0.0, 2.0],
        );
        let narrow_right_id = add_box(
            &mut server.scene,
            &mut server.history,
            "NarrowJambRight",
            [1.5, 3.0, 0.3],
            [-4.05, 0.0, 2.0],
        );
        let _narrow_lintel = add_box(
            &mut server.scene,
            &mut server.history,
            "NarrowLintel",
            [0.4, 0.8, 0.3],
            [-5.0, 2.2, 2.0],
        );

        // Low-ceiling doorway at x = 5.0, z = 2.0 (1.40m clearance: fails standing, passes crouching).
        let low_lintel_id = add_box(
            &mut server.scene,
            &mut server.history,
            "LowDoorLintel",
            [2.0, 0.6, 1.2],
            [5.0, 1.40, 2.0],
        );

        // 8-step walkable staircase from y = 0.0 up to y = 2.0 (0.25m riser <= 0.35m step_up_height).
        for step in 1..=8 {
            let top_y = (step as f32) * 0.25;
            let z_center = -0.3 - ((step - 1) as f32) * 0.60;
            add_box(
                &mut server.scene,
                &mut server.history,
                &format!("StairStep_{step}"),
                [2.4, top_y, 0.65],
                [0.0, 0.0, z_center],
            );
        }

        // Second floor (top at y = 2.0, X in [-5, 5], Z in [-10.8, -4.8]).
        let floor2_id = add_box(
            &mut server.scene,
            &mut server.history,
            "Floor2",
            [10.0, 0.2, 6.0],
            [0.0, 1.80, -7.8],
        );

        // Second-floor interior doorway at z = -7.0 (1.4m wide, 2.2m clear height above Floor2).
        let _f2_wall_l = add_box(
            &mut server.scene,
            &mut server.history,
            "Floor2WallLeft",
            [2.0, 2.8, 0.3],
            [-1.7, 2.0, -7.0],
        );
        let _f2_wall_r = add_box(
            &mut server.scene,
            &mut server.history,
            "Floor2WallRight",
            [2.0, 2.8, 0.3],
            [1.7, 2.0, -7.0],
        );
        let _f2_lintel = add_box(
            &mut server.scene,
            &mut server.history,
            "Floor2Lintel",
            [1.4, 0.6, 0.3],
            [0.0, 4.2, -7.0],
        );

        // Second-floor over-steep riser (0.60m > 0.35m step_up_height).
        let broken_step_id = add_box(
            &mut server.scene,
            &mut server.history,
            "Floor2BrokenStep",
            [2.0, 0.60, 1.5],
            [3.2, 2.0, -7.5],
        );

        // Lock strict read-only View Renderer mode before walkthrough verification.
        let (vr_res, vr_json) = call_tool_json(
            &mut server,
            1,
            "viewport",
            json!({
                "action": "set_view_renderer",
                "active": true,
                "helper": "spawn_character_helper"
            }),
        );
        assert_eq!(vr_res["isError"], false);
        assert_eq!(vr_json["active"], true);

        let rev_locked = server.scene.revision;
        let undo_locked = server.history.undo_len();

        // 1) Multi-floor end-to-end traversal: Floor1 -> Entry Doorway -> 8-Step Stairs -> Floor2 -> Floor2 Doorway.
        let (_, tp0) = call_tool_json(
            &mut server,
            2,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [0.0, 0.0, 4.0],
                "yaw_deg": 0.0,
                "pitch_deg": -4.0,
                "snap_to_ground": true
            }),
        );
        assert_eq!(tp0["standing_on_node_id"], floor1_id.0);

        let (path_res, path_json) = call_tool_json(
            &mut server,
            3,
            "viewport",
            json!({
                "action": "walkthrough_follow_path",
                "waypoints": [
                    [0.0, 0.0, 0.5],
                    [0.0, 2.0, -5.5],
                    [0.0, 2.0, -8.5]
                ],
                "include_contact_sheet": true
            }),
        );
        assert_eq!(path_res["isError"], false);
        assert_eq!(
            path_json["passed"], true,
            "multi-floor path failed: {path_json}"
        );
        assert_eq!(path_json["segment_count"], 3);
        assert_eq!(path_json["failed_segment_count"], 0);
        assert_eq!(path_json["standing_on_node_id"], floor2_id.0);
        assert_eq!(path_json["standing_on_node_name"], "Floor2");
        assert!(
            path_json["final_position"][1].as_f64().unwrap() >= 1.95,
            "character should have climbed onto Floor2 (y=2.0), got {:?}",
            path_json["final_position"]
        );
        assert!(
            path_json["segments"][1]["max_step_climbed_m"]
                .as_f64()
                .unwrap()
                >= 0.20
        );
        assert_eq!(path_json["contact_sheet_captured"], true);
        assert_eq!(path_res["content"].as_array().unwrap().len(), 2);
        assert_eq!(path_res["content"][1]["type"], "image");

        // 2) Second-floor over-steep riser detection (> step_up_height_m).
        let (_, tp_f2) = call_tool_json(
            &mut server,
            4,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [3.2, 2.0, -5.8],
                "yaw_deg": 0.0
            }),
        );
        assert_eq!(tp_f2["standing_on_node_id"], floor2_id.0);
        let (_, riser_fail) = call_tool_json(
            &mut server,
            5,
            "viewport",
            json!({
                "action": "walkthrough_follow_path",
                "waypoints": [[3.2, 2.6, -7.5]]
            }),
        );
        assert_eq!(riser_fail["passed"], false);
        assert_eq!(riser_fail["segments"][0]["riser_exceeds_step_limit"], true);
        assert_eq!(
            riser_fail["segments"][0]["failure_reason"],
            "riser_exceeds_step_limit"
        );
        assert_eq!(
            riser_fail["segments"][0]["blocking_node_id"],
            broken_step_id.0
        );
        assert_eq!(
            riser_fail["segments"][0]["blocking_node_name"],
            "Floor2BrokenStep"
        );

        // 3) Narrow doorway blocking detection (0.40m gap < 0.60m capsule diameter).
        let _ = call_tool_json(
            &mut server,
            6,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [-5.0, 0.0, 4.0],
                "yaw_deg": 0.0
            }),
        );
        let (_, narrow_fail) = call_tool_json(
            &mut server,
            7,
            "viewport",
            json!({
                "action": "walkthrough_follow_path",
                "waypoints": [[-5.0, 0.0, 0.0]]
            }),
        );
        assert_eq!(narrow_fail["passed"], false);
        assert_eq!(
            narrow_fail["segments"][0]["failure_reason"],
            "blocked_by_collider"
        );
        let blocker_id = narrow_fail["segments"][0]["blocking_node_id"]
            .as_u64()
            .expect("narrow doorway blocker id");
        assert!(
            blocker_id == narrow_left_id.0 || blocker_id == narrow_right_id.0,
            "expected narrow doorway jamb blocker, got {blocker_id}"
        );

        // 4) Low-ceiling doorway: standing blocked with headroom_below_capsule, crouching passes.
        let _ = call_tool_json(
            &mut server,
            8,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [5.0, 0.0, 4.0],
                "yaw_deg": 0.0
            }),
        );
        let (_, low_fail) = call_tool_json(
            &mut server,
            9,
            "viewport",
            json!({
                "action": "walkthrough_follow_path",
                "waypoints": [[5.0, 0.0, 0.0]]
            }),
        );
        assert_eq!(low_fail["passed"], false);
        assert_eq!(low_fail["segments"][0]["headroom_below_capsule"], true);
        assert_eq!(
            low_fail["segments"][0]["failure_reason"],
            "headroom_below_capsule"
        );
        assert_eq!(low_fail["segments"][0]["blocking_node_id"], low_lintel_id.0);

        let _ = call_tool_json(
            &mut server,
            10,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [5.0, 0.0, 4.0],
                "yaw_deg": 0.0
            }),
        );
        let (_, crouch_pass) = call_tool_json(
            &mut server,
            11,
            "viewport",
            json!({
                "action": "walkthrough_move",
                "crouch": true,
                "forward_m": 4.0
            }),
        );
        assert_eq!(crouch_pass["crouching"], true);
        assert_eq!(crouch_pass["was_blocked"], false);
        assert!(crouch_pass["end_position"][2].as_f64().unwrap() < 0.5);

        // 5) Second-floor balcony edge void drop detection.
        let _ = call_tool_json(
            &mut server,
            12,
            "viewport",
            json!({
                "action": "walkthrough_teleport",
                "position": [0.0, 2.0, -9.8],
                "yaw_deg": 0.0
            }),
        );
        let (_, balcony_drop) = call_tool_json(
            &mut server,
            13,
            "viewport",
            json!({
                "action": "walkthrough_move",
                "move_input": [1.0, 0.0],
                "duration_secs": 1.6
            }),
        );
        assert_eq!(balcony_drop["fell_into_void"], true);
        assert_eq!(balcony_drop["is_grounded"], false);

        // 6) Batched walkthrough calls via scene_batch share persistent walkthrough_sessions.
        let (batch_res, batch_json) = call_tool_json(
            &mut server,
            14,
            "scene_batch",
            json!({
                "calls": [
                    {
                        "tool": "viewport",
                        "action": "walkthrough_teleport",
                        "arguments": { "position": [0.0, 2.0, -5.5], "yaw_deg": 0.0 }
                    },
                    {
                        "tool": "viewport",
                        "action": "walkthrough_move",
                        "arguments": { "forward_m": 2.0 }
                    },
                    {
                        "tool": "viewport",
                        "action": "get_walkthrough_state",
                        "arguments": {}
                    }
                ]
            }),
        );
        assert_eq!(batch_res["isError"], false);
        let batch_results = batch_json["results"].as_array().unwrap();
        assert_eq!(batch_results.len(), 3);
        let moved_z = batch_results[1]["end_position"][2].as_f64().unwrap();
        let state_z = batch_results[2]["position"][2].as_f64().unwrap();
        assert!(
            moved_z < -7.0,
            "expected Floor2 forward move, got z={moved_z}"
        );
        assert!((moved_z - state_z).abs() < 1e-4);

        // Strictly read-only throughout the entire multi-floor audit.
        assert_eq!(server.scene.revision, rev_locked);
        assert_eq!(server.history.undo_len(), undo_locked);
    }
}
