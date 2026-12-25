//! Centralized Studio Invariant Middleware (`Single Mutation Gate`, `TS1`).
//!
//! Enforces five non-negotiable invariants atomically across every mutation entry point
//! (GUI `HistoryStack::execute`, Direct AI, MCP direct tools, `tessel_change(apply)`,
//! `tessel_change(batch)`, `prefab_load`, `import_module`, and `convert_*`):
//! 1. `ViewRendererReadOnly` read-only review lock.
//! 2. `locked` node and studio group mutation guards (with ancestor/group inheritance).
//! 3. Strict `.tesselstudio` `MainGroup -> ChildGroup -> Leaf` hierarchy + `type_file` rules.
//! 4. Parent-scoped unique sibling naming in `.tesselstudio`.
//! 5. Deterministic group-path inference for unified `TesselChangeHistory` recording.

use crate::error::CoreError;
use crate::scene::{
    validate_studio_hierarchy, validate_studio_unique_sibling_names, GroupPath, NodeId, SceneState,
};

use super::bus::{Command, UndoDelta};

fn lock_err_node(scene: &SceneState, node_id: NodeId) -> CoreError {
    let label = scene
        .nodes
        .get(&node_id)
        .map(|n| format!("node {} ('{}')", node_id.0, n.name))
        .unwrap_or_else(|| format!("node {}", node_id.0));
    CoreError::LockedNodeOrGroup(format!("{label} (or its owning group/ancestor) is locked"))
}

fn lock_err_group(group_path: &GroupPath) -> CoreError {
    CoreError::LockedNodeOrGroup(format!(
        "studio group '{}' (or its parent MainGroup) is locked",
        group_path.as_str()
    ))
}

fn check_node_unlocked(scene: &SceneState, node_id: NodeId) -> Result<(), CoreError> {
    if scene.is_node_effectively_locked(node_id) {
        return Err(lock_err_node(scene, node_id));
    }
    Ok(())
}

fn check_group_unlocked(scene: &SceneState, group_path: &GroupPath) -> Result<(), CoreError> {
    if scene.is_group_effectively_locked(group_path) {
        return Err(lock_err_group(group_path));
    }
    Ok(())
}

