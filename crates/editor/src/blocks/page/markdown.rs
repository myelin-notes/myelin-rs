use std::ops::Range;

use myelin_core::table::EMBED;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use super::highlight::{COMMENT, highlight};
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
    pub size: f32,
    pub line_h: f32,
    pub top: f32,
    pub bottom: f32,
    pub src: Range<usize>,
    pub widget: Option<Widget>,
    /// Inline math: rendered offset of its placeholder character and the LaTeX.
    pub objects: Vec<(usize, String)>,
    /// Accent (index into `CALLOUT_KINDS`) and the id shared by the paragraphs of one callout.
    pub callout: Option<(u8, usize)>,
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
        Self { role, text: String::new(), runs: Vec::new(), marker: None, indent: 0.0, quote: 0, size, line_h, top, bottom, src: src..src, widget: None, objects: Vec::new(), callout: None, lang: None, map: Vec::new() }
    }

    pub fn blank(at: usize) -> Self {
        Self::new(Role::Body, at)
    }

    /// Rendered offset for a source byte; inside syntax that is not rendered it lands at the end of the text before it.
    pub fn rendered_at(&self, src: usize) -> usize {
        let i = self.map.partition_point(|(_, s)| *s <= src);
        let Some(&(r, s)) = i.checked_sub(1).and_then(|i| self.map.get(i)) else { return 0 };
        let end = self.map.get(i).map_or(self.text.len(), |m| m.0);
        (r + src - s).min(end)
    }

    /// The paragraph with its markdown syntax visible: the source lines it covers become its text, and the markers are dimmed.
    pub fn reveal(&self, src: &str) -> Para {
        let a = line_start(src, self.src.start);
        let b = self.src.end.max(a);
        let mut p = if matches!(self.role, Role::Rule | Role::Break) { Para::new(Role::Body, a) } else { self.clone() };
        if self.role == Role::Widget {
            let body = Para::new(Role::Body, a);
            (p.role, p.size, p.line_h, p.top, p.bottom) = (body.role, body.size, body.line_h, body.top, body.bottom);
        }
        (p.widget, p.lang) = (None, None);
        p.objects.clear();
        let marker = Style { mono: self.role == Role::Code, dim: true, ..Style::default() };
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
                let at = s + r - self.map[i].0;
                match self.objects.iter().find(|o| o.0 == r).filter(|_| style.obj != 0) {
                    // The `$`s stay syntax; the formula between them is source.
                    Some((_, m)) => pieces.push((at + 1, m.len(), Style::default())),
                    None => pieces.push((at, n, style)),
                }
                r += n;
            }
        }
        let (mut runs, mut cursor): (Vec<(usize, Style)>, usize) = (Vec::new(), a);
        let mut push = |n: usize, st: Style| match runs.last_mut() {
            Some((len, last)) if *last == st => *len += n,
            _ if n > 0 => runs.push((n, st)),
            _ => {}
        };
        match &self.widget {
            // The fence lines are syntax, the lines between them are the source.
            Some(Widget::Math(_) | Widget::Mermaid(_)) => {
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
            }
            Some(Widget::Figure { .. }) => push(b - a, Style::default()),
            None => {
                for (start, n, st) in pieces {
                    let (start, end) = (start.max(cursor), (start + n).min(b));
                    if end > start {
                        push(start - cursor, marker);
                        push(end - start, st);
                        cursor = end;
                    }
                }
                push(b - cursor, marker);
            }
        }
        p.text = src[a..b].to_owned();
        p.runs = runs;
        p.map = vec![(0, a)];
        p.src = a..b;
        p.marker = None;
        if self.marker.is_some() {
            p.indent = (p.indent - INDENT).max(0.0);
        }
        p
    }

    /// Source byte for a rendered offset; offsets inside an escape or entity land at its start.
    pub fn source_at(&self, rendered: usize) -> usize {
        if rendered == 0 {
            return self.src.start;
        }
        if rendered >= self.text.len() {
            return self.src.end;
        }
        let i = self.map.partition_point(|(r, _)| *r <= rendered);
        self.map.get(i.wrapping_sub(1)).map_or(self.src.start, |(r, s)| (s + rendered - r).min(self.src.end))
    }
}

