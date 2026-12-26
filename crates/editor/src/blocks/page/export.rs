use std::collections::HashMap;

use myelin_core::{
    anchor::Ink,
    block::{BlockId, BlockKind, Id, Page},
    doc::{Document, PaintRun, TextFace},
    node::Marks,
    stroke,
};

use super::{
    layout::{Deco, Geometry, Laid, Line, ObjKind, Run, Shaper, text_decos},
    tint_rgb,
};
use crate::{
    blocks::text::{LINE_HEIGHT, atlas::COLOR, box_runs},
    palette::Palette,
};

/// PDF points per CSS px (the PDF is true paper size at 96 dpi).
pub const PT: f32 = 0.75;
const INK: [u8; 3] = [26, 26, 26];
const LINK: [u8; 3] = [51, 115, 242];
const NUMBER_GRAY: [u8; 3] = [90, 94, 98];

/// A page's drawing, in points from the sheet's top-left.
pub enum Item {
    /// `y` is the baseline and `size` the font size, both in points.
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        mono: bool,
        bold: bool,
        italic: bool,
        /// Drawn with the system's colour emoji face.
        emoji: bool,
        color: [u8; 3],
    },
    Rect {
        rect: [f32; 4],
        radius: f32,
        color: [u8; 3],
        alpha: f32,
    },
    Fill {
        pts: Vec<[f32; 2]>,
        color: [u8; 3],
        alpha: f32,
    },
    Picture {
        rect: [f32; 4],
        kind: ObjKind,
    },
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

/// A canvas element over a frame, in frame coordinates.
pub enum Overlay {
    /// `origin` shifts the geometry into frame coordinates; `bounds` is x0, y0, x1, y1 there.
    Ink {
        geometry: stroke::Geometry,
        origin: [f32; 2],
        bounds: [f32; 4],
    },
    /// The frame's own stroke, where it comes in the stack; `sheets` takes its points from `ink`.
    Anchored(Id),
    Text {
        rect: [f32; 4],
        text: String,
        size: f32,
        color: u32,
        face: TextFace,
        runs: Vec<(String, Marks)>,
    },
    Latex {
        rect: [f32; 4],
        src: String,
    },
}

impl Overlay {
    fn bounds(&self) -> [f32; 4] {
        match self {
            Self::Ink { bounds, .. } => *bounds,
            Self::Anchored(_) => [0.; 4],
            Self::Text {
                rect: [x, y, w, h], ..
            }
            | Self::Latex {
                rect: [x, y, w, h], ..
            } => [*x, *y, x + w, y + h],
        }
    }
}

