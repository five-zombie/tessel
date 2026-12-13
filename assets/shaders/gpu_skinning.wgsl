// GPU Compute Linear Blend Skinning pass (`AR3.1`).
//
// Reads immutable rest-pose vertices + 4-bone skin weights and the per-frame bone palette storage
// buffer, then writes packed 44-byte `StudioVertex3D` (11 × u32) and 24-byte `StructuralVertex`
// (6 × u32) directly into persistent GPU vertex buffers without CPU vertex re-upload.

struct GpuRestSkinVertex {
    /// `[local_pos.x, local_pos.y, local_pos.z, ao]`
    pos_ao: vec4<f32>,
    /// `[local_norm.x, local_norm.y, local_norm.z, 0.0]`
    norm_pad: vec4<f32>,
    /// `[local_tangent.x, local_tangent.y, local_tangent.z, handedness]`
    tangent: vec4<f32>,
    /// `[local_outline_norm.x, local_outline_norm.y, local_outline_norm.z, 0.0]`
    outline_pad: vec4<f32>,
    /// `[palette_uv.x, palette_uv.y, surface_uv.x, surface_uv.y]`
    uvs: vec4<f32>,
    /// `[vertex_color_unorm8x4, j0 | (j1 << 16), j2 | (j3 << 16), 0]`
    vcol_joints: vec4<u32>,
    /// `[w0, w1, w2, w3]`
    weights: vec4<f32>,
};

struct GpuSkinMeshUniform {
    node_mat: mat4x4<f32>,
    normal_mat: mat4x4<f32>,
    /// `[vertex_count, bone_count, clay_tint_unorm8x4, structural_flags]`
    skin_info: vec4<u32>,
};

@group(0) @binding(0)
var<storage, read> bone_matrices: array<mat4x4<f32>>;

@group(1) @binding(0)
var<uniform> skin_mesh: GpuSkinMeshUniform;

@group(1) @binding(1)
var<storage, read> rest_vertices: array<GpuRestSkinVertex>;

@group(1) @binding(2)
var<storage, read_write> out_studio_words: array<u32>;

@group(1) @binding(3)
var<storage, read_write> out_structural_words: array<u32>;

fn safe_normalize(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let len_sq = dot(v, v);
    if (len_sq > 1e-10) {
        return v * inverseSqrt(len_sq);
    }
    return fallback;
}

