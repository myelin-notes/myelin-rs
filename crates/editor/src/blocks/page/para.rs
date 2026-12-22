use std::sync::{Arc, Mutex};

use myelin_core::{
    block::{Id, LineSpacing},
    node::{InlineObject, Kind, Marks, Node, NodeData, Numbering, OBJECT, cover, push_run},
};

use super::highlight::highlight;

pub const INDENT: f32 = 24.0;
pub const BODY_SIZE: f32 = 16.0;
pub const LINE_H: f32 = 26.0;
const PARA_GAP: f32 = 14.4;
const ITEM_GAP: f32 = 4.0;
const TABLE_GAP: f32 = 19.2;
pub const CODE_PAD: f32 = 14.0;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub strike: bool,
    pub link: bool,
    pub underline: bool,
    /// A level-1 heading: the serif display face, light.
    pub display: bool,
    /// Syntax token class (`highlight`) or callout accent (`CALLOUT_TINT + kind`); 0 is the ink.
    pub tint: u8,
    /// An inline object standing in for one placeholder character: 1 from the adapter, then its advance in quarter pixels once laid out.
    pub obj: u16,
    /// The palette index plus one of a run's own colour; 0 is the block's.
    pub color: u16,
    /// A run's own font size in quarter pixels; 0 is the block's.
    pub size: u16,
    /// A run's own font family (`face_name`); 0 is the block's.
    pub face: u16,
}

impl Style {
    pub fn colored(self) -> Option<u8> {
        self.color.checked_sub(1).map(|c| c as u8)
    }

    pub fn px(self) -> Option<f32> {
        (self.size != 0).then(|| f32::from(self.size) / 4.0)
    }
}

// Families are few and styles are copied per glyph run, so a run holds an index.
static FACES: Mutex<Vec<Arc<str>>> = Mutex::new(Vec::new());

pub fn face_id(family: &str) -> u16 {
    let mut faces = FACES.lock().unwrap_or_else(|e| e.into_inner());
    let at = faces
        .iter()
        .position(|f| &**f == family)
        .unwrap_or_else(|| {
            faces.push(family.into());
            faces.len() - 1
        });
    u16::try_from(at + 1).unwrap_or(0)
}

pub fn face_name(id: u16) -> Option<Arc<str>> {
    let faces = FACES.lock().unwrap_or_else(|e| e.into_inner());
    faces.get(usize::from(id.checked_sub(1)?)).cloned()
}

/// The style a run's own marks ask for; `unit` turns a stored size into pixels.
pub fn mark_style(m: &Marks, unit: f32) -> Style {
    let e = m.extra();
    Style {
        bold: m.bold,
        italic: m.italic,
        mono: m.code,
        strike: m.strike,
        link: e.link.is_some(),
        underline: m.underline,
        color: e.color.map_or(0, |c| u16::from(c) + 1),
        size: e
            .size
            .map_or(0, |s| (f32::from(s) * unit * 4.0).round() as u16),
        face: e.family.as_deref().map_or(0, face_id),
        ..Style::default()
    }
}

/// Stored page sizes are points.
pub const PT_PX: f32 = 4.0 / 3.0;

const MENTION_TINT: u8 = CALLOUT_TINT + 1;

/// What a note link shows: its `|alias`, else the unescaped path and the frame after a `›`.
pub fn note_link_label(title: &str) -> String {
    if let Some((_, alias)) = title.rsplit_once('|')
        && !alias.trim().is_empty()
    {
        return alias.trim().to_owned();
    }
    let mut out = String::new();
    let (mut chars, mut frame) = (title.chars(), false);
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next().unwrap_or(c)),
            '#' if !frame => {
                frame = true;
                out.push_str(" \u{203a} ");
            }
            c => out.push(c),
        }
    }
    out
}

pub const CALLOUT_TINT: u8 = 16;
/// The fill of a code block.
pub const CODE_BG: u8 = 8;
pub const OBJECT_CHAR: &str = "\u{a0}";

