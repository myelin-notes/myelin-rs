use std::{collections::HashMap, ops::Range, sync::Arc};

use myelin_core::{
    block::{Id, LineSpacing, Page},
    node::{Kind, Node},
    table::{Align, Table},
};

use super::{
    highlight,
    paginate::{At, Item, paginate},
    para::{
        BODY_SIZE, CALLOUT_TINT, CODE_BG, INDENT, LINE_H, Para, Role, Style, Widget,
        paras_with_spacing,
    },
};
use crate::blocks::{FRAME_RADIUS, latex::formula};

#[derive(Clone)]
pub struct Glyph {
    pub id: u32,
    /// Baseline origin from the line's top-left.
    pub pos: [f32; 2],
}

/// Glyphs of one font.
pub struct Run {
    pub font: usize,
    pub size: f32,
    pub style: Style,
    /// The text the glyphs draw.
    pub text: String,
    pub glyphs: Vec<Glyph>,
}

pub struct Line {
    /// Pages, or `page_h` tall slices of a continuous frame; drawing and culling work per band.
    pub band: u32,
    /// Top-left in frame coordinates.
    pub pos: [f32; 2],
    pub h: f32,
    /// The range of the node's text on this line.
    pub span: Range<usize>,
    pub runs: Vec<Run>,
    /// Index of the line's node.
    pub para: usize,
    /// Caret stops (offset in the node's text, x from the line's left) inside `span`.
    pub stops: Vec<(usize, f32)>,
}

pub struct Deco {
    pub band: u32,
    /// x, y, w, h in frame coordinates.
    pub rect: [f32; 4],
    pub alpha: f32,
    /// Drawn in the link colour instead of the ink.
    pub link: bool,
    /// Accent in the `Style::tint` encoding; 0 is the ink.
    pub tint: u8,
    pub radius: f32,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum ObjKind {
    Math {
        src: String,
        display: bool,
    },
    Mermaid(String),
    Image(String),
    /// A widget that cannot render.
    Missing,
}

/// A picture the renderer draws from a texture, in frame coordinates.
pub struct Object {
    pub band: u32,
    pub rect: [f32; 4],
    pub kind: ObjKind,
    pub id: Id,
    pub node: usize,
    /// Offset of the inline formula's placeholder in the node's text; `None` for a node that is itself a picture.
    pub at: Option<usize>,
}

/// A code block's language chip, in frame coordinates.
#[derive(Clone, Debug)]
pub struct Chip {
    pub para: usize,
    pub band: u32,
    /// x, y, w, h.
    pub rect: [f32; 4],
    /// Index in `Laid::decos` of the code box this chip heads.
    pub deco: usize,
}

/// A table cell by the table's node index, row (0 is the header) and column position.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct CellRef {
    pub node: usize,
    pub row: usize,
    pub col: usize,
}

/// A line of cell text; `line.span` is a range of the cell's own text.
pub struct CellLine {
    pub cell: CellRef,
    pub line: Line,
}

/// A laid out table in frame coordinates: `rows` are (band, y, h).
pub struct TableBox {
    pub node: usize,
    pub x: f32,
    pub w: f32,
    pub cols: usize,
    pub rows: Vec<(u32, f32, f32)>,
}

impl TableBox {
    pub fn col_w(&self) -> f32 {
        self.w / self.cols as f32
    }
}

#[derive(Default)]
pub struct Laid {
    pub paras: Vec<Para>,
    pub lines: Vec<Line>,
    /// Ordered by cell, then line; never mixed into `lines`, whose spans and positions ascend.
    pub cells: Vec<CellLine>,
    pub tables: Vec<TableBox>,
    pub decos: Vec<Deco>,
    pub chips: Vec<Chip>,
    pub objects: Vec<Object>,
    /// One page number line per band, set by `number_pages`; never mixed into `lines`.
    pub numbers: Vec<Line>,
    /// Line index range per band.
    pub bands: Vec<Range<usize>>,
    pub pages: u32,
    pub width: f32,
    /// Frame height.
    pub height: f32,
    /// Frame y of each reserved gap, in the order they were given to `layout_gaps`.
    pub gaps: Vec<f32>,
}

/// Vertical space reserved in the flow before node `node`; `nodes.len()` is after the last.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Gap {
    pub node: usize,
    pub h: f32,
}

#[derive(Clone, Copy)]
pub struct Geometry {
    pub width: f32,
    pub page_h: f32,
    pub margin: f32,
    pub continuous: bool,
}

