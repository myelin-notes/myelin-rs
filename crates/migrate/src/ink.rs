mod color;

pub(crate) use color::{css, css_opaque};

use crate::{
    Cx, What,
    element::{Element, Fields, Pose, number},
};
use myelin_core::{
    block::{BlockKind, Id},
    doc::ImportBlock,
    pen::{Pen, StrokeBuilder},
    shape::Shape,
    stroke::{Encoded, MAX_WIDTH},
    transform::Transform,
};
use std::sync::Arc;
use yrs::{Any, Array, Map, Out, ReadTxn};

/// The largest coordinate a version 1 stroke holds.
const MAX_COORD: f64 = (1 << 23) as f64;
/// A record keeps no more input samples than this.
const MAX_SAMPLES: usize = 1_000_000;
/// Past this, `f32` steps are coarse enough that the pen should run near zero instead.
const NEAR: f64 = 4096.;

pub(crate) fn stroke(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<Encoded> {
    let size = match e.map.get(txn, "size") {
        None | Some(Out::Any(Any::Undefined)) => Some(12.),
        _ => e.map.num(txn, "size"),
    };
    let Some(size) = size.filter(|s| s.is_finite() && *s as f32 > 0.) else {
        cx.note(e.id, What::Invisible("size"));
        return None;
    };
    if collapsed(&e.pose) {
        cx.note(e.id, What::Invisible("scale"));
        return None;
    }
    let (points, broken) = points(txn, e);
    if broken.points {
        cx.note(e.id, What::Repaired("points"));
    }
    if broken.pressure {
        cx.note(e.id, What::Repaired("pressure"));
    }
    if points.is_empty() {
        cx.note(e.id, What::Invisible("points"));
        return None;
    }
    let inside = |p: [f64; 2]| p.iter().all(|v| v.abs() < MAX_COORD);
    if !(points.iter()).all(|&([x, y], _)| inside([x, y]) && inside(e.pose.apply([x, y]))) {
        cx.note(e.id, What::Lost("coordinates out of range"));
        return None;
    }
    if points.len() > MAX_SAMPLES {
        cx.note(e.id, What::Lost("stroke samples"));
    }
    let stabilization = match e.map.any(txn, "stabilization") {
        None | Some(Any::Null | Any::Undefined) => 0.5,
        Some(value) => {
            let given = number(&value).filter(|v| v.is_finite());
            let used = given.unwrap_or(0.5).clamp(0., 1.);
            if given != Some(used) {
                cx.note(e.id, What::Repaired("stabilization"));
            }
            used
        }
    };
    let mut width = size as f32;
    if width > MAX_WIDTH {
        width = MAX_WIDTH;
        cx.note(e.id, What::Repaired("size"));
    }
    // A record's scale stops at the widest nib.
    if (e.pose.scale[0] * e.pose.scale[1]).abs().sqrt() > f64::from(MAX_WIDTH) {
        cx.note(e.id, What::Repaired("scale"));
    }
    let color = color_of(cx, txn, e, "black")?;
    let pen = Pen {
        width,
        pressure: e.map.is(txn, "hasPressure", true)
            && !e.map.is(txn, "simulatePressure", false),
        streamline_px: stabilization as f32 * 6.,
        dashed: truthy(e.map.any(txn, "dashed")),
        color,
    };
    let record = draw(pen, &e.pose, &points);
    if record.is_none() {
        cx.note(e.id, What::Lost("stroke"));
    }
    record
}

/// Runs the pen over local points and places the result. Far from zero it runs on points moved
/// by a whole number, so `f32` rounding happens once, in the final coordinates.
fn draw(pen: Pen, pose: &Pose, points: &[([f64; 2], f32)]) -> Option<Encoded> {
    let still = pose.scale == [1.; 2] && pose.angle == 0.;
    let first = points.first()?.0;
    let world = pose.apply(first);
    let far = |p: [f64; 2]| p.iter().any(|v| v.abs() > NEAR);
    // A pure translation is folded into the points, which leaves only a whole shift to apply.
    let (fold, anchor, shift) = if still {
        let whole = if far(world) {
            world.map(f64::round)
        } else {
            [0.; 2]
        };
        (pose.offset, whole, whole)
    } else {
        let whole = if far(first) || far(pose.offset) {
            first.map(f64::round)
        } else {
            [0.; 2]
        };
        ([0.; 2], whole, pose.apply(whole))
    };
    let zoom = drawn_zoom(pen.streamline_px, points);
    let mut pen = StrokeBuilder::new(pen, points[0].1);
    for &(p, pressure) in points {
        let local = [0, 1].map(|i| (p[i] + fold[i] - anchor[i]) as f32);
        pen.point(local, pressure, zoom, false);
    }
    let (record, _) = pen.finish_record()?;
    let (scale, angle) = (pose.scale.map(|v| v as f32), pose.angle as f32);
    match Transform::new(shift.map(|v| v as f32), scale, angle)?.around([0.; 2]) {
        Some(place) => place.record(&record.0).map(Encoded),
        None => Some(record),
    }
}

/// Tauri does not store the zoom, and the pen would flatten small writing at 1. This is the zoom
/// at which it smooths the stroke's median step as strongly as Tauri smooths every step.
fn drawn_zoom(streamline_px: f32, points: &[([f64; 2], f32)]) -> f32 {
    let mut steps: Vec<f64> = (points.windows(2))
        .map(|w| (w[1].0[0] - w[0].0[0]).hypot(w[1].0[1] - w[0].0[1]))
        .filter(|step| *step > 0.)
        .collect();
    if steps.is_empty() || streamline_px <= 0. {
        return 1.;
    }
    let middle = steps.len() / 2;
    let (_, step, _) = steps.select_nth_unstable_by(middle, f64::total_cmp);
    let streamline = f64::from(streamline_px);
    // perfect-freehand moves this share of the way to each point.
    let share = 0.15 + 0.85 * (1. - streamline / 6.);
    (-(1. - share).ln() * streamline / *step).clamp(1., 1e6) as f32
}

#[derive(Default)]
struct Broken {
    points: bool,
    pressure: bool,
}

/// Position and pressure of every usable point, from a flat `[x, y, pressure, ...]` list.
fn points(txn: &impl ReadTxn, e: &Element) -> (Vec<([f64; 2], f32)>, Broken) {
    let mut broken = Broken::default();
    let Some(flat) = list(txn, e, "points") else {
        broken.points = e.map.contains_key(txn, "points");
        return (Vec::new(), broken);
    };
    let (triples, rest) = flat.as_chunks::<3>();
    broken.points = !rest.is_empty();
    let mut points = Vec::with_capacity(triples.len());
    for [x, y, pressure] in triples {
        let coordinate = |v| number(v).filter(|v| v.is_finite());
        let (Some(x), Some(y)) = (coordinate(x), coordinate(y)) else {
            broken.points = true;
            continue;
        };
        // As perfect-freehand reads it: null is 0, anything below 0 or not a number is the default.
        let default = if points.is_empty() { 0.25 } else { 0.5 };
        let read = match pressure {
            Any::Null => Some(0.),
            other => number(other),
        };
        let used = read.filter(|p| *p >= 0.).unwrap_or(default).min(1.);
        broken.pressure |= number(pressure) != Some(used);
        points.push(([x, y], used as f32));
    }
    (points, broken)
}

/// A plain array, or the `Y.Array` that older documents hold.
fn list(txn: &impl ReadTxn, e: &Element, key: &str) -> Option<Arc<[Any]>> {
    match e.map.get(txn, key)? {
        Out::Any(Any::Array(items)) => Some(items),
        Out::YArray(array) => Some(
            array
                .iter(txn)
                .map(|item| match item {
                    Out::Any(value) => value,
                    _ => Any::Undefined,
                })
                .collect(),
        ),
        _ => None,
    }
}

fn collapsed(pose: &Pose) -> bool {
    pose.scale.iter().any(|&s| s as f32 == 0.)
}

fn truthy(value: Option<Any>) -> bool {
    match value {
        None | Some(Any::Null | Any::Undefined) => false,
        Some(Any::Bool(on)) => on,
        Some(Any::String(s)) => !s.is_empty(),
        Some(value) => number(&value).is_none_or(|n| n != 0. && !n.is_nan()),
    }
}

fn color_of(cx: &mut Cx, txn: &impl ReadTxn, e: &Element, absent: &str) -> Option<u8> {
    let text = match e.map.any(txn, "color") {
        None | Some(Any::Undefined) => return css(cx, e.id, absent),
        Some(Any::String(text)) => text,
        // Not a string: the same black as one no parser reads.
        Some(_) => "".into(),
    };
    css(cx, e.id, &text)
}

pub(crate) fn shape(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<ImportBlock> {
    if collapsed(&e.pose) {
        cx.note(e.id, What::Invisible("scale"));
        return None;
    }
    let name = match e.map.any(txn, "shapeType") {
        None | Some(Any::Undefined) => Some("rect".into()),
        Some(Any::String(name)) => Some(name),
        Some(_) => None,
    };
    let Some(name @ ("line" | "rect" | "ellipse" | "triangle")) = name.as_deref() else {
        cx.note(e.id, What::Unreadable("shape type"));
        return None;
    };
    let geom = match e.map.get(txn, "geom") {
        None | Some(Out::Any(Any::Undefined)) => Some(vec![0.; 4]),
        _ => list(txn, e, "geom").and_then(|items| {
            (items.iter())
                .map(|v| number(v).filter(|v| v.is_finite()))
                .collect()
        }),
    };
    let Some((shape, [x, y, w, h])) = geom.and_then(|g| fit(cx, e.id, name, &g)) else {
        cx.note(e.id, What::Unreadable("shape geometry"));
        return None;
    };
    // Version 1 shows o + RS(p - o) about the rect's origin o, so o carries the pose.
    let [ox, oy] = e.pose.apply([x, y]);
    let rect = [ox, oy, w, h].map(|v| v as f32);
    let fits = |a: f32, b: f32| a.is_finite() && b.is_finite() && (a + b).is_finite();
    if !(fits(rect[0], rect[2]) && fits(rect[1], rect[3])) {
        cx.note(e.id, What::Lost("coordinates out of range"));
        return None;
    }
    let size = match e.map.any(txn, "size") {
        None | Some(Any::Undefined) => 8.,
        value => {
            let given = value.as_ref().and_then(number).map(|v| v as f32);
            match given.filter(|s| s.is_finite() && *s > 0.) {
                Some(size) => size,
                // Canvas ignores such a line width and keeps its 1.
                None => {
                    cx.note(e.id, What::Repaired("size"));
                    1.
                }
            }
        }
    };
    let color = color_of(cx, txn, e, "#191c1e")?;
    let kind = BlockKind::Shape {
        shape,
        color: color.into(),
        size,
        dashed: truthy(e.map.any(txn, "dashed")),
        filled: name != "line" && truthy(e.map.any(txn, "filled")),
    };
    let mut block = ImportBlock::new(rect, kind);
    let scale = e.pose.scale.map(|v| v as f32);
    block.transform = Transform::new([0.; 2], scale, e.pose.angle as f32)?;
    Some(block)
}

/// The shape in the unit square of its local box `[x, y, w, h]`.
fn fit(cx: &mut Cx, id: Id, name: &str, geom: &[f64]) -> Option<(Shape, [f64; 4])> {
    if name == "ellipse" {
        let &[x, y, w, h] = geom else { return None };
        // Canvas throws on a negative radius, so Tauri shows nothing where this shows an ellipse.
        if w < 0. || h < 0. {
            cx.note(id, What::Repaired("shape geometry"));
        }
        let bounds = [x + w.min(0.), y + h.min(0.), w.abs(), h.abs()];
        return Some((Shape::Ellipse, bounds));
    }
    let points: Vec<[f64; 2]> = match (name, geom.len()) {
        ("line", 4) | ("triangle", 6) | ("rect", 8) => geom.as_chunks::<2>().0.to_vec(),
        ("rect", 4) => {
            let [x, y, w, h] = [geom[0], geom[1], geom[2], geom[3]];
            vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
        }
        _ => return None,
    };
    let min = points
        .iter()
        .fold([f64::MAX; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
    let max = points
        .iter()
        .fold([f64::MIN; 2], |m, p| [m[0].max(p[0]), m[1].max(p[1])]);
    let extent = [max[0] - min[0], max[1] - min[1]];
    let unit: Vec<[f32; 2]> = points
        .iter()
        .map(|p| {
            [0, 1].map(|i| {
                if extent[i] > 0. {
                    ((p[i] - min[i]) / extent[i]) as f32
                } else {
                    0.
                }
            })
        })
        .collect();
    let shape = match (name, unit.as_slice()) {
        ("line", &[a, b]) => Shape::Line([a, b]),
        ("triangle", &[a, b, c]) => Shape::Triangle([a, b, c]),
        ("rect", &[a, b, c, d]) => {
            let upright = [min, [max[0], min[1]], max, [min[0], max[1]]];
            if points == upright {
                Shape::Rect
            } else {
                Shape::Quad([a, b, c, d])
            }
        }
        _ => return None,
    };
    // A huge extent overflows the division.
    Shape::from_parts(shape.name(), &shape.unit_points())?;
    Some((shape, [min[0], min[1], extent[0], extent[1]]))
}
