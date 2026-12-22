mod common;

use std::num::NonZeroU32;

use common::*;
use myelin_core::{
    block::{BlockId, LineSpacing},
    doc::{Document, ElementHandle},
    node::{InlineObject, Kind, MarkEdit, Marks, NodeData, OBJECT, Prop},
    table::{CellData, Table},
};
use yrs::{
    Any, Doc, GetString, Map, MapRef, OffsetKind, Options, Out, ReadTxn, Text, Transact,
    Update, updates::decoder::Decode,
};

fn table(doc: &Document, page: BlockId) -> Table {
    match &doc.nodes(page)[0].kind {
        Kind::Table(t) => (**t).clone(),
        kind => panic!("{kind:?}"),
    }
}

/// Every position's text, row by row.
fn grid(doc: &Document, page: BlockId) -> Vec<Vec<String>> {
    let t = table(doc, page);
    (0..t.row_count())
        .map(|r| {
            (0..t.columns.len())
                .map(|c| t.cell(r, c).unwrap().to_owned())
                .collect()
        })
        .collect()
}

fn g(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| r.iter().map(|s| s.to_string()).collect())
        .collect()
}

/// Two peers holding `t` as the only node.
fn shared(t: Table) -> (Document, Document, BlockId) {
    let (mut a, _, page) = pair(&[]);
    a.insert_node(page, 0, NodeData::new(Kind::Table(Box::new(t))))
        .unwrap();
    let mut b = Document::new();
    b.apply_snapshot(&a.encode()).unwrap();
    (a, b, page)
}

fn texts_table(rows: &[&[&str]]) -> Table {
    let mut t = Table::blank(rows.len() - 1, rows[0].len());
    let own = |r: &[&str]| r.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    t.header = own(rows[0]);
    t.rows = rows[1..].iter().map(|r| own(r)).collect();
    t
}

/// 3 by 3 with a cell over rows 0-1 of columns 0-1.
fn merged() -> (Document, Document, BlockId) {
    let mut t = texts_table(&[&["M", "", "c"], &["", "", "f"], &["g", "h", "i"]]);
    t.data_mut(0, 0).span = [2, 2];
    shared(t)
}

fn peer(doc: &Document) -> Doc {
    let yd = Doc::with_options(Options {
        offset_kind: OffsetKind::Bytes,
        ..Options::default()
    });
    yd.transact_mut()
        .apply_update(Update::decode_v1(&doc.encode()[8..]).unwrap())
        .unwrap();
    yd
}

/// The row records of the only table, in no particular order.
fn records(yd: &Doc) -> Vec<MapRef> {
    fn walk(txn: &impl ReadTxn, value: Out, out: &mut Vec<MapRef>) {
        let Out::YMap(map) = value else { return };
        if let Some(Out::YMap(rows)) = map.get(txn, "rowRecords") {
            out.extend(rows.iter(txn).filter_map(|(_, v)| match v {
                Out::YMap(row) => Some(row),
                _ => None,
            }));
        }
        map.iter(txn).for_each(|(_, v)| walk(txn, v, out));
    }
    let buckets = yd.get_or_insert_map("buckets");
    let txn = yd.transact();
    let mut out = Vec::new();
    walk(&txn, Out::YMap(buckets), &mut out);
    out
}

/// Row record keys without their column ids, sorted.
fn fields(yd: &Doc) -> Vec<String> {
    let records = records(yd);
    let txn = yd.transact();
    let mut out: Vec<String> = records
        .iter()
        .flat_map(|r| {
            r.keys(&txn)
                .filter_map(|k| Some(k.split_once(':')?.1.to_owned()))
                .collect::<Vec<_>>()
        })
        .collect();
    out.sort();
    out
}