#[derive(Clone)]
pub struct ShapedRun {
    pub font: usize,
    pub style: Style,
    pub text: Range<usize>,
    pub glyphs: Vec<Glyph>,
}

#[derive(Clone)]
pub struct ShapedLine {
    pub text: Range<usize>,
    pub width: f32,
    pub runs: Vec<ShapedRun>,
    /// Caret positions at each grapheme boundary of `text`, ascending: offset and x from the line's left.
    pub stops: Vec<(usize, f32)>,
}

/// A shaped piece of a node: its body, caption or one table cell, at one width.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ShapeKey {
    id: Id,
    rev: u64,
    part: usize,
    width: u32,
    line_height: u32,
}

const BODY_PART: usize = 0;
const CAPTION_PART: usize = 1;
const CELL_PART: usize = 2;

/// Shaped lines of recently laid out nodes, by node id and rev, so an edit re-shapes only the node it changed.
#[derive(Default)]
pub struct ShapeCache {
    cur: HashMap<ShapeKey, Arc<Vec<ShapedLine>>>,
    prev: HashMap<ShapeKey, Arc<Vec<ShapedLine>>>,
}

impl ShapeCache {
    fn shape(
        &mut self,
        p: &Para,
        part: usize,
        width: f32,
        shaper: &dyn Shaper,
    ) -> Arc<Vec<ShapedLine>> {
        let key = ShapeKey {
            id: p.id,
            rev: p.rev,
            part,
            width: width.to_bits(),
            line_height: p.line_h.to_bits(),
        };
        if let Some(v) = self.cur.get(&key) {
            return v.clone();
        }
        let v = self
            .prev
            .remove(&key)
            .unwrap_or_else(|| Arc::new(shape_para(p, width, shaper)));
        self.cur.insert(key, v.clone());
        v
    }

    fn sweep(&mut self) {
        self.prev = std::mem::take(&mut self.cur);
    }
}

/// Shapes and wraps one paragraph; glyph y is the baseline within a line of `line_h`.
pub trait Shaper {
    fn shape(
        &self,
        text: &str,
        runs: &[(usize, Style)],
        size: f32,
        line_h: f32,
        width: f32,
    ) -> Vec<ShapedLine>;

    /// Natural size of a widget the renderer loads asynchronously (mermaid, images); math is measured by `layout`. `id` is the widget node's, which identifies a diagram across edits of its source.
    fn measure(&self, _: &Widget, _: Id) -> Measure {
        Measure::Pending
    }

    /// Changes whenever `measure` may answer differently, so a layout that read an earlier answer can tell it is stale.
    fn version(&self) -> usize {
        0
    }
}

pub enum Measure {
    Size([f32; 2]),
    Pending,
    Failed,
}

/// A diagram's size while its source is edited: its own once known, else that of the picture last shown for it, so the page does not jump between keystrokes. A source that does not parse keeps the last picture too.
pub fn diagram_size(exact: Option<[f32; 2]>, parses: bool, shown: Option<[f32; 2]>) -> Measure {
    match (parses, exact.filter(|_| parses).or(shown)) {
        (_, Some(s)) => Measure::Size(s),
        (true, None) => Measure::Pending,
        (false, None) => Measure::Failed,
    }
}

fn measure(shaper: &dyn Shaper, w: &Widget, id: Id) -> Measure {
    match w {
        Widget::Math(src) => {
            formula(src, true).map_or(Measure::Failed, |f| Measure::Size(f.size))
        }
        _ => shaper.measure(w, id),
    }
}

const WIDGET_PAD: f32 = 8.0;
const PLACEHOLDER_H: f32 = 64.0;
const CAPTION_SIZE: f32 = 14.4;
const CAPTION_LH: f32 = 22.0;
const CAPTION_GAP: f32 = 8.0;
const PENDING_ASPECT: f32 = 1.6;
const LABEL_SIZE: f32 = 10.5;
/// A code block's header row, above its rule; the label starts `LABEL_X` in from the box.
const LABEL_H: f32 = 24.0;
const LABEL_X: f32 = 12.0;
const CODE_PAD_Y: f32 = 12.0;
/// From the box's top to its first line: header, rule, padding.
const CODE_HEAD: f32 = LABEL_H + 1.0 + CODE_PAD_Y;
const CHIP_H: f32 = 18.0;
const CHIP_PAD: f32 = 6.0;
/// Room after the label for the chevron the editor draws on the chip.
const CHEVRON_W: f32 = 12.0;
/// Longest label a chip shows.
const CHIP_CHARS: usize = 16;

