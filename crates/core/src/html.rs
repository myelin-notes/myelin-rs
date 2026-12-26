//! Clipboard HTML read the way the pin's ProseMirror schema reads it (`page-frame/pm/schema.ts`).
//! The input is untrusted: nothing is fetched or run, and work is linear in its bounded size.
// shortcut: not a full HTML5 parser. No adoption agency or foster parenting, and only common named
// entities; take `html5ever` if pasted pages show it.

use std::sync::Arc;

use crate::{
    node::{InlineObject, Kind, Marks, NodeData, OBJECT, push_run},
    table::{MAX_PASTED_CELLS, PastedCell, Table},
};

/// Larger HTML is not read, so the plain text is pasted instead.
pub const MAX_BYTES: usize = 4 << 20;
const MAX_ELEMENTS: usize = 200_000;
const MAX_NODES: usize = 20_000;
/// Elements nested deeper are read as siblings.
const MAX_DEPTH: usize = 256;

/// Palette indices the runs use for `colors`, clear of the theme ink and presets.
const FIRST_COLOR: u8 = 9;

pub struct Pasted {
    pub nodes: Vec<NodeData>,
    pub colors: Vec<(u8, [u8; 4])>,
}

/// `None` when the HTML holds nothing the page schema keeps, or is too large to read.
pub fn parse(html: &str) -> Option<Pasted> {
    if html.len() > MAX_BYTES {
        return None;
    }
    let dom = Dom::read(html)?;
    let mut reader = Reader::new(dom.keep_spaces);
    reader.children(&dom, 0, &Marks::default(), 0);
    let nodes = reader.finish()?;
    (!nodes.is_empty()).then_some(Pasted {
        nodes,
        colors: reader.colors,
    })
}

enum Child {
    Element(usize),
    Text(String),
}

#[derive(Default)]
struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Child>,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|a| a.0 == name)
            .map(|a| a.1.as_str())
    }

    fn class(&self, name: &str) -> bool {
        self.attr("class")
            .is_some_and(|c| c.split_ascii_whitespace().any(|c| c == name))
    }

    /// The last declaration of a CSS property.
    fn style(&self, property: &str) -> Option<&str> {
        self.attr("style")?.split(';').rev().find_map(|d| {
            let (name, value) = d.split_once(':')?;
            let value = value.split('!').next().unwrap_or_default().trim();
            (name.trim().eq_ignore_ascii_case(property) && !value.is_empty()).then_some(value)
        })
    }
}

/// Element 0 is the fragment itself.
struct Dom {
    elements: Vec<Element>,
    keep_spaces: bool,
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source",
    "track", "wbr",
];
/// Their content is text up to the matching end tag.
const RAW: &[&str] = &[
    "iframe", "noembed", "noframes", "noscript", "script", "style", "textarea", "title", "xmp",
];
const CLOSES_P: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
];
const BLOCK: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "canvas",
    "dd",
    "div",
    "dl",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "noscript",
    "ol",
    "output",
    "p",
    "pre",
    "section",
    "table",
    "tfoot",
    "ul",
];
const IGNORED: &[&str] = &[
    "head", "noscript", "object", "script", "style", "template", "title",
];

impl Dom {
    fn read(html: &str) -> Option<Self> {
        let mut dom = Self {
            elements: vec![Element::default()],
            keep_spaces: false,
        };
        let mut open = vec![0];
        let mut at = 0;
        let b = html.as_bytes();
        while at < b.len() {
            let text_end = html[at..].find('<').map_or(b.len(), |i| at + i);
            if text_end > at {
                dom.text(*open.last()?, &html[at..text_end]);
                at = text_end;
                continue;
            }
            let rest = &html[at..];
            if let Some(body) = rest.strip_prefix("<!--") {
                at = body.find("-->").map_or(b.len(), |i| at + 4 + i + 3);
                continue;
            }
            let end_tag = rest.starts_with("</");
            let name_at = at + 1 + usize::from(end_tag);
            if !b.get(name_at).is_some_and(u8::is_ascii_alphabetic) {
                if end_tag || rest.starts_with("<!") || rest.starts_with("<?") {
                    at = rest.find('>').map_or(b.len(), |i| at + i + 1);
                } else {
                    dom.text(*open.last()?, "<");
                    at += 1;
                }
                continue;
            }
            let (name, attrs, self_closing, next) = tag(html, name_at);
            at = next;
            if end_tag {
                dom.close(&mut open, &name);
                continue;
            }
            if dom.elements.len() >= MAX_ELEMENTS {
                return None;
            }
            dom.imply(&mut open, &name);
            let foreign = open
                .iter()
                .any(|&e| matches!(dom.elements[e].name.as_str(), "svg" | "math"));
            let void = VOID.contains(&name.as_str()) || (foreign && self_closing);
            let raw = RAW.contains(&name.as_str());
            dom.keep_spaces |= attrs.iter().any(|a| a.0 == "data-pm-slice");
            let index = dom.elements.len();
            let newline = name == "pre" || name == "textarea";
            dom.elements.push(Element {
                name,
                attrs,
                children: Vec::new(),
            });
            let parent = *open.last()?;
            dom.elements[parent].children.push(Child::Element(index));
            if raw {
                let close = format!("</{}", dom.elements[index].name);
                let end = find_ignoring_case(&html[at..], &close).map_or(b.len(), |i| at + i);
                dom.elements[index]
                    .children
                    .push(Child::Text(html[at..end].to_owned()));
                at = html[end..].find('>').map_or(b.len(), |i| end + i + 1);
                continue;
            }
            if newline {
                at += if html[at..].starts_with("\r\n") {
                    2
                } else {
                    usize::from(html[at..].starts_with('\n'))
                };
            }
            if !void && open.len() <= MAX_DEPTH {
                open.push(index);
            }
        }
        dom.nest_lists();
        Some(dom)
    }

