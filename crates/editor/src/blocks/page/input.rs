use std::{ops::Range, sync::Arc};

use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Anchor, Document},
};

use super::{
    caret::Hit,
    edit::diff,
    keys::{self, Change, Mark},
    layout::Laid,
    slash,
};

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
    seen: String,
}

impl PageEdit {
    pub fn new(doc: &Document, id: BlockId, at: Option<usize>) -> Self {
        let t = text(doc, id).unwrap_or_default();
        let at = at.map_or(t.len(), |a| clamp(t, a));
        let mut e = Self { id, anchor: at, head: at, end: false, goal: None, marked: None, laid: None, page_h: 800.0, slash_pick: 0, slash_off: None, unit: None, anchors: None, seen: t.to_owned() };
        e.reanchor(doc);
        e
    }

    pub fn text<'a>(&self, doc: &'a Document) -> &'a str {
        text(doc, self.id).unwrap_or_default()
    }

    pub fn sel(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn reanchor(&mut self, doc: &Document) {
        self.anchors = doc.page_anchor(self.id, self.anchor, true).zip(doc.page_anchor(self.id, self.head, true));
    }

    /// Follows edits made since the last call by anyone else (or undo): the selection keeps its place in the text.
    pub fn sync(&mut self, doc: &Document) {
        let t = self.text(doc);
        if t == self.seen {
            return;
        }
        if let Some((a, h)) = &self.anchors {
            let (a, h) = (doc.page_resolve(self.id, a), doc.page_resolve(self.id, h));
            (self.anchor, self.head) = (clamp(t, a.unwrap_or(self.anchor)), clamp(t, h.unwrap_or(self.head)));
        }
        self.seen = t.to_owned();
        (self.marked, self.goal) = (None, None);
        self.reanchor(doc);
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
        self.seen = self.text(doc).to_owned();
        (self.anchor, self.head) = (clamp(&self.seen, c.sel.0), clamp(&self.seen, c.sel.1));
        (self.end, self.goal, self.marked, self.slash_pick) = (false, None, None, 0);
        if slash::find(&self.seen, self.head).map(|a| a.range.start) != self.slash_off {
            self.slash_off = None;
        }
        self.reanchor(doc);
    }

    /// Typed or IME-committed text over `range` (default the composition, else the selection).
    pub fn insert(&mut self, doc: &mut Document, range: Option<Range<usize>>, with: &str) {
        let r = range.unwrap_or_else(|| self.marked.clone().unwrap_or_else(|| self.sel()));
        let at = r.start + with.len();
        self.apply(doc, Change::replace(r, with, (at, at)), true);
    }

    /// IME composition: `with` replaces `range` and stays marked; `sel` is relative to it.
    pub fn mark(&mut self, doc: &mut Document, range: Option<Range<usize>>, with: &str, sel: Option<Range<usize>>) {
        let r = range.unwrap_or_else(|| self.marked.clone().unwrap_or_else(|| self.sel()));
        let start = r.start;
        let s = sel.unwrap_or(with.len()..with.len());
        self.apply(doc, Change::replace(r, with, (start + s.start, start + s.end)), true);
        self.marked = (!with.is_empty()).then(|| start..start + with.len());
    }

    pub fn move_to(&mut self, doc: &mut Document, dir: Dir, extend: bool) {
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
                if matches!(dir, Dir::Up | Dir::Down) {
                    match (up, c.line) {
                        (true, 0) => 0,
                        (false, n) if n + 1 == laid.lines.len() => t.len(),
                        (true, n) => at(laid.hit_in(n - 1, goal), &mut end),
                        (false, n) => at(laid.hit_in(n + 1, goal), &mut end),
                    }
                } else {
                    let dy = if up { -self.page_h } else { self.page_h };
                    at(laid.hit([goal, c.y + c.h / 2.0 + dy]), &mut end)
                }
            }
        };
        self.set(doc, if extend { self.anchor } else { head }, head, vertical, end);
    }

    pub fn select_all(&mut self, doc: &mut Document) {
        let n = self.text(doc).len();
        self.select(doc, 0, n);
    }

    /// Removes the selection, or the unit before or after the caret.
    pub fn delete(&mut self, doc: &mut Document, back: bool, unit: Unit) {
        let t = self.text(doc).to_owned();
        let sel = self.sel();
        if let Some(c) = keys::backspace(&t, sel.start).filter(|_| sel.is_empty() && back && unit == Unit::Grapheme) {
            return self.apply(doc, c, false);
        }
        let h = self.head;
        let r = if !sel.is_empty() {
            sel
        } else {
            let line = keys::line_range(&t, h);
            match (back, unit) {
                (true, Unit::Grapheme) => keys::prev_grapheme(&t, h)..h,
                (false, Unit::Grapheme) => h..keys::next_grapheme(&t, h),
                (true, Unit::Word) => keys::prev_word(&t, h)..h,
                (false, Unit::Word) => h..keys::next_word(&t, h),
                (true, Unit::Line) => line.start..h,
                (false, Unit::Line) => h..line.end,
            }
        };
        if !r.is_empty() {
            let at = r.start;
            self.apply(doc, Change::replace(r.clone(), "", (at, at)), unit == Unit::Grapheme && r.len() <= 4);
        }
    }

    pub fn enter(&mut self, doc: &mut Document, soft: bool) {
        let c = keys::enter(self.text(doc), self.sel(), soft);
        self.apply(doc, c, false);
    }

    pub fn tab(&mut self, doc: &mut Document, outdent: bool) {
        if let Some(c) = keys::tab(self.text(doc), self.sel(), outdent) {
            self.apply(doc, c, false);
        }
    }

    pub fn toggle(&mut self, doc: &mut Document, mark: Mark) {
        let c = keys::toggle(self.text(doc), self.sel(), mark);
        self.apply(doc, c, false);
    }

    pub fn link(&mut self, doc: &mut Document) {
        let c = keys::link(self.text(doc), self.sel());
        self.apply(doc, c, false);
    }

    pub fn heading(&mut self, doc: &mut Document, level: usize) {
        let c = keys::heading(self.text(doc), self.sel().start, level);
        self.apply(doc, c, false);
    }

    pub fn selected<'a>(&self, doc: &'a Document) -> &'a str {
        self.text(doc).get(self.sel()).unwrap_or_default()
    }

    pub fn paste(&mut self, doc: &mut Document, s: &str) {
        let r = self.sel();
        let at = r.start + s.len();
        self.apply(doc, Change::replace(r, s, (at, at)), false);
    }

    pub fn undo(&mut self, doc: &mut Document, redo: bool) {
        let before = self.text(doc).to_owned();
        if !doc.page_undo(self.id, redo) {
            return;
        }
        let now = self.text(doc).to_owned();
        let (r, with) = diff(&before, &now);
        let at = clamp(&now, r.start + with.len());
        self.seen = now;
        (self.anchor, self.head, self.marked, self.goal) = (at, at, None, None);
        self.reanchor(doc);
    }

    /// Pointer down at a frame-space point; `count` is the click count.
    pub fn click(&mut self, doc: &mut Document, p: [f32; 2], count: usize, shift: bool) {
        let Some(laid) = self.laid.clone() else { return };
        let hit = laid.hit(p);
        let t = self.text(doc).to_owned();
        self.unit = None;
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
    }

    pub fn drag(&mut self, doc: &mut Document, p: [f32; 2]) {
        let Some(laid) = self.laid.clone() else { return };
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
        if !self.sel().is_empty() {
            return None;
        }
        let a = slash::find(self.text(doc), self.head)?;
        let items = slash::filter(&a);
        (self.slash_off != Some(a.range.start) && !items.is_empty()).then_some((a, items))
    }

    pub fn dismiss_slash(&mut self, doc: &Document) {
        self.slash_off = slash::find(self.text(doc), self.head).map(|a| a.range.start);
    }

    pub fn pick_slash(&mut self, doc: &mut Document, a: &slash::Active, item: &slash::Item) {
        let c = slash::apply(self.text(doc), a, item);
        self.apply(doc, c, false);
    }
}
