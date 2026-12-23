//! Shared WGSL shader composition for `tessel-render` (`X3`).
//!
//! Eliminates duplicated uniform structs (`CameraUniform`, `MaterialUniform`, `ShadowMapUniform`),
//! `@group(0)`/`@group(1)` bindings, and `sample_shadow_pcf` implementations across 3D shaders
//! while keeping each `.wgsl` file focused on its own pass logic.

const CAMERA_UNIFORM_WGSL: &str =
    include_str!("../../../assets/shaders/common/camera_uniform.wgsl");
const SHADOW_MAP_UNIFORM_WGSL: &str =
    include_str!("../../../assets/shaders/common/shadow_map_uniform.wgsl");
const MATERIAL_UNIFORM_WGSL: &str =
    include_str!("../../../assets/shaders/common/material_uniform.wgsl");
const MESH_BINDINGS_AND_SHADOW_WGSL: &str =
    include_str!("../../../assets/shaders/common/mesh_bindings_and_shadow.wgsl");
const IBL_AND_HEMISPHERE_WGSL: &str =
    include_str!("../../../assets/shaders/common/ibl_and_hemisphere.wgsl");
const MULTI_LIGHT_WGSL: &str = include_str!("../../../assets/shaders/common/multi_light.wgsl");
const WRAP_SSS_AND_DISSOLVE_WGSL: &str =
    include_str!("../../../assets/shaders/common/wrap_sss_and_dissolve.wgsl");
const MODEL_TRANSFORM_WGSL: &str =
    include_str!("../../../assets/shaders/common/model_transform.wgsl");

const MESH_3D_BODY_WGSL: &str = include_str!("../../../assets/shaders/mesh_3d.wgsl");
const GLASS_3D_BODY_WGSL: &str = include_str!("../../../assets/shaders/glass_3d.wgsl");
const OUTLINE_HULL_BODY_WGSL: &str = include_str!("../../../assets/shaders/outline_hull.wgsl");
const SHADOW_DEPTH_BODY_WGSL: &str = include_str!("../../../assets/shaders/shadow_depth.wgsl");
const SHADOW_DEPTH_DISSOLVE_BODY_WGSL: &str =
    include_str!("../../../assets/shaders/shadow_depth_dissolve.wgsl");
const STRUCTURAL_CLAY_BODY_WGSL: &str =
    include_str!("../../../assets/shaders/structural_clay.wgsl");
const SSAO_GBUFFER_BODY_WGSL: &str = include_str!("../../../assets/shaders/ssao_gbuffer.wgsl");
const SSAO_GBUFFER_CUTOUT_BODY_WGSL: &str =
    include_str!("../../../assets/shaders/ssao_gbuffer_cutout.wgsl");
const DECAL_3D_WGSL: &str = include_str!("../../../assets/shaders/decal_3d.wgsl");
const GROUND_SHADOW_BODY_WGSL: &str = include_str!("../../../assets/shaders/ground_shadow.wgsl");
const GRID_BODY_WGSL: &str = include_str!("../../../assets/shaders/grid.wgsl");
const OVERLAY_BODY_WGSL: &str = include_str!("../../../assets/shaders/overlay.wgsl");
const REFERENCE_PLANE_BODY_WGSL: &str =
    include_str!("../../../assets/shaders/reference_plane.wgsl");

fn compose_wgsl(parts: &[&str]) -> String {
    let mut total_len = 0usize;
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 && !parts[idx - 1].ends_with('\n') {
            total_len += 1;
        }
        total_len += part.len();
    }
    let mut out = String::with_capacity(total_len);
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(part);
    }
    out
}

pub(crate) fn mesh_3d_wgsl() -> String {
    compose_wgsl(&[
        CAMERA_UNIFORM_WGSL,
        SHADOW_MAP_UNIFORM_WGSL,
        MATERIAL_UNIFORM_WGSL,
        MESH_BINDINGS_AND_SHADOW_WGSL,
        IBL_AND_HEMISPHERE_WGSL,
        MULTI_LIGHT_WGSL,
        WRAP_SSS_AND_DISSOLVE_WGSL,
        MODEL_TRANSFORM_WGSL,
        MESH_3D_BODY_WGSL,
    ])
}

