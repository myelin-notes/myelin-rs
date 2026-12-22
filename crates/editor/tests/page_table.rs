mod common;

use common::{G, Mono, layout, node, nodes};
use editor::blocks::page::layout::CellRef;
use myelin_core::{
    node::Kind,
    table::{Align, Table},
};

fn table(rows: &[&[&str]]) -> Table {
    let row = |r: &&[&str]| r.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let n = rows[0].len();
    Table {
        columns: (0..n).map(|i| i.to_string()).collect(),
        align: vec![Align::None; n],
        header: row(&rows[0]),
        rows: rows[1..].iter().map(row).collect(),
        col_style: vec![Vec::new(); n],
        ratios: Vec::new(),
        widths: Vec::new(),
        head: vec![0],
        cells: Vec::new(),
    }
}

#[test]
fn columns_split_the_width_and_rows_never_straddle_pages() {
    let t = table(&[
        &["a", "b"],
        &["1", "2"],
        &["3", "4"],
        &["5", "6"],
        &["7", "8"],
        &["9", "0"],
    ]);
    let l = layout(&[node(0, Kind::Table(t.into()), "")], &G, &Mono);
    let tb = &l.tables[0];
    assert_eq!((tb.node, tb.x, tb.w, tb.cols()), (0, 20.0, 160.0, 2));
    let x = |c: usize| {
        l.cells
            .iter()
            .find(|c2| c2.cell.row == 1 && c2.cell.col == c)
            .unwrap()
            .line
            .pos[0]
    };
    assert_eq!((x(0), x(1)), (20.0 + 16.0, 20.0 + 80.0 + 16.0));
    // 51 high rows, 3 per 160 tall page.
    let bands: Vec<u32> = tb.rows.iter().map(|r| r.0).collect();
    assert_eq!(bands, [0, 0, 0, 1, 1, 1]);
    assert!(
        tb.rows
            .iter()
            .all(|&(b, y, h)| y + h <= b as f32 * 240.0 + 20.0 + 160.0 + 0.01)
    );
    assert_eq!(l.pages, 2);
}

#[test]
fn wrapped_cell_text_grows_the_row_and_alignment_shifts_lines() {
    let mut t = table(&[&["h", "h"], &["abcdefghijkl", "x"]]);
    t.align[1] = Align::Right;
    let l = layout(&[node(0, Kind::Table(t.into()), "")], &G, &Mono);
    assert_eq!(l.tables[0].rows[1].2, 2.0 * 26.0 + 25.0);
    let x = l
        .cells
        .iter()
        .find(|c| c.cell.row == 1 && c.cell.col == 1)
        .unwrap();
    assert_eq!(x.line.pos[0], 20.0 + 80.0 + 16.0 + (48.0 - 8.0));
}

#[test]
fn a_table_is_addressed_by_its_node_and_hit_as_a_whole_node() {
    let t = table(&[&["a", "b"], &["1", "2"]]);
    let ns = [
        node(0, Kind::Para, "above"),
        node(1, Kind::Table(t.into()), ""),
        node(2, Kind::Para, "below"),
    ];
    let l = layout(&ns, &G, &Mono);
    let tb = l.table_box(1).unwrap();
    assert!(l.table_box(0).is_none() && l.node_lines(1).is_empty());
    let (_, y, h) = tb.rows[1];
    let p = [tb.x + 120.0, y + h / 2.0];
    assert_eq!(
        l.cell_at(p),
        Some(CellRef {
            node: 1,
            row: 1,
            col: 1
        })
    );
    assert_eq!((l.hit(p).pos.node, l.hit(p).pos.at), (1, 0));
    assert_eq!(l.col_at(1, 30.0), 0);
    // The node's extent is its rows, and the text above ends where the table's gap begins.
    let (top, bottom) = l.extent(1).unwrap();
    assert_eq!((top, bottom), (tb.rows[0].1, y + h));
    assert!(l.extent(0).unwrap().1 < top && l.node_top(1) == top);
}

#[test]
fn cell_text_laid_out_in_one_table_does_not_move_another() {
    let a = table(&[&["a", "b"], &["1", "2"]]);
    let ns = nodes(&[(Kind::Para, "x")]);
    let both = [
        ns[0].clone(),
        node(1, Kind::Table(a.clone().into()), ""),
        node(2, Kind::Table(a.into()), ""),
    ];
    let l = layout(&both, &G, &Mono);
    let cell = |node| {
        l.cells
            .iter()
            .filter(|c| c.cell.node == node)
            .map(|c| (c.cell.row, c.cell.col, c.line.span.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(cell(1), cell(2));
    assert!(
        l.cell_caret(
            CellRef {
                node: 2,
                row: 1,
                col: 0
            },
            0
        )
        .unwrap()
        .y > l
            .cell_caret(
                CellRef {
                    node: 1,
                    row: 1,
                    col: 0
                },
                0
            )
            .unwrap()
            .y
    );
}
