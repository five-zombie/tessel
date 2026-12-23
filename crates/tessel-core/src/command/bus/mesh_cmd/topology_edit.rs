#![allow(unused_imports, unused_variables)]
use super::{ensure_mesh_within_poly_tier, ensure_node_mesh_within_poly_tier, owning_poly_tier};
use crate::character::{BoneId, SkinBinding};
use crate::command::bus::insert_validated_scene_node;
use crate::command::bus::{Command, UndoDelta};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, MeshMaterial, MeshPaintLayer, MeshTexture, PolyMesh, PrimitiveKind,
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
        Command::RecalculateMeshNormals { node_id, inside } => {
            let current = scene
                .lowpoly_meshes
                .get(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?
                .clone();
            let (next, _) = mesh_ops::recalculate_normals(&current, *inside)?;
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
            let mut owned_sources: Vec<(NodeId, Arc<PolyMesh>, glam::Mat4)> =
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
            let mut parts: Vec<(&PolyMesh, glam::Mat4)> =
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
            let mesh = PolyMesh::cow_mut(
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
        Command::CleanupMesh {
            node_id,
            weld_epsilon,
        } => {
            let mesh_arc = scene
                .lowpoly_meshes
                .get_mut(node_id)
                .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?;
            let previous = Arc::clone(mesh_arc);
            crate::mesh::cleanup_mesh(PolyMesh::cow_mut(mesh_arc), *weld_epsilon);
            UndoDelta::RestoreLowPolyMesh {
                node_id: *node_id,
                previous_mesh: previous,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
