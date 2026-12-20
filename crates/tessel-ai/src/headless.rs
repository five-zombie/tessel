use base64::Engine as _;
use serde_json::{json, Value};
use tessel_core::SceneState;
use tessel_render::{
    compose_rgba_grid_2x2, encode_rgba_image, resize_rgba_image, ImageOutputFormat, OrbitCamera,
    PixelCamera2D, RenderError, ViewportRenderOptions, ViewportRenderer,
};

use crate::chunk_store::{
    ScreenshotChunkStore, DEFAULT_CHUNK_SIZE_BYTES, MAX_CHUNK_SIZE_BYTES, MIN_CHUNK_SIZE_BYTES,
};
use crate::error::AiError;

fn parse_opt_u32_clamped(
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

fn parse_opt_u32_strict(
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

fn parse_opt_bool_default(args: &Value, field: &str, default: bool) -> Result<bool, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be a boolean"
        ))),
    }
}

fn parse_opt_bool_opt(args: &Value, field: &str) -> Result<Option<bool>, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be a boolean"
        ))),
    }
}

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

fn parse_quality(args: &Value) -> Result<u8, AiError> {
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

fn parse_render_scale(args: &Value) -> Result<f32, AiError> {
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

fn parse_chunk_size(args: &Value) -> Result<usize, AiError> {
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

fn has_explicit_camera_override(args: &Value) -> bool {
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

/// Builds a `PixelCamera2D` fitted to the active pixel canvas (if in Pixel mode) so
/// headless screenshots capture full 4K canvases instead of a cropped corner.
fn pixel_camera_for_scene(scene: &SceneState, width: u32, height: u32) -> PixelCamera2D {
    let mut cam = PixelCamera2D::new();
    if scene.active_mode == tessel_core::AppMode::Pixel {
        cam.fit_active_canvas([width as f32, height as f32], scene);
    }
    cam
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

#[derive(Clone, Copy)]
struct OffscreenCaptureSpec<'a> {
    tool_name: &'a str,
    width: u32,
    height: u32,
    preview: bool,
    draft_mode: bool,
    already_synced: bool,
}

fn render_and_capture_rgba_with_fallback(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    cam: &OrbitCamera,
    spec: OffscreenCaptureSpec<'_>,
) -> Result<(u32, u32, Vec<u8>, bool), AiError> {
    render_and_capture_rgba_with_fallback_cancellable(
        viewport,
        device,
        queue,
        scene,
        cam,
        spec,
        || false,
    )
}

fn render_and_capture_rgba_with_fallback_cancellable<C: FnMut() -> bool>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    cam: &OrbitCamera,
    spec: OffscreenCaptureSpec<'_>,
    mut is_cancelled: C,
) -> Result<(u32, u32, Vec<u8>, bool), AiError> {
    if is_cancelled() {
        return Err(AiError::Timeout {
            tool: spec.tool_name.to_string(),
            timeout_secs: 0,
            hint: "Caller cancelled or timed out before GPU render started; retry with draft_mode=true or render_scale=0.5.".into(),
        });
    }
    let w = spec.width;
    let h = spec.height;
    let preview = spec.preview;
    let draft_mode = spec.draft_mode;
    let run_once = |vp: &mut ViewportRenderer, rw: u32, rh: u32, draft: bool, do_sync: bool| {
        let cam_2d = pixel_camera_for_scene(scene, rw, rh);
        vp.resize(device, rw, rh);
        if do_sync {
            vp.sync_scene_with_draft(device, queue, scene, None, None, draft);
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("tessel-offscreen-screenshot"),
        });
        vp.render_with_options(
            queue,
            &mut encoder,
            scene,
            cam,
            &cam_2d,
            1.0,
            ViewportRenderOptions {
                render_preview: preview,
                draft_mode: draft,
            },
            scene.light_azimuth,
            scene.light_elevation,
        );
        queue.submit(Some(encoder.finish()));
        vp.capture_rgba_bytes(device, queue)
    };

    let timeout_err = |dur: std::time::Duration, detail: &str| -> AiError {
        AiError::Timeout {
            tool: spec.tool_name.to_string(),
            timeout_secs: dur.as_secs().max(1),
            hint: format!(
                "{detail}; retry with draft_mode=true, render_scale=0.5, format='jpeg', quality=75, or smaller dimensions"
            ),
        }
    };

    match run_once(viewport, w, h, draft_mode, !spec.already_synced) {
        Ok((cw, ch, rgba)) => Ok((cw, ch, rgba, false)),
        Err(RenderError::ReadbackTimeout(dur)) => {
            if is_cancelled() {
                return Err(timeout_err(
                    dur,
                    "Caller cancelled or timed out before 0.5x draft fallback",
                ));
            }
            let hw = (w / 2).max(16);
            let hh = (h / 2).max(16);
            if draft_mode && hw == w && hh == h {
                return Err(timeout_err(
                    dur,
                    &format!("GPU readback timed out at minimum draft size ({w}x{h})"),
                ));
            }
            tracing::warn!(
                orig_w = w,
                orig_h = h,
                fallback_w = hw,
                fallback_h = hh,
                "Offscreen screenshot readback timed out; retrying at 0.5x draft resolution"
            );
            let (cw, ch, rgba) = run_once(viewport, hw, hh, true, true).map_err(|e| match e {
                RenderError::ReadbackTimeout(dur2) => timeout_err(
                    dur2,
                    &format!("GPU readback timed out after 0.5x draft fallback ({hw}x{hh})"),
                ),
                other => AiError::InvalidArguments(format!(
                    "viewport capture failed after 0.5x fallback ({hw}x{hh}): {other}"
                )),
            })?;
            Ok((cw, ch, rgba, true))
        }
        Err(e) => Err(AiError::InvalidArguments(format!(
            "viewport capture failed: {e}"
        ))),
    }
}

struct EncodedPayloadSpec<'a> {
    bytes: &'a [u8],
    width: u32,
    height: u32,
    format: ImageOutputFormat,
    summary_text: String,
    chunked: bool,
    chunk_size_bytes: usize,
    owner_workspace_id: Option<&'a str>,
}

fn finalize_encoded_mcp_content(
    spec: EncodedPayloadSpec<'_>,
    chunk_store: Option<&mut ScreenshotChunkStore>,
) -> Result<Value, AiError> {
    let EncodedPayloadSpec {
        bytes,
        width,
        height,
        format,
        summary_text,
        chunked,
        chunk_size_bytes,
        owner_workspace_id,
    } = spec;
    if chunked {
        let store = chunk_store.ok_or_else(|| {
            AiError::InvalidArguments(
                "chunked screenshot transfer requires an active MCP server chunk store".into(),
            )
        })?;
        let mut desc = store.insert_image_for_owner(
            bytes,
            format.mime_type(),
            format.label(),
            width,
            height,
            chunk_size_bytes,
            owner_workspace_id,
        )?;
        desc["summary"] = json!(summary_text);
        return Ok(json!([{ "type": "text", "text": desc.to_string() }]));
    }
    Ok(json!([
        { "type": "text", "text": summary_text },
        {
            "type": "image",
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
            "mimeType": format.mime_type()
        },
    ]))
}

fn finalize_encoded_mcp_content_locked(
    spec: EncodedPayloadSpec<'_>,
    chunk_store: Option<&std::sync::Mutex<ScreenshotChunkStore>>,
) -> Result<Value, AiError> {
    if spec.chunked {
        let mtx = chunk_store.ok_or_else(|| {
            AiError::InvalidArguments(
                "chunked screenshot transfer requires an active MCP server chunk store".into(),
            )
        })?;
        let mut guard = mtx.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        finalize_encoded_mcp_content(spec, Some(&mut guard))
    } else {
        finalize_encoded_mcp_content(spec, None)
    }
}

/// Renders a live-viewport preview PNG offscreen (for `tessel://viewport/preview` or GUI Export
/// Dialog screenshots) without blocking the GUI main thread.
#[allow(clippy::too_many_arguments)]
pub fn render_viewport_png_offscreen_cancellable<C: FnMut() -> bool>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    camera_3d: &OrbitCamera,
    camera_2d: &PixelCamera2D,
    width: u32,
    height: u32,
    pixels_per_point: f32,
    render_preview: bool,
    light_azimuth: f32,
    light_elevation: f32,
    mut is_cancelled: C,
) -> Result<Vec<u8>, AiError> {
    if is_cancelled() {
        return Err(AiError::Timeout {
            tool: "viewport_preview".into(),
            timeout_secs: 0,
            hint: "Caller cancelled or timed out before viewport preview render started.".into(),
        });
    }
    let w = width.clamp(16, 4096);
    let h = height.clamp(16, 4096);
    viewport.resize(device, w, h);
    viewport.sync_scene_with_draft(device, queue, scene, None, None, scene.draft_mode);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tessel-offscreen-preview"),
    });
    viewport.render_with_options(
        queue,
        &mut encoder,
        scene,
        camera_3d,
        camera_2d,
        pixels_per_point.max(0.5),
        ViewportRenderOptions {
            render_preview,
            draft_mode: scene.draft_mode,
        },
        light_azimuth,
        light_elevation,
    );
    queue.submit(Some(encoder.finish()));
    let (cw, ch, rgba) = viewport
        .capture_rgba_bytes(device, queue)
        .map_err(|e| match e {
            RenderError::ReadbackTimeout(dur) => AiError::Timeout {
                tool: "viewport_preview".into(),
                timeout_secs: dur.as_secs().max(1),
                hint: "Viewport GPU readback timed out; retry shortly.".into(),
            },
            other => AiError::RendererUnavailable(format!("viewport capture failed: {other}")),
        })?;
    if is_cancelled() {
        return Err(AiError::Timeout {
            tool: "viewport_preview".into(),
            timeout_secs: 0,
            hint: "Caller cancelled or timed out before PNG encoding.".into(),
        });
    }
    encode_rgba_image(cw, ch, &rgba, ImageOutputFormat::Png, 90)
        .map_err(|e| AiError::InvalidArguments(format!("viewport PNG encode failed: {e}")))
}