    fn text(&mut self, parent: usize, raw: &str) {
        let text = decode(raw);
        match self.elements[parent].children.last_mut() {
            Some(Child::Text(last)) => last.push_str(&text),
            _ => self.elements[parent].children.push(Child::Text(text)),
        }
    }

    /// Pops to the nearest open element of `names`, not looking past one of `walls`.
    fn pop_to(&self, open: &mut Vec<usize>, names: &[&str], walls: &[&str]) -> bool {
        for i in (1..open.len()).rev() {
            let name = self.elements[open[i]].name.as_str();
            if names.contains(&name) {
                open.truncate(i);
                return true;
            }
            if walls.contains(&name) {
                break;
            }
        }
        false
    }

    /// The end tags HTML leaves out.
    fn imply(&self, open: &mut Vec<usize>, name: &str) {
        const CELL: &[&str] = &["table", "td", "th"];
        if CLOSES_P.contains(&name) {
            self.pop_to(open, &["p"], CELL);
        }
        match name {
            "li" => self.pop_to(open, &["li"], &["ul", "ol", "table", "td", "th"]),
            "dt" | "dd" => self.pop_to(open, &["dt", "dd"], &["dl", "table", "td", "th"]),
            "tr" => self.pop_to(open, &["tr"], &["table"]),
            "td" | "th" => self.pop_to(open, &["td", "th"], &["table", "tr"]),
            "thead" | "tbody" | "tfoot" => {
                self.pop_to(open, &["thead", "tbody", "tfoot"], &["table"])
            }
            "body" => self.pop_to(open, &["head"], &[]),
            "a" => self.pop_to(open, &["a"], CELL),
            _ => false,
        };
    }

    fn close(&mut self, open: &mut Vec<usize>, name: &str) {
        let walls: &[&str] = match name {
            "table" => &[],
            "tr" | "td" | "th" | "thead" | "tbody" | "tfoot" | "caption" => &["table"],
            _ => &["table", "td", "th"],
        };
        let found = self.pop_to(open, &[name], walls);
        // As browsers: a stray `</p>` is an empty paragraph and `</br>` is a break.
        if !found && matches!(name, "p" | "br") && self.elements.len() < MAX_ELEMENTS {
            let index = self.elements.len();
            self.elements.push(Element {
                name: name.to_owned(),
                ..Element::default()
            });
            if let Some(&parent) = open.last() {
                self.elements[parent].children.push(Child::Element(index));
            }
        }
    }

    /// The pin's `normalizeList`: a list beside its items belongs to the item above it.
    fn nest_lists(&mut self) {
        let is_list = |name: &str| name == "ul" || name == "ol";
        for i in 0..self.elements.len() {
            if !is_list(&self.elements[i].name) {
                continue;
            }
            let children = std::mem::take(&mut self.elements[i].children);
            let mut kept = Vec::with_capacity(children.len());
            let mut item = None;
            for child in children {
                if let Child::Element(e) = child {
                    let name = self.elements[e].name.as_str();
                    if is_list(name)
                        && let Some(item) = item
                    {
                        let item: usize = item;
                        self.elements[item].children.push(Child::Element(e));
                        continue;
                    }
                    item = (name == "li").then_some(e);
                }
                kept.push(child);
            }
            self.elements[i].children = kept;
        }
    }
}

