use crate::shape::Shape;

const MIN_POINTS: usize = 8;
const RESAMPLE_N: usize = 64;
const CORNER_ANGLE_DEG: f32 = 45.0;
const CORNER_CLUSTER_WINDOW: usize = 4;
const CLOSED_RATIO: f32 = 0.18;
// Overshoot or gap at the join is searched for within this fraction of each end.
const CLOSE_SEARCH: f32 = 0.3;
// Hull area over its min-area rect: a triangle sits near 0.5, an ellipse pi/4, a rect near 1.
const TRIANGLE_MAX_FILL: f32 = 0.7;
// Mean normalised distance from the fitted outline; above this the stroke is a blob, not a shape.
const MAX_FIT_ERROR: f32 = 0.12;
const RECT_AXIS_SNAP_DEG: f32 = 8.0;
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
                let t = if span <= 1e-6 {
                    0.0
                } else {
                    (target - cum[seg]) / span
                };
                let (a, b) = (pts[seg], pts[seg + 1]);
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
            })
            .collect(),
    )
}

fn polygon_area(p: &[P]) -> f32 {
    let n = p.len();
    (0..n)
        .map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1])
        .sum::<f32>()
        .abs()
        / 2.0
}

/// Endpoints of the best-fit line's extent and the farthest any point strays from it.
fn line_fit(p: &[P]) -> (f32, P, P) {
    let n = p.len() as f32;
    let (mx, my) = (
        p.iter().map(|q| q[0]).sum::<f32>() / n,
        p.iter().map(|q| q[1]).sum::<f32>() / n,
    );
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
    if closed
        && groups.len() >= 2
        && hits.len() >= 2
        && n - hits[hits.len() - 1] + hits[0] <= CORNER_CLUSTER_WINDOW
    {
        groups.pop();
    }
    groups.iter().map(|g| p[g[g.len() / 2]]).collect()
}

fn convex_hull(p: &[P]) -> Vec<P> {
    let mut pts = p.to_vec();
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let cross =
        |o: P, a: P, b: P| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut hull: Vec<P> = Vec::with_capacity(pts.len() * 2);
    for pass in [&pts[..], &pts.iter().rev().copied().collect::<Vec<_>>()[..]] {
        let floor = hull.len();
        for &q in pass {
            while hull.len() >= floor + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], q) <= 0.0
            {
                hull.pop();
            }
            hull.push(q);
        }
        hull.pop();
    }
    hull
}

