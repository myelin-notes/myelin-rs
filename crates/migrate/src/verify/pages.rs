//! Page content: the legacy ProseMirror tree against the version 1 nodes, and where anchors sit in it.
mod kept;
mod old;
mod tables;

use super::{
    Check, colour,
    colour::{Colour, Told},
    contract_reader::{self as raw, Block, Node},
    geometry::colour_check,
    media,
    source::{self, number, string},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use tables::{RawCell, STable};
use yrs::{
    Any, Out, ReadTxn, StickyIndex, Text, Xml, XmlElementRef, XmlFragment, XmlOut, XmlTextRef,
    branch::{Branch, BranchID},
    updates::decoder::Decode,
};

#[derive(Clone)]
pub(super) struct Marks {
    flags: u8,
    family: Option<String>,
    size: Option<u32>,
    colour: Colour,
    link: Option<(String, String)>,
}

const DELETED: &str = "content the editor would delete";

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const UNDERLINE: u8 = 4;
const STRIKE: u8 = 8;
const CODE: u8 = 16;

impl Default for Marks {
    fn default() -> Self {
        Self {
            flags: 0,
            family: None,
            size: None,
            colour: colour::INK,
            link: None,
        }
    }
}

impl Marks {
    fn same(&self, o: &Self) -> bool {
        self.flags == o.flags
            && self.family == o.family
            && self.size == o.size
            && self.link == o.link
    }
}

#[derive(Clone, PartialEq)]
enum What {
    Char(char),
    /// An inline object's keys and values; `\0` stands for null.
    Embed(Vec<(String, String)>),
}

type Unit = (What, Arc<Marks>);

#[derive(Default)]
struct Kind {
    kind: &'static str,
    level: Option<u32>,
    checked: bool,
    callout: String,
    lang: String,
    start: u32,
    id: Option<String>,
    spacing: Option<String>,
}

impl Kind {
    fn paragraph() -> Self {
        Self {
            kind: "p",
            start: 1,
            ..Self::default()
        }
    }
}

#[derive(Default)]
struct SNode {
    kind: Kind,
    units: Vec<Unit>,
    caption: Vec<Unit>,
    src: String,
    alt: String,
    width: Option<f64>,
    aspect: Option<f64>,
    table: Option<STable>,
}

enum Place {
    /// Byte offsets by UTF-16 index of a text, or by child index of an element.
    At {
        node: usize,
        cell: Option<(usize, usize)>,
        spot: bool,
        offsets: Vec<u32>,
    },
    /// Between rows, cells or blocks: the cell and byte each child index stands for.
    Gap {
        node: usize,
        to: Vec<((usize, usize), u32)>,
    },
}

pub(super) struct Page {
    nodes: Vec<SNode>,
    places: HashMap<BranchID, Place>,
    root: Option<BranchID>,
    issues: HashSet<&'static str>,
    old: bool,
    /// Format 1, whose marks were Markdown.
    v1: bool,
    /// An old page as the normalizer leaves it, which is what gets compared node by node.
    upgraded: Option<Box<Page>>,
    told: Told,
    colour_changed: bool,
    colour_lost: bool,
    /// Formulas and diagrams in cells: node, cell, and the bytes of the block.
    formulas: Vec<(usize, (usize, usize), u32, u32)>,
    /// Digests of figures that were inline data.
    blobs: Vec<String>,
}

/// Node, and the cell and byte offset of a text spot.
pub(super) type Spot = (usize, Option<(Option<(usize, usize)>, usize)>);

impl Page {
    fn position<T: ReadTxn>(&self, txn: &T, bytes: &[u8]) -> Option<Spot> {
        let at = StickyIndex::decode_v1(bytes).ok()?;
        let found = at.get_offset(txn)?;
        let id = found.branch.id();
        if Some(&id) == self.root.as_ref() {
            return Some(((found.index as usize).min(self.nodes.len()), None));
        }
        match self.places.get(&id)? {
            Place::Gap { node, to } => {
                let (cell, at) = *to.get(found.index as usize).or(to.last())?;
                Some((*node, Some((Some(cell), at as usize))))
            }
            Place::At {
                node,
                cell,
                spot,
                offsets,
            } => {
                let at = offsets.get(found.index as usize).or(offsets.last());
                let at = at.copied().unwrap_or(0) as usize;
                Some((*node, spot.then_some((*cell, at))))
            }
        }
    }

    /// Where Tauri hangs an anchor with these positions.
    fn resolve<T: ReadTxn>(&self, txn: &T, position: &[u8], block: &[u8]) -> Spot {
        self.position(txn, position)
            .or_else(|| self.position(txn, block))
            .unwrap_or((0, None))
    }

    /// Compares where an element hangs in the result with where Tauri's positions put it.
    #[allow(clippy::too_many_arguments)]
    pub fn place<T: ReadTxn>(
        &self,
        check: &mut Check,
        who: Option<u128>,
        txn: &T,
        positions: [&[u8]; 2],
        got: (Option<usize>, Option<raw::Spot>),
        block: Option<&Block>,
    ) {
        let want = self.resolve(txn, positions[0], positions[1]);
        let at = got.1.map(|(cell, at, _)| (cell, at));
        if !self.old {
            check.eq(who, "anchor node", got.0 == Some(want.0));
            // Version 1 may hang it at the start of a cell's formula or diagram instead.
            let start = matches!((at, want.1), (Some((Some(c), at)), Some((Some(d), byte)))
            if c == d && self.formulas.iter().any(|&(node, cell, from, to)| {
                (node, cell) == (want.0, c)
                    && at == from as usize
                    && (from as usize..=to as usize).contains(&byte)
            }));
            check.eq(who, "anchor offset", at == want.1 || start);
        } else if let Some(block) = block
            && let Some(node) = got.0
            && old::matches(self, want, block, (node, at))
        {
            // Old syntax moves every offset, so the words that follow stand for the place.
            check.0.equivalent += 1;
        } else {
            check.eq(who, "anchor offset", false);
        }
    }

    /// Drops the content, keeping where anchors can sit.
    pub fn slim(&mut self) {
        // Anchors in old pages are placed by the words around them.
        if !self.old {
            self.nodes.iter_mut().for_each(|n| *n = SNode::default());
        }
        self.upgraded = None;
    }

    pub fn blobs(&self) -> impl Iterator<Item = &String> {
        self.blobs
            .iter()
            .chain(self.upgraded.iter().flat_map(|p| &p.blobs))
    }
}

/// Whether the schema can create this mark: its name, and the attribute it has no default for.
fn known_mark(name: &str, value: &Any, old: bool) -> bool {
    let required = match name.split("--").next().unwrap_or("") {
        "bold" | "italic" | "underline" | "strikethrough" | "code" => return true,
        "noteLink" => return old,
        "link" => "href",
        "fontFamily" => "family",
        "fontSize" => "size",
        "textColor" => "color",
        _ => return false,
    };
    source::get(value, required).is_some()
}

fn attrs<T: ReadTxn>(e: &XmlElementRef, txn: &T) -> BTreeMap<String, Any> {
    e.attributes(txn)
        .filter_map(|(k, v)| match v {
            Out::Any(v) => Some((k.to_owned(), v)),
            _ => None,
        })
        .collect()
}

fn text_of(v: Option<&Any>) -> Option<String> {
    v.and_then(string).map(str::to_owned)
}

fn spacing(v: Option<&Any>) -> Option<String> {
    text_of(v).filter(|s| ["compact", "normal", "relaxed", "double"].contains(&s.as_str()))
}

fn embed<const N: usize>(fields: [(&str, Option<String>); N]) -> What {
    let mut all: Vec<_> = fields
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.unwrap_or_else(|| "\0".into())))
        .collect();
    all.sort();
    What::Embed(all)
}

