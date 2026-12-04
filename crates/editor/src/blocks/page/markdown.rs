use std::ops::Range;

use myelin_core::table::EMBED;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use super::{
    highlight::{COMMENT, highlight},
    syntax::{Fence, Kind, Row, fence_open, is_rule, lang, prefix, quote_run, scan},
};
use crate::blocks::latex::formula;

pub const PAGE_BREAK: &str = "<!-- pagebreak -->";
pub const INDENT: f32 = 24.0;
pub const BODY_SIZE: f32 = 16.0;
pub const LINE_H: f32 = 26.0;
const BODY: f32 = BODY_SIZE;
const LINE: f32 = LINE_H;
const PARA_GAP: f32 = 14.4;
const ITEM_GAP: f32 = 4.0;
const TABLE_GAP: f32 = 19.2;
pub const CODE_PAD: f32 = 12.0;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub strike: bool,
    pub link: bool,
    pub underline: bool,
    /// Syntax token class (`highlight`) or callout accent (`CALLOUT_TINT + kind`); 0 is the ink.
    pub tint: u8,
    /// An inline object standing in for one placeholder character: 1 from the parser, then its advance in quarter pixels once laid out.
    pub obj: u16,
    /// Markdown syntax shown while its paragraph is being edited.
    pub dim: bool,
}

pub const CALLOUT_TINT: u8 = 16;
pub const OBJECT_CHAR: &str = "\u{a0}";

/// A block that renders as a picture while the selection is outside it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Widget {
    Math(String),
    Mermaid(String),
    Figure { src: String, alt: String, caption: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
    Body,
    Heading(u8),
    Code,
    Rule,
    Break,
    Widget,
    /// The nth table embed of the page; its para covers the embed byte.
    Table(usize),
}

/// A formula inside a paragraph: its placeholder character in the text and the LaTeX, and the `$x$` it is in the source, whose `$`s are hidden.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inline {
    pub at: usize,
    pub latex: String,
    pub src: Range<usize>,
}

impl Inline {
    /// The source between the `$`s, where a popover edits it.
    pub fn body(&self) -> Range<usize> {
        self.src.start + 1..self.src.end - 1
    }
}

/// One block of rendered text: markdown syntax is stripped, and `map` ties rendered offsets back to the source.
#[derive(Clone, Debug)]
pub struct Para {
    pub role: Role,
    pub text: String,
    /// Byte lengths covering `text`.
    pub runs: Vec<(usize, Style)>,
    pub marker: Option<String>,
    /// Horizontal offset of the text from the content edge; list markers hang in it.
    pub indent: f32,
    pub quote: u8,
    /// Source bytes of the first line's block prefix (or of a code block's opening fence), which is never shown: rendered offset 0 is `src.start + lead`. Zero when pulldown parsed the block.
    pub lead: usize,
    /// Source bytes of a code block's closing fence, likewise hidden: the text ends at `src.end - trail`.
    pub trail: usize,
    pub size: f32,
    pub line_h: f32,
    pub top: f32,
    pub bottom: f32,
    pub src: Range<usize>,
    pub widget: Option<Widget>,
    pub objects: Vec<Inline>,
    /// Accent of a `> [!type]` callout (see `callout_kind`).
    pub callout: Option<u8>,
    pub lang: Option<String>,
    map: Vec<(usize, usize)>,
}

impl Para {
    fn new(role: Role, src: usize) -> Self {
        let (size, line_h, top, bottom) = match role {
            Role::Body => (BODY, LINE, 0.0, PARA_GAP),
            Role::Heading(l) => {
                let (em, lh) = [(2.35, 42.0), (1.8, 32.0), (1.4, 25.0), (1.15, 28.0), (1.0, LINE), (1.0, LINE)][usize::from(l.clamp(1, 6)) - 1];
                (BODY * em, lh, 1.35 * BODY * em, 0.5 * BODY * em)
            }
            Role::Code => (14.0, 22.0, 0.0, PARA_GAP),
            Role::Rule => (BODY, 1.0, 1.15 * BODY, 1.15 * BODY),
            Role::Break => (BODY, 0.0, 0.0, 0.0),
            Role::Widget => (BODY, LINE, 0.0, PARA_GAP),
            Role::Table(_) => (BODY, LINE, TABLE_GAP, TABLE_GAP),
        };
        Self { role, text: String::new(), runs: Vec::new(), marker: None, indent: 0.0, quote: 0, lead: 0, trail: 0, size, line_h, top, bottom, src: src..src, widget: None, objects: Vec::new(), callout: None, lang: None, map: Vec::new() }
    }

