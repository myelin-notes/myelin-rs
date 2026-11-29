use super::*;
use yrs::TextPrelim;
use crate::table::{Align, Seg, Table, embed_at, prelim, read_table, row_prelim, set_align, split_gfm};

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
    cols.iter(txn).position(|v| matches!(v, Out::Any(Any::String(s)) if &*s == id)).map(|i| i as u32)
}

impl Document {
    fn new_ids(&mut self, n: usize) -> Vec<String> {
        (0..n).map(|_| self.new_id().to_string()).collect()
    }

    /// Replaces `range` with text and tables in one undoable step; returns the length of what was inserted, an embed being one byte.
    fn splice(&mut self, id: BlockId, range: Range<usize>, segs: Vec<Seg>) -> Option<usize> {
        let (layer, text) = self.page_text(id)?;
        let Some((_, Block { kind: BlockKind::Page(page), .. })) = self.find_block(id) else { return None };
        page.text.get(range.clone())?;
        let total = page.text.len();
        let ids: Vec<_> = segs.iter().map(|s| if let Seg::Table(t) = s { self.new_ids(t.columns.len().max(1)) } else { Vec::new() }).collect();
        let len: usize = segs.iter().map(|s| if let Seg::Text(t) = s { t.len() } else { 1 }).sum();
        u32::try_from(total + len).ok()?;
        self.undoable(id, &text);
        let mut txn = self.doc.transact_mut();
        if !range.is_empty() {
            text.remove_range(&mut txn, range.start as u32, (range.end - range.start) as u32);
        }
        let mut at = range.start as u32;
        for (s, ids) in segs.into_iter().zip(ids) {
            match s {
                Seg::Text(t) => {
                    let t = t.replace(EMBED, " ");
                    text.insert(&mut txn, at, &t);
                    at += t.len() as u32;
                }
                Seg::Table(t) => {
                    text.insert_embed(&mut txn, at, prelim(&t, &ids));
                    at += 1;
                }
            }
        }
        drop(txn);
        self.refresh_page(layer, id, &text);
        Some(len)
    }

    /// Replaces `range` with `md`, its GFM tables becoming embeds; returns the length inserted in the new text.
    pub fn paste_page_markdown(&mut self, id: BlockId, range: Range<usize>, md: &str) -> Option<usize> {
        let mut segs = split_gfm(md);
        if let (Some(Seg::Table(_)), Some((_, Block { kind: BlockKind::Page(p), .. }))) = (segs.last(), self.find_block(id))
            && !p.text.get(range.end..)?.starts_with('\n')
        {
            segs.push(Seg::Text("\n"));
        }
        self.splice(id, range, segs)
    }

    /// Replaces `range` with an empty table of `body_rows` rows below the header, on its own line; returns the embed's offset.
    pub fn insert_page_table(&mut self, id: BlockId, range: Range<usize>, body_rows: usize, cols: usize) -> Option<usize> {
        let Some((_, Block { kind: BlockKind::Page(p), .. })) = self.find_block(id) else { return None };
        let before = &p.text.get(..range.start)?;
        let pre = if before.is_empty() || !before.ends_with('\n') { "\n" } else { "" };
        let post = if p.text.get(range.end..)?.starts_with('\n') { "" } else { "\n" };
        let cols = cols.max(1);
        let t = Table { columns: vec![String::new(); cols], align: vec![Align::None; cols], header: vec![String::new(); cols], rows: vec![vec![String::new(); cols]; body_rows] };
        let at = range.start + pre.len();
        self.splice(id, range, vec![Seg::Text(pre), Seg::Table(t), Seg::Text(post)])?;
        Some(at)
    }

