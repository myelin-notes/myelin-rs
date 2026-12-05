use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use gpui::{AnyElement, AppContext, CaretAffinity, CaretPosition, Context, Entity, Font, SharedString, TextRun, Window, WindowTextSystem, black, font, px};
use myelin_core::{
    anchor::Slot,
    block::{Blobs, BlockId, BlockKind, Id, Layout, Page},
    doc::{Document, ElementHandle},
    node::{OBJECT, Pos},
};
use unicode_segmentation::UnicodeSegmentation;

use super::{PrepareCtx, RendererInit, text::{Glyphs, atlas::bucket, to_hsla}};
use crate::{palette::Palette, render::{Quad, target_color}, session::Session, textures::bucket as texture_bucket, view::CanvasView};
use super::latex;

pub mod anchor;
pub mod caret;
pub mod chrome;
pub mod export;
pub mod input;
pub mod keys;
pub mod highlight;
pub mod layout;
pub mod paginate;
pub mod para;
#[cfg(not(target_family = "wasm"))]
pub mod pdf;
pub mod search;
pub mod slash;
pub mod ui;
pub mod widget;

use input::PageEdit;
use layout::{Geometry, Glyph, Laid, Measure, ObjKind, ShapeCache, ShapedLine, ShapedRun, Shaper, layout_gaps, number_pages};
use para::{CALLOUT_TINT, OBJECT_CHAR, Style, Widget, paras};
use widget::{Sizes, Source};
use ui::PageEditor;
use chrome::{Chrome, Format};

const FAMILY: &str = ".SystemUIFont";
// ponytail: Menlo exists on Apple platforms only; other platforms fall back to gpui's default font until a bundled mono face exists.
pub(crate) const MONO: &str = "Menlo";
const MAX_LAYOUTS: usize = 64;
const LINK: [f32; 4] = [0.2, 0.45, 0.95, 1.0];

fn font_for(s: Style) -> Font {
    let f = font(if s.mono { MONO } else { FAMILY });
    let f = if s.bold { f.bold() } else { f };
    if s.italic { f.italic() } else { f }
}

struct Gpui<'a> {
    text: &'a WindowTextSystem,
    sizes: &'a Sizes,
    blobs: &'a Blobs,
    diagrams: &'a Diagrams,
}

/// The last picture drawn of a diagram and its natural size, kept while its source is edited and has no picture yet.
#[derive(Clone, Copy)]
struct Shown {
    key: u64,
    size: [f32; 2],
}

/// By the id of the diagram's node.
type Diagrams = HashMap<Id, Shown>;