/// What a frame's sheet draws over its text: its own ink, and the strokes, text and LaTeX blocks of visible layers that touch it, in paint order.
// ponytail: other page frames and PDF blocks are skipped (the TS app drew neither); rasterize a PDF block's overlap if wanted.
pub fn overlays(doc: &Document, frame: BlockId) -> Vec<Overlay> {
    let Some((_, f)) = doc.find_block(frame) else {
        return Vec::new();
    };
    let [fx, fy, fw, fh] = f.rect;
    // The sheet is the frame's own layout: everything is mapped back through its transform.
    let back = match f.affine() {
        Some(affine) => match affine.inverse() {
            Some(inverse) => Some(inverse),
            None => return Vec::new(),
        },
        None => None,
    };
    let in_frame = |r: [f32; 4]| back.map_or(r, |inverse| inverse.bounds(r));
    let hit = |b: [f32; 4]| b[0] < fx + fw && b[2] > fx && b[1] < fy + fh && b[3] > fy;
    let mut out = Vec::new();
    for l in doc.layers().iter().filter(|l| l.visible) {
        let bounds = l.stroke_bounds();
        let blocks: HashMap<_, _> = doc.blocks(l.id).iter().map(|b| (b.id, b)).collect();
        for run in l.paint_order() {
            let e = match run {
                PaintRun::Block(id) => blocks[&id],
                PaintRun::Ink(of, ids) => {
                    if of == frame {
                        out.extend(ids.iter().map(|&id| Overlay::Anchored(id)));
                    }
                    continue;
                }
                PaintRun::Strokes(range) => {
                    for index in range {
                        let b = bounds[index as usize];
                        let [x, y, w, h] = in_frame([b[0], b[1], b[2] - b[0], b[3] - b[1]]);
                        let b = [x, y, x + w, y + h];
                        if hit(b)
                            && let Some(mut geometry) = doc.display_stroke(l.id, index)
                        {
                            if let Some(inverse) = back {
                                let Some(mapped) = into_layout(&geometry, inverse) else {
                                    continue;
                                };
                                geometry = mapped;
                            }
                            out.push(Overlay::Ink {
                                geometry,
                                origin: [-fx, -fy],
                                bounds: [b[0] - fx, b[1] - fy, b[2] - fx, b[3] - fy],
                            });
                        }
                    }
                    continue;
                }
            };
            let shown = e.affine().map_or(e.rect, |affine| affine.bounds(e.rect));
            let [x, y, w, h] = in_frame(shown);
            if !hit([x, y, x + w, y + h]) {
                continue;
            }
            let k = [e.affine(), back].into_iter().flatten().fold(1.0, |k, a| {
                let [sx, sy] = a.stretch();
                k * (sx * sy).sqrt()
            });
            let rect = [x - fx, y - fy, w, h];
            match &e.kind {
                BlockKind::Text { text, size, color } if !text.trim().is_empty() => {
                    out.push(Overlay::Text {
                        rect,
                        text: text.clone(),
                        size: *size * k,
                        color: *color,
                        face: doc.text_face(e.id),
                        runs: doc.text_block_runs(e.id).unwrap_or_default(),
                    })
                }
                BlockKind::Latex { src, .. } if !src.trim().is_empty() => {
                    out.push(Overlay::Latex {
                        rect,
                        src: src.clone(),
                    })
                }
                _ => {}
            }
        }
    }
    out
}

/// World ink in the layout space behind `inverse`, radius included.
fn into_layout(
    geometry: &stroke::Geometry,
    inverse: myelin_core::transform::Affine,
) -> Option<stroke::Geometry> {
    let [sx, sy] = inverse.stretch();
    let k = (sx * sy).sqrt();
    geometry.mapped(
        |[x, y, r]| {
            let [x, y] = inverse.apply([x, y]);
            [x, y, r * k]
        },
        None,
    )
}

pub fn file_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    Page::clean_name(&s)
}

