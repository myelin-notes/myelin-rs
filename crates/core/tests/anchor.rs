use myelin_core::{
    block::{BlockId, BlockKind, Page},
    doc::{Document, ElementHandle},
    node::{Kind, NodeData, Pos},
    stroke,
};

const FRAME: [f32; 4] = [100.0, 200.0, 700.0, 1000.0];

fn page(paras: &[&str]) -> (Document, BlockId) {
    let mut d = Document::new();
    let l = d.add_layer();
    let id = d
        .add_block(l, FRAME, BlockKind::Page(Page::custom()))
        .unwrap();
    for (i, p) in paras.iter().enumerate() {
        d.insert_node(id, i, NodeData::plain(Kind::Para, p))
            .unwrap();
    }
    (d, id)
}

fn line(x: f32, y: f32) -> Vec<[u32; 2]> {
    stroke::pack_stroke(&[[x, y, 2.0], [x + 40.0, y + 10.0, 2.0]], 1)
}

fn stroke_at(d: &mut Document, x: f32, y: f32) -> ElementHandle {
    let layer = d.layers()[0].id;
    d.add_stroke(layer, &line(x, y));
    ElementHandle::Stroke {
        layer,
        index: d.layers()[0].strokes() - 1,
    }
}

fn near(a: [f32; 4], b: [f32; 4]) {
    assert!(
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.1),
        "{a:?} != {b:?}"
    );
}

fn offsets(d: &Document, page: BlockId) -> Vec<usize> {
    d.page_slots(page).iter().map(|s| s.node).collect()
}

#[test]
fn anchor_follows_nodes_edited_before_it_and_collapses_when_its_node_is_deleted() {
    let (mut d, id) = page(&["first", "second", "third"]);
    let s = stroke_at(&mut d, 150.0, 300.0);
    d.anchor(&s, id, 1, [0.0, 80.0], false).unwrap();
    assert_eq!(offsets(&d, id), [1]);
    d.insert_node(id, 0, NodeData::plain(Kind::Para, "new"))
        .unwrap();
    assert_eq!(offsets(&d, id), [2]);
    d.insert(
        id,
        Pos { node: 2, at: 0 },
        "typing in it moves nothing ",
        &Default::default(),
    )
    .unwrap();
    d.split(id, Pos { node: 2, at: 3 }).unwrap();
    assert_eq!(offsets(&d, id), [2]);
    d.remove_node(id, 2).unwrap();
    assert_eq!(offsets(&d, id), [2], "collapses to where the node was");
    d.remove_node(id, 2).unwrap();
    d.remove_node(id, 2).unwrap();
    assert_eq!(offsets(&d, id), [2], "after the last node");
    d.page_undo_boundary(id);
    d.remove_node(id, 0).unwrap();
    assert_eq!(offsets(&d, id), [1]);
}

#[test]
fn concurrent_remote_node_edits_move_the_anchor() {
    let (mut a, id) = page(&["first", "second"]);
    let s = stroke_at(&mut a, 150.0, 300.0);
    a.anchor(&s, id, 1, [0.0, 80.0], true).unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    b.insert_node(id, 0, NodeData::plain(Kind::Para, "remote"))
        .unwrap();
    a.insert_node(id, 2, NodeData::plain(Kind::Para, "local"))
        .unwrap();
    a.apply_update(&b.encode()).unwrap();
    b.apply_update(&a.encode()).unwrap();
    assert_eq!(offsets(&a, id), [2]);
    assert_eq!(a.page_slots(id), b.page_slots(id));
}

#[test]
fn stroke_anchor_and_unlink_round_trip_preserves_world_position() {
    let (mut d, id) = page(&["some text"]);
    let s = stroke_at(&mut d, 150.0, 300.0);
    let before = d.bounds(&s).unwrap();
    let ink = d.anchor(&s, id, 1, [0.0, 37.3], false).unwrap();
    assert_eq!(d.layers()[0].strokes(), 0);
    near(d.bounds(&ink).unwrap(), before);
    assert_eq!(d.anchored(&ink), Some((id, false)));
    let back = d.unanchor(&ink).unwrap();
    near(d.bounds(&back).unwrap(), before);
    assert!(d.page_slots(id).is_empty());
    assert_eq!(d.anchored(&ink), None);
}

