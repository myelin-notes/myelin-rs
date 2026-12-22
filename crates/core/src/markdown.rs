use std::sync::Arc;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};

use crate::{
    block::Page,
    node::{InlineObject, Kind, Marks, NodeData, Numbering, OBJECT, Pos, push_run},
    table::{Align, CellData, Table},
};

pub const PAGE_BREAK: &str = "<!-- pagebreak -->";

/// The type and byte length of a leading `[!type]` (with an optional fold `+` or `-`).
pub fn callout_marker(text: &str) -> Option<(&str, usize)> {
    let rest = text.strip_prefix("[!")?;
    let n = rest.find(']')?;
    let name = &rest[..n];
    let mut chars = name.chars();
    if !chars.next()?.is_ascii_alphabetic()
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let fold = usize::from(matches!(rest.as_bytes().get(n + 1), Some(b'+' | b'-')));
    Some((name, 2 + n + 1 + fold))
}

enum Solo {
    Math(String),
    Image {
        src: String,
        alt: String,
        caption: String,
    },
}

struct Cur {
    d: NodeData,
    solo: Option<Solo>,
}

struct Img {
    src: String,
    alt: String,
    caption: String,
}

#[derive(Default)]
struct Tb {
    aligns: Vec<Alignment>,
    header: Vec<NodeData>,
    rows: Vec<Vec<NodeData>>,
    row: Vec<NodeData>,
}

#[derive(Default)]
struct Builder {
    out: Vec<NodeData>,
    cur: Option<Cur>,
    bold: u32,
    italic: u32,
    strike: u32,
    underline: u32,
    links: Vec<(Arc<str>, Option<Arc<str>>)>,
    /// An open `[[`: the target, whether an alias follows, and its text.
    wiki: Option<(String, bool, String)>,
    /// One per open list: `Some` when ordered, holding the start its first item takes.
    lists: Vec<Option<Option<u32>>>,
    item: Option<Kind>,
    quote: u32,
    quote_first: bool,
    code: Option<(Kind, String)>,
    html: Option<String>,
    table: Option<Tb>,
    cell: bool,
    img: Option<Img>,
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | OBJECT) {
                ' '
            } else {
                c
            }
        })
        .collect()
}

impl Builder {
    fn marks(&self) -> Marks {
        Marks {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            underline: self.underline > 0,
            ..Marks::default()
        }
        .with(|e| {
            (e.link, e.title) = self
                .links
                .last()
                .map_or((None, None), |(u, t)| (Some(u.clone()), t.clone()));
        })
    }

    fn push_inline(&mut self, object: InlineObject) {
        self.unsolo();
        self.ensure();
        let m = self.marks();
        let c = self.cur.as_mut().unwrap();
        c.d.inline.push((c.d.text.len(), object));
        c.d.text.push(OBJECT);
        push_run(&mut c.d.marks, 1, m);
    }

    fn open(&mut self, kind: Kind) {
        self.flush(false);
        self.cur = Some(Cur {
            d: NodeData::new(kind),
            solo: None,
        });
    }

    fn ensure(&mut self) {
        if self.cur.is_none() {
            let kind = self.item.take().unwrap_or(if self.quote > 0 {
                Kind::Quote { callout: None }
            } else {
                Kind::Para
            });
            self.open(kind);
        }
    }

    fn flush(&mut self, keep: bool) {
        let Some(Cur { mut d, solo }) = self.cur.take() else {
            return;
        };
        match solo {
            Some(Solo::Math(l)) => self.out.push(NodeData::plain(Kind::Math, &l)),
            Some(Solo::Image { src, alt, caption }) => {
                self.out.push(NodeData::new(Kind::Figure {
                    src,
                    alt,
                    width: None,
                    aspect: None,
                    caption: parse_caption(&caption),
                }))
            }
            None if d.text.is_empty() && !keep => {}
            None => {
                if matches!(d.kind, Kind::Quote { .. })
                    && std::mem::take(&mut self.quote_first)
                    && let Some((name, n)) = callout_marker(&d.text)
                {
                    let name = name.to_ascii_lowercase();
                    let rest = d.text[n..].trim_start().len();
                    d = d.slice(d.text.len() - rest, d.text.len());
                    d.kind = Kind::Quote {
                        callout: Some(name),
                    };
                }
                self.out.push(d);
            }
        }
    }

