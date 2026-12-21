#![allow(unused_imports, unused_variables)]
use super::{ensure_mesh_within_poly_tier, ensure_node_mesh_within_poly_tier, owning_poly_tier};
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
        Command::AddMeshModifier { node_id, modifier } => {
            let mesh_arc = scene
                .lowpoly_meshes
                .get_mut(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            if mesh_arc.modifiers.len() >= 16 {
                return Err(CoreError::OutOfBounds);
            }
            let previous = Arc::clone(mesh_arc);
            let mesh_mut = LowPolyMesh::cow_mut(mesh_arc);
            mesh_mut.modifiers.push(modifier.clone());
            mesh_mut.mark_dirty();
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: previous,
            }
        }
        Command::RemoveMeshModifier { node_id, index } => {
            let mesh_arc = scene
                .lowpoly_meshes
                .get_mut(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            if *index >= mesh_arc.modifiers.len() {
                return Err(CoreError::OutOfBounds);
            }
            let previous = Arc::clone(mesh_arc);
            let mesh_mut = LowPolyMesh::cow_mut(mesh_arc);
            mesh_mut.modifiers.remove(*index);
            mesh_mut.mark_dirty();
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: previous,
            }
        }
        Command::MoveMeshModifier {
            node_id,
            from_index,
            to_index,
        } => {
            let mesh_arc = scene
                .lowpoly_meshes
                .get_mut(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            let len = mesh_arc.modifiers.len();
            if *from_index >= len || *to_index >= len {
                return Err(CoreError::OutOfBounds);
            }
            if *from_index != *to_index {
                let mesh_mut = LowPolyMesh::cow_mut(mesh_arc);
                let modifier = mesh_mut.modifiers.remove(*from_index);
                mesh_mut.modifiers.insert(*to_index, modifier);
            }
            UndoDelta::MoveMeshModifier {
                node_id: *node_id,
                from_index: *to_index,
                to_index: *from_index,
            }
        }
        Command::ApplyMeshModifiers { node_id } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let mut evaluated = crate::mesh::evaluate_modifier_stack(&current, &current.modifiers);
            ensure_node_mesh_within_poly_tier(scene, *node_id, "apply_mesh_modifiers", &evaluated)?;
            evaluated.modifiers.clear();
            evaluated.mark_dirty();
            scene.lowpoly_meshes.insert(*node_id, Arc::new(evaluated));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::ArrayLinearMesh { node_id, params } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::array_linear_mesh(&current, params)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::ArrayRadialMesh { node_id, params } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::array_radial_mesh(&current, params)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::LoopCutMesh { node_id, params } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let res = mesh_ops::loop_cut_mesh(&current, params)?;
            ensure_node_mesh_within_poly_tier(scene, *node_id, "loop_cut_mesh", &res.mesh)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(res.mesh));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::DisplaceMeshNoise { node_id, params } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let (next, _) = mesh_ops::displace_mesh_noise(&current, params)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::BooleanLowPolyMesh {
            target_node_id,
            operand_node_id,
            operation,
            delete_operand,
            output_name,
        } => {
            if target_node_id == operand_node_id {
                return Err(CoreError::OutOfBounds);
            }
            let target_mesh = scene
                .lowpoly_meshes
                .get(target_node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*target_node_id))?
                .clone();
            let operand_mesh = scene
                .lowpoly_meshes
                .get(operand_node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*operand_node_id))?
                .clone();
            let target_node = scene
                .nodes
                .get(target_node_id)
                .ok_or(CoreError::NodeNotFound(*target_node_id))?
                .clone();
            let target_world = scene.node_world_matrix(*target_node_id);
            let operand_world = scene.node_world_matrix(*operand_node_id);
            let res = mesh_ops::boolean_meshes(
                &target_mesh,
                target_world,
                &operand_mesh,
                operand_world,
                *operation,
            )?;
            if let Some(name) = output_name {
                let (new_id, previous_selection) = insert_validated_scene_node(
                    scene,
                    name,
                    NodeKind::LowPolyMesh,
                    target_node.parent,
                    target_node.transform,
                )?;
                scene.lowpoly_meshes.insert(new_id, Arc::new(res.mesh));
                if *delete_operand {
                    let del = Command::DeleteNode(*operand_node_id).apply(scene)?;
                    scene.selected_node = Some(new_id);
                    UndoDelta::Transaction(vec![
                        UndoDelta::RemoveNode {
                            id: new_id,
                            previous_selection,
                        },
                        del,
                    ])
                } else {
                    UndoDelta::RemoveNode {
                        id: new_id,
                        previous_selection,
                    }
                }
            } else {
                scene
                    .lowpoly_meshes
                    .insert(*target_node_id, Arc::new(res.mesh));
                if *delete_operand {
                    let del = Command::DeleteNode(*operand_node_id).apply(scene)?;
                    scene.selected_node = Some(*target_node_id);
                    UndoDelta::Transaction(vec![
                        UndoDelta::RestoreLowPolyMesh {
                            node_id: *target_node_id,
                            previous_mesh: target_mesh,
                        },
                        del,
                    ])
                } else {
                    UndoDelta::RestoreLowPolyMesh {
                        node_id: *target_node_id,
                        previous_mesh: target_mesh,
                    }
                }
            }
        }
        Command::BridgeLowPolyMeshes {
            target_node_id,
            other_node_id,
            params,
            delete_other,
            output_name,
        } => {
            if *other_node_id == Some(*target_node_id) {
                return Err(CoreError::OutOfBounds);
            }
            let target_mesh = scene
                .lowpoly_meshes
                .get(target_node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*target_node_id))?
                .clone();
            let target_node = scene
                .nodes
                .get(target_node_id)
                .ok_or(CoreError::NodeNotFound(*target_node_id))?
                .clone();
            let target_world = scene.node_world_matrix(*target_node_id);
            let other_owned = match other_node_id {
                Some(oid) => {
                    let m = scene
                        .lowpoly_meshes
                        .get(oid)
                        .ok_or(CoreError::LowPolyMeshNotFound(*oid))?
                        .clone();
                    let w = scene.node_world_matrix(*oid);
                    Some((*oid, m, w))
                }
                None => None,
            };
            let other_ref = other_owned.as_ref().map(|(_, m, w)| (m.as_ref(), *w));
            let res = mesh_ops::bridge_meshes(&target_mesh, target_world, other_ref, params)?;

            if let Some(name) = output_name {
                let (new_id, previous_selection) = insert_validated_scene_node(
                    scene,
                    name,
                    NodeKind::LowPolyMesh,
                    target_node.parent,
                    target_node.transform,
                )?;
                scene.lowpoly_meshes.insert(new_id, Arc::new(res.mesh));
                if *delete_other {
                    if let Some((oid, _, _)) = other_owned {
                        let del = Command::DeleteNode(oid).apply(scene)?;
                        scene.selected_node = Some(new_id);
                        UndoDelta::Transaction(vec![
                            UndoDelta::RemoveNode {
                                id: new_id,
                                previous_selection,
                            },
                            del,
                        ])
                    } else {
                        UndoDelta::RemoveNode {
                            id: new_id,
                            previous_selection,
                        }
                    }
                } else {
                    UndoDelta::RemoveNode {
                        id: new_id,
                        previous_selection,
                    }
                }
            } else {
                scene
                    .lowpoly_meshes
                    .insert(*target_node_id, Arc::new(res.mesh));
                if *delete_other {
                    if let Some((oid, _, _)) = other_owned {
                        let del = Command::DeleteNode(oid).apply(scene)?;
                        scene.selected_node = Some(*target_node_id);
                        UndoDelta::Transaction(vec![
                            UndoDelta::RestoreLowPolyMesh {
                                node_id: *target_node_id,
                                previous_mesh: target_mesh,
                            },
                            del,
                        ])
                    } else {
                        UndoDelta::RestoreLowPolyMesh {
                            node_id: *target_node_id,
                            previous_mesh: target_mesh,
                        }
                    }
                } else {
                    UndoDelta::RestoreLowPolyMesh {
                        node_id: *target_node_id,
                        previous_mesh: target_mesh,
                    }
                }
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
