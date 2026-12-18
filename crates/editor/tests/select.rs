use editor::session::{Phase, SelectMode, Session, Tool};
use myelin_core::{
    block::{BlockKind, Page},
    doc::{Document, ElementHandle, LayerId},
    stroke::simplify,
};

fn line(x: f32, y: f32) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..20).map(|i| [x + i as f32 * 5.0, y, 2.0]).collect();
    simplify(&mut pts, 1)
}

fn text() -> BlockKind {
    BlockKind::Text {
        text: "a".into(),
        size: 24.0,
        color: 0,
    }
}

fn setup() -> (Document, Session, LayerId) {
    let mut s = Session::default();
    s.set_tool(Tool::Select);
    let mut d = Document::new();
    let l = d.add_layer();
    (d, s, l)
}

fn gesture(s: &mut Session, d: &mut Document, path: &[[f32; 2]]) {
    s.pointer(d, 1, Phase::Started, path[0], 0.5, false);
    for p in &path[1..] {
        s.pointer(d, 1, Phase::Moved, *p, 0.5, false);
    }
    s.pointer(d, 1, Phase::Ended, path[path.len() - 1], 0.5, false);
}

fn sorted(mut v: Vec<ElementHandle>) -> Vec<ElementHandle> {
    v.sort_by_key(|e| format!("{e:?}"));
    v
}

#[test]
fn marquee_catches_what_it_touches_and_a_single_catch_is_a_plain_selection() {
    let (mut d, mut s, l) = setup();
    d.add_stroke(l, &line(0.0, 0.0));
    d.add_stroke(l, &line(0.0, 300.0));
    let b = d.add_block(l, [200.0, 0.0, 50.0, 50.0], text()).unwrap();

    gesture(&mut s, &mut d, &[[-20.0, -20.0], [210.0, 10.0]]);
    assert_eq!(s.selected, None);
    assert_eq!(
        sorted(s.group().to_vec()),
        sorted(vec![
            ElementHandle::Stroke { layer: l, index: 0 },
            ElementHandle::Block(b)
        ])
    );

    gesture(&mut s, &mut d, &[[-20.0, 280.0], [30.0, 320.0]]);
    assert!(s.group().is_empty());
    assert_eq!(
        s.selected,
        Some(ElementHandle::Stroke { layer: l, index: 1 })
    );
}

#[test]
fn lasso_catches_by_centre() {
    let (mut d, mut s, l) = setup();
    let inside = d.add_block(l, [40.0, 40.0, 20.0, 20.0], text()).unwrap();
    let a = d.add_block(l, [140.0, 40.0, 20.0, 20.0], text()).unwrap();
    // Overlaps the lasso but its centre is outside.
    d.add_block(l, [90.0, 90.0, 60.0, 60.0], text()).unwrap();
    s.select_mode = SelectMode::Lasso;
    // An L shape: covers (0..200, 0..100) and (0..100, 100..200).
    gesture(
        &mut s,
        &mut d,
        &[
            [0.0, 0.0],
            [200.0, 0.0],
            [200.0, 100.0],
            [100.0, 100.0],
            [100.0, 200.0],
            [0.0, 200.0],
        ],
    );
    assert_eq!(
        sorted(s.group().to_vec()),
        sorted(vec![ElementHandle::Block(inside), ElementHandle::Block(a)])
    );
}

#[test]
fn group_moves_together_and_stays_selected() {
    let (mut d, mut s, l) = setup();
    for i in 0..4 {
        d.add_stroke(l, &line(0.0, i as f32 * 100.0));
    }
    let b = d.add_block(l, [0.0, 150.0, 40.0, 20.0], text()).unwrap();
    // Catches strokes 1 and 2 and the block, not 0 or 3.
    gesture(&mut s, &mut d, &[[-10.0, 90.0], [120.0, 210.0]]);
    assert_eq!(s.group().len(), 3);
    let before: Vec<_> = [1, 2]
        .map(|i| {
            d.bounds(&ElementHandle::Stroke { layer: l, index: i })
                .unwrap()
        })
        .into();

    s.pointer(&mut d, 1, Phase::Started, [50.0, 100.0], 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, [550.0, 100.0], 0.5, false);
    assert_eq!(
        d.find_block(b).unwrap().1.rect[0],
        0.0,
        "uncommitted while dragging"
    );
    assert_eq!(s.stroke_drags(&d).len(), 2);
    s.pointer(&mut d, 1, Phase::Ended, [550.0, 100.0], 0.5, false);

    assert_eq!(d.find_block(b).unwrap().1.rect, [500.0, 150.0, 40.0, 20.0]);
    let mut after: Vec<_> = s
        .group()
        .iter()
        .filter(|e| matches!(e, ElementHandle::Stroke { .. }))
        .map(|e| d.bounds(e).unwrap())
        .collect();
    after.sort_by(|a, b| a[1].total_cmp(&b[1]));
    for (a, b) in before.iter().zip(&after) {
        assert!(
            (b[0] - a[0] - 500.0).abs() < 0.5 && (b[1] - a[1]).abs() < 0.5,
            "{a:?} -> {b:?}"
        );
    }
    assert_eq!(s.group().len(), 3);
    // The untouched strokes stayed put.
    assert_eq!(
        d.bounds(&ElementHandle::Stroke { layer: l, index: 0 })
            .unwrap()[0],
        before[0][0]
    );
}

