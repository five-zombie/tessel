use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::error::CoreError;
use crate::scene::{
    AppMode, GroupPath, GroupTypeFile, NodeId, NodeKind, RenderRefEntry, SceneState,
};

/// The 3 focused authoring stages inside an isolated Virtual Studio Modeling session (`§3.3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum VirtualStudioStage {
    /// Stage 1: Clay/solid structural geometry & normals view without heavy shading.
    #[default]
    Modeling,
    /// Stage 2: Palette and PBR/material coloring with full shading restored.
    ColorStudio,
    /// Stage 3: Surface texture painting & UV/normal map authoring.
    TexturingStudio,
}

impl VirtualStudioStage {
    pub const ALL: [Self; 3] = [Self::Modeling, Self::ColorStudio, Self::TexturingStudio];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Modeling => "1. Modeling",
            Self::ColorStudio => "2. Color Studio",
            Self::TexturingStudio => "3. Texturing Studio",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Modeling => "Modeling",
            Self::ColorStudio => "Color",
            Self::TexturingStudio => "Texturing",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::Modeling => "Clay/solid view — focus on silhouette, geometry & normals",
            Self::ColorStudio => "Full palette & material shading — assign colors and roughness",
            Self::TexturingStudio => "3D texture painting & UV maps — paint surface details",
        }
    }
}

/// Metadata linking an isolated Virtual Studio session back to its parent Main Studio group/subtree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualStudioOrigin {
    /// Modular group path when isolating a `group-scene` or `child-group` from `studio/ref`.
    pub group_path: Option<GroupPath>,
    /// Human-readable display label for tab title and Virtual Studio banner.
    pub group_label: String,
    /// Locked `type_file` contract enforced when committing changes back to Main Studio.
    pub group_type_file: Option<GroupTypeFile>,
    /// Original `NodeId`s extracted from Main Studio at isolation time.
    pub source_node_ids: BTreeSet<NodeId>,
    /// External parents detached while isolated, restored deterministically on commit.
    pub original_parents: BTreeMap<NodeId, Option<NodeId>>,
    /// Whether Main Studio's `CharacterRig` belongs to this isolated group.
    pub owns_rig: bool,
}

/// Output of [`extract_virtual_studio_group`]: an isolated `SceneState` plus its merge origin.
#[derive(Debug, Clone)]
pub struct VirtualStudioExtraction {
    pub isolated_scene: SceneState,
    pub origin: VirtualStudioOrigin,
}

/// Applies the viewport shading/tool configuration for `stage` inside a Virtual Studio scene.
pub fn apply_virtual_studio_stage(scene: &mut SceneState, stage: VirtualStudioStage) {
    match stage {
        VirtualStudioStage::Modeling => {
            scene.studio_render_config.structural_clay_only = true;
            scene.lowpoly_paint_mode = false;
            scene.sculpt_mode = false;
            scene.weight_paint_mode = false;
        }
        VirtualStudioStage::ColorStudio => {
            scene.studio_render_config.structural_clay_only = false;
            scene.lowpoly_paint_mode = false;
            scene.sculpt_mode = false;
            scene.weight_paint_mode = false;
        }
        VirtualStudioStage::TexturingStudio => {
            scene.studio_render_config.structural_clay_only = false;
            scene.sculpt_mode = false;
            scene.weight_paint_mode = false;
            scene.lowpoly_paint_mode = !scene.lowpoly_meshes.is_empty();
        }
    }
    scene.bump_render_settings_gen();
    scene.dirty_viewport = true;
}

