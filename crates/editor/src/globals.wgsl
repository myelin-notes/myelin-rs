struct Globals {
    offset: vec2<f32>, px_per_unit: f32, n_max: u32,
    viewport: vec2<f32>, grid_step: f32, grid_minor_alpha: f32,
    grid_line_px: f32, pattern: u32, _p1: f32, _p2: f32,
    grid_color: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;
