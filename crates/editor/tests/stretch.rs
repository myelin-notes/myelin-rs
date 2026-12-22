//! Ink stretched one way, by a side handle or by a corner with Shift.
use editor::session::{Handle, Phase, SELECT_PAD_PX, Session, Tool};
use myelin_core::{
    block::{BlockKind, Page},
    doc::{Document, ElementHandle, HistoryResult, LayerId},
    shape::Shape,
    stroke,
};
use std::f32::consts::FRAC_PI_4;

fn setup() -> (Document, Session, LayerId) {
    let mut s = Session::default();
    s.set_tool(Tool::Select);
    let mut d = Document::new();
    d.enable_canvas_history();
    let l = d.add_layer();
    (d, s, l)
}

fn gesture(s: &mut Session, d: &mut Document, path: &[[f32; 2]]) {
    d.canvas_undo_boundary();
    s.pointer(d, 1, Phase::Started, path[0], 0.5, false);
    for p in &path[1..] {
        s.pointer(d, 1, Phase::Moved, *p, 0.5, false);
    }
    s.pointer(d, 1, Phase::Ended, path[path.len() - 1], 0.5, false);
    d.canvas_undo_boundary();
}

/// A pen stroke down the diagonal of a 200 by 100 box at (100, 100), then selected.
fn ink(s: &mut Session, d: &mut Document) -> ElementHandle {
    s.set_tool(Tool::Pen);
    let path: Vec<_> = (0..=10)
        .map(|i| [100.0 + 20.0 * i as f32, 100.0 + 10.0 * i as f32])
        .collect();
    gesture(s, d, &path);
    s.set_tool(Tool::Select);
    gesture(s, d, &[[200.0, 150.0]]);
    s.selected.clone().expect("selected")
}

fn handle(s: &Session, d: &Document, h: Handle) -> [f32; 2] {
    s.outline(d).unwrap().handle(h, SELECT_PAD_PX)
}

fn drag(s: &mut Session, d: &mut Document, h: Handle, by: [f32; 2]) {
    let from = handle(s, d, h);
    let to = [from[0] + by[0], from[1] + by[1]];
    gesture(s, d, &[from, to]);
}

#[track_caller]
fn close(a: f32, b: f32, within: f32) {
    assert!((a - b).abs() <= within, "{a} != {b}");
}

/// The document as saved and reopened, and a peer that only ever got updates.
fn kept(d: &Document, peer: &mut Document) -> [Document; 2] {
    let has = peer.session(Document::FORMAT).unwrap().state_vector();
    let mut from = Document::load(&d.encode()).unwrap();
    let update = from.session(Document::FORMAT).unwrap().update_since(&has);
    peer.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    [
        Document::load(&d.encode()).unwrap(),
        Document::load(&peer.encode()).unwrap(),
    ]
}

#[test]
fn a_side_stretches_one_way_as_previewed_and_undoes_in_one_step() {
    let (mut d, mut s, _) = setup();
    let ink = ink(&mut s, &mut d);
    assert_eq!(s.handles(&d).len(), 8);
    let was = d.bounds(&ink).unwrap();
    let mut peer = Document::load(&d.encode()).unwrap();
    let from = handle(&s, &d, Handle::Right);
    let to = [from[0] + was[2], from[1] + 40.0];
    d.canvas_undo_boundary();
    s.pointer(&mut d, 1, Phase::Started, from, 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, to, 0.5, false);
    assert_eq!(d.bounds(&ink).unwrap(), was, "previewed, not written");
    let preview = s.stroke_drags(&d)[0].turn.expect("a map");
    assert_eq!(preview.linear(), [2.0, 0.0, 0.0, 1.0]);
    s.pointer(&mut d, 1, Phase::Ended, to, 0.5, false);
    d.canvas_undo_boundary();

    let now = d.bounds(&ink).unwrap();
    // The nib grows evenly, so the box is not quite twice as wide, and a little taller.
    close(now[2], was[2] * 2.0, 4.0);
    close(now[3], was[3], 4.0);
    close(now[0], was[0], 3.0);
    assert_eq!(d.layers()[0].strokes(), 1);
    for other in kept(&d, &mut peer) {
        assert_eq!(other.bounds(&ink).unwrap(), now);
        assert_eq!(other.ink_scale(&ink), [2.0, 1.0]);
    }
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(d.bounds(&ink).unwrap(), was);
    assert_eq!(d.ink_scale(&ink), [1.0, 1.0]);
}

#[test]
fn shift_frees_a_corner_and_nothing_mirrors() {
    let (mut d, mut s, _) = setup();
    let ink = ink(&mut s, &mut d);
    let was = d.bounds(&ink).unwrap();
    drag(&mut s, &mut d, Handle::BottomRight, [was[2], 0.0]);
    let [a, b] = d.ink_scale(&ink);
    close(a, 2.0, 1e-3);
    close(b, 2.0, 1e-3);
    d.replay_canvas_history(false);

    s.shift = true;
    drag(&mut s, &mut d, Handle::BottomRight, [was[2], -was[3] / 2.0]);
    let [a, b] = d.ink_scale(&ink);
    close(a, 2.0, 1e-3);
    close(b, 0.5, 1e-3);

    // Far past the other edge: the pin stops at a twentieth of the drawn size, however many drags.
    s.shift = false;
    for _ in 0..2 {
        drag(&mut s, &mut d, Handle::Right, [-2000.0, 0.0]);
        close(d.ink_scale(&ink)[0], 0.05, 1e-3);
    }
    let saved = Document::load(&d.encode()).unwrap();
    close(saved.ink_scale(&ink)[0], 0.05, 1e-3);
}

