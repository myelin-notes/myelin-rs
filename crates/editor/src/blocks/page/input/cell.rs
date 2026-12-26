use std::ops::Range;

use myelin_core::{
    block::Id,
    doc::Document,
    node::{Kind, MarkEdit, Marks, NodeData, OBJECT, Pos},
    table::{Align, MAX_PASTED_CELLS, PastedCell, Table},
};

use super::{
    CHECKBOX_REACH, Dir, PageEdit, Unit, inherit, nest::looks_like_url, next_stop, node_end,
    prev_stop,
};
use crate::blocks::page::{
    flow::Resizing,
    keys::{self, Mark},
    layout::{CellRef, Laid},
};

/// The caret inside a table cell; offsets are bytes of the cell's text, `node` is the table's.
#[derive(Clone, Debug, PartialEq)]
pub struct CellSel {
    pub node: usize,
    /// 0 is the first row; a merged cell is named by its first position.
    pub row: usize,
    pub col: usize,
    pub anchor: usize,
    pub head: usize,
    /// The other corner when whole cells are selected.
    pub from: Option<(usize, usize)>,
    /// Marks chosen for the next typed text.
    pub marks: Option<Marks>,
}

/// A column boundary drag: the boundary after column `index`, from frame x `x`.
#[derive(Clone, Debug)]
pub struct Resize {
    table: Id,
    index: usize,
    x: f32,
    width: f32,
    ratios: Vec<f64>,
    /// Where the drag is now; written to the document only on release.
    next: Option<Vec<f64>>,
}

/// The narrowest column a drag leaves, as a fraction of the table.
pub const MIN_COLUMN_RATIO: f64 = 0.06;

/// Moves the boundary after column `index` by `delta` of the table width, within the pair's room.
pub fn resize_ratios(ratios: &[f64], index: usize, delta: f64) -> Vec<f64> {
    let pair = ratios[index] + ratios[index + 1];
    let left = (ratios[index] + delta)
        .min(pair - MIN_COLUMN_RATIO)
        .max(MIN_COLUMN_RATIO);
    let mut next = ratios.to_vec();
    (next[index], next[index + 1]) = (left, pair - left);
    next.iter_mut()
        .for_each(|r| *r = (*r * 10_000.0).round() / 10_000.0);
    next
}

fn verbatim(kind: &Kind) -> bool {
    matches!(kind, Kind::Code { .. } | Kind::Math | Kind::Mermaid)
}

