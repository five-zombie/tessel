use thiserror::Error;

use crate::pixel::{FrameIndex, LayerId};
use crate::scene::{NodeId, NodeKind};

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    #[error("node {0:?} not found in scene")]
    NodeNotFound(NodeId),

    #[error("pixel canvas not found for node {0:?}")]
    PixelCanvasNotFound(NodeId),

    #[error("pixel frame {0:?} not found")]
    PixelFrameNotFound(FrameIndex),

    #[error("pixel layer {0:?} not found")]
    PixelLayerNotFound(LayerId),

    #[error("voxel volume not found for node {0:?}")]
    VoxelVolumeNotFound(NodeId),

    #[error("low-poly mesh not found for node {0:?}")]
    LowPolyMeshNotFound(NodeId),

    #[error("scene light not found for node {0:?}")]
    LightNotFound(NodeId),

    #[error("projected decal not found for node {0:?}")]
    DecalNotFound(NodeId),

    #[error("character rig is not initialized")]
    CharacterRigNotFound,

    #[error("coordinates or dimensions are out of bounds")]
    OutOfBounds,

    #[error("palette index 0 is reserved for empty cells")]
    InvalidPaletteIndex,

    #[error("command history is empty")]
    EmptyHistory,

    #[error("transaction contains no commands")]
    EmptyTransaction,

    #[error("scene is locked read-only while View Renderer mode is active")]
    ViewRendererReadOnly,

    #[error("node or studio group is locked against mutations: {0}")]
    LockedNodeOrGroup(String),

    #[error("invalid group path: {0}")]
    InvalidGroupPath(String),

    #[error("invalid or unsupported group type_file: {0}")]
    InvalidGroupTypeFile(String),

    #[error("group '{group_path}' has type_file '{expected}' and cannot host {kind:?}")]
    GroupTypeMismatch {
        group_path: String,
        expected: String,
        kind: NodeKind,
    },

    #[error("render ref not found for group path '{0}'")]
    RenderRefNotFound(String),

    #[error("studio hierarchy violation: {0}")]
    StudioHierarchyViolation(String),

    #[error("rollback batch is not active")]
    RollbackBatchNotActive,

    #[error("rollback batch is already active")]
    RollbackBatchAlreadyActive,

    #[error("polycount guard blocked '{operation}': estimated {estimated} exceeds safe limit {limit} ({reason})")]
    PolycountGuardExceeded {
        operation: String,
        estimated: u64,
        limit: u64,
        reason: String,
    },

    #[error("invalid geometry for '{operation}': {reason}")]
    InvalidGeometry { operation: String, reason: String },

    #[error(
        "hierarchy cycle detected: cannot parent node {node_id:?} under {parent_id:?} ({reason})"
    )]
    HierarchyCycle {
        node_id: NodeId,
        parent_id: NodeId,
        reason: String,
    },
}
