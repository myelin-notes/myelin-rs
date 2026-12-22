//! Each test states what the contract promises and fails today; drop its `ignore` with the fix.

mod common;

use common::*;
use myelin_core::{
    block::*,
    doc::{Document, ElementHandle, HistoryResult, LayerId, PaintRun},
    node::*,
    shape::Shape,
    stroke::*,
    transform::Affine,
};

fn line(y: f32) -> Vec<[u32; 2]> {
    pack_stroke(&[[0., y, 2.], [200., y, 2.]], 1)
}

fn stroke(layer: LayerId, index: u32) -> ElementHandle {
    ElementHandle::Stroke { layer, index }
}

/// Two layers with a line on each, the lower one erased through its middle.
fn halves() -> (Document, LayerId, LayerId) {
    let mut d = Document::new();
    let (low, high) = (d.add_layer(), d.add_layer());
    d.add_stroke(low, &line(0.));
    d.add_stroke(high, &line(50.));
    d.cut_strokes(low, &[([100., 0.], 9.)]);
    assert_eq!(d.layers()[0].strokes(), 2);
    (d, low, high)
}

fn stack(d: &Document) -> Vec<Vec<Id>> {
    let of = |l: &myelin_core::doc::Layer| {
        l.paint_order()
            .into_iter()
            .flat_map(|run| match run {
                PaintRun::Strokes(r) => r.filter_map(|i| d.stroke_id(l.id, i)).collect(),
                PaintRun::Block(id) => vec![id],
                PaintRun::Ink(_, ids) => ids.to_vec(),
            })
            .collect()
    };
    d.layers().iter().map(of).collect()
}

fn reload(d: &Document) -> Document {
    Document::load(&d.encode()).unwrap()
}

#[test]
fn moving_one_half_of_an_erased_stroke_leaves_the_other_half() {
    let (mut d, low, high) = halves();
    assert!(d.move_to_layer(&stroke(low, 0), high));
    assert_eq!(d.layers()[0].strokes(), 1);
}

#[test]
fn attaching_one_half_of_an_erased_stroke_leaves_the_other_half() {
    let (mut d, low, _) = halves();
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = d.add_block(low, [500., 0., 300., 400.], page).unwrap();
    d.anchor(&stroke(low, 0), page, 0, [0., 0.], false).unwrap();
    assert_eq!((d.layers()[0].strokes(), d.page_slots(page).len()), (1, 1));
}

#[test]
fn a_moved_half_can_be_raised_past_the_other() {
    let (mut d, low, high) = halves();
    d.move_to_layer(&stroke(low, 0), high);
    d.remove_stroke(high, 0);
    d.reorder(high, &[stroke(high, 0)], true);
}

#[test]
fn moved_halves_stack_the_same_live_and_after_reload() {
    let (mut a, low, high) = halves();
    let mut b = reload(&a);
    a.move_to_layer(&stroke(low, 0), high);
    b.add_stroke(high, &line(90.));
    sync(&mut a, &mut b);
    assert_eq!(stack(&a), stack(&reload(&a)));
}

#[test]
fn undoing_a_cut_keeps_a_peers_later_piece_on_its_layer() {
    let mut a = Document::new();
    let (low, high) = (a.add_layer(), a.add_layer());
    a.add_stroke(low, &line(0.));
    a.move_to_layer(&stroke(low, 0), high);
    a.enable_canvas_history();
    a.cut_strokes(high, &[([60., 0.], 9.)]);
    let mut b = reload(&a);
    b.cut_strokes(high, &[([140., 0.], 9.)]);
    sync(&mut a, &mut b);
    assert!(a.canvas_undo(false));
    assert_eq!(a.layers()[0].strokes(), 0);
}

#[test]
fn concurrent_kind_changes_never_hide_a_node() {
    for _ in 0..30 {
        let (mut a, mut b, page) = pair(&["keep me", "x"]);
        a.set_node_kind(page, 0, Kind::Rule).unwrap();
        b.set_node_kind(page, 0, Kind::Heading(1)).unwrap();
        sync(&mut a, &mut b);
        assert_eq!(a.nodes(page).len(), 2);
    }
}

