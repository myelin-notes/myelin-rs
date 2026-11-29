use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex},
};

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Styled, Subscription, Window, colors::Colors, div, px};
use gpui_elements::editable_text::{EditableTextState, StringStorage, text_input};
use myelin_core::{
    doc::{Document, ElementHandle},
    block::{BlockId, BlockKind},
};
use ratex_layout::{LayoutOptions, layout as layout_box, to_display_list, validate_layout};
use ratex_parser::parser::parse;
use ratex_svg::{SvgOptions, render_to_svg};
use ratex_types::{color::Color, display_item::DisplayList, math_style::MathStyle};

use super::{RendererInit, PrepareCtx};
use crate::{
    render::Quad,
    session::Session,
    textures::{Raster, bucket},
    view::CanvasView,
};

#[cfg(test)]
mod tests;

/// World units per em at scale 1.
const EM: f32 = 16.0;
const MAX_SIDE: f32 = 4096.0;
const MAX_AREA: f32 = 8.0 * 1024.0 * 1024.0;
const MIN_BUCKET: i32 = -10;
const MAX_SRC: usize = 4096;
const MAX_KNOWN: usize = 4096;
const MAX_FORMULAS: usize = 1024;
const EDITOR_MIN_W: f32 = 240.0;

/// A laid-out formula; `size` is its natural size in world units and `ascent` the baseline's distance from the top.
pub(crate) struct Formula {
    pub key: u64,
    pub list: Arc<DisplayList>,
    pub size: [f32; 2],
    pub ascent: f32,
}

/// `layout` through a bounded cache shared by every page that shows the formula.
pub(crate) fn formula(src: &str, display: bool) -> Option<Arc<Formula>> {
    static CACHE: Mutex<Option<HashMap<u64, Option<Arc<Formula>>>>> = Mutex::new(None);
    let mut h = DefaultHasher::new();
    (src, display).hash(&mut h);
    let key = h.finish();
    if let Some(f) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).get(&key) {
        return f.clone();
    }
    let f = layout(src, display);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let map = cache.get_or_insert_with(HashMap::new);
    if map.len() >= MAX_FORMULAS {
        map.clear();
    }
    map.insert(key, f.clone());
    f
}

fn layout(src: &str, display: bool) -> Option<Arc<Formula>> {
    if src.trim().is_empty() || src.len() > MAX_SRC {
        return None;
    }
    // Input is untrusted; a parser or layout panic must not take the app down.
    let list = catch_unwind(AssertUnwindSafe(|| {
        let ast = parse(src).ok()?;
        let opts = LayoutOptions::default().with_style(if display { MathStyle::Display } else { MathStyle::Text }).with_color(Color::WHITE);
        let lbox = layout_box(&ast, &opts);
        validate_layout(&lbox).ok()?;
        Some(to_display_list(&lbox))
    }))
    .ok()??;
    let size = [list.width as f32 * EM, (list.height + list.depth) as f32 * EM];
    if !size.iter().all(|s| s.is_finite() && *s > 0.0 && *s < 1e5) {
        return None;
    }
    let mut h = DefaultHasher::new();
    ("latex", src, display).hash(&mut h);
    Some(Arc::new(Formula { key: h.finish(), size, ascent: list.height as f32 * EM, list: Arc::new(list) }))
}

/// Highest bucket at or below the ideal one whose raster fits the size caps.
pub(crate) fn fit_bucket(size: [f32; 2], px_per_unit: f32, side_cap: f32) -> i32 {
    let fits = |b: i32| {
        let (w, h) = (size[0] * 2f32.powi(b), size[1] * 2f32.powi(b));
        w <= side_cap && h <= side_cap && w * h <= MAX_AREA
    };
    let mut b = bucket(px_per_unit).max(MIN_BUCKET);
    while b > MIN_BUCKET && !fits(b) {
        b -= 1;
    }
    b
}

/// Renders the formula white on transparent at `2^bucket` pixels per natural world unit.
pub(crate) fn rasterize(list: &DisplayList, bucket: i32) -> Option<Raster> {
    let s = 2f32.powi(bucket);
    let w = ((list.width as f32 * EM * s).ceil() as u32).max(1);
    let h = (((list.height + list.depth) as f32 * EM * s).ceil() as u32).max(1);
    if w.max(h) as f32 > MAX_SIDE {
        return None;
    }
    let opts = SvgOptions { font_size: f64::from(EM), padding: 0.0, embed_glyphs: true, ..Default::default() };
    let svg = catch_unwind(AssertUnwindSafe(|| render_to_svg(list, &opts))).ok()?;
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)?;
    let t = resvg::tiny_skia::Transform::from_scale(w as f32 / tree.size().width(), h as f32 / tree.size().height());
    resvg::render(&tree, t, &mut pixmap.as_mut());
    Some(Raster { width: w, height: h, rgba: pixmap.take() })
}

/// The rect after the source changes: the new natural size times the block's current scale.
fn rescaled(rect: [f32; 4], old: Option<[f32; 2]>, new: [f32; 2]) -> [f32; 4] {
    let scale = old.map_or(1.0, |o| rect[2] / o[0]);
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    [rect[0], rect[1], new[0] * scale, new[1] * scale]
}

