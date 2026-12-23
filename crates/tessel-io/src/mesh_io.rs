use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

use glam::{Mat4, Quat, Vec3, Vec4};
use tessel_core::scene::{validate_node_name, MAX_NODE_NAME_LEN};
use tessel_core::{
    AlphaMode, AnimationClip, Bone, BoneChannel, BoneId, CharacterRig, Face, Keyframe,
    KeyframeInterpolation, MeshMaterial, MeshTexture, MorphTarget, PaletteIndex, PolyMesh,
    SceneState, Transform, VertexSkinWeights,
};

use crate::error::IoError;
use crate::gltf::CollectedMesh;
use crate::{prepare_scene_for_export, ExportOptions, ExportPreset};

/// Exports visible scene 3D geometry to Wavefront `.obj` text.
pub fn export_obj_string(
    scene: &SceneState,
    preset: ExportPreset,
) -> Result<(String, usize), IoError> {
    export_obj_string_with_options(scene, ExportOptions::from_preset(preset))
}

/// Exports scene 3D geometry to Wavefront `.obj` text honoring `ExportOptions` (`S4`).
pub fn export_obj_string_with_options(
    scene: &SceneState,
    opts: ExportOptions,
) -> Result<(String, usize), IoError> {
    let scale = opts.effective_scale()?;
    let prepared = prepare_scene_for_export(scene, &opts)?;
    let mesh = CollectedMesh::from_scene(prepared.scene.as_ref(), scale)?;
    let mut out = String::from("# Exported by Tessel\no TesselAsset\n");

    // Deduplicate coincident vertex positions (matching 6-decimal OBJ precision) so exported
    // `.obj` files share manifold vertices while preserving per-corner `vt` and `vn` indices (#31).
    let mut pos_map: BTreeMap<[i64; 3], u32> = BTreeMap::new();
    let mut unique_positions: Vec<[f32; 3]> = Vec::new();
    let mut corner_to_pos: Vec<u32> = Vec::with_capacity(mesh.positions.len());
    for p in &mesh.positions {
        let key = [
            (p[0] * 1_000_000.0).round() as i64,
            (p[1] * 1_000_000.0).round() as i64,
            (p[2] * 1_000_000.0).round() as i64,
        ];
        let v_idx = *pos_map.entry(key).or_insert_with(|| {
            unique_positions.push(*p);
            unique_positions.len() as u32
        });
        corner_to_pos.push(v_idx);
    }

    for p in &unique_positions {
        let _ = writeln!(out, "v {:.6} {:.6} {:.6}", p[0], p[1], p[2]);
    }
    for n in &mesh.normals {
        let _ = writeln!(out, "vn {:.6} {:.6} {:.6}", n[0], n[1], n[2]);
    }
    for uv in &mesh.uvs {
        let _ = writeln!(out, "vt {:.6} {:.6}", uv[0], uv[1]);
    }
    for tri in mesh.indices.as_chunks::<3>().0 {
        let c0 = tri[0] as usize;
        let c1 = tri[1] as usize;
        let c2 = tri[2] as usize;
        let va = corner_to_pos[c0];
        let vb = corner_to_pos[c1];
        let vc = corner_to_pos[c2];
        let ta = tri[0] + 1;
        let tb = tri[1] + 1;
        let tc = tri[2] + 1;
        let _ = writeln!(out, "f {va}/{ta}/{ta} {vb}/{tb}/{tb} {vc}/{tc}/{tc}");
    }

    Ok((out, mesh.indices.len() / 3))
}

/// Exports visible scene 3D geometry to binary `.stl` (suitable for 3D printing).
pub fn export_stl_bytes(
    scene: &SceneState,
    preset: ExportPreset,
) -> Result<(Vec<u8>, usize), IoError> {
    export_stl_bytes_with_options(scene, ExportOptions::from_preset(preset))
}

/// Exports scene 3D geometry to binary `.stl` honoring `ExportOptions` (`S4`).
pub fn export_stl_bytes_with_options(
    scene: &SceneState,
    opts: ExportOptions,
) -> Result<(Vec<u8>, usize), IoError> {
    let scale = opts.effective_scale()?;
    let prepared = prepare_scene_for_export(scene, &opts)?;
    let mesh = CollectedMesh::from_scene(prepared.scene.as_ref(), scale)?;
    let tri_count = mesh.indices.len() / 3;
    let mut out = Vec::with_capacity(84 + tri_count * 50);

    let mut header = [0u8; 80];
    let label = b"Exported by Tessel";
    header[..label.len()].copy_from_slice(label);
    out.extend_from_slice(&header);
    out.extend_from_slice(&(tri_count as u32).to_le_bytes());

    for tri in mesh.indices.as_chunks::<3>().0 {
        let p0 = mesh.positions[tri[0] as usize];
        let p1 = mesh.positions[tri[1] as usize];
        let p2 = mesh.positions[tri[2] as usize];
        let n = mesh.normals[tri[0] as usize];

        for v in [n, p0, p1, p2] {
            for f in v {
                out.extend_from_slice(&f.to_le_bytes());
            }
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }

    Ok((out, tri_count))
}

const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMPORT_VERTICES: usize = 500_000;
const MAX_IMPORT_FACES: usize = 500_000;
const MAX_IMPORT_ACCESSOR_ITEMS: usize = 2_000_000;
const MAX_IMPORT_MORPH_TARGETS: usize = 128;
const MAX_OBJ_FACE_VERTICES: usize = 256;
const MAX_IMPORT_RIG_BONES: usize = tessel_core::MAX_RIG_BONES;
const MAX_IMPORT_RIG_CLIPS: usize = tessel_core::MAX_RIG_CLIPS;
const MAX_IMPORT_KEYFRAMES_PER_CHANNEL: usize = tessel_core::MAX_KEYFRAMES_PER_CHANNEL;

/// Welds coincident imported vertex positions (1e-5 m quantization) while preserving per-face
/// corner UVs and dropping faces that collapse below 3 distinct vertices (`#31`).
fn weld_imported_geometry(vertices: Vec<Vec3>, faces: Vec<Face>) -> (Vec<Vec3>, Vec<Face>) {
    const QUANT_SCALE: f64 = 100_000.0;
    let mut bucket_map: BTreeMap<[i64; 3], usize> = BTreeMap::new();
    let mut remap: Vec<usize> = Vec::with_capacity(vertices.len());
    let mut welded_verts: Vec<Vec3> = Vec::with_capacity(vertices.len());
    for v in &vertices {
        let key = [
            (f64::from(v.x) * QUANT_SCALE).round() as i64,
            (f64::from(v.y) * QUANT_SCALE).round() as i64,
            (f64::from(v.z) * QUANT_SCALE).round() as i64,
        ];
        let new_idx = *bucket_map.entry(key).or_insert_with(|| {
            let idx = welded_verts.len();
            welded_verts.push(*v);
            idx
        });
        remap.push(new_idx);
    }

    let mut welded_faces = Vec::with_capacity(faces.len());
    for face in faces {
        let has_uvs = face.uvs.len() == face.vertices.len();
        let mut new_verts = Vec::with_capacity(face.vertices.len());
        let mut new_uvs = Vec::with_capacity(if has_uvs { face.uvs.len() } else { 0 });
        for (i, &vi) in face.vertices.iter().enumerate() {
            let mapped = remap[vi];
            if new_verts.last().copied() == Some(mapped) {
                continue;
            }
            new_verts.push(mapped);
            if has_uvs {
                new_uvs.push(face.uvs[i]);
            }
        }
        while new_verts.len() > 1 && new_verts.first() == new_verts.last() {
            new_verts.pop();
            if has_uvs {
                new_uvs.pop();
            }
        }
        if new_verts.len() >= 3 {
            let distinct: BTreeSet<usize> = new_verts.iter().copied().collect();
            if distinct.len() >= 3 {
                if has_uvs && new_uvs.len() == new_verts.len() {
                    welded_faces.push(Face::with_uvs(new_verts, face.material, new_uvs));
                } else {
                    welded_faces.push(Face::new(new_verts, face.material));
                }
            }
        }
    }
    (welded_verts, welded_faces)
}

/// Imports a Wavefront `.obj` text document into a `PolyMesh`, preserving `vt` UVs when present
/// and welding coincident vertices so triangle-soup exports round-trip as watertight topology (`#31`).
pub fn import_obj_str(obj_text: &str, material: PaletteIndex) -> Result<PolyMesh, IoError> {
    import_obj_str_with_options(obj_text, material, true)
}

/// Imports a Wavefront `.obj` text document into a `PolyMesh` with configurable coincident-vertex
/// welding (`weld_vertices: true` recommended for clean manifold topology, `#31`).
pub fn import_obj_str_with_options(
    obj_text: &str,
    material: PaletteIndex,
    weld_vertices: bool,
) -> Result<PolyMesh, IoError> {
    if obj_text.len() > MAX_IMPORT_BYTES {
        return Err(IoError::PayloadTooLarge(
            "OBJ text exceeds 64 MiB safety limit".into(),
        ));
    }
    let mut vertices = Vec::new();
    let mut tex_coords: Vec<[f32; 2]> = Vec::new();
    let mut faces = Vec::new();

    for raw_line in obj_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(tag) = parts.next() else {
            continue;
        };
        match tag {
            "v" => {
                let x: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid OBJ vertex x".into()))?;
                let y: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid OBJ vertex y".into()))?;
                let z: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid OBJ vertex z".into()))?;
                let v = Vec3::new(x, y, z);
                if !v.is_finite() {
                    return Err(IoError::InvalidFormat(
                        "non-finite OBJ vertex coordinate".into(),
                    ));
                }
                if vertices.len() >= MAX_IMPORT_VERTICES {
                    return Err(IoError::PayloadTooLarge(format!(
                        "OBJ vertex count exceeds limit {MAX_IMPORT_VERTICES}"
                    )));
                }
                vertices.push(v);
            }
            "vt" => {
                if tex_coords.len() >= MAX_IMPORT_ACCESSOR_ITEMS {
                    return Err(IoError::PayloadTooLarge(format!(
                        "OBJ texcoord count exceeds limit {MAX_IMPORT_ACCESSOR_ITEMS}"
                    )));
                }
                if let (Some(u), Some(v)) = (
                    parts.next().and_then(|s| s.parse::<f32>().ok()),
                    parts.next().and_then(|s| s.parse::<f32>().ok()),
                ) {
                    if u.is_finite() && v.is_finite() {
                        tex_coords.push([u, 1.0 - v]);
                    }
                }
            }
            "f" => {
                let mut indices = Vec::new();
                let mut face_uvs = Vec::new();
                for token in parts {
                    let mut segs = token.split('/');
                    let v_str = segs.next().unwrap_or("");
                    let raw_idx: isize = v_str
                        .parse()
                        .map_err(|_| IoError::InvalidFormat("invalid OBJ face index".into()))?;
                    let resolved = if raw_idx > 0 {
                        (raw_idx - 1) as usize
                    } else if raw_idx < 0 {
                        let back = raw_idx.unsigned_abs();
                        vertices
                            .len()
                            .checked_sub(back)
                            .ok_or_else(|| IoError::InvalidFormat("OBJ index underflow".into()))?
                    } else {
                        return Err(IoError::InvalidFormat("OBJ index cannot be 0".into()));
                    };
                    if resolved >= vertices.len() {
                        return Err(IoError::InvalidFormat(
                            "OBJ face index out of bounds".into(),
                        ));
                    }
                    if indices.len() >= MAX_OBJ_FACE_VERTICES {
                        return Err(IoError::PayloadTooLarge(format!(
                            "OBJ face vertex count exceeds limit {MAX_OBJ_FACE_VERTICES}"
                        )));
                    }
                    indices.push(resolved);
                    if let Some(vt_str) = segs.next().filter(|s| !s.is_empty()) {
                        if let Ok(vt_raw) = vt_str.parse::<isize>() {
                            let vt_idx = if vt_raw > 0 {
                                Some((vt_raw - 1) as usize)
                            } else if vt_raw < 0 {
                                tex_coords.len().checked_sub(vt_raw.unsigned_abs())
                            } else {
                                None
                            };
                            if let Some(uv) = vt_idx.and_then(|i| tex_coords.get(i).copied()) {
                                face_uvs.push(uv);
                            }
                        }
                    }
                }
                if indices.len() >= 3 {
                    if faces.len() >= MAX_IMPORT_FACES {
                        return Err(IoError::PayloadTooLarge(format!(
                            "OBJ face count exceeds limit {MAX_IMPORT_FACES}"
                        )));
                    }
                    if face_uvs.len() == indices.len() {
                        faces.push(Face::with_uvs(indices, material, face_uvs));
                    } else {
                        faces.push(Face::new(indices, material));
                    }
                }
            }
            _ => {}
        }
    }

    if vertices.is_empty() || faces.is_empty() {
        return Err(IoError::InvalidFormat(
            "OBJ file contains no valid mesh faces".into(),
        ));
    }
    let (vertices, faces) = if weld_vertices {
        weld_imported_geometry(vertices, faces)
    } else {
        (vertices, faces)
    };
    if vertices.is_empty() || faces.is_empty() {
        return Err(IoError::InvalidFormat(
            "OBJ file contains no valid non-degenerate mesh faces".into(),
        ));
    }
    Ok(PolyMesh::from_geometry(vertices, faces))
}

