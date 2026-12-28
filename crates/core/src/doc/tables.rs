use super::{
    nodes::Sync,
    placement::{TOKEN, remove_markers},
    *,
};
use crate::{
    block::LineSpacing,
    node::{Kind, MarkEdit, NodeData, OBJECT},
    table::{
        self, Align, GONE, HEAD, PastedCell, Table, block_kind, key, live_rows, row_prelim,
        row_storage,
    },
};
use sha2::{Digest, Sha256};
use std::{num::NonZeroU32, ops::Range};
use yrs::{
    BranchID, Text, TextPrelim, TextRef,
    block::{BLOCK_ITEM_TYPE_REF_NUMBER, HAS_PARENT_SUB},
    branch::Branch,
    encoding::write::Write,
    types::{Attrs, TYPE_REFS_TEXT},
    updates::encoder::{Encoder, EncoderV1},
};

fn array(txn: &impl ReadTxn, m: &MapRef, key: &str) -> Option<ArrayRef> {
    match m.get(txn, key) {
        Some(Out::YArray(a)) => Some(a),
        _ => None,
    }
}

/// Index in the `columns` array of the first entry equal to `id`.
fn column_index(txn: &impl ReadTxn, cols: &ArrayRef, id: &str) -> Option<u32> {
    cols.iter(txn)
        .position(|v| matches!(v, Out::Any(Any::String(s)) if &*s == id))
        .map(|i| i as u32)
}

fn verbatim(kind: &Kind) -> bool {
    matches!(kind, Kind::Code { .. } | Kind::Math | Kind::Mermaid)
}

/// The break before the block holding byte `at`, and that block's kind.
fn block_at(t: &Table, row: usize, col: usize, at: usize) -> (Option<usize>, Kind) {
    let data = t.data(row, col);
    let found = data.into_iter().flat_map(|d| &d.breaks).rfind(|b| b.0 < at);
    match found {
        Some((offset, kind)) => (Some(*offset), kind.clone()),
        None => (
            None,
            data.and_then(|d| d.kind.clone()).unwrap_or(Kind::Para),
        ),
    }
}

/// The row record and column key holding what a cell shows; `None` when a merged cell covers it.
fn home(
    txn: &mut TransactionMut,
    m: &MapRef,
    t: &Table,
    row: usize,
    col: usize,
) -> Option<(MapRef, Arc<str>)> {
    t.cell(row, col)?;
    if t.anchor(row, col) != (row, col) {
        return None;
    }
    let (order, records) = row_storage(txn, m)?;
    if let Some((id, key)) = t.data(row, col).and_then(|d| d.source.clone()) {
        let Some(Out::YMap(record)) = records.get(txn, &id.to_string()) else {
            return None;
        };
        return Some((record, key));
    }
    let record = match live_rows(txn, &order, &records).get(row) {
        Some(r) => r.2.clone(),
        // Every row was removed at once; typing brings one back.
        None if row == 0 => add_record(txn, &order, &records, &t.columns, None),
        None => return None,
    };
    Some((record, t.columns[col].as_str().into()))
}

fn text_of(txn: &mut TransactionMut, record: &MapRef, col: &str) -> TextRef {
    match record.get(txn, col) {
        Some(Out::YText(x)) => x,
        _ => record.insert(txn, col, TextPrelim::new("")),
    }
}

/// An update creating the empty text at `record[col]`, byte for byte the same on every replica, so
/// that peers typing first in one cell edit one text instead of replacing each other's.
fn text_seed(record: &MapRef, col: &str) -> Option<yrs::Update> {
    let BranchID::Nested(parent) = AsRef::<Branch>::as_ref(record).id() else {
        return None;
    };
    let mut hash = Sha256::new_with_prefix(b"myelin-cell");
    hash.update(parent.client.get().to_le_bytes());
    hash.update(parent.clock.to_le_bytes());
    hash.update(col.as_bytes());
    let client = u64::from_le_bytes(hash.finalize()[..8].try_into().ok()?) >> 11;
    let mut e = EncoderV1::new();
    // One client with one block at clock 0: a `Y.Text` under a key of the parent; no deletions.
    e.write_var(1u32);
    e.write_var(1u32);
    e.write_var(client.max(1));
    e.write_var(0u32);
    e.write_info(BLOCK_ITEM_TYPE_REF_NUMBER | HAS_PARENT_SUB);
    e.write_parent_info(false);
    e.write_left_id(&parent);
    e.write_string(col);
    e.write_type_ref(TYPE_REFS_TEXT);
    e.write_var(0u32);
    Document::decode_update(&e.to_vec()).ok()
}

