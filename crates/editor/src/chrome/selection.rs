use gpui::{Anchor, Context, IntoElement, ParentElement, Render, Styled, Window, anchored, deferred, div, point, px, prelude::*};
use myelin_core::{
    block::BlockKind,
    doc::{Document, ElementHandle},
};
use ui::{Button, Icon, IconButton, Item, Layout, Menu, Popover, Separator, Size, Slider, Stepper, Swatch, Theme, Toolbar, Variant};

use super::{kit, sample};
use crate::session::Session;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelKind {
    Ink,
    Text,
    Latex,
    Pdf,
    Page,
}

/// The selection's screen rect (x, y, w, h) and what it holds.
pub fn read(session: &Session, doc: &Document) -> Option<([f32; 4], SelKind)> {
    let (e, r) = session.selected_rect(doc)?;
    let (o, z) = (session.camera.offset, session.camera.zoom);
    let kind = match &e {
        ElementHandle::Block(id) => match &doc.find_block(*id)?.1.kind {
            BlockKind::Page(_) => SelKind::Page,
            BlockKind::Text { .. } => SelKind::Text,
            BlockKind::Latex { .. } => SelKind::Latex,
            BlockKind::Pdf { .. } => SelKind::Pdf,
        },
        _ => SelKind::Ink,
    };
    Some((([(r[0] + o[0]) * z, (r[1] + o[1]) * z, r[2] * z, r[3] * z]), kind))
}

/// Whether the bar fits above a selection whose top edge is `top`.
fn fits_above(top: f32, height: f32, gap: f32, margin: f32) -> bool {
    top - height - gap >= margin
}

pub struct SelectionBar {
    sel: Option<([f32; 4], SelKind)>,
}

impl SelectionBar {
    pub fn new() -> Self {
        Self { sel: None }
    }

    pub fn set(&mut self, sel: Option<([f32; 4], SelKind)>, cx: &mut Context<Self>) {
        self.sel = sel;
        cx.notify();
    }
}

fn swatches(prefix: &'static str, palette: &'static [sample::Rgb]) -> Popover {
    Popover::new(format!("{prefix}.popover"), "Color", move |_, cx| {
        let th = Theme::get(cx);
        let mut row = div().flex().flex_wrap().gap(th.space(Layout::get(cx)).sm).max_w(th.recipes.menu.min_width);
        for (i, c) in palette.iter().enumerate() {
            row = row.child(Swatch::new(format!("{prefix}.{i}"), "Color", *c).selected(i == 0));
        }
        kit::frame(false, &format!("{prefix}.popover").into(), "Color", row, cx)
    })
}

