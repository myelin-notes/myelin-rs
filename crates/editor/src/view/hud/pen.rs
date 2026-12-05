use gpui::{div, prelude::*, px, App, Context, Div, Hsla, Stateful, Window};
use ui::{color_picker::ColorPicker, Layout, Theme};

use super::{super::CanvasView, Chrome};
use crate::{
    palette::{self, PRESETS},
    session::PenSettings,
};

impl Chrome {
    pub(super) fn pen_panel(&self, c: &CanvasView, th: &Theme, layout: Layout, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let pen = c.session.pen;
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
        let ink = palette::ink(th);
        let presets = std::iter::once(ink).chain(PRESETS).enumerate().map(|(i, c)| (i as u8, srgb(c), false));
        let custom = c.session.palette.custom().iter().filter(|c| !c.hidden).map(|c| (c.index, srgb(c.rgb), true));
        let row = presets.chain(custom);
        let swatches = row.map(|(i, c, removable)| {
            let s = ui::controls::swatch(("pen-color", i as usize), ui::t!(cx, canvas.toolOptions.swatch, index = i), c, pen.color == i, th, layout).on_click(self.act(move |this, _, _| this.session.select_color(i)));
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
        let add = ui::controls::swatch_add("pen-color-add", th, layout, cx).on_click(cx.listener(|this, _, window, cx| this.open_color_modal(window, cx)));
        let colors = div().flex().flex_wrap().gap(th.tokens.space.xs).children(swatches).child(add);
        let colors = ui::controls::panel_section(th, ui::t!(cx, canvas.toolOptions.color), div().flex().flex_col().gap(th.tokens.space.md).child(colors));

        let with_readout =
            |slider: Stateful<Div>, v: f32| div().flex().items_center().gap(th.tokens.space.sm).child(div().flex_1().child(slider)).child(ui::controls::value_readout(th, format!("{v:.0}")));
        let size = with_readout(
            ui::controls::slider("pen-size", ui::t!(cx, canvas.toolOptions.size), pen.size, *PenSettings::SIZE.start(), *PenSettings::SIZE.end(), 1., th, layout, on(|t, v| t.session.set_pen_size(v))),
            pen.size,
        );
        let stab = with_readout(
            ui::controls::slider(
                "pen-stab",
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
        let style = ui::controls::segmented(th, &[("solid", ui::t!(cx, canvas.toolOptions.solid)), ("dashed", ui::t!(cx, canvas.toolOptions.dashed))], pen.dashed as usize, {
            let me = me.clone();
            move |i, _, cx| {
                me.update(cx, |this, cx| {
                    this.session.pen.dashed = i == 1;
                    cx.notify();
                })
            }
        });
        let pressure = div().flex().items_center().justify_between().child(th.text(div(), &th.recipes.text.muted).child(ui::t!(cx, canvas.toolOptions.pressure))).child(
            ui::controls::switch("pen-pressure", ui::t!(cx, canvas.toolOptions.pressure), pen.pressure, th).on_click(self.act(|this, _, _| this.session.pen.pressure = !this.session.pen.pressure)),
        );

        // ponytail: the cap assumes the rail is about 260px tall and centred; measure it if the rail grows.
        let insets = c.insets.effective();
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

fn srgb([r, g, b]: [u8; 3]) -> Hsla {
    gpui::rgb_to_hsla(gpui::Rgba::new(f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0, 1.0))
}

impl Chrome {
    fn open_color_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = Some(ColorPicker::new("pen-color-picker", [210.0, 0.7, 0.8], window, cx));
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
        let Some(rgb) = self.picker.as_ref().filter(|_| self.picker_open).map(|p| p.read(cx).rgb()) else {
            return;
        };
        let added = self.canvas.update(cx, |c, cx| {
            cx.notify();
            c.session.add_color(rgb).is_some()
        });
        if added {
            self.close_color_modal(window, cx);
        }
    }

    pub(super) fn color_modal(&self, th: &Theme, layout: Layout, window: &mut Window, cx: &Context<Self>) -> Option<Stateful<Div>> {
        // The picker outlives its close so the modal has content to fade out.
        let picker = self.picker.clone()?;
        let me = cx.entity();
        let cancel = ui::label_button("pen-color-cancel", ui::t!(cx, common.cancel), false, th, layout).on_click(cx.listener(|this, _, window, cx| this.close_color_modal(window, cx)));
        let commit = ui::label_button("pen-color-commit", ui::t!(cx, canvas.toolOptions.add), false, th, layout).on_click(cx.listener(|this, _, window, cx| this.commit_color_modal(window, cx)));
        let foot = div().flex().items_center().justify_end().gap(th.tokens.space.sm).child(cancel).child(commit);
        let body = div().flex().flex_col().gap(th.tokens.space.md).child(picker).child(foot);
        let dismiss = {
            let me = me.clone();
            move |window: &mut Window, cx: &mut App| me.update(cx, |this, cx| this.close_color_modal(window, cx))
        };
        let confirm = move |window: &mut Window, cx: &mut App| me.update(cx, |this, cx| this.commit_color_modal(window, cx));
        ui::presence("pen-color-presence", self.picker_open, th, window, cx, |_| self.canvas.read(cx).hud.track(ui::controls::modal(th, "pen-color-modal", ui::t!(cx, colorPicker.customColor), body, dismiss, confirm)).into_any_element())
    }
}
