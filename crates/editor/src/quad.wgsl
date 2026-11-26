struct Globals {
    offset: vec2<f32>, px_per_unit: f32, n_max: u32,
    viewport: vec2<f32>, grid_step: f32, grid_minor_alpha: f32,
    grid_line_px: f32, _p0: f32, _p1: f32, _p2: f32,
    grid_color: vec4<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct QuadOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) tint: vec4<f32>,
};

@vertex
fn quad_vs(@builtin(vertex_index) vi: u32, @location(0) rect: vec4<f32>, @location(1) uv: vec4<f32>,
           @location(2) tint: vec4<f32>) -> QuadOut {
    let c = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let s = (rect.xy + c * rect.zw + g.offset) * g.px_per_unit;
    var out: QuadOut;
    out.clip = vec4<f32>(s.x / g.viewport.x * 2.0 - 1.0, 1.0 - s.y / g.viewport.y * 2.0, 0.0, 1.0);
    out.uv = mix(uv.xy, uv.zw, c);
    out.tint = tint;
    return out;
}

@fragment
fn quad_fs(in: QuadOut) -> @location(0) vec4<f32> {
    return textureSample(tex, samp, in.uv) * in.tint;
}
