//! Turns the page's tree into nodes, recording where every stored element and text ended up.
use super::{
    read::{Index, ORIGIN},
    tables,
    tree::{Attrs, Child, From, Node, Run},
};
use crate::{
    Cx, What,
    element::{id_of, number},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use myelin_core::{
    block::{Id, LineSpacing},
    node::{InlineObject, Kind, Marks, NodeData, Numbering, OBJECT, push_run},
    table::{CellData, Table},
};
use std::collections::HashSet;
use yrs::Any;

/// Text is recorded in pieces this long, so finding a place in it stays cheap.
const PIECE: usize = 64;

#[derive(Clone, Copy, Debug)]
pub(super) struct Point {
    pub node: usize,
    pub cell: Option<(usize, usize)>,
    /// Byte offset in the node's or cell's text; `None` where nothing can hang inside.
    pub at: Option<usize>,
}

impl Point {
    pub(super) fn before(node: usize) -> Self {
        Self {
            node,
            cell: None,
            at: None,
        }
    }

    fn at(self, at: usize) -> Self {
        Self {
            at: self.at.map(|_| at),
            ..self
        }
    }
}

/// A stretch of a stored text: its offset there in UTF-16 units and where it begins now.
pub(super) struct Piece {
    pub at: u32,
    pub len: u32,
    pub point: Point,
    /// Empty when the whole stretch hangs at one place.
    pub text: Box<str>,
}

pub(super) struct Emit<'a, 'b> {
    pub cx: &'a mut Cx<'b>,
    pub page: Id,
    pub nodes: Vec<(Id, NodeData, Option<LineSpacing>)>,
    /// Start and end of each stored element that is in the result.
    pub spans: Vec<Option<(Point, Point)>>,
    /// Per stored text.
    pub pieces: Vec<Vec<Piece>>,
    ids: HashSet<Id>,
    numbering: Numbering,
    renumbered: bool,
}

fn origin(node: &Node) -> Option<usize> {
    node.attrs.get(ORIGIN).and_then(number).map(|v| v as usize)
}

fn string<'n>(node: &'n Node, key: &str) -> Option<&'n str> {
    match node.attrs.get(key)? {
        Any::String(s) => Some(s),
        _ => None,
    }
}

fn stringify(value: &Any) -> String {
    match value {
        Any::String(s) => s.to_string(),
        other => {
            let mut json = String::new();
            other.to_json(&mut json);
            json
        }
    }
}

fn child_nodes(node: &Node) -> impl Iterator<Item = &Node> {
    node.children.iter().filter_map(|c| match c {
        Child::Node(n) => Some(n),
        Child::Text(_) => None,
    })
}

/// Tauri shows each item's stored order.
fn order(node: &Node) -> Option<u32> {
    let value = node.attrs.get("order").map_or(Some(1.), number)?;
    (value.fract() == 0. && (0. ..=f64::from(u32::MAX)).contains(&value))
        .then_some(value as u32)
}

impl<'a, 'b> Emit<'a, 'b> {
    pub fn new(cx: &'a mut Cx<'b>, page: Id, index: &Index) -> Self {
        Self {
            cx,
            page,
            nodes: Vec::new(),
            spans: vec![None; index.items.len()],
            pieces: index.texts.iter().map(|_| Vec::new()).collect(),
            ids: HashSet::new(),
            numbering: Numbering::default(),
            renumbered: false,
        }
    }

    fn note(&mut self, what: What) {
        self.cx.note(self.page, what);
    }

    /// A normalized element may have become several; it runs from the first to the last.
    fn mark(&mut self, node: &Node, start: Point, end: Point) {
        if let Some(span) = origin(node).and_then(|i| self.spans.get_mut(i)) {
            span.get_or_insert((start, end)).1 = end;
        }
    }

