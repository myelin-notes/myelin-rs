mod paste;

pub use paste::{MAX_PASTED_CELLS, PastedCell};

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, In, Map, MapPrelim, MapRef, Out, ReadTxn, Text,
    TextPrelim, TextRef, TransactionMut, types::Attrs,
};

use crate::{
    block::{Id, LineSpacing},
    doc::{Marker, TOKEN, ordered},
    node::{
        InlineObject, Kind, MAX_LEVEL, Marks, NodeData, OBJECT, Prop, Props, kind_fields,
        prop_any, push_run, read_marks, read_prop, write_frag,
    },
};

pub(crate) const ROW_ORDER: &str = "rowOrder";
pub(crate) const ROW_RECORDS: &str = "rowRecords";
const COLUMNS: &str = "columns";
const RATIOS: &str = "colRatios";
pub(crate) const ALIGN: &str = "align.";
pub(crate) const COL: &str = "col.";
/// Row record keys; cell records are `<column>:<field>` beside the cell's text at `<column>`.
pub(crate) const HEAD: &str = ":head";
pub(crate) const GONE: &str = ":gone";
pub(crate) const WIDTH: &str = ":w";

#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash,
)]
pub enum Align {
    #[default]
    None,
    Left,
    Center,
    Right,
}

impl Align {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "left" => Self::Left,
            "center" => Self::Center,
            "right" => Self::Right,
            _ => Self::None,
        }
    }
}

/// A table as every replica projects it: `header` is the first row, `rows` the rest, each in `columns` order.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub columns: Vec<String>,
    pub align: Vec<Align>,
    /// Cell text; `\n` separates blocks (see `CellData::breaks`) and `OBJECT` stands for an inline object.
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub col_style: Vec<Props>,
    /// Relative column widths; empty means even.
    #[serde(default)]
    pub ratios: Vec<f64>,
    /// Cell widths in px as (row, column, width), ordered; a merged cell's lie along its first row.
    #[serde(default)]
    pub widths: Vec<(usize, usize, u32)>,
    /// Ascending rows whose cells are header cells unless their record says otherwise.
    #[serde(default)]
    pub head: Vec<usize>,
    /// Only the cells that hold more than plain text, ordered by row then column.
    #[serde(default)]
    pub cells: Vec<CellData>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct CellData {
    pub row: usize,
    pub column: usize,
    /// Marks by byte length over the whole cell text; empty when there are none.
    pub runs: Vec<(usize, Marks)>,
    pub header: Option<bool>,
    /// Columns and rows covered.
    pub span: [usize; 2],
    pub spacing: Option<LineSpacing>,
    /// The first block's kind; `None` is a paragraph.
    pub kind: Option<Kind>,
    /// The offset of each `\n` that starts another block, with that block's kind.
    pub breaks: Vec<(usize, Kind)>,
    pub objects: Vec<(usize, String)>,
    pub inline: Vec<(usize, InlineObject)>,
    /// Row record and column key holding a merged cell's content, when not this cell's own.
    #[serde(skip)]
    pub(crate) source: Option<(Id, Arc<str>)>,
}

impl CellData {
    pub fn new(row: usize, column: usize) -> Self {
        Self {
            row,
            column,
            runs: Vec::new(),
            header: None,
            span: [1, 1],
            spacing: None,
            kind: None,
            breaks: Vec::new(),
            objects: Vec::new(),
            inline: Vec::new(),
            source: None,
        }
    }

    fn is_plain(&self) -> bool {
        self.runs.is_empty()
            && self.header.is_none()
            && self.span == [1, 1]
            && self.spacing.is_none()
            && self.kind.is_none()
            && self.source.is_none()
            && !self.is_formatted()
    }

    /// Whether the text alone cannot express the content.
    fn is_formatted(&self) -> bool {
        !(self.runs.is_empty()
            && self.breaks.is_empty()
            && self.objects.is_empty()
            && self.inline.is_empty())
    }
}

/// A code block of a cell; `at` is its first byte in the cell's text.
#[derive(Clone, Copy, Debug)]
pub struct CellCode<'a> {
    pub row: usize,
    pub column: usize,
    pub at: usize,
    pub lang: &'a str,
    pub id: Option<Id>,
}

impl Table {
    pub fn cell(&self, row: usize, col: usize) -> Option<&str> {
        let r = if row == 0 {
            &self.header
        } else {
            self.rows.get(row - 1)?
        };
        r.get(col).map(String::as_str)
    }

    pub fn row_count(&self) -> usize {
        self.rows.len() + 1
    }

    fn find(&self, row: usize, col: usize) -> Result<usize, usize> {
        self.cells
            .binary_search_by_key(&(row, col), |d| (d.row, d.column))
    }

    pub fn data(&self, row: usize, col: usize) -> Option<&CellData> {
        self.find(row, col).ok().map(|i| &self.cells[i])
    }

