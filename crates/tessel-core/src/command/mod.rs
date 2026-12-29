mod bus;
pub mod diff;
mod history;
pub mod journal;
pub mod memory;
pub mod studio_gate;
pub mod tessel_change;

pub use bus::{
    build_standalone_project_init_command, build_studio_group_init_commands,
    build_studio_project_init_command, Command, PropertyPatch, UndoDelta,
};
pub use diff::{
    compute_scene_diff, CheckpointMeta, DiffNodeSummary, ModifiedNodeDiff, NodeDiffMeta,
    SceneCheckpoint, SceneDiffReport, SceneDiffSnapshot, MAX_CHECKPOINTS, MAX_CHECKPOINT_NAME_LEN,
    MAX_DIFF_SNAPSHOTS,
};
pub use history::HistoryStack;
pub use journal::DeltaJournal;
pub use memory::{
    estimate_command_bytes, estimate_mesh_bytes, estimate_scene_state_bytes,
    estimate_undo_delta_bytes, DEFAULT_MAX_HISTORY_BYTES,
};
pub use studio_gate::{infer_command_group_path, post_check_studio_invariants, pre_check_command};
pub use tessel_change::{
    ChangeId, GlobalChangeNode, GroupChangeSummary, LocalTurnRecord, SceneChangeLog,
    TesselChangeBudget, TesselChangeHistory, TesselChangePageResult, TesselChangeTarget,
    TurnSummary, DEFAULT_EXECUTION_DEADLINE_MS, DEFAULT_TESSEL_CHANGE_MAX_TARGETS,
    HARD_MAX_TESSEL_CHANGE_TARGETS, MAX_GPU_REBUILD_REFS_PER_FRAME,
};