/// Node index, cell, and whether a text spot can be held there.
type Spotting = (usize, Option<(usize, usize)>, bool);

struct Reader<'a, T> {
    txn: &'a T,
    page: Page,
    ids: HashSet<String>,
}

/// A block's units, and the places in it with offsets from its start.
struct Inline {
    units: Vec<Unit>,
    bytes: u32,
    places: Vec<(BranchID, Vec<u32>)>,
    /// The block holds what makes Tauri delete it.
    refused: bool,
}

impl<T: ReadTxn> Reader<'_, T> {
    fn issue(&mut self, why: &'static str) {
        self.page.issues.insert(why);
    }

    fn marks(&mut self, attributes: Option<&yrs::types::Attrs>) -> Marks {
        let mut m = Marks::default();
        let set = || {
            (attributes.iter().flat_map(|a| a.iter()))
                .filter(|(_, v)| !matches!(v, Any::Null | Any::Undefined))
                .map(|(name, value)| (name.split("--").next().unwrap_or(""), value))
        };
        for (name, value) in set() {
            let part = |k| source::get(value, k);
            match name {
                "bold" => m.flags |= BOLD,
                "italic" => m.flags |= ITALIC,
                "underline" => m.flags |= UNDERLINE,
                "strikethrough" => m.flags |= STRIKE,
                "code" => m.flags |= CODE,
                "fontFamily" => m.family = text_of(part("family")).filter(|s| !s.is_empty()),
                "fontSize" => {
                    let size = part("size").and_then(number).map(f64::round);
                    m.size = size
                        .filter(|s| (1. ..=65535.).contains(s))
                        .map(|s| s as u32);
                }
                "textColor" => {
                    let css = part("color").and_then(string).unwrap_or("");
                    match Colour::text(css, self.page.told) {
                        colour::Text::Same(c) => m.colour = c,
                        colour::Text::Changed(c) => {
                            self.page.colour_changed = true;
                            m.colour = c.unwrap_or(colour::INK);
                        }
                        colour::Text::Lost => self.page.colour_lost = true,
                    }
                }
                "link" => {
                    m.link = text_of(part("href"))
                        .filter(|s| !s.is_empty())
                        .map(|href| (href, text_of(part("title")).unwrap_or_default()));
                }
                _ => {}
            }
        }
        m
    }

    fn chars(&mut self, text: &XmlTextRef, plain: bool, out: &mut Inline) {
        let mut offsets = vec![];
        let chunks = text.diff(self.txn, |_| ());
        // y-prosemirror deletes the whole text when any run of it breaks the schema.
        let refused = chunks.iter().any(|chunk| {
            let mut set = (chunk.attributes.iter().flat_map(|a| a.iter()))
                .filter(|(_, v)| !matches!(v, Any::Null | Any::Undefined));
            !matches!(chunk.insert, Out::Any(Any::String(_)))
                || set.any(|(name, v)| plain || !known_mark(name, v, self.page.old))
        });
        if refused {
            self.issue(DELETED);
            return;
        }
        for chunk in chunks {
            let Out::Any(Any::String(s)) = chunk.insert else {
                continue;
            };
            let marks = if plain {
                Marks::default()
            } else {
                self.marks(chunk.attributes.as_deref())
            };
            let marks = Arc::new(marks);
            for c in s.chars() {
                offsets.resize(offsets.len() + c.len_utf16(), out.bytes);
                let what = match c {
                    '\n' if !plain => embed([("type", Some("hardBreak".into()))]),
                    '\r' if !plain => What::Char(' '),
                    '\u{1}' => What::Char(' '),
                    c => What::Char(c),
                };
                out.bytes += match what {
                    What::Char(c) => c.len_utf8() as u32,
                    What::Embed(_) => 1,
                };
                out.units.push((what, marks.clone()));
            }
        }
        offsets.push(out.bytes);
        let branch: &Branch = text.as_ref();
        out.places.push((branch.id(), offsets));
    }

    /// The inline content of one textblock.
    fn inline(&mut self, e: &XmlElementRef, plain: bool) -> Inline {
        let mut out = Inline {
            units: vec![],
            bytes: 0,
            places: vec![],
            refused: false,
        };
        let mut children = vec![];
        for child in e.children(self.txn) {
            children.push(out.bytes);
            let atom = match child {
                XmlOut::Text(t) => {
                    self.chars(&t, plain, &mut out);
                    continue;
                }
                XmlOut::Element(atom) => atom,
                _ => {
                    self.issue(DELETED);
                    continue;
                }
            };
            let a = attrs(&atom, self.txn);
            let required: Option<&[&str]> = match &**atom.tag() {
                "hardBreak" | "mathInline" => Some(&[]),
                "mention" => Some(&["id", "label"]),
                "noteLink" => Some(&["title"]),
                _ => None,
            };
            // A block of literal text cannot hold a node, so Tauri deletes the block.
            out.refused |= plain && required.is_some();
            if plain || !required.is_some_and(|keys| keys.iter().all(|k| a.contains_key(*k))) {
                self.issue(DELETED);
                continue;
            }
            let get = |k: &str| text_of(a.get(k));
            let mut inner = String::new();
            let mut inside = vec![atom.as_ref() as &Branch];
            let texts: Vec<_> = atom.children(self.txn).collect();
            for t in &texts {
                if let XmlOut::Text(t) = t {
                    for chunk in t.diff(self.txn, |_| ()) {
                        if let Out::Any(Any::String(s)) = chunk.insert {
                            inner.push_str(&s);
                        }
                    }
                    inside.push(t.as_ref());
                }
            }
            for branch in inside {
                let at = vec![out.bytes; 1];
                out.places.push((branch.id(), at));
            }
            let what = match &**atom.tag() {
                "hardBreak" => embed([("type", Some("hardBreak".into()))]),
                "mathInline" => embed([("latex", Some(inner))]),
                "mention" => embed([
                    ("type", Some("mention".into())),
                    ("id", get("id")),
                    ("label", get("label")),
                ]),
                "noteLink" => {
                    let frame = get("pageFrameId");
                    embed([
                        ("type", Some("noteLink".into())),
                        ("title", get("title")),
                        ("noteId", get("noteId")),
                        (
                            "pageFrameId",
                            frame.map(|id| source::reference(&id).unwrap_or(id)),
                        ),
                    ])
                }
                _ => {
                    self.issue(DELETED);
                    continue;
                }
            };
            out.units.push((what, Arc::default()));
            out.bytes += 1;
        }
        children.push(out.bytes);
        let branch: &Branch = e.as_ref();
        out.places.push((branch.id(), children));
        out
    }

    fn register(&mut self, places: Vec<(BranchID, Vec<u32>)>, at: Spotting, base: u32) {
        for (id, mut offsets) in places {
            offsets.iter_mut().for_each(|o| *o += base);
            let place = Place::At {
                node: at.0,
                cell: at.1,
                spot: at.2,
                offsets,
            };
            self.page.places.insert(id, place);
        }
    }

    fn textblock(&mut self, e: &XmlElementRef) -> Option<(Kind, Inline)> {
        let a = attrs(e, self.txn);
        let mut kind = Kind {
            spacing: spacing(a.get("lineSpacing")),
            start: 1,
            ..Kind::default()
        };
        let indent = |r: &mut Self| {
            let v = a.get("indent").map_or(Some(0.), number).unwrap_or(0.);
            if !(0. ..=4.).contains(&v) || v.fract() != 0. {
                r.issue("list indent out of range");
                return 0;
            }
            v as u32
        };
        let mut plain = false;
        kind.kind = match &**e.tag() {
            "paragraph" => "p",
            "heading" => {
                let level = a
                    .get("level")
                    .and_then(|v| number(v).or_else(|| string(v).and_then(|s| s.parse().ok())));
                let level = level.filter(|v| v.is_finite()).unwrap_or(1.);
                kind.level = Some(level.trunc().clamp(1., 6.) as u32);
                "h"
            }
            "bulletListItem" => {
                kind.level = Some(indent(self));
                "bullet"
            }
            "orderedListItem" => {
                kind.level = Some(indent(self));
                let order = a.get("order").and_then(number);
                let order =
                    order.filter(|v| v.fract() == 0. && (0. ..=4294967295.).contains(v));
                kind.start = order.map_or(1, |v| v as u32);
                "ordered"
            }
            "checkListItem" => {
                kind.level = Some(indent(self));
                kind.checked = a.get("checked") == Some(&Any::Bool(true));
                "task"
            }
            "blockquote" => {
                kind.callout = text_of(a.get("calloutType")).unwrap_or_default();
                "quote"
            }
            "codeBlock" => {
                plain = true;
                kind.spacing = None;
                let lang = text_of(a.get("language")).unwrap_or_default();
                if lang.eq_ignore_ascii_case("mermaid") {
                    "mermaid"
                } else {
                    kind.lang = lang;
                    let id = text_of(a.get("blockId")).and_then(|id| source::reference(&id));
                    kind.id = id.filter(|id| self.ids.insert(id.clone()));
                    "code"
                }
            }
            "mathBlock" => {
                plain = true;
                kind.spacing = None;
                "math"
            }
            _ => return None,
        };
        let inline = self.inline(e, plain);
        (!inline.refused).then_some((kind, inline))
    }

    /// The table as `fixTables` leaves it, with the places inside its cells.
    fn table(&mut self, e: &XmlElementRef, node: usize) -> STable {
        let branch: &Branch = e.as_ref();
        let a = attrs(e, self.txn);
        let mut bad = false;
        let mut rows = Vec::new();
        // The branches of each row and of its cells, by child index.
        let mut stored: Vec<(BranchID, Vec<BranchID>)> = Vec::new();
        for row in e.children(self.txn) {
            let XmlOut::Element(row) = row else {
                self.issue(DELETED);
                continue;
            };
            let branch: &Branch = row.as_ref();
            stored.push((branch.id(), Vec::new()));
            let mut cells = Vec::new();
            for cell in row.children(self.txn) {
                let XmlOut::Element(cell) = cell else {
                    self.issue(DELETED);
                    continue;
                };
                let a = attrs(&cell, self.txn);
                let span = |k: &str| match a.get(k).map(number) {
                    None => Some(1),
                    Some(v) => v
                        .filter(|v| v.fract() == 0. && (1. ..=1000.).contains(v))
                        .map(|v| v as usize),
                };
                let (Some(w), Some(h)) = (span("colspan"), span("rowspan")) else {
                    bad = true;
                    continue;
                };
                let widths = source::list(a.get("colwidth"))
                    .iter()
                    .map(|v| {
                        number(v)
                            .map(f64::round)
                            .filter(|v| *v >= 1.)
                            .map(|v| v as u32)
                    })
                    .collect();
                let mut out = RawCell {
                    span: [w, h],
                    header: &**cell.tag() == "table_header",
                    widths,
                    ..RawCell::default()
                };
                let branch: &Branch = cell.as_ref();
                out.id = Some(branch.id());
                if let Some(row) = stored.last_mut() {
                    row.1.push(branch.id());
                }
                let mut base = 0;
                for block in cell.children(self.txn) {
                    let XmlOut::Element(block) = block else {
                        self.issue(DELETED);
                        continue;
                    };
                    let Some((kind, inline)) = self.textblock(&block) else {
                        self.issue(DELETED);
                        continue;
                    };
                    base += u32::from(!out.blocks.is_empty());
                    if ["math", "mermaid"].contains(&kind.kind) {
                        out.formulas.push((base, base + inline.bytes));
                    }
                    let shifted = inline.places.into_iter().map(|(id, mut at)| {
                        at.iter_mut().for_each(|o| *o += base);
                        (id, at)
                    });
                    out.places.extend(shifted);
                    base += inline.bytes;
                    out.blocks.push((kind, inline.units));
                }
                // A cell must hold a text block; the repair fills the hole.
                if out.blocks.is_empty() {
                    self.issue(DELETED);
                } else {
                    cells.push(out);
                }
            }
            rows.push(cells);
        }
        let mut table = tables::fix(rows);
        self.gaps(branch.id(), node, &table, &stored);
        table.broken |= bad;
        for cell in &mut table.cells {
            let formulas = cell.formulas.iter().map(|&(a, b)| (node, cell.at, a, b));
            self.page.formulas.extend(formulas);
            let places = std::mem::take(&mut cell.places);
            self.register(places, (node, Some(cell.at), true), 0);
        }
        let ratios: Vec<f64> = source::list(a.get("colRatios"))
            .iter()
            .filter_map(number)
            .filter(|v| v.is_finite() && *v > 0.)
            .collect();
        if ratios.len() == table.size[0]
            && source::list(a.get("colRatios")).len() == ratios.len()
        {
            table.ratios = ratios;
        }
        table
    }

    /// Positions between the parts of a table go to the start of what follows, or to the end.
    fn gaps(
        &mut self,
        table: BranchID,
        node: usize,
        grid: &STable,
        rows: &[(BranchID, Vec<BranchID>)],
    ) {
        let cells = &grid.cells;
        let Some(last) = cells.last() else {
            return;
        };
        let out = |k: usize| {
            (cells.get(k)).map_or((last.at, last.start(last.blocks.len())), |c| (c.at, 0))
        };
        let row_start = |r: usize| out(cells.partition_point(|c| c.at.0 < r));
        let by_id: HashMap<&BranchID, usize> = (cells.iter().enumerate())
            .filter_map(|(k, c)| Some((c.id.as_ref()?, k)))
            .collect();
        let mut gap = |id: BranchID, to| {
            self.page.places.insert(id, Place::Gap { node, to });
        };
        gap(table, (0..=rows.len()).map(row_start).collect());
        for (r, (row, own)) in rows.iter().enumerate() {
            let mut to: Vec<_> = (own.iter())
                .map(|id| by_id.get(id).map_or_else(|| row_start(r + 1), |&k| out(k)))
                .collect();
            to.push(row_start(r + 1));
            gap(row.clone(), to);
        }
        for (k, cell) in cells.iter().enumerate() {
            let Some(id) = &cell.id else { continue };
            let mut to: Vec<_> = (0..cell.blocks.len())
                .map(|b| (cell.at, cell.start(b)))
                .collect();
            to.push(out(k + 1));
            gap(id.clone(), to);
        }
    }

    fn top(&mut self, e: &XmlElementRef) {
        let at = self.page.nodes.len();
        let mut node = SNode::default();
        match &**e.tag() {
            tag @ ("horizontalRule" | "pageBreak") => {
                node.kind.kind = if tag == "pageBreak" { "break" } else { "rule" };
                let branch: &Branch = e.as_ref();
                self.register(vec![(branch.id(), vec![0])], (at, None, false), 0);
            }
            "table" => {
                node.kind.kind = "table";
                node.table = Some(self.table(e, at));
            }
            "figure" => {
                node.kind.kind = "figure";
                let a = attrs(e, self.txn);
                if !a.contains_key("src") {
                    self.issue(DELETED);
                    return;
                }
                node.kind.spacing = spacing(a.get("lineSpacing"));
                node.src = text_of(a.get("src")).unwrap_or_default();
                node.alt = text_of(a.get("alt")).unwrap_or_default();
                let width = a.get("width").and_then(number);
                node.width = width.filter(|v| (0.15..1.).contains(v));
                node.aspect =
                    (a.get("aspect").and_then(number)).filter(|v| v.is_finite() && *v > 0.);
                if let Some(bytes) = media::data_url(&node.src) {
                    self.page.blobs.push(media::hex(&bytes));
                }
                let inline = self.inline(e, false);
                self.register(inline.places, (at, None, false), 0);
                node.caption = inline.units;
            }
            _ => {
                let Some((kind, inline)) = self.textblock(e) else {
                    self.issue(DELETED);
                    return;
                };
                let spot = !["math", "mermaid"].contains(&kind.kind);
                self.register(inline.places, (at, None, spot), 0);
                node.kind = kind;
                node.units = inline.units;
            }
        }
        self.page.nodes.push(node);
    }
}

