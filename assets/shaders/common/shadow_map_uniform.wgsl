struct ShadowMapUniform {
    light_view_proj: mat4x4<f32>,
    /// [normal_bias, depth_bias, shadow_strength, enabled]
    bias_params: vec4<f32>,
    /// [shading_mode (0=PBR, 1=NPR, 2=Silhouette, 3=Luminance), outline_width, ink_rim_strength, paper_grain]
    npr_params: vec4<f32>,
    /// [fog_r, fog_g, fog_b, fog_density]
    fog_color_density: vec4<f32>,
    /// [fog_enabled, fog_start, fog_height_falloff, 0.0]
    fog_params: vec4<f32>,
    /// [key_tint_r, key_tint_g, key_tint_b, ambient_scale]
    lookdev_tint: vec4<f32>,
    /// [ink_r, ink_g, ink_b, specular_strength]
    npr_ink_spec: vec4<f32>,
    /// [fill_intensity, rim_intensity, key_intensity, 0.0]
    lighting_params: vec4<f32>,
    /// [band_low, band_high, paper_grain_scale, ink_rim_power]
    npr_extra: vec4<f32>,
    /// [sky_horizon_r, sky_horizon_g, sky_horizon_b, outline_distance_scale]
    sky_horizon_outline: vec4<f32>,
    /// [sky_zenith_r, sky_zenith_g, sky_zenith_b, shadow_softness]
    sky_zenith: vec4<f32>,
    /// [hemi_sky_r, hemi_sky_g, hemi_sky_b, hemi_intensity]
    hemi_sky: vec4<f32>,
    /// [hemi_ground_r, hemi_ground_g, hemi_ground_b, ibl_intensity_effective]
    hemi_ground_ibl: vec4<f32>,
    /// [ibl_rot_cos, ibl_rot_sin, sky_sun_glow, 0.0]
    ibl_params: vec4<f32>,
    /// Mirrored camera view-projection for the horizontal planar reflection pass (`C2d`)
    planar_view_proj: mat4x4<f32>,
    /// [planar_height, planar_intensity_effective, planar_roughness_cutoff, is_planar_pass (1.0/0.0)] (`C2d`)
    planar_params: vec4<f32>,
    /// [viewport_width, viewport_height, reflection_probe_active (1.0/0.0), reflection_probe_intensity] (`C2d`)
    planar_viewport: vec4<f32>,
};
