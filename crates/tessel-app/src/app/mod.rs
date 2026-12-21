use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use thiserror::Error;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{CursorGrabMode, Window, WindowId};

use tessel_core::ViewRendererHelper;
use tessel_render::{RenderError, ViewportRenderer};

use crate::mcp_render_worker::McpRenderWorker;
use crate::ui;

mod camera_mcp;
mod mcp_poll;
mod render_frame;
mod render_jobs;
mod render_ui;
mod state;
#[cfg(test)]
mod tests;

use mcp_poll::McpPollOutcome;
use state::StudioState;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("event loop error: {0}")]
    EventLoop(#[from] winit::error::EventLoopError),

    #[error("render initialization error: {0}")]
    Render(#[from] RenderError),
}

pub fn run() -> Result<(), AppError> {
    let event_loop = EventLoop::new()?;
    let mut app = TesselApp::default();
    event_loop.run_app(&mut app)?;
    if let Some(err) = app.fatal_error {
        return Err(err);
    }
    Ok(())
}

struct GpuState {
    pub(super) window: Arc<Window>,
    pub(super) surface: wgpu::Surface<'static>,
    pub(super) surface_config: wgpu::SurfaceConfiguration,
    pub(super) device: wgpu::Device,
    pub(super) queue: wgpu::Queue,
    pub(super) device_lost: Arc<AtomicBool>,
    pub(super) software_fallback: bool,
    pub(super) egui_ctx: egui::Context,
    pub(super) egui_state: egui_winit::State,
    pub(super) egui_renderer: egui_wgpu::Renderer,
    pub(super) viewport_renderer: ViewportRenderer,
    pub(super) mcp_render_worker: McpRenderWorker,
    pub(super) viewport_texture_id: egui::TextureId,
    pub(super) last_window_title: String,
    pub(super) cursor_locked: bool,
    pub(super) window_focused: bool,
}

/// Returns `true` when relative OS mouse pointer lock should be engaged for `FirstPersonEye` (`ARP3`, `au-031`).
pub fn should_engage_first_person_pointer_lock(
    view_renderer_active: bool,
    active_helper: ViewRendererHelper,
    camera_view: ui::view_renderer_bar::WalkthroughCameraView,
    pointer_lock_requested: bool,
    window_focused: bool,
    modal_open: bool,
) -> bool {
    view_renderer_active
        && active_helper == ViewRendererHelper::SpawnCharacterHelper
        && camera_view == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
        && pointer_lock_requested
        && window_focused
        && !modal_open
}

/// Returns `false` for OS pointer/wheel events that must not leak into `egui` widgets while
/// relative `FirstPersonEye` pointer lock is active (`ARP3`, Audit 2 `A2-2`).
pub fn should_forward_window_event_to_egui(cursor_locked: bool, event: &WindowEvent) -> bool {
    !(cursor_locked
        && matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::CursorEntered { .. }
                | WindowEvent::CursorLeft { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
        ))
}

/// Formats the OS window title showing active `.tessel` filename and unsaved `*` indicator.
pub fn format_window_title(current_path: Option<&std::path::Path>, unsaved: bool) -> String {
    let name = current_path
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("Untitled");
    if unsaved {
        format!("Tessel — {name}*")
    } else {
        format!("Tessel — {name}")
    }
}

impl GpuState {
    fn new(window: Arc<Window>) -> Result<Self, RenderError> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let surface = instance.create_surface(Arc::clone(&window))?;

        let (adapter, software_fallback) =
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })) {
                Some(adapter) => (adapter, false),
                None => {
                    tracing::warn!(
                        "No hardware GPU adapter found; falling back to software adapter"
                    );
                    let fallback = pollster::block_on(instance.request_adapter(
                        &wgpu::RequestAdapterOptions {
                            power_preference: wgpu::PowerPreference::LowPower,
                            compatible_surface: Some(&surface),
                            force_fallback_adapter: true,
                        },
                    ))
                    .ok_or(RenderError::NoGpuAdapter)?;
                    (fallback, true)
                }
            };

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("tessel-device"),
                ..Default::default()
            },
            None,
        ))?;

        let device_lost = Arc::new(AtomicBool::new(false));
        let lost_flag = Arc::clone(&device_lost);
        device.set_device_lost_callback(move |reason, message| {
            tracing::error!("wgpu device lost ({reason:?}): {message}");
            lost_flag.store(true, Ordering::SeqCst);
        });
        device.on_uncaptured_error(Box::new(|error| {
            tracing::error!("wgpu uncaptured error: {error}");
        }));

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| caps.formats.first().copied())
            .ok_or(RenderError::UnsupportedSurfaceFormat)?;

        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &surface_config);

        let egui_ctx = egui::Context::default();
        ui::theme::apply_tactile_precision_theme(&egui_ctx);
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        egui_ctx.set_fonts(fonts);

        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );

        let mut egui_renderer = egui_wgpu::Renderer::new(&device, surface_format, None, 1, false);
        let viewport_renderer =
            ViewportRenderer::new(&device, surface_config.width, surface_config.height);
        let viewport_texture_id = egui_renderer.register_native_texture(
            &device,
            viewport_renderer.color_view(),
            wgpu::FilterMode::Linear,
        );

        let mcp_render_worker =
            McpRenderWorker::new(device.clone(), queue.clone(), Arc::clone(&device_lost));

        Ok(Self {
            window,
            surface,
            surface_config,
            device,
            queue,
            device_lost,
            software_fallback,
            egui_ctx,
            egui_state,
            egui_renderer,
            viewport_renderer,
            mcp_render_worker,
            viewport_texture_id,
            last_window_title: "Tessel".into(),
            cursor_locked: false,
            window_focused: true,
        })
    }

    fn sync_cursor_lock(&mut self, studio: &mut StudioState) {
        let vr = studio.tabs.active().scene.view_renderer;
        let desired = should_engage_first_person_pointer_lock(
            vr.active,
            vr.active_helper,
            studio.walkthrough.camera_view,
            studio.walkthrough.pointer_lock,
            self.window_focused,
            studio.any_blocking_modal_open(),
        );
        if !desired && studio.walkthrough.pointer_lock {
            studio.walkthrough.pointer_lock = false;
        }
        if desired == self.cursor_locked {
            return;
        }
        if desired {
            let grabbed = self
                .window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| self.window.set_cursor_grab(CursorGrabMode::Confined));
            match grabbed {
                Ok(()) => {
                    self.window.set_cursor_visible(false);
                    self.cursor_locked = true;
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "OS window refused cursor grab for FirstPersonEye pointer lock"
                    );
                    studio.walkthrough.pointer_lock = false;
                    self.window.set_cursor_visible(true);
                    self.cursor_locked = false;
                }
            }
        } else {
            let _ = self.window.set_cursor_grab(CursorGrabMode::None);
            self.window.set_cursor_visible(true);
            self.cursor_locked = false;
        }
    }

    fn resize_surface(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.surface_config.width = width;
        self.surface_config.height = height;
        self.surface.configure(&self.device, &self.surface_config);
    }

    fn poll_live_mcp(&mut self, studio: &mut StudioState, now: Instant) -> McpPollOutcome {
        let mcp_render_worker = &self.mcp_render_worker;
        let pixels_per_point = self.egui_ctx.pixels_per_point();
        let viewport_size = self.viewport_renderer.size();
        studio.poll_live_mcp(now, viewport_size, pixels_per_point, |job| {
            mcp_render_worker.submit_or_reply_busy(job)
        })
    }
}

