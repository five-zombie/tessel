use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tessel_core::SceneState;
use tessel_render::{OrbitCamera, PixelCamera2D, ViewportRenderer};

/// Bounded capacity for queued offscreen Live HTTP MCP GPU render jobs.
pub const MAX_QUEUED_MCP_RENDER_JOBS: usize = 8;
const WORKER_DROP_JOIN_TIMEOUT: Duration = Duration::from_millis(500);

/// Background work item dispatched from the GUI event loop (`about_to_wait`) so heavy
/// Live HTTP MCP GPU renders, preview captures, and contended chunk reads never block the UI thread.
pub enum McpRenderJob {
    OffscreenRender {
        req_id: serde_json::Value,
        tool_name: String,
        scene: Box<SceneState>,
        export_dir: PathBuf,
        args: serde_json::Value,
        chunk_store: Arc<Mutex<tessel_ai::ScreenshotChunkStore>>,
        active_ws: Option<tessel_io::WorkspaceEntry>,
        base_cam: Option<OrbitCamera>,
        reply_tx: mpsc::Sender<Option<serde_json::Value>>,
        progress_tx: Option<mpsc::SyncSender<tessel_ai::McpProgressUpdate>>,
        cancelled: Arc<AtomicBool>,
        deadline: Instant,
    },
    PreviewResource {
        req_id: serde_json::Value,
        scene: Box<SceneState>,
        camera_3d: OrbitCamera,
        camera_2d: PixelCamera2D,
        width: u32,
        height: u32,
        pixels_per_point: f32,
        render_preview: bool,
        light_azimuth: f32,
        light_elevation: f32,
        reply_tx: mpsc::Sender<Option<serde_json::Value>>,
        cancelled: Arc<AtomicBool>,
        deadline: Instant,
    },
    ReadChunk {
        req_id: serde_json::Value,
        args: serde_json::Value,
        chunk_store: Arc<Mutex<tessel_ai::ScreenshotChunkStore>>,
        owner_ws_id: Option<String>,
        reply_tx: mpsc::Sender<Option<serde_json::Value>>,
        cancelled: Arc<AtomicBool>,
        deadline: Instant,
    },
}

impl McpRenderJob {
    /// Returns `true` only when the HTTP client explicitly cancelled/disconnected.
    pub fn is_client_cancelled(&self) -> bool {
        let cancelled = match self {
            Self::OffscreenRender { cancelled, .. }
            | Self::PreviewResource { cancelled, .. }
            | Self::ReadChunk { cancelled, .. } => cancelled,
        };
        cancelled.load(Ordering::Acquire)
    }

    /// Returns `true` when the request deadline has already elapsed.
    pub fn is_deadline_expired(&self) -> bool {
        let deadline = match self {
            Self::OffscreenRender { deadline, .. }
            | Self::PreviewResource { deadline, .. }
            | Self::ReadChunk { deadline, .. } => *deadline,
        };
        Instant::now() >= deadline
    }

    pub fn requires_gpu(&self) -> bool {
        matches!(
            self,
            Self::OffscreenRender { .. } | Self::PreviewResource { .. }
        )
    }

    fn tool_label(&self) -> &str {
        match self {
            Self::OffscreenRender { tool_name, .. } => tool_name.as_str(),
            Self::PreviewResource { .. } => "tessel://viewport/preview",
            Self::ReadChunk { .. } => "viewport_screenshot_read_chunk",
        }
    }

