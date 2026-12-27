mod common;

use std::{rc::Rc, sync::Arc};

use common::Mono;
use editor::{
    blocks::page::layout::Laid,
    session::{Phase, SelectMode, Session, Tool},
};
use myelin_core::{
    block::{BlockId, BlockKind, Page},
    doc::{Document, ElementHandle},
    node::{Kind, Marks, NodeData, Pos},
    stroke,
};

// Content is 160 x 160: lines are 26 tall and paragraphs 14.4 apart, so four paragraphs fill a sheet.
const PARA: f32 = 40.4;
const SHEET: f32 = 240.0;

fn build(n: usize) -> (Document, Session, BlockId) {
    let mut d = Document::new();
    let l = d.add_layer();
    let page = Page {
        page_h: 200.0,
        margin: 20.0,
        ..Page::custom()
    };
    let id = d
        .add_block(l, [0.0, 0.0, 200.0, 200.0], BlockKind::Page(page))
        .unwrap();
    for i in 0..n {
        d.insert_node(id, i, NodeData::plain(Kind::Para, &format!("p{i}")))
            .unwrap();
    }
    let mut s = Session::default();
    (s.camera.zoom, s.camera.offset) = (1.0, [0.0, 0.0]);
    s.flow.set_shaper(Rc::new(Mono));
    (d, s, id)
}

fn setup(n: usize) -> (Document, Session, BlockId) {
    let (mut d, mut s, id) = build(n);
    frame(&mut d, &mut s, id);
    (d, s, id)
}

fn frame(d: &mut Document, s: &mut Session, id: BlockId) -> Arc<Laid> {
    s.flow.laid_of(d, id);
    s.settle(d);
    s.flow.laid_of(d, id).unwrap()
}

fn text_block(d: &mut Document, rect: [f32; 4]) -> ElementHandle {
    let layer = d.layers()[0].id;
    ElementHandle::Block(
        d.add_block(
            layer,
            rect,
            BlockKind::Text {
                text: "t".into(),
                size: 20.0,
                color: 0,
            },
        )
        .unwrap(),
    )
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.2, "{a} != {b}");
}

fn text_of(d: &Document, id: BlockId, node: usize) -> String {
    d.nodes(id)[node].text.clone()
}

#[test]
fn a_gap_pushes_the_following_text_down() {
    let (mut d, mut s, id) = setup(3);
    let block = text_block(&mut d, [20.0, 60.4, 100.0, 60.0]);
    d.anchor(&block, id, 1, [0.0, 60.4], true).unwrap();
    let laid = frame(&mut d, &mut s, id);
    // The gap starts where p1 did, and p1 now starts below its 60 tall block.
    near(laid.gaps[0], 60.4);
    near(laid.lines[1].pos[1], 60.4 + 60.0);
    near(laid.lines[0].pos[1], 20.0);
    // The block stays put in the gap while the text moves around it.
    near(d.bounds(&block).unwrap()[1], 60.4);
}

#[test]
fn a_gap_that_does_not_fit_moves_to_the_next_sheet_as_a_unit() {
    let (mut d, mut s, id) = setup(4);
    let block = text_block(&mut d, [20.0, 100.8, 100.0, 100.0]);
    d.anchor(&block, id, 2, [0.0, 100.8], true).unwrap();
    let laid = frame(&mut d, &mut s, id);
    // 100.8 + 100 would pass the 160 of content, so the gap starts the next sheet and p2 follows it.
    near(laid.gaps[0], SHEET + 20.0);
    near(laid.lines[2].pos[1], SHEET + 20.0 + 100.0);
    assert_eq!((laid.lines[1].band, laid.lines[2].band), (0, 1));
    // The block anchored in the gap rides to the next sheet with it.
    near(d.bounds(&block).unwrap()[1], SHEET + 20.0);
}