    pub fn block(&mut self, node: &Node) {
        if node.name == "table" {
            return self.table(node);
        }
        let index = self.nodes.len();
        let mut kind = match &*node.name {
            "horizontalRule" => Kind::Rule,
            "pageBreak" => Kind::Break,
            "figure" => self.figure(node, index),
            _ => self.textblock(node),
        };
        let id = match &mut kind {
            Kind::Code { id, .. } => id.take(),
            _ => None,
        };
        let spacing = kind.is_rich().then(|| self.spacing(node)).flatten();
        let linked = node.attrs.get("blockId").is_some_and(|v| *v != Any::Null);
        if linked && id.is_none() && matches!(kind, Kind::Code { .. } | Kind::Mermaid) {
            self.note(What::Repaired("blockId"));
        }
        self.number(&mut self.numbering.clone(), order(node), &mut kind);
        self.numbering.step(&kind);
        let mut data = NodeData::new(kind);
        if !matches!(data.kind, Kind::Figure { .. }) {
            let start = Point {
                node: index,
                cell: None,
                at: spot(&data.kind).then_some(0),
            };
            if data.kind.is_text() {
                let rich = data.kind.is_rich();
                self.content(node, &mut data, start, rich);
                if !rich {
                    data.marks.clear();
                }
            }
            self.mark(node, start, start.at(data.text.len()));
        }
        self.nodes.push((id.unwrap_or_else(Id::new), data, spacing));
    }

    /// Gives the first item of an ordered run its number and notes a number that will change.
    fn number(&mut self, numbering: &mut Numbering, order: Option<u32>, kind: &mut Kind) {
        let starts = numbering.starts_run(kind);
        if let Kind::Ordered { start, .. } = kind
            && starts
        {
            *start = order.unwrap_or(1);
        }
        let shown = numbering.step(kind);
        if matches!(kind, Kind::Ordered { .. }) && order != Some(shown) && !self.renumbered {
            self.renumbered = true;
            self.note(What::ListNumbers);
        }
    }

    fn spacing(&mut self, node: &Node) -> Option<LineSpacing> {
        let parsed = match node.attrs.get("lineSpacing")? {
            Any::String(s) => LineSpacing::parse(s),
            Any::Null => return None,
            _ => None,
        };
        if parsed.is_none() {
            self.note(What::Repaired("lineSpacing"));
        }
        parsed
    }

    fn level(&mut self, node: &Node) -> u8 {
        let Some(value) = node.attrs.get("indent") else {
            return 0;
        };
        // Tauri has no style for other indents, so they show unindented.
        match number(value) {
            Some(v) if v.fract() == 0. && (0. ..=4.).contains(&v) => v as u8,
            _ => {
                self.note(What::Repaired("indent"));
                0
            }
        }
    }

    /// The kind of a textblock. A code block's id is a UUID it keeps, not yet used on this page.
    fn textblock(&mut self, node: &Node) -> Kind {
        match &*node.name {
            "heading" => {
                let stored = node.attrs.get("level");
                let value = stored.and_then(|v| match v {
                    Any::String(s) => s.trim().parse::<f64>().ok(),
                    v => number(v),
                });
                let level = value
                    .filter(|v| v.is_finite())
                    .map_or(1, |v| v.trunc().clamp(1., 6.) as u8);
                if stored.is_some() && value != Some(f64::from(level)) {
                    self.note(What::Repaired("heading level"));
                }
                Kind::Heading(level)
            }
            "bulletListItem" => Kind::Bullet {
                level: self.level(node),
            },
            "orderedListItem" => Kind::Ordered {
                level: self.level(node),
                start: 1,
            },
            "checkListItem" => Kind::Task {
                level: self.level(node),
                checked: node.attrs.get("checked") == Some(&Any::Bool(true)),
            },
            "blockquote" => Kind::Quote {
                callout: string(node, "calloutType")
                    .filter(|c| !c.is_empty())
                    .map(str::to_owned),
            },
            "mathBlock" => Kind::Math,
            "codeBlock" => {
                let language = string(node, "language").unwrap_or_default();
                if language.eq_ignore_ascii_case("mermaid") {
                    return Kind::Mermaid;
                }
                Kind::Code {
                    lang: language.to_owned(),
                    id: string(node, "blockId")
                        .filter(|s| !s.is_empty())
                        .map(id_of)
                        .filter(|id| self.ids.insert(*id)),
                }
            }
            _ => Kind::Para,
        }
    }

