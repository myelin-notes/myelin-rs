use myelin_core::{
    block::{BlockKind, LineSpacing},
    doc::Document,
};

use super::PageEdit;

impl PageEdit {
    fn frame_spacing(&self, doc: &Document) -> LineSpacing {
        match doc.find_block(self.id).map(|(_, b)| &b.kind) {
            Some(BlockKind::Page(p)) => p.line_spacing,
            _ => LineSpacing::Normal,
        }
    }

    /// The spacing every selected block renders at; `None` when they differ or none takes spacing.
    pub fn line_spacing(&self, doc: &Document) -> Option<LineSpacing> {
        let (lo, hi) = self.sel();
        let frame = self.frame_spacing(doc);
        let mut all = self
            .nodes(doc)
            .get(lo.node..=hi.node)?
            .iter()
            .filter(|n| n.kind.is_rich())
            .map(|n| n.line_spacing().unwrap_or(frame));
        let first = all.next()?;
        all.all(|s| s == first).then_some(first)
    }

    /// Picking the frame's own spacing clears the override, so those blocks keep following the frame.
    pub fn set_line_spacing(&mut self, doc: &mut Document, spacing: LineSpacing) {
        let (lo, hi) = self.sel();
        let value = (spacing != self.frame_spacing(doc)).then_some(spacing);
        // Returning no position keeps the selection.
        self.run(doc, |d, id| {
            for n in lo.node..=hi.node {
                let node = d.nodes(id).get(n)?;
                if node.kind.is_rich() && node.line_spacing() != value {
                    d.set_node_line_spacing(id, n, value)?;
                }
            }
            None
        });
    }
}
