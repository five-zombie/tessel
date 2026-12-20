/// 64-byte local-to-world model matrix stored in the GPU `ModelMatrix` storage buffer (`O2`).
struct GpuModelMatrix {
    model: mat4x4<f32>,
};

/// Per-instance GPU transform, color tint, and storage-buffer model index (`B5`, slot 1).
struct InstanceIn {
    @location(7) inst_col0: vec4<f32>,
    @location(8) inst_col1: vec4<f32>,
    @location(9) inst_col2: vec4<f32>,
    @location(10) inst_col3: vec4<f32>,
    @location(11) inst_color_tint: vec4<f32>,
    @location(12) model_index: u32,
};

fn compose_instance_world_matrix(base_model: mat4x4<f32>, inst: InstanceIn) -> mat4x4<f32> {
    let inst_mat = mat4x4<f32>(
        inst.inst_col0,
        inst.inst_col1,
        inst.inst_col2,
        inst.inst_col3,
    );
    return base_model * inst_mat;
}

/// Transforms a local-space normal to world space using the exact 3x3 cofactor (inverse-transpose
/// scaled by sign(det)), preserving perpendicularity under arbitrary non-uniform scaling.
fn transform_world_normal(world_mat: mat4x4<f32>, local_n: vec3<f32>) -> vec3<f32> {
    let c0 = world_mat[0].xyz;
    let c1 = world_mat[1].xyz;
    let c2 = world_mat[2].xyz;
    let cof0 = cross(c1, c2);
    let cof1 = cross(c2, c0);
    let cof2 = cross(c0, c1);
    let det = dot(c0, cof0);
    if (abs(det) <= 1e-8) {
        return local_n;
    }
    let sgn = select(-1.0, 1.0, det >= 0.0);
    let wn = (cof0 * local_n.x + cof1 * local_n.y + cof2 * local_n.z) * sgn;
    let wn_len = length(wn);
    return select(local_n, wn / max(wn_len, 1e-5), wn_len > 1e-5);
}

/// Transforms a local-space tangent vector to world space via the upper 3x3 linear basis.
fn transform_world_tangent(world_mat: mat4x4<f32>, local_t: vec3<f32>) -> vec3<f32> {
    let wt = (world_mat * vec4<f32>(local_t, 0.0)).xyz;
    let wt_len = length(wt);
    return select(vec3<f32>(1.0, 0.0, 0.0), wt / max(wt_len, 1e-5), wt_len > 1e-5);
}

/// Returns `1.0` when `world_mat` has negative determinant (mirrored/reflected winding), else `0.0`.
fn world_matrix_det_negative(world_mat: mat4x4<f32>) -> f32 {
    let c0 = world_mat[0].xyz;
    let c1 = world_mat[1].xyz;
    let c2 = world_mat[2].xyz;
    let det = dot(c0, cross(c1, c2));
    return select(0.0, 1.0, det < 0.0);
}

/// Evaluates an orthonormal Right-Handed `[right, up, fwd]` camera-facing basis for billboard cards (`D2b`).
/// `bb_mode`: `1.0` = Cylindrical (upright Y-axis), `2.0` = Spherical (full 3D camera-facing).
fn eval_billboard_basis(bb_mode: f32, pivot: vec3<f32>, cam_pos: vec3<f32>) -> mat3x3<f32> {
    let to_cam = cam_pos - pivot;
    if (bb_mode > 1.5) {
        let tc_len = length(to_cam);
        let fwd = select(vec3<f32>(0.0, 0.0, 1.0), to_cam / max(tc_len, 1e-5), tc_len > 1e-5);
        let ref_up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), abs(fwd.y) > 0.99);
        let right = normalize(cross(ref_up, fwd));
        let up = cross(fwd, right);
        return mat3x3<f32>(right, up, fwd);
    }
    let horiz = vec3<f32>(to_cam.x, 0.0, to_cam.z);
    let h_len = length(horiz);
    let fwd = select(vec3<f32>(0.0, 0.0, 1.0), horiz / max(h_len, 1e-5), h_len > 1e-5);
    let up = vec3<f32>(0.0, 1.0, 0.0);
    let right = normalize(cross(up, fwd));
    return mat3x3<f32>(right, up, fwd);
}
