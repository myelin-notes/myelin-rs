pub const COMMIT_TOL: f32 = 0.1;

pub type P3 = [f32; 3];

// shortcut: positions limited to ±131072 world units; move to per-chunk origins if canvases grow larger
// Radius is 10 bits at 1/16 precision.
const RADIUS_STEP: f32 = 1.0 / 16.0;
const MAX_RADIUS: f32 = 1023.0 * RADIUS_STEP;

pub fn pack(p: P3, color: u8, cont: bool) -> [u32; 2] {
    const LIM: f32 = (1 << 21) as f32;
    let q = |v: f32| ((v * 16.0).round().clamp(-LIM, LIM - 1.0) as i32 as u32) & 0x3f_ffff;
    let r = (p[2] / RADIUS_STEP).round().clamp(0.0, 1023.0) as u32;
    [q(p[0]) | r << 22, q(p[1]) | (color as u32) << 22 | (cont as u32) << 30]
}

pub fn unpack(w: [u32; 2]) -> (P3, u8, bool) {
    let s = |v: u32| ((v << 10) as i32 >> 10) as f32 / 16.0;
    ([s(w[0]), s(w[1]), (w[0] >> 22) as f32 / 16.0], (w[1] >> 22) as u8, w[1] >> 30 & 1 == 1)
}

/// min x, min y, max x, max y, including point radius.
pub fn bounds(l0: &[[u32; 2]]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for w in l0 {
        let ([x, y, r], ..) = unpack(*w);
        b = [b[0].min(x - r), b[1].min(y - r), b[2].max(x + r), b[3].max(y + r)];
    }
    b
}

/// Maps points of a stroke whose bounds are `from` (x, y, w, h) onto `to`: uniform scale about the min corner, then translate; radius scales too.
/// Scale range that keeps every nonzero radius representable after packing.
pub fn scale_range(l0: &[[u32; 2]]) -> [f32; 2] {
    let (lo, hi) = l0.iter().map(|w| unpack(*w).0[2]).filter(|r| *r > 0.0).fold((f32::MAX, 0.0f32), |(lo, hi), r| (lo.min(r), hi.max(r)));
    if hi == 0.0 { [0.0, f32::INFINITY] } else { [RADIUS_STEP / lo, MAX_RADIUS / hi] }
}

pub fn remap(from: [f32; 4], to: [f32; 4]) -> impl Fn(P3) -> P3 {
    let s = if from[2] >= from[3] { to[2] / from[2] } else { to[3] / from[3] };
    let s = if s.is_finite() && s > 0.0 { s } else { 1.0 };
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    move |[x, y, r]| if s == 1.0 { [x + dx, y + dy, r] } else { [to[0] + s * (x - from[0]), to[1] + s * (y - from[1]), r * s] }
}

/// Whether `p` is within `tol` of the stroke's body (polyline with linearly interpolated radius).
pub fn hits(l0: &[[u32; 2]], p: [f32; 2], tol: f32) -> bool {
    l0.windows(2).any(|w| {
        if !unpack(w[1]).2 {
            return false;
        }
        let ([ax, ay, ar], ..) = unpack(w[0]);
        let ([bx, by, br], ..) = unpack(w[1]);
        let (abx, aby) = (bx - ax, by - ay);
        let len2 = abx * abx + aby * aby;
        let t = if len2 > 0.0 { (((p[0] - ax) * abx + (p[1] - ay) * aby) / len2).clamp(0.0, 1.0) } else { 0.0 };
        (p[0] - (ax + t * abx)).hypot(p[1] - (ay + t * aby)) <= ar + (br - ar) * t + tol
    })
}

pub fn radius(width: f32, ema: &mut f32, raw: f32) -> f32 {
    *ema += 0.3 * (raw - *ema);
    width * (0.25 + 0.5 * *ema)
}

