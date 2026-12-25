pub mod anim;
mod bone;
pub mod cloth;
pub mod constraints;
pub mod gizmo;
pub mod ik;
mod nano;
mod rig;
mod skin;

pub use anim::{
    AnimationClip, BoneChannel, MorphWeightKey, MorphWeightTrack, NodeTransformTrack,
    ParentSwitchKey, ParentSwitchTrack, VisibilityKey, VisibilityTrack,
};
pub use bone::Bone;
pub use cloth::{
    assign_bone_grid_mask, bake_cloth_grid_animation, create_bone_grid, BoneGridResult,
    BoneGridSpec, ClothWindParams,
};
pub use constraints::{
    apply_foot_roll, bake_spring_bones, evaluate_rig_constraints, mirror_rig_pose,
    prune_and_normalize_weights, retarget_clip_from_mixamo, safe_decompose_trs,
    safe_matrix_rotation, safe_quat_normalize, swap_rig_pose_lr, AnimationEventKey,
    BoneColliderMeta, BoneConstraint, BoneGroup, RigSocket, MIXAMO_TO_TESSEL_MAP,
};
pub use gizmo::{
    apply_stick_gizmo_pose, bone_longitudinal_axis, find_mirror_bone, snap_angle_deg,
    StickGizmoMode, StickGizmoParams, StickGizmoSettings,
};
pub use ik::{solve_chain_ik, solve_chain_ik_with_pole, solve_for_rig, solve_two_bone_ik};
pub use nano::{BoneId, Keyframe, KeyframeInterpolation};
pub use rig::{
    CharacterRig, ClipGroundingRequest, ClipLayer, ClipLayerBlendMode, ContactChain,
    GroundingOptions, RigSkinScope, SampledBonePose, SkinBinding, SurfaceHit, SurfaceSource,
    SurfaceTarget, MAX_BONE_GROUPS, MAX_CLIP_LAYERS, MAX_CONSTRAINTS, MAX_EVENTS_PER_CLIP,
    MAX_EVENT_PAYLOAD_LEN, MAX_KEYFRAMES_PER_CHANNEL, MAX_RIG_BONES, MAX_RIG_CLIPS, MAX_SOCKETS,
    MAX_TRACKS_PER_CLIP,
};
pub use skin::{AutoSkinSolver, SkinnedBoundsCache, VertexSkinWeights};