/// Renders `tessel://viewport/preview` offscreen and formats its MCP `resources/read` `result` object.
#[allow(clippy::too_many_arguments)]
pub fn render_viewport_preview_mcp_result_cancellable<C: FnMut() -> bool>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    camera_3d: &OrbitCamera,
    camera_2d: &PixelCamera2D,
    width: u32,
    height: u32,
    pixels_per_point: f32,
    render_preview: bool,
    light_azimuth: f32,
    light_elevation: f32,
    is_cancelled: C,
) -> Result<Value, AiError> {
    let png = render_viewport_png_offscreen_cancellable(
        viewport,
        device,
        queue,
        scene,
        camera_3d,
        camera_2d,
        width,
        height,
        pixels_per_point,
        render_preview,
        light_azimuth,
        light_elevation,
        is_cancelled,
    )?;
    Ok(json!({
        "contents": [{
            "uri": "tessel://viewport/preview",
            "mimeType": "image/png",
            "blob": base64::engine::general_purpose::STANDARD.encode(png)
        }]
    }))
}

/// Encodes raw RGBA bytes captured directly from the live GUI viewport framebuffer,
/// honoring requested `width`/`height`/`render_scale` (preserving aspect ratio when either
/// dimension is omitted), `format`/`quality`, and `chunked` transfer.
pub fn encode_live_framebuffer_mcp_content(
    src_w: u32,
    src_h: u32,
    src_rgba: &[u8],
    parsed: &ScreenshotArgs,
    chunk_store: Option<&mut ScreenshotChunkStore>,
) -> Result<Value, AiError> {
    encode_live_framebuffer_mcp_content_for_owner(src_w, src_h, src_rgba, parsed, chunk_store, None)
}

/// Workspace-scoped variant of [`encode_live_framebuffer_mcp_content`] tagging any chunked
/// screenshot job with `owner_workspace_id` (`SEC-01`).
pub fn encode_live_framebuffer_mcp_content_for_owner(
    src_w: u32,
    src_h: u32,
    src_rgba: &[u8],
    parsed: &ScreenshotArgs,
    chunk_store: Option<&mut ScreenshotChunkStore>,
    owner_workspace_id: Option<&str>,
) -> Result<Value, AiError> {
    let sw = src_w.max(1) as f32;
    let sh = src_h.max(1) as f32;
    let (target_w, target_h) = match (parsed.width_explicit, parsed.height_explicit) {
        (true, true) => (
            ((parsed.width as f32 * parsed.render_scale).round() as u32).clamp(16, 1024),
            ((parsed.height as f32 * parsed.render_scale).round() as u32).clamp(16, 1024),
        ),
        (true, false) => {
            let tw = ((parsed.width as f32 * parsed.render_scale).round() as u32).clamp(16, 1024);
            let th = ((tw as f32 * (sh / sw)).round() as u32).clamp(16, 1024);
            (tw, th)
        }
        (false, true) => {
            let th = ((parsed.height as f32 * parsed.render_scale).round() as u32).clamp(16, 1024);
            let tw = ((th as f32 * (sw / sh)).round() as u32).clamp(16, 1024);
            (tw, th)
        }
        (false, false) => {
            let raw_w = sw * parsed.render_scale;
            let raw_h = sh * parsed.render_scale;
            let down = (1024.0 / raw_w.max(raw_h)).min(1.0);
            let tw = ((raw_w * down).round() as u32).clamp(16, 1024);
            let th = ((raw_h * down).round() as u32).clamp(16, 1024);
            (tw, th)
        }
    };
    let rgba = resize_rgba_image(src_w, src_h, src_rgba, target_w, target_h)
        .map_err(|e| AiError::InvalidArguments(format!("live framebuffer resize failed: {e}")))?;
    let encoded = encode_rgba_image(target_w, target_h, &rgba, parsed.format, parsed.quality)
        .map_err(|e| AiError::InvalidArguments(format!("screenshot encode failed: {e}")))?;
    let fmt_upper = parsed.format.label().to_ascii_uppercase();
    let summary = format!(
        "viewport {target_w}x{target_h} sRGB {fmt_upper} (source=live_framebuffer, quality={})",
        parsed.quality
    );
    finalize_encoded_mcp_content(
        EncodedPayloadSpec {
            bytes: &encoded,
            width: target_w,
            height: target_h,
            format: parsed.format,
            summary_text: summary,
            chunked: parsed.chunked,
            chunk_size_bytes: parsed.chunk_size_bytes,
            owner_workspace_id,
        },
        chunk_store,
    )
}

/// Renders `scene` offscreen using any `wgpu::Device`/`Queue` + `ViewportRenderer` and returns
/// the MCP `content` array (text + image block, or chunked job descriptor).
pub fn render_screenshot_mcp_content(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
) -> Result<Value, AiError> {
    render_screenshot_mcp_content_with_options(viewport, device, queue, scene, args, None, None)
}