    /// Sends a structured JSON-RPC error back to the waiting HTTP client (`tools/call` or `resources/read`).
    pub fn reply_error(self, err: tessel_ai::AiError) {
        match self {
            Self::PreviewResource {
                req_id, reply_tx, ..
            } => {
                let code = if matches!(err, tessel_ai::AiError::Timeout { .. }) {
                    -32001
                } else {
                    -32603
                };
                let _ = reply_tx.send(Some(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {
                        "code": code,
                        "message": err.to_string(),
                        "data": err.to_structured_json()
                    }
                })));
            }
            Self::OffscreenRender {
                req_id, reply_tx, ..
            }
            | Self::ReadChunk {
                req_id, reply_tx, ..
            } => {
                let _ = reply_tx.send(Some(format_tool_error_reply(req_id, &err)));
            }
        }
    }

    /// Sends a structured `B3a` JSON-RPC `-32001` `TIMEOUT` error when the request deadline elapsed
    /// while waiting in the queue (preserving HTTP 200 JSON-RPC `TIMEOUT` instead of dropping `reply_tx` into 503).
    pub fn reply_deadline_timeout(self) {
        let tool = self.tool_label().to_string();
        let (req_id, reply_tx) = match self {
            Self::OffscreenRender {
                req_id, reply_tx, ..
            }
            | Self::PreviewResource {
                req_id, reply_tx, ..
            }
            | Self::ReadChunk {
                req_id, reply_tx, ..
            } => (req_id, reply_tx),
        };
        let hint = "Request deadline elapsed in live MCP render queue; retry with draft_mode=true, render_scale=0.5, format='jpeg', or fewer frames.";
        let _ = reply_tx.send(Some(serde_json::json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32001,
                "message": format!("MCP tool '{tool}' timed out before completion"),
                "data": {
                    "ok": false,
                    "code": "TIMEOUT",
                    "tool": tool,
                    "hint": hint
                }
            }
        })));
    }
}

fn format_tool_error_reply(
    req_id: serde_json::Value,
    err: &tessel_ai::AiError,
) -> serde_json::Value {
    if let tessel_ai::AiError::Timeout {
        tool,
        timeout_secs,
        hint,
    } = err
    {
        return serde_json::json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32001,
                "message": err.to_string(),
                "data": {
                    "ok": false,
                    "code": "TIMEOUT",
                    "tool": tool,
                    "timeout_secs": timeout_secs,
                    "hint": hint
                }
            }
        });
    }
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "result": {
            "content": [{ "type": "text", "text": err.to_structured_json().to_string() }],
            "isError": true
        }
    })
}

fn format_render_tool_reply(
    req_id: serde_json::Value,
    tool_name: &str,
    render_res: Result<serde_json::Value, tessel_ai::AiError>,
) -> serde_json::Value {
    match render_res {
        Ok(val) => {
            let content = if matches!(
                tool_name,
                "viewport_screenshot"
                    | "viewport_screenshot_grid"
                    | "viewport_render_bookmarks"
                    | "viewport_render_queue"
            ) {
                val
            } else {
                serde_json::json!([{ "type": "text", "text": val.to_string() }])
            };
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": content,
                    "isError": false
                }
            })
        }
        Err(err) => format_tool_error_reply(req_id, &err),
    }
}

fn lock_chunk_store(
    store: &Mutex<tessel_ai::ScreenshotChunkStore>,
) -> std::sync::MutexGuard<'_, tessel_ai::ScreenshotChunkStore> {
    store
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn execute_read_chunk_job(
    req_id: serde_json::Value,
    args: serde_json::Value,
    chunk_store: Arc<Mutex<tessel_ai::ScreenshotChunkStore>>,
    owner_ws_id: Option<String>,
    reply_tx: mpsc::Sender<Option<serde_json::Value>>,
) {
    let mut store = lock_chunk_store(&chunk_store);
    let res = store.execute_read_chunk_for_owner(&args, owner_ws_id.as_deref());
    let reply = match res {
        Ok(val) => serde_json::json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "content": [{ "type": "text", "text": val.to_string() }],
                "isError": false
            }
        }),
        Err(err) => format_tool_error_reply(req_id, &err),
    };
    let _ = reply_tx.send(Some(reply));
}

