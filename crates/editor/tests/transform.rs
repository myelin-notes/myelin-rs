//! Stored transforms and the gestures that write them, through real pointer events.
use std::f32::consts::{FRAC_PI_2, PI};

use editor::session::{Handle, Phase, Session, Tool};
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle, LayerId},
    shape::Shape,
};
use web_time::Instant;

fn rect_shape() -> BlockKind {
    BlockKind::Shape {
        shape: Shape::Rect,
        color: 0,
        size: 2.0,
        dashed: false,
        filled: true,
    }
}

fn setup() -> (Document, Session, LayerId) {
    let mut s = Session::default();
    s.set_tool(Tool::Select);
    let mut d = Document::new();
    d.enable_canvas_history();
    let l = d.add_layer();
    (d, s, l)
}

fn shape(d: &mut Document, l: LayerId, rect: [f32; 4]) -> BlockId {
    d.add_block(l, rect, rect_shape()).unwrap()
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

fn click(s: &mut Session, d: &mut Document, at: [f32; 2]) {
    gesture(s, d, &[at]);
}

fn knob(s: &Session, d: &Document) -> [f32; 2] {
    s.rotate_knob(d).expect("rotatable").1
}

fn block(d: &Document, id: BlockId) -> ([f32; 4], [f32; 2], f32) {
    let b = d.find_block(id).unwrap().1;
    (b.rect, b.transform.scale(), b.transform.radians())
}

#[track_caller]
fn near<const N: usize>(a: [f32; N], b: [f32; N]) {
    assert!(
        a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 0.05),
        "{a:?} != {b:?}"
    );
}

fn shown(s: &Session, d: &Document, id: BlockId) -> [f32; 4] {
    s.rect(d, &ElementHandle::Block(id)).unwrap()
}

#[test]
fn the_knob_turns_about_the_centre_and_the_turned_box_is_what_is_hit() {
    let (mut d, mut s, l) = setup();
    let id = shape(&mut d, l, [100.0, 100.0, 200.0, 40.0]);
    click(&mut s, &mut d, [200.0, 120.0]);
    let from = knob(&s, &d);
    // A quarter turn: the knob swings from above the centre to its right.
    let to = [200.0 + (120.0 - from[1]), 120.0];
    gesture(&mut s, &mut d, &[from, to]);
    let (rect, _, radians) = block(&d, id);
    near([radians], [FRAC_PI_2]);
    near(shown(&s, &d, id), [180.0, 20.0, 40.0, 200.0]);
    near([rect[2], rect[3]], [200.0, 40.0]);

    let reopened = Document::load(&d.encode()).unwrap();
    assert_eq!(block(&reopened, id), block(&d, id));

    click(&mut s, &mut d, [500.0, 500.0]);
    click(&mut s, &mut d, [110.0, 120.0]);
    assert_eq!(s.selected, None, "where it was is empty now");
    click(&mut s, &mut d, [200.0, 30.0]);
    assert_eq!(s.selected, Some(ElementHandle::Block(id)));

    assert!(d.canvas_undo(false));
    assert_eq!(block(&d, id), ([100.0, 100.0, 200.0, 40.0], [1.0; 2], 0.0));
}

#[test]
fn shift_snaps_the_angle_to_fifteen_degrees() {
    let (mut d, mut s, l) = setup();
    let id = shape(&mut d, l, [100.0, 100.0, 100.0, 100.0]);
    click(&mut s, &mut d, [150.0, 150.0]);
    let from = knob(&s, &d);
    let r = 150.0 - from[1];
    let a = -FRAC_PI_2 + 38f32.to_radians();
    s.shift = true;
    gesture(
        &mut s,
        &mut d,
        &[from, [150.0 + r * a.cos(), 150.0 + r * a.sin()]],
    );
    near([block(&d, id).2], [PI / 4.0]);
}

