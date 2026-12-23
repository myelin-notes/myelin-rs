//! Pages in content format 1 or 2: upgraded by the crate's normalizer, then read like any other.
use super::{CODE, Page, SNode, Spot, Told, Unit, What, read_fragment, units_of};
use crate::page::{
    normalize::normalize,
    tree::{Child, Node, Run},
};
use crate::verify::contract_reader::Block;
use std::{collections::BTreeMap, collections::HashMap, sync::Arc};
use yrs::{
    Any, Doc, OffsetKind, Options, Out, ReadTxn, Text, Transact, TransactionMut, Xml,
    XmlElementPrelim, XmlElementRef, XmlFragment, XmlOut, XmlTextPrelim,
};

/// Deeper than any page the schema allows.
const MAX_DEPTH: u8 = 8;

// ponytail: places followed by the same words, or by none, look alike; also compare the words
// before if anchors are ever found misplaced.
const CONTEXT: usize = 8;

fn node<T: ReadTxn>(txn: &T, e: &XmlElementRef, depth: u8) -> Node {
    let attrs = e
        .attributes(txn)
        .filter_map(|(k, v)| match v {
            Out::Any(v) => Some((k.to_owned(), v)),
            _ => None,
        })
        .collect();
    let mut children = Vec::new();
    for child in e.children(txn) {
        match child {
            XmlOut::Element(e) if depth < MAX_DEPTH => {
                children.push(Child::Node(node(txn, &e, depth + 1)));
            }
            XmlOut::Text(text) => {
                for chunk in text.diff(txn, |_| ()) {
                    let Out::Any(Any::String(s)) = chunk.insert else {
                        continue;
                    };
                    let marks = chunk
                        .attributes
                        .iter()
                        .flat_map(|a| a.iter())
                        .map(|(k, v)| {
                            (k.split("--").next().unwrap_or("").to_owned(), v.clone())
                        })
                        .collect::<HashMap<_, _>>();
                    children.push(Child::Text(Run {
                        text: s.to_string(),
                        marks,
                        from: None,
                    }));
                }
            }
            _ => {}
        }
    }
    Node {
        name: e.tag().to_string(),
        attrs,
        children,
    }
}

fn fill(txn: &mut TransactionMut, e: &XmlElementRef, node: Node) {
    for (key, value) in node.attrs {
        e.insert_attribute(txn, key, value);
    }
    for (i, child) in node.children.into_iter().enumerate() {
        let i = i as u32;
        match child {
            Child::Node(n) => {
                let inner = e.insert(txn, i, XmlElementPrelim::empty(n.name.as_str()));
                fill(txn, &inner, n);
            }
            Child::Text(run) => {
                let text = e.insert(txn, i, XmlTextPrelim::new(run.text.as_str()));
                let marks: yrs::types::Attrs = run
                    .marks
                    .into_iter()
                    .map(|(k, v)| (Arc::from(k.as_str()), v))
                    .collect();
                if !marks.is_empty() {
                    let length = run.text.encode_utf16().count() as u32;
                    text.format(txn, 0, length, marks);
                }
            }
        }
    }
}

pub(super) fn upgrade<T: ReadTxn>(txn: &T, name: &str, format: u8, told: Told) -> Page {
    let mut blocks = Vec::new();
    if let Some(fragment) = txn.get_xml_fragment(name) {
        for child in fragment.children(txn) {
            if let XmlOut::Element(e) = child {
                blocks.push(node(txn, &e, 0));
            }
        }
    }
    let scratch = Doc::with_options(Options {
        offset_kind: OffsetKind::Utf16,
        ..Options::default()
    });
    let fragment = scratch.get_or_insert_xml_fragment(name);
    let mut txn = scratch.transact_mut();
    for (i, n) in normalize(blocks, format).into_iter().enumerate() {
        let e = fragment.insert(&mut txn, i as u32, XmlElementPrelim::empty(n.name.as_str()));
        fill(&mut txn, &e, n);
    }
    read_fragment(&txn, name, false, told)
}

/// The text as the upgrade's patterns see it: code is left alone, and an object is one unit.
pub(super) fn scan(units: &[Unit]) -> Vec<char> {
    units
        .iter()
        .map(|(what, marks)| match what {
            What::Char(_) if marks.flags & CODE != 0 => '\0',
            What::Char(c) => *c,
            What::Embed(_) => '\n',
        })
        .collect()
}

fn find(text: &[char], from: usize, what: &[char]) -> Option<usize> {
    let tail = text.get(from..)?;
    let found = tail.windows(what.len()).position(|w| w == what);
    found.map(|p| p + from)
}

/// Each `![alt](source "caption")`: where it starts, its `](` and its `)`.
pub(super) fn images(text: &[char]) -> Vec<[usize; 3]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with(&['!', '[']) {
            // Nothing closes a later image either, and searching again would be quadratic.
            let Some(middle) = find(text, i + 2, &[']', '(']) else {
                break;
            };
            let Some(end) = find(text, middle + 2, &[')']) else {
                break;
            };
            out.push([i, middle, end]);
            i = end;
        }
        i += 1;
    }
    out
}

pub(super) fn named(what: &What) -> String {
    match what {
        What::Char(c) => c.to_string(),
        What::Embed(fields) => (fields.iter())
            .filter(|f| ["label", "latex", "title"].contains(&f.0.as_str()))
            .map(|f| f.1.as_str())
            .collect(),
    }
}