pub fn dedupe(pts: &mut Vec<P3>) {
    let mut n = 0;
    for i in 0..pts.len() {
        if n == 0 || (pts[i][0] - pts[n - 1][0]).hypot(pts[i][1] - pts[n - 1][1]) >= 1.0 / 16.0 {
            pts[n] = pts[i];
            n += 1;
        }
    }
    if n > 1 && pts.last() != Some(&pts[n - 1]) {
        pts[n - 1] = *pts.last().unwrap();
    }
    pts.truncate(n);
}

// Squared distances skip a sqrt per point; left-first DFS emits kept points in order.
pub fn rdp(src: &[P3], tol: f32, out: &mut Vec<P3>, scratch: &mut Vec<(usize, usize)>) {
    out.clear();
    if src.len() <= 2 {
        out.extend_from_slice(src);
        return;
    }
    scratch.clear();
    scratch.push((0, src.len() - 1));
    while let Some((lo, hi)) = scratch.pop() {
        let (a, b) = (src[lo], src[hi]);
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
        let (mut far, mut far_d2) = (0, 0.0);
        for (i, p) in src.iter().enumerate().take(hi).skip(lo + 1) {
            let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
            let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let d = [ap[0] - t * ab[0], ap[1] - t * ab[1], ap[2] - t * ab[2]];
            let d2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
            if d2 > far_d2 {
                (far, far_d2) = (i, d2);
            }
        }
        if far_d2 > tol * tol {
            scratch.push((far, hi));
            scratch.push((lo, far));
        } else {
            out.push(a);
        }
    }
    out.push(src[src.len() - 1]);
}

/// Single-point strokes get their point duplicated: the shader needs at least two.
pub fn pack_stroke(pts: &[P3], color: u8) -> Vec<[u32; 2]> {
    let dup = (pts.len() == 1).then(|| pts[0]);
    pts.iter().chain(dup.as_ref()).enumerate().map(|(i, p)| pack(*p, color, i > 0)).collect()
}

/// Like `pack_stroke` with explicit connected-to-previous flags; the first flag is ignored.
pub fn pack_dashed(pts: &[(P3, bool)], color: u8) -> Vec<[u32; 2]> {
    let dup = (pts.len() == 1).then(|| (pts[0].0, true));
    pts.iter().chain(dup.as_ref()).map(|(p, cont)| pack(*p, color, *cont)).collect()
}

/// Geometry on/off lengths for a pen of diameter `size`: the TS pattern (size*2+8, size*2.5+6) minus the round caps (size) that each dash gains.
pub fn dash_pattern(size: f32) -> (f32, f32) {
    (size + 8.0, size * 3.5 + 6.0)
}

/// Splits the polyline into dashes by arclength; each dash starts with `cont = false`.
pub fn dash(pts: &[P3], on: f32, off: f32) -> Vec<(P3, bool)> {
    let (on, off) = (on.max(1e-3), off.max(0.0));
    let Some(&first) = pts.first() else { return Vec::new() };
    let mut out = vec![(first, false)];
    let (mut drawing, mut left) = (true, on);
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let mut d = 0.0;
        while len - d > left {
            d += left;
            let t = d / len;
            out.push((std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t), drawing));
            drawing = !drawing;
            left = if drawing { on } else { off };
        }
        left -= len - d;
        if drawing {
            out.push((b, true));
        }
    }
    out
}

pub fn simplify(raw: &mut Vec<P3>, color: u8) -> Vec<[u32; 2]> {
    dedupe(raw);
    let mut out = Vec::new();
    rdp(raw, COMMIT_TOL, &mut out, &mut Vec::new());
    pack_stroke(&out, color)
}

pub const STROKE_WIDTH: f32 = 3.0;
const SETTLE_PX: f32 = 8.0;
const WINDOW_MAX: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    pub width: f32,
    /// Off behaves as constant pressure 0.5.
    pub pressure: bool,
    // Streamline length in screen px (0 = raw); an EMA over path length, since a per-event lerp vanishes on a 1000 Hz mouse.
    pub streamline_px: f32,
}

impl Default for Pen {
    fn default() -> Self {
        Self { width: STROKE_WIDTH, pressure: true, streamline_px: 3.0 }
    }
}

