use crate::error::CoreError;
use crate::palette::{Palette, PaletteIndex};

use super::chunk::CHUNK_SIZE;
use super::nano::{ChunkCoord, VoxelCoord};
use super::volume::VoxelVolume;

/// Pure CPU vertex output from Greedy Meshing (renderer maps directly to `StudioVertex3D`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub palette_index: PaletteIndex,
    pub ao: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VoxelMeshOutput {
    pub vertices: Vec<VoxelVertex>,
    pub indices: Vec<u32>,
}

/// Split greedy-meshing output separating opaque (`transmission == 0.0`) and
/// translucent/glass (`transmission > 0.0`) voxel geometry (`H3`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SplitVoxelMeshOutput {
    pub opaque: VoxelMeshOutput,
    pub translucent: VoxelMeshOutput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MaskCell {
    color: PaletteIndex,
    back_face: bool,
    ao: [u8; 4],
}

/// Runs deterministic Greedy Meshing across the entire `VoxelVolume` with per-vertex AO
/// and CCW front-face winding (Right-Handed Y-Up).
/// `unit_scale` maps 1 voxel to world meters (e.g. `0.1` or `1.0`).
///
/// # Errors
/// Returns [`CoreError::OutOfBounds`] when `unit_scale` is non-finite or `<= 0.0`, or when the
/// volume's bounding-box span exceeds [`super::ops::GREEDY_MESH_MAX_SPAN`] (`513`) voxels along
/// any axis.
pub fn try_greedy_mesh_volume(
    volume: &VoxelVolume,
    unit_scale: f32,
) -> Result<VoxelMeshOutput, CoreError> {
    if !unit_scale.is_finite() || unit_scale <= 0.0 {
        return Err(CoreError::OutOfBounds);
    }
    let mut output = VoxelMeshOutput::default();
    let Some((min_b, max_b)) = volume.bounds() else {
        return Ok(output);
    };

    let max_span = i64::from(super::ops::GREEDY_MESH_MAX_SPAN);
    let dx = i64::from(max_b.x) - i64::from(min_b.x) + 1;
    let dy = i64::from(max_b.y) - i64::from(min_b.y) + 1;
    let dz = i64::from(max_b.z) - i64::from(min_b.z) + 1;
    if dx <= 0 || dy <= 0 || dz <= 0 || dx > max_span || dy > max_span || dz > max_span {
        return Err(CoreError::OutOfBounds);
    }
    let dims = [dx as usize, dy as usize, dz as usize];
    let origin = [min_b.x, min_b.y, min_b.z];

    let sample =
        |p: [i32; 3]| -> Option<PaletteIndex> { volume.get(VoxelCoord::new(p[0], p[1], p[2])) };

    for d in 0..3usize {
        let u = (d + 1) % 3;
        let v = (d + 2) % 3;
        let u_len = dims[u];
        let v_len = dims[v];
        let mut mask: Vec<Option<MaskCell>> = vec![None; u_len * v_len];

        let mut q = [0i32; 3];
        q[d] = 1;

        for slice in -1..(dims[d] as i32) {
            mask.fill(None);
            let mut n = 0usize;

            for j in 0..v_len {
                for i in 0..u_len {
                    let mut a_pos = origin;
                    a_pos[d] += slice;
                    a_pos[u] += i as i32;
                    a_pos[v] += j as i32;

                    let b_pos = [a_pos[0] + q[0], a_pos[1] + q[1], a_pos[2] + q[2]];
                    let a = sample(a_pos);
                    let b = sample(b_pos);

                    mask[n] = match (a, b) {
                        (Some(color), None) => {
                            let ao = compute_face_ao(&sample, b_pos, u, v);
                            Some(MaskCell {
                                color,
                                back_face: false,
                                ao,
                            })
                        }
                        (None, Some(color)) => {
                            let ao = compute_face_ao(&sample, a_pos, u, v);
                            Some(MaskCell {
                                color,
                                back_face: true,
                                ao,
                            })
                        }
                        _ => None,
                    };
                    n += 1;
                }
            }

            // Greedy merge rectangles in `mask`
            let mut j = 0usize;
            while j < v_len {
                let mut i = 0usize;
                while i < u_len {
                    let Some(cell) = mask[j * u_len + i] else {
                        i += 1;
                        continue;
                    };

                    let mut w = 1usize;
                    while i + w < u_len && mask[j * u_len + i + w] == Some(cell) {
                        w += 1;
                    }

                    let mut h = 1usize;
                    'height: while j + h < v_len {
                        for k in 0..w {
                            if mask[(j + h) * u_len + i + k] != Some(cell) {
                                break 'height;
                            }
                        }
                        h += 1;
                    }

                    // Emit merged quad
                    let mut x = origin;
                    x[d] += slice + 1;
                    x[u] += i as i32;
                    x[v] += j as i32;

                    let mut du = [0i32; 3];
                    du[u] = w as i32;
                    let mut dv = [0i32; 3];
                    dv[v] = h as i32;

                    let p0 = [
                        x[0] as f32 * unit_scale,
                        x[1] as f32 * unit_scale,
                        x[2] as f32 * unit_scale,
                    ];
                    let p1 = [
                        (x[0] + du[0]) as f32 * unit_scale,
                        (x[1] + du[1]) as f32 * unit_scale,
                        (x[2] + du[2]) as f32 * unit_scale,
                    ];
                    let p2 = [
                        (x[0] + du[0] + dv[0]) as f32 * unit_scale,
                        (x[1] + du[1] + dv[1]) as f32 * unit_scale,
                        (x[2] + du[2] + dv[2]) as f32 * unit_scale,
                    ];
                    let p3 = [
                        (x[0] + dv[0]) as f32 * unit_scale,
                        (x[1] + dv[1]) as f32 * unit_scale,
                        (x[2] + dv[2]) as f32 * unit_scale,
                    ];

                    let mut normal = [0.0f32; 3];
                    normal[d] = if cell.back_face { -1.0 } else { 1.0 };

                    let base = output.vertices.len() as u32;
                    let ao_f = |v: u8| 0.55 + (f32::from(v) / 3.0) * 0.45;
                    output.vertices.push(VoxelVertex {
                        position: p0,
                        normal,
                        palette_index: cell.color,
                        ao: ao_f(cell.ao[0]),
                    });
                    output.vertices.push(VoxelVertex {
                        position: p1,
                        normal,
                        palette_index: cell.color,
                        ao: ao_f(cell.ao[1]),
                    });
                    output.vertices.push(VoxelVertex {
                        position: p2,
                        normal,
                        palette_index: cell.color,
                        ao: ao_f(cell.ao[2]),
                    });
                    output.vertices.push(VoxelVertex {
                        position: p3,
                        normal,
                        palette_index: cell.color,
                        ao: ao_f(cell.ao[3]),
                    });

                    // Winding: (u × v) = +d in right-handed cyclic order (0,1,2) -> (1,2,0) -> (2,0,1)
                    // So (p0, p1, p2) & (p0, p2, p3) is CCW when looking from +d.
                    if cell.back_face {
                        output.indices.extend_from_slice(&[
                            base,
                            base + 3,
                            base + 2,
                            base,
                            base + 2,
                            base + 1,
                        ]);
                    } else {
                        output.indices.extend_from_slice(&[
                            base,
                            base + 1,
                            base + 2,
                            base,
                            base + 2,
                            base + 3,
                        ]);
                    }

                    for dy in 0..h {
                        for dx in 0..w {
                            mask[(j + dy) * u_len + i + dx] = None;
                        }
                    }
                    i += w;
                }
                j += 1;
            }
        }
    }

    Ok(output)
}

