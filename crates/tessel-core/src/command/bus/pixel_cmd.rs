#![allow(unused_imports, unused_variables)]
use glam::Quat;
use serde::{Deserialize, Serialize};

use std::collections::BTreeSet;

use crate::character::{
    AnimationClip, Bone, BoneId, CharacterRig, ClipLayer, Keyframe, SkinBinding,
};
use crate::error::CoreError;
use crate::mesh::{
    ops as mesh_ops, FaceId, LowPolyMesh, MeshMaterial, MeshPaintLayer, MeshTexture, PrimitiveKind,
    UvProjection, DEFAULT_MESH_TEX_SIZE,
};
use crate::palette::{PaletteEntry, PaletteIndex, Rgba8};
use crate::pixel::{
    FrameIndex, LayerId, PixelCanvas, PixelClipboard, PixelEdit, PixelFrame, PixelLayer, PixelRect,
    PIXEL_TILE_SIZE,
};
use crate::scene::{AppMode, NodeId, NodeKind, SceneNode, SceneState, Transform};
use crate::voxel::{ops as voxel_ops, VoxelCoord, VoxelEdit, VoxelVolume};

use super::{insert_validated_scene_node, Command, UndoDelta};

fn apply_pixel_edits(
    scene: &mut SceneState,
    node_id: NodeId,
    frame: FrameIndex,
    layer_id: LayerId,
    edits: &[PixelEdit],
) -> Result<UndoDelta, CoreError> {
    let canvas = scene
        .pixel_canvases
        .get_mut(&node_id)
        .ok_or(CoreError::PixelCanvasNotFound(node_id))?;
    let (canvas_w, canvas_h) = (canvas.width, canvas.height);
    let frame_ref = canvas
        .frame_mut(frame)
        .ok_or(CoreError::PixelFrameNotFound(frame))?;
    let layer = frame_ref
        .layer_mut(layer_id)
        .ok_or(CoreError::PixelLayerNotFound(layer_id))?;

    let mut dirty_rect: Option<PixelRect> = None;
    for edit in edits {
        if edit.coord.x < canvas_w && edit.coord.y < canvas_h {
            let pt = PixelRect::from_point(edit.coord);
            dirty_rect = Some(match dirty_rect {
                Some(acc) => acc.union(pt),
                None => pt,
            });
        }
    }

    const TILE_DIFF_THRESHOLD: usize = 4096;
    let delta = if edits.len() > TILE_DIFF_THRESHOLD {
        let mut touched_tiles: BTreeSet<(u16, u16)> = BTreeSet::new();
        for edit in edits {
            if edit.coord.x < canvas_w && edit.coord.y < canvas_h {
                touched_tiles.insert((
                    (edit.coord.x / PIXEL_TILE_SIZE) as u16,
                    (edit.coord.y / PIXEL_TILE_SIZE) as u16,
                ));
            }
        }
        let mut tiles = Vec::with_capacity(touched_tiles.len());
        for (tx, ty) in touched_tiles {
            if let Some(snap) = layer.encode_tile_rle(tx, ty) {
                tiles.push(snap);
            }
        }
        for edit in edits {
            let _ = layer.set(edit.coord, edit.color);
        }
        UndoDelta::RestorePixelTiles {
            node_id,
            frame,
            layer_id,
            tiles,
        }
    } else {
        let mut previous_pixels = Vec::with_capacity(edits.len());
        for edit in edits {
            if let Some(prev) = layer.set(edit.coord, edit.color) {
                previous_pixels.push(PixelEdit {
                    coord: edit.coord,
                    color: prev,
                });
            }
        }
        UndoDelta::RestorePixels {
            node_id,
            frame,
            layer_id,
            previous_pixels,
        }
    };
    if let Some(rect) = dirty_rect {
        canvas.mark_dirty_rect(rect);
    }
    Ok(delta)
}

