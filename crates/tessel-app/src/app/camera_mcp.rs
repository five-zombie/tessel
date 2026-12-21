use tessel_core::SceneState;
use tessel_render::{CameraPreset, OrbitCamera};

use crate::ui;

fn camera_state_json(cam: &OrbitCamera) -> serde_json::Value {
    serde_json::json!({
        "target": cam.target.to_array(),
        "yaw": cam.yaw,
        "pitch": cam.pitch,
        "distance": cam.distance,
        "orthographic": cam.orthographic,
        "fov_deg": cam.fov_y_radians.to_degrees(),
    })
}

fn read_vec3(args: &serde_json::Value, key: &str) -> Result<glam::Vec3, tessel_ai::AiError> {
    use tessel_ai::AiError;
    let arr = args
        .get(key)
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| AiError::InvalidArguments(format!("missing '{key}' [x, y, z]")))?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(format!(
            "'{key}' must have 3 numbers"
        )));
    }
    let mut out = [0.0f32; 3];
    for (i, v) in arr.iter().enumerate() {
        out[i] = v
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[{i}]' must be a number")))?
            as f32;
    }
    let vec = glam::Vec3::from_array(out);
    if !vec.is_finite() {
        return Err(AiError::InvalidArguments(format!("'{key}' must be finite")));
    }
    Ok(vec)
}

fn read_finite(args: &serde_json::Value, key: &str) -> Result<f32, tessel_ai::AiError> {
    use tessel_ai::AiError;
    args.get(key)
        .and_then(serde_json::Value::as_f64)
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
        .ok_or_else(|| AiError::InvalidArguments(format!("missing finite number '{key}'")))
}

