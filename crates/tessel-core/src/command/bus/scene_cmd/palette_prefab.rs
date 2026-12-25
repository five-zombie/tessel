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
pub(super) fn try_apply(
    cmd: &Command,
    scene: &mut SceneState,
) -> Result<Option<UndoDelta>, CoreError> {
    let delta = match cmd {
        Command::SetPaletteEntry { index, entry } => {
            if !entry.roughness.is_finite()
                || !entry.metallic.is_finite()
                || !entry.emissive.is_finite()
                || !entry.transmission.is_finite()
                || !entry.ior.is_finite()
                || !entry.wrap_sss_strength.is_finite()
                || entry.sss_tint.iter().any(|c| !c.is_finite())
                || !entry.fresnel_fade_power.is_finite()
                || !entry.dissolve_noise_scale.is_finite()
                || !entry.dissolve_threshold.is_finite()
                || !entry.dissolve_edge_width.is_finite()
                || entry.dissolve_edge_color.iter().any(|c| !c.is_finite())
                || !entry.dissolve_edge_intensity.is_finite()
            {
                return Err(CoreError::OutOfBounds);
            }
            let sanitized = PaletteEntry {
                name: entry.name.clone(),
                color: entry.color,
                roughness: entry.roughness.clamp(0.05, 1.0),
                metallic: entry.metallic.clamp(0.0, 1.0),
                emissive: entry.emissive.clamp(0.0, 20.0),
                transmission: entry.transmission.clamp(0.0, 1.0),
                ior: entry.ior.clamp(1.0, 2.5),
                thin_walled: entry.thin_walled,
                wrap_sss_strength: entry.wrap_sss_strength.clamp(0.0, 1.0),
                sss_tint: [
                    entry.sss_tint[0].clamp(0.0, 1.0),
                    entry.sss_tint[1].clamp(0.0, 1.0),
                    entry.sss_tint[2].clamp(0.0, 1.0),
                ],
                fresnel_fade_power: entry.fresnel_fade_power.clamp(0.0, 8.0),
                dissolve_noise_scale: entry.dissolve_noise_scale.clamp(0.5, 64.0),
                dissolve_threshold: entry.dissolve_threshold.clamp(0.0, 1.0),
                dissolve_edge_width: entry.dissolve_edge_width.clamp(0.0, 0.5),
                dissolve_edge_color: [
                    entry.dissolve_edge_color[0].clamp(0.0, 1.0),
                    entry.dissolve_edge_color[1].clamp(0.0, 1.0),
                    entry.dissolve_edge_color[2].clamp(0.0, 1.0),
                ],
                dissolve_edge_intensity: entry.dissolve_edge_intensity.clamp(0.0, 20.0),
            };
            let previous = scene.palette.set(*index, sanitized);
            UndoDelta::RestorePaletteEntry {
                index: *index,
                previous,
            }
        }
        Command::RemapPaletteIndex {
            from,
            to,
            remove_source,
        } => {
            if scene.palette.get(*to).is_none() {
                return Err(CoreError::OutOfBounds);
            }
            let mut voxel_coords = Vec::new();
            let mut mesh_faces = Vec::new();
            let mut pixel_cells = Vec::new();
            if *from != *to {
                for (&nid, vol) in scene.voxel_volumes.iter_mut() {
                    let matching: Vec<VoxelCoord> = vol
                        .iter_voxels()
                        .into_iter()
                        .filter_map(|(coord, idx)| (idx == *from).then_some(coord))
                        .collect();
                    for coord in matching {
                        let _ = vol.set(coord, Some(*to));
                        voxel_coords.push((nid, coord));
                    }
                }
                for (&nid, mesh_arc) in scene.lowpoly_meshes.iter_mut() {
                    if !mesh_arc.faces.iter().any(|f| f.material == *from) {
                        continue;
                    }
                    let mesh = PolyMesh::cow_mut(mesh_arc);
                    let mut touched = false;
                    for (fi, face) in mesh.faces.iter_mut().enumerate() {
                        if face.material == *from {
                            face.material = *to;
                            mesh_faces.push((nid, fi));
                            touched = true;
                        }
                    }
                    if touched {
                        mesh.mark_dirty();
                    }
                }
                for (&nid, canvas) in scene.pixel_canvases.iter_mut() {
                    let mut touched = false;
                    for (fi, frame) in canvas.frames.iter_mut().enumerate() {
                        for (li, layer) in frame.layers.iter_mut().enumerate() {
                            for (pi, cell) in layer.pixels_mut().iter_mut().enumerate() {
                                if *cell == Some(*from) {
                                    *cell = Some(*to);
                                    pixel_cells.push((nid, fi, li, pi));
                                    touched = true;
                                }
                            }
                        }
                    }
                    if touched {
                        canvas.mark_full_dirty();
                    }
                }
            }
            let previous_active_color = scene.active_color;
            if scene.active_color == *from {
                scene.active_color = *to;
            }
            let removed_entry = if *remove_source && *from != *to {
                scene.palette.remove(*from)
            } else {
                None
            };
            UndoDelta::RestorePaletteRemap {
                from: *from,
                voxel_coords,
                mesh_faces,
                pixel_cells,
                previous_active_color,
                removed_entry,
            }
        }
        Command::PruneUnusedPalette => {
            let used = scene.collect_used_palette_indices();
            let to_remove: Vec<PaletteIndex> = scene
                .palette
                .iter()
                .map(|(&idx, _)| idx)
                .filter(|idx| !used.contains(idx))
                .collect();
            let mut removed = Vec::with_capacity(to_remove.len());
            for idx in to_remove {
                if let Some(entry) = scene.palette.remove(idx) {
                    removed.push((idx, entry));
                }
            }
            UndoDelta::RestorePrunedPalette(removed)
        }
        Command::InsertPrefabSubtree {
            nodes,
            palette_entries,
            root_transform,
            overwrite_palette,
        } => {
            if scene.is_studio_workspace() && !scene.bypass_studio_create_guard {
                return Err(CoreError::StudioHierarchyViolation(
                    "TesselStudio requires loading prefabs into a registered Child Group ('group-scenes/<main>/<child>')"
                        .into(),
                ));
            }
            if nodes.is_empty() || nodes.len() > 2048 {
                return Err(CoreError::OutOfBounds);
            }
            if let Some(rt) = root_transform {
                validate_transform_finite(rt)?;
            }
            // Pre-validate all node names, local IDs, parent references, and transforms before mutating.
            let mut local_ids = std::collections::BTreeSet::new();
            let mut parent_map = std::collections::BTreeMap::new();
            let mut incoming_lights = 0usize;
            for entry in nodes {
                let _ = crate::scene::validate_node_name(&entry.name)?;
                if !local_ids.insert(entry.local_id) {
                    return Err(CoreError::OutOfBounds);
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
            // Verify every parent exists and hierarchy is acyclic & within MAX_NODE_HIERARCHY_DEPTH.
            for &lid in &local_ids {
                let mut curr = parent_map.get(&lid).copied().flatten();
                let mut hops = 0usize;
                while let Some(pid) = curr {
                    if !local_ids.contains(&pid)
                        || pid == lid
                        || hops + 1 >= crate::scene::MAX_NODE_HIERARCHY_DEPTH
                    {
                        return Err(CoreError::OutOfBounds);
                    }
                    curr = parent_map.get(&pid).copied().flatten();
                    hops += 1;
                }
            }

            let mut previous_palette = Vec::new();
            for (idx, entry) in palette_entries {
                if *overwrite_palette || scene.palette.get(*idx).is_none() {
                    let prev = scene.palette.set(*idx, entry.clone());
                    previous_palette.push((*idx, prev));
                }
            }

            let previous_selection = scene.selected_node;
            let mut id_map = std::collections::BTreeMap::new();
            let mut inserted_ids = Vec::with_capacity(nodes.len());
            for entry in nodes {
                let new_id = scene.allocate_node_id();
                id_map.insert(entry.local_id, new_id);
                inserted_ids.push(new_id);
            }

            let mut root_id = None;
            for entry in nodes {
                let Some(&new_id) = id_map.get(&entry.local_id) else {
                    return Err(CoreError::OutOfBounds);
                };
                let mapped_parent = match entry.parent_local_id {
                    Some(pid) => Some(*id_map.get(&pid).ok_or(CoreError::OutOfBounds)?),
                    None => {
                        if root_id.is_none() {
                            root_id = Some(new_id);
                        }
                        None
                    }
                };
                let transform = if mapped_parent.is_none() {
                    root_transform.unwrap_or(entry.transform)
                } else {
                    entry.transform
                };
                let valid_name = crate::scene::validate_node_name(&entry.name)?;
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
            scene.selected_node = root_id.or_else(|| inserted_ids.first().copied());
            UndoDelta::RemovePrefabSubtree {
                inserted_ids,
                previous_selection,
                previous_palette,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
