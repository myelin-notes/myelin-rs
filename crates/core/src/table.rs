use std::ops::Range;

use yrs::{Any, Array, ArrayPrelim, GetString, In, Map, MapPrelim, MapRef, Out, ReadTxn, Text, TextPrelim, TextRef};

use crate::block::Page;

/// Stands for a table embed in the cached page text. One byte, because yrs counts an embed as one unit in byte offsets.
pub const EMBED: char = '\u{1}';

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    #[default]
    None,
    Left,
    Center,
    Right,
}

impl Align {
    fn name(self) -> &'static str {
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

/// A table read from its shared type; `header`, `align` and each row are in `columns` order, missing cells empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Table {
    pub columns: Vec<String>,
    pub align: Vec<Align>,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Table {
    /// Row 0 is the header, row `i + 1` is body row `i`.
    pub fn cell(&self, row: usize, col: usize) -> Option<&str> {
        let r = if row == 0 { &self.header } else { self.rows.get(row - 1)? };
        r.get(col).map(String::as_str)
    }

    pub fn row_count(&self) -> usize {
        self.rows.len() + 1
    }

    /// GFM; cells lose newlines and escape pipes.
    pub fn to_gfm(&self) -> String {
        if self.columns.is_empty() {
            return String::new();
        }
        let line = |cells: &mut dyn Iterator<Item = String>| format!("| {} |", cells.collect::<Vec<_>>().join(" | "));
        let esc = |s: &String| s.replace('\\', "\\\\").replace('|', "\\|").replace(['\n', '\r'], " ");
        let mut out = vec![line(&mut self.header.iter().map(esc))];
        let delim = self.align.iter().map(|a| match a {
            Align::None => "---",
            Align::Left => ":---",
            Align::Center => ":---:",
            Align::Right => "---:",
        });
        out.push(line(&mut delim.map(String::from)));
        out.extend(self.rows.iter().map(|r| line(&mut r.iter().map(esc))));
        out.join("\n")
    }
}

pub enum Seg<'a> {
    Text(&'a str),
    Table(Table),
}

fn cells(line: &str) -> Vec<String> {
    let mut s = line.trim();
    s = s.strip_prefix('|').unwrap_or(s);
    if s.ends_with('|') && !s.ends_with("\\|") {
        s = &s[..s.len() - 1];
    }
    let (mut out, mut cur, mut esc) = (Vec::new(), String::new(), false);
    for c in s.chars() {
        match (esc, c) {
            (true, '|' | '\\') => cur.push(c),
            (true, _) => cur.extend(['\\', c]),
            (false, '\\') => {
                esc = true;
                continue;
            }
            (false, '|') => out.push(std::mem::take(&mut cur).trim().to_owned()),
            (false, _) => cur.push(c),
        }
        esc = false;
    }
    if esc {
        cur.push('\\');
    }
    out.push(cur.trim().to_owned());
    out
}

fn delimiter(line: &str) -> Option<Vec<Align>> {
    if !line.contains('-') {
        return None;
    }
    cells(line)
        .iter()
        .map(|c| {
            let body = c.trim_matches(':');
            let ok = !body.is_empty() && body.bytes().all(|b| b == b'-') && c.len() - body.len() <= 2;
            ok.then(|| match (c.starts_with(':'), c.ends_with(':')) {
                (true, true) => Align::Center,
                (true, false) => Align::Left,
                (false, true) => Align::Right,
                _ => Align::None,
            })
        })
        .collect()
}

/// Splits markdown into text and the GFM tables in it (a header row, a delimiter row, then pipe rows). Column ids stay empty.
pub fn split_gfm(md: &str) -> Vec<Seg<'_>> {
    let mut lines = Vec::new();
    let mut at = 0;
    for l in md.split_inclusive('\n') {
        lines.push((at, at + l.trim_end_matches(['\n', '\r']).len()));
        at += l.len();
    }
    let row = |i: usize| lines.get(i).map(|&(a, b)| &md[a..b]).filter(|l| l.contains('|'));
    let (mut out, mut last, mut i) = (Vec::new(), 0, 0);
    while i < lines.len() {
        let table = row(i).and_then(|h| {
            let header = cells(h);
            let align = delimiter(row(i + 1)?).filter(|a| a.len() == header.len())?;
            Some((header, align))
        });
        let Some((header, align)) = table else {
            i += 1;
            continue;
        };
        let (n, first) = (header.len(), lines[i].0);
        let mut rows = Vec::new();
        i += 2;
        while let Some(l) = row(i).filter(|l| !l.trim().is_empty()) {
            let mut c = cells(l);
            c.resize(n, String::new());
            rows.push(c);
            i += 1;
        }
        if first > last {
            out.push(Seg::Text(&md[last..first]));
        }
        out.push(Seg::Table(Table { columns: vec![String::new(); n], align, header, rows }));
        last = lines[i - 1].1;
    }
    if last < md.len() {
        out.push(Seg::Text(&md[last..]));
    }
    out
}

