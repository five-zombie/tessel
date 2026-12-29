use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, RwLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const SLOW_MCP_DISPATCH_MS: u64 = 100;
const MAX_CONCURRENT_HTTP_WORKERS: usize = 16;
const MAX_PROGRESS_CHANNEL_CAPACITY: usize = 64;
const MAX_PROGRESS_DRAIN_PER_TICK: usize = 32;
/// Cloudflare-safe hard timeout for heavy render/export/batch MCP tools (strictly < 75s).
pub const HEAVY_MCP_TIMEOUT: Duration = Duration::from_secs(70);
/// Hard timeout for standard fast MCP tools (10-12s).
pub const STANDARD_MCP_TIMEOUT: Duration = Duration::from_secs(12);
/// Periodic SSE keepalive / heartbeat interval while waiting for long-running renders.
pub const DEFAULT_SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(3);

/// Runtime timeout and SSE streaming policy for the Live HTTP MCP server.
#[derive(Debug, Clone, Copy)]
pub struct LiveMcpHttpConfig {
    pub standard_timeout: Duration,
    pub heavy_timeout: Duration,
    pub sse_keepalive_interval: Duration,
}

impl Default for LiveMcpHttpConfig {
    fn default() -> Self {
        Self {
            standard_timeout: STANDARD_MCP_TIMEOUT,
            heavy_timeout: HEAVY_MCP_TIMEOUT,
            sse_keepalive_interval: DEFAULT_SSE_KEEPALIVE_INTERVAL,
        }
    }
}

/// Progress update emitted by long-running studio tools (e.g. grid/bookmark/turntable renders)
/// and streamed over SSE as MCP `notifications/progress`.
#[derive(Debug, Clone)]
pub struct McpProgressUpdate {
    pub progress: f64,
    pub total: Option<f64>,
    pub message: Option<String>,
}

struct ActiveWorkerGuard {
    active: Arc<AtomicUsize>,
}

impl Drop for ActiveWorkerGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

struct McpHttpMetrics {
    requests_total: AtomicU64,
    requests_completed: AtomicU64,
    requests_rejected: AtomicU64,
    requests_timed_out: AtomicU64,
    slow_requests_total: AtomicU64,
    total_latency_us: AtomicU64,
    max_latency_us: AtomicU64,
    last_latency_us: AtomicU64,
    log_limiter: crate::observability::LogRateLimiter,
}

impl Default for McpHttpMetrics {
    fn default() -> Self {
        Self {
            requests_total: AtomicU64::new(0),
            requests_completed: AtomicU64::new(0),
            requests_rejected: AtomicU64::new(0),
            requests_timed_out: AtomicU64::new(0),
            slow_requests_total: AtomicU64::new(0),
            total_latency_us: AtomicU64::new(0),
            max_latency_us: AtomicU64::new(0),
            last_latency_us: AtomicU64::new(0),
            log_limiter: crate::observability::LogRateLimiter::new(Duration::from_secs(10), 3),
        }
    }
}

impl McpHttpMetrics {
    fn record_latency(&self, elapsed: Duration) {
        let us = elapsed.as_micros().min(u128::from(u64::MAX)) as u64;
        self.requests_completed.fetch_add(1, Ordering::Relaxed);
        self.total_latency_us.fetch_add(us, Ordering::Relaxed);
        self.last_latency_us.store(us, Ordering::Relaxed);
        self.max_latency_us.fetch_max(us, Ordering::Relaxed);
        if elapsed.as_millis() as u64 >= SLOW_MCP_DISPATCH_MS {
            self.slow_requests_total.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct CancelOnDrop {
    flag: Arc<AtomicBool>,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.flag.store(true, Ordering::Release);
    }
}

/// Message sent from the local loopback MCP HTTP server to the live GUI main thread.
pub struct LiveMcpRequest {
    pub payload: Value,
    /// Optional opaque workspace ID extracted from the `X-Tessel-Workspace-Id` HTTP header.
    pub workspace_id: Option<String>,
    pub reply_tx: mpsc::Sender<Option<Value>>,
    pub progress_tx: Option<mpsc::SyncSender<McpProgressUpdate>>,
    pub cancelled: Arc<AtomicBool>,
    pub deadline: Instant,
}

impl LiveMcpRequest {
    /// Returns `true` if the HTTP caller timed out, disconnected, or its deadline elapsed.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire) || Instant::now() >= self.deadline
    }
}

const MAX_MCP_QUEUE: usize = 64;

/// Handle controlling a running loopback `127.0.0.1` MCP HTTP server.
pub struct LiveMcpServerHandle {
    pub port: u16,
    pub token: String,
    pub rx: mpsc::Receiver<LiveMcpRequest>,
    expected_auth: Arc<RwLock<String>>,
    stop: Arc<AtomicBool>,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl LiveMcpServerHandle {
    pub fn start(port: u16) -> std::io::Result<Self> {
        Self::start_with_token(port, generate_local_token())
    }

    pub fn start_with_token(port: u16, token: String) -> std::io::Result<Self> {
        Self::start_with_token_and_config(port, token, LiveMcpHttpConfig::default())
    }

    pub fn start_with_token_and_config(
        port: u16,
        token: String,
        config: LiveMcpHttpConfig,
    ) -> std::io::Result<Self> {
        let trimmed = token.trim().to_string();
        if trimmed.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "MCP bearer token must not be empty",
            ));
        }
        if config.standard_timeout.is_zero() || config.heavy_timeout.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "MCP HTTP timeouts must be greater than zero",
            ));
        }
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let bound_port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;

        let expected_auth = Arc::new(RwLock::new(format!("Bearer {trimmed}")));
        let auth_ref = Arc::clone(&expected_auth);
        let (tx, rx) = mpsc::sync_channel::<LiveMcpRequest>(MAX_MCP_QUEUE);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let metrics = Arc::new(McpHttpMetrics::default());
        let metrics_ref = Arc::clone(&metrics);
        let active_workers = Arc::new(AtomicUsize::new(0));

        let join_handle = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let prev = active_workers.fetch_add(1, Ordering::AcqRel);
                        if prev >= MAX_CONCURRENT_HTTP_WORKERS {
                            active_workers.fetch_sub(1, Ordering::AcqRel);
                            metrics_ref
                                .requests_rejected
                                .fetch_add(1, Ordering::Relaxed);
                            if let crate::observability::LogDecision::Emit { suppressed } =
                                metrics_ref.log_limiter.check("worker_pool_full")
                            {
                                tracing::warn!(
                                    suppressed,
                                    "Rejected MCP HTTP connection: worker pool full"
                                );
                            }
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_write_timeout(Some(Duration::from_millis(100)));
                            write_http(
                                &mut stream,
                                "503 Service Unavailable",
                                r#"{"error":"too many concurrent MCP connections"}"#,
                            );
                            continue;
                        }
                        let guard = ActiveWorkerGuard {
                            active: Arc::clone(&active_workers),
                        };
                        let current_auth = auth_ref.read().map(|g| g.clone()).unwrap_or_default();
                        let tx_clone = tx.clone();
                        let metrics_clone = Arc::clone(&metrics_ref);
                        let stop_clone = Arc::clone(&stop_flag);
                        let spawn_res = std::thread::Builder::new()
                            .name("tessel-mcp-http-worker".into())
                            .spawn(move || {
                                let _guard = guard;
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                                handle_http_connection(
                                    &mut stream,
                                    &current_auth,
                                    &tx_clone,
                                    &metrics_clone,
                                    &stop_clone,
                                    config,
                                );
                            });
                        if let Err(err) = spawn_res {
                            if let crate::observability::LogDecision::Emit { suppressed } =
                                metrics_ref.log_limiter.check("worker_spawn_failed")
                            {
                                tracing::warn!(
                                    suppressed,
                                    error = %err,
                                    "Failed to spawn MCP HTTP worker thread"
                                );
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "MCP HTTP listener accept error; stopping");
                        break;
                    }
                }
            }
        });

        Ok(Self {
            port: bound_port,
            token: trimmed,
            rx,
            expected_auth,
            stop,
            join_handle: Some(join_handle),
        })
    }

    /// Rotates the active bearer token in place without restarting the listening socket.
    /// Ignores empty/whitespace-only tokens to prevent disabling authentication.
    pub fn set_token(&mut self, new_token: String) {
        let trimmed = new_token.trim().to_string();
        if trimmed.is_empty() {
            tracing::warn!("Refused to rotate MCP bearer token to an empty value");
            return;
        }
        let mut guard = self
            .expected_auth
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = format!("Bearer {trimmed}");
        self.token = trimmed;
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for LiveMcpServerHandle {
    fn drop(&mut self) {
        self.stop();
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

pub fn generate_local_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_ok() {
        return format_token_hex(&bytes);
    }
    #[cfg(unix)]
    {
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            if f.read_exact(&mut bytes).is_ok() {
                return format_token_hex(&bytes);
            }
        }
    }
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let pid = u64::from(std::process::id());
    let mut h1 = RandomState::new().build_hasher();
    h1.write_u128(nanos);
    h1.write_u64(pid);
    let mut h2 = RandomState::new().build_hasher();
    h2.write_u64(h1.finish());
    h2.write_u128(nanos.rotate_left(17));
    bytes[..8].copy_from_slice(&h1.finish().to_le_bytes());
    bytes[8..].copy_from_slice(&h2.finish().to_le_bytes());
    format_token_hex(&bytes)
}

fn format_token_hex(bytes: &[u8; 16]) -> String {
    let mut hex = String::with_capacity(36);
    hex.push_str("tsl_");
    for b in bytes {
        let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x}"));
    }
    hex
}

