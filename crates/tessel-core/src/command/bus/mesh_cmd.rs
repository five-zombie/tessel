#![allow(unused_imports, unused_variables)]
use std::sync::Arc;

use glam::Quat;
use serde::{Deserialize, Serialize};

use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, LowPolyMesh, MeshMaterial, MeshPaintLayer, MeshTexture, PrimitiveKind,
    UvProjection, DEFAULT_MESH_TEX_SIZE,
};
use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
use crate::pixel::{FrameIndex, LayerId, PixelCanvas, PixelEdit, PixelFrame, PixelLayer};
use crate::scene::{AppMode, NodeId, NodeKind, SceneNode, SceneState, Transform};
use crate::voxel::{ops as voxel_ops, VoxelCoord, VoxelEdit, VoxelVolume};

use super::{insert_validated_scene_node, Command, UndoDelta};

fn owning_poly_tier(
    scene: &SceneState,
    node_id: NodeId,
) -> Option<(String, crate::scene::GroupTypeFile)> {
    let entry = scene
        .group_path_for_node(node_id)
        .and_then(|gp| scene.render_refs.get(gp))
        .or_else(|| {
            scene
                .render_refs
                .get(&crate::scene::GroupPath::single_asset_root())
        })?;
    if entry.type_file.is_poly() {
        Some((entry.group_path.to_string(), entry.type_file))
    } else {
        None
    }
}

fn ensure_node_allows_morph_targets(scene: &SceneState, node_id: NodeId) -> Result<(), CoreError> {
    if let Some((group_path, tier)) = owning_poly_tier(scene, node_id) {
        if !tier.allows_morph_targets() {
            return Err(CoreError::GroupTypeMismatch {
                group_path,
                expected: tier.to_string(),
                kind: NodeKind::LowPolyMesh,
            });
        }
    }
    Ok(())
}

fn ensure_mesh_within_poly_tier(
    tier: crate::scene::GroupTypeFile,
    group_path: &str,
    operation: &str,
    mesh: &LowPolyMesh,
) -> Result<(), CoreError> {
    let limit = tier.max_triangles_per_mesh();
    if limit == 0 {
        return Ok(());
    }
    let tri_count = mesh.triangle_count();
    if tri_count > limit {
        return Err(CoreError::PolycountGuardExceeded {
            operation: operation.to_string(),
            estimated: tri_count as u64,
            limit: limit as u64,
            reason: format!(
                "result has {} triangles, exceeding '{}' group '{}' limit of {} triangles",
                tri_count,
                tier.as_str(),
                group_path,
                limit
            ),
        });
    }
    Ok(())
}

fn ensure_node_mesh_within_poly_tier(
    scene: &SceneState,
    node_id: NodeId,
    operation: &str,
    mesh: &LowPolyMesh,
) -> Result<(), CoreError> {
    if let Some((group_path, tier)) = owning_poly_tier(scene, node_id) {
        ensure_mesh_within_poly_tier(tier, &group_path, operation, mesh)?;
    }
    Ok(())
}

