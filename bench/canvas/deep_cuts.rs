//! deep-cuts [trials] [depths] [layer strokes]
use super::{
    points,
    workload::{Record, Replicas, header, list},
};
use myelin_core::{
    doc::{Document, LayerId},
    stroke,
};

const LENGTH: usize = 2600;
const RADIUS: f32 = 2.;

fn row(k: usize) -> f32 {
    -100. * (k + 1) as f32
}

fn target(k: usize) -> Vec<[u32; 2]> {
    (0..=LENGTH / 100)
        .map(|j| stroke::pack([(j * 100) as f32, row(k), 1.], 1, j != 0))
        .collect()
}

fn cut_at(k: usize) -> f32 {
    10. * (k + 1) as f32
}

/// Split the rightmost piece of the single stroke, and every other time widen the gap with an overlapping circle.
fn nested(doc: &mut Document, layer: LayerId, k: usize) {
    doc.cut_strokes(layer, &[([cut_at(k), row(0)], RADIUS)]);
}

fn widen(doc: &mut Document, layer: LayerId, k: usize) {
    if k % 2 == 1 {
        doc.cut_strokes(layer, &[([cut_at(k) + 2., row(0)], RADIUS)]);
    }
}

/// The rightmost piece on a target row.
fn fragment(doc: &Document, layer: LayerId, y: f32) -> u32 {
    let bounds = doc.layers().iter().find(|l| l.id == layer).unwrap();
    bounds
        .stroke_bounds()
        .iter()
        .enumerate()
        .filter(|(_, b)| (b[1] - (y - 1.)).abs() < 2.)
        .max_by(|a, b| a.1[0].total_cmp(&b.1[0]))
        .unwrap()
        .0 as u32
}

fn config(shape: &str, n: usize, depth: usize, trials: usize) {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let targets = if shape == "nested" { 1 } else { depth };
    for i in 0..n {
        doc.add_stroke(layer, &points(i, 12, 0.));
    }
    for k in 0..targets {
        doc.add_stroke(layer, &target(k));
    }
    // Everything but the measured last cut.
    match shape {
        "nested" => {
            for k in 0..depth - 1 {
                nested(&mut doc, layer, k);
                widen(&mut doc, layer, k);
            }
        }
        "spread" => {
            for k in 0..depth - 1 {
                doc.cut_strokes(layer, &[([1000., row(k)], RADIUS)]);
            }
        }
        _ => {}
    }
    let before = match shape {
        "nested" => n + depth,
        "spread" => n + targets + depth - 1,
        _ => n + targets,
    };
    let after = if shape == "sweep" {
        before + depth
    } else {
        before + 1
    };
    let snapshot = doc.encode();
    drop(doc);
    let y = if shape == "nested" {
        row(0)
    } else {
        row(depth - 1)
    };
    let mut record = Record::default();
    for trial in 0..trials {
        let mut r = Replicas::new(&snapshot, trial == 0);
        r.step(&mut record, "last_cut", after, |doc| match shape {
            "nested" => nested(doc, layer, depth - 1),
            "spread" => doc.cut_strokes(layer, &[([1000., row(depth - 1)], RADIUS)]),
            _ => {
                let circles: Vec<_> = (0..depth).map(|k| ([1000., row(k)], RADIUS)).collect();
                doc.cut_strokes(layer, &circles);
            }
        });
        r.step(&mut record, "undo_cut", before, |doc| {
            assert!(doc.canvas_undo(false));
        });
        r.step(&mut record, "redo_cut", after, |doc| {
            assert!(doc.canvas_undo(true));
        });
        r.step(&mut record, "restyle_fragment", after, |doc| {
            let i = fragment(doc, layer, y);
            assert_eq!(doc.recolor_strokes(layer, &[i], 3), 1);
        });
        r.step(&mut record, "move_fragment", after, |doc| {
            let i = fragment(doc, layer, y);
            assert_eq!(doc.translate_strokes(layer, &[i], [3., 5.]), 1);
        });
        r.step(&mut record, "delete_fragment", after - 1, |doc| {
            doc.remove_stroke(layer, fragment(doc, layer, y + 5.));
        });
        r.finish(after - 1);
    }
    record.print(&format!("{shape},{n},{depth}"));
}

pub fn run(args: &[String]) {
    let trials = args.get(2).map_or(3, |v| v.parse().unwrap());
    header("shape,strokes,depth");
    for n in list(args, 4, "10000,100000") {
        for shape in ["nested", "spread", "sweep"] {
            for depth in list(args, 3, "1,8,64,256") {
                config(shape, n.parse().unwrap(), depth.parse().unwrap(), trials);
            }
        }
    }
}
