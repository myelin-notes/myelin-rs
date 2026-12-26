use std::{ops::Range, sync::Arc};

use myelin_core::{
    block::Id,
    doc::Document,
    markdown,
    node::{Kind, MarkEdit, NodeData, Pos},
};

use super::{Dir, PageEdit, node_end, prev_stop};
use crate::blocks::page::keys::{self, CodeEnter};

/// Popovers on something inside rich text; the block ones follow the caret instead.
#[derive(Clone, Debug)]
pub(super) enum Nest {
    Inline { id: Id, at: usize },
    Link { id: Id, from: usize, to: usize },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NestKind {
    Inline,
    Display,
    Mermaid,
    Figure,
    Link,
}

/// The source a popover edits: a formula, a diagram, a figure's markdown line or a link's address.
#[derive(Clone, Debug, PartialEq)]
pub struct Nested {
    pub kind: NestKind,
    pub node: usize,
    /// The formula's offset in the node's text, for an inline one.
    pub at: Option<usize>,
    pub text: String,
}

impl Nested {
    /// Whether the source is a node of its own rather than a part of one.
    pub fn block(&self) -> bool {
        matches!(
            self.kind,
            NestKind::Display | NestKind::Mermaid | NestKind::Figure
        )
    }
}

fn figure_line(src: &str, alt: &str, caption: &NodeData) -> String {
    markdown::write(&[NodeData::new(Kind::Figure {
        src: src.into(),
        alt: alt.into(),
        width: None,
        aspect: None,
        caption: Box::new(caption.clone()),
    })])
}

pub(super) fn looks_like_url(s: &str) -> bool {
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| s.starts_with(p))
        && !s.contains(char::is_whitespace)
}

impl PageEdit {
    /// The formula, diagram, figure or link the selection is on, whose popover is open.
    pub fn nested(&self, doc: &Document) -> Option<Nested> {
        let nodes = self.nodes(doc);
        let by_id = |id: Id| nodes.iter().position(|n| n.id == id);
        match &self.nest {
            Some(Nest::Inline { at, .. }) if self.cell.is_some() => self.cell_formula(doc, *at),
            Some(Nest::Inline { id, at }) => {
                let node = by_id(*id)?;
                let (_, latex) = nodes[node].objects.iter().find(|(o, _)| o == at)?;
                Some(Nested {
                    kind: NestKind::Inline,
                    node,
                    at: Some(*at),
                    text: latex.clone(),
                })
            }
            Some(Nest::Link { id, from, .. }) => {
                let node = by_id(*id)?;
                let runs = match &self.cell {
                    Some(_) => self.runs_here(doc),
                    None => nodes[node].marks.clone(),
                };
                let mut end = 0;
                let url = runs.iter().find(|(len, _)| {
                    end += len;
                    *from < end
                });
                Some(Nested {
                    kind: NestKind::Link,
                    node,
                    at: None,
                    text: url
                        .and_then(|(_, m)| m.link())
                        .unwrap_or_default()
                        .to_owned(),
                })
            }
            None if self.cell.is_some() => self.cell_source(doc),
            None if self.collapsed() => {
                let (node, n) = (self.head.node, nodes.get(self.head.node)?);
                let (kind, text) = match &n.kind {
                    Kind::Math => (NestKind::Display, n.text.clone()),
                    Kind::Mermaid => (NestKind::Mermaid, n.text.clone()),
                    Kind::Figure {
                        src, alt, caption, ..
                    } => (NestKind::Figure, figure_line(src, alt, caption)),
                    _ => return None,
                };
                Some(Nested {
                    kind,
                    node,
                    at: None,
                    text,
                })
            }
            None => None,
        }
    }

    pub(super) fn fix_nest(&mut self, doc: &Document) {
        if self.nest.is_some() && self.nested(doc).is_none() {
            self.nest = None;
        }
    }

    /// The selection the popover's field should take, once.
    pub fn take_nest_sel(&mut self) -> Option<Range<usize>> {
        self.nest_sel.take()
    }

