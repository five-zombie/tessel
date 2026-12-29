use std::io::{Cursor, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tessel_core::{AppMode, SceneState};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::error::IoError;

pub const PROJECT_FORMAT_ID: &str = "tessel-project";
pub const CURRENT_SCHEMA_VERSION: u32 = 2;

fn default_unit_scale() -> f32 {
    0.1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectManifest {
    pub format: String,
    pub schema_version: u32,
    pub app_version: String,
    #[serde(default)]
    pub active_mode: AppMode,
    #[serde(default = "default_unit_scale")]
    pub unit_scale: f32,
}

/// Serializes `SceneState` into `.tessel` ZIP archive bytes.
pub fn encode_tessel_project(scene: &SceneState) -> Result<Vec<u8>, IoError> {
    encode_tessel_project_with_thumbnail(scene, None)
}

/// Serializes `SceneState` and optional `thumbnail.png` into deterministic `.tessel` ZIP archive bytes.
pub fn encode_tessel_project_with_thumbnail(
    scene: &SceneState,
    thumbnail_png: Option<&[u8]>,
) -> Result<Vec<u8>, IoError> {
    let manifest = ProjectManifest {
        format: PROJECT_FORMAT_ID.into(),
        schema_version: CURRENT_SCHEMA_VERSION,
        app_version: env!("CARGO_PKG_VERSION").into(),
        active_mode: scene.active_mode,
        unit_scale: scene.unit_scale,
    };

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());

        zip.start_file("manifest.json", opts)?;
        zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;

        zip.start_file("scene.json", opts)?;
        zip.write_all(&serde_json::to_vec(scene)?)?;

        if let Some(png) = thumbnail_png {
            zip.start_file("thumbnail.png", opts)?;
            zip.write_all(png)?;
        }

        zip.finish()?;
    }
    Ok(cursor.into_inner())
}

const MAX_MANIFEST_JSON_BYTES: u64 = 64 * 1024;
const MAX_SCENE_JSON_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const MAX_SCENE_DECODED_PIXELS: usize = 256 * 1024 * 1024;
const MAX_PIXEL_CANVASES: usize = 64;
const MAX_PIXEL_CANVAS_DIM: u32 = tessel_core::MAX_PIXEL_CANVAS_DIM;
const MAX_PIXEL_CANVAS_FRAMES: usize = 128;
const MAX_PIXEL_LAYERS_PER_FRAME: usize = 32;
const MAX_MESH_TEX_DIM: u32 = tessel_core::MAX_MESH_TEX_SIZE;
pub(crate) const MAX_SCENE_MESH_TEX_BYTES: usize = 512 * 1024 * 1024;

