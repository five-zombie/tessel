#![allow(unused_imports, unused_variables)]
use super::{validate_parent_depth, validate_transform_finite};
use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::command::bus::insert_validated_scene_node;
use crate::command::bus::{Command, UndoDelta};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, MeshMaterial, MeshPaintLayer, MeshTexture, PolyMesh, PrimitiveKind,
    UvProjection, DEFAULT_MESH_TEX_SIZE,
};
use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
use crate::pixel::{FrameIndex, LayerId, PixelCanvas, PixelEdit, PixelFrame, PixelLayer};
use crate::scene::SceneState;
use crate::scene::{AppMode, NodeId, NodeKind, SceneNode, Transform};
use crate::voxel::{ops as voxel_ops, VoxelCoord, VoxelEdit, VoxelVolume};
use glam::Quat;
use std::sync::Arc;

fn apply_linked_module_overrides(
    scene: &mut SceneState,
    root_id: Option<NodeId>,
    member_ids: &std::collections::BTreeSet<NodeId>,
    overrides: &crate::scene::LinkedModuleOverride,
) -> Result<(), CoreError> {
    if let Some(rid) = root_id {
        if let Some(tr) = overrides.transform {
            validate_transform_finite(&tr)?;
            let mut sanitized = tr;
            sanitized.rotation = crate::character::safe_quat_normalize(sanitized.rotation);
            if let Some(root_node) = scene.nodes.get_mut(&rid) {
                root_node.transform = sanitized;
            }
        }
        if let Some(vis) = overrides.visible {
            if let Some(root_node) = scene.nodes.get_mut(&rid) {
                root_node.visible = vis;
            }
        }
        if let Some(var) = &overrides.variant {
            scene
                .node_extras
                .entry(rid)
                .or_default()
                .insert("linked_variant".to_string(), var.trim().to_string());
        }
    }
    if let Some(mat_ov) = overrides.material_override {
        let validated = mat_ov.validated()?;
        for &mid in member_ids {
            if Some(mid) == root_id {
                continue;
            }
            if scene
                .nodes
                .get(&mid)
                .is_some_and(|n| n.kind != NodeKind::Group)
            {
                if validated.is_identity() {
                    scene.node_material_overrides.remove(&mid);
                } else {
                    scene.node_material_overrides.insert(mid, validated);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn try_apply(
    cmd: &Command,
    scene: &mut SceneState,
) -> Result<Option<UndoDelta>, CoreError> {
    let delta = match cmd {
        Command::SetViewRenderer { active, helper } => {
            let previous = scene.view_renderer;
            scene.view_renderer.active = *active;
            if let Some(h) = helper {
                scene.view_renderer.active_helper = *h;
            }
            UndoDelta::RestoreViewRenderer(previous)
        }
        Command::SetStudioRenderConfig(config) => {
            let validated = config.validated()?;
            let previous = scene.studio_render_config;
            scene.studio_render_config = validated;
            UndoDelta::RestoreStudioRenderConfig(previous)
        }
        Command::UpsertRenderRef(entry) => {
            entry.validated()?;
            if entry.group_path.is_studio_group() {
                if !entry.group_path.is_studio_main_group()
                    && !entry.group_path.is_studio_direct_child_group()
                {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "studio group path '{}' must be a Main Group ('group-scenes/<main>') or Child Group ('group-scenes/<main>/<child>')",
                        entry.group_path.as_str()
                    )));
                }
                if entry.group_path.is_studio_main_group() {
                    for &nid in &entry.member_node_ids {
                        let non_self = Some(nid) != entry.root_node_id;
                        let non_group = scene
                            .nodes
                            .get(&nid)
                            .is_some_and(|n| n.kind != NodeKind::Group);
                        if non_self || non_group {
                            return Err(CoreError::StudioHierarchyViolation(format!(
                                "Main Group '{}' cannot directly own object node {}; place objects inside a Child Group ('group-scenes/<main>/<child>')",
                                entry.group_path.as_str(),
                                nid.0
                            )));
                        }
                    }
                }
            }
            let op = format!("upsert_render_ref({})", entry.type_file.as_str());
            crate::scene::studio::validate_render_ref_members_for_type_file(
                scene,
                entry,
                entry.type_file,
                &op,
            )?;
            let group_path = entry.group_path.clone();
            let previous = scene.render_refs.insert(group_path.clone(), entry.clone());
            UndoDelta::RestoreRenderRef {
                group_path,
                previous,
            }
        }
        Command::RemoveRenderRef(group_path) => {
            let previous = scene
                .render_refs
                .remove(group_path)
                .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
            UndoDelta::RestoreRenderRef {
                group_path: group_path.clone(),
                previous: Some(previous),
            }
        }
        Command::SetGroupTypeFile {
            group_path,
            type_file,
        } => {
            crate::scene::validate_group_type_file_transition(scene, group_path, *type_file)?;
            let entry_mut = scene
                .render_refs
                .get_mut(group_path)
                .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
            let previous = entry_mut.type_file;
            entry_mut.type_file = *type_file;
            entry_mut.dirty = true;
            UndoDelta::RestoreGroupTypeFile {
                group_path: group_path.clone(),
                previous,
            }
        }
        Command::SetGroupLocked { group_path, locked } => {
            let entry_mut = scene
                .render_refs
                .get_mut(group_path)
                .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
            let previous = entry_mut.locked;
            entry_mut.locked = *locked;
            entry_mut.dirty = true;
            UndoDelta::RestoreGroupLocked {
                group_path: group_path.clone(),
                previous,
            }
        }
        Command::SetGroupLoadState {
            group_path,
            load_state,
        } => {
            let entry_mut = scene
                .render_refs
                .get_mut(group_path)
                .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
            let previous = entry_mut.load_state;
            entry_mut.load_state = *load_state;
            entry_mut.dirty = true;
            UndoDelta::RestoreGroupLoadState {
                group_path: group_path.clone(),
                previous,
            }
        }
        Command::SetSoloGroup(group_opt) => {
            if let Some(gp) = group_opt {
                if !scene.render_refs.contains_key(gp) {
                    return Err(CoreError::RenderRefNotFound(gp.to_string()));
                }
            }
            let previous = scene.solo_group.clone();
            scene.solo_group = group_opt.clone();
            UndoDelta::RestoreSoloGroup(previous)
        }
        Command::SetSectionPlane(plane) => {
            let validated = plane.validated()?;
            let previous = scene.section_plane;
            scene.section_plane = validated;
            UndoDelta::RestoreSectionPlane(previous)
        }
        Command::RepairStudioScene => {
            let previous = scene.clone();
            if let Err(err) = crate::scene::repair_studio_scene(scene) {
                *scene = previous;
                return Err(err);
            }
            UndoDelta::RestoreSceneState(Arc::new(previous))
        }
        Command::SetLinkedModule {
            group_path,
            linked_module,
        } => {
            if !group_path.is_studio_direct_child_group() {
                return Err(CoreError::StudioHierarchyViolation(format!(
                    "linked modules must target a studio Child Group ('group-scenes/<main>/<child>'), got '{}'",
                    group_path.as_str()
                )));
            }
            if !scene.render_refs.contains_key(group_path) {
                return Err(CoreError::RenderRefNotFound(group_path.to_string()));
            }
            if let Some(lm) = linked_module {
                lm.validated()?;
            }
            let previous = scene.clone();
            let (root_id, member_ids) = {
                let entry = scene
                    .render_refs
                    .get_mut(group_path)
                    .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
                entry.linked_module = linked_module.clone();
                entry.dirty = true;
                (entry.root_node_id, entry.member_node_ids.clone())
            };
            if let Some(lm) = linked_module {
                apply_linked_module_overrides(scene, root_id, &member_ids, &lm.overrides)?;
            }
            scene.invalidate_world_matrix_cache();
            let _ = scene.recompute_render_ref_bounds(group_path);
            if let Some(main_gp) = group_path.parent() {
                let _ = scene.recompute_render_ref_bounds(&main_gp);
            }
            UndoDelta::RestoreSceneState(Arc::new(previous))
        }
        Command::ReloadLinkedModuleGroup {
            group_path,
            type_file,
            nodes,
            palette_entries,
            rig,
            replace_existing_rig,
            linked_module,
        } => {
            if !group_path.is_studio_direct_child_group() {
                return Err(CoreError::StudioHierarchyViolation(format!(
                    "ReloadLinkedModuleGroup requires a Child Group 'group-scenes/<main>/<child>', got '{}'",
                    group_path.as_str()
                )));
            }
            if nodes.is_empty() || nodes.len() > 2048 {
                return Err(CoreError::OutOfBounds);
            }
            linked_module.validated()?;
            let mut root_iter = nodes.iter().filter(|n| n.parent_local_id.is_none());
            let single_group_root = matches!(
                (root_iter.next(), root_iter.next()),
                (Some(first), None) if first.kind == NodeKind::Group
            );
            if !single_group_root {
                return Err(CoreError::InvalidGroupPath(
                    "linked module reload must wrap imported objects under a single Child Group anchor node"
                        .into(),
                ));
            }
            let main_gp = group_path
                .parent()
                .filter(|p| p.is_studio_main_group())
                .ok_or_else(|| CoreError::InvalidGroupPath(group_path.to_string()))?;
            let main_root_id = scene
                .render_refs
                .get(&main_gp)
                .and_then(|e| e.root_node_id)
                .ok_or_else(|| CoreError::RenderRefNotFound(main_gp.to_string()))?;
            let existing_entry = scene
                .render_refs
                .get(group_path)
                .cloned()
                .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;

            // Pre-validate all incoming nodes before mutating `SceneState`.
            let mut local_ids = std::collections::BTreeSet::new();
            for entry in nodes {
                let _ = crate::scene::validate_node_name(&entry.name)?;
                if !local_ids.insert(entry.local_id) {
                    return Err(CoreError::OutOfBounds);
                }
                if !type_file.allows_node_kind(entry.kind) {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: group_path.to_string(),
                        expected: type_file.to_string(),
                        kind: entry.kind,
                    });
                }
                validate_transform_finite(&entry.transform)?;
                if let Some(ov) = entry.material_override {
                    let _ = ov.validated()?;
                }
            }
            if let Some(incoming_rig) = rig {
                if !type_file.allows_node_kind(NodeKind::RigRoot) {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: group_path.to_string(),
                        expected: type_file.to_string(),
                        kind: NodeKind::RigRoot,
                    });
                }
                let mut probe = (**incoming_rig).clone();
                probe.validate_and_sanitize()?;
            }

            let previous = scene.clone();

            // Capture existing ChildGroup root transform/visibility so local placement survives reload!
            let prev_root_transform = existing_entry
                .root_node_id
                .and_then(|rid| scene.nodes.get(&rid))
                .map(|n| n.transform)
                .unwrap_or_default();
            let prev_root_visible = existing_entry
                .root_node_id
                .and_then(|rid| scene.nodes.get(&rid))
                .is_none_or(|n| n.visible);
            let prev_root_name = existing_entry
                .root_node_id
                .and_then(|rid| scene.nodes.get(&rid))
                .map(|n| n.name.clone());

            // Remove old member nodes owned by this ChildGroup.
            let mut old_ids = existing_entry.member_node_ids.clone();
            if let Some(rid) = existing_entry.root_node_id {
                old_ids.insert(rid);
            }
            for old_id in &old_ids {
                scene.nodes.remove(old_id);
                scene.locked_nodes.remove(old_id);
                scene.pixel_canvases.remove(old_id);
                scene.voxel_volumes.remove(old_id);
                scene.voxel_flipbooks.remove(old_id);
                scene.lowpoly_meshes.remove(old_id);
                scene.node_extras.remove(old_id);
                scene.collision_hulls.remove(old_id);
                scene.mesh_instances.remove(old_id);
                scene.mesh_instance_tints.remove(old_id);
                scene.node_material_overrides.remove(old_id);
                scene.scene_lights.remove(old_id);
                scene.decals.remove(old_id);
            }

            // Merge new palette entries non-destructively.
            for (idx, p_entry) in palette_entries {
                if scene.palette.get(*idx).is_none() {
                    scene.palette.set(*idx, p_entry.clone());
                }
            }

            // Insert freshly reloaded module subtree under existing MainGroup root.
            let mut id_map = std::collections::BTreeMap::new();
            let mut new_member_ids = std::collections::BTreeSet::new();
            for entry in nodes {
                let new_id = scene.allocate_node_id();
                id_map.insert(entry.local_id, new_id);
                new_member_ids.insert(new_id);
            }

            let mut new_root_id = None;
            for entry in nodes {
                let Some(&new_id) = id_map.get(&entry.local_id) else {
                    *scene = previous;
                    return Err(CoreError::OutOfBounds);
                };
                let (mapped_parent, is_root) = match entry.parent_local_id {
                    Some(pid) => {
                        let Some(&mapped) = id_map.get(&pid) else {
                            *scene = previous;
                            return Err(CoreError::OutOfBounds);
                        };
                        (Some(mapped), false)
                    }
                    None => {
                        new_root_id = Some(new_id);
                        (Some(main_root_id), true)
                    }
                };
                let mut tr = if is_root {
                    linked_module
                        .overrides
                        .transform
                        .unwrap_or(prev_root_transform)
                } else {
                    entry.transform
                };
                tr.rotation = crate::character::safe_quat_normalize(tr.rotation);
                let visible = if is_root {
                    linked_module.overrides.visible.unwrap_or(prev_root_visible)
                } else {
                    entry.visible
                };
                let desired_name = if is_root {
                    prev_root_name.as_deref().unwrap_or(&entry.name)
                } else {
                    &entry.name
                };
                let unique_name = match crate::scene::allocate_unique_sibling_name(
                    scene,
                    mapped_parent,
                    desired_name,
                    None,
                ) {
                    Ok(n) => n,
                    Err(e) => {
                        *scene = previous;
                        return Err(e);
                    }
                };
                scene.nodes.insert(
                    new_id,
                    SceneNode {
                        id: new_id,
                        name: unique_name,
                        kind: entry.kind,
                        visible,
                        parent: mapped_parent,
                        transform: tr,
                    },
                );
                if let Some(mesh) = &entry.lowpoly_mesh {
                    scene.lowpoly_meshes.insert(new_id, Arc::new(mesh.clone()));
                }
                if let Some(vol) = &entry.voxel_volume {
                    scene.voxel_volumes.insert(new_id, vol.clone());
                }
                if let Some(canvas) = &entry.pixel_canvas {
                    scene.pixel_canvases.insert(new_id, canvas.clone());
                }
                if let Some(ov) = entry.material_override {
                    if let Ok(v) = ov.validated() {
                        if !v.is_identity() {
                            scene.node_material_overrides.insert(new_id, v);
                        }
                    }
                }
                if let Some(ext) = &entry.extras {
                    scene.node_extras.insert(new_id, ext.clone());
                }
                if let Some(hull) = &entry.collision_hull {
                    scene.collision_hulls.insert(new_id, hull.clone());
                }
                if let Some(inst) = &entry.mesh_instances {
                    scene.mesh_instances.insert(new_id, inst.clone());
                }
                if entry.kind == NodeKind::Light {
                    if let Ok(light) = entry.scene_light.unwrap_or_default().validated() {
                        scene.scene_lights.insert(new_id, light);
                    }
                }
                if entry.kind == NodeKind::Decal {
                    if let Ok(decal) = entry.decal.clone().unwrap_or_default().validated() {
                        scene.decals.insert(new_id, decal);
                    }
                }
            }

            if let Some(incoming_rig) = rig {
                if scene.character_rig.is_none() || *replace_existing_rig {
                    let mut remapped_rig = (**incoming_rig).clone();
                    remapped_rig.remap_node_ids(&id_map);
                    if let Err(e) = remapped_rig.validate_and_sanitize() {
                        *scene = previous;
                        return Err(e);
                    }
                    scene.character_rig = Some(remapped_rig);
                }
            }

            // Re-apply non-destructive overrides cleanly on top of fresh geometry.
            if let Err(e) = apply_linked_module_overrides(
                scene,
                new_root_id,
                &new_member_ids,
                &linked_module.overrides,
            ) {
                *scene = previous;
                return Err(e);
            }

            // Update `RenderRefEntry` preserving all existing group policies (zone, collision, etc.).
            let mut updated_ref = existing_entry;
            updated_ref.type_file = *type_file;
            updated_ref.root_node_id = new_root_id;
            updated_ref.member_node_ids = new_member_ids;
            updated_ref.linked_module = Some(linked_module.clone());
            updated_ref.dirty = true;
            scene.render_refs.insert(group_path.clone(), updated_ref);

            if scene
                .selected_node
                .is_some_and(|sel| old_ids.contains(&sel))
            {
                scene.selected_node = new_root_id;
            }
            scene.invalidate_world_matrix_cache();
            let _ = scene.recompute_render_ref_bounds(group_path);
            let _ = scene.recompute_render_ref_bounds(&main_gp);

            UndoDelta::RestoreSceneState(Arc::new(previous))
        }
        Command::SetGroupPaletteEntry {
            group_path,
            index,
            entry,
        } => {
            let main_gp = group_path.studio_main_group().ok_or_else(|| {
                CoreError::InvalidGroupPath(format!(
                    "group palette requires a studio MainGroup path ('group-scenes/<main>'), got '{}'",
                    group_path.as_str()
                ))
            })?;
            if !scene.render_refs.contains_key(&main_gp) {
                return Err(CoreError::RenderRefNotFound(main_gp.to_string()));
            }
            let previous = scene.group_palettes.get(&main_gp).cloned();
            let pal = scene
                .group_palettes
                .entry(main_gp.clone())
                .or_insert_with(|| scene.palette.clone());
            match entry {
                Some(e) => {
                    pal.set(*index, e.clone());
                }
                None => {
                    pal.remove(*index);
                }
            }
            if let Some(rref) = scene.render_refs.get_mut(&main_gp) {
                rref.dirty = true;
            }
            UndoDelta::RestoreGroupPalette {
                group_path: main_gp,
                previous,
            }
        }
        Command::SetGroupPalette {
            group_path,
            palette,
        } => {
            let main_gp = group_path.studio_main_group().ok_or_else(|| {
                CoreError::InvalidGroupPath(format!(
                    "group palette requires a studio MainGroup path ('group-scenes/<main>'), got '{}'",
                    group_path.as_str()
                ))
            })?;
            if !scene.render_refs.contains_key(&main_gp) && palette.is_some() {
                // Permit pre-seeding a MainGroup palette inside a Transaction right before ImportModuleGroup.
            }
            let previous = match palette {
                Some(p) => scene.group_palettes.insert(main_gp.clone(), p.clone()),
                None => scene.group_palettes.remove(&main_gp),
            };
            if let Some(rref) = scene.render_refs.get_mut(&main_gp) {
                rref.dirty = true;
            }
            UndoDelta::RestoreGroupPalette {
                group_path: main_gp,
                previous,
            }
        }
        Command::UpsertStudioScenario(scenario) => {
            let validated = (**scenario).clone().validated()?;
            if !scene
                .studio_scenarios
                .scenarios
                .contains_key(&validated.name)
                && scene.studio_scenarios.scenarios.len() >= crate::scene::MAX_STUDIO_SCENARIOS
            {
                return Err(CoreError::OutOfBounds);
            }
            let previous = scene.studio_scenarios.clone();
            scene
                .studio_scenarios
                .scenarios
                .insert(validated.name.clone(), validated);
            UndoDelta::RestoreStudioScenarios(Box::new(previous))
        }
        Command::RemoveStudioScenario { name } => {
            let key = name.trim();
            if !scene.studio_scenarios.scenarios.contains_key(key) {
                return Err(CoreError::RenderRefNotFound(format!("scenario '{key}'")));
            }
            let previous = scene.studio_scenarios.clone();
            scene.studio_scenarios.scenarios.remove(key);
            if scene.studio_scenarios.active_scenario.as_deref() == Some(key) {
                scene.studio_scenarios.active_scenario = None;
            }
            UndoDelta::RestoreStudioScenarios(Box::new(previous))
        }
        Command::SetActiveStudioScenario(target) => {
            let normalized = target
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(ref name) = normalized {
                if !scene.studio_scenarios.scenarios.contains_key(name) {
                    return Err(CoreError::RenderRefNotFound(format!("scenario '{name}'")));
                }
            }
            let previous = scene.studio_scenarios.clone();
            scene.studio_scenarios.active_scenario = normalized;
            UndoDelta::RestoreStudioScenarios(Box::new(previous))
        }
        Command::UpsertScopedRig {
            rig_id,
            group_path,
            rig,
        } => {
            let valid_id = crate::scene::validate_rig_id(rig_id)?;
            if !scene.scoped_rigs.contains_key(&valid_id)
                && scene.scoped_rigs.len() >= crate::scene::MAX_SCOPED_RIGS
            {
                return Err(CoreError::OutOfBounds);
            }
            let entry = scene
                .render_refs
                .get(group_path)
                .ok_or_else(|| CoreError::RenderRefNotFound(group_path.to_string()))?;
            if !entry.type_file.allows_node_kind(NodeKind::RigRoot) {
                return Err(CoreError::GroupTypeMismatch {
                    group_path: group_path.to_string(),
                    expected: entry.type_file.to_string(),
                    kind: NodeKind::RigRoot,
                });
            }
            if let Some((existing_id, _)) = scene
                .scoped_rigs
                .iter()
                .find(|(id, sr)| *id != &valid_id && &sr.group_path == group_path)
            {
                return Err(CoreError::InvalidGroupPath(format!(
                    "group '{}' already owns scoped rig '{}'",
                    group_path.as_str(),
                    existing_id
                )));
            }
            let scoped = crate::scene::ScopedRig::new(
                valid_id.clone(),
                group_path.clone(),
                (**rig).clone(),
            )?;
            let previous = scene
                .scoped_rigs
                .insert(valid_id.clone(), scoped)
                .map(Box::new);
            if let Some(rref) = scene.render_refs.get_mut(group_path) {
                rref.dirty = true;
            }
            UndoDelta::RestoreScopedRig {
                rig_id: valid_id,
                previous,
            }
        }
        Command::RemoveScopedRig { rig_id } => {
            let key = rig_id.trim();
            let removed = scene
                .scoped_rigs
                .remove(key)
                .ok_or_else(|| CoreError::RenderRefNotFound(format!("scoped rig '{key}'")))?;
            if let Some(rref) = scene.render_refs.get_mut(&removed.group_path) {
                rref.dirty = true;
            }
            UndoDelta::RestoreScopedRig {
                rig_id: key.to_string(),
                previous: Some(Box::new(removed)),
            }
        }
        Command::SetScopedRigPlayback {
            rig_id,
            clip_index,
            time_secs,
            playing,
        } => {
            let key = rig_id.trim();
            if let Some(t) = time_secs {
                if !t.is_finite() || *t < 0.0 {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = scene
                .scoped_rigs
                .get(key)
                .cloned()
                .ok_or_else(|| CoreError::RenderRefNotFound(format!("scoped rig '{key}'")))?;
            let sr = scene
                .scoped_rigs
                .get_mut(key)
                .ok_or_else(|| CoreError::RenderRefNotFound(format!("scoped rig '{key}'")))?;
            if let Some(ci) = clip_index {
                if *ci >= sr.rig.animations.len() {
                    return Err(CoreError::OutOfBounds);
                }
                sr.rig.active_animation = *ci;
            }
            if let Some(t) = time_secs {
                sr.rig.playback_time = *t;
            }
            if let Some(p) = playing {
                sr.rig.playing = *p;
            }
            sr.rig.apply_active_animation();
            let gp = sr.group_path.clone();
            if let Some(rref) = scene.render_refs.get_mut(&gp) {
                rref.dirty = true;
            }
            UndoDelta::RestoreScopedRig {
                rig_id: key.to_string(),
                previous: Some(Box::new(previous)),
            }
        }
        Command::SetScopedRigBoneRotation {
            rig_id,
            bone_id,
            rotation,
        } => {
            let key = rig_id.trim();
            if !rotation.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let previous = scene
                .scoped_rigs
                .get(key)
                .cloned()
                .ok_or_else(|| CoreError::RenderRefNotFound(format!("scoped rig '{key}'")))?;
            let sr = scene
                .scoped_rigs
                .get_mut(key)
                .ok_or_else(|| CoreError::RenderRefNotFound(format!("scoped rig '{key}'")))?;
            let Some(bone) = sr.rig.bones.iter_mut().find(|b| b.id == *bone_id) else {
                return Err(CoreError::OutOfBounds);
            };
            bone.pose_local.rotation = crate::character::safe_quat_normalize(*rotation);
            let gp = sr.group_path.clone();
            if let Some(rref) = scene.render_refs.get_mut(&gp) {
                rref.dirty = true;
            }
            UndoDelta::RestoreScopedRig {
                rig_id: key.to_string(),
                previous: Some(Box::new(previous)),
            }
        }
        Command::UpsertMasterSequencerTrack(track) => {
            let valid = track.clone().validated()?;
            let previous = scene.master_sequencer.clone();
            scene.master_sequencer.upsert_track(valid)?;
            UndoDelta::RestoreMasterSequencer {
                previous: Box::new(previous),
                previous_scoped_rigs: None,
                previous_global_rig: None,
                previous_scene_anim: None,
            }
        }
        Command::RemoveMasterSequencerTrack { track_id } => {
            let previous = scene.master_sequencer.clone();
            if !scene.master_sequencer.remove_track(track_id) {
                return Err(CoreError::RenderRefNotFound(format!(
                    "sequencer track '{}'",
                    track_id.trim()
                )));
            }
            UndoDelta::RestoreMasterSequencer {
                previous: Box::new(previous),
                previous_scoped_rigs: None,
                previous_global_rig: None,
                previous_scene_anim: None,
            }
        }
        Command::SetMasterSequencerPlayback {
            time_secs,
            playing,
            duration_secs,
            looping,
        } => {
            if let Some(t) = time_secs {
                if !t.is_finite() || *t < 0.0 {
                    return Err(CoreError::OutOfBounds);
                }
            }
            if let Some(d) = duration_secs {
                if !d.is_finite() || !(0.05..=600.0).contains(d) {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = scene.master_sequencer.clone();
            let prev_scoped = scene.scoped_rigs.clone();
            let prev_global = scene.character_rig.clone().map(Box::new);
            let prev_scene_anim = scene.scene_animation.clone();
            if let Some(d) = duration_secs {
                scene.master_sequencer.duration_secs = *d;
            }
            if let Some(l) = looping {
                scene.master_sequencer.looping = *l;
            }
            if let Some(p) = playing {
                scene.master_sequencer.playing = *p;
            }
            let eval_t = time_secs.unwrap_or(scene.master_sequencer.playback_time);
            let _ = scene.evaluate_master_sequencer(eval_t);
            UndoDelta::RestoreMasterSequencer {
                previous: Box::new(previous),
                previous_scoped_rigs: Some(prev_scoped),
                previous_global_rig: Some(prev_global),
                previous_scene_anim: Some(Box::new(prev_scene_anim)),
            }
        }
        Command::ImportModuleGroup {
            group_path,
            type_file,
            nodes,
            palette_entries,
            root_parent,
            root_transform,
            rig,
            replace_existing_rig,
            render_ref_template,
            create_main_group,
        } => {
            if nodes.is_empty() || nodes.len() > 2048 {
                return Err(CoreError::OutOfBounds);
            }
            let main_group_plan: Option<(crate::scene::GroupPath, Option<String>)> = if group_path
                .is_single_asset_root()
            {
                if create_main_group.is_some() {
                    return Err(CoreError::InvalidGroupPath(
                        "standalone group-scene import cannot create a studio Main Group".into(),
                    ));
                }
                None
            } else if group_path.is_studio_group() {
                if !group_path.is_studio_direct_child_group() {
                    return Err(CoreError::InvalidGroupPath(format!(
                            "studio module import must target a Child Group 'group-scenes/<main>/<child>', got '{}'",
                            group_path.as_str()
                        )));
                }
                let main_gp = group_path
                    .parent()
                    .filter(|p| p.is_studio_main_group())
                    .ok_or_else(|| CoreError::InvalidGroupPath(group_path.to_string()))?;

                // Studio imports must wrap all imported objects under a single Child Group anchor.
                let mut root_iter = nodes.iter().filter(|n| n.parent_local_id.is_none());
                let single_group_root = matches!(
                    (root_iter.next(), root_iter.next()),
                    (Some(first), None) if first.kind == NodeKind::Group
                );
                if !single_group_root {
                    return Err(CoreError::InvalidGroupPath(
                            "studio module import must wrap all imported objects under a single Child Group anchor node"
                                .into(),
                        ));
                }

                if let Some(raw_main_name) = create_main_group {
                    let validated_main_name = crate::scene::validate_node_name(raw_main_name)?;
                    if root_parent.is_some() {
                        return Err(CoreError::InvalidGroupPath(
                            "studio import creating a Main Group cannot specify root_parent".into(),
                        ));
                    }
                    if scene
                        .render_refs
                        .get(&main_gp)
                        .is_some_and(|e| e.root_node_id.is_some())
                    {
                        return Err(CoreError::InvalidGroupPath(format!(
                            "studio Main Group '{}' already exists",
                            main_gp.as_str()
                        )));
                    }
                    Some((main_gp, Some(validated_main_name)))
                } else {
                    let existing_main = scene
                        .render_refs
                        .get(&main_gp)
                        .ok_or_else(|| CoreError::RenderRefNotFound(main_gp.to_string()))?;
                    if let Some(existing_rid) = existing_main.root_node_id {
                        if *root_parent != Some(existing_rid) {
                            return Err(CoreError::InvalidGroupPath(format!(
                                "studio Child Group '{}' must attach to Main Group '{}' root node",
                                group_path.as_str(),
                                main_gp.as_str()
                            )));
                        }
                        let valid_anchor = scene
                            .nodes
                            .get(&existing_rid)
                            .is_some_and(|n| n.kind == NodeKind::Group && n.parent.is_none());
                        if !valid_anchor {
                            return Err(CoreError::InvalidGroupPath(format!(
                                "studio Main Group '{}' root node must be a top-level Group node",
                                main_gp.as_str()
                            )));
                        }
                    } else if root_parent.is_some() {
                        return Err(CoreError::InvalidGroupPath(format!(
                            "studio Main Group '{}' has no root node to attach to",
                            main_gp.as_str()
                        )));
                    }
                    Some((main_gp, None))
                }
            } else {
                return Err(CoreError::InvalidGroupPath(group_path.to_string()));
            };
            if let Some(existing) = scene.render_refs.get(group_path) {
                if existing.type_file != *type_file {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: group_path.to_string(),
                        expected: existing.type_file.to_string(),
                        kind: nodes[0].kind,
                    });
                }
            }
            if let Some(rt) = root_transform {
                validate_transform_finite(rt)?;
            }
            let parent_depth = if create_main_group.is_some() {
                1
            } else if let Some(rp) = *root_parent {
                if !scene.nodes.contains_key(&rp) {
                    return Err(CoreError::NodeNotFound(rp));
                }
                validate_parent_depth(scene, rp, None)? + 1
            } else {
                0
            };
            if let Some(incoming_rig) = rig {
                if !type_file.allows_node_kind(NodeKind::RigRoot) {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: group_path.to_string(),
                        expected: type_file.to_string(),
                        kind: NodeKind::RigRoot,
                    });
                }
                let mut probe_rig = (**incoming_rig).clone();
                probe_rig.validate_and_sanitize()?;
            }
            if let Some(tpl) = render_ref_template {
                tpl.validated()?;
            }

            // Pre-validate every incoming node before mutating SceneState.
            let mut local_ids = std::collections::BTreeSet::new();
            let mut parent_map = std::collections::BTreeMap::new();
            let mut incoming_lights = 0usize;
            for entry in nodes {
                let _ = crate::scene::validate_node_name(&entry.name)?;
                if !local_ids.insert(entry.local_id) {
                    return Err(CoreError::OutOfBounds);
                }
                if !type_file.allows_node_kind(entry.kind) {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: group_path.to_string(),
                        expected: type_file.to_string(),
                        kind: entry.kind,
                    });
                }
                validate_transform_finite(&entry.transform)?;
                if let Some(ov) = entry.material_override {
                    let _ = ov.validated()?;
                }
                if let Some(light) = entry.scene_light {
                    if entry.kind != NodeKind::Light {
                        return Err(CoreError::OutOfBounds);
                    }
                    let _ = light.validated()?;
                }
                if let Some(decal) = &entry.decal {
                    if entry.kind != NodeKind::Decal {
                        return Err(CoreError::OutOfBounds);
                    }
                    let _ = decal.clone().validated()?;
                }
                if entry.kind == NodeKind::Light {
                    incoming_lights = incoming_lights.saturating_add(1);
                }
                parent_map.insert(entry.local_id, entry.parent_local_id);
            }
            if scene.scene_lights.len().saturating_add(incoming_lights)
                > crate::scene::MAX_SCENE_LIGHT_NODES
            {
                return Err(CoreError::OutOfBounds);
            }
            for &lid in &local_ids {
                let mut curr = parent_map.get(&lid).copied().flatten();
                let mut hops = 0usize;
                while let Some(pid) = curr {
                    if !local_ids.contains(&pid)
                        || pid == lid
                        || parent_depth + hops + 1 >= crate::scene::MAX_NODE_HIERARCHY_DEPTH
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    curr = parent_map.get(&pid).copied().flatten();
                    hops += 1;
                }
            }

            let mut previous_palette = Vec::new();
            for (idx, entry) in palette_entries {
                if scene.palette.get(*idx).is_none() {
                    let prev = scene.palette.set(*idx, entry.clone());
                    previous_palette.push((*idx, prev));
                }
            }

            let previous_selection = scene.selected_node;
            let previous_studio_workspace = scene.studio_workspace;
            let had_no_prior_nodes = scene.nodes.is_empty();
            let previous_render_ref = scene.render_refs.get(group_path).cloned().map(Box::new);
            let main_group_path = main_group_plan.as_ref().map(|(mgp, _)| mgp.clone());
            let previous_main_render_ref = main_group_path
                .as_ref()
                .and_then(|mgp| scene.render_refs.get(mgp).cloned())
                .map(Box::new);
            let is_studio_import = group_path.is_studio_group();

            let mut inserted_ids =
                Vec::with_capacity(nodes.len() + usize::from(create_main_group.is_some()));
            let (effective_root_parent, effective_child_root_transform) =
                if let Some((ref main_gp, Some(ref main_name))) = main_group_plan {
                    let unique_main_name =
                        crate::scene::allocate_unique_sibling_name(scene, None, main_name, None)?;
                    let main_id = scene.allocate_node_id();
                    inserted_ids.push(main_id);
                    let mut main_transform = root_transform.unwrap_or_default();
                    main_transform.rotation =
                        crate::character::safe_quat_normalize(main_transform.rotation);
                    scene.nodes.insert(
                        main_id,
                        SceneNode {
                            id: main_id,
                            name: unique_main_name,
                            kind: NodeKind::Group,
                            visible: true,
                            parent: None,
                            transform: main_transform,
                        },
                    );
                    if let Some(existing_main) = scene.render_refs.get_mut(main_gp) {
                        existing_main.root_node_id = Some(main_id);
                        existing_main.member_node_ids.insert(main_id);
                        existing_main.dirty = true;
                    } else {
                        let mut main_ref =
                            crate::scene::RenderRefEntry::new(main_gp.clone(), *type_file);
                        main_ref.root_node_id = Some(main_id);
                        main_ref.member_node_ids.insert(main_id);
                        main_ref.dirty = true;
                        scene.render_refs.insert(main_gp.clone(), main_ref);
                    }
                    (Some(main_id), None)
                } else {
                    (*root_parent, *root_transform)
                };

            let mut id_map = std::collections::BTreeMap::new();
            let mut child_inserted_ids = Vec::with_capacity(nodes.len());
            for entry in nodes {
                let new_id = scene.allocate_node_id();
                id_map.insert(entry.local_id, new_id);
                inserted_ids.push(new_id);
                child_inserted_ids.push(new_id);
            }

            let mut root_id = None;
            for entry in nodes {
                let Some(&new_id) = id_map.get(&entry.local_id) else {
                    return Err(CoreError::OutOfBounds);
                };
                let (mapped_parent, is_module_root) = match entry.parent_local_id {
                    Some(pid) => (
                        Some(*id_map.get(&pid).ok_or(CoreError::OutOfBounds)?),
                        false,
                    ),
                    None => {
                        if root_id.is_none() {
                            root_id = Some(new_id);
                        }
                        (effective_root_parent, true)
                    }
                };
                let mut transform = if is_module_root {
                    effective_child_root_transform.unwrap_or(entry.transform)
                } else {
                    entry.transform
                };
                transform.rotation = crate::character::safe_quat_normalize(transform.rotation);
                let valid_name = if is_studio_import || scene.is_studio_workspace() {
                    crate::scene::allocate_unique_sibling_name(
                        scene,
                        mapped_parent,
                        &entry.name,
                        None,
                    )?
                } else {
                    crate::scene::validate_node_name(&entry.name)?
                };
                scene.nodes.insert(
                    new_id,
                    SceneNode {
                        id: new_id,
                        name: valid_name,
                        kind: entry.kind,
                        visible: entry.visible,
                        parent: mapped_parent,
                        transform,
                    },
                );
                if let Some(mesh) = &entry.lowpoly_mesh {
                    scene.lowpoly_meshes.insert(new_id, Arc::new(mesh.clone()));
                }
                if let Some(vol) = &entry.voxel_volume {
                    scene.voxel_volumes.insert(new_id, vol.clone());
                }
                if let Some(canvas) = &entry.pixel_canvas {
                    scene.pixel_canvases.insert(new_id, canvas.clone());
                }
                if let Some(ov) = entry.material_override {
                    let v = ov.validated()?;
                    if !v.is_identity() {
                        scene.node_material_overrides.insert(new_id, v);
                    }
                }
                if let Some(ext) = &entry.extras {
                    scene.node_extras.insert(new_id, ext.clone());
                }
                if let Some(hull) = &entry.collision_hull {
                    scene.collision_hulls.insert(new_id, hull.clone());
                }
                if let Some(inst) = &entry.mesh_instances {
                    scene.mesh_instances.insert(new_id, inst.clone());
                }
                if entry.kind == NodeKind::Light {
                    let light = entry.scene_light.unwrap_or_default().validated()?;
                    scene.scene_lights.insert(new_id, light);
                }
                if entry.kind == NodeKind::Decal {
                    let decal = entry.decal.clone().unwrap_or_default().validated()?;
                    scene.decals.insert(new_id, decal);
                }
            }

            let mut rig_was_modified = false;
            let mut previous_rig = None;
            if let Some(incoming_rig) = rig {
                if scene.character_rig.is_none() || *replace_existing_rig {
                    let mut remapped_rig = (**incoming_rig).clone();
                    remapped_rig.remap_node_ids(&id_map);
                    remapped_rig.validate_and_sanitize()?;
                    previous_rig = scene.character_rig.take().map(Box::new);
                    scene.character_rig = Some(remapped_rig);
                    rig_was_modified = true;
                }
            }

            if let Some(existing) = scene.render_refs.get_mut(group_path) {
                if existing.root_node_id.is_none() {
                    existing.root_node_id = root_id;
                }
                for &nid in &child_inserted_ids {
                    existing.member_node_ids.insert(nid);
                }
                existing.dirty = true;
            } else {
                let mut ref_entry = render_ref_template.as_deref().cloned().unwrap_or_else(|| {
                    crate::scene::RenderRefEntry::new(group_path.clone(), *type_file)
                });
                ref_entry.group_path = group_path.clone();
                ref_entry.type_file = *type_file;
                ref_entry.root_node_id = root_id;
                ref_entry.member_node_ids = child_inserted_ids.iter().copied().collect();
                ref_entry.dirty = true;
                scene.render_refs.insert(group_path.clone(), ref_entry);
            }
            if is_studio_import && had_no_prior_nodes {
                scene.studio_workspace = true;
            }
            let _ = scene.recompute_render_ref_bounds(group_path);
            if let Some(ref mgp) = main_group_path {
                let _ = scene.recompute_render_ref_bounds(mgp);
            }
            scene.selected_node = root_id.or_else(|| inserted_ids.first().copied());

            UndoDelta::RemoveImportedModuleGroup {
                inserted_ids,
                group_path: group_path.clone(),
                previous_render_ref,
                main_group_path,
                previous_main_render_ref,
                previous_selection,
                previous_palette,
                previous_rig,
                rig_was_modified,
                previous_studio_workspace,
            }
        }
        Command::SetStudioWorkspace(enabled) => {
            let previous = scene.studio_workspace;
            scene.studio_workspace = *enabled;
            UndoDelta::RestoreStudioWorkspace(previous)
        }
        Command::CreateStudioGroup {
            group_path,
            name,
            type_file,
            transform,
        } => {
            validate_transform_finite(transform)?;
            let valid_name = crate::scene::validate_node_name(name)?;
            if !group_path.is_studio_main_group() && !group_path.is_studio_direct_child_group() {
                return Err(CoreError::StudioHierarchyViolation(format!(
                    "CreateStudioGroup requires 'group-scenes/<main>' or 'group-scenes/<main>/<child>', got '{}'",
                    group_path.as_str()
                )));
            }
            if scene.render_refs.contains_key(group_path) {
                return Err(CoreError::StudioHierarchyViolation(format!(
                    "studio group '{}' already exists",
                    group_path.as_str()
                )));
            }
            let parent_node = if group_path.is_studio_direct_child_group() {
                let main_gp = group_path
                    .parent()
                    .filter(|p| p.is_studio_main_group())
                    .ok_or_else(|| CoreError::InvalidGroupPath(group_path.to_string()))?;
                let main_entry = scene
                    .render_refs
                    .get(&main_gp)
                    .ok_or_else(|| CoreError::RenderRefNotFound(main_gp.to_string()))?;
                let main_root_id = main_entry.root_node_id.ok_or_else(|| {
                    CoreError::StudioHierarchyViolation(format!(
                        "parent Main Group '{}' has no anchor Group node",
                        main_gp.as_str()
                    ))
                })?;
                let valid_anchor = scene
                    .nodes
                    .get(&main_root_id)
                    .is_some_and(|n| n.kind == NodeKind::Group && n.parent.is_none());
                if !valid_anchor {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "parent Main Group '{}' anchor node {} must be a root Group node",
                        main_gp.as_str(),
                        main_root_id.0
                    )));
                }
                Some(main_root_id)
            } else {
                None
            };

            let valid_name =
                crate::scene::allocate_unique_sibling_name(scene, parent_node, &valid_name, None)?;
            let mut sanitized_transform = *transform;
            sanitized_transform.rotation =
                crate::character::safe_quat_normalize(sanitized_transform.rotation);
            let id = scene.allocate_node_id();
            let previous_selection = scene.selected_node;
            let previous_studio_workspace = scene.studio_workspace;
            scene.nodes.insert(
                id,
                SceneNode {
                    id,
                    name: valid_name,
                    kind: NodeKind::Group,
                    visible: true,
                    parent: parent_node,
                    transform: sanitized_transform,
                },
            );
            let mut ref_entry = crate::scene::RenderRefEntry::new(group_path.clone(), *type_file);
            ref_entry.root_node_id = Some(id);
            ref_entry.member_node_ids.insert(id);
            ref_entry.dirty = true;
            scene.render_refs.insert(group_path.clone(), ref_entry);
            scene.studio_workspace = true;
            scene.selected_node = Some(id);
            scene.selected_face = None;
            scene.mesh_selection.clear();
            scene.mesh_edit_mode = crate::mesh::MeshEditMode::Object;

            UndoDelta::RemoveStudioGroup {
                id,
                group_path: group_path.clone(),
                previous_selection,
                previous_studio_workspace,
            }
        }
        Command::CreateInStudioChildGroup {
            child_group_path,
            parent_node,
            command,
        } => {
            if !child_group_path.is_studio_direct_child_group() {
                return Err(CoreError::StudioHierarchyViolation(format!(
                    "CreateInStudioChildGroup requires a Child Group 'group-scenes/<main>/<child>', got '{}'",
                    child_group_path.as_str()
                )));
            }
            let (child_root_id, child_type_file) = {
                let entry = scene
                    .render_refs
                    .get(child_group_path)
                    .ok_or_else(|| CoreError::RenderRefNotFound(child_group_path.to_string()))?;
                let rid = entry.root_node_id.ok_or_else(|| {
                    CoreError::StudioHierarchyViolation(format!(
                        "Child Group '{}' has no anchor Group node",
                        child_group_path.as_str()
                    ))
                })?;
                let valid_anchor = scene
                    .nodes
                    .get(&rid)
                    .is_some_and(|n| n.kind == NodeKind::Group && n.parent.is_some());
                if !valid_anchor {
                    return Err(CoreError::StudioHierarchyViolation(format!(
                        "Child Group '{}' anchor node {} must be a Group node parented under its Main Group",
                        child_group_path.as_str(),
                        rid.0
                    )));
                }
                (rid, entry.type_file)
            };

            let attach_parent = match *parent_node {
                Some(pid) => {
                    if crate::scene::resolve_studio_child_group_for_node(scene, pid).as_ref()
                        != Some(child_group_path)
                    {
                        return Err(CoreError::StudioHierarchyViolation(format!(
                            "parent_node {} does not belong to Child Group '{}'",
                            pid.0,
                            child_group_path.as_str()
                        )));
                    }
                    pid
                }
                None => child_root_id,
            };

            if let Command::InsertPrefabSubtree { nodes, .. } = command.as_ref() {
                for entry in nodes {
                    if !child_type_file.allows_node_kind(entry.kind) {
                        return Err(CoreError::GroupTypeMismatch {
                            group_path: child_group_path.to_string(),
                            expected: child_type_file.to_string(),
                            kind: entry.kind,
                        });
                    }
                    if child_type_file.is_poly() {
                        if let Some(mesh) = &entry.lowpoly_mesh {
                            let limit = child_type_file.max_triangles_per_mesh();
                            let tri_count = mesh.triangle_count();
                            if limit > 0 && tri_count > limit {
                                return Err(CoreError::PolycountGuardExceeded {
                                    operation: "insert_prefab_subtree".to_string(),
                                    estimated: tri_count as u64,
                                    limit: limit as u64,
                                    reason: format!(
                                        "prefab mesh '{}' has {} triangles, exceeding '{}' child group '{}' limit of {} triangles",
                                        entry.name,
                                        tri_count,
                                        child_type_file.as_str(),
                                        child_group_path.as_str(),
                                        limit
                                    ),
                                });
                            }
                        }
                    }
                }
            } else {
                let expected_kind = match command.as_ref() {
                    Command::CreatePrimitiveMesh { .. }
                    | Command::CreateTerrainMesh { .. }
                    | Command::CreateCurveTubeMesh { .. }
                    | Command::CreateSweepMesh { .. }
                    | Command::CreateBillboardMesh { .. }
                    | Command::ImportLowPolyMesh { .. }
                    | Command::ConvertVoxelToLowPoly { .. }
                    | Command::BakeProceduralRibbon { .. } => NodeKind::PolyMesh,
                    Command::CreatePixelCanvas { .. } => NodeKind::PixelCanvas,
                    Command::CreateVoxelVolume { .. }
                    | Command::ImportVoxelVolume { .. }
                    | Command::ConvertPixelToVoxel { .. } => NodeKind::VoxelVolume,
                    Command::AddLightNode { .. } => NodeKind::Light,
                    Command::AddDecalNode { .. } => NodeKind::Decal,
                    Command::CreateGroupNode { .. } => NodeKind::Group,
                    Command::CreateNode { kind, .. } => *kind,
                    _ => {
                        return Err(CoreError::StudioHierarchyViolation(
                            "CreateInStudioChildGroup only wraps single-node creation or prefab insertion commands".into(),
                        ));
                    }
                };
                if !child_type_file.allows_node_kind(expected_kind) {
                    return Err(CoreError::GroupTypeMismatch {
                        group_path: child_group_path.to_string(),
                        expected: child_type_file.to_string(),
                        kind: expected_kind,
                    });
                }
                if child_type_file.is_poly() {
                    if let Command::ImportLowPolyMesh { mesh, .. } = command.as_ref() {
                        let limit = child_type_file.max_triangles_per_mesh();
                        let tri_count = mesh.triangle_count();
                        if limit > 0 && tri_count > limit {
                            return Err(CoreError::PolycountGuardExceeded {
                                operation: "import_lowpoly_mesh".to_string(),
                                estimated: tri_count as u64,
                                limit: limit as u64,
                                reason: format!(
                                    "imported mesh has {} triangles, exceeding '{}' child group '{}' limit of {} triangles",
                                    tri_count,
                                    child_type_file.as_str(),
                                    child_group_path.as_str(),
                                    limit
                                ),
                            });
                        }
                    }
                }
            }

            let prev_bypass = scene.bypass_studio_create_guard;
            scene.bypass_studio_create_guard = true;
            let apply_res = command.apply(scene);
            scene.bypass_studio_create_guard = prev_bypass;
            let inner_delta = apply_res?;

            match &inner_delta {
                UndoDelta::RemoveNode { id, .. } => {
                    if let Some(created) = scene.nodes.get_mut(id) {
                        created.parent = Some(attach_parent);
                    }
                    if let Some(cur_name) = scene.nodes.get(id).map(|n| n.name.clone()) {
                        let unique = crate::scene::allocate_unique_sibling_name(
                            scene,
                            Some(attach_parent),
                            &cur_name,
                            Some(*id),
                        )?;
                        if let Some(created) = scene.nodes.get_mut(id) {
                            created.name = unique;
                        }
                    }
                    if let Some(entry) = scene.render_refs.get_mut(child_group_path) {
                        entry.member_node_ids.insert(*id);
                        entry.dirty = true;
                    }
                    let _ = scene.recompute_render_ref_bounds(child_group_path);
                }
                UndoDelta::RemovePrefabSubtree { inserted_ids, .. } => {
                    for &id in inserted_ids {
                        if let Some(created) = scene.nodes.get_mut(&id) {
                            if created.parent.is_none() {
                                created.parent = Some(attach_parent);
                            }
                        }
                        if let Some((p, cur_name)) =
                            scene.nodes.get(&id).map(|n| (n.parent, n.name.clone()))
                        {
                            let unique = crate::scene::allocate_unique_sibling_name(
                                scene,
                                p,
                                &cur_name,
                                Some(id),
                            )?;
                            if let Some(created) = scene.nodes.get_mut(&id) {
                                created.name = unique;
                            }
                        }
                        if let Some(entry) = scene.render_refs.get_mut(child_group_path) {
                            entry.member_node_ids.insert(id);
                            entry.dirty = true;
                        }
                    }
                    let _ = scene.recompute_render_ref_bounds(child_group_path);
                }
                _ => {}
            }
            inner_delta
        }
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