/// The sheets of an exported frame: one per page in vertical layout, one tall sheet in continuous layout.
pub fn sheets(
    laid: &Laid,
    g: &Geometry,
    ink: &[Anchored],
    over: &[Overlay],
    palette: &Palette,
    shaper: &dyn Shaper,
) -> Vec<Sheet> {
    let n = if g.continuous { 1 } else { laid.pages as usize };
    let step = if g.continuous {
        0.0
    } else {
        g.page_h + Page::GAP
    };
    let height = if g.continuous { laid.height } else { g.page_h };
    let mut out: Vec<Sheet> = (0..n)
        .map(|_| Sheet {
            size: [g.width * PT, height * PT],
            items: Vec::new(),
        })
        .collect();
    let at = |band: u32| (band as usize).min(n - 1) * usize::from(!g.continuous);
    let pt = |band: u32, x: f32, y: f32| [x * PT, (y - at(band) as f32 * step) * PT];
    for d in &laid.decos {
        let [x, y] = pt(d.band, d.rect[0], d.rect[1]);
        out[at(d.band)]
            .items
            .push(deco_item(d, [x, y], INK, palette));
    }
    for o in laid.objects.iter().filter(|o| o.kind != ObjKind::Missing) {
        let [x, y] = pt(o.band, o.rect[0], o.rect[1]);
        out[at(o.band)].items.push(Item::Picture {
            rect: [x, y, o.rect[2] * PT, o.rect[3] * PT],
            kind: o.kind.clone(),
        });
    }
    let numbers = laid.numbers.iter().map(|l| (l, Some(NUMBER_GRAY)));
    for (l, color) in laid
        .lines
        .iter()
        .chain(laid.cells.iter().map(|c| &c.line))
        .map(|l| (l, None))
        .chain(numbers)
    {
        text_items(
            l,
            color,
            (INK, palette),
            |x, y| pt(l.band, x, y),
            &mut out[at(l.band)].items,
        );
    }
    let fill = |out: &mut [Sheet],
                points: &[stroke::P3],
                index: u8,
                origin: [f32; 2],
                [top, bottom]: [f32; 2]| {
        let poly: Vec<[f32; 2]> = outline_points(points.iter().copied())
            .into_iter()
            .map(|p| [origin[0] + p[0], origin[1] + p[1]])
            .collect();
        let (color, alpha) = palette.resolve(index, INK);
        for (i, sheet) in out.iter_mut().enumerate() {
            let y0 = i as f32 * step;
            if bottom >= y0 && top <= y0 + height {
                sheet.items.push(Item::Fill {
                    pts: poly.iter().map(|p| [p[0] * PT, (p[1] - y0) * PT]).collect(),
                    color,
                    alpha,
                });
            }
        }
    };
    let draw_ink = |out: &mut [Sheet], geometry: &stroke::Geometry, origin, limits| {
        let mut run = Vec::new();
        let mut color = 0;
        for sample in geometry.samples() {
            if !sample.connected {
                if !run.is_empty() {
                    fill(out, &run, color, origin, limits);
                    run.clear();
                }
                color = sample.color;
            }
            run.push(sample.point);
        }
        if !run.is_empty() {
            fill(out, &run, color, origin, limits);
        }
    };
    let ink: HashMap<_, _> = ink.iter().map(|a| (a.ink.id, a)).collect();
    for o in over {
        if let Overlay::Anchored(id) = o {
            if let Some(a) = ink.get(id) {
                draw_ink(
                    &mut out,
                    &a.ink.geometry(),
                    a.origin,
                    [a.origin[1] + a.ink.bounds[1], a.origin[1] + a.ink.bounds[3]],
                );
            }
            continue;
        }
        if let Overlay::Ink {
            geometry,
            origin,
            bounds,
        } = o
        {
            draw_ink(&mut out, geometry, *origin, [bounds[1], bounds[3]]);
            continue;
        }
        let [x0, y0, x1, y1] = o.bounds();
        for (i, sheet) in out.iter_mut().enumerate() {
            let top = i as f32 * step;
            if !(x0 < g.width && x1 > 0.0 && y0 < top + height && y1 > top) {
                continue;
            }
            let pt = |x: f32, y: f32| [x * PT, (y - top) * PT];
            match o {
                Overlay::Ink { .. } | Overlay::Anchored(_) => {}
                Overlay::Text {
                    rect,
                    text,
                    size,
                    color,
                    face,
                    runs,
                } => {
                    let ink = palette.rgb(*color as u8, INK);
                    let styles = if runs.iter().map(|r| r.0.len()).sum::<usize>() == text.len()
                    {
                        box_runs(face, runs)
                    } else {
                        box_runs(face, &[(text.clone(), Marks::default())])
                    };
                    let mut y = rect[1];
                    for l in shaper.shape(text, &styles, *size, size * LINE_HEIGHT, rect[2]) {
                        let (at, h) = (y, l.h);
                        y += h;
                        if at + h <= top || at >= top + height {
                            continue;
                        }
                        let mut decos = Vec::new();
                        text_decos(&mut decos, &l, 0, [rect[0], at], *size, h);
                        sheet.items.extend(
                            decos
                                .iter()
                                .map(|d| deco_item(d, pt(d.rect[0], d.rect[1]), ink, palette)),
                        );
                        let runs = l
                            .runs
                            .into_iter()
                            .map(|r| Run {
                                font: r.font,
                                size: r.style.px().unwrap_or(*size),
                                style: r.style,
                                text: text[r.text].to_owned(),
                                glyphs: r.glyphs,
                            })
                            .collect();
                        let line = Line {
                            band: 0,
                            pos: [rect[0], at],
                            h,
                            span: 0..0,
                            runs,
                            para: 0,
                            stops: Vec::new(),
                        };
                        text_items(&line, None, (ink, palette), pt, &mut sheet.items);
                    }
                }
                Overlay::Latex {
                    rect: [x, y, w, h],
                    src,
                } => {
                    let [px, py] = pt(*x, *y);
                    sheet.items.push(Item::Picture {
                        rect: [px, py, w * PT, h * PT],
                        kind: ObjKind::Math {
                            src: src.clone(),
                            display: true,
                        },
                    });
                }
            }
        }
    }
    out
}

