use bytemuck::{Pod, Zeroable};

/// Returns `val` if finite, otherwise `default`.
pub(crate) fn finite_or(val: f32, default: f32) -> f32 {
    if val.is_finite() {
        val
    } else {
        default
    }
}

/// Converts a finite `f32` into an IEEE-754 half-precision (`f16`) bit pattern for `Rgba16Float` textures.
pub(crate) fn f32_to_f16_bits(val: f32) -> u16 {
    let bits = if val.is_finite() {
        val.to_bits()
    } else {
        0.0f32.to_bits()
    };
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x007f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 0x1f {
        return sign | 0x7bff; // clamp to finite max f16 (~65504)
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let shifted = (mant | 0x0080_0000) >> (14 - half_exp);
        return sign | (shifted as u16);
    }
    sign | ((half_exp as u16) << 10) | ((mant >> 13) as u16)
}

/// Converts a single sRGB channel (`0.0..=1.0`) to linear radiance for HDR `Rgba16Float` passes.
pub(crate) fn srgb_to_linear_f32(c: f32) -> f32 {
    tessel_core::math::srgb_to_linear_channel(c)
}

/// Converts an sRGB `[r, g, b]` color (`0.0..=1.0`) with finite fallback into linear `[r, g, b]`.
pub(crate) fn srgb_rgb_to_linear(rgb: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    [
        srgb_to_linear_f32(finite_or(rgb[0], fallback[0]).clamp(0.0, 1.0)),
        srgb_to_linear_f32(finite_or(rgb[1], fallback[1]).clamp(0.0, 1.0)),
        srgb_to_linear_f32(finite_or(rgb[2], fallback[2]).clamp(0.0, 1.0)),
    ]
}

/// Quantizes a normalized signed float (`-1.0..=1.0`) to symmetric `Snorm8` (`-127..=127`).
#[inline]
pub(crate) fn pack_snorm8(v: f32) -> i8 {
    let clamped = finite_or(v, 0.0).clamp(-1.0, 1.0);
    (clamped * 127.0).round().clamp(-127.0, 127.0) as i8
}

/// Unpacks a symmetric `Snorm8` (`-127..=127`) back to `[-1.0, 1.0]`.
#[inline]
pub(crate) fn unpack_snorm8(v: i8) -> f32 {
    (f32::from(v) / 127.0).clamp(-1.0, 1.0)
}

