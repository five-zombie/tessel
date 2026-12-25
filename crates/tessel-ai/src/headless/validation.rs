use std::path::Path;

use serde_json::Value;
use tessel_core::SceneState;

use crate::chunk_store::{DEFAULT_CHUNK_SIZE_BYTES, MAX_CHUNK_SIZE_BYTES, MIN_CHUNK_SIZE_BYTES};
use crate::error::AiError;

pub(crate) const MAX_BOOKMARKS_PER_BATCH: usize = 16;
pub(crate) const MAX_INLINE_BOOKMARK_IMAGES: usize = 4;

pub(crate) fn parse_opt_u32_clamped(
    args: &Value,
    field: &str,
    default: u32,
    min: u32,
    max: u32,
) -> Result<u32, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{field}' must be a non-negative integer"))
            })?;
            let clamped = n.clamp(u64::from(min), u64::from(max)) as u32;
            Ok(clamped)
        }
    }
}

pub(crate) fn parse_opt_u32_strict(
    args: &Value,
    field: &str,
    default: u32,
    min: u32,
    max: u32,
) -> Result<u32, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let n = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{field}' must be an integer in {min}..={max}"))
            })?;
            if n < u64::from(min) || n > u64::from(max) {
                return Err(AiError::InvalidArguments(format!(
                    "'{field}' must be an integer in {min}..={max}, got {n}"
                )));
            }
            Ok(n as u32)
        }
    }
}

pub(crate) fn parse_opt_bool_default(
    args: &Value,
    field: &str,
    default: bool,
) -> Result<bool, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be a boolean"
        ))),
    }
}

pub(crate) fn parse_opt_bool_opt(args: &Value, field: &str) -> Result<Option<bool>, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be a boolean"
        ))),
    }
}

pub(crate) fn parse_image_format_extension(args: &Value) -> Result<&'static str, AiError> {
    match args.get("format") {
        None | Some(Value::Null) => Ok("png"),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "png" => Ok("png"),
            "jpg" | "jpeg" => Ok("jpg"),
            "webp" => Ok("webp"),
            _ => Err(AiError::InvalidArguments(format!(
                "unsupported screenshot format '{s}'; expected png|jpeg|webp"
            ))),
        },
        Some(_) => Err(AiError::InvalidArguments(
            "'format' must be a string (png|jpeg|webp)".into(),
        )),
    }
}

pub(crate) fn parse_quality(args: &Value) -> Result<u8, AiError> {
    match args.get("quality") {
        None | Some(Value::Null) => Ok(85),
        Some(v) => {
            let q = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments("'quality' must be an integer in 1..=100".into())
            })?;
            if q == 0 || q > 100 {
                return Err(AiError::InvalidArguments(
                    "'quality' must be an integer in 1..=100".into(),
                ));
            }
            Ok(q as u8)
        }
    }
}

pub(crate) fn parse_render_scale(args: &Value) -> Result<f32, AiError> {
    match args.get("render_scale") {
        None | Some(Value::Null) => Ok(1.0),
        Some(v) => {
            let s = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments(
                    "'render_scale' must be a finite number in 0.25..=1.0".into(),
                )
            })? as f32;
            if !s.is_finite() || !(0.25..=1.0).contains(&s) {
                return Err(AiError::InvalidArguments(
                    "'render_scale' must be a finite number in 0.25..=1.0".into(),
                ));
            }
            Ok(s)
        }
    }
}

pub(crate) fn parse_chunk_size(args: &Value) -> Result<usize, AiError> {
    match args.get("chunk_size_bytes") {
        None | Some(Value::Null) => Ok(DEFAULT_CHUNK_SIZE_BYTES),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "'chunk_size_bytes' must be an integer in {MIN_CHUNK_SIZE_BYTES}..={MAX_CHUNK_SIZE_BYTES}"
                ))
            })?;
            if raw < MIN_CHUNK_SIZE_BYTES as u64 || raw > MAX_CHUNK_SIZE_BYTES as u64 {
                return Err(AiError::InvalidArguments(format!(
                    "'chunk_size_bytes' must be in {MIN_CHUNK_SIZE_BYTES}..={MAX_CHUNK_SIZE_BYTES}, got {raw}"
                )));
            }
            Ok(raw as usize)
        }
    }
}

