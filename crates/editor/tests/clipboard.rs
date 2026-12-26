use editor::session::{Phase, Session, Tool};
use myelin_core::{
    block::{BlockKind, Page},
    doc::{Document, ElementHandle},
    stroke::simplify,
};

const CENTER: [f32; 2] = [500.0, 400.0];

fn line(x: f32, y: f32) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..20).map(|i| [x + i as f32 * 5.0, y, 2.0]).collect();
    simplify(&mut pts, 1)
}

fn marquee(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    s.pointer(d, 1, Phase::Started, from, 0.5, false);
    s.pointer(d, 1, Phase::Moved, to, 0.5, false);
    s.pointer(d, 1, Phase::Ended, to, 0.5, false);
}

fn centre(d: &Document, e: &ElementHandle) -> [f32; 2] {
    let [x, y, w, h] = d.bounds(e).unwrap();
    [x + w / 2.0, y + h / 2.0]
}

#[test]
fn pastes_centre_on_the_view_and_repeats_cascade_until_the_copy_changes() {
    let mut d = Document::new();
    d.enable_canvas_history();
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0));
    let mut s = Session::default();
    s.set_tool(Tool::Select);
    assert!(s.copy(&d).is_none());
    marquee(&mut s, &mut d, [-10.0, -10.0], [200.0, 10.0]);
    let copied = s.copy(&d).unwrap();
    d.canvas_undo_boundary();

    let at = |s: &Session, d: &Document| centre(d, s.selected.as_ref().unwrap());
    let original = centre(&d, &ElementHandle::Stroke { layer: l, index: 0 });
    for n in 0..3 {
        assert!(s.paste(&mut d, &copied, CENTER));
        let nudge = 24.0 * n as f32;
        let got = at(&s, &d);
        assert!((got[0] - CENTER[0] - nudge).abs() < 0.1, "{got:?}");
        assert!((got[1] - CENTER[1] - nudge).abs() < 0.1, "{got:?}");
    }
    // Each paste is its own step.
    assert!(d.canvas_undo(false));
    assert_eq!(d.layers()[0].strokes(), 3);

    let again = s.copy(&d);
    assert!(again.is_none(), "undo leaves a stale handle unselected");
    marquee(&mut s, &mut d, [-10.0, -10.0], [200.0, 10.0]);
    let next = s.copy(&d).unwrap();
    assert!(s.paste(&mut d, &next, CENTER));
    assert!((at(&s, &d)[0] - CENTER[0]).abs() < 0.1);

    let before = d.layers()[0].strokes();
    assert!(s.duplicate(&mut d));
    assert_eq!(d.layers()[0].strokes(), before + 1);
    let duplicate = at(&s, &d);
    assert!((duplicate[0] - CENTER[0] - 24.0).abs() < 0.1 && original != duplicate);
}

#[test]
fn cut_spares_locked_elements_and_a_locked_layer_refuses_a_paste() {
    let mut d = Document::new();
    d.enable_canvas_history();
    let l = d.add_layer();
    d.add_stroke(l, &line(0.0, 0.0));
    let kind = BlockKind::Page(Page::custom());
    let page = d.add_block(l, [0.0, 100.0, 200.0, 200.0], kind).unwrap();
    d.add_anchored_stroke(page, &line(20.0, 150.0), 0, [20.0, 50.0], false, 0.0);
    d.canvas_undo_boundary();
    let mut s = Session::default();
    s.set_tool(Tool::Select);
    let locked = ElementHandle::Stroke { layer: l, index: 0 };
    s.selected = None;
    marquee(&mut s, &mut d, [-10.0, -10.0], [300.0, 400.0]);
    assert!(d.set_locked(&locked, true));

    let copied = s.cut(&mut d).unwrap();
    assert_eq!(d.layers()[0].strokes(), 1, "the locked stroke stays");
    assert!(d.blocks(l).is_empty());

    assert!(d.set_layer_locked(l, true));
    let before = d.encode();
    assert!(!s.paste(&mut d, &copied, CENTER));
    assert_eq!(d.encode(), before);
    assert!(d.set_layer_locked(l, false));

    assert!(s.paste(&mut d, &copied, CENTER));
    // The locked copy is left out of the group selection, as in the reference.
    // The page's ink comes back attached to the pasted page, which alone is selected.
    assert_eq!(d.layers()[0].strokes(), 2);
    let pasted = ElementHandle::Block(d.blocks(l)[0].id);
    assert_eq!((s.group().len(), &s.selected), (0, &Some(pasted)));
    let reopened = Document::load(&d.encode()).unwrap();
    assert_eq!(reopened.blocks(l).len(), 1);
    assert_eq!(reopened.layers()[0].strokes(), 2);
    let pasted = reopened.blocks(l)[0].id;
    assert_eq!(reopened.page_slots(pasted).len(), 1);
}
