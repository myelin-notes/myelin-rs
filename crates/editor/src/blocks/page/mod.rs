use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

use gpui::{
    AnyElement, ColorExt, Context, Font, IntoElement, ParentElement, SharedString, Styled, Subscription, CaretAffinity, CaretPosition, TextRun, Window, WindowTextSystem, black, div, font, px, relative,
};
use unicode_segmentation::UnicodeSegmentation;
use gpui_elements::editable_text::{EditableTextState, StringStorage, text_area};
use myelin_core::{
    block::{Block, BlockId, BlockKind, Layout, Page},
    doc::{Document, ElementHandle},
};

use super::{PrepareCtx, RendererInit, text::{Glyphs, atlas::bucket, to_hsla}};
use crate::{render::Quad, session::Session, view::CanvasView};

pub mod caret;
pub mod edit;
pub mod input;
pub mod keys;
pub mod layout;
pub mod markdown;
pub mod paginate;
pub mod slash;

use layout::{Geometry, Glyph, Laid, ShapeCache, ShapedLine, ShapedRun, Shaper, layout};
use markdown::Style;

const FAMILY: &str = ".SystemUIFont";
// ponytail: Menlo exists on Apple platforms only; other platforms fall back to gpui's default font until a bundled mono face exists.
const MONO: &str = "Menlo";
const MAX_LAYOUTS: usize = 64;
const SOURCE_SIZE: f32 = 15.0;

fn font_for(s: Style) -> Font {
    let f = font(if s.mono { MONO } else { FAMILY });
    let f = if s.bold { f.bold() } else { f };
    if s.italic { f.italic() } else { f }
}

struct Gpui<'a>(&'a WindowTextSystem);