/// The smallest rect around the hull, as (centre, unit axis, half extents); one side always lies on a hull edge.
fn min_area_rect(hull: &[P]) -> (P, P, [f32; 2]) {
    let n = hull.len();
    let mut best = (f32::MAX, [0.0; 2], [1.0, 0.0], [0.0; 2]);
    for i in 0..n {
        let (a, b) = (hull[i], hull[(i + 1) % n]);
        let l = dist(a, b);
        if l <= 1e-6 {
            continue;
        }
        let u = [(b[0] - a[0]) / l, (b[1] - a[1]) / l];
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for q in hull {
            let (x, y) = (q[0] * u[0] + q[1] * u[1], -q[0] * u[1] + q[1] * u[0]);
            lo = [lo[0].min(x), lo[1].min(y)];
            hi = [hi[0].max(x), hi[1].max(y)];
        }
        let area = (hi[0] - lo[0]) * (hi[1] - lo[1]);
        if area < best.0 {
            let (cx, cy) = ((lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0);
            best = (
                area,
                [cx * u[0] - cy * u[1], cx * u[1] + cy * u[0]],
                u,
                [(hi[0] - lo[0]) / 2.0, (hi[1] - lo[1]) / 2.0],
            );
        }
    }
    (best.1, best.2, best.3)
}

/// The closed loop with any overshoot past the start, or the gap before it, trimmed off; `None` when the ends never meet.
fn close_loop(p: &[P], len: f32) -> Option<&[P]> {
    let k = ((p.len() as f32 * CLOSE_SEARCH) as usize).max(1);
    let (mut best, mut ij) = (f32::MAX, (0, p.len() - 1));
    for i in 0..k {
        for j in p.len() - k..p.len() {
            let d = dist(p[i], p[j]);
            if d < best {
                (best, ij) = (d, (i, j));
            }
        }
    }
    (best / len < CLOSED_RATIO).then(|| &p[ij.0..=ij.1])
}

/// The shape a hand-drawn stroke was aiming at, with its rect, or `None` when it isn't clearly one.
pub fn recognize(points: &[P]) -> Option<(Shape, [f32; 4])> {
    if points.len() < MIN_POINTS {
        return None;
    }
    let p = resample(points, RESAMPLE_N)?;
    let min = p
        .iter()
        .fold([f32::MAX; 2], |m, q| [m[0].min(q[0]), m[1].min(q[1])]);
    let max = p
        .iter()
        .fold([f32::MIN; 2], |m, q| [m[0].max(q[0]), m[1].max(q[1])]);
    let long = (max[0] - min[0]).max(max[1] - min[1]);
    let len = path_len(&p);
    if long <= 1e-6 || len <= 1e-6 {
        return None;
    }

    let (dev, a, b) = line_fit(&p);
    if dist(p[0], p[p.len() - 1]) / len >= CLOSED_RATIO
        && dev / long < LINE_DEVIATION_RATIO
        && dist(a, b) >= MIN_LINE_SPAN
    {
        let tilt = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees().abs();
        let (ay, by) = if tilt.min(180.0 - tilt) <= LINE_HORIZONTAL_SNAP_DEG {
            ((a[1] + b[1]) / 2.0, (a[1] + b[1]) / 2.0)
        } else {
            (a[1], b[1])
        };
        return Shape::fit(&[[a[0], ay], [b[0], by]]);
    }
    let lp = close_loop(&p, len)?;
    let min = lp
        .iter()
        .fold([f32::MAX; 2], |m, q| [m[0].min(q[0]), m[1].min(q[1])]);
    let max = lp
        .iter()
        .fold([f32::MIN; 2], |m, q| [m[0].max(q[0]), m[1].max(q[1])]);
    let boxed = [min[0], min[1], max[0] - min[0], max[1] - min[1]];

    let hull = convex_hull(lp);
    if hull.len() < 3 {
        return None;
    }
    let (c, u, half) = min_area_rect(&hull);
    if half[0].min(half[1]) <= 1e-3 {
        return None;
    }
    let fill = polygon_area(&hull) / (4.0 * half[0] * half[1]);
    if fill < TRIANGLE_MAX_FILL {
        // Drop a duplicated final vertex so the turn at the start corner isn't hidden by a zero-length edge.
        let corner_pts = if dist(lp[0], lp[lp.len() - 1]) < long * 0.02 {
            &lp[..lp.len() - 1]
        } else {
            lp
        };
        let found = corners(corner_pts, true);
        return (found.len() == 3).then(|| Shape::fit(&found)).flatten();
    }

    // Score the stroke against the ellipse and the rect inscribed in the same frame; pick the closer outline.
    let (mut e_ellipse, mut e_rect) = (0.0, 0.0);
    for q in lp {
        let (dx, dy) = (q[0] - c[0], q[1] - c[1]);
        let (x, y) = (
            (dx * u[0] + dy * u[1]) / half[0],
            (-dx * u[1] + dy * u[0]) / half[1],
        );
        e_ellipse += (x.hypot(y) - 1.0).abs();
        e_rect += (x.abs().max(y.abs()) - 1.0).abs();
    }
    let n = lp.len() as f32;
    let (e_ellipse, e_rect) = (e_ellipse / n, e_rect / n);
    if e_ellipse.min(e_rect) > MAX_FIT_ERROR {
        return None;
    }
    if e_ellipse <= e_rect {
        return Some((Shape::Ellipse, boxed));
    }
    let tilt = u[1].atan2(u[0]).to_degrees().rem_euclid(90.0);
    if tilt.min(90.0 - tilt) <= RECT_AXIS_SNAP_DEG {
        return Some((Shape::Rect, boxed));
    }
    let v = [-u[1], u[0]];
    let corner = |sx: f32, sy: f32| {
        [
            c[0] + sx * half[0] * u[0] + sy * half[1] * v[0],
            c[1] + sx * half[0] * u[1] + sy * half[1] * v[1],
        ]
    };
    Shape::fit(&[
        corner(-1.0, -1.0),
        corner(1.0, -1.0),
        corner(1.0, 1.0),
        corner(-1.0, 1.0),
    ])
}
