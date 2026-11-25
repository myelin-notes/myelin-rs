//! Stroke data: packed control points, and commit-time simplification.

/// RDP tolerance in world units applied when a stroke is committed.
const COMMIT_TOL: f32 = 0.1;

/// A raw or simplified sample: world x, y and radius.
pub type P3 = [f32; 3];

// shortcut: positions limited to ±131072 world units; move to per-chunk origins if canvases grow larger
pub fn pack(p: P3, color: u8, cont: bool) -> [u32; 2] {
    const LIM: f32 = (1 << 21) as f32;
    let q = |v: f32| ((v * 16.0).round().clamp(-LIM, LIM - 1.0) as i32 as u32) & 0x3f_ffff;
    let r = (p[2] * 16.0).round().clamp(0.0, 1023.0) as u32;
    [q(p[0]) | r << 22, q(p[1]) | (color as u32) << 22 | (cont as u32) << 30]
}

pub fn unpack(w: [u32; 2]) -> (P3, u8, bool) {
    let s = |v: u32| ((v << 10) as i32 >> 10) as f32 / 16.0;
    ([s(w[0]), s(w[1]), (w[0] >> 22) as f32 / 16.0], (w[1] >> 22) as u8, w[1] >> 30 & 1 == 1)
}

/// `p += 0.3 * (raw - p)`; returns the radius for a stroke `width`.
pub fn radius(width: f32, ema: &mut f32, raw: f32) -> f32 {
    *ema += 0.3 * (raw - *ema);
    width * (0.25 + 0.5 * *ema)
}

/// Drops consecutive samples closer than 1/16 unit, keeping the last sample as the endpoint.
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

fn dist_to_segment(p: P3, a: P3, b: P3) -> f32 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let d = [ap[0] - t * ab[0], ap[1] - t * ab[1], ap[2] - t * ab[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Iterative 3-D Ramer–Douglas–Peucker over (x, y, r); always keeps both endpoints.
pub fn rdp(src: &[P3], tol: f32, out: &mut Vec<P3>, scratch: &mut Vec<(usize, usize)>) {
    out.clear();
    if src.len() <= 2 {
        out.extend_from_slice(src);
        return;
    }
    let mut keep = vec![false; src.len()];
    keep[0] = true;
    keep[src.len() - 1] = true;
    scratch.clear();
    scratch.push((0, src.len() - 1));
    while let Some((lo, hi)) = scratch.pop() {
        let (mut far, mut far_d) = (0, 0.0);
        for i in lo + 1..hi {
            let d = dist_to_segment(src[i], src[lo], src[hi]);
            if d > far_d {
                (far, far_d) = (i, d);
            }
        }
        if far_d > tol {
            keep[far] = true;
            scratch.push((lo, far));
            scratch.push((far, hi));
        }
    }
    out.extend(src.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p));
}


/// Commit-time simplification: dedupe, RDP at the commit tolerance, pack with `color`. The result is the stroke's L0 records (the saved blob).
/// Single-point strokes get their point duplicated (the shader needs >= 2). Empty input -> empty Vec.
pub fn simplify(raw: &mut Vec<P3>, color: u8) -> Vec<[u32; 2]> {
    dedupe(raw);
    if raw.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    rdp(raw, COMMIT_TOL, &mut out, &mut Vec::new());
    if out.len() == 1 {
        out.push(out[0]);
    }
    out.iter().enumerate().map(|(i, p)| pack(*p, color, i > 0)).collect()
}