fn add_record(
    txn: &mut TransactionMut,
    order: &ArrayRef,
    records: &MapRef,
    columns: &[String],
    at: Option<u32>,
) -> MapRef {
    let at = at.unwrap_or_else(|| order.len(txn));
    let id = Id::new();
    let (marker, value) = Marker::new(at, id);
    let record = records.insert(txn, id.to_string(), row_prelim(columns, []));
    record.insert(txn, TOKEN, marker.token_bytes());
    order.insert(txn, at, value);
    record
}

/// Which cells of a new row or column are header cells, copied from its neighbour as the TS editor does. `line` is the insertion index among `len` lines of `across` cells.
fn new_header(
    at: usize,
    len: usize,
    across: usize,
    is_header: impl Fn(usize, usize) -> bool,
) -> Vec<bool> {
    let before = at.saturating_sub(1);
    let from = if (0..across).all(|i| is_header(before, i)) {
        (at > 0 && at < len).then_some(at)
    } else {
        Some(before)
    };
    (0..across)
        .map(|i| from.is_some_and(|line| is_header(line, i)))
        .collect()
}

impl Document {
    /// Creates a cell's missing text ahead of an edit to it, outside undo: undoing the edit must not
    /// take away what a peer typed into the same text.
    fn seed_cell(&mut self, page: BlockId, node: usize, row: usize, col: &str) {
        // Text on show has its shared text, and this runs on every keystroke.
        if let Some(Kind::Table(t)) = self.nodes(page).get(node).map(|n| &n.kind)
            && let Some(ci) = t.columns.iter().position(|c| c == col)
            && t.cell(row, ci).is_some_and(|s| !s.is_empty())
        {
            return;
        }
        self.edit_as(page, UNTRACKED, |txn, v| {
            let Kind::Table(t) = &v.nodes.get(node)?.kind else {
                return None;
            };
            let ci = t.columns.iter().position(|c| c == col)?;
            let m = v.map(txn, node)?;
            // `home` would add a row to a table whose rows are all gone; that is the edit's to do.
            let (order, records) = row_storage(txn, &m)?;
            if live_rows(txn, &order, &records).is_empty() {
                return None;
            }
            let (record, key) = home(txn, &m, t.as_ref(), row, ci)?;
            if record.contains_key(txn, &key) {
                return None;
            }
            txn.apply_update(text_seed(&record, &key)?).ok()?;
            Some(((), Sync::one(node, v.nodes[node].id)))
        });
    }

    /// Runs `f` on the shared text of a cell that has one.
    pub(super) fn edit_cell_text<R>(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        ci: usize,
        f: impl FnOnce(&mut TransactionMut, &TextRef) -> R,
    ) -> Option<R> {
        self.edit_table_node(page, node, |txn, m, t| {
            let (record, key) = home(txn, m, t, row, ci)?;
            let Out::YText(text) = record.get(txn, &key)? else {
                return None;
            };
            Some(f(txn, &text))
        })
    }