#[cfg(feature = "gpu-render")]
pub(crate) fn has_explicit_camera_override(args: &Value) -> bool {
    const CAM_KEYS: [&str; 10] = [
        "target",
        "yaw_deg",
        "pitch_deg",
        "yaw",
        "pitch",
        "distance",
        "fov_deg",
        "orthographic",
        "telephoto",
        "bookmark_name",
    ];
    CAM_KEYS
        .iter()
        .any(|k| args.get(*k).is_some_and(|v| !v.is_null()))
}

pub(crate) fn sanitize_bookmark_stem(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "bookmark".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

#[cfg_attr(not(feature = "gpu-render"), allow(dead_code))]
pub(crate) struct ValidatedCameraOverrides {
    pub(crate) target: Option<glam::Vec3>,
    pub(crate) yaw: Option<f32>,
    pub(crate) pitch: Option<f32>,
    pub(crate) distance: Option<f32>,
    pub(crate) telephoto: bool,
    pub(crate) fov_deg: Option<f32>,
    pub(crate) orthographic: Option<bool>,
}

pub(crate) fn parse_camera_override_fields(
    args: &Value,
) -> Result<ValidatedCameraOverrides, AiError> {
    let target = if let Some(t) = args.get("target").filter(|v| !v.is_null()) {
        let arr = t.as_array().ok_or_else(|| {
            AiError::InvalidArguments("screenshot 'target' must be [x, y, z]".into())
        })?;
        if arr.len() != 3 {
            return Err(AiError::InvalidArguments(
                "screenshot 'target' must be [x, y, z]".into(),
            ));
        }
        let mut p = [0.0f32; 3];
        for (i, v) in arr.iter().enumerate() {
            p[i] = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments("screenshot 'target' must be numbers".into())
            })? as f32;
        }
        let v = glam::Vec3::from_array(p);
        if !v.is_finite() {
            return Err(AiError::InvalidArguments(
                "screenshot 'target' must be finite".into(),
            ));
        }
        Some(v)
    } else {
        None
    };

    let num = |key: &str| -> Result<Option<f32>, AiError> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => {
                let n = v.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments(format!("screenshot '{key}' must be a number"))
                })? as f32;
                if !n.is_finite() {
                    return Err(AiError::InvalidArguments(format!(
                        "screenshot '{key}' must be finite"
                    )));
                }
                Ok(Some(n))
            }
        }
    };

    let yaw = if let Some(yaw_deg) = num("yaw_deg")? {
        Some(yaw_deg.to_radians())
    } else {
        num("yaw")?
    };
    let pitch = if let Some(pitch_deg) = num("pitch_deg")? {
        Some(pitch_deg.to_radians().clamp(-1.52, 1.52))
    } else {
        num("pitch")?.map(|p| p.clamp(-1.52, 1.52))
    };
    let distance = if let Some(distance) = num("distance")? {
        if distance <= 0.0 {
            return Err(AiError::InvalidArguments(
                "screenshot 'distance' must be > 0".into(),
            ));
        }
        Some(distance)
    } else {
        None
    };
    let telephoto = parse_opt_bool_default(args, "telephoto", false)?;
    let fov_deg = if let Some(fov_deg) = num("fov_deg")? {
        if !(15.0..=110.0).contains(&fov_deg) {
            return Err(AiError::InvalidArguments(
                "screenshot 'fov_deg' must be in 15.0..=110.0".into(),
            ));
        }
        Some(fov_deg)
    } else {
        None
    };
    let orthographic = parse_opt_bool_opt(args, "orthographic")?;

    Ok(ValidatedCameraOverrides {
        target,
        yaw,
        pitch,
        distance,
        telephoto,
        fov_deg,
        orthographic,
    })
}

