// Composed by `tessel-render::shaders::outline_hull_wgsl` with:
// `common/camera_uniform.wgsl`, `common/shadow_map_uniform.wgsl`, `common/model_transform.wgsl`.

@group(1) @binding(0)
var<uniform> shadow_map: ShadowMapUniform;

@group(2) @binding(0)
var<storage, read> model_matrices: array<GpuModelMatrix>;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal_ao: vec4<f32>,
    @location(3) outline_normal: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) dist: f32,
    @location(1) world_y: f32,
    @location(2) world_pos: vec3<f32>,
};

@vertex
fn vs_main(in: VertexIn, inst: InstanceIn) -> VertexOut {
    let base_model = model_matrices[inst.model_index].model;
    let world_mat = compose_instance_world_matrix(base_model, inst);
    let world_pos = (world_mat * vec4<f32>(in.position, 1.0)).xyz;

    var out: VertexOut;
    let dist = length(camera.camera_pos.xyz - world_pos);
    let dist_scale = clamp(shadow_map.sky_horizon_outline.w, 0.0, 0.5);
    let is_ortho = abs(camera.view_proj[0][3]) < 1e-6
        && abs(camera.view_proj[1][3]) < 1e-6
        && abs(camera.view_proj[2][3]) < 1e-6;
    // Continuous perspective distance scaling around a 4m reference distance (zero jump at 0.0),
    // bypassed under orthographic projection where screen-space angular size is depth-invariant.
    let persp_ratio = clamp(dist / 4.0, 0.15, 25.0);
    let blend = clamp(dist_scale * 2.0, 0.0, 1.0);
    let scale_factor = select(mix(1.0, persp_ratio, blend), 1.0, is_ortho);
    let width = shadow_map.npr_params.y * scale_factor;
    let smooth_len = length(in.outline_normal.xyz);
    let local_n = select(in.normal_ao.xyz, in.outline_normal.xyz, smooth_len > 1e-5);
    let world_n = transform_world_normal(world_mat, local_n);
    let n_len = length(world_n);
    let n_dir = select(vec3<f32>(0.0), world_n / max(n_len, 1e-5), n_len > 1e-5);
    let extruded = world_pos + n_dir * width;
    out.clip_pos = camera.view_proj * vec4<f32>(extruded, 1.0);
    out.dist = dist;
    out.world_y = extruded.y;
    out.world_pos = extruded;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    if (shadow_map.npr_params.y <= 1e-5) {
        discard;
    }
    if (dot(camera.section_plane.xyz, camera.section_plane.xyz) > 0.25
        && dot(in.world_pos, camera.section_plane.xyz) + camera.section_plane.w < 0.0)
    {
        discard;
    }
    var ink = shadow_map.npr_ink_spec.rgb;
    if (shadow_map.fog_params.x > 0.5) {
        let dist_over = max(in.dist - shadow_map.fog_params.y, 0.0);
        let height_atten = exp(-max(in.world_y, 0.0) * shadow_map.fog_params.z);
        let fog_amount = 1.0 - exp(-dist_over * shadow_map.fog_color_density.w * height_atten);
        ink = mix(ink, shadow_map.fog_color_density.rgb, clamp(fog_amount, 0.0, 1.0));
    }
    return vec4<f32>(ink, 1.0);
}