#[test]
fn converting_the_same_paragraph_twice_keeps_one_copy() {
    let (mut a, mut b, page) = pair(&["let x"]);
    for d in [&mut a, &mut b] {
        d.set_node_kind(
            page,
            0,
            Kind::Code {
                lang: "rust".into(),
                id: None,
            },
        )
        .unwrap();
    }
    sync(&mut a, &mut b);
    assert_eq!(texts(&a, page), ["let x"]);
}

#[test]
fn undoing_the_same_erase_twice_restores_one_stroke() {
    let mut a = Document::new();
    let layer = a.add_layer();
    a.add_stroke(layer, &line(0.));
    let mut b = reload(&a);
    for d in [&mut a, &mut b] {
        d.enable_canvas_history();
        d.remove_stroke(layer, 0);
    }
    sync(&mut a, &mut b);
    a.canvas_undo(false);
    b.canvas_undo(false);
    sync(&mut a, &mut b);
    assert_eq!(a.layers()[0].strokes(), 1);
}

#[test]
fn concurrent_cuts_before_a_pen_lift_keep_edits_to_the_far_run() {
    let mut a = Document::new();
    let l = a.add_layer();
    let points = [(0., false), (100., true), (200., false), (300., true)];
    a.add_stroke(
        l,
        &pack_dashed(&points.map(|(x, joined)| ([x, 0., 1.], joined)), 1),
    );
    let mut b = reload(&a);
    a.cut_strokes(l, &[([20., 0.], 3.)]);
    b.cut_strokes(l, &[([40., 0.], 3.)]);
    let ids = [&a, &b].map(|d| d.stroke_id(l, d.layers()[0].strokes() - 1).unwrap());
    sync(&mut a, &mut b);
    assert!(
        ids.iter()
            .all(|id| a.layers()[0].stroke_index(*id).is_some())
    );
}

#[test]
fn a_writer_refuses_what_a_reader_hides() {
    let page = Page::preset(Preset::A4);
    let kinds = [
        BlockKind::Page(Page {
            page_h: 0.,
            ..page.clone()
        }),
        BlockKind::Page(Page {
            margin: 200.,
            ..page
        }),
        BlockKind::Shape {
            shape: Shape::Line([[0., f32::NAN], [1., 1.]]),
            color: 0,
            size: 2.,
            dashed: false,
            filled: false,
        },
        BlockKind::Pdf {
            blob: "".into(),
            pages: vec![[10., 10.]],
        },
    ];
    for kind in kinds {
        let mut d = Document::new();
        let layer = d.add_layer();
        if let Some(id) = d.add_block(layer, [0., 0., 100., 100.], kind) {
            let back = reload(&d);
            assert_eq!(
                back.find_block(id).map(|b| &b.1.kind),
                Some(&d.find_block(id).unwrap().1.kind)
            );
        }
    }
}

#[test]
fn a_block_turned_into_a_page_survives_a_reload() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let kind = BlockKind::Text {
        text: "hi".into(),
        size: 12.,
        color: 0,
    };
    let id = d.add_block(layer, [0., 0., 100., 100.], kind).unwrap();
    d.set_kind(id, BlockKind::Page(Page::preset(Preset::A4)));
    assert!(reload(&d).find_block(id).is_some());
}

#[test]
fn a_piece_inherited_concurrently_can_be_raised_and_lowered() {
    let mut a = Document::new();
    let (low, high) = (a.add_layer(), a.add_layer());
    a.add_stroke(low, &line(0.));
    let mut b = reload(&a);
    a.move_to_layer(&stroke(low, 0), high);
    b.cut_strokes(low, &[([60., 0.], 9.), ([140., 0.], 9.)]);
    sync(&mut a, &mut b);
    assert_eq!(a.layers()[1].strokes(), 3);
    // The pieces without a marker sit above the array's records.
    for (from, higher) in [(0, true), (2, false), (1, true), (0, true)] {
        let id = stack(&a)[1][from];
        let index = a.layers()[1].stroke_index(id).unwrap();
        assert!(a.reorder(high, &[stroke(high, index)], higher));
        let at = if higher { from + 1 } else { from - 1 };
        assert_eq!(stack(&a)[1].iter().position(|&s| s == id), Some(at));
        assert_eq!(stack(&a), stack(&reload(&a)));
    }
}