/// Centralized pre-execution guard verifying `ViewRendererReadOnly` and `LockedNodeOrGroup`
/// before any command mutates `SceneState` (`TS1`).
pub fn pre_check_command(cmd: &Command, scene: &SceneState) -> Result<(), CoreError> {
    if scene.view_renderer.active
        && !cmd.allowed_in_view_renderer()
        && !matches!(cmd, Command::Transaction(_))
    {
        return Err(CoreError::ViewRendererReadOnly);
    }

    match cmd {
        // Explicit lock/unlock, streaming load state, & read-only/viewport/scene-replace commands stay permitted.
        Command::SetNodeLocked { .. }
        | Command::SetGroupLocked { .. }
        | Command::SetGroupLoadState { .. }
        | Command::SetSoloGroup(..)
        | Command::SetSectionPlane(..)
        | Command::RepairStudioScene
        | Command::SelectNode(_)
        | Command::SetViewRenderer { .. }
        | Command::ReplaceSceneState(_)
        | Command::SetMode(_)
        | Command::SetStudioWorkspace(_)
        | Command::SetLightDirection { .. }
        | Command::SetShadingMode(_)
        | Command::SetDraftMode(_)
        | Command::SetPaletteEntry { .. }
        | Command::RemapPaletteIndex { .. }
        | Command::PruneUnusedPalette
        | Command::UpsertStudioScenario(..)
        | Command::RemoveStudioScenario { .. }
        | Command::SetActiveStudioScenario(..)
        | Command::UpsertMasterSequencerTrack(..)
        | Command::RemoveMasterSequencerTrack { .. }
        | Command::SetMasterSequencerPlayback { .. }
        | Command::SetLookDevPreset { .. }
        | Command::SaveCameraBookmark { .. }
        | Command::DeleteCameraBookmark { .. }
        | Command::AddReferenceImagePlane { .. }
        | Command::RemoveReferenceImagePlane { .. }
        | Command::SetNprLookParams { .. }
        | Command::SetPostProcess(_)
        | Command::SetSumieSettings(_)
        | Command::SetEnvironmentSettings(_)
        | Command::SetLightingSettings(_)
        | Command::SetStudioRenderConfig(_)
        | Command::SetDecalTexture { .. }
        | Command::CreateNode { .. }
        | Command::CreatePixelCanvas { .. }
        | Command::CreateVoxelVolume { .. }
        | Command::ImportVoxelVolume { .. }
        | Command::CreatePrimitiveMesh { .. }
        | Command::CreateTerrainMesh { .. }
        | Command::CreateCurveTubeMesh { .. }
        | Command::CreateSweepMesh { .. }
        | Command::ImportLowPolyMesh { .. }
        | Command::CreateBillboardMesh { .. }
        | Command::BakeProceduralRibbon { .. }
        | Command::InsertPrefabSubtree { .. }
        | Command::ApplyBipedRig
        | Command::ApplyHumanoidRig
        | Command::SetCharacterRig { .. }
        | Command::AddBone { .. }
        | Command::RenameBone { .. }
        | Command::ReparentBone { .. }
        | Command::SetBoneRestPosition { .. }
        | Command::SetBoneRestRotation { .. }
        | Command::SetBoneRotation { .. }
        | Command::SetBoneTranslation { .. }
        | Command::SetBoneScale { .. }
        | Command::SetBoneProperties { .. }
        | Command::SetChainPole { .. }
        | Command::SolveTwoBoneIk { .. }
        | Command::SolveChainIk { .. }
        | Command::UpsertRigConstraint { .. }
        | Command::RemoveRigConstraint { .. }
        | Command::UpsertRigSocket { .. }
        | Command::RemoveRigSocket { .. }
        | Command::UpsertBoneGroup { .. }
        | Command::SavePosePreset { .. }
        | Command::ApplyPosePreset { .. }
        | Command::DeletePosePreset { .. }
        | Command::MirrorRigPose { .. }
        | Command::SwapRigPoseLR
        | Command::RetargetClipFromMixamo { .. }
        | Command::ApplyFootRoll { .. }
        | Command::ApplyStickGizmoPose { .. }
        | Command::BakeClothGridAnimation { .. }
        | Command::AddAnimationClip { .. }
        | Command::UpdateAnimationClipMeta { .. }
        | Command::SetAnimationKeyframe { .. }
        | Command::RemoveAnimationKeyframe { .. }
        | Command::SetClipLayers { .. }
        | Command::UpsertAnimationClip { .. }
        | Command::ReplaceAnimationClip { .. }
        | Command::SetActiveAnimationClip { .. }
        | Command::RemoveAnimationClip { .. }
        | Command::RemoveBone { .. }
        | Command::SetAnimationPlaybackTime { .. }
        | Command::ResetCharacterPose
        | Command::AddAnimationEvent { .. }
        | Command::RemoveAnimationEvent { .. }
        | Command::AddSceneClip { .. }
        | Command::UpdateSceneClipMeta { .. }
        | Command::ReplaceSceneClip { .. }
        | Command::RemoveSceneClip { .. }
        | Command::SetActiveSceneClip { .. }
        | Command::SetScenePlayback { .. }
        | Command::SetSceneCameraKeyframe { .. }
        | Command::RemoveSceneCameraKeyframe { .. }
        | Command::AddSceneClipEvent { .. }
        | Command::RemoveSceneClipEvent { .. } => Ok(()),

        // Transactions check each sub-command dynamically as they run (supporting unlock-then-edit).
        Command::Transaction(_) => Ok(()),

        Command::ClearScene => {
            if scene.has_any_locked_node_or_group() {
                return Err(CoreError::LockedNodeOrGroup(
                    "cannot clear scene while locked nodes or studio groups exist".into(),
                ));
            }
            Ok(())
        }

        Command::DeleteNode(id) => {
            check_node_unlocked(scene, *id)?;
            for sub_id in scene.collect_subtree_postorder(*id) {
                check_node_unlocked(scene, sub_id)?;
            }
            Ok(())
        }

        Command::SetNodeParent { node_id, parent } => {
            check_node_unlocked(scene, *node_id)?;
            if let Some(pid) = parent {
                check_node_unlocked(scene, *pid)?;
            }
            Ok(())
        }

        Command::CreateGroupNode { parent, .. }
        | Command::AddLightNode { parent, .. }
        | Command::AddDecalNode { parent, .. } => {
            if let Some(pid) = parent {
                check_node_unlocked(scene, *pid)?;
            }
            Ok(())
        }

        Command::CreateStudioGroup { group_path, .. } => {
            if let Some(main_gp) = group_path.studio_main_group() {
                if &main_gp != group_path {
                    check_group_unlocked(scene, &main_gp)?;
                }
            }
            Ok(())
        }

        Command::CreateInStudioChildGroup {
            child_group_path,
            parent_node,
            command,
        } => {
            check_group_unlocked(scene, child_group_path)?;
            if let Some(pid) = parent_node {
                check_node_unlocked(scene, *pid)?;
            }
            pre_check_command(command, scene)
        }

        Command::ImportModuleGroup {
            group_path,
            root_parent,
            ..
        } => {
            check_group_unlocked(scene, group_path)?;
            if let Some(pid) = root_parent {
                check_node_unlocked(scene, *pid)?;
            }
            Ok(())
        }

        Command::UpsertRenderRef(entry) => check_group_unlocked(scene, &entry.group_path),
        Command::RemoveRenderRef(gp)
        | Command::SetGroupTypeFile { group_path: gp, .. }
        | Command::SetLinkedModule { group_path: gp, .. }
        | Command::ReloadLinkedModuleGroup { group_path: gp, .. }
        | Command::SetGroupPaletteEntry { group_path: gp, .. }
        | Command::SetGroupPalette { group_path: gp, .. }
        | Command::UpsertScopedRig { group_path: gp, .. } => check_group_unlocked(scene, gp),

        Command::RemoveScopedRig { rig_id }
        | Command::SetScopedRigPlayback { rig_id, .. }
        | Command::SetScopedRigBoneRotation { rig_id, .. } => {
            if let Some(sr) = scene.scoped_rigs.get(rig_id.trim()) {
                check_group_unlocked(scene, &sr.group_path)?;
            }
            Ok(())
        }

        Command::JoinLowPolyMeshes {
            target_node_id,
            source_node_ids,
        } => {
            check_node_unlocked(scene, *target_node_id)?;
            for &sid in source_node_ids {
                check_node_unlocked(scene, sid)?;
            }
            Ok(())
        }

        Command::BooleanLowPolyMesh {
            target_node_id,
            operand_node_id,
            delete_operand,
            ..
        } => {
            check_node_unlocked(scene, *target_node_id)?;
            if *delete_operand {
                check_node_unlocked(scene, *operand_node_id)?;
            }
            Ok(())
        }

        Command::BridgeLowPolyMeshes {
            target_node_id,
            other_node_id,
            delete_other,
            ..
        } => {
            check_node_unlocked(scene, *target_node_id)?;
            if *delete_other {
                if let Some(oid) = other_node_id {
                    check_node_unlocked(scene, *oid)?;
                }
            }
            Ok(())
        }

        Command::CreateBoneGrid { bind_node, .. } => {
            if let Some(nid) = bind_node {
                check_node_unlocked(scene, *nid)?;
            }
            Ok(())
        }

        Command::ConvertPixelToVoxel { pixel_node_id, .. } => {
            check_node_unlocked(scene, *pixel_node_id)
        }
        Command::ConvertVoxelToLowPoly { voxel_node_id, .. } => {
            check_node_unlocked(scene, *voxel_node_id)
        }

        // All single-node mutation commands.
        Command::ResizePixelCanvas { node_id, .. }
        | Command::SetNodeTransform { node_id, .. }
        | Command::DrawPixels { node_id, .. }
        | Command::FloodFillPixels { node_id, .. }
        | Command::AddPixelLayer { node_id, .. }
        | Command::SetPixelLayerVisible { node_id, .. }
        | Command::AddPixelFrame { node_id }
        | Command::SetActivePixelFrame { node_id, .. }
        | Command::SetActivePixelLayer { node_id, .. }
        | Command::SetPixelFps { node_id, .. }
        | Command::SetVoxels { node_id, .. }
        | Command::FillVoxelBox { node_id, .. }
        | Command::SplitVoxelVolumeByRig { node_id, .. }
        | Command::AddVoxelFlipbookFrame { node_id, .. }
        | Command::RemoveVoxelFlipbookFrame { node_id, .. }
        | Command::SetVoxelFlipbookFrame { node_id, .. }
        | Command::SetVoxelFlipbookFps { node_id, .. }
        | Command::ReplaceLowPolyMesh { node_id, .. }
        | Command::ExtrudeMeshFace { node_id, .. }
        | Command::ExtrudeMeshFaces { node_id, .. }
        | Command::InsetMeshFace { node_id, .. }
        | Command::InsetMeshFaces { node_id, .. }
        | Command::TranslateMeshFace { node_id, .. }
        | Command::MoveMeshVertices { node_id, .. }
        | Command::SetMeshVertex { node_id, .. }
        | Command::SetMeshVerticesBatch { node_id, .. }
        | Command::SetMeshFaceMaterials { node_id, .. }
        | Command::MirrorLowPolyMesh { node_id, .. }
        | Command::TaperLowPolyMesh { node_id, .. }
        | Command::BendLowPolyMesh { node_id, .. }
        | Command::SetMeshOrigin { node_id, .. }
        | Command::ApplyMeshTransform { node_id }
        | Command::WeldMeshVertices { node_id, .. }
        | Command::FlipMeshNormals { node_id, .. }
        | Command::RecalculateMeshNormals { node_id, .. }
        | Command::SetMeshFaceUvs { node_id, .. }
        | Command::SetMeshVertexWeights { node_id, .. }
        | Command::PaintMeshWeights { node_id, .. }
        | Command::ClearMeshVertexWeights { node_id, .. }
        | Command::ProcessMeshSkinWeights { node_id, .. }
        | Command::AddMorphDelta { node_id, .. }
        | Command::ClearMorphs { node_id, .. }
        | Command::SmoothSubdivideMesh { node_id, .. }
        | Command::BevelMesh { node_id, .. }
        | Command::DecimateMesh { node_id, .. }
        | Command::SetMeshSmoothShading { node_id, .. }
        | Command::SetMeshMaterial { node_id, .. }
        | Command::PaintMeshTexture { node_id, .. }
        | Command::PaintMeshSpot3D { node_id, .. }
        | Command::PaintMeshLine { node_id, .. }
        | Command::PaintMeshRect { node_id, .. }
        | Command::ProjectMeshUvs { node_id, .. }
        | Command::AutoUnwrapMesh { node_id, .. }
        | Command::SubdivideMeshFace { node_id, .. }
        | Command::FillMeshTexture { node_id, .. }
        | Command::SetMeshTexture { node_id, .. }
        | Command::SetMeshNormalMap { node_id, .. }
        | Command::SetMeshAoMap { node_id, .. }
        | Command::SetMeshRoughnessMap { node_id, .. }
        | Command::SetMeshLightmap { node_id, .. }
        | Command::SetMeshNprSlot { node_id, .. }
        | Command::SetMeshUvSeams { node_id, .. }
        | Command::NormalizeMeshTexelDensity { node_id, .. }
        | Command::SculptMeshStroke { node_id, .. }
        | Command::AddMeshPaintLayer { node_id, .. }
        | Command::SetMeshPaintLayer { node_id, .. }
        | Command::DeleteMeshPaintLayer { node_id, .. }
        | Command::SetMeshVertexColors { node_id, .. }
        | Command::ClearMeshVertexColors { node_id }
        | Command::SetMeshCreaseEdges { node_id, .. }
        | Command::SetMeshProxyNormals { node_id, .. }
        | Command::SetPixelLayerOpacity { node_id, .. }
        | Command::SetPixelOnionSkin { node_id, .. }
        | Command::SetPixelOnionSkinSettings { node_id, .. }
        | Command::DeletePixelLayer { node_id, .. }
        | Command::RenamePixelLayer { node_id, .. }
        | Command::ReorderPixelLayer { node_id, .. }
        | Command::MergePixelLayerDown { node_id, .. }
        | Command::DeletePixelFrame { node_id, .. }
        | Command::DuplicatePixelFrame { node_id, .. }
        | Command::ReorderPixelFrame { node_id, .. }
        | Command::ClearPixelRect { node_id, .. }
        | Command::MovePixelRect { node_id, .. }
        | Command::FlipPixelRect { node_id, .. }
        | Command::PastePixelClipboard { node_id, .. }
        | Command::BindNodeToBone { node_id, .. }
        | Command::SetNodeBoneMask { node_id, .. }
        | Command::SetNodeRigSkinned { node_id, .. }
        | Command::SetMorphWeightKeyframe { node_id, .. }
        | Command::RemoveMorphWeightKeyframe { node_id, .. }
        | Command::SetVisibilityKeyframe { node_id, .. }
        | Command::RemoveVisibilityKeyframe { node_id, .. }
        | Command::SetParentSwitchKeyframe { node_id, .. }
        | Command::RemoveParentSwitchKeyframe { node_id, .. }
        | Command::SetNodeTransformKeyframe { node_id, .. }
        | Command::RemoveNodeTransformKeyframe { node_id, .. }
        | Command::DuplicateNode { node_id, .. }
        | Command::SetNodeVisibility { node_id, .. }
        | Command::RenameNode { node_id, .. }
        | Command::ClearMeshTexture { node_id, .. }
        | Command::SetMorphTargetDeltas { node_id, .. }
        | Command::SetMorphDefaultWeight { node_id, .. }
        | Command::ApplyProxyCageDeform { node_id, .. }
        | Command::CleanupMesh { node_id, .. }
        | Command::AddMeshModifier { node_id, .. }
        | Command::RemoveMeshModifier { node_id, .. }
        | Command::MoveMeshModifier { node_id, .. }
        | Command::ApplyMeshModifiers { node_id }
        | Command::ArrayLinearMesh { node_id, .. }
        | Command::ArrayRadialMesh { node_id, .. }
        | Command::LoopCutMesh { node_id, .. }
        | Command::DisplaceMeshNoise { node_id, .. }
        | Command::SetNodeExtras { node_id, .. }
        | Command::SetCollisionHull { node_id, .. }
        | Command::SetMeshInstances { node_id, .. }
        | Command::SetMeshInstanceTints { node_id, .. }
        | Command::UpdateLightNode { node_id, .. }
        | Command::UpdateDecalNode { node_id, .. }
        | Command::PaintMeshGradient { node_id, .. }
        | Command::SetNodeMaterialOverride { node_id, .. }
        | Command::SetSceneNodeTransformKeyframe { node_id, .. }
        | Command::RemoveSceneNodeTransformKeyframe { node_id, .. }
        | Command::SetSceneVisibilityKeyframe { node_id, .. }
        | Command::RemoveSceneVisibilityKeyframe { node_id, .. }
        | Command::SetSceneMorphWeightKeyframe { node_id, .. }
        | Command::RemoveSceneMorphWeightKeyframe { node_id, .. } => {
            check_node_unlocked(scene, *node_id)
        }
    }
}

