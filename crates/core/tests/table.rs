use myelin_core::{
    block::{BlockId, BlockKind, Page, Preset},
    doc::Document,
    table::{Align, EMBED, Table},
};

fn page(d: &Document, id: BlockId) -> Page {
    match &d.find_block(id).unwrap().1.kind {
        BlockKind::Page(p) => p.clone(),
        k => panic!("{k:?}"),
    }
}

fn pair(text: &str) -> (Document, Document, BlockId) {
    let mut a = Document::new();
    let l = a.add_layer();
    let id = a.add_block(l, [0.0; 4], BlockKind::Page(Page { text: text.into(), ..Page::preset(Preset::A4) })).unwrap();
    let mut b = Document::new();
    b.apply_update(&a.encode()).unwrap();
    (a, b, id)
}

fn sync(a: &mut Document, b: &mut Document) {
    let (ua, ub) = (a.encode(), b.encode());
    a.apply_update(&ub).unwrap();
    b.apply_update(&ua).unwrap();
}

/// A page holding a 2-column table with header "H0 H1" and one row "a0 a1".
fn with_table() -> (Document, Document, BlockId) {
    let (mut a, mut b, id) = pair("top");
    a.insert_page_table(id, 3..3, 1, 2).unwrap();
    let cols = page(&a, id).tables[0].columns.clone();
    for (c, (h, v)) in cols.iter().zip([("H0", "a0"), ("H1", "a1")]) {
        a.edit_table_cell(id, 0, 0, c, 0..0, h).unwrap();
        a.edit_table_cell(id, 0, 1, c, 0..0, v).unwrap();
    }
    b.apply_update(&a.encode()).unwrap();
    (a, b, id)
}

fn grid(d: &Document, id: BlockId) -> Vec<Vec<String>> {
    let t = &page(d, id).tables[0];
    std::iter::once(t.header.clone()).chain(t.rows.clone()).collect()
}

fn g(rows: &[&[&str]]) -> Vec<Vec<String>> {
    rows.iter().map(|r| r.iter().map(|s| s.to_string()).collect()).collect()
}

#[test]
fn an_embed_is_one_byte_and_text_after_it_keeps_its_offsets() {
    let (mut a, mut b, id) = pair("hello");
    let at = a.insert_page_table(id, 5..5, 1, 2).unwrap();
    assert_eq!((at, page(&a, id).text.as_str()), (6, format!("hello\n{EMBED}\n").as_str()));
    let end = page(&a, id).text.len();
    let caret = a.page_anchor(id, end, false).unwrap();
    a.edit_page_text(id, end..end, "tail");
    a.edit_page_text(id, 0..0, ">> ");
    a.edit_page_text(id, 9 + 1..9 + 1, "_");
    let want = page(&a, id).text;
    assert_eq!(want, format!(">> hello\n{EMBED}_\ntail"));
    assert_eq!(a.page_resolve(id, &caret), Some(want.len() - 4), "the anchor stays behind the text typed after it");
    b.apply_update(&a.encode()).unwrap();
    assert_eq!(page(&b, id), page(&a, id));
    assert_eq!(page(&Document::load(&a.encode()).unwrap(), id).text, want);
    b.edit_page_text(id, 12..13, "-");
    a.apply_update(&b.encode()).unwrap();
    assert_eq!(page(&a, id).text, format!(">> hello\n{EMBED}_\n-ail"));
}

#[test]
fn deleting_a_range_over_the_embed_removes_the_table_and_undo_brings_it_back() {
    let (mut a, mut b, id) = with_table();
    let text = page(&a, id).text;
    a.page_undo_boundary(id);
    a.edit_page_text(id, 0..text.len(), "");
    assert_eq!((page(&a, id).text.as_str(), page(&a, id).tables.len()), ("", 0));
    b.apply_update(&a.encode()).unwrap();
    assert!(page(&b, id).tables.is_empty());
    assert!(a.page_undo(id, false));
    assert_eq!(page(&a, id).text, text);
    assert_eq!(grid(&a, id), g(&[&["H0", "H1"], &["a0", "a1"]]));
}

#[test]
fn typed_embed_characters_become_spaces() {
    let (mut a, _, id) = pair("x");
    a.edit_page_text(id, 1..1, &format!("a{EMBED}b"));
    assert_eq!(page(&a, id).text, "xa b");
    assert!(page(&a, id).tables.is_empty());
}

