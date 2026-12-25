use serde_json::Value;
use tessel_core::SceneState;
use tessel_render::{ImageOutputFormat, OrbitCamera};

use crate::error::AiError;

use super::validation::{
    has_explicit_camera_override, parse_camera_override_fields, parse_chunk_size,
    parse_opt_bool_default, parse_opt_bool_opt, parse_opt_u32_clamped, parse_opt_u32_strict,
    parse_quality, parse_render_scale, sanitize_bookmark_stem, MAX_BOOKMARKS_PER_BATCH,
    MAX_INLINE_BOOKMARK_IMAGES,
};

fn parse_image_format(args: &Value) -> Result<ImageOutputFormat, AiError> {
    match args.get("format") {
        None | Some(Value::Null) => Ok(ImageOutputFormat::Png),
        Some(Value::String(s)) => ImageOutputFormat::parse(s).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported screenshot format '{s}'; expected png|jpeg|webp"
            ))
        }),
        Some(_) => Err(AiError::InvalidArguments(
            "'format' must be a string (png|jpeg|webp)".into(),
        )),
    }
}

/// Validated parameters for `viewport_screenshot`.
pub struct ScreenshotArgs {
    pub width: u32,
    pub height: u32,
    pub width_explicit: bool,
    pub height_explicit: bool,
    pub preview: bool,
    pub draft_mode: bool,
    pub draft_mode_explicit: Option<bool>,
    pub render_scale: f32,
    pub format: ImageOutputFormat,
    pub quality: u8,
    pub chunked: bool,
    pub chunk_size_bytes: usize,
    pub use_live_framebuffer: Option<bool>,
    pub has_camera_override: bool,
    pub bookmark_name: Option<String>,
    pub camera: OrbitCamera,
}

impl ScreenshotArgs {
    /// Effective render dimensions after applying `render_scale`, clamped to `16..=1024`.
    pub fn scaled_dimensions(&self) -> (u32, u32) {
        let w = ((self.width as f32 * self.render_scale).round() as u32).clamp(16, 1024);
        let h = ((self.height as f32 * self.render_scale).round() as u32).clamp(16, 1024);
        (w, h)
    }

    /// Resolves effective draft mode against `scene.draft_mode` when `draft_mode` was omitted.
    pub fn effective_draft_mode(&self, scene: &SceneState) -> bool {
        self.draft_mode_explicit.unwrap_or(scene.draft_mode)
    }

    /// Returns `true` when the live GUI viewport framebuffer can be read directly without
    /// spawning or rendering an offscreen camera pass.
    pub fn prefers_live_framebuffer(&self) -> bool {
        match self.use_live_framebuffer {
            Some(true) => !self.has_camera_override,
            Some(false) => false,
            None => !self.has_camera_override && !self.draft_mode,
        }
    }

    /// Scene-aware variant of [`prefers_live_framebuffer`] that checks whether the effective
    /// draft mode matches the live GUI viewport's `scene.draft_mode`.
    pub fn prefers_live_framebuffer_for_scene(&self, scene: &SceneState) -> bool {
        let draft_matches = self.effective_draft_mode(scene) == scene.draft_mode;
        match self.use_live_framebuffer {
            Some(true) => !self.has_camera_override && draft_matches,
            Some(false) => false,
            None => !self.has_camera_override && draft_matches,
        }
    }
}

/// Parses and strictly validates `viewport_screenshot` arguments.
pub fn parse_screenshot_args(args: &Value) -> Result<ScreenshotArgs, AiError> {
    let width_explicit = args.get("width").is_some_and(|v| !v.is_null());
    let height_explicit = args.get("height").is_some_and(|v| !v.is_null());
    let width = parse_opt_u32_strict(args, "width", 640, 16, 1024)?;
    let height = parse_opt_u32_strict(args, "height", 480, 16, 1024)?;
    let preview = parse_opt_bool_default(args, "preview", false)?;
    let draft_mode_explicit = parse_opt_bool_opt(args, "draft_mode")?;
    let draft_mode = draft_mode_explicit.unwrap_or(false);
    let render_scale = parse_render_scale(args)?;
    let format = parse_image_format(args)?;
    let quality = parse_quality(args)?;
    let chunked = parse_opt_bool_default(args, "chunked", false)?;
    let chunk_size_bytes = parse_chunk_size(args)?;
    let use_live_framebuffer = parse_opt_bool_opt(args, "use_live_framebuffer")?;
    let bookmark_name = match args.get("bookmark_name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'bookmark_name' must not be empty".into(),
                ));
            }
            Some(trimmed.to_string())
        }
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'bookmark_name' must be a string".into(),
            ));
        }
    };
    let has_camera_override = has_explicit_camera_override(args);
    let camera = screenshot_camera(args)?;
    Ok(ScreenshotArgs {
        width,
        height,
        width_explicit,
        height_explicit,
        preview,
        draft_mode,
        draft_mode_explicit,
        render_scale,
        format,
        quality,
        chunked,
        chunk_size_bytes,
        use_live_framebuffer,
        has_camera_override,
        bookmark_name,
        camera,
    })
}