/// Extracts a single `group-scene` / `child-group` (or selected node subtree) from `main_scene`
/// into a lightweight isolated `SceneState` initialized at [`VirtualStudioStage::Modeling`].
///
/// Untouched geometry uses cheap `Arc` CoW handles (`MF1a`), preserving shared palette indices and
/// exact `NodeId`s until [`merge_virtual_studio_into_main`] commits edits back to Main Studio.
pub fn extract_virtual_studio_group(
    main_scene: &SceneState,
    target_group_path: Option<&GroupPath>,
    target_node_id: Option<NodeId>,
) -> Result<VirtualStudioExtraction, CoreError> {
    if main_scene.is_view_renderer_locked() {
        return Err(CoreError::ViewRendererReadOnly);
    }

    // Resolve target RenderRefEntry (prefer explicit group_path, then node's owning group_path).
    let resolved_group_path: Option<GroupPath> = match target_group_path {
        Some(gp) => {
            if !main_scene.render_refs.contains_key(gp) {
                return Err(CoreError::RenderRefNotFound(gp.to_string()));
            }
            Some(gp.clone())
        }
        None => target_node_id.and_then(|nid| main_scene.group_path_for_node(nid).cloned()),
    };

    let (source_node_ids, group_label, group_type_file) = if let Some(ref gp) = resolved_group_path
    {
        let entry = main_scene
            .render_refs
            .get(gp)
            .ok_or_else(|| CoreError::RenderRefNotFound(gp.to_string()))?;
        let mut ids = BTreeSet::new();
        if let Some(root_id) = entry.root_node_id {
            if main_scene.nodes.contains_key(&root_id) {
                ids.insert(root_id);
            }
        }
        for &mid in &entry.member_node_ids {
            if main_scene.nodes.contains_key(&mid) {
                ids.insert(mid);
            }
        }
        // Include any direct/nested descendants whose owning group resolves to `gp`.
        for &nid in main_scene.nodes.keys() {
            if main_scene.group_path_for_node(nid) == Some(gp) {
                ids.insert(nid);
            }
        }
        if ids.is_empty() {
            return Err(CoreError::RenderRefNotFound(gp.to_string()));
        }
        (ids, gp.leaf().to_string(), Some(entry.type_file))
    } else {
        let root_id = target_node_id
            .or(main_scene.selected_node)
            .ok_or(CoreError::NodeNotFound(NodeId(0)))?;
        let root_node = main_scene
            .nodes
            .get(&root_id)
            .ok_or(CoreError::NodeNotFound(root_id))?;
        let subtree: BTreeSet<NodeId> = main_scene
            .collect_subtree_postorder(root_id)
            .into_iter()
            .collect();
        if subtree.is_empty() {
            return Err(CoreError::NodeNotFound(root_id));
        }
        (subtree, root_node.name.clone(), None)
    };

    let mut isolated = SceneState::new();
    isolated.unit_scale = main_scene.unit_scale;
    isolated.light_azimuth = main_scene.light_azimuth;
    isolated.light_elevation = main_scene.light_elevation;
    isolated.shading_mode = main_scene.shading_mode;
    isolated.palette = main_scene.palette.clone();
    isolated.active_color = main_scene.active_color;
    isolated.environment = main_scene.environment;
    isolated.lighting = main_scene.lighting;
    isolated.post_process = main_scene.post_process;
    isolated.sumie = main_scene.sumie;
    isolated.npr_look = main_scene.npr_look;
    isolated.lookdev_preset = main_scene.lookdev_preset;
    isolated.studio_render_config = main_scene.studio_render_config;

    let mut original_parents = BTreeMap::new();
    for &nid in &source_node_ids {
        if let Some(node) = main_scene.nodes.get(&nid) {
            let mut copy = node.clone();
            if copy
                .parent
                .is_some_and(|pid| !source_node_ids.contains(&pid))
            {
                original_parents.insert(nid, copy.parent);
                copy.parent = None;
            }
            isolated.nodes.insert(nid, copy);
        }
        if let Some(mesh) = main_scene.lowpoly_meshes.get(&nid) {
            isolated.lowpoly_meshes.insert(nid, Arc::clone(mesh));
        }
        if let Some(vol) = main_scene.voxel_volumes.get(&nid) {
            isolated.voxel_volumes.insert(nid, vol.clone());
        }
        if let Some(fb) = main_scene.voxel_flipbooks.get(&nid) {
            isolated.voxel_flipbooks.insert(nid, fb.clone());
        }
        if let Some(canvas) = main_scene.pixel_canvases.get(&nid) {
            isolated.pixel_canvases.insert(nid, canvas.clone());
        }
        if let Some(light) = main_scene.scene_lights.get(&nid) {
            isolated.scene_lights.insert(nid, *light);
        }
        if let Some(decal) = main_scene.decals.get(&nid) {
            isolated.decals.insert(nid, decal.clone());
        }
        if let Some(extras) = main_scene.node_extras.get(&nid) {
            isolated.node_extras.insert(nid, extras.clone());
        }
        if let Some(hull) = main_scene.collision_hulls.get(&nid) {
            isolated.collision_hulls.insert(nid, hull.clone());
        }
        if let Some(inst) = main_scene.mesh_instances.get(&nid) {
            isolated.mesh_instances.insert(nid, inst.clone());
        }
        if let Some(ov) = main_scene.node_material_overrides.get(&nid) {
            isolated.node_material_overrides.insert(nid, *ov);
        }
    }

    let owns_rig = main_scene.character_rig.as_ref().is_some_and(|rig| {
        source_node_ids.iter().any(|id| {
            main_scene
                .nodes
                .get(id)
                .is_some_and(|n| n.kind == NodeKind::RigRoot)
        }) || rig
            .bindings
            .iter()
            .any(|b| source_node_ids.contains(&b.node_id))
            || source_node_ids.iter().any(|id| {
                (main_scene.lowpoly_meshes.contains_key(id)
                    || main_scene.voxel_volumes.contains_key(id))
                    && rig.should_skin_node_in_scene(main_scene, *id)
                    && main_scene.render_refs.len() <= 1
            })
    });
    if owns_rig {
        isolated.character_rig = main_scene.character_rig.clone();
    }

    isolated.active_mode = infer_isolated_mode(&isolated, group_type_file, owns_rig);
    isolated.selected_node = target_node_id
        .filter(|id| isolated.nodes.contains_key(id))
        .or_else(|| {
            resolved_group_path
                .as_ref()
                .and_then(|gp| main_scene.render_refs.get(gp))
                .and_then(|r| r.root_node_id)
                .filter(|id| isolated.nodes.contains_key(id))
        })
        .or_else(|| isolated.nodes.keys().next().copied());
    isolated.sync_next_node_id(main_scene.next_node_id());

    if let (Some(gp), Some(tf)) = (resolved_group_path.clone(), group_type_file) {
        let mut ref_entry = main_scene
            .render_refs
            .get(&gp)
            .cloned()
            .unwrap_or_else(|| RenderRefEntry::new(gp.clone(), tf));
        ref_entry.member_node_ids = source_node_ids.clone();
        ref_entry.dirty = false;
        isolated.render_refs.insert(gp.clone(), ref_entry);
        let _ = isolated.recompute_render_ref_bounds(&gp);
    }

    isolated.virtual_studio_isolated = true;
    isolated.studio_workspace = false;
    apply_virtual_studio_stage(&mut isolated, VirtualStudioStage::Modeling);

    Ok(VirtualStudioExtraction {
        isolated_scene: isolated,
        origin: VirtualStudioOrigin {
            group_path: resolved_group_path,
            group_label,
            group_type_file,
            source_node_ids,
            original_parents,
            owns_rig,
        },
    })
}