/// Imports a Wavefront `.obj` text document into one or more named `(part_name, PolyMesh)` parts
/// based on `o` / `g` directives so multi-part `.obj` files stay organized inside a single group (`MF3`).
pub fn import_obj_parts_str(
    obj_text: &str,
    material: PaletteIndex,
) -> Result<Vec<(String, PolyMesh)>, IoError> {
    if obj_text.len() > MAX_IMPORT_BYTES {
        return Err(IoError::PayloadTooLarge(
            "OBJ text exceeds 64 MiB safety limit".into(),
        ));
    }
    let mut all_vertices = Vec::new();
    let mut all_tex_coords: Vec<[f32; 2]> = Vec::new();
    let mut parts_raw: Vec<(String, Vec<Face>)> = Vec::new();
    let mut current_name = String::from("Mesh");
    let mut current_faces: Vec<Face> = Vec::new();
    let mut total_faces = 0usize;

    let flush_part =
        |parts_raw: &mut Vec<(String, Vec<Face>)>, name: &str, faces: &mut Vec<Face>| {
            if !faces.is_empty() {
                parts_raw.push((name.to_string(), std::mem::take(faces)));
            }
        };

    for raw_line in obj_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(tag) = parts.next() else {
            continue;
        };
        match tag {
            "o" | "g" => {
                let raw_name = parts.collect::<Vec<_>>().join(" ");
                let cleaned: String = raw_name
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(MAX_NODE_NAME_LEN)
                    .collect();
                let next_name = if validate_node_name(&cleaned).is_ok() {
                    cleaned
                } else {
                    format!("Part_{}", parts_raw.len() + 1)
                };
                if next_name != current_name {
                    flush_part(&mut parts_raw, &current_name, &mut current_faces);
                    current_name = next_name;
                }
            }
            "v" => {
                let x: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid OBJ vertex x".into()))?;
                let y: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid OBJ vertex y".into()))?;
                let z: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid OBJ vertex z".into()))?;
                let v = Vec3::new(x, y, z);
                if !v.is_finite() {
                    return Err(IoError::InvalidFormat(
                        "non-finite OBJ vertex coordinate".into(),
                    ));
                }
                if all_vertices.len() >= MAX_IMPORT_VERTICES {
                    return Err(IoError::PayloadTooLarge(format!(
                        "OBJ vertex count exceeds limit {MAX_IMPORT_VERTICES}"
                    )));
                }
                all_vertices.push(v);
            }
            "vt" => {
                if all_tex_coords.len() >= MAX_IMPORT_ACCESSOR_ITEMS {
                    return Err(IoError::PayloadTooLarge(format!(
                        "OBJ texcoord count exceeds limit {MAX_IMPORT_ACCESSOR_ITEMS}"
                    )));
                }
                if let (Some(u), Some(v)) = (
                    parts.next().and_then(|s| s.parse::<f32>().ok()),
                    parts.next().and_then(|s| s.parse::<f32>().ok()),
                ) {
                    if u.is_finite() && v.is_finite() {
                        all_tex_coords.push([u, 1.0 - v]);
                    }
                }
            }
            "f" => {
                let mut indices = Vec::new();
                let mut face_uvs = Vec::new();
                for token in parts {
                    let mut segs = token.split('/');
                    let v_str = segs.next().unwrap_or("");
                    let raw_idx: isize = v_str
                        .parse()
                        .map_err(|_| IoError::InvalidFormat("invalid OBJ face index".into()))?;
                    let resolved = if raw_idx > 0 {
                        (raw_idx - 1) as usize
                    } else if raw_idx < 0 {
                        let back = raw_idx.unsigned_abs();
                        all_vertices
                            .len()
                            .checked_sub(back)
                            .ok_or_else(|| IoError::InvalidFormat("OBJ index underflow".into()))?
                    } else {
                        return Err(IoError::InvalidFormat("OBJ index cannot be 0".into()));
                    };
                    if resolved >= all_vertices.len() {
                        return Err(IoError::InvalidFormat(
                            "OBJ face index out of bounds".into(),
                        ));
                    }
                    if indices.len() >= MAX_OBJ_FACE_VERTICES {
                        return Err(IoError::PayloadTooLarge(format!(
                            "OBJ face vertex count exceeds limit {MAX_OBJ_FACE_VERTICES}"
                        )));
                    }
                    indices.push(resolved);
                    if let Some(vt_str) = segs.next().filter(|s| !s.is_empty()) {
                        if let Ok(vt_raw) = vt_str.parse::<isize>() {
                            let vt_idx = if vt_raw > 0 {
                                Some((vt_raw - 1) as usize)
                            } else if vt_raw < 0 {
                                all_tex_coords.len().checked_sub(vt_raw.unsigned_abs())
                            } else {
                                None
                            };
                            if let Some(uv) = vt_idx.and_then(|i| all_tex_coords.get(i).copied()) {
                                face_uvs.push(uv);
                            }
                        }
                    }
                }
                if indices.len() >= 3 {
                    if total_faces >= MAX_IMPORT_FACES {
                        return Err(IoError::PayloadTooLarge(format!(
                            "OBJ face count exceeds limit {MAX_IMPORT_FACES}"
                        )));
                    }
                    total_faces += 1;
                    if face_uvs.len() == indices.len() {
                        current_faces.push(Face::with_uvs(indices, material, face_uvs));
                    } else {
                        current_faces.push(Face::new(indices, material));
                    }
                }
            }
            _ => {}
        }
    }
    flush_part(&mut parts_raw, &current_name, &mut current_faces);

    if parts_raw.is_empty() {
        return Err(IoError::InvalidFormat(
            "OBJ file contains no valid mesh faces".into(),
        ));
    }

    // Compact vertex buffers per part so each part owns only its referenced vertices.
    let mut out = Vec::with_capacity(parts_raw.len());
    for (part_name, faces) in parts_raw {
        let mut local_verts = Vec::new();
        let mut remap: BTreeMap<usize, usize> = BTreeMap::new();
        let mut remapped_faces = Vec::with_capacity(faces.len());
        for mut face in faces {
            for vi in &mut face.vertices {
                let next_idx = *remap.entry(*vi).or_insert_with(|| {
                    let idx = local_verts.len();
                    local_verts.push(all_vertices[*vi]);
                    idx
                });
                *vi = next_idx;
            }
            remapped_faces.push(face);
        }
        let (welded_verts, welded_faces) = weld_imported_geometry(local_verts, remapped_faces);
        if !welded_verts.is_empty() && !welded_faces.is_empty() {
            out.push((
                part_name,
                PolyMesh::from_geometry(welded_verts, welded_faces),
            ));
        }
    }
    if out.is_empty() {
        return Err(IoError::InvalidFormat(
            "OBJ file contains no valid non-degenerate mesh faces".into(),
        ));
    }
    Ok(out)
}

/// Validates that a GLB `bufferView` is backed by the embedded binary chunk (`Source::Bin`)
/// and lies completely within `blob`, returning its exact byte slice (`TE-01`).
fn glb_buffer_view_slice<'a>(
    view: &gltf::buffer::View<'_>,
    blob: Option<&'a [u8]>,
    label: &str,
) -> Result<&'a [u8], IoError> {
    if !matches!(view.buffer().source(), gltf::buffer::Source::Bin) {
        return Err(IoError::InvalidFormat(format!(
            "GLB {label} bufferView must reference binary chunk (external URI buffers are not supported)"
        )));
    }
    let Some(buf) = blob else {
        return Err(IoError::InvalidFormat(
            "GLB missing binary buffer chunk".into(),
        ));
    };
    let view_end = view
        .offset()
        .checked_add(view.length())
        .ok_or_else(|| IoError::InvalidFormat(format!("GLB {label} bufferView offset overflow")))?;
    if view_end > buf.len() {
        return Err(IoError::InvalidFormat(format!(
            "GLB {label} bufferView extends past binary chunk"
        )));
    }
    buf.get(view.offset()..view_end).ok_or_else(|| {
        IoError::InvalidFormat(format!("GLB {label} bufferView extends past binary chunk"))
    })
}

/// Applies glTF 2.0 `accessor.sparse` overrides to a decoded `VEC3` buffer (`TE-01`).
/// Only `F32` `VEC3` values with `U8`/`U16`/`U32` index types backed by `Source::Bin` are supported.
fn apply_glb_vec3_sparse_overrides(
    acc: &gltf::Accessor<'_>,
    sparse: &gltf::accessor::sparse::Sparse<'_>,
    blob: Option<&[u8]>,
    out: &mut [[f32; 3]],
) -> Result<(), IoError> {
    if acc.data_type() != gltf::accessor::DataType::F32 {
        return Err(IoError::InvalidFormat(
            "GLB sparse VEC3 accessor only supports F32 component type".into(),
        ));
    }
    let sparse_count = sparse.count();
    if sparse_count > MAX_IMPORT_ACCESSOR_ITEMS {
        return Err(IoError::PayloadTooLarge(format!(
            "GLB sparse accessor count {sparse_count} exceeds limit {MAX_IMPORT_ACCESSOR_ITEMS}"
        )));
    }
    if sparse_count > out.len() {
        return Err(IoError::InvalidFormat(
            "GLB sparse override count exceeds accessor count".into(),
        ));
    }

    let indices = sparse.indices();
    let idx_slice = glb_buffer_view_slice(&indices.view(), blob, "sparse indices")?;
    let idx_size: usize = match indices.index_type() {
        gltf::accessor::sparse::IndexType::U8 => 1,
        gltf::accessor::sparse::IndexType::U16 => 2,
        gltf::accessor::sparse::IndexType::U32 => 4,
    };
    let idx_bytes = sparse_count
        .checked_mul(idx_size)
        .ok_or_else(|| IoError::InvalidFormat("GLB sparse indices byte range overflow".into()))?;
    let idx_end = indices
        .offset()
        .checked_add(idx_bytes)
        .ok_or_else(|| IoError::InvalidFormat("GLB sparse indices byte range overflow".into()))?;
    if idx_end > idx_slice.len() {
        return Err(IoError::InvalidFormat(
            "GLB sparse indices extend past bufferView length".into(),
        ));
    }

    let values = sparse.values();
    let val_slice = glb_buffer_view_slice(&values.view(), blob, "sparse values")?;
    const VEC3_F32_SIZE: usize = 12;
    let val_bytes = sparse_count
        .checked_mul(VEC3_F32_SIZE)
        .ok_or_else(|| IoError::InvalidFormat("GLB sparse values byte range overflow".into()))?;
    let val_end = values
        .offset()
        .checked_add(val_bytes)
        .ok_or_else(|| IoError::InvalidFormat("GLB sparse values byte range overflow".into()))?;
    if val_end > val_slice.len() {
        return Err(IoError::InvalidFormat(
            "GLB sparse values extend past bufferView length".into(),
        ));
    }

    for i in 0..sparse_count {
        let idx_off = indices
            .offset()
            .checked_add(i.saturating_mul(idx_size))
            .ok_or_else(|| {
                IoError::InvalidFormat("GLB sparse indices byte range overflow".into())
            })?;
        let idx_chunk = idx_slice.get(idx_off..idx_off + idx_size).ok_or_else(|| {
            IoError::InvalidFormat("GLB sparse indices extend past bufferView length".into())
        })?;
        let target_idx = match indices.index_type() {
            gltf::accessor::sparse::IndexType::U8 => usize::from(idx_chunk[0]),
            gltf::accessor::sparse::IndexType::U16 => {
                usize::from(u16::from_le_bytes([idx_chunk[0], idx_chunk[1]]))
            }
            gltf::accessor::sparse::IndexType::U32 => {
                u32::from_le_bytes([idx_chunk[0], idx_chunk[1], idx_chunk[2], idx_chunk[3]])
                    as usize
            }
        };
        let slot = out.get_mut(target_idx).ok_or_else(|| {
            IoError::InvalidFormat("GLB sparse index out of accessor bounds".into())
        })?;

        let val_off = values
            .offset()
            .checked_add(i.saturating_mul(VEC3_F32_SIZE))
            .ok_or_else(|| {
                IoError::InvalidFormat("GLB sparse values byte range overflow".into())
            })?;
        let v = val_slice
            .get(val_off..val_off + VEC3_F32_SIZE)
            .ok_or_else(|| {
                IoError::InvalidFormat("GLB sparse values extend past bufferView length".into())
            })?;
        *slot = [
            f32::from_le_bytes([v[0], v[1], v[2], v[3]]),
            f32::from_le_bytes([v[4], v[5], v[6], v[7]]),
            f32::from_le_bytes([v[8], v[9], v[10], v[11]]),
        ];
    }
    Ok(())
}