/// Runs deterministic Greedy Meshing across the entire `VoxelVolume` with per-vertex AO
/// and CCW front-face winding (Right-Handed Y-Up).
/// `unit_scale` maps 1 voxel to world meters (e.g. `0.1` or `1.0`).
///
/// # Limitations
/// Volumes whose bounding-box span exceeds [`super::ops::GREEDY_MESH_MAX_SPAN`] (`513`) voxels
/// along any axis (or non-finite `unit_scale`) return an empty `VoxelMeshOutput` as a
/// memory-safety cap on the 2D greedy-meshing slice mask. Prefer [`try_greedy_mesh_volume`]
/// when callers need an explicit [`CoreError::OutOfBounds`] instead of a silent empty fallback.
pub fn greedy_mesh_volume(volume: &VoxelVolume, unit_scale: f32) -> VoxelMeshOutput {
    try_greedy_mesh_volume(volume, unit_scale).unwrap_or_default()
}

/// Runs split Greedy Meshing across `volume` using `palette` transmission hints (`H3`):
/// - `opaque`: voxels with `transmission == 0.0` (never culled by neighboring translucent voxels).
/// - `translucent`: voxels with `transmission > 0.0` (internal faces between identical
///   `PaletteIndex` translucent voxels are culled; faces between different translucent indices
///   are preserved; faces flush against opaque voxels are culled to avoid Z-fighting).
pub fn greedy_mesh_volume_split(
    volume: &VoxelVolume,
    palette: &Palette,
    unit_scale: f32,
) -> SplitVoxelMeshOutput {
    if !unit_scale.is_finite() || unit_scale <= 0.0 {
        return SplitVoxelMeshOutput::default();
    }
    let mut is_translucent_slot = [false; 256];
    let mut any_translucent_palette = false;
    for raw in 1u8..=255 {
        if let Ok(idx) = PaletteIndex::new(raw) {
            if palette
                .get(idx)
                .is_some_and(|e| e.transmission > 0.0 || e.fresnel_fade_power > 0.0)
            {
                is_translucent_slot[usize::from(raw)] = true;
                any_translucent_palette = true;
            }
        }
    }
    if !any_translucent_palette {
        return SplitVoxelMeshOutput {
            opaque: greedy_mesh_volume(volume, unit_scale),
            translucent: VoxelMeshOutput::default(),
        };
    }

    let mut out = SplitVoxelMeshOutput::default();
    let Some((min_b, max_b)) = volume.bounds() else {
        return out;
    };

    let dx = i64::from(max_b.x) - i64::from(min_b.x) + 1;
    let dy = i64::from(max_b.y) - i64::from(min_b.y) + 1;
    let dz = i64::from(max_b.z) - i64::from(min_b.z) + 1;
    if dx <= 0 || dy <= 0 || dz <= 0 || dx > 513 || dy > 513 || dz > 513 {
        return out;
    }
    let dims = [dx as usize, dy as usize, dz as usize];
    let origin = [min_b.x, min_b.y, min_b.z];

    let is_trans = |c: PaletteIndex| -> bool { is_translucent_slot[usize::from(c.get())] };
    let sample =
        |p: [i32; 3]| -> Option<PaletteIndex> { volume.get(VoxelCoord::new(p[0], p[1], p[2])) };
    let sample_opaque =
        |p: [i32; 3]| -> Option<PaletteIndex> { sample(p).filter(|&c| !is_trans(c)) };

    for d in 0..3usize {
        let u = (d + 1) % 3;
        let v = (d + 2) % 3;
        let u_len = dims[u];
        let v_len = dims[v];
        let mut opaque_mask: Vec<Option<MaskCell>> = vec![None; u_len * v_len];
        let mut trans_front_mask: Vec<Option<MaskCell>> = vec![None; u_len * v_len];
        let mut trans_back_mask: Vec<Option<MaskCell>> = vec![None; u_len * v_len];

        let mut q = [0i32; 3];
        q[d] = 1;

        for slice in -1..(dims[d] as i32) {
            opaque_mask.fill(None);
            trans_front_mask.fill(None);
            trans_back_mask.fill(None);
            let mut n = 0usize;

            for j in 0..v_len {
                for i in 0..u_len {
                    let mut a_pos = origin;
                    a_pos[d] += slice;
                    a_pos[u] += i as i32;
                    a_pos[v] += j as i32;

                    let b_pos = [a_pos[0] + q[0], a_pos[1] + q[1], a_pos[2] + q[2]];
                    let a = sample(a_pos);
                    let b = sample(b_pos);
                    let a_opaque = a.filter(|&c| !is_trans(c));
                    let b_opaque = b.filter(|&c| !is_trans(c));
                    let a_trans = a.filter(|&c| is_trans(c));
                    let b_trans = b.filter(|&c| is_trans(c));

                    // Opaque faces: translucent neighbors NEVER cull opaque geometry.
                    opaque_mask[n] = match (a_opaque, b_opaque) {
                        (Some(color), None) => Some(MaskCell {
                            color,
                            back_face: false,
                            ao: compute_face_ao(&sample_opaque, b_pos, u, v),
                        }),
                        (None, Some(color)) => Some(MaskCell {
                            color,
                            back_face: true,
                            ao: compute_face_ao(&sample_opaque, a_pos, u, v),
                        }),
                        _ => None,
                    };

                    // Translucent front (+d) face on `a`:
                    // Emit against air or a DIFFERENT translucent palette index;
                    // cull against identical translucent index or opaque neighbor (avoids Z-fighting).
                    if let Some(ca) = a_trans {
                        let visible = match b {
                            None => true,
                            Some(cb) => is_trans(cb) && cb != ca,
                        };
                        if visible {
                            trans_front_mask[n] = Some(MaskCell {
                                color: ca,
                                back_face: false,
                                ao: [3, 3, 3, 3],
                            });
                        }
                    }

                    // Translucent back (-d) face on `b`:
                    if let Some(cb) = b_trans {
                        let visible = match a {
                            None => true,
                            Some(ca) => is_trans(ca) && ca != cb,
                        };
                        if visible {
                            trans_back_mask[n] = Some(MaskCell {
                                color: cb,
                                back_face: true,
                                ao: [3, 3, 3, 3],
                            });
                        }
                    }

                    n += 1;
                }
            }

            emit_merged_mask(
                &mut opaque_mask,
                &mut out.opaque,
                origin,
                d,
                u,
                v,
                u_len,
                v_len,
                slice,
                unit_scale,
            );
            emit_merged_mask(
                &mut trans_front_mask,
                &mut out.translucent,
                origin,
                d,
                u,
                v,
                u_len,
                v_len,
                slice,
                unit_scale,
            );
            emit_merged_mask(
                &mut trans_back_mask,
                &mut out.translucent,
                origin,
                d,
                u,
                v,
                u_len,
                v_len,
                slice,
                unit_scale,
            );
        }
    }

    out
}