/// Post-execution Studio Invariant check invoked atomically at the outermost command boundary (`TS1`).
///
/// Whenever `scene.studio_workspace` is active (excluding isolated Virtual Studio tabs and explicit
/// workspace teardown/replacement), verifies strict 3-level hierarchy, `type_file` compatibility,
/// and parent-scoped unique sibling naming. Callers revert the command delta on error so partial or
/// leaked studio mutations are structurally impossible.
pub fn post_check_studio_invariants(scene: &SceneState, cmd: &Command) -> Result<(), CoreError> {
    if !scene.studio_workspace
        || scene.virtual_studio_isolated
        || scene.bypass_studio_create_guard
        || matches!(
            cmd,
            Command::SetStudioWorkspace(_) | Command::ReplaceSceneState(_)
        )
    {
        return Ok(());
    }
    validate_studio_hierarchy(scene)?;
    validate_studio_unique_sibling_names(scene)?;
    Ok(())
}

/// Deterministically marks every studio `RenderRefEntry` affected by `(cmd, delta)` as
/// `dirty = true` so atomic dirty-group saves (`SaveBundleOptions::incremental_dirty_only()`)
/// never miss a node transform, geometry edit, metadata edit, lock, or undo (`TS2`).
pub fn mark_affected_groups_dirty(scene: &mut SceneState, cmd: &Command, delta: &UndoDelta) {
    if scene.render_refs.is_empty() {
        return;
    }
    match cmd {
        Command::SelectNode(_)
        | Command::SetViewRenderer { .. }
        | Command::SetMode(_)
        | Command::SetShadingMode(_)
        | Command::SetDraftMode(_)
        | Command::SetLookDevPreset { .. }
        | Command::SaveCameraBookmark { .. }
        | Command::DeleteCameraBookmark { .. }
        | Command::SetStudioRenderConfig(_)
        | Command::SetPostProcess(_)
        | Command::SetSumieSettings(_)
        | Command::SetEnvironmentSettings(_)
        | Command::SetLightingSettings(_)
        | Command::SetNprLookParams { .. }
        | Command::SetLightDirection { .. } => return,
        Command::Transaction(cmds) => {
            if let UndoDelta::Transaction(deltas) = delta {
                for (c, d) in cmds.iter().zip(deltas.iter()) {
                    mark_affected_groups_dirty(scene, c, d);
                }
            } else {
                for c in cmds {
                    mark_affected_groups_dirty(scene, c, delta);
                }
            }
            return;
        }
        _ => {}
    }

    if let Some(gp) = infer_command_group_path(scene, cmd, delta) {
        if let Some(entry) = scene.render_refs.get_mut(&gp) {
            entry.dirty = true;
        }
    }
    mark_delta_groups_dirty(scene, delta);
}