/// Reads a `VEC3` accessor supporting both standard `F32`, `KHR_mesh_quantization`
/// integer (`I8`, `U8`, `I16`, `U16`) normalized/unnormalized component layouts (`MF3`),
/// and bounded glTF 2.0 `sparse` overrides (`TE-01`).
fn read_glb_vec3_accessor(
    acc: &gltf::Accessor<'_>,
    blob: Option<&[u8]>,
) -> Result<Vec<[f32; 3]>, IoError> {
    if acc.dimensions() != gltf::accessor::Dimensions::Vec3 {
        return Err(IoError::InvalidFormat(
            "expected VEC3 accessor for GLB positions".into(),
        ));
    }
    let count = acc.count();
    if count > MAX_IMPORT_ACCESSOR_ITEMS {
        return Err(IoError::PayloadTooLarge(format!(
            "GLB accessor count {count} exceeds limit {MAX_IMPORT_ACCESSOR_ITEMS}"
        )));
    }
    let comp_size = acc.data_type().size();
    let elem_size = comp_size
        .checked_mul(3)
        .ok_or_else(|| IoError::InvalidFormat("GLB accessor element size overflow".into()))?;

    let mut out =
        if let Some(view) = acc.view() {
            let view_slice = glb_buffer_view_slice(&view, blob, "accessor")?;
            let stride = view.stride().unwrap_or(elem_size);
            if stride < elem_size {
                return Err(IoError::InvalidFormat(
                    "GLB bufferView stride smaller than VEC3 element size".into(),
                ));
            }
            if acc.offset() > view_slice.len() {
                return Err(IoError::InvalidFormat(
                    "GLB accessor offset extends past bufferView length".into(),
                ));
            }
            if count > 0 {
                let span = (count - 1).checked_mul(stride).ok_or_else(|| {
                    IoError::InvalidFormat("GLB accessor byte range overflow".into())
                })?;
                let last_start = acc.offset().checked_add(span).ok_or_else(|| {
                    IoError::InvalidFormat("GLB accessor byte range overflow".into())
                })?;
                let last_end = last_start.checked_add(elem_size).ok_or_else(|| {
                    IoError::InvalidFormat("GLB accessor byte range overflow".into())
                })?;
                if last_end > view_slice.len() {
                    return Err(IoError::InvalidFormat(
                        "GLB accessor extends past bufferView length".into(),
                    ));
                }
            }
            let normalized = acc.normalized();
            let mut decoded = Vec::with_capacity(count);
            for i in 0..count {
                let step = i.checked_mul(stride).ok_or_else(|| {
                    IoError::InvalidFormat("GLB accessor byte range overflow".into())
                })?;
                let start = acc.offset().checked_add(step).ok_or_else(|| {
                    IoError::InvalidFormat("GLB accessor byte range overflow".into())
                })?;
                let end = start.checked_add(elem_size).ok_or_else(|| {
                    IoError::InvalidFormat("GLB accessor byte range overflow".into())
                })?;
                let slice = view_slice.get(start..end).ok_or_else(|| {
                    IoError::InvalidFormat("GLB accessor extends past bufferView length".into())
                })?;
                let decode = |c: usize| -> f32 {
                    let off = c * comp_size;
                    match acc.data_type() {
                        gltf::accessor::DataType::F32 => f32::from_le_bytes([
                            slice[off],
                            slice[off + 1],
                            slice[off + 2],
                            slice[off + 3],
                        ]),
                        gltf::accessor::DataType::I8 => {
                            let v = slice[off] as i8;
                            if normalized {
                                (f32::from(v) / 127.0).max(-1.0)
                            } else {
                                f32::from(v)
                            }
                        }
                        gltf::accessor::DataType::U8 => {
                            let v = slice[off];
                            if normalized {
                                f32::from(v) / 255.0
                            } else {
                                f32::from(v)
                            }
                        }
                        gltf::accessor::DataType::I16 => {
                            let v = i16::from_le_bytes([slice[off], slice[off + 1]]);
                            if normalized {
                                (f32::from(v) / 32767.0).max(-1.0)
                            } else {
                                f32::from(v)
                            }
                        }
                        gltf::accessor::DataType::U16 => {
                            let v = u16::from_le_bytes([slice[off], slice[off + 1]]);
                            if normalized {
                                f32::from(v) / 65535.0
                            } else {
                                f32::from(v)
                            }
                        }
                        gltf::accessor::DataType::U32 => u32::from_le_bytes([
                            slice[off],
                            slice[off + 1],
                            slice[off + 2],
                            slice[off + 3],
                        ]) as f32,
                    }
                };
                decoded.push([decode(0), decode(1), decode(2)]);
            }
            decoded
        } else {
            vec![[0.0; 3]; count]
        };

    if let Some(sparse) = acc.sparse() {
        apply_glb_vec3_sparse_overrides(acc, &sparse, blob, &mut out)?;
    }

    Ok(out)
}

/// Decodes a `gltf::Texture` backed by a GLB binary `bufferView` into a bounded [`MeshTexture`].
fn decode_glb_embedded_texture(
    tex: &gltf::Texture<'_>,
    blob: Option<&[u8]>,
    decoded_cache: &mut BTreeMap<usize, MeshTexture>,
) -> Result<Option<MeshTexture>, IoError> {
    let img_idx = tex.source().index();
    if let Some(existing) = decoded_cache.get(&img_idx) {
        return Ok(Some(existing.clone()));
    }
    let gltf::image::Source::View { view, .. } = tex.source().source() else {
        return Ok(None);
    };
    let Some(buf) = blob else {
        return Ok(None);
    };
    let end = view
        .offset()
        .checked_add(view.length())
        .ok_or_else(|| IoError::InvalidFormat("GLB image bufferView overflow".into()))?;
    let raw = buf
        .get(view.offset()..end)
        .ok_or_else(|| IoError::InvalidFormat("GLB image extends past binary chunk".into()))?;
    if raw.len() as u64 > MAX_IMPORT_IMAGE_FILE_BYTES {
        return Err(IoError::PayloadTooLarge(
            "GLB embedded image exceeds 32 MiB safety limit".into(),
        ));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(raw)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMPORT_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMPORT_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMPORT_IMAGE_ALLOC_BYTES);
    reader.limits(limits);
    let mut img = reader.decode()?;
    if img.width() > MAX_IMPORT_IMAGE_DIM || img.height() > MAX_IMPORT_IMAGE_DIM {
        img = img.thumbnail(MAX_IMPORT_IMAGE_DIM, MAX_IMPORT_IMAGE_DIM);
    }
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err(IoError::InvalidDimensions(width, height));
    }
    let decoded = MeshTexture {
        width,
        height,
        rgba: rgba.into_raw(),
    };
    decoded_cache.insert(img_idx, decoded.clone());
    Ok(Some(decoded))
}

/// Extracts PBR & optical material properties (`metallic`, `roughness`, `emissive`,
/// `emissive_intensity`, `transmission`, `ior`, `alpha_mode`, `double_sided`, `unlit`) from a
/// glTF material and its raw JSON extensions (`MF3`, §6.2).
fn extract_glb_mesh_material(
    mat: &gltf::Material<'_>,
    raw_materials: Option<&[serde_json::Value]>,
) -> MeshMaterial {
    let pbr = mat.pbr_metallic_roughness();
    let mut out = MeshMaterial {
        metallic: pbr.metallic_factor().clamp(0.0, 1.0),
        roughness: pbr.roughness_factor().clamp(0.05, 1.0),
        emissive: mat.emissive_factor(),
        double_sided: mat.double_sided(),
        alpha_mode: match mat.alpha_mode() {
            gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
            gltf::material::AlphaMode::Mask => AlphaMode::Mask {
                cutoff: mat.alpha_cutoff().unwrap_or(0.5).clamp(0.0, 1.0),
            },
            gltf::material::AlphaMode::Blend => AlphaMode::Blend,
        },
        ..MeshMaterial::default()
    };
    if let Some(mat_idx) = mat.index() {
        if let Some(exts) = raw_materials
            .and_then(|arr| arr.get(mat_idx))
            .and_then(|m| m.get("extensions"))
            .and_then(|e| e.as_object())
        {
            if exts.contains_key("KHR_materials_unlit") {
                out.unlit = true;
            }
            if let Some(strength) = exts
                .get("KHR_materials_emissive_strength")
                .and_then(|v| v.get("emissiveStrength"))
                .and_then(|v| v.as_f64())
            {
                if strength.is_finite() {
                    out.emissive_intensity = (strength as f32).clamp(0.0, 20.0);
                }
            }
            if let Some(tf) = exts
                .get("KHR_materials_transmission")
                .and_then(|v| v.get("transmissionFactor"))
                .and_then(|v| v.as_f64())
            {
                if tf.is_finite() {
                    out.transmission = (tf as f32).clamp(0.0, 1.0);
                }
            }
            if let Some(ior) = exts
                .get("KHR_materials_ior")
                .and_then(|v| v.get("ior"))
                .and_then(|v| v.as_f64())
            {
                if ior.is_finite() {
                    out.ior = (ior as f32).clamp(1.0, 2.5);
                }
            }
        }
        if let Some(extras) = raw_materials
            .and_then(|arr| arr.get(mat_idx))
            .and_then(|m| m.get("extras"))
            .and_then(|e| e.as_object())
        {
            if let Some(w) = extras
                .get("tessel_wrap_sss_strength")
                .and_then(|v| v.as_f64())
            {
                if w.is_finite() {
                    out.wrap_sss_strength = (w as f32).clamp(0.0, 1.0);
                }
            }
            if let Some(arr) = extras.get("tessel_sss_tint").and_then(|v| v.as_array()) {
                if arr.len() == 3 {
                    if let (Some(r), Some(g), Some(b)) =
                        (arr[0].as_f64(), arr[1].as_f64(), arr[2].as_f64())
                    {
                        if r.is_finite() && g.is_finite() && b.is_finite() {
                            out.sss_tint = [
                                (r as f32).clamp(0.0, 1.0),
                                (g as f32).clamp(0.0, 1.0),
                                (b as f32).clamp(0.0, 1.0),
                            ];
                        }
                    }
                }
            }
            if let Some(f) = extras
                .get("tessel_fresnel_fade_power")
                .and_then(|v| v.as_f64())
            {
                if f.is_finite() {
                    out.fresnel_fade_power = (f as f32).clamp(0.0, 8.0);
                }
            }
            if let Some(s) = extras
                .get("tessel_dissolve_noise_scale")
                .and_then(|v| v.as_f64())
            {
                if s.is_finite() {
                    out.dissolve_noise_scale = (s as f32).clamp(0.5, 64.0);
                }
            }
            if let Some(t) = extras
                .get("tessel_dissolve_threshold")
                .and_then(|v| v.as_f64())
            {
                if t.is_finite() {
                    out.dissolve_threshold = (t as f32).clamp(0.0, 1.0);
                }
            }
            if let Some(bb) = extras
                .get("tessel_billboard_mode")
                .and_then(|v| v.as_str())
                .and_then(tessel_core::BillboardMode::parse)
            {
                out.billboard_mode = bb;
            }
            if let Some(lm_int) = extras
                .get("tessel_lightmap_intensity")
                .and_then(|v| v.as_f64())
            {
                if lm_int.is_finite() {
                    out.lightmap_intensity = (lm_int as f32).clamp(0.0, 4.0);
                }
            }
        }
    }
    out
}

/// Single sub-mesh item extracted from a `.glb` file for contextual modular import (`MF3`).
#[derive(Debug, Clone)]
pub struct ImportedGlbPart {
    pub name: String,
    pub transform: Transform,
    pub mesh: PolyMesh,
}

/// Complete multi-part `.glb` module extracted into a single group container (`MF3`, §6.2),
/// preserving full PBR materials, textures, glass/IOR, morphs, skin weights, and optional rig.
#[derive(Debug, Clone)]
pub struct ImportedGlbModule {
    pub parts: Vec<ImportedGlbPart>,
    pub rig: Option<CharacterRig>,
    pub total_triangles: usize,
}

/// Parses a GLB binary container via `gltf::Gltf::from_slice`, cleanly permitting
/// `KHR_mesh_quantization` in `extensionsRequired` (which `gltf` 1.4 flags as unsupported by
/// default even though our accessor decoder fully decodes quantized integer attributes) while
/// still rejecting any other unsupported required extension (`MF3`, `B7`).
fn parse_glb_allowing_quantization(bytes: &[u8]) -> Result<gltf::Gltf, IoError> {
    match gltf::Gltf::from_slice(bytes) {
        Ok(doc) => Ok(doc),
        Err(gltf::Error::Validation(errs)) => {
            let glb = gltf::Glb::from_slice(bytes)
                .map_err(|e| IoError::InvalidFormat(format!("invalid GLB: {e}")))?;
            let root: gltf::json::Root = serde_json::from_slice(&glb.json)
                .map_err(|e| IoError::InvalidFormat(format!("invalid GLB JSON: {e}")))?;
            let has_only_supported_required_exts = !root.extensions_required.is_empty()
                && root
                    .extensions_required
                    .iter()
                    .all(|ext| ext == "KHR_mesh_quantization");
            if !has_only_supported_required_exts {
                return Err(IoError::InvalidFormat(format!("invalid GLB: {:?}", errs)));
            }
            // Reject any validation failure that is NOT caused by `KHR_mesh_quantization`
            // (i.e. unsupported extension error or integer componentType on POSITION/NORMAL/TEXCOORD).
            let allowed_err = |path: &gltf::json::Path, err: &gltf::json::validation::Error| {
                let p = path.as_str();
                matches!(err, gltf::json::validation::Error::Unsupported)
                    && p.starts_with("extensionsRequired")
                    || matches!(err, gltf::json::validation::Error::Invalid)
                        && (p.contains("attributes.POSITION")
                            || p.contains("attributes.NORMAL")
                            || p.contains("attributes.TANGENT")
                            || p.contains("attributes.TEXCOORD_"))
            };
            if !errs.iter().all(|(path, err)| allowed_err(path, err)) {
                return Err(IoError::InvalidFormat(format!("invalid GLB: {:?}", errs)));
            }
            Ok(gltf::Gltf {
                document: gltf::Document::from_json_without_validation(root),
                blob: glb.bin.map(|b| b.into_owned()),
            })
        }
        Err(e) => Err(IoError::InvalidFormat(format!("invalid GLB: {e}"))),
    }
}