    /// The ids of a table's rows as shown, which projected tables leave out.
    pub fn table_row_ids(&self, page: BlockId, node: usize) -> Vec<Id> {
        let ids = || {
            let (layer, _) = self.find_block(page)?;
            let (_, records) = self.node_storage(layer, page)?;
            let txn = self.doc.transact();
            let Out::YMap(m) =
                records.get(&txn, &self.nodes(page).get(node)?.id.to_string())?
            else {
                return None;
            };
            let (order, rows) = row_storage(&txn, &m)?;
            let rows = live_rows(&txn, &order, &rows);
            Some(rows.into_iter().map(|r| r.0).collect())
        };
        ids().unwrap_or_default()
    }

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
            NodeData::new(Kind::Table(Box::new(Table::blank(body_rows, cols)))),
        )
    }

    /// Replaces `range` of a cell's text. `row` 0 is the first row; `col` is a column id.
    pub fn edit_table_cell(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: &str,
        range: Range<usize>,
        with: &str,
    ) -> Option<()> {
        self.seed_cell(page, node, row, col);
        self.edit_table_node(page, node, |txn, m, t| {
            let ci = t.columns.iter().position(|c| c == col)?;
            t.cell(row, ci)?.get(range.clone())?;
            let (record, key) = home(txn, m, t, row, ci)?;
            let with = if verbatim(&block_at(t, row, ci, range.start).1) {
                with.replace(['\r', OBJECT], " ")
            } else {
                with.replace(['\n', '\r', OBJECT], " ")
            };
            let cell = text_of(txn, &record, &key);
            if !range.is_empty() {
                cell.remove_range(txn, range.start as u32, (range.end - range.start) as u32);
            }
            if !with.is_empty() {
                cell.insert(txn, range.start as u32, &with);
            }
            Some(())
        })
    }

    /// Replaces `range` with rich blocks, the first joining the block it lands in; returns the offset after them.
    pub fn replace_table_cell(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: &str,
        range: Range<usize>,
        blocks: &[NodeData],
    ) -> Option<usize> {
        self.seed_cell(page, node, row, col);
        let color = self.node_colors(blocks);
        self.edit_table_node(page, node, |txn, m, t| {
            color.iter().for_each(|c| c.write(txn));
            let ci = t.columns.iter().position(|c| c == col)?;
            let value = t.cell(row, ci)?;
            value.get(range.clone())?;
            let (before, kind) = block_at(t, row, ci, range.start);
            let code = verbatim(&kind);
            let mut blocks: Vec<NodeData> = blocks
                .iter()
                .map(|b| {
                    let mut b = table::sound(b.clone());
                    b.kind = block_kind(&b.kind);
                    b.text = if verbatim(&b.kind) && !code {
                        b.text.replace('\r', " ")
                    } else {
                        b.text.replace(['\n', '\r'], " ")
                    };
                    b
                })
                .collect();
            if code && !blocks.is_empty() {
                let lines: Vec<String> = blocks
                    .iter()
                    .map(|b| b.clone().retarget(&kind).text)
                    .collect();
                blocks = vec![NodeData::plain(kind.clone(), &lines.join("\n"))];
            }
            let (record, key) = home(txn, m, t, row, ci)?;
            let text = text_of(txn, &record, &key);
            let starts = range.start == before.map_or(0, |b| b + 1);
            // As on a page: at a block's start the first pasted block keeps its kind, else it takes this one's.
            let takes = starts
                && blocks.first().is_some_and(|f| {
                    f.kind != kind && (blocks.len() > 1 || f.kind != Kind::Para)
                });
            if !takes
                && !code
                && let Some(first) = blocks.first_mut()
            {
                *first = std::mem::replace(first, NodeData::new(Kind::Para)).retarget(&kind);
            }
            if !range.is_empty() {
                text.remove_range(txn, range.start as u32, (range.end - range.start) as u32);
            }
            if takes && let Some(first) = blocks.first() {
                set_kind_at(txn, &record, &key, &text, before, &first.kind);
            }
            Some(table::write_blocks(txn, &text, range.start, &blocks))
        })
    }

    /// Changes the formula whose object char is at byte `at` of a cell, keeping its marks.
    pub fn set_table_cell_object(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: &str,
        at: usize,
        latex: &str,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            let ci = t.columns.iter().position(|c| c == col)?;
            let content = t.content(row, ci);
            content.objects.iter().find(|(o, _)| *o == at)?;
            let mut end = 0;
            let (_, marks) = content.runs().into_iter().find(|(len, _)| {
                end += len;
                end > at
            })?;
            let (record, key) = home(txn, m, t, row, ci)?;
            let text = text_of(txn, &record, &key);
            crate::node::set_formula(txn, &text, at, latex, &marks);
            Some(())
        })
    }

    /// Changes the kind of the block holding byte `at` of a cell.
    pub fn set_table_cell_kind(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: &str,
        at: usize,
        kind: &Kind,
    ) -> Option<()> {
        self.seed_cell(page, node, row, col);
        self.edit_table_node(page, node, |txn, m, t| {
            let ci = t.columns.iter().position(|c| c == col)?;
            t.cell(row, ci)?.get(..at)?;
            let (before, old) = block_at(t, row, ci, at);
            let mut kind = kind.clone();
            // A block that stays code keeps its identity, whatever the language.
            if let (Kind::Code { id: Some(old), .. }, Kind::Code { id: id @ None, .. }) =
                (old, &mut kind)
            {
                *id = Some(old);
            }
            let (record, key) = home(txn, m, t, row, ci)?;
            let text = text_of(txn, &record, &key);
            set_kind_at(txn, &record, &key, &text, before, &kind);
            Some(())
        })
    }

    /// The id of the code block holding byte `at` of a cell, minted on first need; `None` when it is not code.
    pub fn identify_table_cell_code(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: &str,
        at: usize,
    ) -> Option<Id> {
        let Kind::Table(t) = &self.nodes(page).get(node)?.kind else {
            return None;
        };
        let ci = t.columns.iter().position(|c| c == col)?;
        let Kind::Code { lang, id } = block_at(t, row, ci, at).1 else {
            return None;
        };
        if id.is_some() {
            return id;
        }
        let new = Id::new();
        let kind = Kind::Code {
            lang,
            id: Some(new),
        };
        self.set_table_cell_kind(page, node, row, col, at, &kind)?;
        Some(new)
    }

    /// Starts a new block of `kind` at byte `at` of a cell.
    pub fn split_table_cell(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: &str,
        at: usize,
        kind: &Kind,
    ) -> Option<()> {
        self.seed_cell(page, node, row, col);
        self.edit_table_node(page, node, |txn, m, t| {
            let ci = t.columns.iter().position(|c| c == col)?;
            t.cell(row, ci)?.get(..at)?;
            let (record, key) = home(txn, m, t, row, ci)?;
            let text = text_of(txn, &record, &key);
            text.insert_embed_with_attributes(
                txn,
                at as u32,
                table::break_value(kind),
                Default::default(),
            );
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
        let color = match edit {
            MarkEdit::Color(c) => self.text_colors(c.iter().copied()),
            _ => Vec::new(),
        };
        self.edit_table_node(page, node, |txn, m, t| {
            let ci = t.columns.iter().position(|id| id == col)?;
            t.cell(row, ci)?.get(range.clone())?;
            if range.is_empty() {
                return Some(());
            }
            let end = u32::try_from(range.end).ok()?;
            let (record, key) = home(txn, m, t, row, ci)?;
            let Out::YText(text) = record.get(txn, &key)? else {
                return None;
            };
            color.iter().for_each(|c| c.write(txn));
            crate::node::format_marks(txn, &text, range.start as u32..end, edit, edit.attrs());
            Some(())
        })
    }

    /// Sets or clears the line spacing of `(row, column)` cells.
    pub fn set_table_spacing(
        &mut self,
        page: BlockId,
        node: usize,
        cells: &[(usize, usize)],
        spacing: Option<LineSpacing>,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            for &(row, col) in cells {
                if t.data(row, col).and_then(|d| d.spacing) == spacing {
                    continue;
                }
                let Some((record, col)) = home(txn, m, t, row, col) else {
                    continue;
                };
                match spacing {
                    Some(s) => drop(record.insert(txn, key(&col, "ls"), s.as_str())),
                    None => drop(record.remove(txn, &key(&col, "ls"))),
                }
            }
            Some(())
        })
    }

    /// Sets or clears the stored width in px of a cell, or of one column under a merged cell.
    pub fn set_table_width(
        &mut self,
        page: BlockId,
        node: usize,
        row: usize,
        col: usize,
        px: Option<NonZeroU32>,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            let anchor = t.anchor(row, col);
            let key = key(t.columns.get(col)?, "w");
            // Only a merged cell's first row holds widths.
            let (record, _) =
                home(txn, m, t, anchor.0, anchor.1).filter(|_| anchor.0 == row)?;
            match px {
                Some(px) => drop(record.insert(txn, key, px.get())),
                None => drop(record.remove(txn, &key)),
            }
            Some(())
        })
    }

    /// The pin's `insertCells`: lays `cells` over the table from `(top, left)`, growing it to fit
    /// and splitting the merged cells that cross the edges. One transaction, so linear in cells.
    pub fn paste_table_cells(
        &mut self,
        page: BlockId,
        node: usize,
        (top, left): (usize, usize),
        cells: &Table,
    ) -> Option<()> {
        let pasted: Vec<((usize, usize), PastedCell, Option<LineSpacing>)> = (0..cells
            .row_count())
            .flat_map(|r| (0..cells.columns.len()).map(move |c| (r, c)))
            .filter(|&(r, c)| cells.anchor(r, c) == (r, c))
            .map(|(r, c)| {
                let spacing = cells.data(r, c).and_then(|d| d.spacing);
                ((top + r, left + c), cells.pasted_cell(r, c), spacing)
            })
            .collect();
        let blocks: Vec<NodeData> = pasted.iter().flat_map(|p| p.1.blocks.clone()).collect();
        let color = self.node_colors(&blocks);
        let (bottom, right) = (top + cells.row_count(), left + cells.columns.len());
        self.edit_table_node(page, node, |txn, m, t| {
            let (rows, cols) = (t.row_count(), t.columns.len());
            let (height, width) = (rows.max(bottom), cols.max(right));
            let (order, records) = row_storage(txn, m)?;
            let mut columns = t.columns.clone();
            let mut live = live_rows(txn, &order, &records);
            let ids = array(txn, m, "columns")?;
            for _ in cols..width {
                let id = Id::new().to_string();
                let end = ids.len(txn);
                ids.insert(txn, end, id.as_str());
                for (_, _, record) in &live {
                    record.insert(txn, id.as_str(), TextPrelim::new(""));
                }
                columns.push(id);
            }
            for _ in live.len()..height {
                add_record(txn, &order, &records, &columns, None);
            }
            live = live_rows(txn, &order, &records);
            color.iter().for_each(|c| c.write(txn));

            let shape = Shape {
                rows: &live,
                columns: &columns,
                head: &t.head,
            };
            // New cells are headers where the row's last own cell is one, or below one.
            let is_header = |r: usize, c: usize| {
                let (r, c) = t.anchor(r, c);
                t.is_header(r, c)
            };
            for r in 0..height {
                for c in if r < rows { cols } else { 0 }..width {
                    let header = if r < rows {
                        let last = (0..cols).rev().find(|&c| t.anchor(r, c) == (r, c));
                        last.is_some_and(|c| t.is_header(r, c))
                    } else {
                        c < cols && is_header(rows - 1, c)
                    };
                    let (record, key) = shape.own(r, c)?;
                    shape.header(txn, &record, &key, r, header);
                }
            }

            // Merged cells reaching into the area are cut at its edges, as `isolate*` does.
            for d in t.cells.iter().filter(|d| {
                d.span != [1, 1]
                    && d.row < bottom
                    && top < d.row + d.span[1]
                    && d.column < right
                    && left < d.column + d.span[0]
            }) {
                let header = t.is_header(d.row, d.column);
                let (record, key) = home(txn, m, t, d.row, d.column)?;
                let mut pieces = vec![(d.row, d.column, d.span)];
                for (axis, edge) in [(1, top), (1, bottom), (0, left), (0, right)] {
                    for i in 0..pieces.len() {
                        let (r, c, span) = pieces[i];
                        let at = [c, r][axis];
                        let across = if axis == 1 {
                            left < c + span[0] && c < right
                        } else {
                            top < r + span[1] && r < bottom
                        };
                        if at < edge && edge < at + span[axis] && across {
                            let (mut rest, mut next) = (span, (r, c));
                            pieces[i].2[axis] = edge - at;
                            rest[axis] = at + span[axis] - edge;
                            if axis == 1 {
                                next.0 = edge;
                            } else {
                                next.1 = edge;
                            }
                            pieces.push((next.0, next.1, rest));
                        }
                    }
                }
                shape.span(txn, &record, &key, (d.row, d.column), pieces[0].2);
                let inside = |r, c| (top..bottom).contains(&r) && (left..right).contains(&c);
                if inside(d.row, d.column) {
                    clear_cell(txn, &record, &key);
                }
                for &(r, c, span) in &pieces[1..] {
                    let (record, key) = shape.own(r, c)?;
                    shape.header(txn, &record, &key, r, header);
                    shape.span(txn, &record, &key, (r, c), span);
                    // The column widths go with the columns.
                    for (i, to) in shape.columns.iter().enumerate().skip(c).take(span[0]) {
                        if let Some(px) = t.width(d.row, i) {
                            record.insert(txn, table::key(to, "w"), px);
                        }
                    }
                }
            }

            for r in top..bottom {
                for c in left..right {
                    let (record, key) = shape.own(r, c)?;
                    clear_cell(txn, &record, &key);
                    shape.span(txn, &record, &key, (r, c), [1, 1]);
                }
            }
            for ((r, c), cell, spacing) in &pasted {
                let (record, key) = shape.own(*r, *c)?;
                let blocks: Vec<NodeData> = cell
                    .blocks
                    .iter()
                    .map(|b| table::sound(b.clone()))
                    .collect();
                if let Some(first) = blocks.first()
                    && block_kind(&first.kind) != Kind::Para
                {
                    record.insert(txn, table::key(&key, "k"), table::kind_value(&first.kind));
                }
                let text = text_of(txn, &record, &key);
                table::write_blocks(txn, &text, 0, &blocks);
                if let Some(s) = spacing {
                    record.insert(txn, table::key(&key, "ls"), s.as_str());
                }
                shape.header(txn, &record, &key, *r, cell.header);
                shape.span(txn, &record, &key, (*r, *c), cell.span);
                for (i, &px) in cell.widths.iter().enumerate().filter(|w| *w.1 > 0) {
                    record.insert(txn, table::key(&shape.columns[c + i], "w"), px);
                }
            }
            Some(())
        })?;

        let Kind::Table(t) = &self.nodes(page).get(node)?.kind else {
            return None;
        };
        let mut shared = t.clone();
        shared.share_widths();
        if shared.widths != t.widths {
            let had: HashSet<_> = t.widths.iter().copied().collect();
            let columns = shared.columns.clone();
            self.edit_table_node(page, node, |txn, m, t| {
                let (order, records) = row_storage(txn, m)?;
                let live = live_rows(txn, &order, &records);
                for &(r, c, px) in shared.widths.iter().filter(|w| !had.contains(w)) {
                    // Only a merged cell's first row holds widths.
                    let (row, _) = t.anchor(r, c);
                    if row == r {
                        live.get(r)?.2.insert(txn, key(&columns[c], "w"), px);
                    }
                }
                Some(())
            });
        }
        Some(())
    }

    /// Empties `(row, column)` cells.
    pub fn clear_table_cells(
        &mut self,
        page: BlockId,
        node: usize,
        cells: &[(usize, usize)],
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            for &(row, col) in cells {
                let Some((record, col)) = home(txn, m, t, row, col) else {
                    continue;
                };
                if let Some(Out::YText(text)) = record.get(txn, &col) {
                    let len = text.len(txn);
                    if len > 0 {
                        text.remove_range(txn, 0, len);
                    }
                }
                for field in ["k", "ls"] {
                    record.remove(txn, &key(&col, field));
                }
            }
            Some(())
        })
    }

    /// Relative column widths, one per column.
    pub fn set_table_ratios(
        &mut self,
        page: BlockId,
        node: usize,
        ratios: &[f64],
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            (ratios.len() == t.columns.len() && ratios.iter().all(|w| w.is_finite() && *w > 0.))
                .then(|| table::set_ratios(txn, m, &t.columns, ratios))
        })
    }

    /// Inserts an empty row at row `at`.
    pub fn table_add_row(&mut self, page: BlockId, node: usize, at: usize) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            let (order, records) = row_storage(txn, m)?;
            let at = at.min(t.row_count());
            let header = new_header(at, t.row_count(), t.columns.len(), |r, c| {
                let (r, c) = t.anchor(r, c);
                t.is_header(r, c)
            });
            let next = live_rows(txn, &order, &records).get(at).and_then(|r| r.1);
            let record = add_record(txn, &order, &records, &t.columns, next);
            if !header.is_empty() && header.iter().all(|h| *h) {
                record.insert(txn, HEAD, true);
            } else {
                for (col, _) in t.columns.iter().zip(header).filter(|(_, h)| *h) {
                    record.insert(txn, key(col, "h"), true);
                }
            }
            Some(())
        })
    }

    /// Removes row `row`; the last one cannot be removed.
    pub fn table_remove_row(&mut self, page: BlockId, node: usize, row: usize) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, _| {
            let (order, records) = row_storage(txn, m)?;
            let rows = live_rows(txn, &order, &records);
            let (id, _, record) = rows.get(row).filter(|_| rows.len() > 1)?;
            let others: HashSet<String> = rows
                .iter()
                .filter(|r| r.0 != *id)
                .map(|r| r.0.to_string())
                .collect();
            // A merged cell reaching other rows keeps its content here, where peers may still be typing.
            let merged = record.iter(txn).any(|(k, v)| {
                k.ends_with(":rows")
                    && matches!(v, Out::Any(Any::Array(ids)) if ids.iter().any(
                        |v| matches!(v, Any::String(s) if others.contains(&**s))
                    ))
            });
            remove_markers(txn, &order, &[*id]);
            if merged {
                record.insert(txn, GONE, true);
            } else {
                records.remove(txn, &id.to_string());
            }
            Some(())
        })
    }

    /// Merged cells cannot be moved apart, so a row inside one stays.
    pub fn table_move_row(
        &mut self,
        page: BlockId,
        node: usize,
        from: usize,
        to: usize,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            (!crosses(t, 1, from) && !crosses(t, 1, to)).then_some(())?;
            let (order, records) = row_storage(txn, m)?;
            let current = live_rows(txn, &order, &records);
            let (id, _, record) = current.get(from)?;
            (to < current.len()).then_some(())?;
            if from == to {
                return Some(());
            }
            remove_markers(txn, &order, &[*id]);
            let at = live_rows(txn, &order, &records)
                .into_iter()
                .filter(|row| row.0 != *id)
                .nth(to)
                .and_then(|row| row.1)
                .unwrap_or_else(|| order.len(txn));
            let (marker, value) = Marker::new(at, *id);
            record.insert(txn, TOKEN, marker.token_bytes());
            order.insert(txn, at, value);
            Some(())
        })
    }

    /// Inserts an empty column at position `at`; returns its id.
    pub fn table_add_col(&mut self, page: BlockId, node: usize, at: usize) -> Option<String> {
        let cid = Id::new().to_string();
        self.edit_table_node(page, node, |txn, m, t| {
            let cols = array(txn, m, "columns")?;
            let at = at.min(t.columns.len());
            let header = new_header(at, t.columns.len(), t.row_count(), |c, r| {
                let (r, c) = t.anchor(r, c);
                t.is_header(r, c)
            });
            let index = match t.columns.get(at) {
                Some(c) => column_index(txn, &cols, c)?,
                None => cols.len(txn),
            };
            cols.insert(txn, index, cid.as_str());
            let (order, records) = row_storage(txn, m)?;
            let rows = live_rows(txn, &order, &records);
            for (r, (_, _, record)) in rows.into_iter().enumerate() {
                record.insert(txn, cid.as_str(), TextPrelim::new(""));
                let on = header.get(r).copied().unwrap_or(false);
                if on != t.head.binary_search(&r).is_ok() {
                    record.insert(txn, key(&cid, "h"), on);
                }
            }
            Some(cid.clone())
        })
    }

    // shortcut: cells of a removed column stay in the shared maps (a merged cell may still show one); compact them when documents get large.
    /// Removes a column; the last one cannot be removed.
    pub fn table_remove_col(&mut self, page: BlockId, node: usize, col: &str) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            (t.columns.len() > 1 && t.columns.iter().any(|c| c == col)).then_some(())?;
            let cols = array(txn, m, "columns")?;
            remove_column(txn, &cols, col);
            Some(())
        })
    }

    /// Merged cells cannot be moved apart, so a column inside one stays.
    pub fn table_move_col(
        &mut self,
        page: BlockId,
        node: usize,
        col: &str,
        to: usize,
    ) -> Option<()> {
        self.edit_table_node(page, node, |txn, m, t| {
            let from = t.columns.iter().position(|c| c == col)?;
            (to < t.columns.len() && !crosses(t, 0, from) && !crosses(t, 0, to))
                .then_some(())?;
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
            let key = format!("{}{col}", table::ALIGN);
            if align == Align::None {
                m.remove(txn, &key);
            } else {
                m.insert(txn, key, align.name());
            }
            Some(())
        })
    }
}