impl Gpui<'_> {
    fn shape_raw(&self, text: &str, runs: &[(usize, Style)], size: f32, line_h: f32, width: f32) -> Vec<ShapedLine> {
        let run = |len: usize, s: Style, letter_spacing: Option<gpui::Pixels>| TextRun { len, font: font_for(s), color: black(), background_color: None, underline: None, strikethrough: None, letter_spacing };
        // An inline object is one no-break space whose advance is stretched to the object's width.
        let space = runs.iter().any(|(_, s)| s.obj != 0).then(|| {
            let lines = self.text.shape_text(SharedString::from(OBJECT_CHAR), px(size), &[run(OBJECT_CHAR.len(), Style::default(), None)], None, None).ok();
            lines.and_then(|l| l.visual_lines().first().map(|l| l.advance_width.as_f32())).unwrap_or(0.0)
        });
        let text_runs: Vec<_> = runs.iter().map(|(len, s)| run(*len, *s, space.filter(|_| s.obj != 0).map(|a| px(f32::from(s.obj) / 4.0 - a)))).collect();
        let Ok(shaped) = self.text.shape_text(SharedString::from(text.to_owned()), px(size), &text_runs, Some(px(width.max(1.0))), None) else { return Vec::new() };
        let runs_in = runs;
        let top = (line_h - shaped.ascent().as_f32() - shaped.descent().as_f32()) / 2.0 + shaped.ascent().as_f32();
        let mut starts = vec![0];
        for (len, _) in runs_in {
            starts.push(starts.last().unwrap() + len);
        }
        shaped
            .visual_lines()
            .iter()
            .map(|line| {
                let runs = shaped
                    .fragments_for_line(line)
                    .iter()
                    .map(|f| {
                        let (a, b) = (starts[f.source_run], starts[f.source_run + 1]);
                        let glyphs = f.glyphs.iter().filter(|g| !g.is_emoji);
                        ShapedRun {
                            font: f.font_id.0,
                            style: runs_in[f.source_run].1,
                            text: a.max(line.text_range.start)..b.min(line.text_range.end),
                            glyphs: glyphs.map(|g| Glyph { id: g.id.0, pos: [line.offset.as_f32() + g.position.x.as_f32(), top + g.position.y.as_f32()] }).collect(),
                        }
                    })
                    .collect();
                let range = line.text_range.clone();
                let mut stops: Vec<_> = text[range.clone()]
                    .grapheme_indices(true)
                    .map(|(i, _)| range.start + i)
                    .filter_map(|i| Some((i, shaped.visual_position_for_byte_index(i, px(line_h))?.x.as_f32())))
                    .collect();
                // The line's end is the upstream side of a wrap boundary, which the downstream lookup above would put on the next line.
                let end = CaretPosition { index: range.end, affinity: CaretAffinity::Upstream };
                stops.extend(shaped.visual_position_for_caret(end, px(line_h)).map(|p| (range.end, p.x.as_f32())));
                if stops.is_empty() {
                    stops.push((range.start, line.offset.as_f32()));
                }
                // shortcut: left-to-right alignment only; honour right-aligned and RTL lines when text alignment is exposed.
                ShapedLine { text: range, width: line.advance_width.as_f32(), runs, stops }
            })
            .collect()
    }
}

impl Shaper for Gpui<'_> {
    fn shape(&self, text: &str, runs: &[(usize, Style)], size: f32, line_h: f32, width: f32) -> Vec<ShapedLine> {
        let objects: Vec<usize> = text.match_indices(OBJECT).map(|(i, _)| i).collect();
        if objects.is_empty() {
            return self.shape_raw(text, runs, size, line_h, width);
        }
        // An object is one byte in the node's text and a two-byte no-break space shaped; offsets are mapped back.
        let shaped = text.replace(OBJECT, OBJECT_CHAR);
        let widened: Vec<_> = runs.iter().map(|&(len, s)| (if s.obj != 0 { len * OBJECT_CHAR.len() } else { len }, s)).collect();
        let starts: Vec<usize> = objects.iter().enumerate().map(|(k, o)| o + k).collect();
        let back = |at: usize| at - starts.partition_point(|s| s + OBJECT_CHAR.len() <= at);
        let mut lines = self.shape_raw(&shaped, &widened, size, line_h, width);
        for l in &mut lines {
            l.text = back(l.text.start)..back(l.text.end);
            l.runs.iter_mut().for_each(|r| r.text = back(r.text.start)..back(r.text.end));
            l.stops.iter_mut().for_each(|s| s.0 = back(s.0));
        }
        lines
    }

    fn measure(&self, w: &Widget, id: Id) -> Measure {
        let size = |key| self.sizes.get(key).map_or(Measure::Pending, Measure::Size);
        match w {
            Widget::Mermaid(src) => layout::diagram_size(self.sizes.get(widget::key("mermaid", src, false)), widget::valid_mermaid(src), self.diagrams.get(&id).map(|s| s.size)),
            Widget::Figure { src, .. } => match widget::source(src) {
                Some(Source::Blob(id)) if self.blobs.get(id).is_none() => Measure::Failed,
                Some(_) => size(widget::key("image", src, false)),
                None => Measure::Failed,
            },
            _ => Measure::Failed,
        }
    }
}

struct Cached {
    sig: u64,
    laid: Arc<Laid>,
    shapes: ShapeCache,
    used: u64,
    /// Origins of the page's anchored elements, until the overlay hands them to the document.
    origins: Vec<(Id, [f32; 2])>,
    unsent: bool,
    /// Find matches on this page as (band, rect, is current), valid for the signature in `.0`.
    marks: (u64, Vec<(u32, [f32; 4], bool)>),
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
    bands: HashMap<u32, Band>,
    used: bool,
}