pub fn shortest_angle_delta(from: f32, to: f32) -> f32 {
    (to - from + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// Exponentially eases `current` toward `target`. Returns `true` while still moving.
pub fn smooth_step_camera(current: &mut OrbitCamera, target: OrbitCamera, dt: f32) -> bool {
    if !target.target.is_finite()
        || !target.yaw.is_finite()
        || !target.pitch.is_finite()
        || !target.distance.is_finite()
        || !target.fov_y_radians.is_finite()
    {
        return false;
    }
    let alpha = 1.0 - (-12.0 * dt.clamp(0.001, 0.05)).exp();
    let dyaw = shortest_angle_delta(current.yaw, target.yaw);
    let dpitch = target.pitch - current.pitch;
    let ddist = target.distance - current.distance;
    let dtarget = target.target - current.target;
    let dfov = target.fov_y_radians - current.fov_y_radians;
    current.orthographic = target.orthographic;
    let target_eps = 1e-4 * target.target.length().max(1.0);
    let dist_eps = 1e-4 * target.distance.abs().max(1.0);
    if dtarget.length() < target_eps
        && dyaw.abs() < 1e-4
        && dpitch.abs() < 1e-4
        && ddist.abs() < dist_eps
        && dfov.abs() < 1e-4
    {
        *current = target;
        return false;
    }
    let prev = (
        current.target,
        current.yaw,
        current.pitch,
        current.distance,
        current.fov_y_radians,
    );
    current.target = current.target.lerp(target.target, alpha);
    current.yaw += dyaw * alpha;
    current.pitch += dpitch * alpha;
    current.distance += ddist * alpha;
    current.fov_y_radians += dfov * alpha;
    let next = (
        current.target,
        current.yaw,
        current.pitch,
        current.distance,
        current.fov_y_radians,
    );
    if next == prev {
        *current = target;
        return false;
    }
    true
}

/// Exponentially eases display light angles toward target angles. Returns `true` while still moving.
pub fn smooth_step_light(
    cur_az: &mut f32,
    cur_el: &mut f32,
    target_az: f32,
    target_el: f32,
    dt: f32,
) -> bool {
    let alpha = 1.0 - (-12.0 * dt.clamp(0.001, 0.05)).exp();
    let daz = shortest_angle_delta(*cur_az, target_az);
    let del = target_el - *cur_el;
    if daz.abs() < 1e-4 && del.abs() < 1e-4 {
        *cur_az = target_az;
        *cur_el = target_el;
        return false;
    }
    *cur_az = (*cur_az + daz * alpha).rem_euclid(std::f32::consts::TAU);
    *cur_el += del * alpha;
    true
}

pub(super) fn select_camera_target(args: &serde_json::Value) -> Result<bool, tessel_ai::AiError> {
    match args.get("camera") {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::String(s)) if s == "viewport" => Ok(false),
        Some(serde_json::Value::String(s)) if s == "scene" => Ok(true),
        Some(_) => Err(tessel_ai::AiError::InvalidArguments(
            "'camera' must be 'viewport' or 'scene'".into(),
        )),
    }
}

fn resolve_framing_bounds(
    scene: &SceneState,
    args: &serde_json::Value,
) -> Result<Option<(glam::Vec3, glam::Vec3, &'static str)>, tessel_ai::AiError> {
    use tessel_ai::AiError;
    let raw_id = args.get("node_id").filter(|v| !v.is_null());
    let raw_name = args.get("node_name").filter(|v| !v.is_null());
    if let Some(raw_id) = raw_id {
        let id = raw_id
            .as_u64()
            .filter(|&n| n >= 1)
            .map(tessel_core::NodeId)
            .ok_or_else(|| AiError::InvalidArguments("'node_id' must be integer >= 1".into()))?;
        let Some(node) = scene.nodes.get(&id) else {
            return Err(AiError::InvalidArguments(format!(
                "node {} not found",
                id.0
            )));
        };
        if let Some(raw_name) = raw_name {
            let pat = raw_name
                .as_str()
                .ok_or_else(|| AiError::InvalidArguments("'node_name' must be a string".into()))?
                .trim();
            if pat.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'node_name' must not be empty".into(),
                ));
            }
            let matches_name = if pat.contains('*') || pat.contains('?') {
                tessel_ai::translator::glob_match(pat, &node.name)
            } else {
                node.name == pat
            };
            if !matches_name {
                return Err(AiError::InvalidArguments(format!(
                    "'node_id' ({}) refers to '{}', which does not match 'node_name' ('{pat}')",
                    id.0, node.name
                )));
            }
        }
        return Ok(scene.node_world_bounds(id).map(|(a, b)| (a, b, "node")));
    }
    if let Some(raw_name) = raw_name {
        let pattern = raw_name
            .as_str()
            .ok_or_else(|| AiError::InvalidArguments("'node_name' must be a string".into()))?;
        let trimmed = pattern.trim();
        if trimmed.is_empty() {
            return Err(AiError::InvalidArguments(
                "'node_name' must not be empty".into(),
            ));
        }
        let has_glob = trimmed.contains('*') || trimmed.contains('?');
        let matched: Vec<tessel_core::NodeId> = scene
            .nodes
            .iter()
            .filter_map(|(&id, n)| {
                let ok = if has_glob {
                    tessel_ai::translator::glob_match(trimmed, &n.name)
                } else {
                    n.name == trimmed
                };
                ok.then_some(id)
            })
            .collect();
        match matched.as_slice() {
            [] => {
                return Err(AiError::InvalidArguments(format!(
                    "no node matching 'node_name' = '{trimmed}'"
                )));
            }
            [only] => {
                return Ok(scene.node_world_bounds(*only).map(|(a, b)| (a, b, "node")));
            }
            many => {
                let mut wmin = glam::Vec3::splat(f32::INFINITY);
                let mut wmax = glam::Vec3::splat(f32::NEG_INFINITY);
                let mut any = false;
                for &nid in many {
                    if let Some((a, b)) = scene.node_world_bounds(nid) {
                        wmin = wmin.min(a);
                        wmax = wmax.max(b);
                        any = true;
                    }
                }
                return Ok(any.then_some((wmin, wmax, "nodes")));
            }
        }
    }
    if let Some(sel) = scene.selected_node {
        if let Some((a, b)) = scene.node_world_bounds(sel) {
            return Ok(Some((a, b, "selected_node")));
        }
    }
    Ok(tessel_core::scene_visible_world_bounds(scene).map(|(a, b)| (a, b, "scene")))
}

