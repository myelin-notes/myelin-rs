mod common;

use common::Rig;
use editor::blocks::page::{
    input::{CellAt, Dir, TableCmd, Unit, resize_ratios},
    keys::Mark,
};
use myelin_core::{
    block::LineSpacing,
    node::{Kind, NodeData, Pos},
    table::Table,
};

/// 0 "top", 1 table, 2 "bottom".
fn rig(table: Table) -> Rig {
    let mut r = Rig::new(&[(Kind::Para, "top"), (Kind::Para, "bottom")]);
    r.doc
        .insert_node(r.id, 1, NodeData::new(Kind::Table(Box::new(table))))
        .unwrap();
    r.doc.page_undo_boundary(r.id);
    r.at(0, 3);
    r
}

fn texts(rows: &[&[&str]]) -> Table {
    let mut t = Table::blank(rows.len() - 1, rows[0].len());
    let own = |r: &[&str]| r.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    t.header = own(rows[0]);
    t.rows = rows[1..].iter().map(|r| own(r)).collect();
    t
}

/// 3 by 3 with a cell over the lower rows of the first two columns.
fn merged() -> Table {
    let mut t = texts(&[&["a", "b", "c"], &["M", "", "f"], &["", "", "i"]]);
    t.data_mut(1, 0).span = [2, 2];
    t
}

fn table(r: &Rig) -> Table {
    match &r.doc.nodes(r.id)[1].kind {
        Kind::Table(t) => (**t).clone(),
        k => panic!("{k:?}"),
    }
}

fn cell(r: &Rig) -> (usize, usize) {
    r.ed.cell.as_ref().map(|c| (c.row, c.col)).unwrap()
}

fn go(r: &mut Rig, d: Dir, extend: bool) {
    r.ed.move_to(&mut r.doc, d, extend);
    r.relayout();
}

#[test]
fn a_merged_cell_lays_out_over_its_rows_and_columns_and_is_hit_anywhere_in_it() {
    let mut r = rig(merged());
    let laid = r.relayout();
    let tb = laid.table_box(1).unwrap();
    let (_, [x, y, w, h]) = tb.cell_box(2, 1).unwrap();
    assert_eq!((x, w), (tb.x, tb.edges[2]));
    assert_eq!(h, tb.rows[1].2 + tb.rows[2].2);
    assert_eq!(tb.cover(2, 1), [1, 0, 2, 2]);
    // The far corner of the merged cell is still the merged cell.
    r.ed.click(&mut r.doc, [x + w - 2.0, y + h - 2.0], 1, false);
    assert_eq!(cell(&r), (1, 0));
    r.typ("!");
    assert_eq!(table(&r).cell(1, 0), Some("M!"));
}

#[test]
fn keys_walk_across_a_merged_cell_without_stopping_under_it() {
    let mut r = rig(merged());
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::End);
    go(&mut r, Dir::Right, false);
    assert_eq!(cell(&r), (1, 2));
    r.ed.tab(&mut r.doc, false);
    assert_eq!(cell(&r), (2, 2), "the covered positions are not cells");
    r.ed.tab(&mut r.doc, true);
    r.ed.tab(&mut r.doc, true);
    assert_eq!(cell(&r), (1, 0));
    go(&mut r, Dir::Down, false);
    assert!(r.ed.cell.is_none(), "the merged cell reaches the last row");
    assert_eq!(r.ed.head.node, 2);
    r.ed.enter_cell(&mut r.doc, 1, 2, 1, CellAt::Start);
    assert_eq!(cell(&r), (1, 0));
    r.ed.enter(&mut r.doc, false);
    assert_eq!(cell(&r), (3, 0), "Enter past the merged cell adds a row");
    assert_eq!(table(&r).span(1, 0), [2, 2]);
}

#[test]
fn row_and_column_commands_treat_a_merged_cell_as_one() {
    let mut r = rig(merged());
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.ed.table_cmd(&mut r.doc, TableCmd::AddCol { right: true });
    assert_eq!(cell(&r), (1, 2));
    assert_eq!(table(&r).span(1, 0), [2, 2], "added past it, not inside");
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.ed.table_cmd(&mut r.doc, TableCmd::RemoveRow);
    let t = table(&r);
    assert_eq!((t.row_count(), t.span(1, 0)), (2, [2, 1]));
    assert_eq!(t.cell(1, 0), Some("M"));
    r.undo();
    assert_eq!(table(&r).span(1, 0), [2, 2]);
    // The header row can go like any other.
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::Start);
    r.ed.table_cmd(&mut r.doc, TableCmd::RemoveRow);
    assert_eq!(table(&r).cell(0, 0), Some("M"));
    assert!(!table(&r).is_header(0, 0));
}

