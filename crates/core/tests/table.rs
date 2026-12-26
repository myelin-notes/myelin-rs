mod common;

use common::*;
use myelin_core::{
    block::BlockId,
    doc::Document,
    node::{Kind, Pos, Prop},
    table::{Align, Table},
};
use yrs::{
    Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, TextPrelim, Transact,
};

fn table(d: &Document, id: BlockId, node: usize) -> Table {
    match &d.nodes(id)[node].kind {
        Kind::Table(t) => (**t).clone(),
        k => panic!("{k:?}"),
    }
}

/// Node 1 is a 2-column table with header "H0 H1" and one row "a0 a1", between two paragraphs.
fn with_table() -> (Document, Document, BlockId) {
    let (mut a, _, id) = pair(&["top", "bottom"]);
    assert_eq!(a.insert_table(id, 1, 1, 2), Some(1));
    let cols = table(&a, id, 1).columns;
    for (c, (h, v)) in cols.iter().zip([("H0", "a0"), ("H1", "a1")]) {
        a.edit_table_cell(id, 1, 0, c, 0..0, h).unwrap();
        a.edit_table_cell(id, 1, 1, c, 0..0, v).unwrap();
    }
    let mut b = Document::new();
    b.apply_snapshot(&a.encode()).unwrap();
    (a, b, id)
}

fn grid(d: &Document, id: BlockId) -> Vec<Vec<String>> {
    let t = table(d, id, 1);
    std::iter::once(t.header.clone())
        .chain(t.rows.clone())
        .collect()
}

fn g(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| r.iter().map(|s| s.to_string()).collect())
        .collect()
}

#[test]
fn a_table_is_a_node_that_survives_edits_around_it() {
    let (mut a, mut b, id) = with_table();
    a.insert(id, Pos { node: 2, at: 0 }, ">", &Default::default())
        .unwrap();
    a.split(id, Pos { node: 0, at: 1 }).unwrap();
    assert_eq!(table(&a, id, 2).header, ["H0", "H1"]);
    b.apply_snapshot(&a.encode()).unwrap();
    assert_eq!(table(&b, id, 2), table(&a, id, 2));
    assert_eq!(
        table(&Document::load(&a.encode()).unwrap(), id, 2),
        table(&a, id, 2)
    );
}

#[test]
fn deleting_across_a_table_removes_it_and_undo_brings_it_back() {
    let (mut a, mut b, id) = with_table();
    a.page_undo_boundary(id);
    assert_eq!(
        a.delete(id, Pos { node: 0, at: 1 }, Pos { node: 2, at: 2 }),
        Some(Pos { node: 0, at: 1 })
    );
    assert_eq!(texts(&a, id), ["tttom"]);
    b.apply_snapshot(&a.encode()).unwrap();
    assert_eq!(texts(&b, id), ["tttom"]);
    assert!(a.page_undo(id, false));
    assert_eq!(texts(&a, id), ["top", "", "bottom"]);
    assert_eq!(grid(&a, id), g(&[&["H0", "H1"], &["a0", "a1"]]));
}

#[test]
fn a_range_ending_at_a_table_leaves_it_alone() {
    let (mut a, _, id) = with_table();
    a.delete(id, Pos { node: 0, at: 1 }, Pos { node: 1, at: 0 })
        .unwrap();
    assert_eq!(texts(&a, id), ["t", "", "bottom"]);
    assert!(matches!(a.nodes(id)[1].kind, Kind::Table(_)));
}

#[test]
fn deleting_a_column_while_another_client_adds_a_row_keeps_cells_under_their_headers() {
    let (mut a, mut b, id) = with_table();
    let cols = table(&a, id, 1).columns;
    a.table_remove_col(id, 1, &cols[0]).unwrap();
    b.table_add_row(id, 1, 2).unwrap();
    let t = table(&b, id, 1);
    assert_eq!(t.rows.len(), 2);
    for (c, v) in t.columns.iter().zip(["n0", "n1"]) {
        b.edit_table_cell(id, 1, 2, c, 0..0, v).unwrap();
    }
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, id), g(&[&["H1"], &["a1"], &["n1"]]));
    assert_eq!(table(&a, id, 1), table(&b, id, 1));
}