fn read_fragment<T: ReadTxn>(txn: &T, name: &str, old: bool, told: Told) -> Page {
    let mut reader = Reader {
        txn,
        ids: HashSet::new(),
        page: Page {
            nodes: vec![],
            places: HashMap::new(),
            root: None,
            issues: HashSet::new(),
            old,
            v1: false,
            upgraded: None,
            told,
            colour_changed: false,
            colour_lost: false,
            formulas: vec![],
            blobs: vec![],
        },
    };
    let name: Arc<str> = name.into();
    if let Some(fragment) = txn.get_xml_fragment(name) {
        let branch: &Branch = fragment.as_ref();
        reader.page.root = Some(branch.id());
        for child in fragment.children(txn) {
            match child {
                XmlOut::Element(e) => reader.top(&e),
                _ => reader.issue(DELETED),
            }
        }
    }
    reader.page
}

pub(super) fn read<T: ReadTxn>(txn: &T, uuid: &str, format: Option<&Any>, told: Told) -> Page {
    let format = format.and_then(number).unwrap_or(1.);
    let name = format!("pf-{uuid}");
    let mut page = read_fragment(txn, &name, format < 3., told);
    if page.old {
        page.v1 = format < 2.;
        let format = if page.v1 { 1 } else { 2 };
        page.upgraded = Some(Box::new(old::upgrade(txn, &name, format, told)));
    }
    page
}

