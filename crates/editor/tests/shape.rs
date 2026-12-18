use editor::{
    blocks::shape::{fill, outline},
    session::{Handle, Phase, Session, Tool},
};
use myelin_core::{
    block::BlockKind,
    doc::{Document, ElementHandle},
    shape::Shape,
    stroke::unpack,
};

fn shape(s: Shape, filled: bool) -> BlockKind {
    BlockKind::Shape {
        shape: s,
        color: 0,
        size: 4.0,
        dashed: false,
        filled,
    }
}

fn pointer(s: &mut Session, d: &mut Document, phase: Phase, pos: [f32; 2]) {
    s.pointer(d, 1, phase, pos, 0.5, false);
}

fn drag(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    pointer(s, d, Phase::Started, from);
    pointer(s, d, Phase::Moved, to);
    pointer(s, d, Phase::Ended, to);
}

fn setup(kind: BlockKind) -> (Document, Session, ElementHandle) {
    let mut d = Document::new();
    let l = d.add_layer();
    let id = d.add_block(l, [100.0, 100.0, 100.0, 60.0], kind).unwrap();
    let mut s = Session::default();
    s.set_tool(Tool::Select);
    (d, s, ElementHandle::Block(id))
}

#[test]
fn clicking_the_hollow_middle_misses_but_the_edge_selects_and_moves() {
    let (mut d, mut s, e) = setup(shape(Shape::Rect, false));
    pointer(&mut s, &mut d, Phase::Started, [150.0, 130.0]);
    pointer(&mut s, &mut d, Phase::Ended, [150.0, 130.0]);
    assert!(s.selected_rect(&d).is_none());
    drag(&mut s, &mut d, [100.0, 130.0], [130.0, 140.0]);
    assert_eq!(s.selected_rect(&d).map(|r| r.0), Some(e.clone()));
    assert_eq!(d.bounds(&e), Some([130.0, 110.0, 100.0, 60.0]));
}

#[test]
fn shapes_resize_each_axis_independently() {
    let (mut d, mut s, e) = setup(shape(Shape::Ellipse, true));
    pointer(&mut s, &mut d, Phase::Started, [150.0, 130.0]);
    pointer(&mut s, &mut d, Phase::Ended, [150.0, 130.0]);
    assert_eq!(s.handles(&d).len(), 8);
    let pad = editor::session::SELECT_PAD_PX;
    let right = Handle::Right.position([100.0, 100.0, 100.0, 60.0], pad);
    drag(&mut s, &mut d, right, [right[0] + 50.0, right[1] + 30.0]);
    assert_eq!(d.bounds(&e), Some([100.0, 100.0, 150.0, 60.0]));
}

#[test]
fn lines_offer_only_corner_handles() {
    let (mut d, mut s, _) = setup(shape(Shape::Line([[0.0, 0.0], [1.0, 1.0]]), false));
    pointer(&mut s, &mut d, Phase::Started, [150.0, 130.0]);
    pointer(&mut s, &mut d, Phase::Ended, [150.0, 130.0]);
    assert_eq!(s.handles(&d).len(), 4);
}

#[test]
fn closed_outline_returns_to_its_start() {
    let mut out = Vec::new();
    outline(
        &Shape::Rect,
        [0.0, 0.0, 10.0, 10.0],
        2.0,
        false,
        3,
        &mut out,
    );
    let (first, color, _) = unpack(out[0]);
    let (last, ..) = unpack(*out.last().unwrap());
    assert_eq!((first, last), ([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]));
    assert_eq!(color, 3);
    // One two-point stroke per edge, so the shader can't curve them.
    assert_eq!(out.len(), 8);
    assert!(out.chunks(2).all(|e| !unpack(e[0]).2 && unpack(e[1]).2));
}

#[test]
fn dashed_outline_has_gaps() {
    let (mut solid, mut dashed) = (Vec::new(), Vec::new());
    let line = Shape::Line([[0.0, 0.0], [1.0, 0.0]]);
    outline(&line, [0.0, 0.0, 200.0, 0.0], 2.0, false, 0, &mut solid);
    outline(&line, [0.0, 0.0, 200.0, 0.0], 2.0, true, 0, &mut dashed);
    let breaks = |r: &[[u32; 2]]| r.iter().filter(|w| !unpack(**w).2).count();
    assert_eq!(breaks(&solid), 1);
    assert!(breaks(&dashed) > 5);
}

