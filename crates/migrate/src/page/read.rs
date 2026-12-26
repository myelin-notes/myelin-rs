//! Reads a fragment the way y-prosemirror does with the Tauri schema, which deletes what it cannot parse.
use super::tree::{Attrs, Child, From, Node, Run};
use crate::{Cx, What};
use myelin_core::block::Id;
use std::collections::HashMap;
use yrs::{
    Any, BranchID, Out, ReadTxn, Text, Xml, XmlElementRef, XmlFragment, XmlFragmentRef, XmlOut,
    XmlTextRef, types::text::YChange,
};

/// Attribute that carries a stored element's number through the normalizer, which must keep it.
pub(super) const ORIGIN: &str = "\0origin";
/// The schema nests six deep, so only damaged documents reach this.
const MAX_DEPTH: usize = 32;

pub(super) enum Stored {
    Root(Vec<Kid>),
    Element(usize, Vec<Kid>),
    Text(usize),
}

#[derive(Clone, Copy)]
pub(super) enum Kid {
    Element(usize),
    Text(usize),
}

/// One stored element or text, numbered in document order.
pub(super) struct Item {
    pub parent: Option<usize>,
    /// Part of a textblock's content.
    pub inline: bool,
}

#[derive(Default)]
pub(super) struct Index {
    pub branches: HashMap<BranchID, Stored>,
    pub items: Vec<Item>,
    /// The item of each stored text.
    pub texts: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Content {
    Inline,
    Code,
    Leaf,
    Table,
    Row,
    Cell,
}

fn content(name: &str, format: u8) -> Option<Content> {
    Some(match name {
        "paragraph" | "heading" | "bulletListItem" | "orderedListItem" | "checkListItem"
        | "blockquote" | "figure" => Content::Inline,
        "codeBlock" | "mathBlock" => Content::Code,
        "mathInline" if format >= 3 => Content::Code,
        "noteLink" if format >= 3 => Content::Leaf,
        "hardBreak" | "mention" | "horizontalRule" | "pageBreak" => Content::Leaf,
        "table" => Content::Table,
        "table_row" => Content::Row,
        "table_cell" | "table_header" => Content::Cell,
        _ => return None,
    })
}

fn is_inline(name: &str) -> bool {
    matches!(name, "hardBreak" | "mathInline" | "mention" | "noteLink")
}

fn is_textblock(name: &str) -> bool {
    matches!(
        name,
        "paragraph"
            | "heading"
            | "bulletListItem"
            | "orderedListItem"
            | "checkListItem"
            | "blockquote"
            | "codeBlock"
            | "mathBlock"
    )
}

pub(super) struct Reader<'a, 'b, T> {
    pub cx: &'a mut Cx<'b>,
    pub txn: &'a T,
    pub page: Id,
    pub format: u8,
    pub index: Index,
}

impl<T: ReadTxn> Reader<'_, '_, T> {
    pub fn blocks(&mut self, fragment: &XmlFragmentRef) -> Vec<Node> {
        let (mut blocks, mut kids) = (Vec::new(), Vec::new());
        for child in fragment.children(self.txn) {
            match child {
                XmlOut::Element(el) => {
                    let (ord, node) = self.element(&el, None, false, 0);
                    kids.push(Kid::Element(ord));
                    match node {
                        Some(n) if is_textblock(&n.name) || is_block(&n.name) => blocks.push(n),
                        Some(_) => self.unparsable(),
                        None => {}
                    }
                }
                XmlOut::Text(text) => {
                    let (n, runs) = self.text(&text, None, false);
                    kids.push(Kid::Text(n));
                    // Tauri cannot open a page with text outside a block at all.
                    if runs.is_some_and(|r| !r.is_empty()) {
                        self.unparsable();
                    }
                }
                XmlOut::Fragment(_) => self.unparsable(),
            }
        }
        let id = AsRef::<yrs::branch::Branch>::as_ref(fragment).id();
        self.index.branches.insert(id, Stored::Root(kids));
        blocks
    }

    /// The one place for stored content the Tauri editor's schema cannot parse, and so deletes.
    fn unparsable(&mut self) {
        self.cx.note(self.page, What::EditorDeletes);
    }

    fn item(&mut self, parent: Option<usize>, inline: bool) -> usize {
        self.index.items.push(Item { parent, inline });
        self.index.items.len() - 1
    }