#[test]
fn adding_a_column_while_another_client_adds_a_row_leaves_the_new_cell_empty() {
    let (mut a, mut b, id) = with_table();
    let x = a.table_add_col(id, 1, 1).unwrap();
    a.edit_table_cell(id, 1, 0, &x, 0..0, "X").unwrap();
    b.table_add_row(id, 1, 2).unwrap();
    let cols = table(&b, id, 1).columns;
    for (c, v) in cols.iter().zip(["n0", "n1"]) {
        b.edit_table_cell(id, 1, 2, c, 0..0, v).unwrap();
    }
    sync(&mut a, &mut b);
    assert_eq!(
        grid(&a, id),
        g(&[&["H0", "X", "H1"], &["a0", "", "a1"], &["n0", "", "n1"]])
    );
    let x_col = table(&a, id, 1).columns[1].clone();
    a.edit_table_cell(id, 1, 2, &x_col, 0..0, "late").unwrap();
    assert_eq!(table(&a, id, 1).rows[1], ["n0", "late", "n1"]);
}

#[test]
fn concurrent_edits_in_one_cell_merge() {
    let (mut a, mut b, id) = with_table();
    let c = table(&a, id, 1).columns[0].clone();
    a.edit_table_cell(id, 1, 1, &c, 0..0, "<").unwrap();
    b.edit_table_cell(id, 1, 1, &c, 2..2, ">").unwrap();
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, id)[1][0], "<a0>");
    assert_eq!(table(&a, id, 1), table(&b, id, 1));
}

#[test]
fn undo_reverts_local_table_edits_only() {
    let (mut a, mut b, id) = with_table();
    let cols = table(&a, id, 1).columns;
    a.page_undo_boundary(id);
    a.edit_table_cell(id, 1, 1, &cols[0], 2..2, "!").unwrap();
    a.page_undo_boundary(id);
    a.table_add_row(id, 1, 2).unwrap();
    b.apply_snapshot(&a.encode()).unwrap();
    b.edit_table_cell(id, 1, 1, &cols[1], 2..2, "?").unwrap();
    a.apply_snapshot(&b.encode()).unwrap();
    assert!(a.page_undo(id, false));
    assert_eq!(grid(&a, id), g(&[&["H0", "H1"], &["a0!", "a1?"]]));
    assert!(a.page_undo(id, false));
    assert_eq!(grid(&a, id), g(&[&["H0", "H1"], &["a0", "a1?"]]));
    assert!(a.page_undo(id, true));
    assert_eq!(grid(&a, id)[1][0], "a0!");
}

#[test]
fn rows_and_columns_move_alignment_and_styles_stick() {
    let (mut a, _, id) = with_table();
    a.table_add_row(id, 1, 2).unwrap();
    let cols = table(&a, id, 1).columns;
    a.edit_table_cell(id, 1, 2, &cols[0], 0..0, "z0").unwrap();
    a.table_move_row(id, 1, 2, 1).unwrap();
    assert_eq!(
        grid(&a, id),
        g(&[&["H0", "H1"], &["z0", ""], &["a0", "a1"]])
    );
    a.table_move_col(id, 1, &cols[0], 1).unwrap();
    assert_eq!(
        grid(&a, id),
        g(&[&["H1", "H0"], &["", "z0"], &["a1", "a0"]])
    );
    a.table_set_align(id, 1, &cols[0], Align::Right).unwrap();
    a.set_col_style(id, 1, &cols[0], "w", Some(Prop::Num(80.0)))
        .unwrap();
    a.set_node_style(id, 1, "bg", Some(Prop::Str("red".into())))
        .unwrap();
    a.table_remove_row(id, 1, 1).unwrap();
    let t = table(&a, id, 1);
    assert_eq!(t.align, [Align::None, Align::Right]);
    assert_eq!(
        t.col_style,
        [vec![], vec![("w".to_string(), Prop::Num(80.0))]]
    );
    assert_eq!(
        a.nodes(id)[1].style,
        [("bg".to_string(), Prop::Str("red".into()))]
    );
    assert_eq!(a.set_col_style(id, 1, "nope", "w", None), None);
    assert_eq!(a.table_remove_col(id, 1, &cols[0]), Some(()));
    assert_eq!(
        a.table_remove_col(id, 1, &cols[1]),
        None,
        "the last column stays"
    );
    assert_eq!(grid(&a, id), g(&[&["H1"], &["a1"]]));
    assert_eq!(
        table(&Document::load(&a.encode()).unwrap(), id, 1),
        table(&a, id, 1)
    );
}