#[test]
fn a_locked_half_neither_blocks_nor_follows_a_move_or_its_undo() {
    let (mut d, low, high) = halves();
    d.set_locked(&stroke(low, 1), true);
    d.enable_canvas_history();
    let other = d.stroke_id(low, 1).unwrap();
    assert!(d.move_to_layer(&stroke(low, 0), high));
    assert_eq!(d.layers()[0].stroke_index(other), Some(0));
    assert!(d.canvas_undo(false));
    assert_eq!(d.layers()[0].strokes(), 2);
    assert!(d.canvas_undo(true));
    assert_eq!(reload(&d).layers()[0].strokes(), 1);
}

#[test]
fn halves_on_a_page_stay_when_one_is_reattached_or_released() {
    let (mut d, low, _) = halves();
    let page = |d: &mut Document, x| {
        let kind = BlockKind::Page(Page::preset(Preset::A4));
        d.add_block(low, [x, 0., 300., 400.], kind).unwrap()
    };
    let (first, second) = (page(&mut d, 500.), page(&mut d, 900.));
    let ids = [0, 1].map(|i| d.stroke_id(low, i).unwrap());
    for index in [1, 0] {
        d.anchor(&stroke(low, index), first, 0, [0., 0.], false)
            .unwrap();
    }
    let left = ElementHandle::Ink {
        page: first,
        id: ids[0],
    };
    let right = ElementHandle::Ink {
        page: first,
        id: ids[1],
    };
    let kept = d.bounds(&right);
    d.anchor(&left, second, 0, [0., 0.], false).unwrap();
    for d in [&d, &reload(&d)] {
        assert_eq!(d.page_slots(first).len(), 1);
        assert_eq!(d.bounds(&right), kept);
    }
    d.unanchor(&ElementHandle::Ink {
        page: second,
        id: ids[0],
    })
    .unwrap();
    for d in [&d, &reload(&d)] {
        assert_eq!(d.layers()[0].strokes(), 1);
        assert_eq!(d.bounds(&right), kept);
    }
}

#[test]
fn removing_a_restored_stroke_removes_every_record_of_it() {
    let mut a = Document::new();
    let layer = a.add_layer();
    a.add_stroke(layer, &line(0.));
    let mut b = reload(&a);
    for d in [&mut a, &mut b] {
        d.enable_canvas_history();
        d.remove_stroke(layer, 0);
        d.canvas_undo(false);
    }
    sync(&mut a, &mut b);
    assert_eq!(a.layers()[0].strokes(), 1);
    a.remove_stroke(layer, 0);
    sync(&mut a, &mut b);
    for d in [&a, &b, &reload(&a)] {
        assert_eq!(d.layers()[0].strokes(), 0);
    }
}

#[test]
fn a_move_past_what_geometry_holds_is_refused() {
    let mut d = Document::new();
    let layer = d.add_layer();
    d.add_stroke(layer, &line(0.));
    d.add_stroke(layer, &line(50.));
    assert_eq!(d.translate_strokes(layer, &[0], [1e6, 0.]), 1);
    let at = d.layers()[0].stroke_bounds().to_vec();
    assert_eq!(d.translate_strokes(layer, &[0, 1], [1e7, 0.]), 0);
    let far = Affine::between([0., 0., 1., 1.], [1e7, 0., 1., 1.]);
    assert_eq!(d.transform_strokes(layer, &[0, 1], far), 0);
    for d in [&d, &reload(&d)] {
        assert_eq!(d.layers()[0].stroke_bounds(), at);
    }
}