/// Imports a binary glTF 2.0 (`.glb`) buffer as a rich multi-part module preserving per-primitive
/// PBR materials, embedded textures (albedo/normal/AO), glass transmission/IOR, vertex colors,
/// quantized `KHR_mesh_quantization` positions, morph targets, skin weights, and optional rig (`MF3`).
pub fn import_glb_module_bytes(
    bytes: &[u8],
    default_material: PaletteIndex,
) -> Result<ImportedGlbModule, IoError> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(IoError::PayloadTooLarge(
            "GLB buffer exceeds 64 MiB safety limit".into(),
        ));
    }
    let gltf = parse_glb_allowing_quantization(bytes)?;
    let blob = gltf.blob.as_deref();

    // Parse raw JSON chunk (if present) to inspect KHR_materials_* extensions cleanly without
    // extra gltf crate feature flags.
    let raw_json: Option<serde_json::Value> = (bytes.len() >= 20)
        .then(|| {
            let json_len =
                u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
            bytes
                .get(20..20usize.saturating_add(json_len))
                .and_then(|slice| serde_json::from_slice::<serde_json::Value>(slice).ok())
        })
        .flatten();
    let raw_materials = raw_json
        .as_ref()
        .and_then(|v| v.get("materials"))
        .and_then(|v| v.as_array())
        .map(Vec::as_slice);

    // Compute world matrices for every glTF node in the scene graph (with cycle protection).
    let mut parent_map: BTreeMap<usize, usize> = BTreeMap::new();
    let mut node_local_mats: BTreeMap<usize, Mat4> = BTreeMap::new();
    let mut mesh_nodes: Vec<(usize, Option<String>, usize, bool)> = Vec::new();
    for node in gltf.nodes() {
        node_local_mats.insert(
            node.index(),
            Mat4::from_cols_array_2d(&node.transform().matrix()),
        );
        for child in node.children() {
            parent_map.entry(child.index()).or_insert(node.index());
        }
        if let Some(mesh) = node.mesh() {
            mesh_nodes.push((
                node.index(),
                node.name().map(str::to_string),
                mesh.index(),
                node.skin().is_some(),
            ));
        }
    }
    let world_matrix_for = |node_idx: usize| -> Mat4 {
        let mut chain = Vec::new();
        let mut cur = Some(node_idx);
        let mut hops = 0usize;
        while let Some(id) = cur {
            if hops >= 64 {
                break;
            }
            if let Some(&m) = node_local_mats.get(&id) {
                chain.push(m);
            }
            cur = parent_map.get(&id).copied();
            hops += 1;
        }
        let mut mat = Mat4::IDENTITY;
        for m in chain.into_iter().rev() {
            mat *= m;
        }
        mat
    };

    let meshes_by_idx: BTreeMap<usize, gltf::Mesh<'_>> =
        gltf.meshes().map(|m| (m.index(), m)).collect();
    let mut decoded_tex_cache: BTreeMap<usize, MeshTexture> = BTreeMap::new();
    let mut parts: Vec<ImportedGlbPart> = Vec::new();
    let mut total_vertices = 0usize;
    let mut total_triangles = 0usize;

    let work_items: Vec<(String, usize, Mat4, bool)> = if !mesh_nodes.is_empty() {
        mesh_nodes
            .into_iter()
            .map(|(nidx, nname, midx, is_skinned)| {
                let label = nname
                    .or_else(|| {
                        meshes_by_idx
                            .get(&midx)
                            .and_then(|m| m.name().map(str::to_string))
                    })
                    .unwrap_or_else(|| format!("Mesh_{nidx}"));
                let mat = if is_skinned {
                    Mat4::IDENTITY
                } else {
                    world_matrix_for(nidx)
                };
                (label, midx, mat, is_skinned)
            })
            .collect()
    } else {
        meshes_by_idx
            .iter()
            .map(|(&midx, m)| {
                let label = m
                    .name()
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Mesh_{midx}"));
                (label, midx, Mat4::IDENTITY, false)
            })
            .collect()
    };

    for (base_name, mesh_idx, world_mat, _is_skinned) in work_items {
        let Some(mesh) = meshes_by_idx.get(&mesh_idx) else {
            continue;
        };
        let prim_count = mesh.primitives().len();
        let mesh_weights = mesh.weights().unwrap_or(&[]);
        for (p_idx, prim) in mesh.primitives().enumerate() {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let Some(pos_acc) = prim.get(&gltf::Semantic::Positions) else {
                continue;
            };
            if pos_acc.count() > MAX_IMPORT_ACCESSOR_ITEMS
                || total_vertices.saturating_add(pos_acc.count()) > MAX_IMPORT_VERTICES
            {
                return Err(IoError::PayloadTooLarge(format!(
                    "GLB vertex count exceeds limit {MAX_IMPORT_VERTICES}"
                )));
            }
            if let Some(idx_acc) = prim.indices() {
                if idx_acc.count() > MAX_IMPORT_ACCESSOR_ITEMS
                    || total_triangles.saturating_add(idx_acc.count() / 3) > MAX_IMPORT_FACES
                {
                    return Err(IoError::PayloadTooLarge(format!(
                        "GLB face count exceeds limit {MAX_IMPORT_FACES}"
                    )));
                }
            }
            for semantic in [
                gltf::Semantic::Joints(0),
                gltf::Semantic::Weights(0),
                gltf::Semantic::Colors(0),
                gltf::Semantic::TexCoords(0),
            ] {
                if let Some(acc) = prim.get(&semantic) {
                    if acc.count() > MAX_IMPORT_ACCESSOR_ITEMS {
                        return Err(IoError::InvalidFormat(format!(
                            "GLB accessor count {} exceeds limit {MAX_IMPORT_ACCESSOR_ITEMS}",
                            acc.count()
                        )));
                    }
                }
            }
            if prim.morph_targets().len() > MAX_IMPORT_MORPH_TARGETS {
                return Err(IoError::PayloadTooLarge(format!(
                    "GLB morph target count exceeds limit {MAX_IMPORT_MORPH_TARGETS}"
                )));
            }

            let raw_positions = read_glb_vec3_accessor(&pos_acc, blob)?;
            if raw_positions.len() < 3 {
                continue;
            }
            // Bake world_mat into vertices when non-decomposable or quantized node scale is used,
            // otherwise preserve clean positive TRS on the node for Godot/Studio fidelity.
            let (node_transform, bake_mat) = match decompose_positive_trs(world_mat) {
                Some(tr) => (tr, None),
                None => (Transform::default(), Some(world_mat)),
            };
            let mut vertices = Vec::with_capacity(raw_positions.len());
            for p in raw_positions {
                let mut v = Vec3::from_array(p);
                if let Some(bm) = bake_mat {
                    v = bm.transform_point3(v);
                }
                if !v.is_finite() {
                    return Err(IoError::InvalidFormat(
                        "non-finite GLB vertex position".into(),
                    ));
                }
                vertices.push(v);
            }
            total_vertices = total_vertices.saturating_add(vertices.len());
            let added = vertices.len();
            let reader = prim.reader(|_| blob);

            let mut skin_weights = BTreeMap::new();
            if let (Some(joints), Some(weights)) = (reader.read_joints(0), reader.read_weights(0)) {
                let joints: Vec<[u16; 4]> = joints.into_u16().collect();
                let weights: Vec<[f32; 4]> = weights.into_f32().collect();
                for (i, (j, w)) in joints.iter().zip(weights.iter()).enumerate() {
                    if i >= added || !w.iter().all(|x| x.is_finite()) {
                        continue;
                    }
                    if w.iter().any(|x| *x > 0.0) {
                        skin_weights.insert(
                            i,
                            VertexSkinWeights {
                                joints: *j,
                                weights: *w,
                            },
                        );
                    }
                }
            }

            let mut vertex_colors = BTreeMap::new();
            if let Some(colors) = reader.read_colors(0) {
                for (i, c) in colors.into_rgba_f32().enumerate() {
                    if i >= added {
                        break;
                    }
                    if c.iter().all(|x| x.is_finite()) {
                        vertex_colors.insert(
                            i,
                            [
                                c[0].clamp(0.0, 1.0),
                                c[1].clamp(0.0, 1.0),
                                c[2].clamp(0.0, 1.0),
                                c[3].clamp(0.0, 1.0),
                            ],
                        );
                    }
                }
            }

            let mut morphs = Vec::new();
            for (t_idx, (m_pos, m_norm, _)) in reader.read_morph_targets().enumerate() {
                let Some(m_pos) = m_pos else {
                    continue;
                };
                let mut deltas = BTreeMap::new();
                for (i, d) in m_pos.enumerate() {
                    if i >= added {
                        break;
                    }
                    let mut v = Vec3::from_array(d);
                    if let Some(bm) = bake_mat {
                        v = bm.transform_vector3(v);
                    }
                    if v.is_finite() && v.length_squared() > 1e-12 {
                        deltas.insert(i, v);
                    }
                }
                let mut normal_deltas = BTreeMap::new();
                if let Some(m_norm) = m_norm {
                    for (i, nd) in m_norm.enumerate() {
                        if i >= added {
                            break;
                        }
                        let v = Vec3::from_array(nd);
                        if v.is_finite() && v.length_squared() > 1e-12 {
                            normal_deltas.insert(i, v);
                        }
                    }
                }
                let default_weight = mesh_weights
                    .get(t_idx)
                    .copied()
                    .filter(|w| w.is_finite())
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                if !deltas.is_empty() || !normal_deltas.is_empty() {
                    morphs.push(MorphTarget {
                        name: format!("Morph{t_idx}"),
                        deltas,
                        normal_deltas,
                        default_weight,
                    });
                }
            }

            let prim_uvs: Vec<[f32; 2]> = reader
                .read_tex_coords(0)
                .map(|tc| {
                    tc.into_f32()
                        .map(|uv| {
                            if uv[0].is_finite() && uv[1].is_finite() {
                                uv
                            } else {
                                [0.0, 0.0]
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();

            let indices: Vec<usize> = match reader.read_indices() {
                Some(iter) => iter.into_u32().map(|i| i as usize).collect(),
                None => (0..added).collect(),
            };
            let flip_winding = bake_mat.is_some_and(|bm| bm.determinant() < 0.0);
            let mut faces = Vec::with_capacity(indices.len() / 3);
            for tri in indices.as_chunks::<3>().0 {
                if total_triangles >= MAX_IMPORT_FACES {
                    return Err(IoError::PayloadTooLarge(format!(
                        "GLB face count exceeds limit {MAX_IMPORT_FACES}"
                    )));
                }
                if tri[0] < added && tri[1] < added && tri[2] < added {
                    let (a, b, c) = if flip_winding {
                        (tri[0], tri[2], tri[1])
                    } else {
                        (tri[0], tri[1], tri[2])
                    };
                    if a < prim_uvs.len() && b < prim_uvs.len() && c < prim_uvs.len() {
                        faces.push(Face::with_uvs(
                            vec![a, b, c],
                            default_material,
                            vec![prim_uvs[a], prim_uvs[b], prim_uvs[c]],
                        ));
                    } else {
                        faces.push(Face::new(vec![a, b, c], default_material));
                    }
                    total_triangles += 1;
                }
            }
            if faces.is_empty() {
                continue;
            }

            let mut lp = PolyMesh::from_geometry(vertices, faces);
            lp.skin_weights = skin_weights;
            lp.vertex_colors = vertex_colors;
            lp.morphs = morphs;

            let mat = prim.material();
            lp.material = extract_glb_mesh_material(&mat, raw_materials);
            if let Some(base_info) = mat.pbr_metallic_roughness().base_color_texture() {
                lp.texture = decode_glb_embedded_texture(
                    &base_info.texture(),
                    blob,
                    &mut decoded_tex_cache,
                )?;
            }
            if let Some(norm_info) = mat.normal_texture() {
                lp.normal_map = decode_glb_embedded_texture(
                    &norm_info.texture(),
                    blob,
                    &mut decoded_tex_cache,
                )?;
            }
            if let Some(ao_info) = mat.occlusion_texture() {
                lp.ao_map =
                    decode_glb_embedded_texture(&ao_info.texture(), blob, &mut decoded_tex_cache)?;
            }
            if let Some(lm_tex_idx) = mat
                .index()
                .and_then(|mat_idx| raw_materials.and_then(|arr| arr.get(mat_idx)))
                .and_then(|m| m.get("extras"))
                .and_then(|e| e.get("tessel_lightmap_texture"))
                .and_then(|t| t.get("index"))
                .and_then(|v| v.as_u64())
                .map(|i| i as usize)
            {
                if let Some(lm_tex) = gltf.textures().nth(lm_tex_idx) {
                    lp.lightmap =
                        decode_glb_embedded_texture(&lm_tex, blob, &mut decoded_tex_cache)?;
                }
            }

            let raw_part_name = if prim_count > 1 {
                format!("{base_name}_p{p_idx}")
            } else {
                base_name.clone()
            };
            let cleaned_name: String = raw_part_name
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_NODE_NAME_LEN)
                .collect();
            let final_name = if validate_node_name(&cleaned_name).is_ok() {
                cleaned_name
            } else {
                format!("GlbPart_{}", parts.len())
            };

            parts.push(ImportedGlbPart {
                name: final_name,
                transform: node_transform,
                mesh: lp,
            });
        }
    }

    if parts.is_empty() {
        return Err(IoError::InvalidFormat(
            "GLB file contains no triangle geometry".into(),
        ));
    }

    let rig = if gltf.skins().len() > 0 {
        Some(import_glb_rig_bytes(bytes)?)
    } else {
        None
    };

    Ok(ImportedGlbModule {
        parts,
        rig,
        total_triangles,
    })
}

fn bake_part_transform(part: &mut ImportedGlbPart) {
    if part.transform == Transform::default() {
        return;
    }
    let mat = Mat4::from_scale_rotation_translation(
        part.transform.scale,
        part.transform.rotation,
        part.transform.translation,
    );
    let flip = mat.determinant() < 0.0;
    for v in &mut part.mesh.vertices {
        *v = mat.transform_point3(*v);
    }
    for morph in &mut part.mesh.morphs {
        for d in morph.deltas.values_mut() {
            *d = mat.transform_vector3(*d);
        }
    }
    if flip {
        for face in &mut part.mesh.faces {
            face.vertices.reverse();
            face.uvs.reverse();
        }
    }
    part.mesh.invalidate_bounds();
    part.transform = Transform::default();
}

fn ensure_mesh_has_face_uvs(mesh: &mut PolyMesh) {
    let (min_b, max_b) = mesh.bounds();
    for face in &mut mesh.faces {
        if face.uvs.len() == face.vertices.len() || face.vertices.len() < 3 {
            continue;
        }
        let (Some(&p0), Some(&p1), Some(&p2)) = (
            mesh.vertices.get(face.vertices[0]),
            mesh.vertices.get(face.vertices[1]),
            mesh.vertices.get(face.vertices[2]),
        ) else {
            continue;
        };
        let n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
        let mut uvs = Vec::with_capacity(face.vertices.len());
        for &vi in &face.vertices {
            let p = mesh.vertices.get(vi).copied().unwrap_or(Vec3::ZERO);
            uvs.push(tessel_core::box_atlas_uv(p, n, min_b, max_b));
        }
        face.uvs = uvs;
    }
}

/// Flattens an [`ImportedGlbModule`] into a single [`PolyMesh`], preserving world transforms,
/// negative-scale winding, PBR material, textures (auto-packing distinct textures into a unified
/// atlas when multiple textured parts are merged), UVs, vertex colors, skin weights, and morphs (`#31`).
fn flatten_glb_module(mut module: ImportedGlbModule) -> Result<PolyMesh, IoError> {
    if module.parts.is_empty() {
        return Err(IoError::InvalidFormat(
            "GLB file contains no triangle geometry".into(),
        ));
    }
    if module.parts.len() == 1 {
        let mut part = module.parts.remove(0);
        bake_part_transform(&mut part);
        return Ok(part.mesh);
    }

    for part in &mut module.parts {
        bake_part_transform(part);
    }

    // Check texture diversity across parts: if multiple distinct textures exist and all textured
    // parts have unit-square UVs, pack them into a combined atlas so no textures are lost on flatten.
    let mut unique_textures: Vec<MeshTexture> = Vec::new();
    let mut part_tex_indices: Vec<Option<usize>> = Vec::with_capacity(module.parts.len());
    for part in &module.parts {
        if let Some(ref tex) = part.mesh.texture {
            let idx = unique_textures
                .iter()
                .position(|u| u.width == tex.width && u.height == tex.height && u.rgba == tex.rgba)
                .unwrap_or_else(|| {
                    let i = unique_textures.len();
                    unique_textures.push(tex.clone());
                    i
                });
            part_tex_indices.push(Some(idx));
        } else {
            part_tex_indices.push(None);
        }
    }

    let mut merged_texture: Option<MeshTexture> = None;
    let mut merged_normal_map: Option<MeshTexture> = None;
    let mut merged_ao_map: Option<MeshTexture> = None;
    let mut merged_lightmap: Option<MeshTexture> = None;

    if unique_textures.len() == 1 {
        merged_texture = unique_textures.into_iter().next();
    } else if unique_textures.len() > 1 {
        let can_atlas = module
            .parts
            .iter()
            .all(|p| p.mesh.texture.is_none() || tessel_core::mesh_uvs_in_unit_square(&p.mesh));
        if can_atlas {
            let has_untextured = part_tex_indices.iter().any(Option::is_none);
            let fallback_idx = if has_untextured {
                let idx = unique_textures.len();
                unique_textures.push(MeshTexture::solid(
                    4,
                    4,
                    tessel_core::Rgba8::rgba(204, 204, 204, 255),
                ));
                Some(idx)
            } else {
                None
            };
            let tex_refs: Vec<&MeshTexture> = unique_textures.iter().collect();
            if let Ok(packed) =
                tessel_core::pack_texture_atlas(&tex_refs, tessel_core::AtlasOptions::default())
            {
                for (part, tex_idx_opt) in module.parts.iter_mut().zip(part_tex_indices.iter()) {
                    ensure_mesh_has_face_uvs(&mut part.mesh);
                    if let Some(tidx) = (*tex_idx_opt).or(fallback_idx) {
                        if let Some(rect) = packed.placements.get(tidx) {
                            tessel_core::remap_mesh_uvs_to_atlas(&mut part.mesh, rect);
                        }
                    }
                }
                merged_texture = Some(packed.texture);
            } else {
                merged_texture = unique_textures.into_iter().next();
            }
        } else {
            merged_texture = unique_textures.into_iter().next();
        }
    }

    let mut merged_material = MeshMaterial::default();
    let mut found_custom_mat = false;
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    let mut skin_weights = BTreeMap::new();
    let mut vertex_colors = BTreeMap::new();
    let mut morphs: Vec<MorphTarget> = Vec::new();

    for part in module.parts {
        if merged_normal_map.is_none() {
            merged_normal_map = part.mesh.normal_map;
        }
        if merged_ao_map.is_none() {
            merged_ao_map = part.mesh.ao_map;
        }
        if merged_lightmap.is_none() {
            merged_lightmap = part.mesh.lightmap;
        }
        if !found_custom_mat && part.mesh.material != MeshMaterial::default() {
            merged_material = part.mesh.material;
            found_custom_mat = true;
        }
        let base = vertices.len();
        vertices.extend(part.mesh.vertices);
        for mut face in part.mesh.faces {
            for vi in &mut face.vertices {
                *vi += base;
            }
            faces.push(face);
        }
        for (vi, sw) in part.mesh.skin_weights {
            skin_weights.insert(base + vi, sw);
        }
        for (vi, vc) in part.mesh.vertex_colors {
            vertex_colors.insert(base + vi, vc);
        }
        for mut morph in part.mesh.morphs {
            morph.name = format!("Morph{}", morphs.len());
            morph.deltas = morph
                .deltas
                .into_iter()
                .map(|(k, v)| (base + k, v))
                .collect();
            morph.normal_deltas = morph
                .normal_deltas
                .into_iter()
                .map(|(k, v)| (base + k, v))
                .collect();
            morphs.push(morph);
        }
    }

    let mut out = PolyMesh::from_geometry(vertices, faces);
    out.texture = merged_texture;
    out.normal_map = merged_normal_map;
    out.ao_map = merged_ao_map;
    out.lightmap = merged_lightmap;
    out.material = merged_material;
    out.skin_weights = skin_weights;
    out.vertex_colors = vertex_colors;
    out.morphs = morphs;
    Ok(out)
}

/// Imports a binary glTF 2.0 (`.glb`) buffer into a `PolyMesh`, preserving `TEXCOORD_0` UVs,
/// embedded PBR materials/textures, node transforms, vertex colors, skin weights, and morphs (`#31`).
pub fn import_glb_bytes(bytes: &[u8], material: PaletteIndex) -> Result<PolyMesh, IoError> {
    let module = import_glb_module_bytes(bytes, material)?;
    flatten_glb_module(module)
}

/// Imports a binary or ASCII `.stl` 3D mesh buffer into a watertight welded `PolyMesh` (`#31`).
pub fn import_stl_bytes(bytes: &[u8], material: PaletteIndex) -> Result<PolyMesh, IoError> {
    import_stl_bytes_with_options(bytes, material, true)
}

/// Imports a binary or ASCII `.stl` 3D mesh buffer into a `PolyMesh` with optional coincident-vertex
/// welding (`weld_vertices: true` recommended since STL stores unindexed triangle soup, `#31`).
pub fn import_stl_bytes_with_options(
    bytes: &[u8],
    material: PaletteIndex,
    weld_vertices: bool,
) -> Result<PolyMesh, IoError> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(IoError::PayloadTooLarge(
            "STL buffer exceeds 64 MiB safety limit".into(),
        ));
    }
    if bytes.is_empty() {
        return Err(IoError::InvalidFormat("STL buffer is empty".into()));
    }

    let mut vertices = Vec::new();
    let mut faces = Vec::new();

    // Detect binary STL strictly by exact byte length (`84 + tri_count * 50`) since some binary
    // STL files begin their 80-byte header with "solid ".
    let binary_tri_count = if bytes.len() >= 84 {
        let count = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        let expected_len = count.checked_mul(50).and_then(|n| n.checked_add(84));
        if count > 0 && expected_len == Some(bytes.len()) {
            Some(count)
        } else {
            None
        }
    } else {
        None
    };

    if let Some(tri_count) = binary_tri_count {
        if tri_count > MAX_IMPORT_FACES {
            return Err(IoError::PayloadTooLarge(format!(
                "STL triangle count {tri_count} exceeds limit {MAX_IMPORT_FACES}"
            )));
        }
        let read_vec3 = |off: usize| -> Result<Vec3, IoError> {
            let x =
                f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
            let y = f32::from_le_bytes([
                bytes[off + 4],
                bytes[off + 5],
                bytes[off + 6],
                bytes[off + 7],
            ]);
            let z = f32::from_le_bytes([
                bytes[off + 8],
                bytes[off + 9],
                bytes[off + 10],
                bytes[off + 11],
            ]);
            let v = Vec3::new(x, y, z);
            if !v.is_finite() {
                return Err(IoError::InvalidFormat(
                    "non-finite binary STL vertex coordinate".into(),
                ));
            }
            Ok(v)
        };
        vertices.reserve(tri_count.saturating_mul(3).min(MAX_IMPORT_VERTICES));
        faces.reserve(tri_count);
        for t in 0..tri_count {
            let rec_off = 84 + t * 50;
            let p0 = read_vec3(rec_off + 12)?;
            let p1 = read_vec3(rec_off + 24)?;
            let p2 = read_vec3(rec_off + 36)?;
            let base = vertices.len();
            vertices.push(p0);
            vertices.push(p1);
            vertices.push(p2);
            faces.push(Face::new(vec![base, base + 1, base + 2], material));
        }
    } else {
        // Parse ASCII STL.
        let text = std::str::from_utf8(bytes).map_err(|_| {
            IoError::InvalidFormat("STL file is neither valid binary nor UTF-8 ASCII STL".into())
        })?;
        let mut loop_verts: Vec<Vec3> = Vec::with_capacity(3);
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(tag) = parts.next() else {
                continue;
            };
            if tag.eq_ignore_ascii_case("vertex") {
                let x: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid ASCII STL vertex x".into()))?;
                let y: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid ASCII STL vertex y".into()))?;
                let z: f32 = parts
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| IoError::InvalidFormat("invalid ASCII STL vertex z".into()))?;
                let v = Vec3::new(x, y, z);
                if !v.is_finite() {
                    return Err(IoError::InvalidFormat(
                        "non-finite ASCII STL vertex coordinate".into(),
                    ));
                }
                loop_verts.push(v);
                if loop_verts.len() == 3 {
                    if faces.len() >= MAX_IMPORT_FACES {
                        return Err(IoError::PayloadTooLarge(format!(
                            "STL triangle count exceeds limit {MAX_IMPORT_FACES}"
                        )));
                    }
                    let base = vertices.len();
                    vertices.append(&mut loop_verts);
                    faces.push(Face::new(vec![base, base + 1, base + 2], material));
                }
            } else if tag.eq_ignore_ascii_case("endloop") || tag.eq_ignore_ascii_case("endfacet") {
                loop_verts.clear();
            }
        }
    }

    if vertices.is_empty() || faces.is_empty() {
        return Err(IoError::InvalidFormat(
            "STL file contains no valid triangles".into(),
        ));
    }
    let (vertices, faces) = if weld_vertices {
        weld_imported_geometry(vertices, faces)
    } else {
        (vertices, faces)
    };
    if vertices.len() > MAX_IMPORT_VERTICES {
        return Err(IoError::PayloadTooLarge(format!(
            "STL vertex count exceeds limit {MAX_IMPORT_VERTICES}"
        )));
    }
    if vertices.is_empty() || faces.is_empty() {
        return Err(IoError::InvalidFormat(
            "STL file contains no valid non-degenerate triangles".into(),
        ));
    }
    Ok(PolyMesh::from_geometry(vertices, faces))
}

