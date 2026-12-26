use editor::ink::*;
use myelin_core::doc::{Document, LayerId};
use myelin_core::stroke::{P3, pack, simplify, unpack};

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
            2 if n > 0 => {
                me.translate_strokes(id, &[next(n as u64) as u32], [5., 9.]);
            }
            3 if n > 0 => {
                me.recolor_strokes(id, &[next(n as u64) as u32], 4);
            }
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
            other.apply_snapshot(&me.encode()).unwrap();
            me.apply_snapshot(&other.encode()).unwrap();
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

// Simulate GpuInk's upload, patch and clear order.
fn flush(ink: &mut Ink, gpu: &mut Levels) -> [usize; LEVELS] {
    let mut counts = [0; LEVELS];
    for (k, patches) in ink.take_patches().into_iter().enumerate() {
        let (base, staged) = ink.staged(k);
        let lv = &mut gpu[k];
        if base == 0 {
            lv.clear();
        }
        assert_eq!(base as usize, lv.len());
        lv.extend_from_slice(staged);
        counts[k] = patches.len();
        for (start, words) in patches {
            lv[start as usize..start as usize + words.len()].copy_from_slice(&words);
        }
    }
    for (k, r) in ink.take_clears() {
        gpu[k][r.start as usize..r.end as usize].fill([0; 2]);
    }
    ink.clear_staged();
    counts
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
fn moved_selection_patches_levels_in_place() {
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
        let before = records(&ink, &gpu, 3);
        assert_eq!(doc.translate_strokes(l, &[1, 2], [10.0, -5.0]), 2);
        ink.sync(&doc, &doc.layers()[0]);
        assert_eq!(flush(&mut ink, &mut gpu), [usize::from(uploaded); LEVELS]);
        assert_eq!(records(&ink, &gpu, 3), before);
        let mut fresh = Ink::default();
        fresh.sync(&doc, &doc.layers()[0]);
        for i in 0..4 {
            assert_eq!(
                records(&ink, &gpu, i),
                records(&fresh, &Levels::default(), i)
            );
        }
    }
}

#[test]
fn edits_follow_surviving_uuid_across_removal_and_update_chunk_visibility() {
    let mut doc = Document::new();
    let l = doc.add_layer();
    for x in [0., 100., 200.] {
        doc.add_stroke(l, &stroke(x));
    }
    let (mut ink, mut gpu) = (Ink::default(), Levels::default());
    ink.sync(&doc, &doc.layers()[0]);
    flush(&mut ink, &mut gpu);
    doc.translate_strokes(l, &[0, 1], [10000., 0.]);
    doc.remove_stroke(l, 0);
    doc.recolor_strokes(l, &[0], 3);
    ink.sync(&doc, &doc.layers()[0]);
    assert_eq!(flush(&mut ink, &mut gpu), [1; LEVELS]);
    let mut ranges = Vec::new();
    visible_ranges(&ink.chunks, 0, [10000., -100.], [11000., 100.], &mut ranges);
    assert!(!ranges.is_empty());
    for i in 0..2 {
        assert_eq!(records(&ink, &gpu, i)[0], doc.stroke(l, i as u32).unwrap());
    }
    ink.sync(&doc, &doc.layers()[0]);
    assert_eq!(flush(&mut ink, &mut gpu), [0; LEVELS]);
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
            turn: None,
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

#[test]
fn moving_one_highlight_into_a_neighbor_splits_their_batch() {
    use myelin_core::stroke::{HIGHLIGHT, pack_stroke};
    let mut doc = Document::new();
    let layer = doc.add_layer();
    for x in [0., 500., 1000.] {
        let pts: Vec<P3> = (0..30)
            .map(|j| {
                [
                    x + if j % 2 == 0 { 0.0 } else { 300.0 },
                    j as f32 * 4.0,
                    18.0,
                ]
            })
            .collect();
        doc.add_stroke(layer, &pack_stroke(&pts, HIGHLIGHT));
    }
    let mut ink = Ink::default();
    ink.sync(&doc, &doc.layers()[0]);
    assert_eq!(batches(ink.highlights(0), 0..u32::MAX).len(), 1);
    doc.translate_strokes(layer, &[1], [-500., 0.]);
    ink.sync(&doc, &doc.layers()[0]);
    assert_eq!(
        batches(ink.highlights(0), 0..u32::MAX),
        (0..3)
            .map(|i| ink.stroke_range(i, 0).unwrap())
            .collect::<Vec<_>>()
    );
}

#[test]
fn trimmed_slots_clear_the_unused_suffix_and_can_grow_back_without_reordering() {
    use myelin_core::stroke::pack_stroke;
    for uploaded in [false, true] {
        let mut doc = Document::new();
        let layer = doc.add_layer();
        let line = pack_stroke(&(0..16).map(|x| [x as f32, 0., 1.]).collect::<Vec<_>>(), 2);
        doc.add_stroke(layer, &line);
        doc.add_stroke(layer, &stroke(100.));
        let (mut ink, mut gpu) = (Ink::default(), Levels::default());
        ink.sync(&doc, &doc.layers()[0]);
        let other = records(&ink, &gpu, 1);
        if uploaded {
            flush(&mut ink, &mut gpu);
        }
        for len in [4, 8, 16] {
            assert!(doc.set_stroke_geometry(layer, 0, &line[..len]));
            ink.sync(&doc, &doc.layers()[0]);
            let patches = flush(&mut ink, &mut gpu);
            if uploaded || len > 4 {
                assert_eq!(patches, [1; LEVELS]);
            }
            assert_eq!(records(&ink, &gpu, 0)[0], line[..len]);
            assert_eq!(records(&ink, &gpu, 1), other);
            assert!(gpu[0][len..16].iter().all(|w| *w == [0; 2]));
        }
    }
}

#[test]
fn stale_view_rebuilds_when_the_bounded_edit_log_rolls_over() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    doc.add_stroke(layer, &stroke(0.));
    let (mut ink, mut gpu) = (Ink::default(), Levels::default());
    ink.sync(&doc, &doc.layers()[0]);
    flush(&mut ink, &mut gpu);
    for _ in 0..2100 {
        doc.translate_strokes(layer, &[0], [0.25, 0.]);
    }
    assert!(doc.layers()[0].edits_since(0).is_none());
    ink.sync(&doc, &doc.layers()[0]);
    flush(&mut ink, &mut gpu);
    assert_eq!(records(&ink, &gpu, 0)[0], doc.stroke(layer, 0).unwrap());
}

