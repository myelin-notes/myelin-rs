use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    AnyElement, AppContext, CaretAffinity, CaretPosition, Context, Entity, Font, FontWeight,
    InlineLayoutRequest, InlineTextMetrics, InlineTextStyle, InlineVisualLine, LineLayout,
    ShapedTextLayout, SharedString, TextLayoutOptions, TextRun, Window, WindowTextSystem,
    black, font, px,
};
use myelin_core::{
    block::{Blobs, BlockId, BlockKind, Id, Page},
    doc::Document,
    node::{OBJECT, Pos},
};
use unicode_segmentation::UnicodeSegmentation;

use super::FRAME_RADIUS;
use super::latex;
use super::{
    PrepareCtx, RendererInit,
    text::{
        Glyphs,
        atlas::{COLOR, bucket},
        to_hsla,
    },
};
use crate::palette::SwatchTool;
use crate::{
    palette::Palette,
    render::{Quad, target_color},
    session::Session,
    textures::bucket as texture_bucket,
    view::CanvasView,
};

pub mod caret;
pub mod chrome;
pub mod export;
mod figure;
pub mod flow;
pub mod highlight;
pub mod input;
pub mod keys;
pub mod layout;
pub mod paginate;
pub mod para;
#[cfg(not(target_family = "wasm"))]
pub mod pdf;
pub mod search;
pub mod slash;
pub mod ui;
pub mod widget;

use chrome::{Chrome, Format};
use flow::{Flow, geometry};
use highlight::{COMMENT, CONSTANT, KEYWORD, STRING, TAG};
use input::PageEdit;
use layout::{Glyph, Laid, Measure, ObjKind, ShapedLine, ShapedRun, Shaper};
use para::{CALLOUT_TINT, CODE_BG, OBJECT_CHAR, Style, Widget, paras};
use ui::PageEditor;
use widget::{Sizes, Source};

const FAMILY: &str = "Hanken Grotesk";
const DISPLAY: &str = "Newsreader";
pub(crate) const MONO: &str = "JetBrains Mono";
pub(crate) const LINK: [f32; 4] = [0.2, 0.45, 0.95, 1.0];

fn font_for(s: Style) -> Font {
    let named = para::face_name(s.face);
    if s.display && named.is_none() {
        return Font {
            weight: FontWeight::LIGHT,
            ..font(DISPLAY)
        };
    }
    let f = match named {
        Some(name) if !s.mono => font(SharedString::from(css_family(&name))),
        _ => font(if s.mono { MONO } else { FAMILY }),
    };
    let f = if s.bold { f.bold() } else { f };
    if s.italic { f.italic() } else { f }
}

/// The installed family for a stored one: the pin's page stacks map to the bundled faces.
pub(crate) fn css_family(stored: &str) -> String {
    if stored.starts_with("ui-serif") {
        return DISPLAY.into();
    }
    if stored.starts_with("ui-monospace") {
        return MONO.into();
    }
    if stored == "sans-serif" {
        return ".SystemUIFont".into();
    }
    let first = stored.split(',').next().unwrap_or(stored);
    first.trim().trim_matches(['"', '\'']).into()
}

struct Gpui {
    text: Arc<WindowTextSystem>,
    sizes: Sizes,
    blobs: Blobs,
    diagrams: Diagrams,
}

/// The last picture drawn of a diagram and its natural size, kept while its source is edited and has no picture yet.
#[derive(Clone, Copy)]
struct Shown {
    key: u64,
    size: [f32; 2],
}

/// By the id of the diagram's node; shared by the renderer, which records pictures, and the shaper, which reads their sizes.
// ponytail: entries outlive their nodes; drop those of deleted diagrams when documents carry many.
#[derive(Clone, Default)]
struct Diagrams(Arc<Mutex<HashMap<Id, Shown>>>);

impl Diagrams {
    fn get(&self, id: &Id) -> Option<Shown> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .copied()
    }

    fn insert(&self, id: Id, s: Shown) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, s);
    }
}

pub(crate) fn shape_lines(
    system: &WindowTextSystem,
    text: &str,
    runs: &[(usize, Style)],
    size: f32,
    line_h: f32,
    width: f32,
) -> Vec<ShapedLine> {
    shape_document(system, text, runs, size, line_h, width).map_or_else(Vec::new, |(_, l)| l)
}