#[test]
fn resizing_a_turned_box_keeps_the_opposite_corner_where_it_shows() {
    let (mut d, mut s, l) = setup();
    let id = shape(&mut d, l, [100.0, 100.0, 120.0, 60.0]);
    d.edit_block_transform(id, None, None, Some(0.6));
    let corner = |d: &Document| {
        let b = d.find_block(id).unwrap().1;
        b.affine().unwrap().apply([b.rect[0], b.rect[1]])
    };
    let before = corner(&d);
    let b = d.find_block(id).unwrap().1.clone();
    let centre = b.affine().unwrap().apply([160.0, 130.0]);
    click(&mut s, &mut d, centre);
    let o = s.outline(&d).unwrap();
    let from = o.handle(Handle::BottomRight, 4.0);
    let to = [from[0] + 40.0, from[1] + 50.0];
    gesture(&mut s, &mut d, &[from, to]);
    let (rect, scale, radians) = block(&d, id);
    near([radians], [0.6]);
    assert_eq!(scale, [1.0; 2], "shapes bake their size");
    assert!(rect[2] > 130.0);
    near([rect[2] / rect[3]], [2.0]);
    near(corner(&d), before);
}

#[test]
fn a_group_scales_about_the_opposite_corner_and_turns_about_its_centre() {
    let (mut d, mut s, l) = setup();
    let a = shape(&mut d, l, [100.0, 100.0, 40.0, 40.0]);
    let b = shape(&mut d, l, [200.0, 100.0, 40.0, 40.0]);
    let held = shape(&mut d, l, [150.0, 160.0, 20.0, 20.0]);
    gesture(&mut s, &mut d, &[[50.0, 50.0], [300.0, 300.0]]);
    assert_eq!(s.group().len(), 3);
    // Locked by someone else while selected.
    d.set_locked(&ElementHandle::Block(held), true);
    d.canvas_undo_boundary();
    let [x, y, w, h] = s.group_rect(&d).unwrap();
    let from = [x + w + 4.0, y + h + 4.0];
    gesture(&mut s, &mut d, &[from, [from[0] + w, from[1] + h]]);
    near(block(&d, a).0, [100.0, 100.0, 80.0, 80.0]);
    near(block(&d, b).0, [300.0, 100.0, 80.0, 80.0]);
    assert_eq!(block(&d, held).0, [150.0, 160.0, 20.0, 20.0]);
    assert!(d.canvas_undo(false));
    near(block(&d, b).0, [200.0, 100.0, 40.0, 40.0]);

    gesture(&mut s, &mut d, &[[50.0, 50.0], [300.0, 300.0]]);
    let [x, y, w, h] = s.group_rect(&d).unwrap();
    let pivot = [x + w / 2.0, y + h / 2.0];
    let from = knob(&s, &d);
    s.shift = true;
    gesture(
        &mut s,
        &mut d,
        &[from, [pivot[0], pivot[1] + (pivot[1] - from[1])]],
    );
    near([block(&d, a).2.abs(), block(&d, b).2.abs()], [PI, PI]);
    // Shown where the half turn about the group's centre puts it.
    near(
        shown(&s, &d, a),
        [2.0 * pivot[0] - 140.0, 2.0 * pivot[1] - 140.0, 40.0, 40.0],
    );
    assert_eq!(block(&d, held).2, 0.0);
}

#[test]
fn a_move_on_one_peer_and_a_turn_on_another_both_survive() {
    let (mut d, mut s, l) = setup();
    let id = shape(&mut d, l, [100.0, 100.0, 100.0, 100.0]);
    let mut other = Document::load(&d.encode()).unwrap();
    let mut t = Session::default();
    t.set_tool(Tool::Select);
    let (mine, theirs) = (
        d.session(Document::FORMAT).unwrap().state_vector(),
        other.session(Document::FORMAT).unwrap().state_vector(),
    );

    click(&mut s, &mut d, [150.0, 150.0]);
    gesture(&mut s, &mut d, &[[150.0, 150.0], [180.0, 150.0]]);
    click(&mut t, &mut other, [150.0, 150.0]);
    let from = knob(&t, &other);
    gesture(
        &mut t,
        &mut other,
        &[from, [150.0 + (150.0 - from[1]), 150.0]],
    );

    let up = d.session(Document::FORMAT).unwrap().update_since(&mine);
    let down = other
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&theirs);
    d.session(Document::FORMAT)
        .unwrap()
        .apply_update(&down)
        .unwrap();
    other
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&up)
        .unwrap();
    for doc in [&d, &other] {
        let (rect, _, radians) = block(doc, id);
        near(rect, [130.0, 100.0, 100.0, 100.0]);
        near([radians], [FRAC_PI_2]);
    }
}