/// Quantizes an unsigned unit float (`0.0..=1.0`) to `Unorm8` (`0..=255`).
#[inline]
pub(crate) fn pack_unorm8(v: f32) -> u8 {
    let clamped = finite_or(v, 1.0).clamp(0.0, 1.0);
    (clamped * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Packs a local 3D vector and a scalar into `Snorm8x4`.
#[inline]
pub(crate) fn pack_vec3_scalar_snorm8(vec: [f32; 3], w: f32) -> [i8; 4] {
    [
        pack_snorm8(vec[0]),
        pack_snorm8(vec[1]),
        pack_snorm8(vec[2]),
        pack_snorm8(w),
    ]
}

/// Packs an RGBA color (`0.0..=1.0`) into `Unorm8x4`.
#[inline]
pub(crate) fn pack_rgba_unorm8(rgba: [f32; 4]) -> [u8; 4] {
    [
        pack_unorm8(rgba[0]),
        pack_unorm8(rgba[1]),
        pack_unorm8(rgba[2]),
        pack_unorm8(rgba[3]),
    ]
}

/// Structural flag: Poly 3D mesh geometry (`low-poly`..`mid-high-poly`).
pub const STRUCTURAL_FLAG_POLY: u32 = 0;
/// Structural flag: Voxel volume geometry.
pub const STRUCTURAL_FLAG_VOXEL: u32 = 1;
/// Structural flag: 2D Pixel canvas signage rendered in 3D unified/View Renderer space.
pub const STRUCTURAL_FLAG_PIXEL: u32 = 2;
/// Structural flag bit 8: Transparent divider / glass geometry rendered structurally without refraction.
pub const STRUCTURAL_FLAG_TRANSPARENT_DIVIDER: u32 = 1 << 8;

/// Default neutral clay tint for polygonal meshes (`#D8D4CE`).
pub const CLAY_TINT_POLY: [u8; 4] = [216, 212, 206, 255];
/// Default cool architectural plaster clay tint for voxel volumes (`#CCD4DA`).
pub const CLAY_TINT_VOXEL: [u8; 4] = [204, 212, 218, 255];
/// Default muted sage-slate clay tint for 2D Pixel canvases displayed in 3D studio / View Renderer.
pub const CLAY_TINT_PIXEL: [u8; 4] = [194, 214, 208, 255];
/// Default cool slate-cyan clay tint for glass / `TransparentDivider` geometry.
pub const CLAY_TINT_TRANSPARENT: [u8; 4] = [168, 202, 218, 255];
/// Default concrete-gray clay tint for `Occluder` structural walls/slabs.
pub const CLAY_TINT_OCCLUDER: [u8; 4] = [198, 196, 192, 255];

/// Packed GPU vertex layout for static 3D Voxel & Low-Poly geometry (44 bytes, Right-Handed Y-Up, `B4`).
///
/// Halves VRAM footprint and vertex-fetch bandwidth compared to the legacy 88-byte layout:
/// - `normal_ao`: `Snorm8x4` (`xyz` = unit normal, `w` = vertex AO `[0, 1]`)
/// - `tangent`: `Snorm8x4` (`xyz` = unit tangent, `w` = bitangent sign `±1`)
/// - `outline_normal`: `Snorm8x4` (`xyz` = smooth extrusion normal, `w` = 0)
/// - `vertex_color`: `Unorm8x4` (`rgba` per-vertex `COLOR_0` tint `[0, 1]`)
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct StudioVertex3D {
    pub position: [f32; 3],
    pub normal_ao: [i8; 4],
    pub tangent: [i8; 4],
    pub outline_normal: [i8; 4],
    /// Base color UV: 2D atlas UV when `mesh.texture.is_some()`, else 1D palette LUT UV.
    pub palette_uv: [f32; 2],
    /// Dedicated 2D mesh surface UV used for normal, AO, Face SDF, and hatching maps
    /// even when base color comes from the 256x1 palette (`texture == None`).
    pub surface_uv: [f32; 2],
    /// Per-vertex RGBA color multiplier (`COLOR_0` gradient / vertex color blending, default `[255; 4]`).
    pub vertex_color: [u8; 4],
}

const _: () = assert!(std::mem::size_of::<StudioVertex3D>() == 44);

impl StudioVertex3D {
    const ATTRIBUTES: [wgpu::VertexAttribute; 7] = [
        wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 12,
            shader_location: 1,
            format: wgpu::VertexFormat::Snorm8x4,
        },
        wgpu::VertexAttribute {
            offset: 16,
            shader_location: 2,
            format: wgpu::VertexFormat::Snorm8x4,
        },
        wgpu::VertexAttribute {
            offset: 20,
            shader_location: 3,
            format: wgpu::VertexFormat::Snorm8x4,
        },
        wgpu::VertexAttribute {
            offset: 24,
            shader_location: 4,
            format: wgpu::VertexFormat::Float32x2,
        },
        wgpu::VertexAttribute {
            offset: 32,
            shader_location: 5,
            format: wgpu::VertexFormat::Float32x2,
        },
        wgpu::VertexAttribute {
            offset: 40,
            shader_location: 6,
            format: wgpu::VertexFormat::Unorm8x4,
        },
    ];

    /// Packs float vertex attributes into the compact 44-byte GPU vertex layout.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        position: [f32; 3],
        normal: [f32; 3],
        palette_uv: [f32; 2],
        ao: f32,
        tangent: [f32; 4],
        outline_normal: [f32; 3],
        surface_uv: [f32; 2],
        vertex_color: [f32; 4],
    ) -> Self {
        let clamped_ao = finite_or(ao, 1.0).clamp(0.0, 1.0);
        let handedness = if finite_or(tangent[3], 1.0) < 0.0 {
            -1.0
        } else {
            1.0
        };
        Self {
            position,
            normal_ao: pack_vec3_scalar_snorm8(normal, clamped_ao),
            tangent: pack_vec3_scalar_snorm8([tangent[0], tangent[1], tangent[2]], handedness),
            outline_normal: pack_vec3_scalar_snorm8(outline_normal, 0.0),
            palette_uv,
            surface_uv,
            vertex_color: pack_rgba_unorm8(vertex_color),
        }
    }

    /// Unpacks the quantized normal back to a float3 vector for CPU outline-normal welding.
    #[inline]
    pub fn unpack_normal(&self) -> [f32; 3] {
        [
            unpack_snorm8(self.normal_ao[0]),
            unpack_snorm8(self.normal_ao[1]),
            unpack_snorm8(self.normal_ao[2]),
        ]
    }

    /// Writes a position-welded smooth outline extrusion normal into the packed `Snorm8x4` field.
    #[inline]
    pub fn set_outline_normal(&mut self, normal: [f32; 3]) {
        self.outline_normal = pack_vec3_scalar_snorm8(normal, 0.0);
    }

    /// Shared GPU vertex buffer layout (slot 0) for 3D PBR, NPR, glass, and outline pipelines.
    pub(crate) fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// Compact 24-byte GPU vertex layout for `.tesselstudio` Structural Clay Pass and directional
/// shadow depth passes (`B4`, `A6`), cutting vertex-fetch bandwidth by 72.7% vs legacy 88B.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct StructuralVertex {
    pub position_bits: [u32; 3],
    pub normal_ao: [i8; 4],
    pub clay_tint: [u8; 4],
    pub structural_flags: u32,
}