#[derive(Debug, Default)]
struct GlbBoneTracks {
    translations: Vec<(f32, Vec3, KeyframeInterpolation)>,
    rotations: Vec<(f32, Quat, KeyframeInterpolation)>,
    scales: Vec<(f32, Vec3, KeyframeInterpolation)>,
}

fn decompose_positive_trs(mat: Mat4) -> Option<Transform> {
    if !mat.to_cols_array().iter().all(|v| v.is_finite()) {
        return None;
    }
    if (mat.row(3) - Vec4::W).length_squared() > 1e-5 {
        return None;
    }
    let sx = mat.x_axis.truncate().length();
    let sy = mat.y_axis.truncate().length();
    let sz = mat.z_axis.truncate().length();
    if !sx.is_finite()
        || !sy.is_finite()
        || !sz.is_finite()
        || sx <= 1e-6
        || sy <= 1e-6
        || sz <= 1e-6
    {
        return None;
    }
    let det = mat.determinant();
    let scale_vol = sx * sy * sz;
    if !det.is_finite() || det <= 0.0 || !scale_vol.is_finite() || scale_vol <= 0.0 {
        return None;
    }
    let norm_det = det / scale_vol;
    if !norm_det.is_finite() || norm_det <= 1e-3 {
        return None;
    }
    let (cs, cr, ct) = mat.to_scale_rotation_translation();
    if !ct.is_finite()
        || !cr.is_finite()
        || cr.length_squared() <= 1e-8
        || !cs.is_finite()
        || cs.x <= 1e-6
        || cs.y <= 1e-6
        || cs.z <= 1e-6
    {
        return None;
    }
    Some(Transform {
        translation: ct,
        rotation: cr.normalize(),
        scale: cs,
    })
}

fn time_bucket(t: f32) -> i64 {
    (t * 10_000.0).round() as i64
}

fn normalize_track<T: Copy>(track: &mut Vec<(f32, T, KeyframeInterpolation)>) {
    track.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut deduped: Vec<(f32, T, KeyframeInterpolation)> = Vec::with_capacity(track.len());
    for item in track.drain(..) {
        if let Some(last) = deduped.last_mut() {
            if time_bucket(last.0) == time_bucket(item.0) {
                *last = item;
                continue;
            }
        }
        deduped.push(item);
    }
    *track = deduped;
}

fn sample_vec3_track(track: &[(f32, Vec3, KeyframeInterpolation)], t: f32) -> Option<Vec3> {
    let first = track.first()?;
    let last = track.last()?;
    if t <= first.0 {
        return Some(first.1);
    }
    if t >= last.0 {
        return Some(last.1);
    }
    let idx = track.partition_point(|k| k.0 <= t);
    let prev = track[idx.saturating_sub(1)];
    let next = track[idx.min(track.len() - 1)];
    if (prev.0 - t).abs() <= 1e-5 || prev.2 == KeyframeInterpolation::Step {
        return Some(prev.1);
    }
    let span = next.0 - prev.0;
    if span <= 1e-6 {
        return Some(next.1);
    }
    let alpha = ((t - prev.0) / span).clamp(0.0, 1.0);
    Some(prev.1.lerp(next.1, alpha))
}

fn sample_quat_track(track: &[(f32, Quat, KeyframeInterpolation)], t: f32) -> Option<Quat> {
    let first = track.first()?;
    let last = track.last()?;
    if t <= first.0 {
        return Some(first.1);
    }
    if t >= last.0 {
        return Some(last.1);
    }
    let idx = track.partition_point(|k| k.0 <= t);
    let prev = track[idx.saturating_sub(1)];
    let next = track[idx.min(track.len() - 1)];
    if (prev.0 - t).abs() <= 1e-5 || prev.2 == KeyframeInterpolation::Step {
        return Some(prev.1);
    }
    let span = next.0 - prev.0;
    if span <= 1e-6 {
        return Some(next.1);
    }
    let alpha = ((t - prev.0) / span).clamp(0.0, 1.0);
    Some(prev.1.slerp(next.1, alpha).normalize())
}

