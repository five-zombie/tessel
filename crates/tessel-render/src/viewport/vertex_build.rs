use std::collections::HashMap;

use tessel_core::NodeId;

use crate::skinning::GpuRestSkinVertex;
use crate::vertex::{srgb_rgb_to_linear, StudioVertex3D};

fn resolve_namespaced_palette_uv_and_color(
    palette_index: tessel_core::PaletteIndex,
    base_vcol: [f32; 4],
    group_palette: Option<&tessel_core::Palette>,
    fallback_palette: Option<&tessel_core::Palette>,
) -> ([f32; 2], [f32; 4]) {
    if let Some(gpal) = group_palette {
        let entry = gpal
            .get(palette_index)
            .or_else(|| fallback_palette.and_then(|fp| fp.get(palette_index)));
        let rgba = entry
            .map(|e| e.color)
            .unwrap_or(tessel_core::Rgba8::rgb(255, 255, 255));
        let lin = srgb_rgb_to_linear(
            [
                f32::from(rgba.r) / 255.0,
                f32::from(rgba.g) / 255.0,
                f32::from(rgba.b) / 255.0,
            ],
            [1.0, 1.0, 1.0],
        );
        let alpha = f32::from(rgba.a) / 255.0;
        (
            [0.5 / 256.0, 0.5],
            [
                base_vcol[0] * lin[0],
                base_vcol[1] * lin[1],
                base_vcol[2] * lin[2],
                base_vcol[3] * alpha,
            ],
        )
    } else {
        (
            [(f32::from(palette_index.get()) + 0.5) / 256.0, 0.5],
            base_vcol,
        )
    }
}

fn quantize_outline_key(pos: [f32; 3]) -> Option<[i64; 3]> {
    if !pos.iter().all(|c| c.is_finite()) {
        return None;
    }
    const MAX_COORD: f32 = 1e10;
    Some([
        (pos[0].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
        (pos[1].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
        (pos[2].clamp(-MAX_COORD, MAX_COORD) * 10_000.0).round() as i64,
    ])
}

pub(super) struct LowPolyVertexBuildParams<'a> {
    pub(super) tri: &'a tessel_core::TriangulatedMesh,
    pub(super) active_mesh: &'a tessel_core::PolyMesh,
    pub(super) base_mesh: &'a tessel_core::PolyMesh,
    pub(super) node_id: NodeId,
    pub(super) node_mat: &'a glam::Mat4,
    pub(super) normal_mat: &'a glam::Mat4,
    pub(super) rest_node_mat: &'a glam::Mat4,
    pub(super) skin: Option<(&'a tessel_core::AutoSkinSolver, &'a [glam::Mat4])>,
    pub(super) has_custom: bool,
    pub(super) need_outline_normals: bool,
    pub(super) group_palette: Option<&'a tessel_core::Palette>,
    pub(super) fallback_palette: Option<&'a tessel_core::Palette>,
}

pub(super) fn build_lowpoly_studio_vertices(
    params: &LowPolyVertexBuildParams<'_>,
) -> Vec<StudioVertex3D> {
    let mut verts = Vec::with_capacity(params.tri.vertices.len());
    for (corner, v) in params.tri.vertices.iter().enumerate() {
        let mut wp = params
            .node_mat
            .transform_point3(glam::Vec3::from_array(v.position));
        let mut wn = params
            .normal_mat
            .transform_vector3(glam::Vec3::from_array(v.normal))
            .normalize_or_zero();
        let mut wt = if params.has_custom {
            params
                .normal_mat
                .transform_vector3(glam::Vec3::new(v.tangent[0], v.tangent[1], v.tangent[2]))
                .normalize_or_zero()
        } else {
            glam::Vec3::X
        };
        if let Some((solver, mats)) = params.skin {
            let w = params
                .tri
                .source_indices
                .get(corner)
                .and_then(|src| params.active_mesh.skin_weights.get(src).copied())
                .unwrap_or_else(|| {
                    let rest_local = params
                        .tri
                        .source_indices
                        .get(corner)
                        .and_then(|src| params.base_mesh.vertices.get(*src).copied())
                        .unwrap_or_else(|| glam::Vec3::from_array(v.position));
                    let rest_wp = params.rest_node_mat.transform_point3(rest_local);
                    solver.weights_for_vertex(Some(params.node_id), rest_wp)
                });
            let (sp, sn) = solver.deform_point_normal(mats, w, wp, wn);
            if params.has_custom {
                let (_, st) = solver.deform_point_normal(mats, w, wp, wt);
                wt = st;
            }
            wp = sp;
            wn = sn;
        }
        let raw_vcol = params
            .tri
            .source_indices
            .get(corner)
            .and_then(|src| params.active_mesh.vertex_colors.get(src).copied())
            .unwrap_or([1.0, 1.0, 1.0, 1.0]);
        let (palette_uv, vcol) = if params.has_custom && params.active_mesh.texture.is_some() {
            (v.uv, raw_vcol)
        } else {
            resolve_namespaced_palette_uv_and_color(
                v.palette_index,
                raw_vcol,
                params.group_palette,
                params.fallback_palette,
            )
        };
        let tangent = if params.has_custom {
            [wt.x, wt.y, wt.z, v.tangent[3]]
        } else {
            [1.0, 0.0, 0.0, 1.0]
        };
        verts.push(StudioVertex3D::new(
            wp.to_array(),
            wn.to_array(),
            palette_uv,
            1.0,
            tangent,
            wn.to_array(),
            v.uv,
            vcol,
        ));
    }
    if params.need_outline_normals {
        fill_smooth_outline_normals(&mut verts);
    }
    verts
}

pub(super) struct RestSkinBuildParams<'a> {
    pub(super) tri: &'a tessel_core::TriangulatedMesh,
    pub(super) active_mesh: &'a tessel_core::PolyMesh,
    pub(super) base_mesh: &'a tessel_core::PolyMesh,
    pub(super) node_id: NodeId,
    pub(super) rest_node_mat: &'a glam::Mat4,
    pub(super) skin_solver: Option<&'a tessel_core::AutoSkinSolver>,
    pub(super) bone_offset: u16,
    pub(super) has_custom: bool,
    pub(super) need_outline_normals: bool,
    pub(super) group_palette: Option<&'a tessel_core::Palette>,
    pub(super) fallback_palette: Option<&'a tessel_core::Palette>,
}