/// Resolves the final camera for `viewport_screenshot`: starts from `bookmark_name` (if set),
/// `base_camera_override` (if set, e.g. live GUI camera), or the default framing camera, then
/// applies any explicit `args` camera overrides on top.
pub fn resolve_screenshot_camera(
    scene: &SceneState,
    args: &Value,
    parsed: &ScreenshotArgs,
    base_camera_override: Option<OrbitCamera>,
) -> Result<OrbitCamera, AiError> {
    if let Some(ref bname) = parsed.bookmark_name {
        let bm = scene
            .camera_bookmarks
            .iter()
            .find(|b| b.name == *bname)
            .ok_or_else(|| {
                let avail: Vec<&str> = scene
                    .camera_bookmarks
                    .iter()
                    .map(|b| b.name.as_str())
                    .collect();
                AiError::InvalidArguments(format!(
                    "camera bookmark '{bname}' not found; available: [{}]",
                    avail.join(", ")
                ))
            })?;
        let mut base = OrbitCamera::new();
        base.target = glam::Vec3::from_array(bm.target);
        base.yaw = bm.yaw;
        base.pitch = bm.pitch.clamp(-1.52, 1.52);
        base.set_distance(bm.distance);
        return apply_camera_overrides(base, args);
    }
    if let Some(base) = base_camera_override {
        return apply_camera_overrides(base, args);
    }
    Ok(parsed.camera)
}

/// Validated parameters for `viewport_screenshot_grid` (2×2 multi-angle contact sheet).
pub struct GridViewSpec {
    pub label: String,
    pub camera: OrbitCamera,
}

pub struct ScreenshotGridArgs {
    pub cell_width: u32,
    pub cell_height: u32,
    pub preview: bool,
    pub draft_mode: bool,
    pub render_scale: f32,
    pub format: ImageOutputFormat,
    pub quality: u8,
    pub chunked: bool,
    pub chunk_size_bytes: usize,
    pub draw_labels: bool,
    pub base_target: [f32; 3],
    pub base_distance: f32,
    pub world_aabb: Option<([f32; 3], [f32; 3])>,
    pub views: Vec<GridViewSpec>,
}

fn auto_frame_base_camera(
    scene: &SceneState,
    args: &Value,
    cell_aspect: f32,
) -> Result<OrbitCamera, AiError> {
    let mut cam = screenshot_camera(args)?;
    let has_target = args.get("target").is_some_and(|v| !v.is_null());
    let has_dist = args.get("distance").is_some_and(|v| !v.is_null());
    if (!has_target || !has_dist) && scene.active_mode != tessel_core::AppMode::Pixel {
        if let Some((bmin, bmax)) = tessel_core::scene_visible_world_bounds(scene) {
            if !has_target {
                cam.target = (bmin + bmax) * 0.5;
            }
            if !has_dist {
                let radius = ((bmax - bmin) * 0.5).length().max(0.5);
                let safe_aspect = cell_aspect.clamp(0.05, 20.0);
                let half_fov_y = (cam.fov_y_radians * 0.5).max(0.05);
                if cam.orthographic {
                    let eff_tan = (half_fov_y.tan() * safe_aspect.min(1.0)).max(0.05);
                    cam.set_distance((radius / eff_tan) * 1.25);
                } else {
                    let half_fov_x = (half_fov_y.tan() * safe_aspect).atan();
                    let min_half_fov = half_fov_y.min(half_fov_x).max(0.05);
                    cam.set_distance((radius / min_half_fov.sin()) * 1.25);
                }
            }
        }
    }
    Ok(cam)
}

