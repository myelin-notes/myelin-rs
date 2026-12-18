use super::*;
use crate::{
    node::{Kind, NodeData, OBJECT},
    table::{Align, Table, row_prelim, set_align},
};
use std::ops::Range;
use yrs::{Text, TextPrelim};

fn array(txn: &impl ReadTxn, m: &MapRef, key: &str) -> Option<ArrayRef> {
    match m.get(txn, key) {
        Some(Out::YArray(a)) => Some(a),
        _ => None,
    }
}

fn map(txn: &impl ReadTxn, m: &MapRef, key: &str) -> Option<MapRef> {
    match m.get(txn, key) {
        Some(Out::YMap(a)) => Some(a),
        _ => None,
    }
}

/// Index in the `columns` array of the first entry equal to `id`.
fn column_index(txn: &impl ReadTxn, cols: &ArrayRef, id: &str) -> Option<u32> {
    cols.iter(txn)
        .position(|v| matches!(v, Out::Any(Any::String(s)) if &*s == id))
        .map(|i| i as u32)
}

impl Document {
    /// Inserts an empty table of `body_rows` rows below the header as node `index`.
    pub fn insert_table(
        &mut self,
        page: BlockId,
        index: usize,
        body_rows: usize,
        cols: usize,
    ) -> Option<usize> {
        self.insert_node(
            page,
            index,
            NodeData::new(Kind::Table(Table::blank(body_rows, cols))),
        )
    }

    /// Replaces `range` of a cell's text. `row` 0 is the header; `col` is a column id.
    pub fn edit_table_cell(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: &str,
        range: Range<usize>,
        with: &str,
    ) -> Option<()> {
        let with = with.replace(['\n', '\r', OBJECT], " ");
        self.edit_table_node(page, node, |txn, m, t| {
            let ci = t.columns.iter().position(|c| c == col)?;
            t.cell(row, ci)?.get(range.clone())?;
            let holder = if row == 0 {
                map(txn, m, "header")
                    .unwrap_or_else(|| m.insert(txn, "header", MapPrelim::default()))
            } else {
                map_in(txn, &array(txn, m, "rows")?, row - 1)?
            };
            let cell = match holder.get(txn, col) {
                Some(Out::YText(x)) => x,
                _ => holder.insert(txn, col, TextPrelim::new("")),
            };
            if !range.is_empty() {
                cell.remove_range(txn, range.start as u32, (range.end - range.start) as u32);
            }
            if !with.is_empty() {
                cell.insert(txn, range.start as u32, &with);
            }
            Some(())
        })
    }

    /// Inserts an empty body row at body index `at`.
    pub fn table_add_row(&mut self, page: BlockId, node: usize, at: usize) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            let rows = array(txn, m, "rows")?;
            let at = u32::try_from(at.min(t.rows.len())).ok()?;
            rows.insert(txn, at, row_prelim(&t.columns, []));
            Some(())
        })
    }

    /// Removes body row `row` (0 is the first below the header).
    pub fn table_remove_row(&mut self, page: BlockId, node: usize, row: usize) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            (row < t.rows.len()).then_some(())?;
            array(txn, m, "rows")?.remove(txn, row as u32);
            Some(())
        })
    }

    // shortcut: a moved row is recreated, so edits to its cells made concurrently with the move are lost; upgrade with a yrs move when it lands.
    pub fn table_move_row(
        &mut self,
        page: BlockId,
        node: usize,
        from: usize,
        to: usize,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            let row = t.rows.get(from)?;
            (to < t.rows.len()).then_some(())?;
            let rows = array(txn, m, "rows")?;
            rows.remove(txn, from as u32);
            rows.insert(
                txn,
                to as u32,
                row_prelim(&t.columns, row.iter().map(String::as_str)),
            );
            Some(())
        })
    }

    /// Inserts an empty column at position `at`; returns its id.
    pub fn table_add_col(&mut self, page: BlockId, node: usize, at: usize) -> Option<String> {
        let cid = self.new_id().to_string();
        self.edit_table_node(page, node, |txn, m, t| {
            let cols = array(txn, m, "columns")?;
            let at = match t.columns.get(at) {
                Some(c) => column_index(txn, &cols, c)?,
                None => cols.len(txn),
            };
            cols.insert(txn, at, cid.as_str());
            let empty = || TextPrelim::new("");
            map(txn, m, "header")
                .unwrap_or_else(|| m.insert(txn, "header", MapPrelim::default()))
                .insert(txn, cid.as_str(), empty());
            if let Some(rows) = array(txn, m, "rows") {
                for r in rows.iter(txn).collect::<Vec<_>>() {
                    if let Out::YMap(r) = r {
                        r.insert(txn, cid.as_str(), empty());
                    }
                }
            }
            Some(cid.clone())
        })
    }

    // shortcut: cells of a removed column stay in the shared maps (ignored by readers); compact them when documents get large.
    /// Removes a column; the last one cannot be removed.
    pub fn table_remove_col(&mut self, page: BlockId, node: usize, col: &str) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            (t.columns.len() > 1 && t.columns.iter().any(|c| c == col)).then_some(())?;
            let cols = array(txn, m, "columns")?;
            cols.remove(txn, column_index(txn, &cols, col)?);
            Some(())
        })
    }

    pub fn table_move_col(
        &mut self,
        page: BlockId,
        node: usize,
        col: &str,
        to: usize,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            (to < t.columns.len() && t.columns.iter().any(|c| c == col)).then_some(())?;
            let cols = array(txn, m, "columns")?;
            cols.remove(txn, column_index(txn, &cols, col)?);
            // The array may hold ignored duplicates, so aim at the entry currently at `to` in the reader's order.
            let others: Vec<_> = t.columns.iter().filter(|c| *c != col).collect();
            let at = match others.get(to) {
                Some(c) => column_index(txn, &cols, c)?,
                None => cols.len(txn),
            };
            cols.insert(txn, at, col);
            Some(())
        })
    }

    pub fn table_set_align(
        &mut self,
        page: BlockId,
        node: usize,
        col: &str,
        align: Align,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            t.columns.iter().any(|c| c == col).then_some(())?;
            set_align(txn, m, col, align);
            Some(())
        })
    }
}

fn map_in(txn: &impl ReadTxn, a: &ArrayRef, i: usize) -> Option<MapRef> {
    match a.get(txn, i as u32) {
        Some(Out::YMap(m)) => Some(m),
        _ => None,
    }
}
