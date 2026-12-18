use std::ops::Range;

use myelin_core::{
    doc::Document,
    node::{Kind, Pos},
    table::{Align, Table},
};

use super::{Dir, PageEdit, Unit, next_stop, node_end, prev_stop};
use crate::blocks::page::{
    keys,
    layout::{CellRef, Laid},
};

/// The caret inside a table cell; offsets are bytes of the cell's text, `node` is the table's.
#[derive(Clone, Debug, PartialEq)]
pub struct CellSel {
    pub node: usize,
    /// 0 is the header.
    pub row: usize,
    pub col: usize,
    pub anchor: usize,
    pub head: usize,
}

#[derive(Clone, Copy, Debug)]
pub enum CellAt {
    Start,
    End,
    Off(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TableCmd {
    AddRow { below: bool },
    AddCol { right: bool },
    RemoveRow,
    RemoveCol,
    MoveRow { down: bool },
    MoveCol { right: bool },
    Align(Align),
    Delete,
}

impl PageEdit {
    fn table<'a>(&self, doc: &'a Document) -> Option<&'a Table> {
        match &self.nodes(doc).get(self.cell.as_ref()?.node)?.kind {
            Kind::Table(t) => Some(t),
            _ => None,
        }
    }

    pub fn cell_ref(&self) -> Option<CellRef> {
        let c = self.cell.as_ref()?;
        Some(CellRef {
            node: c.node,
            row: c.row,
            col: c.col,
        })
    }