pub struct PageRenderer {
    system: Arc<WindowTextSystem>,
    laid: HashMap<BlockId, Cached>,
    built: HashMap<BlockId, Built>,
    tick: u64,
    heights: Vec<(BlockId, f32)>,
    editing: Option<BlockId>,
    state: Option<Entity<PageEditor>>,
    bound: bool,
    pending: bool,
    ink: [f32; 4],
    srgb: bool,
    sizes: Sizes,
    diagrams: HashMap<BlockId, Diagrams>,
    pub chrome: Chrome,
}

// GitHub light and dark, as the TS app's syntax tokens: comment, keyword, string, constant, type, function, tag.
const SYNTAX: [[[u8; 3]; 7]; 2] = [
    [[0x6e, 0x77, 0x81], [0xcf, 0x22, 0x2e], [0x0a, 0x30, 0x69], [0x05, 0x50, 0xae], [0x95, 0x38, 0x00], [0x82, 0x50, 0xdf], [0x11, 0x63, 0x29]],
    [[0x8b, 0x94, 0x9e], [0xff, 0x7b, 0x72], [0xa5, 0xd6, 0xff], [0x79, 0xc0, 0xff], [0xff, 0xa6, 0x57], [0xd2, 0xa8, 0xff], [0x7e, 0xe7, 0x87]],
];
const CALLOUT_RGB: [[u8; 3]; 7] = [[8, 109, 221], [0, 191, 188], [8, 185, 78], [236, 117, 0], [233, 49, 71], [120, 82, 238], [158, 158, 158]];

/// sRGB (0..=255) of a `Style::tint`, or `None` for the ink.
pub fn tint_rgb(tint: u8, dark: bool) -> Option<[f32; 3]> {
    match tint {
        1..=7 => Some(SYNTAX[usize::from(dark)][usize::from(tint) - 1].map(f32::from)),
        CALLOUT_TINT.. => {
            // Mixed toward the text colour so titles stay legible on both light and dark pages.
            let (rgb, ink) = (CALLOUT_RGB[usize::from(tint - CALLOUT_TINT).min(6)], if dark { 230.0 } else { 26.0 });
            Some(rgb.map(|v| f32::from(v) * 0.75 + ink * 0.25))
        }
        _ => None,
    }
}

/// Target-space colour of a `Style::tint`, or `None` for the ink.
fn tint_color(tint: u8, dark: bool, srgb: bool) -> Option<[f32; 4]> {
    tint_rgb(tint, dark).map(|c| target_color([c[0] / 255.0, c[1] / 255.0, c[2] / 255.0, 1.0], srgb))
}

fn geometry(w: f32, p: &Page) -> Geometry {
    Geometry { width: w, page_h: p.page_h, margin: p.margin, continuous: p.layout == Layout::Continuous }
}

fn lay_out(page: &Page, g: &Geometry, slots: &[Slot], shaper: &Gpui, cache: &mut ShapeCache) -> Laid {
    let mut laid = layout_gaps(&page.nodes, g, &anchor::gaps(slots), shaper, cache);
    if page.page_numbers {
        number_pages(&mut laid, g, shaper);
    }
    laid
}

fn scaled(c: [f32; 4], a: f32) -> [f32; 4] {
    c.map(|v| v * a)
}

/// Paper is the theme's ink inverted, kept off pure black and white.
fn paper(ink: [f32; 4]) -> [f32; 4] {
    let c = |v: f32| (1.0 - v) * 0.94 + 0.03;
    [c(ink[0]), c(ink[1]), c(ink[2]), 1.0]
}