    /// Appends a textblock's inline content to `data`, which may already hold a cell's earlier blocks.
    fn content(&mut self, node: &Node, data: &mut NodeData, base: Point, rich: bool) {
        for child in &node.children {
            let atom = match child {
                Child::Text(run) => {
                    self.run(run, data, base, rich);
                    continue;
                }
                Child::Node(atom) => atom,
            };
            let at = data.text.len();
            let text = |key| atom.attrs.get(key).map(stringify).unwrap_or_default();
            match &*atom.name {
                "mathInline" => {
                    let mut latex = String::new();
                    for child in &atom.children {
                        let Child::Text(run) = child else { continue };
                        latex.push_str(&run.text);
                        self.piece(run.from, &run.text, base.at(at), false);
                    }
                    data.objects.push((at, latex));
                }
                "hardBreak" => data.inline.push((at, InlineObject::HardBreak)),
                "mention" => {
                    let mention = InlineObject::Mention {
                        id: text("id"),
                        label: text("label"),
                    };
                    data.inline.push((at, mention));
                }
                "noteLink" => {
                    for child in &atom.children {
                        let Child::Text(run) = child else { continue };
                        self.piece(run.from, &run.text, base.at(at), false);
                    }
                    let link = InlineObject::NoteLink {
                        title: text("title"),
                        note_id: string(atom, "noteId").map(str::to_owned),
                        page_frame_id: string(atom, "pageFrameId").map(|id| match id {
                            "" => String::new(),
                            id => id_of(id).to_string(),
                        }),
                    };
                    data.inline.push((at, link));
                }
                _ => continue,
            }
            data.text.push(OBJECT);
            push_run(&mut data.marks, 1, Marks::default());
            self.mark(atom, base.at(at), base.at(at + 1));
        }
    }

    /// Records where a stored run is now. Without `advances` all of it hangs at `point`.
    fn piece(&mut self, from: Option<From>, text: &str, point: Point, advances: bool) {
        let Some(from) = from else { return };
        let Some(pieces) = self.pieces.get_mut(from.text) else {
            return;
        };
        let (mut at, mut rest, mut byte) = (from.at, text, 0);
        while !rest.is_empty() {
            let end = (rest.char_indices().nth(PIECE)).map_or(rest.len(), |c| c.0);
            let (head, tail) = rest.split_at(end);
            let len = head.encode_utf16().count() as u32;
            pieces.push(Piece {
                at,
                len,
                point: match point.at {
                    Some(start) if advances => point.at(start + byte),
                    _ => point,
                },
                text: if advances { head.into() } else { "".into() },
            });
            (at, rest, byte) = (at.saturating_add(len), tail, byte + end);
        }
    }

    fn run(&mut self, run: &Run, data: &mut NodeData, base: Point, rich: bool) {
        let marks = if rich {
            self.marks(&run.marks)
        } else {
            Marks::default()
        };
        let start = data.text.len();
        let mut text = String::with_capacity(run.text.len());
        // Every replacement is one byte for one byte, so offsets hold.
        for c in run.text.chars() {
            match c {
                '\n' if rich => {
                    data.inline
                        .push((start + text.len(), InlineObject::HardBreak));
                    text.push(OBJECT);
                }
                '\r' if rich => text.push(' '),
                OBJECT => text.push(' '),
                c => text.push(c),
            }
        }
        self.piece(run.from, &text, base.at(start), true);
        push_run(&mut data.marks, text.len(), marks);
        data.text.push_str(&text);
    }

