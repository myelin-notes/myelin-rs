use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    sync::Arc,
};

use myelin_core::{
    block::Page,
    table::{Align, Table},
};

use super::{
    markdown::{BODY_SIZE, INDENT, LINE_H, Para, Role, Style},
    paginate::{Item, paginate},
};

#[derive(Clone)]
pub struct Glyph {
    pub id: u32,
    /// Baseline origin from the line's top-left.
    pub pos: [f32; 2],
}

/// Glyphs of one font; `src` is the source range of the text they draw.
pub struct Run {
    pub font: usize,
    pub size: f32,
    pub style: Style,
    pub src: Range<usize>,
    pub glyphs: Vec<Glyph>,
}

pub struct Line {
    /// Pages, or `page_h` tall slices of a continuous frame; drawing and culling work per band.
    pub band: u32,
    /// Top-left in frame coordinates.
    pub pos: [f32; 2],
    pub h: f32,
    pub src: Range<usize>,
    pub runs: Vec<Run>,
    pub para: usize,
    /// Range of the paragraph's rendered text on this line, and the caret stops (offset, x) inside it.
    pub rend: Range<usize>,
    pub stops: Vec<(usize, f32)>,
}

pub struct Deco {
    pub band: u32,
    /// x, y, w, h in frame coordinates.
    pub rect: [f32; 4],
    pub alpha: f32,
    /// Drawn in the link colour instead of the ink.
    pub link: bool,
}

/// A table cell by table ordinal, row (0 is the header) and column position.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct CellRef {
    pub table: usize,
    pub row: usize,
    pub col: usize,
}

/// A line of cell text; `line.src` and `line.rend` are offsets in the cell's own text.
pub struct CellLine {
    pub cell: CellRef,
    pub line: Line,
}

/// A laid out table in frame coordinates: `rows` are (band, y, h).
pub struct TableBox {
    pub para: usize,
    pub table: usize,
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

pub struct Laid {
    pub paras: Vec<Para>,
    pub lines: Vec<Line>,
    /// Ordered by cell, then line; never mixed into `lines`, whose source ranges and positions ascend.
    pub cells: Vec<CellLine>,
    pub tables: Vec<TableBox>,
    pub decos: Vec<Deco>,
    /// Line index range per band.
    pub bands: Vec<Range<usize>>,
    pub pages: u32,
    /// Frame height.
    pub height: f32,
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
    /// Rendered-text range.
    pub text: Range<usize>,
    pub glyphs: Vec<Glyph>,
}

#[derive(Clone)]
pub struct ShapedLine {
    pub text: Range<usize>,
    pub width: f32,
    pub runs: Vec<ShapedRun>,
    /// Caret positions at each grapheme boundary of `text`, ascending: rendered offset and x from the line's left.
    pub stops: Vec<(usize, f32)>,
}

/// Shaped lines of recently laid out paragraphs, so a keystroke re-shapes only the paragraph it changed.
#[derive(Default)]
pub struct ShapeCache {
    cur: HashMap<u64, Arc<Vec<ShapedLine>>>,
    prev: HashMap<u64, Arc<Vec<ShapedLine>>>,
}

impl ShapeCache {
    pub fn shape(&mut self, p: &Para, width: f32, shaper: &dyn Shaper) -> Arc<Vec<ShapedLine>> {
        let mut h = DefaultHasher::new();
        (&p.text, &p.runs, p.size.to_bits(), p.line_h.to_bits(), width.to_bits(), p.role).hash(&mut h);
        let key = h.finish();
        if let Some(v) = self.cur.get(&key) {
            return v.clone();
        }
        let v = self.prev.remove(&key).unwrap_or_else(|| Arc::new(shape_para(p, width, shaper)));
        self.cur.insert(key, v.clone());
        v
    }