    fn flush_item(&mut self) {
        if let Some(k) = self.item.take() {
            self.flush(false);
            self.out.push(NodeData::new(k));
        }
    }

    fn push_object(&mut self, latex: &str) {
        self.ensure();
        let m = self.marks();
        let c = self.cur.as_mut().unwrap();
        c.d.objects
            .push((c.d.text.len(), sanitize(latex.trim()).trim().to_owned()));
        c.d.text.push(OBJECT);
        push_run(&mut c.d.marks, 1, m);
    }

    fn unsolo(&mut self) {
        match self.cur.as_mut().and_then(|c| c.solo.take()) {
            Some(Solo::Math(l)) => self.push_object(&l),
            Some(Solo::Image { src, alt, .. }) => self.alt_text(&src, &alt),
            None => {}
        }
    }

    fn alt_text(&mut self, src: &str, alt: &str) {
        self.links.push((src.into(), None));
        self.text(alt, false);
        self.links.pop();
    }

    fn text(&mut self, s: &str, code: bool) {
        if let Some((_, buf)) = &mut self.code {
            buf.push_str(s);
        } else if let Some(w) = &mut self.wiki {
            w.2.push_str(s);
        } else if let Some(i) = &mut self.img {
            i.alt.push_str(s);
        } else {
            self.unsolo();
            self.ensure();
            let s = sanitize(s);
            let m = if code {
                Marks {
                    code,
                    ..Marks::default()
                }
            } else {
                self.marks()
            };
            let c = self.cur.as_mut().unwrap();
            c.d.text.push_str(&s);
            push_run(&mut c.d.marks, s.len(), m);
        }
    }

    fn solo_ok(&self) -> bool {
        !self.cell
            && self.cur.as_ref().is_some_and(|c| {
                c.d.kind == Kind::Para && c.d.text.is_empty() && c.solo.is_none()
            })
    }

    fn table_end(&mut self) {
        let Some(t) = self.table.take() else { return };
        self.flush(false);
        let n = t.header.len().max(1);
        let mut cells = Vec::new();
        let mut fix = |row: usize, mut r: Vec<NodeData>| {
            r.resize_with(n, || NodeData::new(Kind::Para));
            r.into_iter()
                .enumerate()
                .map(|(column, d)| {
                    let marked = d.marks.iter().any(|(_, m)| *m != Marks::default());
                    if marked || !d.objects.is_empty() {
                        cells.push(CellData {
                            runs: if marked { d.marks } else { Vec::new() },
                            objects: d.objects,
                            ..CellData::new(row, column)
                        });
                    }
                    d.text
                })
                .collect::<Vec<_>>()
        };
        let align = (0..n)
            .map(|i| match t.aligns.get(i) {
                Some(Alignment::Left) => Align::Left,
                Some(Alignment::Center) => Align::Center,
                Some(Alignment::Right) => Align::Right,
                _ => Align::None,
            })
            .collect();
        let header = fix(0, t.header);
        let rows = t
            .rows
            .into_iter()
            .enumerate()
            .map(|(i, r)| fix(i + 1, r))
            .collect();
        let table = Table {
            align,
            header,
            rows,
            cells,
            ..Table::blank(0, n)
        };
        self.out.push(NodeData::new(Kind::Table(Box::new(table))));
    }