pub(crate) fn glass_3d_wgsl() -> String {
    compose_wgsl(&[
        CAMERA_UNIFORM_WGSL,
        SHADOW_MAP_UNIFORM_WGSL,
        MATERIAL_UNIFORM_WGSL,
        MESH_BINDINGS_AND_SHADOW_WGSL,
        IBL_AND_HEMISPHERE_WGSL,
        MULTI_LIGHT_WGSL,
        WRAP_SSS_AND_DISSOLVE_WGSL,
        MODEL_TRANSFORM_WGSL,
        GLASS_3D_BODY_WGSL,
    ])
}

pub(crate) fn outline_hull_wgsl() -> String {
    compose_wgsl(&[
        CAMERA_UNIFORM_WGSL,
        SHADOW_MAP_UNIFORM_WGSL,
        MODEL_TRANSFORM_WGSL,
        OUTLINE_HULL_BODY_WGSL,
    ])
}

pub(crate) fn shadow_depth_wgsl() -> String {
    compose_wgsl(&[
        SHADOW_MAP_UNIFORM_WGSL,
        MODEL_TRANSFORM_WGSL,
        SHADOW_DEPTH_BODY_WGSL,
    ])
}

pub(crate) fn shadow_depth_dissolve_wgsl() -> String {
    compose_wgsl(&[
        SHADOW_MAP_UNIFORM_WGSL,
        MATERIAL_UNIFORM_WGSL,
        WRAP_SSS_AND_DISSOLVE_WGSL,
        MODEL_TRANSFORM_WGSL,
        SHADOW_DEPTH_DISSOLVE_BODY_WGSL,
    ])
}

pub(crate) fn structural_clay_wgsl() -> String {
    compose_wgsl(&[
        CAMERA_UNIFORM_WGSL,
        MODEL_TRANSFORM_WGSL,
        STRUCTURAL_CLAY_BODY_WGSL,
    ])
}

pub(crate) fn ssao_gbuffer_wgsl() -> String {
    compose_wgsl(&[MODEL_TRANSFORM_WGSL, SSAO_GBUFFER_BODY_WGSL])
}

pub(crate) fn ssao_gbuffer_cutout_wgsl() -> String {
    compose_wgsl(&[
        MATERIAL_UNIFORM_WGSL,
        WRAP_SSS_AND_DISSOLVE_WGSL,
        MODEL_TRANSFORM_WGSL,
        SSAO_GBUFFER_CUTOUT_BODY_WGSL,
    ])
}

pub(crate) fn decal_3d_wgsl() -> String {
    DECAL_3D_WGSL.to_string()
}

pub(crate) fn ground_shadow_wgsl() -> String {
    compose_wgsl(&[CAMERA_UNIFORM_WGSL, GROUND_SHADOW_BODY_WGSL])
}

pub(crate) fn grid_wgsl() -> String {
    compose_wgsl(&[CAMERA_UNIFORM_WGSL, GRID_BODY_WGSL])
}

pub(crate) fn overlay_wgsl() -> String {
    compose_wgsl(&[CAMERA_UNIFORM_WGSL, OVERLAY_BODY_WGSL])
}

pub(crate) fn reference_plane_wgsl() -> String {
    compose_wgsl(&[CAMERA_UNIFORM_WGSL, REFERENCE_PLANE_BODY_WGSL])
}

#[cfg(test)]
mod tests {
    use super::*;

    const BACKGROUND_WGSL: &str = include_str!("../../../assets/shaders/background.wgsl");
    const BLOOM_DOWNSAMPLE_WGSL: &str =
        include_str!("../../../assets/shaders/bloom_downsample.wgsl");
    const BLOOM_UPSAMPLE_WGSL: &str = include_str!("../../../assets/shaders/bloom_upsample.wgsl");
    const PIXEL_2D_WGSL: &str = include_str!("../../../assets/shaders/pixel_2d.wgsl");
    const POST_COMPOSITE_WGSL: &str = include_str!("../../../assets/shaders/post_composite.wgsl");
    const REFLECTION_CUBE_WGSL: &str = include_str!("../../../assets/shaders/reflection_cube.wgsl");
    const SSAO_WGSL: &str = include_str!("../../../assets/shaders/ssao.wgsl");
    const SSAO_BLUR_WGSL: &str = include_str!("../../../assets/shaders/ssao_blur.wgsl");
    const SSAO_UPSAMPLE_WGSL: &str = include_str!("../../../assets/shaders/ssao_upsample.wgsl");
    const GPU_SKINNING_WGSL: &str = include_str!("../../../assets/shaders/gpu_skinning.wgsl");
    const PLANAR_MIP_BLUR_WGSL: &str = include_str!("../../../assets/shaders/planar_mip_blur.wgsl");
    const DOF_HALF_WGSL: &str = include_str!("../../../assets/shaders/dof_half.wgsl");