/// Validates `viewport_screenshot` arguments without requiring any GPU or `tessel-render` types.
pub fn validate_screenshot_args_headless(scene: &SceneState, args: &Value) -> Result<(), AiError> {
    let _ = parse_opt_u32_strict(args, "width", 640, 16, 1024)?;
    let _ = parse_opt_u32_strict(args, "height", 480, 16, 1024)?;
    let _ = parse_opt_bool_default(args, "preview", false)?;
    let _ = parse_opt_bool_opt(args, "draft_mode")?;
    let _ = parse_render_scale(args)?;
    let _ = parse_image_format_extension(args)?;
    let _ = parse_quality(args)?;
    let _ = parse_opt_bool_default(args, "chunked", false)?;
    let _ = parse_chunk_size(args)?;
    let _ = parse_opt_bool_opt(args, "use_live_framebuffer")?;
    if let Some(bm_val) = args.get("bookmark_name").filter(|v| !v.is_null()) {
        let s = bm_val
            .as_str()
            .ok_or_else(|| AiError::InvalidArguments("'bookmark_name' must be a string".into()))?;
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err(AiError::InvalidArguments(
                "'bookmark_name' must not be empty".into(),
            ));
        }
        if !scene.camera_bookmarks.iter().any(|b| b.name == trimmed) {
            let avail: Vec<&str> = scene
                .camera_bookmarks
                .iter()
                .map(|b| b.name.as_str())
                .collect();
            return Err(AiError::InvalidArguments(format!(
                "camera bookmark '{trimmed}' not found; available: [{}]",
                avail.join(", ")
            )));
        }
    }
    let _ = parse_camera_override_fields(args)?;
    Ok(())
}

/// Validates `viewport_screenshot_grid` arguments without requiring any GPU or `tessel-render` types.
pub fn validate_screenshot_grid_args_headless(
    _scene: &SceneState,
    args: &Value,
) -> Result<(), AiError> {
    let _ = parse_opt_u32_strict(args, "cell_width", 320, 64, 512)?;
    let _ = parse_opt_u32_strict(args, "cell_height", 240, 64, 512)?;
    let _ = parse_opt_bool_default(args, "preview", true)?;
    let _ = parse_opt_bool_opt(args, "draft_mode")?;
    let _ = parse_render_scale(args)?;
    let _ = parse_image_format_extension(args)?;
    let _ = parse_quality(args)?;
    let _ = parse_opt_bool_default(args, "chunked", false)?;
    let _ = parse_chunk_size(args)?;
    let _ = parse_opt_bool_default(args, "draw_labels", false)?;
    let _ = parse_camera_override_fields(args)?;
    if let Some(v) = args.get("views").filter(|v| !v.is_null()) {
        let arr = v.as_array().ok_or_else(|| {
            AiError::InvalidArguments("'views' must be an array of 1..=4 view objects".into())
        })?;
        if arr.is_empty() || arr.len() > 4 {
            return Err(AiError::InvalidArguments(
                "'views' must contain between 1 and 4 view definitions".into(),
            ));
        }
        for (i, item) in arr.iter().enumerate() {
            if !item.is_object() {
                return Err(AiError::InvalidArguments(format!(
                    "'views[{i}]' must be a JSON object"
                )));
            }
            let _ = parse_camera_override_fields(item)?;
        }
    }
    Ok(())
}

