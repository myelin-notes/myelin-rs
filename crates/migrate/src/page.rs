mod emit;
pub(crate) mod normalize;
mod read;
mod tables;
pub(crate) mod tree;

use crate::{
    Cx, What,
    element::{Element, Fields, TextAnchor},
    source::FRAGMENT,
};
use emit::{Emit, Piece, Point};
use myelin_core::{
    anchor::{Hang, TextSpot},
    block::{BlockKind, Id, Layout, LineSpacing, Page, Preset},
    doc::ImportBlock,
    node::{Kind, NodeData},
    transform::Transform,
};
use read::{Index, Kid, Reader, Stored};
use std::collections::HashMap;
use yrs::{BranchID, ReadTxn, StickyIndex, updates::decoder::Decode};

/// Tauri's `PAGE_WIDTH` and `PAGE_HEIGHT`.
const SIZE: [f64; 2] = [680., 880.];

/// Maps positions in a page's Tauri text to places in the converted nodes.
pub(crate) struct Places {
    branches: HashMap<BranchID, Stored>,
    /// Start and end of every stored item; one that is gone collapses to where it was.
    spans: Vec<(Point, Point)>,
    texts: Vec<usize>,
    pieces: Vec<Vec<Piece>>,
    nodes: usize,
}

impl Places {
    /// Never fails: Tauri shows an element whose place is gone at the start of the page.
    pub fn resolve(
        &self,
        cx: &mut Cx,
        txn: &impl ReadTxn,
        element: Id,
        anchor: &TextAnchor,
        makes_space: bool,
    ) -> Hang {
        let found = [&anchor.position, &anchor.block]
            .into_iter()
            .flatten()
            .find_map(|bytes| self.find(txn, bytes));
        let point = found.unwrap_or_else(|| {
            cx.note(element, What::Repaired("anchor position"));
            Point::before(0)
        });
        let node = point.node.min(self.nodes);
        let spot = point.at.filter(|_| node < self.nodes).map(|at| TextSpot {
            cell: point.cell,
            at,
            drop: 0.,
        });
        if makes_space && spot.is_some_and(|s| s.at > 0 || s.cell.is_some()) {
            cx.note(element, What::NotShown("gap inside a paragraph"));
        }
        Hang { node, spot }
    }

    fn find(&self, txn: &impl ReadTxn, bytes: &[u8]) -> Option<Point> {
        let offset = StickyIndex::decode_v1(bytes).ok()?.get_offset(txn)?;
        let index = offset.index as usize;
        Some(match self.branches.get(&offset.branch.id())? {
            Stored::Text(n) => self.text(*n, offset.index),
            Stored::Element(item, kids) => match kids.get(index) {
                Some(Kid::Element(kid)) => self.spans[*kid].0,
                Some(Kid::Text(n)) => self.text(*n, 0),
                None if kids.is_empty() => self.spans[*item].0,
                None => self.spans[*item].1,
            },
            // Between top-level blocks: before the next one, never inside it.
            Stored::Root(kids) => Point::before(match kids.get(index) {
                _ if index == 0 => 0,
                Some(Kid::Element(kid)) => self.spans[*kid].0.node,
                Some(Kid::Text(n)) => self.spans[self.texts[*n]].0.node,
                None => self.nodes,
            }),
        })
    }

    /// A character that is gone, such as a delimiter, maps to what is next to it.
    fn text(&self, n: usize, at: u32) -> Point {
        let pieces = &self.pieces[n];
        let after = pieces.partition_point(|p| p.at <= at);
        let Some(piece) = after.checked_sub(1).map(|i| &pieces[i]) else {
            return pieces
                .first()
                .map_or(self.spans[self.texts[n]].0, |p| p.point);
        };
        if at > piece.at.saturating_add(piece.len)
            && let Some(next) = pieces.get(after)
        {
            return next.point;
        }
        let mut units = 0;
        let bytes: usize = (piece.text.chars())
            .take_while(|c| {
                units += c.len_utf16() as u32;
                units <= at - piece.at
            })
            .map(char::len_utf8)
            .sum();
        Point {
            at: piece.point.at.map(|start| start + bytes),
            ..piece.point
        }
    }
}

