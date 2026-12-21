use serde_json::{json, Value};
use tessel_core::SceneState;
use tessel_render::{RenderError, ViewportRenderer};

use crate::error::AiError;

use super::gpu_args::TurntableArgs;
use super::gpu_render::pixel_camera_for_scene;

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