/// Extended version of [`render_screenshot_mcp_content`] supporting chunked transfer storage.
pub fn render_screenshot_mcp_content_with_store(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&mut ScreenshotChunkStore>,
) -> Result<Value, AiError> {
    render_screenshot_mcp_content_with_options(
        viewport,
        device,
        queue,
        scene,
        args,
        chunk_store,
        None,
    )
}

/// Extended version of [`render_screenshot_mcp_content`] supporting both chunked transfer storage
/// and an optional base camera override (e.g. the live GUI viewport camera when offscreen capture
/// is needed due to `preview` mismatch or a pending smooth camera transition).
pub fn render_screenshot_mcp_content_with_options(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&mut ScreenshotChunkStore>,
    base_camera_override: Option<OrbitCamera>,
) -> Result<Value, AiError> {
    render_screenshot_mcp_content_with_owner(
        viewport,
        device,
        queue,
        scene,
        args,
        chunk_store,
        base_camera_override,
        None,
    )
}

/// Workspace-scoped variant of [`render_screenshot_mcp_content_with_options`] tagging any chunked
/// screenshot job with `owner_workspace_id` (`SEC-01`).
#[allow(clippy::too_many_arguments)]
pub fn render_screenshot_mcp_content_with_owner(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&mut ScreenshotChunkStore>,
    base_camera_override: Option<OrbitCamera>,
    owner_workspace_id: Option<&str>,
) -> Result<Value, AiError> {
    let parsed = parse_screenshot_args(args)?;
    let effective_draft = parsed.effective_draft_mode(scene);
    let (w, h) = parsed.scaled_dimensions();
    let cam = resolve_screenshot_camera(scene, args, &parsed, base_camera_override)?;
    let (cw, ch, rgba, used_fallback) = render_and_capture_rgba_with_fallback(
        viewport,
        device,
        queue,
        scene,
        &cam,
        OffscreenCaptureSpec {
            tool_name: "viewport_screenshot",
            width: w,
            height: h,
            preview: parsed.preview,
            draft_mode: effective_draft,
            already_synced: false,
        },
    )?;
    let encoded = encode_rgba_image(cw, ch, &rgba, parsed.format, parsed.quality)
        .map_err(|e| AiError::InvalidArguments(format!("screenshot encode failed: {e}")))?;
    let fmt_upper = parsed.format.label().to_ascii_uppercase();
    let mut extras = Vec::new();
    if effective_draft {
        extras.push("draft_mode=true");
    }
    if used_fallback {
        extras.push("fallback_half_res=true");
    }
    if parsed.format == ImageOutputFormat::Webp {
        extras.push("webp=lossless");
    }
    let summary = if extras.is_empty() && parsed.format == ImageOutputFormat::Png {
        format!("viewport {cw}x{ch} sRGB PNG")
    } else {
        format!(
            "viewport {cw}x{ch} sRGB {fmt_upper} (quality={}, {})",
            parsed.quality,
            if extras.is_empty() {
                "source=offscreen".to_string()
            } else {
                extras.join(", ")
            }
        )
    };
    finalize_encoded_mcp_content(
        EncodedPayloadSpec {
            bytes: &encoded,
            width: cw,
            height: ch,
            format: parsed.format,
            summary_text: summary,
            chunked: parsed.chunked,
            chunk_size_bytes: parsed.chunk_size_bytes,
            owner_workspace_id,
        },
        chunk_store,
    )
}

/// Cancellable workspace-scoped variant of [`render_screenshot_mcp_content_with_owner`] that
/// acquires the `chunk_store` mutex strictly around chunk insertion (never across GPU rendering
/// or image encoding) and checks `is_cancelled` before GPU render, 0.5x fallback, and encoding.
#[allow(clippy::too_many_arguments)]
pub fn render_screenshot_mcp_content_cancellable_with_locked_store<C: FnMut() -> bool>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&std::sync::Mutex<ScreenshotChunkStore>>,
    base_camera_override: Option<OrbitCamera>,
    owner_workspace_id: Option<&str>,
    is_cancelled: C,
) -> Result<Value, AiError> {
    render_screenshot_mcp_content_with_progress_cancellable_with_locked_store(
        viewport,
        device,
        queue,
        scene,
        args,
        chunk_store,
        base_camera_override,
        owner_workspace_id,
        |_, _, _| {},
        is_cancelled,
    )
}

/// Progress-emitting, cancellable workspace-scoped variant of [`render_screenshot_mcp_content_with_owner`]
/// so Live HTTP SSE callers receive `notifications/progress` milestones during long screenshot renders.
#[allow(clippy::too_many_arguments)]
pub fn render_screenshot_mcp_content_with_progress_cancellable_with_locked_store<
    F: FnMut(usize, usize, &str),
    C: FnMut() -> bool,
>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&std::sync::Mutex<ScreenshotChunkStore>>,
    base_camera_override: Option<OrbitCamera>,
    owner_workspace_id: Option<&str>,
    mut on_progress: F,
    mut is_cancelled: C,
) -> Result<Value, AiError> {
    let parsed = parse_screenshot_args(args)?;
    let effective_draft = parsed.effective_draft_mode(scene);
    let (w, h) = parsed.scaled_dimensions();
    let cam = resolve_screenshot_camera(scene, args, &parsed, base_camera_override)?;
    on_progress(0, 2, "Rendering viewport screenshot...");
    let (cw, ch, rgba, used_fallback) = render_and_capture_rgba_with_fallback_cancellable(
        viewport,
        device,
        queue,
        scene,
        &cam,
        OffscreenCaptureSpec {
            tool_name: "viewport_screenshot",
            width: w,
            height: h,
            preview: parsed.preview,
            draft_mode: effective_draft,
            already_synced: false,
        },
        &mut is_cancelled,
    )?;
    if is_cancelled() {
        return Err(AiError::Timeout {
            tool: "viewport_screenshot".into(),
            timeout_secs: 0,
            hint: "Caller cancelled or timed out before screenshot encode; retry with draft_mode=true or render_scale=0.5.".into(),
        });
    }
    on_progress(
        1,
        2,
        if used_fallback {
            "Encoding 0.5x draft fallback screenshot..."
        } else {
            "Encoding viewport screenshot..."
        },
    );
    let encoded = encode_rgba_image(cw, ch, &rgba, parsed.format, parsed.quality)
        .map_err(|e| AiError::InvalidArguments(format!("screenshot encode failed: {e}")))?;
    let fmt_upper = parsed.format.label().to_ascii_uppercase();
    let mut extras = Vec::new();
    if effective_draft {
        extras.push("draft_mode=true");
    }
    if used_fallback {
        extras.push("fallback_half_res=true");
    }
    if parsed.format == ImageOutputFormat::Webp {
        extras.push("webp=lossless");
    }
    let summary = if extras.is_empty() && parsed.format == ImageOutputFormat::Png {
        format!("viewport {cw}x{ch} sRGB PNG")
    } else {
        format!(
            "viewport {cw}x{ch} sRGB {fmt_upper} (quality={}, {})",
            parsed.quality,
            if extras.is_empty() {
                "source=offscreen".to_string()
            } else {
                extras.join(", ")
            }
        )
    };
    let out = finalize_encoded_mcp_content_locked(
        EncodedPayloadSpec {
            bytes: &encoded,
            width: cw,
            height: ch,
            format: parsed.format,
            summary_text: summary,
            chunked: parsed.chunked,
            chunk_size_bytes: parsed.chunk_size_bytes,
            owner_workspace_id,
        },
        chunk_store,
    )?;
    on_progress(2, 2, "Completed");
    Ok(out)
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
        views,
    })
}