/// A node that renders as a picture.
#[derive(Clone, PartialEq, Debug)]
pub enum Widget {
    Math(String),
    Mermaid(String),
    Figure {
        src: String,
        alt: String,
        /// The share of the column the picture takes.
        width: f32,
        aspect: Option<f32>,
        caption: Box<Para>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Role {
    Body,
    Heading(u8),
    Code,
    Rule,
    Break,
    Widget,
    Table,
}

impl Role {
    /// The caret sits on the node as a whole rather than in its text; a page break is skipped.
    pub fn atom(self) -> bool {
        matches!(self, Self::Rule | Self::Widget | Self::Table)
    }
}

/// A formula inside a paragraph: the offset of its placeholder character in the text, and the LaTeX.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inline {
    pub at: usize,
    pub latex: String,
}

/// One node as laid out: `text` is the node's text byte for byte, with `OBJECT` standing in for each formula.
#[derive(Clone, Debug, PartialEq)]
pub struct Para {
    pub id: Id,
    pub rev: u64,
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
    pub widget: Option<Widget>,
    pub objects: Vec<Inline>,
    /// Mentions and note links: the offset of each placeholder and what it shows.
    pub labels: Vec<(usize, String)>,
    /// Accent of a callout (see `callout_kind`).
    pub callout: Option<u8>,
    pub lang: Option<String>,
}

impl Para {
    fn new(role: Role, id: Id, rev: u64) -> Self {
        let (size, line_h, top, bottom) = match role {
            Role::Body => (BODY_SIZE, LINE_H, 0.0, PARA_GAP),
            Role::Heading(l) => {
                let (em, lh) = [
                    (2.35, 42.0),
                    (1.8, 32.0),
                    (1.4, 25.0),
                    (1.15, 28.0),
                    (1.0, LINE_H),
                    (1.0, LINE_H),
                ][usize::from(l.clamp(1, 6)) - 1];
                (
                    BODY_SIZE * em,
                    lh,
                    1.35 * BODY_SIZE * em,
                    0.5 * BODY_SIZE * em,
                )
            }
            Role::Code => (12.5, 20.0, 6.0, 14.0),
            Role::Rule => (BODY_SIZE, 1.0, 1.15 * BODY_SIZE, 1.15 * BODY_SIZE),
            Role::Break => (BODY_SIZE, 0.0, 0.0, 0.0),
            Role::Widget => (BODY_SIZE, LINE_H, 0.0, PARA_GAP),
            Role::Table => (BODY_SIZE, LINE_H, TABLE_GAP, TABLE_GAP),
        };
        Self {
            id,
            rev,
            role,
            text: String::new(),
            runs: Vec::new(),
            marker: None,
            indent: 0.0,
            quote: 0,
            size,
            line_h,
            top,
            bottom,
            widget: None,
            objects: Vec::new(),
            labels: Vec::new(),
            callout: None,
            lang: None,
        }
    }