#[test]
fn ink_follows_its_text_across_a_page_break() {
    let (mut d, mut s, id) = setup(8);
    let layer = d.layers()[0].id;
    d.add_stroke(
        layer,
        &stroke::pack_stroke(
            &[
                [30.0, SHEET + PARA + 25.0, 1.5],
                [60.0, SHEET + PARA + 30.0, 1.5],
            ],
            1,
        ),
    );
    let ink = d
        .anchor(
            &ElementHandle::Stroke { layer, index: 0 },
            id,
            5,
            [0.0, SHEET + 20.0 + PARA],
            false,
        )
        .unwrap();
    let before = d.bounds(&ink).unwrap();
    frame(&mut d, &mut s, id);
    near(d.bounds(&ink).unwrap()[1], before[1]);

    // Three paragraphs above push p5 from the second sheet to the third.
    for t in ["c", "b", "a"] {
        d.insert_node(id, 0, NodeData::plain(Kind::Para, t))
            .unwrap();
    }
    let laid = frame(&mut d, &mut s, id);
    let line = laid
        .lines
        .iter()
        .find(|l| text_of(&d, id, l.para) == "p5")
        .unwrap();
    assert_eq!(line.band, 2);
    let after = d.bounds(&ink).unwrap();
    near(after[1] - line.pos[1], before[1] - (SHEET + 20.0 + PARA));
    near(after[0], before[0]);
}

#[test]
fn an_anchor_whose_paragraph_is_deleted_falls_back_to_the_text_that_took_its_place() {
    let (mut d, mut s, id) = setup(3);
    let layer = d.layers()[0].id;
    d.add_stroke(
        layer,
        &stroke::pack_stroke(&[[30.0, 65.0, 1.5], [60.0, 70.0, 1.5]], 1),
    );
    d.anchor(
        &ElementHandle::Stroke { layer, index: 0 },
        id,
        1,
        [0.0, 60.4],
        false,
    )
    .unwrap();
    d.remove_node(id, 1).unwrap();
    let laid = frame(&mut d, &mut s, id);
    assert_eq!(d.page_slots(id)[0].node, 1);
    assert_eq!(text_of(&d, id, 1), "p2");
    near(
        d.bounds(&d_ink(&d, id)).unwrap()[1],
        laid.lines[1].pos[1] + 3.1,
    );
}

fn d_ink(d: &Document, page: BlockId) -> ElementHandle {
    let BlockKind::Page(p) = &d.find_block(page).unwrap().1.kind else {
        panic!()
    };
    ElementHandle::Ink {
        page,
        id: p.ink[0].id,
    }
}

fn pen(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    s.set_tool(Tool::Pen);
    s.pointer(d, 1, Phase::Started, from, 0.5, false);
    s.pointer(
        d,
        1,
        Phase::Moved,
        [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0],
        0.5,
        false,
    );
    s.pointer(d, 1, Phase::Ended, to, 0.5, false);
}

#[test]
fn a_stroke_that_starts_or_ends_on_a_page_hangs_from_its_text() {
    let (mut d, mut s, id) = setup(3);
    pen(&mut s, &mut d, [300.0, 70.0], [100.0, 75.0]);
    assert_eq!((d.layers()[0].strokes(), d.page_slots(id).len()), (0, 1));
    // Started on p1's line.
    assert_eq!(d.page_slots(id)[0].node, 1);
    pen(&mut s, &mut d, [300.0, 70.0], [400.0, 75.0]);
    assert_eq!((d.layers()[0].strokes(), d.page_slots(id).len()), (1, 1));
}