const MAX_HTTP_HEADER_LINE_BYTES: u64 = 8 * 1024;
const MAX_HTTP_HEADERS: usize = 64;
const MAX_HTTP_READ_DEADLINE: Duration = Duration::from_secs(5);

enum LineReadError {
    Io,
    TooLong,
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn parse_strict_ascii_port(port: &str) -> Option<u16> {
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    port.parse::<u16>().ok().filter(|&n| n > 0)
}

fn parse_strict_content_length(raw: &str) -> Option<usize> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<usize>().ok()
}

fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if !addr.eq_ignore_ascii_case("::1") {
            return false;
        }
        return after.is_empty()
            || after
                .strip_prefix(':')
                .is_some_and(|p| parse_strict_ascii_port(p).is_some());
    }
    let (name, port) = match trimmed.split_once(':') {
        Some((n, p)) => (n, Some(p)),
        None => (trimmed, None),
    };
    if let Some(p) = port {
        if parse_strict_ascii_port(p).is_none() {
            return false;
        }
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost"
    )
}

fn is_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    if !matches!(parsed.path(), "" | "/") || parsed.query().is_some() || parsed.fragment().is_some()
    {
        return false;
    }
    match parsed.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn is_heavy_tool_name(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "viewport_render_turntable_gif"
            | "viewport_screenshot"
            | "viewport_screenshot_grid"
            | "viewport_render_bookmarks"
            | "viewport_render_queue"
            | "viewport_walkthrough_move"
            | "viewport_walkthrough_follow_path"
            | "project_export"
            | "project_open"
            | "project_save"
            | "project_import_module"
            | "project_convert_legacy"
            | "scene_batch"
            | "tessel_change"
            | "mesh_bake_maps"
            | "mesh_bake_vat"
            | "mesh_fill_smart_material"
            | "mesh_boolean"
            | "mesh_bridge"
            | "mesh_unwrap_auto"
            | "mesh_smooth_subdivide"
            | "voxel_convert_to_lowpoly"
    )
}

#[cfg(test)]
fn request_timeout_for_payload(payload: &Value) -> Duration {
    request_timeout_for_payload_with_config(payload, LiveMcpHttpConfig::default())
}

