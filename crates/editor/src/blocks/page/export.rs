use myelin_core::{anchor::Ink, block::Page, stroke};

use super::{
    layout::{Geometry, Laid, Line, ObjKind},
    tint_rgb,
};
use crate::render::COLORS;

/// PDF points per CSS px (the PDF is true paper size at 96 dpi).
pub const PT: f32 = 0.75;
const INK: [u8; 3] = [26, 26, 26];
const LINK: [u8; 3] = [51, 115, 242];
const NUMBER_GRAY: [u8; 3] = [90, 94, 98];

/// A page's drawing, in points from the sheet's top-left.
pub enum Item {
    /// `y` is the baseline and `size` the font size, both in points.
    Text { x: f32, y: f32, text: String, size: f32, mono: bool, bold: bool, italic: bool, color: [u8; 3] },
    Rect { rect: [f32; 4], color: [u8; 3], alpha: f32 },
    Fill { pts: Vec<[f32; 2]>, color: [u8; 3] },
    Picture { rect: [f32; 4], kind: ObjKind },
}

pub struct Sheet {
    /// Width and height in points.
    pub size: [f32; 2],
    pub items: Vec<Item>,
}

/// An anchored stroke and the frame-local origin of its points.
pub struct Anchored<'a> {
    pub ink: &'a Ink,
    pub origin: [f32; 2],
}

/// A file-name stem from a frame's name.
pub fn file_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
    Page::clean_name(&s)
}

/// The sheets of an exported frame: one per page in vertical layout, one tall sheet in continuous layout.
pub fn sheets(laid: &Laid, g: &Geometry, ink: &[Anchored]) -> Vec<Sheet> {
    let n = if g.continuous { 1 } else { laid.pages as usize };
    let step = if g.continuous { 0.0 } else { g.page_h + Page::GAP };
    let height = if g.continuous { laid.height } else { g.page_h };
    let mut out: Vec<Sheet> = (0..n).map(|_| Sheet { size: [g.width * PT, height * PT], items: Vec::new() }).collect();
    let at = |band: u32| (band as usize).min(n - 1) * usize::from(!g.continuous);
    let pt = |band: u32, x: f32, y: f32| [x * PT, (y - at(band) as f32 * step) * PT];
    for d in &laid.decos {
        let color = if d.link { LINK } else { tint_rgb(d.tint, false).map_or(INK, |c| c.map(|v| v.round() as u8)) };
        let [x, y] = pt(d.band, d.rect[0], d.rect[1]);
        out[at(d.band)].items.push(Item::Rect { rect: [x, y, d.rect[2] * PT, d.rect[3] * PT], color, alpha: d.alpha });
    }
    for o in laid.objects.iter().filter(|o| o.kind != ObjKind::Missing) {
        let [x, y] = pt(o.band, o.rect[0], o.rect[1]);
        out[at(o.band)].items.push(Item::Picture { rect: [x, y, o.rect[2] * PT, o.rect[3] * PT], kind: o.kind.clone() });
    }
    let numbers = laid.numbers.iter().map(|l| (l, Some(NUMBER_GRAY)));
    for (l, color) in laid.lines.iter().chain(laid.cells.iter().map(|c| &c.line)).map(|l| (l, None)).chain(numbers) {
        text_items(l, color, |x, y| pt(l.band, x, y), &mut out[at(l.band)].items);
    }
    for a in ink {
        let poly: Vec<[f32; 2]> = outline(&a.ink.points).into_iter().map(|p| [a.origin[0] + p[0], a.origin[1] + p[1]]).collect();
        let color = COLORS.get(usize::from(stroke::unpack(a.ink.points[0]).1).wrapping_sub(1)).map_or(INK, |c| c.map(|v| (v * 255.0).round() as u8));
        let (top, bottom) = (a.origin[1] + a.ink.bounds[1], a.origin[1] + a.ink.bounds[3]);
        for (i, sheet) in out.iter_mut().enumerate() {
            let y0 = i as f32 * step;
            if bottom >= y0 && top <= y0 + height {
                sheet.items.push(Item::Fill { pts: poly.iter().map(|p| [p[0] * PT, (p[1] - y0) * PT]).collect(), color });
            }
        }
    }
    out
}