pub(super) fn apply(cmd: &Command, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    let delta = match cmd {
        Command::CreatePrimitiveMesh {
            name,
            kind,
            size,
            material,
        } => {
            let mesh = mesh_ops::create_primitive(*kind, *size, *material);
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::LowPolyMesh,
                None,
                Transform::default(),
            )?;
            scene.lowpoly_meshes.insert(id, Arc::new(mesh));
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::CreateTerrainMesh {
            name,
            params,
            transform,
        } => {
            let mesh = mesh_ops::create_terrain_mesh(params)?;
            let (id, previous_selection) =
                insert_validated_scene_node(scene, name, NodeKind::LowPolyMesh, None, *transform)?;
            scene.lowpoly_meshes.insert(id, Arc::new(mesh));
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::CreateCurveTubeMesh {
            name,
            points,
            radius,
            radii,
            flatness,
            material,
        } => {
            let mesh = mesh_ops::create_curve_tube_with_radii(
                points,
                *radius,
                radii.as_deref(),
                *flatness,
                *material,
            )?;
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::LowPolyMesh,
                None,
                Transform::default(),
            )?;
            scene.lowpoly_meshes.insert(id, Arc::new(mesh));
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::CreateSweepMesh {
            name,
            profile,
            path,
            closed_profile,
            cap_ends,
            smooth_path,
            scale_end,
            material,
        } => {
            let mesh = mesh_ops::create_sweep_mesh(
                profile,
                path,
                *closed_profile,
                *cap_ends,
                *smooth_path,
                *scale_end,
                *material,
            )?;
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::LowPolyMesh,
                None,
                Transform::default(),
            )?;
            scene.lowpoly_meshes.insert(id, Arc::new(mesh));
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::ImportLowPolyMesh { name, mesh } => {
            if let Some(tier) = scene.standalone_asset_type_file_lock() {
                if tier.is_poly() {
                    ensure_mesh_within_poly_tier(
                        tier,
                        crate::scene::SINGLE_ASSET_GROUP_PATH,
                        "import_lowpoly_mesh",
                        mesh,
                    )?;
                }
            }
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::LowPolyMesh,
                None,
                Transform::default(),
            )?;
            scene.lowpoly_meshes.insert(id, Arc::new((**mesh).clone()));
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::ReplaceLowPolyMesh { node_id, mesh } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let mut next = (**mesh).clone();
            next.mark_dirty();
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::ExtrudeMeshFace {
            node_id,
            face_id,
            distance,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::extrude_face(&current, *face_id, *distance)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::ExtrudeMeshFaces {
            node_id,
            face_ids,
            distance,
            mirror_x,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let (next, _) =
                mesh_ops::extrude_faces_with_mirror_x(&current, face_ids, *distance, *mirror_x)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::InsetMeshFace {
            node_id,
            face_id,
            factor,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::inset_face(&current, *face_id, *factor)?;
            ensure_node_mesh_within_poly_tier(scene, *node_id, "inset_mesh_face", &next)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::InsetMeshFaces {
            node_id,
            face_ids,
            factor,
            mirror_x,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let (next, _) =
                mesh_ops::inset_faces_with_mirror_x(&current, face_ids, *factor, *mirror_x)?;
            ensure_node_mesh_within_poly_tier(scene, *node_id, "inset_mesh_faces", &next)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::TranslateMeshFace {
            node_id,
            face_id,
            delta,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::translate_face(&current, *face_id, *delta)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::MoveMeshVertices {
            node_id,
            vertex_ids,
            delta,
            falloff_radius,
            falloff_type,
            mirror_x,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let (next, _, _) = mesh_ops::move_mesh_vertices_symmetric(
                &current,
                vertex_ids,
                *delta,
                *falloff_radius,
                *falloff_type,
                *mirror_x,
            )?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::SetMeshVertex {
            node_id,
            vertex_id,
            position,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::set_mesh_vertex(&current, *vertex_id, *position)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::SetMeshVerticesBatch { node_id, updates } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::set_vertices_batch(&current, updates)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::SetMeshFaceMaterials {
            node_id,
            face_ids,
            material,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::set_face_materials(&current, face_ids, *material)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::MirrorLowPolyMesh {
            node_id,
            axis,
            merge_original,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::mirror_mesh(&current, *axis, *merge_original)?;
            if *merge_original {
                ensure_node_mesh_within_poly_tier(scene, *node_id, "mirror_lowpoly_mesh", &next)?;
            }
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::TaperLowPolyMesh {
            node_id,
            axis,
            start_scale,
            end_scale,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::taper_mesh(&current, *axis, *start_scale, *end_scale)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::BendLowPolyMesh {
            node_id,
            bend_axis,
            curve_axis,
            angle_rad,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::bend_mesh(&current, *bend_axis, *curve_axis, *angle_rad)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::SetMeshOrigin {
            node_id,
            origin_local,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::set_mesh_origin(&current, *origin_local)?;
            let node = scene
                .nodes
                .get_mut(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?;
            let previous_transform = node.transform;
            let world_shift = node.transform.rotation * (node.transform.scale * *origin_local);
            node.transform.translation += world_shift;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::Transaction(vec![
                UndoDelta::RestoreLowPolyMesh {
                    node_id: *node_id,
                    previous_mesh: current,
                },
                UndoDelta::RestoreNodeTransform {
                    node_id: *node_id,
                    previous: previous_transform,
                },
            ])
        }
        Command::ApplyMeshTransform { node_id } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let node = scene
                .nodes
                .get_mut(node_id)
                .ok_or(CoreError::NodeNotFound(*node_id))?;
            let previous_transform = node.transform;
            let baked = mesh_ops::apply_transform(&current, &previous_transform)?;
            node.transform = Transform::default();
            scene.lowpoly_meshes.insert(*node_id, Arc::new(baked));
            UndoDelta::Transaction(vec![
                UndoDelta::RestoreLowPolyMesh {
                    node_id: *node_id,
                    previous_mesh: current,
                },
                UndoDelta::RestoreNodeTransform {
                    node_id: *node_id,
                    previous: previous_transform,
                },
            ])
        }
        Command::WeldMeshVertices { node_id, tolerance } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let (next, _) = mesh_ops::weld_vertices(&current, *tolerance)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::FlipMeshNormals { node_id, face_ids } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::flip_normals(&current, face_ids.as_deref())?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::JoinLowPolyMeshes {
            target_node_id,
            source_node_ids,
        } => {
            if source_node_ids.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let target_mesh = scene
                .lowpoly_meshes
                .get(target_node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*target_node_id))?
                .clone();
            let target_world = scene.node_world_matrix(*target_node_id);
            if target_world.determinant().abs() <= 1e-8 {
                return Err(CoreError::OutOfBounds);
            }
            let target_inv = target_world.inverse();
            let mut owned_sources: Vec<(NodeId, Arc<LowPolyMesh>, glam::Mat4)> =
                Vec::with_capacity(source_node_ids.len());
            for &src_id in source_node_ids {
                if src_id == *target_node_id {
                    continue;
                }
                let src_mesh = scene
                    .lowpoly_meshes
                    .get(&src_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(src_id))?
                    .clone();
                let src_world = scene.node_world_matrix(src_id);
                owned_sources.push((src_id, src_mesh, src_world));
            }
            if owned_sources.is_empty() {
                return Err(CoreError::OutOfBounds);
            }
            let mut parts: Vec<(&LowPolyMesh, glam::Mat4)> =
                Vec::with_capacity(1 + owned_sources.len());
            parts.push((&target_mesh, target_world));
            for (_, m, w) in &owned_sources {
                parts.push((m, *w));
            }
            let merged = mesh_ops::join_meshes(&parts, target_inv)?;
            ensure_node_mesh_within_poly_tier(
                scene,
                *target_node_id,
                "join_lowpoly_meshes",
                &merged,
            )?;
            scene
                .lowpoly_meshes
                .insert(*target_node_id, Arc::new(merged));
            let mut deltas = Vec::with_capacity(1 + owned_sources.len());
            deltas.push(UndoDelta::RestoreLowPolyMesh {
                node_id: *target_node_id,
                previous_mesh: target_mesh,
            });
            for (src_id, _, _) in owned_sources {
                let del = Command::DeleteNode(src_id).apply(scene)?;
                deltas.push(del);
            }
            scene.selected_node = Some(*target_node_id);
            UndoDelta::Transaction(deltas)
        }
        Command::SetMeshFaceUvs {
            node_id,
            face_id,
            uvs,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::set_face_uvs(&current, *face_id, uvs)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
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
        Command::SmoothSubdivideMesh {
            node_id,
            max_triangles,
        } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::smooth_subdivide_mesh_with_limit(&current, *max_triangles)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::BevelMesh { node_id, amount } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::bevel_mesh(&current, *amount)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::DecimateMesh { node_id, ratio } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::decimate_mesh(&current, *ratio)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::SetMeshSmoothShading {
            node_id,
            smooth,
            auto_smooth_angle_deg,
        } => {
            if let Some(deg) = *auto_smooth_angle_deg {
                if !deg.is_finite() || !(0.0..=180.0).contains(&deg) {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let previous = mesh.smooth_shading;
            let previous_auto_smooth_angle_deg = mesh.auto_smooth_angle_deg;
            mesh.smooth_shading = *smooth;
            mesh.auto_smooth_angle_deg = if *smooth {
                *auto_smooth_angle_deg
            } else {
                None
            };
            UndoDelta::RestoreMeshSmoothShading {
                node_id: *node_id,
                previous,
                previous_auto_smooth_angle_deg,
            }
        }
        Command::SetMeshMaterial { node_id, material } => {
            if !material.metallic.is_finite()
                || !material.roughness.is_finite()
                || material.emissive.iter().any(|c| !c.is_finite())
                || !material.matcap_strength.is_finite()
                || !material.hatching_scale.is_finite()
                || material
                    .face_sdf_light_override
                    .is_some_and(|d| d.iter().any(|c| !c.is_finite()))
                || !material.emissive_intensity.is_finite()
                || !material.transmission.is_finite()
                || !material.ior.is_finite()
                || !material.wrap_sss_strength.is_finite()
                || material.sss_tint.iter().any(|c| !c.is_finite())
                || !material.fresnel_fade_power.is_finite()
                || !material.dissolve_noise_scale.is_finite()
                || !material.dissolve_threshold.is_finite()
                || !material.dissolve_edge_width.is_finite()
                || material.dissolve_edge_color.iter().any(|c| !c.is_finite())
                || !material.dissolve_edge_intensity.is_finite()
                || !material.triplanar_scale.is_finite()
                || !material.triplanar_sharpness.is_finite()
                || !material.lightmap_intensity.is_finite()
                || !material.lightmap_hdr_range.is_finite()
            {
                return Err(CoreError::OutOfBounds);
            }
            let sanitized = MeshMaterial {
                metallic: material.metallic.clamp(0.0, 1.0),
                roughness: material.roughness.clamp(0.05, 1.0),
                emissive: [
                    material.emissive[0].clamp(0.0, 1.0),
                    material.emissive[1].clamp(0.0, 1.0),
                    material.emissive[2].clamp(0.0, 1.0),
                ],
                double_sided: material.double_sided,
                cast_shadow: material.cast_shadow,
                receive_shadow: material.receive_shadow,
                alpha_mode: match material.alpha_mode {
                    crate::mesh::AlphaMode::Mask { cutoff } if cutoff.is_finite() => {
                        crate::mesh::AlphaMode::Mask {
                            cutoff: cutoff.clamp(0.0, 1.0),
                        }
                    }
                    crate::mesh::AlphaMode::Mask { .. } => {
                        crate::mesh::AlphaMode::Mask { cutoff: 0.5 }
                    }
                    other => other,
                },
                unlit: material.unlit,
                matcap_strength: material.matcap_strength.clamp(0.0, 1.0),
                hatching_scale: material.hatching_scale.clamp(0.1, 64.0),
                face_sdf_light_override: material.face_sdf_light_override,
                emissive_intensity: material.emissive_intensity.clamp(0.0, 20.0),
                transmission: material.transmission.clamp(0.0, 1.0),
                ior: material.ior.clamp(1.0, 2.5),
                wrap_sss_strength: material.wrap_sss_strength.clamp(0.0, 1.0),
                sss_tint: [
                    material.sss_tint[0].clamp(0.0, 1.0),
                    material.sss_tint[1].clamp(0.0, 1.0),
                    material.sss_tint[2].clamp(0.0, 1.0),
                ],
                fresnel_fade_power: material.fresnel_fade_power.clamp(0.0, 8.0),
                dissolve_noise_scale: material.dissolve_noise_scale.clamp(0.5, 64.0),
                dissolve_threshold: material.dissolve_threshold.clamp(0.0, 1.0),
                dissolve_edge_width: material.dissolve_edge_width.clamp(0.0, 0.5),
                dissolve_edge_color: [
                    material.dissolve_edge_color[0].clamp(0.0, 1.0),
                    material.dissolve_edge_color[1].clamp(0.0, 1.0),
                    material.dissolve_edge_color[2].clamp(0.0, 1.0),
                ],
                dissolve_edge_intensity: material.dissolve_edge_intensity.clamp(0.0, 20.0),
                triplanar_mapping: material.triplanar_mapping,
                triplanar_scale: material.triplanar_scale.clamp(0.05, 64.0),
                triplanar_sharpness: material.triplanar_sharpness.clamp(1.0, 16.0),
                triplanar_local_space: material.triplanar_local_space,
                billboard_mode: material.billboard_mode,
                lightmap_intensity: material.lightmap_intensity.clamp(0.0, 4.0),
                lightmap_hdr_range: material.lightmap_hdr_range.clamp(0.0, 64.0),
            };
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let previous = mesh.material;
            mesh.material = sanitized;
            UndoDelta::RestoreMeshMaterial {
                node_id: *node_id,
                previous,
            }
        }
        Command::PaintMeshTexture {
            node_id,
            uv,
            radius_px,
            color,
            falloff,
            hardness,
            opacity,
        } => {
            let base_color = scene
                .lowpoly_meshes
                .get(node_id)
                .and_then(|m| m.faces.first())
                .and_then(|f| scene.palette.get(f.material))
                .map(|e| e.color)
                .unwrap_or(Rgba8::rgb(225, 226, 235));
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            if let Some(layer_idx) = mesh.active_paint_layer_index() {
                let layer_id = mesh.paint_layers[layer_idx].id;
                let previous_pixels = mesh.paint_layers[layer_idx]
                    .texture
                    .paint_disc_soft(*uv, *radius_px, *color, *falloff, *hardness, *opacity);
                mesh.recomposite_paint_layers();
                UndoDelta::RestoreMeshPaintLayerPixels {
                    node_id: *node_id,
                    layer_id,
                    previous_pixels,
                }
            } else {
                let was_none = mesh.texture.is_none();
                let tex = mesh.texture.get_or_insert_with(|| {
                    MeshTexture::solid(DEFAULT_MESH_TEX_SIZE, DEFAULT_MESH_TEX_SIZE, base_color)
                });
                let previous_pixels =
                    tex.paint_disc_soft(*uv, *radius_px, *color, *falloff, *hardness, *opacity);
                UndoDelta::RestoreMeshTexturePixels {
                    node_id: *node_id,
                    was_none,
                    previous_pixels,
                }
            }
        }
        Command::PaintMeshSpot3D {
            node_id,
            center,
            radius,
            color,
            brush_normal,
            camera_pos,
            falloff,
            hardness,
            opacity,
        } => {
            let base_color = scene
                .lowpoly_meshes
                .get(node_id)
                .and_then(|m| m.faces.first())
                .and_then(|f| scene.palette.get(f.material))
                .map(|e| e.color)
                .unwrap_or(Rgba8::rgb(225, 226, 235));
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let params = crate::mesh::PaintSpot3DParams {
                center: *center,
                radius: *radius,
                color: *color,
                brush_normal: *brush_normal,
                camera_pos: *camera_pos,
                falloff: *falloff,
                hardness: *hardness,
                opacity: *opacity,
            };
            if let Some(layer_idx) = mesh.active_paint_layer_index() {
                let layer_id = mesh.paint_layers[layer_idx].id;
                let mut tex = std::mem::replace(
                    &mut mesh.paint_layers[layer_idx].texture,
                    MeshTexture {
                        width: 0,
                        height: 0,
                        rgba: Vec::new(),
                    },
                );
                let previous_pixels = crate::mesh::paint_mesh_spot_3d(mesh, &mut tex, &params);
                mesh.paint_layers[layer_idx].texture = tex;
                mesh.recomposite_paint_layers();
                UndoDelta::RestoreMeshPaintLayerPixels {
                    node_id: *node_id,
                    layer_id,
                    previous_pixels,
                }
            } else {
                let was_none = mesh.texture.is_none();
                let mut tex = mesh.texture.take().unwrap_or_else(|| {
                    MeshTexture::solid(DEFAULT_MESH_TEX_SIZE, DEFAULT_MESH_TEX_SIZE, base_color)
                });
                let previous_pixels = crate::mesh::paint_mesh_spot_3d(mesh, &mut tex, &params);
                mesh.texture = Some(tex);
                UndoDelta::RestoreMeshTexturePixels {
                    node_id: *node_id,
                    was_none,
                    previous_pixels,
                }
            }
        }
        Command::PaintMeshLine {
            node_id,
            uv_start,
            uv_end,
            width_px,
            color,
        } => {
            let base_color = scene
                .lowpoly_meshes
                .get(node_id)
                .and_then(|m| m.faces.first())
                .and_then(|f| scene.palette.get(f.material))
                .map(|e| e.color)
                .unwrap_or(Rgba8::rgb(225, 226, 235));
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            if let Some(layer_idx) = mesh.active_paint_layer_index() {
                let layer_id = mesh.paint_layers[layer_idx].id;
                let previous_pixels = mesh.paint_layers[layer_idx]
                    .texture
                    .paint_line(*uv_start, *uv_end, *width_px, *color);
                mesh.recomposite_paint_layers();
                UndoDelta::RestoreMeshPaintLayerPixels {
                    node_id: *node_id,
                    layer_id,
                    previous_pixels,
                }
            } else {
                let was_none = mesh.texture.is_none();
                let tex = mesh.texture.get_or_insert_with(|| {
                    MeshTexture::solid(DEFAULT_MESH_TEX_SIZE, DEFAULT_MESH_TEX_SIZE, base_color)
                });
                let previous_pixels = tex.paint_line(*uv_start, *uv_end, *width_px, *color);
                UndoDelta::RestoreMeshTexturePixels {
                    node_id: *node_id,
                    was_none,
                    previous_pixels,
                }
            }
        }
        Command::PaintMeshRect {
            node_id,
            uv_min,
            uv_max,
            color,
        } => {
            let base_color = scene
                .lowpoly_meshes
                .get(node_id)
                .and_then(|m| m.faces.first())
                .and_then(|f| scene.palette.get(f.material))
                .map(|e| e.color)
                .unwrap_or(Rgba8::rgb(225, 226, 235));
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            if let Some(layer_idx) = mesh.active_paint_layer_index() {
                let layer_id = mesh.paint_layers[layer_idx].id;
                let previous_pixels = mesh.paint_layers[layer_idx]
                    .texture
                    .paint_rect(*uv_min, *uv_max, *color);
                mesh.recomposite_paint_layers();
                UndoDelta::RestoreMeshPaintLayerPixels {
                    node_id: *node_id,
                    layer_id,
                    previous_pixels,
                }
            } else {
                let was_none = mesh.texture.is_none();
                let tex = mesh.texture.get_or_insert_with(|| {
                    MeshTexture::solid(DEFAULT_MESH_TEX_SIZE, DEFAULT_MESH_TEX_SIZE, base_color)
                });
                let previous_pixels = tex.paint_rect(*uv_min, *uv_max, *color);
                UndoDelta::RestoreMeshTexturePixels {
                    node_id: *node_id,
                    was_none,
                    previous_pixels,
                }
            }
        }
        Command::ProjectMeshUvs { node_id, mode } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::project_uvs(&current, *mode)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::AutoUnwrapMesh { node_id, params } => {
            let mesh_arc = scene
                .lowpoly_meshes
                .get_mut(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            let previous = Arc::clone(mesh_arc);
            let mut next = (**mesh_arc).clone();
            let _ = mesh_ops::auto_unwrap_mesh(&mut next, params)?;
            *mesh_arc = Arc::new(next);
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: previous,
            }
        }
        Command::SubdivideMeshFace { node_id, face_id } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let next = mesh_ops::subdivide_face(&current, *face_id)?;
            scene.lowpoly_meshes.insert(*node_id, Arc::new(next));
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: current,
            }
        }
        Command::FillMeshTexture { node_id, color } => {
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            if let Some(layer_idx) = mesh.active_paint_layer_index() {
                let previous_layers = mesh.paint_layers.clone();
                let previous_active = mesh.active_paint_layer;
                let previous_texture = mesh.texture.as_ref().map(MeshTexture::share);
                mesh.paint_layers[layer_idx].texture.fill(*color);
                mesh.recomposite_paint_layers();
                UndoDelta::RestoreMeshPaintLayers {
                    node_id: *node_id,
                    previous_layers,
                    previous_active,
                    previous_texture,
                }
            } else {
                let previous = mesh.texture.as_ref().map(MeshTexture::share);
                match &mut mesh.texture {
                    Some(tex) => tex.fill(*color),
                    None => {
                        mesh.texture = Some(MeshTexture::solid(
                            DEFAULT_MESH_TEX_SIZE,
                            DEFAULT_MESH_TEX_SIZE,
                            *color,
                        ));
                    }
                }
                UndoDelta::RestoreMeshTextureFull {
                    node_id: *node_id,
                    previous,
                }
            }
        }
        Command::SetMeshTexture { node_id, texture } => {
            if let Some(tex) = texture {
                let expected = (tex.width as usize)
                    .checked_mul(tex.height as usize)
                    .and_then(|px| px.checked_mul(4));
                if tex.width == 0
                    || tex.height == 0
                    || tex.width > crate::mesh::MAX_MESH_TEX_SIZE
                    || tex.height > crate::mesh::MAX_MESH_TEX_SIZE
                    || expected != Some(tex.rgba.len())
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            if !mesh.paint_layers.is_empty() {
                let previous_layers = std::mem::take(&mut mesh.paint_layers);
                let previous_active = mesh.active_paint_layer.take();
                let previous_texture = mesh.texture.as_ref().map(MeshTexture::share);
                mesh.texture = texture.clone();
                UndoDelta::RestoreMeshPaintLayers {
                    node_id: *node_id,
                    previous_layers,
                    previous_active,
                    previous_texture,
                }
            } else {
                let previous = mesh.texture.as_ref().map(MeshTexture::share);
                mesh.texture = texture.clone();
                UndoDelta::RestoreMeshTextureFull {
                    node_id: *node_id,
                    previous,
                }
            }
        }
        Command::SetMeshNormalMap {
            node_id,
            normal_map,
        } => {
            if let Some(tex) = normal_map {
                let expected = (tex.width as usize)
                    .checked_mul(tex.height as usize)
                    .and_then(|px| px.checked_mul(4));
                if tex.width == 0
                    || tex.height == 0
                    || tex.width > crate::mesh::MAX_MESH_TEX_SIZE
                    || tex.height > crate::mesh::MAX_MESH_TEX_SIZE
                    || expected != Some(tex.rgba.len())
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let previous = mesh.normal_map.as_ref().map(MeshTexture::share);
            mesh.normal_map = normal_map.clone();
            UndoDelta::RestoreMeshNormalMap {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetMeshNprSlot {
            node_id,
            slot,
            texture,
        } => {
            if let Some(tex) = texture {
                let expected = (tex.width as usize)
                    .checked_mul(tex.height as usize)
                    .and_then(|px| px.checked_mul(4));
                if tex.width == 0
                    || tex.height == 0
                    || tex.width > crate::mesh::MAX_MESH_TEX_SIZE
                    || tex.height > crate::mesh::MAX_MESH_TEX_SIZE
                    || expected != Some(tex.rgba.len())
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let target_field = match slot {
                crate::mesh::NprTextureSlot::MatCap => &mut mesh.matcap_map,
                crate::mesh::NprTextureSlot::FaceSdf => &mut mesh.face_sdf_map,
                crate::mesh::NprTextureSlot::HatchingRamp => &mut mesh.hatching_ramp_map,
            };
            let previous = target_field.as_ref().map(MeshTexture::share);
            *target_field = texture.clone();
            UndoDelta::RestoreMeshNprSlot {
                node_id: *node_id,
                slot: *slot,
                previous,
            }
        }
        Command::SetMeshUvSeams {
            node_id,
            edges,
            replace,
            unwrap,
        } => {
            let mesh_arc = scene
                .lowpoly_meshes
                .get_mut(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            let v_count = mesh_arc.vertices.len();
            for &(a, b) in edges {
                if a >= v_count || b >= v_count || a == b {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = Arc::clone(mesh_arc);
            let mesh = LowPolyMesh::cow_mut(mesh_arc);
            if *replace {
                mesh.uv_seams.clear();
            }
            for &(a, b) in edges {
                let c = crate::mesh::canonical_edge(a, b);
                if !mesh.uv_seams.contains(&c) {
                    mesh.uv_seams.push(c);
                }
            }
            mesh.uv_seams.sort_unstable();
            mesh.uv_seams.dedup();
            if *unwrap {
                let _ = crate::mesh::unwrap_with_uv_seams(mesh, 0.01);
            }
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: previous,
            }
        }
        Command::NormalizeMeshTexelDensity {
            node_id,
            texture_size,
            target_px_per_unit,
            padding_uv,
        } => {
            if !padding_uv.is_finite()
                || target_px_per_unit.is_some_and(|t| !t.is_finite() || t <= 0.0)
            {
                return Err(CoreError::OutOfBounds);
            }
            let mesh_arc = scene
                .lowpoly_meshes
                .get_mut(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            let previous = Arc::clone(mesh_arc);
            let mesh = LowPolyMesh::cow_mut(mesh_arc);
            let _ = crate::mesh::normalize_texel_density(
                mesh,
                *texture_size,
                *target_px_per_unit,
                *padding_uv,
            );
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: previous,
            }
        }
        Command::SculptMeshStroke { node_id, params } => {
            if !params.radius.is_finite()
                || params.radius <= 0.0
                || !params.strength.is_finite()
                || !params.center.iter().all(|c| c.is_finite())
                || !params.normal.iter().all(|c| c.is_finite())
                || !params.drag_delta.iter().all(|c| c.is_finite())
            {
                return Err(CoreError::OutOfBounds);
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let previous = crate::mesh::apply_sculpt_stroke(mesh, *params);
            UndoDelta::RestoreMeshVertexPositions {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetMeshAoMap { node_id, ao_map } => {
            if let Some(tex) = ao_map {
                let expected = (tex.width as usize)
                    .checked_mul(tex.height as usize)
                    .and_then(|px| px.checked_mul(4));
                if tex.width == 0
                    || tex.height == 0
                    || tex.width > crate::mesh::MAX_MESH_TEX_SIZE
                    || tex.height > crate::mesh::MAX_MESH_TEX_SIZE
                    || expected != Some(tex.rgba.len())
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let previous = mesh.ao_map.as_ref().map(MeshTexture::share);
            mesh.ao_map = ao_map.clone();
            UndoDelta::RestoreMeshAoMap {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetMeshRoughnessMap {
            node_id,
            roughness_map,
        } => {
            if let Some(tex) = roughness_map {
                let expected = (tex.width as usize)
                    .checked_mul(tex.height as usize)
                    .and_then(|px| px.checked_mul(4));
                if tex.width == 0
                    || tex.height == 0
                    || tex.width > crate::mesh::MAX_MESH_TEX_SIZE
                    || tex.height > crate::mesh::MAX_MESH_TEX_SIZE
                    || expected != Some(tex.rgba.len())
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let previous = mesh.roughness_map.as_ref().map(MeshTexture::share);
            mesh.roughness_map = roughness_map.clone();
            UndoDelta::RestoreMeshRoughnessMap {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetMeshLightmap { node_id, lightmap } => {
            if let Some(tex) = lightmap {
                let expected = (tex.width as usize)
                    .checked_mul(tex.height as usize)
                    .and_then(|px| px.checked_mul(4));
                if tex.width == 0
                    || tex.height == 0
                    || tex.width > crate::mesh::MAX_MESH_TEX_SIZE
                    || tex.height > crate::mesh::MAX_MESH_TEX_SIZE
                    || expected != Some(tex.rgba.len())
                {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let previous = mesh.lightmap.as_ref().map(MeshTexture::share);
            mesh.lightmap = lightmap.clone();
            UndoDelta::RestoreMeshLightmap {
                node_id: *node_id,
                previous,
            }
        }
        Command::AddMeshPaintLayer {
            node_id,
            name,
            opacity,
            fill_color,
        } => {
            if !opacity.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let palette_snapshot = scene.palette.clone();
            let base_color = scene
                .lowpoly_meshes
                .get(node_id)
                .and_then(|m| m.faces.first())
                .and_then(|f| palette_snapshot.get(f.material))
                .map(|e| e.color)
                .unwrap_or(Rgba8::rgb(225, 226, 235));
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let added_slots = if mesh.paint_layers.is_empty() { 2 } else { 1 };
            if mesh.paint_layers.len().saturating_add(added_slots)
                > crate::mesh::layer::MAX_PAINT_LAYERS
            {
                return Err(CoreError::OutOfBounds);
            }
            let previous_layers = mesh.paint_layers.clone();
            let previous_active = mesh.active_paint_layer;
            let previous_texture = mesh.texture.as_ref().map(MeshTexture::share);

            let (w, h) = mesh
                .paint_layers
                .first()
                .map(|l| (l.texture.width, l.texture.height))
                .or_else(|| mesh.texture.as_ref().map(|t| (t.width, t.height)))
                .unwrap_or((DEFAULT_MESH_TEX_SIZE, DEFAULT_MESH_TEX_SIZE));

            if mesh.paint_layers.is_empty() {
                let base_tex = if let Some(existing) = mesh.texture.clone() {
                    existing
                } else {
                    let has_multi_mat = mesh.faces.first().is_some_and(|first| {
                        mesh.faces.iter().any(|f| f.material != first.material)
                    });
                    let mut tex = MeshTexture::solid(w, h, base_color);
                    if has_multi_mat {
                        // Preserve per-face palette colors when bootstrapping Base on a multi-material mesh.
                        let tri = mesh.to_triangulated_flat();
                        let wf = w as f32;
                        let hf = h as f32;
                        let max_x = (w - 1) as i32;
                        let max_y = (h - 1) as i32;
                        let edge = |ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32| {
                            (cx - ax) * (by - ay) - (cy - ay) * (bx - ax)
                        };
                        for chunk in tri.indices.as_chunks::<3>().0 {
                            let (Some(v0), Some(v1), Some(v2)) = (
                                tri.vertices.get(chunk[0] as usize),
                                tri.vertices.get(chunk[1] as usize),
                                tri.vertices.get(chunk[2] as usize),
                            ) else {
                                continue;
                            };
                            let col = palette_snapshot
                                .get(v0.palette_index)
                                .map(|e| e.color)
                                .unwrap_or(base_color);
                            let [u0, v0y] = v0.uv;
                            let [u1, v1y] = v1.uv;
                            let [u2, v2y] = v2.uv;
                            let area = edge(u0, v0y, u1, v1y, u2, v2y);
                            if !area.is_finite() || area.abs() < 1e-10 {
                                continue;
                            }
                            let inv_a = 1.0 / area;
                            let min_px = ((u0.min(u1).min(u2).clamp(0.0, 1.0) * wf).floor() as i32)
                                .clamp(0, max_x);
                            let max_px = ((u0.max(u1).max(u2).clamp(0.0, 1.0) * wf).ceil() as i32)
                                .clamp(0, max_x);
                            let min_py = ((v0y.min(v1y).min(v2y).clamp(0.0, 1.0) * hf).floor()
                                as i32)
                                .clamp(0, max_y);
                            let max_py = ((v0y.max(v1y).max(v2y).clamp(0.0, 1.0) * hf).ceil()
                                as i32)
                                .clamp(0, max_y);
                            for py in min_py..=max_py {
                                let tv = (py as f32 + 0.5) / hf;
                                for px in min_px..=max_px {
                                    let tu = (px as f32 + 0.5) / wf;
                                    let w0 = edge(u1, v1y, u2, v2y, tu, tv) * inv_a;
                                    let w1 = edge(u2, v2y, u0, v0y, tu, tv) * inv_a;
                                    let w2 = 1.0 - w0 - w1;
                                    if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                                        let off =
                                            ((py as usize) * (w as usize) + (px as usize)) * 4;
                                        if off + 4 <= tex.rgba.len() {
                                            tex.rgba[off..off + 4]
                                                .copy_from_slice(&[col.r, col.g, col.b, col.a]);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    tex
                };
                mesh.paint_layers
                    .push(MeshPaintLayer::new(1, "Base", 1.0, base_tex));
            }

            let new_id = mesh.next_paint_layer_id();
            let fill = fill_color.unwrap_or(Rgba8::rgba(0, 0, 0, 0));
            let layer_tex = MeshTexture::solid(w, h, fill);
            let label = if name.trim().is_empty() {
                format!("Layer {new_id}")
            } else {
                name.trim().to_string()
            };
            mesh.paint_layers
                .push(MeshPaintLayer::new(new_id, label, *opacity, layer_tex));
            mesh.active_paint_layer = Some(new_id);
            mesh.recomposite_paint_layers();

            UndoDelta::RestoreMeshPaintLayers {
                node_id: *node_id,
                previous_layers,
                previous_active,
                previous_texture,
            }
        }
        Command::SetMeshPaintLayer {
            node_id,
            layer_id,
            name,
            visible,
            opacity,
            set_active,
        } => {
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let Some(pos) = mesh.paint_layers.iter().position(|l| l.id == *layer_id) else {
                return Err(CoreError::OutOfBounds);
            };
            if let Some(op) = opacity {
                if !op.is_finite() {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous_layers = mesh.paint_layers.clone();
            let previous_active = mesh.active_paint_layer;
            let previous_texture = mesh.texture.as_ref().map(MeshTexture::share);

            if let Some(n) = name {
                if !n.trim().is_empty() {
                    mesh.paint_layers[pos].name = n.trim().to_string();
                }
            }
            if let Some(v) = visible {
                mesh.paint_layers[pos].visible = *v;
            }
            if let Some(op) = opacity {
                mesh.paint_layers[pos].opacity = op.clamp(0.0, 1.0);
            }
            if *set_active {
                mesh.active_paint_layer = Some(*layer_id);
            }
            mesh.recomposite_paint_layers();

            UndoDelta::RestoreMeshPaintLayers {
                node_id: *node_id,
                previous_layers,
                previous_active,
                previous_texture,
            }
        }
        Command::DeleteMeshPaintLayer { node_id, layer_id } => {
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let Some(pos) = mesh.paint_layers.iter().position(|l| l.id == *layer_id) else {
                return Err(CoreError::OutOfBounds);
            };
            let previous_layers = mesh.paint_layers.clone();
            let previous_active = mesh.active_paint_layer;
            let previous_texture = mesh.texture.as_ref().map(MeshTexture::share);

            mesh.paint_layers.remove(pos);
            if mesh.active_paint_layer == Some(*layer_id) {
                mesh.active_paint_layer = mesh.paint_layers.last().map(|l| l.id);
            }
            if mesh.paint_layers.is_empty() {
                mesh.texture = None;
            } else {
                mesh.recomposite_paint_layers();
            }

            UndoDelta::RestoreMeshPaintLayers {
                node_id: *node_id,
                previous_layers,
                previous_active,
                previous_texture,
            }
        }
        Command::SetMeshVertexColors { node_id, updates } => {
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            for &(vid, rgba) in updates {
                if vid >= mesh.vertices.len() || rgba.iter().any(|c| !c.is_finite()) {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = mesh.vertex_colors.clone();
            for &(vid, rgba) in updates {
                mesh.vertex_colors.insert(
                    vid,
                    [
                        rgba[0].clamp(0.0, 1.0),
                        rgba[1].clamp(0.0, 1.0),
                        rgba[2].clamp(0.0, 1.0),
                        rgba[3].clamp(0.0, 1.0),
                    ],
                );
            }
            UndoDelta::RestoreMeshVertexColors {
                node_id: *node_id,
                previous,
            }
        }
        Command::ClearMeshVertexColors { node_id } => {
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let previous = std::mem::take(&mut mesh.vertex_colors);
            UndoDelta::RestoreMeshVertexColors {
                node_id: *node_id,
                previous,
            }
        }
        Command::PaintMeshGradient { node_id, params } => {
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let next_colors = crate::mesh::paint_mesh_gradient(mesh, params)?;
            let previous = std::mem::replace(&mut mesh.vertex_colors, next_colors);
            UndoDelta::RestoreMeshVertexColors {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetMeshProxyNormals {
            node_id,
            normals,
            clear,
        } => {
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            for &(vid, n) in normals {
                if vid >= mesh.vertices.len() || !n.is_finite() || n.length_squared() < 1e-8 {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = mesh.proxy_normals.clone();
            if *clear {
                mesh.proxy_normals.clear();
            }
            for &(vid, n) in normals {
                mesh.proxy_normals.insert(vid, n.normalize());
            }
            UndoDelta::RestoreMeshProxyNormals {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetMeshCreaseEdges { node_id, edges } => {
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            for &(a, b) in edges {
                if a >= mesh.vertices.len() || b >= mesh.vertices.len() || a == b {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let previous = mesh.crease_edges.clone();
            mesh.crease_edges = edges.clone();
            UndoDelta::RestoreMeshCreaseEdges {
                node_id: *node_id,
                previous,
            }
        }
        Command::ClearMeshTexture {
            node_id,
            clear_color,
            clear_normal,
        } => {
            if !clear_color && !clear_normal {
                return Err(CoreError::OutOfBounds);
            }
            let mesh = LowPolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            let mut deltas = Vec::with_capacity(2);
            if *clear_color {
                if !mesh.paint_layers.is_empty() {
                    let previous_layers = std::mem::take(&mut mesh.paint_layers);
                    let previous_active = mesh.active_paint_layer.take();
                    let previous_texture = mesh.texture.take().map(Arc::new);
                    deltas.push(UndoDelta::RestoreMeshPaintLayers {
                        node_id: *node_id,
                        previous_layers,
                        previous_active,
                        previous_texture,
                    });
                } else {
                    let previous = mesh.texture.take().map(Arc::new);
                    deltas.push(UndoDelta::RestoreMeshTextureFull {
                        node_id: *node_id,
                        previous,
                    });
                }
            }
            if *clear_normal {
                let previous = mesh.normal_map.take().map(Arc::new);
                deltas.push(UndoDelta::RestoreMeshNormalMap {
                    node_id: *node_id,
                    previous,
                });
            }
            let mut iter = deltas.into_iter();
            match (iter.next(), iter.next()) {
                (Some(one), None) => one,
                (Some(a), Some(b)) => UndoDelta::Transaction(vec![a, b]),
                _ => return Err(CoreError::OutOfBounds),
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
        Command::BakeProceduralRibbon { params } => {
            let points = crate::mesh::sample_trajectory_points(scene, params)?;
            let mesh = crate::mesh::generate_ribbon_mesh(
                &points,
                params.width_start,
                params.width_end,
                params.material,
            )?;
            let (id, previous_selection) = if params.name.trim().is_empty() {
                let id = scene.allocate_node_id();
                let previous_selection = scene.selected_node;
                scene.nodes.insert(
                    id,
                    SceneNode {
                        id,
                        name: format!("Ribbon_{}", id.0),
                        kind: NodeKind::LowPolyMesh,
                        visible: true,
                        parent: None,
                        transform: Transform::default(),
                    },
                );
                scene.selected_node = Some(id);
                (id, previous_selection)
            } else {
                insert_validated_scene_node(
                    scene,
                    &params.name,
                    NodeKind::LowPolyMesh,
                    None,
                    Transform::default(),
                )?
            };
            scene.lowpoly_meshes.insert(id, Arc::new(mesh));
            scene.selected_node = Some(id);
            if params.bake_visibility_track {
                let previous_rig = scene.character_rig.clone();
                if let Some(rig) = scene.character_rig.as_mut() {
                    if let Some(clip) = rig.animations.get_mut(params.clip_index) {
                        let track = crate::mesh::build_ribbon_visibility_track(
                            id,
                            params.start_time,
                            params.end_time,
                        );
                        clip.visibility_tracks.retain(|t| t.node != id);
                        clip.visibility_tracks.push(track);
                    }
                }
                UndoDelta::Transaction(vec![
                    UndoDelta::RemoveNode {
                        id,
                        previous_selection,
                    },
                    UndoDelta::RestoreCharacterRig(previous_rig),
                ])
            } else {
                UndoDelta::RemoveNode {
                    id,
                    previous_selection,
                }
            }
        }
        Command::CleanupMesh {
            node_id,
            weld_epsilon,
        } => {
            let mesh_arc = scene
                .lowpoly_meshes
                .get_mut(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            let previous = Arc::clone(mesh_arc);
            crate::mesh::cleanup_mesh(LowPolyMesh::cow_mut(mesh_arc), *weld_epsilon);
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: previous,
            }
        }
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
        Command::CreateBillboardMesh {
            name,
            params,
            transform,
        } => {
            if !transform.translation.is_finite()
                || !transform.scale.is_finite()
                || !transform.rotation.is_finite()
            {
                return Err(CoreError::OutOfBounds);
            }
            let base_color = scene
                .palette
                .get(params.material)
                .map(|e| e.color)
                .unwrap_or(Rgba8::rgb(235, 240, 248));
            let mesh = mesh_ops::create_billboard_mesh(params, base_color)?;
            let (id, previous_selection) =
                insert_validated_scene_node(scene, name, NodeKind::LowPolyMesh, None, *transform)?;
            scene.lowpoly_meshes.insert(id, Arc::new(mesh));
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        _ => return Err(CoreError::OutOfBounds),
    };
    super::bump_mesh_versions_for_delta(&delta, scene);
    super::bump_generation_counters_for_delta(&delta, scene);
    scene.mark_command_revision();
    Ok(delta)
}
