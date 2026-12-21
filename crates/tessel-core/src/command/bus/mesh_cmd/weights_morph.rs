#![allow(unused_imports, unused_variables)]
use super::{
    ensure_mesh_within_poly_tier, ensure_node_allows_morph_targets,
    ensure_node_mesh_within_poly_tier, owning_poly_tier,
};
use crate::character::{BoneId, SkinBinding};
use crate::command::bus::insert_validated_scene_node;
use crate::command::bus::{Command, UndoDelta};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, LowPolyMesh, MeshMaterial, MeshPaintLayer, MeshTexture, PrimitiveKind,
    UvProjection, DEFAULT_MESH_TEX_SIZE,
};
use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
use crate::scene::SceneState;
use crate::scene::{NodeId, NodeKind, SceneNode, Transform};
use crate::voxel::ops as voxel_ops;
use glam::Quat;
use std::sync::Arc;
pub(super) fn try_apply(
    cmd: &Command,
    scene: &mut SceneState,
) -> Result<Option<UndoDelta>, CoreError> {
    let delta = match cmd {
        Command::SetMeshVertexWeights {
            node_id,
            vertex_ids,
            joints,
            weights,
        } => {
            if let Some((group_path, tier)) = owning_poly_tier(scene, *node_id) {
                if !tier.allows_advanced_weight_paint() {
                    let active_count = weights
                        .iter()
                        .filter(|&&w| w.is_finite() && w > 0.0)
                        .count();
                    if active_count > tier.max_skin_influences() {
                        return Err(CoreError::GroupTypeMismatch {
                            group_path,
                            expected: tier.to_string(),
                            kind: NodeKind::LowPolyMesh,
                        });
                    }
                }
            }
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::set_vertex_weights(&current, vertex_ids, *joints, *weights)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::PaintMeshWeights {
            node_id,
            hit_point,
            radius,
            bone_id,
            strength,
        } => {
            let rig = scene
                .character_rig
                .as_ref()
                .ok_or(CoreError::CharacterRigNotFound)?;
            let joint_idx = rig
                .bones
                .iter()
                .position(|b| b.id == *bone_id)
                .and_then(|i| u16::try_from(i).ok())
                .ok_or(CoreError::OutOfBounds)?;
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let solver = crate::character::AutoSkinSolver::from_rig(rig, 1.0);
            let rest_mat = scene.node_rest_world_matrix(*node_id);
            let fallback = |_vi: usize, local_pos: glam::Vec3| {
                if let Some(ref s) = solver {
                    let world_pos = rest_mat.transform_point3(local_pos);
                    s.weights_for_vertex(Some(*node_id), world_pos)
                } else {
                    crate::character::VertexSkinWeights {
                        joints: [joint_idx, 0, 0, 0],
                        weights: [1.0, 0.0, 0.0, 0.0],
                    }
                }
            };
            let Some(next) = mesh_ops::paint_vertex_weights_brush(
                &current,
                glam::Vec3::from_array(*hit_point),
                *radius,
                joint_idx,
                *strength,
                Some(&fallback),
            )?
            else {
                return Err(CoreError::OutOfBounds);
            };
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::ClearMeshVertexWeights {
            node_id,
            vertex_ids,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::clear_vertex_weights(&current, vertex_ids.as_deref())?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::ProcessMeshSkinWeights { node_id, op } => {
            if let Some((group_path, tier)) = owning_poly_tier(scene, *node_id) {
                if !tier.allows_advanced_weight_paint() {
                    let disallowed = match *op {
                        crate::mesh::MeshWeightOp::Smooth { .. }
                        | crate::mesh::MeshWeightOp::MirrorX { .. } => true,
                        crate::mesh::MeshWeightOp::Normalize { max_influences } => {
                            max_influences > tier.max_skin_influences().max(1)
                        }
                    };
                    if disallowed {
                        return Err(CoreError::GroupTypeMismatch {
                            group_path,
                            expected: tier.to_string(),
                            kind: NodeKind::LowPolyMesh,
                        });
                    }
                }
            }
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = match *op {
                crate::mesh::MeshWeightOp::Normalize { max_influences } => {
                    mesh_ops::normalize_vertex_weights(&current, max_influences)?
                }
                crate::mesh::MeshWeightOp::Smooth {
                    iterations,
                    factor,
                    max_influences,
                } => mesh_ops::smooth_vertex_weights(&current, iterations, factor, max_influences)?,
                crate::mesh::MeshWeightOp::MirrorX { left_to_right } => {
                    let rig = scene
                        .character_rig
                        .as_ref()
                        .ok_or(CoreError::CharacterRigNotFound)?;
                    let max_inf = scene
                        .group_path_for_node(*node_id)
                        .and_then(|gp| scene.render_refs.get(gp).map(|r| r.type_file))
                        .unwrap_or_else(|| scene.single_asset_type_file())
                        .max_skin_influences()
                        .max(1);
                    mesh_ops::mirror_vertex_weights_x(&current, rig, left_to_right, max_inf)?
                }
            };
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::AddMorphDelta {
            node_id,
            name,
            vertex_ids,
            delta,
        } => {
            ensure_node_allows_morph_targets(scene, *node_id)?;
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::add_morph_delta(&current, name, vertex_ids, *delta)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::ClearMorphs { node_id, name } => {
            ensure_node_allows_morph_targets(scene, *node_id)?;
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::clear_morphs(&current, name.as_deref())?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::SetMorphTargetDeltas {
            node_id,
            name,
            position_deltas,
            normal_deltas,
            replace,
        } => {
            ensure_node_allows_morph_targets(scene, *node_id)?;
            let trimmed = name.trim();
            if trimmed.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let mut next: LowPolyMesh = (*current).clone();
            let vcount = next.vertices.len();
            for &(vi, d) in position_deltas {
                if vi >= vcount || !d.is_finite() {
                    return Err(CoreError::OutOfBounds);
                }
            }
            for &(vi, d) in normal_deltas {
                if vi >= vcount || !d.is_finite() {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let target = if let Some(t) = next.morphs.iter_mut().find(|m| m.name == trimmed) {
                if *replace {
                    t.deltas.clear();
                    t.normal_deltas.clear();
                }
                t
            } else {
                next.morphs.push(crate::mesh::MorphTarget {
                    name: trimmed.to_string(),
                    deltas: std::collections::BTreeMap::new(),
                    normal_deltas: std::collections::BTreeMap::new(),
                    default_weight: 0.0,
                });
                next.morphs.last_mut().ok_or(CoreError::OutOfBounds)?
            };
            for &(vi, d) in position_deltas {
                if *replace {
                    if d.length_squared() > 1e-10 {
                        target.deltas.insert(vi, d);
                    }
                } else {
                    let entry = target.deltas.entry(vi).or_insert(glam::Vec3::ZERO);
                    *entry += d;
                }
            }
            for &(vi, d) in normal_deltas {
                if *replace {
                    if d.length_squared() > 1e-10 {
                        target.normal_deltas.insert(vi, d);
                    }
                } else {
                    let entry = target.normal_deltas.entry(vi).or_insert(glam::Vec3::ZERO);
                    *entry += d;
                }
            }
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::SetMorphDefaultWeight {
            node_id,
            name,
            weight,
        } => {
            ensure_node_allows_morph_targets(scene, *node_id)?;
            if !weight.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let mut next: LowPolyMesh = (*current).clone();
            let target = next
                .morphs
                .iter_mut()
                .find(|m| m.name == name.as_str())
                .ok_or(CoreError::OutOfBounds)?;
            let clamped = weight.clamp(0.0, 1.0);
            target.default_weight = clamped;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            let previous_rig_weight = scene
                .character_rig
                .as_mut()
                .map(|rig| rig.morph_weights.insert((*node_id, name.clone()), clamped));
            UndoDelta::RestoreMorphDefaultWeight {
                node_id: *node_id,
                name: name.clone(),
                previous_mesh: current,
                previous_rig_weight,
            }
        }
        Command::ApplyProxyCageDeform {
            node_id,
            divisions,
            control_deltas,
            floor_y,
            bake_as_morph,
        } => {
            if bake_as_morph.is_some() {
                ensure_node_allows_morph_targets(scene, *node_id)?;
            }
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let mut cage = crate::mesh::ProxyCage::from_mesh_bounds(&current, *divisions, 0.0);
            cage.apply_control_deltas(control_deltas)?;
            let mut next: LowPolyMesh = (*current).clone();
            if let Some(morph_name) = bake_as_morph {
                let trimmed = morph_name.trim();
                if trimmed.is_empty() {
                    return Err(CoreError::OutOfBounds);
                }
                let baked = cage.bake_to_morph_target(&current, trimmed, *floor_y);
                if let Some(existing) = next.morphs.iter_mut().find(|m| m.name == trimmed) {
                    *existing = baked;
                } else {
                    next.morphs.push(baked);
                }
            } else {
                next.vertices = cage.apply_to_mesh(&current, *floor_y);
            }
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
