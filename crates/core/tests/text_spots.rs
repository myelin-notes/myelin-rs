mod common;

use common::sync;
use myelin_core::{
    anchor::{Hang, TextSpot},
    block::{BlockId, BlockKind, Id, Page},
    doc::{Document, ElementHandle, HistoryResult, LayerId},
    node::{Kind, Marks, NodeData, Pos},
    stroke::pack_stroke,
};
use std::collections::HashMap;

type Shown = (usize, Option<(Option<(usize, usize)>, usize)>);

fn page(texts: &[&str]) -> (Document, LayerId, BlockId) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let kind = BlockKind::Page(Page::custom());
    let page = d.add_block(layer, [0., 0., 400., 400.], kind).unwrap();
    for (i, text) in texts.iter().enumerate() {
        d.insert_node(page, i, NodeData::plain(Kind::Para, text))
            .unwrap();
    }
    (d, layer, page)
}

fn within(node: usize, cell: Option<(usize, usize)>, at: usize) -> Hang {
    let drop = 26.;
    Hang {
        node,
        spot: Some(TextSpot { cell, at, drop }),
    }
}

fn ink(d: &mut Document, page: BlockId, at: Hang) -> Id {
    let line = pack_stroke(&[[20., 60., 2.], [90., 60., 2.]], 1);
    match d.add_anchored_stroke(page, &line, at, [0., 20.], false, 0.) {
        Some(ElementHandle::Ink { id, .. }) => id,
        other => panic!("{other:?}"),
    }
}

/// Where the element hangs: its node, and the cell and offset inside it. A fresh load agrees.
#[track_caller]
fn shown(d: &Document, page: BlockId, id: Id) -> Shown {
    let slots = d.page_slots(page);
    assert_eq!(slots, Document::load(&d.encode()).unwrap().page_slots(page));
    let slot = slots.iter().find(|s| s.id == id).unwrap();
    (slot.node, slot.spot.map(|t| (t.cell, t.at)))
}

fn typed(d: &mut Document, page: BlockId, node: usize, at: usize, text: &str) {
    d.insert(page, Pos { node, at }, text, &Marks::default())
        .unwrap();
}

#[test]
fn ink_and_blocks_follow_their_character_and_typing_writes_nothing_about_them() {
    let (mut d, layer, page) = page(&["one", "zwölf 数 words here"]);
    let word = "zwölf 数 ".len();
    let mark = ink(&mut d, page, within(1, None, word));
    let flag = BlockKind::Flag {
        type_id: String::new(),
        label: String::new(),
    };
    let flag = d.add_block(layer, [30., 50., 0., 0.], flag).unwrap();
    let e = ElementHandle::Block(flag);
    d.anchor(&e, page, within(1, None, word), [0., 20.], false)
        .unwrap();
    let mut peer = Document::load(&d.encode()).unwrap();
    let seen = d.session(Document::FORMAT).unwrap().state_vector();

    typed(&mut d, page, 1, 0, "éé ");
    let update = d.session(Document::FORMAT).unwrap().update_since(&seen);
    assert!(update.len() < 60, "{} bytes", update.len());
    typed(&mut peer, page, 1, word + 5, "!");
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "above"))
        .unwrap();
    sync(&mut d, &mut peer);
    for d in [&d, &peer] {
        for id in [mark, flag] {
            assert_eq!(shown(d, page, id), (2, Some((None, word + 5))));
        }
    }
    // Its character goes, then the whole word: the place between its neighbours stays.
    d.delete(
        page,
        Pos { node: 2, at: word },
        Pos {
            node: 2,
            at: word + 9,
        },
    )
    .unwrap();
    assert_eq!(shown(&d, page, mark), (2, Some((None, word))));
    // The node keeps its text when its kind changes, and hides it as a figure would.
    d.set_node_kind(page, 2, Kind::Heading(2)).unwrap();
    assert_eq!(shown(&d, page, mark), (2, Some((None, word))));
    d.remove_node(page, 2).unwrap();
    assert_eq!(shown(&d, page, mark), (2, None));
}

