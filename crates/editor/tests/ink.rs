use editor::ink::*;
use myelin_core::stroke::{P3, simplify, unpack};

#[test]
fn adjacent_chunk_ranges_merge() {
    let c = |x: f32, a: u32, b: u32| Chunk {
        min: [x, 0.0],
        max: [x + 10.0, 10.0],
        ranges: std::array::from_fn(|_| a..b),
    };
    let chunks = [c(0.0, 0, 5), c(20.0, 5, 9), c(40.0, 9, 12), c(60.0, 12, 15)];
    let mut out = Vec::new();
    visible_ranges(&chunks, 0, [-1.0, -1.0], [100.0, 100.0], &mut out);
    assert_eq!(out, vec![0..15]);
    visible_ranges(&chunks, 0, [-1.0, -1.0], [25.0, 5.0], &mut out);
    assert_eq!(out, vec![0..9]);
    visible_ranges(&chunks, 0, [-1.0, -1.0], [5.0, 5.0], &mut out);
    assert_eq!(out, vec![0..5]);
    // A culled chunk in the middle splits the draw.
    let gap = [chunks[0].clone(), chunks[3].clone()];
    visible_ranges(&gap, 0, [-1.0, -1.0], [100.0, 100.0], &mut out);
    assert_eq!(out, vec![0..5, 12..15]);
}

fn stroke(x: f32) -> Vec<[u32; 2]> {
    let mut pts: Vec<P3> = (0..10).map(|i| [x + i as f32 * 5.0, (i as f32).sin() * 10.0, 2.0]).collect();
    simplify(&mut pts, 3)
}

#[test]
fn far_strokes_get_separate_chunks_and_cull() {
    let (a, b) = (stroke(0.0), stroke(5000.0));
    let mut ink = Ink::default();
    ink.add(&a);
    ink.add(&b);
    assert_eq!(ink.chunks.len(), 2);
    let mut out = Vec::new();
    visible_ranges(&ink.chunks, 0, [4900.0, -100.0], [5100.0, 100.0], &mut out);
    assert_eq!(out, vec![a.len() as u32..(a.len() + b.len()) as u32]);
    assert_eq!(&ink.staged(0).1[a.len()..], &b[..]);
}

#[test]
fn live_records_pad_and_duplicate_lone_point() {
    let mut out = vec![[9; 2]];
    live_records([[1.0, 2.0, 1.0]].iter(), &mut out);
    assert_eq!(out.len(), 4);
    assert!(unpack(out[1]).2);
    assert_eq!(unpack(out[1]).0, unpack(out[0]).0);
    assert_eq!(out[2..], [[0; 2]; 2]);
    live_records([].iter(), &mut out);
    assert!(out.is_empty());
}