fn camera_framing_json(
    scene: &SceneState,
    cam: &OrbitCamera,
    args: &serde_json::Value,
    default_aspect: f32,
) -> Result<serde_json::Value, tessel_ai::AiError> {
    use tessel_ai::AiError;
    let aspect = match args.get("aspect").filter(|v| !v.is_null()) {
        None => {
            if default_aspect.is_finite() && default_aspect > 0.05 {
                default_aspect
            } else {
                16.0 / 9.0
            }
        }
        Some(v) => {
            let a = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments("'aspect' must be a finite number in 0.1..=10.0".into())
            })? as f32;
            if !a.is_finite() || !(0.1..=10.0).contains(&a) {
                return Err(AiError::InvalidArguments(
                    "'aspect' must be a finite number in 0.1..=10.0".into(),
                ));
            }
            a
        }
    };
    let Some((bmin, bmax, target_kind)) = resolve_framing_bounds(scene, args)? else {
        return Ok(serde_json::Value::Null);
    };
    let Some(report) = cam.evaluate_bounds_framing(bmin, bmax, aspect) else {
        return Ok(serde_json::Value::Null);
    };
    Ok(serde_json::json!({
        "target_kind": target_kind,
        "aspect": aspect,
        "fully_in_frustum": report.fully_in_frustum,
        "any_in_frustum": report.any_in_frustum,
        "clipped_sides": report.clipped_sides,
        "screen_coverage_x": report.screen_coverage_x,
        "screen_coverage_y": report.screen_coverage_y,
        "recommended_distance": report.recommended_distance,
        "bounds_min": report.bounds_min,
        "bounds_max": report.bounds_max,
    }))
}

#[cfg(test)]
pub(super) fn handle_camera_tool_call(
    tool_name: &str,
    args: &serde_json::Value,
    scene: &SceneState,
    viewport_cam: &mut OrbitCamera,
    scene_cam: &mut OrbitCamera,
) -> Result<serde_json::Value, tessel_ai::AiError> {
    handle_camera_tool_call_with_aspect(tool_name, args, scene, viewport_cam, scene_cam, 16.0 / 9.0)
}

pub(super) fn parse_camera_snap_from(
    args: &serde_json::Value,
) -> Result<&'static str, tessel_ai::AiError> {
    use tessel_ai::AiError;
    match args.get("from") {
        None | Some(serde_json::Value::Null) => Ok("scene"),
        Some(serde_json::Value::String(raw)) => {
            if raw.chars().any(|c| {
                (c.is_control() && c != '\t')
                    || matches!(
                        c,
                        '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
                    )
            }) {
                return Err(AiError::InvalidArguments(
                    "'from' must be 'scene' or 'viewport'".into(),
                ));
            }
            match raw.trim_matches([' ', '\t']).to_ascii_lowercase().as_str() {
                "scene" => Ok("scene"),
                "viewport" => Ok("viewport"),
                _ => Err(AiError::InvalidArguments(
                    "'from' must be 'scene' or 'viewport'".into(),
                )),
            }
        }
        Some(_) => Err(AiError::InvalidArguments(
            "'from' must be a string ('scene' or 'viewport')".into(),
        )),
    }
}

