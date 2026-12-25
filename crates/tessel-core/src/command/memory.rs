use std::mem::size_of;

use crate::character::{AnimationClip, CharacterRig};
use crate::mesh::{MeshPaintLayer, MeshTexture, PolyMesh};
use crate::pixel::{PixelCanvas, PixelTileSnapshot};
use crate::scene::SceneState;
use crate::voxel::{VoxelVolume, CHUNK_SIZE};

const CHUNK_VOLUME: usize = CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE;

use super::bus::{Command, UndoDelta};

/// Default in-memory Undo/Redo heap byte cap (`A7`, 128 MiB).
pub const DEFAULT_MAX_HISTORY_BYTES: usize = 128 * 1024 * 1024;

/// Estimates heap memory retained by a [`MeshTexture`] in bytes.
pub fn estimate_texture_bytes(tex: &MeshTexture) -> usize {
    size_of::<MeshTexture>().saturating_add(tex.rgba.len())
}

/// Estimates heap memory retained by a [`PolyMesh`] in bytes.
pub fn estimate_mesh_bytes(mesh: &PolyMesh) -> usize {
    let mut bytes = size_of::<PolyMesh>()
        .saturating_add(mesh.vertices.len().saturating_mul(size_of::<glam::Vec3>()))
        .saturating_add(mesh.faces.len().saturating_mul(64))
        .saturating_add(mesh.skin_weights.len().saturating_mul(48))
        .saturating_add(mesh.vertex_colors.len().saturating_mul(32))
        .saturating_add(mesh.crease_edges.len().saturating_mul(16))
        .saturating_add(mesh.uv_seams.len().saturating_mul(16))
        .saturating_add(mesh.proxy_normals.len().saturating_mul(28))
        .saturating_add(mesh.modifiers.len().saturating_mul(48));

    for opt_tex in [
        &mesh.texture,
        &mesh.normal_map,
        &mesh.ao_map,
        &mesh.roughness_map,
        &mesh.lightmap,
        &mesh.matcap_map,
        &mesh.face_sdf_map,
        &mesh.hatching_ramp_map,
    ]
    .into_iter()
    .flatten()
    {
        bytes = bytes.saturating_add(estimate_texture_bytes(opt_tex));
    }

    for layer in &mesh.paint_layers {
        bytes = bytes.saturating_add(estimate_paint_layer_bytes(layer));
    }

    for morph in &mesh.morphs {
        bytes = bytes
            .saturating_add(morph.name.len())
            .saturating_add(morph.deltas.len().saturating_mul(28))
            .saturating_add(morph.normal_deltas.len().saturating_mul(28));
    }

    bytes
}

fn estimate_paint_layer_bytes(layer: &MeshPaintLayer) -> usize {
    size_of::<MeshPaintLayer>()
        .saturating_add(layer.name.len())
        .saturating_add(estimate_texture_bytes(&layer.texture))
}

/// Estimates heap memory retained by a [`VoxelVolume`] in bytes.
pub fn estimate_voxel_volume_bytes(vol: &VoxelVolume) -> usize {
    // Each allocated 16x16x16 VoxelChunk holds 4096 Option<PaletteIndex> bytes + BTreeMap overhead.
    size_of::<VoxelVolume>().saturating_add(
        vol.chunks()
            .len()
            .saturating_mul(CHUNK_VOLUME.saturating_add(64)),
    )
}

/// Estimates heap memory retained by a [`PixelCanvas`] in bytes.
pub fn estimate_pixel_canvas_bytes(canvas: &PixelCanvas) -> usize {
    let mut bytes = size_of::<PixelCanvas>();
    for frame in &canvas.frames {
        bytes = bytes.saturating_add(64);
        for layer in &frame.layers {
            bytes = bytes
                .saturating_add(layer.name.len())
                .saturating_add(layer.pixels().len().saturating_mul(2));
        }
    }
    bytes
}

