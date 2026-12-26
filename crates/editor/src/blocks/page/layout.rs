use std::{collections::HashMap, ops::Range, sync::Arc};

use myelin_core::{
    block::{Id, LineSpacing, Page},
    code::canonicalize,
    node::{Kind, Node, NodeData, Numbering, OBJECT},
    table::{Align, CellData, Table},
};

use super::{
    highlight,
    input::MIN_COLUMN_RATIO,
    paginate::{At, Item, paginate},
    para::{
        BODY_SIZE, CALLOUT_TINT, CODE_BG, INDENT, LINE_H, Para, Role, Style, Widget, para,
        paras_with_spacing, spaced,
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
    /// A run's own colour, as `Style::color`; it wins over `tint`.
    pub color: u16,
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
    /// False while a figure's shape is still unknown.
    pub sized: bool,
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

/// A table cell by the table's node index, row and column position; for a merged cell, its first.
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
    /// Left edge of each column and the table's right edge, from `x`.
    pub edges: Vec<f32>,
    pub rows: Vec<(u32, f32, f32)>,
    /// Merged cells as (row, column, columns, rows).
    pub merged: Vec<[usize; 4]>,
}

impl TableBox {
    pub fn cols(&self) -> usize {
        self.edges.len() - 1
    }

    /// The column under frame x, clamped to the table.
    pub fn col_at(&self, x: f32) -> usize {
        self.edges[1..self.cols()].partition_point(|e| self.x + e <= x)
    }

    /// The cell covering a grid position and its columns and rows.
    pub fn cover(&self, row: usize, col: usize) -> [usize; 4] {
        self.merged
            .iter()
            .copied()
            .find(|&[r, c, w, h]| (r..r + h).contains(&row) && (c..c + w).contains(&col))
            .unwrap_or([row, col, 1, 1])
    }

    /// A cell's box.
    pub fn cell_box(&self, row: usize, col: usize) -> Option<(u32, [f32; 4])> {
        let [r, c, w, h] = self.cover(row, col);
        let (top, last) = (self.rows.get(r)?, self.rows.get(r + h - 1)?);
        let rect = [
            self.x + self.edges.get(c)?,
            top.1,
            self.edges.get(c + w)? - self.edges[c],
            last.1 + last.2 - top.1,
        ];
        Some((top.0, rect))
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
    /// The line's height: `line_h`, more when a run is larger than the block.
    pub h: f32,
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
    sized: bool,
}

fn lines_height(lines: &[ShapedLine]) -> f32 {
    lines.iter().map(|l| l.h).sum()
}

/// The caption's own paragraph, at the caption's size under the figure's id.
fn caption_of(p: &Para, caption: &Para, shaper: &dyn Shaper) -> Para {
    let mut c = caption.clone();
    (c.id, c.rev, c.size, c.line_h) = (p.id, p.rev, CAPTION_SIZE, CAPTION_LH);
    size_objects(&mut c, shaper);
    c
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
            sized: false,
        };
    }
    let nat = match measured {
        Measure::Size(s) => Some(s),
        _ => None,
    };
    if let Widget::Figure {
        width,
        aspect,
        caption,
        ..
    } = w
    {
        let caption = (!caption.text.is_empty())
            .then(|| cache.shape(&caption_of(p, caption, shaper), CAPTION_PART, avail, shaper));
        let ch = caption
            .as_ref()
            .map_or(0.0, |c| lines_height(c) + CAPTION_GAP);
        let sized = nat.is_some() || aspect.is_some();
        let aspect = nat.map_or(aspect.unwrap_or(PENDING_ASPECT), |n| n[0] / n[1]);
        let dw = (avail * width).min((content_h - ch).max(1.0) * aspect);
        let dh = dw / aspect;
        return Boxed {
            h: dh + ch,
            kind,
            rect: [p.indent + (avail - dw) / 2.0, 0.0, dw, dh],
            caption,
            sized,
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
        sized: true,
    }
}

/// The width of the box that stands in for an inline formula that does not lay out, while it is edited.
fn stand_in(size: f32) -> f32 {
    2.0 * size
}

/// Gives each inline object's placeholder run its advance, so shaping wraps around it as it would around a word.
fn size_objects(p: &mut Para, shaper: &dyn Shaper) {
    if p.objects.is_empty() && p.labels.is_empty() {
        return;
    }
    let k = p.size / BODY_SIZE;
    let width = |at: usize| {
        let formula = p
            .objects
            .iter()
            .find(|o| o.at == at)
            .map(|o| formula(&o.latex, false).map_or(stand_in(p.size), |f| f.size[0] * k));
        let w = formula.unwrap_or_else(|| {
            let label = p.labels.iter().find(|l| l.0 == at);
            label.map_or(0.0, |l| {
                shape_label(p, &l.1, label_style(p, at), shaper).map_or(0.0, |l| l.width)
            })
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

fn label_style(p: &Para, at: usize) -> Style {
    let mut end = 0;
    let run = p.runs.iter().find(|r| {
        end += r.0;
        at < end
    });
    Style {
        obj: 0,
        ..run.map_or_else(Style::default, |r| r.1)
    }
}

fn shape_label(p: &Para, label: &str, style: Style, shaper: &dyn Shaper) -> Option<ShapedLine> {
    let runs = [(label.len(), style)];
    let lines = shaper.shape(label, &runs, p.size, p.line_h, f32::MAX / 4.0);
    lines.into_iter().next()
}

/// The glyph runs of one shaped line of `p`, mentions and note links drawn over their placeholders.
fn line_runs(p: &Para, sl: &ShapedLine, shaper: &dyn Shaper) -> Vec<Run> {
    let size = |s: Style| s.px().unwrap_or(p.size);
    let mut runs: Vec<Run> = sl
        .runs
        .iter()
        .map(|r| Run {
            font: r.font,
            size: size(r.style),
            style: r.style,
            text: p.text[r.text.clone()].to_owned(),
            glyphs: r.glyphs.clone(),
        })
        .collect();
    for (at, label) in &p.labels {
        if !(sl.text.start..sl.text.end).contains(at) {
            continue;
        }
        let Some(shaped) = shape_label(p, label, label_style(p, *at), shaper) else {
            continue;
        };
        let dx = x_at(&sl.stops, *at);
        runs.extend(shaped.runs.iter().map(|r| {
            let glyphs = r.glyphs.iter().map(|g| Glyph {
                id: g.id,
                pos: [g.pos[0] + dx, g.pos[1]],
            });
            Run {
                font: r.font,
                size: size(r.style),
                style: r.style,
                text: label.get(r.text.clone()).unwrap_or_default().to_owned(),
                glyphs: glyphs.collect(),
            }
        }));
    }
    runs
}

const MARKER_GAP: f32 = 6.0;
pub(super) const CELL_PAD: [f32; 2] = [16.0, 12.5];
const RUN_ROOM: f32 = 24.0;

/// Width a cell's runnable code leaves free for its run button.
fn run_room(p: &Para) -> f32 {
    let runnable = p.lang.as_deref().and_then(canonicalize).is_some();
    if runnable { RUN_ROOM } else { 0.0 }
}
const BAR_W: f32 = 3.0;

fn blank(at: usize) -> ShapedLine {
    ShapedLine {
        text: at..at,
        width: 0.0,
        h: 0.0,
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
        .iter_mut()
        .filter(|l| l.h <= 0.0)
        .for_each(|l| l.h = p.line_h);
    lines
}

const LINK_ALPHA: f32 = 0.9;

pub fn x_at(stops: &[(usize, f32)], at: usize) -> f32 {
    let i = stops.partition_point(|s| s.0 <= at);
    i.checked_sub(1).map_or(0.0, |i| stops[i].1)
}

/// One text block of a cell.
struct CellBlock {
    /// Offset of the block in the cell's text.
    at: usize,
    para: Para,
    lines: Arc<Vec<ShapedLine>>,
    marker: Option<ShapedLine>,
    /// A display formula or diagram, drawn in place of its source.
    picture: Option<Box<Picture>>,
}

struct Picture {
    boxed: Boxed,
    id: Id,
    source: usize,
}

struct GridCell {
    row: usize,
    col: usize,
    header: bool,
    blocks: Range<usize>,
}

struct Grid {
    edges: Vec<f32>,
    /// Uncovered cells in reading order.
    cells: Vec<GridCell>,
    blocks: Vec<CellBlock>,
    heights: Vec<f32>,
}

/// Rows a page break may not separate, because a merged cell spans them.
fn row_groups(t: &Table) -> Vec<Range<usize>> {
    let (mut out, mut start, mut end) = (Vec::new(), 0, 0);
    let mut spans = t.cells.iter().filter(|d| d.span[1] > 1).peekable();
    for row in 0..t.row_count() {
        while let Some(d) = spans.next_if(|d| d.row <= row) {
            end = end.max(d.row + d.span[1] - 1);
        }
        if row >= end {
            out.push(start..row + 1);
            start = row + 1;
        }
    }
    out
}

/// `edges` from the first row's stored widths, which set the table's width when every column has one.
/// Columns without one share what is left. Widths too large for the page shrink to fit it.
fn px_edges(t: &Table, cols: usize, width: f32) -> Vec<f32> {
    let known: f64 = (0..cols).filter_map(|c| t.width(0, c)).map(f64::from).sum();
    let unset = (0..cols).filter(|&c| t.width(0, c).is_none()).count() as f64;
    let width = f64::from(width);
    let floor = (width * MIN_COLUMN_RATIO).min(width / cols as f64);
    let scale = ((width - floor * unset) / known).min(1.0);
    let share = (width - known * scale) / unset.max(1.0);
    let mut at = 0.0;
    std::iter::once(0.0)
        .chain((0..cols).map(|c| {
            at += t.width(0, c).map_or(share, |w| f64::from(w) * scale);
            at as f32
        }))
        .collect()
}

/// Left edge of each column and the right edge of the last.
fn edges(t: &Table, width: f32) -> Vec<f32> {
    let cols = t.columns.len().max(1);
    let total: f64 = t.ratios.iter().sum();
    if t.ratios.len() != cols || total <= 0.0 {
        if t.widths.first().is_some_and(|w| w.0 == 0) {
            return px_edges(t, cols, width);
        }
        return (0..=cols)
            .map(|c| c as f32 * (width / cols as f32))
            .collect();
    }
    let mut at = 0.0;
    std::iter::once(0.0)
        .chain(t.ratios.iter().map(|r| {
            at += r / total;
            at as f32 * width
        }))
        .collect()
}

/// A block of a cell that is more than plain text, styled as the same block on the page.
fn block_para(
    owner: &Para,
    d: NodeData,
    number: u32,
    spacing: LineSpacing,
    header: bool,
    shaper: &dyn Shaper,
) -> Para {
    let node = Node {
        id: owner.id,
        rev: owner.rev,
        kind: d.kind,
        text: d.text,
        marks: d.marks,
        objects: d.objects,
        inline: d.inline,
        style: Vec::new(),
    };
    let mut p = para(&node, number);
    p.line_h *= spaced(p.role, spacing);
    if header {
        p.runs.iter_mut().for_each(|r| r.1.bold = true);
    }
    size_objects(&mut p, shaper);
    p
}

fn shape_grid(
    owner: &Para,
    t: &Table,
    width: f32,
    spacing: LineSpacing,
    content_h: f32,
    cache: &mut ShapeCache,
    shaper: &dyn Shaper,
) -> Grid {
    let cols = t.columns.len().max(1);
    let edges = edges(t, width);
    let (mut cells, mut blocks) = (
        Vec::with_capacity(t.row_count() * cols),
        Vec::with_capacity(t.row_count() * cols),
    );
    let mut heights = vec![LINE_H + 2.0 * CELL_PAD[1]; t.row_count()];
    let merged = t.has_spans();
    let mut tall = Vec::new();
    for row in 0..t.row_count() {
        let mut filled: f32 = 0.0;
        for col in 0..cols {
            if merged && t.anchor(row, col) != (row, col) {
                continue;
            }
            let data = t.data(row, col);
            let header = t.is_header(row, col);
            let span = data.map_or([1, 1], |d| d.span);
            let inner = (edges[col + span[0]] - edges[col] - 2.0 * CELL_PAD[0]).max(1.0);
            let first = blocks.len();
            let mut height = 0.0;
            let mut push = |at: usize, source: usize, mut para: Para| {
                let picture = para.widget.take().map(|w| {
                    // Each diagram keeps its last picture under an id of its own, not the table's.
                    let place =
                        (row as u128) << 64 | (col as u128) << 32 | blocks.len() as u128;
                    let own = u128::from_be_bytes(*para.id.as_bytes()) ^ (place + 1);
                    para.id = Id::from_u128(own.max(1));
                    Box::new(Picture {
                        boxed: box_widget(&para, &w, inner, content_h, shaper, cache),
                        id: para.id,
                        source,
                    })
                });
                let lines = match &picture {
                    Some(picture) => {
                        height += picture.boxed.h;
                        Arc::default()
                    }
                    None => {
                        let part = CELL_PART + blocks.len();
                        let width = inner - para.indent - run_room(&para);
                        cache.shape(&para, part, width.max(1.0), shaper)
                    }
                };
                height += lines_height(&lines);
                let marker = para.marker.as_ref().and_then(|m| {
                    shaper
                        .shape(
                            m,
                            &[(m.len(), Style::default())],
                            para.size,
                            para.line_h,
                            f32::MAX / 4.0,
                        )
                        .into_iter()
                        .next()
                });
                blocks.push(CellBlock {
                    at,
                    para,
                    lines,
                    marker,
                    picture,
                });
            };
            if data.is_none() {
                let mut p = owner.part(
                    t.cell(row, col).unwrap_or_default(),
                    Style {
                        bold: header,
                        ..Style::default()
                    },
                    BODY_SIZE,
                    LINE_H * spaced(Role::Body, spacing),
                );
                if p.text.contains(OBJECT) {
                    p.text = p.text.replace(OBJECT, " ");
                }
                push(0, p.text.len(), p);
            } else {
                let own = data.and_then(|d| d.spacing).unwrap_or(spacing);
                let (mut at, mut numbers) = (0, Numbering::default());
                for d in t.blocks(row, col) {
                    let len = d.text.len();
                    let number = numbers.step(&d.kind);
                    push(at, len, block_para(owner, d, number, own, header, shaper));
                    at += len + 1;
                }
            }
            let height = height + 2.0 * CELL_PAD[1];
            if span[1] == 1 {
                filled = filled.max(height);
            } else {
                tall.push((row, span[1], height));
            }
            cells.push(GridCell {
                row,
                col,
                header,
                blocks: first..blocks.len(),
            });
        }
        if filled > 0.0 {
            heights[row] = filled;
        }
    }
    for (row, rows, need) in tall {
        let end = (row + rows).min(heights.len());
        let spare: f32 = heights[row..end].iter().sum();
        heights[end - 1] += (need - spare).max(0.0);
    }
    Grid {
        edges,
        cells,
        blocks,
        heights,
    }
}

/// Strike, underline and link lines of one shaped line whose text starts at `x`.
pub(crate) fn text_decos(
    decos: &mut Vec<Deco>,
    sl: &ShapedLine,
    band: u32,
    [x, y]: [f32; 2],
    size: f32,
    line_h: f32,
) {
    for r in &sl.runs {
        let (a, b) = (x_at(&sl.stops, r.text.start), x_at(&sl.stops, r.text.end));
        let base = r.glyphs.first().map_or(line_h * 0.8, |g| g.pos[1]);
        let size = r.style.px().unwrap_or(size);
        let t = (size / 16.0).max(1.0);
        let mut push = |dy: f32, alpha, link| {
            decos.push(Deco {
                band,
                rect: [x + a, y + base + dy, b - a, t],
                alpha,
                link,
                tint: 0,
                color: r.style.color,
                radius: 0.0,
            })
        };
        if r.style.strike {
            push(-size * 0.3, 1.0, false);
        }
        if r.style.underline {
            push(size * 0.12, 1.0, false);
        }
        if r.style.link {
            push(size * 0.12, LINK_ALPHA, true);
        }
    }
}

/// The inline formulas of one shaped line, `offset` bytes into the node's or cell's text.
fn inline_math(
    objects: &mut Vec<Object>,
    p: &Para,
    sl: &ShapedLine,
    (band, node, offset): (u32, usize, usize),
    [x, y]: [f32; 2],
) {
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
            node,
            at: Some(offset + o.at),
            sized: true,
        });
    }
}

/// The marker's runs hung left of the text.
fn marker_runs<'a>(p: &'a Para, m: &'a ShapedLine) -> impl Iterator<Item = Run> + 'a {
    let dx = -(m.width + MARKER_GAP);
    m.runs.iter().map(move |r| Run {
        font: r.font,
        size: p.size,
        style: r.style,
        text: p
            .marker
            .as_deref()
            .and_then(|t| t.get(r.text.clone()))
            .unwrap_or_default()
            .to_owned(),
        glyphs: r
            .glyphs
            .iter()
            .map(|g| Glyph {
                id: g.id,
                pos: [g.pos[0] + dx, g.pos[1]],
            })
            .collect(),
    })
}

/// Borders, header fills and text of one table whose rows are placed.
fn emit_table(
    grid: &Grid,
    t: &Table,
    tb: &TableBox,
    node: usize,
    shaper: &dyn Shaper,
    (lines, decos, objects): (&mut Vec<CellLine>, &mut Vec<Deco>, &mut Vec<Object>),
) {
    let (x, w) = (tb.x, tb.w);
    let line = |band, alpha, rect| Deco {
        band,
        rect,
        alpha,
        link: false,
        tint: 0,
        color: 0,
        radius: 0.0,
    };
    let full_header = |r: usize| (0..tb.cols()).all(|c| t.is_header(r, c));
    for (r, &(band, y, h)) in tb.rows.iter().enumerate() {
        let header = full_header(r);
        if header {
            decos.push(line(band, 0.06, [x, y, w, h]));
        }
        if r == 0 {
            decos.push(line(band, 0.25, [x, y, w, 1.0]));
        }
        if tb.merged.is_empty() {
            decos.push(line(
                band,
                if header { 0.5 } else { 0.25 },
                [x, y + h - 1.0, w, 1.0],
            ));
            for e in &tb.edges {
                decos.push(line(band, 0.25, [x + e.min(w - 1.0), y, 1.0, h]));
            }
        } else {
            decos.push(line(band, 0.25, [x, y, 1.0, h]));
        }
    }
    for cell in &grid.cells {
        let Some((band, [cx, cy, cw, ch])) = tb.cell_box(cell.row, cell.col) else {
            continue;
        };
        if cell.header && !full_header(cell.row) {
            decos.push(line(band, 0.06, [cx, cy, cw, ch]));
        }
        if !tb.merged.is_empty() {
            decos.push(line(band, 0.25, [cx, cy + ch - 1.0, cw, 1.0]));
            decos.push(line(band, 0.25, [(cx + cw).min(x + w - 1.0), cy, 1.0, ch]));
        }
        let align = t.align.get(cell.col).copied().unwrap_or_default();
        let mut y = cy + CELL_PAD[1];
        for block in &grid.blocks[cell.blocks.clone()] {
            let p = &block.para;
            let left = cx + CELL_PAD[0] + p.indent;
            let text_w = (cw - 2.0 * CELL_PAD[0] - p.indent - run_room(p)).max(1.0);
            let cell = CellRef {
                node,
                row: cell.row,
                col: cell.col,
            };
            if let Some(Picture { boxed, id, source }) = block.picture.as_deref() {
                let [bx, by, bw, bh] = boxed.rect;
                let inner = cx + CELL_PAD[0];
                objects.push(Object {
                    band,
                    rect: [inner + bx, y + by, bw, bh],
                    kind: boxed.kind.clone(),
                    id: *id,
                    node,
                    at: None,
                    sized: boxed.sized,
                });
                // A line without glyphs, so the caret, clicks and highlights have somewhere to be.
                lines.push(CellLine {
                    cell,
                    line: Line {
                        band,
                        pos: [left, y],
                        h: boxed.h,
                        span: block.at..block.at + source,
                        runs: Vec::new(),
                        para: node,
                        stops: vec![(block.at, 0.0), (block.at + source, text_w)],
                    },
                });
                y += boxed.h;
            }
            for (i, sl) in block.lines.iter().enumerate() {
                let spare = (text_w - sl.width).max(0.0);
                let dx = match align {
                    Align::Center => spare / 2.0,
                    Align::Right => spare,
                    _ => 0.0,
                };
                let pos = [left + dx, y];
                let mut runs = line_runs(p, sl, shaper);
                text_decos(decos, sl, band, pos, p.size, sl.h);
                inline_math(objects, p, sl, (band, node, block.at), pos);
                if let (0, Some(m)) = (i, &block.marker) {
                    runs.extend(marker_runs(p, m));
                }
                if p.quote > 0 {
                    decos.push(line(band, 0.35, [left - INDENT + 4.0, y, BAR_W, sl.h]));
                }
                let stops = sl.stops.iter().map(|s| (s.0 + block.at, s.1)).collect();
                lines.push(CellLine {
                    cell,
                    line: Line {
                        band,
                        pos,
                        h: sl.h,
                        span: sl.text.start + block.at..sl.text.end + block.at,
                        runs,
                        para: node,
                        stops,
                    },
                });
                y += sl.h;
            }
        }
    }
}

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
    paras.iter_mut().for_each(|p| size_objects(p, shaper));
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
            (p.role == Role::Table)
                .then(|| shape_grid(p, table(i), content_w, spacing, content_h, cache, shaper))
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
            (Some(g), _) => row_groups(table(pi))
                .into_iter()
                .map(|rows| g.heights[rows].iter().sum())
                .collect(),
            (_, Some(b)) => vec![b.h],
            _ => lines.iter().map(|l| l.h).collect(),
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
    let mut flow_at: Vec<Vec<At>> = para_item
        .iter()
        .map(|&i| std::mem::take(&mut flow.at[i]))
        .collect();
    for (pi, grid) in grids.iter().enumerate() {
        let Some(grid) = grid else { continue };
        let placed = std::mem::take(&mut flow_at[pi]);
        for (rows, at) in row_groups(table(pi)).into_iter().zip(placed) {
            let mut y = at.y;
            for h in &grid.heights[rows] {
                flow_at[pi].push(At { page: at.page, y });
                y += h;
            }
        }
    }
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
            let t = table(pi);
            let merged = |d: &&CellData| d.span != [1, 1];
            let mut tb = TableBox {
                node: pi,
                x: g.margin,
                w: grid.edges[grid.edges.len() - 1],
                edges: grid.edges.clone(),
                rows: Vec::with_capacity(at.len()),
                merged: t
                    .cells
                    .iter()
                    .filter(merged)
                    .map(|d| [d.row, d.column, d.span[0], d.span[1]])
                    .collect(),
            };
            for (r, at) in at.iter().enumerate() {
                let y = y_of(*at);
                let band = if g.continuous {
                    (at.y / g.page_h) as u32
                } else {
                    at.page
                };
                tb.rows.push((band, y, grid.heights[r]));
            }
            let out = (&mut cells, &mut decos, &mut objects);
            emit_table(grid, t, &tb, pi, shaper, out);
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
            if let (Some(Widget::Figure { caption, .. }), Some(shaped)) =
                (&p.widget, &bx.caption)
            {
                let caption = caption_of(p, caption, shaper);
                let mut dy = bx.h - lines_height(shaped);
                for sl in shaped.iter() {
                    let dx = (content_w - p.indent - sl.width) / 2.0;
                    let origin = [g.margin + p.indent + dx, y + dy];
                    text_decos(&mut decos, sl, band, origin, CAPTION_SIZE, sl.h);
                    inline_math(&mut objects, &caption, sl, (band, pi, 0), origin);
                    for mut run in line_runs(&caption, sl, shaper) {
                        for gl in &mut run.glyphs {
                            gl.pos = [gl.pos[0] + dx, gl.pos[1] + dy];
                        }
                        runs.push(run);
                    }
                    dy += sl.h;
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
                sized: bx.sized,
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
            let mut runs = line_runs(p, sl, shaper);
            text_decos(&mut decos, sl, band, [x, y], p.size, sl.h);
            if let (0, Some(m)) = (i, &marker) {
                runs.extend(marker_runs(p, m));
            }
            if let Some(kind) = p.callout {
                let (left, tint) = (x - INDENT + 4.0, CALLOUT_TINT + kind);
                decos.push(Deco {
                    band,
                    rect: [left, y, content_w + g.margin - left, sl.h],
                    alpha: 0.1,
                    link: false,
                    tint,
                    color: 0,
                    radius: 0.0,
                });
                decos.push(Deco {
                    band,
                    rect: [left, y, BAR_W, sl.h],
                    alpha: 0.7,
                    link: false,
                    tint,
                    color: 0,
                    radius: 0.0,
                });
            } else if p.quote > 0 {
                decos.push(Deco {
                    band,
                    rect: [x - INDENT + 4.0, y, BAR_W, sl.h],
                    alpha: 0.35,
                    link: false,
                    tint: 0,
                    color: 0,
                    radius: 0.0,
                });
            }
            if p.role == Role::Code {
                // One rounded box per page the block is on.
                let top = if i == 0 { y - CODE_HEAD } else { y };
                let bottom = y
                    + sl.h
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
                        color: 0,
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
                        color: 0,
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
            inline_math(&mut objects, p, sl, (band, pi, 0), [x, y]);
            if p.role == Role::Rule {
                decos.push(Deco {
                    band,
                    rect: [x, y, content_w - p.indent, 1.0],
                    alpha: 0.4,
                    link: false,
                    tint: 0,
                    color: 0,
                    radius: 0.0,
                });
            }
            lines.push(Line {
                band,
                pos: [x, y],
                h: sl.h,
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