/// Marks any `RenderRefEntry` referenced by a reverted or applied [`UndoDelta`] as `dirty = true`.
pub fn mark_delta_groups_dirty(scene: &mut SceneState, delta: &UndoDelta) {
    if scene.render_refs.is_empty() {
        return;
    }
    match delta {
        UndoDelta::Transaction(deltas) => {
            for d in deltas {
                mark_delta_groups_dirty(scene, d);
            }
        }
        UndoDelta::RestoreRenderRef { group_path, .. }
        | UndoDelta::RestoreGroupTypeFile { group_path, .. }
        | UndoDelta::RestoreGroupLocked { group_path, .. }
        | UndoDelta::RestoreGroupLoadState { group_path, .. } => {
            if let Some(entry) = scene.render_refs.get_mut(group_path) {
                entry.dirty = true;
            }
        }
        UndoDelta::RestoreScopedRig { rig_id, previous } => {
            if let Some(gp) = scene
                .scoped_rigs
                .get(rig_id)
                .map(|sr| sr.group_path.clone())
                .or_else(|| previous.as_ref().map(|sr| sr.group_path.clone()))
            {
                if let Some(entry) = scene.render_refs.get_mut(&gp) {
                    entry.dirty = true;
                }
            }
        }
        _ => {
            if let Some(nid) = primary_node_id_from_delta(delta) {
                if let Some(gp) = scene.group_path_for_node(nid).cloned() {
                    if let Some(entry) = scene.render_refs.get_mut(&gp) {
                        entry.dirty = true;
                    }
                }
            }
        }
    }
}

