@group(0) @binding(1) var<storage, read> palette: array<vec4<f32>>;
@group(1) @binding(0) var<storage, read> points: array<vec2<u32>>;
override full_precision: bool = false;

struct Pt { pos: vec2<f32>, r: f32, color: u32, cont: bool };

fn load(i: u32) -> Pt {
    if (full_precision) {
        let xy = bitcast<vec2<f32>>(points[2u * i]);
        let zw = points[2u * i + 1u];
        return Pt((xy + g.offset) * g.px_per_unit, bitcast<f32>(zw.x) * g.px_per_unit,
                  zw.y & 0xffu, (zw.y & 0x100u) != 0u);
    }
    let w = points[i];
    let world = vec2<f32>(f32(bitcast<i32>(w.x << 10u) >> 10u), f32(bitcast<i32>(w.y << 10u) >> 10u)) * 0.0625;
    return Pt((world + g.offset) * g.px_per_unit, f32(w.x >> 22u) * 0.0625 * g.px_per_unit,
              (w.y >> 22u) & 0xffu, ((w.y >> 30u) & 1u) == 1u);
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
    @location(1) across: f32,   // signed px from the centreline
    @location(2) along: f32,    // px beyond a stroke end (0 on the body)
    @location(3) half_px: f32,  // drawn half-width, >= 0.5
    @location(4) fade: f32,     // < 1 for strokes thinner than 1px
};

const AA: f32 = 1.0;
const TOL_PX: f32 = 0.25;