/// Parses and validates `viewport_screenshot_grid` arguments.
pub fn parse_screenshot_grid_args(
    scene: &SceneState,
    args: &Value,
) -> Result<ScreenshotGridArgs, AiError> {
    let cell_width = parse_opt_u32_strict(args, "cell_width", 320, 64, 512)?;
    let cell_height = parse_opt_u32_strict(args, "cell_height", 240, 64, 512)?;
    let preview = parse_opt_bool_default(args, "preview", true)?;
    let draft_mode = parse_opt_bool_opt(args, "draft_mode")?.unwrap_or(scene.draft_mode);
    let render_scale = parse_render_scale(args)?;
    let format = parse_image_format(args)?;
    let quality = parse_quality(args)?;
    let chunked = parse_opt_bool_default(args, "chunked", false)?;
    let chunk_size_bytes = parse_chunk_size(args)?;
    let draw_labels = parse_opt_bool_default(args, "draw_labels", false)?;
    let world_aabb = tessel_core::scene_visible_world_bounds(scene)
        .map(|(bmin, bmax)| (bmin.to_array(), bmax.to_array()));
    let cell_aspect = cell_width as f32 / cell_height.max(1) as f32;
    let base_cam = auto_frame_base_camera(scene, args, cell_aspect)?;

    let views = match args.get("views").filter(|v| !v.is_null()) {
        Some(v) => {
            let arr = v.as_array().ok_or_else(|| {
                AiError::InvalidArguments("'views' must be an array of 1..=4 view objects".into())
            })?;
            if arr.is_empty() || arr.len() > 4 {
                return Err(AiError::InvalidArguments(
                    "'views' must contain between 1 and 4 view definitions".into(),
                ));
            }
            let mut out = Vec::with_capacity(arr.len());
            for (i, item) in arr.iter().enumerate() {
                if !item.is_object() {
                    return Err(AiError::InvalidArguments(format!(
                        "'views[{i}]' must be a JSON object"
                    )));
                }
                let label = item
                    .get("label")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("view_{}", i + 1));
                let cam = apply_camera_overrides(base_cam, item)?;
                out.push(GridViewSpec { label, camera: cam });
            }
            out
        }
        None => {
            let defaults = [
                ("front", 0.0_f32, 8.0_f32),
                ("right", 90.0_f32, 8.0_f32),
                ("iso_3_4", 40.0_f32, 26.0_f32),
                ("top", 0.0_f32, 82.0_f32),
            ];
            defaults
                .into_iter()
                .map(|(label, yaw_deg, pitch_deg)| {
                    let mut cam = base_cam;
                    cam.yaw = yaw_deg.to_radians();
                    cam.pitch = pitch_deg.to_radians().clamp(-1.52, 1.52);
                    GridViewSpec {
                        label: label.to_string(),
                        camera: cam,
                    }
                })
                .collect()
        }
    };

    Ok(ScreenshotGridArgs {
        cell_width,
        cell_height,
        preview,
        draft_mode,
        render_scale,
        format,
        quality,
        chunked,
        chunk_size_bytes,
        draw_labels,
        base_target: base_cam.target.to_array(),
        base_distance: base_cam.distance,
        world_aabb,
        views,
    })
}

/// Single validated bookmark render target.
pub struct RenderBookmarkItem {
    pub name: String,
    pub camera: OrbitCamera,
    pub output_path: Option<std::path::PathBuf>,
}

/// Pre-validated parameters for `viewport_render_bookmarks` (checked before touching any GPU).
pub struct RenderBookmarksArgs {
    pub width: u32,
    pub height: u32,
    pub preview: bool,
    pub draft_mode: bool,
    pub render_scale: f32,
    pub format: ImageOutputFormat,
    pub quality: u8,
    pub include_images: bool,
    pub items: Vec<RenderBookmarkItem>,
}

/// Strictly validates all `viewport_render_bookmarks` arguments and pre-resolves deduplicated
/// output paths before any GPU initialization or rendering begins.
pub fn parse_render_bookmarks_args(
    scene: &SceneState,
    allowed_export_dir: &std::path::Path,
    args: &Value,
) -> Result<RenderBookmarksArgs, AiError> {
    parse_render_bookmarks_args_in_sandbox(scene, allowed_export_dir, args, false)
}