/// The rect after editing to `new`, rescaled from `size` (the last source that laid out); `None` if `new` doesn't lay out.
fn edited_rect(rect: [f32; 4], size: &mut Option<[f32; 2]>, new: &str) -> Option<[f32; 4]> {
    let new = layout(new, true)?.size;
    Some(rescaled(rect, size.replace(new), new))
}

struct CachedFormula {
    src: String,
    formula: Option<Arc<Formula>>,
}

struct EditSession {
    id: BlockId,
    state: Entity<EditableTextState>,
    was_focused: bool,
    /// Natural size of the last source that laid out, the baseline for the block's scale.
    size: Option<[f32; 2]>,
    _observe: Subscription,
}

pub struct LatexRenderer {
    known: HashMap<BlockId, CachedFormula>,
    session: Option<EditSession>,
}

impl LatexRenderer {
    pub fn new(_init: &RendererInit) -> Self {
        Self { known: HashMap::new(), session: None }
    }

    pub fn prepare(&mut self, ctx: &mut PrepareCtx) {
        // shortcut: entries of deleted blocks linger until this bound clears them.
        if self.known.len() > MAX_KNOWN {
            self.known.clear();
        }
        let side_cap = ctx.device.limits().max_texture_dimension_2d.min(MAX_SIDE as u32) as f32;
        for item in ctx.blocks {
            let BlockKind::Latex { src, color } = &item.el.kind else { continue };
            let known = match self.known.get_mut(&item.el.id) {
                Some(k) if k.src == *src => k,
                Some(k) => {
                    k.src = src.clone();
                    k.formula = layout(src, true);
                    k
                }
                None => self.known.entry(item.el.id).or_insert(CachedFormula { src: src.clone(), formula: layout(src, true) }),
            };
            let faint = ctx.color(*color).map(|c| c * 0.1);
            let Some(f) = &known.formula else {
                // Empty source is a neutral box, anything else that failed to lay out is reddish.
                let fill = if src.trim().is_empty() { faint } else { [0.18, 0.02, 0.02, 0.2] };
                ctx.quads.push(Quad::solid(item.rect, fill));
                continue;
            };
            let b = fit_bucket(f.size, ctx.px_per_unit() * item.rect[2] / f.size[0], side_cap);
            let list = f.list.clone();
            ctx.textures.request(f.key, b, move || rasterize(&list, b));
            ctx.quads.push(match ctx.textures.best(f.key, b) {
                Some(e) => Quad { tint: ctx.color(*color), ..Quad::textured(item.rect, e.key, 1.0) },
                None => Quad::solid(item.rect, faint),
            });
        }
    }

    pub fn overlay(&mut self, doc: &mut Document, session: &mut Session, window: &mut Window, cx: &mut Context<CanvasView>) -> Option<AnyElement> {
        let source = |doc: &Document, id: BlockId| match doc.find_block(id) {
            Some((_, e)) => match &e.kind {
                BlockKind::Latex { src, color } => Some((src.clone(), *color)),
                _ => None,
            },
            None => None,
        };
        let want = session.editing().filter(|id| source(doc, *id).is_some());
        if self.session.as_ref().map(|s| &s.id) != want.as_ref() {
            self.session = None;
            if let Some(id) = want {
                let (src, _) = source(doc, id)?;
                let state = cx.new(|cx| EditableTextState::new(StringStorage::from(src.as_str()), cx));
                let _observe = cx.observe(&state, |_, _, cx| cx.notify());
                let handle = state.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.session = Some(EditSession { id, state, was_focused: false, size: layout(&src, true).map(|f| f.size), _observe });
            }
        }
        let edit = self.session.as_mut()?;
        let (src, color) = source(doc, edit.id)?;
        let text = edit.state.read(cx).as_str();
        if text != src {
            if let Some((_, e)) = doc.find_block(edit.id)
                && let Some(rect) = edited_rect(e.rect, &mut edit.size, text)
            {
                doc.set_rect(&ElementHandle::Block(edit.id), rect);
            }
            doc.set_kind(edit.id, BlockKind::Latex { src: text.to_owned(), color });
        }
        // Escape and clicking elsewhere blur the input; that ends the edit.
        let focused = edit.state.read(cx).focus_handle(cx).is_focused(window);
        if focused {
            edit.was_focused = true;
        } else if edit.was_focused {
            session.set_editing(doc, None);
            return None;
        }

        let (_, e) = doc.find_block(edit.id)?;
        let r = session.block_rect(e);
        let (o, z) = (session.camera.offset, session.camera.zoom);
        let colors = Colors::for_appearance(window);
        Some(
            div()
                .absolute()
                .left(px((r[0] + o[0]) * z))
                .top(px((r[1] + r[3] + o[1]) * z + 6.0))
                .w(px((r[2] * z).max(EDITOR_MIN_W)))
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(colors.border)
                .bg(colors.container)
                .text_color(colors.text)
                .text_sm()
                .child(text_input("latex-src").state(edit.state.downgrade()).placeholder("LaTeX").caret_color(gpui::rgb_to_hsla(colors.text)).w_full())
                .into_any_element(),
        )
    }
}
