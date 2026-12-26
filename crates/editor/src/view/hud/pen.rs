use gpui::{
    App, ColorExt as _, Context, Div, Hsla, SharedString, Stateful, Window, canvas, div,
    prelude::*, px,
};
use ui::{Layout, Theme, color_picker::ColorPicker, icons};

use super::{super::CanvasView, Chrome};
use crate::{
    palette::{self, MAX_SWATCHES, PRESETS, Palette, SwatchTool},
    session::{PenSettings, Tool},
};
use myelin_core::doc::FIRST_CUSTOM;

/// What a colour row restyles: the pen in hand, or the selection.
#[derive(Clone, Copy)]
pub(super) struct ColorTarget {
    pub swatches: SwatchTool,
    pub selection: bool,
}

impl Chrome {
    pub(super) fn pen_panel(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        window: &Window,
        cx: &Context<Self>,
        tool: Tool,
    ) -> Stateful<Div> {
        let hl = tool == Tool::Highlighter;
        let pen = c.session.ink(tool);
        let profile = tool.ink_profile().expect("pen panel is for ink tools");
        let (id, glyph, name) = if hl {
            (
                "highlighter",
                icons::HIGHLIGHTER,
                ui::t!(cx, canvas.tools.highlighter),
            )
        } else {
            ("pen", icons::PEN, ui::t!(cx, canvas.tools.pen))
        };
        let me = self.canvas.clone();
        let on = |f: fn(&mut CanvasView, f32)| {
            let me = me.clone();
            move |v: f32, _: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| {
                    f(this, v);
                    cx.notify();
                })
            }
        };
        let colors = self.color_row(
            c,
            th,
            layout,
            cx,
            if hl { "highlighter-color" } else { "pen-color" },
            (pen.color, pen.custom),
            ColorTarget {
                swatches: if hl {
                    SwatchTool::Highlighter
                } else {
                    SwatchTool::Pen
                },
                selection: false,
            },
            profile.theme_ink,
        );
        let colors =
            ui::controls::option_section(th, ui::t!(cx, canvas.toolOptions.color), colors);

        let with_readout = |slider: Stateful<Div>, v: f32| {
            div()
                .flex()
                .items_center()
                .gap(th.tokens.space.md)
                .child(div().flex_1().child(slider))
                .child(ui::controls::value_readout(th, format!("{v:.0}")))
        };
        let size = with_readout(
            ui::controls::slider(
                format!("{id}-size"),
                ui::t!(cx, canvas.toolOptions.size),
                pen.size,
                *profile.size.start(),
                *profile.size.end(),
                profile.size_step,
                th,
                layout,
                on(|t, v| t.session.set_pen_size(v)),
            ),
            pen.size,
        );
        let stab = with_readout(
            ui::controls::slider(
                format!("{id}-stab"),
                ui::t!(cx, canvas.toolOptions.stabilization),
                pen.stabilization as f32,
                f32::from(*PenSettings::STABILIZATION.start()),
                f32::from(*PenSettings::STABILIZATION.end()),
                1.,
                th,
                layout,
                on(|t, v| t.session.set_stabilization(v)),
            ),
            pen.stabilization as f32,
        );
        let style = ui::controls::segmented(
            th,
            &[
                ("solid", None, ui::t!(cx, canvas.toolOptions.solid)),
                ("dashed", None, ui::t!(cx, canvas.toolOptions.dashed)),
            ],
            pen.dashed as usize,
            cx,
            {
                let me = me.clone();
                move |i, _, cx| {
                    me.update(cx, |this, cx| {
                        this.session.pen.dashed = i == 1;
                        cx.notify();
                    })
                }
            },
        );
        let p = &th.tokens.palette;
        let label = th
            .text(div(), &th.recipes.text.eyebrow)
            .mb(px(5.))
            .child(ui::t!(cx, canvas.toolOptions.pressure));
        let hint = th
            .text(div(), &th.recipes.text.muted)
            .line_height(px(16.8))
            .child(ui::t!(cx, canvas.toolOptions.pressureHint));
        let pressure =
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .px(px(10.))
                .pt(px(14.))
                .pb(px(2.))
                .child(div().child(label).child(hint))
                .child(
                    ui::controls::switch(
                        "pen-pressure",
                        ui::t!(cx, canvas.toolOptions.pressure),
                        pen.pressure,
                        th,
                    )
                    .on_click(self.act(|this, _, _| {
                        this.session.pen.pressure = !this.session.pen.pressure
                    })),
                );

        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pt(px(4.))
            .pr(px(4.))
            .pb(px(8.))
            .pl(px(10.))
            .child(ui::icon(glyph, px(15.), p.muted))
            .child(
                th.text(div(), &th.recipes.text.label)
                    .text_size(th.tokens.text.body)
                    .child(name),
            );
        let (mut rgb, alpha) =
            Palette::of(&c.doc).resolve(pen.color | profile.flag, palette::ink(th));
        rgb = pen.custom.unwrap_or(rgb);
        let preview = div()
            .h(px(60.))
            .mx(px(4.))
            .mb(px(4.))
            .rounded(px(9.))
            .bg(p.surface)
            .overflow_hidden()
            .child(stroke_preview(
                srgb(rgb).opacity(alpha),
                pen.size,
                pen.dashed,
            ));

        // ponytail: the cap assumes the rail is about 260px tall and centred; measure it if the rail grows.
        let insets = c.insets.effective();
        let avail = window.viewport_size().height.as_f32()
            - insets.top.as_f32()
            - insets.bottom.as_f32();
        let max_h = if layout.phone() {
            avail - 90.0
        } else {
            avail / 2.0 + 100.0
        };
        ui::controls::panel(th)
            .id(format!("{id}-panel"))
            .w(px(PEN_PANEL_WIDTH))
            .p(px(6.))
            .gap(px(0.))
            .max_h(px(max_h.max(160.0)))
            .overflow_y_scroll()
            .child(header)
            .child(preview)
            .child(colors)
            .child(ui::controls::option_section(
                th,
                ui::t!(cx, canvas.toolOptions.stroke),
                size,
            ))
            .children(profile.style_options.then(|| {
                ui::controls::option_section(
                    th,
                    ui::t!(cx, canvas.toolOptions.lineStyleHeading),
                    style,
                )
            }))
            .children(profile.style_options.then_some(pressure))
            .child(div().pb(px(10.)).child(ui::controls::option_section(
                th,
                ui::t!(cx, canvas.toolOptions.stabilization),
                stab,
            )))
    }
}

