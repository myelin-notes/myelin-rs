use myelin_core::{
    block::BlockKind,
    doc::{Document, ElementHandle},
    stroke::{bounds, pack_stroke, simplify, unpack},
};

fn line(x: f32, y: f32, color: u8) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..20).map(|i| [x + i as f32 * 5.0, y, 2.0]).collect();
    simplify(&mut pts, color)
}

fn stroke_at(layer: myelin_core::doc::LayerId, index: u32) -> Option<ElementHandle> {
    Some(ElementHandle::Stroke { layer, index })
}

#[test]
fn hit_picks_topmost_stroke_within_tolerance_and_skips_hidden() {
    let mut d = Document::new();
    let (lo, hi) = (d.add_layer(), d.add_layer());
    d.add_stroke(lo, &line(0.0, 0.0, 1));
    d.add_stroke(lo, &line(0.0, 0.0, 2));
    d.add_stroke(hi, &line(0.0, 100.0, 3));
    let hit = |d: &Document, p| d.hit(p, 6.0, true, |_| true);

    assert_eq!(hit(&d, [50.0, 1.0]), stroke_at(lo, 1));
    assert_eq!(hit(&d, [50.0, 100.0]), stroke_at(hi, 0));
    // Radius 2 plus 6 of tolerance.
    assert_eq!(hit(&d, [50.0, 7.9]), stroke_at(lo, 1));
    assert_eq!(hit(&d, [50.0, 8.5]), None);

    d.set_visible(hi, false);
    assert_eq!(hit(&d, [50.0, 100.0]), None);
}

#[test]
fn stroke_beats_block_below_it_in_the_same_layer() {
    let mut d = Document::new();
    let l = d.add_layer();
    let el = d
        .add_block(
            l,
            [0.0, -20.0, 200.0, 40.0],
            BlockKind::Latex {
                src: "x".into(),
                color: 0,
            },
        )
        .unwrap();
    d.add_stroke(l, &line(0.0, 0.0, 1));
    assert_eq!(d.hit([50.0, 0.0], 6.0, true, |_| true), stroke_at(l, 0));
    assert_eq!(
        d.hit([50.0, 15.0], 6.0, true, |_| true),
        Some(ElementHandle::Block(el))
    );
}

fn handle(layer: myelin_core::doc::LayerId, index: u32) -> ElementHandle {
    ElementHandle::Stroke { layer, index }
}

#[test]
fn translating_a_stroke_preserves_its_slot_and_logs_an_edit() {
    let mut d = Document::new();
    let l = d.add_layer();
    let (first, second) = (line(0.0, 0.0, 4), line(0.0, 50.0, 5));
    d.add_stroke(l, &first);
    d.add_stroke(l, &second);

    let [x, y, w, h] = d.bounds(&handle(l, 0)).unwrap();
    assert_eq!(
        d.set_rect(&handle(l, 0), [x + 20.0, y + 30.0, w, h]),
        Some(handle(l, 0))
    );
    assert_eq!(d.set_rect(&handle(l, 9), [0.0; 4]), None);
    let layer = &d.layers()[0];
    assert!(layer.removed().is_empty());
    assert_eq!(layer.edits_since(0).unwrap(), &[d.stroke_id(l, 0).unwrap()]);
    assert_eq!(layer.strokes(), 2);
    assert_eq!(d.stroke(l, 1), Some(second));
    let moved = d.stroke(l, 0).unwrap();
    for (a, b) in first.iter().zip(&moved) {
        let ((pa, ca, ka), (pb, cb, kb)) = (unpack(*a), unpack(*b));
        assert_eq!(
            (pb[0] - pa[0], pb[1] - pa[1], pb[2], cb, kb),
            (20.0, 30.0, pa[2], ca, ka)
        );
    }
}

#[test]
fn scaling_a_stroke_lands_its_bounds_on_the_rect() {
    let mut d = Document::new();
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0, 4));
    d.add_stroke(l, &line(0.0, 50.0, 4));
    let [x, y, w, h] = d.bounds(&handle(l, 0)).unwrap();
    let before = unpack(d.stroke(l, 0).unwrap()[0]).0[2];

    let new = d
        .set_rect(&handle(l, 0), [x + 10.0, y - 5.0, w * 2.0, h * 2.0])
        .unwrap();
    assert_eq!(new, handle(l, 0));
    assert_eq!(d.bounds(&new), Some([x + 10.0, y - 5.0, w * 2.0, h * 2.0]));
    assert_eq!(unpack(d.stroke(l, 0).unwrap()[0]).0[2], before * 2.0);
}

#[test]
fn zero_size_stroke_bounds_do_not_produce_nan() {
    let mut d = Document::new();
    let l = d.add_layer();
    d.add_stroke(l, &pack_stroke(&[[5.0, 5.0, 0.0]], 0));
    assert_eq!(d.bounds(&handle(l, 0)), Some([5.0, 5.0, 0.0, 0.0]));
    let new = d.set_rect(&handle(l, 0), [10.0, 10.0, 40.0, 40.0]).unwrap();
    assert_eq!(d.bounds(&new), Some([10.0, 10.0, 0.0, 0.0]));
}

#[test]
fn remove_stroke_target_keeps_bounds_in_sync() {
    let mut d = Document::new();
    let l = d.add_layer();
    for i in 0..3 {
        d.add_stroke(l, &line(0.0, i as f32 * 100.0, 1));
    }
    let b = d.layers()[0].stroke_bounds().to_vec();
    d.remove(&ElementHandle::Stroke { layer: l, index: 1 });
    let layer = &d.layers()[0];
    assert_eq!((layer.strokes(), layer.removed()), (2, &[1][..]));
    assert_eq!(layer.stroke_bounds(), [b[0], b[2]]);
    assert_eq!(d.strokes(l, 0).len(), 2);
    assert_eq!(d.stroke(l, 1).map(|s| bounds(&s)), Some(b[2]));
}

#[test]
fn one_sweep_splits_several_strokes_like_a_reload() {
    use myelin_core::stroke;
    let mut d = myelin_core::doc::Document::new();
    let layer = d.add_layer();
    for row in 0..3 {
        let points =
            [0, 1].map(|j| stroke::pack([j as f32 * 100., row as f32 * 20., 1.], 1, j != 0));
        d.add_stroke(layer, &points);
    }
    d.cut_strokes(layer, &[([25., 0.], 2.)]);
    d.cut_strokes(
        layer,
        &[([50., 0.], 2.), ([50., 20.], 2.), ([50., 40.], 2.)],
    );
    let drawn = |d: &myelin_core::doc::Document| {
        (0..d.layers()[0].strokes())
            .map(|i| {
                (
                    d.stroke_id(layer, i).unwrap(),
                    d.display_stroke(layer, i).unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(drawn(&d).len(), 7);
    let reloaded = myelin_core::doc::Document::load(&d.encode()).unwrap();
    assert!(drawn(&d) == drawn(&reloaded));
}