#[test]
fn table_ops_refuse_a_node_that_is_not_a_table() {
    let (mut a, _, id) = with_table();
    assert_eq!(a.table_add_row(id, 0, 0), None);
    assert_eq!(a.edit_table_cell(id, 9, 0, "c", 0..0, "x"), None);
}

#[test]
fn malformed_remote_tables_render_empty_and_never_panic() {
    let yd = Doc::new();
    let layers = yd.get_or_insert_map("layers");
    let buckets = yd.get_or_insert_map("buckets");
    {
        let mut txn = yd.transact_mut();
        layers.insert(&mut txn, KEYS[9], MapPrelim::default());
        let bucket = buckets.insert(&mut txn, KEYS[9], MapPrelim::default());
        let blocks = bucket.insert(&mut txn, "blocks", MapPrelim::default());
        let fields = [
            ("kind", "page".into()),
            ("x", 0.0.into()),
            ("y", 0.0.into()),
            ("w", 5.0.into()),
            ("h", 5.0.into()),
            ("page_h", 880.0.into()),
        ];
        let block = blocks.insert(
            &mut txn,
            KEYS[0],
            MapPrelim::from_iter(
                fields.map(|(k, v): (&str, Any)| (k.to_string(), In::from(v))),
            ),
        );
        let cell = |s: &str| In::from(TextPrelim::new(s));
        let table = |id, extra: Vec<(&str, In)>| {
            let mut f = vec![("kind".to_string(), In::from(Any::from("table")))];
            f.extend(extra.into_iter().map(|(k, v)| (k.to_string(), v)));
            (id, f)
        };
        let (records, order) = node_containers(vec![
            table(KEYS[1], vec![("columns", In::from(Any::from("nope")))]),
            table(
                KEYS[2],
                vec![
                    (
                        "columns",
                        In::from(ArrayPrelim::from_iter([
                            Any::from(5.0),
                            Any::from("c"),
                            Any::from("c"),
                        ])),
                    ),
                    (
                        "rowRecords",
                        In::from(MapPrelim::from_iter([
                            (
                                KEYS[3],
                                In::from(MapPrelim::from_iter([
                                    ("c".to_string(), cell("H")),
                                    ("gone".to_string(), cell("x")),
                                    (":head".to_string(), In::from(Any::from(true))),
                                ])),
                            ),
                            (KEYS[4], In::from(Any::from(3.0))),
                            (KEYS[5], In::from(MapPrelim::from_iter([("c", cell("v"))]))),
                        ])),
                    ),
                    (
                        "rowOrder",
                        In::from(ArrayPrelim::from_iter([Any::from(3.0)])),
                    ),
                    ("align", In::from(Any::from("left"))),
                ],
            ),
        ]);
        block.insert(&mut txn, "nodes", records);
        block.insert(&mut txn, "nodeOrder", order);
    }
    let mut d = Document::load(
        &[
            b"MYELIN\x01\x01".as_slice(),
            &yd.transact()
                .encode_state_as_update_v1(&StateVector::default()),
        ]
        .concat(),
    )
    .unwrap();
    let id: BlockId = KEYS[0].parse().unwrap();
    assert_eq!(table(&d, id, 0), Table::default());
    assert_eq!(
        table(&d, id, 1),
        Table {
            columns: vec!["c".into()],
            align: vec![Align::None],
            header: vec!["H".into()],
            rows: vec![vec!["v".into()]],
            col_style: vec![vec![]],
            ratios: Vec::new(),
            widths: Vec::new(),
            head: vec![0],
            cells: Vec::new(),
        }
    );
    assert_eq!(d.table_add_row(id, 0, 0), None);
    assert_eq!(d.edit_table_cell(id, 1, 1, "c", 0..0, "x"), Some(()));
}