/// A cell with every kind of extra content.
fn rich() -> Table {
    let mut t = texts_table(&[&["H", "h2"], &["", "x"]]);
    t.rows[0][0] = format!("Title {OBJECT}\nitem\ncode\nmore{OBJECT}");
    let length = t.rows[0][0].len();
    let d = t.data_mut(1, 0);
    d.kind = Some(Kind::Heading(2));
    d.breaks = vec![
        (
            7,
            Kind::Task {
                level: 1,
                checked: true,
            },
        ),
        (
            12,
            Kind::Code {
                lang: "rs".into(),
                id: None,
            },
        ),
    ];
    d.objects = vec![(6, "x^2".into())];
    d.inline = vec![(22, InlineObject::HardBreak)];
    d.runs = vec![
        (
            5,
            Marks {
                bold: true,
                ..Marks::default()
            },
        ),
        (length - 5, Marks::default()),
    ];
    d.spacing = Some(LineSpacing::Double);
    d.header = Some(true);
    t.data_mut(0, 1).header = Some(false);
    t.ratios = vec![0.25, 0.75];
    t
}

#[test]
fn every_cell_field_persists_reloads_and_reaches_a_peer() {
    let (a, b, page) = shared(rich());
    let read = table(&a, page);
    let want = rich();
    assert_eq!(read.cells, want.cells);
    assert_eq!(read.ratios, want.ratios);
    assert_eq!(read.rows, want.rows);
    assert_eq!(table(&b, page), read);
    assert_eq!(table(&Document::load(&a.encode()).unwrap(), page), read);
    let kinds: Vec<Kind> = read.blocks(1, 0).into_iter().map(|b| b.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::Heading(2),
            Kind::Task {
                level: 1,
                checked: true
            },
            Kind::Code {
                lang: "rs".into(),
                id: None
            }
        ]
    );
    assert!(read.is_header(1, 0) && !read.is_header(0, 1) && read.is_header(0, 0));

    let yd = peer(&a);
    assert_eq!(fields(&yd), ["h", "h", "head", "k", "ls"]);
    let rows = records(&yd);
    let txn = yd.transact();
    let embeds: usize = rows
        .iter()
        .flat_map(|r| r.iter(&txn))
        .filter_map(|(_, v)| match v {
            Out::YText(t) => Some(
                t.diff(&txn, |_| ())
                    .into_iter()
                    .filter(|d| !matches!(d.insert, Out::Any(Any::String(_))))
                    .count(),
            ),
            _ => None,
        })
        .sum();
    assert_eq!(embeds, 4, "two block breaks and two inline objects");
}

#[test]
fn a_plain_table_stores_nothing_for_its_cells() {
    let (a, _, page) = shared(texts_table(&[&["a", "b"], &["c", "d"]]));
    assert_eq!(fields(&peer(&a)), ["head"]);
    assert!(table(&a, page).cells.is_empty());
}

#[test]
fn an_incremental_update_from_another_client_reaches_a_rich_cell() {
    let (mut a, _, page) = shared(rich());
    let yd = peer(&a);
    let before = yd.transact().state_vector();
    let rows = records(&yd);
    let column = table(&a, page).columns[0].clone();
    {
        let mut txn = yd.transact_mut();
        for row in rows {
            if let Some(Out::YText(t)) = row.get(&txn, &column)
                && t.get_string(&txn).starts_with("Title")
            {
                t.insert(&mut txn, 0, "My ");
                row.insert(&mut txn, format!("{column}:ls"), "compact");
            }
        }
    }
    let update = yd.transact().encode_state_as_update_v1(&before);
    a.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    let t = table(&a, page);
    assert!(t.cell(1, 0).unwrap().starts_with("My Title"));
    assert_eq!(t.data(1, 0).unwrap().spacing, Some(LineSpacing::Compact));
    assert_eq!(t.data(1, 0).unwrap().breaks[0].0, 10);
}