// Centripetal Catmull-Rom tangent at b, in unit-knot form. Same args → same result in both
// segments sharing b, so neighbouring strips meet exactly.
fn cr_tangent(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> vec2<f32> {
    let da = max(sqrt(distance(a, b)), 1e-3);
    let dc = max(sqrt(distance(b, c)), 1e-3);
    return (b - a) / da - (c - a) / (da + dc) + (c - b) / dc;
}
fn hermite(p1: vec2<f32>, m1: vec2<f32>, p2: vec2<f32>, m2: vec2<f32>, t: f32) -> vec2<f32> {
    let t2 = t * t; let t3 = t2 * t;
    return (2.0*t3 - 3.0*t2 + 1.0) * p1 + (t3 - 2.0*t2 + t) * m1 + (3.0*t2 - 2.0*t3) * p2 + (t3 - t2) * m2;
}
fn hermite_d(p1: vec2<f32>, m1: vec2<f32>, p2: vec2<f32>, m2: vec2<f32>, t: f32) -> vec2<f32> {
    let t2 = t * t;
    return (6.0*t2 - 6.0*t) * p1 + (3.0*t2 - 4.0*t + 1.0) * m1 + (6.0*t - 6.0*t2) * p2 + (3.0*t2 - 2.0*t) * m2;
}
fn hermite1(p1: f32, m1: f32, p2: f32, m2: f32, t: f32) -> f32 {
    let t2 = t * t; let t3 = t2 * t;
    return (2.0*t3 - 3.0*t2 + 1.0) * p1 + (t3 - 2.0*t2 + t) * m1 + (3.0*t2 - 2.0*t3) * p2 + (t3 - t2) * m2;
}
fn dir(v: vec2<f32>, fallback: vec2<f32>) -> vec2<f32> {
    let l = length(v);
    if (l > 1e-6) { return v / l; }
    return fallback;
}

@vertex
fn ink_vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    var out: VsOut;
    let b = load(ii + 1u);
    if (!b.cont) { // ii is its stroke's last point: no segment, emit a degenerate vertex
        out.clip = vec4<f32>(2.0, 2.0, 0.0, 1.0);
        out.color = vec4<f32>(0.0); out.across = 0.0; out.along = 0.0; out.half_px = 0.0; out.fade = 0.0;
        return out;
    }
    let a = load(ii);
    let c = load(ii + 2u);
    var p0 = 2.0 * a.pos - b.pos; var r0 = a.r;
    if (a.cont) { let z = load(ii - 1u); p0 = z.pos; r0 = z.r; }
    var p3 = 2.0 * b.pos - a.pos; var r3 = b.r;
    if (c.cont) { p3 = c.pos; r3 = c.r; }
    let p1 = a.pos; let p2 = b.pos;

    let chord = dir(p2 - p1, vec2<f32>(1.0, 0.0));
    let tu1 = cr_tangent(p0, p1, p2);
    let tu2 = cr_tangent(p1, p2, p3);
    let d1 = sqrt(distance(p1, p2));
    let m1 = tu1 * d1; let m2 = tu2 * d1;

    // Subdivisions: cubic flatness keeps the centreline within TOL_PX; the turn term keeps the outer edge round.
    let b1 = p1 + m1 / 3.0; let b2 = p2 - m2 / 3.0;
    let flatness = max(length(p1 - 2.0 * b1 + b2), length(b1 - 2.0 * b2 + p2));
    let rmax = max(max(a.r, b.r), 0.5) + AA;
    let turn = acos(clamp(dot(dir(tu1, chord), dir(tu2, chord)), -1.0, 1.0));
    let n = clamp(u32(ceil(max(sqrt(0.75 * flatness / TOL_PX), turn * sqrt(rmax * 0.5)))), 1u, g.n_max);

    // Strip pairs: 0 = start cap extension, 1..=n_max+1 = body (t = min(pair-1, n)/n), n_max+2 = end cap extension.
    let pair = vi / 2u;
    let side = select(-1.0, 1.0, (vi & 1u) == 1u);
    var k: u32; var cap = 0.0;
    if (pair == 0u) { k = 0u; if (!a.cont) { cap = -1.0; } }
    else if (pair >= g.n_max + 2u) { k = n; if (!c.cont) { cap = 1.0; } }
    else { k = min(pair - 1u, n); }

    var pos: vec2<f32>; var tan: vec2<f32>; var r: f32;
    if (k == 0u || k == n) {
        let e = k == n;
        pos = select(p1, p2, e);
        tan = dir(cr_tangent(select(p0, p1, e), pos, select(p2, p3, e)), chord);
        r = select(a.r, b.r, e);
    } else {
        let t = f32(k) / f32(n);
        pos = hermite(p1, m1, p2, m2, t);
        tan = dir(hermite_d(p1, m1, p2, m2, t), chord);
        r = max(hermite1(a.r, (b.r - r0) * 0.5, b.r, (r3 - a.r) * 0.5, t), 0.0);
    }
    let half = max(r, 0.5);
    let ext = half + AA;
    let nrm = vec2<f32>(-tan.y, tan.x);
    let s = pos + tan * (cap * ext) + nrm * (side * ext);
    out.clip = vec4<f32>(s.x / g.viewport.x * 2.0 - 1.0, 1.0 - s.y / g.viewport.y * 2.0, 0.0, 1.0);
    out.color = palette[a.color];
    out.across = side * ext;
    out.along = abs(cap) * ext;
    out.half_px = half;
    out.fade = min(r * 2.0, 1.0);
    return out;
}

fn coverage(in: VsOut) -> f32 {
    return clamp(in.half_px + 0.5 - length(vec2<f32>(in.across, in.along)), 0.0, 1.0) * in.fade;
}

@fragment
fn ink_fs(in: VsOut) -> @location(0) vec4<f32> {
    // No discard: keeps tile-based GPUs on the fast path; zero coverage blends to nothing.
    return in.color * coverage(in);
}

// Highlighter batches (see `Renderer::draw_strokes`) never blend over themselves: the cover pass keeps each pixel's
// strongest coverage as 1 - a*q in the target's alpha (Min blend), then the box pass paints with it and resets alpha to 1.
// Relies on the target being opaque before each batch, which the opaque clear and premultiplied-over pipelines keep.
@fragment
fn hl_cover_fs(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.0, 0.0, 0.0, 1.0 - in.color.a * coverage(in));
}

const BOX_SEGMENTS: u32 = 8u;

struct BoxOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
};