pub(super) enum RenderOutcome {
    Rendered(Option<Duration>),
    SurfaceReconfigured,
}

pub(super) const JOB_POLL_INTERVAL: Duration = Duration::from_millis(50);
pub(super) const LIVE_MCP_POLL_INTERVAL: Duration = Duration::from_millis(100);
const MAX_GPU_RECOVERY_ATTEMPTS: u32 = 2;
const MAX_SURFACE_RECONFIG_IMMEDIATE: u32 = 3;
const MAX_SURFACE_RECONFIG_BEFORE_RECOVERY: u32 = 5;
const RENDER_ERROR_BACKOFF: Duration = Duration::from_millis(250);

/// Computes the next idle wakeup delay combining egui repaint requests, background jobs,
/// and pending autosave timers. Returns `None` when the event loop can sleep indefinitely.
pub(super) fn compute_next_repaint_delay(
    egui_repaint: Duration,
    jobs_busy: bool,
    autosave_wakeup: Option<Duration>,
) -> Option<Duration> {
    let mut best: Option<Duration> = if egui_repaint == Duration::MAX {
        None
    } else {
        Some(egui_repaint)
    };
    if jobs_busy {
        best = Some(best.map_or(JOB_POLL_INTERVAL, |d| d.min(JOB_POLL_INTERVAL)));
    }
    if let Some(auto) = autosave_wakeup {
        best = Some(best.map_or(auto, |d| d.min(auto)));
    }
    best
}