#[test]
fn cut_chunks_retain_stacking_across_uploads_peers_and_later_edits() {
    use myelin_core::stroke::pack_stroke;
    let mut source = Document::new();
    let layer = source.add_layer();
    for i in 0..60 {
        let x = i as f32 * 300.;
        source.add_stroke(
            layer,
            &pack_stroke(&[[x, 0., 1.], [x + 240., 0., 1.]], (i % 6) as u8),
        );
    }
    let mut peer = Document::load(&source.encode()).unwrap();
    let mut ink = Ink::default();
    let mut gpu = Levels::default();
    ink.sync(&peer, &peer.layers()[0]);
    flush(&mut ink, &mut gpu);
    let last = ink.stroke_range(59, 0).unwrap();
    let epoch = peer.layers()[0].epoch();
    for (step, circles) in [
        vec![([120., 0.], 5.), ([420., 0.], 5.), ([9120., 0.], 5.)],
        vec![([50., 0.], 5.)],
        vec![([510., 0.], 5.)],
        vec![([3600., 0.], 300.)],
        vec![],
    ]
    .into_iter()
    .enumerate()
    {
        if circles.is_empty() {
            source.translate_strokes(layer, &[0, 8, 20], [1., 3.]);
            source.recolor_strokes(layer, &[2, 11, 21], 5);
            source.add_stroke(layer, &stroke(19500.));
        } else {
            source.cut_strokes(layer, &circles);
        }
        peer.apply_snapshot(&source.encode()).unwrap();
        let l = &peer.layers()[0];
        assert_eq!(l.epoch(), epoch);
        ink.sync(&peer, l);
        assert_ne!(ink.staged(0).0, 0, "whole layer upload at step {step}");
        flush(&mut ink, &mut gpu);
        let mut fresh = Ink::default();
        fresh.sync(&peer, l);
        assert_eq!(peer.strokes(layer, 0), source.strokes(layer, 0));
        for i in 0..l.strokes() as usize {
            assert_eq!(
                records(&ink, &gpu, i),
                records(&fresh, &Levels::default(), i)
            );
        }
        for k in 0..LEVELS {
            let mut ranges = Vec::new();
            visible_ranges(&ink.chunks, k, [-1e6; 2], [1e6; 2], &mut ranges);
            let visible: Vec<_> = ranges
                .iter()
                .flat_map(|r| gpu[k][r.start as usize..r.end as usize].iter().copied())
                .collect();
            assert_eq!(visible, fresh.staged(k).1, "step {step}, LOD {k}");
        }
        if step == 0 {
            assert_eq!(ink.stroke_range(62, 0).unwrap(), last);
        }
    }
}

#[test]
fn drag_exclusion_handles_replacement_chunks_in_drawing_order() {
    let mut ranges = vec![90..110, 10..40, 50..80];
    exclude(&mut ranges, &mut [60..65, 12..14, 90..101, 20..21]);
    assert_eq!(ranges, [101..110, 10..12, 14..20, 21..40, 50..60, 65..80]);
}