#[test]
fn a_placed_piece_whose_cut_is_undone_leaves_no_second_copy() {
    let mut a = Document::new();
    let layer = a.add_layer();
    a.add_stroke(layer, &line(0.));
    let kind = BlockKind::Page(Page::preset(Preset::A4));
    let page = a.add_block(layer, [0., 0., 300., 400.], kind).unwrap();
    let id = a.stroke_id(layer, 0).unwrap();
    a.anchor(&stroke(layer, 0), page, 0, [0., 0.], false)
        .unwrap();
    let mut b = reload(&a);
    b.enable_canvas_history();
    b.cut_registered_ink(page, id, &[([100., 0.], 9.)]);
    sync(&mut a, &mut b);
    let piece = a.page_slots(page).iter().find(|s| s.id != id).unwrap().id;
    let piece = ElementHandle::Ink { page, id: piece };
    a.anchor(&piece, page, 0, [5., 5.], false).unwrap();
    sync(&mut a, &mut b);
    assert!(b.canvas_undo(false));
    sync(&mut a, &mut b);
    assert_eq!(a.page_slots(page).len(), 1);
    assert_eq!(b.page_slots(page).len(), 1);
    assert!(b.canvas_undo(true));
    sync(&mut a, &mut b);
    assert_eq!(a.page_slots(page).len(), 2);
    assert_eq!(a.page_slots(page), reload(&a).page_slots(page));
}

#[test]
fn a_page_placement_on_a_superseded_piece_reaches_the_survivor() {
    let mut a = Document::new();
    let l = a.add_layer();
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = a.add_block(l, [0., 0., 300., 400.], page).unwrap();
    a.add_stroke(l, &pack_stroke(&[[0., 0., 2.], [200., 0., 2.]], 1));
    let mut b = reload(&a);
    // The overlapping cut starts later, so its far run survives.
    a.cut_strokes(l, &[([90., 0.], 9.)]);
    b.cut_strokes(l, &[([105., 0.], 9.)]);
    a.anchor(&stroke(l, 1), page, 0, [0., 0.], false).unwrap();
    sync(&mut a, &mut b);
    for d in [&a, &b, &reload(&a)] {
        assert_eq!((d.layers()[0].strokes(), d.page_slots(page).len()), (1, 1));
    }
    let id = a.page_slots(page)[0].id;
    a.remove_ink(page, id);
    for d in [&a, &reload(&a)] {
        assert_eq!((d.layers()[0].strokes(), d.page_slots(page).len()), (1, 0));
    }
}

/// What each layer paints and each page holds, with where it is.
fn shown(d: &Document, page: Id) -> (Vec<Vec<(Id, [i32; 4])>>, Vec<Id>) {
    let at = |e: &ElementHandle| d.bounds(e).unwrap().map(|v| v.round() as i32);
    let layers = d
        .layers()
        .iter()
        .zip(stack(d))
        .map(|(l, ids)| {
            ids.into_iter()
                .map(|id| match l.stroke_index(id) {
                    Some(index) => (id, at(&stroke(l.id, index))),
                    None if d.find_block(id).is_some() => (id, at(&ElementHandle::Block(id))),
                    None => {
                        let mut blocks = d.layers().iter().flat_map(|l| d.blocks(l.id));
                        let on = |b: &&Block| match &b.kind {
                            BlockKind::Page(p) => p.ink.iter().any(|i| i.id == id),
                            _ => false,
                        };
                        let page = blocks.find(on).unwrap().id;
                        (id, at(&ElementHandle::Ink { page, id }))
                    }
                })
                .collect()
        })
        .collect();
    let mut pages: Vec<_> = d.page_slots(page).iter().map(|s| s.id).collect();
    pages.sort();
    (layers, pages)
}

/// The live document, a reload and a replica show the same.
fn agree(a: &mut Document, b: &mut Document, page: Id) {
    sync(a, b);
    let live = shown(a, page);
    assert_eq!(live, shown(&reload(a), page));
    assert_eq!(live, shown(b, page));
    assert_eq!(live, shown(&reload(b), page));
}

/// A line erased into four pieces, each cut from the one before, and an uncut line.
fn pieces() -> (Document, LayerId, LayerId, Id) {
    let mut d = Document::new();
    let (low, high) = (d.add_layer(), d.add_layer());
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = d.add_block(low, [0., 300., 300., 400.], page).unwrap();
    d.add_stroke(low, &line(0.));
    d.add_stroke(low, &line(50.));
    for x in [50., 100., 150.] {
        d.cut_strokes(low, &[([x, 0.], 5.)]);
    }
    assert_eq!(d.layers()[0].strokes(), 5);
    (d, low, high, page)
}

fn anchor(d: &mut Document, e: ElementHandle, page: Id) -> Option<ElementHandle> {
    d.anchor(&e, page, 0, [0., 0.], false)
}

