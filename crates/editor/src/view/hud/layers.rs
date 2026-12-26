use std::rc::Rc;

use gpui::{Context, Div, ElementId, SharedString, div, prelude::*, px};
use ui::{Layout, Theme, icons};

use super::{super::CanvasView, Chrome, PANEL_WIDTH};
use crate::session::Session;
use myelin_core::doc::{Document, LayerId};

impl Chrome {
    pub(super) fn layers_panel(
        &self,
        c: &CanvasView,
        th: &Theme,
        layout: Layout,
        cx: &Context<Self>,
    ) -> Div {
        let active = c.session.active_layer(&c.doc);
        let row = &th.recipes.row;
        let layers = c.doc.layers();
        // The rows are a radio group, top layer first, whose arrow keys move the active layer.
        let ids: Rc<[ElementId]> = (0..layers.len())
            .rev()
            .map(|i| ElementId::from(("layer", i)))
            .collect();
        let order: Rc<[LayerId]> = layers.iter().rev().map(|l| l.id).collect();
        let shown = order.iter().position(|id| Some(*id) == active).unwrap_or(0);
        let canvas = self.canvas.clone();
        let on_select: ui::OnSelect = Rc::new(move |d, _, cx| {
            canvas.update(cx, |c, cx| {
                c.session.set_active_layer(&c.doc, order[d]);
                cx.notify();
            })
        });
        let rows = layers.iter().enumerate().rev().map(|(i, l)| {
            let (id, visible) = (l.id, l.visible);
            let locked = c.doc.layer_locked(id);
            let act = |f: fn(&mut Document, &mut Session, LayerId)| {
                self.act(move |this, _, _| f(&mut this.doc, &mut this.session, id))
            };
            let selected = active == Some(l.id);
            let look = if selected {
                &row.item.selected
            } else {
                &row.item.rest
            };
            let hover = row.item.hover.clone();
            let mini = |tag: &'static str, label: SharedString, glyph| {
                ui::mini_button((tag, i), label, glyph, false, th, layout)
            };
            let row = ui::radio(
                ui::named(
                    div(),
                    gpui::Role::RadioButton,
                    ("layer", i),
                    ui::t!(cx, canvas.layers.layer, index = i + 1),
                ),
                &ids,
                layers.len() - 1 - i,
                shown,
                th,
                cx,
                on_select.clone(),
            );
            th.look(row.aria_selected(selected), look)
                .flex()
                .items_center()
                .gap_1()
                .pl_2()
                .pr_1()
                .h(th.space(layout).row)
                .cursor_pointer()
                .when(!selected, |d| {
                    d.hover_style(move |s| Theme::state(s, &hover))
                })
                .on_click(act(|d, s, id| s.set_active_layer(d, id)))
                .child(
                    div()
                        .flex_1()
                        .child(ui::t!(cx, canvas.layers.layer, index = i + 1)),
                )
                .child(
                    mini(
                        "hide",
                        if visible {
                            ui::t!(cx, canvas.layers.hide)
                        } else {
                            ui::t!(cx, canvas.layers.show)
                        },
                        if visible { icons::EYE } else { icons::EYE_OFF },
                    )
                    .on_click(act(|d, _, id| d.toggle_visible(id))),
                )
                .child(
                    ui::mini_button(
                        ("layer-lock", i),
                        if locked {
                            ui::t!(cx, canvas.selectionToolbar.unlock)
                        } else {
                            ui::t!(cx, canvas.selectionToolbar.lock)
                        },
                        if locked { icons::LOCK } else { icons::UNLOCK },
                        locked,
                        th,
                        layout,
                    )
                    .on_click(self.act(move |this, _, _| {
                        let locked = this.doc.layer_locked(id);
                        this.doc.set_layer_locked(id, !locked);
                    })),
                )
                .child(
                    mini("up", ui::t!(cx, canvas.layers.moveUp), icons::UP)
                        .on_click(act(|d, _, id| d.shift_layer(id, 1))),
                )
                .child(
                    mini("down", ui::t!(cx, canvas.layers.moveDown), icons::DOWN)
                        .on_click(act(|d, _, id| d.shift_layer(id, -1))),
                )
                .child(
                    mini("del", ui::t!(cx, canvas.layers.delete), icons::CLOSE)
                        .on_click(act(|d, _, id| d.remove_layer(id))),
                )
        });
        ui::menu(th)
            .w(px(PANEL_WIDTH))
            .child(ui::menu_label(th, ui::t!(cx, canvas.layers.title)))
            .children(rows)
            .child(
                ui::menu_item(
                    "add-layer",
                    icons::PLUS,
                    ui::t!(cx, canvas.layers.add),
                    th,
                    cx,
                )
                .on_click(self.act(|this, _, _| {
                    this.session.add_layer(&mut this.doc);
                })),
            )
    }
}
