//! The popover's side of table cells: formulas, the math or diagram block holding the caret, and links.

use std::ops::Range;

use myelin_core::{
    block::Id,
    doc::Document,
    node::{Kind, MarkEdit, NodeData, OBJECT},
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

    /// The inline formula at byte `at` of the caret's cell.
    pub(super) fn cell_formula(&self, doc: &Document, at: usize) -> Option<Nested> {
        let c = self.cell.as_ref()?;
        let content = self.table(doc)?.content(c.row, c.col);
        let (_, latex) = content.objects.into_iter().find(|o| o.0 == at)?;
        Some(Nested {
            kind: NestKind::Inline,
            node: c.node,
            at: Some(at),
            text: latex,
        })
    }

    /// Puts the caret on the formula at byte `at` of the caret's cell and opens it.
    pub(super) fn open_cell_formula(&mut self, doc: &mut Document, at: usize) {
        let Some(id) = self.cell.as_ref().and_then(|c| self.node_id(doc, c.node)) else {
            return;
        };
        if self.cell_formula(doc, at).is_some() {
            doc.page_undo_boundary(self.id);
            self.set_cell(at, at, false);
            self.nest = Some(Nest::Inline { id, at });
        }
    }

    /// Opens the formula of the caret's cell drawn over `(x, y)`.
    pub(super) fn open_formula_at(&mut self, doc: &mut Document, [x, y]: [f32; 2]) -> bool {
        let (Some(cr), Some(laid)) = (self.cell_ref(), self.laid.clone()) else {
            return false;
        };
        let found = laid.objects.iter().find_map(|o| {
            let at = o.at.filter(|_| o.node == cr.node)?;
            let [left, top, w, h] = o.rect;
            (left <= x && x < left + w && top <= y && y < top + h).then_some(at)
        });
        let Some(at) = found else { return false };
        self.open_cell_formula(doc, at);
        self.nest.is_some()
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
            Some(at) if n.kind == NestKind::Inline => {
                let latex = text.replace('\n', " ");
                if latex.trim().is_empty() {
                    return self.cell_nested_delete(doc);
                }
                if latex != n.text {
                    let mut end = 0;
                    let marks = t.content(c.row, c.col).runs().into_iter().find(|run| {
                        end += run.0;
                        end > at
                    });
                    let mut atom = NodeData::new(Kind::Para);
                    atom.text = OBJECT.into();
                    atom.objects = vec![(0, latex)];
                    atom.marks = marks.map(|run| vec![(1, run.1)]).unwrap_or_default();
                    doc.replace_table_cell(self.id, c.node, c.row, &col, at..at + 1, &[atom]);
                    // The field has the caret; the cell's stays on the formula.
                    self.set_cell(at, at, false);
                }
            }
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
        if n.kind == NestKind::Inline {
            let at = start + usize::from(!back);
            return self.set_cell(at, at, false);
        }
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
        if n.kind == NestKind::Inline {
            self.nest = None;
            doc.edit_table_cell(self.id, c.node, c.row, &col, start..start + 1, "");
        } else {
            doc.set_table_cell_kind(self.id, c.node, c.row, &col, start, &Kind::Para);
        }
        doc.page_undo_boundary(self.id);
        self.seen = doc.blocks_rev();
        self.set_cell(start, start, false);
    }
}