const PADDED_CHUNK_DIM: usize = CHUNK_SIZE + 2;
const PADDED_CHUNK_LEN: usize = PADDED_CHUNK_DIM * PADDED_CHUNK_DIM * PADDED_CHUNK_DIM;
const CHUNK_SLICE_LEN: usize = CHUNK_SIZE * CHUNK_SIZE;

/// Stack-allocated `18x18x18` padded staging buffer (`5,832 B`) holding the target `16x16x16`
/// chunk at `1..=16` and its 1-voxel boundary halo from up to 26 neighbor chunks at `0` / `17` (`B6`).
struct PaddedChunkStaging {
    cells: [u8; PADDED_CHUNK_LEN],
}

impl PaddedChunkStaging {
    fn from_volume(volume: &VoxelVolume, chunk_coord: ChunkCoord) -> Option<Self> {
        let center = volume.chunks().get(&chunk_coord)?;
        let mut staging = Self {
            cells: [0u8; PADDED_CHUNK_LEN],
        };
        if center.is_empty() {
            return Some(staging);
        }

        let cs = CHUNK_SIZE;
        let center_raw = center.raw_cells();
        if center_raw.len() == cs * cs * cs {
            for ly in 0..cs {
                for lz in 0..cs {
                    let src_off = (ly * cs + lz) * cs;
                    let dst_off = Self::idx(1, ly + 1, lz + 1);
                    staging.cells[dst_off..dst_off + cs]
                        .copy_from_slice(&center_raw[src_off..src_off + cs]);
                }
            }
        }

        // Copy 1-voxel boundary halo from up to 26 adjacent chunks (6 faces + 12 edges + 8 corners).
        for dy in -1i32..=1 {
            let Some(ny) = chunk_coord.y.checked_add(dy) else {
                continue;
            };
            let (sy_start, sy_end, dst_y_base) = match dy {
                -1 => (cs - 1, cs, 0usize),
                0 => (0, cs, 1usize),
                _ => (0, 1, cs + 1),
            };
            for dz in -1i32..=1 {
                let Some(nz) = chunk_coord.z.checked_add(dz) else {
                    continue;
                };
                let (sz_start, sz_end, dst_z_base) = match dz {
                    -1 => (cs - 1, cs, 0usize),
                    0 => (0, cs, 1usize),
                    _ => (0, 1, cs + 1),
                };
                for dx in -1i32..=1 {
                    if dx == 0 && dy == 0 && dz == 0 {
                        continue;
                    }
                    let Some(nx) = chunk_coord.x.checked_add(dx) else {
                        continue;
                    };
                    let nc = ChunkCoord::new(nx, ny, nz);
                    let Some(nchunk) = volume.chunks().get(&nc) else {
                        continue;
                    };
                    if nchunk.is_empty() {
                        continue;
                    }
                    let nraw = nchunk.raw_cells();
                    if nraw.len() != cs * cs * cs {
                        continue;
                    }
                    let (sx_start, sx_end, dst_x_base) = match dx {
                        -1 => (cs - 1, cs, 0usize),
                        0 => (0, cs, 1usize),
                        _ => (0, 1, cs + 1),
                    };
                    let span_x = sx_end - sx_start;
                    for (yi, sy) in (sy_start..sy_end).enumerate() {
                        let py = dst_y_base + yi;
                        for (zi, sz) in (sz_start..sz_end).enumerate() {
                            let pz = dst_z_base + zi;
                            let src_off = (sy * cs + sz) * cs + sx_start;
                            let dst_off = Self::idx(dst_x_base, py, pz);
                            staging.cells[dst_off..dst_off + span_x]
                                .copy_from_slice(&nraw[src_off..src_off + span_x]);
                        }
                    }
                }
            }
        }

        Some(staging)
    }

