use myelin_core::{
    block::{BlockId, BlockKind, Id, OutputPlacement, OutputSource, Sizing},
    code::{ATTACH_GAP, DEFAULT_SIZE, DETACH_NUDGE, MAX_FIT, MIN_SIZE, RunItem, SPAWN_GAP},
    doc::Document,
};

use super::store::Store;

pub fn find_card(doc: &Document, frame: BlockId, node: Id) -> Option<BlockId> {
    doc.layers()
        .iter()
        .flat_map(|l| doc.blocks(l.id))
        .find_map(|b| match b.kind {
            BlockKind::CodeOutput {
                source:
                    OutputSource::Live {
                        frame: f, node: n, ..
                    },
                ..
            } if f == frame && n == node => Some(b.id),
            _ => None,
        })
}

/// The card for a code node, spawned right of its page at the node's top (`top`, world y) if it has none; re-runs reuse it.
pub fn ensure_card(doc: &mut Document, frame: BlockId, node: Id, top: f32) -> Option<BlockId> {
    if let Some(id) = find_card(doc, frame, node) {
        return Some(id);
    }
    let (layer, page) = doc.find_block(frame)?;
    let rect = [
        page.rect[0] + page.rect[2] + SPAWN_GAP,
        top,
        DEFAULT_SIZE[0],
        DEFAULT_SIZE[1],
    ];
    let source = OutputSource::Live {
        frame,
        node,
        placement: OutputPlacement::Attached,
    };
    doc.add_block(
        layer,
        rect,
        BlockKind::CodeOutput {
            source,
            sizing: Sizing::Automatic,
        },
    )
}

/// Where an attached card sits; derived from layout each frame and never written to the document.
pub fn attached_pos(frame_rect: [f32; 4], top: f32) -> [f32; 2] {
    [frame_rect[0] + frame_rect[2] + ATTACH_GAP, top]
}

/// The size a card should take for content of `content`, or `None` to keep `cur`. While running it only grows, so a re-run clearing the output doesn't collapse and regrow it.
pub fn fit(
    cur: [f32; 2],
    content: [f32; 2],
    running: bool,
    sizing: Sizing,
) -> Option<[f32; 2]> {
    if sizing == Sizing::Manual {
        return None;
    }
    let mut size = [
        content[0].clamp(DEFAULT_SIZE[0], MAX_FIT[0]),
        content[1].clamp(MIN_SIZE[1], MAX_FIT[1]),
    ];
    if running {
        size = [size[0].max(cur[0]), size[1].max(cur[1])];
    }
    (size != cur).then_some(size)
}

/// Saves a finished run's output on the card and unlinks it, so later runs get a new card. `rect` is where the card is shown now,
/// which for an attached or auto-fitted card is not what the document holds. False when the card has no finished session.
pub fn detach(doc: &mut Document, store: &Store, card: BlockId, rect: [f32; 4]) -> bool {
    let Some((_, b)) = doc.find_block(card) else {
        return false;
    };
    let BlockKind::CodeOutput {
        source: OutputSource::Live {
            node, placement, ..
        },
        ..
    } = b.kind
    else {
        return false;
    };
    let Some(s) = store.get(node).filter(|s| !s.running()) else {
        return false;
    };
    let nudge = if placement == OutputPlacement::Pinned {
        0.0
    } else {
        DETACH_NUDGE
    };
    doc.snapshot_output(
        card,
        [rect[0] + nudge, rect[1] + nudge, rect[2], rect[3]],
        s.snapshot(),
    )
}

pub const LINE_H: f32 = 18.0;
pub const HEADER_H: f32 = 31.0;
pub const PAD: [f32; 2] = [10.0, 8.0];
pub const FONT: f32 = 12.0;

/// One visual line of output: `start..end` of the item's text.
#[derive(Debug, PartialEq, Eq)]
pub struct Row {
    pub item: usize,
    pub start: usize,
    pub end: usize,
}

pub fn item_text(item: &RunItem) -> &str {
    match item {
        RunItem::Line { text, .. } => text,
        RunItem::Display { data, .. } => data
            .get("text/plain")
            .and_then(|v| v.as_str())
            .unwrap_or_default(),
    }
}

/// Breaks every item that renders as text into rows of at most `cols` characters; an empty item still takes a row.
// ponytail: wraps at the column, not at word boundaries, and counts a wide glyph as one column.
pub fn rows(items: &[RunItem], cols: usize) -> Vec<Row> {
    let cols = cols.max(1);
    let mut out = Vec::with_capacity(items.len());
    for (item, it) in items
        .iter()
        .enumerate()
        .filter(|(_, it)| super::media::mime(it).is_none())
    {
        let text = item_text(it);
        let mut line_start = 0;
        for line in text.split('\n') {
            let (mut start, mut n) = (line_start, 0);
            for (i, c) in line.char_indices() {
                if n == cols {
                    out.push(Row {
                        item,
                        start,
                        end: line_start + i,
                    });
                    (start, n) = (line_start + i, 0);
                }
                n += usize::from(c != '\r');
            }
            out.push(Row {
                item,
                start,
                end: line_start + line.len(),
            });
            line_start += line.len() + 1;
        }
    }
    out
}

/// The card height that shows `body` px of output without scrolling, at least one line.
pub fn content_height(body: f32) -> f32 {
    HEADER_H + 2.0 * PAD[1] + body.max(LINE_H) + 2.0
}

/// The card width that shows output `body` px wide without scrolling.
pub fn content_width(body: f32) -> f32 {
    body + 2.0 * PAD[0] + 2.0
}

pub fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}