    /// Plain text drawn as part of this node (a caption, a table cell) with its own size and style.
    pub fn part(&self, text: &str, style: Style, size: f32, line_h: f32) -> Self {
        let mut p = Self::new(Role::Body, self.id, self.rev);
        p.text = text.to_owned();
        if !text.is_empty() {
            p.runs = vec![(text.len(), style)];
        }
        (p.size, p.line_h) = (size, line_h);
        p
    }
}

/// Accents of callouts: blue, teal, green, orange, red, purple, grey.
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

fn rich_runs(n: &Node, bold: bool, display: bool) -> Vec<(usize, Style)> {
    let style = |m: &Marks| {
        let s = mark_style(m, PT_PX);
        Style {
            bold: s.bold || bold,
            display,
            ..s
        }
    };
    let covered = cover(n.text.len(), &n.marks);
    let mut atoms: Vec<_> = n.objects.iter().map(|o| (o.0, None)).collect();
    atoms.extend(n.inline.iter().filter_map(|(at, value)| match value {
        InlineObject::Mention { .. } | InlineObject::NoteLink { .. } => {
            Some((*at, Some(value)))
        }
        _ => None,
    }));
    atoms.sort_unstable_by_key(|a| a.0);
    let (mut out, mut at, mut objects) = (Vec::new(), 0, atoms.into_iter().peekable());
    for (len, m) in covered {
        let (st, end) = (style(&m), at + len);
        let mut cur = at;
        while let Some((o, value)) = objects.next_if(|o| o.0 < end) {
            push_run(&mut out, o - cur, st);
            let mut st = Style { obj: 1, ..st };
            match value {
                Some(InlineObject::NoteLink { .. }) => st.link = true,
                Some(_) => st.tint = MENTION_TINT,
                None => {}
            }
            push_run(&mut out, OBJECT.len_utf8(), st);
            cur = o + OBJECT.len_utf8();
        }
        push_run(&mut out, end - cur, st);
        at = end;
    }
    out
}

pub(super) fn para(n: &Node, number: u32) -> Para {
    let role = match &n.kind {
        Kind::Heading(l) => Role::Heading(*l),
        Kind::Code { .. } => Role::Code,
        Kind::Math | Kind::Mermaid | Kind::Figure { .. } => Role::Widget,
        Kind::Rule => Role::Rule,
        Kind::Break => Role::Break,
        Kind::Table(_) => Role::Table,
        _ => Role::Body,
    };
    let mut p = Para::new(role, n.id, n.rev);
    let list = |p: &mut Para, level: u8, marker: String| {
        p.marker = Some(marker);
        (p.indent, p.bottom) = ((f32::from(level) + 1.0) * INDENT, ITEM_GAP);
    };
    match &n.kind {
        Kind::Para | Kind::Heading(_) => {}
        Kind::Quote { callout } => {
            (p.quote, p.indent, p.callout) = (1, INDENT, callout.as_deref().map(callout_kind))
        }
        Kind::Bullet { level } => list(&mut p, *level, "\u{2022}".into()),
        Kind::Ordered { level, .. } => list(&mut p, *level, format!("{number}.")),
        Kind::Task { level, checked } => list(
            &mut p,
            *level,
            if *checked { "\u{2611}" } else { "\u{2610}" }.into(),
        ),
        Kind::Code { lang, .. } => {
            p.text.clone_from(&n.text);
            (p.indent, p.lang) = (CODE_PAD, Some(lang.clone()).filter(|l| !l.is_empty()));
            for &(len, tint) in highlight(lang, &n.text).iter() {
                push_run(
                    &mut p.runs,
                    len,
                    Style {
                        mono: true,
                        tint,
                        ..Style::default()
                    },
                );
            }
            return p;
        }
        Kind::Math => p.widget = Some(Widget::Math(n.text.clone())),
        Kind::Mermaid => p.widget = Some(Widget::Mermaid(n.text.clone())),
        Kind::Figure {
            src,
            alt,
            width,
            aspect,
            caption,
        } => {
            p.widget = Some(Widget::Figure {
                src: src.clone(),
                alt: alt.clone(),
                width: width.unwrap_or(1.0),
                aspect: *aspect,
                caption: Box::new(caption_para(n, caption)),
            })
        }
        Kind::Rule | Kind::Break | Kind::Table(_) => {}
    }
    if n.kind.is_rich() {
        p.text.clone_from(&n.text);
        for (offset, value) in &n.inline {
            let visible = match value {
                InlineObject::HardBreak => "\n",
                InlineObject::Mention { label, .. } => {
                    p.labels.push((*offset, format!("@{label}")));
                    continue;
                }
                InlineObject::NoteLink { title, .. } => {
                    p.labels.push((*offset, note_link_label(title)));
                    continue;
                }
                InlineObject::Opaque(_) => " ",
            };
            p.text.replace_range(*offset..*offset + 1, visible);
        }
        let title = matches!(n.kind, Kind::Quote { callout: Some(_) });
        p.runs = rich_runs(
            n,
            matches!(n.kind, Kind::Heading(l) if l > 1) || title,
            matches!(n.kind, Kind::Heading(1)),
        );
        if let Some(kind) = p.callout.filter(|_| title) {
            p.runs
                .iter_mut()
                .for_each(|r| r.1.tint = CALLOUT_TINT + kind);
        }
        p.objects = n
            .objects
            .iter()
            .map(|(at, latex)| Inline {
                at: *at,
                latex: latex.clone(),
            })
            .collect();
    }
    p
}

fn caption_para(n: &Node, caption: &NodeData) -> Para {
    let d = caption.clone();
    let node = Node {
        id: n.id,
        rev: n.rev,
        kind: d.kind,
        text: d.text,
        marks: d.marks,
        objects: d.objects,
        inline: d.inline,
        style: Vec::new(),
    };
    let mut p = para(&node, 0);
    p.runs.iter_mut().for_each(|r| r.1.italic = true);
    p
}

/// The factor a line spacing applies to a role's line height.
pub(super) fn spaced(role: Role, spacing: LineSpacing) -> f32 {
    match (role, spacing) {
        (Role::Body, LineSpacing::Compact) => 16. / 22.,
        (Role::Body, LineSpacing::Relaxed) => 26. / 22.,
        (Role::Body, LineSpacing::Double) => 32. / 22.,
        (Role::Heading(level), LineSpacing::Relaxed) => {
            [42. / 38., 32. / 29., 25. / 23.][usize::from(level.clamp(1, 3)) - 1]
        }
        (Role::Heading(level), LineSpacing::Double) => {
            [52. / 38., 40. / 29., 31. / 23.][usize::from(level.clamp(1, 3)) - 1]
        }
        _ => 1.,
    }
}

/// One para per node, in order; ordered lists are numbered by their run at each level, and quotes after a callout carry its accent.
pub fn paras(nodes: &[Node]) -> Vec<Para> {
    paras_with_spacing(nodes, LineSpacing::Normal)
}

pub(super) fn paras_with_spacing(nodes: &[Node], frame_spacing: LineSpacing) -> Vec<Para> {
    let (mut nums, mut out) = (Numbering::default(), Vec::with_capacity(nodes.len()));
    let mut chain = None;
    for (i, n) in nodes.iter().enumerate() {
        let mut p = para(n, nums.step(&n.kind));
        let spacing = n.line_spacing().unwrap_or(frame_spacing);
        p.line_h *= spaced(p.role, spacing);
        match n.kind {
            Kind::Quote { callout: Some(_) } => chain = p.callout,
            Kind::Quote { callout: None }
                if i > 0 && matches!(nodes[i - 1].kind, Kind::Quote { .. }) =>
            {
                p.callout = chain
            }
            _ => chain = None,
        }
        out.push(p);
    }
    for i in 0..out.len() {
        let next = out.get(i + 1);
        let continues = nodes
            .get(i + 1)
            .is_some_and(|n| n.kind == Kind::Quote { callout: None });
        if out[i].marker.is_some() && next.is_none_or(|n| n.marker.is_none()) {
            out[i].bottom = PARA_GAP;
        } else if out[i].quote > 0 && continues {
            out[i].bottom = 0.0;
        }
    }
    out
}