    /// Runs `f` on the `n`th table's shared map in one transaction; it must check before writing, since a `None` still commits what it wrote.
    fn edit_table<R>(&mut self, id: BlockId, n: usize, f: impl FnOnce(&mut TransactionMut, &MapRef, &Table) -> Option<R>) -> Option<R> {
        let (layer, text) = self.page_text(id)?;
        self.undoable(id, &text);
        let mut txn = self.doc.transact_mut();
        let m = embed_at(&txn, &text, n)?;
        let before = read_table(&txn, &m);
        let r = f(&mut txn, &m, &before);
        let after = read_table(&txn, &m);
        drop(txn);
        let slot = self.page_mut(layer, id)?.tables.get_mut(n)?;
        if *slot != after {
            *slot = after;
            self.blocks_rev += 1;
        }
        r
    }

    /// Replaces `range` of a cell's text. `row` 0 is the header; `col` is a column id.
    pub fn edit_table_cell(&mut self, id: BlockId, n: usize, row: usize, col: &str, range: Range<usize>, with: &str) -> Option<()> {
        let with = with.replace(['\n', '\r', EMBED], " ");
        self.edit_table(id, n, |txn, m, t| {
            let ci = t.columns.iter().position(|c| c == col)?;
            t.cell(row, ci)?.get(range.clone())?;
            let holder = if row == 0 {
                map(txn, m, "header").unwrap_or_else(|| m.insert(txn, "header", MapPrelim::default()))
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
    pub fn table_add_row(&mut self, id: BlockId, n: usize, at: usize) -> Option<()> {
        self.edit_table(id, n, |txn, m, t| {
            let rows = array(txn, m, "rows")?;
            let at = u32::try_from(at.min(t.rows.len())).ok()?;
            rows.insert(txn, at, row_prelim(&t.columns, []));
            Some(())
        })
    }

    /// Removes body row `row` (0 is the first below the header).
    pub fn table_remove_row(&mut self, id: BlockId, n: usize, row: usize) -> Option<()> {
        self.edit_table(id, n, |txn, m, t| {
            (row < t.rows.len()).then_some(())?;
            array(txn, m, "rows")?.remove(txn, row as u32);
            Some(())
        })
    }

    // shortcut: a moved row is recreated, so edits to its cells made concurrently with the move are lost; upgrade with a yrs move when it lands.
    pub fn table_move_row(&mut self, id: BlockId, n: usize, from: usize, to: usize) -> Option<()> {
        self.edit_table(id, n, |txn, m, t| {
            let row = t.rows.get(from)?;
            (to < t.rows.len()).then_some(())?;
            let rows = array(txn, m, "rows")?;
            rows.remove(txn, from as u32);
            rows.insert(txn, to as u32, row_prelim(&t.columns, row.iter().map(String::as_str)));
            Some(())
        })
    }

    /// Inserts an empty column at position `at`; returns its id.
    pub fn table_add_col(&mut self, id: BlockId, n: usize, at: usize) -> Option<String> {
        let cid = self.new_id().to_string();
        self.edit_table(id, n, |txn, m, t| {
            let cols = array(txn, m, "columns")?;
            let at = match t.columns.get(at) {
                Some(c) => column_index(txn, &cols, c)?,
                None => cols.len(txn),
            };
            cols.insert(txn, at, cid.as_str());
            let empty = || TextPrelim::new("");
            map(txn, m, "header").unwrap_or_else(|| m.insert(txn, "header", MapPrelim::default())).insert(txn, cid.as_str(), empty());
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
    pub fn table_remove_col(&mut self, id: BlockId, n: usize, col: &str) -> Option<()> {
        self.edit_table(id, n, |txn, m, t| {
            (t.columns.len() > 1 && t.columns.iter().any(|c| c == col)).then_some(())?;
            let cols = array(txn, m, "columns")?;
            cols.remove(txn, column_index(txn, &cols, col)?);
            Some(())
        })
    }

    pub fn table_move_col(&mut self, id: BlockId, n: usize, col: &str, to: usize) -> Option<()> {
        self.edit_table(id, n, |txn, m, t| {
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

    pub fn table_set_align(&mut self, id: BlockId, n: usize, col: &str, align: Align) -> Option<()> {
        self.edit_table(id, n, |txn, m, t| {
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
