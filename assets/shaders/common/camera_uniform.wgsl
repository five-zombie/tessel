struct CameraUniform {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    /// World-space architectural section clipping plane `[nx, ny, nz, -dot(origin, normal)]` (`TS7`).
    /// Zero normal (`dot(xyz, xyz) <= 0.25`) disables clipping.
    section_plane: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> camera: CameraUniform;