fn find_ignoring_case(hay: &str, needle: &str) -> Option<usize> {
    let (hay, needle) = (hay.as_bytes(), needle.as_bytes());
    let mut from = 0;
    while let Some(i) = hay.get(from..)?.iter().position(|&b| b == b'<') {
        let at = from + i;
        if hay
            .get(at..at + needle.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(needle))
        {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

type Tag = (String, Vec<(String, String)>, bool, usize);

/// A tag from its name on: name, attributes, whether it closes itself, and where it ends.
fn tag(html: &str, from: usize) -> Tag {
    let b = html.as_bytes();
    let space = |c: u8| c.is_ascii_whitespace();
    let mut at = from;
    let until = |mut at: usize, stop: &dyn Fn(u8) -> bool| {
        while at < b.len() && !stop(b[at]) {
            at += 1;
        }
        at
    };
    at = until(at, &|c| space(c) || c == b'/' || c == b'>');
    let name = html[from..at].to_ascii_lowercase();
    let mut attrs = Vec::new();
    let mut slash = false;
    loop {
        while at < b.len() && (space(b[at]) || b[at] == b'/') {
            slash = b[at] == b'/';
            at += 1;
        }
        if at >= b.len() || b[at] == b'>' {
            break;
        }
        slash = false;
        let start = at;
        at = until(at + 1, &|c| space(c) || c == b'/' || c == b'>' || c == b'=');
        let key = html[start..at].to_ascii_lowercase();
        while at < b.len() && space(b[at]) {
            at += 1;
        }
        let mut value = "";
        if b.get(at) == Some(&b'=') {
            at += 1;
            while at < b.len() && space(b[at]) {
                at += 1;
            }
            match b.get(at) {
                Some(&q @ (b'"' | b'\'')) => {
                    let start = at + 1;
                    at = until(start, &|c| c == q);
                    value = &html[start..at];
                    at = (at + 1).min(b.len());
                }
                _ => {
                    let start = at;
                    at = until(at, &|c| space(c) || c == b'>');
                    value = &html[start..at];
                }
            }
        }
        attrs.push((key, decode(value)));
    }
    (name, attrs, slash, (at + 1).min(b.len()))
}

/// U+00A0 to U+00FF in order.
const LATIN1: &str = "nbsp iexcl cent pound curren yen brvbar sect uml copy ordf laquo not shy reg \
    macr deg plusmn sup2 sup3 acute micro para middot cedil sup1 ordm raquo frac14 frac12 frac34 \
    iquest Agrave Aacute Acirc Atilde Auml Aring AElig Ccedil Egrave Eacute Ecirc Euml Igrave \
    Iacute Icirc Iuml ETH Ntilde Ograve Oacute Ocirc Otilde Ouml times Oslash Ugrave Uacute \
    Ucirc Uuml Yacute THORN szlig agrave aacute acirc atilde auml aring aelig ccedil egrave \
    eacute ecirc euml igrave iacute icirc iuml eth ntilde ograve oacute ocirc otilde ouml divide \
    oslash ugrave uacute ucirc uuml yacute thorn yuml";

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => number.parse(),
        };
        return code.ok().and_then(char::from_u32).filter(|&c| c != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "sbquo" => '\u{201a}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        "bdquo" => '\u{201e}',
        "bull" => '\u{2022}',
        "hellip" => '\u{2026}',
        "euro" => '\u{20ac}',
        "trade" => '\u{2122}',
        "larr" => '\u{2190}',
        "uarr" => '\u{2191}',
        "rarr" => '\u{2192}',
        "darr" => '\u{2193}',
        "harr" => '\u{2194}',
        "minus" => '\u{2212}',
        "infin" => '\u{221e}',
        "ne" => '\u{2260}',
        "le" => '\u{2264}',
        "ge" => '\u{2265}',
        _ => {
            let i = LATIN1.split_ascii_whitespace().position(|n| n == name)?;
            return char::from_u32(0xa0 + i as u32);
        }
    })
}

fn decode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let end = rest
            .bytes()
            .take(32)
            .position(|b| !(b.is_ascii_alphanumeric() || b == b'#'));
        let end = end.unwrap_or(rest.len().min(32));
        match rest.get(..end).filter(|n| !n.is_empty()).and_then(entity) {
            Some(c) => {
                out.push(c);
                rest = &rest[end..];
                rest = rest.strip_prefix(';').unwrap_or(rest);
            }
            None => out.push('&'),
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, PartialEq)]
enum NodeType {
    Text,
    /// `hardBreak`, a mention or a note link.
    Atom,
    Math,
    Block(Kind),
    Figure(Kind),
    Leaf(Kind),
    Table,
    Row,
    Cell {
        header: bool,
        span: [usize; 2],
        widths: Vec<u32>,
    },
    Doc,
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Space {
    Collapse,
    Keep,
    Full,
}

struct Context {
    id: usize,
    node: NodeType,
    /// Opened by a tag rather than to make a place for something.
    solid: bool,
    space: Space,
    /// What a textblock, figure or formula holds.
    text: NodeData,
    /// What the document or a cell holds.
    blocks: Vec<NodeData>,
    cells: Vec<PastedCell>,
    rows: Vec<Vec<PastedCell>>,
    marks: Marks,
}

impl NodeType {
    fn verbatim(&self) -> bool {
        matches!(
            self,
            Self::Math | Self::Block(Kind::Code { .. } | Kind::Math | Kind::Mermaid)
        )
    }

    /// The nodes to open inside `self` so that `child` fits, outermost first.
    fn wrapping(&self, child: &NodeType) -> Option<Vec<NodeType>> {
        use NodeType as N;
        let para = || N::Block(Kind::Para);
        let cell = || N::Cell {
            header: false,
            span: [1, 1],
            widths: Vec::new(),
        };
        let textblock = matches!(self, N::Block(_) | N::Figure(_));
        Some(match (self, child) {
            (N::Math, N::Text) => vec![],
            (_, N::Text) if textblock => vec![],
            (_, N::Atom | N::Math) if textblock && !self.verbatim() => vec![],
            (N::Doc | N::Cell { .. }, N::Text | N::Atom | N::Math) => vec![para()],
            (N::Row, N::Text | N::Atom | N::Math) => vec![cell(), para()],
            (N::Table, N::Text | N::Atom | N::Math) => vec![N::Row, cell(), para()],
            (N::Doc | N::Cell { .. }, N::Block(_)) => vec![],
            (N::Row, N::Block(_)) => vec![cell()],
            (N::Table, N::Block(_)) => vec![N::Row, cell()],
            (N::Doc, N::Leaf(_) | N::Figure(_) | N::Table) => vec![],
            (N::Table, N::Row) | (N::Row, N::Cell { .. }) => vec![],
            (N::Doc, N::Row) => vec![N::Table],
            (N::Table, N::Cell { .. }) => vec![N::Row],
            (N::Doc, N::Cell { .. }) => vec![N::Table, N::Row],
            _ => return None,
        })
    }
}

struct Reader {
    stack: Vec<Context>,
    /// Index of the context content goes into; those above it are finished on the next insert.
    open: usize,
    ids: usize,
    nodes: usize,
    cells: usize,
    over: bool,
    colors: Vec<(u8, [u8; 4])>,
}

impl Reader {
    fn new(keep_spaces: bool) -> Self {
        let mut reader = Self {
            stack: Vec::new(),
            open: 0,
            ids: 0,
            nodes: 0,
            cells: 0,
            over: false,
            colors: Vec::new(),
        };
        let space = if keep_spaces {
            Space::Keep
        } else {
            Space::Collapse
        };
        reader.push(NodeType::Doc, true, space);
        reader.open = 0;
        reader
    }