fn sanitize_glb_bone_name(raw: Option<&str>, fallback_idx: usize) -> String {
    if let Some(s) = raw {
        let cleaned: String = s
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_NODE_NAME_LEN)
            .collect();
        if validate_node_name(&cleaned).is_ok() {
            return cleaned;
        }
    }
    format!("Bone_{fallback_idx}")
}

/// Imports a skeletal hierarchy and bone animations from a binary glTF 2.0 (`.glb`) buffer
/// into a standalone `CharacterRig`. Validates bounds, finiteness, and acyclicity, and
/// topologically sorts bones parent-before-child.
pub fn import_glb_rig_bytes(bytes: &[u8]) -> Result<CharacterRig, IoError> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(IoError::PayloadTooLarge(
            "GLB buffer exceeds 64 MiB safety limit".into(),
        ));
    }
    let gltf = parse_glb_allowing_quantization(bytes)?;
    let blob = gltf.blob.as_deref();

    let mut joint_node_indices: Vec<usize> = Vec::new();
    let mut seen_joints: BTreeSet<usize> = BTreeSet::new();
    for skin in gltf.skins() {
        for joint in skin.joints() {
            if seen_joints.insert(joint.index()) {
                if joint_node_indices.len() >= MAX_IMPORT_RIG_BONES {
                    return Err(IoError::PayloadTooLarge(format!(
                        "GLB skeleton exceeds safety limit of {MAX_IMPORT_RIG_BONES} bones"
                    )));
                }
                joint_node_indices.push(joint.index());
            }
        }
    }
    if joint_node_indices.is_empty() {
        return Err(IoError::InvalidFormat(
            "GLB file contains no skeleton skin".into(),
        ));
    }

    let mut gltf_parent: BTreeMap<usize, usize> = BTreeMap::new();
    let mut nodes_by_idx: BTreeMap<usize, gltf::Node<'_>> = BTreeMap::new();
    for node in gltf.nodes() {
        for child in node.children() {
            gltf_parent.entry(child.index()).or_insert(node.index());
        }
        nodes_by_idx.insert(node.index(), node);
    }

    let mut gltf_node_to_bone: BTreeMap<usize, BoneId> = BTreeMap::new();
    for (idx, &node_idx) in joint_node_indices.iter().enumerate() {
        let bone_id = BoneId(
            u32::try_from(idx)
                .map_err(|_| IoError::PayloadTooLarge("GLB bone index overflow".into()))?,
        );
        gltf_node_to_bone.insert(node_idx, bone_id);
    }

    let mut bones = Vec::with_capacity(joint_node_indices.len());
    let mut rest_by_bone: BTreeMap<BoneId, Transform> = BTreeMap::new();
    // Track folded non-joint intermediate ancestor matrices between a joint and its nearest
    // joint parent (or scene root) so both rest pose AND animation translations align.
    let mut ancestor_by_bone: BTreeMap<BoneId, Mat4> = BTreeMap::new();
    for (idx, &node_idx) in joint_node_indices.iter().enumerate() {
        let Some(node) = nodes_by_idx.get(&node_idx) else {
            return Err(IoError::InvalidFormat(format!(
                "GLB skin references missing node index {node_idx}"
            )));
        };
        let bone_id = gltf_node_to_bone[&node_idx];

        let (t, r, s) = node.transform().decomposed();
        let translation = Vec3::from_array(t);
        let raw_rot = Quat::from_array(r);
        let scale = Vec3::from_array(s);
        if !translation.is_finite()
            || !raw_rot.is_finite()
            || raw_rot.length_squared() <= 1e-8
            || !scale.is_finite()
            || scale.x <= 1e-6
            || scale.y <= 1e-6
            || scale.z <= 1e-6
        {
            return Err(IoError::InvalidFormat(format!(
                "GLB joint node {node_idx} has non-finite or non-positive scale transform"
            )));
        }
        let local_tr = Transform {
            translation,
            rotation: raw_rot.normalize(),
            scale,
        };

        // Walk up `gltf_parent` to find the nearest joint ancestor, collecting any intermediate
        // non-joint wrapper nodes (e.g. Armature / offset empties) strictly between them.
        let mut ancestor_chain = Vec::new();
        let mut parent: Option<BoneId> = None;
        let mut cur = gltf_parent.get(&node_idx).copied();
        let mut hops = 0usize;
        while let Some(pid) = cur {
            if hops >= nodes_by_idx.len() {
                return Err(IoError::InvalidFormat(
                    "GLB node hierarchy contains a cycle".into(),
                ));
            }
            if let Some(&parent_bone_id) = gltf_node_to_bone.get(&pid) {
                parent = Some(parent_bone_id);
                break;
            }
            if let Some(pnode) = nodes_by_idx.get(&pid) {
                ancestor_chain.push(Mat4::from_cols_array_2d(&pnode.transform().matrix()));
            }
            cur = gltf_parent.get(&pid).copied();
            hops += 1;
        }

        let mut anc_mat = Mat4::IDENTITY;
        for m in ancestor_chain.into_iter().rev() {
            anc_mat *= m;
        }
        let rest_local = if anc_mat != Mat4::IDENTITY {
            let local_mat = Mat4::from_scale_rotation_translation(
                local_tr.scale,
                local_tr.rotation,
                local_tr.translation,
            );
            let combined = anc_mat * local_mat;
            let Some(composed) = decompose_positive_trs(combined) else {
                return Err(IoError::InvalidFormat(format!(
                    "GLB joint {node_idx} has degenerate or singular ancestor transform"
                )));
            };
            ancestor_by_bone.insert(bone_id, anc_mat);
            composed
        } else {
            local_tr
        };
        let name = sanitize_glb_bone_name(node.name(), idx);
        // Keep raw glTF node local rest transform for converting animation channels cleanly.
        rest_by_bone.insert(bone_id, local_tr);
        bones.push(Bone::new(bone_id, name, parent, rest_local));
    }

    let mut animations: Vec<AnimationClip> = Vec::new();
    for (clip_idx, anim) in gltf.animations().enumerate() {
        if animations.len() >= MAX_IMPORT_RIG_CLIPS {
            break;
        }
        let mut per_bone: BTreeMap<BoneId, GlbBoneTracks> = BTreeMap::new();
        let mut max_time = 0.0f32;

        for channel in anim.channels() {
            let target = channel.target();
            let Some(&bone_id) = gltf_node_to_bone.get(&target.node().index()) else {
                continue;
            };
            let sampler = channel.sampler();
            let is_cubic = matches!(
                sampler.interpolation(),
                gltf::animation::Interpolation::CubicSpline
            );
            let stride = if is_cubic { 3 } else { 1 };
            let offset = if is_cubic { 1 } else { 0 };
            let input_count = sampler.input().count();
            let output_count = sampler.output().count();
            if input_count > MAX_IMPORT_KEYFRAMES_PER_CHANNEL
                || output_count > MAX_IMPORT_KEYFRAMES_PER_CHANNEL.saturating_mul(stride)
                || input_count > MAX_IMPORT_ACCESSOR_ITEMS
                || output_count > MAX_IMPORT_ACCESSOR_ITEMS
            {
                return Err(IoError::PayloadTooLarge(format!(
                    "GLB animation channel exceeds limit of {MAX_IMPORT_KEYFRAMES_PER_CHANNEL} keyframes"
                )));
            }
            let interp = match sampler.interpolation() {
                gltf::animation::Interpolation::Step => KeyframeInterpolation::Step,
                gltf::animation::Interpolation::Linear => KeyframeInterpolation::Linear,
                gltf::animation::Interpolation::CubicSpline => KeyframeInterpolation::EaseInOut,
            };
            let reader = channel.reader(|_| blob);
            let Some(inputs_iter) = reader.read_inputs() else {
                continue;
            };
            let times: Vec<f32> = inputs_iter.collect();
            let Some(outputs) = reader.read_outputs() else {
                continue;
            };

            let tracks = per_bone.entry(bone_id).or_default();
            let required_outputs = times.len().saturating_mul(stride);

            match outputs {
                gltf::animation::util::ReadOutputs::Translations(iter) => {
                    let vals: Vec<[f32; 3]> = iter.collect();
                    if vals.len() < required_outputs {
                        return Err(IoError::InvalidFormat(
                            "GLB translation animation output length mismatch".into(),
                        ));
                    }
                    let mut track = Vec::with_capacity(times.len());
                    for (i, &t) in times.iter().enumerate() {
                        if !t.is_finite() || !(0.0..=600.0).contains(&t) {
                            continue;
                        }
                        let Some(&raw) = vals.get(i * stride + offset) else {
                            break;
                        };
                        let v = Vec3::from_array(raw);
                        if !v.is_finite() {
                            continue;
                        }
                        max_time = max_time.max(t);
                        track.push((t, v, interp));
                    }
                    normalize_track(&mut track);
                    if !track.is_empty() {
                        tracks.translations = track;
                    }
                }
                gltf::animation::util::ReadOutputs::Rotations(iter) => {
                    let vals: Vec<[f32; 4]> = iter.into_f32().collect();
                    if vals.len() < required_outputs {
                        return Err(IoError::InvalidFormat(
                            "GLB rotation animation output length mismatch".into(),
                        ));
                    }
                    let mut track = Vec::with_capacity(times.len());
                    for (i, &t) in times.iter().enumerate() {
                        if !t.is_finite() || !(0.0..=600.0).contains(&t) {
                            continue;
                        }
                        let Some(&raw) = vals.get(i * stride + offset) else {
                            break;
                        };
                        let q = Quat::from_array(raw);
                        if !q.is_finite() || q.length_squared() <= 1e-8 {
                            continue;
                        }
                        max_time = max_time.max(t);
                        track.push((t, q.normalize(), interp));
                    }
                    normalize_track(&mut track);
                    if !track.is_empty() {
                        tracks.rotations = track;
                    }
                }
                gltf::animation::util::ReadOutputs::Scales(iter) => {
                    let vals: Vec<[f32; 3]> = iter.collect();
                    if vals.len() < required_outputs {
                        return Err(IoError::InvalidFormat(
                            "GLB scale animation output length mismatch".into(),
                        ));
                    }
                    let mut track = Vec::with_capacity(times.len());
                    for (i, &t) in times.iter().enumerate() {
                        if !t.is_finite() || !(0.0..=600.0).contains(&t) {
                            continue;
                        }
                        let Some(&raw) = vals.get(i * stride + offset) else {
                            break;
                        };
                        let s = Vec3::from_array(raw);
                        if !s.is_finite() || s.x <= 1e-6 || s.y <= 1e-6 || s.z <= 1e-6 {
                            continue;
                        }
                        max_time = max_time.max(t);
                        track.push((t, s, interp));
                    }
                    normalize_track(&mut track);
                    if !track.is_empty() {
                        tracks.scales = track;
                    }
                }
                gltf::animation::util::ReadOutputs::MorphTargetWeights(_) => {}
            }
        }

        let mut channels = Vec::new();
        for (bone_id, tracks) in per_bone {
            let Some(&rest) = rest_by_bone.get(&bone_id) else {
                continue;
            };
            let mut union_times: BTreeMap<i64, (f32, KeyframeInterpolation)> = BTreeMap::new();
            for &(t, _, interp) in &tracks.translations {
                union_times.entry(time_bucket(t)).or_insert((t, interp));
            }
            for &(t, _, interp) in &tracks.rotations {
                union_times.entry(time_bucket(t)).or_insert((t, interp));
            }
            for &(t, _, interp) in &tracks.scales {
                union_times.entry(time_bucket(t)).or_insert((t, interp));
            }
            if union_times.len() > MAX_IMPORT_KEYFRAMES_PER_CHANNEL {
                return Err(IoError::PayloadTooLarge(format!(
                    "GLB merged animation channel exceeds limit of {MAX_IMPORT_KEYFRAMES_PER_CHANNEL} keyframes"
                )));
            }

            let rest_rot_inv = rest.rotation.inverse();
            let anc_mat = ancestor_by_bone.get(&bone_id).copied();
            let safe_div = |num: f32, den: f32| -> f32 {
                if den > 1e-6 {
                    num / den
                } else {
                    1.0
                }
            };
            let keyframes: Vec<Keyframe> = union_times
                .into_values()
                .map(|(t, interp)| {
                    let raw_delta_t = sample_vec3_track(&tracks.translations, t)
                        .map(|abs_t| abs_t - rest.translation)
                        .unwrap_or(Vec3::ZERO);
                    let translation = match anc_mat {
                        Some(m) => m.transform_vector3(raw_delta_t),
                        None => raw_delta_t,
                    };
                    let rotation = sample_quat_track(&tracks.rotations, t)
                        .map(|abs_r| (rest_rot_inv * abs_r).normalize())
                        .unwrap_or(Quat::IDENTITY);
                    let scale = sample_vec3_track(&tracks.scales, t)
                        .map(|abs_s| {
                            Vec3::new(
                                safe_div(abs_s.x, rest.scale.x),
                                safe_div(abs_s.y, rest.scale.y),
                                safe_div(abs_s.z, rest.scale.z),
                            )
                        })
                        .unwrap_or(Vec3::ONE);
                    Keyframe {
                        time_secs: t,
                        translation,
                        rotation,
                        scale,
                        interpolation: interp,
                    }
                })
                .collect();
            if !keyframes.is_empty() {
                channels.push(BoneChannel { bone_id, keyframes });
            }
        }

        if !channels.is_empty() {
            let clip_name = anim
                .name()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(MAX_NODE_NAME_LEN).collect::<String>())
                .unwrap_or_else(|| format!("Clip_{clip_idx}"));
            let duration_secs = if max_time > 0.0 && max_time.is_finite() {
                max_time.clamp(0.1, 600.0)
            } else {
                1.0
            };
            let mut clip = AnimationClip::new_empty(clip_name, duration_secs);
            clip.channels = channels;
            animations.push(clip);
        }
    }

    let mut rig = CharacterRig {
        bones,
        animations,
        ..CharacterRig::default()
    };
    rig.validate_and_sanitize().map_err(|_| {
        IoError::InvalidFormat("GLB skeleton hierarchy or animation data is invalid".into())
    })?;
    Ok(rig)
}

