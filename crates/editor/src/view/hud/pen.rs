use gpui::{App, Context, Div, Hsla, Stateful, Window, div, prelude::*, px};
use ui::{Layout, Theme};

use super::super::CanvasView;
use crate::{
    palette::{self, PRESETS},
    session::PenSettings,
};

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
        let ink = palette::ink(th);
        let presets = std::iter::once(ink).chain(PRESETS).enumerate().map(|(i, c)| (i as u8, srgb(c), false));
        let custom = self.session.palette.custom().iter().filter(|c| !c.hidden).map(|c| (c.index, srgb(c.rgb), true));
        let row = presets.chain(custom);
        let swatches = row.map(|(i, c, removable)| {
            let s = ui::controls::swatch(("pen-color", i as usize), ui::t!(cx, canvas.toolOptions.swatch, index = i), c, pen.color == i, th, layout).on_click(cx.listener(move |this, _, _, cx| {
                this.session.select_color(i);
                cx.notify();
            }));
            if !removable {
                return s;
            }
            let me = me.clone();
            ui::controls::removable_swatch(("pen-color-wrap", i as usize), s, th, layout, cx, move |_, cx| {
                me.update(cx, |this, cx| {
                    this.session.remove_color(i);
                    cx.notify();
                })
            })
        });
        let add = ui::controls::swatch_add("pen-color-add", th, layout, cx).on_click(cx.listener(|this, _, _, cx| {
            this.pen_ui.adding = !this.pen_ui.adding;
            cx.notify();
        }));
        let colors = div().flex().flex_wrap().gap(th.tokens.space.xs).children(swatches).child(add);
        let picker = ui_state.adding.then(|| {
            let hsl = ui_state.hsl;
            let rgb = hsl_rgb(hsl);
            let preview = srgb(rgb);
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
            let commit = ui::label_button("pen-color-commit", ui::t!(cx, canvas.toolOptions.add), false, th, layout).on_click(cx.listener(move |this, _, _, cx| {
                if this.session.add_color(rgb).is_some() {
                    this.pen_ui.adding = false;
                }
                cx.notify();
            }));
            let foot = div().flex().items_center().justify_between().child(ui::controls::swatch("pen-preview", ui::t!(cx, canvas.toolOptions.newColorPreview), preview, false, th, layout)).child(commit);
            div().flex().flex_col().gap(th.tokens.space.sm).child(hue).child(sat).child(lum).child(foot)
        });
        let colors = ui::controls::panel_section(th, ui::t!(cx, canvas.toolOptions.color), div().flex().flex_col().gap(th.tokens.space.md).child(colors).children(picker));

        let with_readout = |slider: Stateful<Div>, v: f32| {
            div().flex().items_center().gap(th.tokens.space.sm).child(div().flex_1().child(slider)).child(ui::controls::value_readout(th, format!("{v:.0}")))
        };
        let size = with_readout(ui::controls::slider("pen-size", ui::t!(cx, canvas.toolOptions.size), pen.size, *PenSettings::SIZE.start(), *PenSettings::SIZE.end(), 1., th, layout, on(|t, v| t.session.set_pen_size(v))), pen.size);
        let stab = with_readout(
            ui::controls::slider("pen-stab", ui::t!(cx, canvas.toolOptions.stabilization), pen.stabilization as f32, f32::from(*PenSettings::STABILIZATION.start()), f32::from(*PenSettings::STABILIZATION.end()), 1., th, layout, on(|t, v| t.session.set_stabilization(v))),
            pen.stabilization as f32,
        );
        let style = ui::controls::segmented(th, &[("solid", ui::t!(cx, canvas.toolOptions.solid)), ("dashed", ui::t!(cx, canvas.toolOptions.dashed))], pen.dashed as usize, {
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
            .child(th.text(div(), &th.recipes.text.muted).child(ui::t!(cx, canvas.toolOptions.pressure)))
            .child(ui::controls::switch("pen-pressure", ui::t!(cx, canvas.toolOptions.pressure), pen.pressure, th).on_click(cx.listener(|this, _, _, cx| {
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
            .child(ui::controls::panel_section(th, ui::t!(cx, canvas.toolOptions.stroke), size))
            .child(ui::controls::panel_section(th, ui::t!(cx, canvas.toolOptions.lineStyleHeading), style))
            .child(pressure)
            .child(ui::controls::panel_section(th, ui::t!(cx, canvas.toolOptions.stabilization), stab))
    }
}

fn hsl_rgb([h, s, l]: [f32; 3]) -> [u8; 3] {
    let c = gpui::hsla_to_rgba(gpui::hsla(h / 360.0, s / 100.0, l / 100.0, 1.0));
    [c.red, c.green, c.blue].map(|v| (v * 255.0).round() as u8)
}

fn srgb([r, g, b]: [u8; 3]) -> Hsla {
    gpui::rgb_to_hsla(gpui::Rgba::new(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, 1.0))
}