    fn push(&mut self, node: NodeType, solid: bool, space: Space) {
        self.ids += 1;
        let kind = match &node {
            NodeType::Block(kind) | NodeType::Figure(kind) => kind.clone(),
            _ => Kind::Para,
        };
        self.stack.push(Context {
            id: self.ids,
            node,
            solid,
            space,
            text: NodeData::new(kind),
            blocks: Vec::new(),
            cells: Vec::new(),
            rows: Vec::new(),
            marks: Marks::default(),
        });
        self.open = self.stack.len() - 1;
    }

    fn top(&self) -> &Context {
        &self.stack[self.open]
    }

    fn close_extra(&mut self) {
        while self.stack.len() > self.open + 1 {
            self.pop();
        }
    }

    /// Finishes the last context into the one below it.
    fn pop(&mut self) {
        let Some(mut done) = self.stack.pop() else {
            return;
        };
        let Some(parent) = self.stack.last_mut() else {
            return;
        };
        if done.space == Space::Collapse {
            trim_end(&mut done.text);
        }
        match done.node {
            NodeType::Math => {
                let latex = done.text.text.replace(['\n', '\r'], " ");
                if !latex.trim().is_empty() {
                    let at = parent.text.text.len();
                    parent.text.objects.push((at, latex));
                    parent.text.text.push(OBJECT);
                    push_run(&mut parent.text.marks, 1, done.marks);
                }
            }
            NodeType::Block(_) => {
                self.nodes += 1;
                parent.blocks.push(done.text);
            }
            NodeType::Figure(mut kind) => {
                self.nodes += 1;
                if let Kind::Figure { caption, .. } = &mut kind {
                    done.text.kind = Kind::Para;
                    **caption = done.text;
                }
                parent.blocks.push(NodeData::new(kind));
            }
            NodeType::Cell {
                header,
                span,
                widths,
            } => {
                self.cells += 1;
                if done.blocks.is_empty() {
                    done.blocks.push(NodeData::new(Kind::Para));
                }
                parent.cells.push(PastedCell {
                    header,
                    span,
                    widths,
                    blocks: done.blocks,
                });
            }
            NodeType::Row => parent.rows.push(done.cells),
            NodeType::Table => {
                self.nodes += 1;
                match Table::from_rows(done.rows) {
                    Some(t) => parent.blocks.push(NodeData::new(Kind::Table(Box::new(t)))),
                    // Too wide or tall; a table with no cells is dropped, as `fixTables` does.
                    None => self.over |= self.cells > 0,
                }
            }
            _ => {}
        }
        self.over |= self.nodes > MAX_NODES || self.cells > MAX_PASTED_CELLS;
    }

    fn finish(&mut self) -> Option<Vec<NodeData>> {
        self.open = 0;
        self.close_extra();
        (!self.over).then(|| std::mem::take(&mut self.stack[0].blocks))
    }

    fn sync(&mut self, id: usize) -> bool {
        match self.stack[..=self.open].iter().rposition(|c| c.id == id) {
            Some(i) => {
                self.open = i;
                true
            }
            None => false,
        }
    }

    fn enter_inner(&mut self, node: NodeType, solid: bool, space: Option<Space>) {
        self.close_extra();
        let space = space.unwrap_or_else(|| {
            if node.verbatim() {
                Space::Full
            } else {
                self.top().space
            }
        });
        self.push(node, solid, space);
    }

    /// Finds the open context that takes `node` most directly and opens what it needs. `cautious`
    /// does not look past a context a tag opened.
    fn find_place(&mut self, node: &NodeType, cautious: bool) -> bool {
        let mut best: Option<(Vec<NodeType>, usize)> = None;
        let mut penalty = 0;
        for depth in (0..=self.open).rev() {
            let context = &self.stack[depth];
            if let Some(route) = context.node.wrapping(node)
                && best
                    .as_ref()
                    .is_none_or(|b| b.0.len() > route.len() + penalty)
            {
                let direct = route.is_empty();
                best = Some((route, depth));
                if direct {
                    break;
                }
            }
            if context.solid {
                if cautious {
                    break;
                }
                penalty += 2;
            }
        }
        let Some((route, depth)) = best else {
            return false;
        };
        self.open = depth;
        for node in route {
            self.enter_inner(node, false, None);
        }
        true
    }

    fn enter(&mut self, node: NodeType, space: Option<Space>) -> bool {
        let found = self.find_place(&node, false);
        if found {
            self.enter_inner(node, true, space);
        }
        found
    }

    /// Inline content with its marks; code and formulas take none.
    fn insert(
        &mut self,
        node: NodeType,
        text: &str,
        object: Option<InlineObject>,
        marks: &Marks,
        cautious: bool,
    ) -> bool {
        if !self.find_place(&node, cautious) {
            return false;
        }
        self.close_extra();
        let top = &mut self.stack[self.open];
        let marks = if top.node.verbatim() {
            Marks::default()
        } else if marks.code {
            Marks {
                code: true,
                ..Marks::default()
            }
        } else {
            marks.clone()
        };
        let len = match object {
            Some(object) => {
                top.text.inline.push((top.text.text.len(), object));
                top.text.text.push(OBJECT);
                1
            }
            None => {
                top.text.text.push_str(text);
                text.len()
            }
        };
        push_run(&mut top.text.marks, len, marks);
        true
    }