struct Boxed {
    h: f32,
    kind: ObjKind,
    /// Relative to the content's left edge and the block's top.
    rect: [f32; 4],
    caption: Option<Arc<Vec<ShapedLine>>>,
}

/// Scales `nat` down to fit.
fn fit(nat: [f32; 2], w: f32, h: f32) -> [f32; 2] {
    let s = (w / nat[0]).min(h / nat[1]).min(1.0);
    [nat[0] * s, nat[1] * s]
}

/// A widget's measured height is its own block: it never breaks across pages and is scaled to fit one.
fn box_widget(
    p: &Para,
    w: &Widget,
    content_w: f32,
    content_h: f32,
    shaper: &dyn Shaper,
    cache: &mut ShapeCache,
) -> Boxed {
    let avail = (content_w - p.indent).max(1.0);
    let measured = measure(shaper, w, p.id);
    let kind = match w {
        Widget::Math(src) => ObjKind::Math {
            src: src.clone(),
            display: true,
        },
        Widget::Mermaid(src) => ObjKind::Mermaid(src.clone()),
        Widget::Figure { src, .. } => ObjKind::Image(src.clone()),
    };
    if matches!(measured, Measure::Failed) {
        return Boxed {
            h: PLACEHOLDER_H,
            kind: ObjKind::Missing,
            rect: [
                p.indent,
                WIDGET_PAD,
                avail,
                PLACEHOLDER_H - 2.0 * WIDGET_PAD,
            ],
            caption: None,
        };
    }
    let nat = match measured {
        Measure::Size(s) => Some(s),
        _ => None,
    };
    if let Widget::Figure { caption, .. } = w {
        // ponytail: captions are plain italic text, centered; inline marks in them and a resize handle come later.
        let caption = (!caption.is_empty()).then(|| {
            cache.shape(
                &p.part(
                    caption,
                    Style {
                        italic: true,
                        ..Style::default()
                    },
                    CAPTION_SIZE,
                    CAPTION_LH,
                ),
                CAPTION_PART,
                avail,
                shaper,
            )
        });
        let ch = caption
            .as_ref()
            .map_or(0.0, |c| c.len() as f32 * CAPTION_LH + CAPTION_GAP);
        let aspect = nat.map_or(PENDING_ASPECT, |n| n[0] / n[1]);
        let dw = avail.min((content_h - ch).max(1.0) * aspect);
        let dh = dw / aspect;
        return Boxed {
            h: dh + ch,
            kind,
            rect: [p.indent + (avail - dw) / 2.0, 0.0, dw, dh],
            caption,
        };
    }
    let [dw, dh] = nat.map_or([avail, PLACEHOLDER_H], |n| {
        fit(n, avail, (content_h - 2.0 * WIDGET_PAD).max(1.0))
    });
    Boxed {
        h: dh + 2.0 * WIDGET_PAD,
        kind,
        rect: [p.indent + (avail - dw) / 2.0, WIDGET_PAD, dw, dh],
        caption: None,
    }
}

/// The width of the box that stands in for an inline formula that does not lay out, while it is edited.
fn stand_in(size: f32) -> f32 {
    2.0 * size
}

/// Gives each inline object's placeholder run its advance, so shaping wraps around it as it would around a word.
fn size_objects(p: &mut Para) {
    let k = p.size / BODY_SIZE;
    let width = |at: usize| {
        let w = p.objects.iter().find(|o| o.at == at).map_or(0.0, |o| {
            formula(&o.latex, false).map_or(stand_in(p.size), |f| f.size[0] * k)
        });
        (w * 4.0).round().clamp(4.0, f32::from(u16::MAX)) as u16
    };
    let (mut runs, mut at) = (Vec::with_capacity(p.runs.len()), 0);
    for &(len, st) in &p.runs {
        if st.obj == 0 {
            runs.push((len, st));
        } else {
            runs.extend((0..len).map(|c| {
                (
                    1,
                    Style {
                        obj: width(at + c),
                        ..st
                    },
                )
            }));
        }
        at += len;
    }
    p.runs = runs;
}

const MARKER_GAP: f32 = 6.0;
const CELL_PAD: [f32; 2] = [16.0, 12.5];
const BAR_W: f32 = 3.0;

fn blank(at: usize) -> ShapedLine {
    ShapedLine {
        text: at..at,
        width: 0.0,
        runs: Vec::new(),
        stops: vec![(at, 0.0)],
    }
}

