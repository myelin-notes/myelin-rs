use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    sync::Arc,
};

use myelin_core::block::Page;

use super::{
    markdown::{INDENT, Para, Role, Style},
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

pub struct Laid {
    pub paras: Vec<Para>,
    pub lines: Vec<Line>,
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
    fn shape(&mut self, p: &Para, width: f32, shaper: &dyn Shaper) -> Arc<Vec<ShapedLine>> {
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

pub fn layout(paras: Vec<Para>, g: &Geometry, shaper: &dyn Shaper, cache: &mut ShapeCache) -> Laid {
    let content_w = (g.width - 2.0 * g.margin).max(1.0);
    let content_h = (g.page_h - 2.0 * g.margin).max(1.0);
    cache.sweep();
    let shaped: Vec<_> = paras.iter().map(|p| cache.shape(p, (content_w - p.indent).max(1.0), shaper)).collect();
    let mut prev_bottom = 0.0f32;
    let items: Vec<_> = paras
        .iter()
        .zip(&shaped)
        .map(|(p, lines)| {
            let gap = prev_bottom.max(p.top);
            if p.role != Role::Break {
                prev_bottom = p.bottom;
            }
            Item { gap, lines: vec![p.line_h; lines.len()], keep_next: matches!(p.role, Role::Heading(_)), page_break: p.role == Role::Break }
        })
        .collect();
    let flow = paginate(&items, content_h, !g.continuous);
    let height = if g.continuous { g.page_h.max(flow.end + 2.0 * g.margin) } else { flow.pages as f32 * g.page_h + (flow.pages - 1) as f32 * Page::GAP };
    let (mut lines, mut decos) = (Vec::new(), Vec::new());
    for (pi, ((p, shaped), at)) in paras.iter().zip(&shaped).zip(&flow.at).enumerate() {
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
    Laid { paras, lines, decos, bands, pages: flow.pages, height }
}