#[test]
fn fill_covers_exactly_the_closed_area() {
    let area = |v: &[[f32; 2]]| {
        v.chunks(3)
            .map(|t| {
                ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1])
                    - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]))
                    .abs()
                    / 2.0
            })
            .sum::<f32>()
    };
    let mut out = Vec::new();
    fill(&Shape::Rect, [0.0, 0.0, 10.0, 20.0], &mut out);
    assert_eq!(area(&out), 200.0);
    out.clear();
    fill(
        &Shape::Triangle([[0.5, 0.0], [1.0, 1.0], [0.0, 1.0]]),
        [0.0, 0.0, 10.0, 10.0],
        &mut out,
    );
    assert_eq!(area(&out), 50.0);
    out.clear();
    fill(
        &Shape::Line([[0.0, 0.0], [1.0, 1.0]]),
        [0.0, 0.0, 10.0, 10.0],
        &mut out,
    );
    assert!(out.is_empty());
    fill(&Shape::Ellipse, [0.0, 0.0, 10.0, 10.0], &mut out);
    let circle = std::f32::consts::PI * 25.0;
    assert!((area(&out) - circle).abs() < 0.5);
}

#[test]
fn concave_quad_fill_excludes_the_notch() {
    let mut out = Vec::new();
    let arrow = Shape::Quad([[0.0, 0.0], [1.0, 0.5], [0.0, 1.0], [0.4, 0.5]]);
    fill(&arrow, [0.0, 0.0, 10.0, 10.0], &mut out);
    let area: f32 = out
        .chunks(3)
        .map(|t| {
            ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1])
                - (t[2][0] - t[0][0]) * (t[1][1] - t[0][1]))
                .abs()
                / 2.0
        })
        .sum();
    // Shoelace area of the arrowhead (0,0) (10,5) (0,10) (4,5).
    assert!((area - 30.0).abs() < 1e-3, "{area}");
}

#[test]
fn dragging_a_vertex_commits_once_and_follows_the_selection() {
    let (mut d, mut s, e) = setup(shape(Shape::Rect, false));
    pointer(&mut s, &mut d, Phase::Started, [100.0, 130.0]);
    pointer(&mut s, &mut d, Phase::Ended, [100.0, 130.0]);
    s.toggle_point_edit(&d);
    assert!(s.handles(&d).is_empty());
    assert_eq!(s.point_handles(&d).len(), 4);

    pointer(&mut s, &mut d, Phase::Started, [200.0, 160.0]);
    pointer(&mut s, &mut d, Phase::Moved, [230.0, 190.0]);
    assert_eq!(
        d.bounds(&e),
        Some([100.0, 100.0, 100.0, 60.0]),
        "uncommitted while dragging"
    );
    assert_eq!(s.selected_rect(&d).unwrap().1, [100.0, 100.0, 130.0, 90.0]);
    pointer(&mut s, &mut d, Phase::Ended, [230.0, 190.0]);
    assert_eq!(d.bounds(&e), Some([100.0, 100.0, 130.0, 90.0]));
    let ElementHandle::Block(id) = e else {
        unreachable!()
    };
    assert!(matches!(
        d.find_block(id).unwrap().1.kind,
        BlockKind::Shape {
            shape: Shape::Quad(_),
            ..
        }
    ));

    pointer(&mut s, &mut d, Phase::Started, [900.0, 900.0]);
    pointer(&mut s, &mut d, Phase::Ended, [900.0, 900.0]);
    assert!(s.point_editing(&d).is_none());
}

#[test]
fn finger_double_tap_edits_points_only_when_quick_and_still() {
    let (mut d, mut s, _) = setup(shape(Shape::Rect, false));
    let ms = |n| web_time::Instant::now() + std::time::Duration::from_millis(n);
    let mut tap = |id, at, to: [f32; 2]| {
        s.touch(&mut d, id, Phase::Started, [100.0, 130.0], at);
        s.touch(&mut d, id, Phase::Moved, to, at);
        s.touch(&mut d, id, Phase::Moved, [100.0, 130.0], at);
        s.touch(&mut d, id, Phase::Ended, [100.0, 130.0], at);
        s.point_editing(&d).is_some()
    };
    assert!(!tap(1, ms(0), [100.0, 130.0]));
    assert!(!tap(2, ms(500), [100.0, 130.0]), "too slow");
    assert!(
        !tap(3, ms(600), [140.0, 130.0]),
        "a pan there and back isn't a tap"
    );
    assert!(tap(4, ms(700), [100.0, 130.0]));
}

