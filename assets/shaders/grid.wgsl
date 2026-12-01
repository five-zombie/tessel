struct CameraUniform {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
};

struct GridUniform {
    /// `[color_r, color_g, color_b, opacity]`
    color_opacity: vec4<f32>,
    /// `[spacing, enabled (1.0/0.0), 0.0, 0.0]`
    params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> camera: CameraUniform;

@group(0) @binding(1)
var<uniform> grid_cfg: GridUniform;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let pos = positions[vid];
    var out: VertexOut;
    out.clip_pos = vec4<f32>(pos, 0.0, 1.0);
    out.ndc = pos;
    return out;
}

fn unproject(ndc: vec2<f32>, z: f32) -> vec3<f32> {
    let world = camera.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    return world.xyz / world.w;
}

fn grid_line(coord: vec2<f32>, scale: f32) -> f32 {
    let scaled = coord * scale;
    let deriv = fwidth(scaled);
    let max_deriv = max(deriv.x, deriv.y);
    let nyquist = 1.0 - smoothstep(0.25, 0.85, max_deriv);
    let grid = abs(fract(scaled - 0.5) - 0.5) / max(deriv, vec2<f32>(0.0001));
    let line = min(grid.x, grid.y);
    return (1.0 - min(line, 1.0)) * nyquist;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    if grid_cfg.params.y < 0.5 || grid_cfg.color_opacity.w <= 0.001 {
        discard;
    }
    let near_pt = unproject(in.ndc, 0.0);
    let far_pt = unproject(in.ndc, 1.0);
    let ray_vec = far_pt - near_pt;
    let ray_len = length(ray_vec);
    if ray_len < 1e-4 {
        discard;
    }
    let ray_dir = ray_vec / ray_len;
    if abs(ray_dir.y) < 1e-4 {
        discard;
    }

    let t = -near_pt.y / ray_vec.y;
    if t <= 0.0 || t > 1.0 {
        discard;
    }

    let world_pos = near_pt + t * ray_vec;
    let dist = length(world_pos.xz - camera.camera_pos.xz);
    let cam_scale = max(abs(camera.camera_pos.y), length(camera.camera_pos.xyz) * 0.25);
    let fade_start = max(14.0, cam_scale * 2.5);
    let fade_end = max(48.0, cam_scale * 8.0);
    let fade = 1.0 - smoothstep(fade_start, fade_end, dist);
    if fade <= 0.001 {
        discard;
    }

    let inv_spacing = 1.0 / max(grid_cfg.params.x, 0.05);
    let minor = grid_line(world_pos.xz, inv_spacing) * 0.22;
    let major = grid_line(world_pos.xz, inv_spacing * 0.2) * 0.42;
    let macro_weight = smoothstep(16.0, 48.0, cam_scale) * 0.46;
    let macro_grid = grid_line(world_pos.xz, inv_spacing * 0.05) * macro_weight;

    var color = grid_cfg.color_opacity.rgb;
    var alpha = max(max(minor, major), macro_grid);

    let axis_width = max(fwidth(world_pos.xz), vec2<f32>(0.002)) * 1.4;
    if abs(world_pos.z) < axis_width.y {
        // Linearized X-axis red (sRGB #D1574C -> linear)
        color = vec3<f32>(0.638, 0.095, 0.073);
        alpha = max(alpha, 0.78);
    }
    if abs(world_pos.x) < axis_width.x {
        // Linearized Z-axis blue (sRGB #4D8AD9 -> linear)
        color = vec3<f32>(0.073, 0.254, 0.694);
        alpha = max(alpha, 0.78);
    }

    let final_alpha = alpha * fade * clamp(grid_cfg.color_opacity.w, 0.0, 1.0);
    if final_alpha <= 0.002 {
        discard;
    }

    return vec4<f32>(color, final_alpha);
}