/// Validates `viewport_render_bookmarks` arguments and sandbox paths without requiring GPU types.
pub fn validate_render_bookmarks_args_headless(
    scene: &SceneState,
    allowed_export_dir: &Path,
    args: &Value,
    is_workspace: bool,
) -> Result<(), AiError> {
    if scene.camera_bookmarks.is_empty() {
        return Err(AiError::InvalidArguments(
            "no camera bookmarks saved in scene; create bookmarks first with scene_set_lookdev(bookmark_name=...)"
                .into(),
        ));
    }
    let _ = parse_opt_u32_strict(args, "width", 512, 32, 1024)?;
    let _ = parse_opt_u32_strict(args, "height", 384, 32, 1024)?;
    let _ = parse_opt_bool_default(args, "preview", true)?;
    let _ = parse_opt_bool_opt(args, "draft_mode")?;
    let _ = parse_render_scale(args)?;
    let ext = parse_image_format_extension(args)?;
    let _ = parse_quality(args)?;
    let prefix = match args.get("prefix") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'prefix' must not be empty or whitespace".into(),
                ));
            }
            Some(t.to_string())
        }
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'prefix' must be a string".into(),
            ));
        }
    };

    let selected: Vec<&tessel_core::CameraBookmark> = match args
        .get("bookmark_names")
        .filter(|v| !v.is_null())
    {
        Some(v) => {
            let arr = v.as_array().ok_or_else(|| {
                AiError::InvalidArguments("'bookmark_names' must be an array of strings".into())
            })?;
            let mut found = Vec::new();
            for item in arr {
                let bname = item.as_str().ok_or_else(|| {
                    AiError::InvalidArguments("'bookmark_names' entries must be strings".into())
                })?;
                let bm = scene
                    .camera_bookmarks
                    .iter()
                    .find(|b| b.name == bname)
                    .ok_or_else(|| {
                        AiError::InvalidArguments(format!("camera bookmark '{bname}' not found"))
                    })?;
                found.push(bm);
            }
            if found.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'bookmark_names' must contain at least 1 bookmark name".into(),
                ));
            }
            found
        }
        None => scene.camera_bookmarks.iter().collect(),
    };

    if selected.len() > MAX_BOOKMARKS_PER_BATCH {
        return Err(AiError::InvalidArguments(format!(
            "cannot render more than {MAX_BOOKMARKS_PER_BATCH} bookmarks per call"
        )));
    }
    let include_images = match parse_opt_bool_opt(args, "include_images")? {
        Some(b) => b,
        None => prefix.is_none() && selected.len() <= MAX_INLINE_BOOKMARK_IMAGES,
    };
    if prefix.is_none() && !include_images {
        return Err(AiError::InvalidArguments(
            "viewport_render_bookmarks has no output destination: pass 'prefix' to save files, or set include_images=true (up to 4 bookmarks)"
                .into(),
        ));
    }
    if include_images && selected.len() > MAX_INLINE_BOOKMARK_IMAGES {
        return Err(AiError::InvalidArguments(format!(
            "include_images=true supports at most {MAX_INLINE_BOOKMARK_IMAGES} bookmarks per call; pass 'prefix' to save larger batches to disk"
        )));
    }
    if let Some(ref pfx) = prefix {
        let mut seen_stems: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        for bm in selected {
            let base_stem = sanitize_bookmark_stem(&bm.name);
            let key = base_stem.to_ascii_lowercase();
            let count = seen_stems.entry(key).or_insert(0);
            *count += 1;
            let unique_stem = if *count == 1 {
                base_stem
            } else {
                format!("{base_stem}_{}", *count)
            };
            let rel_name = format!("{pfx}_{unique_stem}.{ext}");
            let _ =
                tessel_io::resolve_sandbox_file_path(allowed_export_dir, &rel_name, is_workspace)?;
        }
    }
    Ok(())
}

/// Validates `viewport_render_turntable_gif` arguments and sandbox path without requiring GPU types.
pub fn validate_turntable_args_headless(
    allowed_export_dir: &Path,
    args: &Value,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<(), AiError> {
    let filename = args
        .get("filename")
        .and_then(Value::as_str)
        .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
    let is_workspace = active_workspace.is_some();
    let effective_dir = active_workspace
        .map(|ws| ws.root_dir.as_path())
        .unwrap_or(allowed_export_dir);
    let _ = tessel_io::resolve_sandbox_file_path(effective_dir, filename, is_workspace)?;
    let _ = parse_opt_u32_clamped(args, "width", 320, 64, 512)?;
    let _ = parse_opt_u32_clamped(args, "height", 320, 64, 512)?;
    let _ = parse_opt_u32_clamped(args, "frames", 16, 4, 36)?;
    let _ = parse_opt_u32_clamped(args, "fps", 12, 2, 30)?;
    let _ = parse_opt_bool_default(args, "preview", true)?;
    let _ = parse_opt_u32_clamped(args, "gif_quality", 85, 1, 100)?;
    let _ = parse_opt_u32_clamped(args, "gif_loop_count", 0, 0, 65535)?;
    match args.get("clip_name") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'clip_name' must be a string".into(),
            ));
        }
    }
    match args.get("clip_index") {
        None | Some(Value::Null) => {}
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments("'clip_index' must be a non-negative integer".into())
            })?;
            let _ = usize::try_from(raw)
                .map_err(|_| AiError::InvalidArguments("'clip_index' out of range".into()))?;
        }
    }
    let _ = parse_camera_override_fields(args)?;
    Ok(())
}