#[test]
fn a_spot_at_the_end_or_in_an_empty_text_stays_at_the_end() {
    let (mut d, _, page) = page(&["", "end"]);
    let (empty, end) = (
        ink(&mut d, page, within(0, None, 0)),
        ink(&mut d, page, within(1, None, 99)),
    );
    assert_eq!(shown(&d, page, empty), (0, Some((None, 0))));
    typed(&mut d, page, 0, 0, "now");
    typed(&mut d, page, 1, 3, "ing");
    assert_eq!(shown(&d, page, empty), (0, Some((None, 3))));
    assert_eq!(shown(&d, page, end), (1, Some((None, 6))));
}

#[test]
fn a_spot_in_a_cell_follows_its_row_and_column() {
    let (mut d, _, page) = page(&["above"]);
    d.insert_table(page, 1, 2, 2).unwrap();
    let columns = |d: &Document| match &d.nodes(page)[1].kind {
        Kind::Table(t) => t.columns.clone(),
        _ => unreachable!(),
    };
    let last = columns(&d)[1].clone();
    d.edit_table_cell(page, 1, 2, &last, 0..0, "cell text")
        .unwrap();
    let mark = ink(&mut d, page, within(1, Some((2, 1)), 5));
    assert_eq!(shown(&d, page, mark), (1, Some((Some((2, 1)), 5))));
    d.table_add_row(page, 1, 1).unwrap();
    d.table_add_col(page, 1, 0).unwrap();
    d.edit_table_cell(page, 1, 3, &last, 0..0, "my ").unwrap();
    assert_eq!(shown(&d, page, mark), (1, Some((Some((3, 2)), 8))));

    // Another cell's text does not hold it, and without its row it hangs from the table.
    d.table_remove_row(page, 1, 3).unwrap();
    assert_eq!(shown(&d, page, mark), (1, None));
}

#[test]
fn undoing_a_page_deletion_agrees_everywhere() {
    let (mut d, _, page) = page(&["some words", ""]);
    let marks = [
        ink(&mut d, page, within(0, None, 5)),
        ink(&mut d, page, within(1, None, 0)),
    ];
    let mut peer = Document::load(&d.encode()).unwrap();
    d.enable_canvas_history();
    d.canvas_undo_boundary();
    d.remove_block(page);
    sync(&mut d, &mut peer);
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    sync(&mut d, &mut peer);
    // The restored text is a new one, and only `d` knows what it replaced.
    for ((node, id), at) in marks.into_iter().enumerate().zip([5, 0]) {
        assert_eq!(shown(&d, page, id), (node, Some((None, at))));
        assert_eq!(shown(&peer, page, id), (node, Some((None, at))));
        let e = ElementHandle::Ink { page, id };
        assert_eq!(d.bounds(&e).unwrap()[2..], peer.bounds(&e).unwrap()[2..]);
    }
}

#[test]
fn a_copied_page_holds_its_ink_at_the_same_places_in_its_own_text() {
    let (mut d, layer, page) = page(&["bold words", "plain"]);
    d.insert_table(page, 2, 1, 2).unwrap();
    let Kind::Table(t) = &d.nodes(page)[2].kind else {
        unreachable!()
    };
    let last = t.columns[1].clone();
    d.edit_table_cell(page, 2, 1, &last, 0..0, "cell").unwrap();
    ink(&mut d, page, within(0, None, 5));
    ink(&mut d, page, within(1, None, 5));
    ink(&mut d, page, within(2, Some((1, 1)), 2));
    let gone = ink(&mut d, page, within(1, None, 1));
    d.remove_ink(page, gone);

    let clip = d.copy_elements(&[ElementHandle::Block(page)], &HashMap::new());
    let mut other = Document::new();
    let to = other.add_layer();
    for (d, to) in [(&mut d, layer), (&mut other, to)] {
        let [ElementHandle::Block(copy)] = d.paste_elements(&clip, to, [500., 0.])[..] else {
            panic!()
        };
        typed(d, copy, 0, 0, "very ");
        let slots: Vec<_> = d.page_slots(copy).iter().map(|s| s.id).collect();
        let places: Vec<_> = slots.into_iter().map(|id| shown(d, copy, id)).collect();
        assert_eq!(
            places,
            [
                (0, Some((None, 10))),
                (1, Some((None, 5))),
                (2, Some((Some((1, 1)), 2))),
            ]
        );
    }
    let first = d.page_slots(page)[0].id;
    assert_eq!(shown(&d, page, first), (0, Some((None, 5))));
}

