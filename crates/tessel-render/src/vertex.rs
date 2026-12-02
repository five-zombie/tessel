use bytemuck::{Pod, Zeroable};

/// Returns `val` if finite, otherwise `default`.
pub(crate) fn finite_or(val: f32, default: f32) -> f32 {
    if val.is_finite() {
        val
    } else {
        default
    }
}

/// Converts a single sRGB channel (`0.0..=1.0`) to linear radiance for HDR `Rgba16Float` passes.
pub(crate) fn srgb_to_linear_f32(c: f32) -> f32 {
    let s = finite_or(c, 0.0).clamp(0.0, 1.0);
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts an sRGB `[r, g, b]` color (`0.0..=1.0`) with finite fallback into linear `[r, g, b]`.
pub(crate) fn srgb_rgb_to_linear(rgb: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    [
        srgb_to_linear_f32(finite_or(rgb[0], fallback[0]).clamp(0.0, 1.0)),
        srgb_to_linear_f32(finite_or(rgb[1], fallback[1]).clamp(0.0, 1.0)),
        srgb_to_linear_f32(finite_or(rgb[2], fallback[2]).clamp(0.0, 1.0)),
    ]
}

/// GPU vertex layout for static 3D Voxel & Low-Poly geometry (88 bytes, Right-Handed Y-Up).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct StudioVertex3D {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// Base color UV: 2D atlas UV when `mesh.texture.is_some()`, else 1D palette LUT UV.
    pub palette_uv: [f32; 2],
    pub ao: f32,
    pub tangent: [f32; 4],
    pub outline_normal: [f32; 3],
    /// Dedicated 2D mesh surface UV used for normal, AO, Face SDF, and hatching maps
    /// even when base color comes from the 256x1 palette (`texture == None`).
    pub surface_uv: [f32; 2],
    /// Per-vertex RGBA color multiplier (`COLOR_0` gradient / vertex color blending, default `[1, 1, 1, 1]`).
    pub vertex_color: [f32; 4],
}

impl StudioVertex3D {
    const ATTRIBUTES: [wgpu::VertexAttribute; 8] = [
        wgpu::VertexAttribute {
            offset: 0,
            shader_location: 0,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 12,
            shader_location: 1,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 24,
            shader_location: 2,
            format: wgpu::VertexFormat::Float32x2,
        },
        wgpu::VertexAttribute {
            offset: 32,
            shader_location: 3,
            format: wgpu::VertexFormat::Float32,
        },
        wgpu::VertexAttribute {
            offset: 36,
            shader_location: 4,
            format: wgpu::VertexFormat::Float32x4,
        },
        wgpu::VertexAttribute {
            offset: 52,
            shader_location: 5,
            format: wgpu::VertexFormat::Float32x3,
        },
        wgpu::VertexAttribute {
            offset: 64,
            shader_location: 6,
            format: wgpu::VertexFormat::Float32x2,
        },
        wgpu::VertexAttribute {
            offset: 72,
            shader_location: 7,
            format: wgpu::VertexFormat::Float32x4,
        },
    ];

    /// Shared GPU vertex buffer layout for 3D mesh and shadow depth pipelines.
    pub(crate) fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBUTES,
        }
    }
}

/// Shared per-frame camera & lighting uniform matching 3D WGSL shaders.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct CameraUniform {
    pub view_proj: [[f32; 4]; 4],
    pub inv_view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub light_dir: [f32; 4],
}

/// Per-mesh PBR & NPR material uniform (96 bytes) matching `mesh_3d.wgsl` and `glass_3d.wgsl`.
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
}

impl Default for MaterialUniform {
    fn default() -> Self {
        Self {
            pbr: [0.0, 0.85, 1.0, 0.0],
            emissive: [0.0, 0.0, 0.0, 0.0],
            npr_slots: [0.0, 0.0, 0.0, 1.0],
            face_sdf_light: [0.0, 0.0, 1.0, 0.0],
            hdr_flags: [1.0, 1.0, 0.0, 1.5],
            node_override: [1.0, 1.0, 1.0, 0.0],
        }
    }
}

/// Directional shadow-map light projection, NPR viewport shading, look-dev tint, dynamic lighting,
/// sky/IBL reflection, hemisphere bounce, and forward fog params (272 bytes).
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
    /// `[ibl_rot_cos, ibl_rot_sin, sky_sun_glow, 0.0]` (`C1a`)
    pub ibl_params: [f32; 4],
}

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
                let outer_rad = entry.light.outer_cone_deg.clamp(1.0, 89.5).to_radians();
                let inner_rad = entry
                    .light
                    .inner_cone_deg
                    .clamp(0.0, entry.light.outer_cone_deg.min(89.0))
                    .to_radians();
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