    fn marks(&mut self, stored: &Attrs) -> Marks {
        if stored.contains_key("noteLink") {
            self.note(What::Repaired("noteLink mark"));
        }
        let value = |mark: &str, key: &str| match stored.get(mark)? {
            Any::Map(m) => m.get(key),
            _ => None,
        };
        let text = |mark, key| match value(mark, key) {
            Some(Any::String(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let family = text("fontFamily", "family");
        if stored.contains_key("fontFamily") && family.is_none() {
            self.note(What::Repaired("fontFamily"));
        }
        let mut size = None;
        if stored.contains_key("fontSize") {
            match value("fontSize", "size").and_then(number) {
                Some(v) if v > 0. && v.is_finite() => {
                    let whole = v.round().clamp(1., f64::from(u16::MAX));
                    if whole != v {
                        self.note(What::FontSize);
                    }
                    size = Some(whole as u16);
                }
                _ => self.note(What::Repaired("fontSize")),
            }
        }
        let color = text("textColor", "color");
        if stored.contains_key("textColor") && color.is_none() {
            self.note(What::Repaired("textColor"));
        }
        // The theme's ink is what a run without a colour shows.
        let color = color
            .and_then(|c| crate::ink::css_opaque(self.cx, self.page, &c))
            .filter(|c| *c != 0);
        let link = text("link", "href");
        if stored.contains_key("link") && link.is_none() {
            self.note(What::Repaired("link"));
        }
        let title = text("link", "title").filter(|_| link.is_some());
        Marks {
            bold: stored.contains_key("bold"),
            italic: stored.contains_key("italic"),
            strike: stored.contains_key("strikethrough"),
            underline: stored.contains_key("underline"),
            code: stored.contains_key("code"),
            ..Marks::default()
        }
        .with(|e| {
            e.family = family;
            e.size = size;
            e.color = color;
            e.link = link;
            e.title = title;
        })
    }

    fn figure(&mut self, node: &Node, index: usize) -> Kind {
        let start = Point::before(index);
        let mut caption = NodeData::new(Kind::Para);
        self.content(node, &mut caption, start, true);
        self.mark(node, start, start);
        let src = node.attrs.get("src").map(stringify).unwrap_or_default();
        let src = figure_source(self.cx, self.page, &src);
        let size = |key| node.attrs.get(key).and_then(number).map(|v| v as f32);
        let width = size("width").filter(|w| (0.15..1.).contains(w));
        if width.is_none() && (node.attrs.get("width")).is_some_and(|v| number(v) != Some(1.)) {
            self.note(What::Repaired("figure width"));
        }
        let aspect = size("aspect").filter(|a| a.is_finite() && *a > 0.);
        if aspect.is_none() && node.attrs.get("aspect").is_some_and(|v| *v != Any::Null) {
            self.note(What::Repaired("figure aspect"));
        }
        Kind::Figure {
            src,
            alt: string(node, "alt").unwrap_or_default().to_owned(),
            width,
            aspect,
            caption: Box::new(caption),
        }
    }

    fn table(&mut self, node: &Node) {
        let mut node = node.clone();
        if tables::clean_spans(&mut node) {
            self.note(What::Repaired("table span"));
        }
        match tables::fix(&mut node) {
            tables::Fixed::Same => {}
            tables::Fixed::Changed => self.note(What::Repaired("table shape")),
            tables::Fixed::Empty => return self.note(What::Repaired("empty table")),
            tables::Fixed::TooLarge => return self.note(What::Lost("table too large")),
        }
        let (placed, columns) = tables::place(&node);
        if columns == 0 {
            return self.note(What::Repaired("empty table"));
        }
        let rows: Vec<&Node> = child_nodes(&node).collect();
        let height = rows.len();

        let index = self.nodes.len();
        let mut table = Table {
            columns: vec![String::new(); columns],
            align: vec![Default::default(); columns],
            header: vec![String::new(); columns],
            rows: vec![vec![String::new(); columns]; height - 1],
            col_style: vec![Vec::new(); columns],
            ratios: self.ratios(&node, columns),
            ..Table::default()
        };
        // The header state of each row's cells, `None` for a row no cell starts in.
        let mut heads: Vec<Option<bool>> = vec![None; height];
        for p in &placed {
            let header = p.node.name == "table_header";
            *heads[p.row].get_or_insert(true) &= header;
        }
        table.head = (0..height).filter(|&r| heads[r] == Some(true)).collect();
        let at_cell = |row, column, at| Point {
            node: index,
            cell: Some((row, column)),
            at: Some(at),
        };
        let mut lengths = Vec::with_capacity(placed.len());
        for p in &placed {
            let mut data = CellData::new(p.row, p.column);
            data.span = p.span;
            if p.node.name == "table_header" && heads[p.row] != Some(true) {
                data.header = Some(true);
            }
            let widths = tables::colwidth(p.node).unwrap_or_default();
            for (j, px) in widths.into_iter().take(p.span[0]).enumerate() {
                if px != 0. && px.is_finite() {
                    let px = px.round().clamp(1., f64::from(u32::MAX)) as u32;
                    table.widths.push((p.row, p.column + j, px));
                }
            }
            let text = self.cell(p.node, &mut data, at_cell(p.row, p.column, 0));
            lengths.push(text.len());
            match p.row.checked_sub(1) {
                None => table.header[p.column] = text,
                Some(r) => table.rows[r][p.column] = text,
            }
            // Plain cells stay out, because core looks through this list for each position.
            let plain = data.runs.is_empty()
                && data.header.is_none()
                && data.span == [1, 1]
                && data.spacing.is_none()
                && data.kind.is_none()
                && data.breaks.is_empty()
                && data.objects.is_empty()
                && data.inline.is_empty();
            if !plain {
                table.cells.push(data);
            }
        }
        table.widths.sort_unstable();

        let starts: Vec<Point> = placed.iter().map(|p| at_cell(p.row, p.column, 0)).collect();
        let Some((&first, tail)) = starts.first().zip(placed.last()) else {
            return;
        };
        let last = at_cell(tail.row, tail.column, *lengths.last().unwrap_or(&0));
        // The end of a cell or row is the start of the next cell.
        let next = |i: usize| starts.get(i).copied().unwrap_or(last);
        for (i, p) in placed.iter().enumerate() {
            self.mark(p.node, starts[i], next(i + 1));
        }
        let mut i = 0;
        for (r, row) in rows.iter().enumerate() {
            let start = next(i);
            while placed.get(i).is_some_and(|p| p.row == r) {
                i += 1;
            }
            self.mark(row, start, next(i));
        }
        self.mark(&node, first, last);
        let kind = Kind::Table(Box::new(table));
        self.numbering.step(&kind);
        self.nodes.push((Id::new(), NodeData::new(kind), None));
    }

    /// Joins a cell's blocks into its one text.
    fn cell(&mut self, cell: &Node, data: &mut CellData, start: Point) -> String {
        let mut all = NodeData::new(Kind::Para);
        let mut numbering = Numbering::default();
        let mut spacings = Vec::new();
        for (i, block) in child_nodes(cell).enumerate() {
            let mut kind = self.textblock(block);
            let linked = block.attrs.get("blockId").is_some_and(|v| *v != Any::Null);
            if linked && matches!(kind, Kind::Mermaid | Kind::Code { id: None, .. }) {
                self.note(What::CellCodeLink);
            }
            self.number(&mut numbering, order(block), &mut kind);
            let spacing = self.spacing(block);
            if kind.is_rich() {
                spacings.push(spacing);
            }
            if i == 0 {
                data.spacing = spacing;
                data.kind = (kind != Kind::Para).then(|| kind.clone());
            } else {
                data.breaks.push((all.text.len(), kind.clone()));
                all.text.push('\n');
                push_run(&mut all.marks, 1, Marks::default());
            }
            let point = Point {
                // Even a formula hangs from its own line here, not from the table's top.
                at: Some(all.text.len()),
                ..start
            };
            self.content(block, &mut all, point, kind.is_rich());
            self.mark(block, point, point.at(all.text.len()));
        }
        if spacings.windows(2).any(|w| w[0] != w[1]) {
            self.note(What::CellSpacing);
        }
        if all.marks.iter().any(|m| m.1 != Marks::default()) {
            data.runs = all.marks;
        }
        data.objects = all.objects;
        data.inline = all.inline;
        all.text
    }

    fn ratios(&mut self, node: &Node, columns: usize) -> Vec<f64> {
        let ratios: Vec<f64> = match node.attrs.get("colRatios") {
            None | Some(Any::Null) => return Vec::new(),
            Some(Any::Array(values)) => values.iter().filter_map(number).collect(),
            Some(_) => Vec::new(),
        };
        let fits = ratios.len() == columns && ratios.iter().all(|v| v.is_finite() && *v > 0.);
        if !fits {
            self.note(What::Repaired("colRatios"));
        }
        if fits { ratios } else { Vec::new() }
    }
}

/// Whether an element can hang inside this kind's text.
fn spot(kind: &Kind) -> bool {
    kind.is_text() && !matches!(kind, Kind::Math | Kind::Mermaid)
}

/// What a figure's `src` becomes.
pub(super) fn figure_source(cx: &mut Cx, element: Id, src: &str) -> String {
    let scheme = |prefix: &str| {
        src.get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    };
    if scheme("data:") {
        let decoded = src[5..].split_once(',').and_then(|(head, body)| {
            let mime = head.strip_suffix(";base64")?;
            let body: String = body.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            Some((mime, STANDARD.decode(body).ok()?))
        });
        match decoded {
            Some((mime, bytes)) if mime.starts_with("image/") && !bytes.is_empty() => {
                let known = ["image/png", "image/jpeg", "image/gif", "image/webp"];
                if !known.contains(&mime) {
                    cx.note(element, What::Undecided("image format"));
                }
                return format!("blob:{}", cx.inline(element, bytes).digest);
            }
            _ => cx.note(element, What::Undecided("figure source")),
        }
    } else if scheme("http:") || scheme("https:") || src.starts_with("//") {
        cx.note(element, What::NotShown("web figure"));
    } else if let Some(path) = src.strip_prefix('/') {
        // Tauri's `/` is the top of the library; in version 1 it is the disk's (M8).
        cx.note(element, What::NotShown("library figure"));
        return path.to_owned();
    } else if !src.is_empty() {
        cx.note(element, What::Undecided("figure source"));
    }
    src.to_owned()
}