    fn leaf(&mut self, kind: Kind) {
        if self.find_place(&NodeType::Leaf(kind.clone()), false) {
            self.close_extra();
            self.nodes += 1;
            self.stack[self.open].blocks.push(NodeData::new(kind));
        }
    }

    fn inline_context(&self) -> bool {
        matches!(
            self.top().node,
            NodeType::Block(_) | NodeType::Figure(_) | NodeType::Math
        )
    }

    fn add_text(&mut self, value: &str, marks: &Marks, after_br: bool, keep: bool) {
        let space = match self.top().space {
            Space::Full => Space::Full,
            s if keep => s.max_of(Space::Keep),
            s => s,
        };
        let blank = |c: char| matches!(c, ' ' | '\t' | '\r' | '\n' | '\u{c}');
        if space != Space::Full && !self.inline_context() && value.chars().all(blank) {
            return;
        }
        let value = value.replace(OBJECT, " ");
        let value = match space {
            Space::Full => value.replace("\r\n", "\n").replace('\r', "\n"),
            Space::Keep => {
                for (i, line) in value.replace("\r\n", "\n").split(['\r', '\n']).enumerate() {
                    if i > 0 {
                        let br = Some(InlineObject::HardBreak);
                        if !self.insert(NodeType::Atom, "", br, marks, false) {
                            self.insert(NodeType::Text, " ", None, marks, false);
                        }
                    }
                    if !line.is_empty() {
                        self.insert(NodeType::Text, line, None, marks, false);
                    }
                }
                return;
            }
            Space::Collapse => {
                let mut out = String::with_capacity(value.len());
                for c in value.chars() {
                    if !blank(c) {
                        out.push(c);
                    } else if !out.ends_with(' ') {
                        out.push(' ');
                    }
                }
                let top = self.top();
                if out.starts_with(' ') && self.open == self.stack.len() - 1 {
                    let empty = top.text.text.is_empty() && top.blocks.is_empty();
                    if empty || after_br || top.text.text.ends_with(blank) {
                        out.remove(0);
                    }
                }
                out
            }
        };
        if !value.is_empty() {
            let cautious = value.chars().all(blank);
            self.insert(NodeType::Text, &value, None, marks, cautious);
        }
    }

    fn children(&mut self, dom: &Dom, element: usize, marks: &Marks, pre: u32) {
        let parent = &dom.elements[element];
        let (mut after_br, mut index) = (false, 0);
        for (i, child) in parent.children.iter().enumerate() {
            if self.over {
                return;
            }
            match child {
                Child::Text(text) => {
                    self.add_text(text, marks, after_br, pre > 0);
                    after_br = false;
                }
                Child::Element(e) => {
                    let last = i + 1 == parent.children.len();
                    self.element(dom, *e, marks, pre, (element, index, last));
                    after_br = dom.elements[*e].name == "br";
                    index += 1;
                }
            }
        }
    }

    fn read_styles(&mut self, e: &Element, mut marks: Marks) -> Marks {
        if e.attr("style").is_none() {
            return marks;
        }
        let lower = |p| e.style(p).map(str::to_ascii_lowercase);
        if let Some(w) = lower("font-weight") {
            let number = w.len() >= 3
                && w.bytes().all(|b| b.is_ascii_digit())
                && !w.starts_with(['0', '1', '2', '3', '4']);
            marks.bold |= number || w == "bold" || w == "bolder";
        }
        marks.italic |= lower("font-style").as_deref() == Some("italic");
        let decoration = lower("text-decoration");
        marks.underline |= decoration.as_deref() == Some("underline");
        marks.strike |= decoration.as_deref() == Some("line-through");
        if let Some(family) = e.style("font-family") {
            let family = family.replace('\'', "\"");
            marks = marks.with(|x| x.family = Some(family.into()));
        }
        if let Some(color) = lower("color")
            && let Some(index) = self.color(&color)
        {
            marks = marks.with(|x| x.color = Some(index));
        }
        marks
    }

    fn color(&mut self, css: &str) -> Option<u8> {
        // The adaptive ink, which the pin writes as the theme's text colour.
        if css.replace(' ', "") == "var(--text-primary)" {
            return Some(0);
        }
        let rgba = css_color(css)?;
        if let Some(c) = self.colors.iter().find(|c| c.1 == rgba) {
            return Some(c.0);
        }
        let index = u8::try_from(usize::from(FIRST_COLOR) + self.colors.len()).ok()?;
        self.colors.push((index, rgba));
        Some(index)
    }

