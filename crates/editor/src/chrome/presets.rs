use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, div, px, prelude::*};
use ui::{Icon, Theme, ToolItem, Toolbar};

use super::sample::{self, Nib, Preset};

const BOX: f32 = 16.;

/// A preset's glyph: a round nib or a chisel bar, scaled by stroke, ringed with dashes when dashed.
/// `on_dark` is set on a selected (filled) item, where the adaptive ink must invert to stay visible.
pub fn mark(p: &Preset, th: &Theme, on_dark: bool) -> AnyElement {
    let (min, max, from, to) = match p.nib {
        Nib::Round => (1., 40., 4., 16.),
        Nib::Bar => (12., 60., 4., 12.),
    };
    let (from, to) = if p.dashed { (3., 9.) } else { (from, to) };
    let t = ((p.size as f32).clamp(min, max) - min) / (max - min);
    let thick = (from + t * (to - from)).round();
    let color = p.color.map_or(if on_dark { th.tokens.palette.on_primary } else { th.tokens.palette.fg }, sample::hsla);
    let nib = div().w(px(if p.nib == Nib::Bar { BOX } else { thick })).h(px(thick)).bg(color).border_1().border_color(th.tokens.palette.border).map(|d| {
        if p.nib == Nib::Bar { d.rounded(th.tokens.radius.xs) } else { d.rounded_full() }
    });
    let ring = div().size(px(BOX)).flex().items_center().justify_center();
    if p.dashed {
        ring.rounded_full().border_1().border_dashed().border_color(color).child(nib).into_any_element()
    } else {
        ring.child(nib).into_any_element()
    }
}

pub fn bar(th: &Theme, active: usize, pick: impl Fn(usize) -> Box<dyn Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App)>) -> impl IntoElement {
    let mut bar = Toolbar::new("canvas.presets", "Pen presets").child(
        div().flex().items_center().justify_center().size(th.recipes.toolbar.item_size).child(ui::icon(Icon::GripHorizontal).text_color(th.tokens.palette.muted)),
    );
    for (i, p) in sample::PRESETS.iter().enumerate() {
        bar = bar.child(ToolItem::new(format!("canvas.presets.{}", p.id), format!("{} · {}px", p.name, p.size), mark(p, th, i == active)).selected(i == active).on_click(pick(i)));
    }
    bar
}
