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
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
