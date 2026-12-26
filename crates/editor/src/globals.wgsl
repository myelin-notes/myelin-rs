struct Globals {
    offset: vec2<f32>, px_per_unit: f32, n_max: u32,
    viewport: vec2<f32>, grid_step: f32, grid_minor_alpha: f32,
    grid_line_px: f32, pattern: u32, _p1: f32, _p2: f32,
    grid_color: vec4<f32>,
    linear: vec4<f32>, shift: vec2<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;

// Pixel position to clip space, through the transform of a placed block.
fn to_clip(p: vec2<f32>) -> vec4<f32> {
    let s = mat2x2<f32>(g.linear.xy, g.linear.zw) * p + g.shift;
    return vec4<f32>(s.x / g.viewport.x * 2.0 - 1.0, 1.0 - s.y / g.viewport.y * 2.0, 0.0, 1.0);
}