/// Deterministically infers the owning [`GroupPath`] of an applied `(cmd, delta)` pair so every
/// mutation path (GUI, Direct AI, MCP) records into the exact right per-group `SceneBurst` (or
/// `StudioGlobal` when `None`) in `TesselChangeHistory` (`TS1`).
pub fn infer_command_group_path(
    scene: &SceneState,
    cmd: &Command,
    delta: &UndoDelta,
) -> Option<GroupPath> {
    if scene.render_refs.is_empty() {
        return None;
    }
    match cmd {
        Command::CreateInStudioChildGroup {
            child_group_path, ..
        } => return Some(child_group_path.clone()),
        Command::SetGroupTypeFile { group_path, .. }
        | Command::SetGroupLocked { group_path, .. }
        | Command::SetGroupLoadState { group_path, .. }
        | Command::SetLinkedModule { group_path, .. }
        | Command::ReloadLinkedModuleGroup { group_path, .. }
        | Command::SetGroupPaletteEntry { group_path, .. }
        | Command::SetGroupPalette { group_path, .. }
        | Command::UpsertScopedRig { group_path, .. }
        | Command::ImportModuleGroup { group_path, .. } => {
            if group_path.is_studio_direct_child_group() || group_path.is_single_asset_root() {
                return Some(group_path.clone());
            }
            return None;
        }
        Command::RemoveScopedRig { rig_id }
        | Command::SetScopedRigPlayback { rig_id, .. }
        | Command::SetScopedRigBoneRotation { rig_id, .. } => {
            if let Some(gp) = scene
                .scoped_rigs
                .get(rig_id.trim())
                .map(|sr| sr.group_path.clone())
            {
                if gp.is_studio_direct_child_group() || gp.is_single_asset_root() {
                    return Some(gp);
                }
            }
            return None;
        }
        Command::CreateStudioGroup { .. } | Command::RemoveRenderRef(_) => return None,
        Command::UpsertRenderRef(entry) => {
            if entry.group_path.is_studio_direct_child_group()
                || entry.group_path.is_single_asset_root()
            {
                return Some(entry.group_path.clone());
            }
            return None;
        }
        Command::Transaction(cmds) => {
            if let UndoDelta::Transaction(deltas) = delta {
                for (c, d) in cmds.iter().rev().zip(deltas.iter().rev()) {
                    if let Some(gp) = infer_command_group_path(scene, c, d) {
                        return Some(gp);
                    }
                }
            }
            for c in cmds.iter().rev() {
                if let Some(gp) = infer_command_group_path(scene, c, delta) {
                    return Some(gp);
                }
            }
            return None;
        }
        _ => {}
    }

    if let Some(nid) = primary_node_id_from_delta(delta).or_else(|| primary_node_id_from_cmd(cmd)) {
        if let Some(gp) = scene.group_path_for_node(nid) {
            return Some(gp.clone());
        }
    }

    // Deleted nodes are no longer in `scene.nodes`; fall back to captured `previous_render_refs`.
    if let UndoDelta::RestoreNode {
        previous_render_refs,
        removed_render_ref,
        ..
    } = delta
    {
        if let Some((gp, _)) = removed_render_ref {
            return Some(gp.clone());
        }
        if let Some((gp, _, _)) = previous_render_refs.first() {
            return Some(gp.clone());
        }
    }
    None
}