    pub fn cell_text<'a>(&self, doc: &'a Document) -> &'a str {
        let (Some(c), Some(t)) = (&self.cell, self.table(doc)) else {
            return "";
        };
        t.cell(c.row, c.col).unwrap_or_default()
    }

    pub fn cell_sel(&self) -> Range<usize> {
        self.cell
            .as_ref()
            .map_or(0..0, |c| c.anchor.min(c.head)..c.anchor.max(c.head))
    }

    /// Clamps the cell to the table as it is now, or leaves cell mode when the table is gone.
    pub(super) fn fix_cell(&mut self, doc: &Document) {
        let Some(c) = self.cell.clone() else { return };
        let Some(t) = self.table(doc).filter(|t| !t.columns.is_empty()) else {
            self.cell = None;
            self.marked = None;
            return;
        };
        let (row, col) = (c.row.min(t.row_count() - 1), c.col.min(t.columns.len() - 1));
        let s = t.cell(row, col).unwrap_or_default();
        let fit = |at: usize| {
            (0..=at.min(s.len()))
                .rev()
                .find(|&i| s.is_char_boundary(i))
                .unwrap_or(0)
        };
        self.cell = Some(CellSel {
            row,
            col,
            anchor: fit(c.anchor),
            head: fit(c.head),
            ..c
        });
    }

    pub fn enter_cell(
        &mut self,
        doc: &mut Document,
        node: usize,
        row: usize,
        col: usize,
        at: CellAt,
    ) -> bool {
        let Some(t) = (match self.nodes(doc).get(node).map(|n| &n.kind) {
            Some(Kind::Table(t)) if !t.columns.is_empty() => Some(t),
            _ => None,
        }) else {
            return false;
        };
        let (row, col) = (row.min(t.row_count() - 1), col.min(t.columns.len() - 1));
        let s = t.cell(row, col).unwrap_or_default();
        let at = match at {
            CellAt::Start => 0,
            CellAt::End => s.len(),
            CellAt::Off(o) => (0..=o.min(s.len()))
                .rev()
                .find(|&i| s.is_char_boundary(i))
                .unwrap_or(0),
        };
        let p = Pos { node, at: 0 };
        self.set(doc, p, p, false, false);
        self.cell = Some(CellSel {
            node,
            row,
            col,
            anchor: at,
            head: at,
        });
        true
    }

    /// Out of the table to the node after it or before it; a neighbouring table takes the caret in its first or last cell, and a page that ends here gets a paragraph.
    fn exit(&mut self, doc: &mut Document, after: bool) {
        let Some(node) = self.cell.as_ref().map(|c| c.node) else {
            return;
        };
        let nodes = doc.nodes(self.id);
        let target = if after {
            next_stop(nodes, node).map(|q| Pos { node: q, at: 0 })
        } else {
            prev_stop(nodes, node).map(|q| node_end(nodes, q))
        };
        let Some(p) = target else {
            if after {
                self.run(doc, |d, id| keys::exit_after(d, id, node));
            }
            return;
        };
        let rows_cols = match &nodes[p.node].kind {
            Kind::Table(t) if !t.columns.is_empty() => Some((t.row_count(), t.columns.len())),
            _ => None,
        };
        match rows_cols {
            Some(_) if after => drop(self.enter_cell(doc, p.node, 0, 0, CellAt::Start)),
            Some((rows, cols)) => {
                drop(self.enter_cell(doc, p.node, rows - 1, cols - 1, CellAt::End))
            }
            None => self.select(doc, p, p),
        }
    }

    fn goto(&mut self, doc: &mut Document, row: usize, col: usize, at: CellAt) {
        if let Some(node) = self.cell.as_ref().map(|c| c.node) {
            self.enter_cell(doc, node, row, col, at);
        }
    }

    /// Next or previous cell in reading order; false at either end of the table.
    fn adjacent(&mut self, doc: &mut Document, delta: isize, at: CellAt) -> bool {
        let (Some(c), Some(t)) = (self.cell.clone(), self.table(doc)) else {
            return false;
        };
        let cols = t.columns.len() as isize;
        let i = (c.row as isize * cols + c.col as isize + delta).max(-1);
        if i < 0 || i >= t.row_count() as isize * cols {
            return false;
        }
        self.goto(doc, (i / cols) as usize, (i % cols) as usize, at);
        true
    }

    fn set_cell(&mut self, anchor: usize, head: usize, vertical: bool) {
        if let Some(c) = &mut self.cell {
            (c.anchor, c.head) = (anchor, head);
        }
        if !vertical {
            self.goal = None;
        }
    }

    /// Cursor movement inside a cell; false lets the page handle it (after leaving the cell).
    pub(super) fn move_cell(&mut self, doc: &mut Document, dir: Dir, extend: bool) -> bool {
        let (Some(c), Some(laid)) = (self.cell.clone(), self.laid.clone()) else {
            return false;
        };
        let t = self.cell_text(doc).to_owned();
        let sel = self.cell_sel();
        let collapse = !extend && !sel.is_empty();
        let Some(cr) = self.cell_ref() else {
            return false;
        };
        let to = |s: &mut Self, h: usize, v: bool| {
            s.set_cell(if extend { c.anchor } else { h }, h, v)
        };
        match dir {
            Dir::Left | Dir::WordLeft | Dir::Right | Dir::WordRight => {
                let back = matches!(dir, Dir::Left | Dir::WordLeft);
                let h = match dir {
                    Dir::Left if collapse => sel.start,
                    Dir::Right if collapse => sel.end,
                    Dir::Left => keys::prev_grapheme(&t, c.head),
                    Dir::Right => keys::next_grapheme(&t, c.head),
                    Dir::WordLeft => keys::prev_word(&t, c.head),
                    _ => keys::next_word(&t, c.head),
                };
                if h == c.head && !extend && !collapse {
                    if !self.adjacent(
                        doc,
                        if back { -1 } else { 1 },
                        if back { CellAt::End } else { CellAt::Start },
                    ) {
                        self.exit(doc, !back);
                    }
                } else {
                    to(self, h, false);
                }
            }
            Dir::LineStart | Dir::LineEnd => {
                let Some(k) = laid.cell_caret(cr, c.head) else {
                    return true;
                };
                let l = &laid.cells[k.line].line;
                to(
                    self,
                    if dir == Dir::LineStart {
                        l.span.start
                    } else {
                        l.span.end
                    },
                    false,
                );
            }
            Dir::Up | Dir::Down => {
                let Some(k) = laid.cell_caret(cr, c.head) else {
                    return true;
                };
                let goal = *self.goal.get_or_insert(k.x);
                let up = dir == Dir::Up;
                let lines = laid.cell_lines(cr);
                if extend {
                    let h = if up && k.line == lines.start {
                        0
                    } else if !up && k.line + 1 == lines.end {
                        t.len()
                    } else {
                        laid.cell_line_hit(if up { k.line - 1 } else { k.line + 1 }, goal)
                    };
                    to(self, h, true);
                } else if up && k.line > lines.start || !up && k.line + 1 < lines.end {
                    to(
                        self,
                        laid.cell_line_hit(if up { k.line - 1 } else { k.line + 1 }, goal),
                        true,
                    );
                } else {
                    let rows = self.table(doc).map_or(1, Table::row_count);
                    if up && c.row == 0 || !up && c.row + 1 == rows {
                        self.exit(doc, !up);
                    } else {
                        let target = CellRef {
                            row: if up { c.row - 1 } else { c.row + 1 },
                            ..cr
                        };
                        let r = laid.cell_lines(target);
                        let line = if up { r.end - 1 } else { r.start };
                        let off = laid.cell_line_hit(line, goal);
                        self.goto(doc, target.row, c.col, CellAt::Off(off));
                        self.goal = Some(goal);
                    }
                }
            }
            _ => {
                self.set(
                    doc,
                    Pos {
                        node: c.node,
                        at: 0,
                    },
                    Pos {
                        node: c.node,
                        at: 0,
                    },
                    false,
                    false,
                );
                return false;
            }
        }
        true
    }

    /// Replaces a range of the cell's text and puts the caret after it.
    pub(super) fn cell_replace(
        &mut self,
        doc: &mut Document,
        r: Range<usize>,
        with: &str,
        group: bool,
    ) {
        let Some(c) = self.cell.clone() else { return };
        let Some(col) = self.table(doc).and_then(|t| t.columns.get(c.col).cloned()) else {
            return;
        };
        if !group {
            doc.page_undo_boundary(self.id);
        }
        let ok = doc
            .edit_table_cell(self.id, c.node, c.row, &col, r.clone(), with)
            .is_some();
        if !group {
            doc.page_undo_boundary(self.id);
        }
        self.seen = doc.blocks_rev();
        if ok {
            let at = r.start + with.replace(['\n', '\r', '\u{1}'], " ").len();
            self.set_cell(at, at, false);
            self.marked = None;
        }
    }

    pub(super) fn cell_delete(&mut self, doc: &mut Document, back: bool, unit: Unit) {
        let Some(c) = self.cell.clone() else { return };
        let t = self.cell_text(doc).to_owned();
        let sel = self.cell_sel();
        let h = c.head;
        let r = if !sel.is_empty() {
            sel
        } else {
            match (back, unit) {
                (true, Unit::Grapheme) => keys::prev_grapheme(&t, h)..h,
                (false, Unit::Grapheme) => h..keys::next_grapheme(&t, h),
                (true, Unit::Word) => keys::prev_word(&t, h)..h,
                (false, Unit::Word) => h..keys::next_word(&t, h),
                (true, Unit::Line) => 0..h,
                (false, Unit::Line) => h..t.len(),
            }
        };
        if !r.is_empty() {
            self.cell_replace(doc, r.clone(), "", unit == Unit::Grapheme && r.len() <= 4);
        }
    }

    /// Enter goes to the cell below, Tab to the next cell; each adds a row past the end of the table (Shift-Tab stops at the first cell).
    pub(super) fn cell_step(&mut self, doc: &mut Document, down: bool, back: bool) {
        let Some(c) = self.cell.clone() else { return };
        let Some((cols, rows)) = self.table(doc).map(|t| (t.columns.len(), t.row_count()))
        else {
            return;
        };
        let moved = if down {
            if c.row + 1 < rows {
                self.goto(doc, c.row + 1, c.col, CellAt::Start);
                true
            } else {
                false
            }
        } else {
            self.adjacent(doc, if back { -1 } else { 1 }, CellAt::Start)
        };
        if !moved && !back && (down || c.row + 1 == rows && c.col + 1 == cols) {
            self.table_cmd(doc, TableCmd::AddRow { below: true });
            self.goto(doc, rows, if down { c.col } else { 0 }, CellAt::Start);
        }
    }

    pub(super) fn click_cell(
        &mut self,
        doc: &mut Document,
        laid: &Laid,
        cr: CellRef,
        p: [f32; 2],
        count: usize,
        shift: bool,
    ) {
        let at = laid.cell_hit_in(cr, p);
        if shift && self.cell_ref() == Some(cr) {
            let a = self.cell.as_ref().map_or(at, |c| c.anchor);
            return self.set_cell(a, at, false);
        }
        if !self.enter_cell(doc, cr.node, cr.row, cr.col, CellAt::Off(at)) {
            return;
        }
        let t = self.cell_text(doc).to_owned();
        match count {
            0 | 1 => {}
            2 => {
                let w = keys::word_at(&t, at.min(t.len()));
                self.set_cell(w.start, w.end, false);
            }
            _ => self.set_cell(0, t.len(), false),
        }
    }

    pub(super) fn drag_cell(&mut self, laid: &Laid, p: [f32; 2]) {
        let Some(cr) = self.cell_ref() else { return };
        let (a, h) = (
            self.cell.as_ref().map_or(0, |c| c.anchor),
            laid.cell_hit_in(cr, p),
        );
        self.set_cell(a, h, false);
    }

    /// Row, column and structure edits for the table the caret is in; each is its own undo step.
    pub fn table_cmd(&mut self, doc: &mut Document, cmd: TableCmd) {
        let (Some(c), Some(t)) = (self.cell.clone(), self.table(doc).cloned()) else {
            return;
        };
        let (id, n) = (self.id, c.node);
        doc.page_undo_boundary(id);
        let (mut row, mut col) = (c.row, c.col);
        match cmd {
            TableCmd::AddRow { below } => {
                let at = if below {
                    c.row
                } else {
                    c.row.saturating_sub(1)
                };
                doc.table_add_row(id, n, at);
                row = at + 1;
            }
            TableCmd::AddCol { right } => {
                let at = col + usize::from(right);
                doc.table_add_col(id, n, at);
                col = at;
            }
            TableCmd::RemoveRow if c.row > 0 => {
                doc.table_remove_row(id, n, c.row - 1);
                row = c.row.min(t.row_count() - 2);
            }
            TableCmd::RemoveRow if t.rows.is_empty() => return self.delete_table(doc),
            TableCmd::RemoveCol if t.columns.len() > 1 => {
                doc.table_remove_col(id, n, &t.columns[c.col]);
                col = c.col.min(t.columns.len() - 2);
            }
            TableCmd::RemoveCol => return self.delete_table(doc),
            TableCmd::MoveRow { down } if c.row > 0 => {
                let to = if down { c.row } else { c.row.saturating_sub(2) };
                if doc.table_move_row(id, n, c.row - 1, to).is_some() {
                    row = to + 1;
                }
            }
            TableCmd::MoveCol { right } => {
                let to = if right {
                    c.col + 1
                } else {
                    c.col.saturating_sub(1)
                };
                if doc.table_move_col(id, n, &t.columns[c.col], to).is_some() {
                    col = to;
                }
            }
            TableCmd::Align(a) => {
                doc.table_set_align(id, n, &t.columns[c.col], a);
            }
            TableCmd::Delete => return self.delete_table(doc),
            TableCmd::RemoveRow | TableCmd::MoveRow { .. } => {}
        }
        doc.page_undo_boundary(id);
        self.seen = doc.blocks_rev();
        self.goto(doc, row, col, CellAt::Start);
    }

    fn delete_table(&mut self, doc: &mut Document) {
        let Some(node) = self.cell.as_ref().map(|c| c.node) else {
            return;
        };
        self.run(doc, |d, id| keys::remove_atom(d, id, node, true));
    }
}
