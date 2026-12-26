//! history CASE COUNT | leftovers PIECES, one case per process.
use super::{memory::memory, ms, points};
use myelin_core::doc::{Document, ElementHandle, LayerId};
use std::time::Instant;

const STROKES: usize = 100_000;

fn filled(n: usize) -> (Document, LayerId) {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    for i in 0..n {
        doc.add_stroke(layer, &points(i, 12, 0.));
    }
    let doc = Document::load(&doc.encode()).unwrap();
    let layer = doc.layers()[0].id;
    (doc, layer)
}

fn live() -> i64 {
    memory().1 as i64
}

fn step(doc: &mut Document, layer: LayerId, case: &str, i: usize) {
    let at = (i * 37 % 50_000) as u32;
    match case {
        "draw" => doc.add_stroke(layer, &points(STROKES + i, 12, 0.)),
        "move" => assert_eq!(doc.translate_strokes(layer, &[at], [1., 1.]), 1),
        "recolor" => {
            doc.recolor_strokes(layer, &[at], 2 + (i % 3) as u8);
        }
        "reorder" => {
            let stroke = ElementHandle::Stroke { layer, index: at };
            assert!(doc.reorder(layer, &[stroke], true));
        }
        "cut" => {
            let [x, y] = [(i * 37 % 50) * 240, i * 37 / 50 * 40];
            doc.cut_strokes(layer, &[([x as f32 + 12., y as f32 + 3.], 4.)]);
        }
        "delete" => doc.remove_stroke(layer, at),
        // One step over a tenth of the canvas.
        "bulk-move" => {
            let all: Vec<_> = (0..STROKES as u32 / 10).collect();
            doc.translate_strokes(layer, &all, [1., 1.]);
        }
        "bulk-delete" => {
            for index in (0..STROKES as u32 / 10).rev() {
                doc.remove_stroke(layer, index);
            }
        }
        _ => panic!("{case}"),
    }
}

/// Each case runs twice from the same document, with and without undo steps kept. Undo memory is
/// the difference: both runs also free what loading left behind.
pub fn run(args: &[String]) {
    let (case, count) = (args[2].as_str(), args[3].parse::<usize>().unwrap());
    let mut runs = Vec::new();
    for keep in [false, true] {
        let (mut doc, layer) = filled(STROKES);
        if keep {
            doc.enable_canvas_history();
        }
        let (bytes, before) = (doc.encode().len(), live());
        for i in 0..count {
            step(&mut doc, layer, case, i);
            doc.canvas_undo_boundary();
        }
        let held = live() - before;
        let grown = doc.encode().len() as i64 - bytes as i64;
        let (mut undone, start) = (0, Instant::now());
        while doc.canvas_undo(false) {
            undone += 1;
        }
        assert_eq!(undone, if keep { count } else { 0 });
        let undo = ms(start) / count as f64;
        runs.push((held, grown, undo));
    }
    let [(plain, _, _), (kept, grown, undo)] = runs[..] else {
        unreachable!()
    };
    println!("{case},{count},{},{grown},{undo:.4}", kept - plain);
}

/// What stays in a document after pieces were cut, styled one by one and erased.
pub fn leftovers(args: &[String]) {
    let count = args[2].parse::<usize>().unwrap();
    let (mut doc, layer) = filled(10_000);
    let clean = doc.encode().len();
    for i in 0..count {
        let [x, y] = [(i % 50) * 240, i / 50 * 40];
        doc.cut_strokes(layer, &[([x as f32 + 12., y as f32 + 3.], 4.)]);
    }
    let cut = doc.encode().len();
    let all: Vec<_> = (0..doc.layers()[0].strokes()).collect();
    for i in all.iter().rev() {
        doc.translate_strokes(layer, &[*i], [1., 1.]);
        doc.recolor_strokes(layer, &[*i], 3);
    }
    let styled = doc.encode().len();
    let erase: Vec<_> = (0..count)
        .map(|i| {
            let [x, y] = [(i % 50) * 240, i / 50 * 40];
            ([x as f32 + 13., y as f32 + 5.], 30.)
        })
        .collect();
    let shown = doc.layers()[0].strokes();
    for circle in &erase {
        doc.cut_strokes(layer, &[*circle]);
    }
    let left = doc.layers()[0].strokes();
    let erased = doc.encode();
    let before = live();
    let again = Document::load(&erased).unwrap();
    let held = live() - before;
    assert_eq!(again.layers()[0].strokes(), left);
    println!(
        "{count},{shown},{left},{clean},{cut},{styled},{},{held}",
        erased.len()
    );
}