/// Byte ranges of `[[link]]` and `$formula$` source, each of which becomes one object.
fn objects(units: &[Unit]) -> Vec<(usize, usize)> {
    let text = scan(units);
    let bytes: Vec<usize> = std::iter::once(0)
        .chain(units.iter().scan(0, |at, u| {
            *at += length(u);
            Some(*at)
        }))
        .collect();
    let dollar = |i: usize| text[i] == '$' && (i == 0 || text[i - 1] != '\\');
    let (mut links, mut formulas) = (true, true);
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < text.len() {
        let mut end = None;
        if links && text[i..].starts_with(&['[', '[']) {
            end = find(&text, i + 2, &[']', ']']).map(|j| j + 2);
            links = end.is_some();
        } else if formulas && dollar(i) && !matches!(text[i + 1], '$' | ' ') {
            end = (i + 2..text.len()).find(|&j| dollar(j)).map(|j| j + 1);
            formulas = end.is_some();
        }
        match end {
            Some(end) => {
                out.push((bytes[i], bytes[end]));
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

type Cell = Option<(usize, usize)>;

/// The letters and digits of `units` from byte `from`, without `hidden` ones.
fn push(out: &mut String, units: &[Unit], from: usize, hidden: &[bool]) {
    let mut byte = 0;
    for (i, unit) in units.iter().enumerate() {
        if out.chars().count() >= CONTEXT {
            return;
        }
        if byte >= from && hidden.get(i) != Some(&true) {
            let left = CONTEXT - out.chars().count();
            out.extend(
                named(&unit.0)
                    .chars()
                    .filter(|c| c.is_alphanumeric())
                    .take(left),
            );
        }
        byte += length(unit);
    }
}

fn hidden_in(node: &SNode) -> Vec<bool> {
    let text = scan(&node.units);
    let mut hidden = vec![false; text.len()];
    if node.kind.kind != "code" {
        for [start, _, end] in images(&text) {
            hidden[start..=end].fill(true);
        }
    }
    let marker = match node.kind.kind {
        "code" if text.starts_with(&['`', '`', '`']) => text.iter().position(|&c| c == '\n'),
        "quote" if text.starts_with(&['[', '!']) => text.iter().position(|&c| c == ']'),
        _ => None,
    };
    if let Some(end) = marker {
        hidden[..end].fill(true);
    }
    hidden
}

fn words_after_source(page: &Page, (at, spot): Spot) -> String {
    let mut out = String::new();
    for (i, node) in page.nodes.iter().enumerate().skip(at) {
        let (cell, byte) = spot.filter(|_| i == at).unwrap_or((None, 0));
        push(&mut out, &node.units, byte, &hidden_in(node));
        for c in node.table.iter().flat_map(|t| &t.cells) {
            if cell.is_some_and(|cell| c.at < cell) {
                continue;
            }
            let from = if cell == Some(c.at) { byte } else { 0 };
            for (b, (_, units)) in c.blocks.iter().enumerate() {
                let start = c.start(b) as usize;
                push(&mut out, units, from.saturating_sub(start), &[]);
            }
        }
        if out.chars().count() >= CONTEXT {
            break;
        }
    }
    out
}

pub(super) fn length(unit: &Unit) -> usize {
    match unit.0 {
        What::Char(c) => c.len_utf8(),
        What::Embed(_) => 1,
    }
}

fn words_after_result(block: &Block, (at, spot): (usize, Option<(Cell, usize)>)) -> String {
    let mut out = String::new();
    let none = BTreeMap::new();
    for (i, node) in block.nodes.iter().enumerate().skip(at) {
        let (cell, byte) = spot.filter(|_| i == at).unwrap_or((None, 0));
        push(&mut out, &units_of(&node.runs, &none), byte, &[]);
        for (r, row) in node.table.iter().flat_map(|t| t.cells.iter().enumerate()) {
            for (c, found) in row.iter().enumerate() {
                if cell.is_none_or(|cell| (r, c) >= cell) {
                    let from = if cell == Some((r, c)) { byte } else { 0 };
                    push(&mut out, &units_of(&found.runs, &none), from, &[]);
                }
            }
        }
        if out.chars().count() >= CONTEXT {
            break;
        }
    }
    out
}

/// Whether the result hangs where the source does. A place inside link or formula source may
/// move to either side of the object it becomes.
pub(super) fn matches(
    page: &Page,
    want: Spot,
    block: &Block,
    got: (usize, Option<(Cell, usize)>),
) -> bool {
    let found = words_after_result(block, got);
    let mut places = vec![want];
    if let (at, Some((cell, byte))) = want
        && let Some(node) = page.nodes.get(at)
    {
        let held = match cell {
            None => Some((&node.units, 0)),
            Some(cell) => (node.table.iter().flat_map(|t| &t.cells))
                .find(|c| c.at == cell)
                .and_then(|c| {
                    let starts = (0..c.blocks.len()).map(|b| (b, c.start(b) as usize));
                    let (b, start) = starts.take_while(|s| s.1 <= byte).last()?;
                    Some((&c.blocks[b].1, start))
                }),
        };
        if let Some((units, start)) = held {
            for (from, to) in objects(units) {
                if (from + 1..to).contains(&(byte - start)) {
                    places.extend([from, to].map(|b| (at, Some((cell, start + b)))));
                }
            }
        }
    }
    places.iter().any(|&p| words_after_source(page, p) == found)
}
