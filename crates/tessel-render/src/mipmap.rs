//! CPU mipmap chain generation for 3D mesh textures (`C2d`).
//!
//! Supports sRGB-correct color downsampling, linear data downsampling (AO, masks, hatching),
//! and unit-length-preserving tangent-space normal map downsampling, including non-power-of-two
//! texture dimensions.

use std::sync::OnceLock;

/// Filtering mode used when generating mip levels for an RGBA8 mesh texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MipmapFilter {
    /// Converts RGB sRGB -> linear before 2×2 box filtering and encodes back to sRGB; alpha is linear.
    SrgbColor,
    /// Linear 2×2 box filter across all four RGBA channels (AO, Face SDF, hatching masks).
    LinearData,
    /// Decodes tangent-space normals from `[0..255]` to `[-1..1]`, averages 2×2 vectors, and re-normalizes.
    NormalMap,
}

fn srgb_u8_to_linear_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0.0f32; 256];
        for (i, slot) in table.iter_mut().enumerate() {
            let s = i as f32 / 255.0;
            *slot = if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            };
        }
        table
    })
}

#[inline]
fn linear_to_srgb_u8(linear: f32) -> u8 {
    let l = linear.clamp(0.0, 1.0);
    let s = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Computes the full mipmap chain level count for a 2D texture of dimensions `(width, height)`.
#[inline]
pub(crate) fn compute_mip_level_count(width: u32, height: u32) -> u32 {
    let max_dim = width.max(height);
    if max_dim <= 1 {
        1
    } else {
        u32::BITS - max_dim.leading_zeros()
    }
}

/// Generates mip levels `1..mip_count` from a validated level-0 `Rgba8` buffer.
///
/// Returns `(mip_width, mip_height, rgba_bytes)` for each generated level starting at mip 1.
pub(crate) fn generate_rgba_mip_chain(
    width: u32,
    height: u32,
    base_rgba: &[u8],
    filter: MipmapFilter,
) -> Vec<(u32, u32, Vec<u8>)> {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let mip_count = compute_mip_level_count(width, height);
    if width == 0 || height == 0 || mip_count <= 1 || base_rgba.len() < expected {
        return Vec::new();
    }

    let srgb_lut = srgb_u8_to_linear_lut();
    let mut levels: Vec<(u32, u32, Vec<u8>)> = Vec::with_capacity((mip_count - 1) as usize);
    let mut src_w = width;
    let mut src_h = height;

    for _level in 1..mip_count {
        let dst_w = (src_w / 2).max(1);
        let dst_h = (src_h / 2).max(1);
        let src_slice: &[u8] = if let Some((_, _, prev)) = levels.last() {
            prev.as_slice()
        } else {
            &base_rgba[..expected]
        };

        let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
        let src_w_usize = src_w as usize;
        let src_h_usize = src_h as usize;

        for y in 0..(dst_h as usize) {
            let sy0 = (y * 2).min(src_h_usize - 1);
            let sy1 = (y * 2 + 1).min(src_h_usize - 1);
            for x in 0..(dst_w as usize) {
                let sx0 = (x * 2).min(src_w_usize - 1);
                let sx1 = (x * 2 + 1).min(src_w_usize - 1);

                let i00 = (sy0 * src_w_usize + sx0) * 4;
                let i10 = (sy0 * src_w_usize + sx1) * 4;
                let i01 = (sy1 * src_w_usize + sx0) * 4;
                let i11 = (sy1 * src_w_usize + sx1) * 4;
                let out_idx = (y * (dst_w as usize) + x) * 4;

                match filter {
                    MipmapFilter::SrgbColor => {
                        let r = 0.25
                            * (srgb_lut[usize::from(src_slice[i00])]
                                + srgb_lut[usize::from(src_slice[i10])]
                                + srgb_lut[usize::from(src_slice[i01])]
                                + srgb_lut[usize::from(src_slice[i11])]);
                        let g = 0.25
                            * (srgb_lut[usize::from(src_slice[i00 + 1])]
                                + srgb_lut[usize::from(src_slice[i10 + 1])]
                                + srgb_lut[usize::from(src_slice[i01 + 1])]
                                + srgb_lut[usize::from(src_slice[i11 + 1])]);
                        let b = 0.25
                            * (srgb_lut[usize::from(src_slice[i00 + 2])]
                                + srgb_lut[usize::from(src_slice[i10 + 2])]
                                + srgb_lut[usize::from(src_slice[i01 + 2])]
                                + srgb_lut[usize::from(src_slice[i11 + 2])]);
                        let a = (u16::from(src_slice[i00 + 3])
                            + u16::from(src_slice[i10 + 3])
                            + u16::from(src_slice[i01 + 3])
                            + u16::from(src_slice[i11 + 3])
                            + 2)
                            / 4;
                        dst[out_idx] = linear_to_srgb_u8(r);
                        dst[out_idx + 1] = linear_to_srgb_u8(g);
                        dst[out_idx + 2] = linear_to_srgb_u8(b);
                        dst[out_idx + 3] = a as u8;
                    }
                    MipmapFilter::LinearData => {
                        for c in 0..4usize {
                            let sum = u16::from(src_slice[i00 + c])
                                + u16::from(src_slice[i10 + c])
                                + u16::from(src_slice[i01 + c])
                                + u16::from(src_slice[i11 + c]);
                            dst[out_idx + c] = ((sum + 2) / 4) as u8;
                        }
                    }
                    MipmapFilter::NormalMap => {
                        let mut nx = 0.0f32;
                        let mut ny = 0.0f32;
                        let mut nz = 0.0f32;
                        for idx in [i00, i10, i01, i11] {
                            nx += (f32::from(src_slice[idx]) / 255.0) * 2.0 - 1.0;
                            ny += (f32::from(src_slice[idx + 1]) / 255.0) * 2.0 - 1.0;
                            nz += (f32::from(src_slice[idx + 2]) / 255.0) * 2.0 - 1.0;
                        }
                        let len = (nx * nx + ny * ny + nz * nz).sqrt();
                        let (ux, uy, uz) = if len > 1e-5 {
                            (nx / len, ny / len, nz / len)
                        } else {
                            (0.0, 0.0, 1.0)
                        };
                        dst[out_idx] = ((ux * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                        dst[out_idx + 1] = ((uy * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                        dst[out_idx + 2] = ((uz * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                        dst[out_idx + 3] = 255;
                    }
                }
            }
        }

        levels.push((dst_w, dst_h, dst));
        src_w = dst_w;
        src_h = dst_h;
    }

    levels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_mip_level_count_matches_webgpu_dimensions() {
        assert_eq!(compute_mip_level_count(0, 0), 1);
        assert_eq!(compute_mip_level_count(1, 1), 1);
        assert_eq!(compute_mip_level_count(2, 2), 2);
        assert_eq!(compute_mip_level_count(4, 2), 3);
        assert_eq!(compute_mip_level_count(5, 3), 3);
        assert_eq!(compute_mip_level_count(256, 256), 9);
    }

    #[test]
    fn srgb_mipmap_chain_preserves_linear_energy_on_checkerboard() {
        // 4x4 alternating black (0) and white (255) checkerboard.
        // Linear average is 0.5 -> sRGB ~188 (whereas naive sRGB average would erroneously be 128).
        let mut base = vec![0u8; 4 * 4 * 4];
        for y in 0..4usize {
            for x in 0..4usize {
                let v = if (x + y) % 2 == 0 { 255u8 } else { 0u8 };
                let idx = (y * 4 + x) * 4;
                base[idx..idx + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let mips = generate_rgba_mip_chain(4, 4, &base, MipmapFilter::SrgbColor);
        assert_eq!(mips.len(), 2);
        assert_eq!((mips[0].0, mips[0].1), (2, 2));
        assert_eq!((mips[1].0, mips[1].1), (1, 1));
        let top_r = mips[1].2[0];
        assert!(
            (184..=192).contains(&top_r),
            "sRGB linear-energy average of 0/255 checkerboard should be ~188, got {top_r}"
        );
    }

    #[test]
    fn normal_map_mipmap_chain_renormalizes_vectors_and_handles_npot() {
        // 3x3 tilted tangent-space normal map -> 2 mips: (1x1)
        let mut base = Vec::with_capacity(3 * 3 * 4);
        for _ in 0..9 {
            base.extend_from_slice(&[200, 128, 220, 255]);
        }
        let mips = generate_rgba_mip_chain(3, 3, &base, MipmapFilter::NormalMap);
        assert_eq!(mips.len(), 1);
        assert_eq!((mips[0].0, mips[0].1), (1, 1));
        let p = &mips[0].2;
        let nx = (f32::from(p[0]) / 255.0) * 2.0 - 1.0;
        let ny = (f32::from(p[1]) / 255.0) * 2.0 - 1.0;
        let nz = (f32::from(p[2]) / 255.0) * 2.0 - 1.0;
        let len = (nx * nx + ny * ny + nz * nz).sqrt();
        assert!(
            (len - 1.0).abs() < 0.03,
            "normal mip must stay unit length (got {len})"
        );
    }
}
