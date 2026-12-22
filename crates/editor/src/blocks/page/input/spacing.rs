use myelin_core::{
    block::{BlockKind, LineSpacing},
    doc::Document,
    node::Kind,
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
        let frame = self.frame_spacing(doc);
        if let Some((t, cells)) = self.cell_selection(doc) {
            let of = |(r, c)| t.data(r, c).and_then(|d| d.spacing).unwrap_or(frame);
            let first = of(*cells.first()?);
            return cells.into_iter().all(|c| of(c) == first).then_some(first);
        }
        let (lo, hi) = self.sel();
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
        let value = (spacing != self.frame_spacing(doc)).then_some(spacing);
        if let Some((_, cells)) = self.cell_selection(doc) {
            let Some(node) = self.cell.as_ref().map(|c| c.node) else {
                return;
            };
            doc.page_undo_boundary(self.id);
            doc.set_table_spacing(self.id, node, &cells, value);
            doc.page_undo_boundary(self.id);
            self.seen = doc.blocks_rev();
            return;
        }
        let (lo, hi) = self.sel();
        // Returning no position keeps the selection.
        self.run(doc, |d, id| {
            for n in lo.node..=hi.node {
                let node = d.nodes(id).get(n)?;
                if let Kind::Table(t) = &node.kind {
                    // A selection running over a table takes all its cells with it.
                    let cells: Vec<_> = (0..t.row_count())
                        .flat_map(|r| (0..t.columns.len()).map(move |c| (r, c)))
                        .collect();
                    d.set_table_spacing(id, n, &cells, value)?;
                } else if node.kind.is_rich() && node.line_spacing() != value {
                    d.set_node_line_spacing(id, n, value)?;
                }
            }
            None
        });
    }
}