#[test]
fn erased_pieces_keep_the_spot_and_releasing_ink_drops_it() {
    let (mut d, _, page) = page(&["a few words"]);
    let id = ink(&mut d, page, within(0, None, 6));
    d.cut_registered_ink(page, id, &[([55., 60.], 6.)]);
    let pieces: Vec<_> = d.page_slots(page).iter().map(|s| s.id).collect();
    assert_eq!(pieces.len(), 2);
    typed(&mut d, page, 0, 0, "only ");
    for id in pieces {
        assert_eq!(shown(&d, page, id), (0, Some((None, 11))));
    }
    let e = ElementHandle::Ink { page, id };
    let free = d.unanchor(&e).unwrap();
    let again = d.anchor(&free, page, 0, [0., 20.], false).unwrap();
    let ElementHandle::Ink { id, .. } = again else {
        panic!()
    };
    assert_eq!(shown(&d, page, id), (0, None));
}

#[test]
fn undoing_a_split_returns_the_spots_and_leaves_the_older_steps_undoable() {
    let (mut d, layer, page) = page(&["some long words here"]);
    let kind = BlockKind::Latex {
        src: "x".into(),
        color: 0,
    };
    let block = d.add_block(layer, [30., 50., 20., 20.], kind).unwrap();
    d.enable_canvas_history();
    let e = ElementHandle::Block(block);
    let mark = ink(&mut d, page, within(0, None, 10));
    d.canvas_undo_boundary();
    d.anchor(&e, page, within(0, None, 5), [0., 20.], false)
        .unwrap();
    d.canvas_undo_boundary();
    d.anchor(&e, page, within(0, None, 15), [0., 20.], false)
        .unwrap();
    d.canvas_undo_boundary();
    let mut peer = Document::load(&d.encode()).unwrap();
    let step = |d: &mut Document, peer: &mut Document, redo| {
        assert_eq!(d.replay_canvas_history(redo), HistoryResult::Applied);
        sync(d, peer);
    };
    let at = |d: &Document, peer: &Document, id, at| {
        assert_eq!(shown(d, page, id), (0, Some((None, at))));
        assert_eq!(shown(peer, page, id), (0, Some((None, at))));
    };

    d.split(page, Pos { node: 0, at: 4 }).unwrap();
    sync(&mut d, &mut peer);
    at(&d, &peer, mark, 4);
    for _ in 0..3 {
        step(&mut d, &mut peer, false);
        at(&d, &peer, mark, 10);
        at(&d, &peer, block, 15);
        step(&mut d, &mut peer, true);
        assert_eq!(d.nodes(page).len(), 2);
    }
    step(&mut d, &mut peer, false);

    // The corrections took no step of their own and did not get in the way of these.
    step(&mut d, &mut peer, false);
    at(&d, &peer, block, 5);
    step(&mut d, &mut peer, true);
    at(&d, &peer, block, 15);
    step(&mut d, &mut peer, false);
    step(&mut d, &mut peer, false);
    assert!(d.find_block(block).unwrap().1.anchor.is_none());
    step(&mut d, &mut peer, false);
    for d in [&d, &peer] {
        assert!(d.page_slots(page).is_empty());
        assert_eq!(d.layers()[0].strokes(), 0);
    }
    step(&mut d, &mut peer, true);
    at(&d, &peer, mark, 10);
}