/// Dedicated single-thread background worker for Live HTTP MCP offscreen GPU renders,
/// preview resource snapshots, and contended chunk reads.
///
/// Reuses a single `ViewportRenderer` across offscreen jobs to avoid repeated shader
/// pipeline compilation while keeping the winit UI/render thread completely non-blocking.
pub struct McpRenderWorker {
    tx: Option<SyncSender<McpRenderJob>>,
    shutdown: Arc<AtomicBool>,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl McpRenderWorker {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, device_lost: Arc<AtomicBool>) -> Self {
        let (tx, rx) = mpsc::sync_channel::<McpRenderJob>(MAX_QUEUED_MCP_RENDER_JOBS);
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_shutdown = Arc::clone(&shutdown);

        let spawned = std::thread::Builder::new()
            .name("tessel-mcp-render".into())
            .spawn(move || {
                let mut offscreen_vp: Option<ViewportRenderer> = None;
                while let Ok(job) = rx.recv() {
                    if worker_shutdown.load(Ordering::Acquire) {
                        job.reply_error(tessel_ai::AiError::RendererUnavailable(
                            "GUI renderer is shutting down".into(),
                        ));
                        continue;
                    }
                    if job.is_client_cancelled() {
                        continue;
                    }
                    if job.is_deadline_expired() {
                        job.reply_deadline_timeout();
                        continue;
                    }
                    if job.requires_gpu() && device_lost.load(Ordering::Acquire) {
                        job.reply_error(tessel_ai::AiError::RendererUnavailable(
                            "GPU device lost; retry after viewport recovery".into(),
                        ));
                        continue;
                    }
                    match job {
                        McpRenderJob::OffscreenRender {
                            req_id,
                            tool_name,
                            scene,
                            export_dir,
                            args,
                            chunk_store,
                            active_ws,
                            base_cam,
                            reply_tx,
                            progress_tx,
                            cancelled,
                            deadline,
                        } => {
                            let is_cancelled = || {
                                worker_shutdown.load(Ordering::Acquire)
                                    || device_lost.load(Ordering::Acquire)
                                    || cancelled.load(Ordering::Acquire)
                                    || Instant::now() >= deadline
                            };
                            let emit_progress = |done: usize, total: usize, msg: &str| {
                                if let Some(ptx) = progress_tx.as_ref() {
                                    let _ = ptx.try_send(tessel_ai::McpProgressUpdate {
                                        progress: done as f64,
                                        total: Some(total as f64),
                                        message: Some(msg.to_string()),
                                    });
                                }
                            };
                            let vp = offscreen_vp
                                .get_or_insert_with(|| ViewportRenderer::new(&device, 640, 480));
                            let owner_ws = active_ws.as_ref().map(|w| w.id.as_str());
                            let render_res = match tool_name.as_str() {
                                "viewport_screenshot" => {
                                    tessel_ai::headless::render_screenshot_mcp_content_with_progress_cancellable_with_locked_store(
                                        vp,
                                        &device,
                                        &queue,
                                        &scene,
                                        &args,
                                        Some(chunk_store.as_ref()),
                                        base_cam,
                                        owner_ws,
                                        emit_progress,
                                        is_cancelled,
                                    )
                                }
                                "viewport_screenshot_grid" => {
                                    tessel_ai::headless::render_screenshot_grid_mcp_content_cancellable_with_locked_store(
                                        vp,
                                        &device,
                                        &queue,
                                        &scene,
                                        &args,
                                        Some(chunk_store.as_ref()),
                                        owner_ws,
                                        emit_progress,
                                        is_cancelled,
                                    )
                                }
                                "viewport_render_bookmarks" => {
                                    tessel_ai::headless::render_bookmarks_mcp_content_cancellable_in_sandbox(
                                        vp,
                                        &device,
                                        &queue,
                                        &scene,
                                        &export_dir,
                                        &args,
                                        active_ws.as_ref(),
                                        emit_progress,
                                        is_cancelled,
                                    )
                                }
                                "viewport_render_queue" => {
                                    tessel_ai::headless::render_queue_mcp_content_cancellable_in_sandbox(
                                        vp,
                                        &device,
                                        &queue,
                                        &scene,
                                        &export_dir,
                                        &args,
                                        active_ws.as_ref(),
                                        emit_progress,
                                        is_cancelled,
                                    )
                                }
                                "viewport_render_turntable_gif" => {
                                    match tessel_ai::headless::parse_turntable_args_in_sandbox(
                                        &export_dir,
                                        &args,
                                        active_ws.as_ref(),
                                    ) {
                                        Ok(parsed) => {
                                            tessel_ai::headless::render_turntable_gif_with_progress_cancellable(
                                                vp,
                                                &device,
                                                &queue,
                                                &scene,
                                                &parsed,
                                                emit_progress,
                                                is_cancelled,
                                            )
                                        }
                                        Err(err) => Err(err),
                                    }
                                }
                                _ => Err(tessel_ai::AiError::UnknownTool(tool_name.clone())),
                            };
                            let _ = reply_tx.send(Some(format_render_tool_reply(
                                req_id, &tool_name, render_res,
                            )));
                        }
                        McpRenderJob::PreviewResource {
                            req_id,
                            scene,
                            camera_3d,
                            camera_2d,
                            width,
                            height,
                            pixels_per_point,
                            render_preview,
                            light_azimuth,
                            light_elevation,
                            reply_tx,
                            cancelled,
                            deadline,
                        } => {
                            let is_cancelled = || {
                                worker_shutdown.load(Ordering::Acquire)
                                    || device_lost.load(Ordering::Acquire)
                                    || cancelled.load(Ordering::Acquire)
                                    || Instant::now() >= deadline
                            };
                            let vp = offscreen_vp
                                .get_or_insert_with(|| ViewportRenderer::new(&device, 640, 480));
                            let reply = match tessel_ai::headless::render_viewport_preview_mcp_result_cancellable(
                                vp,
                                &device,
                                &queue,
                                &scene,
                                &camera_3d,
                                &camera_2d,
                                width,
                                height,
                                pixels_per_point,
                                render_preview,
                                light_azimuth,
                                light_elevation,
                                is_cancelled,
                            ) {
                                Ok(result) => serde_json::json!({
                                    "jsonrpc": "2.0",
                                    "id": req_id,
                                    "result": result,
                                }),
                                Err(err) => {
                                    let code = if matches!(err, tessel_ai::AiError::Timeout { .. }) {
                                        -32001
                                    } else {
                                        -32603
                                    };
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "id": req_id,
                                        "error": {
                                            "code": code,
                                            "message": err.to_string(),
                                            "data": err.to_structured_json(),
                                        }
                                    })
                                }
                            };
                            let _ = reply_tx.send(Some(reply));
                        }
                        McpRenderJob::ReadChunk {
                            req_id,
                            args,
                            chunk_store,
                            owner_ws_id,
                            reply_tx,
                            ..
                        } => execute_read_chunk_job(req_id, args, chunk_store, owner_ws_id, reply_tx),
                    }
                }
            });

        match spawned {
            Ok(handle) => Self {
                tx: Some(tx),
                shutdown,
                join_handle: Some(handle),
            },
            Err(err) => {
                tracing::error!("Failed to spawn MCP render worker thread: {err}");
                Self {
                    tx: None,
                    shutdown,
                    join_handle: None,
                }
            }
        }
    }

    /// Submits a job without blocking the caller; fails closed with a structured `RENDERER_UNAVAILABLE`
    /// JSON-RPC error on the job's `reply_tx` if the bounded queue is full or the worker is unavailable.
    pub fn submit_or_reply_busy(&self, job: McpRenderJob) {
        let Some(tx) = self.tx.as_ref() else {
            job.reply_error(tessel_ai::AiError::RendererUnavailable(
                "live MCP GPU render worker is unavailable".into(),
            ));
            return;
        };
        match tx.try_send(job) {
            Ok(()) => {}
            Err(TrySendError::Full(rejected)) => {
                rejected.reply_error(tessel_ai::AiError::RendererUnavailable(format!(
                    "live MCP GPU render queue is full ({MAX_QUEUED_MCP_RENDER_JOBS} pending); retry shortly"
                )));
            }
            Err(TrySendError::Disconnected(rejected)) => {
                rejected.reply_error(tessel_ai::AiError::RendererUnavailable(
                    "live MCP GPU render worker disconnected".into(),
                ));
            }
        }
    }

    #[cfg(test)]
    fn with_custom_worker(
        capacity: usize,
        device_lost: Arc<AtomicBool>,
        handler: impl FnMut(McpRenderJob, &Arc<AtomicBool>) + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::sync_channel::<McpRenderJob>(capacity);
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_shutdown = Arc::clone(&shutdown);
        let mut handler = handler;
        let join_handle = std::thread::Builder::new()
            .name("tessel-mcp-render-test".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    if worker_shutdown.load(Ordering::Acquire) {
                        job.reply_error(tessel_ai::AiError::RendererUnavailable(
                            "GUI renderer is shutting down".into(),
                        ));
                        continue;
                    }
                    if job.is_client_cancelled() {
                        continue;
                    }
                    if job.is_deadline_expired() {
                        job.reply_deadline_timeout();
                        continue;
                    }
                    if job.requires_gpu() && device_lost.load(Ordering::Acquire) {
                        job.reply_error(tessel_ai::AiError::RendererUnavailable(
                            "GPU device lost; retry after viewport recovery".into(),
                        ));
                        continue;
                    }
                    handler(job, &worker_shutdown);
                }
            })
            .ok();
        Self {
            tx: Some(tx),
            shutdown,
            join_handle,
        }
    }
}

