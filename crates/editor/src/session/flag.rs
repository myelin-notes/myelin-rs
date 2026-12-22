use myelin_core::{
    block::{Block, BlockId, BlockKind},
    doc::{Document, ElementHandle},
    node::Kind,
};

use super::{
    Session,
    selection::{AnchorSite, anchor_site},
};
use crate::blocks::flag;

/// A press that moved this far on an axis (screen px) places nothing.
const CLICK_PX: f32 = 5.0;

impl Session {
    /// Places a flag of the tool's type at `from` (screen px), anchored without space to a page or PDF under it.
    pub(super) fn place_flag(&mut self, doc: &mut Document, from: [f32; 2], to: [f32; 2]) {
        if (to[0] - from[0]).abs() >= CLICK_PX || (to[1] - from[1]).abs() >= CLICK_PX {
            return;
        }
        let at = self.camera.screen_to_world(from);
        let label = self.flag_label_at(doc, at);
        let type_id = flag::resolve(&self.flag_types, &self.flag_type)
            .map(|t| t.id.clone())
            .unwrap_or_default();
        let layer = self.target_layer(doc);
        let rect = [at[0], at[1], 0.0, 0.0];
        let Some(id) = doc.add_block(layer, rect, BlockKind::Flag { type_id, label }) else {
            return;
        };
        match anchor_site(doc, None, rect) {
            Some(AnchorSite::Text(page, _)) => {
                self.attach(doc, &ElementHandle::Block(id), page, at, false);
            }
            Some(AnchorSite::Pdf(frame, page)) => {
                doc.anchor_block_to_pdf(id, frame, page);
            }
            None => {}
        }
    }

    /// The heading above `at` in the topmost page frame there, else the frame's name, or the PDF page; empty elsewhere.
    fn flag_label_at(&self, doc: &Document, at: [f32; 2]) -> String {
        for layer in doc.layers().iter().rev().filter(|l| l.visible) {
            let blocks = doc.blocks(layer.id);
            for run in layer.paint_order().into_iter().rev() {
                let myelin_core::doc::PaintRun::Block(id) = run else {
                    continue;
                };
                let Some(block) = blocks.iter().find(|b| b.id == id) else {
                    continue;
                };
                let at = self.to_layout(block, at);
                let inside = |r: [f32; 4]| {
                    at[0] >= r[0]
                        && at[0] <= r[0] + r[2]
                        && at[1] >= r[1]
                        && at[1] <= r[1] + r[3]
                };
                match &block.kind {
                    BlockKind::Pdf { .. } => {
                        let Some(frame) = doc.pdf_frame(id, block.rect) else {
                            continue;
                        };
                        if let Some(n) = frame.rects.into_iter().position(inside) {
                            return self
                                .flag_pdf_label
                                .replace("{file}", &doc.pdf_file_name(id).unwrap_or_default())
                                .replace("{page}", &(n + 1).to_string());
                        }
                    }
                    BlockKind::Page(p)
                        if p.overlap(block.rect, [at[0], at[1], 0.0, 0.0]).is_some() =>
                    {
                        return self
                            .heading_above(doc, block, at)
                            .unwrap_or_else(|| p.name.clone());
                    }
                    _ => {}
                }
            }
        }
        String::new()
    }

    fn heading_above(&self, doc: &Document, block: &Block, at: [f32; 2]) -> Option<String> {
        let BlockKind::Page(page) = &block.kind else {
            return None;
        };
        let slots = doc.page_slots(block.id);
        let laid = self.flow.laid(block.id, page, block.rect[2], &slots)?;
        let node = laid
            .hit([at[0] - block.rect[0], at[1] - block.rect[1]])
            .pos
            .node;
        page.nodes
            .iter()
            .take(node + 1)
            .rev()
            .filter(|n| matches!(n.kind, Kind::Heading(_)))
            .map(|n| n.text.trim())
            .find(|t| !t.is_empty())
            .map(str::to_owned)
    }

    /// The selected flag, when it is the whole selection.
    pub fn selected_flag<'a>(&self, doc: &'a Document) -> Option<&'a Block> {
        let Some(ElementHandle::Block(id)) = self.selected else {
            return None;
        };
        let (_, block) = doc.find_block(id)?;
        matches!(block.kind, BlockKind::Flag { .. }).then_some(block)
    }

    /// Flags on visible layers in reading order: top to bottom, then left to right.
    pub fn flags<'a>(&self, doc: &'a Document) -> Vec<&'a Block> {
        let mut flags: Vec<_> = doc
            .layers()
            .iter()
            .filter(|l| l.visible)
            .flat_map(|l| doc.blocks(l.id))
            .filter(|b| matches!(b.kind, BlockKind::Flag { .. }))
            .collect();
        flags.sort_by(|a, b| {
            a.rect[1]
                .total_cmp(&b.rect[1])
                .then(a.rect[0].total_cmp(&b.rect[0]))
        });
        flags
    }

    /// Writes a flag's type or label as one undo step; a locked flag is left alone.
    pub fn set_flag(
        &mut self,
        doc: &mut Document,
        id: BlockId,
        type_id: Option<&str>,
        label: Option<&str>,
    ) {
        let Some((_, block)) = doc.find_block(id) else {
            return;
        };
        let BlockKind::Flag {
            type_id: old_type,
            label: old_label,
        } = &block.kind
        else {
            return;
        };
        let kind = BlockKind::Flag {
            type_id: type_id.unwrap_or(old_type).to_owned(),
            label: label.map_or(old_label.as_str(), str::trim).to_owned(),
        };
        if kind == block.kind {
            return;
        }
        doc.canvas_undo_boundary();
        doc.set_kind(id, kind);
        doc.canvas_undo_boundary();
    }

    /// Centres the flag, zoomed in to at least 100%.
    pub fn focus_flag(&mut self, doc: &Document, id: BlockId, viewport: [f32; 2]) {
        let Some((_, block)) = doc.find_block(id) else {
            return;
        };
        self.last_flag = Some(id);
        let zoom = self.camera.zoom.max(1.0);
        self.camera.zoom = zoom;
        self.camera.offset = [0, 1].map(|i| viewport[i] / (2.0 * zoom) - block.rect[i]);
    }

    pub fn step_flag(&mut self, doc: &Document, forward: bool, viewport: [f32; 2]) {
        let ids: Vec<_> = self.flags(doc).iter().map(|b| b.id).collect();
        let n = ids.len();
        if n == 0 {
            return;
        }
        let current = ids.iter().position(|id| Some(*id) == self.last_flag);
        let next = match current {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None if forward => 0,
            None => n - 1,
        };
        self.focus_flag(doc, ids[next], viewport);
    }
}