fn apply_camera_set_pose(
    cam: &mut OrbitCamera,
    args: &serde_json::Value,
) -> Result<(), tessel_ai::AiError> {
    use tessel_ai::AiError;
    let mut next = *cam;
    let mut any = false;
    if args.get("target").is_some_and(|v| !v.is_null()) {
        next.target = read_vec3(args, "target")?;
        any = true;
    }
    if args.get("yaw_deg").is_some_and(|v| !v.is_null()) {
        next.yaw = read_finite(args, "yaw_deg")?.to_radians();
        any = true;
    } else if args.get("yaw").is_some_and(|v| !v.is_null()) {
        next.yaw = read_finite(args, "yaw")?;
        any = true;
    }
    if args.get("pitch_deg").is_some_and(|v| !v.is_null()) {
        next.pitch = read_finite(args, "pitch_deg")?
            .to_radians()
            .clamp(-1.52, 1.52);
        any = true;
    } else if args.get("pitch").is_some_and(|v| !v.is_null()) {
        next.pitch = read_finite(args, "pitch")?.clamp(-1.52, 1.52);
        any = true;
    }
    if args.get("distance").is_some_and(|v| !v.is_null()) {
        let d = read_finite(args, "distance")?;
        if d <= 0.0 {
            return Err(AiError::InvalidArguments(
                "'distance' must be a finite number > 0".into(),
            ));
        }
        next.set_distance(d);
        any = true;
    }
    match args.get("telephoto") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::Bool(telephoto)) => {
            if *telephoto {
                next.set_telephoto();
            } else {
                next.fov_y_radians = OrbitCamera::DEFAULT_FOV_Y_RADIANS;
            }
            any = true;
        }
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'telephoto' must be a boolean".into(),
            ));
        }
    }
    if args.get("fov_deg").is_some_and(|v| !v.is_null()) {
        let fov_deg = read_finite(args, "fov_deg")?;
        if !(15.0..=110.0).contains(&fov_deg) {
            return Err(AiError::InvalidArguments(
                "'fov_deg' must be a finite number in 15.0..=110.0".into(),
            ));
        }
        next.set_fov_degrees(fov_deg);
        any = true;
    }
    match args.get("orthographic") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::Bool(ortho)) => {
            next.set_orthographic(*ortho);
            any = true;
        }
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'orthographic' must be a boolean".into(),
            ));
        }
    }
    if !any {
        return Err(AiError::InvalidArguments(
            "camera_set_pose needs at least one of target, yaw_deg/yaw, pitch_deg/pitch, distance, fov_deg, orthographic, telephoto".into(),
        ));
    }
    *cam = next;
    Ok(())
}