fn estimate_animation_clip_bytes(clip: &AnimationClip) -> usize {
    let mut bytes = size_of::<AnimationClip>().saturating_add(clip.name.len());
    for ch in &clip.channels {
        bytes = bytes.saturating_add(ch.keyframes.len().saturating_mul(48));
    }
    for tr in &clip.morph_tracks {
        bytes = bytes
            .saturating_add(tr.target.len())
            .saturating_add(tr.keys.len().saturating_mul(16));
    }
    for tr in &clip.visibility_tracks {
        bytes = bytes.saturating_add(tr.keys.len().saturating_mul(16));
    }
    for tr in &clip.parent_switch_tracks {
        bytes = bytes.saturating_add(tr.keys.len().saturating_mul(48));
    }
    for tr in &clip.node_transform_tracks {
        bytes = bytes.saturating_add(tr.keyframes.len().saturating_mul(48));
    }
    bytes.saturating_add(clip.events.len().saturating_mul(48))
}

/// Estimates heap memory retained by a [`CharacterRig`] in bytes.
pub fn estimate_character_rig_bytes(rig: &CharacterRig) -> usize {
    let mut bytes = size_of::<CharacterRig>()
        .saturating_add(rig.bones.len().saturating_mul(128))
        .saturating_add(rig.bindings.len().saturating_mul(24))
        .saturating_add(rig.unrigged_nodes.len().saturating_mul(16))
        .saturating_add(rig.smooth_skinned_voxel_nodes.len().saturating_mul(16))
        .saturating_add(rig.node_bone_masks.len().saturating_mul(64))
        .saturating_add(rig.morph_weights.len().saturating_mul(48))
        .saturating_add(rig.node_visibility.len().saturating_mul(24))
        .saturating_add(rig.node_transform_overrides.len().saturating_mul(64))
        .saturating_add(rig.node_parent_overrides.len().saturating_mul(64))
        .saturating_add(rig.clip_layers.len().saturating_mul(32))
        .saturating_add(rig.constraints.len().saturating_mul(96))
        .saturating_add(rig.sockets.len().saturating_mul(96))
        .saturating_add(rig.bone_groups.len().saturating_mul(64))
        .saturating_add(rig.pose_library.len().saturating_mul(128));
    if let Some(scope) = rig.skin_scope.as_deref() {
        bytes = bytes
            .saturating_add(size_of::<crate::character::RigSkinScope>())
            .saturating_add(scope.explicit_skinned_nodes.len().saturating_mul(16));
        for gp in &scope.target_group_paths {
            bytes = bytes
                .saturating_add(size_of::<crate::scene::GroupPath>())
                .saturating_add(gp.as_str().len());
        }
    }
    for clip in &rig.animations {
        bytes = bytes.saturating_add(estimate_animation_clip_bytes(clip));
    }
    bytes
}

fn estimate_scene_clip_bytes(clip: &crate::scene::SceneClip) -> usize {
    let mut bytes = size_of::<crate::scene::SceneClip>().saturating_add(clip.name.len());
    for tr in &clip.node_transform_tracks {
        bytes = bytes.saturating_add(tr.keyframes.len().saturating_mul(48));
    }
    for tr in &clip.visibility_tracks {
        bytes = bytes.saturating_add(tr.keys.len().saturating_mul(16));
    }
    for tr in &clip.morph_tracks {
        bytes = bytes
            .saturating_add(tr.target.len())
            .saturating_add(tr.keys.len().saturating_mul(16));
    }
    if let Some(cam) = &clip.camera_track {
        bytes = bytes.saturating_add(cam.keys.len().saturating_mul(48));
    }
    bytes.saturating_add(clip.events.len().saturating_mul(48))
}

fn estimate_scene_animation_bytes(anim: &crate::scene::SceneAnimationState) -> usize {
    let mut bytes = size_of::<crate::scene::SceneAnimationState>()
        .saturating_add(anim.node_transform_overrides.len().saturating_mul(64))
        .saturating_add(anim.node_visibility.len().saturating_mul(24))
        .saturating_add(anim.morph_weights.len().saturating_mul(48));
    for clip in &anim.clips {
        bytes = bytes.saturating_add(estimate_scene_clip_bytes(clip));
    }
    bytes
}

