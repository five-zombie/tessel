#![allow(unused_imports, unused_variables)]
use super::{validate_parent_depth, validate_transform_finite};
use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::command::bus::insert_validated_scene_node;
use crate::command::bus::{Command, UndoDelta};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, LowPolyMesh, MeshMaterial, MeshPaintLayer, MeshTexture, PrimitiveKind,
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
        Command::SetLightDirection { azimuth, elevation } => {
            if !azimuth.is_finite() || !elevation.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let prev_az = scene.light_azimuth;
            let prev_el = scene.light_elevation;
            scene.light_azimuth = *azimuth;
            scene.light_elevation = elevation.clamp(0.05, 1.52);
            UndoDelta::RestoreLightDirection {
                azimuth: prev_az,
                elevation: prev_el,
            }
        }
        Command::SetShadingMode(mode) => {
            let prev = scene.shading_mode;
            scene.shading_mode = *mode;
            UndoDelta::RestoreShadingMode(prev)
        }
        Command::SetDraftMode(enabled) => {
            let prev = scene.draft_mode;
            scene.draft_mode = *enabled;
            UndoDelta::RestoreDraftMode(prev)
        }
        Command::SetLookDevPreset { preset } => {
            let prev = scene.lookdev_preset;
            scene.lookdev_preset = *preset;
            UndoDelta::RestoreLookDevPreset(prev)
        }
        Command::SaveCameraBookmark { bookmark } => {
            if bookmark.name.trim().is_empty()
                || !bookmark.target.iter().all(|v| v.is_finite())
                || !bookmark.yaw.is_finite()
                || !bookmark.pitch.is_finite()
                || !bookmark.distance.is_finite()
                || bookmark.distance <= 0.0
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.camera_bookmarks.clone();
            if let Some(existing) = scene
                .camera_bookmarks
                .iter_mut()
                .find(|b| b.name == bookmark.name)
            {
                *existing = bookmark.clone();
            } else {
                scene.camera_bookmarks.push(bookmark.clone());
            }
            UndoDelta::RestoreCameraBookmarks(prev)
        }
        Command::DeleteCameraBookmark { index } => {
            if *index >= scene.camera_bookmarks.len() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.camera_bookmarks.clone();
            scene.camera_bookmarks.remove(*index);
            UndoDelta::RestoreCameraBookmarks(prev)
        }
        Command::AddReferenceImagePlane { plane } => {
            if plane.name.trim().is_empty()
                || plane.path.trim().is_empty()
                || plane.path.contains('\0')
                || plane.path.split(['/', '\\']).any(|seg| seg == "..")
                || scene.reference_planes.len() >= crate::scene::MAX_REFERENCE_IMAGE_PLANES
                || !plane.position.iter().all(|v| v.is_finite())
                || !plane.size.iter().all(|v| v.is_finite() && *v > 0.0)
                || !plane.opacity.is_finite()
                || !(0.0..=1.0).contains(&plane.opacity)
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.reference_planes.clone();
            scene.reference_planes.push(plane.clone());
            UndoDelta::RestoreReferencePlanes(prev)
        }
        Command::RemoveReferenceImagePlane { index } => {
            if *index >= scene.reference_planes.len() {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.reference_planes.clone();
            scene.reference_planes.remove(*index);
            UndoDelta::RestoreReferencePlanes(prev)
        }
        Command::SetNprLookParams { params } => {
            if !params.hatching_strength.is_finite()
                || !(0.0..=1.0).contains(&params.hatching_strength)
                || !params.bloom_strength.is_finite()
                || !(0.0..=2.0).contains(&params.bloom_strength)
                || (params.msaa_samples != 1 && params.msaa_samples != 4)
            {
                return Err(CoreError::OutOfBounds);
            }
            let prev = scene.npr_look;
            let prev_pp = scene.post_process;
            scene.npr_look = *params;
            if params.bloom_strength > 0.0 {
                scene.post_process.bloom_enabled = true;
                scene.post_process.bloom_intensity = params.bloom_strength;
            } else if prev.bloom_strength > 0.0 {
                scene.post_process.bloom_enabled = false;
            }
            UndoDelta::RestoreNprLookParams {
                previous: prev,
                previous_post_process: prev_pp,
            }
        }
        Command::SetPostProcess(settings) => {
            let validated = settings.validated()?;
            let previous = scene.post_process;
            let previous_npr_bloom = scene.npr_look.bloom_strength;
            scene.post_process = validated;
            scene.npr_look.bloom_strength = if validated.bloom_enabled {
                validated.bloom_intensity.clamp(0.0, 2.0)
            } else {
                0.0
            };
            UndoDelta::RestorePostProcess {
                previous,
                previous_npr_bloom,
            }
        }
        Command::SetSumieSettings(settings) => {
            let validated = settings.validated()?;
            let previous = scene.sumie;
            scene.sumie = validated;
            UndoDelta::RestoreSumieSettings(previous)
        }
        Command::SetEnvironmentSettings(settings) => {
            let validated = settings.validated()?;
            let previous = scene.environment;
            scene.environment = validated;
            UndoDelta::RestoreEnvironmentSettings(previous)
        }
        Command::SetLightingSettings(settings) => {
            let validated = settings.validated()?;
            let previous = scene.lighting;
            scene.lighting = validated;
            UndoDelta::RestoreLightingSettings(previous)
        }
        Command::AddLightNode {
            name,
            light,
            transform,
            parent,
        } => {
            if scene.scene_lights.len() >= crate::scene::MAX_SCENE_LIGHT_NODES {
                return Err(CoreError::OutOfBounds);
            }
            validate_transform_finite(transform)?;
            let validated_light = light.validated()?;
            if let Some(pid) = *parent {
                if !scene.nodes.contains_key(&pid) {
                    return Err(CoreError::NodeNotFound(pid));
                }
                let _ = validate_parent_depth(scene, pid, None)?;
            }
            let mut sanitized_transform = *transform;
            sanitized_transform.rotation =
                crate::character::safe_quat_normalize(sanitized_transform.rotation);
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::Light,
                *parent,
                sanitized_transform,
            )?;
            scene.scene_lights.insert(id, validated_light);
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::UpdateLightNode { node_id, light } => {
            let validated_light = light.validated()?;
            let Some(existing) = scene.scene_lights.get_mut(node_id) else {
                if scene.nodes.contains_key(node_id) {
                    return Err(CoreError::LightNotFound(*node_id));
                }
                return Err(CoreError::NodeNotFound(*node_id));
            };
            let previous = *existing;
            *existing = validated_light;
            UndoDelta::RestoreLightNode {
                node_id: *node_id,
                previous,
            }
        }
        Command::AddDecalNode {
            name,
            decal,
            transform,
            parent,
        } => {
            if scene.decals.len() >= crate::scene::MAX_SCENE_DECAL_NODES {
                return Err(CoreError::OutOfBounds);
            }
            validate_transform_finite(transform)?;
            let validated_decal = decal.clone().validated()?;
            if let Some(pid) = *parent {
                if !scene.nodes.contains_key(&pid) {
                    return Err(CoreError::NodeNotFound(pid));
                }
                let _ = validate_parent_depth(scene, pid, None)?;
            }
            let mut sanitized_transform = *transform;
            sanitized_transform.rotation =
                crate::character::safe_quat_normalize(sanitized_transform.rotation);
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::Decal,
                *parent,
                sanitized_transform,
            )?;
            scene.decals.insert(id, validated_decal);
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::UpdateDecalNode { node_id, decal } => {
            let validated_decal = decal.clone().validated()?;
            let Some(existing) = scene.decals.get_mut(node_id) else {
                if scene.nodes.contains_key(node_id) {
                    return Err(CoreError::DecalNotFound(*node_id));
                }
                return Err(CoreError::NodeNotFound(*node_id));
            };
            let previous = std::mem::replace(existing, validated_decal);
            UndoDelta::RestoreDecalNode {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetDecalTexture {
            texture_id,
            texture,
            normal_map,
        } => {
            let trimmed = texture_id.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > crate::scene::MAX_DECAL_TEXTURE_ID_LEN
                || trimmed.chars().any(char::is_control)
            {
                return Err(CoreError::OutOfBounds);
            }
            for opt_tex in [texture.as_ref(), normal_map.as_ref()]
                .into_iter()
                .flatten()
            {
                if opt_tex.width == 0
                    || opt_tex.height == 0
                    || opt_tex.width > crate::mesh::MAX_MESH_TEX_SIZE
                    || opt_tex.height > crate::mesh::MAX_MESH_TEX_SIZE
                {
                    return Err(CoreError::OutOfBounds);
                }
                let expected = (opt_tex.width as usize)
                    .checked_mul(opt_tex.height as usize)
                    .and_then(|n| n.checked_mul(4))
                    .ok_or(CoreError::OutOfBounds)?;
                if opt_tex.rgba.len() != expected {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let key = trimmed.to_string();
            let previous_texture = match texture {
                Some(tex) => scene.decal_textures.insert(key.clone(), tex.clone()),
                None => scene.decal_textures.remove(&key),
            };
            let previous_normal_map = match normal_map {
                Some(nm) => scene.decal_normal_maps.insert(key.clone(), nm.clone()),
                None => scene.decal_normal_maps.remove(&key),
            };
            UndoDelta::RestoreDecalTexture {
                texture_id: key,
                previous_texture,
                previous_normal_map,
            }
        }
        Command::SetNodeMaterialOverride {
            node_id,
            override_data,
        } => {
            if !scene.nodes.contains_key(node_id) {
                return Err(CoreError::NodeNotFound(*node_id));
            }
            let validated = match override_data {
                Some(ov) => {
                    let v = ov.validated()?;
                    if v.is_identity() {
                        None
                    } else {
                        Some(v)
                    }
                }
                None => None,
            };
            let previous = match validated {
                Some(v) => scene.node_material_overrides.insert(*node_id, v),
                None => scene.node_material_overrides.remove(node_id),
            };
            UndoDelta::RestoreNodeMaterialOverride {
                node_id: *node_id,
                previous,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
