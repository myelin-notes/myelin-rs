use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use gpui::{AnyElement, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Styled, Subscription, Window, colors::Colors, div, px};
use gpui_elements::editable_text::{EditableTextState, StringStorage, actions::default_bindings, text_input};
use myelin_core::{
    canvas::Canvas,
    element::{ElementId, Kind},
};
use ratex_layout::{LayoutOptions, layout as layout_box, to_display_list, validate_layout};
use ratex_parser::parser::parse;
use ratex_svg::{SvgOptions, render_to_svg};
use ratex_types::{color::Color, display_item::DisplayList, math_style::MathStyle};

use super::{Init, Prepare};
use crate::{
    render::Quad,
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
const EDITOR_MIN_W: f32 = 240.0;

/// A laid-out formula; `size` is its natural size in world units.
struct Formula {
    key: u64,
    list: Arc<DisplayList>,
    size: [f32; 2],
}

fn layout(src: &str) -> Option<Arc<Formula>> {
    if src.trim().is_empty() || src.len() > MAX_SRC {
        return None;
    }
    // Input is untrusted; a parser or layout panic must not take the app down.
    let list = catch_unwind(AssertUnwindSafe(|| {
        let ast = parse(src).ok()?;
        let opts = LayoutOptions::default().with_style(MathStyle::Display).with_color(Color::WHITE);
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
    ("latex", src).hash(&mut h);
    Some(Arc::new(Formula { key: h.finish(), list: Arc::new(list), size }))
}

/// Highest bucket at or below the ideal one whose raster fits the size caps.
fn fit_bucket(size: [f32; 2], px_per_unit: f32, side_cap: f32) -> i32 {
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
fn rasterize(list: &DisplayList, bucket: i32) -> Option<Raster> {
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

/// The rect after the source changes: the new natural size times the element's current scale.
fn rescaled(rect: [f32; 4], old: Option<[f32; 2]>, new: [f32; 2]) -> [f32; 4] {
    let scale = old.map_or(1.0, |o| rect[2] / o[0]);
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    [rect[0], rect[1], new[0] * scale, new[1] * scale]
}

struct Known {
    src: String,
    formula: Option<Arc<Formula>>,
    /// Natural size of the last source that laid out, the baseline for the element's scale.
    size: Option<[f32; 2]>,
}

struct Session {
    id: ElementId,
    state: Entity<EditableTextState>,
    was_focused: bool,
    _observe: Subscription,
}

pub struct LatexLayer {
    known: HashMap<ElementId, Known>,
    resize: Vec<(ElementId, [f32; 4])>,
    session: Option<Session>,
    bound: bool,
}

impl LatexLayer {
    pub fn new(_init: &Init) -> Self {
        Self { known: HashMap::new(), resize: Vec::new(), session: None, bound: false }
    }

    pub fn prepare(&mut self, ctx: &mut Prepare) {
        // shortcut: entries of deleted elements linger until this bound clears them; the cost is one skipped rescale.
        if self.known.len() > MAX_KNOWN {
            self.known.clear();
        }
        let side_cap = ctx.device.limits().max_texture_dimension_2d.min(MAX_SIDE as u32) as f32;
        for item in ctx.elements {
            let Kind::Latex { src, color } = &item.el.kind else { continue };
            let known = match self.known.get_mut(&item.el.id) {
                Some(k) if k.src == *src => k,
                Some(k) => {
                    let formula = layout(src);
                    if let Some(f) = &formula {
                        let rect = rescaled(item.el.rect, k.size, f.size);
                        if rect != item.el.rect {
                            self.resize.push((item.el.id.clone(), rect));
                        }
                        k.size = Some(f.size);
                    }
                    k.src = src.clone();
                    k.formula = formula;
                    k
                }
                None => {
                    let formula = layout(src);
                    let size = formula.as_ref().map(|f| f.size);
                    self.known.entry(item.el.id.clone()).or_insert(Known { src: src.clone(), formula, size })
                }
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

    pub fn overlay(&mut self, canvas: &mut Canvas, window: &mut Window, cx: &mut Context<CanvasView>) -> Option<AnyElement> {
        if !self.resize.is_empty() {
            for (id, rect) in self.resize.drain(..) {
                canvas.doc.set_rect(&id, rect);
            }
            cx.notify();
        }
        if !self.bound {
            cx.bind_keys(default_bindings().as_keybindings(None));
            self.bound = true;
        }
        let source = |canvas: &Canvas, id: &str| match canvas.doc.find_element(id) {
            Some((_, e)) => match &e.kind {
                Kind::Latex { src, color } => Some((src.clone(), *color)),
                _ => None,
            },
            None => None,
        };
        let want = canvas.editing.clone().filter(|id| source(canvas, id).is_some());
        if self.session.as_ref().map(|s| &s.id) != want.as_ref() {
            if let Some(prev) = self.session.take()
                && source(canvas, &prev.id).is_some_and(|(src, _)| src.trim().is_empty())
            {
                canvas.doc.remove_element(&prev.id);
            }
            if let Some(id) = want {
                let (src, _) = source(canvas, &id)?;
                let state = cx.new(|cx| EditableTextState::new(StringStorage::from(src.as_str()), cx));
                let _observe = cx.observe(&state, |_, _, cx| cx.notify());
                let handle = state.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                self.session = Some(Session { id, state, was_focused: false, _observe });
            }
        }
        let session = self.session.as_mut()?;
        let (src, color) = source(canvas, &session.id)?;
        let text = session.state.read(cx).as_str();
        if text != src {
            let kind = Kind::Latex { src: text.to_owned(), color };
            canvas.doc.set_kind(&session.id, kind);
        }
        // Escape and clicking elsewhere blur the input; that ends the edit.
        let focused = session.state.read(cx).focus_handle(cx).is_focused(window);
        if focused {
            session.was_focused = true;
        } else if session.was_focused {
            canvas.stop_editing();
            return None;
        }

        let (_, e) = canvas.doc.find_element(&session.id)?;
        let r = canvas.element_rect(e);
        let (o, z) = (canvas.camera.offset, canvas.camera.zoom);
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
                .child(text_input("latex-src").state(session.state.downgrade()).placeholder("LaTeX").caret_color(gpui::rgb_to_hsla(colors.text)).w_full())
                .into_any_element(),
        )
    }
}