/// The block of a cell holding byte `at`: its offset and content.
pub(super) fn block_at(t: &Table, row: usize, col: usize, at: usize) -> (usize, NodeData) {
    let mut start = 0;
    let mut blocks = t.blocks(row, col).into_iter().peekable();
    while let Some(b) = blocks.next() {
        if at <= start + b.text.len() || blocks.peek().is_none() {
            return (start, b);
        }
        start += b.text.len() + 1;
    }
    (0, NodeData::new(Kind::Para))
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
    pub(super) fn table<'a>(&self, doc: &'a Document) -> Option<&'a Table> {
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
            .filter(|c| c.from.is_none())
            .map_or(0..0, |c| c.anchor.min(c.head)..c.anchor.max(c.head))
    }

    /// The table and the cells the selection is in: the one with the caret, or the selected block of them.
    pub(in crate::blocks::page) fn cell_selection<'a>(
        &self,
        doc: &'a Document,
    ) -> Option<(&'a Table, Vec<(usize, usize)>)> {
        let c = self.cell.as_ref()?;
        let t = self.table(doc)?;
        let [lo, hi] = t.rect(c.from.unwrap_or((c.row, c.col)), (c.row, c.col));
        let cells = (lo.0..=hi.0)
            .flat_map(|r| (lo.1..=hi.1).map(move |col| (r, col)))
            .filter(|&(r, col)| t.anchor(r, col) == (r, col))
            .collect();
        Some((t, cells))
    }

    fn note_grid(&mut self, doc: &Document) {
        if let (Some(c), Some(t)) = (&self.cell, self.table(doc)) {
            self.grid = (doc.table_row_ids(self.id, c.node), t.columns.clone());
        }
    }

    /// Keeps the caret in its row and column when others move them.
    pub(super) fn follow_cell(&mut self, doc: &Document) {
        let (rows, cols) = std::mem::take(&mut self.grid);
        self.note_grid(doc);
        let Some(c) = &mut self.cell else { return };
        let to = |(r, c): (usize, usize)| {
            Some((
                self.grid.0.iter().position(|id| rows.get(r) == Some(id))?,
                self.grid.1.iter().position(|id| cols.get(c) == Some(id))?,
            ))
        };
        let from = c.from.map(to);
        match (to((c.row, c.col)), from) {
            (Some(at), None) => (c.row, c.col) = at,
            (Some(at), Some(Some(from))) => ((c.row, c.col), c.from) = (at, Some(from)),
            // What was being edited is gone, and the popover must not write into its neighbour.
            _ => (c.from, self.nest) = (None, None),
        }
    }

    /// Clamps the cell to the table as it is now, or leaves cell mode when the table is gone.
    pub(super) fn fix_cell(&mut self, doc: &Document) {
        let Some(c) = self.cell.clone() else { return };
        let Some(t) = self.table(doc).filter(|t| !t.columns.is_empty()) else {
            self.cell = None;
            self.marked = None;
            return;
        };
        let inside = |(r, c): (usize, usize)| {
            t.anchor(r.min(t.row_count() - 1), c.min(t.columns.len() - 1))
        };
        let (row, col) = inside((c.row, c.col));
        let from = c.from.map(inside).filter(|f| *f != (row, col));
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
            from,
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
        let (row, col) = t.anchor(row.min(t.row_count() - 1), col.min(t.columns.len() - 1));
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
            from: None,
            marks: None,
        });
        self.note_grid(doc);
        true
    }

    /// Out of the table to the node after it or before it; a neighbouring table takes the caret in its first or last cell, and a page that ends here gets a paragraph.
    pub(super) fn exit(&mut self, doc: &mut Document, after: bool) {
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
            Some(_) if after => {
                self.enter_cell(doc, p.node, 0, 0, CellAt::Start);
            }
            Some((rows, cols)) => {
                self.enter_cell(doc, p.node, rows - 1, cols - 1, CellAt::End);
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
    pub(super) fn adjacent(&mut self, doc: &mut Document, delta: isize, at: CellAt) -> bool {
        let (Some(c), Some(t)) = (self.cell.clone(), self.table(doc)) else {
            return false;
        };
        let cols = t.columns.len() as isize;
        let mut i = c.row as isize * cols + c.col as isize;
        loop {
            i += delta;
            if i < 0 || i >= t.row_count() as isize * cols {
                return false;
            }
            let (row, col) = ((i / cols) as usize, (i % cols) as usize);
            if t.anchor(row, col) == (row, col) {
                self.goto(doc, row, col, at);
                return true;
            }
        }
    }

    /// The cell next to the caret's in a direction; `None` at the table's edge.
    fn neighbor(&self, doc: &Document, dir: Dir) -> Option<(usize, usize)> {
        let (c, t) = (self.cell.as_ref()?, self.table(doc)?);
        let [w, h] = t.span(c.row, c.col);
        let (row, col) = match dir {
            Dir::Up => (c.row.checked_sub(1)?, c.col),
            Dir::Down => (c.row + h, c.col),
            Dir::Left | Dir::WordLeft => (c.row, c.col.checked_sub(1)?),
            Dir::Right | Dir::WordRight => (c.row, c.col + w),
            _ => return None,
        };
        (row < t.row_count() && col < t.columns.len()).then(|| t.anchor(row, col))
    }

    /// Selects the block of cells from `from` to `to`; the same cell twice is a caret in it.
    fn select_cells(&mut self, from: (usize, usize), to: (usize, usize)) {
        if let Some(c) = &mut self.cell {
            (c.row, c.col, c.marks) = (to.0, to.1, None);
            c.from = (from != to).then_some(from);
            (c.anchor, c.head) = (0, 0);
            self.marked = None;
        }
    }

    pub(super) fn set_cell(&mut self, anchor: usize, head: usize, vertical: bool) {
        if let Some(c) = &mut self.cell {
            (c.anchor, c.head, c.from, c.marks) = (anchor, head, None, None);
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
        // An arrow onto a formula opens it, as on the page.
        if !extend && sel.is_empty() && c.from.is_none() {
            let at = match dir {
                Dir::Right => Some(c.head),
                Dir::Left => c.head.checked_sub(1),
                _ => None,
            };
            if let Some(at) = at.filter(|&at| self.cell_formula(doc, at).is_some()) {
                self.open_cell_formula(doc, at);
                return true;
            }
        }
        if let Some(from) = c.from {
            if extend {
                if let Some(next) = self.neighbor(doc, dir) {
                    self.select_cells(from, next);
                }
            } else {
                let at = match dir {
                    Dir::Left | Dir::WordLeft | Dir::Up | Dir::LineStart => 0,
                    _ => t.len(),
                };
                self.set_cell(at, at, false);
            }
            return true;
        }
        if extend {
            let lines = laid.cell_lines(cr);
            let line = laid.cell_caret(cr, c.head).map(|k| k.line);
            let edge = match dir {
                Dir::Left | Dir::WordLeft => c.head == 0,
                Dir::Right | Dir::WordRight => c.head == t.len(),
                Dir::Up => c.head == 0 && line == Some(lines.start),
                Dir::Down => c.head == t.len() && line.map(|l| l + 1) == Some(lines.end),
                _ => false,
            };
            if edge && let Some(next) = self.neighbor(doc, dir) {
                self.select_cells((c.row, c.col), next);
                return true;
            }
        }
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
                    let line = if up { k.line - 1 } else { k.line + 1 };
                    to(self, laid.cell_line_hit(line, goal), true);
                    let l = &laid.cells[line].line;
                    self.open_formula_at(doc, [goal, l.pos[1] + l.h / 2.0]);
                } else if let Some(next) = self.neighbor(doc, dir) {
                    let r = laid.cell_lines(CellRef {
                        row: next.0,
                        col: next.1,
                        ..cr
                    });
                    let line = if up { r.end.saturating_sub(1) } else { r.start };
                    let off = laid.cell_line_hit(line, goal);
                    self.goto(doc, next.0, next.1, CellAt::Off(off));
                    self.goal = Some(goal);
                    if let Some(l) = laid.cells.get(line) {
                        self.open_formula_at(doc, [goal, l.line.pos[1] + l.line.h / 2.0]);
                    }
                } else {
                    self.exit(doc, !up);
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

    /// Replaces a range of the cell's text and puts the caret after it; selected cells are emptied first.
    pub(super) fn cell_replace(
        &mut self,
        doc: &mut Document,
        mut r: Range<usize>,
        with: &str,
        group: bool,
    ) {
        if !group {
            doc.page_undo_boundary(self.id);
        }
        if self.cell.as_ref().is_some_and(|c| c.from.is_some()) {
            self.clear_cells(doc);
            r = 0..0;
        }
        let Some(c) = self.cell.clone() else { return };
        let Some(t) = self.table(doc) else { return };
        let Some(col) = t.columns.get(c.col).cloned() else {
            return;
        };
        let verbatim = verbatim(&block_at(t, c.row, c.col, r.start).1.kind);
        let marks = c
            .marks
            .clone()
            .unwrap_or_else(|| inherit(&t.content(c.row, c.col).runs(), r.start));
        let end = if verbatim || with.is_empty() {
            let kept = if verbatim {
                with.replace(['\r', OBJECT], " ")
            } else {
                String::new()
            };
            doc.edit_table_cell(self.id, c.node, c.row, &col, r.clone(), &kept)
                .map(|()| r.start + kept.len())
        } else {
            let blocks: Vec<NodeData> = with
                .split('\n')
                .map(|line| {
                    let mut d = NodeData::plain(Kind::Para, &line.replace(['\r', OBJECT], " "));
                    d.marks = vec![(d.text.len(), marks.clone())];
                    d
                })
                .collect();
            doc.replace_table_cell(self.id, c.node, c.row, &col, r.clone(), &blocks)
        };
        if !group {
            doc.page_undo_boundary(self.id);
        }
        self.seen = doc.blocks_rev();
        if let Some(at) = end {
            self.set_cell(at, at, false);
            if let Some(cell) = &mut self.cell {
                cell.marks = c.marks;
            }
            self.marked = None;
        }
    }

    /// Runs the input rules on the character just typed in the cell.
    pub(super) fn autoformat_cell(&mut self, doc: &mut Document, typed: char) {
        let (Some(c), Some(t)) = (&self.cell, self.table(doc)) else {
            return;
        };
        let (node, row) = (c.node, c.row);
        let Some((col, at)) = t
            .columns
            .get(c.col)
            .cloned()
            .zip(c.head.checked_sub(typed.len_utf8()))
        else {
            return;
        };
        if let Some(head) = doc.autoformat_cell(self.id, node, row, &col, at, typed) {
            self.seen = doc.blocks_rev();
            self.set_cell(head, head, false);
            if let Some(cell) = &mut self.cell {
                cell.marks = Some(Marks::default());
            }
        }
    }

    /// Ticks or unticks the task of a cell whose box is at `p`; the caret stays where it is.
    pub(super) fn toggle_cell_checkbox(
        &mut self,
        doc: &mut Document,
        laid: &Laid,
        cr: CellRef,
        p: [f32; 2],
    ) -> bool {
        let Some(Kind::Table(t)) = self.nodes(doc).get(cr.node).map(|n| &n.kind) else {
            return false;
        };
        let mut start = 0;
        let found = t.blocks(cr.row, cr.col).into_iter().find_map(|b| {
            let at = start;
            start += b.text.len() + 1;
            let Kind::Task { level, checked } = b.kind else {
                return None;
            };
            let lines = &laid.cells[laid.cell_lines(cr)];
            let line = &lines.iter().find(|l| l.line.span.start == at)?.line;
            let [x, y] = line.pos;
            ((x - CHECKBOX_REACH..x).contains(&p[0]) && (y..y + line.h).contains(&p[1]))
                .then_some((at, level, checked))
        });
        let Some(((at, level, checked), col)) = found.zip(t.columns.get(cr.col).cloned())
        else {
            return false;
        };
        let kind = Kind::Task {
            level,
            checked: !checked,
        };
        doc.page_undo_boundary(self.id);
        doc.set_table_cell_kind(self.id, cr.node, cr.row, &col, at, &kind);
        doc.page_undo_boundary(self.id);
        self.seen = doc.blocks_rev();
        true
    }

    /// Empties the selected cells, leaving the caret in the last one reached.
    fn clear_cells(&mut self, doc: &mut Document) {
        let Some((_, cells)) = self.cell_selection(doc) else {
            return;
        };
        let Some(node) = self.cell.as_ref().map(|c| c.node) else {
            return;
        };
        doc.clear_table_cells(self.id, node, &cells);
        self.seen = doc.blocks_rev();
        self.set_cell(0, 0, false);
    }

    pub(super) fn cell_delete(&mut self, doc: &mut Document, back: bool, unit: Unit) {
        let Some(c) = self.cell.clone() else { return };
        if c.from.is_some() {
            doc.page_undo_boundary(self.id);
            self.clear_cells(doc);
            return doc.page_undo_boundary(self.id);
        }
        let t = self.cell_text(doc).to_owned();
        let sel = self.cell_sel();
        let h = c.head;
        // Backspace at the start of a heading or list item makes it a paragraph first.
        if back && sel.is_empty() {
            let Some(table) = self.table(doc) else { return };
            let (start, block) = block_at(table, c.row, c.col, h);
            if start == h && block.kind != Kind::Para {
                let col = table.columns[c.col].clone();
                doc.page_undo_boundary(self.id);
                doc.set_table_cell_kind(self.id, c.node, c.row, &col, h, &Kind::Para);
                doc.page_undo_boundary(self.id);
                self.seen = doc.blocks_rev();
                return;
            }
        }
        // A display formula or diagram beside the caret is stepped into, not joined to its source.
        if sel.is_empty()
            && let Some(table) = self.table(doc)
        {
            let (start, block) = block_at(table, c.row, c.col, h);
            let next = if back {
                (start == h && h > 0).then(|| h - 1)
            } else {
                (h == start + block.text.len() && h < t.len()).then(|| h + 1)
            };
            if let Some(next) = next
                && !block.text.is_empty()
                && matches!(
                    block_at(table, c.row, c.col, next).1.kind,
                    Kind::Math | Kind::Mermaid
                )
            {
                return self.set_cell(next, next, false);
            }
        }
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

    /// Enter in code adds a line and Shift-Enter leaves it for a paragraph; elsewhere Enter goes down.
    pub(super) fn cell_enter(&mut self, doc: &mut Document, soft: bool) {
        let Some(c) = self.cell.clone() else { return };
        let Some(t) = self.table(doc) else { return };
        let (start, block) = block_at(t, c.row, c.col, c.head);
        // As on a page, Enter after ``` or $$ alone in a paragraph makes the block.
        if !soft
            && c.from.is_none()
            && c.anchor == c.head
            && block.kind == Kind::Para
            && c.head == start + block.text.len()
            && let Some(kind) = keys::fence_kind(&block.text)
            && let Some(col) = t.columns.get(c.col).cloned()
        {
            doc.page_undo_boundary(self.id);
            doc.edit_table_cell(self.id, c.node, c.row, &col, start..c.head, "");
            doc.set_table_cell_kind(self.id, c.node, c.row, &col, start, &kind);
            doc.page_undo_boundary(self.id);
            self.seen = doc.blocks_rev();
            return self.set_cell(start, start, false);
        }
        if !verbatim(&block.kind) || c.from.is_some() {
            if !soft {
                self.cell_step(doc, true, false);
            }
            return;
        }
        if !soft {
            return self.cell_replace(doc, self.cell_sel(), "\n", false);
        }
        let (col, end) = (t.columns[c.col].clone(), start + block.text.len());
        doc.page_undo_boundary(self.id);
        doc.split_table_cell(self.id, c.node, c.row, &col, end, &Kind::Para);
        doc.page_undo_boundary(self.id);
        self.seen = doc.blocks_rev();
        self.set_cell(end + 1, end + 1, false);
    }

    /// Enter goes to the cell below, Tab to the next cell; each adds a row past the end of the table (Shift-Tab stops at the first cell).
    pub(super) fn cell_step(&mut self, doc: &mut Document, down: bool, back: bool) {
        let Some(c) = self.cell.clone() else { return };
        let Some(t) = self.table(doc) else { return };
        let (rows, [_, h]) = (t.row_count(), t.span(c.row, c.col));
        let moved = if down {
            if c.row + h < rows {
                self.goto(doc, c.row + h, c.col, CellAt::Start);
                true
            } else {
                false
            }
        } else {
            self.adjacent(doc, if back { -1 } else { 1 }, CellAt::Start)
        };
        if !moved && !back {
            self.table_cmd(doc, TableCmd::AddRow { below: true });
            self.goto(doc, rows, if down { c.col } else { 0 }, CellAt::Start);
        }
    }

    /// Leaves a table from its last row.
    pub(super) fn exit_table(&mut self, doc: &mut Document) {
        let Some(c) = self.cell.as_ref() else { return };
        let Some(t) = self.table(doc) else { return };
        if c.row + t.span(c.row, c.col)[1] == t.row_count() {
            self.exit(doc, true);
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
        if shift && let Some(c) = self.cell.clone().filter(|c| c.node == cr.node) {
            if (c.row, c.col) == (cr.row, cr.col) && c.from.is_none() {
                return self.set_cell(c.anchor, at, false);
            }
            return self.select_cells(c.from.unwrap_or((c.row, c.col)), (cr.row, cr.col));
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
        let (Some(cr), Some(c)) = (self.cell_ref(), self.cell.clone()) else {
            return;
        };
        let start = c.from.unwrap_or((c.row, c.col));
        let over = laid
            .cell_at(p)
            .filter(|o| o.node == cr.node)
            .map(|o| (o.row, o.col));
        match over {
            Some(to) if to != start => self.select_cells(start, to),
            _ => {
                let here = CellRef {
                    row: start.0,
                    col: start.1,
                    ..cr
                };
                let anchor = if c.from.is_some() { 0 } else { c.anchor };
                let head = laid.cell_hit_in(here, p);
                if let Some(cell) = &mut self.cell {
                    (cell.row, cell.col) = start;
                }
                self.set_cell(anchor, head, false);
            }
        }
    }

    /// Flips a mark for typing at a caret, else sets it on the selected text or cells, or clears it when all have it.
    pub(super) fn toggle_cells(&mut self, doc: &mut Document, mark: Mark) {
        let Some(c) = self.cell.clone() else { return };
        let sel = self.cell_sel();
        if c.from.is_none() && sel.is_empty() {
            let Some(t) = self.table(doc) else { return };
            let mut marks = c
                .marks
                .clone()
                .unwrap_or_else(|| inherit(&t.content(c.row, c.col).runs(), c.head));
            let on = !mark.get(&marks);
            mark.put(&mut marks, on);
            if let Some(cell) = &mut self.cell {
                cell.marks = Some(marks);
            }
            return;
        }
        let on = !self.all_cells_marked(doc, |m| mark.get(m));
        self.format_cells(doc, &mark.edit(on));
    }

    /// The selected part of each selected cell's text.
    fn cell_ranges(&self, doc: &Document) -> Vec<(usize, usize, Range<usize>)> {
        let Some((t, cells)) = self.cell_selection(doc) else {
            return Vec::new();
        };
        let whole = self.cell.as_ref().is_some_and(|c| c.from.is_some());
        cells
            .into_iter()
            .map(|(r, c)| {
                let range = if whole {
                    0..t.cell(r, c).map_or(0, str::len)
                } else {
                    self.cell_sel()
                };
                (r, c, range)
            })
            .collect()
    }

    pub fn all_cells_marked(&self, doc: &Document, on: impl Fn(&Marks) -> bool) -> bool {
        let Some(t) = self.table(doc) else {
            return false;
        };
        let mut any = false;
        for (r, c, range) in self.cell_ranges(doc) {
            let content = t.content(r, c);
            let mut at = 0;
            for (len, m) in content.runs() {
                if at.max(range.start) < (at + len).min(range.end) {
                    if !on(&m) {
                        return false;
                    }
                    any = true;
                }
                at += len;
            }
        }
        any
    }

    pub(super) fn format_cells(&mut self, doc: &mut Document, edit: &MarkEdit) {
        let Some((node, columns)) = self
            .cell
            .as_ref()
            .map(|c| c.node)
            .zip(self.table(doc).map(|t| t.columns.clone()))
        else {
            return;
        };
        doc.page_undo_boundary(self.id);
        for (row, col, range) in self.cell_ranges(doc) {
            doc.format_table_cell(self.id, node, row, &columns[col], range, edit);
        }
        doc.page_undo_boundary(self.id);
        self.seen = doc.blocks_rev();
    }

    pub(super) fn link_cells(&mut self, doc: &mut Document) {
        if self.all_cells_marked(doc, |m| m.link().is_some()) {
            return self.format_cells(doc, &MarkEdit::Link(None));
        }
        let url = self.cell_text(doc).get(self.cell_sel()).unwrap_or_default();
        if looks_like_url(url) {
            let edit = MarkEdit::Link(Some(url.into()));
            return self.format_cells(doc, &edit);
        }
        if !self.cell_sel().is_empty() {
            self.open_cell_link(doc, self.cell_sel());
        }
    }

    pub(super) fn paste_cells(
        &mut self,
        doc: &mut Document,
        s: &str,
        nodes: Option<Vec<NodeData>>,
        from_markdown: bool,
    ) {
        if let Some([node]) = nodes.as_deref()
            && let Kind::Table(source) = &node.kind
        {
            return self.paste_grid(doc, source);
        }
        let blocks: Vec<NodeData> = match nodes {
            Some(nodes) => nodes
                .into_iter()
                .flat_map(|n| match &n.kind {
                    Kind::Table(t) => (0..t.row_count())
                        .map(|r| {
                            let row: Vec<_> =
                                (0..t.columns.len()).map(|c| t.plain_text(r, c)).collect();
                            NodeData::plain(Kind::Para, &row.join("\t"))
                        })
                        .collect(),
                    Kind::Figure { alt, caption, .. } if caption.text.is_empty() => {
                        vec![NodeData::plain(Kind::Para, alt)]
                    }
                    Kind::Figure { caption, .. } => vec![(**caption).clone()],
                    Kind::Rule | Kind::Break => Vec::new(),
                    _ => vec![n],
                })
                .collect(),
            None => s
                .replace("\r\n", "\n")
                .split(['\r', '\n'])
                .map(|line| NodeData::plain(Kind::Para, line))
                .collect(),
        };
        let selected = self.cell.as_ref().is_some_and(|c| c.from.is_some());
        // As the pin's table paste, unless its markdown handler took it first: every selected
        // cell gets a copy.
        if selected && !from_markdown {
            let cell = PastedCell {
                header: false,
                span: [1, 1],
                widths: Vec::new(),
                blocks,
            };
            if let Some(source) = Table::from_rows(vec![vec![cell]]) {
                self.paste_grid(doc, &source);
            }
            return;
        }
        doc.page_undo_boundary(self.id);
        if selected {
            self.clear_cells(doc);
        }
        let range = self.cell_sel();
        let end = self.cell.as_ref().and_then(|c| {
            let col = self.table(doc)?.columns.get(c.col)?.clone();
            doc.replace_table_cell(self.id, c.node, c.row, &col, range, &blocks)
        });
        doc.page_undo_boundary(self.id);
        self.seen = doc.blocks_rev();
        if let Some(at) = end {
            self.set_cell(at, at, false);
            self.marked = None;
        }
    }

    /// The pin's table paste: the cells go down from the caret's, or are cut or repeated to
    /// cover the selected ones.
    fn paste_grid(&mut self, doc: &mut Document, source: &Table) {
        let Some(c) = self.cell.clone() else { return };
        let (id, n) = (self.id, c.node);
        let Some(t) = self.table(doc) else { return };
        // The two cells' own box, as the pin takes it: a merged cell reaching out of it is split.
        let ends = [c.from.unwrap_or((c.row, c.col)), (c.row, c.col)];
        let far = ends.map(|(r, c)| {
            let [w, h] = t.span(r, c);
            (r + h - 1, c + w - 1)
        });
        let (r0, c0) = (ends[0].0.min(ends[1].0), ends[0].1.min(ends[1].1));
        let (r1, c1) = (far[0].0.max(far[1].0), far[0].1.max(far[1].1));
        let clipped;
        let cells = if c.from.is_some() {
            let Some(fit) = source.clipped(c1 - c0 + 1, r1 - r0 + 1) else {
                return;
            };
            clipped = fit;
            &clipped
        } else {
            source
        };
        let (rows, cols) = (cells.row_count(), cells.columns.len());
        let (height, width) = (t.row_count(), t.columns.len());
        let grows = r0 + rows > height || c0 + cols > width;
        if grows && (r0 + rows).max(height) * (c0 + cols).max(width) > MAX_PASTED_CELLS {
            return;
        }
        doc.page_undo_boundary(id);
        doc.paste_table_cells(id, n, (r0, c0), cells);
        doc.page_undo_boundary(id);
        self.seen = doc.blocks_rev();
        self.goto(doc, r0, c0, CellAt::Start);
        if rows * cols > 1 {
            self.select_cells((r0, c0), (r0 + rows - 1, c0 + cols - 1));
        }
    }

    /// Starts dragging the boundary after column `index` of the table at `node`.
    pub fn start_resize(&mut self, doc: &Document, node: usize, index: usize, x: f32) {
        let Some(tb) = self.laid.as_ref().and_then(|l| l.table_box(node)) else {
            return;
        };
        if index + 1 >= tb.cols() {
            return;
        }
        let ratios = tb
            .edges
            .windows(2)
            .map(|e| f64::from((e[1] - e[0]) / tb.w))
            .collect();
        let Some(table) = self.nodes(doc).get(node).map(|n| n.id) else {
            return;
        };
        self.resize = Some(Resize {
            table,
            index,
            x,
            width: tb.w,
            ratios,
            next: None,
        });
    }

    pub(super) fn drag_column(&mut self, x: f32) {
        let Some(r) = &mut self.resize else { return };
        let delta = f64::from((x - r.x) / r.width);
        r.next = Some(resize_ratios(&r.ratios, r.index, delta));
    }

    /// The widths to lay the dragged table out with before they are written.
    pub fn resizing(&self) -> Option<Resizing> {
        let r = self.resize.as_ref()?;
        Some(Resizing {
            page: self.id,
            table: r.table,
            ratios: r.next.clone()?,
        })
    }

    pub fn end_resize(&mut self, doc: &mut Document) {
        let Some(r) = self.resize.take() else { return };
        let node = self.nodes(doc).iter().position(|n| n.id == r.table);
        if let (Some(node), Some(ratios)) = (node, r.next) {
            doc.page_undo_boundary(self.id);
            doc.set_table_ratios(self.id, node, &ratios);
            doc.page_undo_boundary(self.id);
            self.seen = doc.blocks_rev();
        }
    }

    /// Row, column and structure edits for the table the caret is in; each is its own undo step.
    pub fn table_cmd(&mut self, doc: &mut Document, cmd: TableCmd) {
        let (Some(c), Some(t)) = (self.cell.clone(), self.table(doc).cloned()) else {
            return;
        };
        let (id, n) = (self.id, c.node);
        doc.page_undo_boundary(id);
        let (mut row, mut col) = (c.row, c.col);
        let (rows, cols) = (t.row_count(), t.columns.len());
        // A header first row stays first.
        let fixed = usize::from(t.head.first() == Some(&0));
        match cmd {
            TableCmd::AddRow { below } => {
                let at = if below {
                    c.row + t.span(c.row, c.col)[1]
                } else {
                    c.row
                };
                doc.table_add_row(id, n, at);
                row = at;
            }
            TableCmd::AddCol { right } => {
                let at = if right {
                    c.col + t.span(c.row, c.col)[0]
                } else {
                    c.col
                };
                doc.table_add_col(id, n, at);
                col = at;
            }
            TableCmd::RemoveRow if rows > 1 => {
                doc.table_remove_row(id, n, c.row);
                row = c.row.min(rows - 2);
            }
            TableCmd::RemoveCol if cols > 1 => {
                doc.table_remove_col(id, n, &t.columns[c.col]);
                col = c.col.min(cols - 2);
            }
            TableCmd::RemoveRow | TableCmd::RemoveCol => return self.delete_table(doc),
            TableCmd::MoveRow { down } => {
                let to = if down {
                    c.row + 1
                } else {
                    c.row.saturating_sub(1)
                };
                if c.row >= fixed
                    && to >= fixed
                    && doc.table_move_row(id, n, c.row, to).is_some()
                {
                    row = to;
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