/// Hard upper bound on total queued images per `viewport_render_queue` call (`TS7`).
pub const MAX_RENDER_QUEUE_JOBS: usize = 64;

/// Classification of an individual frame inside [`RenderQueuePlan`] (`TS7`).
#[derive(Debug, Clone, PartialEq)]
pub enum RenderQueueJobKind {
    Bookmark {
        bookmark_name: String,
        target: [f32; 3],
        yaw: f32,
        pitch: f32,
        distance: f32,
    },
    Overview,
    GroupTurntable {
        group_path: tessel_core::GroupPath,
        yaw_deg: f32,
        pitch_deg: f32,
    },
}

/// Deterministic specification for one image produced by `viewport_render_queue` (`TS7`).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderQueueJobSpec {
    pub label: String,
    pub kind: RenderQueueJobKind,
    pub scenario: Option<String>,
    pub solo_group: Option<tessel_core::GroupPath>,
    pub output_path: std::path::PathBuf,
    pub display_path: String,
}

/// Validated, sandbox-safe batch matrix plan for `viewport_render_queue` (`TS7`).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderQueuePlan {
    pub width: u32,
    pub height: u32,
    pub render_scale: f32,
    pub format_ext: &'static str,
    pub quality: u8,
    pub preview: bool,
    pub draft_mode: bool,
    pub dry_run: bool,
    pub jobs: Vec<RenderQueueJobSpec>,
}

fn parse_opt_string_list(args: &Value, field: &str) -> Result<Option<Vec<String>>, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            let mut out = Vec::with_capacity(arr.len());
            for (i, item) in arr.iter().enumerate() {
                let s = item
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'{field}[{i}]' must be a non-empty string"
                        ))
                    })?;
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be an array of strings"
        ))),
    }
}