/// The picture of an object, or a stand-in until its texture is ready; the textures render on the background executor.
fn object_quad(ctx: &mut PrepareCtx, o: &layout::Object, at: [f32; 2], ink: [f32; 4], dark: bool, sizes: &Sizes, diagrams: &mut Diagrams, side_cap: f32) -> Option<Quad> {
    let rect = [at[0] + o.rect[0], at[1] + o.rect[1], o.rect[2], o.rect[3]];
    let ppu = ctx.px_per_unit();
    let stand_in = || Some(Quad::solid(rect, scaled(ink, 0.06)));
    match &o.kind {
        ObjKind::Missing => Some(Quad::solid(rect, [0.18, 0.02, 0.02, 0.2])),
        ObjKind::Math { src, display } => {
            let f = latex::formula(src, *display)?;
            let b = latex::fit_bucket(f.size, ppu * rect[2] / f.size[0], side_cap);
            let list = f.list.clone();
            ctx.textures.request(f.key, b, move || latex::rasterize(&list, b));
            match ctx.textures.best(f.key, b) {
                Some(e) => Some(Quad { tint: ink, ..Quad::textured(rect, e.key, 1.0) }),
                None if *display => stand_in(),
                None => None,
            }
        }
        ObjKind::Mermaid(src) => {
            let nat = sizes.get(widget::key("mermaid", src, false));
            let b = texture_bucket(ppu * nat.map_or(1.0, |n| rect[2] / n[0]));
            let (k, s, sz) = (widget::key("mermaid", src, dark), src.clone(), sizes.clone());
            ctx.textures.request(k, b, move || widget::render_mermaid(&s, dark, b, &sz));
            if let Some(e) = ctx.textures.best(k, b) {
                if let Some(size) = nat {
                    diagrams.insert(o.id, Shown { key: k, size });
                }
                return Some(Quad::textured(rect, e.key, 1.0));
            }
            let shown = diagrams.get(&o.id).and_then(|s| ctx.textures.best(s.key, texture_bucket(ppu * rect[2] / s.size[0])));
            shown.map(|e| Quad::textured(rect, e.key, 1.0)).or_else(stand_in)
        }
        // ponytail: a file that fails to decode keeps its placeholder box (the texture cache does not report failures).
        ObjKind::Image(src) => {
            let k = widget::key("image", src, false);
            let sz = sizes.clone();
            match widget::source(src) {
                Some(Source::Blob(id)) => {
                    if let Some(bytes) = ctx.blobs.get(id) {
                        ctx.textures.request(k, 0, move || widget::decode_image(&bytes, k, &sz));
                    }
                }
                Some(Source::File(path)) => {
                    let path = path.to_owned();
                    ctx.textures.request(k, 0, move || widget::decode_image(&std::fs::read(path).ok()?, k, &sz));
                }
                None => {}
            }
            ctx.textures.best(k, 0).map(|e| Quad::textured(rect, e.key, 1.0)).or_else(stand_in)
        }
    }
}

impl PageRenderer {
    pub fn new(init: &RendererInit) -> Self {
        Self {
            system: init.text_system.clone(),
            laid: HashMap::new(),
            built: HashMap::new(),
            tick: 0,
            heights: Vec::new(),
            editing: None,
            state: None,
            bound: false,
            pending: false,
            ink: [0.0, 0.0, 0.0, 1.0],
            srgb: init.format.is_srgb(),
            sizes: Sizes::default(),
            diagrams: HashMap::new(),
            chrome: Chrome::default(),
        }
    }

