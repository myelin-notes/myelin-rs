mod common;

use common::*;
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle, HistoryResult},
    markdown,
    node::{Kind, MarkEdit, Marks, NodeData, Numbering, OBJECT, Pos},
    stroke,
    table::Table,
};
use yrs::{Array, Doc, Map, MapRef, Out, ReadTxn, Transact, Update, updates::decoder::Decode};

fn p(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

fn numbers(d: &Document, id: BlockId) -> Vec<u32> {
    let mut n = Numbering::default();
    d.nodes(id).iter().map(|node| n.step(&node.kind)).collect()
}

fn list(start: u32, texts: &[&str]) -> (Document, BlockId) {
    let (mut d, id) = new_page(&[]);
    for (i, text) in texts.iter().enumerate() {
        let start = if i == 0 { start } else { 1 };
        d.insert_node(
            id,
            i,
            NodeData::plain(Kind::Ordered { level: 0, start }, text),
        )
        .unwrap();
    }
    (d, id)
}

#[test]
fn first_nodes_added_by_two_peers_merge() {
    let (mut a, mut b, page) = pair(&[]);
    a.insert_node(page, 0, NodeData::plain(Kind::Para, "a"))
        .unwrap();
    b.insert_node(page, 0, NodeData::plain(Kind::Para, "b"))
        .unwrap();
    sync(&mut a, &mut b);
    assert_eq!(a.nodes(page).len(), 2);
    assert_eq!(texts(&a, page), texts(&b, page));
}

#[test]
fn a_move_cannot_resurrect_a_deleted_node() {
    let (mut a, mut b, page) = pair(&["one", "two", "three"]);
    a.remove_node(page, 0).unwrap();
    b.move_node(page, 0, 2).unwrap();
    sync(&mut a, &mut b);
    for d in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(texts(d, page), ["two", "three"]);
    }
}

#[test]
fn a_kind_change_keeps_a_concurrent_move() {
    let (mut a, mut b, page) = pair(&["one", "two"]);
    a.set_node_kind(page, 0, Kind::Rule).unwrap();
    b.move_node(page, 0, 1).unwrap();
    sync(&mut a, &mut b);
    for d in [&a, &b] {
        assert_eq!(d.nodes(page)[1].kind, Kind::Rule);
    }
}

#[test]
fn a_kind_without_text_hides_the_words_and_keeps_them() {
    let (mut a, mut b, page) = pair(&["keep"]);
    a.enable_canvas_history();
    a.set_marks(page, p(0, 0), p(0, 4), &MarkEdit::Bold(true))
        .unwrap();
    a.insert_object(page, p(0, 4), "x").unwrap();
    b.apply_snapshot(&a.encode()).unwrap();
    let before = a.nodes(page)[0].data();
    a.page_undo_boundary(page);
    let table = Kind::Table(Box::new(Table::blank(1, 2)));
    a.set_node_kind(page, 0, table).unwrap();
    assert_eq!(a.nodes(page)[0].text, "");

    b.insert(page, p(0, 0), "typed ", &Marks::default())
        .unwrap();
    sync(&mut a, &mut b);
    assert_eq!(texts(&a, page), [""]);
    assert!(a.page_undo(page, false));
    assert_eq!(a.nodes(page)[0].text, format!("typed keep{OBJECT}"));
    assert_eq!(a.nodes(page)[0].kind, before.kind);

    // Going to a plain kind flattens the formula in place; marks go.
    a.set_node_kind(page, 0, Kind::Rule).unwrap();
    let lang = String::new();
    a.set_node_kind(page, 0, Kind::Code { lang, id: None })
        .unwrap();
    let node = &a.nodes(page)[0];
    assert_eq!((&*node.text, node.objects.len()), ("typed keep$x$", 0));
    assert!(node.marks.iter().all(|m| m.1 == Marks::default()));
}

#[test]
fn a_copied_rule_leaves_its_hidden_words_behind() {
    let (mut d, page) = new_page(&["secret", "shown"]);
    d.set_node_kind(page, 0, Kind::Rule).unwrap();
    let clip = d.copy_elements(&[ElementHandle::Block(page)], &Default::default());
    let mut to = Document::new();
    let layer = to.add_layer();
    let pasted = to.paste_elements(&clip, layer, [0., 0.]);
    let [ElementHandle::Block(copy)] = pasted[..] else {
        panic!("{pasted:?}");
    };
    to.set_node_kind(copy, 0, Kind::Para).unwrap();
    assert_eq!(texts(&to, copy), ["", "shown"]);
    let saved = to.encode();
    assert!(!saved.windows(6).any(|w| w == b"secret"));
}