#[test]
fn a_group_fills_together_only_when_every_member_can() {
    let (mut d, mut s, a) = setup(shape(Shape::Rect, true));
    let l = d.layers()[0].id;
    let b = ElementHandle::Block(
        d.add_block(l, [300.0, 100.0, 100.0, 60.0], shape(Shape::Ellipse, false))
            .unwrap(),
    );
    let sweep = |s: &mut Session, d: &mut Document, to: [f32; 2]| {
        pointer(s, d, Phase::Started, [50.0, 50.0]);
        pointer(s, d, Phase::Moved, to);
        pointer(s, d, Phase::Ended, to);
    };
    sweep(&mut s, &mut d, [450.0, 200.0]);
    assert_eq!(s.group().len(), 2);
    assert_eq!(s.fill_ui(&d), Some(false));
    s.toggle_fill(&mut d);
    let filled = |d: &Document, e: &ElementHandle| matches!(e, ElementHandle::Block(id) if matches!(d.find_block(*id), Some((_, myelin_core::block::Block { kind: BlockKind::Shape { filled: true, .. }, .. }))));
    assert!(filled(&d, &a) && filled(&d, &b));
    assert_eq!(s.fill_ui(&d), Some(true));

    d.add_block(
        l,
        [500.0, 100.0, 100.0, 60.0],
        shape(Shape::Line([[0.0, 0.0], [1.0, 1.0]]), false),
    )
    .unwrap();
    pointer(&mut s, &mut d, Phase::Started, [800.0, 800.0]);
    pointer(&mut s, &mut d, Phase::Ended, [800.0, 800.0]);
    sweep(&mut s, &mut d, [650.0, 200.0]);
    assert_eq!(s.group().len(), 3);
    assert_eq!(s.fill_ui(&d), None);
}

#[test]
fn recolouring_a_group_reaches_its_strokes_and_shapes_but_not_its_text() {
    let (mut d, mut s, a) = setup(shape(Shape::Rect, false));
    let l = d.layers()[0].id;
    let mut pts: Vec<_> = (0..20)
        .map(|i| [300.0 + i as f32 * 5.0, 130.0, 2.0])
        .collect();
    d.add_stroke(l, &myelin_core::stroke::simplify(&mut pts, 2));
    d.add_stroke(l, &myelin_core::stroke::simplify(&mut pts.clone(), 3));
    let text = d
        .add_block(
            l,
            [100.0, 300.0, 100.0, 30.0],
            BlockKind::Text {
                text: "hi".into(),
                size: 24.0,
                color: 4,
            },
        )
        .unwrap();
    pointer(&mut s, &mut d, Phase::Started, [50.0, 50.0]);
    pointer(&mut s, &mut d, Phase::Moved, [450.0, 350.0]);
    pointer(&mut s, &mut d, Phase::Ended, [450.0, 350.0]);
    assert_eq!(s.group().len(), 4);

    s.set_ink_color(&mut d, 12);
    assert_eq!(s.ink_color(&d), Some(12));
    assert_eq!(s.group().len(), 4, "the recoloured strokes stay selected");
    assert!(
        matches!(&a, ElementHandle::Block(id) if matches!(d.find_block(*id).unwrap().1.kind, BlockKind::Shape { color: 12, .. }))
    );
    for i in 0..2 {
        assert!(d.stroke(l, i).unwrap().iter().all(|w| unpack(*w).1 == 12));
    }
    assert!(matches!(
        d.find_block(text).unwrap().1.kind,
        BlockKind::Text { color: 4, .. }
    ));
}

#[test]
fn recolouring_a_shape_keeps_the_highlighter_flag() {
    let flagged = 3 | u32::from(myelin_core::stroke::HIGHLIGHT);
    let BlockKind::Shape {
        shape,
        size,
        dashed,
        filled,
        ..
    } = shape(Shape::Rect, false)
    else {
        unreachable!()
    };
    let (mut d, mut s, a) = setup(BlockKind::Shape {
        shape,
        color: flagged,
        size,
        dashed,
        filled,
    });
    drag(&mut s, &mut d, [150.0, 100.0], [155.0, 100.0]);
    assert_eq!(s.selected, Some(a.clone()));
    s.set_ink_color(&mut d, 5);
    let ElementHandle::Block(id) = a else {
        unreachable!()
    };
    assert!(
        matches!(d.find_block(id).unwrap().1.kind, BlockKind::Shape { color, .. } if color == 5 | u32::from(myelin_core::stroke::HIGHLIGHT))
    );
}