fn request_timeout_for_payload_with_config(payload: &Value, config: LiveMcpHttpConfig) -> Duration {
    let method = payload.get("method").and_then(Value::as_str).unwrap_or("");
    if method == "tools/call" {
        let tool_name = payload
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if is_heavy_tool_name(tool_name) {
            return config.heavy_timeout;
        }
    } else if method == "resources/read" {
        let uri = payload
            .get("params")
            .and_then(|p| p.get("uri"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if uri == "tessel://viewport/preview" {
            return config.heavy_timeout;
        }
    }
    config.standard_timeout
}

fn sanitize_tool_label(raw: &str) -> String {
    let redacted = crate::observability::redact_sensitive_text(raw);
    let cleaned: String = redacted
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect();
    if cleaned.is_empty() {
        "unknown".into()
    } else {
        cleaned
    }
}

fn validate_progress_token(val: &Value) -> Option<Value> {
    match val {
        Value::String(s) => {
            if !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control) {
                Some(Value::String(s.clone()))
            } else {
                None
            }
        }
        Value::Number(n) if n.is_i64() || n.is_u64() => Some(Value::Number(n.clone())),
        _ => None,
    }
}

fn timeout_hint_for_tool(tool_name: &str) -> &'static str {
    match tool_name {
        "viewport_screenshot" | "viewport_screenshot_grid" => {
            "Retry with draft_mode=true, render_scale=0.5, format='jpeg', quality=75, or chunked=true to stay well under proxy timeouts."
        }
        "tessel://viewport/preview" => {
            "Enable draft_mode or call viewport_screenshot with draft_mode=true, render_scale=0.5, format='jpeg', or chunked=true."
        }
        "viewport_render_bookmarks" | "viewport_render_queue" => {
            "Pass prefix to save files instead of inline images, reduce queue/bookmark count, or use draft_mode=true, render_scale=0.5, and format='jpeg'."
        }
        "viewport_render_turntable_gif" => {
            "Reduce frames (e.g. 8-12) or width/height (e.g. 256) and retry."
        }
        "scene_batch" => {
            "Split large batches into smaller chunks (e.g. 32-64 calls) and pass compact=true."
        }
        "tessel_change" => {
            "Reduce max_targets (e.g. 50-100) or execution_deadline_ms and paginate with cursor/next_cursor."
        }
        "project_import_module" | "project_convert_legacy" | "project_open" | "project_save" => {
            "Large modular bundles or legacy archives may take longer; retry or split heavy groups into smaller .tessel modules."
        }
        "project_export"
        | "mesh_bake_maps"
        | "mesh_bake_vat"
        | "mesh_fill_smart_material"
        | "mesh_unwrap_auto"
        | "mesh_smooth_subdivide" => {
            "Reduce texture resolution, subdivision iterations, or mesh complexity, or decimate the mesh first."
        }
        _ => "The studio main thread did not finish in time; verify Tessel is responsive and retry.",
    }
}

/// Builds a structured JSON-RPC 2.0 `TIMEOUT` error envelope with an actionable recovery hint.
pub fn build_timeout_jsonrpc_error(id: Value, tool_name: &str, timeout: Duration) -> Value {
    let safe_tool = sanitize_tool_label(tool_name);
    let timeout_secs = timeout.as_secs();
    let timeout_ms = timeout.as_millis().min(u128::from(u64::MAX)) as u64;
    let err = crate::error::AiError::Timeout {
        tool: safe_tool.clone(),
        timeout_secs,
        hint: timeout_hint_for_tool(&safe_tool).to_string(),
    };
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32001,
            "message": err.to_string(),
            "data": {
                "ok": false,
                "code": err.structured_code(),
                "tool": safe_tool,
                "timeout_secs": timeout_secs,
                "timeout_ms": timeout_ms,
                "hint": err.hint()
            }
        }
    })
}

fn header_accepts_sse(accept_value: &str) -> bool {
    accept_value.split(',').any(|part| {
        let mut segments = part.split(';');
        let Some(mime) = segments.next().map(str::trim) else {
            return false;
        };
        if !mime.eq_ignore_ascii_case("text/event-stream") {
            return false;
        }
        for param in segments {
            let Some((k, v)) = param.split_once('=') else {
                continue;
            };
            if k.trim().eq_ignore_ascii_case("q") {
                let q = v.trim().parse::<f32>().ok();
                if !q.is_some_and(|val| val.is_finite() && val > 0.0) {
                    return false;
                }
            }
        }
        true
    })
}

fn read_bounded_line<R: BufRead>(reader: &mut R, out: &mut String) -> Result<usize, LineReadError> {
    out.clear();
    let n = reader
        .by_ref()
        .take(MAX_HTTP_HEADER_LINE_BYTES + 1)
        .read_line(out)
        .map_err(|_| LineReadError::Io)?;
    if n as u64 > MAX_HTTP_HEADER_LINE_BYTES
        || (n > 0 && !out.ends_with('\n') && n as u64 >= MAX_HTTP_HEADER_LINE_BYTES)
    {
        return Err(LineReadError::TooLong);
    }
    Ok(n)
}