    /// `at` is the parent, this element's position among its element siblings and whether it is last.
    fn element(
        &mut self,
        dom: &Dom,
        index: usize,
        marks: &Marks,
        pre: u32,
        at: (usize, usize, bool),
    ) {
        let e = &dom.elements[index];
        let (parent, position, last) = at;
        let parent = &dom.elements[parent];
        let name = e.name.as_str();
        let pre = pre
            + u32::from(
                name == "pre"
                    || e.style("white-space")
                        .is_some_and(|w| w.to_ascii_lowercase().contains("pre")),
            );
        // WebKit writes runs of spaces this way.
        if e.class("Apple-converted-space")
            && let [Child::Text(t)] = e.children.as_slice()
            && t == "\u{a0}"
        {
            return self.add_text(" ", marks, false, pre > 0);
        }
        if name == "br" {
            const INLINE: &[&str] = &[
                "a", "abbr", "acronym", "b", "cite", "code", "del", "em", "i", "ins", "kbd",
                "label", "output", "q", "ruby", "s", "samp", "span", "strong", "sub", "sup",
                "time", "u", "tt", "var",
            ];
            // A break that only ends a block is the browser's, not the writer's.
            if last && !INLINE.contains(&parent.name.as_str()) {
                if !self.inline_context() {
                    self.find_place(&NodeType::Text, true);
                }
                return;
            }
            let br = Some(InlineObject::HardBreak);
            if !self.insert(NodeType::Atom, "", br, marks, true) && self.inline_context() {
                self.insert(NodeType::Text, "\n", None, marks, false);
            }
            return;
        }
        if let Some(kind) = node_rule(dom, e, parent, position) {
            let marks = self.read_styles(e, marks.clone());
            return self.node(dom, index, kind, &marks, pre);
        }
        let mut marks = marks.clone();
        let rule = match name {
            "strong" | "b" => {
                marks.bold = true;
                true
            }
            "em" | "i" => {
                marks.italic = true;
                true
            }
            "u" => {
                marks.underline = true;
                true
            }
            "s" | "del" => {
                marks.strike = true;
                true
            }
            "code" => {
                marks.code = true;
                true
            }
            "span" if e.attr("data-font-size").is_some() => {
                let size = e
                    .attr("data-font-size")
                    .and_then(|s| s.trim().parse::<f64>().ok());
                match size.filter(|s| *s >= 1.0 && *s <= f64::from(u16::MAX)) {
                    Some(size) => {
                        marks = marks.with(|x| x.size = Some(size.round() as u16));
                        true
                    }
                    None => false,
                }
            }
            "a" => match e.attr("href") {
                Some(href) => {
                    if allowed_link(href) {
                        let title = e.attr("title").map(Arc::from);
                        marks = marks.with(|x| (x.link, x.title) = (Some(href.into()), title));
                    }
                    true
                }
                None => false,
            },
            _ => false,
        };
        if rule {
            let marks = self.read_styles(e, marks);
            return self.children(dom, index, &marks, pre);
        }
        if IGNORED.contains(&name) {
            return;
        }
        let block = BLOCK.contains(&name);
        let sync = block.then(|| {
            if !self.top().text.text.is_empty() && self.open > 0 {
                self.open -= 1;
            }
            self.top().id
        });
        let marks = self.read_styles(e, marks);
        self.children(dom, index, &marks, pre);
        if let Some(id) = sync {
            self.sync(id);
        }
    }