/// `shape_lines` with the layout they were read from.
pub(crate) fn shape_document(
    system: &WindowTextSystem,
    text: &str,
    runs: &[(usize, Style)],
    size: f32,
    line_h: f32,
    width: f32,
) -> Option<(Arc<LineLayout>, Vec<ShapedLine>)> {
    let run = |len: usize, s: Style, letter_spacing: Option<gpui::Pixels>| TextRun {
        len,
        font: font_for(s),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
        letter_spacing,
    };
    // An inline object is one no-break space whose advance is stretched to the object's width.
    let space = runs.iter().any(|(_, s)| s.obj != 0).then(|| {
        let lines = system
            .shape_text(
                SharedString::from(OBJECT_CHAR),
                px(size),
                &[run(OBJECT_CHAR.len(), Style::default(), None)],
                None,
                None,
            )
            .ok();
        lines
            .and_then(|l| l.visual_lines().first().map(|l| l.advance_width.as_f32()))
            .unwrap_or(0.0)
    });
    let text_runs: Vec<_> = runs
        .iter()
        .map(|(len, s)| {
            run(
                *len,
                *s,
                space
                    .filter(|_| s.obj != 0)
                    .map(|a| px(f32::from(s.obj) / 4.0 - a)),
            )
        })
        .collect();
    let (plain, wrapped);
    let mut rows = None;
    let shaped: &ShapedTextLayout = if runs.iter().all(|r| r.1.size == 0) {
        let Ok(text) = system.shape_text(
            SharedString::from(text.to_owned()),
            px(size),
            &text_runs,
            Some(px(width.max(1.0))),
            None,
        ) else {
            return None;
        };
        plain = text;
        &plain
    } else {
        let lines;
        (wrapped, lines) = mixed(system, text, runs, &text_runs, size, line_h, width);
        rows = Some(lines);
        &wrapped
    };
    let runs_in = runs;
    let top = (line_h - shaped.ascent().as_f32() - shaped.descent().as_f32()) / 2.0
        + shaped.ascent().as_f32();
    let mut starts = vec![0];
    for (len, _) in runs_in {
        starts.push(starts.last().unwrap() + len);
    }
    let lines = shaped
        .visual_lines()
        .iter()
        .enumerate()
        .map(|(row, line)| {
            let (top, h) = match rows.as_ref().and_then(|r| r.get(row)) {
                Some(r) => (r.baseline.as_f32(), r.size.height.as_f32()),
                None => (top, line_h),
            };
            // GPUI includes the hard break, but the caret after it belongs to the next row.
            let mut range = line.text_range.clone();
            range.end = range.start + text[range.clone()].trim_end_matches(['\r', '\n']).len();
            let mut stops: Vec<_> = text[range.clone()]
                .grapheme_indices(true)
                .map(|(i, _)| range.start + i)
                .filter_map(|i| {
                    Some((
                        i,
                        shaped
                            .visual_position_for_byte_index(i, px(line_h))?
                            .x
                            .as_f32(),
                    ))
                })
                .collect();
            // The line's end is the upstream side of a wrap boundary, which the downstream lookup above would put on the next line.
            let end = CaretPosition {
                index: range.end,
                affinity: CaretAffinity::Upstream,
            };
            stops.extend(
                shaped
                    .visual_position_for_caret(end, px(line_h))
                    .map(|p| (range.end, p.x.as_f32())),
            );
            if stops.is_empty() {
                stops.push((range.start, line.offset.as_f32()));
            }
            let fragments = shaped.fragments_for_line(line);
            // The byte where a fragment's edge falls, for style runs drawn with more than one font.
            let cut = |x: f32| {
                let x = line.offset.as_f32() + x - 0.5;
                stops.iter().find(|s| s.1 >= x).map_or(range.end, |s| s.0)
            };
            let runs = fragments
                .iter()
                .map(|f| {
                    let (mut a, mut b) = (starts[f.source_run], starts[f.source_run + 1]);
                    let sharing = fragments.iter().filter(|o| o.source_run == f.source_run);
                    if sharing.count() > 1 {
                        a = a.max(cut(f.x_range.start.as_f32()));
                        b = b.min(cut(f.x_range.end.as_f32())).max(a);
                    }
                    ShapedRun {
                        font: f.font_id.0,
                        style: runs_in[f.source_run].1,
                        text: a.max(range.start).min(range.end)..b.min(range.end),
                        glyphs: f
                            .glyphs
                            .iter()
                            .map(|g| Glyph {
                                id: g.id.0 | if g.is_emoji { COLOR } else { 0 },
                                pos: [
                                    line.offset.as_f32() + g.position.x.as_f32(),
                                    top + g.position.y.as_f32(),
                                ],
                            })
                            .collect(),
                    }
                })
                .collect();
            // shortcut: left-to-right alignment only; honour right-aligned and RTL lines when text alignment is exposed.
            ShapedLine {
                text: range,
                width: line.advance_width.as_f32(),
                h,
                runs,
                stops,
            }
        })
        .collect();
    Some((shaped.layout.clone(), lines))
}