fn units_of(runs: &raw::Runs, palette: &BTreeMap<u8, [u8; 4]>) -> Vec<Unit> {
    let mut out = vec![];
    for (insert, attrs) in runs {
        let mut m = Marks::default();
        for (name, value) in attrs {
            let on = *value == Any::Bool(true);
            match name.as_str() {
                "bold" if on => m.flags |= BOLD,
                "italic" if on => m.flags |= ITALIC,
                "underline" => m.flags |= UNDERLINE,
                "strike" => m.flags |= STRIKE,
                "code" => m.flags |= CODE,
                "fontFamily" => m.family = text_of(Some(value)),
                "fontSize" => m.size = number(value).map(|v| v as u32),
                "color" => {
                    m.colour = Colour::index(number(value).unwrap_or(0.) as u32, palette);
                }
                "link" => {
                    m.link = string(value)
                        .map(|href| (href.to_owned(), String::new()))
                        .or_else(|| {
                            Some((
                                text_of(source::get(value, "href"))?,
                                text_of(source::get(value, "title")).unwrap_or_default(),
                            ))
                        });
                }
                _ => {}
            }
        }
        let m = Arc::new(m);
        match insert {
            Ok(s) => out.extend(s.chars().map(|c| (What::Char(c), m.clone()))),
            Err(Any::Map(fields)) => {
                let mut all: Vec<_> = fields
                    .iter()
                    .map(|(k, v)| {
                        let v = match v {
                            Any::String(s) => s.to_string(),
                            Any::Null => "\0".into(),
                            other => other.to_string(),
                        };
                        (k.clone(), v)
                    })
                    .collect();
                all.sort();
                out.push((What::Embed(all), m.clone()));
            }
            Err(_) => out.push((What::Embed(vec![]), m.clone())),
        }
    }
    out
}

