use std::{collections::HashMap, ops::Range, sync::Arc};

use yrs::{
    Any, Array, ArrayRef, In, Map, MapPrelim, MapRef, Out, ReadTxn, Text, TextPrelim, TextRef,
    TransactionMut, types::Attrs,
};

use crate::{
    block::{Id, number, string},
    doc::{Marker, TOKEN, ordered},
    table::{self, Table},
};

/// Stands for an inline formula in `Node::text`; one byte, like the embed it mirrors in yrs.
pub const OBJECT: char = '\u{1}';

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Marks {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
    pub code: bool,
    /// Explicitly not bold inside a bold text box.
    #[serde(default)]
    pub unbold: bool,
    #[serde(default)]
    pub unitalic: bool,
    /// The rare values, boxed so a plain run stays small.
    #[serde(default)]
    pub extra: Option<Arc<Extra>>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[serde(default)]
pub struct Extra {
    pub link: Option<Arc<str>>,
    pub title: Option<Arc<str>>,
    /// A palette index; `None` inherits the container's colour.
    pub color: Option<u8>,
    /// Points on a page, pixels in a text box.
    pub size: Option<u16>,
    pub family: Option<Arc<str>>,
}

impl Marks {
    pub fn extra(&self) -> &Extra {
        static NONE: Extra = Extra {
            link: None,
            title: None,
            color: None,
            size: None,
            family: None,
        };
        self.extra.as_deref().unwrap_or(&NONE)
    }

    /// Keeps the all-default case unboxed, so equal marks compare equal.
    pub fn with(mut self, f: impl FnOnce(&mut Extra)) -> Self {
        let mut extra = self.extra().clone();
        f(&mut extra);
        self.extra = (extra != Extra::default()).then(|| Arc::new(extra));
        self
    }

    pub fn link(&self) -> Option<&str> {
        self.extra().link.as_deref()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MarkEdit {
    Bold(bool),
    Italic(bool),
    Strike(bool),
    Underline(bool),
    Code(bool),
    Link(Option<Arc<str>>),
    Color(Option<u8>),
    Size(Option<u16>),
    Family(Option<Arc<str>>),
}

impl MarkEdit {
    fn attr(&self) -> (&'static str, Any) {
        let flag = |k, on: &bool| (k, if *on { Any::Bool(true) } else { Any::Null });
        match self {
            Self::Bold(b) => flag("bold", b),
            Self::Italic(b) => flag("italic", b),
            Self::Strike(b) => flag("strike", b),
            Self::Underline(b) => flag("underline", b),
            Self::Code(b) => flag("code", b),
            Self::Link(l) => (
                "link",
                l.as_ref().map_or(Any::Null, |u| Any::String(u.clone())),
            ),
            Self::Color(c) => ("color", c.map_or(Any::Null, |c| Any::from(f64::from(c)))),
            Self::Size(s) => ("fontSize", s.map_or(Any::Null, |s| Any::from(f64::from(s)))),
            Self::Family(f) => (
                "fontFamily",
                f.as_ref().map_or(Any::Null, |f| Any::String(f.clone())),
            ),
        }
    }

    fn adds(&self) -> bool {
        match self {
            Self::Bold(on)
            | Self::Italic(on)
            | Self::Strike(on)
            | Self::Underline(on)
            | Self::Code(on) => *on,
            Self::Link(v) | Self::Family(v) => v.is_some(),
            Self::Color(v) => v.is_some(),
            Self::Size(v) => v.is_some(),
        }
    }

    /// The marks typing takes after this change at a caret.
    pub fn apply(&self, mut m: Marks) -> Marks {
        match self {
            Self::Code(true) => m = Marks::default(),
            _ if m.code && self.adds() => return m,
            _ => {}
        }
        match self {
            Self::Bold(on) => (m.bold, m.unbold) = (*on, false),
            Self::Italic(on) => (m.italic, m.unitalic) = (*on, false),
            Self::Strike(on) => m.strike = *on,
            Self::Underline(on) => m.underline = *on,
            Self::Code(on) => m.code = *on,
            Self::Link(link) => m = m.with(|e| (e.link, e.title) = (link.clone(), None)),
            Self::Color(color) => m = m.with(|e| e.color = *color),
            Self::Size(size) => m = m.with(|e| e.size = *size),
            Self::Family(family) => m = m.with(|e| e.family = family.clone()),
        }
        m
    }

    pub(crate) fn attrs(&self) -> Attrs {
        let (k, v) = self.attr();
        Attrs::from([(k.into(), v)])
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub enum Prop {
    Num(f64),
    Str(String),
    Bool(bool),
}

pub type Props = Vec<(String, Prop)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pos {
    pub node: usize,
    /// Byte offset in the node's `text`, on a char boundary.
    pub at: usize,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub enum Kind {
    Para,
    Heading(u8),
    Quote {
        callout: Option<String>,
    },
    Bullet {
        level: u8,
    },
    Ordered {
        level: u8,
        /// The first number of a run; ignored on any other item.
        #[serde(default = "one")]
        start: u32,
    },
    Task {
        level: u8,
        checked: bool,
    },
    Code {
        lang: String,
        /// Only a cell block has one, from its first run; a page node's identity is its key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Id>,
    },
    Math,
    Mermaid,
    Figure {
        src: String,
        alt: String,
        /// The share of the column it takes; absent is all of it.
        width: Option<f32>,
        /// Width over height of the loaded picture.
        aspect: Option<f32>,
        caption: Box<NodeData>,
    },
    Rule,
    Break,
    /// Boxed so that other nodes do not pay for a table's size.
    Table(Box<Table>),
}

pub const MAX_LEVEL: u8 = 4;

fn one() -> u32 {
    1
}

impl Kind {
    /// Kinds that own a yrs text.
    pub fn is_text(&self) -> bool {
        !matches!(
            self,
            Self::Figure { .. } | Self::Rule | Self::Break | Self::Table(_)
        )
    }

    /// Kinds whose text carries marks and formulas.
    pub fn is_rich(&self) -> bool {
        matches!(
            self,
            Self::Para
                | Self::Heading(_)
                | Self::Quote { .. }
                | Self::Bullet { .. }
                | Self::Ordered { .. }
                | Self::Task { .. }
        )
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Para => "p",
            Self::Heading(_) => "h",
            Self::Quote { .. } => "quote",
            Self::Bullet { .. } => "bullet",
            Self::Ordered { .. } => "ordered",
            Self::Task { .. } => "task",
            Self::Code { .. } => "code",
            Self::Math => "math",
            Self::Mermaid => "mermaid",
            Self::Figure { .. } => "figure",
            Self::Rule => "rule",
            Self::Break => "break",
            Self::Table(_) => "table",
        }
    }

    pub(crate) fn clamped(mut self) -> Self {
        match &mut self {
            Self::Heading(l) => *l = (*l).clamp(1, 6),
            Self::Bullet { level } | Self::Ordered { level, .. } | Self::Task { level, .. } => {
                *level = (*level).min(MAX_LEVEL)
            }
            _ => {}
        }
        self
    }
}

/// Durable inline atoms occupy one byte in projected text and one unit in Y.Text.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub enum InlineObject {
    HardBreak,
    Mention {
        id: String,
        label: String,
    },
    NoteLink {
        title: String,
        note_id: Option<String>,
        page_frame_id: Option<String>,
    },
    Opaque(Vec<u8>),
}

impl InlineObject {
    /// The source a formula embed has now; `None` for any other value.
    pub(crate) fn latex(value: &Any, attrs: Option<&Attrs>) -> Option<String> {
        let Any::Map(fields) = value else { return None };
        let Some(Any::String(first)) = fields.get("latex") else {
            return None;
        };
        let source = match fields.len() {
            1 => first,
            2 => match attrs.and_then(|a| a.get(table::change_key(value)?.as_str())) {
                Some(Any::String(later)) => later,
                _ if table::change_key(value).is_some() => first,
                _ => return None,
            },
            _ => return None,
        };
        Some(source.to_string())
    }

    pub(crate) fn read(value: &Any) -> Self {
        if let Any::Map(fields) = value {
            let string = |key| match fields.get(key) {
                Some(Any::String(value)) => Some(value.to_string()),
                _ => None,
            };
            match string("type").as_deref() {
                Some("hardBreak") if fields.len() == 1 => return Self::HardBreak,
                Some("mention") if fields.len() == 3 => {
                    if let (Some(id), Some(label)) = (string("id"), string("label")) {
                        return Self::Mention { id, label };
                    }
                }
                Some("noteLink") if fields.len() == 4 => {
                    let optional = |key| match fields.get(key)? {
                        Any::Null => Some(None),
                        Any::String(value) => Some(Some(value.to_string())),
                        _ => None,
                    };
                    if let (Some(title), Some(note_id), Some(page_frame_id)) =
                        (string("title"), optional("noteId"), optional("pageFrameId"))
                    {
                        return Self::NoteLink {
                            title,
                            note_id,
                            page_frame_id,
                        };
                    }
                }
                _ => {}
            }
        }
        let mut encoded = Vec::new();
        value.encode(&mut encoded);
        Self::Opaque(encoded)
    }

    pub(crate) fn wire(&self) -> Option<Any> {
        let fields = match self {
            Self::HardBreak => vec![("type", Any::from("hardBreak"))],
            Self::Mention { id, label } => vec![
                ("type", Any::from("mention")),
                ("id", Any::from(id.as_str())),
                ("label", Any::from(label.as_str())),
            ],
            Self::NoteLink {
                title,
                note_id,
                page_frame_id,
            } => vec![
                ("type", Any::from("noteLink")),
                ("title", Any::from(title.as_str())),
                ("noteId", note_id.as_deref().map_or(Any::Null, Any::from)),
                (
                    "pageFrameId",
                    page_frame_id.as_deref().map_or(Any::Null, Any::from),
                ),
            ],
            Self::Opaque(encoded) => {
                let mut cursor = yrs::encoding::read::Cursor::new(encoded);
                let value = Any::decode(&mut cursor).ok()?;
                let mut json = String::new();
                value.to_json(&mut json);
                if cursor.next != encoded.len()
                    || Any::from_json(&json).ok().as_ref() != Some(&value)
                {
                    return None;
                }
                return Some(value);
            }
        };
        Some(Any::Map(Arc::new(
            fields
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )))
    }

    pub(crate) fn plain(&self) -> &str {
        match self {
            Self::HardBreak => {
                "
"
            }
            Self::Mention { label, .. } => label,
            Self::NoteLink { title, .. } => title,
            Self::Opaque(_) => " ",
        }
    }
}

/// A plain description of a node's content, what markdown parsing produces and what is written into yrs.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct NodeData {
    pub kind: Kind,
    pub text: String,
    /// Byte lengths covering `text`; may be empty (all default) for plain kinds.
    pub marks: Vec<(usize, Marks)>,
    pub objects: Vec<(usize, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inline: Vec<(usize, InlineObject)>,
}

pub fn push_run<T: PartialEq>(runs: &mut Vec<(usize, T)>, n: usize, m: T) {
    match runs.last_mut() {
        Some((len, last)) if *last == m => *len += n,
        _ if n > 0 => runs.push((n, m)),
        _ => {}
    }
}

/// `marks` as runs covering `len` bytes exactly, truncating or padding with the default.
pub fn cover(len: usize, marks: &[(usize, Marks)]) -> Vec<(usize, Marks)> {
    let mut out = Vec::new();
    let mut left = len;
    for (n, m) in marks {
        let n = (*n).min(left);
        push_run(&mut out, n, m.clone());
        left -= n;
    }
    push_run(&mut out, left, Marks::default());
    out
}

/// Numbers ordered list items by their run at each level; feed it every node in order.
#[derive(Clone, Default)]
pub struct Numbering([Option<u32>; MAX_LEVEL as usize + 1]);

impl Numbering {
    /// Whether `k` would be the first item of an ordered run.
    pub fn starts_run(&self, k: &Kind) -> bool {
        matches!(k, Kind::Ordered { level, .. } if self.0[usize::from((*level).min(MAX_LEVEL))].is_none())
    }

    /// The item's number for an ordered node, 0 for anything else.
    pub fn step(&mut self, k: &Kind) -> u32 {
        let (Kind::Bullet { level } | Kind::Ordered { level, .. } | Kind::Task { level, .. }) =
            k
        else {
            self.0 = Default::default();
            return 0;
        };
        let l = usize::from((*level).min(MAX_LEVEL));
        self.0[l + 1..].fill(None);
        self.0[l] = match k {
            Kind::Ordered { start, .. } => {
                Some(self.0[l].map_or(*start, |n| n.saturating_add(1)))
            }
            _ => None,
        };
        self.0[l].unwrap_or(0)
    }
}

impl From<&str> for Box<NodeData> {
    fn from(text: &str) -> Self {
        Box::new(NodeData::plain(Kind::Para, text))
    }
}

impl From<String> for Box<NodeData> {
    fn from(text: String) -> Self {
        text.as_str().into()
    }
}

/// A figure's narrowest share of its column.
pub const MIN_FIGURE_WIDTH: f32 = 0.15;

impl NodeData {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            text: String::new(),
            marks: Vec::new(),
            objects: Vec::new(),
            inline: Vec::new(),
        }
    }

    pub fn plain(kind: Kind, text: &str) -> Self {
        let mut d = Self::new(kind);
        d.text = text.to_owned();
        d.marks = if text.is_empty() {
            Vec::new()
        } else {
            vec![(text.len(), Marks::default())]
        };
        d
    }

    /// The marks as runs covering `text` exactly, padding with the default.
    pub fn runs(&self) -> Vec<(usize, Marks)> {
        cover(self.text.len(), &self.marks)
    }

    /// Every run the node holds, including its caption's and table cells'.
    pub(crate) fn all_marks(&self) -> Vec<&Marks> {
        let mut all: Vec<_> = self.marks.iter().map(|m| &m.1).collect();
        match &self.kind {
            Kind::Figure { caption, .. } => all.extend(caption.all_marks()),
            Kind::Table(t) => all.extend(t.cells.iter().flat_map(|c| &c.runs).map(|r| &r.1)),
            _ => {}
        }
        all
    }

    pub(crate) fn all_marks_mut(&mut self) -> Vec<&mut Marks> {
        let mut all: Vec<_> = self.marks.iter_mut().map(|m| &mut m.1).collect();
        match &mut self.kind {
            Kind::Figure { caption, .. } => all.extend(caption.all_marks_mut()),
            Kind::Table(t) => {
                let runs = t.cells.iter_mut().flat_map(|c| &mut c.runs);
                all.extend(runs.map(|r| &mut r.1));
            }
            _ => {}
        }
        all
    }

    /// The content in `from..to` with the same kind.
    pub fn slice(&self, from: usize, to: usize) -> Self {
        let (from, to) = (
            from.min(self.text.len()),
            to.min(self.text.len()).max(from.min(self.text.len())),
        );
        let mut marks = Vec::new();
        let mut at = 0;
        for (n, m) in self.runs() {
            let (a, b) = (at.max(from), (at + n).min(to));
            if b > a {
                push_run(&mut marks, b - a, m);
            }
            at += n;
        }
        let objects = self
            .objects
            .iter()
            .filter(|(o, _)| (from..to).contains(o))
            .map(|(o, l)| (o - from, l.clone()))
            .collect();
        Self {
            kind: self.kind.clone(),
            text: self.text[from..to].to_owned(),
            marks,
            objects,
            inline: self
                .inline
                .iter()
                .filter(|(offset, _)| (from..to).contains(offset))
                .map(|(offset, value)| (offset - from, value.clone()))
                .collect(),
        }
    }

    pub fn append(&mut self, other: &Self) {
        let base = self.text.len();
        let mut runs = self.runs();
        for (n, m) in other.runs() {
            push_run(&mut runs, n, m);
        }
        self.marks = runs;
        self.text.push_str(&other.text);
        self.objects
            .extend(other.objects.iter().map(|(o, l)| (o + base, l.clone())));
        self.inline.extend(
            other
                .inline
                .iter()
                .map(|(o, value)| (o + base, value.clone())),
        );
    }

    /// The content as another kind's text: formulas flatten to `$latex$` and marks drop going plain, newlines become spaces going rich.
    pub fn retarget(mut self, to: &Kind) -> Self {
        if to.is_rich() && !self.kind.is_rich() {
            self.text = self.text.replace(['\n', '\r'], " ");
            self.marks.clear();
        } else if !to.is_rich() && self.kind.is_rich() {
            let mut text = String::new();
            let mut at = 0;
            for (offset, _) in self.text.match_indices(OBJECT) {
                text.push_str(&self.text[at..offset]);
                if let Some((_, latex)) = self.objects.iter().find(|(o, _)| *o == offset) {
                    text.push_str(&format!("${latex}$"));
                } else if let Some((_, value)) = self.inline.iter().find(|(o, _)| *o == offset)
                {
                    text.push_str(value.plain());
                }
                at = offset + 1;
            }
            text.push_str(&self.text[at..]);
            self.text = text;
            self.marks.clear();
            self.objects.clear();
            self.inline.clear();
        }
        self.kind = to.clone();
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: Id,
    pub kind: Kind,
    pub text: String,
    pub marks: Vec<(usize, Marks)>,
    pub objects: Vec<(usize, String)>,
    pub inline: Vec<(usize, InlineObject)>,
    /// Document-wide counter value when this node's content last changed; never reused.
    pub rev: u64,
    pub style: Props,
}

impl Node {
    pub const LINE_SPACING: &'static str = "lineSpacing";

    pub fn line_spacing(&self) -> Option<crate::block::LineSpacing> {
        self.style.iter().find_map(|(key, value)| match value {
            Prop::Str(value) if key == Self::LINE_SPACING => {
                crate::block::LineSpacing::parse(value)
            }
            _ => None,
        })
    }

    pub fn data(&self) -> NodeData {
        NodeData {
            kind: self.kind.clone(),
            text: self.text.clone(),
            marks: self.marks.clone(),
            objects: self.objects.clone(),
            inline: self.inline.clone(),
        }
    }

    pub(crate) fn same_content(&self, o: &Self) -> bool {
        Self {
            rev: 0,
            ..self.clone()
        } == Self {
            rev: 0,
            ..o.clone()
        }
    }
}

fn flag(a: &Attrs, k: &str) -> Option<bool> {
    match a.get(k) {
        Some(Any::Bool(on)) => Some(*on),
        _ => None,
    }
}

fn non_empty(value: Option<&Any>) -> Option<Arc<str>> {
    match value {
        Some(Any::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn whole(a: &Attrs, k: &str, max: u16) -> Option<u16> {
    let Some(Any::Number(n)) = a.get(k) else {
        return None;
    };
    let n = n.as_f64()?;
    (n.fract() == 0. && (0. ..=f64::from(max)).contains(&n)).then_some(n as u16)
}

pub(crate) fn read_marks(a: &Attrs) -> Marks {
    let (link, title) = match a.get("link") {
        Some(Any::Map(m)) => (non_empty(m.get("href")), non_empty(m.get("title"))),
        other => (non_empty(other), None),
    };
    Marks {
        bold: flag(a, "bold") == Some(true),
        italic: flag(a, "italic") == Some(true),
        strike: flag(a, "strike") == Some(true),
        underline: flag(a, "underline") == Some(true),
        code: flag(a, "code") == Some(true),
        unbold: flag(a, "bold") == Some(false),
        unitalic: flag(a, "italic") == Some(false),
        extra: None,
    }
    .with(|e| {
        e.title = title.filter(|_| link.is_some());
        e.link = link;
        e.color = whole(a, "color", u8::MAX.into()).map(|c| c as u8);
        e.size = whole(a, "fontSize", u16::MAX).filter(|s| *s > 0);
        e.family = non_empty(a.get("fontFamily"));
    })
}

pub(crate) fn mark_attrs(m: &Marks) -> Attrs {
    let mut a = Attrs::new();
    for (k, on, off) in [
        ("bold", m.bold, m.unbold),
        ("italic", m.italic, m.unitalic),
        ("strike", m.strike, false),
        ("underline", m.underline, false),
        ("code", m.code, false),
    ] {
        if on || off {
            a.insert(k.into(), Any::Bool(on));
        }
    }
    let e = m.extra();
    let link = e.link.as_ref().map(|href| match &e.title {
        None => Any::String(href.clone()),
        Some(title) => Any::Map(Arc::new(HashMap::from([
            ("href".to_string(), Any::String(href.clone())),
            ("title".to_string(), Any::String(title.clone())),
        ]))),
    });
    for edit in [
        link.map(|v| ("link", v)),
        e.color.map(|c| MarkEdit::Color(Some(c)).attr()),
        e.size.map(|s| MarkEdit::Size(Some(s)).attr()),
        e.family.clone().map(|f| MarkEdit::Family(Some(f)).attr()),
    ]
    .into_iter()
    .flatten()
    {
        a.insert(edit.0.into(), edit.1);
    }
    a
}

/// Applies one mark change to `range` of shared text. Adding code clears every other mark, and they
/// are not added to code. Imported text can still combine them, so removing one reaches code too.
pub(crate) fn format_marks(
    txn: &mut TransactionMut,
    text: &TextRef,
    range: Range<u32>,
    edit: &MarkEdit,
    attrs: Attrs,
) {
    let len = range.end - range.start;
    match edit {
        MarkEdit::Code(true) => {
            let mut attrs = attrs;
            for k in MARK_KEYS {
                attrs.entry(k.into()).or_insert(Any::Null);
            }
            text.format(txn, range.start, len, attrs);
        }
        _ if !edit.adds() => text.format(txn, range.start, len, attrs),
        _ => {
            let mut at = 0;
            let mut plain: Vec<Range<u32>> = Vec::new();
            for d in text.diff(txn, |_| ()) {
                let n = match &d.insert {
                    Out::Any(Any::String(s)) => s.len() as u32,
                    _ => 1,
                };
                let (s, e) = (range.start.max(at), range.end.min(at + n));
                at += n;
                let code = d
                    .attributes
                    .as_deref()
                    .is_some_and(|a| flag(a, "code") == Some(true));
                if s >= e || code {
                    continue;
                }
                match plain.last_mut() {
                    Some(last) if last.end == s => last.end = e,
                    _ => plain.push(s..e),
                }
            }
            for r in plain {
                text.format(txn, r.start, r.end - r.start, attrs.clone());
            }
        }
    }
}

const MARK_KEYS: [&str; 9] = [
    "bold",
    "italic",
    "strike",
    "underline",
    "code",
    "link",
    "color",
    "fontSize",
    "fontFamily",
];

type Content = (
    String,
    Vec<(usize, Marks)>,
    Vec<(usize, String)>,
    Vec<(usize, InlineObject)>,
);

fn read_text(txn: &impl ReadTxn, t: &TextRef, rich: bool) -> Content {
    let (mut s, mut marks, mut objects, mut inline) =
        (String::new(), Vec::new(), Vec::new(), Vec::new());
    for d in t.diff(txn, |_| ()) {
        let m = if rich {
            d.attributes.as_deref().map(read_marks).unwrap_or_default()
        } else {
            Marks::default()
        };
        match d.insert {
            Out::Any(Any::String(c)) => {
                let c: String = c
                    .chars()
                    .map(|c| {
                        if c == OBJECT || (rich && matches!(c, '\n' | '\r')) {
                            ' '
                        } else {
                            c
                        }
                    })
                    .collect();
                s.push_str(&c);
                push_run(&mut marks, c.len(), m);
            }
            Out::Any(value) => {
                if let Some(latex) = InlineObject::latex(&value, d.attributes.as_deref()) {
                    objects.push((s.len(), latex));
                } else {
                    inline.push((s.len(), InlineObject::read(&value)));
                }
                s.push(OBJECT);
                push_run(&mut marks, 1, m);
            }
            _ => {
                s.push(OBJECT);
                push_run(&mut marks, 1, m);
            }
        }
    }
    if !rich && marks.len() <= 1 {
        marks.clear();
    }
    (s, marks, objects, inline)
}

pub(crate) fn read_prop(v: &Out) -> Option<Prop> {
    match v {
        Out::Any(Any::Number(n)) => n.as_f64().filter(|n| n.is_finite()).map(Prop::Num),
        Out::Any(Any::String(s)) => Some(Prop::Str(s.to_string())),
        Out::Any(Any::Bool(b)) => Some(Prop::Bool(*b)),
        _ => None,
    }
}

/// Node style keys sit flat in the record, so first writes of different keys cannot lose each other.
pub(crate) const STYLE: &str = "style.";

fn read_style(txn: &impl ReadTxn, m: &MapRef) -> Props {
    let mut out: Props = m
        .iter(txn)
        .filter_map(|(k, v)| Some((k.strip_prefix(STYLE)?.to_owned(), read_prop(&v)?)))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub(crate) fn prop_any(p: &Prop) -> Any {
    match p {
        Prop::Num(n) => Any::from(*n),
        Prop::Str(s) => Any::from(s.as_str()),
        Prop::Bool(b) => Any::from(*b),
    }
}

fn level(m: &MapRef, txn: &impl ReadTxn, max: u8, default: u8) -> u8 {
    number(m.get(txn, "level"))
        .filter(|n| n.is_finite())
        .map_or(default, |n| (n as i64).clamp(0, max as i64) as u8)
}

/// The kind of a record without its text or table cells.
pub(crate) fn read_list_kind(txn: &impl ReadTxn, m: &MapRef) -> Kind {
    let level = || level(m, txn, MAX_LEVEL, 0);
    match string(m.get(txn, "kind")).as_deref() {
        Some("bullet") => Kind::Bullet { level: level() },
        Some("ordered") => Kind::Ordered {
            level: level(),
            start: number(m.get(txn, "start"))
                .filter(|n| n.fract() == 0. && (0. ..=f64::from(u32::MAX)).contains(n))
                .map_or(1, |n| n as u32),
        },
        Some("task") => Kind::Task {
            level: level(),
            checked: matches!(m.get(txn, "checked"), Some(Out::Any(Any::Bool(true)))),
        },
        _ => Kind::Para,
    }
}

/// Remote data is untrusted: anything malformed yields `None`.
pub(crate) fn read_node(txn: &impl ReadTxn, id: Id, m: &MapRef) -> Option<Node> {
    let s = |k| string(m.get(txn, k)).unwrap_or_default();
    let kind = match string(m.get(txn, "kind"))?.as_str() {
        "p" => Kind::Para,
        "h" => Kind::Heading(level(m, txn, 6, 1).max(1)),
        "quote" => Kind::Quote {
            callout: Some(s("callout")).filter(|c| !c.is_empty()),
        },
        "bullet" | "ordered" | "task" => read_list_kind(txn, m),
        "code" => Kind::Code {
            lang: s("lang"),
            id: None,
        },
        "math" => Kind::Math,
        "mermaid" => Kind::Mermaid,
        "figure" => Kind::Figure {
            src: match m.get(txn, "src") {
                Some(Out::Any(Any::Buffer(bytes))) => crate::block::media_digest(&bytes)
                    .map(|id| format!("blob:{id}"))
                    .unwrap_or_default(),
                // Only the media buffer is a reference, which is what cleanup counts.
                _ => Some(s("src"))
                    .filter(|src| {
                        let digest = src.strip_prefix("blob:").map(str::to_ascii_lowercase);
                        digest
                            .and_then(|d| crate::block::media_reference(&d))
                            .is_none()
                    })
                    .unwrap_or_default(),
            },
            alt: s("alt"),
            width: number(m.get(txn, "width"))
                .map(|w| w as f32)
                .filter(|w| (MIN_FIGURE_WIDTH..1.).contains(w)),
            aspect: number(m.get(txn, "aspect"))
                .map(|a| a as f32)
                .filter(|a| a.is_finite() && *a > 0.),
            caption: Box::new(read_caption(txn, m)),
        },
        "rule" => Kind::Rule,
        "break" => Kind::Break,
        "table" => Kind::Table(Box::new(table::read_table(txn, m))),
        _ => return None,
    };
    let (text, marks, objects, inline) = if kind.is_text() {
        let Some(Out::YText(t)) = m.get(txn, "text") else {
            return None;
        };
        read_text(txn, &t, kind.is_rich())
    } else {
        Default::default()
    };
    Some(Node {
        id,
        kind,
        text,
        marks,
        objects,
        inline,
        rev: 0,
        style: read_style(txn, m),
    })
}

fn read_caption(txn: &impl ReadTxn, m: &MapRef) -> NodeData {
    let mut d = NodeData::new(Kind::Para);
    if let Some(Out::YText(t)) = m.get(txn, "caption") {
        (d.text, d.marks, d.objects, d.inline) = read_text(txn, &t, true);
    }
    d
}

/// Writes only the part of the caption that differs.
fn set_caption(txn: &mut TransactionMut, m: &MapRef, caption: Option<&NodeData>) {
    let Some(caption) = caption.filter(|c| !c.text.is_empty()) else {
        if m.get(txn, "caption").is_some() {
            m.remove(txn, "caption");
        }
        return;
    };
    let old = read_caption(txn, m);
    let (was, now) = (units(&old), units(caption));
    let shared = |a: &Unit, b: &Unit| a.1 == b.1;
    let start = was
        .iter()
        .zip(&now)
        .take_while(|(a, b)| shared(a, b))
        .count();
    let (was, now) = (&was[start..], &now[start..]);
    let end = was
        .iter()
        .rev()
        .zip(now.iter().rev())
        .take_while(|(a, b)| shared(a, b))
        .count();
    if was.len() == end && now.len() == end {
        return;
    }
    let bytes = |units: &[Unit], len: usize| {
        let at = |i: usize| units.get(i).map_or(len, |u| u.0);
        at(0)..at(units.len() - end)
    };
    let (was, now) = (bytes(was, old.text.len()), bytes(now, caption.text.len()));
    let text = match m.get(txn, "caption") {
        Some(Out::YText(t)) => t,
        _ => m.insert(txn, "caption", TextPrelim::new("")),
    };
    if !was.is_empty() {
        text.remove_range(txn, was.start as u32, was.len() as u32);
    }
    let new = caption.slice(now.start, now.end);
    write_frag(txn, &text, was.start, &new);
}

/// A character's offset, then everything that makes it equal to another.
type Unit<'a> = (
    usize,
    (char, Marks, Option<&'a String>, Option<&'a InlineObject>),
);

fn units(d: &NodeData) -> Vec<Unit<'_>> {
    let mut runs = d.runs().into_iter();
    let mut run = runs.next();
    let mut end = run.as_ref().map_or(0, |r| r.0);
    let mut out = Vec::new();
    for (at, c) in d.text.char_indices() {
        while at >= end
            && let Some(next) = runs.next()
        {
            end += next.0;
            run = Some(next);
        }
        let marks = run.as_ref().map(|r| r.1.clone()).unwrap_or_default();
        let latex = d.objects.iter().find(|o| o.0 == at).map(|o| &o.1);
        let inline = d.inline.iter().find(|o| o.0 == at).map(|o| &o.1);
        out.push((at, (c, marks, latex, inline)));
    }
    out
}

/// A page's nodes in order; unreadable records are left out.
pub(crate) fn read_nodes(txn: &impl ReadTxn, order: &ArrayRef, records: &MapRef) -> Vec<Node> {
    ordered(txn, order, records)
        .into_iter()
        .filter_map(|(id, _, record)| read_node(txn, id, &record))
        .collect()
}

pub(crate) const FIELD_KEYS: [&str; 9] = [
    "level", "checked", "callout", "lang", "src", "alt", "width", "aspect", "start",
];

pub(crate) fn kind_fields(k: &Kind) -> Vec<(&'static str, Any)> {
    let n = |v: u8| Any::from(f64::from(v));
    let mut f = vec![("kind", Any::from(k.name()))];
    match k {
        Kind::Heading(l) => f.push(("level", n(*l))),
        Kind::Quote { callout: Some(c) } => f.push(("callout", Any::from(c.as_str()))),
        Kind::Bullet { level } => f.push(("level", n(*level))),
        Kind::Ordered { level, start } => {
            f.push(("level", n(*level)));
            if *start != 1 {
                f.push(("start", Any::from(f64::from(*start))));
            }
        }
        Kind::Task { level, checked } => {
            f.extend([("level", n(*level)), ("checked", Any::from(*checked))])
        }
        Kind::Code { lang, .. } if !lang.is_empty() => {
            f.push(("lang", Any::from(lang.as_str())))
        }
        Kind::Figure {
            src,
            alt,
            width,
            aspect,
            ..
        } => {
            f.extend([
                (
                    "src",
                    src.strip_prefix("blob:")
                        .and_then(crate::block::media_reference)
                        .unwrap_or_else(|| Any::from(src.as_str())),
                ),
                ("alt", Any::from(alt.as_str())),
            ]);
            for (key, value) in [("width", width), ("aspect", aspect)] {
                if let Some(value) = value {
                    f.push((key, Any::from(f64::from(*value))));
                }
            }
        }
        _ => {}
    }
    f
}

/// Brings the kind fields of a node map to `kind`, writing only what differs.
pub(crate) fn set_kind_fields(txn: &mut TransactionMut, m: &MapRef, kind: &Kind) {
    let fields = kind_fields(kind);
    for k in FIELD_KEYS {
        if !fields.iter().any(|(f, _)| *f == k) && m.get(txn, k).is_some() {
            m.remove(txn, k);
        }
    }
    for (k, v) in fields {
        if !matches!(m.get(txn, k), Some(Out::Any(old)) if old == v) {
            m.insert(txn, k, v);
        }
    }
    let caption = match kind {
        Kind::Figure { caption, .. } => Some(&**caption),
        _ => None,
    };
    set_caption(txn, m, caption);
}

/// A formula. It is never rewritten: `n` names the attribute that holds a later source.
pub(crate) fn embed(latex: &str) -> Any {
    Any::from(HashMap::from([
        ("latex".to_string(), Any::from(latex)),
        ("n".to_string(), table::random_n()),
    ]))
}

/// Changes the formula at byte `at` in place, so that two changes at once leave one formula. `marks`
/// are its own, for one without a number, which has to be replaced.
pub(crate) fn set_formula(
    txn: &mut TransactionMut,
    text: &TextRef,
    at: usize,
    latex: &str,
    marks: &Marks,
) {
    let old = table::embed_at(txn, text, at);
    if let Some(key) = old.and_then(|e| table::change_key(&e)) {
        text.format(txn, at as u32, 1, Attrs::from([(key.into(), latex.into())]));
        return;
    }
    text.remove_range(txn, at as u32, 1);
    text.insert_embed_with_attributes(txn, at as u32, embed(latex), mark_attrs(marks));
}

/// Inserts `d` into `t` at byte `at`, each run with exactly its own marks.
pub(crate) fn write_frag(txn: &mut TransactionMut, t: &TextRef, at: usize, d: &NodeData) {
    let rich = d.kind.is_rich();
    let mut runs = Vec::new();
    let mut off = 0;
    for (n, m) in d.runs() {
        let attrs = if rich { mark_attrs(&m) } else { Attrs::new() };
        let end = off + n;
        let mut cur = off;
        for (o, _) in d.text[off..end].match_indices(OBJECT) {
            let o = off + o;
            if o > cur {
                runs.push((Any::from(&d.text[cur..o]), attrs.clone()));
            }
            let value = d
                .inline
                .iter()
                .find(|(p, _)| *p == o)
                .and_then(|(_, value)| value.wire())
                .or_else(|| {
                    d.objects
                        .iter()
                        .find(|(p, _)| *p == o)
                        .map(|(_, latex)| embed(latex))
                });
            runs.push((value.unwrap_or_else(|| " ".into()), attrs.clone()));
            cur = o + 1;
        }
        if cur < end {
            runs.push((Any::from(&d.text[cur..end]), attrs));
        }
        off = end;
    }
    t.insert_runs(txn, at as u32, runs);
}

fn prelim(d: &NodeData, style: &Props) -> MapPrelim {
    let mut p = match &d.kind {
        Kind::Table(t) => table::prelim(t, &t.columns),
        _ => MapPrelim::default(),
    };
    for (k, v) in kind_fields(&d.kind) {
        p.insert(k.into(), In::from(v));
    }
    if d.kind.is_text() {
        p.insert("text".into(), In::from(TextPrelim::new("")));
    }
    for (k, v) in style {
        p.insert(format!("{STYLE}{k}").into(), In::from(prop_any(v)));
    }
    p
}

/// Adds a node record and its order marker at array index `at`; table column ids must already be set.
pub(crate) fn insert_node(
    txn: &mut TransactionMut,
    order: &ArrayRef,
    records: &MapRef,
    at: u32,
    id: Id,
    d: &NodeData,
    style: &Props,
) {
    let value = insert_record(txn, records, id, d, style);
    order.insert(txn, at, value);
}

/// The record alone, returning the order marker it names; many markers go into the array at once.
pub(crate) fn insert_record(
    txn: &mut TransactionMut,
    records: &MapRef,
    id: Id,
    d: &NodeData,
    style: &Props,
) -> Any {
    // The index is not part of the marker's bytes.
    let (marker, value) = Marker::new(0, id);
    let mut p = prelim(d, style);
    p.insert(TOKEN.into(), In::from(marker.token_bytes()));
    let m = records.insert(txn, id.to_string(), p);
    if let Kind::Table(table) = &d.kind {
        table::fill(txn, &m, table);
    }
    if d.kind.is_text()
        && let Some(Out::YText(t)) = m.get(txn, "text")
    {
        write_frag(txn, &t, 0, d);
    }
    if let Kind::Figure { caption, .. } = &d.kind {
        set_caption(txn, &m, Some(caption));
    }
    value
}

/// Drops from shared text what `kind` cannot hold, in place so two peers converting keep one copy.
fn conform(txn: &mut TransactionMut, t: &TextRef, old: &Kind, kind: &Kind) {
    let rich = kind.is_rich();
    if !rich {
        let (_, _, objects, inline) = read_text(txn, t, true);
        let mut flat: Vec<_> = objects
            .into_iter()
            .map(|(at, latex)| (at, format!("${latex}$")))
            .chain(inline.into_iter().map(|(at, v)| (at, v.plain().to_owned())))
            .collect();
        flat.sort_unstable_by_key(|f| std::cmp::Reverse(f.0));
        // ponytail: two peers flattening one formula both write it; only plain words stay single.
        for (at, plain) in flat {
            t.remove_range(txn, at as u32, 1);
            t.insert_with_attributes(txn, at as u32, &plain, Attrs::new());
        }
    }
    let len = t.len(txn);
    if len > 0 && (!rich || (old.is_text() && !old.is_rich())) {
        let none = MARK_KEYS.map(|k| (k.into(), Any::Null));
        t.format(txn, 0, len, Attrs::from(none));
    }
}

/// Changes a record's kind in place, keeping its id, position, style and unknown fields.
pub(crate) fn set_kind(txn: &mut TransactionMut, m: &MapRef, old: &Kind, kind: &Kind) {
    if let Kind::Table(_) = old {
        table::clear(txn, m);
    }
    set_kind_fields(txn, m, kind);
    // Kinds without text keep it, unread, so a peer's typing survives.
    if kind.is_text() {
        match m.get(txn, "text") {
            Some(Out::YText(text)) => conform(txn, &text, old, kind),
            _ => drop(m.insert(txn, "text", TextPrelim::new(""))),
        }
    }
    if let Kind::Table(t) = kind {
        for (key, value) in std::mem::take(&mut *table::prelim(t, &t.columns)) {
            m.insert(txn, key, value);
        }
        table::fill(txn, m, t);
    }
}
