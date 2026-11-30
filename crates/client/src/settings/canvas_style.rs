use super::{
    parts::{OptionsRow, opt, stack},
};
use gpui::{App, Bounds, ColorExt as _, Hsla, PaintQuad, Window, canvas, div, hsla, point, px, size, prelude::*};
use ui::{
    Choice, Icon, Layout, icon,
    components::Lead,
    theme::Theme,
};

const PATTERNS: [(&str, &str); 5] = [("grid", "Grid"), ("dots", "Dots"), ("lines", "Lines"), ("blank", "Blank"), ("image", "Image")];
const IMAGE: usize = 4;

struct State {
    pattern: usize,
    bg_custom: bool,
    pattern_custom: bool,
    bg: Hsla,
    line: Hsla,
}

fn preview(pattern: usize, line: Hsla, back: Option<Hsla>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b: Bounds<gpui::Pixels>, _, window: &mut Window, _| {
            if let Some(c) = back {
                window.paint_quad(PaintQuad::new(b).background(c));
            }
            let step = px(10.);
            let hair = px(1.);
            let (mut x, mut y) = (b.origin.x, b.origin.y);
            if pattern == 0 {
                while x < b.right() {
                    window.paint_quad(PaintQuad::new(Bounds::new(point(x, b.origin.y), size(hair, b.size.height))).background(line));
                    x += step;
                }
            }
            if pattern == 0 || pattern == 2 {
                while y < b.bottom() {
                    window.paint_quad(PaintQuad::new(Bounds::new(point(b.origin.x, y), size(b.size.width, hair))).background(line));
                    y += step;
                }
            }
            if pattern == 1 {
                while y < b.bottom() {
                    x = b.origin.x;
                    while x < b.right() {
                        window.paint_quad(PaintQuad::new(Bounds::new(point(x, y), size(px(2.), px(2.)))).background(line));
                        x += step;
                    }
                    y += step;
                }
            }
        },
    )
    .size_full()
}

#[derive(IntoElement)]
pub struct CanvasStyleEditor;

impl RenderOnce for CanvasStyleEditor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let sp = th.space(Layout::get(cx));
        let (page, theme_line) = (p.page, p.fg.opacity(0.25));
        let state = window.use_keyed_state("settings.appearance.canvas.state", cx, move |_, _| State {
            pattern: 0,
            bg_custom: false,
            pattern_custom: false,
            bg: hsla(0.6, 0.5, 0.9, 1.),
            line: hsla(0.6, 0.5, 0.5, 1.),
        });
        let (pattern, bg_custom, pattern_custom, bg, custom_line) = {
            let s = state.read(cx);
            (s.pattern, s.bg_custom, s.pattern_custom, s.bg, s.line)
        };
        let line = if pattern_custom { custom_line } else { theme_line };
        let back = bg_custom.then_some(bg);

        let mut cards = div().flex().gap(sp.md);
        for (i, (id, label)) in PATTERNS.into_iter().enumerate() {
            let on = pattern == i;
            let st = state.clone();
            let color = if on { p.primary } else { p.muted };
            cards = cards.child(
                div().flex_1().min_w_0().child(
                    Choice::new(format!("settings.appearance.canvas.pattern.{id}"), label)
                        .card()
                        .selected(on)
                        .on_click(move |_, w, cx| {
                            if i == IMAGE {
                                crate::dialogs::upgrade(crate::dialogs::Feature::CanvasImage, w, cx);
                            } else {
                                st.update(cx, |s, cx| {
                                    s.pattern = i;
                                    cx.notify();
                                });
                            }
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap(sp.xs)
                                .child(
                                    div()
                                        .w_full()
                                        .aspect_ratio(4. / 3.)
                                        .overflow_hidden()
                                        .rounded(th.tokens.radius.md)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(if i == IMAGE {
                                            icon(Icon::ImagePlus).size(sp.icon).text_color(p.muted).into_any_element()
                                        } else {
                                            preview(i, line, back).into_any_element()
                                        }),
                                )
                                .child(th.text(div(), &th.recipes.text.muted).text_color(color).child(label)),
                        ),
                ),
            );
        }

        let mode_row = |id: &'static str, title: &'static str, desc: &'static str, custom: bool, swatch: Hsla, theme_swatch: Hsla, field: bool| {
            let st = state.clone();
            OptionsRow::new(
                id,
                title,
                desc,
                vec![opt("theme", "Default", Lead::Swatch(theme_swatch)), opt("custom", "Custom", Lead::Swatch(swatch))],
                custom as usize,
            )
            .on_change(move |i, w, cx| {
                st.update(cx, |s, cx| {
                    if field {
                        s.bg_custom = i == 1;
                    } else {
                        s.pattern_custom = i == 1;
                    }
                    cx.notify();
                });
                if i == 1 {
                    editor::chrome::dialogs::color_picker(if field { "Background color" } else { "Pattern color" }, w, cx);
                }
            })
        };

        let has_pattern = pattern <= 2;
        div()
            .flex()
            .flex_col()
            .gap(sp.xl)
            .child(cards)
            .child(
                stack(&th)
                    .child(mode_row(
                        "settings.appearance.canvas.background-color",
                        "Background color",
                        "Fill the canvas behind the pattern with the theme color or one you pick.",
                        bg_custom,
                        bg,
                        page,
                        true,
                    ))
                    .when(has_pattern, |e| {
                        e.child(mode_row(
                            "settings.appearance.canvas.pattern-color",
                            "Pattern color",
                            "Color of the grid, dots, or lines.",
                            pattern_custom,
                            custom_line,
                            theme_line,
                            false,
                        ))
                    }),
            )
    }
}
