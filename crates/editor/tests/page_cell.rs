mod common;

use common::Rig;
use editor::blocks::page::{
    input::{CellAt, Dir, TableCmd},
    layout::CellRef,
};
use myelin_core::{
    node::{Kind, Pos},
    table::{Align, Table},
};

fn at(node: usize, at: usize) -> Pos {
    Pos { node, at }
}

/// 0 "top", 1 table (header + 2 rows, 2 columns), 2 "bottom".
fn rig() -> Rig {
    let mut r = Rig::new(&[(Kind::Para, "top"), (Kind::Para, "bottom")]);
    r.doc.insert_table(r.id, 1, 2, 2).unwrap();
    r.doc.page_undo_boundary(r.id);
    r.at(0, 3);
    r
}

impl Rig {
    fn table(&self) -> Table {
        match &self.doc.nodes(self.id)[1].kind {
            Kind::Table(t) => (**t).clone(),
            k => panic!("{k:?}"),
        }
    }

    fn go(&mut self, d: Dir) {
        self.ed.move_to(&mut self.doc, d, false);
        self.relayout();
    }

    fn cell(&self) -> Option<(usize, usize, usize, usize)> {
        self.ed
            .cell
            .as_ref()
            .map(|c| (c.row, c.col, c.anchor, c.head))
    }
}

#[test]
fn arrows_enter_a_table_from_the_text_beside_it_and_leave_it_at_its_ends() {
    let mut r = rig();
    r.go(Dir::Right);
    assert_eq!(
        (r.cell(), r.ed.head),
        (Some((0, 0, 0, 0)), at(1, 0)),
        "right from the end of the text before enters the first cell"
    );
    r.go(Dir::Left);
    assert_eq!(r.ed.head, at(0, 3), "left out of the first cell");
    assert!(r.ed.cell.is_none());
    r.go(Dir::Down);
    assert_eq!(
        r.cell().map(|c| (c.0, c.1)),
        Some((0, 0)),
        "down enters the header"
    );
    for _ in 0..2 {
        r.go(Dir::Down);
    }
    assert_eq!(r.cell().map(|c| (c.0, c.1)), Some((2, 0)));
    r.go(Dir::Down);
    assert_eq!(
        (r.ed.cell.is_none(), r.ed.head),
        (true, at(2, 0)),
        "down from the last row goes to the text after the table"
    );
    r.go(Dir::Up);
    assert_eq!(
        r.cell().map(|c| (c.0, c.1)),
        Some((2, 0)),
        "up comes back into the last row"
    );
    r.go(Dir::DocStart);
    assert!(r.ed.cell.is_none());
}

#[test]
fn typing_edits_the_cell_with_one_undo_per_run_and_arrows_walk_the_cells_by_reading_order() {
    let mut r = rig();
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::Start);
    r.typ("ab");
    r.go(Dir::Left);
    assert_eq!(r.cell(), Some((0, 0, 1, 1)));
    r.go(Dir::Right);
    r.go(Dir::Right);
    assert_eq!(
        r.cell(),
        Some((0, 1, 0, 0)),
        "past the end of a cell goes to the next, caret at its start"
    );
    r.typ("c");
    r.go(Dir::Left);
    r.go(Dir::Left);
    assert_eq!(
        r.cell(),
        Some((0, 0, 2, 2)),
        "left from a cell start goes to the end of the one before"
    );
    assert_eq!(r.table().header, ["ab", "c"]);
    r.undo();
    assert_eq!(r.table().header, ["ab", ""]);
    r.undo();
    assert_eq!(r.table().header, ["", ""]);
    assert!(r.ed.cell.is_some(), "undo stays in the table");
}

#[test]
fn enter_goes_down_and_tab_across_and_both_add_a_row_past_the_end() {
    let mut r = rig();
    r.ed.enter_cell(&mut r.doc, 1, 0, 1, CellAt::Start);
    r.ed.enter(&mut r.doc, false);
    r.ed.tab(&mut r.doc, true);
    assert_eq!(
        r.cell().map(|c| (c.0, c.1)),
        Some((1, 0)),
        "shift-tab goes back a cell, wrapping to the row above"
    );
    r.ed.enter_cell(&mut r.doc, 1, 2, 1, CellAt::Start);
    r.ed.tab(&mut r.doc, false);
    assert_eq!(
        (r.table().rows.len(), r.cell().map(|c| (c.0, c.1))),
        (3, Some((3, 0)))
    );
    r.ed.enter(&mut r.doc, false);
    assert_eq!(
        (r.table().rows.len(), r.cell().map(|c| (c.0, c.1))),
        (4, Some((4, 0)))
    );
    r.ed.enter_cell(&mut r.doc, 1, 0, 0, CellAt::Start);
    r.ed.tab(&mut r.doc, true);
    assert_eq!(
        r.cell().map(|c| (c.0, c.1)),
        Some((0, 0)),
        "shift-tab stops at the first cell"
    );
}

