#![allow(dead_code)]

use std::{rc::Rc, sync::Arc};

use editor::blocks::page::{
    flow::Flow,
    input::PageEdit,
    layout::{
        Geometry, Glyph, Laid, Measure, ShapeCache, ShapedLine, ShapedRun, Shaper, layout_gaps,
    },
    para::{Style, Widget},
};
use myelin_core::{
    block::{BlockId, BlockKind, Id, Page, Preset},
    doc::Document,
    node::{Kind, Marks, Node, NodeData, Pos},
};

pub const G: Geometry = Geometry {
    width: 200.0,
    page_h: 200.0,
    margin: 20.0,
    continuous: false,
};

/// Eight wide per character at size 16 (inline objects take their own advance), greedy wrap at any character; mermaid and images measure fixed sizes.
pub struct Mono;

impl Shaper for Mono {
    fn shape(
        &self,
        text: &str,
        runs: &[(usize, Style)],
        size: f32,
        line_h: f32,
        width: f32,
    ) -> Vec<ShapedLine> {
        let style_at = |at: usize| {
            let mut end = 0;
            runs.iter()
                .find(|(n, _)| {
                    end += n;
                    at < end
                })
                .map_or(Style::default(), |r| r.1)
        };
        let adv = |at: usize| match style_at(at).obj {
            0 => size / 2.0,
            q => f32::from(q) / 4.0,
        };
        let (mut lines, mut start) = (Vec::new(), 0);
        while start < text.len() {
            let (mut end, mut x) = (start, 0.0);
            for (i, c) in text[start..].char_indices() {
                let at = start + i;
                if c == '\n' || (x + adv(at) > width && end > start) {
                    break;
                }
                x += adv(at);
                end = at + c.len_utf8();
            }
            let mut x = 0.0;
            let mut stops = Vec::new();
            for (i, _) in text[start..end].char_indices() {
                stops.push((start + i, x));
                x += adv(start + i);
            }
            stops.push((end, x));
            let glyphs = stops[..stops.len() - 1]
                .iter()
                .map(|s| Glyph {
                    id: 1,
                    pos: [s.1, line_h * 0.8],
                })
                .collect();
            lines.push(ShapedLine {
                text: start..end,
                width: x,
                h: line_h,
                runs: vec![ShapedRun {
                    font: 0,
                    style: Style::default(),
                    text: start..end,
                    glyphs,
                }],
                stops,
            });
            start = end + usize::from(text[end..].starts_with('\n'));
        }
        lines
    }

    fn measure(&self, w: &Widget, _: Id) -> Measure {
        match w {
            Widget::Mermaid(s) if s.contains("bad") => Measure::Failed,
            Widget::Mermaid(s) if s.contains("tall") => Measure::Size([100.0, 900.0]),
            Widget::Mermaid(s) if s.contains("big") => Measure::Size([100.0, 130.0]),
            Widget::Mermaid(_) => Measure::Size([100.0, 100.0]),
            Widget::Figure { src, .. } if src == "blob:missing" => Measure::Failed,
            Widget::Figure { .. } => Measure::Size([400.0, 200.0]),
            Widget::Math(_) => Measure::Pending,
        }
    }
}

pub fn node(i: u32, kind: Kind, text: &str) -> Node {
    let marks = if text.is_empty() {
        Vec::new()
    } else {
        vec![(text.len(), Marks::default())]
    };
    Node {
        id: Id::from_u128(u128::from(i) + 1),
        kind,
        text: text.into(),
        marks,
        objects: Vec::new(),
        inline: Vec::new(),
        rev: 1,
        style: Vec::new(),
    }
}

pub fn nodes(items: &[(Kind, &str)]) -> Vec<Node> {
    items
        .iter()
        .enumerate()
        .map(|(i, (k, t))| node(i as u32, k.clone(), t))
        .collect()
}

pub fn paras(texts: &[&str]) -> Vec<Node> {
    texts
        .iter()
        .enumerate()
        .map(|(i, t)| node(i as u32, Kind::Para, t))
        .collect()
}

pub fn layout(nodes: &[Node], g: &Geometry, shaper: &dyn Shaper) -> Laid {
    layout_gaps(nodes, g, &[], shaper, &mut ShapeCache::default())
}

pub fn new_page(items: &[(Kind, &str)]) -> (Document, BlockId) {
    let mut d = Document::new();
    let l = d.add_layer();
    let page = Page {
        page_h: G.page_h,
        margin: G.margin,
        ..Page::preset(Preset::A4)
    };
    let id = d
        .add_block(l, [0.0, 0.0, G.width, 0.0], BlockKind::Page(page))
        .unwrap();
    for (i, (k, t)) in items.iter().enumerate() {
        d.insert_node(id, i, NodeData::plain(k.clone(), t)).unwrap();
    }
    d.page_undo_boundary(id);
    (d, id)
}

/// A page being edited with its layout kept current, as the renderer does each frame.
pub struct Rig {
    pub doc: Document,
    pub id: BlockId,
    pub ed: PageEdit,
    flow: Flow,
}

impl Rig {
    pub fn new(items: &[(Kind, &str)]) -> Self {
        let (doc, id) = new_page(items);
        Self::open(doc, id, None)
    }

    pub fn open(mut doc: Document, id: BlockId, at: Option<Pos>) -> Self {
        let ed = PageEdit::new(&mut doc, id, at);
        let flow = Flow::default();
        flow.set_shaper(Rc::new(Mono));
        let mut r = Self { doc, id, ed, flow };
        r.relayout();
        r
    }

    pub fn relayout(&mut self) -> Arc<Laid> {
        self.ed.sync(&self.doc);
        self.flow.set_resizing(self.ed.resizing());
        let l = self.flow.laid_of(&self.doc, self.id).unwrap();
        self.ed.laid = Some(l.clone());
        l
    }

    /// Types one character at a time, as the keyboard does.
    pub fn typ(&mut self, s: &str) {
        for c in s.chars() {
            self.ed.insert(&mut self.doc, None, &c.to_string());
        }
        self.relayout();
    }

    pub fn texts(&self) -> Vec<String> {
        self.doc
            .nodes(self.id)
            .iter()
            .map(|n| n.text.clone())
            .collect()
    }

    pub fn kinds(&self) -> Vec<Kind> {
        self.doc
            .nodes(self.id)
            .iter()
            .map(|n| n.kind.clone())
            .collect()
    }

    pub fn undo(&mut self) {
        self.ed.undo(&mut self.doc, false);
        self.relayout();
    }

    pub fn redo(&mut self) {
        self.ed.undo(&mut self.doc, true);
        self.relayout();
    }

    pub fn at(&mut self, node: usize, at: usize) {
        self.ed
            .select(&mut self.doc, Pos { node, at }, Pos { node, at });
        self.relayout();
    }

    pub fn page(&self) -> Page {
        match &self.doc.find_block(self.id).unwrap().1.kind {
            BlockKind::Page(p) => p.clone(),
            k => panic!("{k:?}"),
        }
    }
}
