use gpui::{Context, Div, div, prelude::*, px};
use ui::{Layout, Theme, icons};

use super::{super::CanvasView, PANEL_WIDTH};
use myelin_core::doc::Document;
use crate::session::Session;

impl CanvasView {
    pub(super) fn layers_panel(&self, th: &Theme, layout: Layout, cx: &mut Context<Self>) -> Div {
        let active = self.session.active_layer(&self.doc);
        let row = &th.recipes.row;
        let rows = self.doc.layers().iter().enumerate().rev().map(|(i, l)| {
            let (id, visible) = (l.id, l.visible);
            let act = |f: fn(&mut Document, &mut Session, myelin_core::doc::LayerId, usize)| {
                cx.listener(move |this, _, _, cx| {
                    f(&mut this.doc, &mut this.session, id, i);
                    cx.notify();
                })
            };
            let selected = active == Some(l.id);
            let look = if selected { &row.item.selected } else { &row.item.rest };
            let hover = row.item.hover.clone();
            let mini = |tag: &'static str, label, glyph| ui::mini_button((tag, i), label, glyph, false, th, layout);
            th.look(ui::named(div(), gpui::Role::Button, ("layer", i), format!("Layer {}", i + 1)).aria_selected(selected), look)
                .flex()
                .items_center()
                .gap_1()
                .pl_2()
                .pr_1()
                .h(th.space(layout).row)
                .cursor_pointer()
                .when(!selected, |d| d.hover_style(move |s| Theme::state(s, &hover)))
                .on_click(act(|d, s, id, _| s.set_active_layer(d, id)))
                .child(div().flex_1().child(format!("Layer {}", i + 1)))
                .child(mini("hide", if visible { "Hide layer" } else { "Show layer" }, if visible { icons::EYE } else { icons::EYE_OFF }).on_click(act(|d, _, id, _| {
                    let v = d.layers().iter().find(|l| l.id == id).is_some_and(|l| l.visible);
                    d.set_visible(id, !v)
                })))
                .child(mini("up", "Move layer up", icons::UP).on_click(act(|d, _, id, i| d.move_layer(id, i + 1))))
                .child(mini("down", "Move layer down", icons::DOWN).on_click(act(|d, _, id, i| d.move_layer(id, i.saturating_sub(1)))))
                .child(mini("del", "Delete layer", icons::CLOSE).on_click(act(|d, _, id, _| d.remove_layer(id))))
        });
        ui::menu(th)
            .w(px(PANEL_WIDTH))
            .child(ui::menu_label(th, "Layers"))
            .children(rows)
            .child(ui::menu_item("add-layer", icons::PLUS, "New layer", th).on_click(cx.listener(|this, _, _, cx| {
                let id = this.doc.add_layer();
                this.session.set_active_layer(&this.doc, id);
                cx.notify();
            })))
    }
}