#[test]
fn backspace_and_delete_work_in_the_cell_and_never_reach_the_page() {
    let mut r = rig();
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.typ("hello world");
    r.ed.delete(&mut r.doc, true, editor::blocks::page::input::Unit::Word);
    r.ed.delete(
        &mut r.doc,
        true,
        editor::blocks::page::input::Unit::Grapheme,
    );
    assert_eq!(r.table().rows[0][0], "hello");
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.ed.delete(
        &mut r.doc,
        true,
        editor::blocks::page::input::Unit::Grapheme,
    );
    r.ed.delete(&mut r.doc, false, editor::blocks::page::input::Unit::Line);
    assert_eq!(
        (r.table().rows[0][0].as_str(), r.texts()[0].as_str()),
        ("", "top")
    );
}

#[test]
fn a_click_puts_the_caret_in_the_cell_and_a_drag_selects_inside_it() {
    let mut r = rig();
    r.ed.enter_cell(&mut r.doc, 1, 1, 1, CellAt::Start);
    r.typ("abcdef");
    let l = r.relayout();
    let tb = l.table_box(1).unwrap();
    let (_, y, h) = tb.rows[1];
    let x = tb.x + tb.edges[1] + 16.0;
    r.ed.click(&mut r.doc, [x + 8.0 * 2.0, y + h / 2.0], 1, false);
    r.relayout();
    assert_eq!(r.cell(), Some((1, 1, 2, 2)));
    r.ed.drag(&mut r.doc, [x + 8.0 * 5.0, y + h / 2.0]);
    assert_eq!(r.cell(), Some((1, 1, 2, 5)));
    r.ed.click(&mut r.doc, [x + 8.0 * 2.0, y + h / 2.0], 2, false);
    assert_eq!(
        r.cell(),
        Some((1, 1, 0, 6)),
        "a double click picks the word"
    );
    let cr = CellRef {
        node: 1,
        row: 1,
        col: 1,
    };
    assert_eq!(r.ed.cell_ref(), Some(cr));
    assert_eq!(r.ed.selected(&r.doc).unwrap().text().unwrap(), "abcdef");
}

#[test]
fn pasted_lines_become_blocks_of_the_cell() {
    let mut r = rig();
    r.ed.enter_cell(&mut r.doc, 1, 2, 0, CellAt::Start);
    r.ed.paste(&mut r.doc, "x\ny **z**");
    assert_eq!(r.table().rows[1][0], "x\ny **z**");
    assert_eq!(r.table().blocks(2, 0).len(), 2);
    r.undo();
    assert_eq!(r.table().rows[1][0], "");
}

#[test]
fn table_commands_add_remove_move_and_align_and_each_is_one_undo() {
    let mut r = rig();
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.typ("a");
    r.ed.enter_cell(&mut r.doc, 1, 2, 1, CellAt::Start);
    r.typ("b");
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.ed.table_cmd(&mut r.doc, TableCmd::MoveRow { down: true });
    assert_eq!(
        (r.table().rows, r.cell().map(|c| c.0)),
        (
            vec![
                vec!["".to_string(), "b".into()],
                vec!["a".into(), "".into()]
            ],
            Some(2)
        )
    );
    r.ed.table_cmd(&mut r.doc, TableCmd::AddCol { right: true });
    r.ed.table_cmd(&mut r.doc, TableCmd::Align(Align::Right));
    let t = r.table();
    assert_eq!(
        (t.columns.len(), t.align.clone(), r.cell().map(|c| c.1)),
        (3, vec![Align::None, Align::Right, Align::None], Some(1))
    );
    r.ed.table_cmd(&mut r.doc, TableCmd::MoveCol { right: true });
    assert_eq!(
        (r.table().align, r.cell().map(|c| c.1)),
        (vec![Align::None, Align::None, Align::Right], Some(2))
    );
    r.ed.table_cmd(&mut r.doc, TableCmd::RemoveCol);
    assert_eq!(r.table().columns.len(), 2);
    r.undo();
    assert_eq!(r.table().columns.len(), 3, "a command is one step");
    r.ed.table_cmd(&mut r.doc, TableCmd::AddRow { below: false });
    assert_eq!(r.table().rows.len(), 3);
    r.ed.table_cmd(&mut r.doc, TableCmd::RemoveRow);
    assert_eq!(r.table().rows.len(), 2);
    r.ed.table_cmd(&mut r.doc, TableCmd::Delete);
    assert_eq!(
        (r.kinds(), r.ed.head),
        ([Kind::Para, Kind::Para].to_vec(), at(1, 0)),
        "delete removes the table and puts the caret in the text after it"
    );
    r.undo();
    assert_eq!(r.kinds().len(), 3);
}

#[test]
fn a_table_ending_the_page_gets_a_paragraph_to_leave_into() {
    let mut r = Rig::new(&[(Kind::Para, "a")]);
    r.doc.insert_table(r.id, 1, 1, 1).unwrap();
    r.ed.enter_cell(&mut r.doc, 1, 1, 0, CellAt::Start);
    r.relayout();
    r.go(Dir::Down);
    assert_eq!(
        (r.kinds().len(), r.ed.head, r.ed.cell.is_none()),
        (3, at(2, 0), true)
    );
}
