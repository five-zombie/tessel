use std::path::Path;

use serde_json::Value;
use tessel_core::SceneState;

use crate::chunk_store::ScreenshotChunkStore;
use crate::error::AiError;

pub(crate) mod validation;

#[cfg(feature = "gpu-render")]
mod gpu_args;
#[cfg(feature = "gpu-render")]
mod gpu_render;
#[cfg(test)]
mod tests;
#[cfg(feature = "gpu-render")]
mod turntable;

pub use validation::{
    plan_render_queue_dry_run_json, plan_render_queue_headless,
    validate_render_bookmarks_args_headless, validate_screenshot_args_headless,
    validate_screenshot_grid_args_headless, validate_turntable_args_headless, RenderQueueJobKind,
    RenderQueueJobSpec, RenderQueuePlan, MAX_RENDER_QUEUE_JOBS,
};

#[cfg(feature = "gpu-render")]
pub use gpu_args::{
    apply_camera_overrides, parse_render_bookmarks_args, parse_render_bookmarks_args_in_sandbox,
    parse_screenshot_args, parse_screenshot_grid_args, parse_turntable_args,
    parse_turntable_args_in_sandbox, resolve_screenshot_camera, screenshot_camera, GridViewSpec,
    RenderBookmarkItem, RenderBookmarksArgs, ScreenshotArgs, ScreenshotGridArgs, TurntableArgs,
};

#[cfg(feature = "gpu-render")]
pub use gpu_render::{
    encode_live_framebuffer_mcp_content, encode_live_framebuffer_mcp_content_for_owner,
    render_bookmarks_mcp_content, render_bookmarks_mcp_content_cancellable,
    render_bookmarks_mcp_content_cancellable_in_sandbox,
    render_queue_mcp_content_cancellable_in_sandbox, render_screenshot_grid_mcp_content,
    render_screenshot_grid_mcp_content_cancellable,
    render_screenshot_grid_mcp_content_cancellable_for_owner,
    render_screenshot_grid_mcp_content_cancellable_with_locked_store,
    render_screenshot_mcp_content, render_screenshot_mcp_content_cancellable_with_locked_store,
    render_screenshot_mcp_content_with_options, render_screenshot_mcp_content_with_owner,
    render_screenshot_mcp_content_with_progress_cancellable_with_locked_store,
    render_screenshot_mcp_content_with_store, render_viewport_png_offscreen_cancellable,
    render_viewport_preview_mcp_result_cancellable, HeadlessRenderer,
};

#[cfg(feature = "gpu-render")]
pub use turntable::{
    render_turntable_gif_with_progress, render_turntable_gif_with_progress_cancellable,
    render_turntable_gif_with_renderer,
};

/// Headless rendering boundary decoupling `tessel-ai` (`McpServer` and AI tooling)
/// from any concrete GPU rendering stack (`tessel-render` / `wgpu` / `pollster`).
///
/// When `tessel-ai` is compiled with the optional `gpu-render` feature,
/// [`HeadlessRenderer`] implements this trait lazily on first viewport render call.
/// Without `gpu-render`, callers may inject a custom `OffscreenRenderer` via
/// [`crate::McpServer::with_renderer`] or let viewport tools fail closed with
/// [`AiError::RendererUnavailable`].
pub trait OffscreenRenderer: Send {
    /// Renders a single viewport screenshot and returns the MCP `content` JSON array.
    fn render_screenshot_content(
        &mut self,
        scene: &SceneState,
        args: &Value,
        chunk_store: Option<&mut ScreenshotChunkStore>,
        owner_workspace_id: Option<&str>,
    ) -> Result<Value, AiError>;

    /// Renders a 2×2 multi-angle contact sheet and returns the MCP `content` JSON array.
    fn render_screenshot_grid_content(
        &mut self,
        scene: &SceneState,
        args: &Value,
        chunk_store: Option<&mut ScreenshotChunkStore>,
        owner_workspace_id: Option<&str>,
    ) -> Result<Value, AiError>;

    /// Batch-renders saved camera bookmarks and returns the MCP `content` JSON array.
    fn render_bookmarks_content(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &Path,
        args: &Value,
        active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError>;

    /// Renders a 360-degree animated turntable GIF into `allowed_export_dir`.
    fn render_turntable_gif(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &Path,
        args: &Value,
        active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError>;

    /// Executes a deterministic batch View Renderer review queue (`bookmarks x scenarios x solo turntables`, `TS7`).
    fn render_queue_content(
        &mut self,
        scene: &SceneState,
        allowed_export_dir: &Path,
        args: &Value,
        active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError>;
}