    fn event(&mut self, ev: Event) {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => self.ensure(),
                Tag::Heading { level, .. } => self.open(Kind::Heading(level as u8)),
                Tag::BlockQuote(_) => {
                    self.flush(false);
                    self.quote += 1;
                    self.quote_first = true;
                }
                Tag::CodeBlock(k) => {
                    self.flush(false);
                    let kind = match k {
                        CodeBlockKind::Fenced(info) => {
                            match info.split_whitespace().next().unwrap_or("") {
                                "mermaid" => Kind::Mermaid,
                                lang => Kind::Code {
                                    lang: lang.to_owned(),
                                    id: None,
                                },
                            }
                        }
                        CodeBlockKind::Indented => Kind::Code {
                            lang: String::new(),
                            id: None,
                        },
                    };
                    self.code = Some((kind, String::new()));
                }
                Tag::List(start) => {
                    self.flush_item();
                    self.flush(false);
                    self.lists.push(start.map(|n| u32::try_from(n).ok()));
                }
                Tag::Item => {
                    self.flush(false);
                    let level =
                        (self.lists.len().saturating_sub(1) as u8).min(crate::node::MAX_LEVEL);
                    self.item = Some(match self.lists.last_mut() {
                        Some(Some(start)) => Kind::Ordered {
                            level,
                            start: start.take().unwrap_or(1),
                        },
                        _ => Kind::Bullet { level },
                    });
                }
                Tag::HtmlBlock => {
                    self.flush(false);
                    self.html = Some(String::new());
                }
                Tag::Image {
                    dest_url, title, ..
                } => {
                    self.img = Some(Img {
                        src: dest_url.to_string(),
                        alt: String::new(),
                        caption: title.to_string(),
                    })
                }
                Tag::Emphasis => self.italic += 1,
                Tag::Strong => self.bold += 1,
                Tag::Strikethrough => self.strike += 1,
                Tag::Link {
                    link_type: LinkType::WikiLink { has_pothole },
                    dest_url,
                    ..
                } => self.wiki = Some((dest_url.to_string(), has_pothole, String::new())),
                Tag::Link {
                    dest_url, title, ..
                } => {
                    let title = (!title.is_empty()).then(|| title.as_ref().into());
                    self.links.push((dest_url.as_ref().into(), title));
                }
                Tag::Table(aligns) => {
                    self.flush(false);
                    self.table = Some(Tb {
                        aligns,
                        ..Tb::default()
                    });
                }
                Tag::TableCell => {
                    self.cell = true;
                    self.open(Kind::Para);
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => self.flush(false),
                TagEnd::Heading(_) => self.flush(true),
                TagEnd::BlockQuote(_) => {
                    self.flush(false);
                    self.quote = self.quote.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    if let Some((kind, mut s)) = self.code.take() {
                        s.retain(|c| c != '\r');
                        if s.ends_with('\n') {
                            s.pop();
                        }
                        self.out.push(NodeData::plain(kind, &s));
                    }
                }
                TagEnd::List(_) => drop(self.lists.pop()),
                TagEnd::Item => {
                    self.flush_item();
                    self.flush(false);
                }
                TagEnd::HtmlBlock => {
                    let html = self.html.take().unwrap_or_default();
                    let html = html.trim();
                    if html == PAGE_BREAK {
                        self.out.push(NodeData::new(Kind::Break));
                    } else if !html.is_empty() {
                        self.out.push(NodeData::plain(Kind::Para, &sanitize(html)));
                    }
                }
                TagEnd::Image => {
                    let Some(Img { src, alt, caption }) = self.img.take() else {
                        return;
                    };
                    if self.cell {
                        self.text(&alt, false);
                    } else if self.solo_ok() {
                        self.cur.as_mut().unwrap().solo =
                            Some(Solo::Image { src, alt, caption });
                    } else {
                        self.alt_text(&src, &alt);
                    }
                }
                TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
                TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
                TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
                TagEnd::Link => match self.wiki.take() {
                    None => drop(self.links.pop()),
                    Some((mut title, alias, text)) => {
                        if alias {
                            title = format!("{title}|{text}");
                        }
                        if self.code.is_some() || self.img.is_some() {
                            self.text(&format!("[[{title}]]"), false);
                        } else {
                            self.push_inline(InlineObject::NoteLink {
                                title: sanitize(&title),
                                note_id: None,
                                page_frame_id: None,
                            });
                        }
                    }
                },
                TagEnd::TableCell => {
                    self.cell = false;
                    let d = self.cur.take().map(|c| c.d);
                    if let Some(t) = &mut self.table {
                        let d = d.unwrap_or_else(|| NodeData::new(Kind::Para));
                        let start = d.text.len() - d.text.trim_start().len();
                        t.row.push(d.slice(start, d.text.trim_end().len()));
                    }
                }
                TagEnd::TableHead => {
                    if let Some(t) = &mut self.table {
                        t.header = std::mem::take(&mut t.row);
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = &mut self.table {
                        let r = std::mem::take(&mut t.row);
                        t.rows.push(r);
                    }
                }
                TagEnd::Table => self.table_end(),
                _ => {}
            },
            Event::Text(t) => self.text(&t, false),
            Event::Code(t) => self.text(&t, true),
            Event::InlineMath(t) => {
                if self.img.is_some() || self.code.is_some() {
                    self.text(&format!("${t}$"), false);
                } else {
                    self.unsolo();
                    self.push_object(&t);
                }
            }
            Event::DisplayMath(t) => {
                if self.img.is_some() || self.code.is_some() {
                    self.text(&format!("$${t}$$"), false);
                } else if self.solo_ok() {
                    self.cur.as_mut().unwrap().solo = Some(Solo::Math(t.trim().to_owned()));
                } else {
                    self.unsolo();
                    self.push_object(&t);
                }
            }
            Event::Html(t) => match &mut self.html {
                Some(h) => h.push_str(&t),
                None => self.text(&t, false),
            },
            Event::InlineHtml(t) => match t.to_ascii_lowercase().as_str() {
                "<u>" => self.underline += 1,
                "</u>" => self.underline = self.underline.saturating_sub(1),
                _ => self.text(&t, false),
            },
            Event::HardBreak
                if !self.cell
                    && self.img.is_none()
                    && self.wiki.is_none()
                    && self.cur.as_ref().is_none_or(|c| c.d.kind.is_rich()) =>
            {
                self.push_inline(InlineObject::HardBreak)
            }
            Event::SoftBreak | Event::HardBreak => self.text(" ", false),
            Event::Rule => {
                self.flush(false);
                self.out.push(NodeData::new(Kind::Rule));
            }
            Event::TaskListMarker(checked) => {
                if let Some(Kind::Bullet { level }) = self.item {
                    self.item = Some(Kind::Task { level, checked });
                }
            }
            _ => {}
        }
    }
}