pub(crate) fn read_table(txn: &impl ReadTxn, m: &MapRef) -> Table {
    let Some(Out::YArray(ids)) = m.get(txn, "columns") else { return Table::default() };
    let mut columns: Vec<String> = Vec::new();
    for v in ids.iter(txn) {
        if let Out::Any(Any::String(id)) = v
            && !columns.iter().any(|c| **c == *id)
        {
            columns.push(id.to_string());
        }
    }
    let text = |row: Option<&MapRef>, id: &str| match row.and_then(|r| r.get(txn, id)) {
        Some(Out::YText(t)) => t.get_string(txn),
        _ => String::new(),
    };
    let map = |v: Option<Out>| match v {
        Some(Out::YMap(m)) => Some(m),
        _ => None,
    };
    let row = |r: Option<&MapRef>| columns.iter().map(|c| text(r, c)).collect::<Vec<_>>();
    let align = map(m.get(txn, "align"));
    let align = columns
        .iter()
        .map(|c| match align.as_ref().and_then(|a| a.get(txn, c)) {
            Some(Out::Any(Any::String(s))) => Align::parse(&s),
            _ => Align::None,
        })
        .collect();
    let header = row(map(m.get(txn, "header")).as_ref());
    let rows = match m.get(txn, "rows") {
        Some(Out::YArray(rows)) => rows.iter(txn).map(|r| row(map(Some(r)).as_ref())).collect(),
        _ => Vec::new(),
    };
    Table { columns, align, header, rows }
}

/// Page text with each embed as `EMBED` (a stray `EMBED` typed into the text becomes a space) and the tables in order.
pub(crate) fn read_text(txn: &impl ReadTxn, text: &TextRef) -> (String, Vec<Table>) {
    let (mut s, mut tables) = (String::new(), Vec::new());
    for d in text.diff(txn, |_| ()) {
        match d.insert {
            Out::Any(Any::String(c)) => s.extend(c.chars().map(|c| if c == EMBED { ' ' } else { c })),
            Out::YMap(m) => {
                s.push(EMBED);
                tables.push(read_table(txn, &m));
            }
            _ => {
                s.push(EMBED);
                tables.push(Table::default());
            }
        }
    }
    (s, tables)
}

/// The shared map of the `n`th embed.
pub(crate) fn embed_at(txn: &impl ReadTxn, text: &TextRef, n: usize) -> Option<MapRef> {
    let embeds = text.diff(txn, |_| ()).into_iter().filter(|d| !matches!(d.insert, Out::Any(Any::String(_))));
    match embeds.map(|d| d.insert).nth(n)? {
        Out::YMap(m) => Some(m),
        _ => None,
    }
}

pub(crate) fn row_prelim<'a>(ids: &[String], texts: impl IntoIterator<Item = &'a str>) -> MapPrelim {
    MapPrelim::from_iter(ids.iter().zip(texts.into_iter().chain(std::iter::repeat(""))).map(|(id, t)| (id.clone(), In::from(TextPrelim::new(t)))))
}

pub(crate) fn prelim(t: &Table, ids: &[String]) -> MapPrelim {
    let align = ids.iter().zip(&t.align).filter(|(_, a)| **a != Align::None).map(|(id, a)| (id.clone(), Any::from(a.name())));
    MapPrelim::from_iter([
        ("columns", In::from(ArrayPrelim::from_iter(ids.iter().map(|c| Any::from(c.as_str()))))),
        ("header", In::from(row_prelim(ids, t.header.iter().map(String::as_str)))),
        ("rows", In::from(ArrayPrelim::from_iter(t.rows.iter().map(|r| In::from(row_prelim(ids, r.iter().map(String::as_str))))))),
        ("align", In::from(MapPrelim::from_iter(align))),
    ])
}

pub(crate) fn set_align(txn: &mut yrs::TransactionMut, m: &MapRef, id: &str, a: Align) {
    let map = match m.get(txn, "align") {
        Some(Out::YMap(x)) => x,
        _ => m.insert(txn, "align", MapPrelim::default()),
    };
    if a == Align::None {
        map.remove(txn, id);
    } else {
        map.insert(txn, id, a.name());
    }
}

impl Page {
    /// Which table (in order) has its embed at byte `off`.
    pub fn table_at(&self, off: usize) -> Option<usize> {
        self.text.as_bytes().get(off).filter(|b| **b == EMBED as u8)?;
        Some(self.text[..off].matches(EMBED).count())
    }

    pub fn table_offset(&self, n: usize) -> Option<usize> {
        self.text.match_indices(EMBED).nth(n).map(|(i, _)| i)
    }

    /// The markdown of a source range, tables as GFM set off by blank lines.
    pub fn markdown(&self, r: Range<usize>) -> String {
        let Some(src) = self.text.get(r.clone()) else { return String::new() };
        let mut n = self.text[..r.start].matches(EMBED).count();
        let (mut out, mut pending) = (String::new(), false);
        for (i, piece) in src.split(EMBED).enumerate() {
            if i > 0 {
                let lead = if out.is_empty() { 2 } else { out.bytes().rev().take_while(|b| *b == b'\n').count() };
                out.push_str(&"\n".repeat(2usize.saturating_sub(lead)));
                out.push_str(&self.tables.get(n).map(Table::to_gfm).unwrap_or_default());
                (n, pending) = (n + 1, true);
            }
            if pending && !piece.is_empty() {
                out.push_str(&"\n".repeat(2usize.saturating_sub(piece.bytes().take_while(|b| *b == b'\n').count())));
                pending = false;
            }
            out.push_str(piece);
        }
        out
    }
}