/// `shape_text` has one size; a paragraph with sized runs is laid out as an inline document.
fn mixed(
    system: &WindowTextSystem,
    text: &str,
    runs: &[(usize, Style)],
    text_runs: &[TextRun],
    size: f32,
    line_h: f32,
    width: f32,
) -> (ShapedTextLayout, Vec<InlineVisualLine>) {
    let mut at = 0;
    let styles: Vec<_> = runs
        .iter()
        .map(|&(len, s)| {
            let range = at..at + len;
            at += len;
            let own = s.px().unwrap_or(size);
            InlineTextStyle {
                range,
                font_size: px(own),
                // A unitless line height: a larger run makes a taller line, a smaller one does not.
                line_height: px(line_h * (own / size).max(1.0)),
            }
        })
        .collect();
    let base = system.resolve_font(&font_for(Style::default()));
    let laid = system.layout_inline(InlineLayoutRequest {
        text,
        runs: text_runs,
        text_styles: &styles,
        boxes: &[],
        font_size: px(size),
        line_height: px(line_h),
        text_metrics: InlineTextMetrics {
            ascent: system.ascent(base, px(size)),
            descent: px(system.descent(base, px(size)).as_f32().abs()),
            x_height: system.x_height(base, px(size)),
        },
        options: TextLayoutOptions {
            wrap_width: Some(px(width.max(1.0))),
            ..TextLayoutOptions::default()
        },
        bidi_scopes: &[],
    });
    let shaped = ShapedTextLayout {
        layout: laid.layout.clone(),
        wrap_width: Some(px(width.max(1.0))),
    };
    (shaped, laid.lines.clone())
}

impl Gpui {
    fn shape_raw(
        &self,
        text: &str,
        runs: &[(usize, Style)],
        size: f32,
        line_h: f32,
        width: f32,
    ) -> Vec<ShapedLine> {
        shape_lines(&self.text, text, runs, size, line_h, width)
    }
}

impl Shaper for Gpui {
    fn shape(
        &self,
        text: &str,
        runs: &[(usize, Style)],
        size: f32,
        line_h: f32,
        width: f32,
    ) -> Vec<ShapedLine> {
        let objects: Vec<usize> = text.match_indices(OBJECT).map(|(i, _)| i).collect();
        if objects.is_empty() {
            return self.shape_raw(text, runs, size, line_h, width);
        }
        // An object is one byte in the node's text and a two-byte no-break space shaped; offsets are mapped back.
        let shaped = text.replace(OBJECT, OBJECT_CHAR);
        let widened: Vec<_> = runs
            .iter()
            .map(|&(len, s)| {
                (
                    if s.obj != 0 {
                        len * OBJECT_CHAR.len()
                    } else {
                        len
                    },
                    s,
                )
            })
            .collect();
        let starts: Vec<usize> = objects.iter().enumerate().map(|(k, o)| o + k).collect();
        let back = |at: usize| at - starts.partition_point(|s| s + OBJECT_CHAR.len() <= at);
        let mut lines = self.shape_raw(&shaped, &widened, size, line_h, width);
        for l in &mut lines {
            l.text = back(l.text.start)..back(l.text.end);
            l.runs
                .iter_mut()
                .for_each(|r| r.text = back(r.text.start)..back(r.text.end));
            l.stops.iter_mut().for_each(|s| s.0 = back(s.0));
        }
        lines
    }

    fn version(&self) -> usize {
        self.sizes.version()
    }

    fn measure(&self, w: &Widget, id: Id) -> Measure {
        let size = |key| self.sizes.get(key).map_or(Measure::Pending, Measure::Size);
        match w {
            Widget::Mermaid(src) => layout::diagram_size(
                self.sizes.get(widget::key("mermaid", src, false)),
                widget::valid_mermaid(src),
                self.diagrams.get(&id).map(|s| s.size),
            ),
            Widget::Figure { src, .. } => match widget::source(src) {
                Some(Source::Blob(id)) if self.blobs.get(id).is_none() => Measure::Failed,
                Some(_) => size(widget::key("image", src, false)),
                None => Measure::Failed,
            },
            _ => Measure::Failed,
        }
    }
}