/// Estimates heap memory retained by a full [`SceneState`] snapshot in bytes.
pub fn estimate_scene_state_bytes(scene: &SceneState) -> usize {
    let mut bytes = size_of::<SceneState>()
        .saturating_add(scene.nodes.len().saturating_mul(96))
        .saturating_add(scene.render_refs.len().saturating_mul(192))
        .saturating_add(scene.scene_lights.len().saturating_mul(64))
        .saturating_add(scene.decals.len().saturating_mul(96));
    for decal in scene.decals.values() {
        if let Some(tex) = &decal.custom_texture {
            bytes = bytes.saturating_add(estimate_texture_bytes(tex));
        }
        if let Some(nm) = &decal.normal_map {
            bytes = bytes.saturating_add(estimate_texture_bytes(nm));
        }
    }
    for tex in scene.decal_textures.values() {
        bytes = bytes.saturating_add(estimate_texture_bytes(tex));
    }
    for nm in scene.decal_normal_maps.values() {
        bytes = bytes.saturating_add(estimate_texture_bytes(nm));
    }
    for mesh in scene.lowpoly_meshes.values() {
        bytes = bytes.saturating_add(estimate_mesh_bytes(mesh));
    }
    for vol in scene.voxel_volumes.values() {
        bytes = bytes.saturating_add(estimate_voxel_volume_bytes(vol));
    }
    for fb in scene.voxel_flipbooks.values() {
        for frame in &fb.frames {
            bytes = bytes.saturating_add(estimate_voxel_volume_bytes(&frame.volume));
        }
    }
    for canvas in scene.pixel_canvases.values() {
        bytes = bytes.saturating_add(estimate_pixel_canvas_bytes(canvas));
    }
    if let Some(rig) = &scene.character_rig {
        bytes = bytes.saturating_add(estimate_character_rig_bytes(rig));
    }
    bytes
}

fn estimate_pixel_tiles_bytes(tiles: &[PixelTileSnapshot]) -> usize {
    tiles.iter().fold(0usize, |acc, t| {
        acc.saturating_add(size_of::<PixelTileSnapshot>())
            .saturating_add(t.rle_pixels.len().saturating_mul(8))
    })
}