fn validate_mesh_texture(
    tex: &tessel_core::MeshTexture,
    total_mesh_tex_bytes: &mut usize,
) -> Result<(), IoError> {
    if tex.width == 0
        || tex.height == 0
        || tex.width > MAX_MESH_TEX_DIM
        || tex.height > MAX_MESH_TEX_DIM
    {
        return Err(IoError::InvalidDimensions(tex.width, tex.height));
    }
    let expected = (tex.width as usize)
        .checked_mul(tex.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(IoError::InvalidDimensions(tex.width, tex.height))?;
    if tex.rgba.len() != expected {
        return Err(IoError::InvalidDimensions(tex.width, tex.height));
    }
    *total_mesh_tex_bytes = total_mesh_tex_bytes
        .checked_add(expected)
        .filter(|&n| n <= MAX_SCENE_MESH_TEX_BYTES)
        .ok_or_else(|| {
            IoError::PayloadTooLarge(
                "total decoded mesh texture bytes exceed 512 MiB scene limit".into(),
            )
        })?;
    Ok(())
}

pub(crate) fn validate_loaded_scene(scene: &mut SceneState) -> Result<(), IoError> {
    if scene.pixel_canvases.len() > MAX_PIXEL_CANVASES {
        return Err(IoError::PayloadTooLarge(format!(
            "pixel canvas count {} exceeds limit {MAX_PIXEL_CANVASES}",
            scene.pixel_canvases.len()
        )));
    }
    // Validate scene node transforms, parent references, acyclicity, and max hierarchy depth.
    for (&nid, node) in &mut scene.nodes {
        if !node.transform.translation.is_finite()
            || !node.transform.rotation.is_finite()
            || node.transform.rotation.length_squared() <= 1e-8
            || !node.transform.scale.is_finite()
        {
            return Err(IoError::InvalidFormat(format!(
                "invalid non-finite or zero-rotation transform on node {}",
                nid.0
            )));
        }
        node.transform.rotation = tessel_core::safe_quat_normalize(node.transform.rotation);
    }
    for &nid in scene.nodes.keys() {
        let mut visited = std::collections::BTreeSet::new();
        let mut curr = Some(nid);
        while let Some(id) = curr {
            if !visited.insert(id) || visited.len() > tessel_core::MAX_NODE_HIERARCHY_DEPTH {
                return Err(IoError::InvalidFormat(
                    "scene node hierarchy contains a cycle or exceeds depth limit".into(),
                ));
            }
            curr = scene.nodes.get(&id).and_then(|n| n.parent);
        }
    }
    scene.locked_nodes.retain(|id| scene.nodes.contains_key(id));
    scene.post_process = scene
        .post_process
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid post_process settings: {e}")))?;
    scene.sumie = scene
        .sumie
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid sumie settings: {e}")))?;
    scene.environment = scene
        .environment
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid environment settings: {e}")))?;
    scene.lighting = scene
        .lighting
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid lighting settings: {e}")))?;
    scene.studio_render_config = scene
        .studio_render_config
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid studio_render_config: {e}")))?;
    scene.studio_scenarios = scene
        .studio_scenarios
        .clone()
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid studio_scenarios: {e}")))?;
    for (gp, entry) in &scene.render_refs {
        if &entry.group_path != gp {
            return Err(IoError::InvalidFormat(format!(
                "render_ref key '{}' does not match entry group_path '{}'",
                gp.as_str(),
                entry.group_path.as_str()
            )));
        }
        entry.validated().map_err(|e| {
            IoError::InvalidFormat(format!("invalid render_ref entry '{}': {e}", gp.as_str()))
        })?;
    }

    if scene.scene_lights.len() > tessel_core::MAX_SCENE_LIGHT_NODES {
        return Err(IoError::PayloadTooLarge(format!(
            "scene light count {} exceeds limit {}",
            scene.scene_lights.len(),
            tessel_core::MAX_SCENE_LIGHT_NODES
        )));
    }
    for (&nid, light) in &mut scene.scene_lights {
        let Some(node) = scene.nodes.get(&nid) else {
            return Err(IoError::InvalidFormat(format!(
                "orphan scene light entry references missing node {}",
                nid.0
            )));
        };
        if node.kind != tessel_core::NodeKind::Light {
            return Err(IoError::InvalidFormat(format!(
                "scene light entry {} attached to non-light node kind {:?}",
                nid.0, node.kind
            )));
        }
        *light = light
            .validated()
            .map_err(|e| IoError::InvalidFormat(format!("invalid scene light {}: {e}", nid.0)))?;
    }
    let missing_light_nodes: Vec<tessel_core::NodeId> = scene
        .nodes
        .iter()
        .filter_map(|(&nid, n)| {
            (n.kind == tessel_core::NodeKind::Light && !scene.scene_lights.contains_key(&nid))
                .then_some(nid)
        })
        .collect();
    if scene
        .scene_lights
        .len()
        .saturating_add(missing_light_nodes.len())
        > tessel_core::MAX_SCENE_LIGHT_NODES
    {
        return Err(IoError::PayloadTooLarge(format!(
            "scene light count exceeds limit {}",
            tessel_core::MAX_SCENE_LIGHT_NODES
        )));
    }
    for nid in missing_light_nodes {
        scene
            .scene_lights
            .insert(nid, tessel_core::SceneLight::default());
    }

    if scene.decals.len() > tessel_core::MAX_SCENE_DECAL_NODES {
        return Err(IoError::PayloadTooLarge(format!(
            "scene decal count {} exceeds limit {}",
            scene.decals.len(),
            tessel_core::MAX_SCENE_DECAL_NODES
        )));
    }
    for (&nid, decal) in &mut scene.decals {
        let Some(node) = scene.nodes.get(&nid) else {
            return Err(IoError::InvalidFormat(format!(
                "orphan decal entry references missing node {}",
                nid.0
            )));
        };
        if node.kind != tessel_core::NodeKind::Decal {
            return Err(IoError::InvalidFormat(format!(
                "decal entry {} attached to non-decal node kind {:?}",
                nid.0, node.kind
            )));
        }
        *decal = decal
            .clone()
            .validated()
            .map_err(|e| IoError::InvalidFormat(format!("invalid decal {}: {e}", nid.0)))?;
    }
    let missing_decal_nodes: Vec<tessel_core::NodeId> = scene
        .nodes
        .iter()
        .filter_map(|(&nid, n)| {
            (n.kind == tessel_core::NodeKind::Decal && !scene.decals.contains_key(&nid))
                .then_some(nid)
        })
        .collect();
    if scene.decals.len().saturating_add(missing_decal_nodes.len())
        > tessel_core::MAX_SCENE_DECAL_NODES
    {
        return Err(IoError::PayloadTooLarge(format!(
            "scene decal count exceeds limit {}",
            tessel_core::MAX_SCENE_DECAL_NODES
        )));
    }
    for nid in missing_decal_nodes {
        scene.decals.insert(nid, tessel_core::DecalNode::default());
    }

    if let Some(rig) = scene.character_rig.as_mut() {
        rig.validate_and_sanitize()
            .map_err(|e| IoError::InvalidFormat(format!("invalid character rig: {e}")))?;
    }
    if scene.scoped_rigs.len() > tessel_core::MAX_SCOPED_RIGS {
        return Err(IoError::PayloadTooLarge(format!(
            "scoped rig count {} exceeds limit {}",
            scene.scoped_rigs.len(),
            tessel_core::MAX_SCOPED_RIGS
        )));
    }
    for (rig_id, scoped) in &mut scene.scoped_rigs {
        *scoped = scoped
            .clone()
            .validated()
            .map_err(|e| IoError::InvalidFormat(format!("invalid scoped rig '{rig_id}': {e}")))?;
    }
    scene
        .master_sequencer
        .validated()
        .map_err(|e| IoError::InvalidFormat(format!("invalid master_sequencer: {e}")))?;
    for canvas in scene.pixel_canvases.values() {
        if canvas.width == 0
            || canvas.height == 0
            || canvas.width > MAX_PIXEL_CANVAS_DIM
            || canvas.height > MAX_PIXEL_CANVAS_DIM
        {
            return Err(IoError::InvalidDimensions(canvas.width, canvas.height));
        }
        if canvas.frames.is_empty() || canvas.active_frame >= canvas.frames.len() {
            return Err(IoError::InvalidFormat(
                "pixel canvas must have at least one frame and a valid active_frame".into(),
            ));
        }
        if canvas.frames.len() > MAX_PIXEL_CANVAS_FRAMES {
            return Err(IoError::PayloadTooLarge(format!(
                "pixel canvas frame count {} exceeds limit {MAX_PIXEL_CANVAS_FRAMES}",
                canvas.frames.len()
            )));
        }
        let expected_pixels = (canvas.width as usize)
            .checked_mul(canvas.height as usize)
            .ok_or(IoError::InvalidDimensions(canvas.width, canvas.height))?;
        for frame in &canvas.frames {
            if frame.layers.is_empty() || frame.active_layer >= frame.layers.len() {
                return Err(IoError::InvalidFormat(
                    "pixel frame must have at least one layer and a valid active_layer".into(),
                ));
            }
            if frame.layers.len() > MAX_PIXEL_LAYERS_PER_FRAME {
                return Err(IoError::PayloadTooLarge(format!(
                    "pixel frame layer count {} exceeds limit {MAX_PIXEL_LAYERS_PER_FRAME}",
                    frame.layers.len()
                )));
            }
            for layer in &frame.layers {
                if layer.width() == 0
                    || layer.height() == 0
                    || layer.width() > MAX_PIXEL_CANVAS_DIM
                    || layer.height() > MAX_PIXEL_CANVAS_DIM
                    || layer.width() != canvas.width
                    || layer.height() != canvas.height
                    || layer.pixels().len() != expected_pixels
                {
                    return Err(IoError::InvalidDimensions(layer.width(), layer.height()));
                }
            }
        }
    }
    let mut total_mesh_tex_bytes = 0usize;
    for mesh in scene.lowpoly_meshes.values() {
        for tex in [
            mesh.texture.as_ref(),
            mesh.normal_map.as_ref(),
            mesh.ao_map.as_ref(),
            mesh.lightmap.as_ref(),
            mesh.matcap_map.as_ref(),
            mesh.face_sdf_map.as_ref(),
            mesh.hatching_ramp_map.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            validate_mesh_texture(tex, &mut total_mesh_tex_bytes)?;
        }
        for layer in &mesh.paint_layers {
            validate_mesh_texture(&layer.texture, &mut total_mesh_tex_bytes)?;
        }
    }
    Ok(())
}

const MAX_LEGACY_ZIP_ENTRIES: usize = 128;

pub(crate) fn validate_legacy_zip_entries<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<(), IoError> {
    if archive.len() > MAX_LEGACY_ZIP_ENTRIES {
        return Err(IoError::InvalidFormat(format!(
            "legacy .tessel archive has {} entries (limit {MAX_LEGACY_ZIP_ENTRIES})",
            archive.len()
        )));
    }
    for idx in 0..archive.len() {
        let entry = archive.by_index(idx)?;
        let raw_name = entry.name()?;
        let name_str = raw_name.as_ref();
        let has_drive_prefix = name_str.as_bytes().get(1) == Some(&b':');
        let is_unsafe = name_str.is_empty()
            || name_str.contains('\0')
            || name_str.starts_with('/')
            || name_str.starts_with('\\')
            || name_str.contains('\\')
            || name_str.split('/').any(|seg| seg == "..")
            || has_drive_prefix
            || entry.enclosed_name().is_none();
        if is_unsafe {
            return Err(IoError::InvalidFormat(format!(
                "legacy .tessel archive contains unsafe ZIP entry path '{name_str}'"
            )));
        }
    }
    Ok(())
}

/// Decodes `.tessel` archive bytes with forward schema version checking and decompression bounds.
pub fn decode_tessel_project(bytes: &[u8]) -> Result<SceneState, IoError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    validate_legacy_zip_entries(&mut archive)?;

    let mut manifest_buf = String::new();
    let manifest_read = archive
        .by_name("manifest.json")?
        .take(MAX_MANIFEST_JSON_BYTES.saturating_add(1))
        .read_to_string(&mut manifest_buf)?;
    if manifest_read as u64 > MAX_MANIFEST_JSON_BYTES {
        return Err(IoError::PayloadTooLarge(
            "manifest.json exceeds 64 KiB decompressed limit".into(),
        ));
    }
    let manifest: ProjectManifest = serde_json::from_str(&manifest_buf)?;
    if manifest.format != PROJECT_FORMAT_ID {
        return Err(IoError::InvalidFormat(format!(
            "unexpected project format '{}' (expected '{PROJECT_FORMAT_ID}')",
            manifest.format
        )));
    }
    if manifest.schema_version == 0 || manifest.schema_version > CURRENT_SCHEMA_VERSION {
        return Err(IoError::UnsupportedSchemaVersion(manifest.schema_version));
    }

    let mut scene_buf = String::new();
    let read_bytes = archive
        .by_name("scene.json")?
        .take(MAX_SCENE_JSON_BYTES + 1)
        .read_to_string(&mut scene_buf)?;
    if read_bytes as u64 > MAX_SCENE_JSON_BYTES {
        return Err(IoError::PayloadTooLarge(
            "scene.json exceeds 256 MiB decompressed limit".into(),
        ));
    }
    let mut scene: SceneState =
        tessel_core::pixel::with_pixel_decode_budget(MAX_SCENE_DECODED_PIXELS, || {
            tessel_core::with_mesh_tex_decode_budget(MAX_SCENE_MESH_TEX_BYTES, || {
                serde_json::from_str(&scene_buf)
            })
        })?;
    validate_loaded_scene(&mut scene)?;
    Ok(scene)
}