/// Find matches on a page as (band, rect, is current), valid for one layout and `key`.
struct Marks {
    laid: Arc<Laid>,
    key: u64,
    rects: Vec<(u32, [f32; 4], bool)>,
}

/// Quads of one band, relative to the frame's top-left.
struct Band {
    solid: Vec<Quad>,
    glyphs: Vec<Quad>,
    incomplete: bool,
    used: bool,
}

#[derive(Default)]
struct Built {
    sig: u64,
    laid: Arc<Laid>,
    bands: HashMap<u32, Band>,
    used: bool,
}

struct KeysBound;

impl gpui::Global for KeysBound {}

pub(crate) struct Aside {
    built: HashMap<BlockId, Built>,
    marks: HashMap<BlockId, Marks>,
    pending: bool,
}

pub struct PageRenderer {
    system: Arc<WindowTextSystem>,
    marks: HashMap<BlockId, Marks>,
    built: HashMap<BlockId, Built>,
    tick: u64,
    editing: Option<BlockId>,
    state: Option<Entity<PageEditor>>,
    pending: bool,
    ink: [f32; 4],
    paper: [f32; 4],
    body: [f32; 4],
    srgb: bool,
    sizes: Sizes,
    diagrams: Diagrams,
    pub chrome: Chrome,
}

// The Myelin mock's code palette, (light, dark): --ink-3, --code-k, --signal-ink and the block's --surface.
const MUTED: [[u8; 3]; 2] = [[0x5b, 0x66, 0x77], [0x8f, 0x99, 0xa7]];
const CODE_K: [[u8; 3]; 2] = [[0x7c, 0x3a, 0xed], [0xc4, 0xb5, 0xfd]];
const LITERAL: [[u8; 3]; 2] = [[0x00, 0x70, 0x4a], [0x6f, 0xfb, 0xbe]];
const SURFACE: [[u8; 3]; 2] = [[0xf2, 0xf4, 0xf6], [0x19, 0x1e, 0x25]];
const CALLOUT_RGB: [[u8; 3]; 7] = [
    [8, 109, 221],
    [0, 191, 188],
    [8, 185, 78],
    [236, 117, 0],
    [233, 49, 71],
    [120, 82, 238],
    [158, 158, 158],
];

/// sRGB (0..=255) of a `Style::tint`, or `None` for the ink.
pub fn tint_rgb(tint: u8, dark: bool) -> Option<[f32; 3]> {
    match tint {
        COMMENT => Some(MUTED[usize::from(dark)].map(f32::from)),
        KEYWORD | TAG => Some(CODE_K[usize::from(dark)].map(f32::from)),
        STRING | CONSTANT => Some(LITERAL[usize::from(dark)].map(f32::from)),
        CODE_BG => Some(SURFACE[usize::from(dark)].map(f32::from)),
        CALLOUT_TINT.. => {
            // Mixed toward the text colour so titles stay legible on both light and dark pages.
            let (rgb, ink) = (
                CALLOUT_RGB[usize::from(tint - CALLOUT_TINT).min(6)],
                if dark { 230.0 } else { 26.0 },
            );
            Some(rgb.map(|v| f32::from(v) * 0.75 + ink * 0.25))
        }
        _ => None,
    }
}

/// Target-space colour of a `Style::tint`, or `None` for the ink.
fn tint_color(tint: u8, dark: bool, srgb: bool) -> Option<[f32; 4]> {
    tint_rgb(tint, dark)
        .map(|c| target_color([c[0] / 255.0, c[1] / 255.0, c[2] / 255.0, 1.0], srgb))
}

fn scaled(c: [f32; 4], a: f32) -> [f32; 4] {
    c.map(|v| v * a)
}

