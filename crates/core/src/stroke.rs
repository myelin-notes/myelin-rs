pub const COMMIT_TOL: f32 = 0.1;

pub type P3 = [f32; 3];

// shortcut: positions limited to ±131072 world units; move to per-chunk origins if canvases grow larger
// Radius is 10 bits at 1/16 precision.
const RADIUS_STEP: f32 = 1.0 / 16.0;
const MAX_RADIUS: f32 = 1023.0 * RADIUS_STEP;

// Top bit of the colour index marks a translucent highlighter stroke.
pub const HIGHLIGHT: u8 = 0x80;

pub fn is_highlight(color: u8) -> bool {
    color & HIGHLIGHT != 0
}

pub fn palette_index(color: u8) -> u8 {
    color & !HIGHLIGHT
}

pub fn recolor(old: u8, index: u8) -> u8 {
    index | (old & HIGHLIGHT)
}

pub fn pack(p: P3, color: u8, cont: bool) -> [u32; 2] {
    const LIM: f32 = (1 << 21) as f32;
    let q = |v: f32| ((v * 16.0).round().clamp(-LIM, LIM - 1.0) as i32 as u32) & 0x3f_ffff;
    let r = (p[2] / RADIUS_STEP).round().clamp(0.0, 1023.0) as u32;
    [
        q(p[0]) | r << 22,
        q(p[1]) | (color as u32) << 22 | (cont as u32) << 30,
    ]
}

pub fn unpack(w: [u32; 2]) -> (P3, u8, bool) {
    let s = |v: u32| ((v << 10) as i32 >> 10) as f32 / 16.0;
    (
        [s(w[0]), s(w[1]), (w[0] >> 22) as f32 / 16.0],
        (w[1] >> 22) as u8,
        w[1] >> 30 & 1 == 1,
    )
}

/// min x, min y, max x, max y, including point radius.
pub fn bounds(l0: &[[u32; 2]]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for w in l0 {
        let ([x, y, r], ..) = unpack(*w);
        b = [
            b[0].min(x - r),
            b[1].min(y - r),
            b[2].max(x + r),
            b[3].max(y + r),
        ];
    }
    b
}

/// Maps points of a stroke whose bounds are `from` (x, y, w, h) onto `to`: uniform scale about the min corner, then translate; radius scales too.
/// Scale range that keeps every nonzero radius representable after packing.
pub fn scale_range(l0: &[[u32; 2]]) -> [f32; 2] {
    let (lo, hi) = l0
        .iter()
        .map(|w| unpack(*w).0[2])
        .filter(|r| *r > 0.0)
        .fold((f32::MAX, 0.0f32), |(lo, hi), r| (lo.min(r), hi.max(r)));
    if hi == 0.0 {
        [0.0, f32::INFINITY]
    } else {
        [RADIUS_STEP / lo, MAX_RADIUS / hi]
    }
}

pub fn remap(from: [f32; 4], to: [f32; 4]) -> impl Fn(P3) -> P3 {
    let s = if from[2] >= from[3] {
        to[2] / from[2]
    } else {
        to[3] / from[3]
    };
    let s = if s.is_finite() && s > 0.0 { s } else { 1.0 };
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    move |[x, y, r]| {
        if s == 1.0 {
            [x + dx, y + dy, r]
        } else {
            [to[0] + s * (x - from[0]), to[1] + s * (y - from[1]), r * s]
        }
    }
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
        let t = if len2 > 0.0 {
            (((p[0] - ax) * abx + (p[1] - ay) * aby) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (p[0] - (ax + t * abx)).hypot(p[1] - (ay + t * aby)) <= ar + (br - ar) * t + tol
    })
}

// Myelin erases raw pointer samples a few units apart; stored strokes are RDP-simplified, so they're resampled to that spacing first.
const ERASE_SPACING: f32 = 2.0;

/// The runs of a stroke, resampled every `ERASE_SPACING`, whose points lie outside the circle at `c` of radius `r`, widened by each point's own radius.
/// `None` when no point is inside; no runs when all are. A `cont = false` record starts a new run. Runs come back simplified.
pub fn erase_runs(l0: &[[u32; 2]], c: [f32; 2], r: f32) -> Option<Vec<Vec<[u32; 2]>>> {
    let mut runs: Vec<(Vec<P3>, u8)> = Vec::new();
    let (mut open, mut erased) = (false, false);
    let mut visit = |p: P3, color: u8, cont: bool| {
        if (p[0] - c[0]).hypot(p[1] - c[1]) <= r + p[2] {
            (open, erased) = (false, true);
            return;
        }
        if !cont || !open {
            runs.push((Vec::new(), color));
            open = true;
        }
        runs.last_mut().unwrap().0.push(p);
    };
    for (i, w) in l0.iter().enumerate() {
        let (p, color, cont) = unpack(*w);
        if i > 0 && cont {
            let a = unpack(l0[i - 1]).0;
            let steps = ((p[0] - a[0]).hypot(p[1] - a[1]) / ERASE_SPACING)
                .ceil()
                .max(1.0) as u32;
            for k in 1..steps {
                let t = k as f32 / steps as f32;
                visit(
                    std::array::from_fn(|j| a[j] + (p[j] - a[j]) * t),
                    color,
                    true,
                );
            }
        }
        visit(p, color, cont);
    }
    if !erased {
        return None;
    }
    let (mut out, mut scratch) = (Vec::new(), Vec::new());
    Some(
        runs.into_iter()
            .map(|(pts, color)| {
                rdp(&pts, COMMIT_TOL, &mut out, &mut scratch);
                pack_stroke(&out, color)
            })
            .collect(),
    )
}

pub fn radius(width: f32, ema: &mut f32, raw: f32) -> f32 {
    *ema += 0.3 * (raw - *ema);
    width * (0.25 + 0.5 * *ema)
}

pub fn dedupe(pts: &mut Vec<P3>) {
    let mut n = 0;
    for i in 0..pts.len() {
        if n == 0 || (pts[i][0] - pts[n - 1][0]).hypot(pts[i][1] - pts[n - 1][1]) >= 1.0 / 16.0
        {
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
            let t = if len2 > 0.0 {
                ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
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
    pts.iter()
        .chain(dup.as_ref())
        .enumerate()
        .map(|(i, p)| pack(*p, color, i > 0))
        .collect()
}

/// Like `pack_stroke` with explicit connected-to-previous flags; the first flag is ignored.
pub fn pack_dashed(pts: &[(P3, bool)], color: u8) -> Vec<[u32; 2]> {
    let dup = (pts.len() == 1).then(|| (pts[0].0, true));
    pts.iter()
        .chain(dup.as_ref())
        .map(|(p, cont)| pack(*p, color, *cont))
        .collect()
}

/// Geometry on/off lengths for a pen of diameter `size`: the TS pattern (size*2+8, size*2.5+6) minus the round caps (size) that each dash gains.
pub fn dash_pattern(size: f32) -> (f32, f32) {
    (size + 8.0, size * 3.5 + 6.0)
}

/// Splits the polyline into dashes by arclength; each dash starts with `cont = false`.
pub fn dash(pts: &[P3], on: f32, off: f32) -> Vec<(P3, bool)> {
    let (on, off) = (on.max(1e-3), off.max(0.0));
    let Some(&first) = pts.first() else {
        return Vec::new();
    };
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