    /// The code blocks of all cells in document order, without copying any text.
    pub fn code_blocks(&self) -> impl Iterator<Item = CellCode<'_>> {
        self.cells.iter().flat_map(|d| {
            let first = d.kind.iter().map(|k| (0, k));
            let later = d.breaks.iter().map(|(at, k)| (at + 1, k));
            first.chain(later).filter_map(|(at, kind)| match kind {
                Kind::Code { lang, id } => Some(CellCode {
                    row: d.row,
                    column: d.column,
                    at,
                    lang,
                    id: *id,
                }),
                _ => None,
            })
        })
    }

    /// The text of the block starting at byte `at` of a cell.
    pub fn block_text(&self, row: usize, column: usize, at: usize) -> &str {
        let text = self.cell(row, column).unwrap_or_default();
        let next = self.data(row, column).into_iter().flat_map(|d| &d.breaks);
        let end = next.map(|b| b.0).find(|&b| b >= at).unwrap_or(text.len());
        text.get(at..end).unwrap_or_default()
    }

    /// The record of a cell, created plain.
    pub fn data_mut(&mut self, row: usize, col: usize) -> &mut CellData {
        let i = self.find(row, col).unwrap_or_else(|i| {
            self.cells.insert(i, CellData::new(row, col));
            i
        });
        &mut self.cells[i]
    }

    pub fn is_header(&self, row: usize, col: usize) -> bool {
        self.data(row, col)
            .and_then(|d| d.header)
            .unwrap_or_else(|| self.head.binary_search(&row).is_ok())
    }

    pub fn width(&self, row: usize, col: usize) -> Option<u32> {
        let i = self
            .widths
            .binary_search_by_key(&(row, col), |w| (w.0, w.1));
        i.ok().map(|i| self.widths[i].2)
    }

    /// Columns and rows a cell covers.
    pub fn span(&self, row: usize, col: usize) -> [usize; 2] {
        self.data(row, col).map_or([1, 1], |d| d.span)
    }

    pub fn has_spans(&self) -> bool {
        self.cells.iter().any(|d| d.span != [1, 1])
    }

    /// The cell shown at a grid position: itself, or the merged cell covering it.
    pub fn anchor(&self, row: usize, col: usize) -> (usize, usize) {
        self.cells
            .iter()
            .find(|d| {
                d.span != [1, 1]
                    && (d.row..d.row.saturating_add(d.span[1])).contains(&row)
                    && (d.column..d.column.saturating_add(d.span[0])).contains(&col)
            })
            .map_or((row, col), |d| (d.row, d.column))
    }

    /// The smallest rectangle of cells holding `a` and `b` that cuts no merged cell, as first and last (row, column).
    pub fn rect(&self, a: (usize, usize), b: (usize, usize)) -> [(usize, usize); 2] {
        let mut lo = (a.0.min(b.0), a.1.min(b.1));
        let mut hi = (a.0.max(b.0), a.1.max(b.1));
        loop {
            let before = (lo, hi);
            for d in self.cells.iter().filter(|d| d.span != [1, 1]) {
                let end = (d.row + d.span[1] - 1, d.column + d.span[0] - 1);
                if d.row <= hi.0 && end.0 >= lo.0 && d.column <= hi.1 && end.1 >= lo.1 {
                    lo = (lo.0.min(d.row), lo.1.min(d.column));
                    hi = (hi.0.max(end.0), hi.1.max(end.1));
                }
            }
            if before == (lo, hi) {
                return [lo, hi];
            }
        }
    }

    /// The whole cell as one paragraph, with anything inconsistent from outside dropped.
    pub fn content(&self, row: usize, col: usize) -> NodeData {
        let mut d = NodeData::new(Kind::Para);
        d.text = self.cell(row, col).unwrap_or_default().to_owned();
        if let Some(c) = self.data(row, col) {
            d.marks = c.runs.clone();
            d.objects = c.objects.clone();
            d.inline = c.inline.clone();
        }
        sound(d)
    }

    /// The blocks of a cell in order; block `i > 0` starts one byte after the previous one ends.
    pub fn blocks(&self, row: usize, col: usize) -> Vec<NodeData> {
        let content = self.content(row, col);
        let data = self.data(row, col);
        let mut kind = data.and_then(|d| d.kind.clone()).unwrap_or(Kind::Para);
        let mut out = Vec::new();
        let mut start = 0;
        for (at, next) in data.into_iter().flat_map(|d| &d.breaks) {
            if *at < start || content.text.as_bytes().get(*at) != Some(&b'\n') {
                continue;
            }
            let mut block = content.slice(start, *at);
            block.kind = std::mem::replace(&mut kind, next.clone());
            out.push(block);
            start = at + 1;
        }
        let mut block = content.slice(start, content.text.len());
        block.kind = kind;
        out.push(block);
        out
    }

    /// Cell text with formulas as their source.
    pub fn plain_text(&self, row: usize, col: usize) -> String {
        let d = self.content(row, col);
        let mut out = String::new();
        let mut start = 0;
        for (at, _) in d.text.match_indices(OBJECT) {
            out.push_str(&d.text[start..at]);
            if let Some((_, latex)) = d.objects.iter().find(|o| o.0 == at) {
                out.push_str(latex);
            } else if let Some((_, value)) = d.inline.iter().find(|o| o.0 == at) {
                out.push_str(value.plain());
            }
            start = at + 1;
        }
        out.push_str(&d.text[start..]);
        out
    }

    /// A detached copy of the cells from `lo` to `hi`, both (row, column) and inclusive.
    pub fn sub(&self, lo: (usize, usize), hi: (usize, usize)) -> Self {
        let columns = lo.1..hi.1 + 1;
        let texts = |r: usize| -> Vec<String> {
            columns
                .clone()
                .map(|c| self.cell(r, c).unwrap_or_default().to_owned())
                .collect()
        };
        Self {
            columns: self.columns[columns.clone()].to_vec(),
            align: self.align[columns.clone()].to_vec(),
            col_style: self.col_style[columns.clone()].to_vec(),
            header: texts(lo.0),
            rows: (lo.0 + 1..hi.0 + 1).map(texts).collect(),
            ratios: Vec::new(),
            widths: self
                .widths
                .iter()
                .filter(|w| (lo.0..=hi.0).contains(&w.0) && columns.contains(&w.1))
                .map(|w| (w.0 - lo.0, w.1 - lo.1, w.2))
                .collect(),
            head: (lo.0..hi.0 + 1)
                .filter(|r| self.head.contains(r))
                .map(|r| r - lo.0)
                .collect(),
            cells: self
                .cells
                .iter()
                .filter(|d| (lo.0..=hi.0).contains(&d.row) && columns.contains(&d.column))
                .map(|d| CellData {
                    row: d.row - lo.0,
                    column: d.column - lo.1,
                    ..d.clone()
                })
                .collect(),
        }
    }

    /// Column ids stay empty until the table is inserted.
    pub fn blank(body_rows: usize, cols: usize) -> Self {
        let cols = cols.max(1);
        Self {
            columns: vec![String::new(); cols],
            align: vec![Align::None; cols],
            header: vec![String::new(); cols],
            rows: vec![vec![String::new(); cols]; body_rows],
            col_style: vec![Props::new(); cols],
            head: vec![0],
            ..Self::default()
        }
    }
}