impl Drop for McpRenderWorker {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.tx.take();
        if let Some(handle) = self.join_handle.take() {
            let deadline = Instant::now() + WORKER_DROP_JOIN_TIMEOUT;
            while !handle.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                tracing::warn!(
                    "MCP render worker did not finish within {}ms during drop; continuing teardown",
                    WORKER_DROP_JOIN_TIMEOUT.as_millis()
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_read_chunk_job(
        id: u64,
        job_id: &str,
        store: Arc<Mutex<tessel_ai::ScreenshotChunkStore>>,
        cancelled: Arc<AtomicBool>,
        deadline: Instant,
    ) -> (McpRenderJob, mpsc::Receiver<Option<serde_json::Value>>) {
        let (reply_tx, reply_rx) = mpsc::channel();
        let job = McpRenderJob::ReadChunk {
            req_id: serde_json::json!(id),
            args: serde_json::json!({ "job_id": job_id, "chunk_index": 0 }),
            chunk_store: store,
            owner_ws_id: None,
            reply_tx,
            cancelled,
            deadline,
        };
        (job, reply_rx)
    }

    fn dispatch_read_chunk(job: McpRenderJob) {
        if let McpRenderJob::ReadChunk {
            req_id,
            args,
            chunk_store,
            owner_ws_id,
            reply_tx,
            ..
        } = job
        {
            execute_read_chunk_job(req_id, args, chunk_store, owner_ws_id, reply_tx);
        }
    }

    #[test]
    fn read_chunk_runs_asynchronously_off_calling_thread() {
        let store = Arc::new(Mutex::new(tessel_ai::ScreenshotChunkStore::new()));
        let desc = store
            .lock()
            .unwrap()
            .insert_image_for_owner(b"hello_png_bytes", "image/png", "png", 4, 4, 16_384, None)
            .unwrap();
        let job_id = desc["job_id"].as_str().unwrap().to_string();

        let worker =
            McpRenderWorker::with_custom_worker(4, Arc::new(AtomicBool::new(false)), |job, _| {
                dispatch_read_chunk(job)
            });
        let (job, rx) = make_read_chunk_job(
            42,
            &job_id,
            Arc::clone(&store),
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(5),
        );
        worker.submit_or_reply_busy(job);
        let resp = rx
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .expect("expected json-rpc reply");
        assert_eq!(resp["id"], 42);
        assert_eq!(resp["result"]["isError"], false);
    }

    #[test]
    fn full_queue_fails_closed_with_renderer_unavailable_without_blocking() {
        let gate = Arc::new(AtomicBool::new(false));
        let worker_gate = Arc::clone(&gate);
        let worker = McpRenderWorker::with_custom_worker(
            1,
            Arc::new(AtomicBool::new(false)),
            move |job, shutdown| {
                while !worker_gate.load(Ordering::Acquire) && !shutdown.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                dispatch_read_chunk(job);
            },
        );
        let store = Arc::new(Mutex::new(tessel_ai::ScreenshotChunkStore::new()));
        let desc = store
            .lock()
            .unwrap()
            .insert_image_for_owner(b"chunk_data", "image/png", "png", 2, 2, 16_384, None)
            .unwrap();
        let job_id = desc["job_id"].as_str().unwrap().to_string();
        let deadline = Instant::now() + Duration::from_secs(10);

        let (j1, rx1) = make_read_chunk_job(
            1,
            &job_id,
            Arc::clone(&store),
            Arc::new(AtomicBool::new(false)),
            deadline,
        );
        worker.submit_or_reply_busy(j1);
        std::thread::sleep(Duration::from_millis(30));

        let (j2, rx2) = make_read_chunk_job(
            2,
            &job_id,
            Arc::clone(&store),
            Arc::new(AtomicBool::new(false)),
            deadline,
        );
        worker.submit_or_reply_busy(j2);

        let t0 = Instant::now();
        let (j3, rx3) = make_read_chunk_job(
            3,
            &job_id,
            Arc::clone(&store),
            Arc::new(AtomicBool::new(false)),
            deadline,
        );
        worker.submit_or_reply_busy(j3);
        assert!(
            t0.elapsed() < Duration::from_millis(200),
            "submit must be non-blocking"
        );

        let resp3 = rx3
            .recv_timeout(Duration::from_millis(200))
            .unwrap()
            .expect("rejected job must receive error reply");
        assert_eq!(resp3["id"], 3);
        assert_eq!(resp3["result"]["isError"], true);
        let err_json: serde_json::Value =
            serde_json::from_str(resp3["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(err_json["code"], "RENDERER_UNAVAILABLE");

        gate.store(true, Ordering::Release);
        assert_eq!(
            rx1.recv_timeout(Duration::from_secs(3)).unwrap().unwrap()["result"]["isError"],
            false
        );
        assert_eq!(
            rx2.recv_timeout(Duration::from_secs(3)).unwrap().unwrap()["result"]["isError"],
            false
        );
    }

    #[test]
    fn expired_deadline_replies_with_structured_timeout_instead_of_dropping() {
        let worker =
            McpRenderWorker::with_custom_worker(4, Arc::new(AtomicBool::new(false)), |job, _| {
                dispatch_read_chunk(job)
            });
        let store = Arc::new(Mutex::new(tessel_ai::ScreenshotChunkStore::new()));
        let (job, rx) = make_read_chunk_job(
            55,
            "missing",
            store,
            Arc::new(AtomicBool::new(false)),
            Instant::now() - Duration::from_millis(10),
        );
        worker.submit_or_reply_busy(job);
        let resp = rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .expect("expired job must receive structured TIMEOUT reply");
        assert_eq!(resp["id"], 55);
        assert_eq!(resp["error"]["code"], -32001);
        assert_eq!(resp["error"]["data"]["code"], "TIMEOUT");
    }

    #[test]
    fn non_gpu_read_chunk_succeeds_even_when_device_lost() {
        let worker =
            McpRenderWorker::with_custom_worker(4, Arc::new(AtomicBool::new(true)), |job, _| {
                dispatch_read_chunk(job)
            });
        let store = Arc::new(Mutex::new(tessel_ai::ScreenshotChunkStore::new()));
        let (job, reply_rx) = make_read_chunk_job(
            88,
            "missing",
            store,
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(5),
        );
        worker.submit_or_reply_busy(job);
        let resp = reply_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .expect("ReadChunk must not fail with GPU device lost");
        let err_json: serde_json::Value =
            serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_ne!(err_json["code"], "RENDERER_UNAVAILABLE");
    }

    #[test]
    fn cancelled_job_is_skipped_by_worker() {
        let executed = Arc::new(AtomicBool::new(false));
        let executed_w = Arc::clone(&executed);
        let worker = McpRenderWorker::with_custom_worker(
            4,
            Arc::new(AtomicBool::new(false)),
            move |job, _| {
                executed_w.store(true, Ordering::Release);
                dispatch_read_chunk(job);
            },
        );
        let store = Arc::new(Mutex::new(tessel_ai::ScreenshotChunkStore::new()));
        let (job, rx) = make_read_chunk_job(
            9,
            "missing",
            store,
            Arc::new(AtomicBool::new(true)),
            Instant::now() + Duration::from_secs(5),
        );
        worker.submit_or_reply_busy(job);
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_err());
        assert!(!executed.load(Ordering::Acquire));
    }

    #[test]
    fn format_render_tool_reply_maps_timeout_to_jsonrpc_32001_with_hint() {
        let timeout_reply = format_render_tool_reply(
            serde_json::json!(77),
            "viewport_screenshot",
            Err(tessel_ai::AiError::Timeout {
                tool: "viewport_screenshot".into(),
                timeout_secs: 15,
                hint: "Retry with draft_mode=true or render_scale=0.5.".into(),
            }),
        );
        assert_eq!(timeout_reply["id"], 77);
        assert_eq!(timeout_reply["error"]["code"], -32001);
        assert_eq!(timeout_reply["error"]["data"]["code"], "TIMEOUT");
        assert_eq!(
            timeout_reply["error"]["data"]["tool"],
            "viewport_screenshot"
        );
        assert_eq!(timeout_reply["error"]["data"]["timeout_secs"], 15);
        assert!(timeout_reply["error"]["data"]["hint"]
            .as_str()
            .unwrap()
            .contains("draft_mode"));

        let arg_reply = format_render_tool_reply(
            serde_json::json!(78),
            "viewport_screenshot",
            Err(tessel_ai::AiError::InvalidArguments("bad format".into())),
        );
        assert_eq!(arg_reply["id"], 78);
        assert_eq!(arg_reply["result"]["isError"], true);
    }
}