const _: () = assert!(std::mem::size_of::<StructuralVertex>() == 24);

impl StructuralVertex {
    const ATTRIBUTES: [wgpu::VertexAttribute; 4] = [
        wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 12,
            shader_location: 1,
            format: wgpu::VertexFormat::Snorm8x4,
        },
        wgpu::VertexAttribute {
            offset: 16,
            shader_location: 2,
            format: wgpu::VertexFormat::Unorm8x4,
        },
        wgpu::VertexAttribute {
            offset: 20,
            shader_location: 3,
            format: wgpu::VertexFormat::Uint32,
        },
    ];

    /// Constructs a 24-byte structural vertex from a packed `StudioVertex3D` in O(1).
    #[inline]
    pub fn from_studio(v: StudioVertex3D, clay_tint: [u8; 4], structural_flags: u32) -> Self {
        Self {
            position_bits: [
                v.position[0].to_bits(),
                v.position[1].to_bits(),
                v.position[2].to_bits(),
            ],
            normal_ao: v.normal_ao,
            clay_tint,
            structural_flags,
        }
    }

    /// Returns the decoded `f32` local position.
    #[inline]
    pub fn position(&self) -> [f32; 3] {
        [
            f32::from_bits(self.position_bits[0]),
            f32::from_bits(self.position_bits[1]),
            f32::from_bits(self.position_bits[2]),
        ]
    }

    /// Shared GPU vertex buffer layout (slot 0) for `structural_clay.wgsl` and `shadow_depth.wgsl`.
    pub(crate) fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// 64-byte local-to-world transform stored in the GPU `ModelMatrix` storage buffer (`O2`).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuModelMatrix {
    pub model: [[f32; 4]; 4],
}

const _: () = assert!(std::mem::size_of::<GpuModelMatrix>() == 64);

impl Default for GpuModelMatrix {
    fn default() -> Self {
        Self::from_mat4(glam::Mat4::IDENTITY)
    }
}

impl GpuModelMatrix {
    #[inline]
    pub fn from_mat4(mat: glam::Mat4) -> Self {
        Self {
            model: mat.to_cols_array_2d(),
        }
    }
}

/// 84-byte per-instance GPU transform, RGB tint, and storage-buffer model index (`B5`).
/// Bound at vertex slot 1 with `VertexStepMode::Instance`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct InstanceRaw {
    pub inst_col0: [f32; 4],
    pub inst_col1: [f32; 4],
    pub inst_col2: [f32; 4],
    pub inst_col3: [f32; 4],
    /// Per-instance linear/sRGB multiplier (`[0.0..=2.0]`, default `[1, 1, 1, 1]`).
    pub color_tint: [f32; 4],
    /// Index into `model_matrices: array<GpuModelMatrix>` storage buffer (`O2`).
    pub model_index: u32,
}

const _: () = assert!(std::mem::size_of::<InstanceRaw>() == 84);

impl Default for InstanceRaw {
    fn default() -> Self {
        Self::identity_with_model(0, [1.0, 1.0, 1.0, 1.0])
    }
}