#[test]
fn shift_arrows_select_cells_that_marks_spacing_and_delete_apply_to() {
    let mut r = rig(texts(&[&["ab", "cd"], &["ef", "gh"]]));
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::End);
    go(&mut r, Dir::Right, true);
    go(&mut r, Dir::Down, true);
    let c = r.ed.cell.clone().unwrap();
    assert_eq!((c.from, (c.row, c.col)), (Some((0, 0)), (1, 1)));

    r.ed.toggle(&mut r.doc, Mark::Bold);
    assert!(r.ed.all_cells_marked(&r.doc, |m| m.bold));
    r.ed.set_line_spacing(&mut r.doc, LineSpacing::Double);
    assert_eq!(r.ed.line_spacing(&r.doc), Some(LineSpacing::Double));
    let laid = r.relayout();
    let tall = laid.table_box(1).unwrap().rows[0].2;
    r.undo();
    assert!(r.relayout().table_box(1).unwrap().rows[0].2 < tall);
    assert_eq!(table(&r).data(1, 1).unwrap().spacing, None);

    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::End);
    go(&mut r, Dir::Down, true);
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!(table(&r).header, ["", "cd"]);
    assert_eq!(table(&r).rows[0], ["", "gh"]);
    r.undo();
    assert_eq!(table(&r).header, ["ab", "cd"]);
}

#[test]
fn a_copied_block_of_cells_pastes_from_the_caret_and_grows_the_table() {
    let mut r = rig(texts(&[&["ab", "cd"], &["ef", "gh"]]));
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::End);
    go(&mut r, Dir::Right, true);
    go(&mut r, Dir::Down, true);
    r.ed.toggle(&mut r.doc, Mark::Italic);
    let item = r.ed.selected(&r.doc).unwrap();
    assert_eq!(item.text().unwrap(), "ab\tcd\nef\tgh");
    r.ed.enter_cell(&mut r.doc, 1, 1, 1, CellAt::Start);
    r.ed.paste_clipboard(&mut r.doc, &item);
    let t = table(&r);
    assert_eq!((t.row_count(), t.columns.len()), (3, 3));
    assert_eq!(t.rows[0], ["ef", "ab", "cd"]);
    assert_eq!(t.rows[1], ["", "ef", "gh"]);
    assert!(t.data(2, 2).unwrap().runs[0].1.italic);
    r.undo();
    assert_eq!(table(&r).row_count(), 2);
}

#[test]
fn lines_pasted_into_a_cell_are_blocks_that_backspace_joins_again() {
    let mut r = rig(texts(&[&["", ""]]));
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::Start);
    r.ed.paste(&mut r.doc, "one\ntwo");
    assert_eq!(table(&r).blocks(0, 0).len(), 2);
    let laid = r.relayout();
    let ys: Vec<f32> = laid
        .cells
        .iter()
        .filter(|c| (c.cell.row, c.cell.col) == (0, 0))
        .map(|c| c.line.pos[1])
        .collect();
    assert!(ys.len() == 2 && ys[0] < ys[1]);
    for _ in 0..3 {
        go(&mut r, Dir::Left, false);
    }
    r.ed.delete(&mut r.doc, true, Unit::Grapheme);
    assert_eq!(table(&r).cell(0, 0), Some("onetwo"));
}

#[test]
fn enter_adds_a_line_in_a_code_cell_and_shift_enter_leaves_the_code() {
    let mut t = texts(&[&["x"]]);
    t.data_mut(0, 0).kind = Some(Kind::Code {
        lang: "rs".into(),
        id: None,
    });
    let mut r = rig(t);
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::End);
    r.ed.enter(&mut r.doc, false);
    r.typ("y");
    assert_eq!(table(&r).blocks(0, 0).len(), 1);
    r.ed.enter(&mut r.doc, true);
    r.typ("z");
    let blocks = table(&r).blocks(0, 0);
    let read: Vec<_> = blocks.iter().map(|b| (&b.kind, b.text.as_str())).collect();
    assert_eq!(
        read,
        [
            (
                &Kind::Code {
                    lang: "rs".into(),
                    id: None
                },
                "x\ny"
            ),
            (&Kind::Para, "z")
        ]
    );
    r.ed.exit_block(&mut r.doc);
    assert!(r.ed.cell.is_none());
    assert_eq!(r.ed.head, Pos { node: 2, at: 0 });
}

