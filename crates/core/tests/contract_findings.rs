//! Each test states what the contract promises and fails today; drop its `ignore` with the fix.

mod common;

use common::*;
use myelin_core::{
    block::*,
    doc::{Document, ElementHandle, LayerId, PaintRun},
    node::*,
    shape::Shape,
    stroke::*,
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
            })
            .collect()
    };
    d.layers().iter().map(of).collect()
}

fn reload(d: &Document) -> Document {
    Document::load(&d.encode()).unwrap()
}

#[test]
#[ignore = "the unselected half follows the selected one"]
fn moving_one_half_of_an_erased_stroke_leaves_the_other_half() {
    let (mut d, low, high) = halves();
    assert!(d.move_to_layer(&stroke(low, 0), high));
    assert_eq!(d.layers()[0].strokes(), 1);
}

#[test]
#[ignore = "both halves attach"]
fn attaching_one_half_of_an_erased_stroke_leaves_the_other_half() {
    let (mut d, low, _) = halves();
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let page = d.add_block(low, [500., 0., 300., 400.], page).unwrap();
    d.anchor(&stroke(low, 0), page, 0, [0., 0.], false).unwrap();
    assert_eq!((d.layers()[0].strokes(), d.page_slots(page).len()), (1, 1));
}

#[test]
#[ignore = "panics: index outside the range of the stroke array"]
fn a_moved_half_can_be_raised_past_the_other() {
    let (mut d, low, high) = halves();
    d.move_to_layer(&stroke(low, 0), high);
    d.remove_stroke(high, 0);
    d.reorder(high, &[stroke(high, 0)], true);
}

#[test]
#[ignore = "the live stack differs from a reload"]
fn moved_halves_stack_the_same_live_and_after_reload() {
    let (mut a, low, high) = halves();
    let mut b = reload(&a);
    a.move_to_layer(&stroke(low, 0), high);
    b.add_stroke(high, &line(90.));
    sync(&mut a, &mut b);
    assert_eq!(stack(&a), stack(&reload(&a)));
}

#[test]
#[ignore = "the half jumps back to the original layer"]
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
#[ignore = "the node is hidden with its text whenever the text kind wins"]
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
#[ignore = "the text is written twice"]
fn converting_the_same_paragraph_twice_keeps_one_copy() {
    let (mut a, mut b, page) = pair(&["let x"]);
    for d in [&mut a, &mut b] {
        d.set_node_kind(
            page,
            0,
            Kind::Code {
                lang: "rust".into(),
            },
        )
        .unwrap();
    }
    sync(&mut a, &mut b);
    assert_eq!(texts(&a, page), ["let x"]);
}

#[test]
#[ignore = "two strokes share one UUID, and live and reload edit different ones"]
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
#[ignore = "one peer's piece has no alias, so its edit is lost"]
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
#[ignore = "accepted and shown, then hidden or changed by a reload"]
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
#[ignore = "the page is missing after a reload"]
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