/// Atomically writes a `.tessel` project file (`<path>.tmp` -> `sync_all` -> `rename`).
pub fn save_tessel_project_atomic(path: &Path, scene: &SceneState) -> Result<(), IoError> {
    save_tessel_project_with_thumbnail(path, scene, None)
}

/// Atomically writes a `.tessel` project file with an optional `thumbnail.png` entry.
pub fn save_tessel_project_with_thumbnail(
    path: &Path,
    scene: &SceneState,
    thumbnail_png: Option<&[u8]>,
) -> Result<(), IoError> {
    let bytes = encode_tessel_project_with_thumbnail(scene, thumbnail_png)?;
    crate::write_file_bytes_atomic(path, &bytes)
}

/// Loads a `.tessel` project file from disk (rejects symlinks and bounds read to 64 MiB).
pub fn load_tessel_project(path: &Path) -> Result<SceneState, IoError> {
    let bytes = crate::read_regular_file_bounded_checked(path, 64 * 1024 * 1024, "project file")?;
    decode_tessel_project(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::{Command, PaletteIndex, VoxelCoord};

    #[test]
    fn tessel_project_roundtrip_preserves_scene_and_thumbnail() {
        let mut scene = SceneState::new();
        Command::CreateVoxelVolume {
            name: "Statue".into(),
        }
        .apply(&mut scene)
        .unwrap();
        let id = scene.active_voxel_node().unwrap();
        Command::FillVoxelBox {
            node_id: id,
            min: VoxelCoord::new(0, 0, 0),
            max: VoxelCoord::new(1, 1, 1),
            color: Some(PaletteIndex::new(4).unwrap()),
            hollow: false,
        }
        .apply(&mut scene)
        .unwrap();

        let fake_thumb = [0x89u8, 0x50, 0x4E, 0x47];
        let encoded = encode_tessel_project_with_thumbnail(&scene, Some(&fake_thumb)).unwrap();
        let archive = ZipArchive::new(Cursor::new(&encoded)).unwrap();
        assert!(archive
            .file_names()
            .any(|n| n.is_ok_and(|s| s == "thumbnail.png")));

        let decoded = decode_tessel_project(&encoded).unwrap();
        assert_eq!(decoded.voxel_volumes[&id].voxel_count(), 8);
        assert_eq!(decoded.nodes[&id].name, "Statue");
    }

    #[test]
    fn tessel_project_zip_is_byte_stable_with_pinned_mtime() {
        let mut scene = SceneState::new();
        Command::CreateVoxelVolume {
            name: "DeterminismCheck".into(),
        }
        .apply(&mut scene)
        .unwrap();
        let id = scene.active_voxel_node().unwrap();
        Command::FillVoxelBox {
            node_id: id,
            min: VoxelCoord::new(0, 0, 0),
            max: VoxelCoord::new(2, 1, 1),
            color: Some(PaletteIndex::new(2).unwrap()),
            hollow: false,
        }
        .apply(&mut scene)
        .unwrap();

        let thumb = [0x89u8, 0x50, 0x4E, 0x47, 0x0D, 0x0A];
        let first = encode_tessel_project_with_thumbnail(&scene, Some(&thumb)).unwrap();
        let second = encode_tessel_project_with_thumbnail(&scene, Some(&thumb)).unwrap();
        assert_eq!(
            first, second,
            "identical scenes must produce identical ZIP bytes"
        );

        let mut archive = ZipArchive::new(Cursor::new(&first)).unwrap();
        for name in ["manifest.json", "scene.json", "thumbnail.png"] {
            let entry = archive.by_name(name).unwrap();
            assert_eq!(
                entry.last_modified(),
                Some(DateTime::default()),
                "ZIP entry '{name}' must use pinned epoch mtime"
            );
        }
    }

    #[test]
    fn tessel_project_validates_manifest_and_preserves_legacy_v1_compat() {
        let scene = SceneState::new();
        let scene_json = serde_json::to_vec(&scene).unwrap();
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());

        // Legacy minimal v1 manifest without active_mode / unit_scale must still decode.
        let mut legacy_buf = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut legacy_buf);
            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(
                br#"{"format":"tessel-project","schema_version":1,"app_version":"0.1.0"}"#,
            )
            .unwrap();
            zip.start_file("scene.json", opts).unwrap();
            zip.write_all(&scene_json).unwrap();
            zip.finish().unwrap();
        }
        assert!(decode_tessel_project(&legacy_buf.into_inner()).is_ok());

        // Future schema_version must be rejected with UnsupportedSchemaVersion.
        let mut future_buf = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut future_buf);
            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(
                br#"{"format":"tessel-project","schema_version":99,"app_version":"9.0.0"}"#,
            )
            .unwrap();
            zip.start_file("scene.json", opts).unwrap();
            zip.write_all(&scene_json).unwrap();
            zip.finish().unwrap();
        }
        assert!(matches!(
            decode_tessel_project(&future_buf.into_inner()),
            Err(IoError::UnsupportedSchemaVersion(99))
        ));

        // Zero schema_version must also be rejected with UnsupportedSchemaVersion(0).
        let mut zero_buf = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut zero_buf);
            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(
                br#"{"format":"tessel-project","schema_version":0,"app_version":"0.1.0"}"#,
            )
            .unwrap();
            zip.start_file("scene.json", opts).unwrap();
            zip.write_all(&scene_json).unwrap();
            zip.finish().unwrap();
        }
        assert!(matches!(
            decode_tessel_project(&zero_buf.into_inner()),
            Err(IoError::UnsupportedSchemaVersion(0))
        ));

        // Unexpected format identifier must be rejected with InvalidFormat.
        let mut bad_fmt_buf = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut bad_fmt_buf);
            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(br#"{"format":"other-app","schema_version":1,"app_version":"0.1.0"}"#)
                .unwrap();
            zip.start_file("scene.json", opts).unwrap();
            zip.write_all(&scene_json).unwrap();
            zip.finish().unwrap();
        }
        assert!(matches!(
            decode_tessel_project(&bad_fmt_buf.into_inner()),
            Err(IoError::InvalidFormat(_))
        ));

        // 4K-wide PixelCanvas (<= 4096) must round-trip cleanly.
        let mut valid_4k = SceneState::new();
        let ok_node_id = valid_4k.allocate_node_id();
        let ok_canvas = tessel_core::PixelCanvas::new(MAX_PIXEL_CANVAS_DIM, 4).unwrap();
        valid_4k.pixel_canvases.insert(ok_node_id, ok_canvas);
        let encoded_4k = encode_tessel_project(&valid_4k).unwrap();
        let decoded_4k = decode_tessel_project(&encoded_4k).unwrap();
        assert_eq!(
            decoded_4k.pixel_canvases[&ok_node_id].width,
            MAX_PIXEL_CANVAS_DIM
        );

        // Oversized PixelCanvas (> 4096) must be rejected post-deserialization.
        let mut oversized = SceneState::new();
        let node_id = oversized.allocate_node_id();
        let mut bad_canvas = tessel_core::PixelCanvas::new(16, 16).unwrap();
        bad_canvas.width = MAX_PIXEL_CANVAS_DIM + 1;
        oversized.pixel_canvases.insert(node_id, bad_canvas);
        let encoded_oversized = encode_tessel_project(&oversized).unwrap();
        assert!(matches!(
            decode_tessel_project(&encoded_oversized),
            Err(IoError::InvalidDimensions(4097, 16))
        ));
    }

    #[test]
    fn five_layer_4k_pixel_project_roundtrips_compactly_under_scene_json_limit() {
        let mut scene = SceneState::new();
        Command::CreatePixelCanvas {
            name: "Artwork4K".into(),
            width: MAX_PIXEL_CANVAS_DIM,
            height: MAX_PIXEL_CANVAS_DIM,
        }
        .apply(&mut scene)
        .unwrap();
        let node_id = scene.active_pixel_node().unwrap();
        for idx in 2..=5 {
            Command::AddPixelLayer {
                node_id,
                frame: tessel_core::FrameIndex(0),
                name: format!("Layer {idx}"),
            }
            .apply(&mut scene)
            .unwrap();
        }
        let color = PaletteIndex::new(5).unwrap();
        let layer_id = scene.pixel_canvases[&node_id].frames[0].layers[4].id;
        Command::DrawPixels {
            node_id,
            frame: tessel_core::FrameIndex(0),
            layer_id,
            edits: vec![
                tessel_core::PixelEdit {
                    coord: tessel_core::PixelCoord::new(0, 0),
                    color: Some(color),
                },
                tessel_core::PixelEdit {
                    coord: tessel_core::PixelCoord::new(4095, 4095),
                    color: Some(color),
                },
            ],
        }
        .apply(&mut scene)
        .unwrap();

        let encoded = encode_tessel_project(&scene).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(&encoded)).unwrap();
        let scene_json_len = archive.by_name("scene.json").unwrap().size();
        assert!(
            scene_json_len < 1024 * 1024,
            "5-layer 4K RLE scene.json must stay well below 1 MiB, got {scene_json_len} bytes"
        );

        let decoded = decode_tessel_project(&encoded).unwrap();
        let canvas = &decoded.pixel_canvases[&node_id];
        assert_eq!(canvas.width, MAX_PIXEL_CANVAS_DIM);
        assert_eq!(canvas.height, MAX_PIXEL_CANVAS_DIM);
        assert_eq!(canvas.frames[0].layers.len(), 5);
        assert_eq!(
            canvas.frames[0].layers[4].get(tessel_core::PixelCoord::new(4095, 4095)),
            Some(color)
        );
    }

    #[test]
    fn pixel_layer_serde_supports_legacy_flat_array_and_rejects_rle_bombs() {
        use tessel_core::{LayerId, PixelCoord, PixelLayer};

        let mut layer = PixelLayer::new(LayerId(1), "Sky", 4096, 4096);
        let c1 = PaletteIndex::new(3).unwrap();
        let c2 = PaletteIndex::new(7).unwrap();
        layer.set(PixelCoord::new(0, 0), Some(c1));
        layer.set(PixelCoord::new(1, 0), Some(c1));
        layer.set(PixelCoord::new(4095, 4095), Some(c2));

        let json = serde_json::to_string(&layer).unwrap();
        assert!(
            json.len() < 256,
            "4K RLE layer JSON should be compact, got {} bytes",
            json.len()
        );
        let decoded: PixelLayer = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, layer);

        // Legacy flat array compatibility.
        let legacy = r#"{
            "id": 1,
            "name": "Legacy",
            "visible": true,
            "opacity": 1.0,
            "width": 2,
            "height": 2,
            "pixels": [null, 2, 2, null]
        }"#;
        let legacy_decoded: PixelLayer = serde_json::from_str(legacy).unwrap();
        assert_eq!(legacy_decoded.get(PixelCoord::new(0, 0)), None);
        assert_eq!(
            legacy_decoded.get(PixelCoord::new(1, 0)),
            Some(PaletteIndex::new(2).unwrap())
        );
        assert_eq!(
            legacy_decoded.get(PixelCoord::new(0, 1)),
            Some(PaletteIndex::new(2).unwrap())
        );
        assert_eq!(legacy_decoded.get(PixelCoord::new(1, 1)), None);

        // Zero-count run, oversized RLE bomb, and unknown field must fail closed.
        let zero_run = r#"{
            "id": 1, "name": "Bad", "visible": true, "opacity": 1.0,
            "width": 2, "height": 2, "pixels": {"rle": [[0, 1]]}
        }"#;
        assert!(serde_json::from_str::<PixelLayer>(zero_run).is_err());

        let bomb = r#"{
            "id": 1, "name": "Bomb", "visible": true, "opacity": 1.0,
            "width": 2, "height": 2, "pixels": {"rle": [[16777216, null], [1, 1]]}
        }"#;
        assert!(serde_json::from_str::<PixelLayer>(bomb).is_err());

        let unknown_key = r#"{
            "id": 1, "name": "BadKey", "visible": true, "opacity": 1.0,
            "width": 2, "height": 2, "pixels": {"unknown": []}
        }"#;
        assert!(serde_json::from_str::<PixelLayer>(unknown_key).is_err());

        // PaletteIndex(0) must be rejected in both RLE and legacy flat arrays.
        let zero_palette_rle = r#"{
            "id": 1, "name": "ZeroRle", "visible": true, "opacity": 1.0,
            "width": 2, "height": 2, "pixels": {"rle": [[4, 0]]}
        }"#;
        assert!(serde_json::from_str::<PixelLayer>(zero_palette_rle).is_err());

        let zero_palette_flat = r#"{
            "id": 1, "name": "ZeroFlat", "visible": true, "opacity": 1.0,
            "width": 2, "height": 2, "pixels": [0, null, null, null]
        }"#;
        assert!(serde_json::from_str::<PixelLayer>(zero_palette_flat).is_err());

        // Mismatched pixel length vs declared width*height must be rejected.
        let truncated = r#"{
            "id": 1, "name": "Trunc", "visible": true, "opacity": 1.0,
            "width": 4, "height": 4, "pixels": {"rle": [[1, 1]]}
        }"#;
        assert!(serde_json::from_str::<PixelLayer>(truncated).is_err());

        // Multi-layer RLE OOM amplification bomb must fail closed under decode budget.
        let bomb_layers = (1..=20)
            .map(|i| {
                format!(
                    r#"{{"id":{i},"name":"L{i}","visible":true,"opacity":1.0,"width":4096,"height":4096,"pixels":{{"rle":[[16777216,null]]}}}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let bomb_frame = format!(r#"[{bomb_layers}]"#);
        let budgeted =
            tessel_core::pixel::with_pixel_decode_budget(MAX_SCENE_DECODED_PIXELS, || {
                serde_json::from_str::<Vec<PixelLayer>>(&bomb_frame)
            });
        assert!(
            budgeted.is_err(),
            "20x 4K RLE layers (335M pixels) must exceed 256M scene decode budget"
        );
    }

    #[test]
    fn mesh_texture_4k_compact_roundtrip_legacy_compat_and_validation() {
        use tessel_core::{Command, MeshTexture, PaletteIndex, PrimitiveKind, Rgba8};

        let mut scene = SceneState::new();
        Command::CreatePrimitiveMesh {
            name: "HiRes".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::new(3).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();
        let nid = scene.selected_node.unwrap();

        // Regression CRITICAL-2 + CRITICAL-3: 4096x4096 normal map attaches via Command bus
        // and roundtrips through .tessel archive well below MAX_SCENE_JSON_BYTES (256 MiB).
        let tex_4k = MeshTexture::solid(4096, 4096, Rgba8::rgba(128, 128, 255, 255));
        Command::SetMeshNormalMap {
            node_id: nid,
            normal_map: Some(tex_4k.clone()),
        }
        .apply(&mut scene)
        .expect("4096x4096 SetMeshNormalMap must succeed");

        let archive_bytes = encode_tessel_project(&scene).expect("encode 4K .tessel");
        assert!(
            archive_bytes.len() < 1024 * 1024,
            "compact RLE 4K archive should be small, got {} bytes",
            archive_bytes.len()
        );
        let loaded = decode_tessel_project(&archive_bytes).expect("reopen 4K .tessel");
        assert_eq!(
            loaded.lowpoly_meshes[&nid].normal_map.as_ref().map(|t| (
                t.width,
                t.height,
                t.rgba.len()
            )),
            Some((4096, 4096, 4096 * 4096 * 4))
        );

        // High-entropy base64 fallback roundtrips cleanly too.
        let mut noisy = Vec::with_capacity(16 * 16 * 4);
        for i in 0..(16 * 16) {
            noisy.extend_from_slice(&[(i & 255) as u8, ((i * 7) & 255) as u8, 200, 255]);
        }
        let noisy_tex = MeshTexture {
            width: 16,
            height: 16,
            rgba: noisy,
        };
        let noisy_json = serde_json::to_string(&noisy_tex).unwrap();
        assert!(noisy_json.contains("\"b64\""));
        let decoded_noisy: MeshTexture = serde_json::from_str(&noisy_json).unwrap();
        assert_eq!(decoded_noisy, noisy_tex);

        // Legacy flat JSON byte array deserializes cleanly.
        let legacy_json = r#"{"width":1,"height":1,"rgba":[10,20,30,255]}"#;
        let legacy_tex: MeshTexture = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy_tex.rgba, vec![10, 20, 30, 255]);

        // Regression MEDIUM-10: Invalid MeshTexture dimensions or mismatched length rejected.
        let bad_dim = r#"{"width":8192,"height":8192,"rgba":{"rle_rgba":[[1,255]]}}"#;
        assert!(serde_json::from_str::<MeshTexture>(bad_dim).is_err());
        let bad_len = r#"{"width":2,"height":2,"rgba":[1,2,3,4]}"#;
        assert!(serde_json::from_str::<MeshTexture>(bad_len).is_err());

        // Regression CRITICAL-1 (re-audit): Multi-texture RLE OOM amplification bomb fails closed
        // inside `with_mesh_tex_decode_budget` BEFORE allocating 640 MiB+.
        let bomb_textures = (0..10)
            .map(|_| r#"{"width":4096,"height":4096,"rgba":{"rle_rgba":[[16777216,4294967295]]}}"#)
            .collect::<Vec<_>>()
            .join(",");
        let bomb_json = format!("[{bomb_textures}]");
        let budgeted = tessel_core::with_mesh_tex_decode_budget(MAX_SCENE_MESH_TEX_BYTES, || {
            serde_json::from_str::<Vec<MeshTexture>>(&bomb_json)
        });
        assert!(
            budgeted.is_err(),
            "10x 4K RLE MeshTextures (640 MiB) must fail closed inside 512 MiB decode budget"
        );
    }

    #[test]
    fn decode_tessel_project_rejects_corrupt_rig_and_sanitizes_overrides() {
        let mut scene = SceneState::new();
        Command::ApplyBipedRig.apply(&mut scene).unwrap();
        // Inject invalid self-referencing CopyTransform constraint into scene before encoding
        scene.character_rig.as_mut().unwrap().constraints.push(
            tessel_core::BoneConstraint::CopyTransform {
                name: "CorruptSelf".into(),
                bone_id: tessel_core::BoneId(0),
                source_bone_id: tessel_core::BoneId(0),
                influence: 1.0,
                copy_rotation: true,
                copy_position: true,
                copy_scale: true,
                world_space: false,
            },
        );
        let encoded = encode_tessel_project(&scene).unwrap();
        assert!(
            decode_tessel_project(&encoded).is_err(),
            "corrupt rig with self-referencing CopyTransform must be rejected on .tessel load"
        );
    }

    #[test]
    fn tessel_project_b4_environment_backward_compat_and_roundtrip() {
        use std::io::Write;
        use tessel_core::{EnvironmentSettings, SkyPreset, ViewportBackgroundMode};

        // 1. Legacy `.tessel` archive whose `scene.json` lacks all B1 background fields must load
        //    as `ViewportBackgroundMode::Solid` + `Dark Studio` defaults while preserving legacy fields.
        let mut legacy_scene = SceneState::new();
        legacy_scene.environment.show_grid = false;
        legacy_scene.environment.ground_shadow_opacity = 0.42;
        let mut scene_val = serde_json::to_value(&legacy_scene).unwrap();
        let env_obj = scene_val
            .get_mut("environment")
            .and_then(|v| v.as_object_mut())
            .unwrap();
        for key in [
            "background_mode",
            "background_secondary_color",
            "sky_preset",
            "sky_sun_glow",
        ] {
            assert!(env_obj.remove(key).is_some(), "expected key {key}");
        }
        let manifest = ProjectManifest {
            format: PROJECT_FORMAT_ID.to_string(),
            schema_version: CURRENT_SCHEMA_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            active_mode: legacy_scene.active_mode,
            unit_scale: legacy_scene.unit_scale,
        };
        let pack_archive = |val: &serde_json::Value| -> Vec<u8> {
            let mut cursor = std::io::Cursor::new(Vec::new());
            {
                let mut zip = zip::ZipWriter::new(&mut cursor);
                let opts = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                zip.start_file("manifest.json", opts).unwrap();
                zip.write_all(&serde_json::to_vec(&manifest).unwrap())
                    .unwrap();
                zip.start_file("scene.json", opts).unwrap();
                zip.write_all(&serde_json::to_vec(val).unwrap()).unwrap();
                zip.finish().unwrap();
            }
            cursor.into_inner()
        };

        let legacy_loaded = decode_tessel_project(&pack_archive(&scene_val)).unwrap();
        assert_eq!(
            legacy_loaded.environment.background_mode,
            ViewportBackgroundMode::Solid
        );
        assert_eq!(
            legacy_loaded.environment.background_color,
            EnvironmentSettings::dark_studio().background_color
        );
        assert_eq!(
            legacy_loaded.environment.background_secondary_color,
            EnvironmentSettings::dark_studio().background_secondary_color
        );
        assert_eq!(legacy_loaded.environment.sky_preset, SkyPreset::Daylight);
        assert!(!legacy_loaded.environment.show_grid);
        assert!((legacy_loaded.environment.ground_shadow_opacity - 0.42).abs() < 1e-6);

        // Even older archive omitting the entire `environment` block loads cleanly as Dark Studio.
        scene_val.as_object_mut().unwrap().remove("environment");
        let oldest_loaded = decode_tessel_project(&pack_archive(&scene_val)).unwrap();
        assert_eq!(
            oldest_loaded.environment,
            EnvironmentSettings::dark_studio()
        );

        // 2. Roundtrip `.tessel` archives across Gradient, Checkerboard, Sky Sunset, and Sky Custom.
        let mut grad_env = EnvironmentSettings::dark_studio();
        grad_env.background_mode = ViewportBackgroundMode::Gradient;
        grad_env.background_color = [0.12, 0.15, 0.22];
        grad_env.background_secondary_color = [0.35, 0.42, 0.58];

        let mut checker_env = EnvironmentSettings::neutral_gray();
        checker_env.background_mode = ViewportBackgroundMode::Checkerboard;
        checker_env.background_secondary_color = [0.55, 0.57, 0.60];

        let sunset_env = EnvironmentSettings::from_sky_preset(SkyPreset::Sunset);

        let mut custom_sky_env = EnvironmentSettings::from_sky_preset(SkyPreset::Custom);
        custom_sky_env.sky_horizon_color = [0.88, 0.52, 0.28];
        custom_sky_env.sky_zenith_color = [0.10, 0.16, 0.44];
        custom_sky_env.sky_sun_glow = 1.45;

        for expected_env in [grad_env, checker_env, sunset_env, custom_sky_env] {
            let mut scene = SceneState::new();
            scene.environment = expected_env;
            let bytes = encode_tessel_project(&scene).unwrap();
            let loaded = decode_tessel_project(&bytes).unwrap();
            assert_eq!(loaded.environment, expected_env);
        }

        // 3. Tampered archive with out-of-range `sky_sun_glow` & C1a IBL/Hemisphere values
        //    are deterministically clamped on load.
        let mut tampered_scene = SceneState::new();
        tampered_scene.environment = EnvironmentSettings::from_sky_preset(SkyPreset::Custom);
        let mut tampered_val = serde_json::to_value(&tampered_scene).unwrap();
        tampered_val["environment"]["sky_sun_glow"] = serde_json::json!(99.0);
        tampered_val["environment"]["ibl_intensity"] = serde_json::json!(99.0);
        tampered_val["environment"]["ibl_rotation_deg"] = serde_json::json!(900.0);
        tampered_val["environment"]["hemisphere_intensity"] = serde_json::json!(99.0);
        let clamped_loaded = decode_tessel_project(&pack_archive(&tampered_val)).unwrap();
        assert!((clamped_loaded.environment.sky_sun_glow - 2.0).abs() < 1e-6);
        assert!((clamped_loaded.environment.ibl_intensity - 3.0).abs() < 1e-6);
        assert!((clamped_loaded.environment.ibl_rotation_deg - 360.0).abs() < 1e-6);
        assert!((clamped_loaded.environment.hemisphere_intensity - 3.0).abs() < 1e-6);

        // 4. Legacy archive omitting C1a fields defaults cleanly while modern C1a settings roundtrip.
        let mut c1a_legacy_val = serde_json::to_value(SceneState::new()).unwrap();
        let c1a_env_obj = c1a_legacy_val["environment"].as_object_mut().unwrap();
        for key in [
            "ibl_enabled",
            "ibl_intensity",
            "ibl_rotation_deg",
            "hemisphere_sky_color",
            "hemisphere_ground_color",
            "hemisphere_intensity",
        ] {
            c1a_env_obj.remove(key);
        }
        let c1a_legacy_loaded = decode_tessel_project(&pack_archive(&c1a_legacy_val)).unwrap();
        assert_eq!(
            c1a_legacy_loaded.environment,
            EnvironmentSettings::dark_studio()
        );

        let mut custom_c1a = EnvironmentSettings::from_sky_preset(SkyPreset::Sunset);
        custom_c1a.ibl_enabled = false;
        custom_c1a.ibl_intensity = 1.75;
        custom_c1a.ibl_rotation_deg = -135.0;
        custom_c1a.hemisphere_sky_color = [0.82, 0.45, 0.30];
        custom_c1a.hemisphere_ground_color = [0.22, 0.30, 0.42];
        custom_c1a.hemisphere_intensity = 1.6;
        let mut c1a_scene = SceneState::new();
        c1a_scene.environment = custom_c1a;
        let c1a_bytes = encode_tessel_project(&c1a_scene).unwrap();
        let c1a_loaded = decode_tessel_project(&c1a_bytes).unwrap();
        assert_eq!(c1a_loaded.environment, custom_c1a);

        // 5. C1b: legacy archive omitting `scene_lights` loads cleanly; roundtrip preserves Point/Spot/Rim lights;
        //    tampered out-of-range light values clamp cleanly; orphan light entry fails closed.
        let mut c1b_legacy_val = serde_json::to_value(SceneState::new()).unwrap();
        c1b_legacy_val
            .as_object_mut()
            .unwrap()
            .remove("scene_lights");
        let c1b_legacy_loaded = decode_tessel_project(&pack_archive(&c1b_legacy_val)).unwrap();
        assert!(c1b_legacy_loaded.scene_lights.is_empty());

        let mut c1b_scene = SceneState::new();
        let mut c1b_hist = tessel_core::HistoryStack::new();
        let spot_light = tessel_core::SceneLight {
            kind: tessel_core::SceneLightKind::Spot,
            color: [1.0, 0.75, 0.4],
            intensity: 8.5,
            range: 24.0,
            inner_cone_deg: 15.0,
            outer_cone_deg: 32.0,
            enabled: true,
        };
        c1b_hist
            .execute(
                &mut c1b_scene,
                tessel_core::Command::AddLightNode {
                    name: "StreetLamp".into(),
                    light: spot_light,
                    transform: tessel_core::Transform {
                        translation: glam::Vec3::new(2.0, 4.0, -1.0),
                        ..tessel_core::Transform::default()
                    },
                    parent: None,
                },
            )
            .unwrap();
        let lid = c1b_scene.selected_node.unwrap();
        let c1b_bytes = encode_tessel_project(&c1b_scene).unwrap();
        let c1b_loaded = decode_tessel_project(&c1b_bytes).unwrap();
        assert_eq!(c1b_loaded.scene_lights.get(&lid), Some(&spot_light));

        let mut tampered_light_val = serde_json::to_value(&c1b_scene).unwrap();
        let key = lid.0.to_string();
        tampered_light_val["scene_lights"][&key]["intensity"] = serde_json::json!(999.0);
        tampered_light_val["scene_lights"][&key]["inner_cone_deg"] = serde_json::json!(80.0);
        tampered_light_val["scene_lights"][&key]["outer_cone_deg"] = serde_json::json!(25.0);
        let clamped_light_loaded =
            decode_tessel_project(&pack_archive(&tampered_light_val)).unwrap();
        let cl = clamped_light_loaded.scene_lights[&lid];
        assert!((cl.intensity - 50.0).abs() < 1e-6);
        assert!((cl.outer_cone_deg - 25.0).abs() < 1e-6);
        assert!((cl.inner_cone_deg - 25.0).abs() < 1e-6);

        let mut orphan_light_val = serde_json::to_value(SceneState::new()).unwrap();
        orphan_light_val["scene_lights"] = serde_json::json!({
            "999": { "kind": "point", "intensity": 3.0 }
        });
        assert!(decode_tessel_project(&pack_archive(&orphan_light_val)).is_err());
    }

    #[test]
    fn pn2_canonical_poly_serialization_and_legacy_lowpoly_archive_roundtrip() {
        let mut scene = SceneState::new();
        let mut history = tessel_core::HistoryStack::new();
        history
            .execute(&mut scene, tessel_core::Command::SetMode(AppMode::Poly))
            .unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreatePrimitiveMesh {
                    name: "Crate".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let mesh_id = scene.selected_node.unwrap();

        // 1. New archives serialize canonical "Poly" and "PolyMesh".
        let archive_bytes = encode_tessel_project(&scene).unwrap();
        let mut zip = ZipArchive::new(Cursor::new(&archive_bytes)).unwrap();
        let mut manifest_json = String::new();
        zip.by_name("manifest.json")
            .unwrap()
            .read_to_string(&mut manifest_json)
            .unwrap();
        let manifest_val: serde_json::Value = serde_json::from_str(&manifest_json).unwrap();
        assert_eq!(manifest_val["active_mode"], "Poly");

        let mut scene_json = String::new();
        zip.by_name("scene.json")
            .unwrap()
            .read_to_string(&mut scene_json)
            .unwrap();
        let mut scene_val: serde_json::Value = serde_json::from_str(&scene_json).unwrap();
        assert_eq!(scene_val["active_mode"], "Poly");
        assert_eq!(
            scene_val["nodes"][mesh_id.0.to_string()]["kind"],
            "PolyMesh"
        );

        // 2. Legacy archives containing "LowPoly" and "LowPolyMesh" deserialize cleanly.
        let mut legacy_manifest = manifest_val.clone();
        legacy_manifest["active_mode"] = serde_json::json!("LowPoly");
        scene_val["active_mode"] = serde_json::json!("LowPoly");
        scene_val["nodes"][mesh_id.0.to_string()]["kind"] = serde_json::json!("LowPolyMesh");

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .last_modified_time(DateTime::default());
            writer.start_file("manifest.json", opts).unwrap();
            writer
                .write_all(&serde_json::to_vec(&legacy_manifest).unwrap())
                .unwrap();
            writer.start_file("scene.json", opts).unwrap();
            writer
                .write_all(&serde_json::to_vec(&scene_val).unwrap())
                .unwrap();
            writer.finish().unwrap();
        }

        let loaded = decode_tessel_project(&cursor.into_inner()).unwrap();
        assert_eq!(loaded.active_mode, AppMode::Poly);
        assert_eq!(loaded.nodes[&mesh_id].kind, tessel_core::NodeKind::PolyMesh);
        assert!(loaded.lowpoly_meshes.contains_key(&mesh_id));
    }
}