/// Drops marks and objects that do not line up with the text, so it can be sliced and written.
pub(crate) fn sound(mut d: NodeData) -> NodeData {
    let at_object =
        |text: &str, at: usize| text.get(at..).is_some_and(|s| s.starts_with(OBJECT));
    d.objects.retain(|o| at_object(&d.text, o.0));
    d.inline.retain(|o| at_object(&d.text, o.0));
    let mut end = 0usize;
    let mut marks = Vec::new();
    for (len, m) in std::mem::take(&mut d.marks) {
        let Some(next) = end.checked_add(len).filter(|n| d.text.is_char_boundary(*n)) else {
            break;
        };
        end = next;
        push_run(&mut marks, len, m);
    }
    d.marks = marks;
    let orphans: Vec<usize> = d
        .text
        .match_indices(OBJECT)
        .map(|(at, _)| at)
        .filter(|at| {
            !d.objects.iter().any(|o| o.0 == *at) && !d.inline.iter().any(|o| o.0 == *at)
        })
        .collect();
    for at in orphans {
        d.text.replace_range(at..at + 1, " ");
    }
    d
}

pub(crate) fn row_storage(txn: &impl ReadTxn, table: &MapRef) -> Option<(ArrayRef, MapRef)> {
    match (table.get(txn, ROW_ORDER), table.get(txn, ROW_RECORDS)) {
        (Some(Out::YArray(order)), Some(Out::YMap(records))) => Some((order, records)),
        _ => None,
    }
}

/// Row records in order, without the removed ones kept for a merged cell.
pub(crate) fn live_rows(
    txn: &impl ReadTxn,
    order: &ArrayRef,
    records: &MapRef,
) -> Vec<(Id, Option<u32>, MapRef)> {
    let mut rows = ordered(txn, order, records);
    rows.retain(|r| r.2.get(txn, GONE).is_none());
    rows
}

pub(crate) fn key(col: &str, field: &str) -> String {
    format!("{col}:{field}")
}

