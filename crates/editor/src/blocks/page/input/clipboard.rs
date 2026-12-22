use gpui::ClipboardItem;

use super::{Document, Kind, Marks, NodeData, OBJECT, PageEdit, page};

const PREFIX: &str = "myelin-page-v1:";

fn plain(nodes: &[NodeData]) -> String {
    nodes
        .iter()
        .map(|n| match &n.kind {
            Kind::Table(t) => (0..t.row_count())
                .map(|r| {
                    (0..t.columns.len())
                        .map(|c| t.plain_text(r, c))
                        .collect::<Vec<_>>()
                        .join("\t")
                })
                .collect::<Vec<_>>()
                .join("\n"),
            Kind::Figure { alt, caption, .. } => {
                if caption.is_empty() { alt } else { caption }.clone()
            }
            _ => {
                let mut text = String::new();
                let mut start = 0;
                for (at, latex) in &n.objects {
                    text.push_str(&n.text[start..*at]);
                    text.push_str(latex);
                    start = at + 1;
                }
                text.push_str(&n.text[start..]);
                text
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn item(nodes: &[NodeData]) -> Option<ClipboardItem> {
    if nodes.is_empty() {
        return None;
    }
    let metadata = serde_json::to_string(nodes).ok()?;
    Some(ClipboardItem::new_string_with_metadata(
        plain(nodes),
        format!("{PREFIX}{metadata}"),
    ))
}

fn decode(metadata: &str, text: &str) -> Option<Vec<NodeData>> {
    let nodes: Vec<NodeData> = serde_json::from_str(metadata.strip_prefix(PREFIX)?).ok()?;
    for n in &nodes {
        let mut end = 0usize;
        for (len, _) in &n.marks {
            end = end.checked_add(*len)?;
            if !n.text.is_char_boundary(end) {
                return None;
            }
        }
        let mut placed: Vec<usize> = n
            .objects
            .iter()
            .map(|(i, _)| *i)
            .chain(n.inline.iter().map(|(i, _)| *i))
            .collect();
        placed.sort_unstable();
        if !n.text.match_indices(OBJECT).map(|(i, _)| i).eq(placed) {
            return None;
        }
    }
    (!nodes.is_empty() && plain(&nodes) == text).then_some(nodes)
}

impl PageEdit {
    pub fn selected(&self, doc: &Document) -> Option<ClipboardItem> {
        if self.cell.is_some() {
            return self.selected_cells_item(doc);
        }
        let (lo, hi) = self.sel();
        if lo == hi {
            return None;
        }
        item(&page(doc, self.id)?.selected_nodes(lo, hi))
    }

    fn selected_cells_item(&self, doc: &Document) -> Option<ClipboardItem> {
        let c = self.cell.as_ref()?;
        let t = self.table(doc)?;
        if let Some(from) = c.from {
            let [lo, hi] = t.rect(from, (c.row, c.col));
            return item(&[NodeData::new(Kind::Table(Box::new(t.sub(lo, hi))))]);
        }
        let sel = self.cell_sel();
        if sel.is_empty() {
            return None;
        }
        let mut at = 0;
        let nodes: Vec<NodeData> = t
            .blocks(c.row, c.col)
            .into_iter()
            .filter_map(|b| {
                let (start, len) = (at, b.text.len());
                at += len + 1;
                (sel.start <= start + len && sel.end > start)
                    .then(|| b.slice(sel.start.saturating_sub(start), sel.end - start))
            })
            .collect();
        item(&nodes)
    }

    pub fn paste(&mut self, doc: &mut Document, s: &str) {
        self.paste_content(doc, s, None);
    }

    pub fn paste_clipboard(&mut self, doc: &mut Document, item: &ClipboardItem) {
        let text = item.text().unwrap_or_default();
        let nodes = item.metadata().and_then(|m| decode(m, &text));
        self.paste_content(doc, &text, nodes);
    }

    fn paste_content(&mut self, doc: &mut Document, s: &str, nodes: Option<Vec<NodeData>>) {
        let (lo, hi) = self.sel();
        let raw = lo.node == hi.node
            && doc
                .nodes(self.id)
                .get(lo.node)
                .is_some_and(|n| matches!(n.kind, Kind::Code { .. }));
        if s.is_empty() && (nodes.is_none() || raw || self.cell.is_some()) {
            return;
        }
        if self.cell.is_some() {
            return self.paste_cells(doc, s, nodes);
        }
        self.run(doc, |d, id| {
            if raw {
                let at = if lo == hi { lo } else { d.delete(id, lo, hi)? };
                return d.insert(id, at, s, &Marks::default());
            }
            let nodes = nodes.unwrap_or_else(|| {
                s.replace("\r\n", "\n")
                    .split(['\r', '\n'])
                    .map(|line| NodeData::plain(Kind::Para, line))
                    .collect()
            });
            d.paste_nodes(id, lo, hi, nodes)
        });
    }
}