/// Renders a 2×2 multi-angle contact sheet (`viewport_screenshot_grid`).
#[allow(clippy::too_many_arguments)]
pub fn render_screenshot_grid_mcp_content<F>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&mut ScreenshotChunkStore>,
    on_progress: F,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
{
    render_screenshot_grid_mcp_content_cancellable(
        viewport,
        device,
        queue,
        scene,
        args,
        chunk_store,
        on_progress,
        || false,
    )
}

/// Cancellable variant of [`render_screenshot_grid_mcp_content`] that stops between views when
/// `is_cancelled()` returns `true` (e.g. caller timed out or disconnected).
#[allow(clippy::too_many_arguments)]
pub fn render_screenshot_grid_mcp_content_cancellable<F, C>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&mut ScreenshotChunkStore>,
    on_progress: F,
    is_cancelled: C,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
    C: FnMut() -> bool,
{
    render_screenshot_grid_mcp_content_cancellable_for_owner(
        viewport,
        device,
        queue,
        scene,
        args,
        chunk_store,
        None,
        on_progress,
        is_cancelled,
    )
}

/// Workspace-scoped cancellable variant of [`render_screenshot_grid_mcp_content`] tagging any
/// chunked job with `owner_workspace_id` (`SEC-01`).
#[allow(clippy::too_many_arguments)]
pub fn render_screenshot_grid_mcp_content_cancellable_for_owner<F, C>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&mut ScreenshotChunkStore>,
    owner_workspace_id: Option<&str>,
    mut on_progress: F,
    mut is_cancelled: C,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
    C: FnMut() -> bool,
{
    let parsed = parse_screenshot_grid_args(scene, args)?;
    let rw = ((parsed.cell_width as f32 * parsed.render_scale).round() as u32).clamp(32, 512);
    let rh = ((parsed.cell_height as f32 * parsed.render_scale).round() as u32).clamp(32, 512);
    let total = parsed.views.len();
    let mut cells = Vec::with_capacity(total);
    let mut labels = Vec::with_capacity(total);
    let mut any_fallback = false;
    let mut effective_w = rw;
    let mut effective_h = rh;
    let mut effective_draft = parsed.draft_mode;

    // Sync scene GPU buffers ONCE for all views (re-synced only if 0.5x draft fallback latches).
    viewport.sync_scene_with_draft(device, queue, scene, None, None, effective_draft);

    for (idx, view) in parsed.views.iter().enumerate() {
        if is_cancelled() {
            return Err(AiError::Timeout {
                tool: "viewport_screenshot_grid".into(),
                timeout_secs: 0,
                hint: "Caller cancelled or timed out before grid render finished; retry with draft_mode=true or render_scale=0.5.".into(),
            });
        }
        on_progress(idx, total, &format!("Rendering grid view '{}'", view.label));
        let (cw, ch, rgba, fb) = render_and_capture_rgba_with_fallback(
            viewport,
            device,
            queue,
            scene,
            &view.camera,
            OffscreenCaptureSpec {
                tool_name: "viewport_screenshot_grid",
                width: effective_w,
                height: effective_h,
                preview: parsed.preview,
                draft_mode: effective_draft,
                already_synced: true,
            },
        )?;
        if fb {
            any_fallback = true;
            effective_draft = true;
            effective_w = (effective_w / 2).max(16);
            effective_h = (effective_h / 2).max(16);
        }
        cells.push((cw, ch, rgba));
        labels.push(view.label.clone());
        on_progress(
            idx + 1,
            total,
            &format!("Completed grid view '{}'", view.label),
        );
    }

    let (grid_w, grid_h, grid_rgba) = compose_rgba_grid_2x2(&cells, rw, rh)
        .map_err(|e| AiError::InvalidArguments(format!("contact sheet compose failed: {e}")))?;
    let encoded = encode_rgba_image(grid_w, grid_h, &grid_rgba, parsed.format, parsed.quality)
        .map_err(|e| AiError::InvalidArguments(format!("contact sheet encode failed: {e}")))?;
    let summary = json!({
        "ok": true,
        "kind": "viewport_screenshot_grid",
        "width": grid_w,
        "height": grid_h,
        "cell_width": rw,
        "cell_height": rh,
        "format": parsed.format.label(),
        "quality": parsed.quality,
        "draft_mode": effective_draft,
        "fallback_half_res": any_fallback,
        "layout": ["top_left", "top_right", "bottom_left", "bottom_right"],
        "views": labels
    })
    .to_string();
    finalize_encoded_mcp_content(
        EncodedPayloadSpec {
            bytes: &encoded,
            width: grid_w,
            height: grid_h,
            format: parsed.format,
            summary_text: summary,
            chunked: parsed.chunked,
            chunk_size_bytes: parsed.chunk_size_bytes,
            owner_workspace_id,
        },
        chunk_store,
    )
}

/// Cancellable workspace-scoped variant of [`render_screenshot_grid_mcp_content_cancellable_for_owner`]
/// that acquires the `chunk_store` mutex strictly around chunk insertion (never across GPU render
/// or image encoding) and propagates `is_cancelled` through 0.5x fallbacks and encoding.
#[allow(clippy::too_many_arguments)]
pub fn render_screenshot_grid_mcp_content_cancellable_with_locked_store<F, C>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    args: &Value,
    chunk_store: Option<&std::sync::Mutex<ScreenshotChunkStore>>,
    owner_workspace_id: Option<&str>,
    mut on_progress: F,
    mut is_cancelled: C,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
    C: FnMut() -> bool,
{
    let parsed = parse_screenshot_grid_args(scene, args)?;
    let rw = ((parsed.cell_width as f32 * parsed.render_scale).round() as u32).clamp(32, 512);
    let rh = ((parsed.cell_height as f32 * parsed.render_scale).round() as u32).clamp(32, 512);
    let total = parsed.views.len();
    let mut cells = Vec::with_capacity(total);
    let mut labels = Vec::with_capacity(total);
    let mut any_fallback = false;
    let mut effective_w = rw;
    let mut effective_h = rh;
    let mut effective_draft = parsed.draft_mode;

    if is_cancelled() {
        return Err(AiError::Timeout {
            tool: "viewport_screenshot_grid".into(),
            timeout_secs: 0,
            hint: "Caller cancelled or timed out before grid render started; retry with draft_mode=true or render_scale=0.5.".into(),
        });
    }

    viewport.sync_scene_with_draft(device, queue, scene, None, None, effective_draft);

    for (idx, view) in parsed.views.iter().enumerate() {
        if is_cancelled() {
            return Err(AiError::Timeout {
                tool: "viewport_screenshot_grid".into(),
                timeout_secs: 0,
                hint: "Caller cancelled or timed out before grid render finished; retry with draft_mode=true or render_scale=0.5.".into(),
            });
        }
        on_progress(idx, total, &format!("Rendering grid view '{}'", view.label));
        let (cw, ch, rgba, fb) = render_and_capture_rgba_with_fallback_cancellable(
            viewport,
            device,
            queue,
            scene,
            &view.camera,
            OffscreenCaptureSpec {
                tool_name: "viewport_screenshot_grid",
                width: effective_w,
                height: effective_h,
                preview: parsed.preview,
                draft_mode: effective_draft,
                already_synced: true,
            },
            &mut is_cancelled,
        )?;
        if fb {
            any_fallback = true;
            effective_draft = true;
            effective_w = (effective_w / 2).max(16);
            effective_h = (effective_h / 2).max(16);
        }
        cells.push((cw, ch, rgba));
        labels.push(view.label.clone());
        on_progress(
            idx + 1,
            total,
            &format!("Completed grid view '{}'", view.label),
        );
    }

    if is_cancelled() {
        return Err(AiError::Timeout {
            tool: "viewport_screenshot_grid".into(),
            timeout_secs: 0,
            hint: "Caller cancelled or timed out before grid encode; retry with draft_mode=true or render_scale=0.5.".into(),
        });
    }

    let (grid_w, grid_h, grid_rgba) = compose_rgba_grid_2x2(&cells, rw, rh)
        .map_err(|e| AiError::InvalidArguments(format!("contact sheet compose failed: {e}")))?;
    let encoded = encode_rgba_image(grid_w, grid_h, &grid_rgba, parsed.format, parsed.quality)
        .map_err(|e| AiError::InvalidArguments(format!("contact sheet encode failed: {e}")))?;
    let summary = json!({
        "ok": true,
        "kind": "viewport_screenshot_grid",
        "width": grid_w,
        "height": grid_h,
        "cell_width": rw,
        "cell_height": rh,
        "format": parsed.format.label(),
        "quality": parsed.quality,
        "draft_mode": effective_draft,
        "fallback_half_res": any_fallback,
        "layout": ["top_left", "top_right", "bottom_left", "bottom_right"],
        "views": labels
    })
    .to_string();
    finalize_encoded_mcp_content_locked(
        EncodedPayloadSpec {
            bytes: &encoded,
            width: grid_w,
            height: grid_h,
            format: parsed.format,
            summary_text: summary,
            chunked: parsed.chunked,
            chunk_size_bytes: parsed.chunk_size_bytes,
            owner_workspace_id,
        },
        chunk_store,
    )
}