/// Characters and objects under `text`, and only if they agree, their marks under `marks`.
fn same_units(
    check: &mut Check,
    who: u128,
    fields: [&'static str; 2],
    got: &[Unit],
    want: &[Unit],
    palette: &BTreeMap<u8, [u8; 4]>,
) {
    let text = got.len() == want.len() && got.iter().zip(want).all(|(g, w)| g.0 == w.0);
    check.eq(Some(who), fields[0], text);
    if text {
        // The marks of a line break or an object show nothing.
        let shown = || (got.iter().zip(want)).filter(|(_, w)| matches!(w.0, What::Char(_)));
        check.eq(Some(who), fields[1], shown().all(|(g, w)| g.1.same(&w.1)));
        let colours = shown().all(|(g, w)| g.1.colour.same(w.1.colour));
        colour_check(check, Some(who), colours, palette);
    }
}

fn subsequence(needle: &str, hay: &str) -> bool {
    let mut hay = hay.chars().filter(|c| c.is_alphanumeric());
    needle
        .chars()
        .filter(|c| c.is_alphanumeric())
        .all(|c| hay.any(|h| h == c))
}

fn gather(units: &[Unit], full: &mut String, plain: &mut String) {
    let mut link = None;
    for (what, marks) in units {
        let href = marks.link.as_ref().map(|l| l.0.clone());
        if href != link {
            full.push_str(link.as_deref().unwrap_or(""));
            link = href;
        }
        match what {
            What::Char(c) => {
                full.push(*c);
                plain.push(*c);
            }
            What::Embed(fields) => {
                for key in ["label", "latex", "title"] {
                    for (_, v) in fields.iter().filter(|f| f.0 == key) {
                        full.push_str(v);
                        plain.push_str(v);
                    }
                }
            }
        }
    }
    full.push_str(link.as_deref().unwrap_or(""));
}

struct Got<'a> {
    kind: &'a str,
    fields: Option<&'a Any>,
}