impl InstanceRaw {
    const ATTRIBUTES: [wgpu::VertexAttribute; 6] = [
        wgpu::VertexAttribute {
            offset: 0,
            shader_location: 7,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 16,
            shader_location: 8,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 32,
            shader_location: 9,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 48,
            shader_location: 10,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 64,
            shader_location: 11,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 80,
            shader_location: 12,
            format: wgpu::VertexFormat::Uint32,
        },
    ];

    /// Creates an identity instance referencing `model_index` in the `ModelMatrix` storage buffer.
    #[inline]
    pub fn identity_with_model(model_index: u32, color_tint: [f32; 4]) -> Self {
        Self::from_matrix(glam::Mat4::IDENTITY, model_index, color_tint)
    }

    /// Creates an instance with a relative `inst_mat` composed on the GPU as `base_model * inst_mat`.
    #[inline]
    pub fn from_matrix(inst_mat: glam::Mat4, model_index: u32, color_tint: [f32; 4]) -> Self {
        let cols = inst_mat.to_cols_array_2d();
        Self {
            inst_col0: cols[0],
            inst_col1: cols[1],
            inst_col2: cols[2],
            inst_col3: cols[3],
            color_tint: [
                finite_or(color_tint[0], 1.0).clamp(0.0, 2.0),
                finite_or(color_tint[1], 1.0).clamp(0.0, 2.0),
                finite_or(color_tint[2], 1.0).clamp(0.0, 2.0),
                finite_or(color_tint[3], 1.0).clamp(0.0, 1.0),
            ],
            model_index,
        }
    }

    /// GPU instance vertex buffer layout (slot 1, `VertexStepMode::Instance`).
    pub(crate) fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// Lightweight 80-byte uniform for `structural_clay.wgsl` (`A6`).
/// Supplies clean studio clay shading and `StudioRenderConfig` V-Fog with zero texture bindings.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct ClayUniform {
    /// `[clay_r, clay_g, clay_b, ambient_strength]` (linear)
    pub clay_base: [f32; 4],
    /// `[sky_r, sky_g, sky_b, key_strength]` (linear hemisphere upper tint)
    pub sky_key: [f32; 4],
    /// `[ground_r, ground_g, ground_b, rim_strength]` (linear hemisphere lower tint)
    pub ground_rim: [f32; 4],
    /// `[fog_r, fog_g, fog_b, fog_density]` (linear V-Fog from `StudioRenderConfig`)
    pub fog_color_density: [f32; 4],
    /// `[fog_enabled (1.0/0.0), fog_start_m, fog_height_falloff, 0.0]`
    pub fog_params: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ClayUniform>() == 80);

impl Default for ClayUniform {
    fn default() -> Self {
        let base_lin = srgb_rgb_to_linear([0.82, 0.81, 0.79], [0.82, 0.81, 0.79]);
        let sky_lin = srgb_rgb_to_linear([0.78, 0.84, 0.94], [0.78, 0.84, 0.94]);
        let ground_lin = srgb_rgb_to_linear([0.46, 0.44, 0.42], [0.46, 0.44, 0.42]);
        let fog_lin = srgb_rgb_to_linear([0.08, 0.10, 0.14], [0.08, 0.10, 0.14]);
        Self {
            clay_base: [base_lin[0], base_lin[1], base_lin[2], 0.46],
            sky_key: [sky_lin[0], sky_lin[1], sky_lin[2], 0.72],
            ground_rim: [ground_lin[0], ground_lin[1], ground_lin[2], 0.14],
            fog_color_density: [fog_lin[0], fog_lin[1], fog_lin[2], 0.015],
            fog_params: [0.0, 40.0, 0.12, 0.0],
        }
    }
}

impl ClayUniform {
    /// Builds a `ClayUniform` reflecting `StudioRenderConfig` V-Fog parameters.
    pub fn from_studio_config(cfg: &tessel_core::StudioRenderConfig) -> Self {
        let mut out = Self::default();
        let fog_lin = srgb_rgb_to_linear(cfg.fog_color, [0.08, 0.10, 0.14]);
        out.fog_color_density = [
            fog_lin[0],
            fog_lin[1],
            fog_lin[2],
            finite_or(cfg.fog_density, 0.015).clamp(0.0, 1.0),
        ];
        out.fog_params = [
            if cfg.fog_enabled { 1.0 } else { 0.0 },
            finite_or(cfg.fog_start_m, 40.0).clamp(0.0, 10_000.0),
            finite_or(cfg.fog_height_falloff, 0.12).clamp(0.0, 5.0),
            0.0,
        ];
        out
    }
}