fn shape_para(p: &Para, width: f32, shaper: &dyn Shaper) -> Vec<ShapedLine> {
    let mut lines = match p.role {
        Role::Break => Vec::new(),
        Role::Rule => vec![blank(0)],
        _ if p.text.is_empty() => vec![blank(0)],
        _ => shaper.shape(
            &p.text,
            &p.runs,
            p.size,
            p.line_h,
            (width - p.indent).max(1.0),
        ),
    };
    if p.role != Role::Break && lines.is_empty() {
        lines.push(blank(0));
    }
    lines
}

const LINK_ALPHA: f32 = 0.9;

pub fn x_at(stops: &[(usize, f32)], at: usize) -> f32 {
    let i = stops.partition_point(|s| s.0 <= at);
    i.checked_sub(1).map_or(0.0, |i| stops[i].1)
}

struct Grid {
    cols: usize,
    col_w: f32,
    text_w: f32,
    /// Per row, per column.
    shaped: Vec<Vec<Arc<Vec<ShapedLine>>>>,
    heights: Vec<f32>,
}

// ponytail: columns split the width equally and cells are plain text; the TS app's stored column ratios and inline marks in cells come later.
fn shape_grid(
    owner: &Para,
    t: &Table,
    width: f32,
    cache: &mut ShapeCache,
    shaper: &dyn Shaper,
) -> Grid {
    let cols = t.columns.len().max(1);
    let col_w = width / cols as f32;
    let text_w = (col_w - 2.0 * CELL_PAD[0]).max(1.0);
    let (mut shaped, mut heights) = (Vec::new(), Vec::new());
    for r in 0..t.row_count() {
        let row: Vec<_> = (0..cols)
            .map(|c| {
                let p = owner.part(
                    t.cell(r, c).unwrap_or_default(),
                    Style {
                        bold: r == 0,
                        ..Style::default()
                    },
                    BODY_SIZE,
                    LINE_H,
                );
                cache.shape(&p, CELL_PART + r * cols + c, text_w, shaper)
            })
            .collect();
        heights.push(
            row.iter().map(|l| l.len()).max().unwrap_or(1).max(1) as f32 * LINE_H
                + 2.0 * CELL_PAD[1],
        );
        shaped.push(row);
    }
    Grid {
        cols,
        col_w,
        text_w,
        shaped,
        heights,
    }
}

// ponytail: a gap goes before its paragraph, never inside it, so a paragraph is not split around the element; split lines at the offset if that matters.
/// A gap is one unbreakable item: it moves to the next page whole when it does not fit.
pub fn layout_gaps(
    nodes: &[Node],
    g: &Geometry,
    gaps: &[Gap],
    shaper: &dyn Shaper,
    cache: &mut ShapeCache,
) -> Laid {
    layout_gaps_with_spacing(nodes, g, gaps, shaper, cache, LineSpacing::Normal)
}

