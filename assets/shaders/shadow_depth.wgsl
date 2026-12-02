// Composed by `tessel-render::shaders::shadow_depth_wgsl` with:
// `common/shadow_map_uniform.wgsl`.

@group(0) @binding(0)
var<uniform> shadow_map: ShadowMapUniform;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) palette_uv: vec2<f32>,
    @location(3) ao: f32,
    @location(4) tangent: vec4<f32>,
};

@vertex
fn vs_main(in: VertexIn) -> @builtin(position) vec4<f32> {
    return shadow_map.light_view_proj * vec4<f32>(in.position, 1.0);
}