/// The picture of an object, or a stand-in until its texture is ready; the textures render on the background executor.
fn object_quad(
    ctx: &mut PrepareCtx,
    o: &layout::Object,
    at: [f32; 2],
    ink: [f32; 4],
    dark: bool,
    sizes: &Sizes,
    diagrams: &Diagrams,
    side_cap: f32,
) -> Option<Quad> {
    let rect = [at[0] + o.rect[0], at[1] + o.rect[1], o.rect[2], o.rect[3]];
    let ppu = ctx.px_per_unit();
    let stand_in = || Some(Quad::solid(rect, scaled(ink, 0.06)));
    match &o.kind {
        ObjKind::Missing => Some(Quad::solid(rect, [0.18, 0.02, 0.02, 0.2])),
        ObjKind::Math { src, display } => {
            let f = latex::formula(src, *display)?;
            let b = latex::fit_bucket(f.size, ppu * rect[2] / f.size[0], side_cap);
            let list = f.list.clone();
            ctx.textures
                .request(f.key, b, move || latex::rasterize(&list, b));
            match ctx.textures.best(f.key, b) {
                Some(e) => Some(Quad {
                    tint: ink,
                    ..Quad::textured(rect, e.key, 1.0)
                }),
                None if *display => stand_in(),
                None => None,
            }
        }
        ObjKind::Mermaid(src) => {
            let nat = sizes.get(widget::key("mermaid", src, false));
            let b = texture_bucket(ppu * nat.map_or(1.0, |n| rect[2] / n[0]));
            let (k, s, sz) = (
                widget::key("mermaid", src, dark),
                src.clone(),
                sizes.clone(),
            );
            ctx.textures
                .request(k, b, move || widget::render_mermaid(&s, dark, b, &sz));
            if let Some(e) = ctx.textures.best(k, b) {
                if let Some(size) = nat {
                    diagrams.insert(o.id, Shown { key: k, size });
                }
                return Some(Quad::textured(rect, e.key, 1.0));
            }
            let shown = diagrams.get(&o.id).and_then(|s| {
                ctx.textures
                    .best(s.key, texture_bucket(ppu * rect[2] / s.size[0]))
            });
            shown
                .map(|e| Quad::textured(rect, e.key, 1.0))
                .or_else(stand_in)
        }
        // ponytail: a file that fails to decode keeps its placeholder box (the texture cache does not report failures).
        ObjKind::Image(src) => {
            let k = widget::key("image", src, false);
            let sz = sizes.clone();
            match widget::source(src) {
                Some(Source::Blob(id)) => {
                    if let Some(bytes) = ctx.blobs.get(id) {
                        ctx.textures
                            .request(k, 0, move || widget::decode_image(&bytes, k, &sz));
                    }
                }
                Some(Source::File(path)) => {
                    let path = path.to_owned();
                    ctx.textures.request(k, 0, move || {
                        widget::decode_image(&std::fs::read(path).ok()?, k, &sz)
                    });
                }
                None => {}
            }
            ctx.textures
                .best(k, 0)
                .map(|e| Quad::textured(rect, e.key, 1.0))
                .or_else(stand_in)
        }
    }
}

impl PageRenderer {
    pub fn new(init: &RendererInit) -> Self {
        Self::with_text(init.text_system.clone(), init.format.is_srgb())
    }

    /// Everything but drawing, which also serves a window without a GPU.
    pub fn with_text(system: Arc<WindowTextSystem>, srgb: bool) -> Self {
        Self {
            system,
            marks: HashMap::new(),
            built: HashMap::new(),
            tick: 0,
            editing: None,
            state: None,
            pending: false,
            ink: [0.0, 0.0, 0.0, 1.0],
            paper: [1.0; 4],
            body: [0.0, 0.0, 0.0, 1.0],
            srgb,
            sizes: Sizes::default(),
            diagrams: Diagrams::default(),
            chrome: Chrome::default(),
        }
    }

    pub fn shaper(&self, blobs: &Blobs) -> Rc<dyn Shaper> {
        Rc::new(Gpui {
            text: self.system.clone(),
            sizes: self.sizes.clone(),
            blobs: blobs.clone(),
            diagrams: self.diagrams.clone(),
        })
    }

