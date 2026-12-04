use std::{cell::RefCell, ops::Range, sync::Arc};

mod cell;

use myelin_core::{
    block::{BlockId, BlockKind, Page},
    doc::{Anchor, Document},
    table::Table,
};

use super::{
    caret::Hit,
    highlight,
    keys::{self, Change, Mark, diff},
    layout::Laid,
    markdown::{NestKind, Nested, nested_at},
    slash,
    syntax::row_at,
    widget::figure_markdown,
};

pub use cell::{CellAt, CellSel, TableCmd};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    WordLeft,
    WordRight,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Grapheme,
    Word,
    Line,
}

pub fn text(doc: &Document, id: BlockId) -> Option<&str> {
    match &doc.find_block(id)?.1.kind {
        BlockKind::Page(p) => Some(&p.text),
        _ => None,
    }
}

pub fn page(doc: &Document, id: BlockId) -> Option<&Page> {
    match &doc.find_block(id)?.1.kind {
        BlockKind::Page(p) => Some(p),
        _ => None,
    }
}

pub fn utf16_to_utf8(s: &str, u: usize) -> usize {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n >= u {
            return i;
        }
        n += c.len_utf16();
    }
    s.len()
}

pub fn utf8_to_utf16(s: &str, at: usize) -> usize {
    s[..at.min(s.len())].chars().map(char::len_utf16).sum()
}

/// The run of non-blank lines around `at`.
pub fn block_at(t: &str, at: usize) -> Range<usize> {
    let blank = |r: &Range<usize>| t[r.clone()].trim().is_empty();
    let line = keys::line_range(t, at);
    if blank(&line) {
        return line;
    }
    let mut start = line.start;
    while start > 0 {
        let prev = keys::line_range(t, start - 1);
        if blank(&prev) {
            break;
        }
        start = prev.start;
    }
    let mut end = line.end;
    while end < t.len() {
        let next = keys::line_range(t, end + 1);
        if blank(&next) {
            break;
        }
        end = next.end;
    }
    start..end
}

fn clamp(s: &str, mut at: usize) -> usize {
    at = at.min(s.len());
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// A code block's language menu: the source offset of the block's opening fence, and the row picked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LangMenu {
    pub at: usize,
    pub pick: usize,
}

/// A page's editing state: the selection as source byte offsets, kept in step with other people's edits through yrs anchors.
pub struct PageEdit {
    pub id: BlockId,
    pub anchor: usize,
    pub head: usize,
    /// The caret sits at the end of a wrapped line rather than the start of the next one.
    pub end: bool,
    goal: Option<f32>,
    pub marked: Option<Range<usize>>,
    /// The layout last drawn, which pointer and vertical movement read.
    pub laid: Option<Arc<Laid>>,
    /// Vertical distance of a page-up or page-down.
    pub page_h: f32,
    pub slash_pick: usize,
    /// Slash menu dismissed with escape, at this slash.
    slash_off: Option<usize>,
    /// What a double or triple click selected: dragging grows by the same unit (is a block).
    unit: Option<(Range<usize>, bool)>,
    anchors: Option<(Anchor, Anchor)>,
    /// The open language menu of a code block, which closes with any change of the text or the selection.
    pub lang_menu: Option<LangMenu>,
    seen: String,
    seen_tables: Vec<Table>,
    /// The caret is in a table cell; the page selection then sits on the table's embed.
    pub cell: Option<CellSel>,
    /// `nested` for the text and selection as they are, which the popover asks every frame; any change of either clears it.
    memo: RefCell<Option<Option<Nested>>>,
}

impl PageEdit {
    pub fn new(doc: &Document, id: BlockId, at: Option<usize>) -> Self {
        let t = text(doc, id).unwrap_or_default();
        let at = at.map_or(t.len(), |a| clamp(t, a));
        let mut e = Self { id, anchor: at, head: at, end: false, goal: None, marked: None, laid: None, page_h: 800.0, slash_pick: 0, slash_off: None, unit: None, anchors: None, lang_menu: None, seen: t.to_owned(), seen_tables: Vec::new(), cell: None, memo: RefCell::new(None) };
        e.snapshot(doc);
        e.reanchor(doc);
        e
    }