/// Sanitize a bookmark name into a safe filename stem (ASCII alphanumeric + `_`/`-`).
fn sanitize_bookmark_stem(name: &str) -> String {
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

const MAX_BOOKMARKS_PER_BATCH: usize = 16;
const MAX_INLINE_BOOKMARK_IMAGES: usize = 4;
const MAX_INLINE_BOOKMARK_IMAGE_BYTES: usize = 8 * 1024 * 1024;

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

/// Batch-renders saved `scene.camera_bookmarks` (`viewport_render_bookmarks`).
#[allow(clippy::too_many_arguments)]
pub fn render_bookmarks_mcp_content<F>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    allowed_export_dir: &std::path::Path,
    args: &Value,
    on_progress: F,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
{
    render_bookmarks_mcp_content_cancellable_in_sandbox(
        viewport,
        device,
        queue,
        scene,
        allowed_export_dir,
        args,
        None,
        on_progress,
        || false,
    )
}

/// Cancellable variant of [`render_bookmarks_mcp_content`].
#[allow(clippy::too_many_arguments)]
pub fn render_bookmarks_mcp_content_cancellable<F, C>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    allowed_export_dir: &std::path::Path,
    args: &Value,
    on_progress: F,
    is_cancelled: C,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
    C: FnMut() -> bool,
{
    render_bookmarks_mcp_content_cancellable_in_sandbox(
        viewport,
        device,
        queue,
        scene,
        allowed_export_dir,
        args,
        None,
        on_progress,
        is_cancelled,
    )
}

/// Workspace-scoped cancellable variant of [`render_bookmarks_mcp_content`] that uses atomic
/// symlink-safe sandbox writes and scrubs host root paths when `active_workspace` is `Some`.
#[allow(clippy::too_many_arguments)]
pub fn render_bookmarks_mcp_content_cancellable_in_sandbox<F, C>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    allowed_export_dir: &std::path::Path,
    args: &Value,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    mut on_progress: F,
    mut is_cancelled: C,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
    C: FnMut() -> bool,
{
    let is_ws = active_workspace.is_some();
    let effective_dir = active_workspace
        .map(|ws| ws.root_dir.as_path())
        .unwrap_or(allowed_export_dir);
    let parsed = parse_render_bookmarks_args_in_sandbox(scene, effective_dir, args, is_ws)?;
    let rw = ((parsed.width as f32 * parsed.render_scale).round() as u32).clamp(16, 1024);
    let rh = ((parsed.height as f32 * parsed.render_scale).round() as u32).clamp(16, 1024);
    let total = parsed.items.len();
    let mut entries = Vec::with_capacity(total);
    let mut image_blocks: Vec<Value> = Vec::new();
    let mut inline_bytes_total: usize = 0;
    let mut effective_w = rw;
    let mut effective_h = rh;
    let mut effective_draft = parsed.draft_mode;

    // Sync scene GPU buffers ONCE across all bookmarks.
    viewport.sync_scene_with_draft(device, queue, scene, None, None, effective_draft);

    for (idx, item) in parsed.items.iter().enumerate() {
        if is_cancelled() {
            return Err(AiError::Timeout {
                tool: "viewport_render_bookmarks".into(),
                timeout_secs: 0,
                hint: "Caller cancelled or timed out before bookmark batch finished; pass prefix, reduce bookmark count, or use draft_mode=true.".into(),
            });
        }
        on_progress(idx, total, &format!("Rendering bookmark '{}'", item.name));
        let (cw, ch, rgba, used_fallback) = render_and_capture_rgba_with_fallback(
            viewport,
            device,
            queue,
            scene,
            &item.camera,
            OffscreenCaptureSpec {
                tool_name: "viewport_render_bookmarks",
                width: effective_w,
                height: effective_h,
                preview: parsed.preview,
                draft_mode: effective_draft,
                already_synced: true,
            },
        )?;
        if used_fallback {
            effective_draft = true;
            effective_w = (effective_w / 2).max(16);
            effective_h = (effective_h / 2).max(16);
        }
        let encoded = encode_rgba_image(cw, ch, &rgba, parsed.format, parsed.quality)
            .map_err(|e| AiError::InvalidArguments(format!("bookmark encode failed: {e}")))?;

        let mut output_path_str: Option<String> = None;
        if let Some(ref target) = item.output_path {
            tessel_io::write_sandbox_bytes_atomic(effective_dir, target, &encoded, is_ws)?;
            output_path_str = Some(match active_workspace {
                Some(ws) => crate::mcp::workspace::rel_display(&ws.root_dir, target),
                None => target.display().to_string(),
            });
        }

        if parsed.include_images {
            inline_bytes_total = inline_bytes_total.saturating_add(encoded.len());
            if inline_bytes_total > MAX_INLINE_BOOKMARK_IMAGE_BYTES {
                return Err(AiError::InvalidArguments(format!(
                    "combined inline bookmark images exceed {MAX_INLINE_BOOKMARK_IMAGE_BYTES} bytes; use format='jpeg', lower resolution, or pass 'prefix' with include_images=false"
                )));
            }
            image_blocks.push(json!({
                "type": "image",
                "data": base64::engine::general_purpose::STANDARD.encode(&encoded),
                "mimeType": parsed.format.mime_type()
            }));
        }

        entries.push(json!({
            "name": item.name,
            "width": cw,
            "height": ch,
            "bytes": encoded.len(),
            "format": parsed.format.label(),
            "fallback_half_res": used_fallback,
            "output_path": output_path_str
        }));
        on_progress(
            idx + 1,
            total,
            &format!("Rendered bookmark '{}'", item.name),
        );
    }

    let summary = json!({
        "ok": true,
        "rendered_count": entries.len(),
        "format": parsed.format.label(),
        "quality": parsed.quality,
        "include_images": parsed.include_images,
        "bookmarks": entries
    });
    let mut content = vec![json!({ "type": "text", "text": summary.to_string() })];
    content.extend(image_blocks);
    Ok(Value::Array(content))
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

/// Renders a 360-degree animated turntable `.gif` offscreen and writes it to `parsed.target_path`.
pub fn render_turntable_gif_with_renderer(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    parsed: &TurntableArgs,
) -> Result<Value, AiError> {
    render_turntable_gif_with_progress(viewport, device, queue, scene, parsed, |_, _, _| {})
}

/// Renders a 360-degree animated turntable `.gif` offscreen while emitting per-frame progress updates.
pub fn render_turntable_gif_with_progress<F>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    parsed: &TurntableArgs,
    on_progress: F,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
{
    render_turntable_gif_with_progress_cancellable(
        viewport,
        device,
        queue,
        scene,
        parsed,
        on_progress,
        || false,
    )
}

/// Cancellable variant of [`render_turntable_gif_with_progress`].
#[allow(clippy::too_many_arguments)]
pub fn render_turntable_gif_with_progress_cancellable<F, C>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    parsed: &TurntableArgs,
    mut on_progress: F,
    mut is_cancelled: C,
) -> Result<Value, AiError>
where
    F: FnMut(usize, usize, &str),
    C: FnMut() -> bool,
{
    let mut work_scene = scene.clone();
    let active_clip_duration: Option<f32> = work_scene.character_rig.as_mut().and_then(|rig| {
        if let Some(ci) = parsed.clip_index {
            if ci < rig.animations.len() {
                rig.active_animation = ci;
                return Some(rig.animations[ci].duration_secs);
            }
            return None;
        }
        if let Some(ref cname) = parsed.clip_name {
            let idx = rig.animations.iter().position(|c| c.name == *cname)?;
            rig.active_animation = idx;
            return Some(rig.animations[idx].duration_secs);
        }
        if !rig.clip_layers.is_empty() {
            let dur = rig
                .clip_layers
                .iter()
                .filter_map(|l| rig.animations.get(l.clip_index).map(|c| c.duration_secs))
                .fold(0.0_f32, f32::max);
            if dur > 0.0 {
                return Some(dur);
            }
        }
        None
    });

    viewport.resize(device, parsed.width, parsed.height);
    let mut gif_bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(
            &mut gif_bytes,
            parsed.width as u16,
            parsed.height as u16,
            &[],
        )
        .map_err(|e| AiError::InvalidArguments(format!("gif encoder init failed: {e}")))?;
        let repeat = if parsed.gif_loop_count == 0 {
            gif::Repeat::Infinite
        } else {
            gif::Repeat::Finite(parsed.gif_loop_count)
        };
        encoder
            .set_repeat(repeat)
            .map_err(|e| AiError::InvalidArguments(format!("gif repeat failed: {e}")))?;

        let delay_cs = (100 / parsed.fps).max(3) as u16;
        // Map user quality 1..=100 -> NeuQuant speed 30..=1 (higher quality = slower/more accurate)
        let q = parsed.gif_quality.clamp(1, 100);
        let speed = (30 - ((u32::from(q) - 1) * 29 / 99)) as i32;
        let base_yaw = parsed.camera.yaw;
        let total_frames = parsed.frames as usize;
        for i in 0..parsed.frames {
            if is_cancelled() {
                return Err(AiError::Timeout {
                    tool: "viewport_render_turntable_gif".into(),
                    timeout_secs: 0,
                    hint: "Caller cancelled or timed out before turntable GIF finished; reduce frames or dimensions and retry.".into(),
                });
            }
            on_progress(
                i as usize,
                total_frames,
                &format!("Rendering turntable frame {}/{total_frames}", i + 1),
            );
            let frac = i as f32 / parsed.frames as f32;
            let mut cam = parsed.camera;
            cam.yaw = base_yaw + frac * std::f32::consts::TAU;
            if let Some(dur) = active_clip_duration {
                if let Some(rig) = work_scene.character_rig.as_mut() {
                    rig.playback_time = frac * dur;
                    rig.apply_active_animation();
                    work_scene.mark_modified();
                }
            }
            viewport.sync_scene(device, queue, &work_scene, None, None);
            work_scene.dirty_viewport = false;
            let mut cmd = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tessel-turntable-frame"),
            });
            let cam_2d = pixel_camera_for_scene(&work_scene, parsed.width, parsed.height);
            viewport.render(
                queue,
                &mut cmd,
                &work_scene,
                &cam,
                &cam_2d,
                1.0,
                parsed.preview,
            );
            queue.submit(Some(cmd.finish()));
            let (w, h, mut rgba) =
                viewport
                    .capture_rgba_bytes(device, queue)
                    .map_err(|e| match e {
                        RenderError::ReadbackTimeout(dur) => AiError::Timeout {
                            tool: "viewport_render_turntable_gif".into(),
                            timeout_secs: dur.as_secs().max(1),
                            hint: "Reduce frames (e.g. 8-12) or width/height (e.g. 256) and retry."
                                .into(),
                        },
                        other => {
                            AiError::InvalidArguments(format!("turntable capture failed: {other}"))
                        }
                    })?;
            let mut frame = gif::Frame::from_rgba_speed(w as u16, h as u16, &mut rgba, speed);
            frame.delay = delay_cs;
            encoder
                .write_frame(&frame)
                .map_err(|e| AiError::InvalidArguments(format!("gif frame encode failed: {e}")))?;
            on_progress(
                (i + 1) as usize,
                total_frames,
                &format!("Encoded turntable frame {}/{total_frames}", i + 1),
            );
        }
    }

    let size = gif_bytes.len();
    tessel_io::write_sandbox_bytes_atomic(
        &parsed.allowed_export_dir,
        &parsed.target_path,
        &gif_bytes,
        parsed.is_workspace,
    )?;
    let out_path = match parsed.workspace_root.as_deref() {
        Some(ws_root) => crate::mcp::workspace::rel_display(ws_root, &parsed.target_path),
        None => parsed.target_path.display().to_string(),
    };
    Ok(json!({
        "ok": true,
        "output_path": out_path,
        "file_size_bytes": size,
        "width": parsed.width,
        "height": parsed.height,
        "frames": parsed.frames,
        "fps": parsed.fps
    }))
}