/// Where each stored item is now. One that is not in the result is where it was: after the
/// sibling before it, or at the start of what held it.
fn settle(index: &Index, spans: Vec<Option<(Point, Point)>>) -> Vec<(Point, Point)> {
    let mut settled: Vec<(Point, Point)> = Vec::with_capacity(spans.len());
    let mut before: Vec<Option<Point>> = vec![None; spans.len() + 1];
    for (item, span) in index.items.iter().zip(spans) {
        let parent = item.parent.map_or(0, |p| p + 1);
        let span = span.unwrap_or_else(|| {
            let at = match before[parent] {
                Some(end) if item.inline || end.cell.is_some() => end,
                Some(end) => Point::before(end.node + 1),
                None => item.parent.map_or(Point::before(0), |p| settled[p].0),
            };
            (at, at)
        });
        before[parent] = Some(span.1);
        settled.push(span);
    }
    settled
}

pub(crate) fn convert(
    cx: &mut Cx,
    txn: &impl ReadTxn,
    e: &Element,
) -> Option<(ImportBlock, Places)> {
    let (page, rect) = settings(cx, txn, e);
    // Tauri scales pages with a group but never turns or mirrors them.
    let scale = e.pose.scale.map(|v| v.abs().max(0.001));
    if scale != e.pose.scale || e.pose.angle != 0. {
        cx.note(e.id, What::Repaired("page transform"));
    }
    let transform = Transform::new([0.; 2], scale.map(|v| v as f32), 0.)?;
    let format = e.map.num(txn, "contentFormat").unwrap_or(1.);
    let format = if format >= 3. {
        3
    } else {
        (format as u8).max(1)
    };
    let fragment = (e.map.string(txn, "uuid"))
        .and_then(|uuid| txn.get_xml_fragment(format!("{FRAGMENT}{uuid}").as_str()));
    let mut reader = Reader {
        cx,
        txn,
        page: e.id,
        format,
        index: Index::default(),
    };
    let blocks = fragment.map_or_else(Vec::new, |f| reader.blocks(&f));
    let index = reader.index;
    let blocks = normalize::normalize(blocks, format);
    let mut emit = Emit::new(cx, e.id, &index);
    for block in &blocks {
        emit.block(block);
    }
    let Emit {
        mut nodes,
        spans,
        mut pieces,
        ..
    } = emit;
    // The editor shows an empty page as one empty paragraph.
    if nodes.is_empty() {
        nodes.push((Id::new(), NodeData::new(Kind::Para), None));
    }
    for list in &mut pieces {
        list.sort_by_key(|p| p.at);
    }
    let places = Places {
        nodes: nodes.len(),
        spans: settle(&index, spans),
        texts: index.texts,
        branches: index.branches,
        pieces,
    };
    let mut block = ImportBlock::new(rect, BlockKind::Page(page));
    block.nodes = nodes;
    block.transform = transform;
    Some((block, places))
}

fn settings(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> (Page, [f32; 4]) {
    let map = &e.map;
    let size = |cx: &mut Cx, key, default: f64| match map.num(txn, key) {
        Some(v) if (v as f32).is_finite() && v as f32 > 0. => v as f32,
        _ => {
            if map.any(txn, key).is_some() {
                cx.note(e.id, What::Repaired(key));
            }
            default as f32
        }
    };
    let width = size(cx, "pageWidth", SIZE[0]);
    let height = size(cx, "pageHeight", SIZE[1]);
    let stored = map.num(txn, "pageMargin").map(|v| v as f32);
    let margin = (stored.filter(|v| v.is_finite())).map(|v| v.clamp(0., Page::MAX_MARGIN));
    if margin != stored || margin.is_none() && map.any(txn, "pageMargin").is_some() {
        cx.note(e.id, What::Repaired("pageMargin"));
    }
    let page = Page {
        name: Page::clean_name(&map.string(txn, "displayName").unwrap_or_default()),
        preset: match map.string(txn, "pagePreset").as_deref() {
            Some("letter") => Some(Preset::Letter),
            Some("a4") => Some(Preset::A4),
            _ => None,
        },
        page_h: height,
        margin: margin.unwrap_or(Page::custom().margin),
        layout: match map.string(txn, "pageLayout").as_deref() {
            Some("continuous") => Layout::Continuous,
            _ => Layout::Vertical,
        },
        page_numbers: map.is(txn, "showPageNumbers", true),
        line_spacing: (map.string(txn, "lineSpacing"))
            .and_then(|s| LineSpacing::parse(&s))
            .unwrap_or_default(),
        ..Page::custom()
    };
    let [x, y] = e.pose.offset.map(|v| v as f32);
    (page, [x, y, width, height])
}
