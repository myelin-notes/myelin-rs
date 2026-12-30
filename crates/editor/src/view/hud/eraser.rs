use gpui::{Context, Div, Stateful, div, prelude::*, px};
use ui::{Layout, Theme, controls::Lead, icons};

use super::{super::CanvasView, Chrome, pen::PEN_PANEL_WIDTH};
use crate::session::{ERASER_RADIUS, EraserMode};

impl Chrome {
    pub(super) fn eraser_panel(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        const MODES: [EraserMode; 2] = [EraserMode::Stroke, EraserMode::Precise];
        let e = c.session.eraser;
        let me = self.canvas.clone();
        let mode = ui::controls::segmented(
            th,
            &[
                (
                    "eraser-stroke",
                    Some(Lead::Icon(icons::ERASER)),
                    ui::t!(cx, canvas.toolOptions.stroke),
                ),
                (
                    "eraser-precise",
                    Some(Lead::Icon(icons::SPLINE_POINTER)),
                    ui::t!(cx, canvas.toolOptions.precise),
                ),
            ],
            e.mode as usize,
            cx,
            {
                let me = me.clone();
                move |i, _, cx| {
                    me.update(cx, |this, cx| {
                        this.session.eraser.mode = MODES[i];
                        cx.notify();
                    })
                }
            },
        );
        let grow = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .px(px(10.))
            .pt(px(14.))
            .child(
                th.text(div(), &th.recipes.text.eyebrow)
                    .child(ui::t!(cx, canvas.toolOptions.growWhenScrubbing)),
            )
            .child(
                ui::controls::switch(
                    "eraser-grow",
                    ui::t!(cx, canvas.toolOptions.growWhenScrubbing),
                    e.grow,
                    th,
                )
                .on_click(
                    self.act(|this, _, _| this.session.eraser.grow = !this.session.eraser.grow),
                ),
            );
        let slider = ui::controls::slider(
            "eraser-size",
            ui::t!(cx, canvas.toolOptions.size),
            e.radius,
            *ERASER_RADIUS.start(),
            *ERASER_RADIUS.end(),
            1.0,
            th,
            layout,
            move |v, _, cx| {
                me.update(cx, |this, cx| {
                    this.session.eraser.radius = v;
                    cx.notify();
                })
            },
        );
        let size = div()
            .flex()
            .items_center()
            .gap(th.tokens.space.md)
            .child(div().flex_1().child(slider))
            .child(ui::controls::value_readout(th, format!("{:.0}", e.radius)));
        let p = &th.tokens.palette;
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .pt(px(4.))
            .pr(px(4.))
            .pb(px(8.))
            .pl(px(10.))
            .child(ui::icon(icons::ERASER, px(15.), p.muted))
            .child(
                th.text(div(), &th.recipes.text.label)
                    .text_size(th.tokens.text.body)
                    .child(ui::t!(cx, canvas.tools.eraser)),
            );
        ui::controls::panel(th)
            .id("eraser-panel")
            .w(px(PEN_PANEL_WIDTH))
            .p(px(6.))
            .gap(px(0.))
            .child(header)
            .child(ui::controls::option_section(
                th,
                ui::t!(cx, canvas.toolOptions.mode),
                mode,
            ))
            .child(grow)
            .child(div().pb(px(10.)).child(ui::controls::option_section(
                th,
                ui::t!(cx, canvas.toolOptions.size),
                size,
            )))
    }
}