/// Computes the earliest `about_to_wait` wakeup deadline from any pending UI/job repaint,
/// any pending debounced MCP flush, and the Live HTTP MCP poll interval.
pub(super) fn compute_next_idle_wakeup(
    now: Instant,
    next_repaint_at: Option<Instant>,
    mcp_flush_at: Option<Instant>,
    live_mcp_active: bool,
) -> Option<Instant> {
    let mut earliest = next_repaint_at;
    if let Some(flush_at) = mcp_flush_at {
        earliest = Some(earliest.map_or(flush_at, |e| e.min(flush_at)));
    }
    if live_mcp_active {
        let mcp_poll_at = now + LIVE_MCP_POLL_INTERVAL;
        earliest = Some(earliest.map_or(mcp_poll_at, |e| e.min(mcp_poll_at)));
    }
    earliest
}

#[derive(Default)]
struct TesselApp {
    gpu: Option<GpuState>,
    studio: StudioState,
    fatal_error: Option<AppError>,
    next_repaint_at: Option<Instant>,
    consecutive_surface_reconfigs: u32,
    gpu_recovery_attempts: u32,
}

impl TesselApp {
    fn attempt_gpu_recovery(&mut self, event_loop: &ActiveEventLoop, cause: RenderError) {
        if self.gpu_recovery_attempts >= MAX_GPU_RECOVERY_ATTEMPTS {
            self.fatal_error = Some(AppError::Render(cause));
            event_loop.exit();
            return;
        }
        let Some(window) = self.gpu.as_ref().map(|g| Arc::clone(&g.window)) else {
            self.fatal_error = Some(AppError::Render(cause));
            event_loop.exit();
            return;
        };
        self.gpu_recovery_attempts += 1;
        tracing::warn!(
            "Attempting GPU device/surface recovery ({}/{})",
            self.gpu_recovery_attempts,
            MAX_GPU_RECOVERY_ATTEMPTS
        );
        self.gpu = None;
        match GpuState::new(window) {
            Ok(recreated) => {
                recreated.window.request_redraw();
                self.gpu = Some(recreated);
                self.next_repaint_at = None;
                self.consecutive_surface_reconfigs = 0;
            }
            Err(recreate_err) => {
                tracing::error!("GPU recovery failed: {recreate_err}");
                self.fatal_error = Some(AppError::Render(recreate_err));
                event_loop.exit();
            }
        }
    }
}

