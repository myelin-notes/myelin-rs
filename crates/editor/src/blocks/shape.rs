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
    if dashed {
        let (on, off) = stroke::dash_pattern(size);
        out.extend(stroke::pack_dashed(&stroke::dash(&pts, on, off), color));
    } else {
        out.extend(stroke::pack_stroke(&pts, color));
    }
}

// shortcut: a fan only fills convex outlines (everything `Shape` can be today); ear-clip once vertices are free to make concave polygons.
/// Triangle-list vertices covering the inside of a closed `shape` at `rect`.
pub fn fill(shape: &Shape, rect: [f32; 4], out: &mut Vec<[f32; 2]>) {
    if !shape.closed() {
        return;
    }
    let path = shape.path(rect);
    for w in path[1..].windows(2) {
        out.extend([path[0], w[0], w[1]]);
    }
}