    pub fn prepare(&mut self, ctx: &mut PrepareCtx, glyphs: &mut Glyphs) {
        self.tick += 1;
        self.ink = ctx.color(0);
        let ppu = ctx.px_per_unit();
        let (vmin, vmax) = (
            [-ctx.offset[0], -ctx.offset[1]],
            [
                -ctx.offset[0] + ctx.viewport_px[0] / ppu,
                -ctx.offset[1] + ctx.viewport_px[1] / ppu,
            ],
        );
        let (ink, paper, body) = (self.ink, ctx.card, ctx.soft);
        (self.paper, self.body) = (ctx.card, ctx.soft);
        let dark = ctx.dark;
        let find = self.chrome.find();
        let cur = find.cur;
        let side_cap = ctx.device.limits().max_texture_dimension_2d.min(4096) as f32;
        let zk = (ppu.log2() * 8.0).round() as i32;
        for it in ctx.blocks {
            let BlockKind::Page(page) = &it.el.kind else {
                continue;
            };
            let id = it.el.id;
            let [x, y, w, _] = it.rect;
            let g = geometry(w, page);
            let slots = ctx.slots.get(&id).map_or(&[][..], Vec::as_slice);
            let Some(laid) = ctx.flow.laid(id, page, w, slots) else {
                continue;
            };
            let laid = &laid;
            let mut hasher = DefaultHasher::new();
            (find.version, find.open).hash(&mut hasher);
            let key = hasher.finish();
            if !self
                .marks
                .get(&id)
                .is_some_and(|m| m.key == key && Arc::ptr_eq(&m.laid, laid))
            {
                let hits = find
                    .hits
                    .iter()
                    .enumerate()
                    .filter(|(_, h)| find.open && h.block == id);
                let rects = hits
                    .flat_map(|(i, h)| {
                        h.at.rects(laid)
                            .into_iter()
                            .map(move |(b, r)| (b, r, i == cur))
                    })
                    .collect();
                self.marks.insert(
                    id,
                    Marks {
                        laid: laid.clone(),
                        key,
                        rects,
                    },
                );
            }
            // Find highlights belong to the live view only.
            let marks = if ctx.still {
                &[]
            } else {
                self.marks[&id].rects.as_slice()
            };

            let mut hasher = DefaultHasher::new();
            (
                ink.map(f32::to_bits),
                body.map(f32::to_bits),
                glyphs.generation(),
                zk,
            )
                .hash(&mut hasher);
            let sig = hasher.finish();
            let built = self.built.entry(id).or_default();
            if built.sig != sig || !Arc::ptr_eq(&built.laid, laid) {
                *built = Built {
                    sig,
                    laid: laid.clone(),
                    ..Built::default()
                };
            }
            built.used = true;

            let page_top = |b: u32| {
                b as f32
                    * if g.continuous {
                        g.page_h
                    } else {
                        g.page_h + Page::GAP
                    }
            };
            let bands = if g.continuous {
                (laid.height / g.page_h).ceil() as u32
            } else {
                laid.pages
            };
            let (mut solid, mut text, mut paper_drawn, mut sheets) =
                (Vec::new(), Vec::new(), false, Vec::new());
            for b in 0..bands {
                let top = page_top(b);
                // A continuous band's lines sit one margin below its nominal top.
                let bottom = top + g.page_h + if g.continuous { g.margin } else { 0.0 };
                if x > vmax[0] || x + w < vmin[0] || y + top > vmax[1] || y + bottom < vmin[1] {
                    continue;
                }
                if !g.continuous || !std::mem::replace(&mut paper_drawn, true) {
                    let rect = if g.continuous {
                        [x, y, w, laid.height]
                    } else {
                        [x, y + top, w, g.page_h]
                    };
                    sheets.push(rect);
                }
                let band = match built.bands.get_mut(&b).filter(|q| !q.incomplete) {
                    Some(q) => q,
                    None => {
                        let mut q = Band {
                            solid: Vec::new(),
                            glyphs: Vec::new(),
                            incomplete: false,
                            used: true,
                        };
                        for d in laid.decos.iter().filter(|d| d.band == b) {
                            let own = d.color.checked_sub(1).map(|c| ctx.color(c.into()));
                            let c = own.unwrap_or_else(|| {
                                if d.link {
                                    LINK
                                } else {
                                    tint_color(d.tint, dark, self.srgb).unwrap_or(ink)
                                }
                            });
                            q.solid.push(if d.radius > 0.0 {
                                Quad::rounded(d.rect, d.radius, scaled(c, d.alpha))
                            } else {
                                Quad::solid(d.rect, scaled(c, d.alpha))
                            });
                        }
                        let cells = laid.cells.iter().map(|c| &c.line).filter(|l| l.band == b);
                        let numbers = laid.numbers.iter().filter(|l| l.band == b);
                        for l in laid
                            .bands
                            .get(b as usize)
                            .into_iter()
                            .flat_map(|r| &laid.lines[r.clone()])
                            .chain(cells)
                            .chain(numbers)
                        {
                            for run in &l.runs {
                                let k = bucket(run.size * ppu);
                                let own = run.style.colored().map(|c| ctx.color(c.into()));
                                let base = own
                                    .or_else(|| tint_color(run.style.tint, dark, self.srgb))
                                    .unwrap_or(if run.style.link {
                                        LINK
                                    } else if run.style.bold
                                        || run.style.display
                                        || run.style.mono
                                    {
                                        ink
                                    } else {
                                        body
                                    });
                                for gl in &run.glyphs {
                                    let (quad, partial) = glyphs.quad(
                                        ctx.queue,
                                        run.font,
                                        gl.id,
                                        run.size,
                                        k,
                                        [l.pos[0] + gl.pos[0], l.pos[1] + gl.pos[1]],
                                        base,
                                    );
                                    q.incomplete |= partial;
                                    q.glyphs.extend(quad);
                                }
                            }
                        }
                        self.pending |= q.incomplete;
                        built.bands.insert(b, q);
                        built.bands.get_mut(&b).unwrap()
                    }
                };
                band.used = true;
                solid.extend(band.solid.iter().map(|q| Quad {
                    rect: [q.rect[0] + x, q.rect[1] + y, q.rect[2], q.rect[3]],
                    ..*q
                }));
                for &(_, r, current) in marks.iter().filter(|m| m.0 == b) {
                    let (c, a) = if current {
                        ([1.0, 0.55, 0.1], 0.6)
                    } else {
                        ([1.0, 0.85, 0.2], 0.45)
                    };
                    solid.push(Quad::solid(
                        [r[0] + x, r[1] + y, r[2], r[3]],
                        scaled(target_color([c[0], c[1], c[2], 1.0], self.srgb), a),
                    ));
                }
                text.extend(band.glyphs.iter().map(|q| Quad {
                    rect: [q.rect[0] + x, q.rect[1] + y, q.rect[2], q.rect[3]],
                    ..*q
                }));
                for o in laid.objects.iter().filter(|o| o.band == b) {
                    solid.extend(object_quad(
                        ctx,
                        o,
                        [x, y],
                        ink,
                        dark,
                        &self.sizes,
                        &self.diagrams,
                        side_cap,
                    ));
                }
            }
            // Every shadow first, so a later sheet's shadow never darkens an earlier sheet.
            for &r in &sheets {
                ctx.frame_shadow(r, self.srgb);
            }
            for &r in &sheets {
                ctx.quads.push(Quad::rounded(r, FRAME_RADIUS, paper));
            }
            ctx.quads.extend(solid);
            ctx.quads.extend(text);
        }
    }