impl ApplicationHandler for TesselApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }

        let mut attrs = Window::default_attributes()
            .with_title("Tessel")
            .with_inner_size(LogicalSize::new(1280.0, 800.0))
            .with_min_inner_size(LogicalSize::new(800.0, 520.0));
        if let Some(icon) = crate::icon::load_window_icon() {
            attrs = attrs.with_window_icon(Some(icon));
        }

        match event_loop.create_window(attrs) {
            Ok(window) => {
                let window = Arc::new(window);
                match GpuState::new(window) {
                    Ok(gpu) => {
                        gpu.window.request_redraw();
                        self.gpu = Some(gpu);
                    }
                    Err(err) => {
                        self.fatal_error = Some(AppError::Render(err));
                        event_loop.exit();
                    }
                }
            }
            Err(err) => {
                tracing::error!("failed to create window: {err}");
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        if should_forward_window_event_to_egui(gpu.cursor_locked, &event) {
            let response = gpu.egui_state.on_window_event(&gpu.window, &event);
            if response.repaint {
                gpu.window.request_redraw();
            }
        }

        match event {
            WindowEvent::CloseRequested => {
                if self.studio.tabs.any_dirty() && !self.studio.dialogs.quit_confirmed {
                    self.studio.dialogs.confirm_exit = true;
                    gpu.window.request_redraw();
                } else {
                    event_loop.exit();
                }
            }
            WindowEvent::Focused(true) => {
                gpu.window_focused = true;
                gpu.sync_cursor_lock(&mut self.studio);
            }
            WindowEvent::Focused(false) => {
                gpu.window_focused = false;
                self.studio.walkthrough.pointer_lock = false;
                gpu.sync_cursor_lock(&mut self.studio);
                let mut had_drag = self.studio.interaction.gizmo_drag.is_some()
                    || self.studio.interaction.scene_gadget_drag.is_some();
                let tab = self.studio.tabs.active_mut();
                ui::viewport::cancel_gizmo_drag(
                    &mut tab.scene,
                    &mut self.studio.interaction.gizmo_drag,
                );
                ui::viewport::cancel_scene_gadget_drag(
                    &mut tab.scene,
                    &mut tab.showcase_camera,
                    &mut self.studio.interaction.scene_gadget_drag,
                );
                had_drag |= ui::viewport::cancel_edit_marquee(&gpu.egui_ctx);
                had_drag |= ui::viewport::cancel_poly_tool_drag(&gpu.egui_ctx, &mut tab.scene);
                ui::flush_debounced_commands(&gpu.egui_ctx, &mut tab.history, &mut tab.scene);
                if had_drag {
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::Resized(size) => {
                gpu.resize_surface(size.width, size.height);
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let render_res = gpu.render(&mut self.studio);
                if self.studio.dialogs.quit_confirmed {
                    event_loop.exit();
                    return;
                }
                match render_res {
                    Ok(RenderOutcome::Rendered(repaint_after)) => {
                        self.consecutive_surface_reconfigs = 0;
                        self.gpu_recovery_attempts = 0;
                        match repaint_after {
                            Some(delay) if delay.is_zero() => {
                                self.next_repaint_at = None;
                                gpu.window.request_redraw();
                            }
                            Some(delay) => {
                                self.next_repaint_at = Instant::now().checked_add(delay);
                            }
                            None => {
                                self.next_repaint_at = None;
                            }
                        }
                    }
                    Ok(RenderOutcome::SurfaceReconfigured) => {
                        self.consecutive_surface_reconfigs =
                            self.consecutive_surface_reconfigs.saturating_add(1);
                        if self.consecutive_surface_reconfigs < MAX_SURFACE_RECONFIG_IMMEDIATE {
                            self.next_repaint_at = None;
                            gpu.window.request_redraw();
                        } else if self.consecutive_surface_reconfigs
                            < MAX_SURFACE_RECONFIG_BEFORE_RECOVERY
                        {
                            self.next_repaint_at = Instant::now().checked_add(RENDER_ERROR_BACKOFF);
                        } else {
                            tracing::error!(
                                "persistent surface reconfigure failure; recreating GPU"
                            );
                            self.attempt_gpu_recovery(
                                event_loop,
                                RenderError::SurfaceTexture(wgpu::SurfaceError::Lost),
                            );
                        }
                    }
                    Err(err) => {
                        tracing::error!("render error: {err}");
                        self.attempt_gpu_recovery(event_loop, err);
                    }
                }
            }
            _ => {}
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };
        if let DeviceEvent::MouseMotion { delta: (dx, dy) } = event {
            let vr = self.studio.tabs.active().scene.view_renderer;
            if gpu.cursor_locked
                && should_engage_first_person_pointer_lock(
                    vr.active,
                    vr.active_helper,
                    self.studio.walkthrough.camera_view,
                    self.studio.walkthrough.pointer_lock,
                    gpu.window_focused,
                    self.studio.any_blocking_modal_open(),
                )
            {
                let tab = self.studio.tabs.active_mut();
                tab.camera_3d_target = None;
                if ui::view_renderer_bar::apply_first_person_relative_mouse_look(
                    &mut tab.camera_3d,
                    self.studio.walkthrough.character.as_ref(),
                    dx,
                    dy,
                ) {
                    gpu.window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut request_redraw = false;

        if self.studio.mcp.server.is_some() {
            if let Some(gpu) = self.gpu.as_mut() {
                if gpu.poll_live_mcp(&mut self.studio, now).request_redraw {
                    request_redraw = true;
                }
            }
        }

        if self.studio.mcp.debouncer.is_due(now) {
            self.studio.mcp.debouncer.flush();
            request_redraw = true;
        }

        if let Some(deadline) = self.next_repaint_at {
            if now >= deadline {
                self.next_repaint_at = None;
                request_redraw = true;
            }
        }

        if request_redraw {
            event_loop.set_control_flow(ControlFlow::Wait);
            if let Some(gpu) = self.gpu.as_ref() {
                gpu.window.request_redraw();
            }
            return;
        }

        let earliest = compute_next_idle_wakeup(
            now,
            self.next_repaint_at,
            self.studio.mcp.debouncer.next_flush_at(),
            self.studio.mcp.server.is_some(),
        );

        match earliest {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}