/// Shared per-frame camera, lighting, & section-plane uniform (176 bytes) matching 3D WGSL shaders.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub inv_view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub light_dir: [f32; 4],
    /// World-space architectural section clipping plane `[nx, ny, nz, -dot(origin, normal)]` (`TS7`).
    /// Zero normal disables clipping.
    pub section_plane: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<CameraUniform>() == 176);

/// Per-mesh PBR, NPR, wrap/SSS, Fresnel dissolve, burn-edge VFX, triplanar, billboard, & GI lightmap material uniform (192 bytes) matching `mesh_3d.wgsl` and `glass_3d.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct MaterialUniform {
    /// `[metallic, roughness, receive_shadow (1.0/0.0), alpha_cutoff]`
    pub pbr: [f32; 4],
    /// `[emissive_r, emissive_g, emissive_b, unlit_flag]`
    pub emissive: [f32; 4],
    /// `[matcap_strength, has_face_sdf, has_hatching, hatching_scale]`
    pub npr_slots: [f32; 4],
    /// `[light_x, light_y, light_z, has_face_sdf_light_override]`
    pub face_sdf_light: [f32; 4],
    /// `[emissive_intensity, use_palette_mat_lut (1.0/0.0), transmission, ior]`
    pub hdr_flags: [f32; 4],
    /// Per-node `[tint_r, tint_g, tint_b, roughness_offset]` (`C3b`).
    pub node_override: [f32; 4],
    /// Wrap lighting / cheap SSS `[sss_tint_r, sss_tint_g, sss_tint_b, wrap_sss_strength]` (`C2b`).
    pub sss_params: [f32; 4],
    /// Fresnel soft-edge & dissolve `[fresnel_fade_power, dissolve_noise_scale, dissolve_threshold, has_c2b_override (1.0/0.0)]` (`C2b`).
    pub dissolve_params: [f32; 4],
    /// World-space triplanar mapping `[triplanar_scale (0=off, >0=on), triplanar_sharpness, has_custom_albedo (1/0), has_custom_normal (1/0)]` (`C3a`).
    pub triplanar_params: [f32; 4],
    /// Camera-facing billboard mode `[billboard_mode (0=none, 1=cylindrical, 2=spherical), 0.0, 0.0, 0.0]` (`D2b`).
    pub billboard_params: [f32; 4],
    /// Baked Single-Bounce GI lightmap `[has_lightmap (1.0/0.0), lightmap_intensity, 0.0, 0.0]` (`D2d`).
    pub lightmap_params: [f32; 4],
    /// Emissive dissolve burn-edge `[linear_r * intensity, linear_g * intensity, linear_b * intensity, edge_width]` (`AR3.2`).
    pub dissolve_edge_params: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<MaterialUniform>() == 192);

impl Default for MaterialUniform {
    fn default() -> Self {
        Self {
            pbr: [0.0, 0.85, 1.0, 0.0],
            emissive: [0.0, 0.0, 0.0, 0.0],
            npr_slots: [0.0, 0.0, 0.0, 1.0],
            face_sdf_light: [0.0, 0.0, 1.0, 0.0],
            hdr_flags: [1.0, 1.0, 0.0, 1.5],
            node_override: [1.0, 1.0, 1.0, 0.0],
            sss_params: [1.0, 0.35, 0.2, 0.0],
            dissolve_params: [0.0, 6.0, 0.0, 0.0],
            triplanar_params: [0.0, 4.0, 0.0, 0.0],
            billboard_params: [0.0, 0.0, 0.0, 0.0],
            lightmap_params: [0.0, 1.0, 0.0, 0.0],
            dissolve_edge_params: [0.0, 0.0, 0.0, 0.0],
        }
    }
}