/// One text item per word, each at its own glyph position, so a substitute font's advances drift by at most a word; a run whose glyphs are not one per character goes whole.
fn deco_item(d: &Deco, [x, y]: [f32; 2], ink: [u8; 3], palette: &Palette) -> Item {
    let color = match d.color.checked_sub(1) {
        Some(own) => palette.rgb(own as u8, INK),
        None if d.link => LINK,
        None => tint_rgb(d.tint, false).map_or(ink, |c| c.map(|v| v.round() as u8)),
    };
    Item::Rect {
        rect: [x, y, d.rect[2] * PT, d.rect[3] * PT],
        radius: d.radius * PT,
        color,
        alpha: d.alpha,
    }
}

fn text_items(
    l: &Line,
    color: Option<[u8; 3]>,
    (ink, palette): ([u8; 3], &Palette),
    pt: impl Fn(f32, f32) -> [f32; 2],
    out: &mut Vec<Item>,
) {
    for r in &l.runs {
        if r.glyphs.is_empty() || r.style.obj != 0 || r.text.trim().is_empty() {
            continue;
        }
        let own = r.style.colored().map(|c| palette.rgb(c, INK));
        let color = color.or(own).unwrap_or_else(|| {
            tint_rgb(r.style.tint, false).map_or(if r.style.link { LINK } else { ink }, |c| {
                c.map(|v| v.round() as u8)
            })
        });
        let mut push = |glyph: usize, text: &str| {
            let g = &r.glyphs[glyph];
            let [x, y] = pt(l.pos[0] + g.pos[0], l.pos[1] + g.pos[1]);
            out.push(Item::Text {
                x,
                y,
                text: text.to_owned(),
                size: r.size * PT,
                mono: r.style.mono,
                bold: r.style.bold,
                italic: r.style.italic,
                emoji: g.id & COLOR != 0,
                color,
            });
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
    outline_points(points.iter().map(|&w| stroke::unpack(w).0))
}

fn outline_points(points: impl Iterator<Item = stroke::P3>) -> Vec<[f32; 2]> {
    let mut p: Vec<[f32; 3]> = Vec::with_capacity(points.size_hint().0);
    for q in points {
        if p.last()
            .is_none_or(|l| (l[0] - q[0]).hypot(l[1] - q[1]) > 1e-3)
        {
            p.push(q);
        }
    }
    let Some(&first) = p.first() else {
        return Vec::new();
    };
    let rad = |r: f32| r.max(0.25);
    let arc = |c: [f32; 3], from: f32, out: &mut Vec<[f32; 2]>| {
        let n = CAP_STEPS * if p.len() == 1 { 2 } else { 1 };
        let span = if p.len() == 1 {
            2.0 * std::f32::consts::PI
        } else {
            std::f32::consts::PI
        };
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
    let side = |i: usize, sign: f32| {
        [
            p[i][0] + sign * rad(p[i][2]) * theta[i].cos(),
            p[i][1] + sign * rad(p[i][2]) * theta[i].sin(),
        ]
    };
    let mut out: Vec<[f32; 2]> = (0..p.len()).map(|i| side(i, 1.0)).collect();
    let last = p.len() - 1;
    arc(p[last], theta[last], &mut out);
    out.extend((0..p.len()).rev().map(|i| side(i, -1.0)));
    arc(p[0], theta[0] + std::f32::consts::PI, &mut out);
    out
}
