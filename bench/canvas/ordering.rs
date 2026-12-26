//! Renderer probe only. No candidate data is written to a canvas.
use super::{
    ink::{Ink, visible_ranges},
    points,
};
use myelin_core::doc::Document;
use std::{hint::black_box, ops::Range, time::Instant};

fn median_us(mut run: impl FnMut()) -> f64 {
    let mut samples = [0.; 21];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..10 {
            run();
        }
        *sample = start.elapsed().as_secs_f64() * 1e5;
    }
    samples.sort_by(f64::total_cmp);
    samples[10]
}

pub fn run() {
    println!("strokes,samples,viewport,blocks,visible_blocks,ink_draws,baseline_us,split_us");
    for n in [1000, 10000, 100000] {
        for p in [12, 96] {
            let mut doc = Document::new();
            let layer = doc.add_layer();
            for i in 0..n {
                doc.add_stroke(layer, &points(i, p, 0.));
            }
            let mut ink = Ink::default();
            ink.sync(&doc, &doc.layers()[0]);
            ink.clear_staged();
            let mut ranges = Vec::new();
            let mut parts = Vec::<Range<u32>>::new();
            for (view, max) in [("all", [1e6; 2]), ("window", [1920., 1080.])] {
                let baseline = median_us(|| {
                    visible_ranges(&ink.chunks, 0, [0.; 2], max, &mut ranges);
                    black_box(&ranges);
                });
                for step in [0, 10000, 1000, 100, 10, 1] {
                    if step >= n {
                        continue;
                    }
                    // Place a small opaque block at the following stroke's origin.
                    let slots: Vec<_> = (step.max(1)..n)
                        .step_by(step.max(1))
                        .filter(|_| step != 0)
                        .collect();
                    let visible: Vec<_> = slots
                        .iter()
                        .copied()
                        .filter(|i| {
                            (i % 50 * 240) as f32 <= max[0] && (i / 50 * 40) as f32 <= max[1]
                        })
                        .collect();
                    let cost = median_us(|| {
                        visible_ranges(&ink.chunks, 0, [0.; 2], max, &mut ranges);
                        if visible.is_empty() {
                            black_box(&ranges);
                            return;
                        }
                        // In an unedited buffer all addresses increase in drawing order.
                        let mut boundaries = visible
                            .iter()
                            .map(|&i| ink.stroke_range(i, 0).unwrap().start)
                            .peekable();
                        parts.clear();
                        for r in &ranges {
                            let mut at = r.start;
                            while let Some(x) = boundaries.next_if(|&x| x < r.end) {
                                if x > at {
                                    parts.push(at..x);
                                    at = x;
                                }
                            }
                            parts.push(at..r.end);
                        }
                        black_box(&parts);
                    });
                    let batches = if visible.is_empty() { &ranges } else { &parts };
                    assert_eq!(
                        batches.iter().map(Range::len).sum::<usize>(),
                        ranges.iter().map(Range::len).sum::<usize>()
                    );
                    let draws: usize = batches
                        .iter()
                        .map(|r| {
                            ink.highlights(0)
                                .split(r.clone())
                                .map(|(_, h)| if h { 2 } else { 1 })
                                .sum::<usize>()
                        })
                        .sum();
                    println!(
                        "{n},{p},{view},{},{},{draws},{baseline:.3},{cost:.3}",
                        slots.len(),
                        visible.len()
                    );
                }
            }
        }
    }
}

// Probe the current reader with an opaque short buffer at a physical gap.
// This intentionally does not define a wire format or implement placement.
pub fn insertion() {
    use yrs::{Any, Array, Doc, Map, Out, ReadTxn, Transact, Update, updates::decoder::Decode};
    println!("strokes,samples,position,trial,apply_us,sync_us,staged_bytes");
    for n in [1000, 10000, 100000] {
        for p in [12, 96] {
            let mut source = Document::new();
            let id = source.add_layer();
            for i in 0..n {
                source.add_stroke(id, &points(i, p, 0.));
            }
            let raw = Doc::new();
            let root = raw.get_or_insert_map("buckets");
            raw.transact_mut()
                .apply_update(Update::decode_v1(&source.encode()[8..]).unwrap())
                .unwrap();
            let Out::YMap(layer) = root.get(&raw.transact(), &id.to_string()).unwrap() else {
                panic!()
            };
            let Out::YArray(array) = layer.get(&raw.transact(), "strokes").unwrap() else {
                panic!()
            };
            let mut ink = Ink::default();
            ink.sync(&source, &source.layers()[0]);
            ink.clear_staged();
            for trial in 0..3 {
                let tail = array.len(&raw.transact());
                for (position, at) in [("tail", tail), ("middle", n as u32 / 2)] {
                    let sv = raw.transact().state_vector();
                    array.insert(&mut raw.transact_mut(), at, Any::Buffer(vec![1; 17].into()));
                    let update = raw.transact().encode_state_as_update_v1(&sv);
                    let mut session = source.session(Document::FORMAT).unwrap();
                    let t = Instant::now();
                    session.apply_update(&update).unwrap();
                    let apply = t.elapsed().as_secs_f64() * 1e6;
                    let t = Instant::now();
                    ink.sync(&source, &source.layers()[0]);
                    let sync = t.elapsed().as_secs_f64() * 1e6;
                    let staged: usize =
                        (0..4).map(|k| std::mem::size_of_val(ink.staged(k).1)).sum();
                    println!("{n},{p},{position},{trial},{apply:.3},{sync:.3},{staged}");
                    ink.clear_staged();
                }
            }
        }
    }
}