#[test]
fn repeated_cuts_compact_and_a_view_can_skip_splices() {
    use myelin_core::stroke::pack_stroke;
    let mut doc = Document::new();
    let layer = doc.add_layer();
    for i in 0..30 {
        let points: Vec<_> = (0..240).map(|x| [x as f32, i as f32 * 20., 1.]).collect();
        doc.add_stroke(layer, &pack_stroke(&points, 1));
    }
    let mut ink = Ink::default();
    let mut gpu = Levels::default();
    ink.sync(&doc, &doc.layers()[0]);
    flush(&mut ink, &mut gpu);
    let mut compacted = false;
    for i in 1..=12 {
        doc.cut_strokes(layer, &[([i as f32 * 16., 0.], 2.)]);
        if i == 11 {
            continue;
        }
        let l = &doc.layers()[0];
        ink.sync(&doc, l);
        if i == 12 {
            assert_eq!(ink.staged(0).0, 0);
        } else {
            compacted |= ink.staged(0).0 == 0;
        }
        flush(&mut ink, &mut gpu);
        let mut fresh = Ink::default();
        fresh.sync(&doc, l);
        for slot in 0..l.strokes() as usize {
            assert_eq!(
                records(&ink, &gpu, slot),
                records(&fresh, &Levels::default(), slot)
            );
        }
    }
    assert!(compacted);
}

#[test]
fn cut_beside_a_malformed_slot_preserves_the_entire_chunk() {
    use myelin_core::stroke::pack_stroke;
    for x in [60., 460.] {
        let mut doc = Document::new();
        let layer = doc.add_layer();
        for start in [0., 200., 400.] {
            doc.add_stroke(
                layer,
                &pack_stroke(&[[start, 0., 1.], [start + 120., 0., 1.]], 1),
            );
        }
        let id = doc.stroke_id(layer, 1).unwrap();
        let mut snapshot = doc.encode();
        let at = snapshot
            .windows(16)
            .position(|b| b == id.as_bytes())
            .unwrap();
        snapshot[at..at + 16].fill(0);
        let mut doc = Document::load(&snapshot).unwrap();
        let mut ink = Ink::default();
        ink.sync(&doc, &doc.layers()[0]);
        assert!(ink.stroke_range(1, 0).is_none());
        doc.cut_strokes(layer, &[([x, 0.], 5.)]);
        ink.sync(&doc, &doc.layers()[0]);
        let mut fresh = Ink::default();
        fresh.sync(&doc, &doc.layers()[0]);
        for k in 0..LEVELS {
            let count = |projection: &Ink| {
                projection
                    .chunks
                    .iter()
                    .map(|c| c.ranges[k].len())
                    .sum::<usize>()
            };
            assert_eq!(count(&ink), count(&fresh));
        }
    }
}

#[test]
fn ordered_runs_clip_nonmonotonic_chunks_without_repacking() {
    use myelin_core::stroke::pack_stroke;
    let mut doc = Document::new();
    let layer = doc.add_layer();
    for i in 0..60 {
        let x = i as f32 * 300.;
        doc.add_stroke(layer, &pack_stroke(&[[x, 0., 1.], [x + 240., 0., 1.]], 1));
    }
    let mut ink = Ink::default();
    let mut gpu = Levels::default();
    ink.sync(&doc, &doc.layers()[0]);
    flush(&mut ink, &mut gpu);
    doc.cut_strokes(layer, &[([120., 0.], 5.), ([9120., 0.], 5.)]);
    ink.sync(&doc, &doc.layers()[0]);
    flush(&mut ink, &mut gpu);
    assert!(
        ink.chunks
            .windows(2)
            .any(|pair| pair[0].ranges[0].start > pair[1].ranges[0].start)
    );
    for k in 0..LEVELS {
        let mut ranges = Vec::new();
        let mut expected = Vec::new();
        for run in [31..32, 0..9, 32..62, 9..31] {
            ink.visible_run(run.clone(), k, [-1e6; 2], [1e6; 2], &mut ranges);
            for i in run {
                let r = ink.stroke_range(i as usize, k).unwrap();
                expected.extend_from_slice(&gpu[k][r.start as usize..r.end as usize]);
            }
        }
        let actual: Vec<_> = ranges
            .iter()
            .flat_map(|r| gpu[k][r.start as usize..r.end as usize].iter().copied())
            .collect();
        assert_eq!(expected, actual);
        assert!(ink.staged(k).1.is_empty());
        ranges.clear();
        ink.visible_run(20..50, k, [-10.; 2], [10.; 2], &mut ranges);
        assert!(ranges.is_empty());
    }
}