pub(super) const PEN_PANEL_WIDTH: f32 = 284.0;

impl Chrome {
    /// The presets, the saved swatches and an add button, applied to `target`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn color_row(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
        id: &'static str,
        (selected, custom): (u8, Option<[u8; 3]>),
        target: ColorTarget,
        with_ink: bool,
    ) -> Div {
        let me = self.canvas.clone();
        let saved = c.session.swatches.list(target.swatches);
        let can_add = saved.len() < MAX_SWATCHES;
        let presets = std::iter::once(palette::ink(th))
            .chain(PRESETS)
            .enumerate()
            .skip(usize::from(!with_ink))
            .map(|(i, rgb)| (i, rgb, false));
        let saved = saved
            .into_iter()
            .enumerate()
            .map(|(i, rgb)| (usize::from(FIRST_CUSTOM) + i, rgb, true));
        let swatches = presets.chain(saved).map(|(i, rgb, removable)| {
            let on = match custom {
                Some(c) => removable && c == rgb,
                None => !removable && usize::from(selected) == i,
            };
            let s = ui::controls::swatch(
                (id, i),
                ui::t!(cx, canvas.toolOptions.swatch, index = i),
                srgb(rgb),
                on,
                th,
                layout,
            )
            .on_click(self.act(move |this, _, _| {
                match (target.selection, removable) {
                    (false, false) => this.session.select_color(i as u8),
                    (false, true) => this.session.select_custom(rgb),
                    (true, false) => this.session.set_ink_color(&mut this.doc, i as u8),
                    (true, true) => this.session.set_ink_custom(&mut this.doc, rgb),
                }
            }));
            if !removable {
                return s;
            }
            let me = me.clone();
            ui::controls::removable_swatch(
                (SharedString::from(format!("{id}-wrap")), i),
                s,
                th,
                layout,
                cx,
                move |_, cx| {
                    me.update(cx, |this, cx| {
                        this.session.remove_color(target.swatches, rgb);
                        this.swatches_changed(cx);
                        cx.notify();
                    })
                },
            )
        });
        let add = can_add.then(|| {
            ui::controls::swatch_add(SharedString::from(format!("{id}-add")), th, layout, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.open_color_modal(target, cx)))
        });
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(swatches)
            .children(add)
    }
}