#[test]
fn dragging_ink_off_its_page_unlinks_it_and_within_the_page_it_rehangs_it() {
    let (mut d, mut s, id) = setup(3);
    pen(&mut s, &mut d, [30.0, 70.0], [90.0, 75.0]);
    frame(&mut d, &mut s, id);
    s.set_tool(Tool::Select);
    s.pointer(&mut d, 1, Phase::Started, [60.0, 72.5], 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, [60.0, 112.5], 0.5, false);
    s.pointer(&mut d, 1, Phase::Ended, [60.0, 112.5], 0.5, false);
    // Moved 40 down, onto p2's line (100.8): the stroke now hangs from p2 and keeps its world place.
    let (e, rect) = s.selected_rect(&d).unwrap();
    assert!(matches!(e, ElementHandle::Ink { .. }));
    assert_eq!(d.page_slots(id)[0].node, 2);
    frame(&mut d, &mut s, id);
    let placed = d.bounds(&e).unwrap();
    near(placed[1], rect[1]);

    s.pointer(&mut d, 1, Phase::Started, [60.0, 112.5], 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, [560.0, 112.5], 0.5, false);
    s.pointer(&mut d, 1, Phase::Ended, [560.0, 112.5], 0.5, false);
    let (e, rect) = s.selected_rect(&d).unwrap();
    assert!(matches!(e, ElementHandle::Stroke { .. }));
    assert!(d.page_slots(id).is_empty());
    near(rect[0], placed[0] + 500.0);
}

#[test]
fn toolbar_actions_anchor_unlink_and_toggle_space() {
    let (mut d, mut s, id) = setup(3);
    let block = text_block(&mut d, [20.0, 62.0, 100.0, 40.0]);
    s.selected = Some(block.clone());
    let ui = s.anchor_ui(&d).unwrap();
    assert_eq!(
        (ui.anchored, ui.can_anchor, ui.makes_space),
        (false, true, true)
    );
    s.toggle_anchor(&mut d);
    let slots = d.page_slots(id);
    assert_eq!((slots.len(), slots[0].node), (1, 1));
    let laid = frame(&mut d, &mut s, id);
    // 62 is 1.6 below p1's line, so the gap holds that and the block's 40.
    near(laid.lines[1].pos[1], 60.4 + 1.6 + 40.0);
    near(d.bounds(&block).unwrap()[1], 62.0);

    s.toggle_space(&mut d);
    let laid = frame(&mut d, &mut s, id);
    assert_eq!(d.page_slots(id)[0].gap, None);
    near(laid.lines[1].pos[1], 60.4);
    near(d.bounds(&block).unwrap()[1], 62.0);

    s.toggle_anchor(&mut d);
    assert!(d.page_slots(id).is_empty());
    assert_eq!(s.anchor_ui(&d).map(|u| u.anchored), Some(false));
    near(d.bounds(&block).unwrap()[1], 62.0);
}

#[test]
fn ink_anchors_and_follows_its_text_on_a_page_that_was_never_laid_out() {
    let (mut d, mut s, id) = build(3);
    assert!(!s.flow.contains(id));
    pen(&mut s, &mut d, [300.0, 70.0], [100.0, 75.0]);
    assert_eq!(d.page_slots(id)[0].node, 1);
    s.settle(&mut d);
    let ink = d.page_slots(id)[0].id;
    near(d.origin(ink)[1], 60.4);
    d.insert_node(id, 0, NodeData::plain(Kind::Para, "new"))
        .unwrap();
    s.settle(&mut d);
    near(d.origin(ink)[1], 60.4 + 40.4);
}