#[test]
fn turned_ink_stretches_along_its_own_axes() {
    let (mut d, mut s, _) = setup();
    let ink = ink(&mut s, &mut d);
    let (from, knob) = s.rotate_knob(&d).unwrap();
    let outline = s.outline(&d).unwrap();
    let centre = outline.point([0.5; 2], 0.0);
    let reach = centre[1] - knob[1];
    assert!(from[1] > knob[1]);
    s.shift = true;
    let to = [
        centre[0] + reach * FRAC_PI_4.sin(),
        centre[1] - reach * FRAC_PI_4.cos(),
    ];
    gesture(&mut s, &mut d, &[knob, to]);
    s.shift = false;
    let outline = s.outline(&d).unwrap();
    let was = outline.size();
    let fixed = outline.point([0.0, 0.5], 0.0);
    let along = [FRAC_PI_4.cos() * was[0], FRAC_PI_4.sin() * was[0]];
    drag(&mut s, &mut d, Handle::Right, along);
    close(d.ink_turn(&ink).unwrap(), FRAC_PI_4, 1e-3);
    let [a, b] = d.ink_scale(&ink);
    close(a, 2.0, 0.02);
    close(b, 1.0, 1e-3);
    let outline = s.outline(&d).unwrap();
    close(outline.size()[1], was[1], 4.0);
    let now = outline.point([0.0, 0.5], 0.0);
    close((now[0] - fixed[0]).hypot(now[1] - fixed[1]), 0.0, 4.0);
}

#[test]
fn attached_ink_stretches_and_stays_attached() {
    let (mut d, mut s, l) = setup();
    let kind = BlockKind::Page(Page::custom());
    let page = d.add_block(l, [0.0, 0.0, 600.0, 800.0], kind).unwrap();
    let line: Vec<_> = (0..=10)
        .map(|i| {
            let at = [100.0 + 20.0 * i as f32, 100.0 + 10.0 * i as f32, 2.0];
            stroke::pack(at, 0, i > 0)
        })
        .collect();
    let ink = d
        .add_anchored_stroke_geometry(page, &stroke::Geometry::Packed(line), 0, [0.0; 2])
        .unwrap();
    let was = d.bounds(&ink).unwrap();
    let middle = [was[0] + was[2] / 2.0, was[1] + was[3] / 2.0];
    gesture(&mut s, &mut d, &[middle]);
    assert_eq!(s.selected, Some(ink.clone()));
    assert_eq!(s.handles(&d).len(), 8);
    let mut peer = Document::load(&d.encode()).unwrap();
    drag(&mut s, &mut d, Handle::Bottom, [0.0, was[3]]);
    let now = d.bounds(&ink).unwrap();
    close(now[3], was[3] * 2.0, 4.0);
    close(now[2], was[2], 4.0);
    for other in kept(&d, &mut peer) {
        assert_eq!(other.bounds(&ink).unwrap(), now);
        assert!(other.anchored(&ink).is_some_and(|(p, _)| p == page));
    }
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(d.bounds(&ink).unwrap(), was);
}

#[test]
fn locked_ink_offers_nothing_and_a_late_lock_stops_the_write() {
    let (mut d, mut s, l) = setup();
    let ink = ink(&mut s, &mut d);
    let was = d.bounds(&ink).unwrap();
    let from = handle(&s, &d, Handle::Right);
    let to = [from[0] + 100.0, from[1]];
    s.pointer(&mut d, 1, Phase::Started, from, 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, to, 0.5, false);
    d.set_layer_locked(l, true);
    s.pointer(&mut d, 1, Phase::Ended, to, 0.5, false);
    assert_eq!(d.bounds(&ink).unwrap(), was);
    assert!(s.handles(&d).is_empty());
}

#[test]
fn a_mixed_selection_scales_evenly_whatever_shift_says() {
    let (mut d, mut s, l) = setup();
    let ink = ink(&mut s, &mut d);
    let kind = BlockKind::Shape {
        shape: Shape::Rect,
        color: 0,
        size: 2.0,
        dashed: false,
        filled: true,
    };
    let shape = d.add_block(l, [100.0, 250.0, 100.0, 100.0], kind).unwrap();
    gesture(&mut s, &mut d, &[[50.0, 50.0], [400.0, 400.0]]);
    assert_eq!(s.group().len(), 2);
    assert_eq!(
        s.handles(&d),
        [
            Handle::TopLeft,
            Handle::TopRight,
            Handle::BottomLeft,
            Handle::BottomRight
        ]
    );
    let [x, y, w, h] = s.group_rect(&d).unwrap();
    let from = [x + w + SELECT_PAD_PX, y + h + SELECT_PAD_PX];
    s.shift = true;
    gesture(&mut s, &mut d, &[from, [from[0] + w, from[1]]]);
    let [a, b] = d.ink_scale(&ink);
    close(a, 2.0, 1e-3);
    close(b, 2.0, 1e-3);
    let rect = d.find_block(shape).unwrap().1.rect;
    close(rect[2], 200.0, 1e-2);
    close(rect[3], 200.0, 1e-2);
}
