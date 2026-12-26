use gpui::ClipboardItem;

use myelin_core::{html, markdown, node::InlineObject};

use super::{Document, Kind, Marks, NodeData, OBJECT, PageEdit, cell::block_at, page};
use crate::blocks::page::para::note_link_label;

const PREFIX: &str = "myelin-page-v1:";

/// The text with each inline object written out.
pub(super) fn visible(n: &NodeData) -> String {
    let mut atoms: Vec<(usize, String)> = n.objects.clone();
    atoms.extend(n.inline.iter().map(|(at, value)| {
        let text = match value {
            InlineObject::HardBreak => "\n".into(),
            InlineObject::Mention { label, .. } => format!("@{label}"),
            InlineObject::NoteLink { title, .. } => note_link_label(title),
            InlineObject::Opaque(_) => " ".into(),
        };
        (*at, text)
    }));
    atoms.sort_unstable_by_key(|a| a.0);
    let (mut text, mut start) = (String::new(), 0);
    for (at, atom) in atoms {
        text.push_str(&n.text[start..at]);
        text.push_str(&atom);
        start = at + 1;
    }
    text.push_str(&n.text[start..]);
    text
}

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
            Kind::Figure { alt, caption, .. } if caption.text.is_empty() => alt.clone(),
            Kind::Figure { caption, .. } => visible(caption),
            _ => visible(n),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

type Colors = Vec<(u8, [u8; 4])>;

/// The nodes travel with the palette their runs index.
fn item(nodes: &[NodeData], colors: Colors) -> Option<ClipboardItem> {
    if nodes.is_empty() {
        return None;
    }
    let metadata = serde_json::to_string(&(nodes, colors)).ok()?;
    Some(ClipboardItem::new_string_with_metadata(
        plain(nodes),
        format!("{PREFIX}{metadata}"),
    ))
}

fn decode(metadata: &str, text: &str) -> Option<(Vec<NodeData>, Colors)> {
    let (nodes, colors): (Vec<NodeData>, Colors) =
        serde_json::from_str(metadata.strip_prefix(PREFIX)?).ok()?;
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
    (!nodes.is_empty() && plain(&nodes) == text).then_some((nodes, colors))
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
        item(&page(doc, self.id)?.selected_nodes(lo, hi), doc.colors())
    }

    fn selected_cells_item(&self, doc: &Document) -> Option<ClipboardItem> {
        let c = self.cell.as_ref()?;
        let t = self.table(doc)?;
        if let Some(from) = c.from {
            let [lo, hi] = t.rect(from, (c.row, c.col));
            let table = NodeData::new(Kind::Table(Box::new(t.sub(lo, hi))));
            return item(&[table], doc.colors());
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
        item(&nodes, doc.colors())
    }

    pub fn paste(&mut self, doc: &mut Document, s: &str) {
        self.paste_content(doc, s, None, false);
    }

    /// Whether the caret is in a block that takes text as it is.
    fn verbatim_here(&self, doc: &Document) -> bool {
        let kind = match &self.cell {
            Some(c) => self
                .table(doc)
                .map(|t| block_at(t, c.row, c.col, self.cell_sel().start).1.kind),
            None => {
                let (lo, hi) = self.sel();
                let node = doc.nodes(self.id).get(lo.node);
                node.filter(|_| lo.node == hi.node).map(|n| n.kind.clone())
            }
        };
        matches!(kind, Some(Kind::Code { .. } | Kind::Math | Kind::Mermaid))
    }

    /// Takes the clipboard as the pin does: its own nodes, else markdown found in the text,
    /// else the HTML, else the lines.
    pub fn paste_clipboard(&mut self, doc: &mut Document, item: &ClipboardItem) {
        let text = item.text().unwrap_or_default();
        let own = item.metadata().and_then(|m| decode(m, &text));
        let mut from_markdown = false;
        let nodes = own.or_else(|| {
            if !text.is_empty() && self.verbatim_here(doc) {
                return None;
            }
            if markdown::is_markdown(&text) {
                let nodes = markdown::parse(&text);
                if nodes.iter().any(|n| n.kind != Kind::Para) {
                    from_markdown = true;
                    return Some((nodes, Vec::new()));
                }
            }
            let parsed = html::parse(item.html()?)?;
            Some((parsed.nodes, parsed.colors))
        });
        let nodes = nodes.map(|(mut nodes, colors)| {
            doc.adopt_node_colors(&mut nodes, &colors);
            nodes
        });
        self.paste_content(doc, &text, nodes, from_markdown);
    }

    fn paste_content(
        &mut self,
        doc: &mut Document,
        s: &str,
        nodes: Option<Vec<NodeData>>,
        from_markdown: bool,
    ) {
        let (lo, hi) = self.sel();
        let raw = self.cell.is_none() && self.verbatim_here(doc) && !s.is_empty();
        if s.is_empty() && nodes.is_none() {
            return;
        }
        if self.cell.is_some() {
            return self.paste_cells(doc, s, nodes, from_markdown);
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