/// A figure caption is one run of inline markdown; anything else stays as typed.
pub(crate) fn parse_caption(md: &str) -> Box<NodeData> {
    let mut nodes = parse(md);
    match &nodes[..] {
        [d] if d.kind == Kind::Para => Box::new(nodes.remove(0)),
        _ => sanitize(md).into(),
    }
}

/// The caption as the inline markdown `parse_caption` reads back.
pub fn caption_source(caption: &NodeData) -> String {
    let mut s = inline(caption, false).replace("\\\n", " ");
    escape_start(&mut s);
    s
}

/// Whether pasted text reads as markdown to the pin (`markdown/paste.ts`): its parser finds a
/// block other than a paragraph.
pub fn is_markdown(text: &str) -> bool {
    let mut previous = None;
    text.split('\n').any(|line| {
        let line = line.trim_end_matches('\r');
        let header = previous.replace(line);
        is_block_line(line)
            || header.is_some_and(|h| is_table_start(h, line))
            || has_image(line)
    })
}

fn is_block_line(line: &str) -> bool {
    let t = line.trim();
    let after = |s: &str| s.starts_with(char::is_whitespace);
    let run = |c: char| t.len() >= 3 && t.chars().all(|x| x == c);
    let indented = line.trim_start();
    let digits = indented.len()
        - indented
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .len();
    let hashes = line.len() - line.trim_start_matches('#').len();
    t == PAGE_BREAK
        || t.starts_with("```")
        || t == "$$"
        || (t.len() > 4 && t.starts_with("$$") && t.ends_with("$$"))
        || run('-')
        || run('*')
        || ((1..=6).contains(&hashes) && after(&line[hashes..]))
        || indented.strip_prefix(['-', '*', '+']).is_some_and(after)
        || (digits > 0 && indented[digits..].strip_prefix('.').is_some_and(after))
        || line.starts_with('>')
}

/// A row with a pipe over a `|---|` divider.
fn is_table_start(row: &str, divider: &str) -> bool {
    let cells = |s: &str| {
        let s = s.trim();
        let s = s.strip_prefix('|').unwrap_or(s);
        let s = s.strip_suffix('|').unwrap_or(s);
        s.replace("\\\\", "").replace("\\|", "").split('|').count()
    };
    let inner = divider.trim();
    let inner = inner.strip_prefix('|').unwrap_or(inner);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    row.contains('|')
        && cells(row) >= 2
        && inner.contains('|')
        && inner.split('|').all(|c| {
            let c = c.trim();
            let c = c.strip_prefix(':').unwrap_or(c);
            let c = c.strip_suffix(':').unwrap_or(c);
            c.len() >= 3 && c.bytes().all(|b| b == b'-')
        })
}