    /// Opens the formula at `at` by putting the caret on it.
    pub(super) fn open_inline(&mut self, doc: &mut Document, at: Pos) {
        let Some(id) = self.nodes(doc).get(at.node).map(|n| n.id) else {
            return;
        };
        self.set(doc, at, at, false, false);
        self.nest = Some(Nest::Inline { id, at: at.at });
    }

    /// Toggles a link on a URL-like selection; any other selection opens the address popover.
    pub fn link(&mut self, doc: &mut Document) {
        if self.cell.is_some() {
            return self.link_cells(doc);
        }
        let (lo, hi) = self.sel();
        let nodes = doc.nodes(self.id);
        let Some(n) = nodes.get(lo.node).filter(|n| {
            n.kind.is_rich() && lo.node == hi.node && lo.at < hi.at && self.cell.is_none()
        }) else {
            return;
        };
        let url = n.text[lo.at..hi.at].to_owned();
        let edit = if keys::all_marked(nodes, lo, hi, |m| m.link().is_some()) {
            MarkEdit::Link(None)
        } else if looks_like_url(&url) {
            MarkEdit::Link(Some(Arc::from(url)))
        } else {
            return self.open_link(doc, lo, hi);
        };
        doc.page_undo_boundary(self.id);
        doc.set_marks(self.id, lo, hi, &edit);
        doc.page_undo_boundary(self.id);
        self.remember(doc);
    }

    pub(super) fn open_link(&mut self, doc: &mut Document, from: Pos, to: Pos) {
        let Some(id) = self.nodes(doc).get(from.node).map(|n| n.id) else {
            return;
        };
        self.select(doc, from, to);
        self.nest = Some(Nest::Link {
            id,
            from: from.at,
            to: to.at,
        });
    }

    /// Applies the popover's `text`; a blank inline formula is removed.
    pub fn nested_replace(&mut self, doc: &mut Document, text: &str) {
        let Some(n) = self.nested(doc) else { return };
        if self.cell.is_some() {
            return self.cell_nested_replace(doc, &n, text);
        }
        let id = self.id;
        match n.kind {
            NestKind::Inline => {
                let t = text.replace('\n', " ");
                if t.trim().is_empty() {
                    return self.nested_delete(doc);
                }
                if let (true, Some(at)) = (t != n.text, n.at) {
                    doc.set_object(id, n.node, at, &t);
                }
            }
            NestKind::Display | NestKind::Mermaid => {
                if text != n.text {
                    doc.set_node_text(id, n.node, text);
                }
            }
            NestKind::Figure => {
                if let [d] = markdown::parse(&text.replace('\n', " ")).as_slice()
                    && let Kind::Figure {
                        src, alt, caption, ..
                    } = &d.kind
                    && text != n.text
                {
                    let caption = markdown::caption_source(caption);
                    doc.set_figure(id, n.node, src, alt, &caption);
                }
            }
            NestKind::Link => {
                if let Some(Nest::Link { from, to, .. }) = self.nest
                    && text.trim() != n.text
                {
                    let url = Some(text.trim()).filter(|u| !u.is_empty()).map(Arc::from);
                    doc.set_marks(
                        id,
                        Pos {
                            node: n.node,
                            at: from,
                        },
                        Pos {
                            node: n.node,
                            at: to,
                        },
                        &MarkEdit::Link(url),
                    );
                }
            }
        }
        self.seen = doc.blocks_rev();
    }

    /// Leaves the source for the text before it.
    fn nested_before(&mut self, doc: &mut Document) {
        if self.cell.is_some() {
            return self.cell_nested_leave(doc, true);
        }
        let Some(n) = self.nested(doc) else { return };
        let nodes = self.nodes(doc);
        let to = match (&self.nest, n.at) {
            (Some(Nest::Link { from, .. }), _) => Pos {
                node: n.node,
                at: *from,
            },
            (_, Some(at)) => Pos { node: n.node, at },
            _ => match prev_stop(nodes, n.node) {
                Some(q) => node_end(nodes, q),
                None => return,
            },
        };
        self.select(doc, to, to);
    }