#[derive(Default)]
struct Parse {
    out: Vec<Para>,
    cur: Option<Para>,
    lists: Vec<Option<u64>>,
    quote: u8,
    marker: Option<String>,
    bold: u32,
    italic: u32,
    strike: u32,
    link: u32,
    underline: u32,
    callouts: Vec<Option<(u8, usize)>>,
    /// The next paragraph opens a callout, and the one being built does.
    pending_head: bool,
    head: bool,
    /// The head paragraph has not broken its first line yet.
    head_open: bool,
    /// Inside the image that makes the current paragraph a figure.
    fig: bool,
    obj_next: bool,
    last_end: usize,
    html: Option<(String, usize)>,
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

fn finish_code(p: &mut Para) {
    if p.text.ends_with('\n') {
        p.text.pop();
    }
    if p.lang.as_deref() == Some("mermaid") {
        let body = Para::new(Role::Widget, p.src.start);
        (p.role, p.size, p.line_h, p.top, p.bottom) = (body.role, body.size, body.line_h, body.top, body.bottom);
        p.widget = Some(Widget::Mermaid(std::mem::take(&mut p.text)));
        p.runs.clear();
        p.map.clear();
        return;
    }
    p.indent += CODE_PAD;
    p.runs.clear();
    for &(n, tint) in highlight(p.lang.as_deref().unwrap_or(""), &p.text).iter() {
        let st = Style { mono: true, tint, italic: tint == COMMENT, ..Style::default() };
        match p.runs.last_mut() {
            Some((len, last)) if *last == st => *len += n,
            _ => p.runs.push((n, st)),
        }
    }
}

impl Parse {
    fn depth(&self) -> f32 {
        (self.lists.len() as u8 + self.quote) as f32 * INDENT
    }

    fn begin(&mut self, role: Role, src: usize) {
        self.flush(None);
        self.underline = 0;
        self.head = std::mem::take(&mut self.pending_head) && role == Role::Body;
        self.head_open = self.head;
        let mut p = Para::new(role, src);
        p.callout = self.callouts.iter().rev().find_map(|c| *c);
        (p.indent, p.quote, p.marker) = (self.depth(), self.quote, self.marker.take());
        if !self.lists.is_empty() && role == Role::Body {
            p.bottom = ITEM_GAP;
        }
        self.cur = Some(p);
    }

    fn flush(&mut self, end: Option<usize>) {
        let Some(mut p) = self.cur.take() else { return };
        if std::mem::take(&mut self.head)
            && let (Some(c), Some((_, n))) = (p.callout, callout_marker(&p.text))
        {
            let tint = CALLOUT_TINT + c.0;
            let title = p.text.find('\n').unwrap_or(p.text.len()).max(n);
            restyle(&mut p.runs, 0, n, |s| (s.tint, s.dim) = (tint, true));
            restyle(&mut p.runs, n, title, |s| (s.tint, s.bold) = (tint, true));
        }
        self.head_open = false;
        if p.role == Role::Code {
            finish_code(&mut p);
        }
        p.src.end = end.unwrap_or(self.last_end).max(p.src.start);
        if !p.text.is_empty() || p.marker.is_some() || p.role == Role::Code || p.widget.is_some() {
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
            mono: mono || p.role == Role::Code,
            strike: self.strike > 0,
            link: self.link > 0,
            underline: self.underline > 0,
            obj: u16::from(std::mem::take(&mut self.obj_next)),
            tint: 0,
            dim: false,
        };
        p.map.push((p.text.len(), src.start));
        p.text.push_str(s);
        match p.runs.last_mut() {
            Some((n, st)) if *st == style => *n += s.len(),
            _ => p.runs.push((s.len(), style)),
        }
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
        if t.contains('\n') || formula(t, false).is_none() {
            return self.text(&src[r.clone()], r, false);
        }
        if self.cur.is_none() {
            self.begin(Role::Body, r.start);
        }
        let at = self.cur.as_ref().map_or(0, |p| p.text.len());
        self.obj_next = true;
        self.text(OBJECT_CHAR, r, false);
        if let Some(p) = self.cur.as_mut() {
            p.objects.push((at, t.to_owned()));
        }
    }

