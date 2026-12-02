struct PixelViewUniform {
    viewport_size: vec2<f32>,
    canvas_size: vec2<f32>,
    pan: vec2<f32>,
    zoom: f32,
    show_grid: f32,
    pixels_per_point: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0)
var<uniform> view: PixelViewUniform;

@group(0) @binding(1)
var canvas_tex: texture_2d<f32>;

@group(0) @binding(2)
var canvas_sampler: sampler;

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) screen_uv: vec2<f32>,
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
    // Map NDC [-1, 1] to top-left screen UV [0, 1]
    out.screen_uv = vec2<f32>(pos.x * 0.5 + 0.5, 0.5 - pos.y * 0.5);
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let screen_px = in.screen_uv * view.viewport_size;
    let center = view.viewport_size * 0.5 + view.pan;
    let ppp = max(view.pixels_per_point, 0.5);
    let z = max(view.zoom, 0.01 * ppp);
    let logical_zoom = z / ppp;
    let canvas_px = (screen_px - center) / z + view.canvas_size * 0.5;

    if canvas_px.x < 0.0 || canvas_px.y < 0.0 || canvas_px.x >= view.canvas_size.x || canvas_px.y >= view.canvas_size.y {
        // Subtle 1.5 logical-px amber-tinted frame border around canvas
        let outside_x = max(-canvas_px.x, canvas_px.x - view.canvas_size.x) * z;
        let outside_y = max(-canvas_px.y, canvas_px.y - view.canvas_size.y) * z;
        let border_dist = max(outside_x, outside_y);
        if border_dist <= 1.5 * ppp {
            return vec4<f32>(0.33, 0.26, 0.22, 1.0);
        }
        discard;
    }

    let cell = floor(canvas_px);
    let checker_cell = select(floor(screen_px / (8.0 * ppp)), cell, logical_zoom >= 2.0);
    let checker = ((i32(checker_cell.x) + i32(checker_cell.y)) & 1) == 0;
    let bg = select(vec3<f32>(0.09, 0.10, 0.13), vec3<f32>(0.13, 0.14, 0.18), checker);

    let tex_uv = clamp((cell + vec2<f32>(0.5, 0.5)) / max(view.canvas_size, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
    let sampled = textureSampleLevel(canvas_tex, canvas_sampler, tex_uv, 0.0);
    var color = mix(bg, sampled.rgb, sampled.a);

    if view.show_grid > 0.5 && logical_zoom >= 6.0 {
        let frac_px = fract(canvas_px);
        let edge_px = ppp / z;
        if frac_px.x < edge_px || frac_px.y < edge_px {
            color = mix(color, vec3<f32>(0.33, 0.26, 0.22), 0.35);
        }
    }

    return vec4<f32>(color, 1.0);
}