    pub fn prepare(&mut self, ctx: &mut PrepareCtx, glyphs: &mut Glyphs) {
        self.tick += 1;
        self.ink = ctx.color(0);
        let ppu = ctx.px_per_unit();
        let (vmin, vmax) = ([-ctx.offset[0], -ctx.offset[1]], [-ctx.offset[0] + ctx.viewport_px[0] / ppu, -ctx.offset[1] + ctx.viewport_px[1] / ppu]);
        let (ink, paper) = (self.ink, paper(self.ink));
        let dark = ctx.dark;
        let find = self.chrome.find();
        let cur = find.cur;
        let none = Diagrams::new();
        let side_cap = ctx.device.limits().max_texture_dimension_2d.min(4096) as f32;
        let zk = (ppu.log2() * 8.0).round() as i32;
        for it in ctx.blocks {
            let BlockKind::Page(page) = &it.el.kind else { continue };
            let id = it.el.id;
            let [x, y, w, h] = it.rect;
            let g = geometry(w, page);
            let mut hasher = DefaultHasher::new();
            (w.to_bits(), page.page_h.to_bits(), page.margin.to_bits(), g.continuous, page.page_numbers, self.sizes.version()).hash(&mut hasher);
            page.nodes.iter().for_each(|n| (n.id, n.rev).hash(&mut hasher));
            let slots = ctx.slots.get(&id).map_or(&[][..], Vec::as_slice);
            slots.iter().for_each(|s| (s.id, s.node, s.gap.map(f32::to_bits)).hash(&mut hasher));
            let lsig = hasher.finish();
            let cached = self.laid.entry(id).or_insert_with(|| Cached { sig: !lsig, shapes: ShapeCache::default(), laid: Arc::default(), used: 0, origins: Vec::new(), unsent: false, marks: (0, Vec::new()) });
            if cached.sig != lsig {
                // ponytail: every node is turned into a para and flowed per change; only shaping is cached per node. Upgrade: reuse the paras of nodes whose rev is unchanged.
                let shaper = Gpui { text: &self.system, sizes: &self.sizes, blobs: ctx.blobs, diagrams: self.diagrams.get(&id).unwrap_or(&none) };
                cached.laid = Arc::new(lay_out(page, &g, slots, &shaper, &mut cached.shapes));
                cached.origins = anchor::origins(slots, &cached.laid);
                (cached.sig, cached.unsent) = (lsig, true);
            }
            cached.used = self.tick;
            let mut hasher = DefaultHasher::new();
            (lsig, find.version, find.open).hash(&mut hasher);
            if cached.marks.0 != hasher.finish() {
                let hits = find.hits.iter().enumerate().filter(|(_, h)| find.open && h.block == id);
                let marks = hits.flat_map(|(i, h)| h.at.rects(&cached.laid).into_iter().map(move |(b, r)| (b, r, i == cur))).collect();
                cached.marks = (hasher.finish(), marks);
            }
            let laid = &cached.laid;
            if (laid.height - h).abs() > 0.01 {
                self.heights.push((id, laid.height));
            }

            let mut hasher = DefaultHasher::new();
            (lsig, ink.map(f32::to_bits), glyphs.generation(), zk).hash(&mut hasher);
            let sig = hasher.finish();
            let built = self.built.entry(id).or_default();
            if built.sig != sig {
                *built = Built { sig, ..Built::default() };
            }
            built.used = true;

            let page_top = |b: u32| b as f32 * if g.continuous { g.page_h } else { g.page_h + Page::GAP };
            let bands = if g.continuous { (laid.height / g.page_h).ceil() as u32 } else { laid.pages };
            let (mut solid, mut text, mut paper_drawn) = (Vec::new(), Vec::new(), false);
            for b in 0..bands {
                let top = page_top(b);
                // A continuous band's lines sit one margin below its nominal top.
                let bottom = top + g.page_h + if g.continuous { g.margin } else { 0.0 };
                if x > vmax[0] || x + w < vmin[0] || y + top > vmax[1] || y + bottom < vmin[1] {
                    continue;
                }
                if !g.continuous || !std::mem::replace(&mut paper_drawn, true) {
                    let rect = if g.continuous { [x, y, w, laid.height] } else { [x, y + top, w, g.page_h] };
                    solid.push(Quad::solid(rect, paper));
                    let edge = scaled(ink, 0.18);
                    solid.extend([[rect[0], rect[1], rect[2], 1.0], [rect[0], rect[1] + rect[3] - 1.0, rect[2], 1.0], [rect[0], rect[1], 1.0, rect[3]], [rect[0] + rect[2] - 1.0, rect[1], 1.0, rect[3]]].map(|r| Quad::solid(r, edge)));
                }
                let band = match built.bands.get_mut(&b).filter(|q| !q.incomplete) {
                    Some(q) => q,
                    None => {
                        let mut q = Band { solid: Vec::new(), glyphs: Vec::new(), incomplete: false, used: true };
                        for d in laid.decos.iter().filter(|d| d.band == b) {
                            let c = if d.link { LINK } else { tint_color(d.tint, dark, self.srgb).unwrap_or(ink) };
                            q.solid.push(Quad::solid(d.rect, scaled(c, d.alpha)));
                        }
                        let cells = laid.cells.iter().map(|c| &c.line).filter(|l| l.band == b);
                        let numbers = laid.numbers.iter().filter(|l| l.band == b);
                        for l in laid.bands.get(b as usize).into_iter().flat_map(|r| &laid.lines[r.clone()]).chain(cells).chain(numbers) {
                            for run in &l.runs {
                                let k = bucket(run.size * ppu);
                                let base = tint_color(run.style.tint, dark, self.srgb).unwrap_or(if run.style.link { LINK } else { ink });
                                for gl in &run.glyphs {
                                    let (quad, partial) = glyphs.quad(ctx.queue, run.font, gl.id, run.size, k, [l.pos[0] + gl.pos[0], l.pos[1] + gl.pos[1]], base);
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
                solid.extend(band.solid.iter().map(|q| Quad { rect: [q.rect[0] + x, q.rect[1] + y, q.rect[2], q.rect[3]], ..*q }));
                for &(_, r, current) in cached.marks.1.iter().filter(|m| m.0 == b) {
                    let (c, a) = if current { ([1.0, 0.55, 0.1], 0.6) } else { ([1.0, 0.85, 0.2], 0.45) };
                    solid.push(Quad::solid([r[0] + x, r[1] + y, r[2], r[3]], scaled(target_color([c[0], c[1], c[2], 1.0], self.srgb), a)));
                }
                text.extend(band.glyphs.iter().map(|q| Quad { rect: [q.rect[0] + x, q.rect[1] + y, q.rect[2], q.rect[3]], ..*q }));
                for o in laid.objects.iter().filter(|o| o.band == b) {
                    solid.extend(object_quad(ctx, o, [x, y], ink, dark, &self.sizes, self.diagrams.entry(id).or_default(), side_cap));
                }
            }
            ctx.quads.extend(solid);
            ctx.quads.extend(text);
        }
    }

    pub fn end_frame(&mut self) {
        self.built.retain(|_, b| std::mem::take(&mut b.used));
        for b in self.built.values_mut() {
            b.bands.retain(|_, q| std::mem::take(&mut q.used));
        }
        self.diagrams.retain(|id, _| self.laid.contains_key(id));
        if self.laid.len() > MAX_LAYOUTS {
            let mut used: Vec<u64> = self.laid.values().map(|c| c.used).collect();
            used.sort_unstable();
            let cutoff = used[used.len() / 2];
            self.laid.retain(|_, c| c.used >= cutoff);
        }
    }

    pub fn chrome(&mut self, doc: &mut Document, session: &mut Session, window: &mut Window, cx: &mut Context<CanvasView>) -> Option<AnyElement> {
        let (el, export) = self.chrome.view(doc, session, window, cx);
        if let Some((id, format)) = export {
            self.export(id, format, doc, &session.palette, cx);
        }
        el
    }

    #[cfg(target_family = "wasm")]
    fn export(&mut self, _: BlockId, _: Format, _: &Document, _: &Palette, _: &mut Context<CanvasView>) {}

    // ponytail: the file dialog opens in the home folder and the result is only logged; add a toast and a remembered folder with the app's notification UI.
    #[cfg(not(target_family = "wasm"))]
    fn export(&mut self, id: BlockId, format: Format, doc: &Document, palette: &Palette, cx: &mut Context<CanvasView>) {
        let Some((_, el)) = doc.find_block(id) else { return };
        let BlockKind::Page(page) = &el.kind else { return };
        let (page, width, palette) = (page.clone(), el.rect[2], palette.clone());
        let (stem, ext) = (export::file_stem(&page.name), if format == Format::Pdf { "pdf" } else { "md" });
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(std::path::PathBuf::from).unwrap_or_default();
        let picked = cx.prompt_for_new_path(&home, Some(&format!("{stem}.{ext}")));
        let (system, sizes, blobs, slots, over) = (self.system.clone(), self.sizes.clone(), doc.blobs.clone(), doc.page_slots(id), export::overlays(doc, id));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            let bg = cx.background_executor();
            let written = if format == Format::Markdown {
                let md = match page.nodes.last() {
                    Some(last) => page.markdown(Pos { node: 0, at: 0 }, Pos { node: page.nodes.len() - 1, at: last.text.len() }),
                    None => String::new(),
                };
                bg.spawn(async move { std::fs::write(&path, md).map_err(|e| e.to_string()) }).await
            } else {
                // Diagrams and images are rendered first so layout knows their sizes.
                let mut jobs = pdf::jobs(&paras(&page.nodes), |b| blobs.get(b));
                jobs.extend(over.iter().filter_map(|o| if let export::Overlay::Latex { src, .. } = o { Some(pdf::Job::Math { src: src.clone(), display: true }) } else { None }));
                let s = sizes.clone();
                let pictures = bg.spawn(async move { pdf::prepare(jobs, &s) }).await;
                let g = geometry(width, &page);
                let none = Diagrams::new();
                let shaper = Gpui { text: &system, sizes: &sizes, blobs: &blobs, diagrams: &none };
                let laid = lay_out(&page, &g, &slots, &shaper, &mut ShapeCache::default());
                let origins = anchor::origins(&slots, &laid);
                let ink: Vec<_> = page.ink.iter().filter_map(|i| Some(export::Anchored { ink: i, origin: origins.iter().find(|o| o.0 == i.id)?.1 })).collect();
                let sheets = export::sheets(&laid, &g, &ink, &over, &palette, &shaper);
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

    /// An anchored element's origin as laid out this frame.
    pub fn origin(&self, page: BlockId, id: Id) -> Option<[f32; 2]> {
        self.laid.get(&page)?.origins.iter().find(|o| o.0 == id).map(|o| o.1)
    }

    pub fn overlay(&mut self, doc: &mut Document, session: &mut Session, window: &mut Window, cx: &mut Context<CanvasView>) -> Option<AnyElement> {
        let mut moved = false;
        for (id, c) in self.laid.iter_mut().filter(|(_, c)| c.unsent) {
            c.unsent = false;
            session.layouts.insert(*id, c.laid.clone());
            moved |= doc.set_origins(&c.origins);
        }
        if moved {
            cx.notify();
        }
        for (id, h) in self.heights.drain(..) {
            let Some((_, el)) = doc.find_block(id) else { continue };
            let mut rect = el.rect;
            if (rect[3] - h).abs() > 0.01 {
                rect[3] = h;
                doc.set_rect(&ElementHandle::Block(id), rect);
                cx.notify();
            }
        }
        if std::mem::take(&mut self.pending) {
            window.request_animation_frame();
        }
        if !std::mem::replace(&mut self.bound, true) {
            cx.bind_keys(ui::bindings());
        }

        let editing = session.editing().filter(|id| matches!(doc.find_block(*id), Some((_, e)) if matches!(e.kind, BlockKind::Page(_))));
        if editing != self.editing {
            self.editing = editing;
            self.state = None;
            cx.notify();
        }
        let id = editing?;
        let rect = session.block_rect(doc.find_block(id)?.1);
        let (o, z) = (session.camera.offset, session.camera.zoom);
        let laid = self.laid.get(&id).map(|c| c.laid.clone());
        let state = match self.state.clone() {
            Some(s) => s,
            None => {
                let at = session.take_edit_at().zip(laid.as_deref()).map(|(w, l)| l.hit([w[0] - rect[0], w[1] - rect[1]]).pos);
                let (ed, view) = (PageEdit::new(doc, id, at), cx.entity().downgrade());
                let state = cx.new(|cx| PageEditor::new(view, ed, cx.focus_handle()));
                let focus = state.read(cx).focus.clone();
                window.focus(&focus, cx);
                self.state = Some(state.clone());
                state
            }
        };
        let origin = [(rect[0] + o[0]) * z, (rect[1] + o[1]) * z];
        let BlockKind::Page(page) = &doc.find_block(id)?.1.kind else { return None };
        let page_h = page.page_h - 2.0 * page.margin;
        state.update(cx, |s, _| {
            s.publish(doc);
            s.ed.laid = laid;
            s.ed.page_h = page_h;
            (s.origin, s.zoom) = (origin, z);
        });
        if state.update(cx, |s, pcx| s.sync_popover(doc, window, pcx)) {
            cx.notify();
        }
        let (ink, paper) = (to_hsla(self.ink, self.srgb), to_hsla(paper(self.ink), self.srgb));
        Some(state.read(cx).element(&state, doc, window, [origin[0], origin[1], rect[2] * z, rect[3] * z], ink, paper))
    }
}