pub struct StrokeBuilder {
    pen: Pen,
    settled: Vec<P3>,
    window: Vec<P3>,
    simp: Vec<P3>,
    scratch: Vec<(usize, usize)>,
    tail: Vec<P3>,
    ema: f32,
    input: [f32; 2],
    tail_input: [f32; 2],
}

impl StrokeBuilder {
    pub fn new(pen: Pen, pressure: f32) -> Self {
        Self {
            pen,
            settled: Vec::new(),
            window: Vec::new(),
            simp: Vec::new(),
            scratch: Vec::new(),
            tail: Vec::new(),
            ema: if pen.pressure { pressure } else { 0.5 },
            input: [0.0; 2],
            tail_input: [0.0; 2],
        }
    }

    pub fn point(&mut self, world: [f32; 2], pressure: f32, zoom: f32, predicted: bool) {
        let (prev, prev_in) = match self.tail.last() {
            Some(t) if predicted => (Some(t), self.tail_input),
            _ => (self.window.last(), self.input),
        };
        let step = (world[0] - prev_in[0]).hypot(world[1] - prev_in[1]) * zoom;
        let t = 1.0 - (-step / self.pen.streamline_px.max(1e-6)).exp();
        let p = prev.map_or(world, |p| [p[0] + (world[0] - p[0]) * t, p[1] + (world[1] - p[1]) * t]);
        let mut ema = self.ema;
        let r = radius(self.pen.width, &mut ema, if self.pen.pressure { pressure } else { 0.5 });
        if predicted {
            self.tail_input = world;
            self.tail.push([p[0], p[1], r]);
        } else {
            self.ema = ema;
            self.input = world;
            self.tail.clear();
            self.push([p[0], p[1], r]);
            self.settle(zoom);
        }
    }

    pub fn points(&self) -> impl Iterator<Item = &P3> {
        self.settled.iter().chain(self.simp.get(1..).unwrap_or(&[])).chain(&self.tail)
    }

    pub fn finish(mut self) -> Vec<P3> {
        // Streamline lags behind the pointer; land the stroke where the input actually ended.
        if let Some(&[.., r]) = self.window.last() {
            self.push([self.input[0], self.input[1], r]);
        }
        let mut pts = self.settled;
        pts.extend_from_slice(self.simp.get(1..).unwrap_or(&[]));
        pts
    }

    fn resimplify(&mut self) {
        rdp(&self.window, COMMIT_TOL, &mut self.simp, &mut self.scratch);
    }

    // The anchor (window[0]) must stay equal to settled.last().
    fn push(&mut self, p: P3) {
        let n = self.window.len();
        match self.window.last_mut() {
            None => {
                self.settled.push(p);
                self.window.push(p);
                self.simp.push(p);
                return;
            }
            Some(l) if n > 1 && (p[0] - l[0]).hypot(p[1] - l[1]) < 1.0 / 16.0 => *l = p,
            Some(_) => self.window.push(p),
        }
        self.resimplify();
    }

    fn settle_to(&mut self, k: usize) {
        self.settled.extend_from_slice(&self.simp[1..=k]);
        // rdp keeps copies of window points in order, so the first match is the kept one.
        let at = self.window.iter().skip(1).position(|w| *w == self.simp[k]).map_or(0, |i| i + 1);
        self.window.drain(..at);
        self.resimplify();
    }

    fn settle(&mut self, zoom: f32) {
        let p = *self.window.last().unwrap();
        let far = |q: &P3| (q[0] - p[0]).hypot(q[1] - p[1]) * zoom > SETTLE_PX;
        if let Some(k) = (1..self.simp.len() - 1).rev().find(|&k| far(&self.simp[k])) {
            self.settle_to(k);
        }
        if self.window.len() > WINDOW_MAX {
            // A straight run keeps no interior point; freeze one anyway so the window stays bounded.
            if self.simp.len() == 2 {
                self.simp.insert(1, self.window[self.window.len() - 2]);
            }
            self.settle_to(self.simp.len() - 2);
        }
    }
}
