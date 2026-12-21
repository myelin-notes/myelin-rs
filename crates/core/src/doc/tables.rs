use super::*;
use crate::{
    node::{Kind, MarkEdit, NodeData, OBJECT},
    table::{Align, ROW_TOKEN, Table, ordered_rows, row_prelim, row_storage, set_align},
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
                cell_holder(txn, m, row)?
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

    /// Applies a mark only to the supplied byte range of one shared cell.
    pub fn format_table_cell(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: &str,
        range: Range<usize>,
        edit: &MarkEdit,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, table| {
            let column = table.columns.iter().position(|id| id == col)?;
            table.cell(row, column)?.get(range.clone())?;
            if range.is_empty() {
                return Some(());
            }
            let end = u32::try_from(range.end).ok()?;
            let Out::YText(text) = cell_holder(txn, m, row)?.get(txn, col)? else {
                return None;
            };
            text.format(
                txn,
                range.start as u32,
                end - range.start as u32,
                edit.attrs(),
            );
            Some(())
        })
    }

    /// Inserts an empty body row at body index `at`.
    pub fn table_add_row(&mut self, page: BlockId, node: usize, at: usize) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            if let Some((order, records)) = row_storage(txn, m) {
                let at = ordered_rows(txn, &order, &records)
                    .get(at)
                    .and_then(|row| row.1)
                    .unwrap_or_else(|| order.len(txn));
                let id = Id::new();
                let (marker, value) = Marker::new(at, id);
                let record = records.insert(txn, id.to_string(), row_prelim(&t.columns, []));
                record.insert(txn, ROW_TOKEN, marker.token_bytes());
                order.insert(txn, at, value);
            } else {
                let rows = array(txn, m, "rows")?;
                let at = u32::try_from(at.min(t.rows.len())).ok()?;
                rows.insert(txn, at, row_prelim(&t.columns, []));
            }
            Some(())
        })
    }

    /// Removes body row `row` (0 is the first below the header).
    pub fn table_remove_row(&mut self, page: BlockId, node: usize, row: usize) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            (row < t.rows.len()).then_some(())?;
            if let Some((order, records)) = row_storage(txn, m) {
                let (id, _, _) = *ordered_rows(txn, &order, &records).get(row)?;
                remove_row_markers(txn, &order, id);
                records.remove(txn, &id.to_string());
            } else {
                array(txn, m, "rows")?.remove(txn, row as u32);
            }
            Some(())
        })
    }

    pub fn table_move_row(
        &mut self,
        page: BlockId,
        node: usize,
        from: usize,
        to: usize,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, _| {
            let (order, records) = row_storage(txn, m)?;
            let current = ordered_rows(txn, &order, &records);
            let (id, _, record) = current.get(from)?;
            (to < current.len()).then_some(())?;
            if from == to {
                return Some(());
            }
            remove_row_markers(txn, &order, *id);
            let at = ordered_rows(txn, &order, &records)
                .into_iter()
                .filter(|row| row.0 != *id)
                .nth(to)
                .and_then(|row| row.1)
                .unwrap_or_else(|| order.len(txn));
            let (marker, value) = Marker::new(at, *id);
            record.insert(txn, ROW_TOKEN, marker.token_bytes());
            order.insert(txn, at, value);
            Some(())
        })
    }

    /// Inserts an empty column at position `at`; returns its id.
    pub fn table_add_col(&mut self, page: BlockId, node: usize, at: usize) -> Option<String> {
        let cid = Id::new().to_string();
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
            if let Some((_, records)) = row_storage(txn, m) {
                let rows: Vec<_> = records
                    .iter(txn)
                    .filter_map(|(_, value)| match value {
                        Out::YMap(row) => Some(row),
                        _ => None,
                    })
                    .collect();
                for row in rows {
                    row.insert(txn, cid.as_str(), empty());
                }
            } else if let Some(rows) = array(txn, m, "rows") {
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
            remove_column(txn, &cols, col);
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
            remove_column(txn, &cols, col);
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

/// Concurrent moves of one column leave several entries; all of them must go.
fn remove_column(txn: &mut TransactionMut, cols: &ArrayRef, id: &str) {
    while let Some(at) = column_index(txn, cols, id) {
        cols.remove(txn, at);
    }
}

fn remove_row_markers(txn: &mut TransactionMut, order: &ArrayRef, row: Id) {
    let indices: Vec<_> = order
        .iter(txn)
        .enumerate()
        .filter_map(|(at, value)| {
            let marker = Marker::read(at as u32, &value)?;
            (marker.id == row).then_some(marker.at)
        })
        .collect();
    for at in indices.into_iter().rev() {
        order.remove(txn, at);
    }
}

fn cell_holder(txn: &impl ReadTxn, table: &MapRef, row: usize) -> Option<MapRef> {
    if row == 0 {
        map(txn, table, "header")
    } else if let Some((order, records)) = row_storage(txn, table) {
        Some(ordered_rows(txn, &order, &records).get(row - 1)?.2.clone())
    } else {
        map_in(txn, &array(txn, table, "rows")?, row - 1)
    }
}

fn map_in(txn: &impl ReadTxn, a: &ArrayRef, i: usize) -> Option<MapRef> {
    match a.get(txn, i as u32) {
        Some(Out::YMap(m)) => Some(m),
        _ => None,
    }
}