    fn node(&mut self, dom: &Dom, index: usize, node: NodeType, marks: &Marks, pre: u32) {
        let e = &dom.elements[index];
        match node {
            NodeType::Leaf(kind) => self.leaf(kind),
            NodeType::Atom => {
                let object = match e.attr("data-note-link-title") {
                    Some(title) => Some(InlineObject::NoteLink {
                        title: title.replace(['\n', '\r', OBJECT], " "),
                        note_id: e.attr("data-note-id").map(str::to_owned),
                        page_frame_id: e.attr("data-page-frame-id").map(str::to_owned),
                    }),
                    None => {
                        let text = text_content(dom, index);
                        Some(InlineObject::Mention {
                            id: e.attr("data-mention-id").unwrap_or_default().to_owned(),
                            label: text.strip_prefix('@').unwrap_or(&text).to_owned(),
                        })
                    }
                };
                self.insert(NodeType::Atom, "", object, marks, false);
            }
            node => {
                let space = node.verbatim().then_some(Space::Full);
                let math = node == NodeType::Math;
                let figure = matches!(node, NodeType::Figure(_));
                let entered = self.enter(node, space);
                if entered && math {
                    self.stack[self.open].marks = marks.clone();
                }
                let start = self.top().id;
                // A figure's content is its caption alone.
                if figure {
                    let caption = e.children.iter().find_map(|c| match c {
                        Child::Element(c) if dom.elements[*c].name == "figcaption" => Some(*c),
                        _ => None,
                    });
                    if let Some(caption) = caption {
                        self.children(dom, caption, marks, pre);
                    }
                } else {
                    self.children(dom, index, marks, pre);
                }
                if entered && self.sync(start) {
                    self.open = self.open.saturating_sub(1);
                }
            }
        }
    }
}

impl Space {
    fn max_of(self, other: Self) -> Self {
        if self < other { other } else { self }
    }
}

fn trim_end(d: &mut NodeData) {
    let len = d
        .text
        .trim_end_matches([' ', '\t', '\r', '\n', '\u{c}'])
        .len();
    let mut cut = d.text.len() - len;
    d.text.truncate(len);
    while cut > 0
        && let Some((n, _)) = d.marks.last_mut()
    {
        let take = cut.min(*n);
        *n -= take;
        cut -= take;
        if *n == 0 {
            d.marks.pop();
        }
    }
}

fn text_content(dom: &Dom, index: usize) -> String {
    let mut out = String::new();
    let mut todo: Vec<&Child> = dom.elements[index].children.iter().rev().collect();
    while let Some(child) = todo.pop() {
        match child {
            Child::Text(t) => out.push_str(&t.replace(['\n', '\r', OBJECT], " ")),
            Child::Element(e) => todo.extend(dom.elements[*e].children.iter().rev()),
        }
    }
    out
}

fn checkbox(dom: &Dom, e: &Element) -> Option<bool> {
    let mut todo: Vec<&Child> = e.children.iter().rev().collect();
    while let Some(child) = todo.pop() {
        if let Child::Element(c) = child {
            let c = &dom.elements[*c];
            if c.name == "input"
                && c.attr("type")
                    .is_some_and(|t| t.eq_ignore_ascii_case("checkbox"))
            {
                return Some(c.attr("checked").is_some());
            }
            todo.extend(c.children.iter().rev());
        }
    }
    None
}

/// The schema's node `parseDOM` rules.
fn node_rule(dom: &Dom, e: &Element, parent: &Element, position: usize) -> Option<NodeType> {
    let level = || {
        e.attr("data-indent")
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(0)
    };
    let number = |v: Option<&str>| {
        v.and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|n| *n > 0)
    };
    let block = |kind| Some(NodeType::Block(kind));
    let cell = |header| {
        let span = |name| number(e.attr(name)).map_or(1, |n| n.min(1000) as usize);
        let span = [span("colspan"), span("rowspan")];
        let widths = e
            .attr("data-colwidth")
            .and_then(|w| {
                w.split(',')
                    .take(1001)
                    .map(|w| w.parse().ok())
                    .collect::<Option<Vec<u32>>>()
            })
            .filter(|w| w.len() == span[0])
            .unwrap_or_default();
        Some(NodeType::Cell {
            header,
            span,
            widths,
        })
    };
    match e.name.as_str() {
        "p" => block(Kind::Para),
        "h1" => block(Kind::Heading(1)),
        "h2" => block(Kind::Heading(2)),
        "h3" => block(Kind::Heading(3)),
        "li" => {
            let parent_name = parent.name.as_str();
            if parent_name == "ul" {
                block(match checkbox(dom, e) {
                    Some(checked) => Kind::Task { level: 0, checked },
                    None => Kind::Bullet { level: 0 },
                })
            } else if parent_name == "ol" {
                let start = number(parent.attr("start")).unwrap_or(1);
                block(Kind::Ordered {
                    level: 0,
                    start: start.saturating_add(position as u32),
                })
            } else {
                None
            }
        }
        "div" if e.class("bullet-list-item") => {
            block(Kind::Bullet { level: level() }.clamped())
        }
        "div" if e.class("ordered-list-item") => block(
            Kind::Ordered {
                level: level(),
                start: number(e.attr("data-order")).unwrap_or(1),
            }
            .clamped(),
        ),
        "div" if e.class("check-list-item") => block(
            Kind::Task {
                level: level(),
                checked: e.attr("data-checked") == Some("true"),
            }
            .clamped(),
        ),
        "div" if e.class("pm-math-block") => block(Kind::Math),
        "div" if e.class("pm-page-break") => Some(NodeType::Leaf(Kind::Break)),
        "blockquote" => block(Kind::Quote {
            callout: e
                .attr("data-callout-type")
                .filter(|c| !c.is_empty())
                .map(str::to_owned),
        }),
        "pre" => block(match e.attr("data-language").unwrap_or_default() {
            "mermaid" => Kind::Mermaid,
            lang => Kind::Code {
                lang: lang.to_owned(),
                id: None,
            },
        }),
        "hr" => Some(NodeType::Leaf(Kind::Rule)),
        "figure" if e.class("pm-figure") => Some(NodeType::Figure(Kind::Figure {
            src: e.attr("data-src").unwrap_or_default().to_owned(),
            alt: e.attr("data-alt").unwrap_or_default().to_owned(),
            width: e
                .attr("data-width")
                .and_then(|w| w.parse::<f32>().ok())
                .filter(|w| w.is_finite() && *w > 0.0 && *w != 1.0),
            aspect: None,
            caption: Box::new(NodeData::new(Kind::Para)),
        })),
        "span" if e.class("pm-math-inline") => Some(NodeType::Math),
        "span" if e.attr("data-note-link-title").is_some() => Some(NodeType::Atom),
        "span" if e.class("mention") => Some(NodeType::Atom),
        "table" => Some(NodeType::Table),
        "tr" => Some(NodeType::Row),
        "td" => cell(false),
        "th" => cell(true),
        _ => None,
    }
}

/// A scheme outside those links may open is dropped; an address without one stays, as typed links do.
fn allowed_link(href: &str) -> bool {
    // Browsers skip these inside a scheme.
    let bare: String = href
        .chars()
        .filter(|c| !c.is_ascii_control() && *c != ' ')
        .take(64)
        .collect();
    let scheme = bare.split_once(':').map(|(s, _)| s).filter(|s| {
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-".contains(&b))
    });
    // A dot is not allowed above, so `example.com:80` reads as an address.
    scheme.is_none_or(|s| {
        ["http", "https", "mailto", "tel", "localhost"]
            .iter()
            .any(|a| s.eq_ignore_ascii_case(a))
    })
}

