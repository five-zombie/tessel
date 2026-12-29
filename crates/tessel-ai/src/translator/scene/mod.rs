mod batch;
mod lighting_env;
mod nodes;
mod palette;
mod scatter_ref;

use std::path::Path;
use std::sync::Mutex;

use serde_json::Value;
use tessel_core::{GroupPath, HistoryStack, SceneState};

use crate::error::AiError;
use crate::tools::ToolMode;

pub(crate) use batch::collect_scoped_batch_warnings;
pub(crate) use scatter_ref::{read_opt_bounded_f32, read_opt_rgb};

/// Shared execution context passed across scene translator sub-modules (`SR2`).
pub(super) struct SceneTranslateCtx<'a> {
    pub scene: &'a mut SceneState,
    pub history: &'a mut HistoryStack,
    pub allowed_export_dir: &'a Path,
    pub tool_modes: &'a [ToolMode],
    pub active_workspace: Option<&'a tessel_io::WorkspaceEntry>,
    pub target_group: Option<&'a GroupPath>,
    pub walkthrough_sessions:
        Option<&'a Mutex<crate::walkthrough_session::WalkthroughSessionStore>>,
    pub session_mode: crate::mcp::McpSessionMode,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[ToolMode],
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    target_group: Option<&GroupPath>,
    walkthrough_sessions: Option<&Mutex<crate::walkthrough_session::WalkthroughSessionStore>>,
    session_mode: crate::mcp::McpSessionMode,
    viewport_render: Option<&mut crate::translator::ViewportRenderFn<'_>>,
) -> Result<Value, AiError> {
    let mut ctx = SceneTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        active_workspace,
        target_group,
        walkthrough_sessions,
        session_mode,
    };
    match name {
        "palette_set_color"
        | "palette_set_material"
        | "palette_remap"
        | "palette_prune"
        | "palette_list_presets" => palette::execute(name, args, &mut ctx),
        "scene_set_mode"
        | "scene_inspect"
        | "scene_list_nodes"
        | "scene_set_node_tint"
        | "scene_set_node_shading"
        | "scene_select_node"
        | "scene_delete_node"
        | "scene_rename_node"
        | "scene_clear"
        | "scene_create_group"
        | "scene_set_node_transform"
        | "set_node_transform"
        | "scene_set_parent"
        | "scene_duplicate_node"
        | "scene_instance_node"
        | "scene_set_node_visibility"
        | "scene_set_node_locked"
        | "scene_set_group_locked"
        | "scene_set_group_load_state"
        | "scene_diff"
        | "camera_list_bookmarks"
        | "history_undo"
        | "history_redo"
        | "scene_set_node_metadata"
        | "scene_create_studio_group"
        | "scene_set_group_type_file" => nodes::execute(name, args, &mut ctx),
        "scene_batch" => batch::execute(name, args, &mut ctx, viewport_render),
        "scene_set_lighting"
        | "scene_add_light"
        | "scene_update_light"
        | "scene_list_lights"
        | "scene_add_decal"
        | "scene_set_environment"
        | "viewport_set_background"
        | "viewport_set_grid"
        | "viewport_set_shading_mode"
        | "viewport_set_view_renderer"
        | "viewport_solo_group"
        | "viewport_set_section_plane"
        | "scene_set_lookdev"
        | "scene_set_post_process"
        | "scene_set_sumie_settings"
        | "scene_scenario" => lighting_env::execute(name, args, &mut ctx),
        "scene_scatter" | "scene_add_reference_plane" => scatter_ref::execute(name, args, &mut ctx),
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
