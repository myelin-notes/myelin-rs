use std::{ops::Range, sync::Arc};

mod cell;
mod cell_source;
mod clipboard;
mod nest;
mod spacing;

use myelin_core::{
    block::{BlockId, BlockKind, Id, Page},
    doc::Document,
    node::{Kind, MarkEdit, Marks, Node, NodeData, OBJECT, Pos},
};

use super::{
    highlight,
    keys::{self, Mark},
    layout::Laid,
    slash,
};

pub use cell::{CellAt, CellSel, MIN_COLUMN_RATIO, Resize, TableCmd, resize_ratios};
pub use nest::{NestKind, Nested};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Grapheme,
    Word,
    Line,
}

/// (label, value) of each row of a language menu.
pub type LangRows<'a> = Vec<(&'a str, &'a str)>;

/// A code block's language menu: the block by id and the row picked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LangMenu {
    pub id: Id,
    pub pick: usize,
}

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

/// The caret sits on these as a whole: they have no text to put it in.
pub(super) fn atom(n: &Node) -> bool {
    !n.kind.is_text() || matches!(n.kind, Kind::Math | Kind::Mermaid)
}

fn skipped(n: &Node) -> bool {
    n.kind == Kind::Break
}

pub(super) fn order(p: Pos) -> (usize, usize) {
    (p.node, p.at)
}

pub(super) fn clamp(nodes: &[Node], p: Pos) -> Pos {
    let Some(last) = nodes.len().checked_sub(1) else {
        return Pos { node: 0, at: 0 };
    };
    let node = p.node.min(last);
    let n = &nodes[node];
    if atom(n) {
        return Pos { node, at: 0 };
    }
    let mut at = p.at.min(n.text.len());
    while !n.text.is_char_boundary(at) {
        at -= 1;
    }
    Pos { node, at }
}

pub(super) fn node_end(nodes: &[Node], node: usize) -> Pos {
    Pos {
        node,
        at: if atom(&nodes[node]) {
            0
        } else {
            nodes[node].text.len()
        },
    }
}

pub(super) fn prev_stop(nodes: &[Node], node: usize) -> Option<usize> {
    (0..node).rev().find(|&i| !skipped(&nodes[i]))
}

pub(super) fn next_stop(nodes: &[Node], node: usize) -> Option<usize> {
    (node + 1..nodes.len()).find(|&i| !skipped(&nodes[i]))
}

pub fn doc_start(nodes: &[Node]) -> Pos {
    Pos {
        node: nodes.iter().position(|n| !skipped(n)).unwrap_or(0),
        at: 0,
    }
}

pub fn doc_end(nodes: &[Node]) -> Pos {
    nodes
        .iter()
        .rposition(|n| !skipped(n))
        .map_or(Pos { node: 0, at: 0 }, |i| node_end(nodes, i))
}

const CHECKBOX_REACH: f32 = 24.0;

/// The marks of the character starting at byte `at`.
fn marks_at(runs: &[(usize, Marks)], at: usize) -> Marks {
    let mut end = 0;
    let run = runs.iter().find(|(len, _)| {
        end += len;
        at < end
    });
    run.map_or_else(Marks::default, |r| r.1.clone())
}

/// The pin's `getOpenableHref`: a link with a scheme, or an address that can be given one.
pub fn openable(href: &str) -> Option<String> {
    let href = href.trim();
    let host = &href[..href.find(['/', '?', '#']).unwrap_or(href.len())];
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            name
        }
        _ => host,
    };
    let ipv4 = name.split('.').count() == 4
        && name
            .split('.')
            .all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    let ipv6 = name.starts_with('[') && name.ends_with(']');
    if name.eq_ignore_ascii_case("localhost") || ipv4 || ipv6 {
        return Some(format!("http://{href}"));
    }
    let scheme = href.split_once(':').is_some_and(|(s, _)| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b))
    });
    // `example.com:80` also reads as a scheme to the pin, which tests that first.
    // The pin's opener permits these schemes only, and synced links are untrusted.
    if scheme {
        let (s, _) = href.split_once(':')?;
        let allowed = ["http", "https", "mailto", "tel"];
        return allowed
            .iter()
            .any(|a| s.eq_ignore_ascii_case(a))
            .then(|| href.to_owned());
    }
    if href.starts_with("//") {
        return Some(format!("https:{href}"));
    }
    let label =
        |l: &str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let domain = name.split('.').count() > 1
        && name.split('.').all(label)
        && name.rsplit('.').next().is_some_and(|tld| tld.len() > 1);
    domain.then(|| format!("https://{href}"))
}

/// The marks typing takes at `at`: those of the character before it, except that a link or code does not continue past its end.
pub fn seed_marks(n: &Node, at: usize) -> Marks {
    if !n.kind.is_rich() || at == 0 {
        return Marks::default();
    }
    inherit(&n.marks, at)
}

/// The marks typing at `at` carries on from the runs around it.
pub(crate) fn inherit(runs: &[(usize, Marks)], at: usize) -> Marks {
    if at == 0 {
        return Marks::default();
    }
    let mark_at = |i: usize| {
        let mut end = 0;
        runs.iter()
            .find(|(len, _)| {
                end += len;
                i < end
            })
            .map(|(_, m)| m.clone())
    };
    let mut m = mark_at(at - 1).unwrap_or_default();
    let next = mark_at(at).unwrap_or_default();
    if m.link() != next.link() {
        m = m.with(|e| (e.link, e.title) = (None, None));
    }
    if m.code && !next.code {
        m.code = false;
    }
    m
}