    fn solid(&mut self, role: Role, src: &Range<usize>) {
        self.flush(None);
        let mut p = Para::new(role, src.start);
        (p.src, p.indent) = (src.clone(), self.depth());
        self.out.push(p);
    }
}

pub fn line_start(src: &str, at: usize) -> usize {
    src[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Like `parse`, but paragraphs touching the selection show their syntax, and a caret between paragraphs gets a blank one to sit on.
pub fn parse_live(src: &str, anchor: usize, head: usize) -> Vec<Para> {
    let mut paras = parse(src);
    let (lo, hi) = (anchor.min(head), anchor.max(head));
    let mut at_head = false;
    for p in &mut paras {
        if line_start(src, p.src.start) <= hi && lo <= p.src.end {
            if !matches!(p.role, Role::Table(_)) {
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

/// Table embeds split the source; each becomes a `Role::Table` para and the text around it is parsed on its own.
pub fn parse(src: &str) -> Vec<Para> {
    let mut out = parse_blocks(src);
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

fn parse_blocks(src: &str) -> Vec<Para> {
    if !src.contains(EMBED) {
        return parse_text(src);
    }
    let (mut out, mut at) = (Vec::new(), 0);
    let chunk = |out: &mut Vec<Para>, from: usize, to: usize| {
        for mut p in parse_text(&src[from..to]) {
            p.src = p.src.start + from..p.src.end + from;
            p.map.iter_mut().for_each(|m| m.1 += from);
            out.push(p);
        }
    };
    for (n, (i, _)) in src.match_indices(EMBED).enumerate() {
        chunk(&mut out, at, i);
        let mut t = Para::new(Role::Table(n), i);
        t.src = i..i + 1;
        out.push(t);
        at = i + 1;
    }
    chunk(&mut out, at, src.len());
    out
}

fn parse_text(src: &str) -> Vec<Para> {
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_MATH;
    let mut s = Parse::default();
    for (ev, r) in Parser::new_ext(src, opts).into_offset_iter() {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => s.begin(Role::Body, r.start),
                Tag::Heading { level, .. } => s.begin(Role::Heading(level as u8), r.start),
                Tag::CodeBlock(kind) => {
                    s.begin(Role::Code, r.start);
                    if let (CodeBlockKind::Fenced(info), Some(p)) = (&kind, s.cur.as_mut()) {
                        p.lang = info.split_whitespace().next().map(str::to_owned);
                    }
                }
                Tag::BlockQuote(_) => {
                    s.flush(None);
                    s.quote += 1;
                    let rest = src[r.start..].strip_prefix('>').map(|t| t.strip_prefix(' ').unwrap_or(t));
                    let kind = rest.and_then(callout_marker).map(|(name, _)| (callout_kind(name), r.start));
                    s.pending_head = kind.is_some();
                    s.callouts.push(kind);
                }
                Tag::Image { dest_url, title, .. } => {
                    if s.alone(src, &r) {
                        s.widget(Widget::Figure { src: dest_url.to_string(), alt: String::new(), caption: title.to_string() }, r.end);
                        s.fig = true;
                    } else {
                        // ponytail: an image beside other text is link-styled alt text, not drawn inline.
                        s.link += 1;
                    }
                }
                Tag::List(start) => {
                    s.flush(None);
                    s.lists.push(start);
                }
                Tag::Item => {
                    s.flush(None);
                    s.marker = Some(match s.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}.", *n - 1)
                        }
                        _ => "\u{2022}".into(),
                    });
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
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::TableHead | TagEnd::TableRow => s.flush(Some(r.end)),
                TagEnd::Item => {
                    if s.cur.is_none() && s.marker.is_some() {
                        s.begin(Role::Body, r.start);
                    }
                    s.flush(None);
                }
                TagEnd::BlockQuote(_) => {
                    s.flush(None);
                    s.quote -= 1;
                    s.callouts.pop();
                }
                TagEnd::Image => {
                    if !std::mem::take(&mut s.fig) {
                        s.link -= 1;
                    }
                }
                TagEnd::List(_) => {
                    s.flush(None);
                    s.lists.pop();
                    if let (true, Some(p)) = (s.lists.is_empty(), s.out.last_mut()) {
                        p.bottom = PARA_GAP;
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
            Event::DisplayMath(t) => {
                if s.alone(src, &r) {
                    s.widget(Widget::Math(t.trim_matches(['\n', '\r']).to_owned()), r.end);
                } else {
                    s.text(&src[r.clone()], &r, false);
                }
            }
            Event::Html(t) => match &mut s.html {
                Some((h, _)) => h.push_str(&t),
                None => s.text(&t, &r, false),
            },
            Event::Code(t) => {
                let ticks = src[r.clone()].bytes().take_while(|b| *b == b'`').count();
                s.text(&t, &(r.start + ticks..r.end), true);
            }
            Event::SoftBreak if s.cur.as_ref().is_some_and(|p| p.widget.is_some()) => s.flush(None),
            Event::SoftBreak => {
                let head = std::mem::take(&mut s.head_open);
                s.text(if head { "\n" } else { " " }, &r, false);
            }
            Event::HardBreak => {
                s.head_open = false;
                s.text("\n", &r, false);
            }
            Event::Rule => s.solid(Role::Rule, &r),
            Event::TaskListMarker(done) => {
                let m = Some(if done { "\u{2611}" } else { "\u{2610}" }.into());
                // In a loose list the item's paragraph has already started and taken the bullet.
                match s.cur.as_mut().filter(|p| p.text.is_empty()) {
                    Some(p) => p.marker = m,
                    None => s.marker = m,
                }
            }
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
