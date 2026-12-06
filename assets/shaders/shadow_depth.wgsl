// Composed by `tessel-render::shaders::shadow_depth_wgsl` with:
// `common/shadow_map_uniform.wgsl`, `common/model_transform.wgsl`.

@group(0) @binding(0)
var<uniform> shadow_map: ShadowMapUniform;

@group(1) @binding(0)
var<storage, read> model_matrices: array<GpuModelMatrix>;

struct VertexIn {
    @location(0) position: vec3<f32>,
};

@vertex
fn vs_main(in: VertexIn, inst: InstanceIn) -> @builtin(position) vec4<f32> {
    let base_model = model_matrices[inst.model_index].model;
    let world_mat = compose_instance_world_matrix(base_model, inst);
    let world_pos = world_mat * vec4<f32>(in.position, 1.0);
    return shadow_map.light_view_proj * world_pos;
}