#[test]
fn group_delete_removes_exactly_the_group() {
    let (mut d, mut s, l) = setup();
    for i in 0..4 {
        d.add_stroke(l, &line(0.0, i as f32 * 100.0));
    }
    gesture(&mut s, &mut d, &[[-10.0, 90.0], [120.0, 210.0]]);
    s.delete_selected(&mut d);
    assert!(s.group().is_empty());
    let ys: Vec<f32> = d.layers()[0]
        .stroke_bounds()
        .iter()
        .map(|b| b[1].round())
        .collect();
    assert_eq!(ys.len(), 2);
    assert!(ys[0] < 50.0 && ys[1] > 250.0, "{ys:?}");
}

#[test]
fn drag_on_an_unselected_page_sweeps_and_falls_back_to_the_page() {
    let (mut d, mut s, l) = setup();
    let page = d
        .add_block(l, [0.0, 0.0, 600.0, 800.0], BlockKind::Page(Page::custom()))
        .unwrap();
    d.add_stroke(l, &line(100.0, 100.0));

    gesture(&mut s, &mut d, &[[50.0, 50.0], [250.0, 150.0]]);
    assert_eq!(d.find_block(page).unwrap().1.rect[0], 0.0);
    assert_eq!(
        s.selected,
        Some(ElementHandle::Stroke { layer: l, index: 0 })
    );

    gesture(&mut s, &mut d, &[[300.0, 400.0], [350.0, 450.0]]);
    assert_eq!(s.selected, Some(ElementHandle::Block(page)));

    // Once selected, the page drags as before.
    gesture(&mut s, &mut d, &[[300.0, 400.0], [350.0, 450.0]]);
    assert_eq!(d.find_block(page).unwrap().1.rect[..2], [50.0, 50.0]);
}

fn tap(s: &mut Session, d: &mut Document, at: [f32; 2]) {
    gesture(s, d, &[at]);
}

#[test]
fn in_touch_layout_taps_pass_through_strokes_and_shapes_but_a_swept_one_still_drags() {
    use myelin_core::shape::Shape;
    let (mut d, mut s, l) = setup();
    s.tap_through_ink = true;
    d.add_stroke(l, &line(0.0, 0.0));
    let shape = d
        .add_block(
            l,
            [200.0, 0.0, 50.0, 50.0],
            BlockKind::Shape {
                shape: Shape::Rect,
                color: 0,
                size: 4.0,
                dashed: false,
                filled: true,
            },
        )
        .unwrap();
    let t = d.add_block(l, [400.0, 0.0, 50.0, 50.0], text()).unwrap();

    tap(&mut s, &mut d, [50.0, 0.0]);
    assert_eq!(s.selected, None);
    tap(&mut s, &mut d, [225.0, 25.0]);
    assert_eq!(s.selected, None);
    tap(&mut s, &mut d, [410.0, 10.0]);
    assert_eq!(s.selected, Some(ElementHandle::Block(t)));

    gesture(&mut s, &mut d, &[[190.0, -10.0], [260.0, 60.0]]);
    assert_eq!(s.selected, Some(ElementHandle::Block(shape)));
    gesture(&mut s, &mut d, &[[225.0, 25.0], [225.0, 125.0]]);
    assert_eq!(d.find_block(shape).unwrap().1.rect[1], 100.0);

    s.tap_through_ink = false;
    tap(&mut s, &mut d, [50.0, 0.0]);
    assert_eq!(
        s.selected,
        Some(ElementHandle::Stroke { layer: l, index: 0 })
    );
}