#[test]
fn a_hidden_page_reflows_when_a_visible_block_still_depends_on_it() {
    let (mut d, s, page) = build(3);
    let page_layer = d.layers()[0].id;
    let ink_points = stroke::pack_stroke(&[[150.0, 65.0, 1.5], [170.0, 65.0, 1.5]], 1);
    d.add_anchored_stroke(page, &ink_points, 1, [0.0, 60.4], false, 0.0)
        .unwrap();
    d.set_visible(page_layer, false);
    assert!(!s.settle(&mut d));
    assert!(!s.flow.contains(page));

    let block = text_block(&mut d, [20.0, 62.0, 100.0, 15.0]);
    d.anchor(&block, page, 1, [0.0, 60.4], false).unwrap();
    let visible_layer = d.add_layer();
    assert!(d.move_to_layer(&block, visible_layer));
    assert!(d.set_locked(&block, true));
    s.settle(&mut d);
    assert!(s.flow.contains(page));
    near(d.bounds(&block).unwrap()[1], 62.0);
    assert_eq!(d.anchored(&block), Some((page, false)));
    assert_eq!(
        d.hit([30.0, 70.0], 1.0, true, |_| true),
        Some(block.clone())
    );
    assert_eq!(d.hit([160.0, 65.0], 1.0, true, |_| true), None);

    d.insert_node(page, 0, NodeData::plain(Kind::Para, "new"))
        .unwrap();
    assert!(s.settle(&mut d));
    near(d.bounds(&block).unwrap()[1], 62.0 + PARA);

    d.set_visible(visible_layer, false);
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "another"))
        .unwrap();
    assert!(!s.settle(&mut d));
    near(d.bounds(&block).unwrap()[1], 62.0 + PARA);

    d.set_visible(visible_layer, true);
    assert!(s.settle(&mut d));
    near(d.bounds(&block).unwrap()[1], 62.0 + 2.0 * PARA);
}

#[test]
fn deleting_a_page_drops_its_layout() {
    let (mut d, s, id) = setup(3);
    assert!(s.flow.contains(id));
    d.remove_block(id);
    s.settle(&mut d);
    assert!(!s.flow.contains(id));
}

#[test]
fn deleting_a_page_takes_what_is_attached_unless_some_of_it_is_locked() {
    let (mut d, mut s, page) = setup(3);
    let layer = d.layers()[0].id;
    let sheets = BlockKind::Pdf {
        blob: d.blobs.insert(b"pdf".as_slice().into()),
        pages: vec![[40.0, 40.0]],
    };
    let pdf = d
        .add_block(layer, [30.0, 70.0, 40.0, 40.0], sheets)
        .unwrap();
    let card = text_block(&mut d, [30.0, 60.0, 20.0, 20.0]);
    let on_pdf = text_block(&mut d, [35.0, 75.0, 10.0, 10.0]);
    let free = text_block(&mut d, [500.0, 0.0, 20.0, 20.0]);
    for e in [&card, &ElementHandle::Block(pdf)] {
        d.anchor(e, page, 1, [0.0, 62.0], false).unwrap();
    }
    let ElementHandle::Block(child) = on_pdf else {
        panic!()
    };
    let sheet = d.pdf_pages(pdf).unwrap()[0].id;
    assert!(d.anchor_block_to_pdf(child, pdf, sheet));
    pen(&mut s, &mut d, [100.0, 70.0], [160.0, 75.0]);
    frame(&mut d, &mut s, page);
    let whole = ElementHandle::Block(page);
    let gone = [
        whole.clone(),
        card,
        ElementHandle::Block(pdf),
        on_pdf,
        d_ink(&d, page),
    ];
    let shown = |d: &Document| gone.each_ref().map(|e| d.bounds(e));
    let before = shown(&d);
    assert!(before.iter().all(Option::is_some));
    d.enable_canvas_history();

    for locked in [&whole, &gone[3]] {
        assert!(d.set_locked(locked, true));
        s.selected = Some(whole.clone());
        s.delete_selected(&mut d);
        assert_eq!(shown(&d), before);
        assert!(d.set_locked(locked, false));
    }

    s.selected = Some(whole.clone());
    s.delete_selected(&mut d);
    assert_eq!(shown(&d), [None; 5]);
    assert!(d.bounds(&free).is_some());

    assert!(d.canvas_undo(false));
    frame(&mut d, &mut s, page);
    assert_eq!(shown(&d), before);
    assert_eq!(d.anchored(&gone[1]), Some((page, false)));
    assert_eq!(d.anchored(&gone[3]), Some((pdf, false)));
}

