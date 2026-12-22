//! The popover's side of table cells: the formula or diagram block holding the caret, and links.

use std::ops::Range;

use myelin_core::{
    block::Id,
    doc::Document,
    node::{Kind, MarkEdit},
};

use super::{CellAt, NestKind, Nested, PageEdit, cell::block_at, nest::Nest};

impl PageEdit {
    /// The formula or diagram block the caret is in, which the popover edits as it does a page's.
    pub(super) fn cell_source(&self, doc: &Document) -> Option<Nested> {
        let c = self.cell.as_ref()?;
        if c.from.is_some() || c.anchor != c.head {
            return None;
        }
        let t = self.table(doc)?;
        // Plain cells hold no blocks to look for.
        t.data(c.row, c.col)?;
        let (start, block) = block_at(t, c.row, c.col, c.head);
        let kind = match block.kind {
            Kind::Math => NestKind::Display,
            Kind::Mermaid => NestKind::Mermaid,
            _ => return None,
        };
        Some(Nested {
            kind,
            node: c.node,
            at: Some(start),
            text: block.text,
        })
    }

    /// Selects `from..to` of the cell's text and opens the address popover on it.
    pub(super) fn open_cell_link(&mut self, doc: &mut Document, text: Range<usize>) {
        let Some(id) = self.cell.as_ref().and_then(|c| self.node_id(doc, c.node)) else {
            return;
        };
        doc.page_undo_boundary(self.id);
        self.set_cell(text.start, text.end, false);
        self.nest = Some(Nest::Link {
            id,
            from: text.start,
            to: text.end,
        });
    }

    fn node_id(&self, doc: &Document, node: usize) -> Option<Id> {
        self.nodes(doc).get(node).map(|n| n.id)
    }

    /// Writes the popover's `text` into the cell.
    pub(super) fn cell_nested_replace(&mut self, doc: &mut Document, n: &Nested, text: &str) {
        let (Some(c), Some(t)) = (self.cell.clone(), self.table(doc)) else {
            return;
        };
        let Some(col) = t.columns.get(c.col).cloned() else {
            return;
        };
        match n.at {
            Some(start) if text != n.text => {
                // Only the part that changed, so a peer's typing elsewhere in the source survives.
                let same = |a: &mut dyn Iterator<Item = (char, char)>| {
                    a.take_while(|(a, b)| a == b)
                        .map(|(a, _)| a.len_utf8())
                        .sum::<usize>()
                };
                let head = same(&mut n.text.chars().zip(text.chars()));
                let tail =
                    same(&mut n.text[head..].chars().rev().zip(text[head..].chars().rev()));
                let range = start + head..start + n.text.len() - tail;
                doc.edit_table_cell(
                    self.id,
                    c.node,
                    c.row,
                    &col,
                    range,
                    &text[head..text.len() - tail],
                );
                // The field has the caret; the cell's stays on the block however short it gets.
                self.set_cell(start, start, false);
            }
            None if text.trim() != n.text => {
                if let Some(Nest::Link { from, to, .. }) = self.nest {
                    let url = Some(text.trim()).filter(|u| !u.is_empty()).map(Into::into);
                    let edit = MarkEdit::Link(url);
                    doc.format_table_cell(self.id, c.node, c.row, &col, from..to, &edit);
                }
            }
            _ => {}
        }
        self.seen = doc.blocks_rev();
    }

    /// Leaves the source for the text before it, or after it, where a block at the cell's end gets a paragraph to go to.
    pub(super) fn cell_nested_leave(&mut self, doc: &mut Document, back: bool) {
        let Some(n) = self.nested(doc) else { return };
        let (Some(c), Some(t)) = (self.cell.clone(), self.table(doc)) else {
            return;
        };
        let len = t.cell(c.row, c.col).map_or(0, str::len);
        let col = t.columns.get(c.col).cloned();
        let link = match self.nest {
            Some(Nest::Link { from, to, .. }) => Some(if back { from } else { to }),
            _ => None,
        };
        self.nest = None;
        doc.page_undo_boundary(self.id);
        if let Some(at) = link {
            return self.set_cell(at, at, false);
        }
        let Some(start) = n.at else { return };
        let end = start + n.text.len();
        if back {
            return match start.checked_sub(1) {
                Some(at) => self.set_cell(at, at, false),
                None => {
                    if !self.adjacent(doc, -1, CellAt::End) {
                        self.exit(doc, false);
                    }
                }
            };
        }
        if end == len {
            let Some(col) = col else {
                return;
            };
            doc.split_table_cell(self.id, c.node, c.row, &col, end, &Kind::Para);
            doc.page_undo_boundary(self.id);
            self.seen = doc.blocks_rev();
        }
        self.set_cell(end + 1, end + 1, false);
    }

    /// Turns the emptied source block back into a paragraph.
    pub(super) fn cell_nested_delete(&mut self, doc: &mut Document) {
        let Some(n) = self.nested(doc) else { return };
        let (Some(c), Some(t), Some(start)) = (self.cell.clone(), self.table(doc), n.at) else {
            return self.cell_nested_leave(doc, false);
        };
        let Some(col) = t.columns.get(c.col).cloned() else {
            return;
        };
        doc.page_undo_boundary(self.id);
        doc.set_table_cell_kind(self.id, c.node, c.row, &col, start, &Kind::Para);
        doc.page_undo_boundary(self.id);
        self.seen = doc.blocks_rev();
        self.set_cell(start, start, false);
    }
}