#[test]
fn first_edits_of_different_keys_on_one_holder_both_survive() {
    let (mut a, mut b, page) = shared(texts_table(&[&["a", "b"]]));
    let col = table(&a, page).columns[0].clone();
    a.set_col_style(page, 0, &col, "w", Some(Prop::Num(1.)))
        .unwrap();
    b.set_col_style(page, 0, &col, "bg", Some(Prop::Bool(true)))
        .unwrap();
    a.set_node_style(page, 0, "one", Some(Prop::Num(1.)))
        .unwrap();
    b.set_node_style(page, 0, "two", Some(Prop::Num(2.)))
        .unwrap();
    a.set_table_spacing(page, 0, &[(0, 0)], Some(LineSpacing::Double))
        .unwrap();
    b.set_table_spacing(page, 0, &[(0, 1)], Some(LineSpacing::Compact))
        .unwrap();
    sync(&mut a, &mut b);
    let t = table(&a, page);
    assert_eq!(t, table(&b, page));
    assert_eq!(t.col_style[0].len(), 2);
    assert_eq!(a.nodes(page)[0].style.len(), 2);
    assert_eq!(t.data(0, 0).unwrap().spacing, Some(LineSpacing::Double));
    assert_eq!(t.data(0, 1).unwrap().spacing, Some(LineSpacing::Compact));
}

#[test]
fn a_merged_cell_covers_its_positions_and_refuses_edits_under_it() {
    let (mut a, _, page) = merged();
    let t = table(&a, page);
    assert_eq!(t.span(0, 0), [2, 2]);
    assert_eq!(t.anchor(1, 1), (0, 0));
    assert_eq!(t.rect((1, 1), (2, 2)), [(0, 0), (2, 2)]);
    let columns = t.columns;
    let before = a.encode();
    assert_eq!(a.edit_table_cell(page, 0, 1, &columns[1], 0..0, "x"), None);
    assert_eq!(a.encode(), before);
    assert_eq!(a.table_move_row(page, 0, 1, 2), None);
    assert_eq!(a.table_move_col(page, 0, &columns[2], 1), None);
    assert!(fields(&peer(&a)).contains(&"cols".to_owned()));
}

#[test]
fn removing_the_first_column_or_row_of_a_merged_cell_keeps_its_content() {
    let (mut a, mut b, page) = merged();
    let columns = table(&a, page).columns;
    a.table_remove_col(page, 0, &columns[0]).unwrap();
    // Typed into the merged cell while the other client removed the column it started in.
    b.edit_table_cell(page, 0, 0, &columns[0], 1..1, "!")
        .unwrap();
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, page), g(&[&["M!", "c"], &["", "f"], &["h", "i"]]));
    assert_eq!(table(&a, page).span(0, 0), [1, 2]);
    assert_eq!(table(&a, page), table(&b, page));

    let (mut a, mut b, page) = merged();
    let columns = table(&a, page).columns;
    a.page_undo_boundary(page);
    a.table_remove_row(page, 0, 0).unwrap();
    b.edit_table_cell(page, 0, 0, &columns[0], 1..1, "?")
        .unwrap();
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, page), g(&[&["M?", "", "f"], &["g", "h", "i"]]));
    assert_eq!(table(&a, page).span(0, 0), [2, 1]);
    assert_eq!(table(&a, page), table(&b, page));
    let reloaded = Document::load(&a.encode()).unwrap();
    assert_eq!(table(&reloaded, page), table(&a, page));
    // The moved content is still editable, on the surviving row.
    a.page_undo_boundary(page);
    a.edit_table_cell(page, 0, 0, &columns[0], 2..2, "#")
        .unwrap();
    assert_eq!(table(&a, page).cell(0, 0), Some("M?#"));
    assert!(a.page_undo(page, false));
    assert!(a.page_undo(page, false));
    assert_eq!(table(&a, page).span(0, 0), [2, 2]);
}

#[test]
fn concurrent_structure_edits_around_a_merged_cell_converge_without_losing_text() {
    // Two different members removed: the cell survives on what is left.
    let (mut a, mut b, page) = merged();
    let columns = table(&a, page).columns;
    a.table_remove_col(page, 0, &columns[0]).unwrap();
    b.table_remove_row(page, 0, 1).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, page), g(&[&["M", "c"], &["h", "i"]]));
    assert_eq!(table(&a, page), table(&b, page));

    // Rows and columns inserted inside stretch it; at its edge they do not.
    let (mut a, mut b, page) = merged();
    a.table_add_col(page, 0, 1).unwrap();
    b.table_add_row(page, 0, 1).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(table(&a, page).span(0, 0), [3, 3]);
    assert_eq!(table(&a, page), table(&b, page));
    a.table_add_col(page, 0, 3).unwrap();
    assert_eq!(table(&a, page).span(0, 0), [3, 3]);
}

