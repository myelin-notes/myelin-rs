use std::sync::Arc;

use editor::{
    blocks::page::{
        anchor,
        layout::{Geometry, Glyph, Laid, ShapeCache, ShapedLine, ShapedRun, Shaper, layout_gaps},
        markdown::{Style, parse},
    },
    session::{Phase, Session, Tool},
};
use myelin_core::{
    block::{BlockId, BlockKind, Page},
    doc::{Document, ElementHandle},
    stroke,
};

/// Monospace, 8 wide per char at size 16.
struct Fake;

impl Shaper for Fake {
    fn shape(&self, text: &str, _: &[(usize, Style)], size: f32, line_h: f32, width: f32) -> Vec<ShapedLine> {
        let cw = size / 2.0;
        let per = ((width / cw) as usize).max(1);
        let (mut lines, mut start) = (Vec::new(), 0);
        while start < text.len() {
            let end = text[start..].char_indices().take(per).take_while(|(_, c)| *c != '\n').last().map_or(start, |(i, c)| start + i + c.len_utf8());
            let glyphs = text[start..end].chars().enumerate().map(|(i, _)| Glyph { id: 1, pos: [i as f32 * cw, line_h * 0.8] }).collect();
            let stops = text[start..end].char_indices().map(|(i, _)| (start + i, i as f32 * cw)).chain([(end, (end - start) as f32 * cw)]).collect();
            lines.push(ShapedLine { text: start..end, width: (end - start) as f32 * cw, runs: vec![ShapedRun { font: 0, style: Style::default(), text: start..end, glyphs }], stops });
            start = end + text[end..].starts_with('\n') as usize;
        }
        lines
    }
}

// Content is 160 x 160: lines are 26 tall and paragraphs 14.4 apart, so four paragraphs fill a sheet.
const PARA: f32 = 40.4;
const SHEET: f32 = 240.0;

fn setup(text: &str) -> (Document, Session, BlockId) {
    let mut d = Document::new();
    let l = d.add_layer();
    let page = Page { page_h: 200.0, margin: 20.0, text: text.into(), ..Page::custom() };
    let id = d.add_block(l, [0.0, 0.0, 200.0, 200.0], BlockKind::Page(page)).unwrap();
    let mut s = Session::default();
    (s.camera.zoom, s.camera.offset) = (1.0, [0.0, 0.0]);
    frame(&mut d, &mut s, id);
    (d, s, id)
}

/// What the renderer does each frame: lay the page out with its gaps and report the origins.
fn frame(d: &mut Document, s: &mut Session, id: BlockId) -> Arc<Laid> {
    let b = d.find_block(id).unwrap().1;
    let (rect, BlockKind::Page(page)) = (b.rect, b.kind.clone()) else { panic!() };
    let slots = d.page_slots(id);
    let geo = Geometry { width: rect[2], page_h: page.page_h, margin: page.margin, continuous: false };
    let laid = Arc::new(layout_gaps(parse(&page.text), &page.tables, &geo, &anchor::gaps(&slots), &Fake, &mut ShapeCache::default()));
    if (rect[3] - laid.height).abs() > 0.01 {
        d.set_rect(&ElementHandle::Block(id), [rect[0], rect[1], rect[2], laid.height]);
    }
    d.set_origins(&anchor::origins(&slots, &laid));
    s.layouts.insert(id, laid.clone());
    laid
}

fn text_block(d: &mut Document, rect: [f32; 4]) -> ElementHandle {
    let layer = d.layers()[0].id;
    ElementHandle::Block(d.add_block(layer, rect, BlockKind::Text { text: "t".into(), size: 20.0, color: 0 }).unwrap())
}

fn near(a: f32, b: f32) {
    assert!((a - b).abs() < 0.2, "{a} != {b}");
}

fn text_of(d: &Document, id: BlockId) -> String {
    match &d.find_block(id).unwrap().1.kind {
        BlockKind::Page(p) => p.text.clone(),
        _ => panic!(),
    }
}