/// Estimates the approximate heap footprint of an [`UndoDelta`] for byte-budget eviction (`A7`).
pub fn estimate_undo_delta_bytes(delta: &UndoDelta) -> usize {
    let base = size_of::<UndoDelta>();
    let payload = match delta {
        UndoDelta::RestoreNode {
            pixel_canvas,
            voxel_volume,
            lowpoly_mesh,
            orphaned_children,
            previous_rig,
            previous_extras,
            previous_mesh_instances,
            previous_render_refs,
            ..
        } => {
            let mut n = orphaned_children.len().saturating_mul(8);
            if let Some(c) = pixel_canvas {
                n = n.saturating_add(estimate_pixel_canvas_bytes(c));
            }
            if let Some(v) = voxel_volume {
                n = n.saturating_add(estimate_voxel_volume_bytes(v));
            }
            if let Some(m) = lowpoly_mesh {
                n = n.saturating_add(estimate_mesh_bytes(m));
            }
            if let Some(r) = previous_rig {
                n = n.saturating_add(estimate_character_rig_bytes(r));
            }
            if let Some(ext) = previous_extras {
                n = n.saturating_add(ext.len().saturating_mul(64));
            }
            if let Some(inst) = previous_mesh_instances {
                n = n.saturating_add(inst.len().saturating_mul(48));
            }
            n.saturating_add(previous_render_refs.len().saturating_mul(48))
        }
        UndoDelta::RestorePixels {
            previous_pixels, ..
        } => previous_pixels.len().saturating_mul(16),
        UndoDelta::RestorePixelTiles { tiles, .. } => estimate_pixel_tiles_bytes(tiles),
        UndoDelta::RestorePixelCanvas { previous, .. } => estimate_pixel_canvas_bytes(previous),
        UndoDelta::RestorePixelLayer { layer, .. } => size_of::<crate::pixel::PixelLayer>()
            .saturating_add(layer.name.len())
            .saturating_add(layer.pixels().len()),
        UndoDelta::RestorePixelLayerName { previous, .. } => previous.len().saturating_add(32),
        UndoDelta::RestorePixelFrame { previous, .. }
        | UndoDelta::RestoreDeletedPixelFrame {
            frame: previous, ..
        } => previous
            .layers
            .iter()
            .fold(size_of::<crate::pixel::PixelFrame>(), |acc, layer| {
                acc.saturating_add(size_of::<crate::pixel::PixelLayer>())
                    .saturating_add(layer.name.len())
                    .saturating_add(layer.pixels().len())
            }),
        UndoDelta::RestoreVoxels {
            previous_voxels, ..
        } => previous_voxels.len().saturating_mul(16),
        UndoDelta::RestoreVoxelFlipbook {
            previous_volume,
            previous_flipbook,
            ..
        } => {
            let mut n = estimate_voxel_volume_bytes(previous_volume);
            if let Some(fb) = previous_flipbook {
                for frame in &fb.frames {
                    n = n.saturating_add(estimate_voxel_volume_bytes(&frame.volume));
                }
            }
            n
        }
        UndoDelta::RevertSplitVoxelByRig {
            created_nodes,
            previous_bindings,
            ..
        } => created_nodes
            .len()
            .saturating_mul(16)
            .saturating_add(previous_bindings.len().saturating_mul(24)),
        UndoDelta::RestoreLowPolyMesh { previous_mesh, .. } => estimate_mesh_bytes(previous_mesh),
        UndoDelta::RestoreMeshTexturePixels {
            previous_pixels, ..
        }
        | UndoDelta::RestoreMeshPaintLayerPixels {
            previous_pixels, ..
        } => previous_pixels.len().saturating_mul(16),
        UndoDelta::RestoreMeshTextureFull { previous, .. }
        | UndoDelta::RestoreMeshNormalMap { previous, .. }
        | UndoDelta::RestoreMeshAoMap { previous, .. }
        | UndoDelta::RestoreMeshRoughnessMap { previous, .. }
        | UndoDelta::RestoreMeshLightmap { previous, .. }
        | UndoDelta::RestoreMeshNprSlot { previous, .. } => {
            previous.as_deref().map_or(0, estimate_texture_bytes)
        }
        UndoDelta::RestoreMeshVertexPositions { previous, .. } => previous.len().saturating_mul(24),
        UndoDelta::RestoreMeshPaintLayers {
            previous_layers,
            previous_texture,
            ..
        } => {
            let mut n = previous_texture
                .as_deref()
                .map_or(0, estimate_texture_bytes);
            for l in previous_layers {
                n = n.saturating_add(estimate_paint_layer_bytes(l));
            }
            n
        }
        UndoDelta::RestoreMeshVertexColors { previous, .. } => previous.len().saturating_mul(32),
        UndoDelta::RestoreMeshCreaseEdges { previous, .. } => previous.len().saturating_mul(16),
        UndoDelta::RestoreMeshProxyNormals { previous, .. } => previous.len().saturating_mul(28),
        UndoDelta::RestoreCharacterRig(opt) => opt.as_ref().map_or(0, estimate_character_rig_bytes),
        UndoDelta::RestoreAnimationPlayback {
            previous_bone_poses,
            previous_morph_weights,
            previous_node_visibility,
            previous_node_parent_overrides,
            previous_node_transform_overrides,
            ..
        } => previous_bone_poses
            .len()
            .saturating_mul(56)
            .saturating_add(previous_morph_weights.len().saturating_mul(48))
            .saturating_add(previous_node_visibility.len().saturating_mul(24))
            .saturating_add(previous_node_parent_overrides.len().saturating_mul(64))
            .saturating_add(previous_node_transform_overrides.len().saturating_mul(64)),
        UndoDelta::RestoreBoneRotations(v) => v.len().saturating_mul(24),
        UndoDelta::RestoreMorphDefaultWeight { previous_mesh, .. } => {
            estimate_mesh_bytes(previous_mesh)
        }
        UndoDelta::RestoreAnimationClip { previous, .. } => estimate_animation_clip_bytes(previous),
        UndoDelta::RestorePaletteRemap {
            voxel_coords,
            mesh_faces,
            pixel_cells,
            ..
        } => voxel_coords
            .len()
            .saturating_mul(24)
            .saturating_add(mesh_faces.len().saturating_mul(16))
            .saturating_add(pixel_cells.len().saturating_mul(32)),
        UndoDelta::RestorePrunedPalette(v) => v.len().saturating_mul(64),
        UndoDelta::RemovePrefabSubtree {
            inserted_ids,
            previous_palette,
            ..
        } => inserted_ids
            .len()
            .saturating_mul(8)
            .saturating_add(previous_palette.len().saturating_mul(64)),
        UndoDelta::RemoveImportedModuleGroup {
            inserted_ids,
            previous_palette,
            previous_rig,
            ..
        } => inserted_ids
            .len()
            .saturating_mul(8)
            .saturating_add(previous_palette.len().saturating_mul(64))
            .saturating_add(
                previous_rig
                    .as_deref()
                    .map_or(0, estimate_character_rig_bytes),
            ),
        UndoDelta::RestoreSceneState(scene) => estimate_scene_state_bytes(scene),
        UndoDelta::RestoreSceneAnimation(anim) => estimate_scene_animation_bytes(anim),
        UndoDelta::Transaction(deltas) => deltas.iter().fold(0usize, |acc, d| {
            acc.saturating_add(estimate_undo_delta_bytes(d))
        }),
        _ => 0,
    };
    base.saturating_add(payload)
}