#[test]
fn a_move_that_stretches_a_merged_cell_never_covers_text() {
    let mut t = texts_table(&[&["M", "", "c"], &["x", "y", "z"]]);
    t.data_mut(0, 0).span = [2, 1];
    let (mut a, mut b, page) = shared(t);
    let columns = table(&a, page).columns;
    // The covered column moves past `c`: the hull now holds `c`, which must stay visible.
    b.table_add_col(page, 0, 3).unwrap();
    let yd = peer(&a);
    let before = yd.transact().state_vector();
    {
        let buckets = yd.get_or_insert_map("buckets");
        let mut txn = yd.transact_mut();
        let array = find_columns(&txn, Out::YMap(buckets)).unwrap();
        yrs::Array::remove(&array, &mut txn, 1);
        yrs::Array::push_back(&array, &mut txn, columns[1].as_str());
    }
    let update = yd.transact().encode_state_as_update_v1(&before);
    a.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    assert_eq!(grid(&a, page), g(&[&["M", "c", ""], &["x", "z", "y"]]));
    assert_eq!(table(&a, page).span(0, 0), [1, 1]);
    assert!(table(&a, page).anchor(0, 1) == (0, 1));
}

fn find_columns(txn: &impl ReadTxn, value: Out) -> Option<yrs::ArrayRef> {
    let Out::YMap(map) = value else { return None };
    if let Some(Out::YArray(a)) = map.get(txn, "columns") {
        return Some(a);
    }
    map.iter(txn).find_map(|(_, v)| find_columns(txn, v))
}

#[test]
fn malformed_cell_records_hide_nothing_beside_them() {
    let (mut a, _, page) = shared(texts_table(&[&["a", "b"], &["c", "d"]]));
    let columns = table(&a, page).columns;
    let yd = peer(&a);
    let before = yd.transact().state_vector();
    let rows = records(&yd);
    {
        let buckets = yd.get_or_insert_map("buckets");
        let mut txn = yd.transact_mut();
        let col = &columns[0];
        for row in &rows {
            row.insert(&mut txn, format!("{col}:h"), "yes");
            row.insert(&mut txn, format!("{col}:ls"), 7);
            row.insert(&mut txn, format!("{col}:k"), 3);
            row.insert(&mut txn, format!("{col}:cols"), "nope");
            row.insert(&mut txn, format!("{col}:rows"), 1.5);
            row.insert(&mut txn, "gone:rows", Any::from(vec![Any::from("x")]));
            row.insert(&mut txn, ":unknown", true);
        }
        let node = find_node(&txn, Out::YMap(buckets)).unwrap();
        node.insert(&mut txn, "colRatios", "wide");
        node.insert(&mut txn, format!("align.{col}"), 4);
        node.insert(&mut txn, "col.nope.w", 4);
        node.insert(&mut txn, "style.bad", Any::from(vec![Any::Null]));
        let Some(Out::YMap(records)) = node.get(&txn, "rowRecords") else {
            panic!()
        };
        records.insert(&mut txn, "not-a-row", 1);
    }
    let update = yd.transact().encode_state_as_update_v1(&before);
    a.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    assert_eq!(grid(&a, page), g(&[&["a", "b"], &["c", "d"]]));
    let t = table(&a, page);
    assert!(t.cells.is_empty() && t.ratios.is_empty() && a.nodes(page)[0].style.is_empty());
    assert_eq!(t.head, [0]);
    let reloaded = Document::load(&a.encode()).unwrap();
    assert_eq!(table(&reloaded, page), t);
}

