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
    let mut pts: Vec<P3> = (0..10)
        .map(|i| [x + i as f32 * 5.0, (i as f32).sin() * 10.0, 2.0])
        .collect();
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
    exclude(&mut r, &mut [5..45]);
    assert_eq!(r, vec![0..5, 45..50]);
    let mut r = vec![0..10, 12..13];
    exclude(&mut r, &mut [100..200, 3..6, 0..3]);
    assert_eq!(r, vec![6..10, 12..13]);
    let mut r = vec![0..100];
    exclude(&mut r, &mut [80..90, 10..20, 40..50]);
    assert_eq!(r, vec![0..10, 20..40, 50..80, 90..100]);
}

#[test]
fn remove_zeroes_only_that_stroke_and_remaps_doc_indices() {
    let strokes = [stroke(0.0), stroke(100.0), stroke(200.0)];
    let mut ink = Ink::default();
    for s in &strokes {
        ink.add(s);
    }
    let before: Vec<Vec<[u32; 2]>> = (0..LEVELS).map(|k| ink.staged(k).1.to_vec()).collect();
    let ranges: Vec<_> = (0..LEVELS)
        .map(|k| ink.stroke_range(1, k).unwrap())
        .collect();

    // Still staged: zeroed in place, nothing queued for the GPU.
    ink.remove(1);
    assert!(ink.take_clears().is_empty());
    for k in 0..LEVELS {
        let (r, now) = (
            ranges[k].start as usize..ranges[k].end as usize,
            ink.staged(k).1,
        );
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
    assert_eq!(out.len(), l0.len());
    for (a, b) in l0.iter().zip(&out) {
        let ((pa, ca, ka), (pb, cb, kb)) = (unpack(*a), unpack(*b));
        assert_eq!((pb[0] - pa[0], pb[1] - pa[1], cb, kb), (16.0, -8.0, ca, ka));
    }
}

fn check(ink: &Ink, doc: &Document, id: LayerId) {
    let strokes = doc.strokes(id, 0);
    for (i, s) in strokes.iter().enumerate() {
        let r = ink.stroke_range(i, 0).unwrap();
        assert_eq!(
            &ink.staged(0).1[r.start as usize..r.end as usize],
            &s[..],
            "stroke {i}"
        );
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
        let (me, other) = if next(3) == 0 {
            (&mut b, &mut a)
        } else {
            (&mut a, &mut b)
        };
        let n = me
            .layers()
            .iter()
            .find(|l| l.id == id)
            .map_or(0, |l| l.strokes());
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
    let entries: Vec<_> = strokes
        .iter()
        .enumerate()
        .map(|(i, s)| (i % 50 != 7).then_some(s.as_slice()))
        .collect();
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
        assert_eq!(
            a.chunks
                .iter()
                .map(|c| c.ranges[k].clone())
                .collect::<Vec<_>>(),
            b.chunks
                .iter()
                .map(|c| c.ranges[k].clone())
                .collect::<Vec<_>>()
        );
        assert!((0..300).all(|i| a.stroke_range(i, k) == b.stroke_range(i, k)));
    }
}

#[test]
fn removing_a_run_of_uploaded_strokes_clears_it_once_per_level() {
    let mut ink = Ink::default();
    for x in [0.0, 100.0, 200.0, 300.0] {
        ink.add(&stroke(x));
    }
    let run = |k| ink.stroke_range(1, k).unwrap().start..ink.stroke_range(2, k).unwrap().end;
    let want: Vec<_> = (0..LEVELS).map(|k| (k, run(k))).collect();
    ink.clear_staged();
    ink.remove(2);
    ink.remove(1);
    let mut clears = ink.take_clears();
    clears.sort_by_key(|c| c.0);
    assert_eq!(clears, want);
}

type Levels = [Vec<[u32; 2]>; LEVELS];

// What GpuInk::sync does to the level buffers, in its order: upload staged, run moves, then clears.
fn flush(ink: &mut Ink, gpu: &mut Levels) -> Vec<LevelMove> {
    for (k, lv) in gpu.iter_mut().enumerate() {
        let (base, staged) = ink.staged(k);
        assert_eq!(base as usize, lv.len());
        lv.extend_from_slice(staged);
    }
    let moves = ink.take_moves();
    for m in &moves {
        for i in 0..m.len as usize {
            gpu[m.k][m.dst as usize + i] = shift(gpu[m.k][m.src as usize + i], m.by);
        }
    }
    for (k, r) in ink.take_clears() {
        gpu[k][r.start as usize..r.end as usize].fill([0; 2]);
    }
    ink.clear_staged();
    moves
}

fn records(ink: &Ink, gpu: &Levels, doc_index: usize) -> Levels {
    std::array::from_fn(|k| {
        let r = ink.stroke_range(doc_index, k).unwrap();
        let (base, staged) = ink.staged(k);
        (r.start..r.end)
            .map(|i| {
                if i < base {
                    gpu[k][i as usize]
                } else {
                    staged[(i - base) as usize]
                }
            })
            .collect()
    })
}

#[test]
fn a_moved_selection_keeps_its_levels_shifted_instead_of_rebuilding_them() {
    for uploaded in [true, false] {
        let mut doc = Document::new();
        let l = doc.add_layer();
        for x in [0.0, 100.0, 200.0, 300.0] {
            doc.add_stroke(l, &stroke(x));
        }
        let (mut ink, mut gpu) = (Ink::default(), Levels::default());
        ink.sync(&doc, &doc.layers()[0]);
        if uploaded {
            flush(&mut ink, &mut gpu);
        }
        let old = [records(&ink, &gpu, 1), records(&ink, &gpu, 2)];
        let was: Vec<_> = (0..LEVELS)
            .map(|k| ink.stroke_range(1, k).unwrap().start..ink.stroke_range(2, k).unwrap().end)
            .collect();

        assert_eq!(doc.translate_strokes(l, &[1, 2], [10.0, -5.0]), 2);
        ink.sync(&doc, &doc.layers()[0]);
        let moves = flush(&mut ink, &mut gpu);
        assert_eq!(
            moves.len(),
            if uploaded { LEVELS - 1 } else { 0 },
            "neighbours share one move per level"
        );

        let by = [160, -80];
        for (j, old) in [(2, &old[0]), (3, &old[1])] {
            let now = records(&ink, &gpu, j);
            assert_eq!(now[0], doc.stroke(l, j as u32).unwrap());
            for k in 1..LEVELS {
                assert_eq!(
                    now[k],
                    old[k].iter().map(|w| shift(*w, by)).collect::<Vec<_>>(),
                    "level {k}"
                );
            }
        }
        for (k, r) in was.into_iter().enumerate() {
            assert!(
                gpu[k]
                    .get(r.start as usize..r.end as usize)
                    .is_none_or(|s| s.iter().all(|w| *w == [0; 2]))
            );
        }
    }
}

#[test]
fn shift_matches_packing_the_moved_point() {
    for (x, y) in [(0.0, 0.0), (-3.5, 12.25), (1000.0625, -2000.5)] {
        let w = myelin_core::stroke::pack([x, y, 1.5], 7, true);
        assert_eq!(
            shift(w, [37, -91]),
            myelin_core::stroke::pack([x + 37.0 / 16.0, y - 91.0 / 16.0, 1.5], 7, true)
        );
    }
}

#[test]
fn drag_plan_hides_every_dragged_stroke_and_merges_translated_runs() {
    let mut doc = Document::new();
    let l = doc.add_layer();
    for x in [0.0, 100.0, 200.0, 300.0, 400.0] {
        doc.add_stroke(l, &stroke(x));
    }
    let mut ink = Ink::default();
    ink.sync(&doc, &doc.layers()[0]);
    let drag = |i: u32, to: [f32; 4]| {
        let base = doc
            .bounds(&myelin_core::doc::ElementHandle::Stroke { layer: l, index: i })
            .unwrap();
        StrokeDrag {
            layer: l,
            index: i,
            base,
            rect: [
                base[0] + to[0],
                base[1] + to[1],
                base[2] + to[2],
                base[3] + to[3],
            ],
        }
    };
    let total = ink.stroke_range(4, 0).unwrap().end;
    let at = |i: usize| ink.stroke_range(i, 0).unwrap();
    let (mut plan, mut ranges, mut moved) = (
        DragPlan::default(),
        std::iter::once(0..total).collect::<Vec<_>>(),
        Vec::new(),
    );

    let drags = [
        drag(1, [5.0, 5.0, 0.0, 0.0]),
        drag(2, [5.0, 5.0, 0.0, 0.0]),
        drag(4, [5.0, 5.0, 0.0, 0.0]),
    ];
    plan.start(&drags, 0);
    plan.layer(&doc, l, &ink, &drags, &mut ranges, &mut moved);
    assert_eq!(plan.by, [5.0, 5.0]);
    assert_eq!(moved, vec![at(1).start..at(2).end, at(4)]);
    assert_eq!(ranges, vec![at(0).start..at(1).start, at(3)]);
    assert!(plan.preview.is_empty());

    let drags = [
        drag(1, [5.0, 5.0, 0.0, 0.0]),
        drag(2, [5.0, 5.0, 20.0, 0.0]),
    ];
    ranges = std::iter::once(0..total).collect::<Vec<_>>();
    plan.start(&drags, 0);
    plan.layer(&doc, l, &ink, &drags, &mut ranges, &mut moved);
    assert_eq!(moved, vec![at(1)]);
    assert_eq!(ranges, vec![at(0).start..at(1).start, at(3).start..total]);
    assert!(!plan.preview.is_empty());
    plan.finish();
    assert_eq!(plan.preview.len() % 2, 0);
    assert_eq!(plan.preview[plan.preview.len() - 2..], [[0; 2]; 2]);
}

#[test]
fn highlights_batch_only_while_adjacent_and_apart() {
    use myelin_core::stroke::{HIGHLIGHT, pack_stroke};
    // Back and forth along a row, so each stroke covers itself and needs the highlight passes.
    let row = |x: f32, y: f32, color: u8| {
        pack_stroke(&[[x, y, 4.0], [x + 50.0, y, 4.0], [x, y + 1.0, 4.0]], color)
    };
    // A, B on separate rows batch; C crosses A; pen D breaks the run; E starts afresh.
    let strokes = [
        row(0.0, 0.0, HIGHLIGHT),
        row(0.0, 20.0, HIGHLIGHT),
        row(25.0, 0.0, HIGHLIGHT),
        row(0.0, 40.0, 1),
        row(0.0, 60.0, HIGHLIGHT),
    ];
    let mut records: Vec<[u32; 2]> = strokes.concat();
    records.extend([[0; 2]; 2]);
    let mut built = Highlights::default();
    built.rebuild(&records);
    assert_eq!(batches(&built, 0..15), [0..6, 6..9, 12..15]);
    let mut ink = Ink::default();
    for s in &strokes {
        ink.add(s);
    }
    assert_eq!(batches(ink.highlights(0), 0..15), batches(&built, 0..15));
}

fn batches(h: &Highlights, r: std::ops::Range<u32>) -> Vec<std::ops::Range<u32>> {
    h.split(r).filter(|p| p.1).map(|p| p.0).collect()
}

#[test]
fn split_clips_batches_to_the_range_and_keeps_adjacent_ones_apart() {
    let mut h = Highlights::default();
    // Batches 2..6, 6..9 (adjacent but overlapping bounds) and 12..15.
    h.push(2..6, [0.0, 0.0, 10.0, 10.0]);
    h.push(6..9, [5.0, 5.0, 15.0, 15.0]);
    h.push(12..15, [0.0, 0.0, 1.0, 1.0]);
    let parts = |r| h.split(r).collect::<Vec<_>>();
    assert_eq!(
        parts(4..13),
        [(4..6, true), (6..9, true), (9..12, false), (12..13, true)]
    );
    assert_eq!(
        parts(0..20),
        [
            (0..2, false),
            (2..6, true),
            (6..9, true),
            (9..12, false),
            (12..15, true),
            (15..20, false)
        ]
    );
    assert_eq!(parts(7..7), []);
    assert_eq!(parts(16..18), [(16..18, false)]);
}

#[test]
fn only_strokes_that_cover_themselves_need_highlight_passes() {
    use myelin_core::stroke::pack_stroke;
    use std::f32::consts::PI;
    let r = 18.0;
    let stroke = |pts: Vec<[f32; 2]>| {
        pack_stroke(&pts.iter().map(|p| [p[0], p[1], r]).collect::<Vec<_>>(), 0)
    };
    let arc = |radius: f32, turn: f32| {
        (0..=40)
            .map(|i| i as f32 / 40.0 * turn)
            .map(|a| [radius * a.cos(), radius * a.sin()])
            .collect::<Vec<_>>()
    };
    let line = (0..100).map(|i| [i as f32 * 3.0, 0.0]).collect::<Vec<_>>();
    let jittery = (0..100)
        .map(|i| [i as f32 * 1.5, if i % 2 == 0 { 0.3 } else { -0.3 }])
        .collect::<Vec<_>>();
    let wavy = (0..200)
        .map(|i| [i as f32 * 2.0, 4.0 * (i as f32 * 0.02).sin()])
        .collect::<Vec<_>>();
    assert!(!self_overlaps(&stroke(line)));
    assert!(!self_overlaps(&stroke(wavy)));
    assert!(
        self_overlaps(&stroke(jittery)),
        "a fine zigzag folds at the band's edges"
    );
    assert!(!self_overlaps(&stroke(arc(10.0 * r, 1.0))));
    assert!(
        !self_overlaps(&stroke(arc(2.0 * r, PI))),
        "a U-turn wider than the band"
    );
    assert!(
        self_overlaps(&stroke(arc(0.8 * r, PI))),
        "a U-turn tighter than the band folds"
    );
    assert!(
        self_overlaps(&stroke(arc(4.0 * r, 2.2 * PI))),
        "a loop crosses itself"
    );
    assert!(
        self_overlaps(&stroke(vec![[0.0, 0.0], [200.0, 0.0], [0.0, 5.0]])),
        "back and forth"
    );
    assert!(
        self_overlaps(&stroke(vec![
            [0.0, 0.0],
            [200.0, 0.0],
            [0.0, 3.0 * r],
            [200.0, 3.0 * r]
        ])),
        "a sharp corner folds"
    );
}

#[test]
fn a_moved_highlight_keeps_needing_the_passes_at_every_level() {
    use myelin_core::stroke::{HIGHLIGHT, pack_stroke};
    for uploaded in [true, false] {
        let mut doc = Document::new();
        let l = doc.add_layer();
        let scribble: Vec<P3> = (0..30)
            .map(|j| [if j % 2 == 0 { 0.0 } else { 300.0 }, j as f32 * 4.0, 18.0])
            .collect();
        doc.add_stroke(l, &pack_stroke(&scribble, HIGHLIGHT));
        let (mut ink, mut gpu) = (Ink::default(), Levels::default());
        ink.sync(&doc, &doc.layers()[0]);
        if uploaded {
            flush(&mut ink, &mut gpu);
        }
        assert!((0..LEVELS).all(|k| batches(ink.highlights(k), 0..u32::MAX).len() == 1));
        doc.translate_strokes(l, &[0], [10.0, -5.0]);
        ink.sync(&doc, &doc.layers()[0]);
        for k in 0..LEVELS {
            assert_eq!(
                batches(ink.highlights(k), 0..u32::MAX).last(),
                ink.stroke_range(0, k).as_ref(),
                "level {k}"
            );
        }
    }
}