/// The caret after an undo: where the first changed node differs, at the end of what changed in its text.
fn changed_at(before: &[Node], after: &[Node]) -> Option<Pos> {
    let first = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let last = after.len().checked_sub(1)?;
    if first > last {
        return Some(node_end(after, last));
    }
    let n = &after[first];
    match before.get(first) {
        Some(b) if b.id == n.id && b.text != n.text => {
            let start = b
                .text
                .bytes()
                .zip(n.text.bytes())
                .take_while(|(x, y)| x == y)
                .count();
            let start = (0..=start)
                .rev()
                .find(|&k| b.text.is_char_boundary(k) && n.text.is_char_boundary(k))?;
            let tail = b.text.len().min(n.text.len()) - start;
            let same = b
                .text
                .bytes()
                .rev()
                .zip(n.text.bytes().rev())
                .take(tail)
                .take_while(|(x, y)| x == y)
                .count();
            let end = (start..=n.text.len() - same)
                .rev()
                .find(|&k| n.text.is_char_boundary(k))?;
            Some(Pos {
                node: first,
                at: end,
            })
        }
        Some(b) if b.id == n.id => None,
        _ if after.len() < before.len() && first > 0 => Some(node_end(after, first - 1)),
        _ => Some(node_end(
            after,
            (first + after.len().saturating_sub(before.len())).min(last),
        )),
    }
}

/// A page's editing state: the selection as positions in its nodes, kept in step with other people's edits through node ids.
pub struct PageEdit {
    pub id: BlockId,
    pub anchor: Pos,
    pub head: Pos,
    /// The caret sits at the end of a wrapped line rather than the start of the next one.
    pub end: bool,
    goal: Option<f32>,
    /// What typing at a collapsed caret is made of.
    pub marks: Marks,
    /// The range of the caret node's text an input method is composing.
    pub marked: Option<Range<usize>>,
    /// The layout last drawn, which pointer and vertical movement read.
    pub laid: Option<Arc<Laid>>,
    /// Vertical distance of a page-up or page-down.
    pub page_h: f32,
    pub slash_pick: usize,
    /// Slash menu dismissed with escape, at this slash of this node.
    slash_off: Option<(Id, usize)>,
    /// What a double or triple click selected: dragging grows by the same unit (whole nodes when `true`).
    unit: Option<(Pos, Pos, bool)>,
    ids: (Option<Id>, Option<Id>),
    pub(super) seen: u64,
    /// The open language menu of a code block, which closes with any change of the page or the selection.
    pub lang_menu: Option<LangMenu>,
    /// The caret is in a table cell; the page selection then sits on the table node.
    pub cell: Option<CellSel>,
    /// The rows and columns `cell` was last known by, so that it follows them.
    grid: (Vec<Id>, Vec<String>),
    /// A column boundary being dragged.
    pub resize: Option<Resize>,
    nest: Option<nest::Nest>,
    /// A selection the open popover's field should take, left by an edit that moved it.
    nest_sel: Option<Range<usize>>,
}

impl PageEdit {
    /// The caret starts at `at`, or at the end of the page; an empty page gets the paragraph to hold it.
    pub fn new(doc: &mut Document, id: BlockId, at: Option<Pos>) -> Self {
        if doc.nodes(id).is_empty()
            && doc.insert_node(id, 0, NodeData::new(Kind::Para)).is_some()
        {
            doc.page_undo_boundary(id);
        }
        let nodes = doc.nodes(id);
        let at = at.map_or_else(|| doc_end(nodes), |p| clamp(nodes, p));
        let mut e = Self {
            id,
            anchor: at,
            head: at,
            end: false,
            goal: None,
            marks: Marks::default(),
            marked: None,
            laid: None,
            page_h: 800.0,
            slash_pick: 0,
            slash_off: None,
            unit: None,
            ids: (None, None),
            seen: 0,
            lang_menu: None,
            cell: None,
            grid: Default::default(),
            resize: None,
            nest: None,
            nest_sel: None,
        };
        e.remember(doc);
        e
    }

