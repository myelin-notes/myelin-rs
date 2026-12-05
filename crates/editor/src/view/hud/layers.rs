use gpui::{Context, Div, SharedString, div, prelude::*, px};
use ui::{Layout, Theme, icons};

use super::{super::CanvasView, PANEL_WIDTH};
use myelin_core::doc::{Document, LayerId};
use crate::session::Session;

impl CanvasView {
    pub(super) fn layers_panel(&self, th: &Theme, layout: Layout, cx: &mut Context<Self>) -> Div {
        let active = self.session.active_layer(&self.doc);
        let row = &th.recipes.row;
        let rows = self.doc.layers().iter().enumerate().rev().map(|(i, l)| {
            let (id, visible) = (l.id, l.visible);
            let act = |f: fn(&mut Document, &mut Session, LayerId)| {
                cx.listener(move |this, _, _, cx| {
                    f(&mut this.doc, &mut this.session, id);
                    cx.notify();
                })
            };
            let selected = active == Some(l.id);
            let look = if selected { &row.item.selected } else { &row.item.rest };
            let hover = row.item.hover.clone();
            let mini = |tag: &'static str, label: SharedString, glyph| ui::mini_button((tag, i), label, glyph, false, th, layout);
            th.look(ui::named(div(), gpui::Role::Button, ("layer", i), ui::t!(cx, canvas.layers.layer, index = i + 1)).aria_selected(selected), look)
                .flex()
                .items_center()
                .gap_1()
                .pl_2()
                .pr_1()
                .h(th.space(layout).row)
                .cursor_pointer()
                .when(!selected, |d| d.hover_style(move |s| Theme::state(s, &hover)))
                .on_click(act(|d, s, id| s.set_active_layer(d, id)))
                .child(div().flex_1().child(ui::t!(cx, canvas.layers.layer, index = i + 1)))
                .child(mini("hide", if visible { ui::t!(cx, canvas.layers.hide) } else { ui::t!(cx, canvas.layers.show) }, if visible { icons::EYE } else { icons::EYE_OFF }).on_click(act(|d, _, id| d.toggle_visible(id))))
                .child(mini("up", ui::t!(cx, canvas.layers.moveUp), icons::UP).on_click(act(|d, _, id| d.shift_layer(id, 1))))
                .child(mini("down", ui::t!(cx, canvas.layers.moveDown), icons::DOWN).on_click(act(|d, _, id| d.shift_layer(id, -1))))
                .child(mini("del", ui::t!(cx, canvas.layers.delete), icons::CLOSE).on_click(act(|d, _, id| d.remove_layer(id))))
        });
        ui::menu(th)
            .w(px(PANEL_WIDTH))
            .child(ui::menu_label(th, ui::t!(cx, canvas.layers.title)))
            .children(rows)
            .child(ui::menu_item("add-layer", icons::PLUS, ui::t!(cx, canvas.layers.add), th).on_click(cx.listener(|this, _, _, cx| {
                this.session.add_layer(&mut this.doc);
                cx.notify();
            })))
    }
}
