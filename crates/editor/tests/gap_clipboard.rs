mod common;

use std::{collections::HashMap, rc::Rc};

use common::Mono;
use editor::session::{EraserMode, Phase, Session, Tool};
use myelin_core::{
    block::{BlockKind, Page},
    doc::{Document, ElementHandle},
    node::{Kind, NodeData},
    stroke,
};
use web_time::Instant;

fn page_with_ink(space: bool) -> (Document, Session, myelin_core::block::BlockId) {
    let mut d = Document::new();
    d.enable_canvas_history();
    let l = d.add_layer();
    let page = d
        .add_block(l, [0., 0., 400., 600.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "above"))
        .unwrap();
    d.insert_node(page, 1, NodeData::plain(Kind::Para, "below"))
        .unwrap();
    let line = stroke::pack_stroke(&[[20., 100., 2.], [20., 220., 2.]], 1);
    d.add_anchored_stroke(page, &line, 1, [0., 100.], space, 0.)
        .unwrap();
    let mut s = Session::default();
    (s.camera.zoom, s.camera.offset) = (1.0, [0.0, 0.0]);
    s.flow.set_shaper(Rc::new(Mono));
    s.flow.laid_of(&d, page);
    s.settle(&mut d);
    (d, s, page)
}

#[test]
fn erasing_through_space_ink_does_not_grow_the_page() {
    let (mut d, mut s, page) = page_with_ink(true);
    let height = |d: &Document, s: &Session| {
        let laid = s.flow.laid_of(d, page).unwrap();
        (laid.gaps.clone(), laid.node_top(1))
    };
    let before = height(&d, &s);
    assert_eq!(before.0.len(), 1);
    s.set_tool(Tool::Eraser);
    s.eraser.mode = EraserMode::Precise;
    s.eraser.grow = false;
    s.eraser.radius = 6.;
    let origin = d.origin(d.page_slots(page)[0].id);
    for phase in [Phase::Started, Phase::Ended] {
        s.pointer(&mut d, 1, phase, [20., origin[1] + 60.], 0.5, false);
    }
    s.tick(&mut d, Instant::now());
    s.settle(&mut d);
    assert_eq!(d.page_slots(page).len(), 2);
    assert_eq!(height(&d, &s), before);
    let fragments: Vec<_> = d.page_slots(page).iter().map(|k| d.origin(k.id)).collect();
    assert_eq!(fragments[0], fragments[1]);
}

#[test]
fn external_text_becomes_a_centred_box_in_one_undo_step() {
    let mut d = Document::new();
    d.enable_canvas_history();
    d.add_layer();
    let mut s = Session::default();
    (s.camera.zoom, s.camera.offset) = (2.0, [10.0, 0.0]);
    assert!(!s.paste_text(&mut d, " \n\t", [500., 400.]));
    assert!(s.paste_text(&mut d, "one\r\ntwo", [500., 400.]));
    let block = &d.blocks(d.layers()[0].id)[0];
    assert_eq!(block.rect, [140., 160., 200., 80.]);
    let BlockKind::Text { text, size, color } = &block.kind else {
        panic!()
    };
    assert_eq!((text.as_str(), *size, *color), ("one\ntwo", 24., 0));
    assert_eq!(s.selected, Some(ElementHandle::Block(block.id)));
    assert!(d.canvas_undo(false));
    assert!(d.blocks(d.layers()[0].id).is_empty());
}

#[test]
fn a_pasted_page_keeps_its_ink_attached_through_the_session() {
    let (mut d, mut s, page) = page_with_ink(true);
    s.set_tool(Tool::Select);
    s.selected = Some(ElementHandle::Block(page));
    let copied = s.copy(&d).unwrap();
    assert!(s.paste(&mut d, &copied, [900., 300.]));
    // As after a sweep, the page carries its ink instead of selecting it too.
    assert!(matches!(s.selected, Some(ElementHandle::Block(id)) if id != page));
    assert!(s.group().is_empty());
    let layer = d.layers()[0].id;
    assert_eq!(d.blocks(layer).len(), 2);
    assert_eq!(d.layers()[0].strokes(), 0);
    let pasted = d.blocks(layer).iter().find(|b| b.id != page).unwrap().id;
    let slots = d.page_slots(pasted);
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].node, 1);
    // The original is left alone, and a plain copy of ink alone is a free stroke.
    let source = d.page_slots(page)[0].id;
    let clip = d.copy_elements(&[ElementHandle::Ink { page, id: source }], &HashMap::new());
    d.paste_elements(&clip, layer, [0., 0.]);
    assert_eq!(d.layers()[0].strokes(), 1);
}

#[test]
fn a_shared_gap_takes_its_last_members_place_and_height() {
    let slot = |node, gap, shared| myelin_core::anchor::Slot {
        id: "00000000-0000-4000-8000-000000000001".parse().unwrap(),
        node,
        spot: None,
        gap,
        shared,
    };
    let id = "00000000-0000-4000-8000-000000000002".parse().ok();
    let (gaps, at) = editor::blocks::page::flow::reservations(&[
        slot(0, Some(40.), id),
        slot(0, None, None),
        slot(1, Some(10.), None),
        slot(2, Some(30.), id),
    ]);
    let gaps: Vec<_> = gaps.iter().map(|g| (g.node, g.h)).collect();
    assert_eq!(gaps, [(2, 30.), (1, 10.)]);
    assert_eq!(at, [Some(0), None, Some(1), Some(0)]);
}

#[test]
fn cutting_many_elements_spares_locks_and_undoes_in_one_step() {
    let mut d = Document::new();
    d.enable_canvas_history();
    let l = d.add_layer();
    let page = d
        .add_block(l, [0., 200., 400., 600.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "text"))
        .unwrap();
    for i in 0..6 {
        let y = 10. + 20. * i as f32;
        let line = stroke::pack_stroke(&[[10., y, 2.], [90., y, 2.]], 1);
        d.add_stroke(l, &line);
        let below = stroke::pack_stroke(&[[10., y + 250., 2.], [90., y + 250., 2.]], 1);
        d.add_anchored_stroke(page, &below, 0, [0., 40.], false, 0.)
            .unwrap();
    }
    let inks: Vec<_> = d.page_slots(page).iter().map(|s| s.id).collect();
    assert!(d.set_locked(&ElementHandle::Stroke { layer: l, index: 2 }, true));
    assert!(d.set_locked(&ElementHandle::Ink { page, id: inks[3] }, true));
    d.canvas_undo_boundary();
    let mut s = Session::default();
    s.set_tool(Tool::Select);
    s.pointer(&mut d, 1, Phase::Started, [-20., -20.], 0.5, false);
    for phase in [Phase::Moved, Phase::Ended] {
        s.pointer(&mut d, 1, phase, [500., 450.], 0.5, false);
    }
    assert!(s.cut(&mut d).is_some());
    let left = |d: &Document| {
        let strokes = d.layers()[0].strokes();
        let page: Vec<_> = d.page_slots(page).iter().map(|s| s.id).collect();
        (strokes, page)
    };
    assert_eq!(left(&d), (1, vec![inks[3]]));
    assert_eq!(left(&Document::load(&d.encode()).unwrap()), left(&d));
    assert!(d.canvas_undo(false));
    assert_eq!(left(&d), (6, inks));
}