    /// Lifts the on-screen quad caches out while a thumbnail is prepared.
    pub(crate) fn set_aside(&mut self) -> Aside {
        Aside {
            built: std::mem::take(&mut self.built),
            marks: std::mem::take(&mut self.marks),
            pending: std::mem::take(&mut self.pending),
        }
    }

    /// Puts them back; whether the thumbnail was short of glyphs.
    pub(crate) fn restore(&mut self, aside: Aside) -> bool {
        self.built = aside.built;
        self.marks = aside.marks;
        std::mem::replace(&mut self.pending, aside.pending)
    }

    pub fn end_frame(&mut self, flow: &Flow) {
        self.built.retain(|_, b| std::mem::take(&mut b.used));
        for b in self.built.values_mut() {
            b.bands.retain(|_, q| std::mem::take(&mut q.used));
        }
        self.marks.retain(|id, _| flow.contains(*id));
    }

    pub fn chrome(
        &mut self,
        doc: &mut Document,
        session: &mut Session,
        window: &mut Window,
        cx: &mut Context<CanvasView>,
    ) -> Option<AnyElement> {
        let (el, export) = self.chrome.view(doc, session, window, cx);
        if let Some((id, format)) = export {
            let colors = Palette::of(doc);
            self.export(id, format, doc, &colors, &session.flow, cx);
        }
        el
    }

    #[cfg(target_family = "wasm")]
    fn export(
        &mut self,
        _: BlockId,
        _: Format,
        _: &Document,
        _: &Palette,
        _: &Flow,
        _: &mut Context<CanvasView>,
    ) {
    }