/// An `![alt](src)` anywhere in the line; one pass, however many brackets it has.
fn has_image(line: &str) -> bool {
    let (mut from, mut paren) = (0, 0);
    while let Some(start) = line[from..].find("![").map(|i| from + i) {
        let Some(close) = line[start + 2..].find(']').map(|i| start + 2 + i) else {
            return false;
        };
        from = close + 1;
        if !line[from..].starts_with('(') {
            continue;
        }
        if paren < close + 2 {
            let Some(end) = line[close + 2..].find(')').map(|i| close + 2 + i) else {
                return false;
            };
            paren = end;
        }
        if paren > close + 2 {
            return true;
        }
    }
    false
}

pub fn parse(md: &str) -> Vec<NodeData> {
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_MATH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_WIKILINKS;
    let mut b = Builder::default();
    for ev in Parser::new_ext(md, opts) {
        b.event(ev);
    }
    b.flush_item();
    b.flush(false);
    b.out
}

fn esc(s: &str, table: bool) -> String {
    let cs: Vec<char> = s.chars().collect();
    let word = |j: Option<usize>| {
        j.and_then(|j| cs.get(j))
            .is_some_and(|c| c.is_alphanumeric())
    };
    let mut o = String::new();
    for (i, &c) in cs.iter().enumerate() {
        let intra = c == '_' && word(i.checked_sub(1)) && word(Some(i + 1));
        if matches!(c, '\\' | '`' | '*' | '[' | ']' | '<' | '$' | '~' | '&')
            || (c == '_' && !intra)
            || (table && c == '|')
        {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

fn escape_start(s: &mut String) {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if s.starts_with(['#', '>', '-', '+', '=']) {
        s.insert(0, '\\');
    } else if digits > 0 && s[digits..].starts_with(['.', ')']) {
        s.insert(digits, '\\');
    }
}

fn dest(u: &str) -> String {
    if u.is_empty() || u.contains([' ', '(', ')', '<', '>']) {
        format!("<{}>", u.replace('<', "%3C").replace('>', "%3E"))
    } else {
        u.to_owned()
    }
}

#[derive(Clone, PartialEq)]
enum Key {
    Link(Arc<str>, Option<Arc<str>>),
    Bold,
    Italic,
    Strike,
    Underline,
    Code,
}

fn keys(m: &Marks) -> Vec<Key> {
    let mut k = Vec::new();
    let e = m.extra();
    if let Some(l) = &e.link {
        k.push(Key::Link(l.clone(), e.title.clone()));
    }
    for (on, key) in [
        (m.bold, Key::Bold),
        (m.italic, Key::Italic),
        (m.strike, Key::Strike),
        (m.underline, Key::Underline),
        (m.code, Key::Code),
    ] {
        if on {
            k.push(key);
        }
    }
    k
}

fn inline(d: &NodeData, table: bool) -> String {
    let (mut out, mut held) = (String::new(), String::new());
    let mut stack: Vec<(Key, String)> = Vec::new();
    let mut at = 0;
    for (n, m) in d.runs() {
        let seg = &d.text[at..at + n];
        let start = at;
        at += n;
        if seg.trim().is_empty() && !seg.contains(OBJECT) {
            held.push_str(seg);
            continue;
        }
        let target = keys(&m);
        let common = stack
            .iter()
            .zip(&target)
            .take_while(|(a, b)| a.0 == **b)
            .count();
        while stack.len() > common {
            out.push_str(&stack.pop().unwrap().1);
        }
        out.push_str(&std::mem::take(&mut held));
        let core = seg.trim_start();
        let lead = seg.len() - core.len();
        let body = core.trim_end();
        out.push_str(&seg[..lead]);
        let code = target.contains(&Key::Code);
        for k in &target[common..] {
            let alt = out.ends_with(['*', '_', '~']);
            let (o, c) = match k {
                Key::Bold if alt => ("__".to_owned(), "__".to_owned()),
                Key::Bold => ("**".to_owned(), "**".to_owned()),
                Key::Italic if alt => ("_".to_owned(), "_".to_owned()),
                Key::Italic => ("*".to_owned(), "*".to_owned()),
                Key::Strike => ("~~".to_owned(), "~~".to_owned()),
                Key::Underline => ("<u>".to_owned(), "</u>".to_owned()),
                Key::Link(u, title) => {
                    let title = title.as_deref().map_or_else(String::new, |t| {
                        format!(" \"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""))
                    });
                    ("[".to_owned(), format!("]({}{title})", dest(u)))
                }
                Key::Code => {
                    let ticks = body.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1;
                    let fence = "`".repeat(ticks);
                    let pad = if body.starts_with('`') || body.ends_with('`') {
                        " "
                    } else {
                        ""
                    };
                    (format!("{fence}{pad}"), format!("{pad}{fence}"))
                }
            };
            out.push_str(&o);
            stack.push((k.clone(), c));
        }
        if code {
            out.push_str(body);
        } else {
            let base = start + lead;
            let mut cur = 0;
            for (i, _) in body.match_indices(OBJECT) {
                out.push_str(&esc(&body[cur..i], table));
                match d.objects.iter().find(|(o, _)| *o == base + i) {
                    Some((_, l)) => out.push_str(&format!("${l}$")),
                    None => match d.inline.iter().find(|(o, _)| *o == base + i) {
                        Some((_, InlineObject::HardBreak)) if !table => out.push_str("\\\n"),
                        Some((_, InlineObject::Mention { label, .. })) => {
                            out.push('@');
                            out.push_str(&esc(label, table));
                        }
                        Some((_, InlineObject::NoteLink { title, .. })) => {
                            out.push_str(&format!("[[{title}]]"))
                        }
                        _ => out.push(' '),
                    },
                }
                cur = i + 1;
            }
            out.push_str(&esc(&body[cur..], table));
        }
        held = core[body.len()..].to_owned();
    }
    while let Some((_, c)) = stack.pop() {
        out.push_str(&c);
    }
    out.push_str(&held);
    out
}

fn fence(text: &str, info: &str) -> String {
    let ticks = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or(0)
        .max(2)
        + 1;
    let f = "`".repeat(ticks);
    format!("{f}{info}\n{text}\n{f}")
}

/// A cell's blocks, joined by `<br>` as the TS editor writes them.
fn gfm_cell(t: &Table, row: usize, col: usize) -> String {
    let blocks = t.blocks(row, col).into_iter().map(|d| {
        let s = match d.kind {
            Kind::Code { .. } | Kind::Math | Kind::Mermaid => d.text.replace('\n', "<br>"),
            _ => inline(&d, false).replace("\\\n", " ").replace('\n', "<br>"),
        };
        s.replace('\r', " ").replace('|', "\\|")
    });
    blocks.collect::<Vec<_>>().join("<br>")
}

fn gfm(t: &Table) -> String {
    if t.columns.is_empty() {
        return String::new();
    }
    let n = t.columns.len();
    let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
    // Covered positions are left out and the row padded at its end, which the TS parser does on import.
    let row = |r: usize| {
        let mut cells: Vec<String> = (0..n)
            .filter(|&c| t.anchor(r, c) == (r, c))
            .map(|c| gfm_cell(t, r, c))
            .collect();
        cells.resize(n, String::new());
        line(cells)
    };
    let delim = t.align.iter().map(|a| {
        match a {
            Align::None => "---",
            Align::Left => ":---",
            Align::Center => ":---:",
            Align::Right => "---:",
        }
        .to_owned()
    });
    let mut out = vec![row(0), line(delim.collect())];
    out.extend((1..t.row_count()).map(row));
    out.join("\n")
}

fn family(k: &Kind) -> Option<bool> {
    match k {
        Kind::Bullet { .. } | Kind::Task { .. } => Some(false),
        Kind::Ordered { .. } => Some(true),
        _ => None,
    }
}

fn separator(prev: &NodeData, cur: &NodeData) -> &'static str {
    match (&prev.kind, &cur.kind) {
        (p, c) if family(p).is_some() && family(p) == family(c) => "\n",
        (Kind::Quote { .. }, Kind::Quote { callout: None }) => "\n>\n",
        _ => "\n\n",
    }
}

/// The inverse of `parse`; empty paragraphs are left out since markdown cannot hold them.
pub fn write(nodes: &[NodeData]) -> String {
    let (mut out, mut nums, mut prev) =
        (String::new(), Numbering::default(), None::<&NodeData>);
    for d in nodes {
        // A nested list that does not begin at 1 cannot interrupt the item above it.
        let detached = matches!(&d.kind, Kind::Ordered { start, level } if *start != 1
            && nums.starts_run(&d.kind)
            && matches!(prev.map(|p| &p.kind), Some(Kind::Ordered { level: above, .. }) if above < level));
        let number = nums.step(&d.kind);
        let s = match &d.kind {
            Kind::Para if d.text.is_empty() => continue,
            Kind::Para => {
                let mut s = inline(d, false);
                escape_start(&mut s);
                s
            }
            Kind::Heading(l) => format!("{} {}", "#".repeat(*l as usize), inline(d, false))
                .replace("\\\n", " ")
                .trim_end()
                .to_owned(),
            Kind::Quote { callout } => {
                let tag = callout
                    .as_ref()
                    .map_or(String::new(), |c| format!("[!{c}] "));
                format!("> {tag}{}", inline(d, false)).trim_end().to_owned()
            }
            Kind::Bullet { level } | Kind::Ordered { level, .. } | Kind::Task { level, .. } => {
                let l = *level as usize;
                let marker = match &d.kind {
                    Kind::Ordered { .. } => format!("{number}. "),
                    Kind::Task { checked, .. } => {
                        format!("- [{}] ", if *checked { 'x' } else { ' ' })
                    }
                    _ => "- ".to_owned(),
                };
                format!("{}{marker}{}", "    ".repeat(l), inline(d, false))
                    .trim_end()
                    .to_owned()
            }
            Kind::Code { lang, .. } => fence(&d.text, lang),
            // `$$` inside the source would end the block early, so it is written as a code block instead.
            Kind::Math if d.text.contains("$$") => fence(&d.text, "latex"),
            Kind::Math => format!("$$\n{}\n$$", d.text),
            Kind::Mermaid => fence(&d.text, "mermaid"),
            Kind::Figure {
                src, alt, caption, ..
            } => {
                let caption = caption_source(caption);
                let title = if caption.is_empty() {
                    String::new()
                } else {
                    format!(
                        " \"{}\"",
                        caption.replace('\\', "\\\\").replace('"', "\\\"")
                    )
                };
                format!("![{}]({}{title})", esc(alt, false), dest(src))
            }
            Kind::Rule => "---".into(),
            Kind::Break => PAGE_BREAK.into(),
            Kind::Table(t) => gfm(t),
        };
        if let Some(p) = prev {
            out.push_str(if detached { "\n\n" } else { separator(p, d) });
        }
        out.push_str(&s);
        prev = Some(d);
    }
    out
}

impl Page {
    /// The markdown of a range of nodes; the first and last text nodes are trimmed to it, and a last non-text node it only reaches the start of is left out.
    pub fn markdown(&self, from: Pos, to: Pos) -> String {
        write(&self.selected_nodes(from, to))
    }

    pub fn selected_nodes(&self, from: Pos, to: Pos) -> Vec<NodeData> {
        if from.node > to.node || to.node >= self.nodes.len() {
            return Vec::new();
        }
        let mut numbers = Numbering::default();
        for n in &self.nodes[..from.node] {
            numbers.step(&n.kind);
        }
        let mut data = Vec::new();
        for (i, n) in self
            .nodes
            .iter()
            .enumerate()
            .take(to.node + 1)
            .skip(from.node)
        {
            let (s, e) = (
                if i == from.node { from.at } else { 0 },
                if i == to.node { to.at } else { n.text.len() },
            );
            let kept = data.len();
            if !n.kind.is_text() {
                if i == from.node || i < to.node {
                    data.push(n.data());
                }
            } else if s <= e && n.text.is_char_boundary(s) && n.text.is_char_boundary(e) {
                if !(i == to.node && i > from.node && e == 0) {
                    data.push(n.data().slice(s, e));
                }
            } else {
                return Vec::new();
            }
            // A copy that begins inside a run keeps the number it showed there.
            let number = numbers.step(&n.kind);
            if let Some(NodeData {
                kind: Kind::Ordered { start, .. },
                ..
            }) = data.get_mut(kept)
                && i == from.node
            {
                *start = number;
            }
        }
        data
    }
}
