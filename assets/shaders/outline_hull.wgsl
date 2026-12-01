struct CameraUniform {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
};

struct ShadowMapUniform {
    light_view_proj: mat4x4<f32>,
    bias_params: vec4<f32>,
    npr_params: vec4<f32>,
    fog_color_density: vec4<f32>,
    fog_params: vec4<f32>,
    lookdev_tint: vec4<f32>,
    npr_ink_spec: vec4<f32>,
    lighting_params: vec4<f32>,
    npr_extra: vec4<f32>,
    sky_horizon_outline: vec4<f32>,
    sky_zenith: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> camera: CameraUniform;

@group(1) @binding(0)
var<uniform> shadow_map: ShadowMapUniform;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) palette_uv: vec2<f32>,
    @location(3) ao: f32,
    @location(4) tangent: vec4<f32>,
    @location(5) outline_normal: vec3<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) dist: f32,
    @location(1) world_y: f32,
};

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    let dist = length(camera.camera_pos.xyz - in.position);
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
    let smooth_len = length(in.outline_normal);
    let raw_n = select(in.normal, in.outline_normal, smooth_len > 1e-5);
    let n_len = length(raw_n);
    let n_dir = select(vec3<f32>(0.0), raw_n / max(n_len, 1e-5), n_len > 1e-5);
    let extruded = in.position + n_dir * width;
    out.clip_pos = camera.view_proj * vec4<f32>(extruded, 1.0);
    out.dist = dist;
    out.world_y = extruded.y;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    if (shadow_map.npr_params.y <= 1e-5) {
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