/// Whether column (`axis` 0) or row (`axis` 1) `at` lies in a cell merged along that axis.
fn crosses(t: &Table, axis: usize, at: usize) -> bool {
    t.cells.iter().any(|d| {
        let start = [d.column, d.row][axis];
        d.span[axis] > 1 && (start..start + d.span[axis]).contains(&at)
    })
}

/// The row records and columns a paste writes cells into.
struct Shape<'a> {
    rows: &'a [(Id, Option<u32>, MapRef)],
    columns: &'a [String],
    head: &'a [usize],
}

impl Shape<'_> {
    fn own(&self, row: usize, col: usize) -> Option<(MapRef, Arc<str>)> {
        let record = self.rows.get(row)?.2.clone();
        Some((record, self.columns.get(col)?.as_str().into()))
    }

    fn header(
        &self,
        txn: &mut TransactionMut,
        record: &MapRef,
        col: &str,
        row: usize,
        on: bool,
    ) {
        if on == self.head.binary_search(&row).is_ok() {
            record.remove(txn, &key(col, "h"));
        } else {
            record.insert(txn, key(col, "h"), on);
        }
    }

    fn span(
        &self,
        txn: &mut TransactionMut,
        record: &MapRef,
        col: &str,
        (row, column): (usize, usize),
        [width, height]: [usize; 2],
    ) {
        let cols: Vec<Any> = self
            .columns
            .iter()
            .skip(column + 1)
            .take(width.saturating_sub(1))
            .map(|c| Any::from(c.as_str()))
            .collect();
        let rows: Vec<Any> = self
            .rows
            .iter()
            .skip(row + 1)
            .take(height.saturating_sub(1))
            .map(|r| Any::from(r.0.to_string()))
            .collect();
        for (field, members) in [("cols", cols), ("rows", rows)] {
            if members.is_empty() {
                record.remove(txn, &key(col, field));
            } else {
                record.insert(txn, key(col, field), Any::from(members));
            }
        }
    }
}