/// Workspace-aware variant of [`parse_render_bookmarks_args`] mapping path escapes to
/// `IoError::WorkspaceAccessDenied` when `is_workspace` is `true` (`SEC-07`).
pub fn parse_render_bookmarks_args_in_sandbox(
    scene: &SceneState,
    allowed_export_dir: &std::path::Path,
    args: &Value,
    is_workspace: bool,
) -> Result<RenderBookmarksArgs, AiError> {
    if scene.camera_bookmarks.is_empty() {
        return Err(AiError::InvalidArguments(
            "no camera bookmarks saved in scene; create bookmarks first with scene_set_lookdev(bookmark_name=...)"
                .into(),
        ));
    }
    let width = parse_opt_u32_strict(args, "width", 512, 32, 1024)?;
    let height = parse_opt_u32_strict(args, "height", 384, 32, 1024)?;
    let preview = parse_opt_bool_default(args, "preview", true)?;
    let draft_mode = parse_opt_bool_opt(args, "draft_mode")?.unwrap_or(scene.draft_mode);
    let render_scale = parse_render_scale(args)?;
    let format = parse_image_format(args)?;
    let quality = parse_quality(args)?;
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

    let selected_bookmarks: Vec<&tessel_core::CameraBookmark> = match args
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

    if selected_bookmarks.len() > MAX_BOOKMARKS_PER_BATCH {
        return Err(AiError::InvalidArguments(format!(
            "cannot render more than {MAX_BOOKMARKS_PER_BATCH} bookmarks per call"
        )));
    }

    let include_images = match parse_opt_bool_opt(args, "include_images")? {
        Some(b) => b,
        None => prefix.is_none() && selected_bookmarks.len() <= MAX_INLINE_BOOKMARK_IMAGES,
    };

    if prefix.is_none() && !include_images {
        return Err(AiError::InvalidArguments(
            "viewport_render_bookmarks has no output destination: pass 'prefix' to save files, or set include_images=true (up to 4 bookmarks)"
                .into(),
        ));
    }
    if include_images && selected_bookmarks.len() > MAX_INLINE_BOOKMARK_IMAGES {
        return Err(AiError::InvalidArguments(format!(
            "include_images=true supports at most {MAX_INLINE_BOOKMARK_IMAGES} bookmarks per call; pass 'prefix' to save larger batches to disk"
        )));
    }

    let mut seen_stems: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut items = Vec::with_capacity(selected_bookmarks.len());
    for bm in selected_bookmarks {
        let mut cam = OrbitCamera::new();
        cam.target = glam::Vec3::from_array(bm.target);
        cam.yaw = bm.yaw;
        cam.pitch = bm.pitch.clamp(-1.52, 1.52);
        cam.set_distance(bm.distance);

        let output_path = if let Some(ref pfx) = prefix {
            let base_stem = sanitize_bookmark_stem(&bm.name);
            let key = base_stem.to_ascii_lowercase();
            let count = seen_stems.entry(key).or_insert(0);
            *count += 1;
            let unique_stem = if *count == 1 {
                base_stem
            } else {
                format!("{base_stem}_{}", *count)
            };
            let rel_name = format!("{pfx}_{unique_stem}.{}", format.extension());
            Some(tessel_io::resolve_sandbox_file_path(
                allowed_export_dir,
                &rel_name,
                is_workspace,
            )?)
        } else {
            None
        };

        items.push(RenderBookmarkItem {
            name: bm.name.clone(),
            camera: cam,
            output_path,
        });
    }

    Ok(RenderBookmarksArgs {
        width,
        height,
        preview,
        draft_mode,
        render_scale,
        format,
        quality,
        include_images,
        items,
    })
}

/// Parsed parameters for a 3D turntable GIF render (validated before touching any GPU).
pub struct TurntableArgs {
    pub allowed_export_dir: std::path::PathBuf,
    pub target_path: std::path::PathBuf,
    pub is_workspace: bool,
    pub workspace_root: Option<std::path::PathBuf>,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub fps: u32,
    pub preview: bool,
    pub clip_name: Option<String>,
    pub clip_index: Option<usize>,
    pub camera: OrbitCamera,
    pub gif_quality: u8,
    pub gif_loop_count: u16,
}

