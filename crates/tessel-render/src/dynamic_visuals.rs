//! Phase M6 (`§2.10`) — GPU-ready dynamic geometry adapters in `tessel-render`:
//! - Realtime 6–8 sided Dynamic Swept Tube vertex/index builder for `VerletRopeState`
//! - Multi-harmonic `FoliageWindParams` vertex sway evaluator on `StudioVertex3D` buffers
//! - Analytic `GerstnerWaveComponent` dynamic water surface patch builder

use glam::{Vec2, Vec3};
use tessel_core::math::{
    build_rope_swept_tube_mesh, eval_foliage_sway_offset, sample_gerstner_wave, FoliageWindParams,
    GerstnerWaveComponent, VerletRopeState,
};
use tessel_core::PaletteIndex;

use crate::vertex::{pack_vec3_scalar_snorm8, StudioVertex3D};

/// GPU-ready indexed dynamic mesh buffer (`StudioVertex3D` + `u32` indices).
#[derive(Debug, Clone, Default)]
pub struct DynamicGpuMeshBuffer {
    pub vertices: Vec<StudioVertex3D>,
    pub indices: Vec<u32>,
}

fn palette_uv_for_index(idx: PaletteIndex) -> [f32; 2] {
    [(f32::from(idx.get()) + 0.5) / 256.0, 0.5]
}

/// Builds a realtime 6–8 sided Dynamic Swept Tube `StudioVertex3D` buffer from a live
/// [`VerletRopeState`] for zero-allocation-free-path viewport rendering (`§2.10`).
pub fn build_dynamic_rope_gpu_vertices(
    rope: &VerletRopeState,
    radius: f32,
    radial_sides: usize,
    material: PaletteIndex,
) -> DynamicGpuMeshBuffer {
    let Ok(mesh) = build_rope_swept_tube_mesh(&rope.positions, radius, radial_sides, material)
    else {
        return DynamicGpuMeshBuffer::default();
    };
    let tri = mesh.to_triangulated_flat();
    let pal_uv = palette_uv_for_index(material);
    let mut vertices = Vec::with_capacity(tri.vertices.len());
    for tv in &tri.vertices {
        let n = Vec3::from_array(tv.normal).normalize_or_zero();
        let n = if n.length_squared() < 1e-6 {
            Vec3::Y
        } else {
            n
        };
        let seed = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let t = (seed - n * seed.dot(n)).normalize();
        vertices.push(StudioVertex3D {
            position: tv.position,
            normal_ao: pack_vec3_scalar_snorm8(n.to_array(), 1.0),
            tangent: pack_vec3_scalar_snorm8(t.to_array(), 1.0),
            outline_normal: pack_vec3_scalar_snorm8(n.to_array(), 0.0),
            palette_uv: pal_uv,
            surface_uv: tv.uv,
            vertex_color: [255, 255, 255, 255],
        });
    }
    DynamicGpuMeshBuffer {
        vertices,
        indices: tri.indices,
    }
}

/// Recomputes smooth area-weighted vertex normals and tangents in-place on a
/// [`DynamicGpuMeshBuffer`] after dynamic vertex displacement (`IM-21`).
pub fn recompute_dynamic_gpu_normals(buffer: &mut DynamicGpuMeshBuffer) {
    if buffer.vertices.is_empty() || buffer.indices.len() < 3 {
        return;
    }
    let mut accum = vec![Vec3::ZERO; buffer.vertices.len()];
    for tri in buffer.indices.as_chunks::<3>().0 {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if i0 >= buffer.vertices.len() || i1 >= buffer.vertices.len() || i2 >= buffer.vertices.len()
        {
            continue;
        }
        let p0 = Vec3::from_array(buffer.vertices[i0].position);
        let p1 = Vec3::from_array(buffer.vertices[i1].position);
        let p2 = Vec3::from_array(buffer.vertices[i2].position);
        let fn_vec = (p1 - p0).cross(p2 - p0);
        if fn_vec.is_finite() && fn_vec.length_squared() > 1e-12 {
            accum[i0] += fn_vec;
            accum[i1] += fn_vec;
            accum[i2] += fn_vec;
        }
    }
    for (v, n_sum) in buffer.vertices.iter_mut().zip(accum) {
        let n = n_sum.normalize_or_zero();
        if n.length_squared() > 1e-6 {
            let seed = if n.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
            let t = (seed - n * seed.dot(n)).normalize_or_zero();
            let t = if t.length_squared() > 1e-6 {
                t
            } else {
                Vec3::X
            };
            v.normal_ao = pack_vec3_scalar_snorm8(n.to_array(), 1.0);
            v.tangent = pack_vec3_scalar_snorm8(t.to_array(), 1.0);
            v.outline_normal = pack_vec3_scalar_snorm8(n.to_array(), 0.0);
        }
    }
}

/// Applies multi-harmonic `FoliageWindParams` sway in-place to a `StudioVertex3D` buffer
/// using normalized local height `(y - y_min) / height` as the quadratic pin weight (`§2.10`).
pub fn apply_foliage_wind_to_gpu_vertices(
    vertices: &mut [StudioVertex3D],
    time_s: f32,
    params: &FoliageWindParams,
) {
    if vertices.is_empty() || !time_s.is_finite() {
        return;
    }
    let mut y_min = f32::INFINITY;
    let mut y_max = f32::NEG_INFINITY;
    for v in vertices.iter() {
        if v.position[1].is_finite() {
            y_min = y_min.min(v.position[1]);
            y_max = y_max.max(v.position[1]);
        }
    }
    let height = (y_max - y_min).max(1e-4);
    for v in vertices.iter_mut() {
        let pos = Vec3::from_array(v.position);
        let w_pin = ((pos.y - y_min) / height).clamp(0.0, 1.0).powi(2);
        let disp = eval_foliage_sway_offset(pos, w_pin, time_s, params);
        v.position = (pos + disp).to_array();
    }
}