#[test]
fn a_sweep_in_touch_layout_picks_up_ink_hung_in_a_page() {
    let (mut d, mut s, id) = setup(3);
    pen(&mut s, &mut d, [30.0, 70.0], [90.0, 75.0]);
    frame(&mut d, &mut s, id);
    s.set_tool(Tool::Select);
    s.tap_through_ink = true;
    s.pointer(&mut d, 1, Phase::Started, [20.0, 60.0], 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, [100.0, 85.0], 0.5, false);
    s.pointer(&mut d, 1, Phase::Ended, [100.0, 85.0], 0.5, false);
    assert_eq!(s.selected, Some(d_ink(&d, id)));
}

#[test]
fn the_eraser_removes_and_cuts_ink_hung_in_a_page() {
    use editor::session::EraserMode;
    let (mut d, mut s, id) = setup(3);
    let dense = |y: f32| {
        myelin_core::stroke::pack_stroke(
            &(0..=10)
                .map(|i| [30.0 + i as f32 * 6.0, y, 1.0])
                .collect::<Vec<_>>(),
            0,
        )
    };
    d.add_anchored_stroke(id, &dense(70.0), 0, [0.0, 0.0], false, 0.0)
        .unwrap();
    s.set_tool(Tool::Eraser);
    s.eraser.grow = false;
    s.eraser.radius = 10.0;
    s.eraser.mode = EraserMode::Precise;
    s.pointer(&mut d, 1, Phase::Started, [60.0, 70.0], 0.5, false);
    s.pointer(&mut d, 1, Phase::Ended, [60.0, 70.0], 0.5, false);
    s.tick(&mut d, web_time::Instant::now());
    assert_eq!(d.page_slots(id).len(), 2);
    s.eraser.mode = EraserMode::Stroke;
    s.pointer(&mut d, 1, Phase::Started, [40.0, 70.0], 0.5, false);
    s.pointer(&mut d, 1, Phase::Ended, [40.0, 70.0], 0.5, false);
    s.tick(&mut d, web_time::Instant::now());
    assert_eq!(d.page_slots(id).len(), 1);
}

#[test]
fn page_spacing_inherits_frame_preset_and_reflows_for_node_override() {
    use myelin_core::block::LineSpacing;

    let (mut doc, mut session, id) = build(3);
    let base = frame(&mut doc, &mut session, id).lines[1].pos[1];
    let BlockKind::Page(mut page) = doc.find_block(id).unwrap().1.kind.clone() else {
        unreachable!()
    };
    page.line_spacing = LineSpacing::Double;
    doc.set_kind(id, BlockKind::Page(page));
    let spaced = frame(&mut doc, &mut session, id).lines[1].pos[1];
    assert!(spaced > base);

    doc.set_node_line_spacing(id, 0, Some(LineSpacing::Normal))
        .unwrap();
    near(frame(&mut doc, &mut session, id).lines[1].pos[1], base);
    let mut reopened = Document::load(&doc.encode()).unwrap();
    let BlockKind::Page(page) = &reopened.find_block(id).unwrap().1.kind else {
        unreachable!()
    };
    assert_eq!(page.line_spacing, LineSpacing::Double);
    assert_eq!(page.nodes[0].line_spacing(), Some(LineSpacing::Normal));
    reopened.set_node_line_spacing(id, 0, None).unwrap();
    near(
        frame(&mut reopened, &mut session, id).lines[1].pos[1],
        spaced,
    );
}

