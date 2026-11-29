use std::ops::Range;

use myelin_core::table::EMBED;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

pub const PAGE_BREAK: &str = "<!-- pagebreak -->";
pub const INDENT: f32 = 24.0;
pub const BODY_SIZE: f32 = 16.0;
pub const LINE_H: f32 = 26.0;
const BODY: f32 = BODY_SIZE;
const LINE: f32 = LINE_H;
const PARA_GAP: f32 = 14.4;
const ITEM_GAP: f32 = 4.0;
const TABLE_GAP: f32 = 19.2;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub strike: bool,
    pub link: bool,
    /// Markdown syntax shown while its paragraph is being edited.
    pub dim: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
    Body,
    Heading(u8),
    Code,
    Rule,
    Break,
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
            Role::Table(_) => (BODY, LINE, TABLE_GAP, TABLE_GAP),
        };
        Self { role, text: String::new(), runs: Vec::new(), marker: None, indent: 0.0, quote: 0, size, line_h, top, bottom, src: src..src, map: Vec::new() }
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
                pieces.push((s + r - self.map[i].0, n, style));
                r += n;
            }
        }
        let (mut runs, mut cursor): (Vec<(usize, Style)>, usize) = (Vec::new(), a);
        let mut push = |n: usize, st: Style| match runs.last_mut() {
            Some((len, last)) if *last == st => *len += n,
            _ if n > 0 => runs.push((n, st)),
            _ => {}
        };
        for (start, n, st) in pieces {
            let (start, end) = (start.max(cursor), (start + n).min(b));
            if end > start {
                push(start - cursor, marker);
                push(end - start, st);
                cursor = end;
            }
        }
        push(b - cursor, marker);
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
    last_end: usize,
    html: Option<(String, usize)>,
}

impl Parse {
    fn depth(&self) -> f32 {
        (self.lists.len() as u8 + self.quote) as f32 * INDENT
    }

    fn begin(&mut self, role: Role, src: usize) {
        self.flush(None);
        let mut p = Para::new(role, src);
        (p.indent, p.quote, p.marker) = (self.depth(), self.quote, self.marker.take());
        if !self.lists.is_empty() && role == Role::Body {
            p.bottom = ITEM_GAP;
        }
        self.cur = Some(p);
    }

    fn flush(&mut self, end: Option<usize>) {
        let Some(mut p) = self.cur.take() else { return };
        if p.role == Role::Code && p.text.ends_with('\n') {
            p.text.pop();
            if let Some(r) = p.runs.last_mut() {
                r.0 -= 1;
            }
        }
        p.src.end = end.unwrap_or(self.last_end).max(p.src.start);
        if !p.text.is_empty() || p.marker.is_some() || p.role == Role::Code {
            self.out.push(p);
        }
    }

    fn text(&mut self, s: &str, src: &Range<usize>, mono: bool) {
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
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut s = Parse::default();
    for (ev, r) in Parser::new_ext(src, opts).into_offset_iter() {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => s.begin(Role::Body, r.start),
                Tag::Heading { level, .. } => s.begin(Role::Heading(level as u8), r.start),
                Tag::CodeBlock(_) => s.begin(Role::Code, r.start),
                Tag::BlockQuote(_) => {
                    s.flush(None);
                    s.quote += 1;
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
            Event::Text(t) | Event::InlineHtml(t) => s.text(&t, &r, false),
            Event::Html(t) => match &mut s.html {
                Some((h, _)) => h.push_str(&t),
                None => s.text(&t, &r, false),
            },
            Event::Code(t) => {
                let ticks = src[r.clone()].bytes().take_while(|b| *b == b'`').count();
                s.text(&t, &(r.start + ticks..r.end), true);
            }
            Event::SoftBreak => s.text(" ", &r, false),
            Event::HardBreak => s.text("\n", &r, false),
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