#[test]
fn deleting_a_column_while_another_client_adds_a_row_keeps_cells_under_their_headers() {
    let (mut a, mut b, id) = with_table();
    let cols = page(&a, id).tables[0].columns.clone();
    a.table_remove_col(id, 0, &cols[0]).unwrap();
    b.table_add_row(id, 0, 1).unwrap();
    let t = page(&b, id).tables[0].clone();
    assert_eq!(t.rows.len(), 2);
    for (c, v) in t.columns.iter().zip(["n0", "n1"]) {
        b.edit_table_cell(id, 0, 2, c, 0..0, v).unwrap();
    }
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, id), g(&[&["H1"], &["a1"], &["n1"]]));
    assert_eq!(page(&a, id), page(&b, id));
}

#[test]
fn adding_a_column_while_another_client_adds_a_row_leaves_the_new_cell_empty() {
    let (mut a, mut b, id) = with_table();
    let x = a.table_add_col(id, 0, 1).unwrap();
    a.edit_table_cell(id, 0, 0, &x, 0..0, "X").unwrap();
    b.table_add_row(id, 0, 1).unwrap();
    let cols = page(&b, id).tables[0].columns.clone();
    for (c, v) in cols.iter().zip(["n0", "n1"]) {
        b.edit_table_cell(id, 0, 2, c, 0..0, v).unwrap();
    }
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, id), g(&[&["H0", "X", "H1"], &["a0", "", "a1"], &["n0", "", "n1"]]));
    // Typing into the missing cell creates it.
    let x_col = page(&a, id).tables[0].columns[1].clone();
    a.edit_table_cell(id, 0, 2, &x_col, 0..0, "late").unwrap();
    assert_eq!(page(&a, id).tables[0].rows[1], ["n0", "late", "n1"]);
    assert_eq!(page(&Document::load(&a.encode()).unwrap(), id), page(&a, id));
}

#[test]
fn concurrent_edits_in_one_cell_merge() {
    let (mut a, mut b, id) = with_table();
    let c = page(&a, id).tables[0].columns[0].clone();
    a.edit_table_cell(id, 0, 1, &c, 0..0, "<").unwrap();
    b.edit_table_cell(id, 0, 1, &c, 2..2, ">").unwrap();
    sync(&mut a, &mut b);
    assert_eq!(grid(&a, id)[1][0], "<a0>");
    assert_eq!(page(&a, id), page(&b, id));
}

#[test]
fn undo_reverts_local_table_edits_only() {
    let (mut a, mut b, id) = with_table();
    let cols = page(&a, id).tables[0].columns.clone();
    a.page_undo_boundary(id);
    a.edit_table_cell(id, 0, 1, &cols[0], 2..2, "!").unwrap();
    a.page_undo_boundary(id);
    a.table_add_row(id, 0, 1).unwrap();
    b.apply_update(&a.encode()).unwrap();
    b.edit_table_cell(id, 0, 1, &cols[1], 2..2, "?").unwrap();
    b.edit_page_text(id, 0..0, "# ");
    a.apply_update(&b.encode()).unwrap();
    assert!(a.page_undo(id, false));
    assert_eq!(grid(&a, id), g(&[&["H0", "H1"], &["a0!", "a1?"]]));
    assert!(a.page_undo(id, false));
    assert_eq!(grid(&a, id), g(&[&["H0", "H1"], &["a0", "a1?"]]));
    assert!(page(&a, id).text.starts_with("# "));
    assert!(a.page_undo(id, true));
    assert_eq!(grid(&a, id)[1][0], "a0!");
}

#[test]
fn rows_and_columns_move_and_alignment_sticks() {
    let (mut a, _, id) = with_table();
    a.table_add_row(id, 0, 1).unwrap();
    let cols = page(&a, id).tables[0].columns.clone();
    a.edit_table_cell(id, 0, 2, &cols[0], 0..0, "z0").unwrap();
    a.table_move_row(id, 0, 1, 0).unwrap();
    assert_eq!(grid(&a, id), g(&[&["H0", "H1"], &["z0", ""], &["a0", "a1"]]));
    a.table_move_col(id, 0, &cols[0], 1).unwrap();
    assert_eq!(grid(&a, id), g(&[&["H1", "H0"], &["", "z0"], &["a1", "a0"]]));
    a.table_set_align(id, 0, &cols[0], Align::Right).unwrap();
    a.table_remove_row(id, 0, 0).unwrap();
    assert_eq!(page(&a, id).tables[0].align, [Align::None, Align::Right]);
    assert_eq!(a.table_remove_col(id, 0, &cols[0]), Some(()));
    assert_eq!(a.table_remove_col(id, 0, &cols[1]), None, "the last column stays");
    assert_eq!(grid(&a, id), g(&[&["H1"], &["a1"]]));
}