fn infer_isolated_mode(
    isolated: &SceneState,
    type_file: Option<GroupTypeFile>,
    owns_rig: bool,
) -> AppMode {
    if owns_rig && isolated.character_rig.is_some() {
        return AppMode::Character;
    }
    if let Some(tf) = type_file {
        return match tf {
            GroupTypeFile::Pixel => AppMode::Pixel,
            GroupTypeFile::Voxel => AppMode::Voxel,
            GroupTypeFile::LowPoly
            | GroupTypeFile::LowMidPoly
            | GroupTypeFile::MidPoly
            | GroupTypeFile::MidHighPoly => AppMode::LowPoly,
        };
    }
    if !isolated.lowpoly_meshes.is_empty() {
        AppMode::LowPoly
    } else if !isolated.voxel_volumes.is_empty() {
        AppMode::Voxel
    } else if !isolated.pixel_canvases.is_empty() {
        AppMode::Pixel
    } else {
        AppMode::LowPoly
    }
}

/// Deterministically merges an edited Virtual Studio scene back into `main_scene`, returning a new
/// `SceneState` suitable for atomic undoable commit via `Command::ReplaceSceneState`.
///
/// Guarantees:
/// - Rejects commit if `main_scene` is locked in `View Renderer` mode (`CoreError::ViewRendererReadOnly`).
/// - Validates all edited nodes against `origin.group_type_file` (`CoreError::GroupTypeMismatch`).
/// - Preserves untouched groups' `Arc` payloads, `MeshVersion`s, and clean `dirty == false` flags
///   so Main Studio only rebuilds the modified `RenderRefEntry`.
/// - Remaps newly added nodes in Virtual Studio to fresh collision-free `NodeId`s in Main Studio.
pub fn merge_virtual_studio_into_main(
    main_scene: &SceneState,
    origin: &VirtualStudioOrigin,
    edited_scene: &SceneState,
) -> Result<SceneState, CoreError> {
    if main_scene.is_view_renderer_locked() {
        return Err(CoreError::ViewRendererReadOnly);
    }

    if let Some(tf) = origin.group_type_file {
        let gp_str = origin
            .group_path
            .as_ref()
            .map_or_else(|| origin.group_label.clone(), ToString::to_string);
        for node in edited_scene.nodes.values() {
            if !tf.allows_node_kind(node.kind) {
                return Err(CoreError::GroupTypeMismatch {
                    group_path: gp_str,
                    expected: tf.to_string(),
                    kind: node.kind,
                });
            }
        }
        if edited_scene.character_rig.is_some() && !tf.allows_node_kind(NodeKind::RigRoot) {
            return Err(CoreError::GroupTypeMismatch {
                group_path: gp_str,
                expected: tf.to_string(),
                kind: NodeKind::RigRoot,
            });
        }
    }

    let mut next = main_scene.clone();

    // 1. Remove any originally extracted nodes deleted inside Virtual Studio.
    for &old_id in &origin.source_node_ids {
        if !edited_scene.nodes.contains_key(&old_id) {
            remove_node_completely(&mut next, old_id);
        }
    }

    // 2. Build deterministic old -> main NodeId mapping (reusing original IDs, allocating fresh IDs
    //    for any newly created nodes in Virtual Studio).
    let mut id_remap: BTreeMap<NodeId, NodeId> = BTreeMap::new();
    for &edited_id in edited_scene.nodes.keys() {
        if origin.source_node_ids.contains(&edited_id) {
            id_remap.insert(edited_id, edited_id);
        } else {
            let fresh = next.allocate_node_id();
            id_remap.insert(edited_id, fresh);
        }
    }

    // 3. Apply surviving & newly added nodes back into `next` (preserving `Arc` CoW handles).
    let mut merged_member_ids = BTreeSet::new();
    let isolated_group_root = origin
        .group_path
        .as_ref()
        .and_then(|gp| next.render_refs.get(gp))
        .and_then(|e| e.root_node_id)
        .filter(|rid| edited_scene.nodes.contains_key(rid));
    let fallback_external_parent = isolated_group_root.or_else(|| {
        origin
            .original_parents
            .values()
            .flatten()
            .copied()
            .find(|pid| next.nodes.contains_key(pid))
    });

    for (&edited_id, edited_node) in &edited_scene.nodes {
        let Some(&target_id) = id_remap.get(&edited_id) else {
            continue;
        };
        merged_member_ids.insert(target_id);

        let mapped_parent = match edited_node.parent {
            Some(pid) => id_remap.get(&pid).copied(),
            None => origin
                .original_parents
                .get(&edited_id)
                .copied()
                .flatten()
                .filter(|pid| next.nodes.contains_key(pid))
                .or_else(|| {
                    if !origin.source_node_ids.contains(&edited_id) {
                        fallback_external_parent
                    } else {
                        None
                    }
                }),
        };

        let mut merged_node = edited_node.clone();
        merged_node.id = target_id;
        merged_node.parent = mapped_parent;
        next.nodes.insert(target_id, merged_node);

        match edited_scene.lowpoly_meshes.get(&edited_id) {
            Some(m) => {
                next.lowpoly_meshes.insert(target_id, Arc::clone(m));
            }
            None => {
                next.lowpoly_meshes.remove(&target_id);
            }
        }
        match edited_scene.voxel_volumes.get(&edited_id) {
            Some(v) => {
                next.voxel_volumes.insert(target_id, v.clone());
            }
            None => {
                next.voxel_volumes.remove(&target_id);
            }
        }
        match edited_scene.voxel_flipbooks.get(&edited_id) {
            Some(fb) => {
                next.voxel_flipbooks.insert(target_id, fb.clone());
            }
            None => {
                next.voxel_flipbooks.remove(&target_id);
            }
        }
        match edited_scene.pixel_canvases.get(&edited_id) {
            Some(c) => {
                next.pixel_canvases.insert(target_id, c.clone());
            }
            None => {
                next.pixel_canvases.remove(&target_id);
            }
        }
        match edited_scene.scene_lights.get(&edited_id) {
            Some(l) => {
                next.scene_lights.insert(target_id, *l);
            }
            None => {
                next.scene_lights.remove(&target_id);
            }
        }
        match edited_scene.decals.get(&edited_id) {
            Some(d) => {
                next.decals.insert(target_id, d.clone());
            }
            None => {
                next.decals.remove(&target_id);
            }
        }
        match edited_scene.node_extras.get(&edited_id) {
            Some(ex) => {
                next.node_extras.insert(target_id, ex.clone());
            }
            None => {
                next.node_extras.remove(&target_id);
            }
        }
        match edited_scene.collision_hulls.get(&edited_id) {
            Some(h) => {
                next.collision_hulls.insert(target_id, h.clone());
            }
            None => {
                next.collision_hulls.remove(&target_id);
            }
        }
        match edited_scene.mesh_instances.get(&edited_id) {
            Some(inst) => {
                next.mesh_instances.insert(target_id, inst.clone());
            }
            None => {
                next.mesh_instances.remove(&target_id);
            }
        }
        match edited_scene.node_material_overrides.get(&edited_id) {
            Some(ov) => {
                next.node_material_overrides.insert(target_id, *ov);
            }
            None => {
                next.node_material_overrides.remove(&target_id);
            }
        }
    }

    // 4. Sync palette modifications made in Color/Texturing stages back into shared palette.
    for (&idx, entry) in edited_scene.palette.iter() {
        if main_scene.palette.get(idx) != Some(entry) {
            next.palette.set(idx, entry.clone());
        }
    }

    // 5. Sync CharacterRig if owned by this isolated group (or newly created inside Virtual Studio).
    if origin.owns_rig || (edited_scene.character_rig.is_some() && next.character_rig.is_none()) {
        next.character_rig = edited_scene.character_rig.clone().map(|mut rig| {
            let raw_remap: BTreeMap<u64, NodeId> =
                id_remap.iter().map(|(old, new)| (old.0, *new)).collect();
            rig.remap_node_ids(&raw_remap);
            rig
        });
    }

    // 6. Update ONLY the edited group's `RenderRefEntry` (`dirty = true` + recomputed world_aabb).
    if let Some(ref gp) = origin.group_path {
        if let Some(entry) = next.render_refs.get_mut(gp) {
            entry.member_node_ids = merged_member_ids.clone();
            if entry
                .root_node_id
                .is_some_and(|rid| !next.nodes.contains_key(&rid))
            {
                entry.root_node_id = merged_member_ids.iter().next().copied();
            }
            entry.dirty = true;
        }
        let _ = next.recompute_render_ref_bounds(gp);
    }

    if let Some(sel) = next.selected_node {
        if !next.nodes.contains_key(&sel) {
            next.selected_node = merged_member_ids.iter().next().copied();
        }
    }
    next.invalidate_world_matrix_cache();
    Ok(next)
}