fn find_node(txn: &impl ReadTxn, value: Out) -> Option<MapRef> {
    let Out::YMap(map) = value else { return None };
    if map.get(txn, "rowRecords").is_some() {
        return Some(map);
    }
    map.iter(txn).find_map(|(_, v)| find_node(txn, v))
}

#[test]
fn inconsistent_pasted_cell_data_is_dropped_without_panicking() {
    let mut t = texts_table(&[&["é", "b"]]);
    let mut d = CellData::new(0, 0);
    d.runs = vec![(
        1,
        Marks {
            bold: true,
            ..Marks::default()
        },
    )];
    d.breaks = vec![(1, Kind::Para), (99, Kind::Para)];
    d.objects = vec![(1, "x".into()), (50, "y".into())];
    d.span = [usize::MAX, usize::MAX];
    t.cells = vec![d, CellData::new(9, 9)];
    t.ratios = vec![f64::NAN, 1.];
    let (a, _, page) = shared(t);
    let read = table(&a, page);
    assert_eq!(read.header, ["é", "b"]);
    assert!(read.ratios.is_empty());
}

#[test]
fn a_locked_frame_refuses_cell_changes_and_their_undo() {
    let (mut a, _, page) = shared(texts_table(&[&["a", "b"]]));
    a.page_undo_boundary(page);
    a.set_table_spacing(page, 0, &[(0, 0)], Some(LineSpacing::Double))
        .unwrap();
    a.page_undo_boundary(page);
    let frame = ElementHandle::Block(page);
    assert!(a.set_locked(&frame, true));
    let before = a.encode();
    assert_eq!(a.table_add_row(page, 0, 1), None);
    assert_eq!(a.set_table_spacing(page, 0, &[(0, 1)], None), None);
    assert_eq!(a.set_table_ratios(page, 0, &[0.5, 0.5]), None);
    assert!(!a.page_undo(page, false));
    assert_eq!(a.encode(), before);
}

#[test]
fn rich_blocks_split_format_and_change_kind() {
    let (mut a, mut b, page) = shared(texts_table(&[&["ab", ""]]));
    let columns = table(&a, page).columns;
    let blocks = [
        NodeData::plain(Kind::Para, "X"),
        NodeData::plain(Kind::Bullet { level: 0 }, "li"),
    ];
    assert_eq!(
        a.replace_table_cell(page, 0, 0, &columns[0], 1..1, &blocks),
        Some(5)
    );
    assert_eq!(table(&a, page).cell(0, 0), Some("aX\nlib"));
    b.format_table_cell(page, 0, 0, &columns[0], 0..2, &MarkEdit::Italic(true))
        .unwrap();
    sync(&mut a, &mut b);
    let t = table(&a, page);
    assert_eq!(t, table(&b, page));
    let kinds: Vec<_> = t
        .blocks(0, 0)
        .into_iter()
        .map(|d| (d.kind, d.text))
        .collect();
    assert_eq!(
        kinds,
        [
            (Kind::Para, "aX".into()),
            (Kind::Bullet { level: 0 }, "lib".into())
        ]
    );
    a.set_table_cell_kind(page, 0, 0, &columns[0], 4, &Kind::Para)
        .unwrap();
    a.set_table_cell_kind(page, 0, 0, &columns[0], 0, &Kind::Heading(3))
        .unwrap();
    let kinds: Vec<_> = table(&a, page)
        .blocks(0, 0)
        .into_iter()
        .map(|d| d.kind)
        .collect();
    assert_eq!(kinds, [Kind::Heading(3), Kind::Para]);
    // A block copied into an empty cell keeps its kind.
    a.replace_table_cell(page, 0, 0, &columns[1], 0..0, &blocks[1..])
        .unwrap();
    assert_eq!(
        table(&a, page).blocks(0, 1)[0].kind,
        Kind::Bullet { level: 0 }
    );
}