    // ponytail: the file dialog opens in the home folder and the result is only logged; add a toast and a remembered folder with the app's notification UI.
    #[cfg(not(target_family = "wasm"))]
    fn export(
        &mut self,
        id: BlockId,
        format: Format,
        doc: &Document,
        palette: &Palette,
        flow: &Flow,
        cx: &mut Context<CanvasView>,
    ) {
        let Some((_, el)) = doc.find_block(id) else {
            return;
        };
        let BlockKind::Page(page) = &el.kind else {
            return;
        };
        let (page, width, palette) = (page.clone(), el.rect[2], palette.clone());
        let (stem, ext) = (
            export::file_stem(&page.name),
            if format == Format::Pdf { "pdf" } else { "md" },
        );
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let picked = cx.prompt_for_new_path(&home, Some(&format!("{stem}.{ext}")));
        let (sizes, blobs, slots, over, flow) = (
            self.sizes.clone(),
            doc.blobs.clone(),
            doc.page_slots(id),
            export::overlays(doc, id),
            flow.clone(),
        );
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let bg = cx.background_executor();
            let written = if format == Format::Markdown {
                let md = match page.nodes.last() {
                    Some(last) => page.markdown(
                        Pos { node: 0, at: 0 },
                        Pos {
                            node: page.nodes.len() - 1,
                            at: last.text.len(),
                        },
                    ),
                    None => String::new(),
                };
                bg.spawn(async move { std::fs::write(&path, md).map_err(|e| e.to_string()) })
                    .await
            } else {
                // Diagrams and images are rendered first so layout knows their sizes.
                let mut jobs = pdf::jobs(&paras(&page.nodes), |b| blobs.get(b));
                jobs.extend(over.iter().filter_map(|o| {
                    if let export::Overlay::Latex { src, .. } = o {
                        Some(pdf::Job::Math {
                            src: src.clone(),
                            display: true,
                        })
                    } else {
                        None
                    }
                }));
                let s = sizes.clone();
                let pictures = bg.spawn(async move { pdf::prepare(jobs, &s) }).await;
                let g = geometry(width, &page);
                let (Some(laid), Some(shaper)) =
                    (flow.laid(id, &page, width, &slots), flow.shaper())
                else {
                    return;
                };
                let ink: Vec<_> = page
                    .ink
                    .iter()
                    .filter_map(|i| {
                        Some(export::Anchored {
                            ink: i,
                            origin: flow.origin(id, i.id)?,
                        })
                    })
                    .collect();
                let sheets = export::sheets(&laid, &g, &ink, &over, &palette, &*shaper);
                bg.spawn(async move {
                    let bytes = pdf::render(&sheets, &pictures)?;
                    std::fs::write(&path, bytes).map_err(|e| e.to_string())
                })
                .await
            };
            match written {
                Ok(()) => log::info!("exported page frame"),
                Err(e) => log::error!("page frame export failed: {e}"),
            }
        })
        .detach();
    }

    pub fn overlay(
        &mut self,
        doc: &mut Document,
        session: &mut Session,
        window: &mut Window,
        cx: &mut Context<CanvasView>,
    ) -> Option<AnyElement> {
        if session.settle(doc) {
            cx.notify();
        }
        if std::mem::take(&mut self.pending) {
            window.request_animation_frame();
        }
        // A new renderer is made for every note, but the keymap is the app's.
        if !cx.has_global::<KeysBound>() {
            cx.set_global(KeysBound);
            cx.bind_keys(ui::bindings());
        }

        let editing = session.editing().filter(|id| matches!(doc.find_block(*id), Some((_, e)) if matches!(e.kind, BlockKind::Page(_))));
        if editing != self.editing {
            self.editing = editing;
            self.state = None;
            session.flow.set_resizing(None);
            cx.notify();
        }
        let id = editing?;
        let block = doc.find_block(id)?.1;
        let (rect, (o, z)) = (session.block_rect(block), session.block_view(block));
        let laid = session.flow.laid_of(doc, id);
        let state = match self.state.clone() {
            Some(s) => s,
            None => {
                let at = session.take_edit_at().zip(laid.as_deref()).map(|(w, l)| {
                    let w = doc
                        .find_block(id)
                        .map_or(w, |(_, b)| session.to_layout(b, w));
                    l.hit([w[0] - rect[0], w[1] - rect[1]]).pos
                });
                let (ed, view) = (PageEdit::new(doc, id, at), cx.entity().downgrade());
                let state = cx.new(|cx| PageEditor::new(view, ed, cx.focus_handle()));
                let focus = state.read(cx).focus.clone();
                window.focus(&focus, cx);
                self.state = Some(state.clone());
                state
            }
        };
        let origin = [(rect[0] + o[0]) * z, (rect[1] + o[1]) * z];
        let BlockKind::Page(page) = &doc.find_block(id)?.1.kind else {
            return None;
        };
        let page_h = page.page_h - 2.0 * page.margin;
        state.update(cx, |s, _| {
            s.publish(doc);
            s.ed.laid = laid;
            s.ed.page_h = page_h;
            (s.origin, s.zoom) = (origin, z);
            s.shown = session.visible.unwrap_or_default();
            s.saved_colors = session.swatches.list(SwatchTool::Text);
        });
        if state.update(cx, |s, pcx| s.sync_popover(doc, window, pcx)) {
            cx.notify();
        }
        let (ink, paper) = (
            to_hsla(self.body, self.srgb),
            to_hsla(self.paper, self.srgb),
        );
        Some(state.read(cx).element(
            &state,
            doc,
            window,
            [origin[0], origin[1], rect[2] * z, rect[3] * z],
            ink,
            paper,
            cx,
        ))
    }
}