/// The colour forms clipboard HTML uses: hex, `rgb()`, `rgba()` and the named ones.
fn css_color(css: &str) -> Option<[u8; 4]> {
    if let Some(hex) = css.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digit = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok();
        let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        return match hex.len() {
            3 | 4 => Some([
                digit(0)? * 17,
                digit(1)? * 17,
                digit(2)? * 17,
                if hex.len() == 4 { digit(3)? * 17 } else { 255 },
            ]),
            6 | 8 => Some([
                pair(0)?,
                pair(2)?,
                pair(4)?,
                if hex.len() == 8 { pair(6)? } else { 255 },
            ]),
            _ => None,
        };
    }
    if let Some(args) = css
        .strip_prefix("rgba(")
        .or_else(|| css.strip_prefix("rgb("))
    {
        let parts: Vec<&str> = args
            .strip_suffix(')')?
            .split([',', ' ', '/'])
            .filter(|p| !p.is_empty())
            .take(5)
            .collect();
        let channel = |p: &str, full: f64| {
            let (number, scale) = match p.strip_suffix('%') {
                Some(n) => (n, 100.0),
                None => (p, full),
            };
            let v = number.parse::<f64>().ok().filter(|v| v.is_finite())?;
            Some((v / scale * 255.0).round().clamp(0.0, 255.0) as u8)
        };
        let [r, g, b, rest @ ..] = parts.as_slice() else {
            return None;
        };
        let alpha = match rest {
            [] => 255,
            [a] => channel(a, 1.0)?,
            _ => return None,
        };
        return Some([
            channel(r, 255.0)?,
            channel(g, 255.0)?,
            channel(b, 255.0)?,
            alpha,
        ]);
    }
    let found = NAMED
        .split_ascii_whitespace()
        .find_map(|n| n.split_once(':').filter(|n| n.0 == css))?;
    let [_, r, g, b] = u32::from_str_radix(found.1, 16).ok()?.to_be_bytes();
    Some([r, g, b, 255])
}

const NAMED: &str = "\
    lightgrey:d3d3d3 lavenderblush:fff0f5 deeppink:ff1493 seashell:fff5ee lightsalmon:ffa07a  \
    green:008000 lightgreen:90ee90 black:000000 deepskyblue:00bfff mistyrose:ffe4e1  \
    silver:c0c0c0 dimgray:696969 navajowhite:ffdead royalblue:4169e1 peru:cd853f  \
    darkgrey:a9a9a9 steelblue:4682b4 teal:008080 orangered:ff4500 mediumslateblue:7b68ee  \
    blueviolet:8a2be2 cornflowerblue:6495ed cyan:00ffff beige:f5f5dc goldenrod:daa520  \
    rosybrown:bc8f8f yellow:ffff00 blue:0000ff darkblue:00008b aliceblue:f0f8ff white:ffffff  \
    mediumblue:0000cd dodgerblue:1e90ff limegreen:32cd32 purple:800080 lightsteelblue:b0c4de  \
    lightslategray:778899 seagreen:2e8b57 mediumvioletred:c71585 slategrey:708090  \
    darkslategrey:2f4f4f turquoise:40e0d0 paleturquoise:afeeee lightgoldenrodyellow:fafad2  \
    magenta:ff00ff darkseagreen:8fbc8f lightcyan:e0ffff lightcoral:f08080  \
    mediumseagreen:3cb371 palegoldenrod:eee8aa palegreen:98fb98 darkslateblue:483d8b  \
    moccasin:ffe4b5 forestgreen:228b22 darkkhaki:bdb76b chartreuse:7fff00 floralwhite:fffaf0  \
    snow:fffafa fuchsia:ff00ff orchid:da70d6 darkorchid:9932cc darkred:8b0000  \
    darksalmon:e9967a crimson:dc143c lime:00ff00 palevioletred:db7093 lightseagreen:20b2aa  \
    ivory:fffff0 powderblue:b0e0e6 aquamarine:7fffd4 darkturquoise:00ced1 lavender:e6e6fa  \
    azure:f0ffff mediumturquoise:48d1cc lightgray:d3d3d3 transparent:000000 gainsboro:dcdcdc  \
    olivedrab:6b8e23 papayawhip:ffefd5 tomato:ff6347 midnightblue:191970 pink:ffc0cb  \
    yellowgreen:9acd32 slategray:708090 red:ff0000 indigo:4b0082 orange:ffa500 grey:808080  \
    wheat:f5deb3 darkgoldenrod:b8860b lawngreen:7cfc00 lightslategrey:778899 burlywood:deb887  \
    aqua:00ffff saddlebrown:8b4513 oldlace:fdf5e6 lightskyblue:87cefa violet:ee82ee  \
    dimgrey:696969 darkorange:ff8c00 lightblue:add8e6 khaki:f0e68c coral:ff7f50 brown:a52a2a  \
    mediumpurple:9370db linen:faf0e6 mediumorchid:ba55d3 indianred:cd5c5c maroon:800000  \
    firebrick:b22222 skyblue:87ceeb darkgray:a9a9a9 hotpink:ff69b4 olive:808000 sienna:a0522d  \
    cadetblue:5f9ea0 darkslategray:2f4f4f slateblue:6a5acd plum:dda0dd  \
    mediumspringgreen:00fa9a thistle:d8bfd8 mintcream:f5fffa darkmagenta:8b008b  \
    lemonchiffon:fffacd bisque:ffe4c4 antiquewhite:faebd7 darkgreen:006400 whitesmoke:f5f5f5  \
    lightpink:ffb6c1 darkcyan:008b8b tan:d2b48c blanchedalmond:ffebcd honeydew:f0fff0  \
    salmon:fa8072 lightyellow:ffffe0 springgreen:00ff7f cornsilk:fff8dc sandybrown:f4a460  \
    mediumaquamarine:66cdaa darkviolet:9400d3 darkolivegreen:556b2f gold:ffd700  \
    peachpuff:ffdab9 greenyellow:adff2f gray:808080 navy:000080 ghostwhite:f8f8ff  \
    chocolate:d2691e";
