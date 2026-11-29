use editor::blocks::page::{
    layout::CellRef,
    search::{At, Find, find_all, find_ci, find_in},
};
use myelin_core::{
    block::{BlockKind, Page},
    doc::Document,
    table::{EMBED, Table},
};

fn page(text: &str) -> Page {
    Page { text: text.into(), ..Page::custom() }
}

#[test]
fn case_folding_maps_back_to_original_bytes() {
    assert_eq!(find_ci("Aa aA", "aa"), [0..2, 3..5]);
    // 'İ' lowercases to two chars; the match still ends on a char boundary of the original.
    let hay = "xİy";
    let m = find_ci(hay, "i\u{307}y");
    assert_eq!(m.len(), 1);
    assert_eq!(m[0], 1..hay.len());
    assert!(find_ci("abc", "").is_empty());
    assert_eq!(find_ci("aaaa", "aa"), [0..2, 2..4]);
}

#[test]
fn matches_the_rendered_text_and_maps_to_source() {
    let p = page("# My Title\n\na **bo**ld z, bold\n\n---\n\n`co`de");
    assert_eq!(find_in(&p, "title"), [At::Text(5..10)]);
    // spans the bold mark, whose syntax is part of the source range but not of what matched
    assert_eq!(find_in(&p, "bold")[0], At::Text(16..22));
    assert_eq!(find_in(&p, "code"), [At::Text(p.text.find("`co").unwrap()..p.text.len())]);
    assert!(find_in(&p, "**").is_empty() && find_in(&p, "---").is_empty());
}

#[test]
fn finds_in_table_cells_in_reading_order() {
    let t = Table {
        columns: vec!["a".into(), "b".into()],
        align: vec![Default::default(); 2],
        header: vec!["Name".into(), "Food".into()],
        rows: vec![vec!["Ann".into(), "Pear".into()], vec!["Bob".into(), "pear tart".into()]],
    };
    let p = Page { tables: vec![t], ..page(&format!("pear first\n\n{EMBED}\n\npear last")) };
    let hits = find_in(&p, "pear");
    let cell = |row, col, range| At::Cell { cell: CellRef { table: 0, row, col }, range };
    assert_eq!(hits, [At::Text(0..4), cell(1, 1, 0..4), cell(2, 1, 0..4), At::Text(15..19)]);
}

#[test]
fn find_steps_wraps_and_keeps_the_current_hit_through_edits() {
    let mut d = Document::new();
    let l = d.add_layer();
    let hidden = d.add_layer();
    let a = d.add_block(l, [0.0; 4], BlockKind::Page(page("one two one"))).unwrap();
    let t = d.add_block(l, [0.0; 4], BlockKind::Text { text: "Another ONE".into(), size: 16.0, color: 0 }).unwrap();
    d.add_block(hidden, [0.0; 4], BlockKind::Page(page("one"))).unwrap();
    d.set_visible(hidden, false);
    let hits = find_all(&d, " One ");
    assert_eq!(hits.iter().map(|h| h.block).collect::<Vec<_>>(), [a, a, t]);
    let mut f = Find { open: true, ..Find::default() };
    f.update(&d, "one");
    assert_eq!((f.hits.len(), f.cur, f.jump), (3, 0, true));
    f.step(true);
    assert_eq!(f.cur, 2);
    f.step(false);
    assert_eq!(f.cur, 0);
    f.step(false);
    // text typed before the current hit shifts its source range but not its place in the list
    d.edit_page_text(a, 0..0, "zero ");
    f.update(&d, "one");
    assert_eq!((f.cur, f.hits[1].at.clone()), (1, At::Text(13..16)));
    f.update(&d, "two");
    assert_eq!((f.hits.len(), f.cur), (1, 0));
    f.close();
    assert!(f.hits.is_empty() && !f.open);
}