    fn element(
        &mut self,
        el: &XmlElementRef,
        parent: Option<usize>,
        inline: bool,
        depth: usize,
    ) -> (usize, Option<Node>) {
        let ord = self.item(parent, inline);
        if depth >= MAX_DEPTH {
            self.cx
                .note(self.page, What::Lost("content nested too deeply"));
            return (ord, None);
        }
        let name = el.tag().to_string();
        let Some(kind) = content(&name, self.format) else {
            self.unparsable();
            return (ord, None);
        };
        let textual = matches!(kind, Content::Inline | Content::Code);
        let mut attrs: Attrs = (el.attributes(self.txn))
            .filter_map(|(k, v)| match v {
                Out::Any(Any::Undefined) => None,
                Out::Any(v) => Some((k.to_string(), v)),
                _ => None,
            })
            .collect();
        let (mut children, mut kids) = (Vec::new(), Vec::new());
        let mut fits = true;
        for child in el.children(self.txn) {
            match child {
                XmlOut::Element(child) => {
                    let (at, node) = self.element(&child, Some(ord), textual, depth + 1);
                    kids.push(Kid::Element(at));
                    let Some(node) = node else { continue };
                    fits &= match kind {
                        Content::Inline => is_inline(&node.name),
                        Content::Code | Content::Leaf => false,
                        Content::Table => node.name == "table_row",
                        Content::Row => matches!(&*node.name, "table_cell" | "table_header"),
                        Content::Cell => is_textblock(&node.name),
                    };
                    children.push(Child::Node(node));
                }
                XmlOut::Text(text) => {
                    let (n, runs) = self.text(&text, Some(ord), textual);
                    kids.push(Kid::Text(n));
                    let Some(runs) = runs else { continue };
                    fits &= runs.is_empty()
                        || kind == Content::Inline
                        || kind == Content::Code && runs.iter().all(|r| r.marks.is_empty());
                    children.extend(runs.into_iter().map(Child::Text));
                }
                XmlOut::Fragment(_) => self.unparsable(),
            }
        }
        fits &= !matches!(kind, Content::Table | Content::Cell) || !children.is_empty();
        fits &= valid_attrs(&name, &attrs);
        if !fits {
            self.unparsable();
            return (ord, None);
        }
        let id = AsRef::<yrs::branch::Branch>::as_ref(el).id();
        (self.index.branches).insert(id, Stored::Element(ord, kids));
        attrs.insert(ORIGIN.into(), Any::from(ord as f64));
        let node = Node {
            name,
            attrs,
            children,
        };
        (ord, Some(node))
    }

    /// The number of a stored text and its runs; `None` when the editor would delete it.
    fn text(
        &mut self,
        text: &XmlTextRef,
        parent: Option<usize>,
        inline: bool,
    ) -> (usize, Option<Vec<Run>>) {
        let item = self.item(parent, inline);
        let n = self.index.texts.len();
        self.index.texts.push(item);
        let id = AsRef::<yrs::branch::Branch>::as_ref(text).id();
        self.index.branches.insert(id, Stored::Text(n));
        let mut runs = Vec::new();
        let mut at = 0;
        for diff in text.diff(self.txn, YChange::identity) {
            let Out::Any(Any::String(s)) = diff.insert else {
                self.unparsable();
                return (n, None);
            };
            let mut marks = Attrs::new();
            for (name, value) in diff.attributes.iter().flat_map(|a| a.iter()) {
                let name = mark_name(name);
                if !valid_mark(name, value, self.format) {
                    self.unparsable();
                    return (n, None);
                }
                marks.insert(name.to_string(), value.clone());
            }
            let len = s.encode_utf16().count() as u32;
            if len > 0 {
                runs.push(Run {
                    text: s.to_string(),
                    marks,
                    from: Some(From { text: n, at }),
                });
            }
            at += len;
        }
        (n, Some(runs))
    }
}

fn is_block(name: &str) -> bool {
    matches!(name, "horizontalRule" | "pageBreak" | "figure" | "table")
}

/// y-prosemirror suffixes the names of overlapping marks with a hash.
fn mark_name(name: &str) -> &str {
    let Some((head, tail)) = name.rsplit_once("--") else {
        return name;
    };
    let hash = |b: u8| b.is_ascii_alphanumeric() || b"+/=".contains(&b);
    if tail.len() == 8 && tail.bytes().all(hash) {
        head
    } else {
        name
    }
}

fn valid_mark(name: &str, value: &Any, format: u8) -> bool {
    let has =
        |key| matches!(value, Any::Map(m) if m.get(key).is_some_and(|v| *v != Any::Undefined));
    match name {
        "bold" | "italic" | "underline" | "strikethrough" | "code" => true,
        "fontFamily" => has("family"),
        "fontSize" => has("size"),
        "textColor" => has("color"),
        "link" => has("href"),
        "noteLink" => format < 3 && has("title"),
        _ => false,
    }
}

fn valid_attrs(name: &str, attrs: &Attrs) -> bool {
    let has = |key| attrs.contains_key(key);
    let number = |v: &Any| matches!(v, Any::Number(_));
    match name {
        "figure" => has("src"),
        "mention" => has("id") && has("label"),
        "noteLink" => has("title"),
        "table_cell" | "table_header" => {
            (["colspan", "rowspan"].iter()).all(|&k| attrs.get(k).is_none_or(number))
                && match attrs.get("colwidth") {
                    None | Some(Any::Null) => true,
                    Some(Any::Array(widths)) => widths.iter().all(number),
                    _ => false,
                }
        }
        _ => true,
    }
}
