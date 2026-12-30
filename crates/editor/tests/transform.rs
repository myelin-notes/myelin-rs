//! Stored transforms and the gestures that write them, through real pointer events.
use std::f32::consts::{FRAC_PI_2, PI};

use editor::session::{Handle, Phase, SELECT_PAD_PX, Session, Tool, set_latex_size};
use myelin_core::{
    block::{BlockId, BlockKind, Sizing},
    camera::Rect,
    doc::{Document, ElementHandle, LayerId},
    shape::Shape,
    stroke,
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
    s.view = Rect::sized([800.0, 600.0]);
    s.fit_content(&d);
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
    set_latex_size(&mut d, id, 32.0);
    assert_eq!(s.latex_size(&d), Some(32.0));
    assert_eq!(block(&d, id).1, [1.0; 2]);
    let wide = block(&d, id).0[2];
    set_latex_size(&mut d, id, 1000.0);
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

/// A horizontal pen stroke from x 100 to 300 at y 200.
fn draw(s: &mut Session, d: &mut Document) -> ElementHandle {
    s.set_tool(Tool::Pen);
    gesture(
        s,
        d,
        &[
            [100.0, 200.0],
            [160.0, 200.0],
            [230.0, 200.0],
            [300.0, 200.0],
        ],
    );
    s.set_tool(Tool::Select);
    ElementHandle::Stroke {
        layer: d.layers()[0].id,
        index: d.layers()[0].strokes() - 1,
    }
}

#[test]
fn the_knob_turns_a_stroke_and_its_box_turns_with_it() {
    let (mut d, mut s, _) = setup();
    let ink = draw(&mut s, &mut d);
    click(&mut s, &mut d, [160.0, 200.0]);
    assert_eq!(s.selected, Some(ink.clone()));
    let flat = d.bounds(&ink).unwrap();
    let centre = [flat[0] + flat[2] / 2.0, flat[1] + flat[3] / 2.0];
    let from = knob(&s, &d);
    let reach = centre[1] - from[1];
    // 50 degrees with shift held lands on 45.
    let angle = 50f32.to_radians();
    let to = [
        centre[0] + reach * angle.sin(),
        centre[1] - reach * angle.cos(),
    ];
    s.shift = true;
    d.canvas_undo_boundary();
    s.pointer(&mut d, 1, Phase::Started, from, 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, to, 0.5, false);
    // Previewed, not yet written.
    assert_eq!(d.bounds(&ink).unwrap(), flat);
    assert!(s.stroke_drags(&d)[0].turn.is_some());
    let previewed = s.outline(&d).unwrap();
    s.pointer(&mut d, 1, Phase::Ended, to, 0.5, false);
    d.canvas_undo_boundary();
    s.shift = false;
    near([d.ink_turn(&ink).unwrap()], [PI / 4.0]);
    let outline = s.outline(&d).unwrap();
    let [w, h] = outline.size();
    // Turned points round to a sixteenth.
    assert!(
        (w - flat[2]).abs() < 0.2 && (h - flat[3]).abs() < 0.2,
        "{w} x {h}"
    );
    let [pw, ph] = previewed.size();
    assert!((pw - w).abs() < 0.2 && (ph - h).abs() < 0.2);
    near(outline.point([0.5; 2], 0.0), centre);
    // The box's own top edge runs along the stroke.
    let [a, b] = [[0.0, 0.0], [1.0, 0.0]].map(|f| outline.point(f, 0.0));
    near([(b[1] - a[1]).atan2(b[0] - a[0])], [PI / 4.0]);

    // A corner drag scales along those axes, keeping the angle.
    let corner = outline.handle(Handle::BottomRight, 6.0);
    let anchor = outline.point([0.0, 0.0], 0.0);
    let further = [0, 1].map(|i| anchor[i] + (corner[i] - anchor[i]) * 1.5);
    gesture(&mut s, &mut d, &[corner, further]);
    near([d.ink_turn(&ink).unwrap()], [PI / 4.0]);
    let grown = s.outline(&d).unwrap();
    assert!(grown.size()[0] > flat[2] * 1.3, "{:?}", grown.size());
    near(grown.point([0.0, 0.0], 0.0), anchor);

    assert!(d.replay_canvas_history(false) == myelin_core::doc::HistoryResult::Applied);
    assert!(d.replay_canvas_history(false) == myelin_core::doc::HistoryResult::Applied);
    assert_eq!(d.bounds(&ink).unwrap(), flat);
    assert_eq!(d.ink_turn(&ink), None);
}

#[test]
fn a_group_of_ink_and_a_shape_turns_as_one_step() {
    let (mut d, mut s, l) = setup();
    let ink = draw(&mut s, &mut d);
    let shaped = shape(&mut d, l, [160.0, 260.0, 80.0, 40.0]);
    let kind = BlockKind::Page(myelin_core::block::Page::custom());
    let page = d.add_block(l, [400.0, 0.0, 400.0, 600.0], kind).unwrap();
    let line = [450, 500, 550].map(|x| stroke::pack([x as f32, 100.0, 1.0], 0, x > 450));
    let line = stroke::Geometry::Packed(line.to_vec());
    let ElementHandle::Ink { id: on_page, .. } = d
        .add_anchored_stroke_geometry(page, &line, 0, [0.0; 2])
        .unwrap()
    else {
        panic!("ink");
    };
    let attached = ElementHandle::Ink { page, id: on_page };
    gesture(&mut s, &mut d, &[[50.0, 50.0], [600.0, 340.0]]);
    assert_eq!(s.group().len(), 3, "{:?}", s.group());
    let width = |d: &Document, e: &ElementHandle| d.bounds(e).unwrap();
    let before = [width(&d, &ink), width(&d, &attached)];
    let rect = block(&d, shaped).0;
    let [x, y, w, h] = s.group_rect(&d).unwrap();
    let centre = [x + w / 2.0, y + h / 2.0];
    let from = knob(&s, &d);
    let to = [centre[0] + (centre[1] - from[1]), centre[1]];
    gesture(&mut s, &mut d, &[from, to]);
    near([block(&d, shaped).2], [FRAC_PI_2]);
    let strokes = d.layers()[0].strokes();
    for (e, was) in s.group().to_vec().iter().zip(before) {
        if matches!(e, ElementHandle::Block(_)) {
            continue;
        }
        let now = d.bounds(e).unwrap();
        assert!(now[3] > now[2] * 3.0, "{e:?} {was:?} -> {now:?}");
    }
    assert_eq!(strokes, d.layers()[0].strokes());
    assert!(d.replay_canvas_history(false) == myelin_core::doc::HistoryResult::Applied);
    assert_eq!([width(&d, &ink), width(&d, &attached)], before);
    assert_eq!(block(&d, shaped), (rect, [1.0; 2], 0.0));
}

#[test]
fn dragging_a_widgets_edge_fixes_its_size_and_keeps_its_source_and_state() {
    let (mut d, mut s, l) = setup();
    let widget = |sizing| BlockKind::Widget {
        html: "<script>1</script>".into(),
        state: Some("[1]".into()),
        sizing,
    };
    let id = d
        .add_block(l, [100., 100., 300., 200.], widget(Sizing::Automatic))
        .unwrap();
    click(&mut s, &mut d, [200., 150.]);
    let from = s.outline(&d).unwrap().handle(Handle::BottomRight, 4.0);
    gesture(&mut s, &mut d, &[from, [from[0] + 60., from[1] + 40.]]);
    let kept = |d: &Document| d.find_block(id).unwrap().1.clone();
    near(kept(&d).rect, [100., 100., 360., 240.]);
    assert_eq!(kept(&d).kind, widget(Sizing::Manual));

    let from = s.outline(&d).unwrap().handle(Handle::BottomRight, 4.0);
    gesture(&mut s, &mut d, &[from, [110., 105.]]);
    near(kept(&d).rect, [100., 100., 160., 40.]);
    let reopened = Document::load(&d.encode()).unwrap();
    assert_eq!(kept(&reopened).kind, widget(Sizing::Manual));
}

#[test]
fn a_side_longer_than_the_view_is_grabbed_midway_along_its_visible_part() {
    let (mut d, mut s, l) = setup();
    let id = shape(&mut d, l, [100.0, 100.0, 200.0, 800.0]);
    click(&mut s, &mut d, [200.0, 200.0]);
    let at = |s: &Session, h| s.handle_at(&s.outline(&d).unwrap(), h);
    let rest = s.outline(&d).unwrap();
    let pad = 100.0 - at(&s, Handle::Left)[0];
    s.view = Rect::sized([220.0, 300.0]);
    near(at(&s, Handle::Left), [100.0 - pad, 200.0]);
    near(at(&s, Handle::Top), rest.handle(Handle::Top, pad));
    near(at(&s, Handle::TopLeft), rest.handle(Handle::TopLeft, pad));
    s.camera.offset = [0.0, -200.0];
    let left = at(&s, Handle::Left);
    near(left, [100.0 - pad, 350.0]);
    let press = [left[0], left[1] - 200.0];
    gesture(&mut s, &mut d, &[press, [press[0] - 50.0, press[1]]]);
    near(block(&d, id).0, [50.0, 100.0, 250.0, 800.0]);
}

#[test]
fn a_turned_side_keeps_its_handle_on_the_edge_and_in_view() {
    let (mut d, mut s, l) = setup();
    let id = shape(&mut d, l, [100.0, 100.0, 200.0, 2000.0]);
    d.edit_block_transform(id, None, None, Some(0.6));
    let centre = |d: &Document, p| d.find_block(id).unwrap().1.affine().unwrap().apply(p);
    let inside = centre(&d, [200.0, 400.0]);
    click(&mut s, &mut d, inside);
    s.camera.zoom = 2.0;
    s.camera.offset = [200.0 - inside[0], 200.0 - inside[1]];
    s.view = Rect::sized([800.0, 800.0]);
    let o = s.outline(&d).unwrap();
    let at = s.handle_at(&o, Handle::Left);
    let [a, b] =
        [Handle::TopLeft, Handle::BottomLeft].map(|h| o.handle(h, SELECT_PAD_PX / 2.0));
    let [x, y] = [0, 1].map(|i| at[i] + s.camera.offset[i]);
    assert!((0.0..=400.0).contains(&x) && (0.0..=400.0).contains(&y));
    let [u, v] = [[b[0] - a[0], b[1] - a[1]], [at[0] - a[0], at[1] - a[1]]];
    let off_edge = (u[0] * v[1] - u[1] * v[0]) / u[0].hypot(u[1]);
    assert!(off_edge.abs() < 0.05, "{off_edge}");
}
