use serde_json::{json, Value};
use tessel_core::CoreError;
use tessel_io::IoError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AiError {
    #[error("core engine error: {0}")]
    Core(#[from] CoreError),

    #[error("export I/O error: {0}")]
    Io(#[from] IoError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("HTTP provider error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("API key is required for this provider")]
    MissingApiKey,

    #[error("coordinates out of safe bounds (±256)")]
    OutOfBounds,

    #[error("batch limit exceeded (max 50,000 voxels per call)")]
    BatchLimitExceeded,

    #[error("unknown tool '{0}'")]
    UnknownTool(String),

    #[error("invalid tool arguments: {0}")]
    InvalidArguments(String),

    #[error("tool loop limit reached (max 8 iterations)")]
    ToolLoopLimitReached,

    #[error("provider returned error status {status}: {message}")]
    ProviderStatus { status: u16, message: String },

    #[error("MCP tool '{tool}' timed out after {timeout_secs}s")]
    Timeout {
        tool: String,
        timeout_secs: u64,
        hint: String,
    },

    #[error("WORKSPACE_REQUIRED: a valid workspace_id (header X-Tessel-Workspace-Id or body workspace_id) is required for this tool")]
    WorkspaceRequired,

    #[error("WORKSPACE_NOT_FOUND: workspace_id is not registered or was revoked")]
    WorkspaceNotFound,

    #[error(
        "WORKSPACE_MISMATCH: conflicting workspace_id values between header, params, and arguments"
    )]
    WorkspaceMismatch,

    #[error("renderer unavailable: {0}")]
    RendererUnavailable(String),
}

impl AiError {
    pub fn structured_code(&self) -> &'static str {
        match self {
            Self::Core(CoreError::NodeNotFound(_)) => "NODE_NOT_FOUND",
            Self::Core(CoreError::InvalidPaletteIndex) => "INVALID_PALETTE_INDEX",
            Self::Core(CoreError::OutOfBounds) | Self::OutOfBounds => "OUT_OF_BOUNDS",
            Self::Io(IoError::ExportPathDenied(_)) => "EXPORT_PATH_DENIED",
            Self::Io(IoError::WorkspaceAccessDenied(_)) => "WORKSPACE_ACCESS_DENIED",
            Self::WorkspaceRequired => "WORKSPACE_REQUIRED",
            Self::WorkspaceNotFound => "WORKSPACE_NOT_FOUND",
            Self::WorkspaceMismatch => "WORKSPACE_MISMATCH",
            Self::BatchLimitExceeded => "BATCH_LIMIT_EXCEEDED",
            Self::UnknownTool(_) => "UNKNOWN_TOOL",
            Self::InvalidArguments(_) => "INVALID_ARGUMENTS",
            Self::MissingApiKey => "MISSING_API_KEY",
            Self::ToolLoopLimitReached => "TOOL_LOOP_LIMIT_REACHED",
            Self::Timeout { .. } => "TIMEOUT",
            Self::RendererUnavailable(_) => "RENDERER_UNAVAILABLE",
            _ => "INTERNAL_ERROR",
        }
    }

    pub fn hint(&self) -> &str {
        if let Self::Timeout { hint, .. } = self {
            return hint.as_str();
        }
        match self.structured_code() {
            "NODE_NOT_FOUND" => "Read tessel://scene/summary to list valid node IDs.",
            "INVALID_PALETTE_INDEX" => "Use a palette index between 1 and 255.",
            "OUT_OF_BOUNDS" => "Keep voxel coordinates within [-256, 256].",
            "BATCH_LIMIT_EXCEEDED" => "Split large fills into smaller boxes under 50,000 voxels.",
            "EXPORT_PATH_DENIED" => "Provide a relative filename without '..' traversal.",
            "WORKSPACE_ACCESS_DENIED" => "Provide a relative path strictly inside the authorized workspace directory without '..' or symlink escapes.",
            "WORKSPACE_REQUIRED" => "Authorize a workspace in Tessel Settings, copy its workspace_id, and send it via X-Tessel-Workspace-Id header or workspace_id argument.",
            "WORKSPACE_NOT_FOUND" => "Verify the workspace_id with the user (copy it from Tessel Settings -> MCP Workspaces).",
            "WORKSPACE_MISMATCH" => "Ensure header X-Tessel-Workspace-Id and body workspace_id match, or omit body workspace_id when the header is set.",
            "RENDERER_UNAVAILABLE" => "Retry shortly once the renderer is ready or the pending render queue drains.",
            _ => "Inspect the message and retry with valid parameters.",
        }
    }

    pub fn to_structured_json(&self) -> Value {
        let safe_msg = crate::observability::redact_sensitive_text(&self.to_string());
        json!({
            "ok": false,
            "code": self.structured_code(),
            "message": safe_msg,
            "hint": self.hint(),
        })
    }
}