#[test]
fn a_dragged_group_of_free_strokes_page_ink_and_a_block_moves_each_once() {
    let (mut d, mut s, page) = setup(3);
    let l = d.layers()[0].id;
    // Ink to be hung sits between free strokes in the array, so releasing it shifts their indices.
    for (x, y) in [(20.0, 45.0), (300.0, 45.0), (20.0, 60.0), (300.0, 60.0)] {
        d.add_stroke(
            l,
            &stroke::pack_stroke(&[[x, y, 2.0], [x + 40.0, y, 2.0]], 1),
        );
    }
    for index in [2, 0] {
        s.selected = Some(ElementHandle::Stroke { layer: l, index });
        s.toggle_anchor(&mut d);
    }
    frame(&mut d, &mut s, page);
    assert_eq!((d.layers()[0].strokes(), d.page_slots(page).len()), (2, 2));
    let block = text_block(&mut d, [300.0, 70.0, 40.0, 20.0]);
    s.set_tool(Tool::Select);
    s.selected = None;
    s.select_mode = SelectMode::Lasso;
    // Above the page's centre, which keeps the page itself out.
    for (i, p) in [[0.0, 30.0], [400.0, 30.0], [400.0, 90.0], [0.0, 90.0]]
        .into_iter()
        .enumerate()
    {
        let phase = if i == 0 { Phase::Started } else { Phase::Moved };
        s.pointer(&mut d, 1, phase, p, 0.5, false);
    }
    s.pointer(&mut d, 1, Phase::Ended, [0.0, 90.0], 0.5, false);
    let mut before: Vec<_> = s.group().iter().map(|e| d.bounds(e).unwrap()).collect();
    assert_eq!(before.len(), 5);

    for (phase, p) in [
        (Phase::Started, [320.0, 45.0]),
        (Phase::Moved, [320.0, 345.0]),
        (Phase::Ended, [320.0, 345.0]),
    ] {
        s.pointer(&mut d, 1, phase, p, 0.5, false);
    }
    assert!(d.page_slots(page).is_empty());
    assert_eq!(d.layers()[0].strokes(), 4);
    let mut after: Vec<_> = s.group().iter().map(|e| d.bounds(e).unwrap()).collect();
    assert_eq!(d.find_block(page).unwrap().1.rect[1], 0.0);
    assert!(s.group().contains(&block));
    let key = |r: &[f32; 4]| (r[1].round() as i32, r[0].round() as i32);
    before.sort_by_key(key);
    after.sort_by_key(key);
    assert_eq!(before.len(), after.len());
    for (a, b) in before.iter().zip(&after) {
        near(b[0], a[0]);
        near(b[1], a[1] + 300.0);
    }
}

#[test]
fn strokes_attached_together_hang_where_each_would_alone() {
    let build = || {
        let (mut d, s, id) = setup(5);
        let layer = d.layers()[0].id;
        text_block(&mut d, [220.0, 0.0, 40.0, 20.0]);
        for row in [3.0, 0.0, 4.0, 1.0] {
            let y = 20.0 + row * PARA + 10.0;
            d.add_stroke(
                layer,
                &stroke::pack_stroke(&[[30.0, y, 1.5], [60.0, y, 1.5]], 1),
            );
        }
        (d, s, id, layer)
    };
    let slots = |d: &Document, id| {
        let mut out: Vec<_> = d
            .page_slots(id)
            .iter()
            .map(|s| (s.node, s.gap.is_some()))
            .collect();
        out.sort();
        out
    };

    let (mut alone, mut s, id, layer) = build();
    for index in [3, 2, 1, 0] {
        s.selected = Some(ElementHandle::Stroke { layer, index });
        s.toggle_anchor(&mut alone);
    }
    let want = slots(&alone, id);
    assert_eq!(want, [(0, false), (1, false), (3, false), (3, false)]);

    let (mut together, mut s, id, _) = build();
    s.set_tool(Tool::Select);
    for (phase, at) in [
        (Phase::Started, [-20.0, -20.0]),
        (Phase::Moved, [190.0, 220.0]),
        (Phase::Ended, [190.0, 220.0]),
    ] {
        s.pointer(&mut together, 1, phase, at, 0.5, false);
    }
    assert_eq!(s.group().len(), 4);
    s.toggle_anchor(&mut together);
    assert_eq!(slots(&together, id), want);
}