fn cell_kind(check: &mut Check, who: u128, got: Got, want: &Kind) {
    let field = |k: &str| got.fields.and_then(|f| source::get(f, k));
    let text = |k: &str| field(k).and_then(string).unwrap_or("");
    let level = field("level").and_then(number).map(|v| v as u32);
    let same = got.kind == want.kind
        && want
            .level
            .is_none_or(|l| level.unwrap_or(u32::from(want.kind == "h")) == l)
        && (field("checked") == Some(&Any::Bool(true))) == want.checked
        && text("callout") == want.callout
        && text("lang") == want.lang
        && field("id").and_then(string) == want.id.as_deref();
    check.eq(Some(who), "cell block kind", same);
    if want.kind == "ordered" {
        let start = field("start").and_then(number).map_or(1, |v| v as u32);
        if start != want.start {
            check.approved(Some(who), "list number");
        }
    }
}

fn table(
    check: &mut Check,
    who: u128,
    node: &Node,
    want: &STable,
    palette: &BTreeMap<u8, [u8; 4]>,
) {
    let Some(got) = &node.table else {
        check.eq(Some(who), "table", false);
        return;
    };
    if want.broken {
        let mut hay = String::new();
        let mut needle = String::new();
        for cell in got.cells.iter().flatten() {
            gather(&units_of(&cell.runs, palette), &mut hay, &mut String::new());
        }
        for (_, units) in want.cells.iter().flat_map(|c| &c.blocks) {
            gather(units, &mut needle, &mut String::new());
        }
        check.eq(Some(who), "table text", subsequence(&needle, &hay));
        check.unavailable(Some(who), "table", "table needs repair");
        return;
    }
    let [w, h] = want.size;
    let size = got.columns.len() == w && got.cells.len() == h;
    check.eq(Some(who), "table size", size);
    if !size {
        return;
    }
    check.eq(
        Some(who),
        "table align",
        got.align.iter().all(String::is_empty),
    );
    check.eq(Some(who), "table ratios", got.ratios == want.ratios);
    let mut covered = 0;
    for cell in &want.cells {
        let (r, c) = cell.at;
        let found = &got.cells[r][c];
        check.eq(Some(who), "cell span", found.span == cell.span);
        let header = got.head.contains(&r) || found.header == Some(true);
        check.eq(Some(who), "cell header", header == cell.header);
        covered += cell.span[0] * cell.span[1] - 1;
        for (y, row) in got.cells.iter().enumerate().skip(r).take(cell.span[1]) {
            for (x, other) in row.iter().enumerate().skip(c).take(cell.span[0]) {
                if (y, x) != (r, c) {
                    let empty = other.span == [0, 0] && other.runs.is_empty();
                    check.eq(Some(who), "covered cell", empty);
                }
            }
        }
        // Later blocks of a cell start at an embed that names their kind.
        let mut parts: Vec<(Option<Any>, Vec<Unit>)> = vec![(found.kind.clone(), vec![])];
        for unit in units_of(&found.runs, palette) {
            if matches!(&unit.0, What::Embed(f) if f.iter().any(|f| f.0 == "block")) {
                parts.push((None, vec![]));
            } else {
                parts.last_mut().unwrap().1.push(unit);
            }
        }
        let kinds = found.runs.iter().filter_map(|(insert, _)| match insert {
            Err(v) => source::get(v, "block").cloned(),
            Ok(_) => None,
        });
        for (part, kind) in parts.iter_mut().skip(1).zip(kinds) {
            part.0 = Some(kind);
        }
        check.eq(Some(who), "cell blocks", parts.len() == cell.blocks.len());
        for ((kind, units), (want_kind, want_units)) in parts.iter().zip(&cell.blocks) {
            let name = kind.as_ref().and_then(|k| source::get(k, "kind"));
            let got = Got {
                kind: name.and_then(string).unwrap_or("p"),
                fields: kind.as_ref(),
            };
            cell_kind(check, who, got, want_kind);
            same_units(
                check,
                who,
                ["cell text", "cell marks"],
                units,
                want_units,
                palette,
            );
        }
        let first = cell.blocks.first().and_then(|b| b.0.spacing.clone());
        check.eq(Some(who), "cell spacing", found.spacing == first);
        if cell.blocks.iter().any(|b| b.0.spacing != first) {
            check.approved(Some(who), "cell spacing");
        }
    }
    let hidden = got
        .cells
        .iter()
        .flatten()
        .filter(|c| c.span == [0, 0])
        .count();
    check.eq(Some(who), "covered cell", hidden == covered);
    check.eq(Some(who), "table widths", got.widths == want.widths);
}