// The artifact's 264x60 preview curve, scaled to the panel's inner width.
fn stroke_preview(color: Hsla, width: f32, dashed: bool) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let (sx, sy) = (b.size.width.as_f32() / 264.0, b.size.height.as_f32() / 60.0);
            let at =
                |x: f32, y: f32| gpui::point(b.origin.x + px(x * sx), b.origin.y + px(y * sy));
            let mut path = gpui::PathBuilder::stroke(px(width * sx.min(sy)));
            if dashed {
                path = path.dash_array(&[px(width * 1.2), px(width * 2.2 + 4.0)]);
            }
            path.move_to(at(16., 40.));
            path.cubic_bezier_to(at(120., 30.), at(50., 6.), at(78., 54.));
            path.cubic_bezier_to(at(248., 26.), at(162., 6.), at(190., 8.));
            if let Ok(p) = path.build() {
                window.paint_path(p, color);
            }
        },
    )
    .size_full()
}

pub(super) fn srgb([r, g, b]: [u8; 3]) -> Hsla {
    gpui::rgb_to_hsla(gpui::Rgba::new(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    ))
}

impl Chrome {
    fn open_color_modal(&mut self, target: ColorTarget, cx: &mut Context<Self>) {
        self.picker_target = Some(target);
        self.picker = Some(ColorPicker::new("pen-color-picker", [210.0, 0.7, 0.8], cx));
        self.picker_open = true;
        cx.notify();
    }

    // The hex field held focus; without handing it back the canvas would stop receiving keys.
    fn close_color_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker_open = false;
        let focus = self.canvas.read(cx).focus.clone();
        window.focus(&focus, cx);
        cx.notify();
    }

    fn commit_color_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rgb) = self
            .picker
            .as_ref()
            .filter(|_| self.picker_open)
            .map(|p| p.read(cx).rgb())
        else {
            return;
        };
        let Some(target) = self.picker_target else {
            return;
        };
        self.canvas.update(cx, |c, cx| {
            if target.selection {
                c.session.swatches.add(target.swatches, rgb);
                c.session.set_ink_custom(&mut c.doc, rgb);
            } else {
                c.session.add_color(rgb);
            }
            c.swatches_changed(cx);
            cx.notify();
        });
        self.close_color_modal(window, cx);
    }

    pub(super) fn color_modal(
        &self,
        th: &Theme,
        layout: Layout,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        // The picker outlives its close so the modal has content to fade out.
        let picker = self.picker.clone()?;
        let me = cx.entity();
        let cancel = ui::label_button(
            "pen-color-cancel",
            ui::t!(cx, common.cancel),
            false,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, window, cx| this.close_color_modal(window, cx)));
        let commit = ui::label_button(
            "pen-color-commit",
            ui::t!(cx, canvas.toolOptions.add),
            false,
            th,
            layout,
        )
        .on_click(cx.listener(|this, _, window, cx| this.commit_color_modal(window, cx)));
        let foot = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(th.tokens.space.sm)
            .child(cancel)
            .child(commit);
        let body = div()
            .flex()
            .flex_col()
            .gap(th.tokens.space.md)
            .child(picker)
            .child(foot);
        let dismiss = {
            let me = me.clone();
            move |window: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| this.close_color_modal(window, cx))
            }
        };
        let confirm = move |window: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.commit_color_modal(window, cx))
        };
        ui::presence(
            "pen-color-presence",
            self.picker_open,
            th,
            window,
            cx,
            |phase| {
                ui::controls::modal(
                    th,
                    "pen-color-modal",
                    ui::t!(cx, colorPicker.customColor),
                    body,
                    dismiss,
                    confirm,
                    &phase,
                    cx,
                )
                .into_any_element()
            },
        )
    }
}
