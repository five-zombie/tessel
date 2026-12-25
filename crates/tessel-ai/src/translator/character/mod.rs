mod clips;
mod ik_physics;
mod rig;

use std::path::Path;

use serde_json::Value;
use tessel_core::{HistoryStack, SceneState};

use crate::error::AiError;

/// Shared execution context passed across character translator sub-modules (`SR2`).
pub(super) struct CharacterTranslateCtx<'a> {
    pub scene: &'a mut SceneState,
    pub history: &'a mut HistoryStack,
    pub allowed_export_dir: &'a Path,
    pub active_workspace: Option<&'a tessel_io::WorkspaceEntry>,
    pub target_group: Option<&'a tessel_core::GroupPath>,
}

pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    target_group: Option<&tessel_core::GroupPath>,
) -> Result<Value, AiError> {
    let mut ctx = CharacterTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        active_workspace,
        target_group,
    };
    match name {
        "character_create_bone_grid"
        | "character_apply_biped_rig"
        | "character_set_bone_rest_position"
        | "character_add_bone"
        | "character_bind_node"
        | "character_set_node_bone_mask"
        | "character_set_node_skinned"
        | "character_set_bone_pose"
        | "character_list_bones"
        | "character_inspect_weights"
        | "character_reset_pose"
        | "character_remove_bone"
        | "character_rename_bone"
        | "character_reparent_bone"
        | "character_set_bone_scale"
        | "character_set_bone_properties"
        | "character_set_constraint"
        | "character_set_socket"
        | "character_pose_preset"
        | "character_export_rig"
        | "character_import_rig"
        | "character_scope_rig" => rig::execute(name, args, &mut ctx),
        "character_bake_cloth_wind"
        | "character_stick_gizmo_pose"
        | "character_solve_chain_ik"
        | "character_clamp_clip_to_floor"
        | "character_clamp_to_floor"
        | "character_solve_ik"
        | "character_bake_spring_bones"
        | "character_apply_foot_roll" => ik_physics::execute(name, args, &mut ctx),
        "character_create_clip"
        | "character_update_clip"
        | "character_set_clip_layer"
        | "character_bake_clip_layers"
        | "character_set_clip_stepped_fps"
        | "character_set_parent_switch_keyframe"
        | "character_remove_parent_switch_keyframe"
        | "character_set_visibility_keyframe"
        | "character_remove_visibility_keyframe"
        | "character_set_keyframe"
        | "character_snapshot_pose_to_keyframe"
        | "character_set_morph_weight"
        | "character_remove_morph_weight"
        | "character_inspect_clip"
        | "character_sample_pose"
        | "character_get_live_pose"
        | "character_set_active_clip"
        | "character_set_playback_time"
        | "character_remove_keyframe"
        | "character_remove_clip"
        | "character_add_event"
        | "character_remove_event"
        | "character_retarget_mixamo" => clips::execute(name, args, &mut ctx),
        "character_apply_anatomical_limits" => {
            super::character_gait::execute_apply_anatomical_limits(args, ctx.scene, ctx.history)
        }
        "character_evaluate_balance" => {
            super::character_gait::execute_evaluate_balance(args, ctx.scene)
        }
        "character_generate_gait_clip" => {
            super::character_gait::execute_generate_gait_clip(args, ctx.scene, ctx.history)
        }
        "character_generate_action_clip" => {
            super::character_gait::execute_generate_action_clip(args, ctx.scene, ctx.history)
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