impl HeadlessRenderer {
    /// Renders a 360-degree animated turntable `.gif` using this headless GPU context.
    pub fn render_turntable_gif(
        &mut self,
        scene: &SceneState,
        parsed: &TurntableArgs,
    ) -> Result<Value, AiError> {
        render_turntable_gif_with_renderer(
            &mut self.viewport,
            &self.device,
            &self.queue,
            scene,
            parsed,
        )
    }

    /// Renders a single screenshot (supporting PNG/JPEG/WebP, quality, render_scale, draft_mode,
    /// bookmark_name, 0.5x fallback, and chunked transfer) using this headless GPU context.
    pub fn render_screenshot_content(
        &mut self,
        scene: &SceneState,
        args: &Value,
        chunk_store: Option<&mut ScreenshotChunkStore>,
    ) -> Result<Value, AiError> {
        self.render_screenshot_content_for_owner(scene, args, chunk_store, None)
    }

    /// Workspace-scoped variant of [`Self::render_screenshot_content`] (`SEC-01`).
    pub fn render_screenshot_content_for_owner(
        &mut self,
        scene: &SceneState,
        args: &Value,
        chunk_store: Option<&mut ScreenshotChunkStore>,
        owner_workspace_id: Option<&str>,
    ) -> Result<Value, AiError> {
        render_screenshot_mcp_content_with_owner(
            &mut self.viewport,
            &self.device,
            &self.queue,
            scene,
            args,
            chunk_store,
            None,
            owner_workspace_id,
        )
    }