#[test]
fn reordered_strokes_keep_their_relative_order_during_group_drag() {
    use myelin_core::doc::ElementHandle;
    let mut doc = Document::new();
    let layer = doc.add_layer();
    for x in [0., 100.] {
        doc.add_stroke(layer, &stroke(x));
    }
    let mut ink = Ink::default();
    ink.sync(&doc, &doc.layers()[0]);
    ink.clear_staged();
    assert!(doc.reorder(layer, &[ElementHandle::Stroke { layer, index: 0 }], true));
    ink.sync(&doc, &doc.layers()[0]);
    for k in 0..LEVELS {
        assert!(ink.staged(k).1.is_empty());
    }
    let drags = [0, 1].map(|index| StrokeDrag {
        layer,
        index,
        base: [0., 0., 10., 10.],
        rect: [5., 5., 10., 10.],
        turn: None,
    });
    let mut plan = DragPlan::default();
    let mut moved = Vec::new();
    plan.start(&drags, 0);
    plan.layer(&doc, layer, &ink, &drags, &mut Vec::new(), &mut moved);
    assert_eq!(
        moved,
        [
            ink.stroke_range(1, 0).unwrap(),
            ink.stroke_range(0, 0).unwrap()
        ]
    );
}

#[test]
fn a_dashed_line_keeps_its_gaps_at_every_level() {
    let line: Vec<P3> = (0..=100).map(|i| [i as f32 * 10.0, 0.0, 2.0]).collect();
    let dashed = myelin_core::stroke::from_pen_points(&line, 1, Some(4.0)).unwrap();
    let myelin_core::stroke::Geometry::Packed(words) = &dashed else {
        panic!("packed")
    };
    let starts = |w: &[[u32; 2]]| -> Vec<P3> {
        w.iter()
            .map(|w| unpack(*w))
            .filter(|u| !u.2)
            .map(|u| u.0)
            .collect()
    };
    assert!(starts(words).len() > 10);
    let mut ink = Ink::default();
    ink.add(words);
    for k in 0..LEVELS {
        assert_eq!(starts(ink.staged(k).1), starts(words), "level {k}");
    }
}

#[test]
fn a_thicker_stroke_patches_its_coarse_slots_instead_of_rebuilding_the_layer() {
    use editor::pen::{Pen, StrokeBuilder};
    use myelin_core::doc::ElementHandle;

    let mut doc = Document::new();
    let layer = doc.add_layer();
    let mut builder = StrokeBuilder::new(Pen::default(), 0.5);
    for i in 0..300 {
        let t = i as f32 * 0.2;
        builder.point(
            [t * 6.0, (t * 0.4).sin() * 3.0],
            0.5 + 0.4 * (t * 2.0).sin(),
            4.0,
            false,
        );
    }
    let (record, _) = builder.finish_record().unwrap();
    doc.add_stroke_geometry(layer, &record).unwrap();
    let mut ink = Ink::default();
    ink.sync(&doc, &doc.layers()[0]);
    ink.clear_staged();

    doc.set_ink_thickness(&[ElementHandle::Stroke { layer, index: 0 }], 40.0);
    let mut rebuilt = Ink::default();
    rebuilt.sync(&doc, &doc.layers()[0]);
    assert!(
        (1..LEVELS).any(|k| rebuilt.total(k) > ink.total(k)),
        "the case needs a coarse level that outgrows its slot"
    );
    let before: [u32; LEVELS] = std::array::from_fn(|k| ink.total(k));
    ink.sync(&doc, &doc.layers()[0]);
    assert_eq!(std::array::from_fn(|k| ink.total(k)), before);
    assert!(ink.staged(0).1.is_empty(), "nothing was rebuilt");
    assert!(ink.take_patches().iter().all(|level| !level.is_empty()));
}

#[test]
fn a_broken_stroke_that_outgrows_a_coarse_slot_is_rebuilt_with_its_gaps() {
    let dashes = |height: f32| -> Vec<[u32; 2]> {
        (0..3)
            .flat_map(|d| {
                (0..20).map(move |i| {
                    let x = (d * 100 + i * 3) as f32;
                    pack([x, (i % 2) as f32 * height, 2.0], 1, i > 0)
                })
            })
            .collect()
    };
    let mut doc = Document::new();
    let layer = doc.add_layer();
    doc.add_stroke(layer, &dashes(0.0));
    let mut ink = Ink::default();
    ink.sync(&doc, &doc.layers()[0]);
    ink.clear_staged();

    assert!(doc.set_stroke_geometry(layer, 0, &dashes(60.0)));
    ink.sync(&doc, &doc.layers()[0]);
    let starts = |w: &[[u32; 2]]| w.iter().filter(|w| !unpack(**w).2).count();
    for k in 0..LEVELS {
        assert_eq!(starts(ink.staged(k).1), 3, "level {k}");
    }
}
