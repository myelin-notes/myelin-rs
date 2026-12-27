mod common;

use common::{bold, italic, new_page, pair, sync};
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle},
    node::{InlineObject, Kind, MarkEdit, Marks, NodeData, OBJECT, Pos},
    table::Table,
};
use yrs::{
    Array, Doc, GetString, Map, MapRef, OffsetKind, Options, Out, ReadTxn, Text, TextRef,
    Transact, Update, updates::decoder::Decode,
};

// a, 𝄞 (4 bytes, 2 UTF-16 units), e + combining acute, a ZWJ family, z.
const SAMPLE: &str = "a𝄞e\u{301}👩\u{200d}👩\u{200d}👧z";

fn p(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

/// A peer counting in UTF-16 units, as Yjs does.
fn utf16(bytes: &[u8]) -> Doc {
    let doc = Doc::with_options(Options {
        offset_kind: OffsetKind::Utf16,
        ..Options::default()
    });
    doc.transact_mut()
        .apply_update(Update::decode_v1(&bytes[8..]).unwrap())
        .unwrap();
    doc
}

/// The first shared text that reads `content`.
fn shared_text(doc: &Doc, content: &str) -> TextRef {
    fn find(txn: &impl ReadTxn, value: Out, content: &str) -> Option<TextRef> {
        match value {
            Out::YText(text) => (text.get_string(txn) == content).then_some(text),
            Out::YMap(map) => map
                .iter(txn)
                .find_map(|(_, value)| find(txn, value, content)),
            Out::YArray(array) => array.iter(txn).find_map(|value| find(txn, value, content)),
            _ => None,
        }
    }
    let buckets: MapRef = doc.get_or_insert_map("buckets");
    let txn = doc.transact();
    find(&txn, Out::YMap(buckets), content).unwrap()
}

/// The peer inserts after the clef and deletes the combining mark.
fn peer_edit(doc: &Doc, content: &str) -> Vec<u8> {
    let text = shared_text(doc, content);
    let before = doc.transact().state_vector();
    let mut txn = doc.transact_mut();
    text.insert(&mut txn, 3, "X");
    text.remove_range(&mut txn, 5, 1);
    drop(txn);
    doc.transact().encode_state_as_update_v1(&before)
}

const MERGED: &str = "a𝄞Xe🖋👩\u{200d}👩\u{200d}👧z";

fn exchange(canvas: &mut Document, peer: &Doc, update: &[u8]) {
    canvas
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(update)
        .unwrap();
    let full = canvas.encode();
    peer.transact_mut()
        .apply_update(Update::decode_v1(&full[8..]).unwrap())
        .unwrap();
}

fn bolded(runs: impl IntoIterator<Item = (String, Marks)>) -> String {
    runs.into_iter()
        .filter(|(_, marks)| marks.bold)
        .map(|(text, _)| text)
        .collect()
}

fn node_runs(doc: &Document, page: BlockId, node: usize) -> Vec<(String, Marks)> {
    let n = &doc.nodes(page)[node];
    let mut at = 0;
    n.marks
        .iter()
        .map(|(len, marks)| {
            at += len;
            (n.text[at - len..at].to_string(), marks.clone())
        })
        .collect()
}

#[test]
fn standalone_text_merges_astral_edits_with_a_utf16_peer() {
    let mut canvas = Document::new();
    let layer = canvas.add_layer();
    let id = canvas
        .add_block(
            layer,
            [0., 0., 100., 20.],
            BlockKind::Text {
                text: SAMPLE.into(),
                size: 12.,
                color: 1,
            },
        )
        .unwrap();
    let peer = utf16(&canvas.encode());
    let update = peer_edit(&peer, SAMPLE);

    let before = canvas.encode();
    // Byte 3 is inside the clef, 7 inside the combining mark.
    for range in [3..3, 1..3, 7..8] {
        assert!(!canvas.edit_text_block(id, range.clone(), "!"), "{range:?}");
        assert!(!canvas.format_text_block(id, range, &MarkEdit::Bold(true)));
    }
    assert_eq!(canvas.encode(), before);
    assert!(canvas.format_text_block(id, 1..8, &MarkEdit::Bold(true)));
    assert!(canvas.edit_text_block(id, 8..8, "🖋"));
    exchange(&mut canvas, &peer, &update);

    let reopened = Document::load(&canvas.encode()).unwrap();
    let runs = reopened.text_block_runs(id).unwrap();
    assert_eq!(
        runs.iter().map(|r| r.0.as_str()).collect::<String>(),
        MERGED
    );
    // The raw insert at the end of the bold run continues it.
    assert_eq!(bolded(runs), "𝄞Xe🖋");
    assert_eq!(
        shared_text(&peer, MERGED).get_string(&peer.transact()),
        MERGED
    );
}

#[test]
fn page_text_merges_astral_edits_with_a_utf16_peer() {
    let (mut canvas, page) = new_page(&[SAMPLE]);
    let peer = utf16(&canvas.encode());
    let update = peer_edit(&peer, SAMPLE);

    let before = canvas.encode();
    assert!(
        canvas
            .insert(page, p(0, 3), "!", &Marks::default())
            .is_none()
    );
    assert!(canvas.delete(page, p(0, 1), p(0, 3)).is_none());
    assert!(canvas.split(page, p(0, 7)).is_none());
    assert!(
        canvas
            .set_marks(page, p(0, 3), p(0, 7), &MarkEdit::Bold(true))
            .is_none()
    );
    assert!(canvas.insert_object(page, p(0, 3), "x").is_none());
    assert_eq!(canvas.encode(), before);
    canvas
        .set_marks(page, p(0, 1), p(0, 8), &MarkEdit::Bold(true))
        .unwrap();
    canvas
        .insert(page, p(0, 8), "🖋", &Marks::default())
        .unwrap();
    exchange(&mut canvas, &peer, &update);

    let reopened = Document::load(&canvas.encode()).unwrap();
    assert_eq!(reopened.nodes(page)[0].text, MERGED);
    assert_eq!(bolded(node_runs(&reopened, page, 0)), "𝄞Xe");
}

fn table(doc: &Document, page: BlockId) -> Table {
    match &doc.nodes(page)[0].kind {
        Kind::Table(table) => (**table).clone(),
        kind => panic!("{kind:?}"),
    }
}

/// A 2 by 3 table whose cells are named by row and column.
fn grid() -> (Document, Document, BlockId) {
    let (mut a, mut b, page) = pair(&[]);
    a.insert_table(page, 0, 2, 3).unwrap();
    for row in 0..3 {
        for (column, id) in table(&a, page).columns.iter().enumerate() {
            a.edit_table_cell(page, 0, row, id, 0..0, &format!("r{row}c{column}"))
                .unwrap();
        }
    }
    sync(&mut a, &mut b);
    (a, b, page)
}

#[test]
fn table_cell_merges_astral_edits_and_refuses_offsets_inside_a_character() {
    let (mut canvas, _, page) = grid();
    let column = table(&canvas, page).columns[0].clone();
    canvas
        .edit_table_cell(page, 0, 1, &column, 0..4, SAMPLE)
        .unwrap();
    let peer = utf16(&canvas.encode());
    let update = peer_edit(&peer, SAMPLE);
    let before = canvas.encode();
    assert!(
        canvas
            .edit_table_cell(page, 0, 1, &column, 3..3, "!")
            .is_none()
    );
    assert!(
        canvas
            .format_table_cell(page, 0, 1, &column, 1..3, &MarkEdit::Bold(true))
            .is_none()
    );
    assert_eq!(canvas.encode(), before);
    canvas
        .format_table_cell(page, 0, 1, &column, 1..8, &MarkEdit::Bold(true))
        .unwrap();
    canvas
        .edit_table_cell(page, 0, 1, &column, 8..8, "🖋")
        .unwrap();
    exchange(&mut canvas, &peer, &update);

    let reopened = table(&Document::load(&canvas.encode()).unwrap(), page);
    assert_eq!(reopened.rows[0][0], MERGED);
    let mut at = 0;
    let cell = &reopened.cells[0];
    let strong: String = cell
        .runs
        .iter()
        .filter_map(|(len, marks)| {
            at += len;
            marks.bold.then(|| &MERGED[at - len..at])
        })
        .collect();
    assert_eq!(strong, "𝄞Xe🖋");
}

#[test]
fn concurrent_row_and_column_moves_keep_every_cell_edit_under_its_headers() {
    let (mut a, mut b, page) = grid();
    let columns = table(&a, page).columns;
    a.table_move_col(page, 0, &columns[0], 2).unwrap();
    a.table_move_row(page, 0, 1, 2).unwrap();
    b.table_move_col(page, 0, &columns[2], 0).unwrap();
    b.edit_table_cell(page, 0, 1, &columns[0], 0..4, "edited")
        .unwrap();
    b.format_table_cell(page, 0, 2, &columns[1], 0..4, &MarkEdit::Italic(true))
        .unwrap();
    sync(&mut a, &mut b);

    let merged = table(&a, page);
    assert_eq!(merged, table(&b, page));
    assert_eq!(merged, table(&Document::load(&a.encode()).unwrap(), page));
    let at = |name: &str| merged.header.iter().position(|h| h == name).unwrap();
    assert_eq!(merged.header.len(), 3);
    // The row that moved down kept the edit made to it, and each value kept its column.
    assert_eq!(merged.rows[1][at("r0c0")], "edited");
    assert_eq!(merged.rows[1][at("r0c2")], "r1c2");
    assert_eq!(merged.rows[0][at("r0c1")], "r2c1");
    assert_eq!(
        merged
            .cells
            .iter()
            .map(|c| c.runs.clone())
            .collect::<Vec<_>>(),
        [vec![(4, italic())]]
    );
}

#[test]
fn a_column_moved_by_two_peers_can_still_be_moved_and_removed() {
    let (mut a, mut b, page) = grid();
    let columns = table(&a, page).columns;
    a.table_move_col(page, 0, &columns[0], 2).unwrap();
    b.table_move_col(page, 0, &columns[0], 1).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(table(&a, page), table(&b, page));
    assert_eq!(table(&a, page).columns.len(), 3);

    a.table_move_col(page, 0, &columns[0], 0).unwrap();
    assert_eq!(table(&a, page).columns, columns);
    b.table_remove_col(page, 0, &columns[0]).unwrap();
    assert_eq!(table(&b, page).columns, columns[1..]);
    assert_eq!(
        table(&Document::load(&b.encode()).unwrap(), page).columns,
        columns[1..]
    );
}

#[test]
fn moving_a_node_keeps_formatting_inline_objects_and_table_row_identity() {
    let (mut canvas, _, page) = grid();
    canvas
        .insert_node(page, 1, NodeData::plain(Kind::Para, "𝄞 text"))
        .unwrap();
    canvas
        .set_marks(page, p(1, 0), p(1, 4), &MarkEdit::Bold(true))
        .unwrap();
    canvas
        .insert_inline_object(page, p(1, 5), InlineObject::HardBreak)
        .unwrap();
    canvas.insert_object(page, p(1, 4), "x^2").unwrap();
    let column = table(&canvas, page).columns[1].clone();
    canvas
        .format_table_cell(page, 0, 1, &column, 0..2, &MarkEdit::Bold(true))
        .unwrap();
    let row_ids = |doc: &Document| {
        let peer = utf16(&doc.encode());
        let buckets = peer.get_or_insert_map("buckets");
        let txn = peer.transact();
        let mut ids = Vec::new();
        fn walk(txn: &impl ReadTxn, value: Out, ids: &mut Vec<String>) {
            match value {
                Out::YMap(map) => {
                    if let Some(Out::YMap(rows)) = map.get(txn, "rowRecords") {
                        ids.extend(rows.keys(txn).map(str::to_owned));
                    }
                    map.iter(txn).for_each(|(_, v)| walk(txn, v, ids));
                }
                Out::YArray(array) => array.iter(txn).for_each(|v| walk(txn, v, ids)),
                _ => {}
            }
        }
        walk(&txn, Out::YMap(buckets), &mut ids);
        ids.sort();
        ids
    };
    let (nodes, rows) = (canvas.nodes(page).to_vec(), row_ids(&canvas));
    canvas.move_node(page, 1, 0).unwrap();
    canvas.move_node(page, 1, 0).unwrap();
    canvas.move_node(page, 0, 1).unwrap();
    canvas.move_node(page, 0, 1).unwrap();
    let after = Document::load(&canvas.encode()).unwrap();
    let data = |nodes: &[myelin_core::node::Node]| {
        nodes.iter().map(|n| (n.id, n.data())).collect::<Vec<_>>()
    };
    assert_eq!(data(after.nodes(page)), data(&nodes));
    assert_eq!(row_ids(&after), rows);
    assert!(after.nodes(page)[1].text.contains(OBJECT));
}

#[test]
fn node_move_keeps_a_concurrent_edit() {
    let (mut a, mut b, page) = pair(&["one", "two"]);
    a.move_node(page, 0, 1).unwrap();
    b.insert(page, Pos { node: 0, at: 3 }, " edited", &bold())
        .unwrap();
    sync(&mut a, &mut b);
    assert_eq!(common::texts(&a, page), ["two", "one edited"]);
}

#[test]
fn two_peers_moving_one_node_keep_one_copy() {
    let (mut a, mut b, page) = pair(&["one", "two", "three"]);
    a.move_node(page, 0, 1).unwrap();
    b.move_node(page, 0, 2).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(a.nodes(page).len(), 3);
}

fn formulas(d: &Document, page: BlockId) -> Vec<String> {
    let node = &d.nodes(page)[0];
    let objects = match &node.kind {
        Kind::Table(t) => t.content(0, 0).objects,
        _ => node.objects.clone(),
    };
    objects.into_iter().map(|o| o.1).collect()
}

#[test]
fn a_formula_changed_on_two_devices_stays_one_formula() {
    // Side by side, where the change of one meets the other's.
    let mut row = NodeData::plain(Kind::Para, &format!("{OBJECT}{OBJECT}"));
    row.objects = vec![(0, "a".into()), (1, "b".into())];
    for in_cell in [false, true] {
        for round in 0..16 {
            let (mut a, page) = new_page(&[]);
            if in_cell {
                a.insert_table(page, 0, 0, 1).unwrap();
            } else {
                a.insert_node(page, 0, row.clone()).unwrap();
            }
            let column = match &a.nodes(page)[0].kind {
                Kind::Table(t) => t.columns[0].clone(),
                _ => String::new(),
            };
            if in_cell {
                a.replace_table_cell(page, 0, 0, &column, 0..0, &[row.clone()])
                    .unwrap();
            }
            let set = |d: &mut Document, at, latex: &str| {
                if in_cell {
                    d.set_table_cell_object(page, 0, 0, &column, at, latex)
                } else {
                    d.set_object(page, 0, at, latex)
                }
                .unwrap()
            };
            let mut b = Document::load(&a.encode()).unwrap();
            set(&mut a, 0, "a+1");
            set(&mut a, 0, "a+12");
            set(&mut b, 0, "a+2");
            set(&mut b, 1, "b+1");
            sync(&mut a, &mut b);
            let now = formulas(&a, page);
            assert_eq!(now, formulas(&b, page), "{in_cell} {round}");
            assert!(["a+12", "a+2"].contains(&&*now[0]), "{now:?}");
            assert_eq!(now[1..], ["b+1"]);
            set(&mut b, 0, "a");
            sync(&mut a, &mut b);
            assert_eq!(formulas(&a, page), ["a", "b+1"]);
            assert_eq!(
                formulas(&Document::load(&a.encode()).unwrap(), page),
                ["a", "b+1"]
            );
        }
    }
}

#[test]
fn a_changed_formula_keeps_its_value_through_undo_marks_and_a_copy() {
    let (mut a, page) = new_page(&[]);
    let mut text = NodeData::plain(Kind::Para, &format!("x{OBJECT}y"));
    text.objects = vec![(1, "old".into())];
    text.marks = vec![(3, bold())];
    a.insert_node(page, 0, text).unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    a.set_object(page, 0, 1, "new").unwrap();
    b.set_marks(page, p(0, 0), p(0, 3), &MarkEdit::Italic(true))
        .unwrap();
    sync(&mut a, &mut b);
    let both = Marks {
        italic: true,
        ..bold()
    };
    assert_eq!(formulas(&a, page), ["new"]);
    assert_eq!(a.nodes(page)[0].marks, [(3, both.clone())]);

    a.canvas_undo_boundary();
    a.delete(page, p(0, 0), p(0, 3)).unwrap();
    assert!(a.canvas_undo(false));
    assert_eq!(formulas(&a, page), ["new"]);

    let layer = a.layers()[0].id;
    let copied = a.copy_elements(&[ElementHandle::Block(page)], &Default::default());
    let [ElementHandle::Block(copy)] = a.paste_elements(&copied, layer, [9., 9.])[..] else {
        panic!()
    };
    assert_eq!(formulas(&a, copy), ["new"]);
    assert_eq!(a.nodes(copy)[0].marks, [(3, both)]);
    a.set_object(copy, 0, 1, "other").unwrap();
    assert_eq!(
        (formulas(&a, page), formulas(&a, copy)),
        (vec!["new".into()], vec!["other".into()])
    );
}