fn handle_http_connection(
    stream: &mut std::net::TcpStream,
    expected_auth: &str,
    tx: &mpsc::SyncSender<LiveMcpRequest>,
    metrics: &McpHttpMetrics,
    stop: &AtomicBool,
    config: LiveMcpHttpConfig,
) {
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);

    let read_start = Instant::now();
    let mut request_line = String::new();
    match read_bounded_line(&mut reader, &mut request_line) {
        Ok(0) | Err(LineReadError::Io) => return,
        Err(LineReadError::TooLong) => {
            metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
            write_http(
                stream,
                "431 Request Header Fields Too Large",
                r#"{"error":"request line too long"}"#,
            );
            return;
        }
        Ok(_) => {}
    }

    let req_parts: Vec<&str> = request_line
        .trim_end_matches(['\r', '\n'])
        .split(' ')
        .collect();
    let valid_http_version = req_parts
        .get(2)
        .is_some_and(|v| matches!(*v, "HTTP/1.1" | "HTTP/1.0"));
    if req_parts.len() != 3 || !valid_http_version {
        metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
        write_http(
            stream,
            "400 Bad Request",
            r#"{"error":"malformed HTTP request line"}"#,
        );
        return;
    }
    let is_http_1_1 = req_parts[2] == "HTTP/1.1";
    let is_health = req_parts[0] == "GET" && req_parts[1] == "/health";
    let is_mcp = req_parts[0] == "POST" && req_parts[1] == "/mcp";
    if !is_health && !is_mcp {
        metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
        write_http(
            stream,
            "404 Not Found",
            r#"{"error":"use POST /mcp or GET /health"}"#,
        );
        return;
    }
    if is_mcp {
        metrics.requests_total.fetch_add(1, Ordering::Relaxed);
    }

    let mut content_length: Option<usize> = None;
    let mut bad_framing = false;
    let mut authorized = false;
    let mut seen_auth = false;
    let mut seen_host = false;
    let mut seen_origin = false;
    let mut bad_host_or_origin = false;
    let mut accepts_sse = false;
    let mut workspace_id_header: Option<String> = None;
    let mut header_count: usize = 0;
    let mut header = String::new();
    loop {
        if read_start.elapsed() > MAX_HTTP_READ_DEADLINE {
            metrics.requests_timed_out.fetch_add(1, Ordering::Relaxed);
            write_http(
                stream,
                "408 Request Timeout",
                r#"{"error":"header timeout"}"#,
            );
            return;
        }
        match read_bounded_line(&mut reader, &mut header) {
            Ok(0) => break,
            Ok(_) => {}
            Err(LineReadError::Io) => return,
            Err(LineReadError::TooLong) => {
                metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
                write_http(
                    stream,
                    "431 Request Header Fields Too Large",
                    r#"{"error":"header line too long"}"#,
                );
                return;
            }
        }
        // Reject RFC 7230 obs-fold continuation lines BEFORE trimming whitespace (SEC-09).
        if header.starts_with(' ') || header.starts_with('\t') {
            bad_framing = true;
            continue;
        }
        let trimmed = header.trim();
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HTTP_HEADERS {
            metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
            write_http(
                stream,
                "431 Request Header Fields Too Large",
                r#"{"error":"too many headers"}"#,
            );
            return;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            bad_framing = true;
            continue;
        };
        if k.is_empty() || k.bytes().any(|b| b.is_ascii_whitespace()) {
            bad_framing = true;
            continue;
        }
        if k.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                bad_framing = true;
            } else {
                match parse_strict_content_length(v) {
                    Some(n) => content_length = Some(n),
                    None => bad_framing = true,
                }
            }
        } else if k.eq_ignore_ascii_case("transfer-encoding") {
            bad_framing = true;
        } else if k.eq_ignore_ascii_case("authorization") {
            if seen_auth {
                bad_framing = true;
            } else {
                seen_auth = true;
                if !expected_auth.is_empty()
                    && constant_time_eq(v.trim().as_bytes(), expected_auth.as_bytes())
                {
                    authorized = true;
                }
            }
        } else if k.eq_ignore_ascii_case("host") {
            if seen_host {
                bad_framing = true;
            } else {
                seen_host = true;
                if !is_loopback_host(v) {
                    bad_host_or_origin = true;
                }
            }
        } else if k.eq_ignore_ascii_case("origin") {
            if seen_origin {
                bad_framing = true;
            } else {
                seen_origin = true;
                if !is_loopback_origin(v) {
                    bad_host_or_origin = true;
                }
            }
        } else if k.eq_ignore_ascii_case("accept") && header_accepts_sse(v) {
            accepts_sse = true;
        } else if k.eq_ignore_ascii_case(super::workspace::WORKSPACE_ID_HEADER) {
            if workspace_id_header.is_some() {
                bad_framing = true;
            } else {
                workspace_id_header = Some(v.trim().to_string());
            }
        }
    }
    if is_http_1_1 && !seen_host {
        bad_framing = true;
    }

    if bad_host_or_origin {
        metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
        if let crate::observability::LogDecision::Emit { suppressed } =
            metrics.log_limiter.check("bad_host_or_origin")
        {
            tracing::warn!(
                suppressed,
                "Rejected MCP HTTP request with non-loopback host or origin"
            );
        }
        write_http(
            stream,
            "403 Forbidden",
            r#"{"error":"loopback host/origin required"}"#,
        );
        return;
    }

    if !authorized {
        metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
        if let crate::observability::LogDecision::Emit { suppressed } =
            metrics.log_limiter.check("unauthorized")
        {
            tracing::warn!(suppressed, "Rejected unauthorized MCP HTTP request");
        }
        write_http(
            stream,
            "401 Unauthorized",
            r#"{"error":"invalid bearer token"}"#,
        );
        return;
    }

    if bad_framing {
        metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
        write_http(
            stream,
            "400 Bad Request",
            r#"{"error":"invalid or unsupported framing headers"}"#,
        );
        return;
    }

    if is_health {
        let completed = metrics.requests_completed.load(Ordering::Relaxed);
        let total_us = metrics.total_latency_us.load(Ordering::Relaxed);
        let avg_latency_ms = if completed > 0 {
            (total_us as f64 / completed as f64) / 1000.0
        } else {
            0.0
        };
        let max_latency_ms = metrics.max_latency_us.load(Ordering::Relaxed) as f64 / 1000.0;
        let last_latency_ms = metrics.last_latency_us.load(Ordering::Relaxed) as f64 / 1000.0;
        let health = json!({
            "status": "ok",
            "queue_capacity": MAX_MCP_QUEUE,
            "requests_total": metrics.requests_total.load(Ordering::Relaxed),
            "requests_completed": completed,
            "requests_rejected": metrics.requests_rejected.load(Ordering::Relaxed),
            "requests_timed_out": metrics.requests_timed_out.load(Ordering::Relaxed),
            "slow_requests_total": metrics.slow_requests_total.load(Ordering::Relaxed),
            "avg_latency_ms": avg_latency_ms,
            "max_latency_ms": max_latency_ms,
            "last_latency_ms": last_latency_ms,
        });
        write_http(stream, "200 OK", &health.to_string());
        return;
    }

    let content_length = content_length.unwrap_or(0);
    if content_length == 0 || content_length > 2 * 1024 * 1024 {
        metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
        write_http(
            stream,
            "400 Bad Request",
            r#"{"error":"invalid content-length"}"#,
        );
        return;
    }

    let mut body = Vec::with_capacity(content_length.min(64 * 1024));
    let mut chunk_buf = [0u8; 4096];
    while body.len() < content_length {
        if read_start.elapsed() > MAX_HTTP_READ_DEADLINE {
            metrics.requests_timed_out.fetch_add(1, Ordering::Relaxed);
            write_http(
                stream,
                "408 Request Timeout",
                r#"{"error":"body read timeout"}"#,
            );
            return;
        }
        let want = (content_length - body.len()).min(chunk_buf.len());
        match reader.read(&mut chunk_buf[..want]) {
            Ok(0) => {
                metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
                write_http(stream, "400 Bad Request", r#"{"error":"incomplete body"}"#);
                return;
            }
            Ok(n) => body.extend_from_slice(&chunk_buf[..n]),
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                metrics.requests_timed_out.fetch_add(1, Ordering::Relaxed);
                write_http(
                    stream,
                    "408 Request Timeout",
                    r#"{"error":"body read timeout"}"#,
                );
                return;
            }
            Err(_) => {
                metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
                write_http(stream, "400 Bad Request", r#"{"error":"incomplete body"}"#);
                return;
            }
        }
    }

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(err) => {
            metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
            let msg = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("parse error: {err}") }
            });
            write_http(stream, "400 Bad Request", &msg.to_string());
            return;
        }
    };

    let payload =
        crate::translator::dispatch::normalize_mcp_tools_call_request(&payload).unwrap_or(payload);

    let timeout = request_timeout_for_payload_with_config(&payload, config);
    let is_notification = payload
        .get("method")
        .and_then(Value::as_str)
        .is_some_and(|m| m.starts_with("notifications/"))
        || payload.get("id").is_none();
    let use_sse = accepts_sse && !is_notification;
    let request_id = payload.get("id").cloned().unwrap_or(Value::Null);
    let progress_token = payload
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("progressToken"))
        .and_then(validate_progress_token);
    let raw_tool_label = payload
        .get("params")
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .or_else(|| {
            if payload.get("method").and_then(Value::as_str) == Some("resources/read") {
                payload
                    .get("params")
                    .and_then(|p| p.get("uri"))
                    .and_then(Value::as_str)
            } else {
                None
            }
        })
        .or_else(|| payload.get("method").and_then(Value::as_str))
        .unwrap_or("unknown");
    let tool_label = sanitize_tool_label(raw_tool_label);
    let started = Instant::now();
    let deadline = started + timeout;
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel_guard = CancelOnDrop {
        flag: Arc::clone(&cancelled),
    };
    let (reply_tx, reply_rx) = mpsc::channel();
    let (progress_tx, progress_rx) = if use_sse {
        let (ptx, prx) = mpsc::sync_channel::<McpProgressUpdate>(MAX_PROGRESS_CHANNEL_CAPACITY);
        (Some(ptx), Some(prx))
    } else {
        (None, None)
    };
    match tx.try_send(LiveMcpRequest {
        payload,
        workspace_id: workspace_id_header,
        reply_tx,
        progress_tx,
        cancelled,
        deadline,
    }) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(_)) => {
            metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(
                queue_capacity = MAX_MCP_QUEUE,
                "MCP HTTP queue full; shedding request"
            );
            write_http(
                stream,
                "429 Too Many Requests",
                r#"{"error":"studio busy; request queue full"}"#,
            );
            return;
        }
        Err(mpsc::TrySendError::Disconnected(_)) => {
            metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
            write_http(
                stream,
                "503 Service Unavailable",
                r#"{"error":"studio unavailable"}"#,
            );
            return;
        }
    }

    let keepalive_interval = config.sse_keepalive_interval.max(Duration::from_millis(10));
    let mut last_sse_emit = Instant::now();
    let mut emitted_any_progress = false;
    let mut sse_headers_sent = false;

    let set_bounded_write_timeout = |s: &mut std::net::TcpStream, rem: Duration| {
        let wt = rem
            .min(Duration::from_secs(5))
            .max(Duration::from_millis(50));
        let _ = s.set_write_timeout(Some(wt));
    };

    loop {
        if let Some(ref prx) = progress_rx {
            let mut drained = 0usize;
            while drained < MAX_PROGRESS_DRAIN_PER_TICK {
                if stop.load(Ordering::Relaxed)
                    || deadline.saturating_duration_since(Instant::now()).is_zero()
                {
                    break;
                }
                let Ok(upd) = prx.try_recv() else {
                    break;
                };
                drained += 1;
                emitted_any_progress = true;
                last_sse_emit = Instant::now();
                let rem = deadline.saturating_duration_since(Instant::now());
                set_bounded_write_timeout(stream, rem);
                if !sse_headers_sent {
                    if write_sse_headers(stream).is_err() {
                        return;
                    }
                    sse_headers_sent = true;
                }
                let write_res = if let Some(ref tok) = progress_token {
                    let mut p = json!({
                        "progressToken": tok,
                        "progress": upd.progress
                    });
                    if let Some(tot) = upd.total {
                        p["total"] = json!(tot);
                    }
                    if let Some(ref msg) = upd.message {
                        p["message"] = json!(msg);
                    }
                    let notif = json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": p
                    });
                    write_sse_message(stream, &notif.to_string())
                } else {
                    let note = upd.message.as_deref().unwrap_or("progress");
                    write_sse_comment(stream, note)
                };
                if write_res.is_err() {
                    return;
                }
            }
        }

        if stop.load(Ordering::Relaxed) {
            metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
            if sse_headers_sent {
                let err_msg = json!({
                    "jsonrpc": "2.0",
                    "id": request_id,
                    "error": { "code": -32000, "message": "studio shutting down" }
                });
                let _ = write_sse_message(stream, &err_msg.to_string());
            } else {
                write_http(
                    stream,
                    "503 Service Unavailable",
                    r#"{"error":"studio shutting down"}"#,
                );
            }
            return;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            metrics.requests_timed_out.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(
                tool = %tool_label,
                timeout_s = timeout.as_secs(),
                "MCP HTTP request timed out waiting for studio main thread"
            );
            let timeout_body =
                build_timeout_jsonrpc_error(request_id, &tool_label, timeout).to_string();
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            if use_sse {
                if !sse_headers_sent && write_sse_headers(stream).is_err() {
                    return;
                }
                let _ = write_sse_message(stream, &timeout_body);
            } else {
                write_http(stream, "200 OK", &timeout_body);
            }
            return;
        }
        let wait_step = if use_sse {
            let until_keepalive = keepalive_interval.saturating_sub(last_sse_emit.elapsed());
            remaining
                .min(until_keepalive.max(Duration::from_millis(5)))
                .min(Duration::from_millis(25))
        } else {
            remaining.min(Duration::from_millis(50))
        };
        match reply_rx.recv_timeout(wait_step) {
            Ok(Some(resp)) => {
                // Drain any final progress updates queued right before the reply arrived.
                if let Some(ref prx) = progress_rx {
                    let mut drained = 0usize;
                    while drained < MAX_PROGRESS_DRAIN_PER_TICK {
                        let Ok(upd) = prx.try_recv() else {
                            break;
                        };
                        drained += 1;
                        let rem = deadline.saturating_duration_since(Instant::now());
                        if rem.is_zero() {
                            break;
                        }
                        if let Some(ref tok) = progress_token {
                            set_bounded_write_timeout(stream, rem);
                            if !sse_headers_sent {
                                if write_sse_headers(stream).is_err() {
                                    return;
                                }
                                sse_headers_sent = true;
                            }
                            let mut p = json!({
                                "progressToken": tok,
                                "progress": upd.progress
                            });
                            if let Some(tot) = upd.total {
                                p["total"] = json!(tot);
                            }
                            if let Some(ref msg) = upd.message {
                                p["message"] = json!(msg);
                            }
                            let notif = json!({
                                "jsonrpc": "2.0",
                                "method": "notifications/progress",
                                "params": p
                            });
                            if write_sse_message(stream, &notif.to_string()).is_err() {
                                return;
                            }
                        }
                    }
                }
                let elapsed = started.elapsed();
                if resp
                    .get("error")
                    .and_then(|e| e.get("code"))
                    .and_then(Value::as_i64)
                    == Some(-32001)
                {
                    metrics.requests_timed_out.fetch_add(1, Ordering::Relaxed);
                } else {
                    metrics.record_latency(elapsed);
                }
                let elapsed_ms = elapsed.as_millis() as u64;
                if elapsed_ms >= SLOW_MCP_DISPATCH_MS {
                    tracing::warn!(
                        tool = %tool_label,
                        elapsed_ms,
                        "Slow live MCP HTTP dispatch on studio main thread"
                    );
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                set_bounded_write_timeout(stream, rem);
                if use_sse {
                    if !sse_headers_sent && write_sse_headers(stream).is_err() {
                        return;
                    }
                    let _ = write_sse_message(stream, &resp.to_string());
                } else {
                    write_http(stream, "200 OK", &resp.to_string());
                }
                return;
            }
            Ok(None) => {
                metrics.record_latency(started.elapsed());
                if !sse_headers_sent {
                    write_http(stream, "202 Accepted", "{}");
                }
                return;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if use_sse && last_sse_emit.elapsed() >= keepalive_interval {
                    last_sse_emit = Instant::now();
                    let rem = deadline.saturating_duration_since(Instant::now());
                    set_bounded_write_timeout(stream, rem);
                    if !sse_headers_sent {
                        if write_sse_headers(stream).is_err() {
                            return;
                        }
                        sse_headers_sent = true;
                    }
                    if write_sse_comment(stream, "keepalive").is_err() {
                        return;
                    }
                    if let Some(ref tok) = progress_token {
                        if !emitted_any_progress {
                            let notif = json!({
                                "jsonrpc": "2.0",
                                "method": "notifications/progress",
                                "params": {
                                    "progressToken": tok,
                                    "progress": 0,
                                    "message": format!("Processing '{tool_label}'...")
                                }
                            });
                            if write_sse_message(stream, &notif.to_string()).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if deadline.saturating_duration_since(Instant::now()).is_zero() {
                    metrics.requests_timed_out.fetch_add(1, Ordering::Relaxed);
                    let timeout_body =
                        build_timeout_jsonrpc_error(request_id, &tool_label, timeout).to_string();
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                    if use_sse {
                        if !sse_headers_sent && write_sse_headers(stream).is_err() {
                            return;
                        }
                        let _ = write_sse_message(stream, &timeout_body);
                    } else {
                        write_http(stream, "200 OK", &timeout_body);
                    }
                    return;
                }
                metrics.requests_rejected.fetch_add(1, Ordering::Relaxed);
                if sse_headers_sent {
                    let err_msg = json!({
                        "jsonrpc": "2.0",
                        "id": request_id,
                        "error": { "code": -32000, "message": "studio unavailable" }
                    });
                    let _ = write_sse_message(stream, &err_msg.to_string());
                } else {
                    write_http(
                        stream,
                        "503 Service Unavailable",
                        r#"{"error":"studio unavailable"}"#,
                    );
                }
                return;
            }
        }
    }
}

fn write_http(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn write_sse_headers(stream: &mut std::net::TcpStream) -> std::io::Result<()> {
    let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nX-Accel-Buffering: no\r\nConnection: close\r\n\r\n";
    stream.write_all(headers.as_bytes())?;
    stream.flush()
}

fn write_sse_comment(stream: &mut std::net::TcpStream, comment: &str) -> std::io::Result<()> {
    let sanitized = comment.replace(['\r', '\n'], " ");
    let line = format!(": {sanitized}\n\n");
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

fn write_sse_message(stream: &mut std::net::TcpStream, data: &str) -> std::io::Result<()> {
    let sanitized = data.replace(['\r', '\n'], " ");
    let event = format!("event: message\ndata: {sanitized}\n\n");
    stream.write_all(event.as_bytes())?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_mcp_http_enforces_bearer_auth_and_forwards_jsonrpc() {
        let handle = LiveMcpServerHandle::start(0).unwrap();
        let addr = format!("127.0.0.1:{}", handle.port);

        // Unauthorized request must get 401
        let mut s1 = std::net::TcpStream::connect(&addr).unwrap();
        let req1 = "POST /mcp HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}";
        s1.write_all(req1.as_bytes()).unwrap();
        let mut out1 = String::new();
        s1.read_to_string(&mut out1).unwrap();
        assert!(out1.starts_with("HTTP/1.1 401"));

        // Authorized request must reach channel and receive response
        let token = handle.token.clone();
        let addr_c = addr.clone();
        let client_thread = std::thread::spawn(move || {
            let mut s2 = std::net::TcpStream::connect(&addr_c).unwrap();
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#;
            let req2 = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s2.write_all(req2.as_bytes()).unwrap();
            let mut out2 = String::new();
            s2.read_to_string(&mut out2).unwrap();
            out2
        });

        let live_req = handle.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(live_req.payload["method"], "initialize");
        live_req
            .reply_tx
            .send(Some(
                json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }),
            ))
            .unwrap();

        let response_text = client_thread.join().unwrap();
        assert!(response_text.starts_with("HTTP/1.1 200"));
        assert!(response_text.contains("\"ok\":true"));

        // Unauthorized GET /health must get 401
        let mut s3_unauth = std::net::TcpStream::connect(&addr).unwrap();
        s3_unauth
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .unwrap();
        let mut out3_unauth = String::new();
        s3_unauth.read_to_string(&mut out3_unauth).unwrap();
        assert!(out3_unauth.starts_with("HTTP/1.1 401"));

        // Authorized GET /health returns 200 OK with counters
        let mut s3 = std::net::TcpStream::connect(&addr).unwrap();
        let health_req = format!(
            "GET /health HTTP/1.1\r\nHost: [::1]:{}\r\nAuthorization: Bearer {}\r\n\r\n",
            handle.port, handle.token
        );
        s3.write_all(health_req.as_bytes()).unwrap();
        let mut out3 = String::new();
        s3.read_to_string(&mut out3).unwrap();
        assert!(out3.starts_with("HTTP/1.1 200"));
        assert!(out3.contains("\"status\":\"ok\""));
        assert!(out3.contains("\"requests_total\":2"));
        assert!(out3.contains("\"requests_completed\":1"));
        assert!(out3.contains("\"requests_rejected\":2"));
        assert!(out3.contains("\"avg_latency_ms\":"));
        assert!(out3.contains("\"max_latency_ms\":"));
        assert!(out3.contains("\"slow_requests_total\":"));
    }

    #[test]
    fn hardening_rejects_spoofed_origin_bad_framing_oversized_header_and_empty_token() {
        assert!(LiveMcpServerHandle::start_with_token(0, "   ".into()).is_err());
        assert!(is_loopback_host("127.0.0.1:38421"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("[::1]"));
        assert!(is_loopback_host("[::1]:38421"));
        assert!(!is_loopback_host("localhost.attacker.example"));
        assert!(!is_loopback_host("[::1]:0"));

        assert!(is_loopback_origin("http://127.0.0.1:38421"));
        assert!(is_loopback_origin("http://localhost:8080"));
        assert!(is_loopback_origin("http://[::1]:38421"));
        assert!(!is_loopback_origin("http://localhost.attacker.example"));
        assert!(!is_loopback_origin("http://127.0.0.1.evil.com"));
        assert!(!is_loopback_origin("http://user:pass@localhost"));

        let handle = LiveMcpServerHandle::start(0).unwrap();
        let addr = format!("127.0.0.1:{}", handle.port);

        // Spoofed Origin -> 403
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://localhost.attacker.example\r\nAuthorization: Bearer {}\r\nContent-Length: 2\r\n\r\n{{}}",
            handle.token
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 403"), "got: {out}");

        // Duplicate Content-Length -> 400
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}",
            handle.token
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 400"), "got: {out}");

        // Transfer-Encoding -> 400
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            handle.token
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 400"), "got: {out}");

        // Oversized header > 8 KiB -> 431
        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        let big = "a".repeat(9000);
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Big: {big}\r\nAuthorization: Bearer {}\r\nContent-Length: 2\r\n\r\n{{}}",
            handle.token
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 431"), "got: {out}");
    }

    #[test]
    fn heavy_render_tools_get_cloudflare_safe_http_timeout() {
        for heavy_tool in [
            "viewport_render_turntable_gif",
            "viewport_screenshot",
            "viewport_screenshot_grid",
            "viewport_render_bookmarks",
            "scene_batch",
            "tessel_change",
            "project_export",
            "project_open",
            "project_save",
            "project_import_module",
            "project_convert_legacy",
            "mesh_boolean",
            "mesh_bridge",
            "voxel_convert_to_lowpoly",
        ] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": heavy_tool, "arguments": {} }
            });
            let t = request_timeout_for_payload(&req);
            assert_eq!(t, HEAVY_MCP_TIMEOUT);
            assert!(
                t < Duration::from_secs(75),
                "must stay below 75s Cloudflare budget"
            );
        }

        let preview_res_req = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "resources/read",
            "params": { "uri": "tessel://viewport/preview" }
        });
        assert_eq!(
            request_timeout_for_payload(&preview_res_req),
            HEAVY_MCP_TIMEOUT
        );

        let inspect_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "scene_inspect", "arguments": {} }
        });
        let std_t = request_timeout_for_payload(&inspect_req);
        assert_eq!(std_t, STANDARD_MCP_TIMEOUT);
        assert!((10..=12).contains(&std_t.as_secs()));
    }

    #[test]
    fn timeout_returns_structured_jsonrpc_error_with_hint() {
        let cfg = LiveMcpHttpConfig {
            standard_timeout: Duration::from_millis(80),
            heavy_timeout: Duration::from_millis(80),
            sse_keepalive_interval: Duration::from_millis(25),
        };
        let handle = LiveMcpServerHandle::start_with_token_and_config(
            0,
            "tsl_timeout_test_token".into(),
            cfg,
        )
        .unwrap();
        let addr = format!("127.0.0.1:{}", handle.port);

        let mut s = std::net::TcpStream::connect(&addr).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":42,"method":"tools/call","params":{"name":"viewport_screenshot","arguments":{}}}"#;
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{body}",
            handle.token,
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        // Hold the received request without replying so the timeout fires.
        let _held = handle.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK"), "got: {out}");
        let json_part = out.split("\r\n\r\n").nth(1).unwrap();
        let parsed: Value = serde_json::from_str(json_part).unwrap();
        assert_eq!(parsed["id"], 42);
        assert_eq!(parsed["error"]["code"], -32001);
        assert_eq!(parsed["error"]["data"]["code"], "TIMEOUT");
        assert!(parsed["error"]["data"]["hint"]
            .as_str()
            .unwrap()
            .contains("draft_mode"));
    }

    #[test]
    fn sse_stream_emits_keepalive_progress_notifications_and_final_response() {
        let cfg = LiveMcpHttpConfig {
            standard_timeout: Duration::from_secs(5),
            heavy_timeout: Duration::from_secs(5),
            sse_keepalive_interval: Duration::from_millis(20),
        };
        let handle =
            LiveMcpServerHandle::start_with_token_and_config(0, "tsl_sse_test_token".into(), cfg)
                .unwrap();
        let addr = format!("127.0.0.1:{}", handle.port);
        let token = handle.token.clone();

        let client = std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(&addr).unwrap();
            let body = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"viewport_screenshot_grid","arguments":{},"_meta":{"progressToken":"tok-99"}}}"#;
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream, application/json\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        });

        let live_req = handle.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let ptx = live_req
            .progress_tx
            .expect("SSE request must attach progress_tx");
        std::thread::sleep(Duration::from_millis(35));
        ptx.send(McpProgressUpdate {
            progress: 1.0,
            total: Some(4.0),
            message: Some("Rendering view 1/4".into()),
        })
        .unwrap();
        ptx.send(McpProgressUpdate {
            progress: 4.0,
            total: Some(4.0),
            message: Some("Completed".into()),
        })
        .unwrap();
        live_req
            .reply_tx
            .send(Some(json!({
                "jsonrpc": "2.0",
                "id": 7,
                "result": { "content": [{ "type": "text", "text": "done" }], "isError": false }
            })))
            .unwrap();

        let resp = client.join().unwrap();
        assert!(
            resp.contains("Content-Type: text/event-stream"),
            "got: {resp}"
        );
        assert!(
            resp.contains(": keepalive"),
            "expected keepalive in: {resp}"
        );
        assert!(
            resp.contains("\"method\":\"notifications/progress\""),
            "expected progress notification in: {resp}"
        );
        assert!(resp.contains("\"progressToken\":\"tok-99\""), "got: {resp}");
        assert!(resp.contains("Rendering view 1/4"), "got: {resp}");
        assert!(
            resp.contains("\"id\":7"),
            "expected final response in: {resp}"
        );
    }

    #[test]
    fn sse_notification_returns_202_q0_disables_sse_and_timeout_cancels_request() {
        assert!(!header_accepts_sse("text/event-stream;q=0"));
        assert!(!header_accepts_sse(
            "text/event-stream; q=0.0, application/json"
        ));
        assert!(header_accepts_sse(
            "application/json, text/event-stream;q=0.8"
        ));
        assert!(validate_progress_token(&json!("valid-tok")).is_some());
        assert!(validate_progress_token(&json!(42)).is_some());
        assert!(validate_progress_token(&json!({"nested": 1})).is_none());
        assert!(validate_progress_token(&json!("x".repeat(300))).is_none());

        // Zero timeout config must be rejected
        assert!(LiveMcpServerHandle::start_with_token_and_config(
            0,
            "tsl_zero".into(),
            LiveMcpHttpConfig {
                standard_timeout: Duration::ZERO,
                ..LiveMcpHttpConfig::default()
            }
        )
        .is_err());

        // Non-tools/call payload with heavy name must still get standard timeout
        let fake_heavy = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "resources/read",
            "params": { "name": "viewport_screenshot" }
        });
        assert_eq!(
            request_timeout_for_payload(&fake_heavy),
            STANDARD_MCP_TIMEOUT
        );

        // Bookmarks timeout hint must not suggest unsupported chunked=true
        let bm_err = build_timeout_jsonrpc_error(
            json!(9),
            "viewport_render_bookmarks",
            Duration::from_millis(500),
        );
        assert_eq!(bm_err["error"]["data"]["timeout_ms"], 500);
        assert!(!bm_err["error"]["data"]["hint"]
            .as_str()
            .unwrap()
            .contains("chunked=true"));

        let cfg = LiveMcpHttpConfig {
            standard_timeout: Duration::from_millis(80),
            heavy_timeout: Duration::from_millis(80),
            sse_keepalive_interval: Duration::from_millis(20),
        };
        let handle =
            LiveMcpServerHandle::start_with_token_and_config(0, "tsl_audit_http".into(), cfg)
                .unwrap();
        let addr = format!("127.0.0.1:{}", handle.port);

        // 1. Notification with Accept: text/event-stream must return 202 Accepted (not SSE)
        let tok1 = handle.token.clone();
        let addr1 = addr.clone();
        let t1 = std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(&addr1).unwrap();
            let body = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\nAuthorization: Bearer {tok1}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        });
        let req1 = handle.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(req1.progress_tx.is_none());
        req1.reply_tx.send(None).unwrap();
        let out1 = t1.join().unwrap();
        assert!(out1.starts_with("HTTP/1.1 202 Accepted"), "got: {out1}");

        // 2. Timed-out request flips live_req.cancelled to true
        let mut s2 = std::net::TcpStream::connect(&addr).unwrap();
        let body2 = r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#;
        let req2_str = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\n\r\n{body2}",
            handle.token,
            body2.len()
        );
        s2.write_all(req2_str.as_bytes()).unwrap();
        let held = handle.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let mut out2 = String::new();
        s2.read_to_string(&mut out2).unwrap();
        assert!(
            held.is_cancelled(),
            "timed-out request must signal cancellation"
        );
    }

    #[test]
    fn http_extracts_workspace_id_header_and_rejects_duplicate_headers() {
        let handle = LiveMcpServerHandle::start(0).unwrap();
        let addr = format!("127.0.0.1:{}", handle.port);
        let token = handle.token.clone();

        // 1. Single X-Tessel-Workspace-Id header is captured on LiveMcpRequest
        let addr_c = addr.clone();
        let tok_c = token.clone();
        let t = std::thread::spawn(move || {
            let mut s = std::net::TcpStream::connect(&addr_c).unwrap();
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"workspace_verify","arguments":{}}}"#;
            let req = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {tok_c}\r\nX-Tessel-Workspace-Id: ws_alpha_123\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        });
        let live_req = handle.rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(live_req.workspace_id.as_deref(), Some("ws_alpha_123"));
        live_req
            .reply_tx
            .send(Some(json!({"jsonrpc":"2.0","id":1,"result":{"ok":true}})))
            .unwrap();
        let resp = t.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "got: {resp}");

        // 2. Duplicate X-Tessel-Workspace-Id header is rejected with 400 Bad Request
        let mut s_dup = std::net::TcpStream::connect(&addr).unwrap();
        let body = r#"{"jsonrpc":"2.0","id":2,"method":"initialize"}"#;
        let dup_req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nX-Tessel-Workspace-Id: ws_a\r\nX-Tessel-Workspace-Id: ws_b\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s_dup.write_all(dup_req.as_bytes()).unwrap();
        let mut out_dup = String::new();
        s_dup.read_to_string(&mut out_dup).unwrap();
        assert!(out_dup.starts_with("HTTP/1.1 400"), "got: {out_dup}");

        // 3. SEC-09 hardening: obs-fold, duplicate Authorization/Host, bad HTTP version, missing HTTP/1.1 Host -> 400
        let malformed_cases = [
            format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n continued-obs-fold\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
            format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
            format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
            format!(
                "POST /mcp HTTP/9.9\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
            format!(
                "POST /mcp HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
            // D17-01: RFC 9110 §8.6 rejects signed Content-Length (+2).
            format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Length: +2\r\n\r\n{{}}"
            ),
        ];
        // D17-01: Reject signed port in Host header.
        assert!(!is_loopback_host("127.0.0.1:+8080"));
        assert!(!is_loopback_host("[::1]:+8080"));
        assert!(is_loopback_host("127.0.0.1:8080"));
        assert!(is_loopback_host("[::1]:8080"));
        for raw in malformed_cases {
            let mut s = std::net::TcpStream::connect(&addr).unwrap();
            s.write_all(raw.as_bytes()).unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            assert!(
                out.starts_with("HTTP/1.1 400"),
                "expected 400 for malformed request, got: {out}"
            );
        }
    }
}