pub(super) struct RestSkinBuildOutput {
    pub(super) verts: Vec<GpuRestSkinVertex>,
    pub(super) used_bones: Vec<u16>,
    pub(super) local_bounds: ([f32; 3], [f32; 3]),
    pub(super) local_centroid: [f32; 3],
}

/// Builds immutable rest-pose `GpuRestSkinVertex` buffers and the sorted set of influencing bone
/// indices for a rigged poly mesh so `gpu_skinning.wgsl` deforms it on the GPU (`AR3.1`).
pub(super) fn build_lowpoly_rest_skin_vertices(
    params: &RestSkinBuildParams<'_>,
) -> RestSkinBuildOutput {
    let mut verts = Vec::with_capacity(params.tri.vertices.len());
    let mut used_bones: Vec<u16> = Vec::new();
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    let mut sum = glam::Vec3::ZERO;

    for (corner, v) in params.tri.vertices.iter().enumerate() {
        for axis in 0..3 {
            bmin[axis] = bmin[axis].min(v.position[axis]);
            bmax[axis] = bmax[axis].max(v.position[axis]);
        }
        sum += glam::Vec3::from_array(v.position);
        let mut skin_w = params
            .tri
            .source_indices
            .get(corner)
            .and_then(|src| params.active_mesh.skin_weights.get(src).copied())
            .unwrap_or_else(|| {
                if let Some(solver) = params.skin_solver {
                    let rest_local = params
                        .tri
                        .source_indices
                        .get(corner)
                        .and_then(|src| params.base_mesh.vertices.get(*src).copied())
                        .unwrap_or_else(|| glam::Vec3::from_array(v.position));
                    let rest_wp = params.rest_node_mat.transform_point3(rest_local);
                    solver.weights_for_vertex(Some(params.node_id), rest_wp)
                } else {
                    tessel_core::VertexSkinWeights {
                        joints: [0; 4],
                        weights: [0.0; 4],
                    }
                }
            });
        for (j, w) in skin_w.joints.iter_mut().zip(skin_w.weights.iter()) {
            if *w > 1e-6 {
                *j = j.saturating_add(params.bone_offset);
                if !used_bones.contains(j) {
                    used_bones.push(*j);
                }
            }
        }
        let raw_vcol = params
            .tri
            .source_indices
            .get(corner)
            .and_then(|src| params.active_mesh.vertex_colors.get(src).copied())
            .unwrap_or([1.0, 1.0, 1.0, 1.0]);
        let (palette_uv, vcol) = if params.has_custom && params.active_mesh.texture.is_some() {
            (v.uv, raw_vcol)
        } else {
            resolve_namespaced_palette_uv_and_color(
                v.palette_index,
                raw_vcol,
                params.group_palette,
                params.fallback_palette,
            )
        };
        let tangent = if params.has_custom {
            v.tangent
        } else {
            [1.0, 0.0, 0.0, 1.0]
        };
        verts.push(GpuRestSkinVertex::new(
            v.position, v.normal, palette_uv, 1.0, tangent, v.normal, v.uv, vcol, skin_w,
        ));
    }
    if params.need_outline_normals {
        fill_smooth_outline_normals_rest_skin(&mut verts);
    }
    used_bones.sort_unstable();
    let centroid = if verts.is_empty() {
        [0.0, 0.0, 0.0]
    } else {
        (sum / (verts.len() as f32)).to_array()
    };
    RestSkinBuildOutput {
        verts,
        used_bones,
        local_bounds: (bmin, bmax),
        local_centroid: centroid,
    }
}

