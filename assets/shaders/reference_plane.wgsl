// Composed by `tessel-render::shaders::reference_plane_wgsl` with:
// `common/camera_uniform.wgsl`.

@group(1) @binding(0)
var plane_tex: texture_2d<f32>;

@group(1) @binding(1)
var plane_sampler: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) opacity: f32,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
};

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = camera.view_proj * vec4<f32>(in.position, 1.0);
    out.uv = in.uv;
    out.opacity = in.opacity;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let texel = textureSampleLevel(plane_tex, plane_sampler, in.uv, 0.0);
    let alpha = texel.a * clamp(in.opacity, 0.0, 1.0);
    if (alpha <= 0.001) {
        discard;
    }
    return vec4<f32>(texel.rgb, alpha);
}