/// Empties a cell's text and everything stored beside it but its spans.
fn clear_cell(txn: &mut TransactionMut, record: &MapRef, col: &str) {
    if let Some(Out::YText(text)) = record.get(txn, col) {
        let len = text.len(txn);
        if len > 0 {
            text.remove_range(txn, 0, len);
        }
    }
    for field in ["k", "ls", "h", "w"] {
        record.remove(txn, &key(col, field));
    }
}

fn set_kind_at(
    txn: &mut TransactionMut,
    record: &MapRef,
    col: &str,
    text: &TextRef,
    before: Option<usize>,
    kind: &Kind,
) {
    let kind = block_kind(kind);
    match before {
        Some(at) => {
            let embed = table::embed_at(txn, text, at);
            if let Some(change) = embed.and_then(|e| table::change_key(&e)) {
                let attrs = Attrs::from([(change.into(), table::kind_value(&kind))]);
                text.format(txn, at as u32, 1, attrs);
            }
        }
        None if kind == Kind::Para => drop(record.remove(txn, &key(col, "k"))),
        None => drop(record.insert(txn, key(col, "k"), table::kind_value(&kind))),
    }
}

/// Concurrent moves of one column leave several entries; all of them must go.
fn remove_column(txn: &mut TransactionMut, cols: &ArrayRef, id: &str) {
    while let Some(at) = column_index(txn, cols, id) {
        cols.remove(txn, at);
    }
}