    #[inline]
    const fn idx(px: usize, py: usize, pz: usize) -> usize {
        (py * PADDED_CHUNK_DIM + pz) * PADDED_CHUNK_DIM + px
    }

    /// Samples a voxel at chunk-local coordinates `(lx, ly, lz)` where each axis is in `-1..=16`.
    #[inline]
    fn get_local(&self, lx: i32, ly: i32, lz: i32) -> Option<PaletteIndex> {
        let px = usize::try_from(lx.checked_add(1)?).ok()?;
        let py = usize::try_from(ly.checked_add(1)?).ok()?;
        let pz = usize::try_from(lz.checked_add(1)?).ok()?;
        if px >= PADDED_CHUNK_DIM || py >= PADDED_CHUNK_DIM || pz >= PADDED_CHUNK_DIM {
            return None;
        }
        let raw = *self.cells.get(Self::idx(px, py, pz))?;
        PaletteIndex::new(raw).ok()
    }
}

/// Runs split Binary Greedy Meshing strictly for a single `16x16x16` chunk `chunk_coord`, staging
/// the chunk and its 26 neighbor halos into an `18x18x18` stack buffer and merging slices via `u16`
/// bitmasks with zero per-slice heap allocations (`A3`, `B6`).
pub fn greedy_mesh_chunk_split(
    volume: &VoxelVolume,
    chunk_coord: ChunkCoord,
    palette: &Palette,
    unit_scale: f32,
) -> SplitVoxelMeshOutput {
    let mut out = SplitVoxelMeshOutput::default();
    let Some(staging) = PaddedChunkStaging::from_volume(volume, chunk_coord) else {
        return out;
    };

    let mut is_translucent_slot = [false; 256];
    let mut any_translucent_palette = false;
    for raw in 1u8..=255 {
        if let Ok(idx) = PaletteIndex::new(raw) {
            if palette
                .get(idx)
                .is_some_and(|e| e.transmission > 0.0 || e.fresnel_fade_power > 0.0)
            {
                is_translucent_slot[usize::from(raw)] = true;
                any_translucent_palette = true;
            }
        }
    }

    let cs = CHUNK_SIZE;
    let cs_i32 = CHUNK_SIZE as i32;
    let origin = [
        chunk_coord.x.saturating_mul(cs_i32),
        chunk_coord.y.saturating_mul(cs_i32),
        chunk_coord.z.saturating_mul(cs_i32),
    ];

    let is_trans = |c: PaletteIndex| -> bool {
        any_translucent_palette && is_translucent_slot[usize::from(c.get())]
    };
    let sample = |p: [i32; 3]| -> Option<PaletteIndex> { staging.get_local(p[0], p[1], p[2]) };
    let sample_opaque =
        |p: [i32; 3]| -> Option<PaletteIndex> { sample(p).filter(|&c| !is_trans(c)) };

    let mut opaque_cells: [Option<MaskCell>; CHUNK_SLICE_LEN] = [None; CHUNK_SLICE_LEN];
    let mut trans_front_cells: [Option<MaskCell>; CHUNK_SLICE_LEN] = [None; CHUNK_SLICE_LEN];
    let mut trans_back_cells: [Option<MaskCell>; CHUNK_SLICE_LEN] = [None; CHUNK_SLICE_LEN];

    for d in 0..3usize {
        let u = (d + 1) % 3;
        let v = (d + 2) % 3;
        let mut q = [0i32; 3];
        q[d] = 1;

        for slice in -1..cs_i32 {
            let a_in_chunk = slice >= 0;
            let b_in_chunk = slice + 1 < cs_i32;
            let mut opaque_bits = [0u16; CHUNK_SIZE];
            let mut trans_front_bits = [0u16; CHUNK_SIZE];
            let mut trans_back_bits = [0u16; CHUNK_SIZE];

            for j in 0..cs {
                let row_off = j * cs;
                let mut row_opaque = 0u16;
                let mut row_trans_front = 0u16;
                let mut row_trans_back = 0u16;

                for i in 0..cs {
                    let mut a_pos = [0i32; 3];
                    a_pos[d] = slice;
                    a_pos[u] = i as i32;
                    a_pos[v] = j as i32;

                    let b_pos = [a_pos[0] + q[0], a_pos[1] + q[1], a_pos[2] + q[2]];
                    let a = sample(a_pos);
                    let b = sample(b_pos);
                    let a_opaque = a.filter(|&c| !is_trans(c));
                    let b_opaque = b.filter(|&c| !is_trans(c));
                    let bit = 1u16 << i;
                    let idx = row_off + i;

                    match (a_opaque, b_opaque) {
                        (Some(color), None) if a_in_chunk => {
                            opaque_cells[idx] = Some(MaskCell {
                                color,
                                back_face: false,
                                ao: compute_face_ao(&sample_opaque, b_pos, u, v),
                            });
                            row_opaque |= bit;
                        }
                        (None, Some(color)) if b_in_chunk => {
                            opaque_cells[idx] = Some(MaskCell {
                                color,
                                back_face: true,
                                ao: compute_face_ao(&sample_opaque, a_pos, u, v),
                            });
                            row_opaque |= bit;
                        }
                        _ => {}
                    }

                    if any_translucent_palette {
                        if a_in_chunk {
                            if let Some(ca) = a.filter(|&c| is_trans(c)) {
                                let visible = match b {
                                    None => true,
                                    Some(cb) => is_trans(cb) && cb != ca,
                                };
                                if visible {
                                    trans_front_cells[idx] = Some(MaskCell {
                                        color: ca,
                                        back_face: false,
                                        ao: [3, 3, 3, 3],
                                    });
                                    row_trans_front |= bit;
                                }
                            }
                        }
                        if b_in_chunk {
                            if let Some(cb) = b.filter(|&c| is_trans(c)) {
                                let visible = match a {
                                    None => true,
                                    Some(ca) => is_trans(ca) && ca != cb,
                                };
                                if visible {
                                    trans_back_cells[idx] = Some(MaskCell {
                                        color: cb,
                                        back_face: true,
                                        ao: [3, 3, 3, 3],
                                    });
                                    row_trans_back |= bit;
                                }
                            }
                        }
                    }
                }

                opaque_bits[j] = row_opaque;
                if any_translucent_palette {
                    trans_front_bits[j] = row_trans_front;
                    trans_back_bits[j] = row_trans_back;
                }
            }

            if opaque_bits.iter().any(|&b| b != 0) {
                emit_binary_merged_mask_16(
                    &opaque_cells,
                    &mut opaque_bits,
                    &mut out.opaque,
                    origin,
                    d,
                    u,
                    v,
                    slice,
                    unit_scale,
                );
            }
            if any_translucent_palette {
                if trans_front_bits.iter().any(|&b| b != 0) {
                    emit_binary_merged_mask_16(
                        &trans_front_cells,
                        &mut trans_front_bits,
                        &mut out.translucent,
                        origin,
                        d,
                        u,
                        v,
                        slice,
                        unit_scale,
                    );
                }
                if trans_back_bits.iter().any(|&b| b != 0) {
                    emit_binary_merged_mask_16(
                        &trans_back_cells,
                        &mut trans_back_bits,
                        &mut out.translucent,
                        origin,
                        d,
                        u,
                        v,
                        slice,
                        unit_scale,
                    );
                }
            }
        }
    }

    out
}