/// Detailed result returned by [`import_mesh_from_path_with_options`] (`#31`).
#[derive(Debug, Clone)]
pub struct MeshImportInfo {
    pub name: String,
    pub mesh: PolyMesh,
    pub source_format: String,
    pub part_count: usize,
    pub welded_vertices: bool,
}

/// Imports a `.obj`, `.glb`, or `.stl` 3D mesh from disk, returning `(asset_name, mesh)`.
pub fn import_mesh_from_path(
    path: &Path,
    material: PaletteIndex,
) -> Result<(String, PolyMesh), IoError> {
    let info = import_mesh_from_path_with_options(path, material, true)?;
    Ok((info.name, info.mesh))
}

/// Imports a `.obj`, `.glb`, or `.stl` 3D mesh from disk with configurable vertex welding (`#31`).
pub fn import_mesh_from_path_with_options(
    path: &Path,
    material: PaletteIndex,
    weld_vertices: bool,
) -> Result<MeshImportInfo, IoError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported Mesh")
        .to_string();

    match ext.as_str() {
        "obj" => {
            let bytes =
                crate::read_regular_file_bounded_checked(path, 64 * 1024 * 1024, "mesh file")?;
            let text = String::from_utf8(bytes)
                .map_err(|_| IoError::InvalidFormat("OBJ file is not valid UTF-8".into()))?;
            let mesh = import_obj_str_with_options(&text, material, weld_vertices)?;
            Ok(MeshImportInfo {
                name,
                mesh,
                source_format: "obj".into(),
                part_count: 1,
                welded_vertices: weld_vertices,
            })
        }
        "glb" => {
            let bytes =
                crate::read_regular_file_bounded_checked(path, 64 * 1024 * 1024, "mesh file")?;
            let module = import_glb_module_bytes(&bytes, material)?;
            let part_count = module.parts.len();
            let mesh = flatten_glb_module(module)?;
            Ok(MeshImportInfo {
                name,
                mesh,
                source_format: "glb".into(),
                part_count,
                welded_vertices: false,
            })
        }
        "stl" => {
            let bytes =
                crate::read_regular_file_bounded_checked(path, 64 * 1024 * 1024, "mesh file")?;
            let mesh = import_stl_bytes_with_options(&bytes, material, weld_vertices)?;
            Ok(MeshImportInfo {
                name,
                mesh,
                source_format: "stl".into(),
                part_count: 1,
                welded_vertices: weld_vertices,
            })
        }
        other => Err(IoError::InvalidFormat(format!(
            "unsupported mesh format '.{other}' (expected .obj, .glb, or .stl)"
        ))),
    }
}

/// Loads a custom `.png` or `.jpg`/`.jpeg` texture image (e.g. from Blender, Poly Haven, AmbientCG)
/// into a `MeshTexture`, strictly rejecting symlinks, files over 32 MiB, and dimensions over
/// `MAX_MESH_TEX_SIZE` (4096×4096) before full pixel allocation (`D13-01`, `D13-03`).
const MAX_IMPORT_IMAGE_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMPORT_IMAGE_DIM: u32 = tessel_core::MAX_MESH_TEX_SIZE;
const MAX_IMPORT_IMAGE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;