fn primary_node_id_from_delta(delta: &UndoDelta) -> Option<NodeId> {
    match delta {
        UndoDelta::RemoveNode { id, .. } => Some(*id),
        UndoDelta::RestoreNode { node, .. } => Some(node.id),
        UndoDelta::RestoreNodeTransform { node_id, .. }
        | UndoDelta::RestoreNodeParent { node_id, .. }
        | UndoDelta::RestoreNodeVisibility { node_id, .. }
        | UndoDelta::RestoreNodeLocked { node_id, .. }
        | UndoDelta::RestoreNodeName { node_id, .. }
        | UndoDelta::RestorePixels { node_id, .. }
        | UndoDelta::RemovePixelLayer { node_id, .. }
        | UndoDelta::RestorePixelLayerVisible { node_id, .. }
        | UndoDelta::RestorePixelTiles { node_id, .. }
        | UndoDelta::PopPixelFrame { node_id, .. }
        | UndoDelta::RestoreActivePixelFrame { node_id, .. }
        | UndoDelta::RestoreActivePixelLayer { node_id, .. }
        | UndoDelta::RestorePixelFps { node_id, .. }
        | UndoDelta::RestoreVoxels { node_id, .. }
        | UndoDelta::RestoreVoxelFlipbook { node_id, .. }
        | UndoDelta::RestoreLowPolyMesh { node_id, .. }
        | UndoDelta::RestoreMeshTexturePixels { node_id, .. }
        | UndoDelta::RestoreMeshTextureFull { node_id, .. }
        | UndoDelta::RestoreMeshNormalMap { node_id, .. }
        | UndoDelta::RestoreMeshAoMap { node_id, .. }
        | UndoDelta::RestoreMeshRoughnessMap { node_id, .. }
        | UndoDelta::RestoreMeshLightmap { node_id, .. }
        | UndoDelta::RestoreMeshNprSlot { node_id, .. }
        | UndoDelta::RestoreMeshVertexPositions { node_id, .. }
        | UndoDelta::RestoreMeshPaintLayers { node_id, .. }
        | UndoDelta::RestoreMeshPaintLayerPixels { node_id, .. }
        | UndoDelta::RestoreMeshVertexColors { node_id, .. }
        | UndoDelta::RestoreMeshCreaseEdges { node_id, .. }
        | UndoDelta::RestoreMeshSmoothShading { node_id, .. }
        | UndoDelta::RestoreMeshMaterial { node_id, .. }
        | UndoDelta::RestoreMeshProxyNormals { node_id, .. }
        | UndoDelta::MoveMeshModifier { node_id, .. }
        | UndoDelta::RestoreNodeExtras { node_id, .. }
        | UndoDelta::RestoreCollisionHull { node_id, .. }
        | UndoDelta::RestoreMeshInstances { node_id, .. }
        | UndoDelta::RestoreMeshInstanceTints { node_id, .. }
        | UndoDelta::RestoreLightNode { node_id, .. }
        | UndoDelta::RestoreDecalNode { node_id, .. }
        | UndoDelta::RestoreNodeMaterialOverride { node_id, .. }
        | UndoDelta::RestoreNodeBoneBinding { node_id, .. }
        | UndoDelta::RestoreNodeRigSkinned { node_id, .. }
        | UndoDelta::RestoreMorphDefaultWeight { node_id, .. }
        | UndoDelta::RestorePixelLayerOpacity { node_id, .. }
        | UndoDelta::RestorePixelOnionSkin { node_id, .. }
        | UndoDelta::RestorePixelOnionSkinSettings { node_id, .. }
        | UndoDelta::RestorePixelCanvas { node_id, .. }
        | UndoDelta::RestorePixelLayer { node_id, .. }
        | UndoDelta::RestorePixelLayerName { node_id, .. }
        | UndoDelta::RestorePixelLayerOrder { node_id, .. }
        | UndoDelta::RestorePixelFrame { node_id, .. }
        | UndoDelta::RestoreDeletedPixelFrame { node_id, .. }
        | UndoDelta::RemoveInsertedPixelFrame { node_id, .. }
        | UndoDelta::RestorePixelFrameOrder { node_id, .. } => Some(*node_id),
        UndoDelta::RemovePrefabSubtree { inserted_ids, .. } => inserted_ids.first().copied(),
        UndoDelta::RevertSplitVoxelByRig { source_node_id, .. } => Some(*source_node_id),
        UndoDelta::Transaction(deltas) => deltas.iter().rev().find_map(primary_node_id_from_delta),
        _ => None,
    }
}