#[test]
fn a_selection_moved_together_pins_only_what_stays_and_undoes_in_one_step() {
    for to_page in [true, false] {
        // Everything, all but the second piece, and everything with the third locked.
        for (left, locked) in [(None, None), (Some(1), None), (None, Some(2))] {
            let (mut a, low, high, page) = pieces();
            let ids: Vec<_> = (0..4).map(|i| a.stroke_id(low, i).unwrap()).collect();
            if let Some(i) = locked {
                assert!(a.set_locked(&stroke(low, i), true));
            }
            a.enable_canvas_history();
            let mut b = reload(&a);
            let before = shown(&a, page);
            let size = a.encode().len();
            let one = |d: &mut Document, e: ElementHandle| match to_page {
                true => anchor(d, e, page),
                false => d.move_to_layer(&e, high).then_some(e),
            };
            // The order that would pin every piece if they were moved one by one.
            let selected: Vec<_> = (0..4)
                .filter(|&i| Some(i) != left)
                .map(|i| (stroke(low, i), ()))
                .collect();
            a.move_together(selected, |d, e, ()| one(d, e));
            let stays = |id| {
                let i = ids.iter().position(|&found| found == id).unwrap() as u32;
                Some(i) == left || Some(i) == locked
            };
            for &id in &ids {
                assert_eq!(a.layers()[0].stroke_index(id).is_some(), stays(id));
            }
            for &(id, at) in &before.0[0] {
                if ids.contains(&id) && stays(id) {
                    assert!(shown(&a, page).0[0].contains(&(id, at)));
                }
            }
            if left.is_none() && locked.is_none() {
                let together = a.encode().len() - size;
                let (mut c, layer, high, page) = pieces();
                let size = c.encode().len();
                for id in (0..4)
                    .map(|i| c.stroke_id(layer, i).unwrap())
                    .collect::<Vec<_>>()
                {
                    let index = c.layers()[0].stroke_index(id).unwrap();
                    match to_page {
                        true => assert!(anchor(&mut c, stroke(layer, index), page).is_some()),
                        false => assert!(c.move_to_layer(&stroke(layer, index), high)),
                    }
                }
                assert!(together < c.encode().len() - size);
            }
            agree(&mut a, &mut b, page);
            assert_eq!(a.replay_canvas_history(false), HistoryResult::Applied);
            assert_eq!(shown(&a, page), before);
            agree(&mut a, &mut b, page);
        }
    }
}