    pub fn blank(at: usize) -> Self {
        Self::new(Role::Body, at)
    }

    /// Rendered offset for a source byte; inside syntax that is not rendered it lands at the end of the text before it.
    pub fn rendered_at(&self, src: usize) -> usize {
        // Inside a formula's source the caret is a popover's, and the text sees it after the picture.
        if let Some(o) = self.objects.iter().find(|o| o.src.start < src && src < o.src.end) {
            return o.at + OBJECT_CHAR.len();
        }
        let i = self.map.partition_point(|(_, s)| *s <= src);
        let Some(&(r, s)) = i.checked_sub(1).and_then(|i| self.map.get(i)) else { return 0 };
        let end = self.map.get(i).map_or(self.text.len(), |m| m.0);
        (r + src - s).min(end)
    }

    /// The paragraph with its inline markdown syntax visible: the source lines it covers become its text, and the markers are dimmed; block prefixes stay hidden and formulas stay pictures. Display math is never revealed.
    pub fn reveal(&self, src: &str) -> Para {
        if matches!(self.widget, Some(Widget::Math(_))) {
            return self.clone();
        }
        let a = line_start(src, self.src.start);
        let b = self.src.end.max(a);
        let mut p = if matches!(self.role, Role::Rule | Role::Break) { Para::new(Role::Body, a) } else { self.clone() };
        if self.role == Role::Widget {
            let body = Para::new(Role::Body, a);
            (p.role, p.size, p.line_h, p.top, p.bottom) = (body.role, body.size, body.line_h, body.top, body.bottom);
        }
        (p.widget, p.lang) = (None, None);
        p.objects.clear();
        let marker = Style { dim: true, ..Style::default() };
        let mut pieces: Vec<(usize, usize, Style)> = Vec::new();
        let (mut run, mut run_from) = (0, 0);
        for (i, &(r, s)) in self.map.iter().enumerate() {
            let end = self.map.get(i + 1).map_or(self.text.len(), |m| m.0);
            let mut r = r;
            while r < end {
                while run < self.runs.len() && run_from + self.runs[run].0 <= r {
                    run_from += self.runs[run].0;
                    run += 1;
                }
                let Some(&(len, style)) = self.runs.get(run) else { break };
                let n = (run_from + len).min(end) - r;
                if style.obj == 0 {
                    pieces.push((s + r - self.map[i].0, n, style));
                }
                r += n;
            }
        }
        // The source that becomes text: a block prefix is left out of each line.
        let segs: Vec<Range<usize>> = if self.lead == 0 {
            std::iter::once(a..b).collect()
        } else {
            let mut at = a;
            src[a..b]
                .split('\n')
                .map(|l| {
                    let seg = at + prefix(l).len..(at + l.len() + 1).min(b);
                    at += l.len() + 1;
                    seg
                })
                .collect()
        };
        let (mut text, mut map, mut runs) = (String::new(), Vec::new(), Vec::new());
        let mut push = |n: usize, st: Style| push_run(&mut runs, n, st);
        match &self.widget {
            // ponytail: a diagram still reveals its fences and source in place; move it to the formula's popover to match.
            Some(Widget::Mermaid(_)) => {
                let body = &src[a..b];
                let (open, close) = (body.find('\n').map_or(body.len(), |i| i + 1), body.rfind('\n').map_or(0, |i| i + 1));
                let code = Style { mono: true, ..Style::default() };
                if open <= close {
                    push(open, marker);
                    push(close - open, code);
                    push(body.len() - close, marker);
                } else {
                    push(body.len(), code);
                }
                (text, map) = (body.to_owned(), vec![(0, a)]);
            }
            Some(Widget::Figure { .. } | Widget::Math(_)) => {
                push(b - a, Style::default());
                (text, map) = (src[a..b].to_owned(), vec![(0, a)]);
            }
            None => {
                for seg in &segs {
                    // Each formula's source is cut out of the text and stands as one placeholder character.
                    let mut cursor = seg.start;
                    let inside = self.objects.iter().filter(|o| seg.start <= o.src.start && o.src.end <= seg.end);
                    for hole in inside.map(Some).chain([None]) {
                        let to = hole.map_or(seg.end, |o| o.src.start);
                        if to > cursor {
                            map.push((text.len(), cursor));
                            text.push_str(&src[cursor..to]);
                            let mut at = cursor;
                            for &(start, n, st) in &pieces {
                                let (start, end) = (start.max(at), (start + n).min(to));
                                if end > start {
                                    push(start - at, marker);
                                    push(end - start, st);
                                    at = end;
                                }
                            }
                            push(to - at, marker);
                        }
                        if let Some(o) = hole {
                            map.push((text.len(), o.src.start));
                            p.objects.push(Inline { at: text.len(), ..o.clone() });
                            text.push_str(OBJECT_CHAR);
                            push(OBJECT_CHAR.len(), Style { obj: 1, ..Style::default() });
                            cursor = o.src.end;
                        }
                    }
                }
            }
        }
        (p.text, p.map, p.runs, p.src) = (text, map, runs, a..b);
        p
    }