    fn sweep(&mut self) {
        self.prev = std::mem::take(&mut self.cur);
    }
}

/// Shapes and wraps one paragraph; glyph y is the baseline within a line of `line_h`.
pub trait Shaper {
    fn shape(&self, text: &str, runs: &[(usize, Style)], size: f32, line_h: f32, width: f32) -> Vec<ShapedLine>;
}

const MARKER_GAP: f32 = 6.0;
const CELL_PAD: [f32; 2] = [16.0, 12.5];
const BAR_W: f32 = 3.0;

fn blank() -> ShapedLine {
    ShapedLine { text: 0..0, width: 0.0, runs: Vec::new(), stops: vec![(0, 0.0)] }
}

fn shape_para(p: &Para, width: f32, shaper: &dyn Shaper) -> Vec<ShapedLine> {
    let mut lines = match p.role {
        Role::Break => Vec::new(),
        Role::Rule => vec![blank()],
        _ if p.text.is_empty() => vec![blank()],
        _ => shaper.shape(&p.text, &p.runs, p.size, p.line_h, (width - p.indent).max(1.0)),
    };
    if p.role != Role::Break && lines.is_empty() {
        lines.push(blank());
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
fn shape_grid(t: &Table, width: f32, cache: &mut ShapeCache, shaper: &dyn Shaper) -> Grid {
    let cols = t.columns.len().max(1);
    let col_w = width / cols as f32;
    let text_w = (col_w - 2.0 * CELL_PAD[0]).max(1.0);
    let (mut shaped, mut heights) = (Vec::new(), Vec::new());
    for r in 0..t.row_count() {
        let row: Vec<_> = (0..cols)
            .map(|c| {
                let mut p = Para::blank(0);
                p.text = t.cell(r, c).unwrap_or_default().to_owned();
                if !p.text.is_empty() {
                    p.runs = vec![(p.text.len(), Style { bold: r == 0, ..Style::default() })];
                }
                cache.shape(&p, text_w, shaper)
            })
            .collect();
        heights.push(row.iter().map(|l| l.len()).max().unwrap_or(1).max(1) as f32 * LINE_H + 2.0 * CELL_PAD[1]);
        shaped.push(row);
    }
    Grid { cols, col_w, text_w, shaped, heights }
}

pub fn layout(paras: Vec<Para>, tables: &[Table], g: &Geometry, shaper: &dyn Shaper, cache: &mut ShapeCache) -> Laid {
    let content_w = (g.width - 2.0 * g.margin).max(1.0);
    let content_h = (g.page_h - 2.0 * g.margin).max(1.0);
    cache.sweep();
    let shaped: Vec<_> = paras.iter().map(|p| if matches!(p.role, Role::Table(_)) { Arc::default() } else { cache.shape(p, (content_w - p.indent).max(1.0), shaper) }).collect();
    let empty = Table::default();
    let grids: Vec<_> = paras
        .iter()
        .map(|p| match p.role {
            Role::Table(n) => Some(shape_grid(tables.get(n).unwrap_or(&empty), content_w, cache, shaper)),
            _ => None,
        })
        .collect();
    let mut prev_bottom = 0.0f32;
    let items: Vec<_> = paras
        .iter()
        .zip(&shaped)
        .zip(&grids)
        .map(|((p, lines), grid)| {
            let gap = prev_bottom.max(p.top);
            if p.role != Role::Break {
                prev_bottom = p.bottom;
            }
            let heights = grid.as_ref().map_or_else(|| vec![p.line_h; lines.len()], |g| g.heights.clone());
            Item { gap, lines: heights, keep_next: matches!(p.role, Role::Heading(_)), page_break: p.role == Role::Break }
        })
        .collect();
    let flow = paginate(&items, content_h, !g.continuous);
    let height = if g.continuous { g.page_h.max(flow.end + 2.0 * g.margin) } else { flow.pages as f32 * g.page_h + (flow.pages - 1) as f32 * Page::GAP };
    let (mut lines, mut decos, mut cells, mut boxes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (pi, ((p, shaped), at)) in paras.iter().zip(&shaped).zip(&flow.at).enumerate() {
        if let (Role::Table(n), Some(grid)) = (p.role, &grids[pi]) {
            let t = tables.get(n).unwrap_or(&empty);
            let x = g.margin;
            let mut tb = TableBox { para: pi, table: n, x, w: content_w, cols: grid.cols, rows: Vec::new() };
            for (r, at) in at.iter().enumerate() {
                let y = if g.continuous { g.margin + at.y } else { at.page as f32 * (g.page_h + Page::GAP) + g.margin + at.y };
                let band = if g.continuous { (at.y / g.page_h) as u32 } else { at.page };
                let h = grid.heights[r];
                tb.rows.push((band, y, h));
                let line = |alpha, rect| Deco { band, rect, alpha, link: false };
                if r == 0 {
                    decos.push(line(0.06, [x, y, content_w, h]));
                    decos.push(line(0.25, [x, y, content_w, 1.0]));
                }
                decos.push(line(if r == 0 { 0.5 } else { 0.25 }, [x, y + h - 1.0, content_w, 1.0]));
                for c in 0..=grid.cols {
                    decos.push(line(0.25, [x + (c as f32 * grid.col_w).min(content_w - 1.0), y, 1.0, h]));
                }
                for (c, shaped) in grid.shaped[r].iter().enumerate() {
                    let align = t.align.get(c).copied().unwrap_or_default();
                    let cell = CellRef { table: n, row: r, col: c };
                    for (i, sl) in shaped.iter().enumerate() {
                        let spare = (grid.text_w - sl.width).max(0.0);
                        let dx = match align {
                            Align::Center => spare / 2.0,
                            Align::Right => spare,
                            _ => 0.0,
                        };
                        let pos = [x + c as f32 * grid.col_w + CELL_PAD[0] + dx, y + CELL_PAD[1] + i as f32 * LINE_H];
                        let runs = sl.runs.iter().map(|r| Run { font: r.font, size: BODY_SIZE, style: r.style, src: r.text.clone(), glyphs: r.glyphs.clone() }).collect();
                        let line = Line { band, pos, h: LINE_H, src: sl.text.clone(), runs, para: pi, rend: sl.text.clone(), stops: sl.stops.clone() };
                        cells.push(CellLine { cell, line });
                    }
                }
            }
            boxes.push(tb);
            continue;
        }
        let marker = p.marker.as_ref().and_then(|m| {
            let mut l = shaper.shape(m, &[(m.len(), Style::default())], p.size, p.line_h, f32::MAX / 4.0);
            (!l.is_empty()).then(|| l.swap_remove(0))
        });
        for (i, (sl, at)) in shaped.iter().zip(at).enumerate() {
            let y = if g.continuous { g.margin + at.y } else { at.page as f32 * (g.page_h + Page::GAP) + g.margin + at.y };
            let band = if g.continuous { (at.y / g.page_h) as u32 } else { at.page };
            let x = g.margin + p.indent;
            let src_of = |r: &Range<usize>| p.source_at(r.start)..p.source_at(r.end);
            let mut runs: Vec<Run> = sl.runs.iter().map(|r| Run { font: r.font, size: p.size, style: r.style, src: src_of(&r.text), glyphs: r.glyphs.clone() }).collect();
            for r in &sl.runs {
                let (a, b) = (x_at(&sl.stops, r.text.start), x_at(&sl.stops, r.text.end));
                let base = r.glyphs.first().map_or(p.line_h * 0.8, |g| g.pos[1]);
                let t = (p.size / 16.0).max(1.0);
                if r.style.strike {
                    decos.push(Deco { band, rect: [x + a, y + base - p.size * 0.3, b - a, t], alpha: 1.0, link: false });
                }
                if r.style.link && !r.style.dim {
                    decos.push(Deco { band, rect: [x + a, y + base + p.size * 0.12, b - a, t], alpha: LINK_ALPHA, link: true });
                }
            }
            if let (0, Some(m)) = (i, &marker) {
                let dx = -(m.width + MARKER_GAP);
                for r in &m.runs {
                    let glyphs = r.glyphs.iter().map(|g| Glyph { id: g.id, pos: [g.pos[0] + dx, g.pos[1]] }).collect();
                    runs.push(Run { font: r.font, size: p.size, style: r.style, src: p.src.start..p.src.start, glyphs });
                }
            }
            if p.quote > 0 {
                decos.push(Deco { band, rect: [x - INDENT + 4.0, y, BAR_W, p.line_h], alpha: 0.35, link: false });
            }
            if p.role == Role::Rule {
                decos.push(Deco { band, rect: [x, y, content_w - p.indent, 1.0], alpha: 0.4, link: false });
            }
            lines.push(Line { band, pos: [x, y], h: p.line_h, src: src_of(&sl.text), runs, para: pi, rend: sl.text.clone(), stops: sl.stops.clone() });
        }
    }
    let n = lines.last().map_or(1, |l| l.band as usize + 1);
    let mut bands = vec![0..0; n];
    for (i, l) in lines.iter().enumerate() {
        let b = &mut bands[l.band as usize];
        *b = if b.start == b.end { i..i + 1 } else { b.start..i + 1 };
    }
    Laid { paras, lines, cells, tables: boxes, decos, bands, pages: flow.pages, height }
}