pub fn import_mesh_texture_from_path(path: &Path) -> Result<MeshTexture, IoError> {
    let bytes =
        crate::read_regular_file_bounded_checked(path, MAX_IMPORT_IMAGE_FILE_BYTES, "image file")?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    if reader.format().is_none() {
        if let Ok(fmt) = image::ImageFormat::from_path(path) {
            reader.set_format(fmt);
        }
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMPORT_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMPORT_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMPORT_IMAGE_ALLOC_BYTES);
    reader.limits(limits);
    let img = reader.decode()?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err(IoError::InvalidDimensions(width, height));
    }
    Ok(MeshTexture {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gltf::export_glb_bytes;
    use std::fs;
    use tessel_core::{Command, PaletteIndex, PrimitiveKind};

    #[test]
    fn obj_and_stl_export_valid_triangle_counts() {
        let mut scene = SceneState::new();
        Command::CreatePrimitiveMesh {
            name: "Cube".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: PaletteIndex::new(4).unwrap(),
        }
        .apply(&mut scene)
        .unwrap();

        let (obj, obj_tris) = export_obj_string(&scene, ExportPreset::Godot4).unwrap();
        assert_eq!(obj_tris, 12);
        assert!(obj.contains("v "));
        assert!(obj.contains("f "));

        let (stl, stl_tris) = export_stl_bytes(&scene, ExportPreset::Print3D).unwrap();
        assert_eq!(stl_tris, 12);
        assert_eq!(stl.len(), 84 + 12 * 50);
    }

    #[test]
    fn obj_and_glb_export_import_roundtrip() {
        let mut scene = SceneState::new();
        let mat = PaletteIndex::new(4).unwrap();
        Command::CreatePrimitiveMesh {
            name: "Cube".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();

        let (obj, _) = export_obj_string(&scene, ExportPreset::Godot4).unwrap();
        let imported_obj = import_obj_str(&obj, mat).unwrap();
        assert_eq!(imported_obj.faces.len(), 12);

        let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
        let imported_glb = import_glb_bytes(&glb, mat).unwrap();
        assert_eq!(imported_glb.faces.len(), 12);
    }

    #[test]
    fn glb_roundtrip_preserves_weights_and_morphs() {
        let mut scene = SceneState::new();
        let mat = PaletteIndex::new(4).unwrap();
        Command::CreatePrimitiveMesh {
            name: "Cube".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();
        let node_id = scene.active_lowpoly_node().unwrap();
        Command::SetMeshVertexWeights {
            node_id,
            vertex_ids: vec![0, 1],
            joints: [2, 0, 0, 0],
            weights: [1.0, 0.0, 0.0, 0.0],
        }
        .apply(&mut scene)
        .unwrap();
        Command::AddMorphDelta {
            node_id,
            name: "Smile".into(),
            vertex_ids: vec![0],
            delta: glam::Vec3::new(0.0, 0.5, 0.0),
        }
        .apply(&mut scene)
        .unwrap();
        Command::ApplyBipedRig.apply(&mut scene).unwrap();

        let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
        let imported = import_glb_bytes(&glb, mat).unwrap();
        // B7 vertex index deduplication welds shared face corners on the cube (36 unwelded -> 24
        // unique face-corners) while preserving exact manual weights, auto weights, and morph deltas.
        let mesh = scene.lowpoly_meshes.get(&node_id).unwrap();
        let tri = mesh.to_triangulated_flat();
        assert_eq!(imported.faces.len(), 12);
        assert!(
            imported.vertices.len() < tri.vertices.len(),
            "expected deduplicated vertex count ({}) < unwelded flat count ({})",
            imported.vertices.len(),
            tri.vertices.len()
        );
        assert_eq!(imported.skin_weights.len(), imported.vertices.len());
        let painted = imported
            .skin_weights
            .values()
            .filter(|w| w.joints == [2, 0, 0, 0] && w.weights == [1.0, 0.0, 0.0, 0.0])
            .count();
        assert_eq!(
            painted, 6,
            "2 painted cube corners * 3 adjacent faces = 6 welded vertices"
        );
        for w in imported.skin_weights.values() {
            assert!((w.weights.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        }
        // Morph deltas survive the round trip (renamed Morph0 on import): 1 corner * 3 faces = 3 welded vertices.
        assert_eq!(imported.morphs.len(), 1);
        assert_eq!(imported.morphs[0].deltas.len(), 3);
        for d in imported.morphs[0].deltas.values() {
            assert!((d.y - 0.5).abs() < 1e-5);
        }
    }

    #[test]
    fn custom_png_texture_import_loads_rgba_dimensions() {
        let dir = std::env::temp_dir().join("tessel_custom_tex_test");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("bark.png");
        let img = image::RgbaImage::from_pixel(32, 16, image::Rgba([120, 80, 45, 255]));
        img.save(&path).unwrap();

        let tex = import_mesh_texture_from_path(&path).unwrap();
        assert_eq!(tex.width, 32);
        assert_eq!(tex.height, 16);
        assert_eq!(tex.rgba.len(), 32 * 16 * 4);
        assert_eq!(&tex.rgba[0..4], &[120, 80, 45, 255]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_mesh_texture_supports_tga_tiff_and_exr() {
        let dir = std::env::temp_dir().join("tessel_v47_tex_interop_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let rgba_img = image::RgbaImage::from_pixel(16, 12, image::Rgba([90, 140, 210, 255]));
        for ext in ["tga", "tiff"] {
            let p = dir.join(format!("albedo.{ext}"));
            rgba_img.save(&p).unwrap();
            let tex = import_mesh_texture_from_path(&p).unwrap();
            assert_eq!(tex.width, 16);
            assert_eq!(tex.height, 12);
            assert_eq!(&tex.rgba[0..4], &[90, 140, 210, 255]);
        }

        // HDR 32-bit float EXR round-trip (converts cleanly to RGBA8).
        let exr_path = dir.join("hdr_bake.exr");
        let exr_img =
            image::Rgba32FImage::from_pixel(8, 8, image::Rgba([0.5_f32, 0.25_f32, 0.75_f32, 1.0]));
        exr_img.save(&exr_path).unwrap();
        let exr_tex = import_mesh_texture_from_path(&exr_path).unwrap();
        assert_eq!(exr_tex.width, 8);
        assert_eq!(exr_tex.height, 8);
        assert_eq!(exr_tex.rgba.len(), 8 * 8 * 4);
        assert_eq!(exr_tex.rgba[3], 255);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn g3_glb_rig_roundtrip_preserves_skeleton_and_animations() {
        let mut scene = SceneState::new();
        let mat = PaletteIndex::new(4).unwrap();
        Command::CreatePrimitiveMesh {
            name: "Hero".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();

        // GLB without skin must fail cleanly
        let (no_rig_glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
        assert!(matches!(
            import_glb_rig_bytes(&no_rig_glb),
            Err(IoError::InvalidFormat(_))
        ));

        // Apply humanoid 19-bone rig + starter Idle/Walk clips and export GLB
        Command::ApplyHumanoidRig.apply(&mut scene).unwrap();
        let (glb, _) = export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
        let imported = import_glb_rig_bytes(&glb).unwrap();

        let orig = scene.character_rig.as_ref().unwrap();
        assert_eq!(imported.bones.len(), orig.bones.len());
        assert_eq!(imported.animations.len(), orig.animations.len());
        for (a, b) in orig.bones.iter().zip(imported.bones.iter()) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.parent, b.parent);
            assert!((a.rest_local.translation - b.rest_local.translation).length() < 1e-4);
        }
        assert_eq!(imported.animations[0].name, "Idle");
        assert_eq!(imported.animations[1].name, "Walk");
        assert!(!imported.animations[1].channels.is_empty());
    }

    fn build_minimal_glb(json_val: serde_json::Value, bin: &[u8]) -> Vec<u8> {
        let mut json_bytes = serde_json::to_vec(&json_val).unwrap();
        while !json_bytes.len().is_multiple_of(4) {
            json_bytes.push(b' ');
        }
        let mut bin_padded = bin.to_vec();
        while !bin_padded.len().is_multiple_of(4) {
            bin_padded.push(0);
        }
        let has_bin = !bin_padded.is_empty();
        let total_len = 12 + 8 + json_bytes.len() + if has_bin { 8 + bin_padded.len() } else { 0 };
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total_len as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&json_bytes);
        if has_bin {
            out.extend_from_slice(&(bin_padded.len() as u32).to_le_bytes());
            out.extend_from_slice(b"BIN\0");
            out.extend_from_slice(&bin_padded);
        }
        out
    }

    #[test]
    fn g3_glb_rig_import_handles_intermediate_wrapper_async_channels_and_singular_matrix() {
        // 1. Intermediate non-joint wrapper between JointA (0) and JointB (2) + async T/R channels.
        let mut bin = Vec::new();
        let push_floats = |buf: &mut Vec<u8>, vals: &[f32]| -> (usize, usize) {
            let offset = buf.len();
            for &v in vals {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            (offset, buf.len() - offset)
        };
        // Translation times [0.0, 1.0], values [0,0,0] -> [0,2,0]
        let (t_in_off, t_in_len) = push_floats(&mut bin, &[0.0, 1.0]);
        let (t_out_off, t_out_len) = push_floats(&mut bin, &[0.0, 0.0, 0.0, 0.0, 2.0, 0.0]);
        // Rotation times [0.0, 0.5, 1.0], values identity -> 90deg Y -> 180deg Y
        let q0 = Quat::IDENTITY.to_array();
        let q1 = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2).to_array();
        let q2 = Quat::from_rotation_y(std::f32::consts::PI).to_array();
        let (r_in_off, r_in_len) = push_floats(&mut bin, &[0.0, 0.5, 1.0]);
        let mut r_vals = Vec::new();
        r_vals.extend_from_slice(&q0);
        r_vals.extend_from_slice(&q1);
        r_vals.extend_from_slice(&q2);
        let (r_out_off, r_out_len) = push_floats(&mut bin, &r_vals);

        let gltf_json = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [
                { "buffer": 0, "byteOffset": t_in_off, "byteLength": t_in_len },
                { "buffer": 0, "byteOffset": t_out_off, "byteLength": t_out_len },
                { "buffer": 0, "byteOffset": r_in_off, "byteLength": r_in_len },
                { "buffer": 0, "byteOffset": r_out_off, "byteLength": r_out_len }
            ],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0.0], "max": [1.0] },
                { "bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC3" },
                { "bufferView": 2, "componentType": 5126, "count": 3, "type": "SCALAR", "min": [0.0], "max": [1.0] },
                { "bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4" }
            ],
            "nodes": [
                { "name": "RootJoint", "children": [1] },
                { "name": "NonJointWrapper", "translation": [0.0, 1.0, 0.0], "children": [2] },
                { "name": "ChildJoint", "translation": [0.0, 0.5, 0.0] }
            ],
            "skins": [{ "joints": [0, 2] }],
            "animations": [{
                "name": "AsyncClip",
                "samplers": [
                    { "input": 0, "output": 1, "interpolation": "LINEAR" },
                    { "input": 2, "output": 3, "interpolation": "LINEAR" }
                ],
                "channels": [
                    { "sampler": 0, "target": { "node": 0, "path": "translation" } },
                    { "sampler": 1, "target": { "node": 0, "path": "rotation" } }
                ]
            }]
        });
        let glb = build_minimal_glb(gltf_json, &bin);
        let rig = import_glb_rig_bytes(&glb).expect("valid wrapper + async GLB rig");
        assert_eq!(rig.bones.len(), 2);
        let root = rig.bones.iter().find(|b| b.name == "RootJoint").unwrap();
        let child = rig.bones.iter().find(|b| b.name == "ChildJoint").unwrap();
        assert_eq!(child.parent, Some(root.id));
        assert!((child.rest_local.translation - Vec3::new(0.0, 1.5, 0.0)).length() < 1e-4);

        let clip = &rig.animations[0];
        let ch = clip.channels.iter().find(|c| c.bone_id == root.id).unwrap();
        assert_eq!(ch.keyframes.len(), 3);
        let mid = ch
            .keyframes
            .iter()
            .find(|k| (k.time_secs - 0.5).abs() < 1e-3)
            .unwrap();
        // At t=0.5, translation must be interpolated to [0, 1, 0], NOT snapped to rest [0, 0, 0].
        assert!(
            (mid.translation - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-4,
            "async T/R channel must interpolate translation at rotation-only keyframe, got {:?}",
            mid.translation
        );

        // 2. Singular (zero-scale) ancestor matrix must fail cleanly without panicking.
        let singular_json = serde_json::json!({
            "asset": { "version": "2.0" },
            "nodes": [
                { "name": "BadWrapper", "scale": [0.0, 1.0, 1.0], "children": [1] },
                { "name": "RootJoint" }
            ],
            "skins": [{ "joints": [1] }]
        });
        let bad_glb = build_minimal_glb(singular_json, &[]);
        assert!(matches!(
            import_glb_rig_bytes(&bad_glb),
            Err(IoError::InvalidFormat(_))
        ));
    }

    #[test]
    fn glb_rejects_oversized_accessor_count_before_allocation() {
        let gltf_json = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": 12 }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 12 }],
            "accessors": [{
                "bufferView": 0,
                "componentType": 5126,
                "count": 1_000_000,
                "type": "VEC3"
            }],
            "meshes": [{
                "primitives": [{
                    "attributes": { "POSITION": 0 }
                }]
            }],
            "nodes": [{ "mesh": 0 }]
        });
        let glb = build_minimal_glb(gltf_json, &[0u8; 12]);
        assert!(matches!(
            import_glb_module_bytes(&glb, PaletteIndex::DEFAULT_ACTIVE),
            Err(IoError::InvalidFormat(_))
        ));
    }

    #[test]
    fn glb_sparse_only_position_accessor_decodes_nonzero_triangle() {
        // Vertex 0 defaults to [0,0,0]; sparse overrides vertex 1 -> [1,0,0] and vertex 2 -> [0,2,0].
        let mut bin = Vec::new();
        let idx_off = bin.len();
        bin.extend_from_slice(&[1u8, 2u8]); // U8 sparse indices
        let idx_len = bin.len() - idx_off;
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let val_off = bin.len();
        for f in [1.0_f32, 0.0, 0.0, 0.0, 2.0, 0.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        let val_len = bin.len() - val_off;

        let gltf_json = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [
                { "buffer": 0, "byteOffset": idx_off, "byteLength": idx_len },
                { "buffer": 0, "byteOffset": val_off, "byteLength": val_len }
            ],
            "accessors": [{
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [0.0, 0.0, 0.0],
                "max": [1.0, 2.0, 0.0],
                "sparse": {
                    "count": 2,
                    "indices": { "bufferView": 0, "byteOffset": 0, "componentType": 5121 },
                    "values": { "bufferView": 1, "byteOffset": 0 }
                }
            }],
            "meshes": [{
                "primitives": [{
                    "attributes": { "POSITION": 0 }
                }]
            }],
            "nodes": [{ "mesh": 0 }]
        });
        let glb = build_minimal_glb(gltf_json, &bin);
        let module = import_glb_module_bytes(&glb, PaletteIndex::DEFAULT_ACTIVE)
            .expect("sparse-only POSITION GLB must decode");
        assert_eq!(module.parts.len(), 1);
        let verts = &module.parts[0].mesh.vertices;
        assert_eq!(verts.len(), 3);
        assert!((verts[0] - Vec3::new(0.0, 0.0, 0.0)).length() < 1e-5);
        assert!((verts[1] - Vec3::new(1.0, 0.0, 0.0)).length() < 1e-5);
        assert!((verts[2] - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-5);
    }

    #[test]
    fn glb_base_plus_sparse_position_accessor_applies_override() {
        let mut bin = Vec::new();
        let base_off = bin.len();
        for f in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        let base_len = bin.len() - base_off;

        let idx_off = bin.len();
        bin.extend_from_slice(&1u16.to_le_bytes()); // U16 sparse index = 1
        let idx_len = bin.len() - idx_off;
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }

        let val_off = bin.len();
        for f in [3.0_f32, 4.0, 5.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        let val_len = bin.len() - val_off;

        let gltf_json = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [
                { "buffer": 0, "byteOffset": base_off, "byteLength": base_len },
                { "buffer": 0, "byteOffset": idx_off, "byteLength": idx_len },
                { "buffer": 0, "byteOffset": val_off, "byteLength": val_len }
            ],
            "accessors": [{
                "bufferView": 0,
                "byteOffset": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [0.0, 0.0, 0.0],
                "max": [3.0, 4.0, 5.0],
                "sparse": {
                    "count": 1,
                    "indices": { "bufferView": 1, "byteOffset": 0, "componentType": 5123 },
                    "values": { "bufferView": 2, "byteOffset": 0 }
                }
            }],
            "meshes": [{
                "primitives": [{
                    "attributes": { "POSITION": 0 }
                }]
            }],
            "nodes": [{ "mesh": 0 }]
        });
        let glb = build_minimal_glb(gltf_json, &bin);
        let module = import_glb_module_bytes(&glb, PaletteIndex::DEFAULT_ACTIVE)
            .expect("base+sparse POSITION GLB must decode");
        assert_eq!(module.parts.len(), 1);
        let verts = &module.parts[0].mesh.vertices;
        assert_eq!(verts.len(), 3);
        assert!((verts[0] - Vec3::new(0.0, 0.0, 0.0)).length() < 1e-5);
        assert!((verts[1] - Vec3::new(3.0, 4.0, 5.0)).length() < 1e-5);
        assert!((verts[2] - Vec3::new(0.0, 1.0, 0.0)).length() < 1e-5);
    }

    #[test]
    fn glb_rejects_accessor_extending_past_buffer_view_length_within_blob() {
        // Blob has 64 bytes, bufferView only covers 24 bytes (2 vertices),
        // while accessor requests 3 VEC3 F32 vertices (36 bytes > view.length()).
        let bin = vec![0u8; 64];
        let gltf_json = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": 64 }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 24 }],
            "accessors": [{
                "bufferView": 0,
                "byteOffset": 0,
                "componentType": 5126,
                "count": 3,
                "type": "VEC3",
                "min": [0.0, 0.0, 0.0],
                "max": [0.0, 0.0, 0.0]
            }],
            "meshes": [{
                "primitives": [{
                    "attributes": { "POSITION": 0 }
                }]
            }],
            "nodes": [{ "mesh": 0 }]
        });
        let glb = build_minimal_glb(gltf_json, &bin);
        assert!(matches!(
            import_glb_module_bytes(&glb, PaletteIndex::DEFAULT_ACTIVE),
            Err(IoError::InvalidFormat(_))
        ));
    }

    #[test]
    fn glb_module_rejects_oversized_joints_and_weights_accessor_count_before_allocation() {
        let mut bin = Vec::with_capacity(36);
        for f in [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        let oversized_count = MAX_IMPORT_ACCESSOR_ITEMS + 1;
        for (attr_name, comp_type) in [("JOINTS_0", 5123u32), ("WEIGHTS_0", 5126u32)] {
            let gltf_json = serde_json::json!({
                "asset": { "version": "2.0" },
                "buffers": [{ "byteLength": bin.len() }],
                "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
                "accessors": [
                    {
                        "bufferView": 0,
                        "componentType": 5126,
                        "count": 3,
                        "type": "VEC3",
                        "min": [0.0, 0.0, 0.0],
                        "max": [1.0, 1.0, 0.0]
                    },
                    {
                        "componentType": comp_type,
                        "count": oversized_count,
                        "type": "VEC4"
                    }
                ],
                "meshes": [{
                    "primitives": [{
                        "attributes": {
                            "POSITION": 0,
                            attr_name: 1
                        }
                    }]
                }],
                "nodes": [{ "mesh": 0 }]
            });
            let glb = build_minimal_glb(gltf_json, &bin);
            assert!(
                matches!(
                    import_glb_module_bytes(&glb, PaletteIndex::DEFAULT_ACTIVE),
                    Err(IoError::InvalidFormat(_))
                ),
                "expected InvalidFormat for oversized {attr_name} accessor count"
            );
        }
    }

    #[test]
    fn issue_31_obj_stl_and_textured_glb_roundtrip_welding_and_materials() {
        use tessel_core::{validate_mesh_topology, Command, PrimitiveKind, Rgba8};

        let mut scene = SceneState::new();
        let mat = PaletteIndex::new(4).unwrap();
        Command::CreatePrimitiveMesh {
            name: "CubeA".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();

        // 1. OBJ round-trip welds vertices cleanly (8 verts, 12 faces, clean topology).
        let (obj_text, _) = export_obj_string(&scene, ExportPreset::Godot4).unwrap();
        let obj_v_lines = obj_text.lines().filter(|l| l.starts_with("v ")).count();
        assert_eq!(obj_v_lines, 8, "exported OBJ should deduplicate vertices");
        let imported_obj = import_obj_str(&obj_text, mat).unwrap();
        assert_eq!(imported_obj.vertices.len(), 8);
        assert_eq!(imported_obj.faces.len(), 12);
        let obj_topo = validate_mesh_topology(&imported_obj);
        assert!(
            obj_topo.is_clean,
            "OBJ topology must be clean: {obj_topo:?}"
        );

        // Also weld an explicitly unwelded triangle-soup OBJ (36 duplicate v lines -> 8 verts).
        let mut soup_obj = String::new();
        let tri = scene
            .lowpoly_meshes
            .values()
            .next()
            .unwrap()
            .to_triangulated_flat();
        for v in &tri.vertices {
            let _ = writeln!(
                soup_obj,
                "v {} {} {}",
                v.position[0], v.position[1], v.position[2]
            );
        }
        for c in tri.indices.as_chunks::<3>().0 {
            let _ = writeln!(soup_obj, "f {} {} {}", c[0] + 1, c[1] + 1, c[2] + 1);
        }
        let welded_soup = import_obj_str(&soup_obj, mat).unwrap();
        assert_eq!(welded_soup.vertices.len(), 8);
        assert_eq!(welded_soup.faces.len(), 12);
        assert!(validate_mesh_topology(&welded_soup).is_clean);

        // 2. Binary & ASCII STL round-trip welds vertices cleanly.
        let (stl_bin, stl_tris) = export_stl_bytes(&scene, ExportPreset::Godot4).unwrap();
        assert_eq!(stl_tris, 12);
        let imported_stl = import_stl_bytes(&stl_bin, mat).unwrap();
        assert_eq!(imported_stl.vertices.len(), 8);
        assert_eq!(imported_stl.faces.len(), 12);
        let stl_topo = validate_mesh_topology(&imported_stl);
        assert!(
            stl_topo.is_clean,
            "STL topology must be clean: {stl_topo:?}"
        );

        let ascii_stl = "\
solid tri
  facet normal 0 0 1
    outer loop
      vertex 0 0 0
      vertex 1 0 0
      vertex 0 1 0
    endloop
  endfacet
endsolid tri
";
        let ascii_mesh = import_stl_bytes(ascii_stl.as_bytes(), mat).unwrap();
        assert_eq!(ascii_mesh.vertices.len(), 3);
        assert_eq!(ascii_mesh.faces.len(), 1);

        // 3. Multi-node textured GLB round-trip preserves transforms, textures, and UVs.
        let id_a = scene.selected_node.unwrap();
        if let Some(m) = scene.lowpoly_meshes.get_mut(&id_a) {
            std::sync::Arc::make_mut(m).texture =
                Some(MeshTexture::solid(8, 8, Rgba8::rgb(220, 40, 40)));
        }
        Command::CreatePrimitiveMesh {
            name: "CubeB".into(),
            kind: PrimitiveKind::Cube,
            size: 1.0,
            material: mat,
        }
        .apply(&mut scene)
        .unwrap();
        let id_b = scene.selected_node.unwrap();
        if let Some(m) = scene.lowpoly_meshes.get_mut(&id_b) {
            std::sync::Arc::make_mut(m).texture =
                Some(MeshTexture::solid(8, 8, Rgba8::rgb(40, 80, 220)));
        }
        Command::SetNodeTransform {
            node_id: id_b,
            transform: Transform {
                translation: Vec3::new(4.0, 0.0, 0.0),
                ..Transform::default()
            },
        }
        .apply(&mut scene)
        .unwrap();

        let (glb, _) = crate::export_glb_bytes(&scene, ExportPreset::Godot4).unwrap();
        let imported_glb = import_glb_bytes(&glb, mat).unwrap();
        assert_eq!(imported_glb.faces.len(), 24);
        assert!(
            imported_glb.texture.is_some(),
            "textured multi-node GLB import must preserve embedded textures via atlas"
        );
        assert!(imported_glb.faces.iter().all(|f| f.uvs.len() == 3));
        let (_, hi) = imported_glb.bounds();
        assert!(
            hi.x > 4.0,
            "multi-node GLB import must preserve node world transforms (hi.x={})",
            hi.x
        );
    }
}
