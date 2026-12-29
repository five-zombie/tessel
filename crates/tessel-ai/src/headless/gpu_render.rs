use std::path::Path;

use base64::Engine as _;
use serde_json::{json, Value};
use tessel_core::SceneState;
use tessel_render::{
    compose_rgba_grid_2x2, compose_rgba_grid_2x2_labeled, encode_rgba_image, resize_rgba_image,
    ImageOutputFormat, OrbitCamera, PixelCamera2D, RenderError, ViewportRenderOptions,
    ViewportRenderer,
};

use crate::chunk_store::ScreenshotChunkStore;
use crate::error::AiError;

use super::gpu_args::{
    parse_render_bookmarks_args_in_sandbox, parse_screenshot_args, parse_screenshot_grid_args,
    parse_turntable_args_in_sandbox, resolve_screenshot_camera, ScreenshotArgs, TurntableArgs,
};
use super::turntable::render_turntable_gif_with_renderer;
use super::OffscreenRenderer;

const MAX_INLINE_BOOKMARK_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// Builds a `PixelCamera2D` fitted to the active pixel canvas (if in Pixel mode) so
/// headless screenshots capture full 4K canvases instead of a cropped corner.
pub(super) fn pixel_camera_for_scene(scene: &SceneState, width: u32, height: u32) -> PixelCamera2D {
    let mut cam = PixelCamera2D::new();
    if scene.active_mode == tessel_core::AppMode::Pixel {
        cam.fit_active_canvas([width as f32, height as f32], scene);
    }
    cam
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

fn format_screenshot_summary(
    cw: u32,
    ch: u32,
    parsed: &ScreenshotArgs,
    effective_draft: bool,
    used_fallback: bool,
) -> String {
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
    if extras.is_empty() && parsed.format == ImageOutputFormat::Png {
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
    }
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
    let summary = format_screenshot_summary(cw, ch, &parsed, effective_draft, used_fallback);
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
    let summary = format_screenshot_summary(cw, ch, &parsed, effective_draft, used_fallback);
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
    let (grid_w, grid_h, encoded, summary) = render_grid_encoded_bytes(
        viewport,
        device,
        queue,
        scene,
        &parsed,
        &mut on_progress,
        &mut is_cancelled,
    )?;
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
    let (grid_w, grid_h, encoded, summary) = render_grid_encoded_bytes(
        viewport,
        device,
        queue,
        scene,
        &parsed,
        &mut on_progress,
        &mut is_cancelled,
    )?;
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

fn render_grid_encoded_bytes<F, C>(
    viewport: &mut ViewportRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &SceneState,
    parsed: &super::gpu_args::ScreenshotGridArgs,
    on_progress: &mut F,
    is_cancelled: &mut C,
) -> Result<(u32, u32, Vec<u8>, String), AiError>
where
    F: FnMut(usize, usize, &str),
    C: FnMut() -> bool,
{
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
            &mut *is_cancelled,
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

    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let (grid_w, grid_h, grid_rgba) = if parsed.draw_labels {
        compose_rgba_grid_2x2_labeled(&cells, Some(&label_refs), rw, rh)
    } else {
        compose_rgba_grid_2x2(&cells, rw, rh)
    }
    .map_err(|e| AiError::InvalidArguments(format!("contact sheet compose failed: {e}")))?;
    let encoded = encode_rgba_image(grid_w, grid_h, &grid_rgba, parsed.format, parsed.quality)
        .map_err(|e| AiError::InvalidArguments(format!("contact sheet encode failed: {e}")))?;
    let summary = build_screenshot_grid_summary_json(
        parsed,
        grid_w,
        grid_h,
        rw,
        rh,
        effective_draft,
        any_fallback,
        &labels,
    )
    .to_string();
    Ok((grid_w, grid_h, encoded, summary))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_screenshot_grid_summary_json(
    parsed: &super::gpu_args::ScreenshotGridArgs,
    grid_w: u32,
    grid_h: u32,
    cell_w: u32,
    cell_h: u32,
    effective_draft: bool,
    any_fallback: bool,
    labels: &[String],
) -> Value {
    let view_poses: Vec<Value> = parsed
        .views
        .iter()
        .map(|v| {
            json!({
                "label": v.label,
                "target": v.camera.target.to_array(),
                "distance": v.camera.distance,
                "yaw_deg": v.camera.yaw.to_degrees(),
                "pitch_deg": v.camera.pitch.to_degrees(),
                "fov_deg": v.camera.fov_y_radians.to_degrees(),
                "orthographic": v.camera.orthographic,
            })
        })
        .collect();
    let world_aabb = parsed
        .world_aabb
        .map(|(mn, mx)| json!({ "min": mn, "max": mx }));
    let mut summary = json!({
        "ok": true,
        "kind": "viewport_screenshot_grid",
        "width": grid_w,
        "height": grid_h,
        "cell_width": cell_w,
        "cell_height": cell_h,
        "format": parsed.format.label(),
        "quality": parsed.quality,
        "draft_mode": effective_draft,
        "fallback_half_res": any_fallback,
        "draw_labels": parsed.draw_labels,
        "target": parsed.base_target,
        "distance": parsed.base_distance,
        "world_aabb": world_aabb,
        "layout": ["top_left", "top_right", "bottom_left", "bottom_right"],
        "views": labels,
        "view_poses": view_poses,
    });
    crate::translator::sanitize_f32_json_value(&mut summary);
    summary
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

fn frame_overview_camera(scene: &SceneState) -> OrbitCamera {
    let mut cam = OrbitCamera::new();
    cam.set_distance(3.0);
    cam.target = glam::Vec3::new(0.0, 0.5, 0.0);
    if let Some((bmin, bmax)) = tessel_core::scene_visible_world_bounds(scene) {
        if bmin.is_finite() && bmax.is_finite() {
            let center = (bmin + bmax) * 0.5;
            let radius = ((bmax - bmin).length() * 0.5).max(0.5);
            cam.target = center;
            cam.distance = (radius / (cam.fov_y_radians * 0.5).sin() * 1.15).clamp(1.0, 200.0);
        }
    }
    cam
}

fn frame_group_turntable_camera(
    scene: &SceneState,
    group_path: &tessel_core::GroupPath,
    yaw_deg: f32,
    pitch_deg: f32,
) -> OrbitCamera {
    let mut cam = frame_overview_camera(scene);
    let mut bmin = glam::Vec3::splat(f32::INFINITY);
    let mut bmax = glam::Vec3::splat(f32::NEG_INFINITY);
    let mut found = false;
    for (gp, entry) in &scene.render_refs {
        let matches = gp == group_path
            || (group_path.is_studio_main_group()
                && gp.studio_main_group().as_ref() == Some(group_path));
        if !matches {
            continue;
        }
        let (emn, emx) = entry.world_aabb_vecs();
        if emn.is_finite() && emx.is_finite() && (emx - emn).length_squared() > 1e-8 {
            bmin = bmin.min(emn);
            bmax = bmax.max(emx);
            found = true;
        } else {
            for &nid in &entry.member_node_ids {
                if let Some((nmn, nmx)) = scene.node_world_bounds(nid) {
                    if nmn.is_finite() && nmx.is_finite() {
                        bmin = bmin.min(nmn);
                        bmax = bmax.max(nmx);
                        found = true;
                    }
                }
            }
        }
    }
    if found {
        let center = (bmin + bmax) * 0.5;
        let radius = ((bmax - bmin).length() * 0.5).max(0.5);
        cam.target = center;
        cam.distance = (radius / (cam.fov_y_radians * 0.5).sin() * 1.15).clamp(1.0, 200.0);
    }
    cam.yaw = yaw_deg.to_radians();
    cam.pitch = pitch_deg.to_radians();
    cam
}

/// Deterministic batch View Renderer review queue (`bookmarks x scenarios x per-MainGroup solo
/// turntables`, `TS7`). Operates on cloned scene state so the caller's live `SceneState` is
/// never mutated, writing every frame atomically inside the authorized sandbox.
#[allow(clippy::too_many_arguments)]
pub fn render_queue_mcp_content_cancellable_in_sandbox<F, C>(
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
    let plan = super::validation::plan_render_queue_headless(
        scene,
        allowed_export_dir,
        args,
        active_workspace,
    )?;
    if plan.dry_run {
        let dry = super::validation::plan_render_queue_dry_run_json(
            scene,
            allowed_export_dir,
            args,
            active_workspace,
        )?;
        return Ok(json!([{ "type": "text", "text": dry.to_string() }]));
    }
    let is_ws = active_workspace.is_some();
    let effective_dir = active_workspace
        .map(|ws| ws.root_dir.as_path())
        .unwrap_or(allowed_export_dir);
    let img_fmt = ImageOutputFormat::parse(plan.format_ext).unwrap_or(ImageOutputFormat::Png);
    let mut effective_w = ((plan.width as f32 * plan.render_scale).round() as u32).clamp(16, 1024);
    let mut effective_h = ((plan.height as f32 * plan.render_scale).round() as u32).clamp(16, 1024);
    let mut effective_draft = plan.draft_mode;
    let total = plan.jobs.len();

    let mut rendered_entries = Vec::with_capacity(total);
    let mut last_state_key: Option<(Option<String>, Option<tessel_core::GroupPath>)> = None;
    let mut working_scene = scene.clone();

    for (idx, job) in plan.jobs.iter().enumerate() {
        if is_cancelled() {
            return Err(AiError::Timeout {
                tool: "viewport_render_queue".into(),
                timeout_secs: 0,
                hint: "Caller cancelled or timed out during render_queue; reduce matrix size or enable draft_mode=true.".into(),
            });
        }
        on_progress(idx, total, &format!("Rendering '{}'", job.label));
        let state_key = (job.scenario.clone(), job.solo_group.clone());
        let needs_sync = last_state_key.as_ref() != Some(&state_key);
        if needs_sync {
            working_scene = scene.clone();
            if let Some(ref sc_name) = job.scenario {
                working_scene.studio_scenarios.active_scenario = Some(sc_name.clone());
            }
            working_scene.solo_group = job.solo_group.clone();
            working_scene.mark_modified();
            viewport.sync_scene_with_draft(
                device,
                queue,
                &working_scene,
                None,
                None,
                effective_draft,
            );
            last_state_key = Some(state_key);
        }

        let (cam, kind_str, bookmark_name, yaw_deg) = match &job.kind {
            super::validation::RenderQueueJobKind::Bookmark {
                bookmark_name,
                target,
                yaw,
                pitch,
                distance,
            } => {
                let mut c = OrbitCamera::new();
                c.target = glam::Vec3::from_array(*target);
                c.yaw = *yaw;
                c.pitch = *pitch;
                c.distance = *distance;
                (c, "bookmark", Some(bookmark_name.as_str()), None)
            }
            super::validation::RenderQueueJobKind::Overview => (
                frame_overview_camera(&working_scene),
                "overview",
                None,
                None,
            ),
            super::validation::RenderQueueJobKind::GroupTurntable {
                group_path,
                yaw_deg,
                pitch_deg,
            } => (
                frame_group_turntable_camera(&working_scene, group_path, *yaw_deg, *pitch_deg),
                "group_turntable",
                None,
                Some(*yaw_deg),
            ),
        };

        let (cw, ch, rgba, used_fallback) = render_and_capture_rgba_with_fallback(
            viewport,
            device,
            queue,
            &working_scene,
            &cam,
            OffscreenCaptureSpec {
                tool_name: "viewport_render_queue",
                width: effective_w,
                height: effective_h,
                preview: plan.preview,
                draft_mode: effective_draft,
                already_synced: true,
            },
        )?;
        if used_fallback {
            effective_draft = true;
            effective_w = (effective_w / 2).max(16);
            effective_h = (effective_h / 2).max(16);
        }
        let encoded = encode_rgba_image(cw, ch, &rgba, img_fmt, plan.quality)
            .map_err(|e| AiError::InvalidArguments(format!("render_queue encode failed: {e}")))?;
        tessel_io::write_sandbox_bytes_atomic(effective_dir, &job.output_path, &encoded, is_ws)?;

        rendered_entries.push(json!({
            "kind": kind_str,
            "label": job.label,
            "scenario": job.scenario,
            "solo_group": job.solo_group.as_ref().map(|g| g.as_str()),
            "bookmark": bookmark_name,
            "yaw_deg": yaw_deg,
            "width": cw,
            "height": ch,
            "bytes": encoded.len(),
            "format": img_fmt.label(),
            "fallback_half_res": used_fallback,
            "output_path": job.display_path,
        }));
        on_progress(idx + 1, total, &format!("Rendered '{}'", job.label));
    }

    let summary = json!({
        "ok": true,
        "dry_run": false,
        "total_jobs": total,
        "rendered_count": rendered_entries.len(),
        "format": img_fmt.label(),
        "quality": plan.quality,
        "jobs": rendered_entries,
    });
    Ok(json!([{ "type": "text", "text": summary.to_string() }]))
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

    /// Executes a deterministic View Renderer review queue (`TS7`) inside the sandbox.
    pub fn render_queue_content_in_sandbox(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &std::path::Path,
        args: &Value,
        active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError> {
        render_queue_mcp_content_cancellable_in_sandbox(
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

impl OffscreenRenderer for HeadlessRenderer {
    fn render_screenshot_content(
        &mut self,
        scene: &SceneState,
        args: &Value,
        chunk_store: Option<&mut ScreenshotChunkStore>,
        owner_workspace_id: Option<&str>,
    ) -> Result<Value, AiError> {
        self.render_screenshot_content_for_owner(scene, args, chunk_store, owner_workspace_id)
    }

    fn render_screenshot_grid_content(
        &mut self,
        scene: &SceneState,
        args: &Value,
        chunk_store: Option<&mut ScreenshotChunkStore>,
        owner_workspace_id: Option<&str>,
    ) -> Result<Value, AiError> {
        self.render_screenshot_grid_content_for_owner(scene, args, chunk_store, owner_workspace_id)
    }

    fn render_bookmarks_content(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &Path,
        args: &Value,
        active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError> {
        self.render_bookmarks_content_in_sandbox(scene, allowed_export_dir, args, active_workspace)
    }

    fn render_turntable_gif(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &Path,
        args: &Value,
        active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError> {
        let parsed = parse_turntable_args_in_sandbox(allowed_export_dir, args, active_workspace)?;
        HeadlessRenderer::render_turntable_gif(self, scene, &parsed)
    }

    fn render_queue_content(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &Path,
        args: &Value,
        active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError> {
        self.render_queue_content_in_sandbox(scene, allowed_export_dir, args, active_workspace)
    }
}