    #[test]
    fn all_workspace_wgsl_shaders_parse_and_validate_headlessly_with_naga() {
        let composed_shaders: Vec<(&str, String)> = vec![
            ("mesh_3d.wgsl", mesh_3d_wgsl()),
            ("glass_3d.wgsl", glass_3d_wgsl()),
            ("outline_hull.wgsl", outline_hull_wgsl()),
            ("shadow_depth.wgsl", shadow_depth_wgsl()),
            ("shadow_depth_dissolve.wgsl", shadow_depth_dissolve_wgsl()),
            ("structural_clay.wgsl", structural_clay_wgsl()),
            ("ssao_gbuffer.wgsl", ssao_gbuffer_wgsl()),
            ("ssao_gbuffer_cutout.wgsl", ssao_gbuffer_cutout_wgsl()),
            ("decal_3d.wgsl", decal_3d_wgsl()),
            ("ground_shadow.wgsl", ground_shadow_wgsl()),
            ("grid.wgsl", grid_wgsl()),
            ("overlay.wgsl", overlay_wgsl()),
            ("reference_plane.wgsl", reference_plane_wgsl()),
            ("background.wgsl", BACKGROUND_WGSL.to_string()),
            ("bloom_downsample.wgsl", BLOOM_DOWNSAMPLE_WGSL.to_string()),
            ("bloom_upsample.wgsl", BLOOM_UPSAMPLE_WGSL.to_string()),
            ("pixel_2d.wgsl", PIXEL_2D_WGSL.to_string()),
            ("post_composite.wgsl", POST_COMPOSITE_WGSL.to_string()),
            ("reflection_cube.wgsl", REFLECTION_CUBE_WGSL.to_string()),
            ("ssao.wgsl", SSAO_WGSL.to_string()),
            ("ssao_blur.wgsl", SSAO_BLUR_WGSL.to_string()),
            ("ssao_upsample.wgsl", SSAO_UPSAMPLE_WGSL.to_string()),
            ("gpu_skinning.wgsl", GPU_SKINNING_WGSL.to_string()),
            ("planar_mip_blur.wgsl", PLANAR_MIP_BLUR_WGSL.to_string()),
            ("dof_half.wgsl", DOF_HALF_WGSL.to_string()),
        ];

        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        );

