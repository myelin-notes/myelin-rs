use editor::ink::*;
use myelin_core::doc::{Document, LayerId};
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
    live_records([[1.0, 2.0, 1.0]].iter(), 0, None, &mut out);
    assert_eq!(out.len(), 4);
    assert!(unpack(out[1]).2);
    assert_eq!(unpack(out[1]).0, unpack(out[0]).0);
    assert_eq!(out[2..], [[0; 2]; 2]);
    live_records([].iter(), 0, None, &mut out);
    assert!(out.is_empty());
}

#[test]
fn exclude_splits_trims_and_drops() {
    let mut r = vec![0..10, 20..30, 40..50];
    exclude(&mut r, 5..45);
    assert_eq!(r, vec![0..5, 45..50]);
    let mut r = vec![0..10, 12..13];
    exclude(&mut r, 3..6);
    assert_eq!(r, vec![0..3, 6..10, 12..13]);
    exclude(&mut r, 100..200);
    exclude(&mut r, 0..3);
    assert_eq!(r, vec![6..10, 12..13]);
}

#[test]
fn remove_zeroes_only_that_stroke_and_remaps_doc_indices() {
    let strokes = [stroke(0.0), stroke(100.0), stroke(200.0)];
    let mut ink = Ink::default();
    for s in &strokes {
        ink.add(s);
    }
    let before: Vec<Vec<[u32; 2]>> = (0..LEVELS).map(|k| ink.staged(k).1.to_vec()).collect();
    let ranges: Vec<_> = (0..LEVELS).map(|k| ink.stroke_range(1, k).unwrap()).collect();

    // Still staged: zeroed in place, nothing queued for the GPU.
    ink.remove(1);
    assert!(ink.take_clears().is_empty());
    for k in 0..LEVELS {
        let (r, now) = (ranges[k].start as usize..ranges[k].end as usize, ink.staged(k).1);
        assert!(!r.is_empty() && now[r.clone()].iter().all(|w| *w == [0; 2]));
        assert_eq!(now[..r.start], before[k][..r.start]);
        assert_eq!(now[r.end..], before[k][r.end..]);
    }
    // Doc index 1 is now the third stroke.
    assert_eq!(ink.stroke_range(1, 0).unwrap().start, ranges[0].end);
    assert!(ink.stroke_range(2, 0).is_none());

    // Once uploaded, the zeroing is left to the GPU.
    ink.clear_staged();
    ink.remove(0);
    let clears = ink.take_clears();
    assert_eq!(clears.len(), LEVELS);
    assert_eq!(clears[0], (0, 0..strokes[0].len() as u32));
}

#[test]
fn mapped_records_keep_color_and_continuity() {
    let l0 = stroke(0.0);
    let mut out = Vec::new();
    mapped_records(&l0, |[x, y, r]| [x + 16.0, y - 8.0, r], &mut out);
    assert_eq!(out.len(), l0.len() + 2);
    for (a, b) in l0.iter().zip(&out) {
        let ((pa, ca, ka), (pb, cb, kb)) = (unpack(*a), unpack(*b));
        assert_eq!((pb[0] - pa[0], pb[1] - pa[1], cb, kb), (16.0, -8.0, ca, ka));
    }
    assert_eq!(out[l0.len()..], [[0; 2]; 2]);
}

fn check(ink: &Ink, doc: &Document, id: LayerId) {
    let strokes = doc.strokes(id, 0);
    for (i, s) in strokes.iter().enumerate() {
        let r = ink.stroke_range(i, 0).unwrap();
        assert_eq!(&ink.staged(0).1[r.start as usize..r.end as usize], &s[..], "stroke {i}");
    }
    assert!(ink.stroke_range(strokes.len(), 0).is_none());
}

#[test]
fn sync_tracks_local_and_remote_edits() {
    let mut rng = 0x2545F491u64;
    let mut next = move |n: u64| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng % n
    };
    let mut a = Document::new();
    let id = a.add_layer();
    let mut b = Document::load(&a.encode()).unwrap();
    let mut ink = Ink::default();
    let mut x = 0.0;
    for _ in 0..400 {
        let (me, other) = if next(3) == 0 { (&mut b, &mut a) } else { (&mut a, &mut b) };
        let n = me.layers().iter().find(|l| l.id == id).map_or(0, |l| l.strokes());
        match next(8) {
            0 if n > 0 => me.remove_stroke(id, next(n as u64) as u32),
            // Bursts past the parallel threshold.
            1 => (0..70).for_each(|_| {
                x += 7.0;
                me.add_stroke(id, &stroke(x));
            }),
            _ => {
                x += 7.0;
                me.add_stroke(id, &stroke(x));
            }
        }
        if next(2) == 0 {
            other.apply_update(&me.encode()).unwrap();
            me.apply_update(&other.encode()).unwrap();
        }
        if next(3) == 0 {
            ink.sync(&a, a.layers().iter().find(|l| l.id == id).unwrap());
            check(&ink, &a, id);
        }
    }
    ink.sync(&a, a.layers().iter().find(|l| l.id == id).unwrap());
    check(&ink, &a, id);
}

#[test]
fn parallel_extend_matches_sequential_add() {
    let strokes: Vec<_> = (0..300).map(|i| stroke(i as f32 * 7.0)).collect();
    let entries: Vec<_> = strokes.iter().enumerate().map(|(i, s)| (i % 50 != 7).then_some(s.as_slice())).collect();
    let (mut a, mut b) = (Ink::default(), Ink::default());
    for e in &entries {
        match e {
            Some(l0) => a.add(l0),
            None => a.skip(),
        }
    }
    b.extend(&entries);
    for k in 0..LEVELS {
        assert_eq!(a.staged(k), b.staged(k));
        assert_eq!(a.chunks.iter().map(|c| c.ranges[k].clone()).collect::<Vec<_>>(), b.chunks.iter().map(|c| c.ranges[k].clone()).collect::<Vec<_>>());
        assert!((0..300).all(|i| a.stroke_range(i, k) == b.stroke_range(i, k)));
    }
}