/// Drops the marker at `at`, as no single client would.
fn unplace(d: &Document, at: u32) -> Document {
    let raw = Doc::new();
    let buckets = raw.get_or_insert_map("buckets");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&d.encode()[Document::FORMAT.len()..]).unwrap())
        .unwrap();
    let mut txn = raw.transact_mut();
    let order = buckets
        .iter(&txn)
        .filter_map(|(_, v)| match v {
            Out::YMap(bucket) => match bucket.get(&txn, "blocks") {
                Some(Out::YMap(blocks)) => Some(blocks),
                _ => None,
            },
            _ => None,
        })
        .flat_map(|blocks: MapRef| {
            blocks
                .iter(&txn)
                .filter_map(|(_, v)| match v {
                    Out::YMap(block) => match block.get(&txn, "nodeOrder") {
                        Some(Out::YArray(order)) => Some(order),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .next()
        .unwrap();
    order.remove(&mut txn, at);
    drop(txn);
    let bytes = [
        &Document::FORMAT[..],
        &raw.transact()
            .encode_state_as_update_v1(&Default::default()),
    ]
    .concat();
    Document::load(&bytes).unwrap()
}

#[test]
fn records_without_a_marker_stay_addressable() {
    let (d, page) = new_page(&["a", "b", "c"]);
    let base = unplace(&d, 0);
    assert_eq!(texts(&base, page), ["b", "c", "a"]);
    for (at, want) in [
        (1, ["b", "x", "c", "a"]),
        (2, ["b", "c", "x", "a"]),
        (3, ["b", "c", "a", "x"]),
    ] {
        let mut d = Document::load(&base.encode()).unwrap();
        d.insert_node(page, at, NodeData::plain(Kind::Para, "x"))
            .unwrap();
        assert_eq!(texts(&d, page), want);
        assert_eq!(texts(&Document::load(&d.encode()).unwrap(), page), want);
    }
    let mut d = Document::load(&base.encode()).unwrap();
    d.move_node(page, 0, 2).unwrap();
    assert_eq!(texts(&d, page), ["c", "a", "b"]);
    assert_eq!(
        texts(&Document::load(&d.encode()).unwrap(), page),
        ["c", "a", "b"]
    );
}

#[test]
fn typed_start_numbers_stay_on_the_head_of_a_run() {
    let (mut d, id) = new_page(&["5. five", "9. next"]);
    d.autoformat(id, p(0, 2), ' ').unwrap();
    d.autoformat(id, p(1, 2), ' ').unwrap();
    assert_eq!(numbers(&d, id), [5, 6]);
    assert_eq!(d.nodes(id)[1].kind, Kind::Ordered { level: 0, start: 1 });
    // Enter at the start of the head leaves the number with the upper item.
    d.split(id, p(0, 0)).unwrap();
    assert_eq!(numbers(&d, id), [5, 6, 7]);
    assert_eq!(texts(&d, id), ["", "five", "next"]);
}

#[test]
fn an_item_that_becomes_the_head_keeps_its_number() {
    let (mut d, id) = list(1, &["a", "b", "c"]);
    d.page_undo_boundary(id);
    d.remove_node(id, 0).unwrap();
    assert_eq!(numbers(&d, id), [2, 3]);
    assert!(d.canvas_undo(false));
    assert_eq!(numbers(&d, id), [1, 2, 3]);

    d.set_node_kind(id, 1, Kind::Para).unwrap();
    assert_eq!(numbers(&d, id), [1, 0, 3]);
    let (mut d, id) = list(4, &["a", "b"]);
    d.insert_node(id, 1, NodeData::new(Kind::Rule)).unwrap();
    assert_eq!(numbers(&d, id), [4, 0, 5]);
    let (mut d, id) = list(1, &["a", "b", "c"]);
    d.delete(id, p(0, 1), p(1, 1)).unwrap();
    assert_eq!(numbers(&d, id), [1, 2]);
    d.delete(id, p(0, 0), p(1, 0)).unwrap();
    assert_eq!(numbers(&d, id), [1]);
    // Indenting the head moves the run's next item up.
    let (mut d, id) = list(7, &["a", "b", "c"]);
    d.set_node_kind(id, 0, Kind::Ordered { level: 1, start: 7 })
        .unwrap();
    assert_eq!(numbers(&d, id), [7, 8, 9]);
}

#[test]
fn a_moved_head_leaves_its_start_with_the_position() {
    let (mut d, id) = list(5, &["a", "b", "c"]);
    d.move_node(id, 2, 0).unwrap();
    assert_eq!(texts(&d, id), ["c", "a", "b"]);
    assert_eq!(numbers(&d, id), [5, 6, 7]);
    d.move_node(id, 0, 2).unwrap();
    assert_eq!(numbers(&d, id), [5, 6, 7]);
}

#[test]
fn markdown_keeps_run_starts() {
    for md in [
        "5. a\n6. b\n\ntext\n\n9. c",
        "1. a\n\n    3. b\n2. c",
        "0. a\n1. b",
    ] {
        assert_eq!(markdown::write(&markdown::parse(md)), md);
    }
    let (d, id) = list(3, &["a", "b", "c"]);
    let BlockKind::Page(page) = &d.find_block(id).unwrap().1.kind else {
        panic!()
    };
    assert_eq!(page.markdown(p(1, 0), p(2, 1)), "4. b\n5. c");
}

fn line(x: f32, y: f32) -> Vec<[u32; 2]> {
    stroke::pack_stroke(&[[x, y, 2.0], [x + 40.0, y + 10.0, 2.0]], 1)
}

#[test]
fn page_undo_restores_attachments_for_peers_and_reload() {
    let (mut d, page) = new_page(&["one", "two", "three", "four"]);
    let layer = d.layers()[0].id;
    d.add_anchored_stroke(page, &line(100., 100.), 1, [0., 40.], false, 0.)
        .unwrap();
    d.add_stroke(layer, &line(120., 300.));
    let free = ElementHandle::Stroke { layer, index: 0 };
    d.anchor(&free, page, 2, [0., 60.], true).unwrap();
    let card = d
        .add_block(
            layer,
            [900., 0., 50., 50.],
            BlockKind::Text {
                text: "card".into(),
                size: 14.,
                color: 0,
            },
        )
        .unwrap();
    d.anchor(&ElementHandle::Block(card), page, 3, [0., 90.], false)
        .unwrap();
    d.move_node(page, 2, 0).unwrap();
    let want = d.page_slots(page);
    assert_eq!(
        want.iter().map(|s| s.node).collect::<Vec<_>>(),
        [2, 0, 3],
        "anchors follow a moved node"
    );
    let mut peer = Document::load(&d.encode()).unwrap();
    d.canvas_undo_boundary();
    d.remove_block(page);
    peer.apply_snapshot(&d.encode()).unwrap();
    d.canvas_undo_boundary();
    assert!(d.canvas_undo(false));
    peer.apply_snapshot(&d.encode()).unwrap();
    let agree = |d: &Document, peer: &Document| {
        let loaded = Document::load(&d.encode()).unwrap();
        for other in [peer, &loaded] {
            assert_eq!(other.page_slots(page), d.page_slots(page));
            assert_eq!(other.blocks(layer)[1].anchor, d.blocks(layer)[1].anchor);
            assert!(other.unresolved_ink().is_empty());
        }
    };
    assert_eq!(d.page_slots(page), want);
    agree(&d, &peer);

    // The restored nodes have new markers, so a later deletion must still agree everywhere.
    d.remove_node(page, 2).unwrap();
    peer.apply_snapshot(&d.encode()).unwrap();
    assert_eq!(d.page_slots(page).len(), 3);
    agree(&d, &peer);
}

#[test]
fn a_deleted_node_collapses_its_anchors_where_it_was() {
    let (mut d, page) = new_page(&["one", "two", "three"]);
    let layer = d.layers()[0].id;
    let tied = d.page_anchor(page, 1, true).unwrap();
    let after = d.page_anchor(page, 2, false).unwrap();
    let end = d.page_anchor(page, 3, true).unwrap();
    d.add_anchored_stroke(page, &line(100., 100.), 1, [0., 40.], false, 0.)
        .unwrap();
    d.remove_node(page, 1).unwrap();
    for d in [&d, &Document::load(&d.encode()).unwrap()] {
        assert_eq!(d.page_resolve(page, &tied), Some(1));
        assert_eq!(d.page_resolve(page, &after), Some(1));
        assert_eq!(d.page_resolve(page, &end), Some(2));
        assert_eq!(d.page_slots(page)[0].node, 1);
        assert_eq!(d.blocks(layer).len(), 1);
    }
}

#[test]
fn history_locks_cover_node_edits_on_a_reopened_document() {
    let (d, page) = new_page(&["one", "two", "three"]);
    let mut d = Document::load(&d.encode()).unwrap();
    let edits: [fn(&mut Document, BlockId); 4] = [
        |d, id| d.move_node(id, 0, 2).unwrap(),
        |d, id| assert!(d.split(id, Pos { node: 0, at: 1 }).is_some()),
        |d, id| d.remove_node(id, 1).unwrap(),
        |d, id| d.set_node_kind(id, 0, Kind::Rule).unwrap(),
    ];
    let handle = ElementHandle::Block(page);
    for edit in edits {
        let before = shape(&d, page);
        d.page_undo_boundary(page);
        edit(&mut d, page);
        let after = shape(&d, page);
        // A peer's lock is not a step of this history.
        let mut peer = Document::load(&d.encode()).unwrap();
        peer.set_locked(&handle, true);
        d.apply_snapshot(&peer.encode()).unwrap();
        assert_eq!(d.replay_canvas_history(false), HistoryResult::Locked(page));
        assert_eq!(shape(&d, page), after);
        peer.set_locked(&handle, false);
        d.apply_snapshot(&peer.encode()).unwrap();
        assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
        assert_eq!(shape(&d, page), before);
    }
}

fn bytes(id: impl std::fmt::Display) -> Vec<u8> {
    u128::from_str_radix(&id.to_string().replace('-', ""), 16)
        .unwrap()
        .to_be_bytes()
        .to_vec()
}

/// The document with `value` as the card's `anchorTarget`.
fn with_anchor(d: &Document, card: BlockId, value: &[u8]) -> Document {
    let raw = Doc::new();
    let buckets = raw.get_or_insert_map("buckets");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&d.encode()[Document::FORMAT.len()..]).unwrap())
        .unwrap();
    let mut txn = raw.transact_mut();
    let record = buckets
        .iter(&txn)
        .find_map(|(_, v)| {
            let Out::YMap(bucket) = v else { return None };
            let Some(Out::YMap(blocks)) = bucket.get(&txn, "blocks") else {
                return None;
            };
            match blocks.get(&txn, &card.to_string()) {
                Some(Out::YMap(record)) => Some(record),
                _ => None,
            }
        })
        .unwrap();
    record.insert(&mut txn, "anchorTarget", yrs::Any::Buffer(value.into()));
    drop(txn);
    let update = raw
        .transact()
        .encode_state_as_update_v1(&Default::default());
    Document::load(&[&Document::FORMAT[..], &update].concat()).unwrap()
}

#[test]
fn block_anchor_records_are_read_strictly() {
    let (mut d, page) = new_page(&["one", "two"]);
    let layer = d.layers()[0].id;
    let card = d
        .add_block(
            layer,
            [900., 0., 50., 50.],
            BlockKind::Text {
                text: "card".into(),
                size: 14.,
                color: 0,
            },
        )
        .unwrap();
    let node = bytes(d.nodes(page)[1].id);
    // Flag 1 reserves space; the sticky position is client 42, clock 3, `After`.
    let mut record = vec![1, 1, 1];
    record.extend(bytes(page));
    record.extend([1f32, -2., 6., 8., 4.].iter().flat_map(|v| v.to_le_bytes()));
    record.extend(&node);
    record.extend([4, 0, 0, 42, 3, 0]);
    let read = |record: &[u8]| {
        let d = with_anchor(&d, card, record);
        let anchor = d.find_block(card).unwrap().1.anchor.clone()?;
        let place = anchor.text()?.clone();
        let at = d.page_resolve(page, &place.pos)?;
        Some((anchor.d, anchor.fallback, place.space_before, at))
    };
    assert_eq!(read(&record), Some(([1., -2.], [6., 8.], 4., 1)));
    let mut trailing = record.clone();
    trailing[2] = 3;
    trailing[60] = 0x41;
    assert_eq!(read(&trailing).unwrap().3, 2);
    for (at, value) in [(1, 2), (2, 4), (2, 3), (55, 3), (60, 1)] {
        let mut invalid = record.clone();
        invalid[at] = value;
        assert_eq!(read(&invalid), None, "{at} {value}");
    }
    let mut nameless = record.clone();
    nameless[39..55].fill(0);
    assert_eq!(read(&nameless), None);
    nameless.truncate(55);
    nameless.extend([0, 0]);
    assert_eq!(read(&nameless).unwrap().3, 2);
}