pub(super) fn layout_gaps_with_spacing(
    nodes: &[Node],
    g: &Geometry,
    gaps: &[Gap],
    shaper: &dyn Shaper,
    cache: &mut ShapeCache,
    spacing: LineSpacing,
) -> Laid {
    let mut paras = paras_with_spacing(nodes, spacing);
    let content_w = (g.width - 2.0 * g.margin).max(1.0);
    let content_h = (g.page_h - 2.0 * g.margin).max(1.0);
    cache.sweep();
    paras
        .iter_mut()
        .filter(|p| !p.objects.is_empty())
        .for_each(size_objects);
    let boxes: Vec<_> = paras
        .iter()
        .map(|p| {
            p.widget
                .as_ref()
                .map(|w| box_widget(p, w, content_w, content_h, shaper, cache))
        })
        .collect();
    let shaped: Vec<_> = paras
        .iter()
        .map(|p| {
            if matches!(p.role, Role::Table | Role::Widget) {
                Arc::default()
            } else {
                cache.shape(p, BODY_PART, (content_w - p.indent).max(1.0), shaper)
            }
        })
        .collect();
    let empty = Table::default();
    let table = |i: usize| match nodes.get(i).map(|n| &n.kind) {
        Some(Kind::Table(t)) => t,
        _ => &empty,
    };
    let grids: Vec<_> = paras
        .iter()
        .enumerate()
        .map(|(i, p)| {
            (p.role == Role::Table).then(|| shape_grid(p, table(i), content_w, cache, shaper))
        })
        .collect();
    let mut prev_bottom = 0.0f32;
    let mut order: Vec<(usize, usize)> = gaps
        .iter()
        .enumerate()
        .map(|(i, gap)| (gap.node.min(paras.len()), i))
        .collect();
    order.sort_unstable();
    let (mut items, mut para_item, mut gap_item) = (
        Vec::with_capacity(paras.len() + gaps.len()),
        Vec::with_capacity(paras.len()),
        vec![0; gaps.len()],
    );
    let mut next = order.iter().peekable();
    for (pi, (((p, lines), grid), boxed)) in paras
        .iter()
        .zip(&shaped)
        .zip(&grids)
        .zip(&boxes)
        .enumerate()
    {
        // A gap takes the margin its following paragraph would have had, so its top is where that paragraph started.
        while let Some(&(_, gi)) = next.next_if(|(at, _)| *at == pi) {
            gap_item[gi] = items.len();
            items.push(Item {
                gap: prev_bottom.max(p.top),
                lines: vec![gaps[gi].h.max(0.0)],
                keep_next: false,
                page_break: false,
            });
            prev_bottom = 0.0;
        }
        let gap = prev_bottom.max(p.top);
        if p.role != Role::Break {
            prev_bottom = p.bottom;
        }
        let mut heights = match (grid, boxed) {
            (Some(g), _) => g.heights.clone(),
            (_, Some(b)) => vec![b.h],
            _ => vec![p.line_h; lines.len()],
        };
        // In the lines, not the gap, so a code block's header and padding are never dropped at the top of a page.
        if p.role == Role::Code {
            heights[0] += CODE_HEAD;
            *heights.last_mut().unwrap_or(&mut 0.0) += CODE_PAD_Y;
        }
        para_item.push(items.len());
        items.push(Item {
            gap,
            lines: heights,
            keep_next: matches!(p.role, Role::Heading(_)),
            page_break: p.role == Role::Break,
        });
    }
    for &(_, gi) in next {
        gap_item[gi] = items.len();
        items.push(Item {
            gap: prev_bottom,
            lines: vec![gaps[gi].h.max(0.0)],
            keep_next: false,
            page_break: false,
        });
        prev_bottom = 0.0;
    }
    let mut flow = paginate(&items, content_h, !g.continuous);
    let y_of = |at: At| {
        if g.continuous {
            g.margin + at.y
        } else {
            at.page as f32 * (g.page_h + Page::GAP) + g.margin + at.y
        }
    };
    let gap_y: Vec<f32> = gap_item
        .iter()
        .map(|&i| flow.at[i].first().map_or(0.0, |a| y_of(*a)))
        .collect();
    let flow_at: Vec<Vec<At>> = para_item
        .iter()
        .map(|&i| std::mem::take(&mut flow.at[i]))
        .collect();
    let height = if g.continuous {
        g.page_h.max(flow.end + 2.0 * g.margin)
    } else {
        flow.pages as f32 * g.page_h + (flow.pages - 1) as f32 * Page::GAP
    };
    let (mut lines, mut decos, mut chips, mut cells, mut tboxes, mut objects) = (
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    for (pi, ((p, shaped), at)) in paras.iter().zip(&shaped).zip(&flow_at).enumerate() {
        if let (Role::Table, Some(grid)) = (p.role, &grids[pi]) {
            let (t, n) = (table(pi), pi);
            let x = g.margin;
            let mut tb = TableBox {
                node: n,
                x,
                w: content_w,
                cols: grid.cols,
                rows: Vec::new(),
            };
            for (r, at) in at.iter().enumerate() {
                let y = if g.continuous {
                    g.margin + at.y
                } else {
                    at.page as f32 * (g.page_h + Page::GAP) + g.margin + at.y
                };
                let band = if g.continuous {
                    (at.y / g.page_h) as u32
                } else {
                    at.page
                };
                let h = grid.heights[r];
                tb.rows.push((band, y, h));
                let line = |alpha, rect| Deco {
                    band,
                    rect,
                    alpha,
                    link: false,
                    tint: 0,
                    radius: 0.0,
                };
                if r == 0 {
                    decos.push(line(0.06, [x, y, content_w, h]));
                    decos.push(line(0.25, [x, y, content_w, 1.0]));
                }
                decos.push(line(
                    if r == 0 { 0.5 } else { 0.25 },
                    [x, y + h - 1.0, content_w, 1.0],
                ));
                for c in 0..=grid.cols {
                    decos.push(line(
                        0.25,
                        [x + (c as f32 * grid.col_w).min(content_w - 1.0), y, 1.0, h],
                    ));
                }
                for (c, shaped) in grid.shaped[r].iter().enumerate() {
                    let align = t.align.get(c).copied().unwrap_or_default();
                    let cell = CellRef {
                        node: n,
                        row: r,
                        col: c,
                    };
                    for (i, sl) in shaped.iter().enumerate() {
                        let spare = (grid.text_w - sl.width).max(0.0);
                        let dx = match align {
                            Align::Center => spare / 2.0,
                            Align::Right => spare,
                            _ => 0.0,
                        };
                        let pos = [
                            x + c as f32 * grid.col_w + CELL_PAD[0] + dx,
                            y + CELL_PAD[1] + i as f32 * LINE_H,
                        ];
                        let cell_text = t.cell(r, c).unwrap_or_default();
                        let runs = sl
                            .runs
                            .iter()
                            .map(|r| Run {
                                font: r.font,
                                size: BODY_SIZE,
                                style: r.style,
                                text: cell_text[r.text.clone()].to_owned(),
                                glyphs: r.glyphs.clone(),
                            })
                            .collect();
                        let line = Line {
                            band,
                            pos,
                            h: LINE_H,
                            span: sl.text.clone(),
                            runs,
                            para: pi,
                            stops: sl.stops.clone(),
                        };
                        cells.push(CellLine { cell, line });
                    }
                }
            }
            tboxes.push(tb);
            continue;
        }
        if let (Some(bx), Some(at)) = (&boxes[pi], at.first()) {
            let y = if g.continuous {
                g.margin + at.y
            } else {
                at.page as f32 * (g.page_h + Page::GAP) + g.margin + at.y
            };
            let band = if g.continuous {
                (at.y / g.page_h) as u32
            } else {
                at.page
            };
            let mut runs = Vec::new();
            let caption_text = match &p.widget {
                Some(Widget::Figure { caption, .. }) => caption.as_str(),
                _ => "",
            };
            for (i, sl) in bx.caption.iter().flat_map(|c| c.iter()).enumerate() {
                let (dx, dy) = (
                    (content_w - p.indent - sl.width) / 2.0,
                    bx.h - bx
                        .caption
                        .as_ref()
                        .map_or(0.0, |c| c.len() as f32 * CAPTION_LH)
                        + i as f32 * CAPTION_LH,
                );
                for r in &sl.runs {
                    let glyphs = r
                        .glyphs
                        .iter()
                        .map(|g| Glyph {
                            id: g.id,
                            pos: [g.pos[0] + dx, g.pos[1] + dy],
                        })
                        .collect();
                    let text = caption_text
                        .get(r.text.clone())
                        .unwrap_or_default()
                        .to_owned();
                    runs.push(Run {
                        font: r.font,
                        size: CAPTION_SIZE,
                        style: r.style,
                        text,
                        glyphs,
                    });
                }
            }
            let rect = [
                g.margin + bx.rect[0],
                y + bx.rect[1],
                bx.rect[2],
                bx.rect[3],
            ];
            objects.push(Object {
                band,
                rect,
                kind: bx.kind.clone(),
                id: p.id,
                node: pi,
                at: None,
            });
            lines.push(Line {
                band,
                pos: [g.margin + p.indent, y],
                h: bx.h,
                span: 0..0,
                runs,
                para: pi,
                stops: vec![(0, 0.0)],
            });
            continue;
        }
        let marker = p.marker.as_ref().and_then(|m| {
            let mut l = shaper.shape(
                m,
                &[(m.len(), Style::default())],
                p.size,
                p.line_h,
                f32::MAX / 4.0,
            );
            (!l.is_empty()).then(|| l.swap_remove(0))
        });
        let mut code_bg: Option<usize> = None;
        for (i, (sl, at)) in shaped.iter().zip(at).enumerate() {
            let y = if g.continuous {
                g.margin + at.y
            } else {
                at.page as f32 * (g.page_h + Page::GAP) + g.margin + at.y
            };
            let band = if g.continuous {
                (at.y / g.page_h) as u32
            } else {
                at.page
            };
            let y = if p.role == Role::Code && i == 0 {
                y + CODE_HEAD
            } else {
                y
            };
            let x = g.margin + p.indent;
            let mut runs: Vec<Run> = sl
                .runs
                .iter()
                .map(|r| Run {
                    font: r.font,
                    size: p.size,
                    style: r.style,
                    text: p.text[r.text.clone()].to_owned(),
                    glyphs: r.glyphs.clone(),
                })
                .collect();
            for r in &sl.runs {
                let (a, b) = (x_at(&sl.stops, r.text.start), x_at(&sl.stops, r.text.end));
                let base = r.glyphs.first().map_or(p.line_h * 0.8, |g| g.pos[1]);
                let t = (p.size / 16.0).max(1.0);
                if r.style.strike {
                    decos.push(Deco {
                        band,
                        rect: [x + a, y + base - p.size * 0.3, b - a, t],
                        alpha: 1.0,
                        link: false,
                        tint: 0,
                        radius: 0.0,
                    });
                }
                if r.style.underline {
                    decos.push(Deco {
                        band,
                        rect: [x + a, y + base + p.size * 0.12, b - a, t],
                        alpha: 1.0,
                        link: false,
                        tint: 0,
                        radius: 0.0,
                    });
                }
                if r.style.link {
                    decos.push(Deco {
                        band,
                        rect: [x + a, y + base + p.size * 0.12, b - a, t],
                        alpha: LINK_ALPHA,
                        link: true,
                        tint: 0,
                        radius: 0.0,
                    });
                }
            }
            if let (0, Some(m)) = (i, &marker) {
                let dx = -(m.width + MARKER_GAP);
                for r in &m.runs {
                    let glyphs = r
                        .glyphs
                        .iter()
                        .map(|g| Glyph {
                            id: g.id,
                            pos: [g.pos[0] + dx, g.pos[1]],
                        })
                        .collect();
                    let text = p
                        .marker
                        .as_deref()
                        .and_then(|t| t.get(r.text.clone()))
                        .unwrap_or_default()
                        .to_owned();
                    runs.push(Run {
                        font: r.font,
                        size: p.size,
                        style: r.style,
                        text,
                        glyphs,
                    });
                }
            }
            if let Some(kind) = p.callout {
                let (left, tint) = (x - INDENT + 4.0, CALLOUT_TINT + kind);
                decos.push(Deco {
                    band,
                    rect: [left, y, content_w + g.margin - left, p.line_h],
                    alpha: 0.1,
                    link: false,
                    tint,
                    radius: 0.0,
                });
                decos.push(Deco {
                    band,
                    rect: [left, y, BAR_W, p.line_h],
                    alpha: 0.7,
                    link: false,
                    tint,
                    radius: 0.0,
                });
            } else if p.quote > 0 {
                decos.push(Deco {
                    band,
                    rect: [x - INDENT + 4.0, y, BAR_W, p.line_h],
                    alpha: 0.35,
                    link: false,
                    tint: 0,
                    radius: 0.0,
                });
            }
            if p.role == Role::Code {
                // One rounded box per page the block is on.
                let top = if i == 0 { y - CODE_HEAD } else { y };
                let bottom = y
                    + p.line_h
                    + if i + 1 == shaped.len() {
                        CODE_PAD_Y
                    } else {
                        0.0
                    };
                let deco = if let Some(k) = code_bg.filter(|&k| decos[k].band == band) {
                    decos[k].rect[3] = bottom - decos[k].rect[1];
                    k
                } else {
                    let k = decos.len();
                    decos.push(Deco {
                        band,
                        rect: [g.margin, top, content_w, bottom - top],
                        alpha: 1.0,
                        link: false,
                        tint: CODE_BG,
                        radius: FRAME_RADIUS,
                    });
                    code_bg = Some(k);
                    k
                };
                if i == 0 {
                    let head = y - CODE_HEAD;
                    decos.push(Deco {
                        band,
                        rect: [g.margin, head + LABEL_H, content_w, 1.0],
                        alpha: 0.09,
                        link: false,
                        tint: 0,
                        radius: 0.0,
                    });
                    let label: String = highlight::label(p.lang.as_deref().unwrap_or(""))
                        .chars()
                        .take(CHIP_CHARS)
                        .collect();
                    let mut l = shaper.shape(
                        &label,
                        &[(
                            label.len(),
                            Style {
                                mono: true,
                                tint: highlight::COMMENT,
                                ..Style::default()
                            },
                        )],
                        LABEL_SIZE,
                        LABEL_H,
                        f32::MAX / 4.0,
                    );
                    if !l.is_empty() {
                        let rect = [
                            g.margin + LABEL_X - CHIP_PAD,
                            head + (LABEL_H - CHIP_H) / 2.0,
                            l[0].width + 2.0 * CHIP_PAD + CHEVRON_W,
                            CHIP_H,
                        ];
                        chips.push(Chip {
                            para: pi,
                            band,
                            rect,
                            deco,
                        });
                        let (dx, dy) = (g.margin + LABEL_X - x, head - y);
                        for r in l.swap_remove(0).runs {
                            let glyphs = r
                                .glyphs
                                .iter()
                                .map(|g| Glyph {
                                    id: g.id,
                                    pos: [g.pos[0] + dx, g.pos[1] + dy],
                                })
                                .collect();
                            let text = label.get(r.text.clone()).unwrap_or_default().to_owned();
                            runs.push(Run {
                                font: r.font,
                                size: LABEL_SIZE,
                                style: r.style,
                                text,
                                glyphs,
                            });
                        }
                    }
                }
            }
            // ponytail: line height does not grow for a tall inline formula, so a fraction overlaps its neighbours.
            for o in p
                .objects
                .iter()
                .filter(|o| sl.text.start <= o.at && o.at < sl.text.end)
            {
                let k = p.size / BODY_SIZE;
                let base = sl
                    .runs
                    .iter()
                    .find_map(|r| r.glyphs.first())
                    .map_or(p.line_h * 0.8, |g| g.pos[1]);
                let left = x + x_at(&sl.stops, o.at);
                let (rect, kind) = match formula(&o.latex, false) {
                    Some(f) => (
                        [left, y + base - f.ascent * k, f.size[0] * k, f.size[1] * k],
                        ObjKind::Math {
                            src: o.latex.clone(),
                            display: false,
                        },
                    ),
                    None => (
                        [left, y + 2.0, stand_in(p.size), p.line_h - 4.0],
                        ObjKind::Missing,
                    ),
                };
                objects.push(Object {
                    band,
                    rect,
                    kind,
                    id: p.id,
                    node: pi,
                    at: Some(o.at),
                });
            }
            if p.role == Role::Rule {
                decos.push(Deco {
                    band,
                    rect: [x, y, content_w - p.indent, 1.0],
                    alpha: 0.4,
                    link: false,
                    tint: 0,
                    radius: 0.0,
                });
            }
            lines.push(Line {
                band,
                pos: [x, y],
                h: p.line_h,
                span: sl.text.clone(),
                runs,
                para: pi,
                stops: sl.stops.clone(),
            });
        }
    }
    let n = lines.last().map_or(1, |l| l.band as usize + 1);
    let mut bands = vec![0..0; n];
    for (i, l) in lines.iter().enumerate() {
        let b = &mut bands[l.band as usize];
        *b = if b.start == b.end {
            i..i + 1
        } else {
            b.start..i + 1
        };
    }
    Laid {
        paras,
        lines,
        cells,
        tables: tboxes,
        decos,
        chips,
        objects,
        numbers: Vec::new(),
        bands,
        pages: flow.pages,
        width: g.width,
        height,
        gaps: gap_y,
    }
}

const NUMBER_SIZE: f32 = 12.0;

/// Adds the centred page number to each sheet's bottom margin (vertical layout only).
pub fn number_pages(laid: &mut Laid, g: &Geometry, shaper: &dyn Shaper) {
    if g.continuous {
        return;
    }
    laid.numbers = (0..laid.pages)
        .filter_map(|band| {
            let text = (band + 1).to_string();
            let mut l = shaper.shape(
                &text,
                &[(text.len(), Style::default())],
                NUMBER_SIZE,
                LINE_H,
                f32::MAX / 4.0,
            );
            let sl = (!l.is_empty()).then(|| l.swap_remove(0))?;
            let base = sl
                .runs
                .first()
                .and_then(|r| r.glyphs.first())
                .map_or(LINE_H * 0.8, |g| g.pos[1]);
            let top = band as f32 * (g.page_h + Page::GAP) + g.page_h - g.margin / 2.0 - base;
            let runs = sl
                .runs
                .iter()
                .map(|r| Run {
                    font: r.font,
                    size: NUMBER_SIZE,
                    style: r.style,
                    text: text[r.text.clone()].to_owned(),
                    glyphs: r.glyphs.clone(),
                })
                .collect();
            Some(Line {
                band,
                pos: [(g.width - sl.width) / 2.0, top],
                h: LINE_H,
                span: 0..0,
                runs,
                para: 0,
                stops: Vec::new(),
            })
        })
        .collect();
}