#[test]
fn a_gap_pushes_the_following_text_down() {
    let (mut d, mut s, id) = setup("p0\n\np1\n\np2");
    let block = text_block(&mut d, [20.0, 60.4, 100.0, 60.0]);
    d.anchor(&block, id, 4, [0.0, 60.4], true).unwrap();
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
    let (mut d, mut s, id) = setup("p0\n\np1\n\np2\n\np3");
    let block = text_block(&mut d, [20.0, 100.8, 100.0, 100.0]);
    d.anchor(&block, id, 8, [0.0, 100.8], true).unwrap();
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
    let src: String = (0..8).map(|i| format!("p{i}\n\n")).collect();
    let (mut d, mut s, id) = setup(&src);
    let at = src.find("p5").unwrap();
    let layer = d.layers()[0].id;
    d.add_stroke(layer, &stroke::pack_stroke(&[[30.0, SHEET + PARA + 25.0, 1.5], [60.0, SHEET + PARA + 30.0, 1.5]], 1));
    let ink = d.anchor(&ElementHandle::Stroke { layer, index: 0 }, id, at, [0.0, SHEET + 20.0 + PARA], false).unwrap();
    let before = d.bounds(&ink).unwrap();
    frame(&mut d, &mut s, id);
    near(d.bounds(&ink).unwrap()[1], before[1]);

    // Three paragraphs above push p5 from the second sheet to the third.
    d.edit_page_text(id, 0..0, "a\n\nb\n\nc\n\n");
    let laid = frame(&mut d, &mut s, id);
    let line = laid.lines.iter().find(|l| text_of(&d, id)[l.src.clone()] == *"p5").unwrap();
    assert_eq!(line.band, 2);
    let after = d.bounds(&ink).unwrap();
    near(after[1] - line.pos[1], before[1] - (SHEET + 20.0 + PARA));
    near(after[0], before[0]);
}

#[test]
fn an_anchor_whose_paragraph_is_deleted_falls_back_to_the_text_that_took_its_place() {
    let (mut d, mut s, id) = setup("p0\n\np1\n\np2");
    let layer = d.layers()[0].id;
    d.add_stroke(layer, &stroke::pack_stroke(&[[30.0, 65.0, 1.5], [60.0, 70.0, 1.5]], 1));
    d.anchor(&ElementHandle::Stroke { layer, index: 0 }, id, 4, [0.0, 60.4], false).unwrap();
    d.edit_page_text(id, 4..8, "");
    let laid = frame(&mut d, &mut s, id);
    assert_eq!(d.page_slots(id)[0].offset, 4);
    assert_eq!(&text_of(&d, id)[4..], "p2");
    near(d.bounds(&d_ink(&d, id)).unwrap()[1], laid.lines[1].pos[1] + 3.1);
}

fn d_ink(d: &Document, page: BlockId) -> ElementHandle {
    let BlockKind::Page(p) = &d.find_block(page).unwrap().1.kind else { panic!() };
    ElementHandle::Ink { page, id: p.ink[0].id }
}

fn pen(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    s.set_tool(Tool::Pen);
    s.pointer(d, 1, Phase::Started, from, 0.5, false);
    s.pointer(d, 1, Phase::Moved, [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0], 0.5, false);
    s.pointer(d, 1, Phase::Ended, to, 0.5, false);
}

#[test]
fn a_stroke_that_starts_or_ends_on_a_page_hangs_from_its_text() {
    let (mut d, mut s, id) = setup("p0\n\np1\n\np2");
    pen(&mut s, &mut d, [300.0, 70.0], [100.0, 75.0]);
    assert_eq!((d.layers()[0].strokes(), d.page_slots(id).len()), (0, 1));
    // Started on p1's line.
    assert!((4..=6).contains(&d.page_slots(id)[0].offset));
    pen(&mut s, &mut d, [300.0, 70.0], [400.0, 75.0]);
    assert_eq!((d.layers()[0].strokes(), d.page_slots(id).len()), (1, 1));
}

#[test]
fn dragging_ink_off_its_page_unlinks_it_and_within_the_page_it_rehangs_it() {
    let (mut d, mut s, id) = setup("p0\n\np1\n\np2");
    pen(&mut s, &mut d, [30.0, 70.0], [90.0, 75.0]);
    frame(&mut d, &mut s, id);
    s.set_tool(Tool::Select);
    s.pointer(&mut d, 1, Phase::Started, [60.0, 72.5], 0.5, false);
    s.pointer(&mut d, 1, Phase::Moved, [60.0, 112.5], 0.5, false);
    s.pointer(&mut d, 1, Phase::Ended, [60.0, 112.5], 0.5, false);
    // Moved 40 down, onto p2's line (100.8): the stroke now hangs from p2 and keeps its world place.
    let (e, rect) = s.selected_rect(&d).unwrap();
    assert!(matches!(e, ElementHandle::Ink { .. }));
    assert!((8..=10).contains(&d.page_slots(id)[0].offset));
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
    let (mut d, mut s, id) = setup("p0\n\np1\n\np2");
    let block = text_block(&mut d, [20.0, 62.0, 100.0, 40.0]);
    s.selected = Some(block.clone());
    let ui = s.anchor_ui(&d).unwrap();
    assert_eq!((ui.anchored, ui.can_anchor, ui.makes_space), (false, true, true));
    s.toggle_anchor(&mut d);
    let slots = d.page_slots(id);
    assert_eq!((slots.len(), slots[0].offset), (1, 4));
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