    pub fn nodes<'a>(&self, doc: &'a Document) -> &'a [Node] {
        doc.nodes(self.id)
    }

    /// The text of the node the caret is in.
    pub fn text<'a>(&self, doc: &'a Document) -> &'a str {
        self.nodes(doc).get(self.head.node).map_or("", |n| &n.text)
    }

    /// The text input methods see: the cell's while in one.
    pub fn active_text<'a>(&self, doc: &'a Document) -> &'a str {
        if self.cell.is_some() {
            self.cell_text(doc)
        } else {
            self.text(doc)
        }
    }

    /// The selection, start first.
    pub fn sel(&self) -> (Pos, Pos) {
        if order(self.anchor) <= order(self.head) {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn collapsed(&self) -> bool {
        self.anchor == self.head
    }

    /// The selection in the coordinates of `active_text`: the part of it in the caret's node, or cell.
    pub fn input_sel(&self, doc: &Document) -> Range<usize> {
        if self.cell.is_some() {
            return self.cell_sel();
        }
        let (lo, hi) = self.sel();
        let n = self.head.node;
        let len = self.text(doc).len();
        let start = if lo.node < n { 0 } else { lo.at.min(len) };
        let end = if hi.node > n { len } else { hi.at.min(len) };
        start..end.max(start)
    }

    fn remember(&mut self, doc: &Document) {
        let nodes = doc.nodes(self.id);
        self.ids = (
            nodes.get(self.anchor.node).map(|n| n.id),
            nodes.get(self.head.node).map(|n| n.id),
        );
        self.seen = doc.blocks_rev();
        self.lang_menu = None;
        if let Some(n) = nodes.get(self.head.node) {
            self.marks = seed_marks(n, self.head.at);
        }
    }

    /// Follows edits made since the last call by anyone else (or undo): the selection stays on its nodes.
    pub fn sync(&mut self, doc: &Document) {
        if doc.blocks_rev() == self.seen {
            return;
        }
        let nodes = doc.nodes(self.id);
        let find = |id: Option<Id>, p: Pos| {
            clamp(
                nodes,
                Pos {
                    node: id
                        .and_then(|id| nodes.iter().position(|n| n.id == id))
                        .unwrap_or(p.node),
                    at: p.at,
                },
            )
        };
        (self.anchor, self.head) = (find(self.ids.0, self.anchor), find(self.ids.1, self.head));
        (self.marked, self.goal) = (None, None);
        if let Some(c) = &mut self.cell {
            c.node = self.head.node;
        }
        self.follow_cell(doc);
        self.fix_cell(doc);
        self.fix_nest(doc);
        self.remember(doc);
    }

    /// Every way of moving the selection ends here: it closes what hangs on the old one and ends the typing run.
    fn set(&mut self, doc: &mut Document, anchor: Pos, head: Pos, vertical: bool, end: bool) {
        let nodes = doc.nodes(self.id);
        (self.anchor, self.head) = (clamp(nodes, anchor), clamp(nodes, head));
        (self.end, self.marked, self.cell, self.nest) = (end, None, None, None);
        self.slash_pick = 0;
        if !vertical {
            self.goal = None;
        }
        self.remember(doc);
        doc.page_undo_boundary(self.id);
    }

    pub fn select(&mut self, doc: &mut Document, anchor: Pos, head: Pos) {
        self.set(doc, anchor, head, false, false);
    }

    /// Puts the caret at `p` after an edit, which has already ended its undo step if it is one.
    fn caret_to(&mut self, doc: &Document, p: Pos) {
        let p = clamp(doc.nodes(self.id), p);
        (
            self.anchor,
            self.head,
            self.end,
            self.goal,
            self.marked,
            self.cell,
            self.nest,
            self.slash_pick,
        ) = (p, p, false, None, None, None, None, 0);
        self.remember(doc);
    }

    /// Runs `f` as an undo step of its own and puts the caret where it says.
    fn run(
        &mut self,
        doc: &mut Document,
        f: impl FnOnce(&mut Document, BlockId) -> Option<Pos>,
    ) {
        doc.page_undo_boundary(self.id);
        let at = f(doc, self.id);
        doc.page_undo_boundary(self.id);
        match at {
            Some(p) => self.caret_to(doc, p),
            None => self.remember(doc),
        }
    }

    /// Typed or IME-committed text over `range` of the caret's node (default the composition, else the selection). Typing a character may fire an input rule, which is an undo step of its own after the character's.
    pub fn insert(&mut self, doc: &mut Document, range: Option<Range<usize>>, with: &str) {
        if self.cell.is_some() {
            let typed =
                (range.is_none() && self.marked.is_none() && self.cell_sel().is_empty())
                    .then(|| with.chars().next().filter(|_| with.chars().count() == 1))
                    .flatten()
                    .filter(|_| self.cell.as_ref().is_some_and(|c| c.from.is_none()));
            let r =
                range.unwrap_or_else(|| self.marked.clone().unwrap_or_else(|| self.cell_sel()));
            self.cell_replace(doc, r, with, true);
            if let Some(c) = typed {
                self.autoformat_cell(doc, c);
            }
            return;
        }
        let n = self.head.node;
        let typed = (range.is_none() && self.marked.is_none() && self.collapsed())
            .then(|| with.chars().next().filter(|_| with.chars().count() == 1))
            .flatten();
        let range = range.or_else(|| self.marked.take());
        let (mut lo, mut hi) = match range {
            Some(r) => (
                Pos {
                    node: n,
                    at: r.start,
                },
                Pos { node: n, at: r.end },
            ),
            None => self.sel(),
        };
        let page = self.id;
        if lo == hi && doc.nodes(page).get(lo.node).is_some_and(atom) {
            // Nothing to type in: the text goes into a paragraph after it.
            let Some(p) = keys::exit_after(doc, page, lo.node) else {
                return;
            };
            (lo, hi) = (p, p);
        }
        let Some(at) = (if lo == hi {
            Some(lo)
        } else {
            doc.delete(page, lo, hi)
        }) else {
            return;
        };
        let Some(after) = doc.insert(page, at, with, &self.marks) else {
            return;
        };
        let marks = std::mem::take(&mut self.marks);
        self.caret_to(doc, after);
        self.marks = marks;
        if let Some(c) = typed
            && let Some(f) = doc.autoformat(page, at, c)
        {
            self.caret_to(doc, f.caret);
            self.marks = Marks::default();
        }
    }

    /// IME composition: `with` replaces `range` and stays marked; `sel` is relative to it.
    pub fn mark(
        &mut self,
        doc: &mut Document,
        range: Option<Range<usize>>,
        with: &str,
        sel: Option<Range<usize>>,
    ) {
        let r = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.input_sel(doc));
        let s = sel.unwrap_or(with.len()..with.len());
        if self.cell.is_some() {
            let start = r.start;
            self.cell_replace(doc, r, with, true);
            if let Some(c) = &mut self.cell {
                (c.anchor, c.head) = (start + s.start, start + s.end);
            }
            self.marked = (!with.is_empty()).then(|| start..start + with.len());
            return;
        }
        let n = self.head.node;
        let (lo, hi) = (
            Pos {
                node: n,
                at: r.start,
            },
            Pos { node: n, at: r.end },
        );
        if !doc.nodes(self.id).get(n).is_some_and(|x| x.kind.is_text()) {
            return;
        }
        let Some(at) = (if lo == hi {
            Some(lo)
        } else {
            doc.delete(self.id, lo, hi)
        }) else {
            return;
        };
        if doc.insert(self.id, at, with, &self.marks).is_none() {
            return;
        }
        let marks = std::mem::take(&mut self.marks);
        self.caret_to(
            doc,
            Pos {
                node: n,
                at: at.at + s.end,
            },
        );
        self.anchor = Pos {
            node: n,
            at: at.at + s.start,
        };
        self.marks = marks;
        self.marked = (!with.is_empty()).then(|| at.at..at.at + with.len());
    }

    fn left(&self, nodes: &[Node], p: Pos, word: bool) -> Pos {
        let n = &nodes[p.node];
        if !atom(n) && p.at > 0 {
            let at = if word {
                keys::prev_word(&n.text, p.at)
            } else {
                keys::prev_grapheme(&n.text, p.at)
            };
            return Pos { node: p.node, at };
        }
        prev_stop(nodes, p.node).map_or(p, |q| node_end(nodes, q))
    }

    fn right(&self, nodes: &[Node], p: Pos, word: bool) -> Pos {
        let n = &nodes[p.node];
        if !atom(n) && p.at < n.text.len() {
            let at = if word {
                keys::next_word(&n.text, p.at)
            } else {
                keys::next_grapheme(&n.text, p.at)
            };
            return Pos { node: p.node, at };
        }
        next_stop(nodes, p.node).map_or(p, |q| Pos { node: q, at: 0 })
    }

    pub fn move_to(&mut self, doc: &mut Document, dir: Dir, extend: bool) {
        if self.cell.is_some() && self.move_cell(doc, dir, extend) {
            return;
        }
        let nodes = doc.nodes(self.id);
        if nodes.is_empty() {
            return;
        }
        let (lo, hi) = self.sel();
        let collapse = !extend && !self.collapsed();
        if !extend
            && !collapse
            && let Some(at) = self.formula_beside(nodes, dir)
        {
            return self.open_inline(doc, at);
        }
        let (mut vertical, mut end, mut goal) = (false, false, None);
        let head = match dir {
            Dir::Left if collapse => lo,
            Dir::Right if collapse => hi,
            Dir::Left => self.left(nodes, self.head, false),
            Dir::Right => self.right(nodes, self.head, false),
            Dir::WordLeft => self.left(nodes, self.head, true),
            Dir::WordRight => self.right(nodes, self.head, true),
            Dir::DocStart => doc_start(nodes),
            Dir::DocEnd => doc_end(nodes),
            Dir::LineStart | Dir::LineEnd => {
                let Some(laid) = self.laid.as_deref() else {
                    return;
                };
                let Some(i) = laid
                    .line_for(self.head, self.end)
                    .filter(|_| !atom(&nodes[self.head.node]))
                else {
                    return;
                };
                let (line, to_end) = (&laid.lines[i], dir == Dir::LineEnd);
                end = to_end
                    && laid
                        .lines
                        .get(i + 1)
                        .is_some_and(|n| n.para == line.para && n.span.start == line.span.end);
                Pos {
                    node: self.head.node,
                    at: if to_end {
                        line.span.end
                    } else {
                        line.span.start
                    },
                }
            }
            Dir::Up | Dir::Down | Dir::PageUp | Dir::PageDown => {
                let Some(laid) = self.laid.clone() else {
                    return;
                };
                let g = *self
                    .goal
                    .get_or_insert_with(|| laid.caret_x(self.head, self.end));
                (vertical, goal) = (true, Some(g));
                let up = matches!(dir, Dir::Up | Dir::PageUp);
                let hit = if matches!(dir, Dir::Up | Dir::Down) {
                    laid.step_line(self.head, self.end, g, up)
                } else {
                    let Some(c) = laid.caret(self.head, self.end) else {
                        return;
                    };
                    Some(laid.hit([
                        g,
                        c.y + c.h / 2.0 + if up { -self.page_h } else { self.page_h },
                    ]))
                };
                match hit {
                    Some(h) => {
                        end = h.end;
                        h.pos
                    }
                    None if up => doc_start(nodes),
                    None => doc_end(nodes),
                }
            }
        };
        let table = match &nodes[head.node].kind {
            Kind::Table(t) if !t.columns.is_empty() => Some((t.row_count(), t.columns.len())),
            _ => None,
        };
        let (last, last_atom) = (nodes.len() - 1, atom(&nodes[nodes.len() - 1]));
        if !extend {
            let down = matches!(dir, Dir::Right | Dir::Down | Dir::WordRight | Dir::PageDown);
            if head != self.head
                && let Some((rows, cols)) = table
            {
                let forward = order(head) > order(self.head);
                let (row, col, at) = match (goal, forward) {
                    (Some(g), _) => (
                        if forward { 0 } else { rows - 1 },
                        self.laid.as_deref().map_or(0, |l| l.col_at(head.node, g)),
                        CellAt::Start,
                    ),
                    (None, true) => (0, 0, CellAt::Start),
                    (None, false) => (rows - 1, cols - 1, CellAt::End),
                };
                if self.enter_cell(doc, head.node, row, col, at) {
                    self.goal = goal;
                    return;
                }
            }
            if let Some(g) = goal
                && let Some(at) = self.formula_under(head, g)
            {
                return self.open_inline(doc, at);
            }
            // Past the end of a page that ends on a picture, rule or table there is a paragraph to continue in.
            if down
                && head == self.head
                && self.collapsed()
                && self.head.node == last
                && last_atom
            {
                return self.run(doc, |d, id| keys::exit_after(d, id, last));
            }
        }
        self.set(
            doc,
            if extend { self.anchor } else { head },
            head,
            vertical,
            end,
        );
    }

    /// The formula an arrow key at the caret steps onto, which it opens instead.
    fn formula_beside(&self, nodes: &[Node], dir: Dir) -> Option<Pos> {
        let (n, h) = (nodes.get(self.head.node)?, self.head);
        match dir {
            Dir::Right if n.text[h.at..].starts_with(OBJECT) => Some(h),
            Dir::Left if n.text[..h.at].ends_with(OBJECT) => Some(Pos {
                node: h.node,
                at: h.at - 1,
            }),
            _ => None,
        }
    }

    /// A formula on the line `head` is on whose picture is over column `x`.
    fn formula_under(&self, head: Pos, x: f32) -> Option<Pos> {
        let laid = self.laid.as_deref()?;
        let line = &laid.lines[laid.line_for(head, false)?];
        laid.objects
            .iter()
            .find(|o| {
                o.node == head.node
                    && o.at.is_some_and(|a| line.span.contains(&a))
                    && o.rect[0] <= x
                    && x < o.rect[0] + o.rect[2]
            })
            .map(|o| Pos {
                node: o.node,
                at: o.at.unwrap_or(0),
            })
    }

    /// The whole page, or the code the caret is in.
    pub fn select_all(&mut self, doc: &mut Document) {
        let nodes = doc.nodes(self.id);
        match nodes.get(self.head.node) {
            Some(n) if matches!(n.kind, Kind::Code { .. }) && self.cell.is_none() => {
                let node = self.head.node;
                self.select(
                    doc,
                    Pos { node, at: 0 },
                    Pos {
                        node,
                        at: n.text.len(),
                    },
                );
            }
            _ => self.select(doc, doc_start(nodes), doc_end(nodes)),
        }
    }

    /// The text of a node as a selection, or the node as a whole when it has none.
    fn whole(nodes: &[Node], node: usize) -> (Pos, Pos) {
        (Pos { node, at: 0 }, node_end(nodes, node))
    }

    fn grown(nodes: &[Node], at: Pos, block: bool) -> (Pos, Pos) {
        let n = &nodes[at.node];
        if block || atom(n) {
            return Self::whole(nodes, at.node);
        }
        let w = keys::word_at(&n.text, at.at);
        (
            Pos {
                node: at.node,
                at: w.start,
            },
            Pos {
                node: at.node,
                at: w.end,
            },
        )
    }

    /// Pointer down at a frame-space point; `count` is the click count. A click on a table cell or picture edits that and no drag follows when `false`.
    pub fn click(
        &mut self,
        doc: &mut Document,
        p: [f32; 2],
        count: usize,
        shift: bool,
    ) -> bool {
        let Some(laid) = self.laid.clone() else {
            return false;
        };
        self.unit = None;
        if count < 2 && self.toggle_checkbox(doc, &laid, p) {
            return false;
        }
        if let Some(cr) = laid.cell_at(p) {
            if laid.picture_at(p).is_some_and(|o| o.at.is_some())
                && self.enter_cell(doc, cr.node, cr.row, cr.col, cell::CellAt::Start)
                && self.open_formula_at(doc, p)
            {
                return false;
            }
            self.click_cell(doc, &laid, cr, p, count, shift);
            return true;
        }
        if let Some(o) = laid.picture_at(p) {
            match o.at {
                Some(at) => self.open_inline(doc, Pos { node: o.node, at }),
                None => self.select(
                    doc,
                    Pos {
                        node: o.node,
                        at: 0,
                    },
                    Pos {
                        node: o.node,
                        at: 0,
                    },
                ),
            }
            return false;
        }
        let hit = laid.hit(p);
        if doc.nodes(self.id).is_empty() {
            return false;
        }
        match count {
            0 | 1 => self.set(
                doc,
                if shift { self.anchor } else { hit.pos },
                hit.pos,
                false,
                hit.end,
            ),
            _ => {
                let (a, b) = Self::grown(doc.nodes(self.id), hit.pos, count > 2);
                self.unit = Some((a, b, count > 2));
                self.set(doc, a, b, false, false);
            }
        }
        true
    }

    pub fn drag(&mut self, doc: &mut Document, p: [f32; 2]) {
        if self.resize.is_some() {
            return self.drag_column(p[0]);
        }
        let Some(laid) = self.laid.clone() else {
            return;
        };
        if self.cell.is_some() {
            return self.drag_cell(&laid, p);
        }
        let hit = laid.hit(p);
        let Some((a, b, block)) = self.unit else {
            return self.set(doc, self.anchor, hit.pos, false, hit.end);
        };
        let (from, to) = Self::grown(doc.nodes(self.id), hit.pos, block);
        let (anchor, head) = if order(hit.pos) < order(a) {
            (b, from)
        } else {
            (a, if order(to) > order(b) { to } else { b })
        };
        self.set(doc, anchor, head, false, false);
    }

    /// Removes the selection, or the unit before or after the caret.
    pub fn delete(&mut self, doc: &mut Document, back: bool, unit: Unit) {
        if self.cell.is_some() {
            return self.cell_delete(doc, back, unit);
        }
        let (lo, hi) = self.sel();
        let nodes = doc.nodes(self.id);
        let Some(n) = nodes.get(self.head.node) else {
            return;
        };
        if lo != hi {
            return self.run(doc, |d, id| d.delete(id, lo, hi));
        }
        let h = self.head;
        if atom(n) {
            return self.run(doc, |d, id| keys::remove_atom(d, id, h.node, !back));
        }
        let (len, text) = (n.text.len(), &n.text);
        let range = match (back, unit) {
            _ if back && h.at == 0 => {
                return self.run(doc, |d, id| keys::backspace_start(d, id, h.node));
            }
            _ if !back && h.at == len => {
                return self.run(doc, |d, id| keys::delete_end(d, id, h.node));
            }
            (true, Unit::Grapheme) => keys::prev_grapheme(text, h.at)..h.at,
            (false, Unit::Grapheme) => h.at..keys::next_grapheme(text, h.at),
            (true, Unit::Word) => keys::prev_word(text, h.at)..h.at,
            (false, Unit::Word) => h.at..keys::next_word(text, h.at),
            (true, Unit::Line) => 0..h.at,
            (false, Unit::Line) => h.at..len,
        };
        let (from, to) = (
            Pos {
                node: h.node,
                at: range.start,
            },
            Pos {
                node: h.node,
                at: range.end,
            },
        );
        if unit == Unit::Grapheme {
            // A character or so joins the typing run before it.
            if let Some(at) = doc.delete(self.id, from, to) {
                self.caret_to(doc, at);
            }
        } else {
            self.run(doc, |d, id| d.delete(id, from, to));
        }
    }

    pub fn enter(&mut self, doc: &mut Document, soft: bool) {
        if self.cell.is_some() {
            return self.cell_enter(doc, soft);
        }
        let (lo, hi) = self.sel();
        self.run(doc, |d, id| {
            let at = if lo == hi { lo } else { d.delete(id, lo, hi)? };
            Some(keys::enter(d, id, at, soft).unwrap_or(at))
        });
    }

    /// Leaves the code block the caret is in for the paragraph below it.
    pub fn exit_block(&mut self, doc: &mut Document) {
        let n = self.head.node;
        if self.cell.is_some() {
            return self.exit_table(doc);
        }
        if self.cell.is_none()
            && matches!(
                doc.nodes(self.id).get(n).map(|x| &x.kind),
                Some(Kind::Code { .. })
            )
        {
            self.run(doc, |d, id| keys::exit_after(d, id, n));
        }
    }

    pub fn tab(&mut self, doc: &mut Document, outdent: bool) {
        if self.cell.is_some() {
            return self.cell_step(doc, false, outdent);
        }
        let (lo, hi) = self.sel();
        doc.page_undo_boundary(self.id);
        let sel = keys::tab(doc, self.id, lo, hi, outdent);
        doc.page_undo_boundary(self.id);
        if let Some((a, h)) = sel {
            let backwards = order(self.anchor) > order(self.head);
            let (a, h) = if backwards { (h, a) } else { (a, h) };
            self.caret_to(doc, h);
            self.anchor = clamp(doc.nodes(self.id), a);
            self.remember(doc);
        }
    }

    /// Flips the mark for typing at a collapsed caret, else sets it on the selection, or clears it when the whole selection has it.
    pub fn toggle(&mut self, doc: &mut Document, mark: Mark) {
        if self.cell.is_some() {
            return self.toggle_cells(doc, mark);
        }
        let nodes = doc.nodes(self.id);
        if !nodes.get(self.head.node).is_some_and(|n| n.kind.is_rich()) {
            return;
        }
        let (lo, hi) = self.sel();
        if lo == hi {
            let on = !mark.get(&self.marks);
            return mark.put(&mut self.marks, on);
        }
        let on = !keys::all_marked(nodes, lo, hi, |m| mark.get(m));
        doc.page_undo_boundary(self.id);
        doc.set_marks(self.id, lo, hi, &mark.edit(on));
        doc.page_undo_boundary(self.id);
        self.remember(doc);
    }

    /// Sets a run value on the selection, or on what is typed next at a caret.
    pub fn restyle(&mut self, doc: &mut Document, edit: MarkEdit) {
        if let Some(c) = &self.cell
            && c.from.is_none()
            && self.cell_sel().is_empty()
        {
            let marks = edit.apply(self.shown_marks(doc));
            if let Some(cell) = &mut self.cell {
                cell.marks = Some(marks);
            }
            return;
        }
        if self.cell.is_some() {
            return self.format_cells(doc, &edit);
        }
        if self.collapsed() {
            self.marks = edit.apply(std::mem::take(&mut self.marks));
            return;
        }
        let (lo, hi) = self.sel();
        doc.page_undo_boundary(self.id);
        doc.set_marks(self.id, lo, hi, &edit);
        doc.page_undo_boundary(self.id);
        self.remember(doc);
    }

    /// The run values the toolbar shows: typing marks at a caret, else those of the first selected character.
    pub fn shown_marks(&self, doc: &Document) -> Marks {
        match &self.cell {
            Some(c) if c.from.is_none() && self.cell_sel().is_empty() => c
                .marks
                .clone()
                .unwrap_or_else(|| inherit(&self.runs_here(doc), c.head)),
            Some(_) => marks_at(&self.runs_here(doc), self.cell_sel().start),
            None if self.collapsed() => self.marks.clone(),
            None => marks_at(&self.runs_here(doc), self.sel().0.at),
        }
    }

    /// The marked runs of the text holding the caret, or the start of the selection.
    fn runs_here(&self, doc: &Document) -> Vec<(usize, Marks)> {
        match &self.cell {
            Some(c) => self.table(doc).map_or_else(Vec::new, |t| {
                t.content(c.row, c.col).runs().into_iter().collect()
            }),
            None => doc
                .nodes(self.id)
                .get(self.sel().0.node)
                .map_or_else(Vec::new, |n| n.marks.clone()),
        }
    }

    /// Ticks or unticks the task whose box, hung left of its first line, is at `p`.
    fn toggle_checkbox(&mut self, doc: &mut Document, laid: &Laid, p: [f32; 2]) -> bool {
        if let Some(cr) = laid.cell_at(p) {
            return self.toggle_cell_checkbox(doc, laid, cr, p);
        }
        let node = laid.hit(p).pos.node;
        let Some(&Kind::Task { level, checked }) =
            doc.nodes(self.id).get(node).map(|n| &n.kind)
        else {
            return false;
        };
        let on_box = laid.caret(Pos { node, at: 0 }, false).is_some_and(|c| {
            (c.x - CHECKBOX_REACH..c.x).contains(&p[0]) && (c.y..c.y + c.h).contains(&p[1])
        });
        if on_box {
            let kind = Kind::Task {
                level,
                checked: !checked,
            };
            doc.page_undo_boundary(self.id);
            doc.set_node_kind(self.id, node, kind);
            doc.page_undo_boundary(self.id);
            self.seen = doc.blocks_rev();
        }
        on_box
    }

    /// The address to open for the link at the caret.
    pub fn link_here(&self, doc: &Document) -> Option<String> {
        let at = self.cell.as_ref().map_or(self.head.at, |c| c.head);
        openable(marks_at(&self.runs_here(doc), at).link()?)
    }

    /// Makes the node the caret is in `kind`, or a paragraph when it already is.
    pub fn block(&mut self, doc: &mut Document, kind: Kind) {
        let n = self.head.node;
        let Some(cur) = doc
            .nodes(self.id)
            .get(n)
            .filter(|x| x.kind.is_rich() && self.cell.is_none())
            .map(|x| x.kind.clone())
        else {
            return;
        };
        let kind = keys::block_kind(&cur, kind);
        let at = self.head;
        self.run(doc, |d, id| d.set_node_kind(id, n, kind).map(|()| at));
    }

    pub fn undo(&mut self, doc: &mut Document, redo: bool) {
        let before = doc.nodes(self.id).to_vec();
        if !doc.page_undo(self.id, redo) {
            return;
        }
        let nodes = doc.nodes(self.id);
        let at = changed_at(&before, nodes);
        let in_table = self.cell.is_some()
            && at.is_none_or(|p| {
                matches!(nodes.get(p.node).map(|n| &n.kind), Some(Kind::Table(_)))
            });
        if in_table {
            self.marked = None;
            self.sync(doc);
        } else {
            self.caret_to(doc, at.unwrap_or(self.head));
        }
    }

    /// The open slash menu: the typed slash and the commands matching it.
    pub fn slash(&self, doc: &Document) -> Option<(slash::Active, Vec<&'static slash::Item>)> {
        if !self.collapsed() || self.cell.is_some() || self.marked.is_some() {
            return None;
        }
        let n = self.nodes(doc).get(self.head.node)?;
        let a = slash::find(self.head.node, n, self.head.at)?;
        let items = slash::filter(slash::items(), &a);
        (self.slash_off != Some((n.id, a.range.start)) && !items.is_empty())
            .then_some((a, items))
    }

    pub fn dismiss_slash(&mut self, doc: &Document) {
        self.slash_off = self
            .slash(doc)
            .and_then(|(a, _)| Some((self.nodes(doc).get(a.node)?.id, a.range.start)));
    }

    /// Clears the slash and applies the command to the node it was typed in, as one undo step.
    pub fn pick_slash(&mut self, doc: &mut Document, a: &slash::Active, item: &slash::Item) {
        use slash::Action;
        let (id, node) = (self.id, a.node);
        let at = Pos {
            node,
            at: a.range.start,
        };
        doc.page_undo_boundary(id);
        doc.delete(
            id,
            at,
            Pos {
                node,
                at: a.range.end,
            },
        );
        let empty = doc.nodes(id).get(node).is_none_or(|n| n.text.is_empty());
        let mut mark = None;
        let caret = match &item.action {
            Action::Kind(k) => doc
                .set_node_kind(id, node, k.clone())
                .map(|()| Pos { node, at: 0 })
                .or(Some(at)),
            Action::Mark(m) => {
                mark = Some(*m);
                Some(at)
            }
            Action::Date(days, time) => {
                doc.insert(id, at, &slash::now_text(*days, *time), &self.marks)
            }
            Action::Link => doc.insert(id, at, "link", &self.marks).map(|_| at),
            Action::Table => {
                let table = if empty { node } else { node + 1 };
                doc.insert_table(id, node + 1, 1, 2)
                    .filter(|_| !empty || doc.remove_node(id, node).is_some())
                    .map(|_| Pos { node: table, at: 0 })
            }
            Action::PageBreak => {
                let br = if empty && doc.set_node_kind(id, node, Kind::Break).is_some() {
                    Some(node)
                } else {
                    doc.insert_node(id, node + 1, NodeData::new(Kind::Break))
                };
                br.and_then(|b| keys::exit_after(doc, id, b))
            }
            Action::Image => {
                let kind = Kind::Figure {
                    src: String::new(),
                    alt: String::new(),
                    width: None,
                    aspect: None,
                    caption: String::new().into(),
                };
                let fig = if empty && doc.set_node_kind(id, node, kind.clone()).is_some() {
                    Some(node)
                } else {
                    doc.insert_node(id, node + 1, NodeData::new(kind))
                };
                fig.map(|f| Pos { node: f, at: 0 })
            }
        };
        doc.page_undo_boundary(id);
        let Some(p) = caret else {
            return self.remember(doc);
        };
        self.caret_to(doc, p);
        match &item.action {
            Action::Table => {
                self.enter_cell(doc, p.node, 0, 0, CellAt::Start);
            }
            Action::Link => self.open_link(
                doc,
                Pos { node, at: at.at },
                Pos {
                    node,
                    at: at.at + 4,
                },
            ),
            _ => {}
        }
        if let Some(m) = mark {
            m.put(&mut self.marks, true);
        }
    }

    /// Opens the language menu of the code block `id` on its current language, or closes it when it is already open there.
    pub fn toggle_language(&mut self, doc: &Document, node: usize) {
        let Some(n) = self.nodes(doc).get(node) else {
            return;
        };
        let Kind::Code { lang, .. } = &n.kind else {
            return;
        };
        let pick = highlight::options(lang).iter().position(|r| r.1 == lang);
        self.lang_menu = pick
            .filter(|_| self.lang_menu.is_none_or(|m| m.id != n.id))
            .map(|pick| LangMenu { id: n.id, pick });
    }

    /// The open language menu: its rows as (label, value) and the picked one.
    pub fn language_menu<'a>(
        &self,
        doc: &'a Document,
    ) -> Option<(LangMenu, usize, LangRows<'a>)> {
        let m = self.lang_menu?;
        let node = self.nodes(doc).iter().position(|n| n.id == m.id)?;
        let Kind::Code { lang, .. } = &self.nodes(doc)[node].kind else {
            return None;
        };
        Some((m, node, highlight::options(lang)))
    }

    pub fn move_language(&mut self, doc: &Document, by: isize) {
        if let Some((m, _, rows)) = self.language_menu(doc) {
            self.lang_menu = Some(LangMenu {
                pick: (m.pick as isize + by).rem_euclid(rows.len() as isize) as usize,
                ..m
            });
        }
    }

    /// Applies the row `at` (default the picked one) to the block as its own undo step and closes the menu.
    pub fn pick_language(&mut self, doc: &mut Document, at: Option<usize>) -> bool {
        let Some((m, node, rows)) = self.language_menu(doc) else {
            return false;
        };
        let lang = rows[at.unwrap_or(m.pick).min(rows.len() - 1)].1.to_owned();
        doc.page_undo_boundary(self.id);
        doc.set_node_kind(self.id, node, Kind::Code { lang, id: None });
        doc.page_undo_boundary(self.id);
        self.remember(doc);
        true
    }
}
