use crate::nav::{self, Screen};
use gpui::{FontWeight, IntoElement, Window, div, prelude::*};
use ui::{Button, Card, Icon, Layout, Size, Theme, icon, theme::Family, theme::TextStyle};

pub fn page(window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
    let th = Theme::get(cx);
    let layout = Layout::get(cx);
    let sp = th.space(layout);
    let p = &th.tokens.palette;
    let heading = if layout.compact() { th.tokens.text.title * 1.5 } else { th.tokens.text.title * 2. };
    let _ = window;
    div()
        .id("home")
        .size_full()
        .overflow_y_scroll()
        .bg(p.page)
        .child(
            div()
                .min_h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(sp.lg)
                .px(sp.xl)
                .py(sp.xl * 2.)
                .text_center()
                .child(
                    Card::new().child(div().size(sp.xl + sp.xs).flex().items_center().justify_center().child(
                        icon(Icon::LayoutGrid).size(sp.xl + sp.xs).text_color(p.muted),
                    )),
                )
                .child(
                    th.text(div(), &TextStyle::new(Family::Heading, heading, FontWeight::EXTRA_LIGHT, p.fg))
                        .line_height(gpui::relative(1.05))
                        .child("Digital Library"),
                )
                .child(
                    th.text(div(), &TextStyle::new(Family::Ui, th.tokens.text.field, FontWeight::NORMAL, p.muted))
                        .max_w(sp.xl * 14.)
                        .child("Create a canvas to start collecting ideas, notes, and research."),
                )
                .child(
                    div().pt(sp.sm).child(
                        Button::new("home.open-canvas", "Open test canvas")
                            .icon(Icon::Plus)
                            .size(Size::Lg)
                            .on_click(|_, _, cx| nav::go(Screen::Canvas, cx)),
                    ),
                ),
        )
}
