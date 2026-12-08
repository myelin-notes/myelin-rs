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

@fragment
fn glyph_fs(in: QuadOut) -> @location(0) vec4<f32> {
    return in.tint * textureSample(tex, samp, in.uv).r;
}

struct RoundOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) p: vec2<f32>,
    @location(1) @interpolate(flat) tint: vec4<f32>,
    // Half size, corner radius, sigma (zero: a plain rounded rect).
    @location(2) @interpolate(flat) shape: vec4<f32>,
};

@vertex
fn round_vs(@builtin(vertex_index) vi: u32, @location(0) rect: vec4<f32>, @location(1) shape: vec4<f32>,
            @location(2) tint: vec4<f32>) -> RoundOut {
    let c = vec2<f32>(f32(vi & 1u), f32(vi >> 1u));
    let s = (rect.xy + c * rect.zw + g.offset) * g.px_per_unit;
    var out: RoundOut;
    out.clip = vec4<f32>(s.x / g.viewport.x * 2.0 - 1.0, 1.0 - s.y / g.viewport.y * 2.0, 0.0, 1.0);
    out.p = (c - 0.5) * rect.zw;
    out.tint = tint;
    out.shape = shape;
    return out;
}

fn sdf(p: vec2<f32>, hs: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - hs + r;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn erf2(x: vec2<f32>) -> vec2<f32> {
    let s = sign(x);
    let a = abs(x);
    var y = 1.0 + (0.278393 + (0.230389 + 0.078108 * (a * a)) * a) * a;
    y *= y;
    return s - s / (y * y);
}

// Evan Wallace's rounded-box shadow: exact Gaussian along x, four samples along y.
fn shadow_x(x: f32, y: f32, sigma: f32, r: f32, hs: vec2<f32>) -> f32 {
    let d = min(hs.y - r - abs(y), 0.0);
    let c = hs.x - r + sqrt(max(0.0, r * r - d * d));
    let i = 0.5 + 0.5 * erf2((x + vec2<f32>(-c, c)) * (sqrt(0.5) / sigma));
    return i.y - i.x;
}

fn shadow(p: vec2<f32>, hs: vec2<f32>, r: f32, sigma: f32) -> f32 {
    let lo = p.y - hs.y;
    let hi = p.y + hs.y;
    let start = clamp(-3.0 * sigma, lo, hi);
    let stop = clamp(3.0 * sigma, lo, hi);
    let dy = (stop - start) / 4.0;
    var y = start + dy * 0.5;
    var v = 0.0;
    for (var i = 0; i < 4; i++) {
        let w = exp(-(y * y) / (2.0 * sigma * sigma)) / (2.5066283 * sigma);
        v += shadow_x(p.x, p.y - y, sigma, r, hs) * w * dy;
        y += dy;
    }
    return v;
}

@fragment
fn round_fs(in: RoundOut) -> @location(0) vec4<f32> {
    let hs = in.shape.xy;
    let r = in.shape.z;
    let sigma = in.shape.w;
    var a: f32;
    if sigma > 0.0 {
        a = shadow(in.p, hs, r, sigma);
    } else {
        a = clamp(0.5 - sdf(in.p, hs, r) * g.px_per_unit, 0.0, 1.0);
    }
    return in.tint * a;
}

struct FillOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn fill_vs(@location(0) pos: vec2<f32>, @location(1) color: vec4<f32>) -> FillOut {
    let s = (pos + g.offset) * g.px_per_unit;
    var out: FillOut;
    out.clip = vec4<f32>(s.x / g.viewport.x * 2.0 - 1.0, 1.0 - s.y / g.viewport.y * 2.0, 0.0, 1.0);
    out.color = color;
    return out;
}

@fragment
fn fill_fs(in: FillOut) -> @location(0) vec4<f32> {
    return in.color;
}