fn parse_kind(value: &Any) -> Kind {
    let Any::Map(fields) = value else {
        return Kind::Para;
    };
    let text = |k: &str| match fields.get(k) {
        Some(Any::String(s)) => s.to_string(),
        _ => String::new(),
    };
    let number = |k: &str| match fields.get(k) {
        Some(Any::Number(n)) => n.as_f64().filter(|n| n.is_finite()),
        _ => None,
    };
    let level = number("level").map_or(0, |n| (n as i64).clamp(0, MAX_LEVEL as i64) as u8);
    match text("kind").as_str() {
        "h" => Kind::Heading(number("level").map_or(1, |n| (n as i64).clamp(1, 6) as u8)),
        "quote" => Kind::Quote {
            callout: Some(text("callout")).filter(|c| !c.is_empty()),
        },
        "bullet" => Kind::Bullet { level },
        "ordered" => Kind::Ordered {
            level,
            start: number("start")
                .filter(|n| n.fract() == 0. && (0. ..=f64::from(u32::MAX)).contains(n))
                .map_or(1, |n| n as u32),
        },
        "task" => Kind::Task {
            level,
            checked: fields.get("checked") == Some(&Any::Bool(true)),
        },
        "code" => Kind::Code {
            lang: text("lang"),
            id: text("id").parse().ok(),
        },
        "math" => Kind::Math,
        "mermaid" => Kind::Mermaid,
        _ => Kind::Para,
    }
}

/// A cell holds text blocks only; anything else becomes a paragraph.
pub(crate) fn block_kind(kind: &Kind) -> Kind {
    if kind.is_text() {
        kind.clone()
    } else {
        Kind::Para
    }
}

pub(crate) fn kind_value(kind: &Kind) -> Any {
    let mut fields: HashMap<String, Any> = kind_fields(&block_kind(kind))
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    if let Kind::Code { id: Some(id), .. } = kind {
        fields.insert("id".to_string(), Any::from(id.to_string()));
    }
    Any::from(fields)
}

pub(crate) fn random_n() -> Any {
    let random = Id::new();
    let n = random
        .as_bytes()
        .first_chunk()
        .map(|b| u32::from_le_bytes(*b));
    Any::from(n.unwrap_or(1).max(1))
}

/// The embed that starts a block inside a cell's text. It is never rewritten: `n` names the attribute
/// that changes its kind.
pub(crate) fn break_value(kind: &Kind) -> Any {
    Any::from(HashMap::from([
        ("block".to_string(), kind_value(kind)),
        ("n".to_string(), random_n()),
    ]))
}

/// The attribute holding a block embed's later kind or a formula's later source; `None` for a formula
/// without a number. Each embed has its own: formatting can spill onto a neighbour or cancel an
/// adjacent format, which one shared name could not tell apart.
pub(crate) fn change_key(embed: &Any) -> Option<String> {
    let Any::Map(fields) = embed else { return None };
    let n = fields.get("n").and_then(read_width);
    if fields.contains_key("block") {
        return Some(format!("block:{}", n.unwrap_or(0)));
    }
    fields.get("latex")?;
    Some(format!("latex:{}", n?))
}

/// The kind map a block embed has now; `None` when `embed` does not start a block.
fn break_kind<'a>(embed: &'a Any, attrs: Option<&'a Attrs>) -> Option<&'a Any> {
    let Any::Map(fields) = embed else { return None };
    let first = fields.get("block")?;
    let well_formed =
        |v: &&Any| matches!(v, Any::Map(m) if matches!(m.get("kind"), Some(Any::String(_))));
    let later = change_key(embed).and_then(|key| attrs?.get(key.as_str()));
    Some(later.filter(well_formed).unwrap_or(first))
}

/// The embed at byte `at` of a cell's text.
pub(crate) fn embed_at(txn: &impl ReadTxn, text: &TextRef, at: usize) -> Option<Any> {
    let mut end = 0;
    for run in text.diff(txn, |_| ()) {
        match run.insert {
            Out::Any(Any::String(s)) => end += s.len(),
            Out::Any(embed) if end == at => return Some(embed),
            _ => end += 1,
        }
        if end > at {
            break;
        }
    }
    None
}

/// Writes each changed embed of a freshly pasted text anew with its current value, and drops every change
/// attribute, also from text that was typed inside one.
pub(crate) fn settle_embeds(txn: &mut TransactionMut, value: Out) {
    match value {
        Out::YMap(map) => {
            let values: Vec<_> = map.iter(txn).map(|(_, v)| v).collect();
            values.into_iter().for_each(|v| settle_embeds(txn, v));
        }
        Out::YText(text) => {
            let mut at = 0;
            let (mut spilled, mut changed) = (Vec::new(), Vec::new());
            for run in text.diff(txn, |_| ()) {
                let len = match &run.insert {
                    Out::Any(Any::String(s)) => s.len() as u32,
                    _ => 1,
                };
                let attrs = run.attributes.as_deref();
                let cleared: Attrs = attrs
                    .into_iter()
                    .flat_map(|a| a.keys())
                    .filter(|k| k.starts_with("block:") || k.starts_with("latex:"))
                    .map(|k| (k.clone(), Any::Null))
                    .collect();
                if let Out::Any(embed) = &run.insert
                    && change_key(embed).is_some_and(|k| cleared.contains_key(k.as_str()))
                {
                    if let Some(kind) = break_kind(embed, attrs) {
                        changed.push((at, break_value(&parse_kind(kind)), Attrs::new()));
                    } else if let Some(latex) = InlineObject::latex(embed, attrs) {
                        let marks = attrs.map_or_else(Marks::default, read_marks);
                        changed.push((
                            at,
                            crate::node::embed(&latex),
                            crate::node::mark_attrs(&marks),
                        ));
                    }
                }
                if !cleared.is_empty() {
                    spilled.push((at, len, cleared));
                }
                at += len;
            }
            // Unformatted first, or the markers would outlive the embed.
            for (at, len, cleared) in spilled {
                text.format(txn, at, len, cleared);
            }
            for (at, value, attrs) in changed {
                text.remove_range(txn, at, 1);
                text.insert_embed_with_attributes(txn, at, value, attrs);
            }
        }
        _ => {}
    }
}