/// Bitmask-accelerated greedy quad merger for a `16x16` chunk slice (`B6`).
/// Uses `trailing_zeros()` and `u16` row span masks to skip empty cells and merge
/// identical `MaskCell` runs in `O(1)` bitwise steps with zero heap allocation.
#[allow(clippy::too_many_arguments)]
fn emit_binary_merged_mask_16(
    cells: &[Option<MaskCell>; CHUNK_SLICE_LEN],
    row_bits: &mut [u16; CHUNK_SIZE],
    output: &mut VoxelMeshOutput,
    origin: [i32; 3],
    d: usize,
    u: usize,
    v: usize,
    slice: i32,
    unit_scale: f32,
) {
    let cs = CHUNK_SIZE;
    for j in 0..cs {
        while row_bits[j] != 0 {
            let i = row_bits[j].trailing_zeros() as usize;
            let row_off = j * cs;
            let Some(cell) = cells[row_off + i] else {
                row_bits[j] &= !(1u16 << i);
                continue;
            };

            // Maximum contiguous set bits starting at `i` in `row_bits[j]`.
            let max_w = (!(row_bits[j] >> i)).trailing_zeros() as usize;
            let mut w = 1usize;
            while w < max_w && cells[row_off + i + w] == Some(cell) {
                w += 1;
            }

            let span_mask = (((1u32 << w) - 1) << i) as u16;
            let mut h = 1usize;
            'height: while j + h < cs {
                if (row_bits[j + h] & span_mask) != span_mask {
                    break 'height;
                }
                let next_row_off = (j + h) * cs;
                for k in 0..w {
                    if cells[next_row_off + i + k] != Some(cell) {
                        break 'height;
                    }
                }
                h += 1;
            }

            emit_greedy_quad(output, origin, d, u, v, slice, i, j, w, h, cell, unit_scale);

            let clear_mask = !span_mask;
            for dy in 0..h {
                row_bits[j + dy] &= clear_mask;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_greedy_quad(
    output: &mut VoxelMeshOutput,
    origin: [i32; 3],
    d: usize,
    u: usize,
    v: usize,
    slice: i32,
    i: usize,
    j: usize,
    w: usize,
    h: usize,
    cell: MaskCell,
    unit_scale: f32,
) {
    let mut x = origin;
    x[d] = x[d].saturating_add(slice.saturating_add(1));
    x[u] = x[u].saturating_add(i as i32);
    x[v] = x[v].saturating_add(j as i32);

    let mut du = [0i32; 3];
    du[u] = w as i32;
    let mut dv = [0i32; 3];
    dv[v] = h as i32;

    let p0 = [
        x[0] as f32 * unit_scale,
        x[1] as f32 * unit_scale,
        x[2] as f32 * unit_scale,
    ];
    let p1 = [
        (x[0] + du[0]) as f32 * unit_scale,
        (x[1] + du[1]) as f32 * unit_scale,
        (x[2] + du[2]) as f32 * unit_scale,
    ];
    let p2 = [
        (x[0] + du[0] + dv[0]) as f32 * unit_scale,
        (x[1] + du[1] + dv[1]) as f32 * unit_scale,
        (x[2] + du[2] + dv[2]) as f32 * unit_scale,
    ];
    let p3 = [
        (x[0] + dv[0]) as f32 * unit_scale,
        (x[1] + dv[1]) as f32 * unit_scale,
        (x[2] + dv[2]) as f32 * unit_scale,
    ];

    let mut normal = [0.0f32; 3];
    normal[d] = if cell.back_face { -1.0 } else { 1.0 };

    let base = output.vertices.len() as u32;
    let ao_f = |v: u8| 0.55 + (f32::from(v) / 3.0) * 0.45;
    output.vertices.push(VoxelVertex {
        position: p0,
        normal,
        palette_index: cell.color,
        ao: ao_f(cell.ao[0]),
    });
    output.vertices.push(VoxelVertex {
        position: p1,
        normal,
        palette_index: cell.color,
        ao: ao_f(cell.ao[1]),
    });
    output.vertices.push(VoxelVertex {
        position: p2,
        normal,
        palette_index: cell.color,
        ao: ao_f(cell.ao[2]),
    });
    output.vertices.push(VoxelVertex {
        position: p3,
        normal,
        palette_index: cell.color,
        ao: ao_f(cell.ao[3]),
    });

    if cell.back_face {
        output
            .indices
            .extend_from_slice(&[base, base + 3, base + 2, base, base + 2, base + 1]);
    } else {
        output
            .indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_merged_mask(
    mask: &mut [Option<MaskCell>],
    output: &mut VoxelMeshOutput,
    origin: [i32; 3],
    d: usize,
    u: usize,
    v: usize,
    u_len: usize,
    v_len: usize,
    slice: i32,
    unit_scale: f32,
) {
    let mut j = 0usize;
    while j < v_len {
        let mut i = 0usize;
        while i < u_len {
            let Some(cell) = mask[j * u_len + i] else {
                i += 1;
                continue;
            };

            let mut w = 1usize;
            while i + w < u_len && mask[j * u_len + i + w] == Some(cell) {
                w += 1;
            }

            let mut h = 1usize;
            'height: while j + h < v_len {
                for k in 0..w {
                    if mask[(j + h) * u_len + i + k] != Some(cell) {
                        break 'height;
                    }
                }
                h += 1;
            }

            emit_greedy_quad(output, origin, d, u, v, slice, i, j, w, h, cell, unit_scale);

            for dy in 0..h {
                for dx in 0..w {
                    mask[(j + dy) * u_len + i + dx] = None;
                }
            }
            i += w;
        }
        j += 1;
    }
}

fn compute_face_ao<F>(sample: &F, air_pos: [i32; 3], u: usize, v: usize) -> [u8; 4]
where
    F: Fn([i32; 3]) -> Option<PaletteIndex>,
{
    let is_solid = |du: i32, dv: i32| -> bool {
        let mut p = air_pos;
        p[u] += du;
        p[v] += dv;
        sample(p).is_some()
    };

    let vertex_ao = |s1: bool, s2: bool, corner: bool| -> u8 {
        if s1 && s2 {
            0
        } else {
            3 - u8::from(s1) - u8::from(s2) - u8::from(corner)
        }
    };

    let c0 = vertex_ao(is_solid(-1, 0), is_solid(0, -1), is_solid(-1, -1));
    let c1 = vertex_ao(is_solid(1, 0), is_solid(0, -1), is_solid(1, -1));
    let c2 = vertex_ao(is_solid(1, 0), is_solid(0, 1), is_solid(1, 1));
    let c3 = vertex_ao(is_solid(-1, 0), is_solid(0, 1), is_solid(-1, 1));
    [c0, c1, c2, c3]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_16x16x16_cube_merges_into_exactly_6_quads() {
        let mut vol = VoxelVolume::new();
        let amber = PaletteIndex::new(4).unwrap();
        for y in 0..16 {
            for z in 0..16 {
                for x in 0..16 {
                    vol.set(VoxelCoord::new(x, y, z), Some(amber));
                }
            }
        }
        assert_eq!(vol.voxel_count(), 4096);
        let mesh = greedy_mesh_volume(&vol, 0.1);
        assert_eq!(mesh.vertices.len(), 24);
        assert_eq!(mesh.indices.len(), 36); // 6 quads = 12 triangles = 36 indices
    }

    #[test]
    fn greedy_mesh_32x32x32_solid_volume_stays_compact() {
        let mut vol = VoxelVolume::new();
        let cobalt = PaletteIndex::new(7).unwrap();
        for y in 0..32 {
            for z in 0..32 {
                for x in 0..32 {
                    vol.set(VoxelCoord::new(x, y, z), Some(cobalt));
                }
            }
        }
        assert_eq!(vol.voxel_count(), 32_768);
        let mesh = greedy_mesh_volume(&vol, 0.1);
        assert_eq!(mesh.vertices.len(), 24);
        assert_eq!(mesh.indices.len(), 36);
    }

    #[test]
    fn h3_split_mesher_preserves_opaque_faces_behind_glass_and_culls_same_glass() {
        let mut palette = Palette::studio_default();
        let opaque_idx = PaletteIndex::new(1).unwrap();
        let glass_a = PaletteIndex::new(20).unwrap();
        let glass_b = PaletteIndex::new(21).unwrap();

        let mut ga =
            crate::palette::PaletteEntry::matte("GlassBlue", crate::Rgba8::rgb(120, 200, 255));
        ga.transmission = 0.85;
        ga.ior = 1.5;
        palette.set(glass_a, ga);

        let mut gb =
            crate::palette::PaletteEntry::matte("GlassAmber", crate::Rgba8::rgb(255, 190, 80));
        gb.transmission = 0.75;
        gb.ior = 1.4;
        palette.set(glass_b, gb);

        // 1. Opaque voxel adjacent to glass voxel: opaque MUST retain all 6 faces (36 indices).
        let mut vol1 = VoxelVolume::new();
        vol1.set(VoxelCoord::new(0, 0, 0), Some(opaque_idx));
        vol1.set(VoxelCoord::new(1, 0, 0), Some(glass_a));
        let split1 = greedy_mesh_volume_split(&vol1, &palette, 0.1);
        assert_eq!(
            split1.opaque.indices.len(),
            36,
            "glass neighbor must never cull opaque voxel face"
        );
        // Glass voxel has 5 exposed faces (the face flush against opaque is culled to prevent Z-fighting).
        assert_eq!(split1.translucent.indices.len(), 30);

        // 2. 2x2x2 block of identical glass voxels merges cleanly into 6 outer quads (no internal seams).
        let mut vol2 = VoxelVolume::new();
        for y in 0..2 {
            for z in 0..2 {
                for x in 0..2 {
                    vol2.set(VoxelCoord::new(x, y, z), Some(glass_a));
                }
            }
        }
        let split2 = greedy_mesh_volume_split(&vol2, &palette, 0.1);
        assert!(split2.opaque.indices.is_empty());
        assert_eq!(
            split2.translucent.indices.len(),
            36,
            "identical adjacent translucent voxels must cull internal faces"
        );

        // 3. Adjacent DIFFERENT glass voxels preserve the shared boundary faces on both sides.
        let mut vol3 = VoxelVolume::new();
        vol3.set(VoxelCoord::new(0, 0, 0), Some(glass_a));
        vol3.set(VoxelCoord::new(1, 0, 0), Some(glass_b));
        let split3 = greedy_mesh_volume_split(&vol3, &palette, 0.1);
        assert!(split3.opaque.indices.is_empty());
        assert_eq!(
            split3.translucent.indices.len(),
            72,
            "different adjacent translucent voxels must preserve boundary faces"
        );
    }

    #[test]
    fn a3_per_chunk_mesher_has_no_seams_or_duplicates_and_tracks_neighbor_versions() {
        let palette = Palette::studio_default();
        let c1 = PaletteIndex::new(2).unwrap();
        let mut vol = VoxelVolume::new();
        // Build a 20x4x4 bar straddling the X=15|16 chunk boundary between chunks (0,0,0) and (1,0,0)
        for x in 0..20 {
            for y in 0..4 {
                for z in 0..4 {
                    vol.set(VoxelCoord::new(x, y, z), Some(c1));
                }
            }
        }
        assert_eq!(vol.chunks().len(), 2);
        let c0 = ChunkCoord::new(0, 0, 0);
        let c1_coord = ChunkCoord::new(1, 0, 0);
        let m0 = greedy_mesh_chunk_split(&vol, c0, &palette, 0.1);
        let m1 = greedy_mesh_chunk_split(&vol, c1_coord, &palette, 0.1);
        // Chunk (0,0,0) has 16x4x4 with +X face culled by chunk (1,0,0) -> 5 faces = 30 indices!
        assert_eq!(m0.opaque.indices.len(), 30);
        // Chunk (1,0,0) has 4x4x4 with -X face culled by chunk (0,0,0) -> 5 faces = 30 indices!
        assert_eq!(m1.opaque.indices.len(), 30);

        // Editing deep inside chunk (0,0,0) at (2,1,1) bumps ONLY chunk (0,0,0), NOT chunk (1,0,0)
        let v0_before = vol.chunk_version(c0);
        let v1_before = vol.chunk_version(c1_coord);
        vol.set(VoxelCoord::new(2, 1, 1), None);
        assert_ne!(vol.chunk_version(c0), v0_before);
        assert_eq!(vol.chunk_version(c1_coord), v1_before);

        // Editing on the chunk boundary at (15,0,0) bumps BOTH chunk (0,0,0) AND neighbor chunk (1,0,0)
        let v1_pre_boundary = vol.chunk_version(c1_coord);
        vol.set(VoxelCoord::new(15, 0, 0), None);
        assert_ne!(vol.chunk_version(c1_coord), v1_pre_boundary);
    }

    #[test]
    fn mf1b_binary_chunk_mesher_matches_full_volume_across_all_26_neighbors_and_glass() {
        let mut palette = Palette::studio_default();
        let solid_a = PaletteIndex::new(2).unwrap();
        let solid_b = PaletteIndex::new(5).unwrap();
        let glass_a = PaletteIndex::new(20).unwrap();
        let glass_b = PaletteIndex::new(21).unwrap();

        let mut ga =
            crate::palette::PaletteEntry::matte("GlassBlue", crate::Rgba8::rgb(120, 200, 255));
        ga.transmission = 0.85;
        palette.set(glass_a, ga);

        let mut gb =
            crate::palette::PaletteEntry::matte("GlassAmber", crate::Rgba8::rgb(255, 190, 80));
        gb.transmission = 0.75;
        palette.set(glass_b, gb);

        // Build a multi-chunk scene spanning negative and positive chunk boundaries (-3..19)
        // with corner/edge AO occluders, multi-color checkerboard steps, and two glass types.
        let mut vol = VoxelVolume::new();
        for x in -3..19 {
            for z in -3..19 {
                vol.set(
                    VoxelCoord::new(x, 0, z),
                    Some(if (x + z) % 2 == 0 { solid_a } else { solid_b }),
                );
            }
        }
        // Corner/edge AO walls straddling x=-1|0, x=15|16, z=-1|0, z=15|16, and y=15|16
        for y in 1..18 {
            vol.set(VoxelCoord::new(-1, y, -1), Some(solid_a));
            vol.set(VoxelCoord::new(16, y, 16), Some(solid_b));
            vol.set(VoxelCoord::new(0, y, -1), Some(solid_a));
            vol.set(VoxelCoord::new(-1, y, 0), Some(solid_b));
            vol.set(VoxelCoord::new(15, y, 16), Some(solid_a));
            vol.set(VoxelCoord::new(16, y, 15), Some(solid_b));
        }
        // Adjacent glass blocks across chunk boundary x=15|16
        for y in 2..5 {
            for z in 4..7 {
                vol.set(VoxelCoord::new(15, y, z), Some(glass_a));
                vol.set(VoxelCoord::new(16, y, z), Some(glass_b));
            }
        }

        let full = greedy_mesh_volume_split(&vol, &palette, 0.1);
        let mut combined_opaque_tris = 0usize;
        let mut combined_trans_tris = 0usize;
        let mut combined_opaque_verts = Vec::new();
        let mut combined_trans_verts = Vec::new();

        for &cc in vol.chunks().keys() {
            let chunk_out = greedy_mesh_chunk_split(&vol, cc, &palette, 0.1);
            combined_opaque_tris += chunk_out.opaque.indices.len() / 3;
            combined_trans_tris += chunk_out.translucent.indices.len() / 3;
            combined_opaque_verts.extend(chunk_out.opaque.vertices);
            combined_trans_verts.extend(chunk_out.translucent.vertices);
        }

        let mesh_surface_area = |m: &VoxelMeshOutput| -> f64 {
            let mut area = 0.0f64;
            for tri in m.indices.as_chunks::<3>().0 {
                let p0 =
                    glam::DVec3::from_array(m.vertices[tri[0] as usize].position.map(f64::from));
                let p1 =
                    glam::DVec3::from_array(m.vertices[tri[1] as usize].position.map(f64::from));
                let p2 =
                    glam::DVec3::from_array(m.vertices[tri[2] as usize].position.map(f64::from));
                area += 0.5 * (p1 - p0).cross(p2 - p0).length();
            }
            area
        };

        // Per-chunk mesher splits quads at chunk boundaries (0 / 16) so chunks stay independent,
        // while total exposed surface area and translucent face count match full-volume meshing 1:1.
        assert!(combined_opaque_tris >= full.opaque.indices.len() / 3);
        let mut chunk_opaque_area = 0.0f64;
        let mut chunk_trans_area = 0.0f64;
        for &cc in vol.chunks().keys() {
            let chunk_out = greedy_mesh_chunk_split(&vol, cc, &palette, 0.1);
            chunk_opaque_area += mesh_surface_area(&chunk_out.opaque);
            chunk_trans_area += mesh_surface_area(&chunk_out.translucent);
        }
        assert!(
            (chunk_opaque_area - mesh_surface_area(&full.opaque)).abs() < 1e-6,
            "opaque surface area mismatch: chunk={chunk_opaque_area} vs full={}",
            mesh_surface_area(&full.opaque)
        );
        assert!(
            (chunk_trans_area - mesh_surface_area(&full.translucent)).abs() < 1e-6,
            "translucent surface area mismatch: chunk={chunk_trans_area} vs full={}",
            mesh_surface_area(&full.translucent)
        );
        assert_eq!(combined_trans_tris, full.translucent.indices.len() / 3);
        assert_eq!(combined_trans_verts.len(), full.translucent.vertices.len());
        assert!(!combined_opaque_verts.is_empty());

        // Verify corner/edge neighbor AO across chunk boundary (-1, 1, -1) -> (0, 1, 0):
        // Solid voxel at (0, 1, 0) surrounded on -X and -Z by walls at (-1, 1, 0) & (0, 1, -1)
        // must receive occluded corner AO (< 1.0) on its +Y top face from adjacent chunks.
        let c000 = greedy_mesh_chunk_split(&vol, ChunkCoord::new(0, 0, 0), &palette, 0.1);
        assert!(
            c000.opaque.vertices.iter().any(|v| v.ao < 0.99),
            "expected cross-chunk corner/edge AO occlusion in chunk (0,0,0)"
        );
    }

    #[test]
    fn vx08_try_greedy_mesh_volume_enforces_span_limit_and_matches_wrapper() {
        let color = PaletteIndex::new(3).unwrap();

        // Empty volume succeeds with an empty mesh.
        let empty = VoxelVolume::new();
        assert_eq!(
            try_greedy_mesh_volume(&empty, 0.1),
            Ok(VoxelMeshOutput::default())
        );

        // Non-finite or non-positive unit_scale is rejected explicitly (`DP-18`).
        assert_eq!(
            try_greedy_mesh_volume(&empty, f32::NAN),
            Err(CoreError::OutOfBounds)
        );
        assert_eq!(
            try_greedy_mesh_volume(&empty, f32::INFINITY),
            Err(CoreError::OutOfBounds)
        );
        assert_eq!(
            try_greedy_mesh_volume(&empty, 0.0),
            Err(CoreError::OutOfBounds)
        );
        assert_eq!(
            try_greedy_mesh_volume(&empty, -0.5),
            Err(CoreError::OutOfBounds)
        );
        let mut pal = Palette::default();
        if let Some(mut entry) = pal.get(color).cloned() {
            entry.transmission = 0.5;
            pal.set(color, entry);
        }
        let mut glass_vol = VoxelVolume::new();
        glass_vol.set(VoxelCoord::new(0, 0, 0), Some(color));
        assert_eq!(
            greedy_mesh_volume_split(&glass_vol, &pal, 0.0),
            SplitVoxelMeshOutput::default()
        );
        assert_eq!(
            greedy_mesh_volume_split(&glass_vol, &pal, -1.0),
            SplitVoxelMeshOutput::default()
        );
        assert_eq!(
            greedy_mesh_volume_split(&glass_vol, &pal, f32::NAN),
            SplitVoxelMeshOutput::default()
        );

        // Valid volume matches greedy_mesh_volume 1:1.
        let mut valid = VoxelVolume::new();
        for x in 0..4 {
            for y in 0..3 {
                valid.set(VoxelCoord::new(x, y, 0), Some(color));
            }
        }
        let fallible = try_greedy_mesh_volume(&valid, 0.1).unwrap();
        let wrapper = greedy_mesh_volume(&valid, 0.1);
        assert_eq!(fallible, wrapper);
        assert_eq!(fallible.indices.len(), 36);

        // Exact max span (513: -256..=256) succeeds.
        let mut max_ok = VoxelVolume::new();
        max_ok.set(VoxelCoord::new(-256, 0, 0), Some(color));
        max_ok.set(VoxelCoord::new(256, 0, 0), Some(color));
        let ok_mesh = try_greedy_mesh_volume(&max_ok, 0.1).unwrap();
        assert_eq!(ok_mesh.indices.len(), 72);

        // Span 514 (-257..=256) exceeds GREEDY_MESH_MAX_SPAN and returns Err(CoreError::OutOfBounds).
        let mut too_wide = VoxelVolume::new();
        too_wide.set(VoxelCoord::new(-257, 0, 0), Some(color));
        too_wide.set(VoxelCoord::new(256, 0, 0), Some(color));
        assert_eq!(
            try_greedy_mesh_volume(&too_wide, 0.1),
            Err(CoreError::OutOfBounds)
        );
        assert!(greedy_mesh_volume(&too_wide, 0.1).indices.is_empty());
    }
}