/// Generates a realtime Gerstner wave water patch (`grid_x x grid_z`) with analytic normals
/// packed into [`StudioVertex3D`] for viewport water & buoyancy previews (`§2.10`).
pub fn build_gerstner_water_patch_gpu_vertices(
    center_xz: Vec2,
    size_xz: Vec2,
    grid_x: usize,
    grid_z: usize,
    time_s: f32,
    waves: &[GerstnerWaveComponent],
    material: PaletteIndex,
) -> DynamicGpuMeshBuffer {
    let gx = grid_x.clamp(2, 128);
    let gz = grid_z.clamp(2, 128);
    let sx = size_xz.x.clamp(0.1, 500.0);
    let sz = size_xz.y.clamp(0.1, 500.0);
    let pal_uv = palette_uv_for_index(material);

    let mut vertices = Vec::with_capacity((gx + 1) * (gz + 1));
    for iz in 0..=gz {
        let vz = iz as f32 / gz as f32;
        let z = center_xz.y + (vz - 0.5) * sz;
        for ix in 0..=gx {
            let ux = ix as f32 / gx as f32;
            let x = center_xz.x + (ux - 0.5) * sx;
            let sample = sample_gerstner_wave(Vec2::new(x, z), time_s, waves);
            let n = sample.normal.normalize_or_zero();
            let n = if n.length_squared() < 1e-6 {
                Vec3::Y
            } else {
                n
            };
            let t = (Vec3::X - n * n.x).normalize_or_zero();
            let t = if t.length_squared() < 1e-6 {
                Vec3::Z
            } else {
                t
            };
            vertices.push(StudioVertex3D {
                position: sample.position.to_array(),
                normal_ao: pack_vec3_scalar_snorm8(n.to_array(), 1.0),
                tangent: pack_vec3_scalar_snorm8(t.to_array(), 1.0),
                outline_normal: pack_vec3_scalar_snorm8(n.to_array(), 0.0),
                palette_uv: pal_uv,
                surface_uv: [ux, vz],
                vertex_color: [220, 240, 255, 255],
            });
        }
    }

    let stride = (gx + 1) as u32;
    let mut indices = Vec::with_capacity(gx * gz * 6);
    for iz in 0..gz as u32 {
        for ix in 0..gx as u32 {
            let i00 = iz * stride + ix;
            let i10 = i00 + 1;
            let i01 = i00 + stride;
            let i11 = i01 + 1;
            indices.extend_from_slice(&[i00, i01, i10, i10, i01, i11]);
        }
    }

    DynamicGpuMeshBuffer { vertices, indices }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::math::{step_verlet_rope, VerletRopeParams};

    #[test]
    fn m6_render_dynamic_rope_foliage_and_gerstner_gpu_buffers() {
        let params = VerletRopeParams::default();
        let mut rope =
            VerletRopeState::new_chain(Vec3::new(0.0, 2.5, 0.0), Vec3::X, &params).unwrap();
        step_verlet_rope(
            &mut rope,
            0.032,
            Vec3::new(0.0, 2.5, 0.0),
            Vec3::ZERO,
            &[],
            &[],
            &params,
        )
        .unwrap();

        let rope_gpu =
            build_dynamic_rope_gpu_vertices(&rope, 0.02, 6, PaletteIndex::DEFAULT_ACTIVE);
        assert!(!rope_gpu.vertices.is_empty());
        assert!(!rope_gpu.indices.is_empty());
        assert_eq!(rope_gpu.indices.len() % 3, 0);

        let mut foliage_gpu = rope_gpu.clone();
        let y_min = foliage_gpu
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        let y_max = foliage_gpu
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        let wind = FoliageWindParams::default();
        apply_foliage_wind_to_gpu_vertices(&mut foliage_gpu.vertices, 1.35, &wind);
        recompute_dynamic_gpu_normals(&mut foliage_gpu);
        // Non-tautological check (`IM-21`): elevated vertices MUST displace under wind,
        // while base vertices at y_min stay strictly pinned.
        let max_disp = foliage_gpu
            .vertices
            .iter()
            .zip(rope_gpu.vertices.iter())
            .map(|(a, b)| Vec3::from_array(a.position).distance(Vec3::from_array(b.position)))
            .fold(0.0f32, f32::max);
        assert!(
            max_disp > 1e-3,
            "foliage wind must strictly displace elevated vertices, got max_disp={max_disp}"
        );
        for (after, before) in foliage_gpu.vertices.iter().zip(rope_gpu.vertices.iter()) {
            let h_frac = (before.position[1] - y_min) / (y_max - y_min).max(1e-4);
            if h_frac < 1e-4 {
                assert!(
                    Vec3::from_array(after.position).distance(Vec3::from_array(before.position))
                        < 1e-6,
                    "base foliage vertex at y_min must stay pinned"
                );
            }
        }

        let waves = [GerstnerWaveComponent::default()];
        let water_gpu = build_gerstner_water_patch_gpu_vertices(
            Vec2::ZERO,
            Vec2::splat(8.0),
            8,
            8,
            0.75,
            &waves,
            PaletteIndex::DEFAULT_ACTIVE,
        );
        assert_eq!(water_gpu.vertices.len(), 81);
        assert_eq!(water_gpu.indices.len(), 8 * 8 * 6);
        assert!(water_gpu
            .vertices
            .iter()
            .any(|v| v.position[1].abs() > 1e-3));
    }
}
