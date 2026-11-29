use std::ops::Range;

use myelin_core::{
    block::{BlockId, BlockKind, Page},
    doc::Document,
};

use super::{
    layout::{CellRef, Laid},
    markdown::{Role, parse},
};

/// Where a match is: a source range of a page, a range in a table cell's own text, or a whole text block.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum At {
    Text(Range<usize>),
    Cell { cell: CellRef, range: Range<usize> },
    Block,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Found {
    pub block: BlockId,
    pub at: At,
}

impl At {
    /// Per-line rectangles (band, [x, y, w, h]) in frame coordinates.
    pub fn rects(&self, laid: &Laid) -> Vec<(u32, [f32; 4])> {
        match self {
            At::Text(r) => laid.rects(r.clone()),
            At::Cell { cell, range } => laid.cell_rects(*cell, range.clone()),
            At::Block => Vec::new(),
        }
    }
}

/// Byte ranges of `needle` (already lowercase) in `hay`, ignoring case; lowercasing may change lengths, so offsets are mapped back.
pub fn find_ci(hay: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut low = String::with_capacity(hay.len());
    let mut from = Vec::with_capacity(hay.len());
    for (i, c) in hay.char_indices() {
        let before = low.len();
        low.extend(c.to_lowercase());
        from.resize(from.len() + low.len() - before, i);
    }
    let (mut out, mut at) = (Vec::new(), 0);
    while let Some(p) = low[at..].find(needle) {
        let (s, e) = (at + p, at + p + needle.len());
        let last = from[e - 1];
        out.push(from[s]..last + hay[last..].chars().next().map_or(0, char::len_utf8));
        at = e;
    }
    out
}

/// Matches in what a page shows (rendered text and table cells, in reading order), mapped back to source ranges; syntax characters never match, and a match spans inline marks.
pub fn find_in(page: &Page, needle: &str) -> Vec<At> {
    let mut out = Vec::new();
    for p in parse(&page.text) {
        match p.role {
            Role::Table(n) => {
                let Some(t) = page.tables.get(n) else { continue };
                for row in 0..t.row_count() {
                    for col in 0..t.columns.len() {
                        let text = t.cell(row, col).unwrap_or_default();
                        out.extend(find_ci(text, needle).into_iter().map(|range| At::Cell { cell: CellRef { table: n, row, col }, range }));
                    }
                }
            }
            Role::Break | Role::Rule => {}
            _ => out.extend(find_ci(&p.text, needle).into_iter().map(|r| At::Text(p.source_at(r.start)..p.source_at(r.end)))),
        }
    }
    out
}

/// Every match on the canvas in layer and block order; hidden layers are skipped. A text block counts once.
pub fn find_all(doc: &Document, query: &str) -> Vec<Found> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for l in doc.layers().iter().filter(|l| l.visible) {
        for b in doc.blocks(l.id) {
            match &b.kind {
                BlockKind::Page(p) => out.extend(find_in(p, &needle).into_iter().map(|at| Found { block: b.id, at })),
                BlockKind::Text { text, .. } if !find_ci(text, &needle).is_empty() => out.push(Found { block: b.id, at: At::Block }),
                _ => {}
            }
        }
    }
    out
}

/// The find bar's logic: a query, its matches and the current one.
#[derive(Default)]
pub struct Find {
    pub open: bool,
    pub query: String,
    pub hits: Vec<Found>,
    pub cur: usize,
    /// Bumped whenever `hits` or `cur` change, so painted highlights know when to rebuild.
    pub version: u64,
    /// The camera still has to move to the current hit.
    pub jump: bool,
    pub blocks_rev: u64,
}

impl Find {
    /// Recomputes the matches when the query or the document changed; the current match stays at its place in the list, or at the first one for a new query.
    pub fn update(&mut self, doc: &Document, query: &str) {
        let changed = query != self.query;
        if !self.open || (!changed && doc.blocks_rev() == self.blocks_rev) {
            return;
        }
        self.blocks_rev = doc.blocks_rev();
        let keep = self.hits.get(self.cur).cloned();
        self.query = query.to_owned();
        self.hits = find_all(doc, query);
        self.cur = if changed { 0 } else { keep.and_then(|k| self.hits.iter().position(|h| *h == k)).unwrap_or(self.cur.min(self.hits.len().saturating_sub(1))) };
        self.version += 1;
        self.jump = changed && !self.hits.is_empty();
    }

    pub fn step(&mut self, back: bool) {
        let n = self.hits.len();
        if n == 0 {
            return;
        }
        self.cur = if back { (self.cur + n - 1) % n } else { (self.cur + 1) % n };
        (self.version, self.jump) = (self.version + 1, true);
    }

    pub fn close(&mut self) {
        *self = Self { version: self.version + 1, ..Self::default() };
    }

    pub fn current(&self) -> Option<&Found> {
        self.hits.get(self.cur)
    }
}