    /// Source byte for a rendered offset; offsets inside an escape or entity land at its start.
    pub fn source_at(&self, rendered: usize) -> usize {
        if rendered == 0 {
            return self.src.start + self.lead;
        }
        if rendered >= self.text.len() {
            return self.src.end - self.trail;
        }
        let i = self.map.partition_point(|(r, _)| *r <= rendered);
        self.map.get(i.wrapping_sub(1)).map_or(self.src.start, |(r, s)| (s + rendered - r).min(self.src.end))
    }
}

#[derive(Default)]
struct Parse {
    out: Vec<Para>,
    cur: Option<Para>,
    bold: u32,
    italic: u32,
    strike: u32,
    link: u32,
    underline: u32,
    /// Inside the image that makes the current paragraph a figure.
    fig: bool,
    obj_next: bool,
    last_end: usize,
    html: Option<(String, usize)>,
    /// The caret, which keeps the formula around it a formula even when it does not lay out.
    hold: Option<usize>,
}

/// Accents of `> [!type]` callouts: blue, teal, green, orange, red, purple, grey.
pub fn callout_kind(name: &str) -> u8 {
    match name.to_ascii_lowercase().as_str() {
        "abstract" | "summary" | "tldr" | "tip" | "hint" | "important" => 1,
        "success" | "check" | "done" => 2,
        "question" | "help" | "faq" | "warning" | "caution" | "attention" => 3,
        "failure" | "fail" | "missing" | "danger" | "error" | "bug" => 4,
        "example" => 5,
        "quote" | "cite" => 6,
        _ => 0,
    }
}

/// The type and byte length of a leading `[!type]` (with an optional fold `+` or `-`).
pub fn callout_marker(text: &str) -> Option<(&str, usize)> {
    let rest = text.strip_prefix("[!")?;
    let n = rest.find(']')?;
    let name = &rest[..n];
    let mut chars = name.chars();
    if !chars.next()?.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    let fold = usize::from(matches!(rest.as_bytes().get(n + 1), Some(b'+' | b'-')));
    Some((name, 2 + n + 1 + fold))
}

/// Applies `f` to the bytes `a..b` of the run list, splitting runs at the edges.
fn restyle(runs: &mut Vec<(usize, Style)>, a: usize, b: usize, f: impl Fn(&mut Style)) {
    let (mut out, mut at) = (Vec::with_capacity(runs.len() + 2), 0);
    for &(len, st) in runs.iter() {
        let end = at + len;
        for (from, to, inside) in [(at, a.clamp(at, end), false), (a.clamp(at, end), b.clamp(at, end), true), (b.clamp(at, end), end, false)] {
            if to > from {
                let mut st = st;
                if inside {
                    f(&mut st);
                }
                match out.last_mut() {
                    Some((n, last)) if *last == st => *n += to - from,
                    _ => out.push((to - from, st)),
                }
            }
        }
        at = end;
    }
    *runs = out;
}