/// Cell text, with marks, blocks and inline objects added to `data`.
fn read_content(txn: &impl ReadTxn, text: &TextRef, data: &mut CellData) -> String {
    let mut value = String::new();
    let mut runs = Vec::new();
    for run in text.diff(txn, |_| ()) {
        let marks = run
            .attributes
            .as_deref()
            .map_or_else(Marks::default, read_marks);
        let at = value.len();
        match run.insert {
            Out::Any(Any::String(part)) => {
                if part.contains(OBJECT) {
                    value.push_str(&part.replace(OBJECT, " "));
                } else {
                    value.push_str(&part);
                }
            }
            Out::Any(embed) => {
                if let Some(kind) = break_kind(&embed, run.attributes.as_deref()) {
                    data.breaks.push((at, parse_kind(kind)));
                    value.push('\n');
                } else {
                    match InlineObject::latex(&embed, run.attributes.as_deref()) {
                        Some(latex) => data.objects.push((at, latex)),
                        None => data.inline.push((at, InlineObject::read(&embed))),
                    }
                    value.push(OBJECT);
                }
            }
            _ => value.push(' '),
        }
        push_run(&mut runs, value.len() - at, marks);
    }
    if runs.iter().any(|(_, mark)| *mark != Marks::default()) {
        data.runs = runs;
    }
    value
}

fn apply(data: &mut CellData, field: &str, value: &Any) {
    match (field, value) {
        ("h", Any::Bool(on)) => data.header = Some(*on),
        ("ls", Any::String(s)) => data.spacing = LineSpacing::parse(s),
        ("k", kind) => data.kind = Some(parse_kind(kind)).filter(|k| *k != Kind::Para),
        _ => {}
    }
}

type Fields = Vec<(Arc<str>, Any)>;

fn read_width(value: &Any) -> Option<u32> {
    let Any::Number(n) = value else { return None };
    n.as_f64()
        .filter(|w| w.fract() == 0. && (1. ..=f64::from(u32::MAX)).contains(w))
        .map(|w| w as u32)
}

/// The widths in a row record as (column, width).
fn read_widths<'a>(
    fields: &'a Fields,
    col_at: impl Fn(&str) -> Option<usize> + 'a,
) -> impl Iterator<Item = (usize, u32)> + 'a {
    fields
        .iter()
        .filter_map(move |(k, v)| Some((col_at(k.strip_suffix(WIDTH)?)?, read_width(v)?)))
}

fn read_cell(
    txn: &impl ReadTxn,
    text: Option<&TextRef>,
    fields: &Fields,
    col: &str,
    data: &mut CellData,
) -> String {
    for (k, v) in fields {
        if let Some(field) = k.strip_prefix(col).and_then(|k| k.strip_prefix(':')) {
            apply(data, field, v);
        }
    }
    text.map_or_else(String::new, |t| read_content(txn, t, data))
}