#[test]
fn paste_allocates_new_node_and_column_ids_but_move_keeps_them() {
    let (mut doc, _, page) = with_table();
    let source = doc.nodes(page)[1].id;
    let data = doc.nodes(page)[1].data();
    let at = Pos { node: 1, at: 0 };
    doc.paste_nodes(page, at, at, vec![data]).unwrap();
    let copy = doc.nodes(page)[1].id;
    assert_ne!(copy, source);
    assert_eq!(doc.nodes(page)[2].id, source);
    let copied = table(&doc, page, 1);
    let original = table(&doc, page, 2);
    assert_eq!(copied.rows, original.rows);
    for column in &copied.columns {
        assert!(column.parse::<BlockId>().is_ok());
        assert!(!original.columns.contains(column));
    }
    doc.move_node(page, 1, 2).unwrap();
    let loaded = Document::load(&doc.encode()).unwrap();
    assert_eq!(loaded.nodes(page)[2].id, copy);
    assert_eq!(table(&loaded, page, 2).columns, copied.columns);
}

#[test]
fn table_row_move_preserves_concurrent_cell_edits_and_converges() {
    let (mut left, _, page) = with_table();
    let col = table(&left, page, 1).columns[0].clone();
    left.table_add_row(page, 1, 2).unwrap();
    left.table_add_row(page, 1, 3).unwrap();
    left.edit_table_cell(page, 1, 2, &col, 0..0, "b").unwrap();
    left.edit_table_cell(page, 1, 3, &col, 0..0, "c").unwrap();
    let mut right = Document::load(&left.encode()).unwrap();
    left.page_undo_boundary(page);
    left.table_move_row(page, 1, 1, 3).unwrap();
    right.edit_table_cell(page, 1, 1, &col, 0..2, "é").unwrap();
    sync(&mut left, &mut right);
    assert_eq!(
        table(&left, page, 1).rows,
        g(&[&["b", ""], &["c", ""], &["é", "a1"]])
    );
    assert!(left.page_undo(page, false));
    sync(&mut left, &mut right);
    assert_eq!(table(&left, page, 1).rows[0][0], "é");
    left.table_move_row(page, 1, 1, 2).unwrap();
    right.table_move_row(page, 1, 1, 3).unwrap();
    sync(&mut left, &mut right);
    let expected = table(&left, page, 1);
    assert_eq!(expected.row_count(), 4);
    assert_eq!(expected.rows.iter().filter(|r| r[0] == "é").count(), 1);
    assert_eq!(expected, table(&right, page, 1));
    assert_eq!(
        expected,
        table(&Document::load(&left.encode()).unwrap(), page, 1)
    );
}

#[test]
fn table_cell_marks_merge_with_text_and_survive_copy() {
    use myelin_core::node::MarkEdit;

    let (mut left, mut right, page) = with_table();
    let column = table(&left, page, 1).columns[0].clone();
    left.edit_table_cell(page, 1, 1, &column, 0..2, "éz")
        .unwrap();
    sync(&mut left, &mut right);
    left.format_table_cell(page, 1, 1, &column, 0..2, &MarkEdit::Bold(true))
        .unwrap();
    right
        .edit_table_cell(page, 1, 1, &column, 3..3, "!")
        .unwrap();
    assert_eq!(
        left.format_table_cell(page, 1, 1, &column, 1..2, &MarkEdit::Italic(true)),
        None
    );
    sync(&mut left, &mut right);
    let shared = table(&left, page, 1);
    assert_eq!(table(&right, page, 1), shared);
    assert_eq!(shared.rows[0][0], "éz!");
    let cell = &shared.cells[0];
    assert_eq!((cell.row, cell.column), (1, 0));
    assert_eq!(cell.runs[0].0, 2);
    assert!(cell.runs[0].1.bold);
    assert!(!cell.runs[1].1.bold);
    let copied = left.nodes(page)[1].data();
    left.insert_node(page, 2, copied).unwrap();
    assert_ne!(table(&left, page, 2).columns[0], column);
    assert_eq!(table(&left, page, 2).cells, shared.cells);
    let loaded = Document::load(&left.encode()).unwrap();
    assert_eq!(table(&loaded, page, 2).cells, shared.cells);
}
