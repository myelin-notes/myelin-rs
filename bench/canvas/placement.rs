//! Run with cargo run --offline --locked --release -- placement > placement.csv.
//! Each peer keeps its live ink projection. Times exclude networking, delta
//! encoding, assertions and the separate paint-order projection measurement.
use super::{
    ink::{Ink, LEVELS},
    points,
};
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle, PaintRun},
};
use std::{hint::black_box, time::Instant};

fn prime(d: &Document) -> Ink {
    let mut ink = Ink::default();
    ink.sync(d, &d.layers()[0]);
    assert!(!ink.staged(0).1.is_empty());
    ink.clear_staged();
    ink
}

fn check(
    d: &Document,
    ink: &mut Ink,
    epoch: u64,
    id: BlockId,
    at: u32,
    n: u32,
) -> (usize, f64) {
    let layer = &d.layers()[0];
    assert_eq!(layer.epoch(), epoch, "placement rebuilt layer");
    assert!(ink.take_clears().is_empty());
    assert!(ink.take_patches().iter().all(Vec::is_empty));
    let bytes: usize = (0..LEVELS)
        .map(|k| std::mem::size_of_val(ink.staged(k).1))
        .sum();
    assert_eq!(bytes, 0, "placement staged geometry");

    // Average short calls to resolve sub-microsecond differences.
    let start = Instant::now();
    for _ in 0..100 {
        black_box(black_box(layer).paint_order());
    }
    let us = start.elapsed().as_secs_f64() * 1e4;
    let mut seen = None;
    let mut cursor = 0;
    for run in layer.paint_order() {
        match run {
            PaintRun::Ink(..) => unreachable!("no attached ink here"),
            PaintRun::Block(b) => {
                assert_eq!(b, id);
                assert!(seen.replace(cursor).is_none());
            }
            PaintRun::Strokes(r) => {
                assert_eq!(r.start, cursor);
                assert!(!r.is_empty());
                cursor = r.end;
            }
        }
    }
    assert_eq!(cursor, n);
    assert_eq!(seen, Some(at));
    (bytes, us)
}

pub fn run() {
    println!(
        "strokes,samples,step,higher,local_us,remote_us,delta_bytes,local_projection_us,remote_projection_us,local_staged_bytes,remote_staged_bytes"
    );
    for n in [1000u32, 10000, 100000] {
        for p in [12, 96] {
            let mut doc = Document::new();
            let layer = doc.add_layer();
            let mut at = n / 2;
            for i in 0..at {
                doc.add_stroke(layer, &points(i as usize, p, 0.));
            }
            let id = doc
                .add_block(
                    layer,
                    [1., 2., 80., 24.],
                    BlockKind::Text {
                        text: "order".into(),
                        size: 16.,
                        color: 1,
                    },
                )
                .unwrap();
            for i in at..n {
                doc.add_stroke(layer, &points(i as usize, p, 0.));
            }
            let mut peer = Document::load(&doc.encode()).unwrap();
            let mut local_ink = prime(&doc);
            let mut remote_ink = prime(&peer);
            let e1 = doc.layers()[0].epoch();
            let e2 = peer.layers()[0].epoch();
            check(&doc, &mut local_ink, e1, id, at, n);
            check(&peer, &mut remote_ink, e2, id, at, n);
            for step in 1..=42 {
                let higher = step <= 21;
                let before = peer.session(Document::FORMAT).unwrap().state_vector();
                let start = Instant::now();
                let changed = doc.reorder(layer, &[ElementHandle::Block(id)], higher);
                local_ink.sync(&doc, &doc.layers()[0]);
                let local = start.elapsed().as_secs_f64() * 1e6;
                assert!(changed);
                let delta = doc.session(Document::FORMAT).unwrap().update_since(&before);
                let start = Instant::now();
                peer.session(Document::FORMAT)
                    .unwrap()
                    .apply_update(&delta)
                    .unwrap();
                remote_ink.sync(&peer, &peer.layers()[0]);
                let remote = start.elapsed().as_secs_f64() * 1e6;
                at = if higher { at + 1 } else { at - 1 };
                let (lb, lp) = check(&doc, &mut local_ink, e1, id, at, n);
                let (rb, rp) = check(&peer, &mut remote_ink, e2, id, at, n);
                println!(
                    "{n},{p},{step},{higher},{local:.3},{remote:.3},{},{lp:.3},{rp:.3},{lb},{rb}",
                    delta.len()
                );
            }
        }
    }
}

// Distinguish one-off bulk placement from a later single operation and the
// first traversal of its new order. Run each density in a separate process.
pub fn density(n: usize, stride: usize) {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    for i in 0..n {
        doc.add_stroke(layer, &points(i, 12, 0.));
    }
    let mut ink = prime(&doc);
    let baseline = doc.encode().len();
    ink.sync(&doc, &doc.layers()[0]);
    let start_mem = super::memory::memory();
    let handles: Vec<_> = (0..n - 1)
        .step_by(stride)
        .map(|i| ElementHandle::Stroke {
            layer,
            index: i as u32,
        })
        .collect();
    let count = handles.len();
    let now = Instant::now();
    assert!(doc.reorder(layer, &handles, true));
    let bulk = super::ms(now);
    drop(handles);
    let now = Instant::now();
    let order = doc.layers()[0].paint_order();
    let cold = super::ms(now);
    let runs = order.len();
    assert_eq!(
        order
            .iter()
            .map(|r| match r {
                PaintRun::Strokes(r) => r.len(),
                _ => 0,
            })
            .sum::<usize>(),
        n
    );
    drop(order);
    ink.sync(&doc, &doc.layers()[0]);
    assert!(ink.staged(0).1.is_empty());
    let mem = super::memory::memory();
    let bytes = doc.encode().len();
    let now = Instant::now();
    assert!(doc.reorder(layer, &[ElementHandle::Stroke { layer, index: 0 }], false));
    let single = super::ms(now);
    let now = Instant::now();
    black_box(doc.layers()[0].paint_order());
    let rebuild = super::ms(now);
    println!(
        "{n},{count},{runs},{baseline},{bytes},{},{},{bulk:.4},{cold:.4},{single:.4},{rebuild:.4}",
        mem.0 as i64 - start_mem.0 as i64,
        mem.1 as i64 - start_mem.1 as i64
    );
}