pub(super) fn compare(
    check: &mut Check,
    who: u128,
    page: &Page,
    block: &Block,
    palette: &BTreeMap<u8, [u8; 4]>,
    noted: bool,
) {
    for why in &page.issues {
        if *why != DELETED {
            check.unavailable(Some(who), "page content", why);
        } else if noted {
            check.approved(Some(who), "page content");
        } else {
            check.eq(Some(who), "page content", false);
        }
    }
    if let Some(upgraded) = &page.upgraded {
        kept::compare(check, who, page, page.v1, block, palette);
        return compare(check, who, upgraded, block, palette, noted);
    }
    if page.colour_changed {
        check.approved(Some(who), "text colour");
    }
    if page.colour_lost {
        check.eq(Some(who), "text colour", false);
    }
    // Tauri shows one empty paragraph for an empty page.
    if page.nodes.is_empty() {
        let empty = block.nodes.len() <= 1
            && block
                .nodes
                .iter()
                .all(|n| n.kind == "p" && n.runs.is_empty());
        check.eq(Some(who), "node count", empty);
        return;
    }
    check.eq(
        Some(who),
        "node count",
        block.nodes.len() == page.nodes.len(),
    );
    // The counter of each list level, as version 1 numbers runs.
    let mut numbers = [None::<u32>; 5];
    for (got, want) in block.nodes.iter().zip(&page.nodes) {
        let k = &want.kind;
        check.eq(Some(who), "node kind", got.kind == k.kind);
        let field = |key: &str| got.fields.get(key);
        let text = |key: &str| field(key).and_then(string).unwrap_or("");
        if let Some(level) = k.level {
            check.eq(Some(who), "node level", u32::from(got.level) == level);
        }
        check.eq(
            Some(who),
            "node checked",
            (field("checked") == Some(&Any::Bool(true))) == k.checked,
        );
        check.eq(Some(who), "node callout", text("callout") == k.callout);
        check.eq(Some(who), "node language", text("lang") == k.lang);
        check.eq(
            Some(who),
            "node spacing",
            got.style.get("lineSpacing").and_then(string) == k.spacing.as_deref(),
        );
        if let Some(id) = &k.id {
            check.eq(Some(who), "code block id", raw::id_text(got.id) == *id);
        }
        let level = usize::from(got.level.min(4));
        match got.kind.as_str() {
            "ordered" => {
                numbers[level + 1..].fill(None);
                let head = numbers[level].is_none();
                let shown = numbers[level].map_or_else(
                    || field("start").and_then(number).map_or(1, |v| v as u32),
                    |n| n.saturating_add(1),
                );
                numbers[level] = Some(shown);
                if k.kind == "ordered" && shown != k.start {
                    if head {
                        check.eq(Some(who), "list number", false);
                    } else {
                        check.approved(Some(who), "list number");
                    }
                }
            }
            "bullet" | "task" => numbers[level..].fill(None),
            _ => numbers = [None; 5],
        }
        if k.kind == "figure" {
            let stored = field("src");
            if let Some(bytes) = media::data_url(&want.src) {
                let digest = stored.and_then(raw::digest);
                check.eq(
                    Some(who),
                    "figure source",
                    digest == Some(media::hex(&bytes)),
                );
            } else {
                // Tauri's library paths start with `/`, version 1's do not (M8).
                let path = match want.src.strip_prefix('/') {
                    Some(path) if !path.starts_with('/') => path,
                    _ => &want.src,
                };
                let same = stored.and_then(string).unwrap_or("") == path;
                check.eq(Some(who), "figure source", same);
            }
            check.eq(Some(who), "figure alt", text("alt") == want.alt);
            for (key, want) in [("width", want.width), ("aspect", want.aspect)] {
                let got = field(key).and_then(number);
                let near = match (got, want) {
                    (Some(g), Some(w)) => (g - w).abs() <= w.abs() * 1e-6,
                    (g, w) => g == w,
                };
                check.eq(Some(who), "figure size", near);
            }
        }
        same_units(
            check,
            who,
            ["node text", "node marks"],
            &units_of(&got.runs, palette),
            &want.units,
            palette,
        );
        same_units(
            check,
            who,
            ["caption text", "caption marks"],
            &units_of(&got.caption, palette),
            &want.caption,
            palette,
        );
        if let Some(want) = &want.table {
            table(check, who, got, want, palette);
        }
    }
}