pub(super) fn handle_camera_tool_call_with_aspect(
    tool_name: &str,
    args: &serde_json::Value,
    scene: &SceneState,
    viewport_cam: &mut OrbitCamera,
    scene_cam: &mut OrbitCamera,
    viewport_aspect: f32,
) -> Result<serde_json::Value, tessel_ai::AiError> {
    use tessel_ai::AiError;
    if tool_name == "camera_snap" {
        let from = parse_camera_snap_from(args)?;
        let (target_label, snapped) = if from == "scene" {
            let src = *scene_cam;
            viewport_cam.target = src.target;
            viewport_cam.yaw = src.yaw;
            viewport_cam.pitch = src.pitch.clamp(-1.52, 1.52);
            viewport_cam.set_distance(src.distance);
            viewport_cam.fov_y_radians = src.fov_y_radians;
            viewport_cam.orthographic = src.orthographic;
            ("viewport", *viewport_cam)
        } else {
            let src = *viewport_cam;
            scene_cam.target = src.target;
            scene_cam.yaw = src.yaw;
            scene_cam.pitch = src.pitch.clamp(-1.52, 1.52);
            scene_cam.set_distance(src.distance);
            scene_cam.fov_y_radians = src.fov_y_radians;
            scene_cam.orthographic = src.orthographic;
            ("scene", *scene_cam)
        };
        let framing = camera_framing_json(scene, &snapped, args, viewport_aspect)?;
        return Ok(serde_json::json!({
            "ok": true,
            "from": from,
            "target_camera": target_label,
            "camera": camera_state_json(&snapped),
            "viewport": camera_state_json(viewport_cam),
            "scene": camera_state_json(scene_cam),
            "framing": framing,
        }));
    }
    let is_scene = select_camera_target(args)?;
    let cam_label = if is_scene { "scene" } else { "viewport" };
    if tool_name == "camera_get" {
        let selected: &OrbitCamera = if is_scene { scene_cam } else { viewport_cam };
        let framing = camera_framing_json(scene, selected, args, viewport_aspect)?;
        return Ok(serde_json::json!({
            "ok": true,
            "target_camera": cam_label,
            "camera": camera_state_json(selected),
            "viewport": camera_state_json(viewport_cam),
            "scene": camera_state_json(scene_cam),
            "framing": framing,
        }));
    }
    let cam = if is_scene { scene_cam } else { viewport_cam };
    match tool_name {
        "camera_apply_bookmark" => {
            let name = args
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| AiError::InvalidArguments("missing string 'name'".into()))?;
            let bm = scene
                .camera_bookmarks
                .iter()
                .find(|b| b.name == name)
                .ok_or_else(|| {
                    let avail: Vec<&str> = scene
                        .camera_bookmarks
                        .iter()
                        .map(|b| b.name.as_str())
                        .collect();
                    AiError::InvalidArguments(format!(
                        "camera bookmark '{name}' not found; available: [{}]",
                        avail.join(", ")
                    ))
                })?;
            cam.target = glam::Vec3::from_array(bm.target);
            cam.yaw = bm.yaw;
            cam.pitch = bm.pitch.clamp(-1.52, 1.52);
            cam.set_distance(bm.distance);
            cam.fov_y_radians = OrbitCamera::DEFAULT_FOV_Y_RADIANS;
            cam.orthographic = false;
            let framing = camera_framing_json(scene, cam, args, viewport_aspect)?;
            Ok(serde_json::json!({
                "ok": true,
                "target_camera": cam_label,
                "bookmark": bm.name,
                "camera": camera_state_json(cam),
                "framing": framing,
            }))
        }
        "camera_set_pose" => {
            apply_camera_set_pose(cam, args)?;
            let framing = camera_framing_json(scene, cam, args, viewport_aspect)?;
            Ok(serde_json::json!({
                "ok": true,
                "target_camera": cam_label,
                "camera": camera_state_json(cam),
                "framing": framing,
            }))
        }
        "camera_focus" => {
            if !ui::viewport::focus_camera_on_selection_or_scene(scene, cam) && is_scene {
                *cam = OrbitCamera::default_showcase();
            }
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_look_at" => {
            cam.target = read_vec3(args, "target")?;
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_zoom" => {
            if let Some(f) = args.get("factor").and_then(serde_json::Value::as_f64) {
                let f = f as f32;
                if !f.is_finite() || f <= 0.0 {
                    return Err(AiError::InvalidArguments(
                        "'factor' must be a finite number > 0".into(),
                    ));
                }
                cam.zoom_step(f.clamp(0.001, 1000.0));
            } else if let Some(d) = args.get("distance").and_then(serde_json::Value::as_f64) {
                let d = d as f32;
                if !d.is_finite() || d <= 0.0 {
                    return Err(AiError::InvalidArguments(
                        "'distance' must be a finite number > 0".into(),
                    ));
                }
                cam.set_distance(d);
            } else {
                return Err(AiError::InvalidArguments(
                    "camera_zoom needs 'factor' or 'distance'".into(),
                ));
            }
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_orbit" => {
            let (dx, dy) = (read_finite(args, "dx")?, read_finite(args, "dy")?);
            cam.orbit(dx, dy);
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_pan" => {
            let (dx, dy) = (read_finite(args, "dx")?, read_finite(args, "dy")?);
            cam.pan(dx, dy);
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_reset" => {
            if is_scene {
                *cam = OrbitCamera::default_showcase();
            } else {
                cam.reset();
            }
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        "camera_preset" => {
            let name = args
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let preset = match name {
                "iso" => CameraPreset::Iso,
                "front" => CameraPreset::Front,
                "back" => CameraPreset::Back,
                "right" => CameraPreset::Right,
                "left" => CameraPreset::Left,
                "top" => CameraPreset::Top,
                _ => {
                    return Err(AiError::InvalidArguments(
                        "unknown preset; use iso|front|back|right|left|top".into(),
                    ));
                }
            };
            cam.set_preset(preset);
            Ok(
                serde_json::json!({ "ok": true, "target_camera": cam_label, "camera": camera_state_json(cam) }),
            )
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

pub(super) fn apply_live_screenshot_preview_default(
    args: &mut serde_json::Value,
    render_preview: bool,
) {
    if !render_preview {
        return;
    }
    if let Some(obj) = args.as_object_mut() {
        if obj.get("preview").is_none_or(serde_json::Value::is_null) {
            obj.insert("preview".into(), serde_json::Value::Bool(true));
        }
    }
}
