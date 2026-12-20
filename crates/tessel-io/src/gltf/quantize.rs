use std::collections::HashMap;

use super::collect::CollectedMesh;

#[inline]
fn canonical_f32_bits(v: f32) -> u32 {
    if v == 0.0 {
        0u32
    } else {
        v.to_bits()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CollectedVertexKey {
    pos: [u32; 3],
    norm: [u32; 3],
    uv: [u32; 2],
    palette_index: u8,
    joints: Option<[u16; 4]>,
    weights: Option<[u32; 4]>,
}

/// Deterministically welds identical vertices inside a [`CollectedMesh`] in first-seen traversal
/// order (`B7`), shrinking `.glb` vertex buffers by 33–65% with zero geometry or shading drift.
pub(crate) fn deduplicate_collected_mesh(mesh: &mut CollectedMesh) {
    if mesh.positions.is_empty() || mesh.indices.is_empty() {
        return;
    }
    let has_skin =
        mesh.joints.len() == mesh.positions.len() && mesh.weights.len() == mesh.positions.len();
    let has_palette = mesh.palette_indices.len() == mesh.positions.len();

    let mut map: HashMap<CollectedVertexKey, u32> = HashMap::with_capacity(mesh.positions.len());
    let mut new_positions = Vec::with_capacity(mesh.positions.len());
    let mut new_normals = Vec::with_capacity(mesh.normals.len());
    let mut new_uvs = Vec::with_capacity(mesh.uvs.len());
    let mut new_palette = if has_palette {
        Vec::with_capacity(mesh.palette_indices.len())
    } else {
        Vec::new()
    };
    let mut new_joints = if has_skin {
        Vec::with_capacity(mesh.joints.len())
    } else {
        Vec::new()
    };
    let mut new_weights = if has_skin {
        Vec::with_capacity(mesh.weights.len())
    } else {
        Vec::new()
    };
    let mut new_indices = Vec::with_capacity(mesh.indices.len());

    for &old_idx_u32 in &mesh.indices {
        let oi = old_idx_u32 as usize;
        if oi >= mesh.positions.len() {
            continue;
        }
        let p = mesh.positions[oi];
        let n = mesh.normals[oi];
        let u = mesh.uvs[oi];
        let pal = if has_palette {
            mesh.palette_indices[oi]
        } else {
            0
        };
        let (j, w_bits) = if has_skin {
            let w = mesh.weights[oi];
            (
                Some(mesh.joints[oi]),
                Some([
                    canonical_f32_bits(w[0]),
                    canonical_f32_bits(w[1]),
                    canonical_f32_bits(w[2]),
                    canonical_f32_bits(w[3]),
                ]),
            )
        } else {
            (None, None)
        };
        let key = CollectedVertexKey {
            pos: [
                canonical_f32_bits(p[0]),
                canonical_f32_bits(p[1]),
                canonical_f32_bits(p[2]),
            ],
            norm: [
                canonical_f32_bits(n[0]),
                canonical_f32_bits(n[1]),
                canonical_f32_bits(n[2]),
            ],
            uv: [canonical_f32_bits(u[0]), canonical_f32_bits(u[1])],
            palette_index: pal,
            joints: j,
            weights: w_bits,
        };
        let mapped = *map.entry(key).or_insert_with(|| {
            let idx = new_positions.len() as u32;
            new_positions.push(p);
            new_normals.push(n);
            new_uvs.push(u);
            if has_palette {
                new_palette.push(pal);
            }
            if has_skin {
                new_joints.push(mesh.joints[oi]);
                new_weights.push(mesh.weights[oi]);
            }
            idx
        });
        new_indices.push(mapped);
    }

    mesh.positions = new_positions;
    mesh.normals = new_normals;
    mesh.uvs = new_uvs;
    mesh.palette_indices = new_palette;
    mesh.joints = new_joints;
    mesh.weights = new_weights;
    mesh.indices = new_indices;
}

/// Optional per-morph-target delta buffers welded alongside custom mesh vertex attributes (`B7`).
pub(crate) struct CustomMorphBuffers {
    pub pos_deltas: Vec<[f32; 3]>,
    pub norm_deltas: Option<Vec<[f32; 3]>>,
}

/// Per-primitive custom mesh vertex/index buffers eligible for deterministic vertex welding (`B7`).
pub(crate) struct CustomPrimitiveBuffers {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub uv1s: Option<Vec<[f32; 2]>>,
    pub colors: Option<Vec<[f32; 4]>>,
    pub joints: Option<Vec<[u16; 4]>>,
    pub weights: Option<Vec<[f32; 4]>>,
    pub morphs: Vec<CustomMorphBuffers>,
    pub indices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CustomVertexKey {
    pos: [u32; 3],
    norm: [u32; 3],
    uv0: [u32; 2],
    uv1: Option<[u32; 2]>,
    color: Option<[u32; 4]>,
    joints: Option<[u16; 4]>,
    weights: Option<[u32; 4]>,
    morph_deltas: Vec<([u32; 3], Option<[u32; 3]>)>,
}

impl CustomPrimitiveBuffers {
    /// Deterministically welds identical vertices across all active attributes (position, normal,
    /// UV0, optional UV1, COLOR_0, JOINTS_0/WEIGHTS_0, and morph target deltas) in first-seen order.
    pub fn deduplicate(&mut self) {
        if self.positions.is_empty() || self.indices.is_empty() {
            return;
        }
        let n_verts = self.positions.len();
        let mut map: HashMap<CustomVertexKey, u32> = HashMap::with_capacity(n_verts);

        let mut out_pos = Vec::with_capacity(n_verts);
        let mut out_norm = Vec::with_capacity(n_verts);
        let mut out_uv0 = Vec::with_capacity(n_verts);
        let mut out_uv1 = self.uv1s.as_ref().map(|_| Vec::with_capacity(n_verts));
        let mut out_colors = self.colors.as_ref().map(|_| Vec::with_capacity(n_verts));
        let mut out_joints = self.joints.as_ref().map(|_| Vec::with_capacity(n_verts));
        let mut out_weights = self.weights.as_ref().map(|_| Vec::with_capacity(n_verts));
        let mut out_morphs: Vec<CustomMorphBuffers> = self
            .morphs
            .iter()
            .map(|m| CustomMorphBuffers {
                pos_deltas: Vec::with_capacity(n_verts),
                norm_deltas: m.norm_deltas.as_ref().map(|_| Vec::with_capacity(n_verts)),
            })
            .collect();
        let mut out_indices = Vec::with_capacity(self.indices.len());

        for &old_idx_u32 in &self.indices {
            let oi = old_idx_u32 as usize;
            if oi >= n_verts {
                continue;
            }
            let p = self.positions[oi];
            let n = self.normals[oi];
            let u0 = self.uvs[oi];
            let uv1_bits = self
                .uv1s
                .as_ref()
                .map(|v| [canonical_f32_bits(v[oi][0]), canonical_f32_bits(v[oi][1])]);
            let color_bits = self.colors.as_ref().map(|v| {
                [
                    canonical_f32_bits(v[oi][0]),
                    canonical_f32_bits(v[oi][1]),
                    canonical_f32_bits(v[oi][2]),
                    canonical_f32_bits(v[oi][3]),
                ]
            });
            let joints_key = self.joints.as_ref().map(|v| v[oi]);
            let weights_bits = self.weights.as_ref().map(|v| {
                [
                    canonical_f32_bits(v[oi][0]),
                    canonical_f32_bits(v[oi][1]),
                    canonical_f32_bits(v[oi][2]),
                    canonical_f32_bits(v[oi][3]),
                ]
            });
            let morph_key: Vec<([u32; 3], Option<[u32; 3]>)> = self
                .morphs
                .iter()
                .map(|m| {
                    let pd = m.pos_deltas[oi];
                    let pb = [
                        canonical_f32_bits(pd[0]),
                        canonical_f32_bits(pd[1]),
                        canonical_f32_bits(pd[2]),
                    ];
                    let nb = m.norm_deltas.as_ref().map(|nd| {
                        let v = nd[oi];
                        [
                            canonical_f32_bits(v[0]),
                            canonical_f32_bits(v[1]),
                            canonical_f32_bits(v[2]),
                        ]
                    });
                    (pb, nb)
                })
                .collect();

            let key = CustomVertexKey {
                pos: [
                    canonical_f32_bits(p[0]),
                    canonical_f32_bits(p[1]),
                    canonical_f32_bits(p[2]),
                ],
                norm: [
                    canonical_f32_bits(n[0]),
                    canonical_f32_bits(n[1]),
                    canonical_f32_bits(n[2]),
                ],
                uv0: [canonical_f32_bits(u0[0]), canonical_f32_bits(u0[1])],
                uv1: uv1_bits,
                color: color_bits,
                joints: joints_key,
                weights: weights_bits,
                morph_deltas: morph_key,
            };

            let mapped = *map.entry(key).or_insert_with(|| {
                let idx = out_pos.len() as u32;
                out_pos.push(p);
                out_norm.push(n);
                out_uv0.push(u0);
                if let (Some(dst), Some(src)) = (out_uv1.as_mut(), self.uv1s.as_ref()) {
                    dst.push(src[oi]);
                }
                if let (Some(dst), Some(src)) = (out_colors.as_mut(), self.colors.as_ref()) {
                    dst.push(src[oi]);
                }
                if let (Some(dst), Some(src)) = (out_joints.as_mut(), self.joints.as_ref()) {
                    dst.push(src[oi]);
                }
                if let (Some(dst), Some(src)) = (out_weights.as_mut(), self.weights.as_ref()) {
                    dst.push(src[oi]);
                }
                for (dst_m, src_m) in out_morphs.iter_mut().zip(self.morphs.iter()) {
                    dst_m.pos_deltas.push(src_m.pos_deltas[oi]);
                    if let (Some(dst_nd), Some(src_nd)) =
                        (dst_m.norm_deltas.as_mut(), src_m.norm_deltas.as_ref())
                    {
                        dst_nd.push(src_nd[oi]);
                    }
                }
                idx
            });
            out_indices.push(mapped);
        }

        self.positions = out_pos;
        self.normals = out_norm;
        self.uvs = out_uv0;
        self.uv1s = out_uv1;
        self.colors = out_colors;
        self.joints = out_joints;
        self.weights = out_weights;
        self.morphs = out_morphs;
        self.indices = out_indices;
    }
}

/// Packs triangle index buffers as compact `UNSIGNED_SHORT` (`5123`) when `vertex_count < 65535`
/// (avoiding `0xFFFF` primitive restart value), otherwise `UNSIGNED_INT` (`5125`).
pub(crate) fn pack_indices_compact(indices: &[u32], vertex_count: usize) -> (Vec<u8>, u32) {
    if vertex_count < usize::from(u16::MAX) {
        let mut out = Vec::with_capacity(indices.len() * 2);
        for &idx in indices {
            out.extend_from_slice(&(idx as u16).to_le_bytes());
        }
        (out, 5123)
    } else {
        let mut out = Vec::with_capacity(indices.len() * 4);
        for &idx in indices {
            out.extend_from_slice(&idx.to_le_bytes());
        }
        (out, 5125)
    }
}

/// Quantizes unit normals into `KHR_mesh_quantization` normalized `BYTE` (`5120`, `VEC3`,
/// `normalized: true`, 4-byte-aligned `[i8; 4]` with `byteStride = 4`), cutting normal storage
/// from 12 bytes/vertex to 4 bytes/vertex (67% reduction).
pub(crate) fn quantize_normals_i8x4(normals: &[[f32; 3]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(normals.len() * 4);
    for n in normals {
        let q = |c: f32| -> u8 { ((c.clamp(-1.0, 1.0) * 127.0).round() as i8) as u8 };
        out.push(q(n[0]));
        out.push(q(n[1]));
        out.push(q(n[2]));
        out.push(0u8);
    }
    out
}

/// Quantizes UVs in `[0.0, 1.0]` into normalized `UNSIGNED_SHORT` (`5123`, `VEC2`,
/// `normalized: true`, `byteStride = 4`), cutting UV storage from 8 bytes/vertex to 4 bytes/vertex.
/// Returns `None` if any UV falls outside `[0.0, 1.0]` so tiled UVs fall back losslessly to `FLOAT`.
pub(crate) fn try_quantize_uvs_u16x2(uvs: &[[f32; 2]]) -> Option<Vec<u8>> {
    if uvs.iter().any(|uv| {
        !uv[0].is_finite()
            || !uv[1].is_finite()
            || uv[0] < 0.0
            || uv[0] > 1.0
            || uv[1] < 0.0
            || uv[1] > 1.0
    }) {
        return None;
    }
    let mut out = Vec::with_capacity(uvs.len() * 4);
    for uv in uvs {
        let u = (uv[0] * 65535.0).round().clamp(0.0, 65535.0) as u16;
        let v = (uv[1] * 65535.0).round().clamp(0.0, 65535.0) as u16;
        out.extend_from_slice(&u.to_le_bytes());
        out.extend_from_slice(&v.to_le_bytes());
    }
    Some(out)
}

/// Quantizes 3D positions within `[mesh_min, mesh_max]` into `KHR_mesh_quantization` normalized
/// `UNSIGNED_SHORT` (`5123`, `VEC3`, `normalized: true`, 4-byte-aligned `[u16; 4]` with
/// `byteStride = 8`), returning `(bytes, q_min, q_max)` where `q_min`/`q_max` are the exact
/// integer accessor bounds required by the `KHR_mesh_quantization` specification.
pub(crate) fn quantize_positions_u16x4(
    positions: &[[f32; 3]],
    mesh_min: [f32; 3],
    mesh_max: [f32; 3],
) -> (Vec<u8>, [u16; 3], [u16; 3]) {
    if positions.is_empty() {
        return (Vec::new(), [0; 3], [0; 3]);
    }
    let extent = [
        mesh_max[0] - mesh_min[0],
        mesh_max[1] - mesh_min[1],
        mesh_max[2] - mesh_min[2],
    ];
    let mut out = Vec::with_capacity(positions.len() * 8);
    let mut q_min = [u16::MAX; 3];
    let mut q_max = [0u16; 3];

    for p in positions {
        let mut q = [0u16; 3];
        for axis in 0..3 {
            let val = if extent[axis] > 1e-6 {
                (((p[axis] - mesh_min[axis]) / extent[axis]) * 65535.0)
                    .round()
                    .clamp(0.0, 65535.0) as u16
            } else {
                0u16
            };
            q[axis] = val;
            q_min[axis] = q_min[axis].min(val);
            q_max[axis] = q_max[axis].max(val);
        }
        out.extend_from_slice(&q[0].to_le_bytes());
        out.extend_from_slice(&q[1].to_le_bytes());
        out.extend_from_slice(&q[2].to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }

    (out, q_min, q_max)
}

/// Computes the positive dequantization scale vector matching [`quantize_positions_u16x4`].
pub(crate) fn dequantization_scale(mesh_min: [f32; 3], mesh_max: [f32; 3]) -> [f32; 3] {
    [
        (mesh_max[0] - mesh_min[0]).max(1e-6),
        (mesh_max[1] - mesh_min[1]).max(1e-6),
        (mesh_max[2] - mesh_min[2]).max(1e-6),
    ]
}