/// Directional shadow-map light projection (with optional Near/Mid cascades), NPR viewport shading,
/// look-dev tint, dynamic lighting, sky/IBL cubemap & arbitrary planar reflection, hemisphere bounce,
/// and forward fog params (464 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct ShadowMapUniform {
    pub light_view_proj: [[f32; 4]; 4],
    /// `[normal_bias, depth_bias, shadow_strength, enabled]`
    pub bias_params: [f32; 4],
    /// `[shading_mode (0=PBR,1=NPR,2=Silhouette,3=Luminance), outline_width, ink_rim_strength, paper_grain]`
    pub npr_params: [f32; 4],
    /// `[fog_r, fog_g, fog_b, fog_density]`
    pub fog_color_density: [f32; 4],
    /// `[fog_enabled (1.0/0.0), fog_start, fog_height_falloff, 0.0]`
    pub fog_params: [f32; 4],
    /// `[key_tint_r, key_tint_g, key_tint_b, ambient_scale]`
    pub lookdev_tint: [f32; 4],
    /// `[ink_r, ink_g, ink_b, specular_strength]`
    pub npr_ink_spec: [f32; 4],
    /// `[fill_intensity, rim_intensity, key_intensity, 0.0]`
    pub lighting_params: [f32; 4],
    /// `[band_low, band_high, paper_grain_scale, ink_rim_power]`
    pub npr_extra: [f32; 4],
    /// `[sky_horizon_r, sky_horizon_g, sky_horizon_b, outline_distance_scale]`
    pub sky_horizon_outline: [f32; 4],
    /// `[sky_zenith_r, sky_zenith_g, sky_zenith_b, shadow_softness]`
    pub sky_zenith: [f32; 4],
    /// `[hemi_sky_r, hemi_sky_g, hemi_sky_b, hemi_intensity]` (`C1a`)
    pub hemi_sky: [f32; 4],
    /// `[hemi_ground_r, hemi_ground_g, hemi_ground_b, ibl_intensity_effective]` (`C1a`)
    pub hemi_ground_ibl: [f32; 4],
    /// `[ibl_rot_cos, ibl_rot_sin, sky_sun_glow, ssao_ambient_active (1.0/0.0)]` (`C1a`, `AR3.2`)
    pub ibl_params: [f32; 4],
    /// Mirrored camera view-projection matrix used during the planar reflection pass (`C2d`, `AR3.2`).
    pub planar_view_proj: [[f32; 4]; 4],
    /// `[planar_offset, planar_intensity_effective, planar_roughness_cutoff, is_planar_pass (1.0/0.0)]` (`C2d`, `AR3.2`)
    pub planar_params: [f32; 4],
    /// `[viewport_width, viewport_height, reflection_probe_active (1.0/0.0), reflection_probe_intensity]` (`C2d`)
    pub planar_viewport: [f32; 4],
    /// Mid-range cascade (Cascade 1) light view-projection matrix (`AR3.1`).
    pub light_view_proj_mid: [[f32; 4]; 4],
    /// `[cascade_enabled (1.0/0.0), split_m, mid_normal_bias, mid_depth_bias]` (`AR3.1`).
    pub cascade_params: [f32; 4],
    /// `[plane_nx, plane_ny, plane_nz, max_planar_mip_lod]` (`AR3.2`).
    pub planar_plane: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<ShadowMapUniform>() == 464);

impl Default for ShadowMapUniform {
    fn default() -> Self {
        let hemi_sky_lin = srgb_rgb_to_linear([0.76, 0.84, 0.96], [0.76, 0.84, 0.96]);
        let hemi_ground_lin = srgb_rgb_to_linear([0.54, 0.49, 0.45], [0.54, 0.49, 0.45]);
        Self {
            light_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            bias_params: [0.015, 0.0015, 0.55, 0.0],
            npr_params: [0.0, 0.014, 0.45, 0.06],
            fog_color_density: [0.08, 0.10, 0.14, 0.02],
            fog_params: [0.0, 8.0, 0.25, 0.0],
            lookdev_tint: [1.0, 1.0, 1.0, 1.0],
            npr_ink_spec: [0.06, 0.055, 0.07, 0.22],
            lighting_params: [0.28, 0.12, 1.0, 0.0],
            npr_extra: [0.22, 0.58, 24.0, 2.8],
            sky_horizon_outline: [0.05, 0.08, 0.13, 0.08],
            sky_zenith: [0.45, 0.60, 0.85, 1.0],
            hemi_sky: [hemi_sky_lin[0], hemi_sky_lin[1], hemi_sky_lin[2], 1.0],
            hemi_ground_ibl: [
                hemi_ground_lin[0],
                hemi_ground_lin[1],
                hemi_ground_lin[2],
                0.45,
            ],
            ibl_params: [1.0, 0.0, 0.35, 0.0],
            planar_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            planar_params: [0.0, 0.0, 0.45, 0.0],
            planar_viewport: [1.0, 1.0, 0.0, 1.0],
            light_view_proj_mid: glam::Mat4::IDENTITY.to_cols_array_2d(),
            cascade_params: [0.0, 10.0, 0.015, 0.0015],
            planar_plane: [0.0, 1.0, 0.0, 0.0],
        }
    }
}

