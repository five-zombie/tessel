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

    #[error("invalid tool arguments: {message}")]
    InvalidArgumentsWithDetails { message: String, details: Value },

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
    fn core_structured_code(err: &CoreError) -> &'static str {
        match err {
            CoreError::NodeNotFound(_) => "NODE_NOT_FOUND",
            CoreError::InvalidPaletteIndex => "INVALID_PALETTE_INDEX",
            CoreError::OutOfBounds => "OUT_OF_BOUNDS",
            CoreError::ViewRendererReadOnly => "VIEW_RENDERER_READ_ONLY",
            CoreError::LockedNodeOrGroup(_) => "LOCKED_NODE_OR_GROUP",
            CoreError::GroupTypeMismatch { .. } => "GROUP_TYPE_MISMATCH",
            CoreError::InvalidGroupTypeFile(_) => "INVALID_GROUP_TYPE_FILE",
            CoreError::InvalidGroupPath(_) => "INVALID_GROUP_PATH",
            CoreError::RenderRefNotFound(_) => "RENDER_REF_NOT_FOUND",
            CoreError::StudioHierarchyViolation(_) => "STUDIO_HIERARCHY_VIOLATION",
            CoreError::PolycountGuardExceeded { .. } => "POLYCOUNT_LIMIT_EXCEEDED",
            CoreError::InvalidGeometry { .. } => "INVALID_ARGUMENTS",
            CoreError::HierarchyCycle { .. } => "HIERARCHY_CYCLE",
            _ => "INTERNAL_ERROR",
        }
    }

    pub fn structured_code(&self) -> &'static str {
        match self {
            Self::Core(err) | Self::Io(IoError::Core(err)) => Self::core_structured_code(err),
            Self::OutOfBounds => "OUT_OF_BOUNDS",
            Self::Io(IoError::GroupTypeViolation { .. }) => "GROUP_TYPE_MISMATCH",
            Self::Io(IoError::UnsupportedNestedStudioImport(_)) => {
                "UNSUPPORTED_NESTED_STUDIO_IMPORT"
            }
            Self::Io(IoError::LegacyFormatRequiresConverter { .. }) => {
                "LEGACY_FORMAT_REQUIRES_CONVERTER"
            }
            Self::Io(IoError::InvalidBundleLayout(_)) => "INVALID_BUNDLE_LAYOUT",
            Self::Io(IoError::ExportPathDenied(_)) => "EXPORT_PATH_DENIED",
            Self::Io(IoError::WorkspaceAccessDenied(_)) => "WORKSPACE_ACCESS_DENIED",
            Self::WorkspaceRequired => "WORKSPACE_REQUIRED",
            Self::WorkspaceNotFound => "WORKSPACE_NOT_FOUND",
            Self::WorkspaceMismatch => "WORKSPACE_MISMATCH",
            Self::BatchLimitExceeded => "BATCH_LIMIT_EXCEEDED",
            Self::UnknownTool(_) => "UNKNOWN_TOOL",
            Self::InvalidArguments(_) | Self::InvalidArgumentsWithDetails { .. } => {
                "INVALID_ARGUMENTS"
            }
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
            "VIEW_RENDERER_READ_ONLY" => "Exit View Renderer mode via viewport_set_view_renderer(active=false) before mutating the scene.",
            "LOCKED_NODE_OR_GROUP" => "Unlock the target node or studio group via scene_node(action=\"set_node_locked\"|\"set_group_locked\", locked=false) before mutating.",
            "GROUP_TYPE_MISMATCH" => "Ensure the target node kind, polygon tier, or operation complies with the group's type_file (pixel, voxel, low-poly, low-mid-poly, mid-poly, mid-high-poly).",
            "INVALID_GROUP_TYPE_FILE" => "Use one of: pixel, voxel, low-poly, low-mid-poly, mid-poly, mid-high-poly (high-poly is not supported).",
            "INVALID_GROUP_PATH" => "Use a canonical relative POSIX group path like 'group-scene' or 'group-scenes/<group>' without '..' or leading/trailing '/'.",
            "RENDER_REF_NOT_FOUND" => "Call scene_inspect to list active studio/ref group_paths before targeting one.",
            "STUDIO_HIERARCHY_VIOLATION" => "TesselStudio strictly enforces MainGroup (group-scenes/<main>) -> ChildGroup (group-scenes/<main>/<child>) -> Object. Target a Child Group or import via project_import_module.", 
            "HIERARCHY_CYCLE" => "Ensure parent_node_id is neither the target node itself nor one of its descendants, or pass exclude_pattern when matching nodes via glob.",
            "POLYCOUNT_LIMIT_EXCEEDED" => "Reduce subdivision iterations, texture bake resolution/samples, or remesh resolution (or pass a higher max_triangles within your group type_file tier, or run mesh_decimate first).",
            "UNSUPPORTED_NESTED_STUDIO_IMPORT" => "Import .tessel, .glb, or .obj modules into .tesselstudio; nesting a .tesselstudio inside another .tesselstudio is forbidden.",
            "LEGACY_FORMAT_REQUIRES_CONVERTER" => "Convert legacy v1/v2 .tessel archives first using project_convert_legacy.",
            "INVALID_BUNDLE_LAYOUT" => "Provide a valid modular .tessel or .tesselstudio v3 bundle directory.",
            "BATCH_LIMIT_EXCEEDED" => "Split large fills into smaller boxes under 50,000 voxels.",
            "EXPORT_PATH_DENIED" => "Provide a relative filename without '..' traversal.",
            "WORKSPACE_ACCESS_DENIED" => "Provide a relative path strictly inside the authorized workspace directory without '..' or symlink escapes.",
            "WORKSPACE_REQUIRED" => "Authorize a workspace in Tessel Settings, copy its workspace_id, and send it via X-Tessel-Workspace-Id header or workspace_id argument.",
            "WORKSPACE_NOT_FOUND" => "Verify the workspace_id with the user (copy it from Tessel Settings -> MCP Workspaces).",
            "WORKSPACE_MISMATCH" => "Ensure header X-Tessel-Workspace-Id and body workspace_id match, or omit body workspace_id when the header is set.",
            "RENDERER_UNAVAILABLE" => "Retry shortly once the renderer is ready or the pending render queue drains.",
            "INVALID_ARGUMENTS" => "Inspect the message or call <group>(action=\"describe\", target_action=\"<action>\") / read tessel://tools/<group>/<action> for exact parameters, then retry.",
            _ => "Inspect the message and retry with valid parameters.",
        }
    }

    pub fn to_structured_json(&self) -> Value {
        let safe_msg = crate::observability::redact_sensitive_text(&self.to_string());
        let mut out = json!({
            "ok": false,
            "code": self.structured_code(),
            "message": safe_msg,
            "hint": self.hint(),
        });
        if let Self::Core(CoreError::PolycountGuardExceeded {
            operation,
            estimated,
            limit,
            reason,
        }) = self
        {
            out["polyguard"] = json!({
                "operation": operation,
                "estimated": estimated,
                "limit": limit,
                "reason": reason,
                "blocked": true,
            });
        }
        if let Self::InvalidArgumentsWithDetails { details, .. } = self {
            if let (Some(out_obj), Some(det_obj)) = (out.as_object_mut(), details.as_object()) {
                for (k, v) in det_obj {
                    if !matches!(k.as_str(), "ok" | "code" | "message" | "hint") {
                        out_obj.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        out
    }
}