// One box per run of segments, starting at each stroke start and every BOX_SEGMENTS-th record. It holds the run's whole
// strip: each segment's curve stays in its Bezier hull, and its radius under the largest Bezier control value.
@vertex
fn hl_box_vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> BoxOut {
    var out: BoxOut;
    out.clip = vec4<f32>(2.0, 2.0, 0.0, 1.0);
    out.color = vec4<f32>(0.0);
    let a = load(ii);
    if ((a.cont && ii % BOX_SEGMENTS != 0u) || !load(ii + 1u).cont) { return out; }
    let next = (ii / BOX_SEGMENTS + 1u) * BOX_SEGMENTS;
    var last = ii + 1u;
    while (last < next && load(last + 1u).cont) { last += 1u; }

    // Bounds along x/y and along/across the run's chord; the smaller box is drawn.
    let axis = dir(load(last).pos - a.pos, vec2<f32>(1.0, 0.0));
    let nrm = vec2<f32>(-axis.y, axis.x);
    var lo = vec4<f32>(1e30);
    var hi = vec4<f32>(-1e30);
    var r = 0.0;
    for (var j = ii; j < last; j += 1u) {
        let p = load(j); let q = load(j + 1u);
        var p0 = 2.0 * p.pos - q.pos; var r0 = p.r;
        if (p.cont) { let z = load(j - 1u); p0 = z.pos; r0 = z.r; }
        let c = load(j + 2u);
        var p3 = 2.0 * q.pos - p.pos; var r3 = q.r;
        if (c.cont) { p3 = c.pos; r3 = c.r; }
        let d1 = sqrt(distance(p.pos, q.pos));
        let hull = array<vec2<f32>, 4>(p.pos, p.pos + cr_tangent(p0, p.pos, q.pos) * d1 / 3.0, q.pos - cr_tangent(p.pos, q.pos, p3) * d1 / 3.0, q.pos);
        for (var k = 0; k < 4; k += 1) {
            let v = vec4<f32>(hull[k], dot(hull[k], axis), dot(hull[k], nrm));
            lo = min(lo, v); hi = max(hi, v);
        }
        r = max(r, max(max(p.r, q.r), max(p.r + (q.r - r0) / 6.0, q.r - (r3 - p.r) / 6.0)));
    }
    let pad = max(r, 0.5) + AA + 0.5;
    let size = hi - lo + 2.0 * pad;
    var u = vec2<f32>(1.0, 0.0); var w = vec2<f32>(0.0, 1.0); var bmin = lo.xy; var bmax = hi.xy;
    if (size.z * size.w < size.x * size.y) { u = axis; w = nrm; bmin = lo.zw; bmax = hi.zw; }
    let t = select(bmin - pad, bmax + pad, vec2<bool>((vi & 1u) == 1u, (vi & 2u) == 2u));
    let s = u * t.x + w * t.y;
    out.clip = vec4<f32>(s.x / g.viewport.x * 2.0 - 1.0, 1.0 - s.y / g.viewport.y * 2.0, 0.0, 1.0);
    out.color = palette[a.color];
    return out;
}

@fragment
fn hl_box_fs(in: BoxOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color.rgb / in.color.a, 1.0);
}

@vertex
fn grid_vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn grid_fs(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dot_phase = select(0.0, 12.0, g.pattern == 1u);
    let cell = (frag.xy / g.px_per_unit - g.offset - dot_phase) / g.grid_step;
    let line = round(cell);
    let dist = abs(cell - line) * g.grid_step * g.px_per_unit;
    let cov = clamp(vec2<f32>(g.grid_line_px * 0.5 + 0.5) - dist, vec2<f32>(0.0), vec2<f32>(1.0));
    let odd = abs(line - 2.0 * floor(line * 0.5));
    let a = cov * mix(vec2<f32>(1.0), vec2<f32>(g.grid_minor_alpha), odd);
    if g.pattern == 1u {
        let circle = clamp(1.5 * g.grid_line_px + 0.5 - length(dist), 0.0, 1.0);
        let alpha = select(1.0, g.grid_minor_alpha, any(odd > vec2<f32>(0.0)));
        return g.grid_color * (circle * alpha);
    }
    if g.pattern == 2u {
        return g.grid_color * a.y;
    }
    return g.grid_color * max(a.x, a.y);
}