#[test]
fn a_pin_arriving_or_leaving_with_or_without_a_real_move_reads_the_same_everywhere() {
    let (mut a, low, high, page) = pieces();
    a.enable_canvas_history();
    let mut b = reload(&a);
    b.enable_canvas_history();
    // Pins and a real move in one update.
    let other = (0..5).find(|&i| b.bounds(&stroke(low, i)).unwrap()[1] > 25.);
    let other = b.stroke_id(low, other.unwrap()).unwrap();
    anchor(&mut b, stroke(low, 0), page).unwrap();
    let index = b.layers()[0].stroke_index(other).unwrap();
    assert!(b.move_to_layer(&stroke(low, index), high));
    agree(&mut a, &mut b, page);

    // Only pins leave, and come back.
    let (mut a, low, _, page) = pieces();
    a.enable_canvas_history();
    let mut b = reload(&a);
    let before = shown(&a, page);
    anchor(&mut a, stroke(low, 0), page).unwrap();
    agree(&mut a, &mut b, page);
    let after = shown(&a, page);
    assert_eq!(a.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(shown(&a, page), before);
    agree(&mut a, &mut b, page);
    assert_eq!(a.replay_canvas_history(true), HistoryResult::Applied);
    assert_eq!(shown(&a, page), after);
    agree(&mut a, &mut b, page);
    // A second move of a pinned piece, which drops its pin.
    anchor(&mut a, stroke(low, 0), page).unwrap();
    agree(&mut a, &mut b, page);
}

#[test]
fn a_peers_move_arriving_after_a_pin_reads_the_same_everywhere() {
    // The peer moves the piece the others were cut from, having seen the cuts.
    let (mut a, low, high, page) = pieces();
    let mut b = reload(&a);
    b.enable_canvas_history();
    anchor(&mut a, stroke(low, 1), page).unwrap();
    assert!(b.move_to_layer(&stroke(low, 0), high));
    agree(&mut a, &mut b, page);
    // Then moves a pinned piece, and takes that back.
    assert!(b.move_to_layer(&stroke(low, 0), high));
    agree(&mut a, &mut b, page);
    assert_eq!(b.replay_canvas_history(false), HistoryResult::Applied);
    agree(&mut a, &mut b, page);

    // The peer moves the stroke before it has heard of any cut.
    let mut a = Document::new();
    let (low, high) = (a.add_layer(), a.add_layer());
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = a.add_block(low, [0., 300., 300., 400.], page).unwrap();
    a.add_stroke(low, &line(0.));
    let mut b = reload(&a);
    a.cut_strokes(low, &[([100., 0.], 9.)]);
    anchor(&mut a, stroke(low, 1), page).unwrap();
    assert!(b.move_to_layer(&stroke(low, 0), high));
    agree(&mut a, &mut b, page);
}

#[test]
fn removing_and_restoring_a_layer_with_pinned_pieces_reads_the_same_everywhere() {
    let (mut a, low, _, page) = pieces();
    anchor(&mut a, stroke(low, 0), page).unwrap();
    a.enable_canvas_history();
    let mut b = reload(&a);
    let before = shown(&a, page);
    a.remove_layer(low);
    agree(&mut a, &mut b, page);
    assert_eq!(a.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(shown(&a, page), before);
    agree(&mut a, &mut b, page);
}

#[test]
fn a_pin_that_arrives_alone_beside_a_real_move_brings_its_piece_back() {
    let mut a = Document::new();
    let (low, high) = (a.add_layer(), a.add_layer());
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = a.add_block(low, [0., 300., 300., 400.], page).unwrap();
    a.add_stroke(low, &line(0.));
    let mut b = reload(&a);
    // The mover sees no cut, so the pieces follow it once they meet.
    assert!(a.move_to_layer(&stroke(low, 0), high));
    b.cut_strokes(low, &[([70., 0.], 5.)]);
    b.cut_strokes(low, &[([130., 0.], 5.)]);
    let mut c = reload(&b);
    c.enable_canvas_history();
    sync(&mut a, &mut b);
    assert_eq!(a.layers()[1].strokes(), 3);
    // Unaware of the move, anchoring the middle piece pins the last one where it was.
    anchor(&mut c, stroke(low, 1), page).unwrap();
    agree(&mut a, &mut c, page);
    assert_eq!(a.layers()[0].strokes(), 1);
    assert_eq!(c.replay_canvas_history(false), HistoryResult::Applied);
    agree(&mut a, &mut c, page);
    assert_eq!(a.layers()[1].strokes(), 3);
}

#[test]
fn a_pin_coming_or_going_beside_page_ink_moves_its_piece_off_and_back_onto_the_page() {
    let mut a = Document::new();
    let low = a.add_layer();
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = a.add_block(low, [0., 300., 300., 400.], page).unwrap();
    let other = BlockKind::Page(Page::preset(Preset::A4));
    let other = a.add_block(low, [400., 300., 300., 400.], other).unwrap();
    a.add_stroke(low, &line(0.));
    let mut b = reload(&a);
    // Hung whole, before any cut is heard of, so the pieces follow it onto the page.
    anchor(&mut a, stroke(low, 0), page).unwrap();
    b.cut_strokes(low, &[([70., 0.], 5.)]);
    b.cut_strokes(low, &[([130., 0.], 5.)]);
    let mut c = reload(&b);
    c.enable_canvas_history();
    sync(&mut a, &mut b);
    assert_eq!(a.page_slots(page).len(), 3);
    // Unaware of that, hanging the middle piece elsewhere pins the last one where it was.
    anchor(&mut c, stroke(low, 1), other).unwrap();
    agree(&mut a, &mut c, page);
    assert!(a.page_slots(page).len() < 2);
    assert_eq!(c.replay_canvas_history(false), HistoryResult::Applied);
    agree(&mut a, &mut c, page);
    assert_eq!(a.page_slots(page).len(), 3);
}