/// One text item per word, each at its own glyph position, so a substitute font's advances drift by at most a word; a run whose glyphs are not one per character goes whole.
fn text_items(l: &Line, color: Option<[u8; 3]>, pt: impl Fn(f32, f32) -> [f32; 2], out: &mut Vec<Item>) {
    for r in &l.runs {
        if r.glyphs.is_empty() || r.style.obj != 0 || r.text.trim().is_empty() {
            continue;
        }
        let color = color.unwrap_or_else(|| {
            tint_rgb(r.style.tint, false).map_or(if r.style.link { LINK } else { INK }, |c| c.map(|v| v.round() as u8))
        });
        let mut push = |glyph: usize, text: &str| {
            let g = &r.glyphs[glyph];
            let [x, y] = pt(l.pos[0] + g.pos[0], l.pos[1] + g.pos[1]);
            out.push(Item::Text { x, y, text: text.to_owned(), size: r.size * PT, mono: r.style.mono, bold: r.style.bold, italic: r.style.italic, color });
        };
        if r.glyphs.len() != r.text.chars().count() {
            push(0, &r.text);
            continue;
        }
        let mut start: Option<(usize, usize)> = None;
        for (i, (b, c)) in r.text.char_indices().enumerate() {
            match (c.is_whitespace(), start) {
                (false, None) => start = Some((i, b)),
                (true, Some((gi, sb))) => {
                    push(gi, &r.text[sb..b]);
                    start = None;
                }
                _ => {}
            }
        }
        if let Some((gi, sb)) = start {
            push(gi, &r.text[sb..]);
        }
    }
}

const CAP_STEPS: usize = 8;

/// A filled outline of a stroke whose points carry a radius, in the points' own coordinates: the two offset sides joined by round caps. Self-overlaps are fine under the non-zero fill rule.
pub fn outline(points: &[[u32; 2]]) -> Vec<[f32; 2]> {
    let mut p: Vec<[f32; 3]> = Vec::with_capacity(points.len());
    for w in points {
        let q = stroke::unpack(*w).0;
        if p.last().is_none_or(|l| (l[0] - q[0]).hypot(l[1] - q[1]) > 1e-3) {
            p.push(q);
        }
    }
    let Some(&first) = p.first() else { return Vec::new() };
    let rad = |r: f32| r.max(0.25);
    let arc = |c: [f32; 3], from: f32, out: &mut Vec<[f32; 2]>| {
        let n = CAP_STEPS * if p.len() == 1 { 2 } else { 1 };
        let span = if p.len() == 1 { 2.0 * std::f32::consts::PI } else { std::f32::consts::PI };
        out.extend((0..=n).map(|i| {
            let a = from - span * i as f32 / n as f32;
            [c[0] + rad(c[2]) * a.cos(), c[1] + rad(c[2]) * a.sin()]
        }));
    };
    if p.len() == 1 {
        let mut out = Vec::new();
        arc(first, 0.0, &mut out);
        return out;
    }
    // Left-hand normal angle at each point, from the direction between its neighbours.
    let theta: Vec<f32> = (0..p.len())
        .map(|i| {
            let (a, b) = (p[i.saturating_sub(1)], p[(i + 1).min(p.len() - 1)]);
            (b[1] - a[1]).atan2(b[0] - a[0]) + std::f32::consts::FRAC_PI_2
        })
        .collect();
    let side = |i: usize, sign: f32| [p[i][0] + sign * rad(p[i][2]) * theta[i].cos(), p[i][1] + sign * rad(p[i][2]) * theta[i].sin()];
    let mut out: Vec<[f32; 2]> = (0..p.len()).map(|i| side(i, 1.0)).collect();
    let last = p.len() - 1;
    arc(p[last], theta[last], &mut out);
    out.extend((0..p.len()).rev().map(|i| side(i, -1.0)));
    arc(p[0], theta[0] + std::f32::consts::PI, &mut out);
    out
}