#[test]
fn dragging_a_boundary_resizes_the_pair_as_one_undo() {
    assert_eq!(resize_ratios(&[0.5, 0.25, 0.25], 0, 0.1), [0.6, 0.15, 0.25]);
    assert_eq!(resize_ratios(&[0.5, 0.5], 0, 9.0), [0.94, 0.06]);
    assert_eq!(resize_ratios(&[0.5, 0.5], 0, -9.0), [0.06, 0.94]);
    let mut r = rig(texts(&[&["a", "b"]]));
    let w = r.relayout().table_box(1).unwrap().w;
    r.ed.start_resize(&r.doc, 1, 0, 0.0);
    r.ed.drag(&mut r.doc, [w * 0.125, 0.0]);
    r.ed.drag(&mut r.doc, [w * 0.25, 0.0]);
    let shown = r.relayout().table_box(1).unwrap().edges.clone();
    assert_eq!(shown, [0.0, w * 0.75, w]);
    assert!(table(&r).ratios.is_empty(), "written only on release");
    r.ed.end_resize(&mut r.doc);
    assert_eq!(table(&r).ratios, [0.75, 0.25]);
    let laid = r.relayout();
    assert_eq!(laid.table_box(1).unwrap().edges, [0.0, w * 0.75, w]);
    r.undo();
    assert!(table(&r).ratios.is_empty());
}

#[test]
fn stored_cell_widths_size_the_table_until_its_boundary_is_dragged() {
    let mut t = texts(&[&["a", "b", "c"], &["d", "e", "f"]]);
    // Only the first row counts.
    t.widths = vec![(0, 0, 60), (0, 1, 36), (0, 2, 24), (1, 0, 90)];
    let mut r = rig(t.clone());
    let full = rig(texts(&[&["a"]])).relayout().table_box(1).unwrap().w;
    let laid = r.relayout();
    let tb = laid.table_box(1).unwrap();
    assert_eq!(
        (tb.w, &tb.edges[..]),
        (120.0, &[0.0, 60.0, 96.0, 120.0][..])
    );

    let edges = |widths: &[(usize, usize, u32)]| {
        let mut t = t.clone();
        t.widths = widths.to_vec();
        rig(t).relayout().table_box(1).unwrap().edges.clone()
    };
    let rest = 60.0 + (full - 60.0) / 2.0;
    assert_eq!(edges(&[(0, 0, 60)]), [0.0, 60.0, rest, full]);
    // Too wide for the page: shrunk in proportion, and a column without a width keeps some room.
    let huge = edges(&[(0, 0, 30_000), (0, 1, 10_000)]);
    assert!((huge[3] - full).abs() < 0.01 && huge[3] - huge[2] > full * 0.05);
    assert!((huge[1] / huge[2] - 0.75).abs() < 1e-3);
    assert!(edges(&[(0, 0, 1), (0, 1, 1), (0, 2, 1)])[3] == 3.0);

    r.ed.start_resize(&r.doc, 1, 0, 0.0);
    r.ed.drag(&mut r.doc, [-30.0, 0.0]);
    r.ed.end_resize(&mut r.doc);
    let laid = r.relayout();
    let tb = laid.table_box(1).unwrap();
    assert!((tb.w - full).abs() < 0.01 && (tb.edges[1] - full * 0.25).abs() < 0.01);
    assert_eq!(table(&r).widths, t.widths);
}

#[test]
fn a_copied_block_of_cells_brings_its_widths_and_clears_old_ones() {
    let mut t = texts(&[&["a", "b"], &["c", "d"]]);
    t.widths = vec![(0, 0, 70), (1, 0, 90), (1, 1, 50)];
    let mut r = rig(t);
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::End);
    go(&mut r, Dir::Right, true);
    let item = r.ed.selected(&r.doc).unwrap();
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.ed.paste_clipboard(&mut r.doc, &item);
    assert_eq!(table(&r).widths, [(0, 0, 70), (1, 0, 70)]);
    r.undo();
    assert_eq!(table(&r).widths, [(0, 0, 70), (1, 0, 90), (1, 1, 50)]);
}
