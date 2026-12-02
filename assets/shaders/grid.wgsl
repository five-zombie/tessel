// Composed by `tessel-render::shaders::grid_wgsl` with:
// `common/camera_uniform.wgsl`.

struct GridUniform {
    /// `[color_r, color_g, color_b, opacity]`
    color_opacity: vec4<f32>,
    /// `[spacing, enabled (1.0/0.0), 0.0, 0.0]`
    params: vec4<f32>,
};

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
    let safe_w = select(1.0, world.w, abs(world.w) > 1e-6);
    return world.xyz / safe_w;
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
    // Uniform early-out preserves uniform control flow for all `fwidth` calls below.
    if (grid_cfg.params.y < 0.5 || grid_cfg.color_opacity.w <= 0.001) {
        discard;
    }
    let near_pt = unproject(in.ndc, 0.0);
    let far_pt = unproject(in.ndc, 1.0);
    let ray_vec = far_pt - near_pt;
    let ray_len = length(ray_vec);
    let safe_ray_len = max(ray_len, 1e-4);
    let ray_dir = ray_vec / safe_ray_len;
    let safe_ray_y = select(ray_vec.y, 1.0, abs(ray_vec.y) < 1e-4);
    let t_raw = -near_pt.y / safe_ray_y;
    let valid_hit = ray_len >= 1e-4 && abs(ray_dir.y) >= 1e-4 && t_raw > 0.0 && t_raw <= 1.0;

    // Clamp `t` before computing `world_pos` so helper lanes in a 2x2 quad never feed Inf/NaN into `fwidth`.
    let world_pos = near_pt + clamp(t_raw, 0.0, 1.0) * ray_vec;
    let dist = length(world_pos.xz - camera.camera_pos.xz);
    let cam_scale = max(abs(camera.camera_pos.y), length(camera.camera_pos.xyz) * 0.25);
    let fade_start = max(14.0, cam_scale * 2.5);
    let fade_end = max(48.0, cam_scale * 8.0);
    let fade = 1.0 - smoothstep(fade_start, fade_end, dist);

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
    if (!valid_hit || fade <= 0.001 || final_alpha <= 0.002) {
        discard;
    }

    return vec4<f32>(color, final_alpha);
}
