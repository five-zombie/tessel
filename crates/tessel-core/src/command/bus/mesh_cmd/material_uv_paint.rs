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
                thin_walled: material.thin_walled,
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
        Command::FillMeshTexture { node_id, color } => {
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
                scene
                    .lowpoly_meshes
                    .get_mut(node_id)
                    .ok_or(CoreError::LowPolyMeshNotFound(*node_id))?,
            );
            if !mesh.paint_layers.is_empty() {
                let previous_layers = mesh.paint_layers.clone();
                let previous_active = mesh.active_paint_layer;
                let previous_texture = mesh.texture.as_ref().map(MeshTexture::share);
                if let Some(new_tex) = texture {
                    if let Some(layer_idx) = mesh.active_paint_layer_index() {
                        mesh.paint_layers[layer_idx].texture = new_tex.clone();
                        mesh.recomposite_paint_layers();
                    } else {
                        mesh.texture = Some(new_tex.clone());
                    }
                } else {
                    mesh.paint_layers.clear();
                    mesh.active_paint_layer = None;
                    mesh.texture = None;
                }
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(mesh_arc);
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
            let mesh = PolyMesh::cow_mut(mesh_arc);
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
                let nearest_visible = mesh
                    .paint_layers
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.visible)
                    .min_by_key(|(idx, _)| {
                        let dist = if *idx < pos {
                            pos - *idx
                        } else {
                            (*idx - pos) + 1
                        };
                        (dist, *idx >= pos)
                    })
                    .map(|(_, l)| l.id);
                mesh.active_paint_layer = nearest_visible.or_else(|| {
                    let fallback_idx = pos
                        .saturating_sub(1)
                        .min(mesh.paint_layers.len().saturating_sub(1));
                    mesh.paint_layers.get(fallback_idx).map(|l| l.id)
                });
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
            let mesh = PolyMesh::cow_mut(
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
        _ => return Ok(None),
    };
    Ok(Some(delta))
}