        for (name, src) in &composed_shaders {
            let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|err| {
                panic!("WGSL parse failed for {name}: {}", err.emit_to_string(src))
            });
            validator
                .validate(&module)
                .unwrap_or_else(|err| panic!("Naga validation failed for {name}: {err:?}"));
            // Guard against `naga` GLSL backend error: WGSL `textureLoad` from depth textures
            // fails on Linux OpenGL/GLES runners.
            assert!(
                !(src.contains("texture_depth_2d") && src.contains("textureLoad(depth_tex")),
                "{name} must not call textureLoad on texture_depth_2d (use Rgba8Unorm packed depth color attachment)"
            );
        }
    }

    #[test]
    fn composed_shaders_deduplicate_uniforms_and_use_uniformity_safe_sampling() {
        let mesh = mesh_3d_wgsl();
        let glass = glass_3d_wgsl();
        let outline = outline_hull_wgsl();
        let shadow_depth = shadow_depth_wgsl();
        let ground_shadow = ground_shadow_wgsl();
        let grid = grid_wgsl();
        let overlay = overlay_wgsl();
        let reference_plane = reference_plane_wgsl();

        // Each shared struct & camera binding appears exactly once in every shader that uses it.
        for (name, src) in [
            ("mesh_3d", &mesh),
            ("glass_3d", &glass),
            ("outline_hull", &outline),
            ("ground_shadow", &ground_shadow),
            ("grid", &grid),
            ("overlay", &overlay),
            ("reference_plane", &reference_plane),
        ] {
            assert_eq!(
                src.matches("struct CameraUniform").count(),
                1,
                "{name} must contain exactly one CameraUniform"
            );
            assert_eq!(
                src.matches("var<uniform> camera: CameraUniform;").count(),
                1,
                "{name} must contain exactly one camera uniform binding"
            );
        }

        for (name, src) in [
            ("mesh_3d", &mesh),
            ("glass_3d", &glass),
            ("outline_hull", &outline),
            ("shadow_depth", &shadow_depth),
        ] {
            assert_eq!(
                src.matches("struct ShadowMapUniform").count(),
                1,
                "{name} must contain exactly one ShadowMapUniform"
            );
        }

        for (name, src) in [("mesh_3d", &mesh), ("glass_3d", &glass)] {
            assert_eq!(
                src.matches("struct MaterialUniform").count(),
                1,
                "{name} must contain exactly one MaterialUniform"
            );
            assert_eq!(
                src.matches("fn sample_shadow_pcf(").count(),
                1,
                "{name} must share a single sample_shadow_pcf definition"
            );
            assert!(
                src.contains("textureSampleCompareLevel("),
                "{name} must use textureSampleCompareLevel for uniformity-safe shadow reads"
            );
            assert!(
                !src.contains("textureSampleCompare("),
                "{name} must not call implicit-derivative textureSampleCompare"
            );
            assert!(
                !src.contains("textureSample("),
                "{name} must not call implicit-derivative textureSample after discard"
            );
            assert!(
                src.contains("textureSampleGrad("),
                "{name} must use uniformity-safe textureSampleGrad for mipmapping and anisotropy"
            );
            assert_eq!(
                src.matches("fn sample_reflection_probe(").count(),
                1,
                "{name} must share a single sample_reflection_probe definition"
            );
            assert_eq!(
                src.matches("fn eval_planar_reflection(").count(),
                1,
                "{name} must share a single eval_planar_reflection definition"
            );
            assert!(
                src.contains("var poisson = POISSON_DISK;"),
                "{name} must index a `var` array per W3C WGSL dynamic indexing rules"
            );
            assert!(
                src.contains("shadow_map.sky_zenith.w"),
                "{name} must read shadow_softness from shadow_map.sky_zenith.w"
            );
            assert_eq!(
                src.matches("fn eval_hemisphere_light(").count(),
                1,
                "{name} must share a single eval_hemisphere_light definition"
            );
            assert_eq!(
                src.matches("fn sample_ibl_env(").count(),
                1,
                "{name} must share a single sample_ibl_env definition"
            );
            assert_eq!(
                src.matches("struct SceneLightsUniform").count(),
                1,
                "{name} must contain exactly one SceneLightsUniform"
            );
            assert_eq!(
                src.matches("fn eval_multi_lights(").count(),
                1,
                "{name} must share a single eval_multi_lights definition"
            );
            assert_eq!(
                src.matches("fn eval_wrap_sss(").count(),
                1,
                "{name} must share a single eval_wrap_sss definition"
            );
            assert_eq!(
                src.matches("fn fbm_dissolve_noise(").count(),
                1,
                "{name} must share a single fbm_dissolve_noise definition"
            );
            assert_eq!(
                src.matches("fn eval_fresnel_soft_alpha(").count(),
                1,
                "{name} must share a single eval_fresnel_soft_alpha definition"
            );
        }

        assert!(
            glass.contains("opaque_depth_tex")
                && glass.contains("decode_depth_rgba8")
                && glass.contains("sample_min_opaque_depth")
                && glass.contains("thin_walled"),
            "glass_3d.wgsl must include packed depth rejection and thin_walled support (#35)"
        );

        assert!(
            !PIXEL_2D_WGSL.contains("textureSample(")
                && PIXEL_2D_WGSL.contains("textureSampleLevel("),
            "pixel_2d.wgsl must use textureSampleLevel after non-uniform border return"
        );
    }

    #[test]
    fn body_shaders_do_not_redeclare_shared_uniform_structs_bindings_or_shadow_pcf() {
        for (name, body) in [
            ("mesh_3d.wgsl", MESH_3D_BODY_WGSL),
            ("glass_3d.wgsl", GLASS_3D_BODY_WGSL),
            ("outline_hull.wgsl", OUTLINE_HULL_BODY_WGSL),
            ("shadow_depth.wgsl", SHADOW_DEPTH_BODY_WGSL),
            ("ground_shadow.wgsl", GROUND_SHADOW_BODY_WGSL),
            ("grid.wgsl", GRID_BODY_WGSL),
            ("overlay.wgsl", OVERLAY_BODY_WGSL),
            ("reference_plane.wgsl", REFERENCE_PLANE_BODY_WGSL),
        ] {
            assert!(
                !body.contains("struct CameraUniform"),
                "{name} must not duplicate CameraUniform"
            );
            assert!(
                !body.contains("var<uniform> camera: CameraUniform;"),
                "{name} must not duplicate camera uniform binding"
            );
            assert!(
                !body.contains("struct ShadowMapUniform"),
                "{name} must not duplicate ShadowMapUniform"
            );
            assert!(
                !body.contains("struct MaterialUniform"),
                "{name} must not duplicate MaterialUniform"
            );
            assert!(
                !body.contains("fn sample_shadow_pcf("),
                "{name} must not duplicate sample_shadow_pcf"
            );
            assert!(
                !body.contains("fn eval_hemisphere_light("),
                "{name} must not duplicate eval_hemisphere_light"
            );
            assert!(
                !body.contains("fn sample_ibl_env("),
                "{name} must not duplicate sample_ibl_env"
            );
            assert!(
                !body.contains("struct SceneLightsUniform"),
                "{name} must not duplicate SceneLightsUniform"
            );
            assert!(
                !body.contains("fn eval_multi_lights("),
                "{name} must not duplicate eval_multi_lights"
            );
        }
    }

    #[test]
    fn shadow_map_uniform_layout_matches_wgsl_size_and_alignment() {
        let size = std::mem::size_of::<crate::vertex::ShadowMapUniform>();
        assert_eq!(
            size, 464,
            "ShadowMapUniform must match 464-byte WGSL layout"
        );
        assert_eq!(
            size % 16,
            0,
            "ShadowMapUniform size must be 16-byte aligned"
        );
    }

    #[test]
    fn scene_lights_uniform_layout_matches_wgsl_size_and_alignment() {
        let light_size = std::mem::size_of::<crate::vertex::GpuSceneLight>();
        let uniform_size = std::mem::size_of::<crate::vertex::SceneLightsUniform>();
        assert_eq!(
            light_size, 64,
            "GpuSceneLight must match 64-byte WGSL layout"
        );
        assert_eq!(
            uniform_size, 1040,
            "SceneLightsUniform must match 1040-byte WGSL layout (16 + 16*64)"
        );
        assert_eq!(
            uniform_size % 16,
            0,
            "SceneLightsUniform size must be 16-byte aligned"
        );
    }

    #[test]
    fn structural_clay_shader_bypasses_all_textures_shadows_and_multi_lights() {
        let clay = structural_clay_wgsl();
        assert_eq!(clay.matches("struct CameraUniform").count(), 1);
        assert_eq!(clay.matches("struct GpuModelMatrix").count(), 1);
        assert_eq!(clay.matches("struct InstanceIn").count(), 1);
        assert_eq!(clay.matches("struct ClayUniform").count(), 1);
        assert!(
            !clay.contains("texture_2d")
                && !clay.contains("texture_depth_2d")
                && !clay.contains("sampler")
                && !clay.contains("sample_shadow_pcf")
                && !clay.contains("eval_multi_lights"),
            "structural_clay.wgsl must contain zero texture, sampler, shadow PCF, or multi-light bindings"
        );
    }

    #[test]
    fn model_transform_and_clay_uniform_layouts_match_wgsl() {
        assert_eq!(std::mem::size_of::<crate::vertex::GpuModelMatrix>(), 64);
        assert_eq!(std::mem::size_of::<crate::vertex::InstanceRaw>(), 84);
        assert_eq!(std::mem::size_of::<crate::vertex::ClayUniform>(), 80);
        assert_eq!(std::mem::size_of::<crate::vertex::MaterialUniform>(), 192);
        assert_eq!(std::mem::size_of::<crate::vertex::StudioVertex3D>(), 44);
        assert_eq!(std::mem::size_of::<crate::vertex::StructuralVertex>(), 24);
        assert_eq!(
            std::mem::size_of::<crate::decal_pass::DecalCameraUniform>(),
            240
        );
        assert_eq!(std::mem::size_of::<crate::decal_pass::GpuDecalEntry>(), 192);
        assert_eq!(
            std::mem::size_of::<crate::reference_plane::ReferencePlaneVertex>(),
            24
        );
    }
}