/// GPU layout for one active scene light (`Point`, `Spot`, or `Rim`) matching `multi_light.wgsl` (64 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct GpuSceneLight {
    /// `[world_pos_x, world_pos_y, world_pos_z, range]`
    pub pos_range: [f32; 4],
    /// `[world_dir_x, world_dir_y, world_dir_z, kind (0=Point, 1=Spot, 2=Rim)]`
    pub dir_kind: [f32; 4],
    /// `[linear_r, linear_g, linear_b, intensity]`
    pub color_intensity: [f32; 4],
    /// `[cos_inner_cone, cos_outer_cone, 0.0, 0.0]`
    pub cone_params: [f32; 4],
}

/// Bounded multi-light uniform buffer matching `SceneLightsUniform` in `multi_light.wgsl` (1040 bytes).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SceneLightsUniform {
    /// `[active_count (0..=16), 0, 0, 0]`
    pub header: [u32; 4],
    pub lights: [GpuSceneLight; tessel_core::MAX_ACTIVE_SCENE_LIGHTS],
}

impl Default for SceneLightsUniform {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl SceneLightsUniform {
    /// Packs up to `MAX_ACTIVE_SCENE_LIGHTS` active visible scene lights without heap allocations.
    pub fn from_scene(scene: &tessel_core::SceneState) -> Self {
        let mut out = Self::default();
        let (active, count) = tessel_core::select_active_scene_lights(scene);
        out.header[0] = count as u32;
        for (idx, maybe_entry) in active.iter().take(count).enumerate() {
            if let Some(entry) = maybe_entry {
                let lin = srgb_rgb_to_linear(entry.light.color, [1.0, 1.0, 1.0]);
                let outer_deg = finite_or(entry.light.outer_cone_deg, 45.0).clamp(1.0, 89.5);
                let inner_deg =
                    finite_or(entry.light.inner_cone_deg, 0.0).clamp(0.0, outer_deg.min(89.0));
                let outer_rad = outer_deg.to_radians();
                let inner_rad = inner_deg.to_radians();
                out.lights[idx] = GpuSceneLight {
                    pos_range: [
                        entry.world_position.x,
                        entry.world_position.y,
                        entry.world_position.z,
                        finite_or(entry.light.range, 10.0).clamp(0.05, 500.0),
                    ],
                    dir_kind: [
                        entry.world_direction.x,
                        entry.world_direction.y,
                        entry.world_direction.z,
                        entry.light.kind.gpu_kind_id(),
                    ],
                    color_intensity: [
                        lin[0],
                        lin[1],
                        lin[2],
                        finite_or(entry.light.intensity, 0.0).clamp(0.0, 50.0),
                    ],
                    cone_params: [inner_rad.cos(), outer_rad.cos(), 0.0, 0.0],
                };
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mf4b_packed_vertex_and_gpu_transform_sizes_match_specs() {
        assert_eq!(std::mem::size_of::<StudioVertex3D>(), 44);
        assert_eq!(std::mem::size_of::<StructuralVertex>(), 24);
        assert_eq!(std::mem::size_of::<GpuModelMatrix>(), 64);
        assert_eq!(std::mem::size_of::<InstanceRaw>(), 84);
        assert_eq!(std::mem::size_of::<ClayUniform>(), 80);
        assert_eq!(std::mem::size_of::<ClayUniform>() % 16, 0);
    }

    #[test]
    fn mf4b_snorm8_and_unorm8_packing_is_exact_on_cardinal_normals_and_nan_safe() {
        assert_eq!(pack_snorm8(1.0), 127);
        assert_eq!(pack_snorm8(-1.0), -127);
        assert_eq!(pack_snorm8(0.0), 0);
        assert_eq!(pack_snorm8(f32::NAN), 0);
        assert_eq!(pack_snorm8(f32::INFINITY), 0);
        assert_eq!(pack_unorm8(1.0), 255);
        assert_eq!(pack_unorm8(0.0), 0);
        assert_eq!(pack_unorm8(f32::NAN), 255);

        let v = StudioVertex3D::new(
            [1.0, 2.0, 3.0],
            [0.0, 1.0, 0.0],
            [0.25, 0.5],
            0.85,
            [1.0, 0.0, 0.0, -1.0],
            [0.0, 0.0, 1.0],
            [0.5, 0.75],
            [1.0, 0.5, 0.0, 1.0],
        );
        assert_eq!(v.unpack_normal(), [0.0, 1.0, 0.0]);
        assert_eq!(v.tangent, [127, 0, 0, -127]);
        assert_eq!(v.outline_normal, [0, 0, 127, 0]);
        assert_eq!(v.vertex_color, [255, 128, 0, 255]);
        assert!((unpack_snorm8(v.normal_ao[3]) - 0.85).abs() < 0.01);

        let sv = StructuralVertex::from_studio(
            v,
            CLAY_TINT_TRANSPARENT,
            STRUCTURAL_FLAG_POLY | STRUCTURAL_FLAG_TRANSPARENT_DIVIDER,
        );
        assert_eq!(sv.position(), [1.0, 2.0, 3.0]);
        assert_eq!(sv.normal_ao, v.normal_ao);
        assert_eq!(sv.clay_tint, CLAY_TINT_TRANSPARENT);
        assert_eq!(sv.structural_flags, STRUCTURAL_FLAG_TRANSPARENT_DIVIDER);
    }

    #[test]
    fn mf4b_clay_uniform_syncs_studio_render_config_fog() {
        let cfg = tessel_core::StudioRenderConfig {
            structural_clay_only: true,
            fog_enabled: true,
            fog_start_m: 32.0,
            fog_density: 0.04,
            fog_height_falloff: 0.2,
            fog_color: [0.5, 0.5, 0.5],
            ..tessel_core::StudioRenderConfig::studio_default()
        };
        let u = ClayUniform::from_studio_config(&cfg);
        assert_eq!(u.fog_params[0], 1.0);
        assert_eq!(u.fog_params[1], 32.0);
        assert_eq!(u.fog_params[2], 0.2);
        assert!((u.fog_color_density[3] - 0.04).abs() < 1e-6);
        assert!(u.fog_color_density[0] > 0.15 && u.fog_color_density[0] < 0.30);
    }

    #[test]
    fn d14_01_scene_lights_uniform_sanitizes_negative_and_nan_spot_cones() {
        let mut scene = tessel_core::SceneState::new();
        let light_id = scene.allocate_node_id();
        scene.nodes.insert(
            light_id,
            tessel_core::SceneNode {
                id: light_id,
                name: "BadSpot".into(),
                kind: tessel_core::NodeKind::Light,
                visible: true,
                parent: None,
                transform: tessel_core::Transform::default(),
            },
        );
        // 1. Negative outer_cone_deg with larger inner_cone_deg must clamp safely without panicking.
        scene.scene_lights.insert(
            light_id,
            tessel_core::SceneLight {
                kind: tessel_core::SceneLightKind::Spot,
                color: [1.0, 1.0, 1.0],
                intensity: 2.5,
                range: 10.0,
                inner_cone_deg: 20.0,
                outer_cone_deg: -5.0,
                enabled: true,
            },
        );
        let u = SceneLightsUniform::from_scene(&scene);
        assert_eq!(u.header[0], 1);
        let l = u.lights[0];
        assert!(l.pos_range[3].is_finite() && l.pos_range[3] >= 0.05);
        assert!(l.cone_params[0].is_finite());
        assert!(l.cone_params[1].is_finite());
        assert!(
            l.cone_params[0] >= l.cone_params[1],
            "cos(inner) must be >= cos(outer)"
        );

        // 2. Non-finite cone/range values are filtered out without panicking.
        scene.scene_lights.insert(
            light_id,
            tessel_core::SceneLight {
                kind: tessel_core::SceneLightKind::Spot,
                color: [1.0, 1.0, 1.0],
                intensity: 2.5,
                range: f32::NAN,
                inner_cone_deg: f32::NAN,
                outer_cone_deg: f32::NAN,
                enabled: true,
            },
        );
        let u_nan = SceneLightsUniform::from_scene(&scene);
        assert_eq!(u_nan.header[0], 0);
    }
}