fn remove_node_completely(scene: &mut SceneState, id: NodeId) {
    scene.nodes.remove(&id);
    scene.lowpoly_meshes.remove(&id);
    scene.voxel_volumes.remove(&id);
    scene.voxel_flipbooks.remove(&id);
    scene.pixel_canvases.remove(&id);
    scene.scene_lights.remove(&id);
    scene.decals.remove(&id);
    scene.node_extras.remove(&id);
    scene.collision_hulls.remove(&id);
    scene.mesh_instances.remove(&id);
    scene.node_material_overrides.remove(&id);
    if let Some(rig) = scene.character_rig.as_mut() {
        rig.bindings.retain(|b| b.node_id != id);
        rig.unrigged_nodes.remove(&id);
        rig.smooth_skinned_voxel_nodes.remove(&id);
    }
    for entry in scene.render_refs.values_mut() {
        if entry.root_node_id == Some(id) {
            entry.root_node_id = None;
        }
        entry.member_node_ids.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, HistoryStack};
    use crate::mesh::PrimitiveKind;
    use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
    use crate::scene::{Transform, ViewRendererState};

    #[test]
    fn mf5c_virtual_studio_3_stage_extract_edit_commit_isolates_dirty_ref_and_preserves_untouched_arc(
    ) {
        let mut main = SceneState::new();
        let mut main_history = HistoryStack::new();
        let mat1 = PaletteIndex::new(1).unwrap();

        // Main Group: showroom, Child Group A: room_shell, Child Group B: sports_coupe
        let gp_main = GroupPath::studio_group("showroom").unwrap();
        let gp_room = gp_main.join("room_shell").unwrap();
        let gp_car = gp_main.join("sports_coupe").unwrap();
        main_history
            .execute(
                &mut main,
                Command::CreateStudioGroup {
                    group_path: gp_main.clone(),
                    name: "Showroom".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        main_history
            .execute(
                &mut main,
                Command::CreateStudioGroup {
                    group_path: gp_room.clone(),
                    name: "RoomShell".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        main_history
            .execute(
                &mut main,
                Command::CreateInStudioChildGroup {
                    child_group_path: gp_room.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Room".into(),
                        kind: PrimitiveKind::Cube,
                        size: 4.0,
                        material: mat1,
                    }),
                },
            )
            .unwrap();
        let room_id = main.selected_node.unwrap();
        main.render_refs.get_mut(&gp_room).unwrap().dirty = false;

        main_history
            .execute(
                &mut main,
                Command::CreateStudioGroup {
                    group_path: gp_car.clone(),
                    name: "SportsCoupe".into(),
                    type_file: GroupTypeFile::MidPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        main_history
            .execute(
                &mut main,
                Command::CreateInStudioChildGroup {
                    child_group_path: gp_car.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "CoupeBody".into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.0,
                        material: mat1,
                    }),
                },
            )
            .unwrap();
        let car_id = main.selected_node.unwrap();
        main.render_refs.get_mut(&gp_car).unwrap().dirty = false;

        // Record untouched room Arc pointer before Virtual Studio roundtrip.
        let room_arc_before = Arc::clone(&main.lowpoly_meshes[&room_id]);
        let room_ver_before = room_arc_before.version();

        // Extract ONLY Group B into Virtual Studio (Stage 1: Modeling).
        let mut extraction = extract_virtual_studio_group(&main, Some(&gp_car), None).unwrap();
        assert_eq!(extraction.isolated_scene.nodes.len(), 2);
        assert!(extraction.isolated_scene.nodes.contains_key(&car_id));
        assert!(!extraction.isolated_scene.nodes.contains_key(&room_id));
        assert!(
            extraction
                .isolated_scene
                .studio_render_config
                .structural_clay_only
        );
        assert_eq!(
            extraction.origin.group_type_file,
            Some(GroupTypeFile::MidPoly)
        );

        let mut vs_history = HistoryStack::new();
        // Stage 1 (Modeling): add a wheel mesh inside Virtual Studio.
        vs_history
            .execute(
                &mut extraction.isolated_scene,
                Command::CreatePrimitiveMesh {
                    name: "Wheel".into(),
                    kind: PrimitiveKind::Cylinder,
                    size: 0.4,
                    material: mat1,
                },
            )
            .unwrap();

        // Stage 2 (Color Studio): structural clay turns off, edit palette color.
        apply_virtual_studio_stage(
            &mut extraction.isolated_scene,
            VirtualStudioStage::ColorStudio,
        );
        assert!(
            !extraction
                .isolated_scene
                .studio_render_config
                .structural_clay_only
        );
        let paint_idx = PaletteIndex::new(9).unwrap();
        vs_history
            .execute(
                &mut extraction.isolated_scene,
                Command::SetPaletteEntry {
                    index: paint_idx,
                    entry: PaletteEntry::matte("RacingRed", Rgba8::rgb(220, 24, 24)),
                },
            )
            .unwrap();

        // Stage 3 (Texturing Studio): enables lowpoly paint mode.
        apply_virtual_studio_stage(
            &mut extraction.isolated_scene,
            VirtualStudioStage::TexturingStudio,
        );
        assert!(extraction.isolated_scene.lowpoly_paint_mode);

        // Commit back to Main Studio atomically via `Command::ReplaceSceneState`.
        let merged =
            merge_virtual_studio_into_main(&main, &extraction.origin, &extraction.isolated_scene)
                .unwrap();
        main_history
            .execute(&mut main, Command::ReplaceSceneState(Arc::new(merged)))
            .unwrap();

        assert!(crate::scene::validate_studio_hierarchy(&main).is_ok());
        assert_eq!(main.lowpoly_meshes.len(), 3); // Room + CoupeBody + Wheel
        assert_eq!(main.nodes.len(), 6); // MainGroup + 2 ChildGroups + 3 meshes
        assert!(main.render_refs[&gp_car].dirty);
        assert!(!main.render_refs[&gp_room].dirty);
        assert_eq!(main.render_refs[&gp_car].member_node_ids.len(), 3);
        assert_eq!(main.palette.get(paint_idx).unwrap().name, "RacingRed");
        // Untouched room mesh preserves exact Arc pointer and MeshVersion (zero rebuild in Main Studio!).
        assert!(Arc::ptr_eq(
            &main.lowpoly_meshes[&room_id],
            &room_arc_before
        ));
        assert_eq!(main.lowpoly_meshes[&room_id].version(), room_ver_before);

        // Undo in Main Studio restores pre-commit state cleanly.
        main_history.undo(&mut main).unwrap();
        assert_eq!(main.nodes.len(), 5);
        assert!(!main.render_refs[&gp_car].dirty);
    }

    #[test]
    fn mf5c_virtual_studio_enforces_type_file_and_view_renderer_lock() {
        let mut main = SceneState::new();
        let mut history = HistoryStack::new();
        let gp_main = GroupPath::studio_group("mesh_group").unwrap();
        let gp = gp_main.join("items").unwrap();
        history
            .execute(
                &mut main,
                Command::CreateStudioGroup {
                    group_path: gp_main,
                    name: "mesh_group".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut main,
                Command::CreateStudioGroup {
                    group_path: gp.clone(),
                    name: "items".into(),
                    type_file: GroupTypeFile::LowPoly,
                    transform: Transform::default(),
                },
            )
            .unwrap();
        history
            .execute(
                &mut main,
                Command::CreateInStudioChildGroup {
                    child_group_path: gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "MeshA".into(),
                        kind: PrimitiveKind::Cube,
                        size: 1.0,
                        material: PaletteIndex::new(1).unwrap(),
                    }),
                },
            )
            .unwrap();

        let mut ext = extract_virtual_studio_group(&main, Some(&gp), None).unwrap();
        // Inject an incompatible PixelCanvas into a LowPoly group -> commit must reject!
        let mut vs_hist = HistoryStack::new();
        vs_hist
            .execute(
                &mut ext.isolated_scene,
                Command::CreatePixelCanvas {
                    name: "IllegalSprite".into(),
                    width: 8,
                    height: 8,
                },
            )
            .unwrap();
        let err =
            merge_virtual_studio_into_main(&main, &ext.origin, &ext.isolated_scene).unwrap_err();
        assert!(matches!(err, CoreError::GroupTypeMismatch { .. }));

        // View Renderer read-only lock blocks both extraction and commit.
        main.set_view_renderer_state(ViewRendererState {
            active: true,
            ..Default::default()
        });
        assert_eq!(
            extract_virtual_studio_group(&main, Some(&gp), None).unwrap_err(),
            CoreError::ViewRendererReadOnly
        );
        assert_eq!(
            merge_virtual_studio_into_main(&main, &ext.origin, &ext.isolated_scene).unwrap_err(),
            CoreError::ViewRendererReadOnly
        );
    }
}
