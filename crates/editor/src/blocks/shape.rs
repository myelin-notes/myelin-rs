use myelin_core::{
    shape::Shape,
    stroke::{self, P3},
};

/// Ink records for the outline of `shape` at `rect`: the stroke engine draws it, round-capped and dashed like a pen stroke.
pub fn outline(shape: &Shape, rect: [f32; 4], size: f32, dashed: bool, color: u8, out: &mut Vec<[u32; 2]>) {
    let mut pts: Vec<P3> = shape.path(rect).into_iter().map(|[x, y]| [x, y, size / 2.0]).collect();
    if shape.closed() {
        pts.push(pts[0]);
    }
    let runs = if dashed {
        let (on, off) = stroke::dash_pattern(size);
        stroke::dash(&pts, on, off)
    } else {
        pts.iter().enumerate().map(|(i, &p)| (p, i > 0)).collect()
    };
    if matches!(shape, Shape::Ellipse) {
        return out.extend(stroke::pack_dashed(&runs, color));
    }
    // The ink shader splines through every point, which bows polygon edges; restart the stroke at each corner so edges stay straight.
    let mut split = Vec::with_capacity(runs.len() * 2);
    for (i, &(p, cont)) in runs.iter().enumerate() {
        split.push((p, cont));
        if cont && runs.get(i + 1).is_some_and(|n| n.1) {
            split.push((p, false));
        }
    }
    out.extend(stroke::pack_dashed(&split, color));
}

/// Triangle-list vertices covering the inside of a closed `shape` at `rect`.
pub fn fill(shape: &Shape, rect: [f32; 4], out: &mut Vec<[f32; 2]>) {
    if !shape.closed() {
        return;
    }
    let path = shape.path(rect);
    if matches!(shape, Shape::Quad(_)) {
        return ear_clip(&path, out);
    }
    // Everything else is convex, so a fan from the first vertex covers it.
    for w in path[1..].windows(2) {
        out.extend([path[0], w[0], w[1]]);
    }
}

fn cross(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0])
}

// shortcut: O(n²) and gives up on self-intersecting outlines (leaves them partly unfilled); fine for quads, use a real tessellator for larger polygons.
fn ear_clip(poly: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
    let mut idx: Vec<usize> = (0..poly.len()).collect();
    let area: f32 = (0..poly.len()).map(|i| poly[i][0] * poly[(i + 1) % poly.len()][1] - poly[(i + 1) % poly.len()][0] * poly[i][1]).sum();
    if area < 0.0 {
        idx.reverse();
    }
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let [pa, pb, pc] = [poly[a], poly[b], poly[c]];
            cross(pa, pb, pc) > 0.0
                && !idx.iter().filter(|&&j| ![a, b, c].contains(&j)).any(|&j| {
                    let p = poly[j];
                    cross(pa, pb, p) >= 0.0 && cross(pb, pc, p) >= 0.0 && cross(pc, pa, p) >= 0.0
                })
        });
        let Some(i) = ear else { return };
        out.extend([poly[idx[(i + m - 1) % m]], poly[idx[i]], poly[idx[(i + 1) % m]]]);
        idx.remove(i);
    }
    if idx.len() == 3 {
        out.extend(idx.iter().map(|&i| poly[i]));
    }
}