fn push_run(runs: &mut Vec<(usize, Style)>, n: usize, st: Style) {
    match runs.last_mut() {
        Some((len, last)) if *last == st => *len += n,
        _ if n > 0 => runs.push((n, st)),
        _ => {}
    }
}

impl Parse {
    fn begin(&mut self, role: Role, src: usize) {
        self.flush(None);
        self.underline = 0;
        self.cur = Some(Para::new(role, src));
    }

    fn flush(&mut self, end: Option<usize>) {
        let Some(mut p) = self.cur.take() else { return };
        p.src.end = end.unwrap_or(self.last_end).max(p.src.start);
        if !p.text.is_empty() || p.widget.is_some() {
            self.out.push(p);
        }
    }

    fn text(&mut self, s: &str, src: &Range<usize>, mono: bool) {
        if self.fig {
            if let Some(Widget::Figure { alt, .. }) = self.cur.as_mut().and_then(|p| p.widget.as_mut()) {
                alt.push_str(s);
            }
            return;
        }
        // Text after a widget on the following lines starts its own paragraph.
        if self.cur.as_ref().is_some_and(|p| p.widget.is_some()) {
            self.flush(None);
        }
        if self.cur.is_none() {
            self.begin(Role::Body, src.start);
        }
        let p = self.cur.as_mut().unwrap();
        let style = Style {
            bold: self.bold > 0 || matches!(p.role, Role::Heading(_)),
            italic: self.italic > 0,
            mono,
            strike: self.strike > 0,
            link: self.link > 0,
            underline: self.underline > 0,
            obj: u16::from(std::mem::take(&mut self.obj_next)),
            tint: 0,
            dim: false,
        };
        p.map.push((p.text.len(), src.start));
        p.text.push_str(s);
        push_run(&mut p.runs, s.len(), style);
        self.last_end = src.end;
    }

    /// Whether the construct at `r` is all that its paragraph holds on its lines.
    fn alone(&self, src: &str, r: &Range<usize>) -> bool {
        self.cur.as_ref().is_some_and(|p| p.text.is_empty() && p.widget.is_none() && p.src.start == r.start) && src[r.end..].lines().next().is_none_or(|l| l.trim().is_empty())
    }

    fn widget(&mut self, w: Widget, end: usize) {
        let body = Para::new(Role::Widget, 0);
        let p = self.cur.as_mut().unwrap();
        (p.role, p.size, p.line_h, p.top, p.bottom) = (body.role, body.size, body.line_h, body.top, body.bottom);
        p.widget = Some(w);
        self.last_end = end;
    }

    fn inline_math(&mut self, t: &str, r: &Range<usize>, src: &str) {
        let edited = self.hold.is_some_and(|h| r.start < h && h < r.end);
        // A `$` after another one is part of a `$$` run, which opens nothing.
        let doubled = r.start > 0 && src.as_bytes()[r.start - 1] == b'$';
        if doubled || t.contains('\n') || (formula(t, false).is_none() && !edited) {
            return self.text(&src[r.clone()], r, false);
        }
        if self.cur.is_none() {
            self.begin(Role::Body, r.start);
        }
        let at = self.cur.as_ref().map_or(0, |p| p.text.len());
        self.obj_next = true;
        self.text(OBJECT_CHAR, r, false);
        if let Some(p) = self.cur.as_mut() {
            p.objects.push(Inline { at, latex: t.to_owned(), src: r.clone() });
        }
    }

    fn solid(&mut self, role: Role, src: &Range<usize>) {
        self.flush(None);
        let mut p = Para::new(role, src.start);
        p.src = src.clone();
        self.out.push(p);
    }
}