    /// Renders a 2×2 multi-angle contact sheet using this headless GPU context.
    pub fn render_screenshot_grid_content(
        &mut self,
        scene: &SceneState,
        args: &Value,
        chunk_store: Option<&mut ScreenshotChunkStore>,
    ) -> Result<Value, AiError> {
        self.render_screenshot_grid_content_for_owner(scene, args, chunk_store, None)
    }

    /// Workspace-scoped variant of [`Self::render_screenshot_grid_content`] (`SEC-01`).
    pub fn render_screenshot_grid_content_for_owner(
        &mut self,
        scene: &SceneState,
        args: &Value,
        chunk_store: Option<&mut ScreenshotChunkStore>,
        owner_workspace_id: Option<&str>,
    ) -> Result<Value, AiError> {
        render_screenshot_grid_mcp_content_cancellable_for_owner(
            &mut self.viewport,
            &self.device,
            &self.queue,
            scene,
            args,
            chunk_store,
            owner_workspace_id,
            |_, _, _| {},
            || false,
        )
    }

    /// Batch-renders saved camera bookmarks using this headless GPU context.
    pub fn render_bookmarks_content(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &std::path::Path,
        args: &Value,
    ) -> Result<Value, AiError> {
        self.render_bookmarks_content_in_sandbox(scene, allowed_export_dir, args, None)
    }

    /// Workspace-scoped variant of [`Self::render_bookmarks_content`] (`SEC-02`, `SEC-05`, `SEC-07`).
    pub fn render_bookmarks_content_in_sandbox(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &std::path::Path,
        args: &Value,
        active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError> {
        render_bookmarks_mcp_content_cancellable_in_sandbox(
            &mut self.viewport,
            &self.device,
            &self.queue,
            scene,
            allowed_export_dir,
            args,
            active_workspace,
            |_, _, _| {},
            || false,
        )
    }
}

/// Owned headless GPU context for agent screenshots. Created lazily on the
/// first `viewport_screenshot` call so servers without a GPU keep working
/// for every other tool.
pub struct HeadlessRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    viewport: ViewportRenderer,
}

impl HeadlessRenderer {
    pub fn new(width: u32, height: u32) -> Result<Self, AiError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(
            &wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            },
        ))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| {
            AiError::InvalidArguments(
                "viewport_screenshot needs a GPU adapter (none found; software GL like lavapipe also works)".into(),
            )
        })?;
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("tessel-headless-mcp"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::default(),
            },
            None,
        ))
        .map_err(|e| AiError::InvalidArguments(format!("GPU device request failed: {e}")))?;
        let viewport = ViewportRenderer::new(&device, width.max(16), height.max(16));
        Ok(Self {
            device,
            queue,
            viewport,
        })
    }

    /// Renders `scene` from `cam` into PNG bytes (sRGB, unpremultiplied RGBA).
    pub fn render_png(
        &mut self,
        scene: &SceneState,
        cam: &OrbitCamera,
        width: u32,
        height: u32,
        render_preview: bool,
    ) -> Result<Vec<u8>, AiError> {
        let w = width.clamp(16, 1024);
        let h = height.clamp(16, 1024);
        self.viewport.resize(&self.device, w, h);
        self.viewport
            .sync_scene(&self.device, &self.queue, scene, None, None);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("tessel-headless-frame"),
            });
        let cam_2d = pixel_camera_for_scene(scene, w, h);
        self.viewport.render(
            &self.queue,
            &mut encoder,
            scene,
            cam,
            &cam_2d,
            1.0,
            render_preview,
        );
        self.queue.submit(Some(encoder.finish()));
        self.viewport
            .capture_png_bytes(&self.device, &self.queue)
            .map_err(|e| AiError::InvalidArguments(format!("viewport capture failed: {e}")))
    }
}