fn deform_vector(
    joints: vec4<u32>,
    weights: vec4<f32>,
    bone_count: u32,
    v: vec3<f32>,
) -> vec3<f32> {
    var acc = vec3<f32>(0.0);
    var w_sum = 0.0;
    if (weights.x > 0.0 && joints.x < bone_count) {
        acc = acc + (bone_matrices[joints.x] * vec4<f32>(v, 0.0)).xyz * weights.x;
        w_sum = w_sum + weights.x;
    }
    if (weights.y > 0.0 && joints.y < bone_count) {
        acc = acc + (bone_matrices[joints.y] * vec4<f32>(v, 0.0)).xyz * weights.y;
        w_sum = w_sum + weights.y;
    }
    if (weights.z > 0.0 && joints.z < bone_count) {
        acc = acc + (bone_matrices[joints.z] * vec4<f32>(v, 0.0)).xyz * weights.z;
        w_sum = w_sum + weights.z;
    }
    if (weights.w > 0.0 && joints.w < bone_count) {
        acc = acc + (bone_matrices[joints.w] * vec4<f32>(v, 0.0)).xyz * weights.w;
        w_sum = w_sum + weights.w;
    }
    if (w_sum <= 1e-6) {
        return v;
    }
    return safe_normalize(acc, v);
}

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let vid = gid.x;
    let vertex_count = skin_mesh.skin_info.x;
    if (vid >= vertex_count) {
        return;
    }
    let bone_count = skin_mesh.skin_info.y;
    let v = rest_vertices[vid];

    // Match CPU `build_lowpoly_studio_vertices`: transform rest local -> node world -> LBS deform.
    let wp = (skin_mesh.node_mat * vec4<f32>(v.pos_ao.xyz, 1.0)).xyz;
    let wn = safe_normalize((skin_mesh.normal_mat * vec4<f32>(v.norm_pad.xyz, 0.0)).xyz, vec3<f32>(0.0, 1.0, 0.0));
    let wt = safe_normalize((skin_mesh.normal_mat * vec4<f32>(v.tangent.xyz, 0.0)).xyz, vec3<f32>(1.0, 0.0, 0.0));
    let won = safe_normalize((skin_mesh.normal_mat * vec4<f32>(v.outline_pad.xyz, 0.0)).xyz, wn);

    let j0 = v.vcol_joints.y & 0xffffu;
    let j1 = (v.vcol_joints.y >> 16u) & 0xffffu;
    let j2 = v.vcol_joints.z & 0xffffu;
    let j3 = (v.vcol_joints.z >> 16u) & 0xffffu;
    let joints = vec4<u32>(j0, j1, j2, j3);
    let weights = v.weights;

    var out_pos = vec3<f32>(0.0);
    var w_sum = 0.0;
    if (weights.x > 0.0 && joints.x < bone_count) {
        out_pos = out_pos + (bone_matrices[joints.x] * vec4<f32>(wp, 1.0)).xyz * weights.x;
        w_sum = w_sum + weights.x;
    }
    if (weights.y > 0.0 && joints.y < bone_count) {
        out_pos = out_pos + (bone_matrices[joints.y] * vec4<f32>(wp, 1.0)).xyz * weights.y;
        w_sum = w_sum + weights.y;
    }
    if (weights.z > 0.0 && joints.z < bone_count) {
        out_pos = out_pos + (bone_matrices[joints.z] * vec4<f32>(wp, 1.0)).xyz * weights.z;
        w_sum = w_sum + weights.z;
    }
    if (weights.w > 0.0 && joints.w < bone_count) {
        out_pos = out_pos + (bone_matrices[joints.w] * vec4<f32>(wp, 1.0)).xyz * weights.w;
        w_sum = w_sum + weights.w;
    }
    if (w_sum <= 1e-6) {
        out_pos = wp;
    } else {
        out_pos = out_pos / w_sum;
    }

    let out_norm = deform_vector(joints, weights, bone_count, wn);
    let out_tan = deform_vector(joints, weights, bone_count, wt);
    let out_outline = deform_vector(joints, weights, bone_count, won);

    let px = bitcast<u32>(out_pos.x);
    let py = bitcast<u32>(out_pos.y);
    let pz = bitcast<u32>(out_pos.z);
    let packed_norm_ao = pack4x8snorm(vec4<f32>(out_norm, clamp(v.pos_ao.w, 0.0, 1.0)));
    let packed_tan = pack4x8snorm(vec4<f32>(out_tan, select(1.0, -1.0, v.tangent.w < 0.0)));
    let packed_outline = pack4x8snorm(vec4<f32>(out_outline, 0.0));

    // Write 44-byte `StudioVertex3D` (11 u32 words).
    let sb = vid * 11u;
    out_studio_words[sb + 0u] = px;
    out_studio_words[sb + 1u] = py;
    out_studio_words[sb + 2u] = pz;
    out_studio_words[sb + 3u] = packed_norm_ao;
    out_studio_words[sb + 4u] = packed_tan;
    out_studio_words[sb + 5u] = packed_outline;
    out_studio_words[sb + 6u] = bitcast<u32>(v.uvs.x);
    out_studio_words[sb + 7u] = bitcast<u32>(v.uvs.y);
    out_studio_words[sb + 8u] = bitcast<u32>(v.uvs.z);
    out_studio_words[sb + 9u] = bitcast<u32>(v.uvs.w);
    out_studio_words[sb + 10u] = v.vcol_joints.x;

    // Write 24-byte `StructuralVertex` (6 u32 words).
    let tb = vid * 6u;
    out_structural_words[tb + 0u] = px;
    out_structural_words[tb + 1u] = py;
    out_structural_words[tb + 2u] = pz;
    out_structural_words[tb + 3u] = packed_norm_ao;
    out_structural_words[tb + 4u] = skin_mesh.skin_info.z;
    out_structural_words[tb + 5u] = skin_mesh.skin_info.w;
}