pub fn line_start(src: &str, at: usize) -> usize {
    src[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Like `parse`, but paragraphs touching the selection show their syntax, and a caret between paragraphs gets a blank one to sit on.
pub fn parse_live(src: &str, anchor: usize, head: usize) -> Vec<Para> {
    let mut paras = parse_with(src, Some(head));
    let (lo, hi) = (anchor.min(head), anchor.max(head));
    let mut at_head = false;
    for p in &mut paras {
        if line_start(src, p.src.start) <= hi && lo <= p.src.end {
            if !matches!(p.role, Role::Table(_) | Role::Code) {
                *p = p.reveal(src);
            }
            at_head |= p.src.start <= head && head <= p.src.end;
        }
    }
    if !at_head {
        let i = paras.partition_point(|p| p.src.start <= head);
        paras.insert(i, Para::blank(head));
    }
    paras
}

/// A formula whose source the selection is in, which a popover edits: the source between its delimiters.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Nested {
    pub body: Range<usize>,
    pub display: bool,
}

/// The formula holding all of `sel` in its body.
pub fn nested_in(paras: &[Para], sel: Range<usize>) -> Option<Nested> {
    let contains = |b: &Range<usize>| b.start <= sel.start && sel.end <= b.end;
    paras.iter().find_map(|p| match &p.widget {
        Some(Widget::Math(_)) => Some(p.src.start + p.lead..p.src.end - p.trail).filter(contains).map(|body| Nested { body, display: true }),
        _ => p.objects.iter().map(Inline::body).find(contains).map(|body| Nested { body, display: false }),
    })
}

/// `nested_in` for the page as it parses with the caret at `hold`, which keeps a formula that does not lay out an object while it is edited.
pub fn nested_at(src: &str, hold: usize, sel: Range<usize>) -> Option<Nested> {
    nested_in(&parse_with(src, Some(hold)), sel)
}

/// Table embeds split the source; each becomes a `Role::Table` para and the text around it is parsed on its own.
pub fn parse(src: &str) -> Vec<Para> {
    parse_with(src, None)
}

fn parse_with(src: &str, hold: Option<usize>) -> Vec<Para> {
    let mut out = parse_blocks(src, hold);
    add_empties(src, &mut out);
    out
}

/// Paragraphs are separated by `\n\n`, so each further `\n\n` in a run of blank lines is an empty paragraph (what Enter on an empty one makes).
fn add_empties(src: &str, paras: &mut Vec<Para>) {
    let gap = |from: usize, to: usize, prev: bool, next: bool| -> Vec<Para> {
        let k = match src.get(from..to) {
            Some(g) if g.bytes().all(|b| b == b'\n') => to - from,
            _ => return Vec::new(),
        };
        let n = match (prev, next) {
            (true, true) => (k / 2).saturating_sub(1),
            (false, false) => if k >= 2 { k / 2 + 1 } else { 0 },
            _ => k / 2,
        };
        let first = if prev { from + 2 } else { from };
        (0..n).map(|j| Para::blank(first + 2 * j)).collect()
    };
    let mut out = Vec::with_capacity(paras.len());
    let mut end = 0;
    let mut prev = false;
    for p in paras.drain(..) {
        let to = line_start(src, p.src.start);
        out.extend(gap(end.min(to), to, prev, true));
        end = p.src.end.max(end);
        prev = true;
        out.push(p);
    }
    out.extend(gap(end, src.len(), prev, false));
    *paras = out;
}

fn parse_blocks(src: &str, hold: Option<usize>) -> Vec<Para> {
    let rows = scan(src, hold);
    let (mut out, mut tables, mut from, mut i) = (Vec::new(), 0, 0, 0);
    while i < rows.len() {
        let r = &rows[i];
        // A fence line that opens no block (never closed, or under the caret) is text that pulldown must not take for a fence.
        let loose = r.fence == Fence::None && fence_open(&src[r.at.clone()]).is_some();
        if r.pre.kind == Kind::Plain && !loose && !r.fence.opens() {
            i += 1;
            continue;
        }
        chunk(src, from..r.at.start, hold, &mut tables, &mut out);
        let n = match r.pre.kind {
            _ if r.fence.opens() => rows[i..].iter().position(|r| r.fence.closes()).map_or(1, |k| k + 1),
            Kind::Quote => quote_run(&rows, i).len(),
            _ => 1,
        };
        out.push(if matches!(r.fence, Fence::Math(_)) {
            math(src, &rows[i..i + n])
        } else if r.fence.opens() {
            code(src, &rows[i..i + n])
        } else if loose {
            let mut p = literal(&src[r.at.clone()], false);
            shift(&mut p, r.at.start);
            p.src = r.at.clone();
            p
        } else {
            block(src, &rows[i..i + n], hold)
        });
        i += n;
        from = rows.get(i).map_or(src.len(), |r| r.at.start);
    }
    chunk(src, from..src.len(), hold, &mut tables, &mut out);
    for i in 0..out.len() {
        if out[i].marker.is_some() && out.get(i + 1).is_none_or(|n| n.marker.is_none()) {
            out[i].bottom = PARA_GAP;
        }
    }
    out
}

fn shift(p: &mut Para, by: usize) {
    p.src = p.src.start + by..p.src.end + by;
    p.map.iter_mut().for_each(|m| m.1 += by);
    p.objects.iter_mut().for_each(|o| o.src = o.src.start + by..o.src.end + by);
}

/// Lines pulldown parses; table embeds split them, and each becomes a `Role::Table` para numbered across the whole page.
fn chunk(src: &str, range: Range<usize>, hold: Option<usize>, tables: &mut usize, out: &mut Vec<Para>) {
    let text = |out: &mut Vec<Para>, from: usize, to: usize| {
        let mut ps = parse_text(&src[from..to], 0, hold.and_then(|h| h.checked_sub(from)));
        ps.iter_mut().for_each(|p| shift(p, from));
        // Whatever pulldown reads as markup without text (a bare `#` or `-`, a reference definition, a setext underline) shows as typed.
        let (mut lost, mut k, mut line) = (Vec::new(), 0, from);
        for l in src[from..to].split_inclusive('\n') {
            let text = l.trim_end_matches(['\n', '\r']);
            while ps.get(k).is_some_and(|p| p.src.end <= line) {
                k += 1;
            }
            if !text.trim().is_empty() && ps.get(k).is_none_or(|p| p.src.start >= line + text.len()) {
                let mut p = literal(text, false);
                shift(&mut p, line);
                p.src = line..line + text.len();
                lost.push(p);
            }
            line += l.len();
        }
        ps.extend(lost);
        ps.sort_by_key(|p| p.src.start);
        out.extend(ps);
    };
    let mut at = range.start;
    for (i, _) in src[range.clone()].match_indices(EMBED) {
        let i = range.start + i;
        text(out, at, i);
        let mut t = Para::new(Role::Table(*tables), i);
        t.src = i..i + 1;
        out.push(t);
        (*tables, at) = (*tables + 1, i + 1);
    }
    text(out, at, range.end);
}

fn literal(content: &str, bold: bool) -> Para {
    let mut p = Para::new(Role::Body, 0);
    p.text = content.to_owned();
    p.runs = vec![(content.len(), Style { bold, ..Style::default() })];
    p.map = vec![(0, 0)];
    p
}

/// A line's content as a single plain paragraph; anything else (block syntax, a widget, nothing) is shown as typed.
fn part(content: &str, bold: bool, hold: Option<usize>) -> Para {
    if prefix(content).kind == Kind::Plain && !is_rule(content) {
        let mut ps = parse_text(content, u32::from(bold), hold);
        if ps.len() == 1 && ps[0].role == Role::Body && ps[0].widget.is_none() {
            return ps.swap_remove(0);
        }
    }
    literal(content, bold)
}

/// A display formula on its own lines (or on one, `$$x$$`), drawn as a widget: the delimiters are hidden and the caret rests in the body.
fn math(src: &str, rows: &[Row]) -> Para {
    let (first, last) = (&rows[0], &rows[rows.len() - 1]);
    let body = rows.get(1..rows.len() - 1).unwrap_or_default();
    let (start, end) = if rows.len() == 1 { (first.content(), first.at.end - first.tail) } else { (body.first().map_or(last.at.start, |r| r.at.start), body.last().map_or(last.at.start, |r| r.at.end)) };
    let mut p = Para::new(Role::Widget, first.at.start);
    p.src = first.at.start..last.at.end;
    (p.lead, p.trail) = (start - p.src.start, p.src.end - end);
    p.widget = Some(Widget::Math(src[start..end].replace("\r\n", "\n")));
    p
}

/// A closed fenced block: code, whose fences stay hidden, or a mermaid widget.
fn code(src: &str, rows: &[Row]) -> Para {
    let (open, close) = (&rows[0], &rows[rows.len() - 1]);
    let body = &rows[1..rows.len() - 1];
    let lang = lang(&src[open.at.clone()]);
    let mut p = Para::new(Role::Code, open.at.start);
    p.src = open.at.start..close.at.end;
    p.lang = (!lang.is_empty()).then(|| lang.to_owned());
    for (k, r) in body.iter().enumerate() {
        if k > 0 {
            p.text.push('\n');
        }
        p.map.push((p.text.len(), r.at.start));
        p.text.push_str(&src[r.at.clone()]);
    }
    if lang == "mermaid" {
        let w = Para::new(Role::Widget, p.src.start);
        (p.role, p.size, p.line_h, p.top, p.bottom) = (w.role, w.size, w.line_h, w.top, w.bottom);
        p.widget = Some(Widget::Mermaid(std::mem::take(&mut p.text)));
        p.map.clear();
        return p;
    }
    // An empty body with no line of its own sits at the closing fence.
    let start = body.first().map_or(close.at.start, |r| r.at.start);
    let end = body.last().map_or(start, |r| r.at.end);
    (p.lead, p.trail, p.indent) = (start - p.src.start, p.src.end - end, CODE_PAD);
    for &(n, tint) in highlight(lang, &p.text).iter() {
        push_run(&mut p.runs, n, Style { mono: true, tint, italic: tint == COMMENT, ..Style::default() });
    }
    p
}

/// A heading, a list item, or a run of quote lines as one paragraph; the prefixes are hidden and quote lines are joined as in the TS parser.
fn block(src: &str, rows: &[Row], hold: Option<usize>) -> Para {
    let (first, pre) = (&rows[0].at, &rows[0].pre);
    let content = |r: &Row| r.content()..r.at.end;
    let callout = if pre.kind == Kind::Quote { callout_marker(&src[content(&rows[0])]).map(|(name, _)| callout_kind(name)) } else { None };
    let heading = pre.kind == Kind::Heading;
    let mut p = Para::new(if heading { Role::Heading(pre.level) } else { Role::Body }, first.start);
    (p.src.end, p.lead, p.callout) = (rows[rows.len() - 1].at.end, pre.len, callout);
    match pre.kind {
        Kind::Quote => (p.quote, p.indent) = (1, INDENT),
        Kind::Heading => {}
        kind => {
            p.marker = Some(match kind {
                Kind::Bullet => "\u{2022}".into(),
                Kind::Ordered => format!("{}.", pre.number),
                _ if pre.checked => "\u{2611}".into(),
                _ => "\u{2610}".into(),
            });
            (p.indent, p.bottom) = ((f32::from(pre.level) + 1.0) * INDENT, ITEM_GAP);
        }
    }
    for (k, row) in rows.iter().enumerate() {
        let at = content(row);
        if k > 0 {
            let join = if callout.is_some() { "\n" } else { " " };
            p.text.push_str(join);
            push_run(&mut p.runs, join.len(), Style::default());
        }
        if at.is_empty() {
            p.map.push((p.text.len(), at.start));
        } else {
            let line = part(&src[at.clone()], heading, hold.and_then(|h| h.checked_sub(at.start)));
            let r = p.text.len();
            p.map.extend(line.map.iter().map(|&(a, s)| (r + a, at.start + s)));
            p.objects.extend(line.objects.into_iter().map(|o| Inline { at: r + o.at, src: o.src.start + at.start..o.src.end + at.start, ..o }));
            p.text.push_str(&line.text);
            line.runs.into_iter().for_each(|(n, st)| push_run(&mut p.runs, n, st));
        }
    }
    if let (Some(kind), Some((_, n))) = (callout, callout_marker(&p.text)) {
        let tint = CALLOUT_TINT + kind;
        let title = p.text.find('\n').unwrap_or(p.text.len()).max(n);
        restyle(&mut p.runs, 0, n, |s| (s.tint, s.dim) = (tint, true));
        restyle(&mut p.runs, n, title, |s| (s.tint, s.bold) = (tint, true));
    }
    p
}

/// `bold` starts every run bold, for headings.
fn parse_text(src: &str, bold: u32, hold: Option<usize>) -> Vec<Para> {
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_MATH;
    let mut s = Parse { bold, hold, ..Parse::default() };
    for (ev, r) in Parser::new_ext(src, opts).into_offset_iter() {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => s.begin(Role::Body, r.start),
                // Only an indented block is left, which TS treats as text.
                Tag::CodeBlock(_) => s.begin(Role::Body, r.start),
                Tag::Image { dest_url, title, .. } => {
                    if s.alone(src, &r) {
                        s.widget(Widget::Figure { src: dest_url.to_string(), alt: String::new(), caption: title.to_string() }, r.end);
                        s.fig = true;
                    } else {
                        // ponytail: an image beside other text is link-styled alt text, not drawn inline.
                        s.link += 1;
                    }
                }
                Tag::Emphasis => s.italic += 1,
                Tag::Strong => s.bold += 1,
                Tag::Strikethrough => s.strike += 1,
                Tag::Link { .. } => s.link += 1,
                Tag::HtmlBlock => s.html = Some((String::new(), r.start)),
                Tag::TableHead | Tag::TableRow => s.begin(Role::Body, r.start),
                Tag::TableCell if s.cur.as_ref().is_some_and(|p| !p.text.is_empty()) => s.text(" | ", &(r.start..r.start), false),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::CodeBlock => {
                    if let Some(p) = s.cur.as_mut().filter(|p| p.text.ends_with('\n')) {
                        p.text.pop();
                        if let Some(last) = p.runs.last_mut() {
                            last.0 -= 1;
                        }
                        p.runs.retain(|r| r.0 > 0);
                    }
                    s.flush(Some(r.end));
                }
                TagEnd::Paragraph | TagEnd::TableRow => s.flush(Some(r.end)),
                // The delimiter row after the head is syntax, hidden within the head's paragraph.
                TagEnd::TableHead => s.flush(Some(src[r.end..].find('\n').map_or(src.len(), |i| r.end + i))),
                TagEnd::Heading(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::BlockQuote(_) => s.flush(None),
                TagEnd::Image => {
                    if !std::mem::take(&mut s.fig) {
                        s.link -= 1;
                    }
                }
                TagEnd::Emphasis => s.italic -= 1,
                TagEnd::Strong => s.bold -= 1,
                TagEnd::Strikethrough => s.strike -= 1,
                TagEnd::Link => s.link -= 1,
                TagEnd::HtmlBlock => {
                    let Some((html, start)) = s.html.take() else { continue };
                    if html.trim() == PAGE_BREAK {
                        s.solid(Role::Break, &(start..r.end));
                    } else {
                        s.begin(Role::Body, start);
                        s.text(html.trim_end(), &(start..r.end), false);
                        s.flush(Some(r.end));
                    }
                }
                // Typed tables are not embeds; they render as plain ` | ` rows until pasted or inserted from the slash menu.
                TagEnd::Table => {
                    if let Some(p) = s.out.last_mut() {
                        p.bottom = PARA_GAP;
                    }
                }
                _ => {}
            },
            Event::Text(t) => s.text(&t, &r, false),
            Event::InlineHtml(t) => match t.to_ascii_lowercase().as_str() {
                "<u>" => s.underline += 1,
                "</u>" => s.underline = s.underline.saturating_sub(1),
                _ => s.text(&t, &r, false),
            },
            Event::InlineMath(t) => s.inline_math(&t, &r, src),
            // Display math is the scanner's: a `$$` pair pulldown finds anywhere else is text.
            Event::DisplayMath(_) => s.text(&src[r.clone()], &r, false),
            Event::Html(t) => match &mut s.html {
                Some((h, _)) => h.push_str(&t),
                None => s.text(&t, &r, false),
            },
            Event::Code(t) => {
                let ticks = src[r.clone()].bytes().take_while(|b| *b == b'`').count();
                s.text(&t, &(r.start + ticks..r.end), true);
            }
            Event::SoftBreak if s.cur.as_ref().is_some_and(|p| p.widget.is_some()) => s.flush(None),
            Event::SoftBreak => s.text(" ", &r, false),
            Event::HardBreak => s.text("\n", &r, false),
            Event::Rule => s.solid(Role::Rule, &r),
            _ => {}
        }
    }
    s.flush(None);
    for p in &mut s.out {
        while p.src.end > p.src.start && matches!(src.as_bytes()[p.src.end - 1], b'\n' | b'\r') {
            p.src.end -= 1;
        }
    }
    s.out
}