fn strings(value: &Any) -> Vec<&str> {
    match value {
        Any::Array(values) => values
            .iter()
            .filter_map(|v| match v {
                Any::String(s) => Some(&**s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A merged cell as stored: its content's row record and column key, and the other members.
struct Span {
    id: Id,
    record: MapRef,
    fields: Fields,
    col: Arc<str>,
}

struct Row {
    id: Id,
    fields: Fields,
}

/// Places each merged cell over the hull of its surviving rows and columns. A position holding other text is never covered.
fn merge(
    txn: &impl ReadTxn,
    spans: Vec<Span>,
    ids: &[Id],
    columns: &[String],
    grid: &mut [Vec<String>],
    cells: &mut Vec<CellData>,
    widths: &mut Vec<(usize, usize, u32)>,
) {
    let row_at = |id: &str| {
        id.parse::<Id>()
            .ok()
            .and_then(|id| ids.iter().position(|r| *r == id))
    };
    let col_at = |id: &str| columns.iter().position(|c| c == id);
    let mut placed: Vec<_> = spans
        .into_iter()
        .filter_map(|s| {
            let listed = |field: &str| {
                let want = key(&s.col, field);
                s.fields
                    .iter()
                    .find(|f| *f.0 == *want)
                    .map_or_else(Vec::new, |f| strings(&f.1))
            };
            let own = (ids.iter().position(|r| *r == s.id), col_at(&s.col));
            let rows: Vec<usize> = own
                .0
                .into_iter()
                .chain(listed("rows").into_iter().filter_map(row_at))
                .collect();
            let cols: Vec<usize> = own
                .1
                .into_iter()
                .chain(listed("cols").into_iter().filter_map(col_at))
                .collect();
            let lo = (*rows.iter().min()?, *cols.iter().min()?);
            let hi = (*rows.iter().max()?, *cols.iter().max()?);
            let source = own.0.zip(own.1);
            Some((lo, hi, source, s))
        })
        .collect();
    placed.sort_by(|a, b| (a.0, a.3.id, &a.3.col).cmp(&(b.0, b.3.id, &b.3.col)));
    let mut claimed = HashSet::new();
    for (lo, hi, source, span) in placed {
        let free = |r: usize, c: usize, claimed: &HashSet<(usize, usize)>| {
            !claimed.contains(&(r, c)) && (grid[r][c].is_empty() || source == Some((r, c)))
        };
        let extend = |(r, c): (usize, usize)| {
            let mut w = 1;
            while c + w <= hi.1 && free(r, c + w, &claimed) {
                w += 1;
            }
            let mut h = 1;
            while r + h <= hi.0 && (c..c + w).all(|c| free(r + h, c, &claimed)) {
                h += 1;
            }
            (w, h)
        };
        let Some(mut anchor) = (lo.0..=hi.0)
            .flat_map(|r| (lo.1..=hi.1).map(move |c| (r, c)))
            .find(|&(r, c)| free(r, c, &claimed))
        else {
            continue;
        };
        let (mut w, mut h) = extend(anchor);
        // Content that is visible in its own place must stay inside the cell.
        if let Some(s) = source
            && !((anchor.0..anchor.0 + h).contains(&s.0)
                && (anchor.1..anchor.1 + w).contains(&s.1))
        {
            if claimed.contains(&s) {
                continue;
            }
            anchor = s;
            (w, h) = extend(anchor);
        }
        let mut data = CellData::new(anchor.0, anchor.1);
        let text = match span.record.get(txn, &span.col) {
            Some(Out::YText(t)) => read_cell(txn, Some(&t), &span.fields, &span.col, &mut data),
            _ => read_cell(txn, None, &span.fields, &span.col, &mut data),
        };
        data.span = [w, h];
        if source != Some(anchor) {
            data.source = Some((span.id, span.col));
        }
        if let Some((r, c)) = source {
            grid[r][c].clear();
        }
        for r in anchor.0..anchor.0 + h {
            for c in anchor.1..anchor.1 + w {
                claimed.insert((r, c));
            }
        }
        cells.retain(|d| {
            !(Some((d.row, d.column)) == source
                || (anchor.0..anchor.0 + h).contains(&d.row)
                    && (anchor.1..anchor.1 + w).contains(&d.column))
        });
        // They stay in the record of the content, which may no longer be the first row shown.
        let covered = anchor.1..anchor.1 + w;
        widths.retain(|w| !((anchor.0..anchor.0 + h).contains(&w.0) && covered.contains(&w.1)));
        widths.extend(
            read_widths(&span.fields, col_at)
                .filter(|w| covered.contains(&w.0))
                .map(|(c, px)| (anchor.0, c, px)),
        );
        grid[anchor.0][anchor.1] = text;
        if !data.is_plain() {
            cells.push(data);
        }
    }
    cells.sort_by_key(|d| (d.row, d.column));
}

pub(crate) fn read_table(txn: &impl ReadTxn, m: &MapRef) -> Table {
    let Some(Out::YArray(ids)) = m.get(txn, COLUMNS) else {
        return Table::default();
    };
    let mut columns: Vec<String> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for v in ids.iter(txn) {
        if let Out::Any(Any::String(id)) = v
            && !index.contains_key(&*id)
        {
            index.insert(id.to_string(), columns.len());
            columns.push(id.to_string());
        }
    }
    let n = columns.len();
    let mut align = vec![Align::None; n];
    let mut col_style = vec![Props::new(); n];
    let mut ratios = Vec::new();
    for (k, v) in m.iter(txn) {
        if k == RATIOS {
            if let Out::Any(Any::Map(widths)) = &v
                && widths.len() == n
            {
                ratios = columns
                    .iter()
                    .filter_map(|c| match widths.get(c) {
                        Some(Any::Number(w)) => w.as_f64().filter(|w| w.is_finite() && *w > 0.),
                        _ => None,
                    })
                    .collect();
                if ratios.len() != n {
                    ratios.clear();
                }
            }
        } else if let Some(&c) = k.strip_prefix(ALIGN).and_then(|id| index.get(id)) {
            if let Out::Any(Any::String(s)) = v {
                align[c] = Align::parse(&s);
            }
        } else if let Some((id, name)) = k.strip_prefix(COL).and_then(|k| k.split_once('.'))
            && let Some(&c) = index.get(id)
            && let Some(prop) = read_prop(&v)
        {
            col_style[c].push((name.to_owned(), prop));
        }
    }
    for style in &mut col_style {
        style.sort_by(|a, b| a.0.cmp(&b.0));
    }

    let (mut live, mut spans) = (Vec::new(), Vec::new());
    for (id, _, record) in row_storage(txn, m)
        .map(|(order, records)| ordered(txn, &order, &records))
        .unwrap_or_default()
    {
        let mut texts: Vec<Option<TextRef>> = vec![None; n];
        let mut fields = Fields::new();
        for (k, v) in record.iter(txn) {
            match v {
                Out::YText(text) => {
                    if let Some(&c) = index.get(k) {
                        texts[c] = Some(text);
                    }
                }
                Out::Any(value) if k.contains(':') => fields.push((k.into(), value)),
                _ => {}
            }
        }
        for (k, _) in &fields {
            let Some((col, "cols" | "rows")) = k.rsplit_once(':') else {
                continue;
            };
            if !spans.iter().any(|s: &Span| s.id == id && *s.col == *col) {
                spans.push(Span {
                    id,
                    record: record.clone(),
                    fields: fields.clone(),
                    col: col.into(),
                });
            }
        }
        if !fields.iter().any(|f| *f.0 == *GONE) {
            live.push((Row { id, fields }, texts));
        }
    }

    let (mut grid, mut cells, mut head) = (Vec::new(), Vec::new(), Vec::new());
    let mut widths = Vec::new();
    let ids: Vec<Id> = live.iter().map(|(row, _)| row.id).collect();
    for (r, (row, texts)) in live.into_iter().enumerate() {
        if row
            .fields
            .iter()
            .any(|f| *f.0 == *HEAD && f.1 == Any::Bool(true))
        {
            head.push(r);
        }
        widths.extend(
            read_widths(&row.fields, |c| index.get(c).copied()).map(|(c, px)| (r, c, px)),
        );
        let values: Vec<String> = texts
            .iter()
            .enumerate()
            .map(|(c, text)| {
                let mut data = CellData::new(r, c);
                let value = read_cell(txn, text.as_ref(), &row.fields, &columns[c], &mut data);
                if !data.is_plain() {
                    cells.push(data);
                }
                value
            })
            .collect();
        grid.push(values);
    }
    if !spans.is_empty() {
        merge(
            txn,
            spans,
            &ids,
            &columns,
            &mut grid,
            &mut cells,
            &mut widths,
        );
    }
    widths.sort_unstable();
    let mut grid = grid.into_iter();
    let header = grid.next().unwrap_or_else(|| vec![String::new(); n]);
    Table {
        header,
        rows: grid.collect(),
        columns,
        align,
        col_style,
        ratios,
        widths,
        head,
        cells,
    }
}

/// Writes `blocks` into a cell's text at byte `at`; returns the offset after them.
pub(crate) fn write_blocks(
    txn: &mut TransactionMut,
    text: &TextRef,
    at: usize,
    blocks: &[NodeData],
) -> usize {
    let mut at = at;
    for (i, block) in blocks.iter().enumerate() {
        if i > 0 {
            text.insert_embed_with_attributes(
                txn,
                at as u32,
                break_value(&block.kind),
                Attrs::new(),
            );
            at += 1;
        }
        write_frag(txn, text, at, block);
        at += block.text.len();
    }
    at
}

/// Writes what `prelim` cannot express, after the node is in the document.
pub(crate) fn fill(txn: &mut TransactionMut, node: &MapRef, table: &Table) {
    if !table.cells.iter().any(CellData::is_formatted) {
        return;
    }
    let Some((order, records)) = row_storage(txn, node) else {
        return;
    };
    let rows = ordered(txn, &order, &records);
    for d in table.cells.iter().filter(|d| d.is_formatted()) {
        let Some(Out::YText(text)) = rows
            .get(d.row)
            .zip(table.columns.get(d.column))
            .and_then(|(row, col)| row.2.get(txn, col))
        else {
            continue;
        };
        if text.len(txn) == 0 {
            write_blocks(txn, &text, 0, &table.blocks(d.row, d.column));
        }
    }
}

pub(crate) const KEYS: [&str; 4] = [COLUMNS, ROW_ORDER, ROW_RECORDS, RATIOS];

/// A row record with its texts in `ids` order, missing ones empty.
pub(crate) fn row_prelim<'a>(
    ids: &[String],
    texts: impl IntoIterator<Item = &'a str>,
) -> MapPrelim {
    MapPrelim::from_iter(
        ids.iter()
            .zip(texts.into_iter().chain(std::iter::repeat("")))
            .map(|(id, t)| (id.clone(), In::from(TextPrelim::new(t)))),
    )
}

pub(crate) fn ratios_value(ids: &[String], ratios: &[f64]) -> Any {
    Any::from(
        ids.iter()
            .zip(ratios)
            .map(|(id, w)| (id.clone(), Any::from(*w)))
            .collect::<HashMap<_, _>>(),
    )
}

pub(crate) fn col_key(col: &str, name: &str) -> String {
    format!("{COL}{col}.{name}")
}

pub(crate) fn prelim(t: &Table, ids: &[String]) -> MapPrelim {
    let n = ids.len();
    let row_ids: Vec<Id> = (0..t.row_count()).map(|_| Id::new()).collect();
    let mut order = Vec::with_capacity(row_ids.len());
    let mut records = Vec::with_capacity(row_ids.len());
    let mut cells = t.cells.iter().peekable();
    for (r, id) in row_ids.iter().enumerate() {
        let (marker, value) = Marker::new(0, *id);
        let texts = std::iter::once(&t.header).chain(&t.rows).nth(r);
        let mut own: Vec<&CellData> = Vec::new();
        while let Some(d) = cells.next_if(|d| d.row <= r) {
            if d.row == r && d.column < n {
                own.push(d);
            }
        }
        let mut record = MapPrelim::from_iter(ids.iter().enumerate().map(|(c, col)| {
            let formatted = own.iter().any(|d| d.column == c && d.is_formatted());
            let text = texts
                .and_then(|row| row.get(c))
                .filter(|_| !formatted)
                .map_or_else(String::new, |s| s.replace(OBJECT, " "));
            (col.clone(), In::from(TextPrelim::new(text)))
        }));
        record.insert(TOKEN.into(), In::from(marker.token_bytes()));
        if t.head.contains(&r) {
            record.insert(HEAD.into(), In::from(Any::Bool(true)));
        }
        for &(_, c, px) in t.widths.iter().filter(|w| w.0 == r && w.1 < n && w.2 > 0) {
            record.insert(key(&ids[c], "w").into(), In::from(Any::from(px)));
        }
        for d in own {
            let col = &ids[d.column];
            let mut put = |field: &str, v: Any| {
                record.insert(key(col, field).into(), In::from(v));
            };
            if let Some(on) = d.header {
                put("h", Any::Bool(on));
            }
            if let Some(spacing) = d.spacing {
                put("ls", Any::from(spacing.as_str()));
            }
            if let Some(kind) = d.kind.as_ref().filter(|k| block_kind(k) != Kind::Para) {
                put("k", kind_value(kind));
            }
            let [w, h] = d.span;
            let end = (d.column.saturating_add(w)).min(n);
            if end > d.column + 1 {
                let members = ids[d.column + 1..end].iter().map(|c| Any::from(c.as_str()));
                put("cols", Any::from(members.collect::<Vec<_>>()));
            }
            let end = (r.saturating_add(h)).min(row_ids.len());
            if end > r + 1 {
                let members = row_ids[r + 1..end].iter().map(|r| Any::from(r.to_string()));
                put("rows", Any::from(members.collect::<Vec<_>>()));
            }
        }
        order.push(value);
        records.push((id.to_string(), In::from(record)));
    }
    let mut out = MapPrelim::from_iter([
        (
            COLUMNS,
            In::from(ArrayPrelim::from_iter(
                ids.iter().map(|c| Any::from(c.as_str())),
            )),
        ),
        (ROW_ORDER, In::from(ArrayPrelim::from_iter(order))),
        (ROW_RECORDS, In::from(MapPrelim::from_iter(records))),
    ]);
    for (id, a) in ids.iter().zip(&t.align) {
        if *a != Align::None {
            out.insert(format!("{ALIGN}{id}").into(), In::from(Any::from(a.name())));
        }
    }
    for (id, style) in ids.iter().zip(&t.col_style) {
        for (name, value) in style {
            if !matches!(value, Prop::Num(v) if !v.is_finite()) {
                out.insert(col_key(id, name).into(), In::from(prop_any(value)));
            }
        }
    }
    if t.ratios.len() == n && t.ratios.iter().all(|w| w.is_finite() && *w > 0.) {
        out.insert(RATIOS.into(), In::from(ratios_value(ids, &t.ratios)));
    }
    out
}

/// Removes every table key from a node record.
pub(crate) fn clear(txn: &mut TransactionMut, m: &MapRef) {
    let flat: Vec<String> = m
        .keys(txn)
        .filter(|k| k.starts_with(ALIGN) || k.starts_with(COL))
        .map(str::to_owned)
        .collect();
    for key in KEYS.into_iter().chain(flat.iter().map(String::as_str)) {
        m.remove(txn, key);
    }
}

pub(crate) fn set_ratios(txn: &mut TransactionMut, m: &MapRef, ids: &[String], ratios: &[f64]) {
    m.insert(txn, RATIOS, ratios_value(ids, ratios));
}
