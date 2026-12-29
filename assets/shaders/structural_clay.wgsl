// Composed by `tessel-render::shaders::structural_clay_wgsl` with:
// `common/camera_uniform.wgsl`, `common/model_transform.wgsl`.
//
// Lightweight `.tesselstudio` Structural Clay pipeline (`A6`, `B4`):
// zero texture lookups, zero shadow PCF, zero multi-light loops, zero glass refraction.

struct ClayUniform {
    /// [clay_r, clay_g, clay_b, ambient_strength] (linear)
    clay_base: vec4<f32>,
    /// [sky_r, sky_g, sky_b, key_strength] (linear hemisphere upper tint)
    sky_key: vec4<f32>,
    /// [ground_r, ground_g, ground_b, rim_strength] (linear hemisphere lower tint)
    ground_rim: vec4<f32>,
    /// [fog_r, fog_g, fog_b, fog_density] (linear V-Fog from StudioRenderConfig)
    fog_color_density: vec4<f32>,
    /// [fog_enabled (1.0/0.0), fog_start_m, fog_height_falloff, 0.0]
    fog_params: vec4<f32>,
};

@group(0) @binding(1)
var<uniform> clay: ClayUniform;

@group(1) @binding(0)
var<storage, read> model_matrices: array<GpuModelMatrix>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal_ao: vec4<f32>,
    @location(2) clay_tint: vec4<f32>,
    @location(3) structural_flags: u32,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) ao: f32,
    @location(3) clay_tint: vec4<f32>,
    @location(4) det_negative: f32,
    @location(5) @interpolate(flat) structural_flags: u32,
};

@vertex
fn vs_main(in: VertexIn, inst: InstanceIn) -> VertexOut {
    let base_model = model_matrices[inst.model_index].model;
    let world_mat = compose_instance_world_matrix(base_model, inst);
    let world_pos = (world_mat * vec4<f32>(in.position, 1.0)).xyz;
    let world_n = transform_world_normal(world_mat, in.normal_ao.xyz);

    var out: VertexOut;
    out.clip_pos = camera.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.normal = world_n;
    out.ao = max(in.normal_ao.w, 0.0);
    out.clay_tint = in.clay_tint * inst.inst_color_tint;
    out.det_negative = world_matrix_det_negative(world_mat);
    out.structural_flags = in.structural_flags;
    return out;
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    if (dot(camera.section_plane.xyz, camera.section_plane.xyz) > 0.25
        && dot(in.world_pos, camera.section_plane.xyz) + camera.section_plane.w < 0.0)
    {
        discard;
    }
    let raw_n_len = length(in.normal);
    let raw_n = select(
        vec3<f32>(0.0, 1.0, 0.0),
        in.normal / max(raw_n_len, 1e-5),
        raw_n_len > 1e-5,
    );
    let eff_front = select(front_facing, !front_facing, in.det_negative > 0.5);
    let n = select(-raw_n, raw_n, eff_front);

    let view_vec = camera.camera_pos.xyz - in.world_pos;
    let cam_dist = length(view_vec);
    let view_dir = view_vec / max(cam_dist, 1e-4);

    let raw_key_len = length(camera.light_dir.xyz);
    let key_dir = select(
        vec3<f32>(0.4, 0.8, 0.4),
        camera.light_dir.xyz / max(raw_key_len, 1e-5),
        raw_key_len > 1e-5,
    );
    let fill_dir = normalize(vec3<f32>(-key_dir.x, 0.35, -key_dir.z));

    let ndl = max(dot(n, key_dir), 0.0);
    let fill = max(dot(n, fill_dir), 0.0) * 0.28;
    let hemi_t = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
    let hemi = mix(clay.ground_rim.rgb, clay.sky_key.rgb, hemi_t) * clay.clay_base.w;
    let ndv = max(dot(n, view_dir), 0.0);
    let rim = pow(1.0 - ndv, 2.5) * clay.ground_rim.w;

    // Subtle matcap-like specular bevel sheen so architectural seams and edge breaks read clearly.
    let h_raw = key_dir + view_dir;
    let h_len = length(h_raw);
    let half_vec = select(n, h_raw / max(h_len, 1e-5), h_len > 1e-5);
    let bevel_spec = pow(max(dot(n, half_vec), 0.0), 18.0) * 0.08;

    let base_clay = clay.clay_base.rgb * in.clay_tint.rgb;
    let ao = clamp(in.ao, 0.15, 1.0);
    var lit = base_clay * (hemi + vec3<f32>(ndl * clay.sky_key.w + fill)) * ao
        + vec3<f32>(bevel_spec + rim);

    // Bit 8 marks transparent dividers / glass geometry rendered structurally without refraction.
    if ((in.structural_flags & 256u) != 0u) {
        let fresnel_edge = pow(1.0 - ndv, 2.0) * 0.18;
        lit = mix(lit, vec3<f32>(0.42, 0.64, 0.78), 0.25) + vec3<f32>(fresnel_edge);
    }

    if (clay.fog_params.x > 0.5) {
        let dist_over = max(cam_dist - clay.fog_params.y, 0.0);
        let height_atten = exp(-max(in.world_pos.y, 0.0) * clay.fog_params.z);
        let fog_amount = 1.0 - exp(-dist_over * clay.fog_color_density.w * height_atten);
        lit = mix(lit, clay.fog_color_density.rgb, clamp(fog_amount, 0.0, 1.0));
    }

    return vec4<f32>(lit, 1.0);
}