pub(super) fn apply(cmd: &Command, scene: &mut SceneState) -> Result<UndoDelta, CoreError> {
    let delta = match cmd {
        Command::CreatePixelCanvas {
            name,
            width,
            height,
        } => {
            let canvas = PixelCanvas::new(*width, *height)?;
            let (id, previous_selection) = insert_validated_scene_node(
                scene,
                name,
                NodeKind::PixelCanvas,
                None,
                Transform::default(),
            )?;
            scene.pixel_canvases.insert(id, canvas);
            UndoDelta::RemoveNode {
                id,
                previous_selection,
            }
        }
        Command::ResizePixelCanvas {
            node_id,
            width,
            height,
        } => {
            if *width == 0
                || *height == 0
                || *width > crate::pixel::MAX_PIXEL_CANVAS_DIM
                || *height > crate::pixel::MAX_PIXEL_CANVAS_DIM
            {
                return Err(CoreError::OutOfBounds);
            }
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            if canvas.width == *width && canvas.height == *height {
                return Ok(UndoDelta::Transaction(Vec::new()));
            }
            let previous = Box::new(canvas.clone());
            canvas.resize(*width, *height)?;
            UndoDelta::RestorePixelCanvas {
                node_id: *node_id,
                previous,
            }
        }
        Command::DrawPixels {
            node_id,
            frame,
            layer_id,
            edits,
        } => apply_pixel_edits(scene, *node_id, *frame, *layer_id, edits)?,
        Command::FloodFillPixels {
            node_id,
            frame,
            layer_id,
            start,
            color,
            global,
        } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            if start.x >= canvas.width || start.y >= canvas.height {
                return Err(CoreError::OutOfBounds);
            }
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            let layer = frame_ref
                .layer_mut(*layer_id)
                .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
            if layer.get(*start) == *color {
                return Ok(UndoDelta::Transaction(Vec::new()));
            }
            let (_filled, dirty_rect, tiles) = if *global {
                crate::pixel::ops::global_color_replace_layer_with_tile_diff(layer, *start, *color)
            } else {
                crate::pixel::ops::flood_fill_layer_with_tile_diff(layer, *start, *color)
            };
            if let Some(rect) = dirty_rect {
                canvas.mark_dirty_rect(rect);
            }
            UndoDelta::RestorePixelTiles {
                node_id: *node_id,
                frame: *frame,
                layer_id: *layer_id,
                tiles,
            }
        }
        Command::AddPixelLayer {
            node_id,
            frame,
            name,
        } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let (w, h) = (canvas.width, canvas.height);
            {
                let frame_check = canvas
                    .frame(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                if frame_check.layers.len() >= 32 {
                    return Err(CoreError::OutOfBounds);
                }
            }
            let new_id = canvas.allocate_layer_id();
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            let previous_active = frame_ref.active_layer;
            frame_ref.layers.push(PixelLayer::new(new_id, name, w, h));
            frame_ref.active_layer = frame_ref.layers.len().saturating_sub(1);
            canvas.mark_full_dirty();
            UndoDelta::RemovePixelLayer {
                node_id: *node_id,
                frame: *frame,
                layer_id: new_id,
                previous_active,
            }
        }
        Command::SetPixelLayerVisible {
            node_id,
            frame,
            layer_id,
            visible,
        } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            let layer = frame_ref
                .layer_mut(*layer_id)
                .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
            let previous = layer.visible;
            layer.visible = *visible;
            canvas.mark_full_dirty();
            UndoDelta::RestorePixelLayerVisible {
                node_id: *node_id,
                frame: *frame,
                layer_id: *layer_id,
                previous,
            }
        }
        Command::AddPixelFrame { node_id } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            if canvas.frames.len() >= 128 {
                return Err(CoreError::OutOfBounds);
            }
            let (w, h) = (canvas.width, canvas.height);
            let layer_id = canvas.allocate_layer_id();
            let previous_active = canvas.active_frame;
            canvas.frames.push(PixelFrame::new(layer_id, w, h));
            canvas.active_frame = canvas.frames.len().saturating_sub(1);
            canvas.mark_full_dirty();
            UndoDelta::PopPixelFrame {
                node_id: *node_id,
                previous_active,
            }
        }
        Command::SetActivePixelFrame { node_id, frame } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            if frame.0 >= canvas.frames.len() {
                return Err(CoreError::PixelFrameNotFound(*frame));
            }
            let previous_active = canvas.active_frame;
            canvas.active_frame = frame.0;
            canvas.mark_full_dirty();
            UndoDelta::RestoreActivePixelFrame {
                node_id: *node_id,
                previous_active,
            }
        }
        Command::SetActivePixelLayer {
            node_id,
            frame,
            layer_index,
        } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            if *layer_index >= frame_ref.layers.len() {
                return Err(CoreError::OutOfBounds);
            }
            let previous_active = frame_ref.active_layer;
            frame_ref.active_layer = *layer_index;
            UndoDelta::RestoreActivePixelLayer {
                node_id: *node_id,
                frame: *frame,
                previous_active,
            }
        }
        Command::SetPixelFps { node_id, fps } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let previous = canvas.fps;
            canvas.fps = *fps;
            UndoDelta::RestorePixelFps {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetPixelLayerOpacity {
            node_id,
            frame,
            layer_id,
            opacity,
        } => {
            if !opacity.is_finite() {
                return Err(CoreError::OutOfBounds);
            }
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            let layer = frame_ref
                .layer_mut(*layer_id)
                .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
            let previous = layer.opacity;
            layer.opacity = opacity.clamp(0.0, 1.0);
            canvas.mark_full_dirty();
            UndoDelta::RestorePixelLayerOpacity {
                node_id: *node_id,
                frame: *frame,
                layer_id: *layer_id,
                previous,
            }
        }
        Command::SetPixelOnionSkin { node_id, enabled } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let previous = canvas.onion_skin;
            canvas.onion_skin = *enabled;
            canvas.mark_full_dirty();
            UndoDelta::RestorePixelOnionSkin {
                node_id: *node_id,
                previous,
            }
        }
        Command::SetPixelOnionSkinSettings {
            node_id,
            enabled,
            settings,
        } => {
            let validated = settings.validated()?;
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let previous_enabled = canvas.onion_skin;
            let previous_settings = canvas.onion_skin_settings;
            canvas.onion_skin = *enabled;
            canvas.onion_skin_settings = validated;
            canvas.mark_full_dirty();
            UndoDelta::RestorePixelOnionSkinSettings {
                node_id: *node_id,
                previous_enabled,
                previous_settings,
            }
        }
        Command::DeletePixelLayer {
            node_id,
            frame,
            layer_id,
        } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            if frame_ref.layers.len() <= 1 {
                return Err(CoreError::OutOfBounds);
            }
            let index = frame_ref
                .layers
                .iter()
                .position(|l| l.id == *layer_id)
                .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
            let previous_active = frame_ref.active_layer;
            let removed = frame_ref.layers.remove(index);
            if frame_ref.active_layer >= frame_ref.layers.len() {
                frame_ref.active_layer = frame_ref.layers.len().saturating_sub(1);
            } else if frame_ref.active_layer > index {
                frame_ref.active_layer = frame_ref.active_layer.saturating_sub(1);
            }
            canvas.mark_full_dirty();
            UndoDelta::RestorePixelLayer {
                node_id: *node_id,
                frame: *frame,
                index,
                layer: Box::new(removed),
                previous_active,
            }
        }
        Command::RenamePixelLayer {
            node_id,
            frame,
            layer_id,
            name,
        } => {
            let trimmed = name.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > 64
                || trimmed.chars().any(char::is_control)
            {
                return Err(CoreError::OutOfBounds);
            }
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            let layer = frame_ref
                .layer_mut(*layer_id)
                .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
            let previous = std::mem::replace(&mut layer.name, trimmed.to_string());
            UndoDelta::RestorePixelLayerName {
                node_id: *node_id,
                frame: *frame,
                layer_id: *layer_id,
                previous,
            }
        }
        Command::ReorderPixelLayer {
            node_id,
            frame,
            from_index,
            to_index,
        } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            let len = frame_ref.layers.len();
            if *from_index >= len || *to_index >= len {
                return Err(CoreError::OutOfBounds);
            }
            if from_index == to_index {
                return Ok(UndoDelta::Transaction(Vec::new()));
            }
            let previous_active = frame_ref.active_layer;
            let active_id = frame_ref.layers.get(previous_active).map(|l| l.id);
            let moved = frame_ref.layers.remove(*from_index);
            frame_ref.layers.insert(*to_index, moved);
            if let Some(aid) = active_id {
                if let Some(new_active) = frame_ref.layers.iter().position(|l| l.id == aid) {
                    frame_ref.active_layer = new_active;
                }
            }
            canvas.mark_full_dirty();
            UndoDelta::RestorePixelLayerOrder {
                node_id: *node_id,
                frame: *frame,
                from_index: *to_index,
                to_index: *from_index,
                previous_active,
            }
        }
        Command::MergePixelLayerDown {
            node_id,
            frame,
            layer_id,
        } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let (w, h) = (canvas.width, canvas.height);
            let frame_ref = canvas
                .frame_mut(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?;
            let idx = frame_ref
                .layers
                .iter()
                .position(|l| l.id == *layer_id)
                .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
            if idx == 0 {
                return Err(CoreError::OutOfBounds);
            }
            let previous = Box::new(frame_ref.clone());
            let upper = frame_ref.layers.remove(idx);
            if upper.visible {
                let lower = &mut frame_ref.layers[idx - 1];
                for y in 0..h {
                    for x in 0..w {
                        let coord = crate::pixel::PixelCoord::new(x, y);
                        if let Some(color) = upper.get(coord) {
                            let _ = lower.set(coord, Some(color));
                        }
                    }
                }
            }
            frame_ref.active_layer = idx - 1;
            canvas.mark_full_dirty();
            UndoDelta::RestorePixelFrame {
                node_id: *node_id,
                frame: *frame,
                previous,
            }
        }
        Command::DeletePixelFrame { node_id, frame } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            if canvas.frames.len() <= 1 {
                return Err(CoreError::OutOfBounds);
            }
            if frame.0 >= canvas.frames.len() {
                return Err(CoreError::PixelFrameNotFound(*frame));
            }
            let previous_active = canvas.active_frame;
            let removed = canvas.frames.remove(frame.0);
            if canvas.active_frame >= canvas.frames.len() {
                canvas.active_frame = canvas.frames.len().saturating_sub(1);
            } else if canvas.active_frame > frame.0 {
                canvas.active_frame = canvas.active_frame.saturating_sub(1);
            }
            canvas.mark_full_dirty();
            UndoDelta::RestoreDeletedPixelFrame {
                node_id: *node_id,
                index: frame.0,
                frame: Box::new(removed),
                previous_active,
            }
        }
        Command::DuplicatePixelFrame { node_id, frame } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            if canvas.frames.len() >= 128 {
                return Err(CoreError::OutOfBounds);
            }
            let mut cloned = canvas
                .frame(*frame)
                .ok_or(CoreError::PixelFrameNotFound(*frame))?
                .clone();
            for layer in &mut cloned.layers {
                layer.id = canvas.allocate_layer_id();
            }
            let previous_active = canvas.active_frame;
            let insert_idx = frame.0.saturating_add(1).min(canvas.frames.len());
            canvas.frames.insert(insert_idx, cloned);
            canvas.active_frame = insert_idx;
            canvas.mark_full_dirty();
            UndoDelta::RemoveInsertedPixelFrame {
                node_id: *node_id,
                index: insert_idx,
                previous_active,
            }
        }
        Command::ReorderPixelFrame {
            node_id,
            from_index,
            to_index,
        } => {
            let canvas = scene
                .pixel_canvases
                .get_mut(node_id)
                .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
            let len = canvas.frames.len();
            if *from_index >= len || *to_index >= len {
                return Err(CoreError::OutOfBounds);
            }
            if from_index == to_index {
                return Ok(UndoDelta::Transaction(Vec::new()));
            }
            let previous_active = canvas.active_frame;
            let moved = canvas.frames.remove(*from_index);
            canvas.frames.insert(*to_index, moved);
            canvas.active_frame = if previous_active == *from_index {
                *to_index
            } else if *from_index < previous_active && previous_active <= *to_index {
                previous_active.saturating_sub(1)
            } else if *to_index <= previous_active && previous_active < *from_index {
                previous_active.saturating_add(1)
            } else {
                previous_active
            };
            canvas.mark_full_dirty();
            UndoDelta::RestorePixelFrameOrder {
                node_id: *node_id,
                from_index: *to_index,
                to_index: *from_index,
                previous_active,
            }
        }
        Command::ClearPixelRect {
            node_id,
            frame,
            layer_id,
            rect,
        } => {
            let (w, h) = {
                let canvas = scene
                    .pixel_canvases
                    .get(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let _ = frame_ref
                    .layer(*layer_id)
                    .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
                (canvas.width, canvas.height)
            };
            let edits = crate::pixel::ops::clear_pixel_rect_edits(*rect, w, h);
            if edits.is_empty() {
                return Ok(UndoDelta::Transaction(Vec::new()));
            }
            apply_pixel_edits(scene, *node_id, *frame, *layer_id, &edits)?
        }
        Command::MovePixelRect {
            node_id,
            frame,
            layer_id,
            src,
            dest,
        } => {
            let edits = {
                let canvas = scene
                    .pixel_canvases
                    .get(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let layer = frame_ref
                    .layer(*layer_id)
                    .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
                crate::pixel::ops::move_pixel_rect_edits(layer, *src, *dest)
            };
            if edits.is_empty() {
                return Ok(UndoDelta::Transaction(Vec::new()));
            }
            apply_pixel_edits(scene, *node_id, *frame, *layer_id, &edits)?
        }
        Command::FlipPixelRect {
            node_id,
            frame,
            layer_id,
            rect,
            axis,
        } => {
            let edits = {
                let canvas = scene
                    .pixel_canvases
                    .get(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let layer = frame_ref
                    .layer(*layer_id)
                    .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
                crate::pixel::ops::flip_pixel_rect_edits(layer, *rect, *axis)
            };
            if edits.is_empty() {
                return Ok(UndoDelta::Transaction(Vec::new()));
            }
            apply_pixel_edits(scene, *node_id, *frame, *layer_id, &edits)?
        }
        Command::PastePixelClipboard {
            node_id,
            frame,
            layer_id,
            dest,
            width,
            height,
            pixels,
        } => {
            let (canvas_w, canvas_h) = {
                let canvas = scene
                    .pixel_canvases
                    .get(node_id)
                    .ok_or(CoreError::PixelCanvasNotFound(*node_id))?;
                let frame_ref = canvas
                    .frame(*frame)
                    .ok_or(CoreError::PixelFrameNotFound(*frame))?;
                let _ = frame_ref
                    .layer(*layer_id)
                    .ok_or(CoreError::PixelLayerNotFound(*layer_id))?;
                (canvas.width, canvas.height)
            };
            let clip = PixelClipboard {
                width: *width,
                height: *height,
                pixels: pixels.clone(),
            };
            let edits =
                crate::pixel::ops::paste_pixel_clipboard_edits(&clip, *dest, canvas_w, canvas_h);
            if edits.is_empty() {
                return Ok(UndoDelta::Transaction(Vec::new()));
            }
            apply_pixel_edits(scene, *node_id, *frame, *layer_id, &edits)?
        }
        _ => return Err(CoreError::OutOfBounds),
    };
    super::bump_generation_counters_for_delta(&delta, scene);
    scene.mark_command_revision();
    Ok(delta)
}

#[cfg(test)]
mod tests {
    use crate::{
        Command, FrameIndex, HistoryStack, PaletteIndex, PixelCoord, PixelEdit, SceneState,
    };

    #[test]
    fn px2_pixel_layer_and_frame_commands_roundtrip_undo_redo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePixelCanvas {
                    name: "Sprite".into(),
                    width: 8,
                    height: 8,
                },
            )
            .unwrap();
        let node_id = scene.active_pixel_node().unwrap();
        let f0 = FrameIndex(0);
        let l1 = scene.pixel_canvases[&node_id].frames[0].layers[0].id;

        // Add second layer, paint on both, rename, reorder, merge down, undo/redo
        history
            .execute(
                &mut scene,
                Command::AddPixelLayer {
                    node_id,
                    frame: f0,
                    name: "Highlights".into(),
                },
            )
            .unwrap();
        let l2 = scene.pixel_canvases[&node_id].frames[0].layers[1].id;

        let c1 = PaletteIndex::new(1).unwrap();
        let c2 = PaletteIndex::new(2).unwrap();
        history
            .execute(
                &mut scene,
                Command::DrawPixels {
                    node_id,
                    frame: f0,
                    layer_id: l1,
                    edits: vec![PixelEdit {
                        coord: PixelCoord::new(1, 1),
                        color: Some(c1),
                    }],
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::DrawPixels {
                    node_id,
                    frame: f0,
                    layer_id: l2,
                    edits: vec![PixelEdit {
                        coord: PixelCoord::new(2, 2),
                        color: Some(c2),
                    }],
                },
            )
            .unwrap();

        // Rename layer
        history
            .execute(
                &mut scene,
                Command::RenamePixelLayer {
                    node_id,
                    frame: f0,
                    layer_id: l2,
                    name: "Outline".into(),
                },
            )
            .unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[1].name,
            "Outline"
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[1].name,
            "Highlights"
        );
        history.redo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[1].name,
            "Outline"
        );

        // Reorder layers
        history
            .execute(
                &mut scene,
                Command::ReorderPixelLayer {
                    node_id,
                    frame: f0,
                    from_index: 1,
                    to_index: 0,
                },
            )
            .unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames[0].layers[0].id, l2);
        assert_eq!(scene.pixel_canvases[&node_id].frames[0].active_layer, 0);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames[0].layers[1].id, l2);
        assert_eq!(scene.pixel_canvases[&node_id].frames[0].active_layer, 1);

        // Merge layer down
        history
            .execute(
                &mut scene,
                Command::MergePixelLayerDown {
                    node_id,
                    frame: f0,
                    layer_id: l2,
                },
            )
            .unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames[0].layers.len(), 1);
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(1, 1)),
            Some(c1)
        );
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(2, 2)),
            Some(c2)
        );
        // Deleting the last remaining layer must fail
        assert!(history
            .execute(
                &mut scene,
                Command::DeletePixelLayer {
                    node_id,
                    frame: f0,
                    layer_id: l1,
                },
            )
            .is_err());

        // Undo merge, then delete l2 and undo
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames[0].layers.len(), 2);
        history
            .execute(
                &mut scene,
                Command::DeletePixelLayer {
                    node_id,
                    frame: f0,
                    layer_id: l2,
                },
            )
            .unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames[0].layers.len(), 1);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames[0].layers.len(), 2);

        // Frame ops: Duplicate, Reorder, Delete + Undo
        history
            .execute(
                &mut scene,
                Command::DuplicatePixelFrame { node_id, frame: f0 },
            )
            .unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames.len(), 2);
        assert_eq!(scene.pixel_canvases[&node_id].active_frame, 1);
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[1].layers[0].get(PixelCoord::new(1, 1)),
            Some(c1)
        );
        // Duplicated frame must have fresh distinct LayerIds
        assert_ne!(
            scene.pixel_canvases[&node_id].frames[1].layers[0].id,
            scene.pixel_canvases[&node_id].frames[0].layers[0].id
        );

        history
            .execute(
                &mut scene,
                Command::ReorderPixelFrame {
                    node_id,
                    from_index: 1,
                    to_index: 0,
                },
            )
            .unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].active_frame, 0);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].active_frame, 1);

        history
            .execute(
                &mut scene,
                Command::DeletePixelFrame {
                    node_id,
                    frame: FrameIndex(1),
                },
            )
            .unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames.len(), 1);
        assert_eq!(scene.pixel_canvases[&node_id].active_frame, 0);
        // Deleting the last frame must fail
        assert!(history
            .execute(&mut scene, Command::DeletePixelFrame { node_id, frame: f0 },)
            .is_err());

        history.undo(&mut scene).unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].frames.len(), 2);
    }

    #[test]
    fn px3_selection_and_global_fill_commands_roundtrip_undo_redo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePixelCanvas {
                    name: "SelSprite".into(),
                    width: 8,
                    height: 8,
                },
            )
            .unwrap();
        let node_id = scene.active_pixel_node().unwrap();
        let f0 = FrameIndex(0);
        let l0 = scene.pixel_canvases[&node_id].frames[0].layers[0].id;
        let c1 = PaletteIndex::new(1).unwrap();
        let c2 = PaletteIndex::new(2).unwrap();
        let c3 = PaletteIndex::new(3).unwrap();

        // Paint two disconnected pixels of c1 and one pixel of c2
        history
            .execute(
                &mut scene,
                Command::DrawPixels {
                    node_id,
                    frame: f0,
                    layer_id: l0,
                    edits: vec![
                        PixelEdit {
                            coord: PixelCoord::new(0, 0),
                            color: Some(c1),
                        },
                        PixelEdit {
                            coord: PixelCoord::new(6, 6),
                            color: Some(c1),
                        },
                        PixelEdit {
                            coord: PixelCoord::new(1, 0),
                            color: Some(c2),
                        },
                    ],
                },
            )
            .unwrap();

        // Global flood fill replaces both disconnected c1 pixels with c3
        history
            .execute(
                &mut scene,
                Command::FloodFillPixels {
                    node_id,
                    frame: f0,
                    layer_id: l0,
                    start: PixelCoord::new(0, 0),
                    color: Some(c3),
                    global: true,
                },
            )
            .unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(0, 0)),
            Some(c3)
        );
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(6, 6)),
            Some(c3)
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(6, 6)),
            Some(c1)
        );

        // Flip horizontal on [0..2, 0..1]: swaps (0,0)=c1 and (1,0)=c2
        let sel = crate::PixelRect::new(0, 0, 2, 1);
        history
            .execute(
                &mut scene,
                Command::FlipPixelRect {
                    node_id,
                    frame: f0,
                    layer_id: l0,
                    rect: sel,
                    axis: crate::PixelFlipAxis::Horizontal,
                },
            )
            .unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(0, 0)),
            Some(c2)
        );
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(1, 0)),
            Some(c1)
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(0, 0)),
            Some(c1)
        );

        // Overlapping MovePixelRect from (0,0,2,1) -> (1,0)
        history
            .execute(
                &mut scene,
                Command::MovePixelRect {
                    node_id,
                    frame: f0,
                    layer_id: l0,
                    src: sel,
                    dest: PixelCoord::new(1, 0),
                },
            )
            .unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(0, 0)),
            None
        );
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(1, 0)),
            Some(c1)
        );
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(2, 0)),
            Some(c2)
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(0, 0)),
            Some(c1)
        );
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(1, 0)),
            Some(c2)
        );
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(2, 0)),
            None
        );

        // PastePixelClipboard + ClearPixelRect + Undo
        history
            .execute(
                &mut scene,
                Command::PastePixelClipboard {
                    node_id,
                    frame: f0,
                    layer_id: l0,
                    dest: PixelCoord::new(4, 4),
                    width: 2,
                    height: 1,
                    pixels: vec![Some(c1), Some(c2)],
                },
            )
            .unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(4, 4)),
            Some(c1)
        );
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(5, 4)),
            Some(c2)
        );
        history
            .execute(
                &mut scene,
                Command::ClearPixelRect {
                    node_id,
                    frame: f0,
                    layer_id: l0,
                    rect: crate::PixelRect::new(4, 4, 2, 1),
                },
            )
            .unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(4, 4)),
            None
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.pixel_canvases[&node_id].frames[0].layers[0].get(PixelCoord::new(4, 4)),
            Some(c1)
        );
    }
}