/// Tauri keeps ink at a character, so it moves with that line and not with the paragraph's top.
#[test]
fn ink_drawn_in_a_paragraph_or_cell_follows_its_line_as_text_above_it_grows() {
    let words = |n: usize| "word ".repeat(n);
    let (mut d, _, id) = build(0);
    let mut s = Session::default();
    (s.camera.zoom, s.camera.offset) = (1.0, [0.0, 0.0]);
    s.flow.set_shaper(Rc::new(Mono));
    d.insert_node(id, 0, NodeData::plain(Kind::Para, &words(12)))
        .unwrap();
    d.insert_table(id, 1, 1, 1).unwrap();
    let Kind::Table(t) = &d.nodes(id)[1].kind else {
        unreachable!()
    };
    let col = t.columns[0].clone();
    d.edit_table_cell(id, 1, 1, &col, 0..0, &words(8)).unwrap();

    let tops = |laid: &Laid| {
        let lines: Vec<f32> = laid.lines.iter().map(|l| l.pos[1]).collect();
        let cells = laid.cells.iter().filter(|l| l.cell.row == 1);
        (lines, cells.map(|l| l.line.pos[1]).collect::<Vec<_>>())
    };
    let laid = frame(&mut d, &mut s, id);
    let (lines, cells) = tops(&laid);
    assert!(lines.len() > 2 && cells.len() > 1, "{lines:?} {cells:?}");
    // One stroke at the wrapped end of the second line, one on the cell's second line.
    pen(&mut s, &mut d, [30., lines[1] + 9.], [175., lines[1] + 9.]);
    pen(&mut s, &mut d, [170., lines[1] + 5.], [60., lines[1] + 9.]);
    pen(&mut s, &mut d, [30., cells[1] + 9.], [60., cells[1] + 9.]);
    let laid = frame(&mut d, &mut s, id);
    assert_eq!(tops(&laid), (lines.clone(), cells.clone()));
    let at = |d: &Document, i: usize| {
        let slot = d.page_slots(id)[i].id;
        d.bounds(&ElementHandle::Ink { page: id, id: slot })
            .unwrap()[1]
    };
    let before = [0, 1, 2].map(|i| at(&d, i));

    // Whole lines are added above, so every character stays in its column.
    let per_line = laid.lines[1].span.start.div_ceil(5);
    let extra = words(per_line);
    d.insert(id, Pos { node: 0, at: 0 }, &extra, &Marks::default())
        .unwrap();
    let laid = frame(&mut d, &mut s, id);
    let grown = tops(&laid);
    near(at(&d, 0), before[0] + grown.0[2] - lines[1]);
    near(at(&d, 1), before[1] + grown.0[2] - lines[1]);
    near(at(&d, 2), before[2] + grown.1[1] - cells[1]);

    let cell_line = laid.cells.iter().filter(|l| l.cell.row == 1).nth(1);
    let extra = words(cell_line.unwrap().line.span.start.div_ceil(5));
    d.edit_table_cell(id, 1, 1, &col, 0..0, &extra).unwrap();
    let laid = frame(&mut d, &mut s, id);
    near(at(&d, 2), before[2] + tops(&laid).1[2] - cells[1]);

    d.enable_canvas_history();
    d.canvas_undo_boundary();
    let placed = [0, 1, 2].map(|i| at(&d, i));
    d.split(id, Pos { node: 0, at: 4 }).unwrap();
    frame(&mut d, &mut s, id);
    assert!(d.canvas_undo(false));
    frame(&mut d, &mut s, id);
    for (i, y) in placed.into_iter().enumerate() {
        near(at(&d, i), y);
    }

    let mut reopened = Document::load(&d.encode()).unwrap();
    let mut other = Session::default();
    other.flow.set_shaper(Rc::new(Mono));
    frame(&mut reopened, &mut other, id);
    for i in 0..3 {
        near(at(&reopened, i), at(&d, i));
    }
}