/// Validates `viewport_render_queue` arguments and builds the deterministic sandbox-checked
/// render matrix (`bookmarks x scenarios x per-MainGroup solo turntables`) without requiring GPU (`TS7`).
pub fn plan_render_queue_headless(
    scene: &SceneState,
    allowed_export_dir: &Path,
    args: &Value,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<RenderQueuePlan, AiError> {
    let is_workspace = active_workspace.is_some();
    let effective_dir = active_workspace
        .map(|ws| ws.root_dir.as_path())
        .unwrap_or(allowed_export_dir);
    let prefix = args
        .get("prefix")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AiError::InvalidArguments("missing non-empty 'prefix' for viewport_render_queue".into())
        })?;
    let width = parse_opt_u32_clamped(args, "width", 512, 32, 1024)?;
    let height = parse_opt_u32_clamped(args, "height", 384, 32, 1024)?;
    let format_ext = parse_image_format_extension(args)?;
    let quality = parse_quality(args)?;
    let render_scale = parse_render_scale(args)?;
    let preview = parse_opt_bool_default(args, "preview", true)?;
    let draft_mode = parse_opt_bool_opt(args, "draft_mode")?.unwrap_or(scene.draft_mode);
    let dry_run = parse_opt_bool_default(args, "dry_run", false)?;
    let turntable_angles = parse_opt_u32_strict(args, "turntable_angles", 4, 1, 16)?;

    let scenario_slots: Vec<Option<String>> = match parse_opt_string_list(args, "scenarios")? {
        None => vec![None],
        Some(list) => {
            if list.is_empty() {
                vec![None]
            } else if list.iter().any(|s| s == "*") {
                if scene.studio_scenarios.is_empty() {
                    return Err(AiError::InvalidArguments(
                        "scenarios=['*'] requested, but no Studio Scenarios are saved".into(),
                    ));
                }
                scene
                    .studio_scenarios
                    .scenarios
                    .keys()
                    .cloned()
                    .map(Some)
                    .collect()
            } else {
                let mut resolved = Vec::with_capacity(list.len());
                for name in list {
                    if !scene.studio_scenarios.scenarios.contains_key(&name) {
                        return Err(AiError::InvalidArguments(format!(
                            "studio scenario '{name}' not found"
                        )));
                    }
                    if !resolved
                        .iter()
                        .any(|r: &Option<String>| r.as_deref() == Some(name.as_str()))
                    {
                        resolved.push(Some(name));
                    }
                }
                resolved
            }
        }
    };

    let turntable_groups: Vec<tessel_core::GroupPath> =
        match parse_opt_string_list(args, "turntable_groups")? {
            None => Vec::new(),
            Some(list) => {
                if list.iter().any(|s| s == "*") {
                    let mains: Vec<tessel_core::GroupPath> = scene
                        .render_refs
                        .keys()
                        .filter(|gp| gp.is_studio_main_group())
                        .cloned()
                        .collect();
                    if mains.is_empty() {
                        return Err(AiError::InvalidArguments(
                            "turntable_groups=['*'] requested, but no studio MainGroups exist"
                                .into(),
                        ));
                    }
                    mains
                } else {
                    let mut out = Vec::with_capacity(list.len());
                    for raw in list {
                        let gp = tessel_core::GroupPath::new(&raw)?;
                        if !scene.render_refs.contains_key(&gp) {
                            return Err(AiError::Core(tessel_core::CoreError::RenderRefNotFound(
                                gp.to_string(),
                            )));
                        }
                        if !out.contains(&gp) {
                            out.push(gp);
                        }
                    }
                    out
                }
            }
        };

    let selected_bookmarks: Vec<&tessel_core::CameraBookmark> =
        match parse_opt_string_list(args, "bookmark_names")? {
            Some(names) => {
                let mut found = Vec::with_capacity(names.len());
                for name in names {
                    let bm = scene
                        .camera_bookmarks
                        .iter()
                        .find(|b| b.name == name)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!("camera bookmark '{name}' not found"))
                        })?;
                    found.push(bm);
                }
                found
            }
            None => {
                if turntable_groups.is_empty() {
                    scene.camera_bookmarks.iter().collect()
                } else {
                    Vec::new()
                }
            }
        };
    let use_overview_fallback = selected_bookmarks.is_empty() && turntable_groups.is_empty();

    let mut seen_stems: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut alloc_target = |raw_stem: String| -> Result<(std::path::PathBuf, String), AiError> {
        let key = raw_stem.to_ascii_lowercase();
        let count = seen_stems.entry(key).or_insert(0);
        *count += 1;
        let unique_stem = if *count == 1 {
            raw_stem
        } else {
            format!("{raw_stem}_{}", *count)
        };
        let rel_name = format!("{prefix}_{unique_stem}.{format_ext}");
        let target = tessel_io::resolve_sandbox_file_path(effective_dir, &rel_name, is_workspace)?;
        let display_path = match active_workspace {
            Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, &target),
            None => target.display().to_string(),
        };
        Ok((target, display_path))
    };

    let mut jobs = Vec::new();
    for sc_opt in &scenario_slots {
        let sc_stem = sc_opt.as_deref().map(sanitize_bookmark_stem);
        if use_overview_fallback {
            let stem = match &sc_stem {
                Some(s) => format!("{s}_overview"),
                None => "overview".to_string(),
            };
            let (output_path, display_path) = alloc_target(stem)?;
            jobs.push(RenderQueueJobSpec {
                label: match sc_opt {
                    Some(s) => format!("{s} / overview"),
                    None => "overview".to_string(),
                },
                kind: RenderQueueJobKind::Overview,
                scenario: sc_opt.clone(),
                solo_group: scene.solo_group.clone(),
                output_path,
                display_path,
            });
        } else {
            for bm in &selected_bookmarks {
                let bm_stem = sanitize_bookmark_stem(&bm.name);
                let stem = match &sc_stem {
                    Some(s) => format!("{s}_{bm_stem}"),
                    None => bm_stem,
                };
                let (output_path, display_path) = alloc_target(stem)?;
                jobs.push(RenderQueueJobSpec {
                    label: match sc_opt {
                        Some(s) => format!("{s} / {}", bm.name),
                        None => bm.name.clone(),
                    },
                    kind: RenderQueueJobKind::Bookmark {
                        bookmark_name: bm.name.clone(),
                        target: bm.target,
                        yaw: bm.yaw,
                        pitch: bm.pitch,
                        distance: bm.distance,
                    },
                    scenario: sc_opt.clone(),
                    solo_group: scene.solo_group.clone(),
                    output_path,
                    display_path,
                });
            }
        }
    }

    for gp in &turntable_groups {
        let gp_stem = sanitize_bookmark_stem(gp.leaf());
        for sc_opt in &scenario_slots {
            let sc_stem = sc_opt.as_deref().map(sanitize_bookmark_stem);
            for angle_idx in 0..turntable_angles {
                let yaw_deg = (angle_idx as f32) * (360.0 / turntable_angles as f32);
                let deg_label = yaw_deg.round() as u32;
                let stem = match &sc_stem {
                    Some(s) => format!("turntable_{gp_stem}_{s}_{deg_label:03}deg"),
                    None => format!("turntable_{gp_stem}_{deg_label:03}deg"),
                };
                let (output_path, display_path) = alloc_target(stem)?;
                jobs.push(RenderQueueJobSpec {
                    label: match sc_opt {
                        Some(s) => format!("turntable {} / {s} / {deg_label}deg", gp.as_str()),
                        None => format!("turntable {} / {deg_label}deg", gp.as_str()),
                    },
                    kind: RenderQueueJobKind::GroupTurntable {
                        group_path: gp.clone(),
                        yaw_deg,
                        pitch_deg: 22.0,
                    },
                    scenario: sc_opt.clone(),
                    solo_group: Some(gp.clone()),
                    output_path,
                    display_path,
                });
            }
        }
    }

    if jobs.is_empty() {
        return Err(AiError::InvalidArguments(
            "viewport_render_queue produced 0 jobs".into(),
        ));
    }
    if jobs.len() > MAX_RENDER_QUEUE_JOBS {
        return Err(AiError::InvalidArguments(format!(
            "viewport_render_queue produced {} jobs, exceeding limit {MAX_RENDER_QUEUE_JOBS}; reduce scenarios, bookmarks, or turntable_angles",
            jobs.len()
        )));
    }

    Ok(RenderQueuePlan {
        width,
        height,
        render_scale,
        format_ext,
        quality,
        preview,
        draft_mode,
        dry_run,
        jobs,
    })
}