#[test]
fn markdown_round_trips_a_table_through_gfm() {
    let (mut a, _, id) = with_table();
    let cols = page(&a, id).tables[0].columns.clone();
    a.edit_table_cell(id, 0, 1, &cols[0], 0..0, "pipe | here ").unwrap();
    a.table_set_align(id, 0, &cols[1], Align::Center).unwrap();
    a.edit_page_text(id, a.find_block(id).map_or(0, |_| page(&a, id).text.len())..page(&a, id).text.len(), "after");
    let p = page(&a, id);
    let md = p.markdown(0..p.text.len());
    assert_eq!(md, "top\n\n| H0 | H1 |\n| --- | :---: |\n| pipe \\| here a0 | a1 |\n\nafter");
    let (mut b, _, id2) = pair("");
    assert_eq!(b.paste_page_markdown(id2, 0..0, &md), Some("top\n\n".len() + 1 + "\n\nafter".len()));
    let q = page(&b, id2);
    let strip = |t: &Table| Table { columns: Vec::new(), ..t.clone() };
    assert_eq!(strip(&q.tables[0]), strip(&p.tables[0]));
    assert_eq!(q.markdown(0..q.text.len()), md);
    assert_eq!(q.text.matches(EMBED).count(), 1);
    assert_eq!(page(&Document::load(&b.encode()).unwrap(), id2), q);
    assert_eq!(p.markdown(p.table_offset(0).unwrap()..p.text.len()).lines().next(), Some("| H0 | H1 |"));
}

#[test]
fn pasting_ignores_pipes_that_are_not_a_table() {
    let (mut a, _, id) = pair("");
    for s in ["a | b\nnot a delimiter\n", "| a |\n| -- x |\n", "| a | b |\n| --- |\n"] {
        a.paste_page_markdown(id, 0..0, s).unwrap();
        assert!(page(&a, id).tables.is_empty(), "{s}");
        a.edit_page_text(id, 0..page(&a, id).text.len(), "");
    }
}

#[test]
fn malformed_remote_embeds_render_empty_and_never_panic() {
    use yrs::{Any, ArrayPrelim, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Text, TextPrelim, Transact};
    let yd = Doc::new();
    let root = yd.get_or_insert_map("layers");
    {
        let mut txn = yd.transact_mut();
        let layer = root.insert(&mut txn, "a-1", MapPrelim::default());
        let blocks = layer.insert(&mut txn, "blocks", MapPrelim::default());
        let fields = [("kind", "page".into()), ("x", 0.0.into()), ("y", 0.0.into()), ("w", 5.0.into()), ("h", 5.0.into()), ("page_h", 880.0.into())];
        let block = blocks.insert(&mut txn, "a-0", MapPrelim::from_iter(fields.map(|(k, v): (&str, Any)| (k.to_string(), In::from(v)))));
        let text = block.insert(&mut txn, "text", TextPrelim::new("ab"));
        let cell = |s: &str| In::from(TextPrelim::new(s));
        let table = MapPrelim::from_iter([
            ("columns", In::from(ArrayPrelim::from_iter([Any::from(5.0), Any::from("c"), Any::from("c")]))),
            ("header", In::from(MapPrelim::from_iter([("c", cell("H")), ("gone", cell("x"))]))),
            ("rows", In::from(ArrayPrelim::from_iter([In::from(Any::from(3.0)), In::from(MapPrelim::from_iter([("c", cell("v"))]))]))),
            ("align", In::from(Any::from("left"))),
        ]);
        text.insert_embed(&mut txn, 1, table);
        text.insert_embed(&mut txn, 0, Any::from(1.0));
        text.insert_embed(&mut txn, 0, MapPrelim::from_iter([("columns", In::from(Any::from("nope")))]));
    }
    let mut d = Document::load(&yd.transact().encode_state_as_update_v1(&StateVector::default())).unwrap();
    let id: BlockId = "a-0".parse().unwrap();
    let p = page(&d, id);
    assert_eq!(p.text, format!("{EMBED}{EMBED}a{EMBED}b"));
    assert_eq!(p.tables[0], Table::default());
    assert_eq!(p.tables[1], Table::default());
    assert_eq!(p.tables[2], Table { columns: vec!["c".into()], align: vec![Align::None], header: vec!["H".into()], rows: vec![vec![String::new()], vec!["v".into()]] });
    assert_eq!(d.table_add_row(id, 0, 0), None);
    assert_eq!(d.edit_table_cell(id, 2, 1, "c", 0..0, "x"), None);
    assert_eq!(d.edit_table_cell(id, 2, 2, "c", 0..0, "x"), Some(()));
    assert!(p.markdown(0..p.text.len()).contains("| H |"));
}