#[test]
fn markdown_writes_cells_as_the_ts_editor_does_and_reads_their_marks() {
    let mut t = texts_table(&[&["M", "", "c|d"], &["x", "y", "z"]]);
    t.data_mut(0, 0).span = [2, 1];
    let d = t.data_mut(0, 0);
    d.breaks = vec![];
    t.rows[0][0] = "one\ntwo".into();
    t.data_mut(1, 0).breaks = vec![(3, Kind::Bullet { level: 0 })];
    let (a, _, page) = shared(t);
    let md = myelin_core::markdown::write(&[a.nodes(page)[0].data()]);
    assert_eq!(
        md,
        "| M | c\\|d |  |\n| --- | --- | --- |\n| one<br>two | y | z |"
    );
    let back = myelin_core::markdown::parse("| **b** $x$ |\n| --- |\n| *i* |");
    let Kind::Table(t) = &back[0].kind else {
        panic!()
    };
    assert_eq!(t.header[0], format!("b {OBJECT}"));
    assert_eq!(t.data(0, 0).unwrap().objects, [(2, "x".to_owned())]);
    assert!(t.data(0, 0).unwrap().runs[0].1.bold);
    assert!(t.data(1, 0).unwrap().runs[0].1.italic);
}

#[test]
fn copying_the_frame_carries_merged_and_rich_cells() {
    let (mut a, _, page) = merged();
    let clip = a.copy_elements(&[ElementHandle::Block(page)], &Default::default());
    let layer = a.find_block(page).unwrap().0;
    let [ElementHandle::Block(copy)] = a.paste_elements(&clip, layer, [10., 10.])[..] else {
        panic!()
    };
    assert_eq!(table(&a, copy), table(&a, page));
    let at = myelin_core::node::Pos { node: 0, at: 0 };
    let data = a.nodes(page)[0].data();
    a.paste_nodes(page, at, at, vec![data]).unwrap();
    assert_eq!(table(&a, page).cells, table(&a, copy).cells);
}

#[test]
fn first_typing_in_a_cell_made_by_a_concurrent_row_and_column_keeps_both_peers_text() {
    let (mut a, mut b, page) = shared(texts_table(&[&["h0"], &["a0"]]));
    a.table_add_row(page, 0, 2).unwrap();
    let col = b.table_add_col(page, 0, 1).unwrap();
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, page)[2], ["", ""]);
    a.page_undo_boundary(page);
    a.edit_table_cell(page, 0, 2, &col, 0..0, "from a").unwrap();
    b.replace_table_cell(
        page,
        0,
        2,
        &col,
        0..0,
        &[NodeData::plain(Kind::Para, "from b")],
    )
    .unwrap();
    let (before_a, before_b) = (a.encode(), b.encode());
    sync(&mut a, &mut b);
    let both = grid(&a, page)[2][1].clone();
    assert!(both.contains("from a") && both.contains("from b"), "{both}");
    assert_eq!(table(&a, page), table(&b, page));

    // Delivery order and a reload change nothing.
    let mut late = Document::load(&before_b).unwrap();
    late.apply_snapshot(&before_a).unwrap();
    assert_eq!(table(&late, page), table(&a, page));
    assert_eq!(
        table(&Document::load(&a.encode()).unwrap(), page),
        table(&a, page)
    );

    // Undoing one peer's typing leaves the other's.
    assert!(a.page_undo(page, false));
    assert_eq!(grid(&a, page)[2][1], "from b");
}