/// Returns the deterministic JSON summary for `viewport_render_queue(dry_run=true)` without GPU (`TS7`).
pub fn plan_render_queue_dry_run_json(
    scene: &SceneState,
    allowed_export_dir: &Path,
    args: &Value,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<Value, AiError> {
    let plan = plan_render_queue_headless(scene, allowed_export_dir, args, active_workspace)?;
    let rw = ((plan.width as f32 * plan.render_scale).round() as u32).clamp(16, 1024);
    let rh = ((plan.height as f32 * plan.render_scale).round() as u32).clamp(16, 1024);
    let items: Vec<Value> = plan
        .jobs
        .iter()
        .map(|job| {
            let (kind_str, bookmark, yaw_deg) = match &job.kind {
                RenderQueueJobKind::Bookmark { bookmark_name, .. } => {
                    ("bookmark", Some(bookmark_name.as_str()), None)
                }
                RenderQueueJobKind::Overview => ("overview", None, None),
                RenderQueueJobKind::GroupTurntable { yaw_deg, .. } => {
                    ("group_turntable", None, Some(*yaw_deg))
                }
            };
            serde_json::json!({
                "kind": kind_str,
                "label": job.label,
                "scenario": job.scenario,
                "solo_group": job.solo_group.as_ref().map(|g| g.as_str()),
                "bookmark": bookmark,
                "yaw_deg": yaw_deg,
                "width": rw,
                "height": rh,
                "output_path": job.display_path,
            })
        })
        .collect();
    Ok(serde_json::json!({
        "ok": true,
        "dry_run": true,
        "total_jobs": items.len(),
        "rendered_count": 0,
        "format": plan.format_ext,
        "quality": plan.quality,
        "jobs": items,
    }))
}