pub(super) fn fill_smooth_outline_normals_rest_skin(vertices: &mut [GpuRestSkinVertex]) {
    if vertices.is_empty() {
        return;
    }
    let mut accum: HashMap<[i64; 3], glam::Vec3> = HashMap::with_capacity(vertices.len());
    for v in vertices.iter() {
        let pos = [v.pos_ao[0], v.pos_ao[1], v.pos_ao[2]];
        let Some(key) = quantize_outline_key(pos) else {
            continue;
        };
        let n = glam::Vec3::new(v.norm_pad[0], v.norm_pad[1], v.norm_pad[2]);
        if n.is_finite() {
            *accum.entry(key).or_insert(glam::Vec3::ZERO) += n;
        }
    }
    for v in vertices.iter_mut() {
        let pos = [v.pos_ao[0], v.pos_ao[1], v.pos_ao[2]];
        let Some(key) = quantize_outline_key(pos) else {
            continue;
        };
        if let Some(sum) = accum.get(&key) {
            let smooth = sum.normalize_or_zero();
            if smooth.length_squared() > 1e-6 {
                v.outline_pad = [smooth.x, smooth.y, smooth.z, 0.0];
            }
        }
    }
}

pub(super) fn fill_smooth_outline_normals(vertices: &mut [StudioVertex3D]) {
    if vertices.is_empty() {
        return;
    }
    let mut accum: HashMap<[i64; 3], glam::Vec3> = HashMap::with_capacity(vertices.len());
    for v in vertices.iter() {
        let Some(key) = quantize_outline_key(v.position) else {
            continue;
        };
        let n = glam::Vec3::from_array(v.unpack_normal());
        if n.is_finite() {
            *accum.entry(key).or_insert(glam::Vec3::ZERO) += n;
        }
    }
    for v in vertices.iter_mut() {
        let Some(key) = quantize_outline_key(v.position) else {
            continue;
        };
        if let Some(sum) = accum.get(&key) {
            let smooth = sum.normalize_or_zero();
            if smooth.length_squared() > 1e-6 {
                v.set_outline_normal(smooth.to_array());
            }
        }
    }
}