#[test]
fn anchored_elements_move_with_their_frame_and_their_origin() {
    let (mut d, id) = page(&["some text"]);
    let layer = d.layers()[0].id;
    let block = d
        .add_block(
            layer,
            [300.0, 400.0, 80.0, 30.0],
            BlockKind::Text {
                text: "t".into(),
                size: 20.0,
                color: 0,
            },
        )
        .unwrap();
    let s = stroke_at(&mut d, 150.0, 300.0);
    let (b0, i0) = (
        d.bounds(&ElementHandle::Block(block)).unwrap(),
        d.bounds(&s).unwrap(),
    );
    let ink = d.anchor(&s, id, 0, [0.0, 10.0], false).unwrap();
    d.anchor(&ElementHandle::Block(block), id, 0, [0.0, 10.0], true)
        .unwrap();
    d.set_rect(
        &ElementHandle::Block(id),
        [FRAME[0] + 50.0, FRAME[1] + 30.0, FRAME[2], FRAME[3]],
    );
    let moved = |r: [f32; 4]| [r[0] + 50.0, r[1] + 30.0, r[2], r[3]];
    near(d.bounds(&ink).unwrap(), moved(i0));
    near(d.bounds(&ElementHandle::Block(block)).unwrap(), moved(b0));
    // The text reflowed: the editor reports a new origin and both follow it.
    assert!(d.set_origins(&[
        (
            match ink {
                ElementHandle::Ink { id, .. } => id,
                _ => unreachable!(),
            },
            [0.0, 60.0]
        ),
        (block, [0.0, 60.0])
    ]));
    near(
        d.bounds(&ink).unwrap(),
        [i0[0] + 50.0, i0[1] + 80.0, i0[2], i0[3]],
    );
    assert_eq!(d.find_block(block).unwrap().1.rect[1], b0[1] + 80.0);
    assert_eq!(
        d.page_slots(id)
            .iter()
            .map(|s| s.gap.is_some())
            .collect::<Vec<_>>(),
        [false, true]
    );
}

#[test]
fn dragging_anchored_ink_keeps_its_gap_distance_and_unlinking_a_block_keeps_its_place() {
    let (mut d, id) = page(&["some text"]);
    let layer = d.layers()[0].id;
    let block = d
        .add_block(
            layer,
            [300.0, 400.0, 80.0, 30.0],
            BlockKind::Text {
                text: "t".into(),
                size: 20.0,
                color: 0,
            },
        )
        .unwrap();
    d.anchor(&ElementHandle::Block(block), id, 0, [0.0, 100.0], true)
        .unwrap();
    // Top at 400 is 100 below the origin at y = 300.
    assert_eq!(d.page_slots(id)[0].gap, Some(130.0));
    d.set_rect(&ElementHandle::Block(block), [310.0, 450.0, 80.0, 30.0]);
    assert_eq!(
        d.find_block(block).unwrap().1.rect,
        [310.0, 450.0, 80.0, 30.0]
    );
    d.unanchor(&ElementHandle::Block(block)).unwrap();
    let b = Document::load(&d.encode()).unwrap();
    assert_eq!(
        b.find_block(block).unwrap().1.rect,
        [310.0, 450.0, 80.0, 30.0]
    );
    assert!(b.find_block(block).unwrap().1.anchor.is_none());
}

#[test]
fn anchors_round_trip_and_ink_goes_with_its_frame() {
    let (mut d, id) = page(&["some text"]);
    let layer = d.layers()[0].id;
    let block = d
        .add_block(
            layer,
            [300.0, 400.0, 80.0, 30.0],
            BlockKind::Text {
                text: "t".into(),
                size: 20.0,
                color: 0,
            },
        )
        .unwrap();
    let s = stroke_at(&mut d, 150.0, 300.0);
    let ink = d.anchor(&s, id, 0, [0.0, 10.0], false).unwrap();
    d.anchor(&ElementHandle::Block(block), id, 1, [0.0, 10.0], true)
        .unwrap();
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.page_slots(id), d.page_slots(id));
    assert_eq!(
        loaded.find_block(block).unwrap().1.anchor,
        d.find_block(block).unwrap().1.anchor
    );
    assert_eq!(
        d.hit([170.0, 305.0], 4.0, true, |_| true),
        Some(ink.clone())
    );
    d.remove_block(id);
    assert_eq!(
        d.find_block(block).unwrap().1.rect,
        [300.0, 400.0, 80.0, 30.0]
    );
    assert!(d.find_block(block).unwrap().1.anchor.is_none());
    assert_eq!(d.bounds(&ink), None);
}

#[test]
fn sheets_follow_the_layout_and_overlap_centres_on_the_touched_sheet() {
    let p = Page {
        page_h: 400.0,
        ..Page::custom()
    };
    let rect = [0.0, 0.0, 300.0, 400.0 * 2.0 + Page::GAP];
    assert_eq!(p.sheets(rect).len(), 2);
    // Between the sheets nothing overlaps; a straddling element is centred on the first sheet it touches.
    assert_eq!(p.overlap(rect, [10.0, 410.0, 20.0, 20.0]), None);
    assert_eq!(
        p.overlap(rect, [10.0, 390.0, 20.0, 30.0]),
        Some([20.0, 395.0])
    );
    assert_eq!(
        Page {
            layout: myelin_core::block::Layout::Continuous,
            ..p
        }
        .sheets(rect),
        [rect]
    );
}