fn primary_node_id_from_cmd(cmd: &Command) -> Option<NodeId> {
    match cmd {
        Command::DeleteNode(id) => Some(*id),
        Command::SetNodeTransform { node_id, .. }
        | Command::SetNodeParent { node_id, .. }
        | Command::SetNodeVisibility { node_id, .. }
        | Command::SetNodeLocked { node_id, .. }
        | Command::RenameNode { node_id, .. }
        | Command::DuplicateNode { node_id, .. }
        | Command::JoinLowPolyMeshes {
            target_node_id: node_id,
            ..
        }
        | Command::BooleanLowPolyMesh {
            target_node_id: node_id,
            ..
        }
        | Command::BridgeLowPolyMeshes {
            target_node_id: node_id,
            ..
        } => Some(*node_id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use crate::command::{Command, HistoryStack};
    use crate::error::CoreError;
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;
    use crate::scene::{
        validate_studio_hierarchy, validate_studio_unique_sibling_names, GroupPath, GroupTypeFile,
        SceneState, Transform, ViewRendererHelper,
    };

    fn setup_studio_scene() -> (SceneState, HistoryStack, GroupPath, GroupPath) {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        let main_gp = GroupPath::studio_group("city").unwrap();
        let child_gp = main_gp.join("blocks").unwrap();
        history
            .execute(&mut scene, Command::SetStudioWorkspace(true))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: main_gp.clone(),
                    name: "City".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: child_gp.clone(),
                    name: "Blocks".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        (scene, history, main_gp, child_gp)
    }

    #[test]
    fn ts1_locked_node_and_group_guards_enforce_inheritance_and_roundtrip() {
        let (mut scene, mut history, main_gp, child_gp) = setup_studio_scene();
        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Tower".into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
        let tower_id = scene.selected_node.unwrap();

        // Lock node directly: blocks transform, rename, delete, preview, and ClearScene.
        history
            .execute(
                &mut scene,
                Command::SetNodeLocked {
                    node_id: tower_id,
                    locked: true,
                },
            )
            .unwrap();
        assert!(scene.is_node_locked(tower_id));
        assert!(scene.is_node_effectively_locked(tower_id));

        assert!(matches!(
            history.execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: tower_id,
                    transform: Transform {
                        translation: Vec3::new(3.0, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            ),
            Err(CoreError::LockedNodeOrGroup(_))
        ));
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::RenameNode {
                    node_id: tower_id,
                    name: "Renamed".into(),
                },
            ),
            Err(CoreError::LockedNodeOrGroup(_))
        ));
        assert!(matches!(
            history.execute(&mut scene, Command::DeleteNode(tower_id)),
            Err(CoreError::LockedNodeOrGroup(_))
        ));
        assert!(matches!(
            history.execute(&mut scene, Command::ClearScene),
            Err(CoreError::LockedNodeOrGroup(_))
        ));
        // Gizmo preview must also ignore locked nodes.
        scene.preview_node_transform(
            tower_id,
            Transform {
                translation: Vec3::new(9.0, 0.0, 0.0),
                ..Transform::default()
            },
        );
        assert_eq!(scene.nodes[&tower_id].transform.translation, Vec3::ZERO);

        // Unlock node via Undo, then lock parent MainGroup and verify transitive lock inheritance.
        history.undo(&mut scene).unwrap();
        assert!(!scene.is_node_effectively_locked(tower_id));

        history
            .execute(
                &mut scene,
                Command::SetGroupLocked {
                    group_path: main_gp.clone(),
                    locked: true,
                },
            )
            .unwrap();
        assert!(scene.is_group_effectively_locked(&main_gp));
        assert!(scene.is_group_effectively_locked(&child_gp));
        assert!(scene.is_node_effectively_locked(tower_id));
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Blocked".into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            ),
            Err(CoreError::LockedNodeOrGroup(_))
        ));

        // Unlock MainGroup -> edits succeed again.
        history
            .execute(
                &mut scene,
                Command::SetGroupLocked {
                    group_path: main_gp,
                    locked: false,
                },
            )
            .unwrap();
        assert!(!scene.is_node_effectively_locked(tower_id));
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: tower_id,
                    transform: Transform {
                        translation: Vec3::new(2.0, 0.0, 0.0),
                        ..Transform::default()
                    },
                },
            )
            .unwrap();
        assert_eq!(scene.nodes[&tower_id].transform.translation.x, 2.0);
    }

    #[test]
    fn ts1_studio_clear_scene_sibling_unique_naming_and_unified_gui_history() {
        let (mut scene, mut history, main_gp, child_gp) = setup_studio_scene();

        // Create two identically named meshes in the same ChildGroup -> auto-deduplicated!
        for _ in 0..2 {
            history
                .execute(
                    &mut scene,
                    Command::CreateInStudioChildGroup {
                        child_group_path: child_gp.clone(),
                        parent_node: None,
                        command: Box::new(Command::CreatePrimitiveMesh {
                            name: "Pillar".into(),
                            kind: PrimitiveKind::Cube,
                            size: 1.0,
                            material: PaletteIndex::DEFAULT_ACTIVE,
                        }),
                    },
                )
                .unwrap();
        }
        let child_root = scene.render_refs[&child_gp].root_node_id.unwrap();
        let mut names: Vec<String> = scene
            .nodes
            .values()
            .filter(|n| n.parent == Some(child_root))
            .map(|n| n.name.clone())
            .collect();
        names.sort();
        assert_eq!(names, vec!["Pillar".to_string(), "Pillar_2".to_string()]);
        assert!(validate_studio_hierarchy(&scene).is_ok());
        assert!(validate_studio_unique_sibling_names(&scene).is_ok());

        // Renaming Pillar_2 onto colliding sibling Pillar is rejected.
        let p2_id = scene
            .nodes
            .values()
            .find(|n| n.name == "Pillar_2")
            .unwrap()
            .id;
        assert!(matches!(
            history.execute(
                &mut scene,
                Command::RenameNode {
                    node_id: p2_id,
                    name: "Pillar".into(),
                },
            ),
            Err(CoreError::StudioHierarchyViolation(_))
        ));

        // Unified TesselChangeHistory automatically captured direct HistoryStack::execute turns!
        let tc = history.tessel_change_history();
        assert!(tc.active_turn_count() >= 5);
        let child_log = tc.scene_change(&child_gp).expect("child group log");
        assert!(child_log.len() >= 2);

        // ClearScene succeeds cleanly in .tesselstudio without mid-way MainGroup failure,
        // and Undo restores the full 3-level hierarchy bit-for-bit.
        let pre_clear_nodes = scene.nodes.len();
        let pre_clear_refs = scene.render_refs.len();
        history.execute(&mut scene, Command::ClearScene).unwrap();
        assert!(scene.nodes.is_empty());
        assert!(scene.render_refs.is_empty());
        assert!(validate_studio_hierarchy(&scene).is_ok());

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.nodes.len(), pre_clear_nodes);
        assert_eq!(scene.render_refs.len(), pre_clear_refs);
        assert!(scene.render_refs.contains_key(&main_gp));
        assert!(scene.render_refs.contains_key(&child_gp));
        assert!(validate_studio_hierarchy(&scene).is_ok());
        assert!(validate_studio_unique_sibling_names(&scene).is_ok());

        // ViewRendererReadOnly blocks mutations atomically without corrupting scene.
        history
            .execute(
                &mut scene,
                Command::SetViewRenderer {
                    active: true,
                    helper: Some(ViewRendererHelper::CameraWalkNoclip),
                },
            )
            .unwrap();
        assert_eq!(
            history.execute(&mut scene, Command::ClearScene),
            Err(CoreError::ViewRendererReadOnly)
        );
        assert_eq!(scene.nodes.len(), pre_clear_nodes);
    }

    #[test]
    fn ts6_group_load_state_culling_causal_graph_and_eviction_roundtrip() {
        use crate::math::{CausalEntityId, CausalGraph, TraversalDirection};
        use crate::scene::{
            evaluate_unified_culling, CullReason, CullingCameraInput, GroupLoadState,
            StudioRenderConfig,
        };
        use glam::Mat4;

        let (mut scene, mut history, main_gp, child_gp) = setup_studio_scene();
        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Landmark".into(),
                        kind: PrimitiveKind::Cube,
                        size: 2.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
        let landmark_id = scene.selected_node.unwrap();
        let _ = scene.recompute_render_ref_bounds(&child_gp);
        let _ = scene.recompute_render_ref_bounds(&main_gp);

        // Lock MainGroup and verify SetGroupLoadState still succeeds (streaming does not edit geometry).
        history
            .execute(
                &mut scene,
                Command::SetGroupLocked {
                    group_path: main_gp.clone(),
                    locked: true,
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetGroupLoadState {
                    group_path: main_gp.clone(),
                    load_state: GroupLoadState::ProxyBbox,
                },
            )
            .unwrap();
        assert_eq!(
            scene.effective_group_load_state(&main_gp),
            GroupLoadState::ProxyBbox
        );
        // Inheritance: ChildGroup inherits ProxyBbox from MainGroup.
        assert_eq!(
            scene.effective_group_load_state(&child_gp),
            GroupLoadState::ProxyBbox
        );
        assert_eq!(
            scene.effective_node_load_state(landmark_id),
            GroupLoadState::ProxyBbox
        );

        let eye = Vec3::new(0.0, 2.0, 6.0);
        let target = Vec3::new(0.0, 1.0, 0.0);
        let view_proj = Mat4::perspective_rh(60.0f32.to_radians(), 1.0, 0.1, 100.0)
            * Mat4::look_at_rh(eye, target, Vec3::Y);
        let cam = CullingCameraInput {
            position: eye,
            forward: (target - eye).normalize(),
            view_proj,
            orthographic: false,
        };
        let cull_proxy = evaluate_unified_culling(
            &scene.render_refs,
            &StudioRenderConfig::default(),
            cam,
            |_, _| None,
        );
        assert_eq!(
            cull_proxy.decisions[&child_gp].reason,
            CullReason::ProxyBbox
        );
        assert!(!cull_proxy.decisions[&child_gp].visible);
        assert!(!cull_proxy.decisions[&child_gp].cast_shadow);
        assert_eq!(cull_proxy.stats.culled_by_load_state, 2);

        // Transition ChildGroup to Unloaded (dominates parent ProxyBbox).
        history
            .execute(
                &mut scene,
                Command::SetGroupLoadState {
                    group_path: child_gp.clone(),
                    load_state: GroupLoadState::Unloaded,
                },
            )
            .unwrap();
        assert_eq!(
            scene.effective_group_load_state(&child_gp),
            GroupLoadState::Unloaded
        );
        let cull_unloaded = evaluate_unified_culling(
            &scene.render_refs,
            &StudioRenderConfig::default(),
            cam,
            |_, _| None,
        );
        assert_eq!(
            cull_unloaded.decisions[&child_gp].reason,
            CullReason::Unloaded
        );

        // Evicting heavy RAM payloads preserves nodes, render_refs, world_aabb, hierarchy, and CausalGraph!
        let evicted = scene.evict_unloaded_group_payloads(&main_gp);
        assert_eq!(evicted, 1);
        assert!(!scene.lowpoly_meshes.contains_key(&landmark_id));
        assert!(scene.group_has_evicted_payloads(&child_gp));
        assert!(validate_studio_hierarchy(&scene).is_ok());

        let graph = CausalGraph::from_scene(&scene);
        let trace = graph
            .trace(
                &CausalEntityId::MainGroup(main_gp.to_string()),
                TraversalDirection::Out,
                3,
                None,
            )
            .unwrap();
        assert!(
            trace
                .nodes
                .iter()
                .any(|n| n.entity == CausalEntityId::Node(landmark_id)),
            "CausalGraph must preserve MainGroup -> ChildGroup -> Node lineage even when payloads are evicted"
        );

        // Undo restores previous load states cleanly.
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.effective_group_load_state(&child_gp),
            GroupLoadState::ProxyBbox
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.effective_group_load_state(&main_gp),
            GroupLoadState::Loaded
        );
        assert_eq!(
            scene.effective_group_load_state(&child_gp),
            GroupLoadState::Loaded
        );
    }

    #[test]
    fn ts7_view_renderer_solo_group_section_plane_and_human_eye_roundtrip() {
        use crate::scene::{
            SectionPlaneState, WalkthroughCharacterConfig, DEFAULT_HUMAN_EYE_HEIGHT_M,
        };

        let (mut scene, mut history, main_gp, child_gp) = setup_studio_scene();
        let other_main = GroupPath::studio_group("props").unwrap();
        let other_child = other_main.join("crates").unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: other_main.clone(),
                    name: "Props".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateStudioGroup {
                    group_path: other_child.clone(),
                    name: "Crates".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: child_gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Building".into(),
                        kind: PrimitiveKind::Cube,
                        size: 2.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
        let building_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: other_child.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Crate".into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.0,
                        material: PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();
        let crate_id = scene.selected_node.unwrap();

        // Activate strict read-only View Renderer mode.
        history
            .execute(
                &mut scene,
                Command::SetViewRenderer {
                    active: true,
                    helper: Some(ViewRendererHelper::SpawnCharacterHelper),
                },
            )
            .unwrap();

        // Solo MainGroup works inside ViewRendererReadOnly without mutating authored node.visible!
        history
            .execute(&mut scene, Command::SetSoloGroup(Some(main_gp.clone())))
            .unwrap();
        assert!(scene.is_node_visible_under_solo(building_id));
        assert!(!scene.is_node_visible_under_solo(crate_id));
        assert!(scene.nodes[&crate_id].visible);

        // Real-time section plane works inside ViewRendererReadOnly and normalizes equation cleanly.
        let plane = SectionPlaneState::from_axis("-y", 1.5, true).unwrap();
        history
            .execute(&mut scene, Command::SetSectionPlane(plane))
            .unwrap();
        let eq = scene.section_plane.plane_equation();
        assert_eq!(eq, [0.0, -1.0, 0.0, 1.5]);

        // Clear solo & disable plane.
        history
            .execute(&mut scene, Command::SetSoloGroup(None))
            .unwrap();
        assert!(scene.is_node_visible_under_solo(crate_id));

        // Human-eye 1.65 m walkthrough preset aligns cleanly with Issue #34.
        let human_eye = WalkthroughCharacterConfig::human_eye();
        assert!((human_eye.eye_height_m() - DEFAULT_HUMAN_EYE_HEIGHT_M).abs() < 1e-4);
        assert!((human_eye.eye_height_m() - 1.65).abs() < 1e-4);
    }
}