impl Shaper for Gpui<'_> {
    fn shape(&self, text: &str, runs: &[(usize, Style)], size: f32, line_h: f32, width: f32) -> Vec<ShapedLine> {
        let text_runs: Vec<_> = runs
            .iter()
            .map(|(len, s)| TextRun { len: *len, font: font_for(*s), color: black(), background_color: None, underline: None, strikethrough: None, letter_spacing: None })
            .collect();
        let Ok(shaped) = self.0.shape_text(SharedString::from(text.to_owned()), px(size), &text_runs, Some(px(width.max(1.0))), None) else { return Vec::new() };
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

struct Cached {
    sig: u64,
    laid: Laid,
    shapes: ShapeCache,
    used: u64,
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
    edit_sub: Option<Subscription>,
    /// The markdown the edit box and the document last agreed on.
    synced: String,
    pending: bool,
    ink: [f32; 4],
    srgb: bool,
}

fn geometry(w: f32, p: &Page) -> Geometry {
    Geometry { width: w, page_h: p.page_h, margin: p.margin, continuous: p.layout == Layout::Continuous }
}

fn scaled(c: [f32; 4], a: f32) -> [f32; 4] {
    c.map(|v| v * a)
}

/// Paper is the theme's ink inverted, kept off pure black and white.
fn paper(ink: [f32; 4]) -> [f32; 4] {
    let c = |v: f32| (1.0 - v) * 0.94 + 0.03;
    [c(ink[0]), c(ink[1]), c(ink[2]), 1.0]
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
            edit_sub: None,
            synced: String::new(),
            pending: false,
            ink: [0.0, 0.0, 0.0, 1.0],
            srgb: init.format.is_srgb(),
        }
    }

    pub fn prepare(&mut self, ctx: &mut PrepareCtx, glyphs: &mut Glyphs) {
        self.tick += 1;
        self.ink = ctx.color(0);
        let ppu = ctx.px_per_unit();
        let (vmin, vmax) = ([-ctx.offset[0], -ctx.offset[1]], [-ctx.offset[0] + ctx.viewport_px[0] / ppu, -ctx.offset[1] + ctx.viewport_px[1] / ppu]);
        let (ink, paper) = (self.ink, paper(self.ink));
        let zk = (ppu.log2() * 8.0).round() as i32;
        for it in ctx.blocks {
            let BlockKind::Page(page) = &it.el.kind else { continue };
            let id = it.el.id;
            let [x, y, w, h] = it.rect;
            let g = geometry(w, page);
            let mut hasher = DefaultHasher::new();
            (&page.text, w.to_bits(), page.page_h.to_bits(), page.margin.to_bits(), g.continuous).hash(&mut hasher);
            let lsig = hasher.finish();
            let cached = self.laid.entry(id).or_insert_with(|| Cached { sig: !lsig, shapes: ShapeCache::default(), laid: Laid { paras: Vec::new(), lines: Vec::new(), decos: Vec::new(), bands: Vec::new(), pages: 1, height: 0.0 }, used: 0 });
            if cached.sig != lsig {
                cached.laid = layout(markdown::parse(&page.text), &g, &Gpui(&self.system), &mut cached.shapes);
                cached.sig = lsig;
            }
            cached.used = self.tick;
            let laid = &cached.laid;
            if (laid.height - h).abs() > 0.01 {
                self.heights.push((id, laid.height));
            }

            let editing = self.editing == Some(id);
            let mut hasher = DefaultHasher::new();
            (lsig, ink.map(f32::to_bits), glyphs.generation(), zk, editing).hash(&mut hasher);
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
                            q.solid.push(Quad::solid(d.rect, scaled(ink, d.alpha)));
                        }
                        for l in laid.bands.get(b as usize).into_iter().flat_map(|r| &laid.lines[r.clone()]).filter(|_| !editing) {
                            for run in &l.runs {
                                let k = bucket(run.size * ppu);
                                for gl in &run.glyphs {
                                    let (quad, partial) = glyphs.quad(ctx.queue, run.font, gl.id, run.size, k, [l.pos[0] + gl.pos[0], l.pos[1] + gl.pos[1]], ink);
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
                text.extend(band.glyphs.iter().map(|q| Quad { rect: [q.rect[0] + x, q.rect[1] + y, q.rect[2], q.rect[3]], ..*q }));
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
        if self.laid.len() > MAX_LAYOUTS {
            let mut used: Vec<u64> = self.laid.values().map(|c| c.used).collect();
            used.sort_unstable();
            let cutoff = used[used.len() / 2];
            self.laid.retain(|_, c| c.used >= cutoff);
        }
    }

    // ponytail: editing shows the raw markdown in a plain text box over the frame (long sources overflow its bottom); upgrade is a custom element over the shared layout with live preview.
    pub fn overlay(&mut self, doc: &mut Document, session: &mut Session, window: &mut Window, cx: &mut Context<CanvasView>) -> Option<AnyElement> {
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

        let editing = session.editing().filter(|id| matches!(doc.find_block(*id), Some((_, e)) if matches!(e.kind, BlockKind::Page(_))));
        if editing != self.editing {
            self.editing = editing;
            self.edit_sub = None;
            cx.notify();
        }
        let id = editing?;
        let (_, el) = doc.find_block(id)?;
        let BlockKind::Page(page) = &el.kind else { return None };
        let (margin, rect, doc_text) = (page.margin, session.block_rect(el), page.text.clone());

        let key = SharedString::from(format!("page-edit-{id}"));
        let initial = doc_text.clone();
        let state = EditableTextState::use_keyed_init(key.clone(), window, cx, move |_, _| StringStorage::from(initial.as_str()));
        if self.edit_sub.is_none() {
            self.edit_sub = Some(cx.observe(&state, |_, _, cx| cx.notify()));
            self.synced.clone_from(&doc_text);
            state.update(cx, |s, cx| s.move_to(doc_text.len(), cx));
            window.focus(&gpui::Focusable::focus_handle(state.read(cx), cx), cx);
        }
        let typed = state.read(cx).as_str().to_owned();
        let mut doc_text = doc_text;
        if typed != self.synced {
            // Typing and a remote change can land in the same frame: rebase the keystroke onto the remote text.
            let (range, with) = edit::diff(&self.synced, &typed);
            let range = edit::map_caret(&self.synced, &doc_text, range.start)..edit::map_caret(&self.synced, &doc_text, range.end);
            doc.edit_page_text(id, range, with);
            if let Some((_, Block { kind: BlockKind::Page(p), .. })) = doc.find_block(id) {
                doc_text.clone_from(&p.text);
            }
        }
        if doc_text != typed {
            let caret = edit::map_caret(&typed, &doc_text, state.read(cx).selected_byte_range().end);
            state.update(cx, |s, cx| {
                s.emplace(&doc_text, cx);
                s.move_to(caret, cx);
            });
        }
        self.synced = doc_text;

        let (ink, paper) = (to_hsla(self.ink, self.srgb), to_hsla(paper(self.ink), self.srgb));
        let (o, z) = (session.camera.offset, session.camera.zoom);
        Some(
            div()
                .absolute()
                .left(px((rect[0] + o[0]) * z))
                .top(px((rect[1] + o[1]) * z))
                .w(px(rect[2] * z))
                .min_h(px(rect[3] * z))
                .p(px(margin * z))
                .bg(paper)
                .child(
                    text_area(key)
                        .state(state.downgrade())
                        .w_full()
                        .text_color(ink)
                        .text_size(px(SOURCE_SIZE * z))
                        .line_height(relative(1.5))
                        .whitespace_normal()
                        .caret_color(ink)
                        .selection_color(ink.opacity(0.3)),
                )
                .into_any_element(),
        )
    }
}