/// Estimates the approximate heap footprint of a [`Command`] for byte-budget eviction (`A7`).
pub fn estimate_command_bytes(cmd: &Command) -> usize {
    let base = size_of::<Command>();
    let payload = match cmd {
        Command::ImportVoxelVolume { volume, .. } => estimate_voxel_volume_bytes(volume),
        Command::ImportLowPolyMesh { mesh, .. } | Command::ReplaceLowPolyMesh { mesh, .. } => {
            estimate_mesh_bytes(mesh)
        }
        Command::SetVoxels { edits, .. } => edits.len().saturating_mul(16),
        Command::DrawPixels { edits, .. } => edits.len().saturating_mul(16),
        Command::PastePixelClipboard { pixels, .. } => pixels.len().saturating_mul(2),
        Command::SetMeshTexture { texture, .. }
        | Command::SetMeshNormalMap {
            normal_map: texture,
            ..
        }
        | Command::SetMeshAoMap {
            ao_map: texture, ..
        }
        | Command::SetMeshRoughnessMap {
            roughness_map: texture,
            ..
        }
        | Command::SetMeshLightmap {
            lightmap: texture, ..
        }
        | Command::SetMeshNprSlot { texture, .. } => {
            texture.as_ref().map_or(0, estimate_texture_bytes)
        }
        Command::SetDecalTexture {
            texture,
            normal_map,
            ..
        } => texture
            .as_ref()
            .map_or(0, estimate_texture_bytes)
            .saturating_add(normal_map.as_ref().map_or(0, estimate_texture_bytes)),
        Command::SetCharacterRig { rig } => rig.as_ref().map_or(0, estimate_character_rig_bytes),
        Command::UpsertAnimationClip { clip, .. } | Command::ReplaceAnimationClip { clip, .. } => {
            estimate_animation_clip_bytes(clip)
        }
        Command::ReplaceSceneClip { clip, .. } => estimate_scene_clip_bytes(clip),
        Command::ReplaceSceneState(scene) => estimate_scene_state_bytes(scene),
        Command::InsertPrefabSubtree { nodes, .. } => nodes.iter().fold(0usize, |acc, n| {
            let mut e = acc.saturating_add(128);
            if let Some(m) = &n.lowpoly_mesh {
                e = e.saturating_add(estimate_mesh_bytes(m));
            }
            if let Some(v) = &n.voxel_volume {
                e = e.saturating_add(estimate_voxel_volume_bytes(v));
            }
            if let Some(c) = &n.pixel_canvas {
                e = e.saturating_add(estimate_pixel_canvas_bytes(c));
            }
            e
        }),
        Command::ImportModuleGroup { nodes, rig, .. } => {
            let nodes_bytes = nodes.iter().fold(0usize, |acc, n| {
                let mut e = acc.saturating_add(128);
                if let Some(m) = &n.lowpoly_mesh {
                    e = e.saturating_add(estimate_mesh_bytes(m));
                }
                if let Some(v) = &n.voxel_volume {
                    e = e.saturating_add(estimate_voxel_volume_bytes(v));
                }
                if let Some(c) = &n.pixel_canvas {
                    e = e.saturating_add(estimate_pixel_canvas_bytes(c));
                }
                e
            });
            nodes_bytes.saturating_add(rig.as_deref().map_or(0, estimate_character_rig_bytes))
        }
        Command::CreateInStudioChildGroup { command, .. } => estimate_command_bytes(command),
        Command::Transaction(cmds) => cmds.iter().fold(0usize, |acc, c| {
            acc.saturating_add(estimate_command_bytes(c))
        }),
        _ => 0,
    };
    base.saturating_add(payload)
}