    pub fn text<'a>(&self, doc: &'a Document) -> &'a str {
        text(doc, self.id).unwrap_or_default()
    }

    pub fn sel(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    /// Anchors the selection to the text, after settling a collapsed caret out of a block's hidden prefix; every way of setting the selection ends here, and closes the language menu.
    fn reanchor(&mut self, doc: &Document) {
        self.lang_menu = None;
        *self.memo.get_mut() = None;
        if self.anchor == self.head {
            let at = keys::settle(self.text(doc), Some(self.head), self.head, true);
            (self.anchor, self.head) = (at, at);
        }
        self.anchors = doc.page_anchor(self.id, self.anchor, true).zip(doc.page_anchor(self.id, self.head, true));
    }

    /// Follows edits made since the last call by anyone else (or undo): the selection keeps its place in the text.
    pub fn sync(&mut self, doc: &Document) {
        let Some(p) = page(doc, self.id) else { return };
        let t = &p.text;
        let text_moved = *t != self.seen;
        if !text_moved && p.tables == self.seen_tables {
            return;
        }
        if text_moved {
            if let Some((a, h)) = &self.anchors {
                let (a, h) = (doc.page_resolve(self.id, a), doc.page_resolve(self.id, h));
                (self.anchor, self.head) = (clamp(t, a.unwrap_or(self.anchor)), clamp(t, h.unwrap_or(self.head)));
            }
            self.seen.clone_from(t);
        }
        self.seen_tables.clone_from(&p.tables);
        if let Some(c) = &mut self.cell {
            c.off = self.head;
        }
        self.fix_cell(doc);
        (self.marked, self.goal) = (None, None);
        if text_moved {
            self.reanchor(doc);
        }
    }

    fn snapshot(&mut self, doc: &Document) {
        if let Some(p) = page(doc, self.id) {
            self.seen.clone_from(&p.text);
            self.seen_tables.clone_from(&p.tables);
        }
    }

    fn set(&mut self, doc: &mut Document, anchor: usize, head: usize, vertical: bool, end: bool) {
        let t = self.text(doc);
        (self.anchor, self.head) = (clamp(t, anchor), clamp(t, head));
        (self.end, self.slash_pick) = (end, 0);
        if !vertical {
            self.goal = None;
        }
        self.reanchor(doc);
        doc.page_undo_boundary(self.id);
    }

    pub fn select(&mut self, doc: &mut Document, anchor: usize, head: usize) {
        self.set(doc, anchor, head, false, false);
    }

    /// Applies `c`; a `group` change (typing) joins the previous undo step, anything else is its own.
    pub fn apply(&mut self, doc: &mut Document, c: Change, group: bool) {
        if !group {
            doc.page_undo_boundary(self.id);
        }
        let edits: Vec<_> = c.edits.iter().map(|(r, s)| (r.clone(), s.as_str())).collect();
        doc.edit_page_texts(self.id, &edits);
        if !group {
            doc.page_undo_boundary(self.id);
        }
        self.snapshot(doc);
        (self.anchor, self.head) = (clamp(&self.seen, c.sel.0), clamp(&self.seen, c.sel.1));
        (self.end, self.goal, self.marked, self.slash_pick) = (false, None, None, 0);
        if slash::find(&self.seen, self.head).map(|a| a.range.start) != self.slash_off {
            self.slash_off = None;
        }
        self.reanchor(doc);
    }

    /// Typed or IME-committed text over `range` (default the composition, else the selection).
    pub fn insert(&mut self, doc: &mut Document, range: Option<Range<usize>>, with: &str) {
        if self.cell.is_some() {
            let r = range.unwrap_or_else(|| self.marked.clone().unwrap_or_else(|| self.cell_sel()));
            return self.cell_replace(doc, r, with, true);
        }
        let typed = range.is_none() && self.marked.is_none() && self.sel().is_empty() && with == " ";
        let r = range.unwrap_or_else(|| self.marked.clone().unwrap_or_else(|| self.sel()));
        self.insert_text(doc, r, with, true);
        // The conversion joins the typed space's undo step, so undo never leaves a half-converted line.
        if typed && let Some(c) = keys::autoformat(self.text(doc), self.head) {
            self.apply(doc, c, true);
        }
    }

    /// Replaces `r` with `with` and puts the caret after it; a code block with no line for its body gets one first.
    fn insert_text(&mut self, doc: &mut Document, r: Range<usize>, with: &str, group: bool) {
        let at = r.start + with.len();
        let text = if keys::bare_body(self.text(doc), r.start) { format!("{with}\n") } else { with.to_owned() };
        self.apply(doc, Change::replace(r, text, (at, at)), group);
    }

    /// IME composition: `with` replaces `range` and stays marked; `sel` is relative to it.
    pub fn mark(&mut self, doc: &mut Document, range: Option<Range<usize>>, with: &str, sel: Option<Range<usize>>) {
        let r = range.unwrap_or_else(|| self.marked.clone().unwrap_or_else(|| if self.cell.is_some() { self.cell_sel() } else { self.sel() }));
        let start = r.start;
        let s = sel.unwrap_or(with.len()..with.len());
        if self.cell.is_some() {
            self.cell_replace(doc, r, with, true);
            if let Some(c) = &mut self.cell {
                (c.anchor, c.head) = (start + s.start, start + s.end);
            }
            self.marked = (!with.is_empty()).then(|| start..start + with.len());
            return;
        }
        self.apply(doc, Change::replace(r, with, (start + s.start, start + s.end)), true);
        self.marked = (!with.is_empty()).then(|| start..start + with.len());
    }

    pub fn move_to(&mut self, doc: &mut Document, dir: Dir, extend: bool) {
        if self.cell.is_some() && self.move_cell(doc, dir, extend) {
            return;
        }
        let t = self.text(doc).to_owned();
        let sel = self.sel();
        let collapse = !extend && !sel.is_empty();
        let (mut vertical, mut end) = (false, false);
        let at = |h: Hit, end: &mut bool| {
            *end = h.end;
            h.off
        };
        let head = match dir {
            Dir::Left if collapse => sel.start,
            Dir::Right if collapse => sel.end,
            Dir::Left => keys::prev_grapheme(&t, self.head),
            Dir::Right => keys::next_grapheme(&t, self.head),
            Dir::WordLeft => keys::prev_word(&t, self.head),
            Dir::WordRight => keys::next_word(&t, self.head),
            Dir::DocStart => 0,
            Dir::DocEnd => t.len(),
            Dir::LineStart | Dir::LineEnd => {
                let Some(laid) = self.laid.as_deref() else { return };
                let Some(i) = laid.line_for(self.head, self.end) else { return };
                let line = &laid.lines[i];
                end = dir == Dir::LineEnd && laid.lines.get(i + 1).is_some_and(|n| n.src.start == line.src.end);
                if dir == Dir::LineStart { line.src.start } else { line.src.end }
            }
            Dir::Up | Dir::Down | Dir::PageUp | Dir::PageDown => {
                let Some(laid) = self.laid.clone() else { return };
                let Some(c) = laid.caret(self.head, self.end) else { return };
                let goal = *self.goal.get_or_insert(c.x);
                vertical = true;
                let up = matches!(dir, Dir::Up | Dir::PageUp);
                if matches!(dir, Dir::Up | Dir::Down)
                    && !extend
                    && let Some(n) = laid.table_beyond(c.line, up)
                    && let Some(off) = page(doc, self.id).and_then(|p| p.table_offset(n))
                {
                    let rows = page(doc, self.id).and_then(|p| p.tables.get(n)).map_or(1, Table::row_count);
                    if self.enter_cell(doc, off, if up { rows - 1 } else { 0 }, laid.col_at(n, goal), CellAt::Start) {
                        self.goal = Some(goal);
                        return;
                    }
                }
                if matches!(dir, Dir::Up | Dir::Down) {
                    match (up, c.line) {
                        (true, 0) => 0,
                        (false, n) if n + 1 == laid.lines.len() => t.len(),
                        (true, n) => at(laid.enter_in(n - 1, goal), &mut end),
                        (false, n) => at(laid.enter_in(n + 1, goal), &mut end),
                    }
                } else {
                    let dy = if up { -self.page_h } else { self.page_h };
                    at(laid.hit([goal, c.y + c.h / 2.0 + dy]), &mut end)
                }
            }
        };
        // The target is settled in the page the caret sees, then again in the one it will see from there.
        let forward = collapse || head > self.head;
        let settled = keys::settle(&t, Some(self.head), head, forward);
        let settled = keys::settle(&t, Some(settled), settled, forward);
        end &= settled == head;
        let head = settled;
        if !extend && !vertical && head != self.head && self.land(doc, head, head > self.head) {
            return;
        }
        self.set(doc, if extend { self.anchor } else { head }, head, vertical, end);
    }

    /// The whole page, or the body of the code block the caret is in.
    pub fn select_all(&mut self, doc: &mut Document) {
        self.cell = None;
        let t = self.text(doc);
        let r = keys::block_body(t, self.head).unwrap_or(0..t.len());
        self.select(doc, r.start, r.end);
    }

    /// Removes the selection, or the unit before or after the caret.
    pub fn delete(&mut self, doc: &mut Document, back: bool, unit: Unit) {
        if self.cell.is_some() {
            return self.cell_delete(doc, back, unit);
        }
        let t = self.text(doc).to_owned();
        let (sel, h) = (self.sel(), self.head);
        if sel.is_empty() && back && let Some(c) = keys::empty_block(&t, h) {
            return self.apply(doc, c, false);
        }
        if sel.is_empty() && back && unit == Unit::Grapheme && let Some(c) = keys::backspace(&t, h) {
            return self.apply(doc, c, false);
        }
        // Past a block boundary the caret lands where the arrows would.
        let settle = |at: usize| keys::settle(&t, Some(h), at, !back);
        if sel.is_empty() && unit == Unit::Grapheme && let Some((to, false)) = keys::para_gap(&t, h, back) {
            let to = settle(to);
            return self.select(doc, to, to);
        }
        let r = if !sel.is_empty() {
            sel
        } else {
            let raw = match (back, unit) {
                (true, Unit::Grapheme) => keys::prev_grapheme(&t, h),
                (false, Unit::Grapheme) => keys::next_grapheme(&t, h),
                (true, Unit::Word) => keys::prev_word(&t, h),
                (false, Unit::Word) => keys::next_word(&t, h),
                (true, Unit::Line) => row_at(&t, h).content().min(h),
                (false, Unit::Line) => row_at(&t, h).at.end,
            };
            // A delete across a block boundary takes the hidden prefix of the block it pulls in; it never takes a code block's fence, and stays in a code body.
            let (to, body) = (settle(raw), keys::block_body(&t, h));
            if body.is_none() && keys::on_fence(&t, h, raw) {
                return self.select(doc, to, to);
            }
            let r = if back { to..h } else { h..to };
            body.map_or(r.clone(), |b| r.start.max(b.start)..r.end.min(b.end))
        };
        if !r.is_empty() {
            let at = r.start;
            self.apply(doc, Change::replace(r.clone(), "", (at, at)), unit == Unit::Grapheme && r.len() <= 4);
        }
    }

    pub fn enter(&mut self, doc: &mut Document, soft: bool) {
        if self.cell.is_some() {
            if !soft {
                self.cell_step(doc, true, false);
            }
            return;
        }
        if let Some(c) = keys::enter(self.text(doc), self.sel(), soft) {
            self.apply(doc, c, false);
        }
    }

    /// Leaves the code block the caret is in for the paragraph below it.
    pub fn exit_block(&mut self, doc: &mut Document) {
        if self.cell.is_none()
            && let Some(c) = keys::exit_block(self.text(doc), self.head)
        {
            self.apply(doc, c, false);
        }
    }

    pub fn tab(&mut self, doc: &mut Document, outdent: bool) {
        if self.cell.is_some() {
            return self.cell_step(doc, false, outdent);
        }
        if let Some(c) = keys::tab(self.text(doc), self.sel(), outdent) {
            self.apply(doc, c, false);
        }
    }

    pub fn toggle(&mut self, doc: &mut Document, mark: Mark) {
        if self.cell.is_some() {
            return;
        }
        let c = keys::toggle(self.text(doc), self.sel(), mark);
        self.apply(doc, c, false);
    }

    pub fn link(&mut self, doc: &mut Document) {
        if self.cell.is_some() {
            return;
        }
        let c = keys::link(self.text(doc), self.sel());
        self.apply(doc, c, false);
    }

    pub fn heading(&mut self, doc: &mut Document, level: usize) {
        if self.cell.is_some() {
            return;
        }
        let c = keys::heading(self.text(doc), self.sel().start, level);
        self.apply(doc, c, false);
    }

    /// The selection as markdown, tables as GFM.
    pub fn selected(&self, doc: &Document) -> String {
        if self.cell.is_some() {
            return self.cell_text(doc).get(self.cell_sel()).unwrap_or_default().to_owned();
        }
        page(doc, self.id).map(|p| p.markdown(self.sel())).unwrap_or_default()
    }

    /// Pasted GFM tables become table embeds.
    pub fn paste(&mut self, doc: &mut Document, s: &str) {
        if self.cell.is_some() {
            let r = self.cell_sel();
            doc.page_undo_boundary(self.id);
            self.cell_replace(doc, r, s, false);
            return doc.page_undo_boundary(self.id);
        }
        let r = self.sel();
        // Text pasted into a code body is just text.
        if keys::block_body(self.text(doc), r.start).is_some() {
            return self.insert_text(doc, r, s, false);
        }
        doc.page_undo_boundary(self.id);
        let Some(n) = doc.paste_page_markdown(self.id, r.clone(), s) else { return };
        doc.page_undo_boundary(self.id);
        self.snapshot(doc);
        let at = clamp(&self.seen, r.start + n);
        (self.anchor, self.head, self.end, self.goal, self.marked, self.slash_pick) = (at, at, false, None, None, 0);
        self.reanchor(doc);
    }

    /// Stores a pasted or dropped image as a blob and inserts it as a figure paragraph; bytes that are not an image are ignored.
    pub fn paste_image(&mut self, doc: &mut Document, alt: &str, bytes: Arc<[u8]>) {
        if image::guess_format(&bytes).is_err() || self.cell.is_some() {
            return;
        }
        let blob = doc.blobs.insert(bytes);
        let (text, r) = (self.text(doc), self.sel());
        let before = &text[..r.start];
        let lead = if before.is_empty() || before.ends_with("\n\n") { "" } else if before.ends_with('\n') { "\n" } else { "\n\n" };
        let md = format!("{lead}{}\n\n", figure_markdown(alt, &blob));
        self.paste(doc, &md);
    }

    pub fn undo(&mut self, doc: &mut Document, redo: bool) {
        let before = self.text(doc).to_owned();
        if !doc.page_undo(self.id, redo) {
            return;
        }
        let now = self.text(doc).to_owned();
        (self.marked, self.goal) = (None, None);
        if now == before {
            // Only table cells or structure changed.
            self.snapshot(doc);
            return self.fix_cell(doc);
        }
        let (r, with) = diff(&before, &now);
        // A change inside a code block's fence ends at its hidden line: the caret goes to the body, as no caret of the page is typing a fence.
        let at = keys::settle(&now, None, clamp(&now, r.start + with.len()), true);
        self.snapshot(doc);
        self.cell = None;
        (self.anchor, self.head) = (at, at);
        self.reanchor(doc);
    }

    /// Pointer down at a frame-space point; `count` is the click count. A click on a formula or diagram opens its popover and no drag follows (`false`).
    pub fn click(&mut self, doc: &mut Document, p: [f32; 2], count: usize, shift: bool) -> bool {
        let Some(laid) = self.laid.clone() else { return false };
        self.unit = None;
        if let Some(cr) = laid.cell_at(p) {
            self.click_cell(doc, &laid, cr, p, count, shift);
            return true;
        }
        self.cell = None;
        if let Some(body) = laid.picture_at(p) {
            self.open_nested(doc, body);
            return false;
        }
        let hit = laid.hit(p);
        let t = self.text(doc).to_owned();
        match count {
            0 | 1 => self.set(doc, if shift { self.anchor } else { hit.off }, hit.off, false, hit.end),
            2 => {
                let w = keys::word_at(&t, hit.off);
                self.unit = Some((w.clone(), false));
                self.set(doc, w.start, w.end, false, false);
            }
            _ => {
                let b = block_at(&t, hit.off);
                self.unit = Some((b.clone(), true));
                self.set(doc, b.start, b.end, false, false);
            }
        }
        true
    }

    pub fn drag(&mut self, doc: &mut Document, p: [f32; 2]) {
        let Some(laid) = self.laid.clone() else { return };
        if self.cell.is_some() {
            return self.drag_cell(doc, &laid, p);
        }
        let hit = laid.hit(p);
        let Some((u, block)) = self.unit.clone() else {
            return self.set(doc, self.anchor, hit.off, false, hit.end);
        };
        let t = self.text(doc).to_owned();
        let grown = if block { block_at(&t, hit.off) } else { keys::word_at(&t, hit.off) };
        let (a, h) = if hit.off < u.start { (u.end, grown.start) } else { (u.start, grown.end.max(u.end)) };
        self.set(doc, a, h, false, false);
    }

    /// The open slash menu: the typed slash and the commands matching it.
    pub fn slash(&self, doc: &Document) -> Option<(slash::Active, Vec<&'static slash::Item>)> {
        if !self.sel().is_empty() || self.cell.is_some() {
            return None;
        }
        let a = slash::find(self.text(doc), self.head)?;
        let items = slash::filter(&a);
        (self.slash_off != Some(a.range.start) && !items.is_empty()).then_some((a, items))
    }

    /// The formula or diagram the selection is in, if all of it is in its source: its popover is open.
    pub fn nested(&self, doc: &Document) -> Option<Nested> {
        self.memo.borrow_mut().get_or_insert_with(|| nested_at(self.text(doc), self.head, self.sel())).clone()
    }

    /// Puts the caret at the end of a formula's or diagram's source, which opens its popover.
    pub fn open_nested(&mut self, doc: &mut Document, body: Range<usize>) {
        self.select(doc, body.end, body.end);
    }

    /// Makes the source `text` with the selection `sel` in it, as a popover shows it. A selection or text that is already so changes nothing; a blank inline formula goes, as there is no empty one.
    pub fn nested_replace(&mut self, doc: &mut Document, text: &str, sel: Range<usize>) {
        let Some(n) = self.nested(doc) else { return };
        let text = if n.multiline() { text.to_owned() } else { text.replace('\n', " ") };
        if !n.block() && text.trim().is_empty() {
            return self.nested_delete(doc);
        }
        let old = self.text(doc)[n.body.clone()].to_owned();
        let sel = (n.body.start + sel.start.min(text.len()), n.body.start + sel.end.min(text.len()));
        // A body with no line of its own needs one, or the text would run into the closing fence.
        let (r, with) = if old.is_empty() && keys::bare_body(self.text(doc), n.body.start) {
            (0..0, format!("{text}\n"))
        } else {
            let (r, with) = diff(&old, &text);
            (r, with.to_owned())
        };
        if r.is_empty() && with.is_empty() {
            if self.sel() != (sel.0..sel.1) {
                self.select(doc, sel.0, sel.1);
            }
            return;
        }
        let at = n.body.start;
        self.apply(doc, Change::replace(at + r.start..at + r.end, with, sel), true);
    }

    /// Leaves the source for the text before it: the end of the block above for a block.
    fn nested_before(&mut self, doc: &mut Document) {
        let Some(n) = self.nested(doc) else { return };
        let t = self.text(doc);
        let at = match n.kind {
            NestKind::Inline => n.body.start - 1,
            NestKind::Figure => keys::prev_grapheme(t, n.body.start),
            NestKind::Display | NestKind::Mermaid => keys::settle(t, Some(self.head), n.body.start - 1, false),
        };
        self.select(doc, at, at);
    }

    /// An arrow key in a popover whose `text` and selection `sel` are at the edge the key goes to leaves the source; `false` when it is not at that edge.
    pub fn nested_arrow(&mut self, doc: &mut Document, text: &str, sel: Range<usize>, dir: Dir) -> bool {
        let (back, line) = (matches!(dir, Dir::Left | Dir::Up), matches!(dir, Dir::Up | Dir::Down));
        if !matches!(dir, Dir::Left | Dir::Right | Dir::Up | Dir::Down) || !keys::at_edge(text, sel.clone(), back, line) {
            return false;
        }
        self.nested_replace(doc, text, sel);
        if back {
            self.nested_before(doc);
        } else {
            self.nested_exit(doc);
        }
        true
    }

    /// Enter in a popover. A diagram's source is code, so the page's Enter in a code body does it: a line with the same indentation, or out of the block after two blank lines. A formula is left at once when inline or at the very end of the text, otherwise Enter is a new line (`false`, for the field to insert).
    pub fn nested_enter(&mut self, doc: &mut Document, text: &str, sel: Range<usize>) -> bool {
        let Some(n) = self.nested(doc) else { return false };
        if n.kind == NestKind::Display && !(sel.is_empty() && sel.start == text.len()) {
            return false;
        }
        self.nested_replace(doc, text, sel);
        if n.kind == NestKind::Mermaid {
            self.enter(doc, false);
        } else {
            self.nested_exit(doc);
        }
        true
    }

    /// Tab in a diagram's popover indents the lines the selection touches (Shift-Tab dedents), as in a code body; a formula has no use for it (`false`).
    pub fn nested_tab(&mut self, doc: &mut Document, text: &str, sel: Range<usize>, outdent: bool) -> bool {
        if self.nested(doc).is_none_or(|n| n.kind != NestKind::Mermaid) {
            return false;
        }
        self.nested_replace(doc, text, sel);
        self.tab(doc, outdent);
        true
    }

    /// Out of the source, caret after it: for a block in the paragraph after it, made when there is none.
    pub fn nested_exit(&mut self, doc: &mut Document) {
        let Some(n) = self.nested(doc) else { return };
        let c = match n.kind {
            NestKind::Inline => None,
            NestKind::Figure => Some(keys::exit_line(self.text(doc), n.body.end)),
            NestKind::Display | NestKind::Mermaid => keys::exit_block(self.text(doc), self.head),
        };
        match c {
            Some(c) if c.edits.is_empty() => self.select(doc, c.sel.0, c.sel.1),
            Some(c) => self.apply(doc, c, false),
            None => self.select(doc, n.body.end + 1, n.body.end + 1),
        }
    }

    /// Backspace in an empty popover: a block becomes an empty paragraph, an inline formula goes.
    pub fn nested_delete(&mut self, doc: &mut Document) {
        let Some(n) = self.nested(doc) else { return };
        let c = if n.block() {
            keys::empty_block(self.text(doc), self.head)
        } else {
            let r = n.body.start - 1..n.body.end + 1;
            Some(Change::replace(r.clone(), "", (r.start, r.start)))
        };
        if let Some(c) = c {
            self.apply(doc, c, false);
        }
    }

    /// The popover lost the focus to something else: the caret goes after the source.
    pub fn nested_close(&mut self, doc: &mut Document) {
        self.nested_exit(doc);
    }

    /// The open language menu: its rows as (label, value) and the picked one.
    pub fn language_menu<'a>(&self, doc: &'a Document) -> Option<(LangMenu, Vec<(&'a str, &'a str)>)> {
        let m = self.lang_menu?;
        Some((m, highlight::options(keys::code_lang(self.text(doc), self.head, m.at)?)))
    }

    /// Opens the language menu of the code block whose opening fence starts at `at` on its current language, or closes it when it is already open there.
    pub fn toggle_language(&mut self, doc: &Document, at: usize) {
        let t = self.text(doc);
        let pick = keys::code_lang(t, self.head, at).and_then(|l| highlight::options(l).iter().position(|r| r.1 == l));
        self.lang_menu = pick.filter(|_| self.lang_menu.is_none_or(|m| m.at != at)).map(|pick| LangMenu { at, pick });
    }

    pub fn move_language(&mut self, doc: &Document, by: isize) {
        if let Some((m, rows)) = self.language_menu(doc) {
            self.lang_menu = Some(LangMenu { pick: (m.pick as isize + by).rem_euclid(rows.len() as isize) as usize, ..m });
        }
    }

    /// Applies the row `at` (default the picked one) to the block as its own undo step and closes the menu.
    pub fn pick_language(&mut self, doc: &mut Document, at: Option<usize>) -> bool {
        let Some((m, rows)) = self.language_menu(doc) else { return false };
        let value = rows[at.unwrap_or(m.pick).min(rows.len() - 1)].1.to_owned();
        self.lang_menu = None;
        if let Some(c) = keys::set_language(self.text(doc), self.head, m.at, &value, self.sel()) {
            self.apply(doc, c, false);
        }
        true
    }

    pub fn dismiss_slash(&mut self, doc: &Document) {
        self.slash_off = slash::find(self.text(doc), self.head).map(|a| a.range.start);
    }

    pub fn pick_slash(&mut self, doc: &mut Document, a: &slash::Active, item: &slash::Item) {
        if item.is_table() {
            doc.page_undo_boundary(self.id);
            let off = doc.insert_page_table(self.id, a.range.clone(), 1, 2);
            doc.page_undo_boundary(self.id);
            self.snapshot(doc);
            if let Some(off) = off {
                (self.anchor, self.head) = (off, off);
                self.reanchor(doc);
                self.enter_cell(doc, off, 0, 0, CellAt::Start);
            }
            return;
        }
        let c = slash::apply(self.text(doc), a, item);
        self.apply(doc, c, false);
    }
}