#[test]
fn cell_widths_follow_their_columns_through_merges_peers_undo_and_reload() {
    let mut t = texts_table(&[&["M", "", "c"], &["", "", "f"], &["g", "h", "i"]]);
    t.data_mut(0, 0).span = [2, 2];
    t.widths = vec![(0, 0, 120), (0, 1, 80), (0, 2, 60), (2, 1, 80)];
    let (mut a, mut b, page) = shared(t.clone());
    assert_eq!(table(&a, page).widths, t.widths);
    assert_eq!(table(&b, page).widths, t.widths);
    assert_eq!(fields(&peer(&a)).iter().filter(|f| *f == "w").count(), 4);

    // One peer inserts a column inside the merged cell while the other edits a width.
    a.table_add_col(page, 0, 1).unwrap();
    b.page_undo_boundary(page);
    b.set_table_width(page, 0, 0, 1, NonZeroU32::new(90))
        .unwrap();
    sync(&mut a, &mut b);
    let want = [(0, 0, 120), (0, 2, 90), (0, 3, 60), (2, 2, 80)];
    for d in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(table(d, page).widths, want);
        assert_eq!(table(d, page).span(0, 0), [3, 2]);
    }
    // Under a merged cell only its first row holds widths.
    assert!(
        a.set_table_width(page, 0, 1, 1, NonZeroU32::new(5))
            .is_none()
    );

    // The content outlives its first row, and its widths go with it.
    a.table_remove_row(page, 0, 0).unwrap();
    assert_eq!(
        table(&a, page).widths,
        [(0, 0, 120), (0, 2, 90), (1, 2, 80)]
    );
    a.set_table_width(page, 0, 0, 0, None).unwrap();
    assert_eq!(table(&a, page).widths, [(0, 2, 90), (1, 2, 80)]);
    let copy = table(&a, page).sub((1, 1), (1, 3));
    assert_eq!(copy.widths, [(0, 1, 80)]);

    assert!(b.page_undo(page, false));
    assert_eq!(table(&b, page).width(0, 2), Some(80));
}

#[test]
fn a_malformed_cell_width_is_ignored_beside_valid_ones() {
    let (a, _, page) = shared(texts_table(&[&["a", "b", "c", "d", "e", "f"]]));
    let columns = table(&a, page).columns;
    let yd = peer(&a);
    let record = records(&yd).remove(0);
    {
        let mut txn = yd.transact_mut();
        let values = [
            Any::from(0),
            Any::from(-5),
            Any::from(1.5),
            Any::from(f64::NAN),
            Any::from("90"),
            Any::from(90.0),
        ];
        for (col, value) in columns.iter().zip(values) {
            record.insert(&mut txn, format!("{col}:w"), value);
        }
    }
    let update = yd.transact().encode_state_as_update_v1(&Default::default());
    let mut bytes = a.encode()[..8].to_vec();
    bytes.extend(update);
    let read = table(&Document::load(&bytes).unwrap(), page);
    assert_eq!(read.widths, [(0, 5, 90)]);
    assert_eq!(read.header, ["a", "b", "c", "d", "e", "f"]);
}

#[test]
fn merged_cells_reach_a_peer_by_updates_alone_and_reload() {
    let (mut a, mut b, page) = pair(&[]);
    let step = |a: &mut Document, b: &mut Document, edit: &dyn Fn(&mut Document)| {
        let seen = b.session(Document::FORMAT).unwrap().state_vector();
        edit(a);
        let update = a.session(Document::FORMAT).unwrap().update_since(&seen);
        b.session(Document::FORMAT)
            .unwrap()
            .apply_update(&update)
            .unwrap();
        let read = table(b, page);
        assert_eq!(read, table(a, page));
        assert_eq!(read, table(&Document::load(&a.encode()).unwrap(), page));
        read
    };
    let mut t = texts_table(&[&["M", "", "c"], &["", "", "f"], &["g", "h", "i"]]);
    t.data_mut(0, 0).span = [2, 2];
    let read = step(&mut a, &mut b, &|d| {
        let kind = Kind::Table(Box::new(t.clone()));
        d.insert_node(page, 0, NodeData::new(kind)).unwrap();
    });
    assert_eq!(read.span(0, 0), [2, 2]);
    let first = read.columns[0].clone();
    let read = step(&mut a, &mut b, &|d| {
        d.table_remove_col(page, 0, &first).unwrap();
    });
    assert_eq!((read.span(0, 0), read.cell(0, 0)), ([1, 2], Some("M")));
    let read = step(&mut a, &mut b, &|d| {
        d.table_remove_row(page, 0, 0).unwrap();
    });
    assert_eq!((read.span(0, 0), read.cell(0, 0)), ([1, 1], Some("M")));
}