    /// Leaves the source when the arrow goes past the popover's edge; `false` otherwise.
    pub fn nested_arrow(
        &mut self,
        doc: &mut Document,
        text: &str,
        sel: Range<usize>,
        dir: Dir,
    ) -> bool {
        let (back, line) = (
            matches!(dir, Dir::Left | Dir::Up),
            matches!(dir, Dir::Up | Dir::Down),
        );
        if !matches!(dir, Dir::Left | Dir::Right | Dir::Up | Dir::Down)
            || !keys::at_edge(text, sel, back, line)
        {
            return false;
        }
        self.nested_replace(doc, text);
        if back {
            self.nested_before(doc);
        } else {
            self.nested_exit(doc);
        }
        true
    }

    /// Enter leaves a formula (a display one only at its end) and edits a diagram like code; `false` means the field inserts the newline.
    pub fn nested_enter(&mut self, doc: &mut Document, text: &str, sel: Range<usize>) -> bool {
        let Some(n) = self.nested(doc) else {
            return false;
        };
        if n.kind == NestKind::Display && !(sel.is_empty() && sel.start == text.len()) {
            return false;
        }
        if n.kind != NestKind::Mermaid {
            self.nested_replace(doc, text);
            self.nested_exit(doc);
            return true;
        }
        match keys::code_enter(text, sel) {
            CodeEnter::Edit(new, caret) => {
                self.nested_replace(doc, &new);
                self.nest_sel = Some(caret..caret);
            }
            CodeEnter::Leave(keep) => {
                self.nested_replace(doc, &text[..keep]);
                self.nested_exit(doc);
            }
        }
        true
    }

    /// Indents a diagram's selected lines; `false` for a formula.
    pub fn nested_tab(
        &mut self,
        doc: &mut Document,
        text: &str,
        sel: Range<usize>,
        outdent: bool,
    ) -> bool {
        if self.nested(doc).is_none_or(|n| n.kind != NestKind::Mermaid) {
            return false;
        }
        match keys::code_tab(text, sel, outdent) {
            Some((new, s)) => {
                self.nested_replace(doc, &new);
                self.nest_sel = Some(s);
            }
            None => self.nested_replace(doc, text),
        }
        true
    }

    /// Out of the source, caret after it: for a block in the paragraph after it, made when there is none.
    pub fn nested_exit(&mut self, doc: &mut Document) {
        if self.cell.is_some() {
            return self.cell_nested_leave(doc, false);
        }
        let Some(n) = self.nested(doc) else { return };
        match (&self.nest, n.at) {
            (Some(Nest::Link { to, .. }), _) => self.select(
                doc,
                Pos {
                    node: n.node,
                    at: *to,
                },
                Pos {
                    node: n.node,
                    at: *to,
                },
            ),
            (_, Some(at)) => self.select(
                doc,
                Pos {
                    node: n.node,
                    at: at + 1,
                },
                Pos {
                    node: n.node,
                    at: at + 1,
                },
            ),
            _ => self.run(doc, |d, id| keys::exit_after(d, id, n.node)),
        }
    }

    /// Backspace in an empty popover: a block becomes an empty paragraph, an inline formula goes.
    pub fn nested_delete(&mut self, doc: &mut Document) {
        if self.cell.is_some() {
            return self.cell_nested_delete(doc);
        }
        let Some(n) = self.nested(doc) else { return };
        match n.at {
            Some(at) => self.run(doc, |d, id| {
                d.delete(
                    id,
                    Pos { node: n.node, at },
                    Pos {
                        node: n.node,
                        at: at + 1,
                    },
                )
            }),
            None if n.block() => self.run(doc, |d, id| {
                d.set_node_kind(id, n.node, Kind::Para).map(|()| Pos {
                    node: n.node,
                    at: 0,
                })
            }),
            None => self.nested_exit(doc),
        }
    }

    /// The popover lost the focus to something else: the caret goes after the source.
    pub fn nested_close(&mut self, doc: &mut Document) {
        self.nested_exit(doc);
    }
}
