use crate::shape::Shape;

const MIN_POINTS: usize = 8;
const RESAMPLE_N: usize = 64;
const CORNER_ANGLE_DEG: f32 = 45.0;
const CORNER_CLUSTER_WINDOW: usize = 4;
const CLOSED_RATIO: f32 = 0.18;
const CIRCULARITY_MIN: f32 = 0.72;
const ELLIPSE_STRONG: f32 = 0.8;
const RECT_MAX_CIRC: f32 = 0.78;
// A rect fills its box (~1.0), an ellipse only pi/4; circularity overlaps too much to tell them apart.
const RECT_MIN_FILL: f32 = 0.82;
const LINE_DEVIATION_RATIO: f32 = 0.06;
const MIN_LINE_SPAN: f32 = 20.0;
const LINE_HORIZONTAL_SNAP_DEG: f32 = 5.0;

type P = [f32; 2];

fn dist(a: P, b: P) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn path_len(p: &[P]) -> f32 {
    p.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// Even in distance rather than time, so pen speed doesn't bias corner detection.
fn resample(pts: &[P], n: usize) -> Option<Vec<P>> {
    let total = path_len(pts);
    if pts.len() < 2 || total <= 1e-6 {
        return None;
    }
    let mut cum = vec![0.0];
    cum.extend(pts.windows(2).scan(0.0, |acc, w| {
        *acc += dist(w[0], w[1]);
        Some(*acc)
    }));
    let mut seg = 0;
    Some(
        (0..n)
            .map(|k| {
                let target = total * k as f32 / (n - 1) as f32;
                while seg < cum.len() - 2 && cum[seg + 1] < target {
                    seg += 1;
                }
                let span = cum[seg + 1] - cum[seg];
                let t = if span <= 1e-6 { 0.0 } else { (target - cum[seg]) / span };
                let (a, b) = (pts[seg], pts[seg + 1]);
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
            })
            .collect(),
    )
}

fn polygon_area(p: &[P]) -> f32 {
    let n = p.len();
    (0..n).map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1]).sum::<f32>().abs() / 2.0
}

/// Endpoints of the best-fit line's extent and the farthest any point strays from it.
fn line_fit(p: &[P]) -> (f32, P, P) {
    let n = p.len() as f32;
    let (mx, my) = (p.iter().map(|q| q[0]).sum::<f32>() / n, p.iter().map(|q| q[1]).sum::<f32>() / n);
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for q in p {
        let (dx, dy) = (q[0] - mx, q[1] - my);
        sxx += dx * dx;
        syy += dy * dy;
        sxy += dx * dy;
    }
    let theta = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    let (dx, dy) = (theta.cos(), theta.sin());
    let (mut max_dev, mut lo, mut hi) = (0.0f32, (f32::MAX, p[0]), (f32::MIN, p[0]));
    for &q in p {
        let (ox, oy) = (q[0] - mx, q[1] - my);
        max_dev = max_dev.max((-ox * dy + oy * dx).abs());
        let proj = ox * dx + oy * dy;
        if proj < lo.0 {
            lo = (proj, q);
        }
        if proj > hi.0 {
            hi = (proj, q);
        }
    }
    (max_dev, lo.1, hi.1)
}

/// Turns sharper than `CORNER_ANGLE_DEG`, with neighbouring hits merged into one corner.
fn corners(p: &[P], closed: bool) -> Vec<P> {
    let n = p.len();
    let range = if closed { 0..n } else { 1..n - 1 };
    let hits: Vec<usize> = range
        .filter(|&i| {
            let (a, b, c) = (p[(i + n - 1) % n], p[i % n], p[(i + 1) % n]);
            let (v1, v2) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
            let (m1, m2) = (v1[0].hypot(v1[1]), v2[0].hypot(v2[1]));
            if m1 <= 1e-6 || m2 <= 1e-6 {
                return false;
            }
            let cos = ((v1[0] * v2[0] + v1[1] * v2[1]) / (m1 * m2)).clamp(-1.0, 1.0);
            cos.acos().to_degrees() > CORNER_ANGLE_DEG
        })
        .collect();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &i in &hits {
        match groups.last_mut() {
            Some(g) if i - g[g.len() - 1] <= CORNER_CLUSTER_WINDOW => g.push(i),
            _ => groups.push(vec![i]),
        }
    }
    if closed && groups.len() >= 2 && hits.len() >= 2 && n - hits[hits.len() - 1] + hits[0] <= CORNER_CLUSTER_WINDOW {
        groups.pop();
    }
    groups.iter().map(|g| p[g[g.len() / 2]]).collect()
}

/// The shape a hand-drawn stroke was aiming at, with its rect, or `None` when it isn't clearly one.
pub fn recognize(points: &[P]) -> Option<(Shape, [f32; 4])> {
    if points.len() < MIN_POINTS {
        return None;
    }
    let p = resample(points, RESAMPLE_N)?;
    let min = p.iter().fold([f32::MAX; 2], |m, q| [m[0].min(q[0]), m[1].min(q[1])]);
    let max = p.iter().fold([f32::MIN; 2], |m, q| [m[0].max(q[0]), m[1].max(q[1])]);
    let (w, h) = (max[0] - min[0], max[1] - min[1]);
    let long = w.max(h);
    let len = path_len(&p);
    if long <= 1e-6 || len <= 1e-6 {
        return None;
    }
    let close_ratio = dist(p[0], p[p.len() - 1]) / len;
    let closed = close_ratio < CLOSED_RATIO;
    let boxed = [min[0], min[1], w, h];

    let (dev, a, b) = line_fit(&p);
    if !closed && dev / long < LINE_DEVIATION_RATIO && dist(a, b) >= MIN_LINE_SPAN {
        let tilt = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees().abs();
        let (ay, by) = if tilt.min(180.0 - tilt) <= LINE_HORIZONTAL_SNAP_DEG { ([a[1], b[1]].iter().sum::<f32>() / 2.0, [a[1], b[1]].iter().sum::<f32>() / 2.0) } else { (a[1], b[1]) };
        return Shape::fit(&[[a[0], ay], [b[0], by]]);
    }
    if !closed {
        return None;
    }

    let perimeter = len;
    let circ = (4.0 * std::f32::consts::PI * polygon_area(&p) / (perimeter * perimeter)).min(1.0);
    // Drop a duplicated final vertex so the turn at the start corner isn't hidden by a zero-length edge.
    let corner_pts = if dist(p[0], p[p.len() - 1]) < long * 0.02 { &p[..p.len() - 1] } else { &p[..] };
    let found = corners(corner_pts, true);
    let fill = if w * h <= 1e-6 { 0.0 } else { polygon_area(&p) / (w * h) };

    // A hand-drawn square's corners round off before its fill drops near an ellipse's pi/4.
    if fill >= RECT_MIN_FILL {
        return Some((Shape::Rect, boxed));
    }
    if circ > ELLIPSE_STRONG || (circ > CIRCULARITY_MIN && found.len() <= 1) {
        return Some((Shape::Ellipse, boxed));
    }
    if circ < RECT_MAX_CIRC {
        return match found.len() {
            4 => Some((Shape::Rect, boxed)),
            3 => Shape::fit(&found),
            _ => None,
        };
    }
    None
}
