use gpui::{App, Context, Div, Hsla, Stateful, Window, colors::Colors, div, prelude::*, px};
use ui::{Layout, Theme};

use super::super::CanvasView;
use crate::render::COLORS;

pub(in crate::view) struct PenUi {
    adding: bool,
    hsl: [f32; 3],
}

impl Default for PenUi {
    fn default() -> Self {
        Self { adding: false, hsl: [210.0, 70.0, 50.0] }
    }
}

impl CanvasView {
    pub(super) fn pen_panel(&self, th: &Theme, layout: Layout, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let (pen, ui_state) = (self.session.pen, &self.pen_ui);
        let me = cx.entity();
        let on = |f: fn(&mut Self, f32)| {
            let me = me.clone();
            move |v: f32, _: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| {
                    f(this, v);
                    cx.notify();
                })
            }
        };
        let ink = gpui::rgb_to_hsla(Colors::for_appearance(window).text);
        let mut swatches: Vec<(u8, Hsla)> = vec![(0, ink)];
        swatches.extend(COLORS.iter().enumerate().map(|(i, c)| (i as u8 + 1, srgb(*c))));
        let custom = self.session.custom_colors().iter().filter(|c| !c.hidden);
        let row = swatches.into_iter().map(|(i, c)| (i, c, false)).chain(custom.map(|c| (c.index, srgb(c.rgb.map(|v| f32::from(v) / 255.0)), true)));
        let swatches = row.map(|(i, c, removable)| {
            let s = ui::controls::swatch(("pen-color", i as usize), format!("Color {i}"), c, pen.color == i, th, layout).on_click(cx.listener(move |this, _, _, cx| {
                this.session.pen.color = i;
                cx.notify();
            }));
            if !removable {
                return s;
            }
            let me = me.clone();
            ui::controls::removable_swatch(("pen-color-wrap", i as usize), s, th, layout, move |_, cx| {
                me.update(cx, |this, cx| {
                    this.session.remove_color(i);
                    if this.session.pen.color == i {
                        this.session.pen.color = 0;
                    }
                    cx.notify();
                })
            })
        });
        let add = ui::controls::swatch_add("pen-color-add", th, layout).on_click(cx.listener(|this, _, _, cx| {
            this.pen_ui.adding = !this.pen_ui.adding;
            cx.notify();
        }));
        let colors = div().flex().flex_wrap().gap(th.tokens.space.xs).children(swatches).child(add);
        let picker = ui_state.adding.then(|| {
            let hsl = ui_state.hsl;
            let rgb = hsl_rgb(hsl);
            let preview = srgb(rgb.map(|v| f32::from(v) / 255.0));
            let slider = |id: &'static str, label: &'static str, i: usize, max: f32, set: fn(&mut Self, f32)| {
                div()
                    .flex()
                    .items_center()
                    .gap(th.tokens.space.sm)
                    .child(th.text(div().w(px(14.)), &th.recipes.text.muted).child(label))
                    .child(div().flex_1().child(ui::controls::slider(id, label, hsl[i], 0., max, 1., th, layout, on(set))))
            };
            let hue = slider("pen-h", "H", 0, 360., |t, v| t.pen_ui.hsl[0] = v);
            let sat = slider("pen-s", "S", 1, 100., |t, v| t.pen_ui.hsl[1] = v);
            let lum = slider("pen-l", "L", 2, 100., |t, v| t.pen_ui.hsl[2] = v);
            let commit = ui::label_button("pen-color-commit", "Add", false, th, layout).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(i) = this.session.add_color(rgb) {
                    this.session.pen.color = i;
                    this.pen_ui.adding = false;
                }
                cx.notify();
            }));
            let foot = div().flex().items_center().justify_between().child(ui::controls::swatch("pen-preview", "New color preview", preview, false, th, layout)).child(commit);
            div().flex().flex_col().gap(th.tokens.space.sm).child(hue).child(sat).child(lum).child(foot)
        });
        let colors = ui::controls::panel_section(th, "Color", div().flex().flex_col().gap(th.tokens.space.md).child(colors).children(picker));

        let with_readout = |slider: Stateful<Div>, v: f32| {
            div().flex().items_center().gap(th.tokens.space.sm).child(div().flex_1().child(slider)).child(ui::controls::value_readout(th, format!("{v:.0}")))
        };
        let size = with_readout(ui::controls::slider("pen-size", "Size", pen.size, 1., 40., 1., th, layout, on(|t, v| t.session.pen.size = v)), pen.size);
        let stab = with_readout(
            ui::controls::slider("pen-stab", "Stabilization", pen.stabilization as f32, 0., 10., 1., th, layout, on(|t, v| t.session.pen.stabilization = v as u8)),
            pen.stabilization as f32,
        );
        let style = ui::controls::segmented(th, &[("solid", "Solid".into()), ("dashed", "Dashed".into())], pen.dashed as usize, {
            let me = me.clone();
            move |i, _, cx| {
                me.update(cx, |this, cx| {
                    this.session.pen.dashed = i == 1;
                    cx.notify();
                })
            }
        });
        let pressure = div()
            .flex()
            .items_center()
            .justify_between()
            .child(th.text(div(), &th.recipes.text.muted).child("Pressure"))
            .child(ui::controls::switch("pen-pressure", "Pressure", pen.pressure, th).on_click(cx.listener(|this, _, _, cx| {
                this.session.pen.pressure = !this.session.pen.pressure;
                cx.notify();
            })));

        // ponytail: the cap assumes the rail is about 260px tall and centred; measure it if the rail grows.
        let insets = self.insets.effective();
        let avail = window.viewport_size().height.as_f32() - insets.top.as_f32() - insets.bottom.as_f32();
        let max_h = if layout.phone() { avail - 90.0 } else { avail / 2.0 + 100.0 };
        ui::controls::panel(th)
            .id("pen-panel")
            .max_h(px(max_h.max(160.0)))
            .overflow_y_scroll()
            .child(colors)
            .child(ui::controls::panel_section(th, "Stroke", size))
            .child(ui::controls::panel_section(th, "Line style", style))
            .child(pressure)
            .child(ui::controls::panel_section(th, "Stabilization", stab))
    }
}

fn hsl_rgb([h, s, l]: [f32; 3]) -> [u8; 3] {
    let c = gpui::hsla_to_rgba(gpui::hsla(h / 360.0, s / 100.0, l / 100.0, 1.0));
    [c.red, c.green, c.blue].map(|v| (v * 255.0).round() as u8)
}

fn srgb([r, g, b]: [f32; 3]) -> Hsla {
    gpui::rgb_to_hsla(gpui::Rgba::new(r, g, b, 1.0))
}
