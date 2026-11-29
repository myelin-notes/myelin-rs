use std::ops::Range;

use myelin_core::{doc::Document, table::{Align, EMBED, Table}};

use super::{Dir, PageEdit, Unit, clamp, page};
use crate::blocks::page::{keys, layout::{CellRef, Laid}};

/// The caret inside a table cell; offsets are bytes of the cell's text, `off` is the table's embed in the page text.
#[derive(Clone, Debug, PartialEq)]
pub struct CellSel {
    pub off: usize,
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
    Align(Align),
    Delete,
}

impl PageEdit {
    fn table<'a>(&self, doc: &'a Document) -> Option<(usize, &'a Table)> {
        let n = page(doc, self.id)?.table_at(self.cell.as_ref()?.off)?;
        Some((n, page(doc, self.id)?.tables.get(n)?))
    }

    pub fn cell_ref(&self, doc: &Document) -> Option<CellRef> {
        let c = self.cell.as_ref()?;
        Some(CellRef { table: self.table(doc)?.0, row: c.row, col: c.col })
    }

    pub fn cell_text<'a>(&self, doc: &'a Document) -> &'a str {
        let (Some(c), Some((_, t))) = (&self.cell, self.table(doc)) else { return "" };
        t.cell(c.row, c.col).unwrap_or_default()
    }

    /// The text input methods see: the cell's while in one.
    pub fn active_text<'a>(&self, doc: &'a Document) -> &'a str {
        if self.cell.is_some() { self.cell_text(doc) } else { self.text(doc) }
    }

    pub fn cell_sel(&self) -> Range<usize> {
        self.cell.as_ref().map_or(0..0, |c| c.anchor.min(c.head)..c.anchor.max(c.head))
    }

    /// The selection in the coordinates of `active_text`.
    pub fn input_sel(&self) -> Range<usize> {
        if self.cell.is_some() { self.cell_sel() } else { self.sel() }
    }

    /// Clamps the cell to the table as it is now, or leaves cell mode when the table is gone.
    pub(super) fn fix_cell(&mut self, doc: &Document) {
        let Some(c) = self.cell.clone() else { return };
        let Some((_, t)) = self.table(doc).filter(|(_, t)| !t.columns.is_empty()) else {
            self.cell = None;
            self.marked = None;
            return;
        };
        let (row, col) = (c.row.min(t.row_count() - 1), c.col.min(t.columns.len() - 1));
        let s = t.cell(row, col).unwrap_or_default();
        self.cell = Some(CellSel { row, col, anchor: clamp(s, c.anchor), head: clamp(s, c.head), ..c });
    }

    pub fn enter_cell(&mut self, doc: &mut Document, off: usize, row: usize, col: usize, at: CellAt) -> bool {
        let Some(p) = page(doc, self.id) else { return false };
        let Some(t) = p.table_at(off).and_then(|n| p.tables.get(n)).filter(|t| !t.columns.is_empty()) else { return false };
        let (row, col) = (row.min(t.row_count() - 1), col.min(t.columns.len() - 1));
        let s = t.cell(row, col).unwrap_or_default();
        let at = match at {
            CellAt::Start => 0,
            CellAt::End => s.len(),
            CellAt::Off(o) => clamp(s, o),
        };
        self.cell = Some(CellSel { off, row, col, anchor: at, head: at });
        (self.anchor, self.head, self.end, self.marked, self.slash_pick) = (off, off, false, None, 0);
        self.reanchor(doc);
        doc.page_undo_boundary(self.id);
        true
    }

    /// Moves the caret onto a table the page selection just reached.
    pub(super) fn land(&mut self, doc: &mut Document, head: usize, forward: bool) -> bool {
        let Some(p) = page(doc, self.id) else { return false };
        let at = |i: usize| p.text.as_bytes().get(i) == Some(&(EMBED as u8));
        let Some(off) = [Some(head), head.checked_sub(1)].into_iter().flatten().find(|i| at(*i)) else { return false };
        let Some(t) = p.table_at(off).and_then(|n| p.tables.get(n)) else { return false };
        let (row, col) = if forward { (0, 0) } else { (t.row_count() - 1, t.columns.len().saturating_sub(1)) };
        self.enter_cell(doc, off, row, col, if forward { CellAt::Start } else { CellAt::End })
    }

    fn leave(&mut self, doc: &mut Document, head: usize) {
        self.cell = None;
        self.marked = None;
        self.set(doc, head, head, false, false);
    }

    fn exit(&mut self, doc: &mut Document, after: bool) {
        let Some(c) = self.cell.clone() else { return };
        let t = self.text(doc);
        let head = if after { if t.as_bytes().get(c.off + 1) == Some(&b'\n') { c.off + 2 } else { c.off + 1 } } else { c.off.saturating_sub(1) };
        let head = head.min(t.len());
        if !self.land_other(doc, head, c.off, after) {
            self.leave(doc, head);
        }
    }

    // A neighbouring table (the exit lands on its embed) takes the caret.
    fn land_other(&mut self, doc: &mut Document, head: usize, from: usize, forward: bool) -> bool {
        let at_embed = page(doc, self.id).is_some_and(|p| head != from && p.text.as_bytes().get(head) == Some(&(EMBED as u8)));
        at_embed && self.land(doc, head, forward)
    }

    fn goto(&mut self, doc: &mut Document, row: usize, col: usize, at: CellAt) {
        if let Some(off) = self.cell.as_ref().map(|c| c.off) {
            self.enter_cell(doc, off, row, col, at);
        }
    }

    /// Next or previous cell in reading order; false at either end of the table.
    fn adjacent(&mut self, doc: &mut Document, delta: isize, at: CellAt) -> bool {
        let (Some(c), Some((_, t))) = (self.cell.clone(), self.table(doc)) else { return false };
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
        let (Some(c), Some(laid)) = (self.cell.clone(), self.laid.clone()) else { return false };
        let t = self.cell_text(doc).to_owned();
        let sel = self.cell_sel();
        let collapse = !extend && !sel.is_empty();
        let Some(cr) = self.cell_ref(doc) else { return false };
        let to = |s: &mut Self, h: usize, v: bool| s.set_cell(if extend { c.anchor } else { h }, h, v);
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
                    if !self.adjacent(doc, if back { -1 } else { 1 }, if back { CellAt::End } else { CellAt::Start }) {
                        self.exit(doc, !back);
                    }
                } else {
                    to(self, h, false);
                }
            }
            Dir::LineStart | Dir::LineEnd => {
                let Some(k) = laid.cell_caret(cr, c.head) else { return true };
                let l = &laid.cells[k.line].line;
                to(self, if dir == Dir::LineStart { l.rend.start } else { l.rend.end }, false);
            }
            Dir::Up | Dir::Down => {
                let Some(k) = laid.cell_caret(cr, c.head) else { return true };
                let goal = *self.goal.get_or_insert(k.x);
                let up = dir == Dir::Up;
                let lines = laid.cell_lines(cr);
                if extend {
                    let h = if up && k.line == lines.start { 0 } else if !up && k.line + 1 == lines.end { t.len() } else { laid.cell_line_hit(if up { k.line - 1 } else { k.line + 1 }, goal) };
                    to(self, h, true);
                } else if up && k.line > lines.start || !up && k.line + 1 < lines.end {
                    to(self, laid.cell_line_hit(if up { k.line - 1 } else { k.line + 1 }, goal), true);
                } else {
                    let rows = self.table(doc).map_or(1, |(_, t)| t.row_count());
                    if up && c.row == 0 || !up && c.row + 1 == rows {
                        self.exit(doc, !up);
                    } else {
                        let target = CellRef { row: if up { c.row - 1 } else { c.row + 1 }, ..cr };
                        let r = laid.cell_lines(target);
                        let line = if up { r.end - 1 } else { r.start };
                        let off = laid.cell_line_hit(line, goal);
                        self.goto(doc, target.row, c.col, CellAt::Off(off));
                        self.goal = Some(goal);
                    }
                }
            }
            _ => {
                self.cell = None;
                self.marked = None;
                self.set(doc, c.off, c.off, false, false);
                return false;
            }
        }
        true
    }

    /// Replaces a range of the cell's text and puts the caret after it.
    pub(super) fn cell_replace(&mut self, doc: &mut Document, r: Range<usize>, with: &str, group: bool) {
        let Some((n, col)) = self.table(doc).and_then(|(n, t)| Some((n, t.columns.get(self.cell.as_ref()?.col)?.clone()))) else { return };
        let row = self.cell.as_ref().map_or(0, |c| c.row);
        if !group {
            doc.page_undo_boundary(self.id);
        }
        let ok = doc.edit_table_cell(self.id, n, row, &col, r.clone(), with).is_some();
        if !group {
            doc.page_undo_boundary(self.id);
        }
        self.snapshot(doc);
        if ok {
            let at = r.start + with.len();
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
        let Some((cols, rows)) = self.table(doc).map(|(_, t)| (t.columns.len(), t.row_count())) else { return };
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

    pub(super) fn click_cell(&mut self, doc: &mut Document, laid: &Laid, cr: CellRef, p: [f32; 2], count: usize, shift: bool) {
        let Some(off) = page(doc, self.id).and_then(|pg| pg.table_offset(cr.table)) else { return };
        let at = laid.cell_hit_in(cr, p);
        if shift && self.cell_ref(doc) == Some(cr) {
            let a = self.cell.as_ref().map_or(at, |c| c.anchor);
            return self.set_cell(a, at, false);
        }
        if !self.enter_cell(doc, off, cr.row, cr.col, CellAt::Off(at)) {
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

    pub(super) fn drag_cell(&mut self, doc: &Document, laid: &Laid, p: [f32; 2]) {
        let Some(cr) = self.cell_ref(doc) else { return };
        let (a, h) = (self.cell.as_ref().map_or(0, |c| c.anchor), laid.cell_hit_in(cr, p));
        self.set_cell(a, h, false);
    }

    /// Row, column and structure edits for the table the caret is in; each is its own undo step.
    pub fn table_cmd(&mut self, doc: &mut Document, cmd: TableCmd) {
        let (Some(c), Some((n, t))) = (self.cell.clone(), self.table(doc).map(|(n, t)| (n, t.clone()))) else { return };
        let id = self.id;
        doc.page_undo_boundary(id);
        let (mut row, mut col) = (c.row, c.col);
        match cmd {
            TableCmd::AddRow { below } => {
                let at = if below { c.row } else { c.row.saturating_sub(1) };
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
            TableCmd::Align(a) => {
                doc.table_set_align(id, n, &t.columns[c.col], a);
            }
            TableCmd::Delete => return self.delete_table(doc),
            TableCmd::RemoveRow => {}
        }
        doc.page_undo_boundary(id);
        self.snapshot(doc);
        self.goto(doc, row, col, CellAt::Start);
    }

    fn delete_table(&mut self, doc: &mut Document) {
        let Some(off) = self.cell.as_ref().map(|c| c.off) else { return };
        doc.page_undo_boundary(self.id);
        doc.edit_page_text(self.id, off..off + 1, "");
        doc.page_undo_boundary(self.id);
        self.snapshot(doc);
        self.cell = None;
        let head = off.min(self.seen.len());
        self.set(doc, head, head, false, false);
    }
}