#[test]
fn collapsed_and_huge_transforms_leave_neighbours_usable() {
    let (mut d, mut s, l) = setup();
    let flat = shape(&mut d, l, [0.0, 0.0, 50.0, 50.0]);
    let text = BlockKind::Text {
        text: "a".into(),
        size: 14.0,
        color: 0,
    };
    let huge = d.add_block(l, [0.0, 0.0, 50.0, 50.0], text).unwrap();
    let fine = shape(&mut d, l, [200.0, 200.0, 50.0, 50.0]);
    // The huge one is turned to cover only what lies up and left of the origin.
    d.edit_block_transform(flat, None, Some([0.0, 1.0]), None);
    d.edit_block_transform(huge, None, Some([f32::MAX, f32::MAX]), Some(PI));
    gesture(&mut s, &mut d, &[[150.0, 150.0], [300.0, 300.0]]);
    assert_eq!(s.selected, Some(ElementHandle::Block(fine)));
    click(&mut s, &mut d, [225.0, 225.0]);
    assert_eq!(s.selected, Some(ElementHandle::Block(fine)));
    s.fit_content(&d, [800.0, 600.0]);
    assert!(s.camera.zoom.is_finite() && s.camera.offset.iter().all(|v| v.is_finite()));
}

#[test]
fn a_finger_drags_what_is_selected_and_pans_elsewhere() {
    let (mut d, mut s, l) = setup();
    let id = shape(&mut d, l, [100.0, 100.0, 100.0, 100.0]);
    click(&mut s, &mut d, [150.0, 150.0]);
    let now = Instant::now();
    let drag = |s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]| {
        s.touch(d, 7, Phase::Started, from, now);
        s.touch(d, 7, Phase::Moved, to, now);
        s.touch(d, 7, Phase::Ended, to, now);
    };
    drag(&mut s, &mut d, [150.0, 150.0], [170.0, 150.0]);
    near(block(&d, id).0, [120.0, 100.0, 100.0, 100.0]);
    assert_eq!(s.camera.offset, [0.0; 2]);
    drag(&mut s, &mut d, [500.0, 500.0], [530.0, 500.0]);
    near(block(&d, id).0, [120.0, 100.0, 100.0, 100.0]);
    assert_ne!(s.camera.offset, [0.0; 2]);
}

#[test]
fn a_formula_resizes_by_font_size() {
    let (mut d, mut s, l) = setup();
    let id = d
        .add_block(
            l,
            [100.0, 100.0, 40.0, 20.0],
            BlockKind::Latex {
                src: "x^2".into(),
                color: 0,
            },
        )
        .unwrap();
    d.edit_block_transform(id, None, Some([2.0, 2.0]), None);
    click(&mut s, &mut d, [110.0, 110.0]);
    s.set_latex_size(&mut d, 32.0);
    assert_eq!(s.latex_size(&d), Some(32.0));
    assert_eq!(block(&d, id).1, [1.0; 2]);
    let wide = block(&d, id).0[2];
    s.set_latex_size(&mut d, 1000.0);
    assert_eq!(s.latex_size(&d), Some(72.0));
    near([block(&d, id).0[2] / wide], [72.0 / 32.0]);
}

#[test]
fn pen_ink_on_a_turned_frame_shows_where_it_was_drawn() {
    let (mut d, mut s, l) = setup();
    let blob = d.blobs.insert(b"turned pdf".as_slice().into());
    let pages = vec![[200.0, 200.0]];
    let pdf = d
        .add_block(l, [0.0, 0.0, 200.0, 200.0], BlockKind::Pdf { blob, pages })
        .unwrap();
    d.edit_block_transform(pdf, Some([300.0, 50.0]), Some([2.0; 2]), Some(FRAC_PI_2));
    s.set_tool(Tool::Pen);
    // The turned page covers x -100..300 and y 50..450.
    gesture(
        &mut s,
        &mut d,
        &[[0.0, 300.0], [40.0, 300.0], [80.0, 300.0]],
    );
    let ink = d.pdf_ink();
    assert_eq!((ink.len(), d.layers()[0].strokes()), (1, 0));
    let e = ElementHandle::Ink {
        page: pdf,
        id: ink[0].id,
    };
    let [x, y, w, h] = d.bounds(&e).unwrap();
    assert!((x + w / 2.0 - 40.0).abs() < 2.0 && (y + h / 2.0 - 300.0).abs() < 2.0);
    assert!((80.0..100.0).contains(&w) && h < 20.0, "{w} x {h}");
}