/// Validates `viewport_render_turntable_gif` arguments and output path before GPU allocation.
pub fn parse_turntable_args(
    allowed_export_dir: &std::path::Path,
    args: &Value,
) -> Result<TurntableArgs, AiError> {
    parse_turntable_args_in_sandbox(allowed_export_dir, args, None)
}

/// Workspace-aware variant of [`parse_turntable_args`] mapping escapes to
/// `WORKSPACE_ACCESS_DENIED` and scrubbing host root paths in workspace mode (`SEC-05`, `SEC-07`).
pub fn parse_turntable_args_in_sandbox(
    allowed_export_dir: &std::path::Path,
    args: &Value,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<TurntableArgs, AiError> {
    let filename = args
        .get("filename")
        .and_then(Value::as_str)
        .ok_or_else(|| AiError::InvalidArguments("missing 'filename'".into()))?;
    let is_workspace = active_workspace.is_some();
    let effective_dir = active_workspace
        .map(|ws| ws.root_dir.as_path())
        .unwrap_or(allowed_export_dir);
    let target_path = tessel_io::resolve_sandbox_file_path(effective_dir, filename, is_workspace)?;
    let width = parse_opt_u32_clamped(args, "width", 320, 64, 512)?;
    let height = parse_opt_u32_clamped(args, "height", 320, 64, 512)?;
    let frames = parse_opt_u32_clamped(args, "frames", 16, 4, 36)?;
    let fps = parse_opt_u32_clamped(args, "fps", 12, 2, 30)?;
    let preview = parse_opt_bool_default(args, "preview", true)?;
    let gif_quality = parse_opt_u32_clamped(args, "gif_quality", 85, 1, 100)? as u8;
    let gif_loop_count = parse_opt_u32_clamped(args, "gif_loop_count", 0, 0, 65535)? as u16;
    let clip_name = match args.get("clip_name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'clip_name' must be a string".into(),
            ))
        }
    };
    let clip_index = match args.get("clip_index") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments("'clip_index' must be a non-negative integer".into())
            })?;
            Some(
                usize::try_from(raw)
                    .map_err(|_| AiError::InvalidArguments("'clip_index' out of range".into()))?,
            )
        }
    };
    let camera = screenshot_camera(args)?;
    Ok(TurntableArgs {
        allowed_export_dir: effective_dir.to_path_buf(),
        target_path,
        is_workspace,
        workspace_root: active_workspace.map(|ws| ws.root_dir.clone()),
        width,
        height,
        frames,
        fps,
        preview,
        clip_name,
        clip_index,
        camera,
        gif_quality,
        gif_loop_count,
    })
}

/// Applies explicit non-null camera fields from `args` onto `base` without clobbering
/// unspecified properties.
pub fn apply_camera_overrides(
    mut cam: OrbitCamera,
    args: &serde_json::Value,
) -> Result<OrbitCamera, AiError> {
    let ov = parse_camera_override_fields(args)?;
    if let Some(target) = ov.target {
        cam.target = target;
    }
    if let Some(yaw) = ov.yaw {
        cam.yaw = yaw;
    }
    if let Some(pitch) = ov.pitch {
        cam.pitch = pitch;
    }
    if let Some(distance) = ov.distance {
        cam.set_distance(distance);
    }
    if ov.telephoto {
        cam.set_telephoto();
    }
    if let Some(fov_deg) = ov.fov_deg {
        cam.set_fov_degrees(fov_deg);
    }
    if let Some(ortho) = ov.orthographic {
        cam.set_orthographic(ortho);
    }
    Ok(cam)
}

/// Builds an [`OrbitCamera`] from screenshot arguments. Missing fields fall
/// back to a framing that suits ~1-4 unit subjects (closer than the GUI's
/// wide default).
pub fn screenshot_camera(args: &serde_json::Value) -> Result<OrbitCamera, AiError> {
    let mut cam = OrbitCamera::new();
    cam.set_distance(3.0);
    cam.target = glam::Vec3::new(0.0, 0.5, 0.0);
    apply_camera_overrides(cam, args)
}