/// Applies explicit non-null camera fields from `args` onto `base` without clobbering
/// unspecified properties.
pub fn apply_camera_overrides(
    mut cam: OrbitCamera,
    args: &serde_json::Value,
) -> Result<OrbitCamera, AiError> {
    if let Some(t) = args.get("target").filter(|v| !v.is_null()) {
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
        cam.target = v;
    }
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
    if let Some(yaw_deg) = num("yaw_deg")? {
        cam.yaw = yaw_deg.to_radians();
    } else if let Some(yaw) = num("yaw")? {
        cam.yaw = yaw;
    }
    if let Some(pitch_deg) = num("pitch_deg")? {
        cam.pitch = pitch_deg.to_radians().clamp(-1.52, 1.52);
    } else if let Some(pitch) = num("pitch")? {
        cam.pitch = pitch.clamp(-1.52, 1.52);
    }
    if let Some(distance) = num("distance")? {
        if distance <= 0.0 {
            return Err(AiError::InvalidArguments(
                "screenshot 'distance' must be > 0".into(),
            ));
        }
        cam.set_distance(distance);
    }
    if parse_opt_bool_default(args, "telephoto", false)? {
        cam.set_telephoto();
    }
    if let Some(fov_deg) = num("fov_deg")? {
        if !(15.0..=110.0).contains(&fov_deg) {
            return Err(AiError::InvalidArguments(
                "screenshot 'fov_deg' must be in 15.0..=110.0".into(),
            ));
        }
        cam.set_fov_degrees(fov_deg);
    }
    if let Some(ortho) = parse_opt_bool_opt(args, "orthographic")? {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_camera_defaults_frame_small_subjects() {
        let cam = screenshot_camera(&serde_json::json!({})).unwrap();
        assert!((cam.distance - 3.0).abs() < 1e-6);
        assert_eq!(cam.target, glam::Vec3::new(0.0, 0.5, 0.0));
    }

    #[test]
    fn screenshot_camera_honors_and_clamps_args() {
        let cam = screenshot_camera(&serde_json::json!({
            "target": [1.0, 2.0, 3.0],
            "yaw": 1.0,
            "pitch": 99.0,
            "distance": 0.1,
        }))
        .unwrap();
        assert_eq!(cam.target, glam::Vec3::new(1.0, 2.0, 3.0));
        assert!((cam.yaw - 1.0).abs() < 1e-6);
        assert!((cam.pitch - 1.52).abs() < 1e-4, "pitch clamps");
        assert!((cam.distance - 0.25).abs() < 1e-6, "distance clamps to min");

        let cam_deg = screenshot_camera(&serde_json::json!({
            "yaw_deg": 45.0,
            "pitch_deg": 30.0,
            "telephoto": true,
        }))
        .unwrap();
        assert!((cam_deg.yaw - 45.0_f32.to_radians()).abs() < 1e-5);
        assert!((cam_deg.pitch - 30.0_f32.to_radians()).abs() < 1e-5);
        assert!(!cam_deg.orthographic);
        assert!((cam_deg.fov_y_radians.to_degrees() - 22.0).abs() < 1e-4);

        let cam_ortho = screenshot_camera(&serde_json::json!({
            "orthographic": true,
        }))
        .unwrap();
        assert!(cam_ortho.orthographic);
    }

    #[test]
    fn screenshot_camera_rejects_bad_input() {
        for bad in [
            serde_json::json!({ "target": [0.0, 0.0] }),
            serde_json::json!({ "target": ["x", 0.0, 0.0] }),
            serde_json::json!({ "target": [0.0, 0.0, f64::NAN] }),
            serde_json::json!({ "distance": -2.0 }),
            serde_json::json!({ "distance": 0.0 }),
            serde_json::json!({ "fov_deg": 5.0 }),
            serde_json::json!({ "fov_deg": 140.0 }),
        ] {
            assert!(screenshot_camera(&bad).is_err(), "should reject {bad}");
        }
        let wide = screenshot_camera(&serde_json::json!({ "fov_deg": 75.0 })).unwrap();
        assert!((wide.fov_y_radians.to_degrees() - 75.0).abs() < 1e-3);
    }

    #[test]
    fn parse_turntable_args_clamps_and_blocks_traversal() {
        let dir = std::env::temp_dir();
        assert!(parse_turntable_args(&dir, &json!({ "filename": "../escape.gif" })).is_err());
        assert!(parse_turntable_args(&dir, &json!({})).is_err());

        let ok = parse_turntable_args(
            &dir,
            &json!({
                "filename": "spin.gif",
                "width": 9999,
                "height": 10,
                "frames": 100,
                "fps": 1,
                "clip_name": "Walk"
            }),
        )
        .unwrap();
        assert_eq!(ok.width, 512);
        assert_eq!(ok.height, 64);
        assert_eq!(ok.frames, 36);
        assert_eq!(ok.fps, 2);
        assert_eq!(ok.clip_name.as_deref(), Some("Walk"));
    }

    #[test]
    fn live_framebuffer_preserves_aspect_and_grid_honors_telephoto_and_bookmarks_prevalidate() {
        // 1. Live framebuffer 1920x1080 with omitted width/height scales uniformly to 1024x576
        let src = [40u8, 80, 120, 255].repeat(160 * 90);
        let parsed = parse_screenshot_args(&json!({ "width": 80 })).unwrap();
        let content = encode_live_framebuffer_mcp_content(160, 90, &src, &parsed, None).unwrap();
        let text = content[0]["text"].as_str().unwrap();
        assert!(
            text.contains("80x45"),
            "omitted height must preserve 16:9 aspect ratio, got: {text}"
        );

        // 2. Strict bounds reject out-of-range screenshot/chunk params
        assert!(parse_screenshot_args(&json!({ "width": 9999 })).is_err());
        assert!(parse_screenshot_args(&json!({ "chunk_size_bytes": 0 })).is_err());
        assert!(parse_screenshot_args(&json!({ "chunk_size_bytes": 100 })).is_err());

        // 3. Grid per-view telephoto: true must not be clobbered by base fov_deg
        let scene = SceneState::new();
        let grid = parse_screenshot_grid_args(
            &scene,
            &json!({
                "views": [
                    { "label": "tele", "telephoto": true, "yaw_deg": 15.0 }
                ]
            }),
        )
        .unwrap();
        assert!((grid.views[0].camera.fov_y_radians.to_degrees() - 22.0).abs() < 1e-3);

        // 4. Bookmark pose applies first, then explicit distance/fov overrides apply on top
        let mut bm_scene = SceneState::new();
        bm_scene.camera_bookmarks.push(tessel_core::CameraBookmark {
            name: "Hero:Front".into(),
            target: [1.0, 2.0, 3.0],
            yaw: 0.5,
            pitch: 0.2,
            distance: 5.0,
        });
        bm_scene.camera_bookmarks.push(tessel_core::CameraBookmark {
            name: "Hero/Front".into(),
            target: [0.0, 1.0, 0.0],
            yaw: 1.0,
            pitch: 0.3,
            distance: 4.0,
        });
        let args = json!({ "bookmark_name": "Hero:Front", "distance": 9.0, "fov_deg": 35.0 });
        let parsed_bm = parse_screenshot_args(&args).unwrap();
        let cam = resolve_screenshot_camera(&bm_scene, &args, &parsed_bm, None).unwrap();
        assert_eq!(cam.target, glam::Vec3::new(1.0, 2.0, 3.0));
        assert!((cam.distance - 9.0).abs() < 1e-4);
        assert!((cam.fov_y_radians.to_degrees() - 35.0).abs() < 1e-3);

        // 5. parse_render_bookmarks_args deduplicates colliding sanitized stems and rejects empty prefix / no-output
        let dir = std::env::temp_dir();
        assert!(parse_render_bookmarks_args(&bm_scene, &dir, &json!({ "prefix": "   " })).is_err());
        assert!(
            parse_render_bookmarks_args(&bm_scene, &dir, &json!({ "include_images": false }))
                .is_err()
        );
        let ok_bm =
            parse_render_bookmarks_args(&bm_scene, &dir, &json!({ "prefix": "shot" })).unwrap();
        assert_eq!(ok_bm.items.len(), 2);
        assert_ne!(ok_bm.items[0].output_path, ok_bm.items[1].output_path);
    }

    #[test]
    fn b3b_screenshot_format_quality_scale_draft_and_chunked_roundtrip() {
        // Validate all B3b parameters: format, quality, render_scale, draft_mode, chunked
        let parsed = parse_screenshot_args(&json!({
            "width": 640,
            "height": 480,
            "format": "jpeg",
            "quality": 70,
            "render_scale": 0.5,
            "draft_mode": true,
            "chunked": true,
            "chunk_size_bytes": 4096
        }))
        .unwrap();
        assert_eq!(parsed.format, ImageOutputFormat::Jpeg);
        assert_eq!(parsed.quality, 70);
        assert!((parsed.render_scale - 0.5).abs() < 1e-6);
        assert!(parsed.draft_mode);
        assert_eq!(parsed.scaled_dimensions(), (320, 240));
        assert!(parsed.chunked);
        assert_eq!(parsed.chunk_size_bytes, 4096);

        // WebP format and out-of-range validation
        let webp = parse_screenshot_args(&json!({ "format": "webp" })).unwrap();
        assert_eq!(webp.format, ImageOutputFormat::Webp);
        for bad in [
            json!({ "format": "bmp" }),
            json!({ "quality": 0 }),
            json!({ "quality": 101 }),
            json!({ "render_scale": 0.1 }),
            json!({ "render_scale": 1.5 }),
        ] {
            assert!(
                parse_screenshot_args(&bad).is_err(),
                "expected invalid B3b args to fail: {bad}"
            );
        }

        // Chunked transfer roundtrip through live framebuffer encoder -> ScreenshotChunkStore
        let src = [120u8, 60, 200, 255].repeat(64 * 48);
        let mut store = ScreenshotChunkStore::new();
        let chunked_args = parse_screenshot_args(&json!({
            "width": 64,
            "height": 48,
            "format": "webp",
            "chunked": true,
            "chunk_size_bytes": 4096
        }))
        .unwrap();
        let content =
            encode_live_framebuffer_mcp_content(64, 48, &src, &chunked_args, Some(&mut store))
                .unwrap();
        let desc: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(desc["chunked"], true);
        assert_eq!(desc["format"], "webp");
        let job_id = desc["job_id"].as_str().unwrap();
        let total = desc["total_chunks"].as_u64().unwrap() as usize;
        let mut b64 = String::new();
        for idx in 0..total {
            let chunk = store
                .execute_read_chunk(&json!({ "job_id": job_id, "chunk_index": idx }))
                .unwrap();
            b64.push_str(chunk["data_base64_chunk"].as_str().unwrap());
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&b64)
            .unwrap();
        assert!(decoded.starts_with(b"RIFF") && &decoded[8..12] == b"WEBP");
    }
}