impl Render for SelectionBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(([x, y, w, _h], kind)) = self.sel else { return div().into_any_element() };
        let th = Theme::get(cx);
        let layout = Layout::get(cx);
        let sp = th.space(layout);
        let id = "canvas.selection";
        let div_ = || Separator::vertical();
        let mut bar = Toolbar::new(id, "Selection order");
        match kind {
            SelKind::Text => {
                let mut fonts = Menu::new(format!("{id}.font.menu"));
                for (i, f) in sample::FONTS.iter().enumerate() {
                    fonts = fonts.item(Item::new(format!("{id}.font.menu.{i}"), *f).radio(i == 0));
                }
                bar = bar
                    .child(IconButton::new(format!("{id}.bold"), Icon::Bold, "Bold").size(Size::Sm).keep_focus())
                    .child(IconButton::new(format!("{id}.italic"), Icon::Italic, "Italic").size(Size::Sm).keep_focus())
                    .child(fonts.dropdown(Button::new(format!("{id}.font"), sample::FONTS[0]).icon(Icon::Type).icon_end(Icon::ChevronDown).variant(Variant::Ghost).size(Size::Sm), window, cx))
                    .child(Stepper::new(format!("{id}.size"), "Font size").value(20).range(12, 72, 2))
                    .child(swatches("canvas.selection.text-color", sample::TEXT_COLORS).trigger(
                        Button::new(format!("{id}.color"), "Color").icon_only(Icon::Palette).variant(Variant::Ghost).size(Size::Sm),
                        window,
                        cx,
                    ))
                    .child(div_());
            }
            SelKind::Latex => {
                bar = bar.child(Stepper::new(format!("{id}.size"), "Font size").value(20).range(12, 72, 2)).child(div_());
            }
            SelKind::Ink => {
                let stroke = Popover::new("canvas.selection.stroke.popover", "Stroke", |_, cx| {
                    let th = Theme::get(cx);
                    let sp = th.space(Layout::get(cx));
                    let mut row = div().flex().flex_wrap().gap(sp.sm);
                    for (i, c) in sample::PEN_COLORS.iter().enumerate() {
                        row = row.child(Swatch::new(format!("canvas.selection.stroke.color.{i}"), "Color", *c).large().selected(i == 0));
                    }
                    let body = div()
                        .flex()
                        .flex_col()
                        .gap(sp.md)
                        .min_w(th.recipes.menu.min_width)
                        .child(kit::labelled("Color", &th, row))
                        .child(kit::labelled("Stroke", &th, Slider::new("canvas.selection.stroke.size", "Stroke").range(1., 60., 1.).value(3.)));
                    kit::frame(false, &"canvas.selection.stroke.popover".into(), "Stroke", body, cx)
                });
                bar = bar.child(stroke.trigger(Button::new(format!("{id}.stroke"), "Stroke").icon_only(Icon::Brush).variant(Variant::Ghost).size(Size::Sm), window, cx)).child(div_());
            }
            SelKind::Pdf => {
                bar = bar
                    .child(IconButton::new(format!("{id}.page-previous"), Icon::ChevronLeft, "Previous page").size(Size::Sm).disabled(true))
                    .child(Button::new(format!("{id}.page"), "1 / 12").variant(Variant::Ghost).size(Size::Sm).tooltip("Go to page"))
                    .child(IconButton::new(format!("{id}.page-next"), Icon::ChevronRight, "Next page").size(Size::Sm))
                    .child(div_());
            }
            SelKind::Page => {
                bar = bar.child(IconButton::new(format!("{id}.frame-menu"), Icon::Ellipsis, "Open frame menu").size(Size::Sm).on_click(|e, w, cx| {
                    let at = e.position();
                    super::misc::frame_menu(gpui::Bounds::new(at, gpui::size(px(0.), px(0.))), w, cx)
                })).child(div_());
            }
        }
        bar = bar
            .child(IconButton::new(format!("{id}.lock"), Icon::Lock, "Lock").size(Size::Sm))
            .child(div_())
            .child(IconButton::new(format!("{id}.move-higher"), Icon::ArrowUp, "Move forward").size(Size::Sm))
            .child(IconButton::new(format!("{id}.move-lower"), Icon::ArrowDown, "Move backward").size(Size::Sm))
            .child(div_())
            .child(IconButton::new(format!("{id}.copy"), Icon::Copy, "Copy").size(Size::Sm))
            .child(IconButton::new(format!("{id}.cut"), Icon::Scissors, "Cut").size(Size::Sm))
            .child(div_())
            .child(IconButton::new(format!("{id}.delete"), Icon::Trash2, "Delete").size(Size::Sm));
        let (margin, gap) = (sp.lg.as_f32(), sp.md.as_f32());
        let height = (sp.control + th.recipes.toolbar.pad * 2.).as_f32();
        let cx_ = x + w / 2.;
        let (anchor, at) = if fits_above(y, height, gap, margin) {
            (Anchor::BottomCenter, point(px(cx_), px(y - gap)))
        } else {
            (Anchor::TopCenter, point(px(cx_), px(y + _h + gap)))
        };
        div()
            .absolute()
            .size_full()
            .child(deferred(anchored().anchor(anchor).position(at).snap_to_window_with_margin(sp.lg).child(div().occlude().child(bar))))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::fits_above;

    #[test]
    fn flips_below_when_the_top_has_no_room() {
        assert!(fits_above(200., 44., 10., 12.));
        assert!(!fits_above(60., 44., 10., 12.));
        assert!(fits_above(66., 44., 10., 12.));
    }
}
