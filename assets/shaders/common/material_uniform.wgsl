struct MaterialUniform {
    /// [metallic, roughness, receive_shadow, alpha_cutoff]
    pbr: vec4<f32>,
    /// [emissive_r, emissive_g, emissive_b, unlit_flag]
    emissive: vec4<f32>,
    /// [matcap_strength, has_face_sdf, has_hatching, hatching_scale]
    npr_slots: vec4<f32>,
    /// [light_x, light_y, light_z, has_face_sdf_light_override]
    face_sdf_light: vec4<f32>,
    /// [emissive_intensity, use_palette_mat_lut, transmission, ior]
    hdr_flags: vec4<f32>,
    /// Per-node [tint_r, tint_g, tint_b, roughness_offset]
    node_override: vec4<f32>,
    /// Wrap/SSS [sss_tint_r, sss_tint_g, sss_tint_b, wrap_sss_strength] (`C2b`)
    sss_params: vec4<f32>,
    /// Fresnel soft-edge & dissolve [fresnel_fade_power, dissolve_noise_scale, dissolve_threshold, has_c2b_override] (`C2b`)
    dissolve_params: vec4<f32>,
    /// Triplanar mapping [triplanar_scale (0=off), triplanar_sharpness, has_custom_albedo, has_custom_normal] (`C3a`, `AR3.3`)
    triplanar_params: vec4<f32>,
    /// Camera-facing billboard mode & triplanar space [billboard_mode (0=none, 1=cylindrical, 2=spherical), triplanar_local_space (0=world, 1=local), 0, 0] (`D2b`, `AR3.3`)
    billboard_params: vec4<f32>,
    /// Baked GI lightmap [has_lightmap (1/0), lightmap_intensity, is_hdr_lightmap (1/0), lightmap_hdr_range] (`D2d`, `AR3.3`)
    lightmap_params: vec4<f32>,
    /// Emissive dissolve burn-edge [linear_r * intensity, linear_g * intensity, linear_b * intensity, edge_width] (`AR3.2`)
    dissolve_edge_params: vec4<f32>,
};
