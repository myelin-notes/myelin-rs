use myelin_core::{
    canvas::{Canvas, Phase, Selection, Tool},
    element::ElementKind,
    stroke::{simplify, unpack},
};

fn line(x: f32, y: f32, color: u8) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..20).map(|i| [x + i as f32 * 5.0, y, 2.0]).collect();
    simplify(&mut pts, color)
}

fn tap(c: &mut Canvas, p: [f32; 2]) {
    c.pointer(1, Phase::Started, p, 0.5, false);
    c.pointer(1, Phase::Ended, p, 0.5, false);
}

fn stroke_sel(layer: &str, index: u32) -> Option<Selection> {
    Some(Selection::Stroke { layer: layer.into(), index })
}

#[test]
fn tap_picks_topmost_stroke_within_tolerance_and_skips_hidden() {
    let mut c = Canvas::new();
    let (lo, hi) = (c.doc.add_layer(), c.doc.add_layer());
    c.doc.add_stroke(&lo, &line(0.0, 0.0, 1));
    c.doc.add_stroke(&lo, &line(0.0, 0.0, 2));
    c.doc.add_stroke(&hi, &line(0.0, 100.0, 3));
    c.set_tool(Tool::Select);

    tap(&mut c, [50.0, 1.0]);
    assert_eq!(c.selected, stroke_sel(&lo, 1));
    tap(&mut c, [50.0, 100.0]);
    assert_eq!(c.selected, stroke_sel(&hi, 0));
    // Radius 2 plus 6 px of slop at zoom 1.
    tap(&mut c, [50.0, 7.9]);
    assert_eq!(c.selected, stroke_sel(&lo, 1));
    tap(&mut c, [50.0, 8.5]);
    assert_eq!(c.selected, None);

    c.doc.set_visible(&hi, false);
    tap(&mut c, [50.0, 100.0]);
    assert_eq!(c.selected, None);
}

#[test]
fn stroke_beats_element_below_it_in_the_same_layer() {
    let mut c = Canvas::new();
    let l = c.doc.add_layer();
    let el = c.doc.add_element(&l, [0.0, -20.0, 200.0, 40.0], ElementKind::Latex { src: "x".into(), color: 0 }).unwrap();
    c.doc.add_stroke(&l, &line(0.0, 0.0, 1));
    c.set_tool(Tool::Select);
    tap(&mut c, [50.0, 0.0]);
    assert_eq!(c.selected, stroke_sel(&l, 0));
    tap(&mut c, [50.0, 15.0]);
    assert_eq!(c.selected, Some(Selection::Element(el)));
}

#[test]
fn move_commits_translated_points_on_top_and_logs_removal() {
    let mut c = Canvas::new();
    let l = c.doc.add_layer();
    let (first, second) = (line(0.0, 0.0, 4), line(0.0, 50.0, 5));
    c.doc.add_stroke(&l, &first);
    c.doc.add_stroke(&l, &second);
    c.set_tool(Tool::Select);

    c.pointer(1, Phase::Started, [50.0, 0.0], 0.5, false);
    c.pointer(1, Phase::Moved, [70.0, 30.0], 0.5, false);
    let before = c.doc.encode();
    assert_eq!(c.stroke_drag().map(|d| (d.1, d.2)), Some((0, [20.0, 30.0])));
    assert_eq!(c.doc.encode(), before);
    c.pointer(1, Phase::Ended, [70.0, 30.0], 0.5, false);

    assert!(c.stroke_drag().is_none());
    let layer = &c.doc.layers()[0];
    assert_eq!(layer.removed(), [0]);
    assert_eq!(layer.strokes(), 2);
    assert_eq!(c.doc.stroke(&l, 0), Some(second));
    let moved = c.doc.stroke(&l, 1).unwrap();
    for (a, b) in first.iter().zip(&moved) {
        let ((pa, ca, ka), (pb, cb, kb)) = (unpack(*a), unpack(*b));
        assert_eq!((pb[0] - pa[0], pb[1] - pa[1], pb[2], cb, kb), (20.0, 30.0, pa[2], ca, ka));
    }
    assert_eq!(c.selected, stroke_sel(&l, 1));
    assert_eq!(c.selected_stroke_bounds().unwrap(), c.doc.layers()[0].stroke_bounds()[1]);

    c.pointer(1, Phase::Started, [70.0, 30.0], 0.5, false);
    c.pointer(1, Phase::Moved, [900.0, 900.0], 0.5, false);
    c.pointer(1, Phase::Cancelled, [900.0, 900.0], 0.5, false);
    assert_eq!(c.doc.stroke(&l, 1), Some(moved));
}

#[test]
fn delete_removes_stroke_and_keeps_bounds_in_sync() {
    let mut c = Canvas::new();
    let l = c.doc.add_layer();
    for i in 0..3 {
        c.doc.add_stroke(&l, &line(0.0, i as f32 * 100.0, 1));
    }
    let bounds = c.doc.layers()[0].stroke_bounds().to_vec();
    c.set_tool(Tool::Select);
    tap(&mut c, [50.0, 100.0]);
    c.delete_selected();
    assert_eq!(c.selected, None);
    let layer = &c.doc.layers()[0];
    assert_eq!((layer.strokes(), layer.removed()), (2, &[1][..]));
    assert_eq!(layer.stroke_bounds(), [bounds[0], bounds[2]]);
    assert_eq!(c.doc.strokes(&l, 0).len(), 2);
    assert_eq!(c.doc.stroke(&l, 1).map(|s| myelin_core::stroke::bounds(&s)), Some(bounds[2]));
}

#[test]
fn remote_update_invalidates_stroke_selection() {
    let mut c = Canvas::new();
    let l = c.doc.add_layer();
    c.doc.add_stroke(&l, &line(0.0, 0.0, 1));
    c.set_tool(Tool::Select);
    tap(&mut c, [50.0, 0.0]);
    assert!(c.selected_stroke().is_some());
    let update = c.doc.encode();
    c.doc.apply_update(&update).unwrap();
    assert!(c.selected_stroke().is_none());
}

#[test]
fn jitter_within_tap_slop_does_not_move_stroke() {
    let mut c = Canvas::new();
    let l = c.doc.add_layer();
    c.doc.add_stroke(&l, &line(0.0, 0.0, 1));
    c.doc.add_stroke(&l, &line(0.0, 50.0, 1));
    c.set_tool(Tool::Select);
    c.pointer(1, Phase::Started, [50.0, 0.0], 0.5, false);
    c.pointer(1, Phase::Moved, [53.0, 2.0], 0.5, false);
    c.pointer(1, Phase::Ended, [53.0, 2.0], 0.5, false);
    assert!(c.doc.layers()[0].removed().is_empty());
    assert_eq!(c.selected, stroke_sel(&l, 0));
}
