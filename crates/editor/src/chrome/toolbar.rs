use gpui::{AnyElement, Bounds, Context, IntoElement, ParentElement, Pixels, Styled, Window, div, prelude::*};
use ui::{
    Icon, IconButton, Layout, Separator, Theme, Toolbar,
    overlay::{self, Kind, Overlay, Place},
};

use super::{Chrome, Panel, kit, panels, tools::TOOLS};

impl Chrome {
    pub(super) fn rail(&mut self, th: &Theme, layout: Layout, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let compact = layout.compact();
        let sp = th.space(layout);
        let tip = |_: ()| ();
        let _ = tip;
        let mut bar = Toolbar::new("canvas.toolbar", "Canvas tools");
        if !compact {
            bar = bar.vertical();
        }
        let anchored = |a: &super::Anchor, el: IconButton| {
            let a = a.clone();
            div().on_children_prepainted(move |c, _, _| {
                if let Some(c) = c.first() {
                    a.set(*c)
                }
            }).child(el)
        };
        let divider = || if compact { Separator::vertical() } else { Separator::horizontal() };
        let panel_open = |p: Panel| self.panel == Some(p);
        bar = bar
            .child(anchored(
                &self.insert_anchor,
                IconButton::new("canvas.toolbar.insert", Icon::Plus, "Insert")
                    .tool()
                    .selected(panel_open(Panel::Insert))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_panel(Panel::Insert, w, cx))),
            ))
            .child(divider());
        for (i, t) in TOOLS.iter().enumerate() {
            let mut b = IconButton::new(format!("canvas.toolbar.tool.{}", t.id), t.icon, t.label)
                .tool()
                .selected(self.tool == i)
                .on_click(cx.listener(move |this, _, w, cx| this.pick_tool(i, w, cx)));
            if let Some(k) = t.hotkey {
                b = b.shortcut(k);
            }
            bar = bar.child(anchored(&self.tool_anchors[i], b));
        }
        bar = bar
            .child(IconButton::new("canvas.toolbar.ruler", Icon::Ruler, "Ruler").tool().selected(self.ruler).on_click(cx.listener(|this, _, _, cx| {
                this.ruler = !this.ruler;
                cx.notify();
            })))
            .child(divider())
            .child(anchored(
                &self.shelf_anchor,
                IconButton::new("canvas.toolbar.shelf", Icon::SlidersHorizontal, "Tools & presets")
                    .tool()
                    .selected(panel_open(Panel::Shelf))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_panel(Panel::Shelf, w, cx))),
            ));
        let _ = window;
        if compact {
            ui::scroll_area("canvas.toolbar.scroll").occlude().max_w_full().overflow_x_scroll().child(bar).into_any_element()
        } else {
            div().occlude().max_h_full().py(sp.lg).child(bar).into_any_element()
        }
    }

    pub(super) fn pick_tool(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let def = &TOOLS[i];
        if self.tool == i && !def.options.is_empty() {
            self.toggle_panel(Panel::Options, window, cx);
            return;
        }
        self.tool = i;
        if let Some(t) = def.session {
            self.canvas.update(cx, |c, cx| c.set_tool(t, cx)).ok();
        }
        if self.panel == Some(Panel::Options) {
            overlay::close(window, cx, Panel::Options.id());
        }
        cx.notify();
    }

    fn anchor_of(&self, p: Panel) -> Bounds<Pixels> {
        match p {
            Panel::Options => self.tool_anchors[self.tool].get(),
            Panel::Shelf => self.shelf_anchor.get(),
            Panel::Insert | Panel::Embed => self.insert_anchor.get(),
        }
    }

    pub(super) fn toggle_panel(&mut self, p: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel == Some(p) {
            overlay::close(window, cx, p.id());
        } else {
            self.open_panel(p, window, cx);
        }
    }

    pub(super) fn open_panel(&mut self, p: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prev) = self.panel.filter(|prev| *prev != p) {
            overlay::close(window, cx, prev.id());
        }
        self.panel = Some(p);
        let (me, values, tool) = (cx.weak_entity(), self.values.clone(), self.tool);
        let opener = cx.weak_entity();
        let o = Overlay::new(p.id(), Kind::Popover, Place::Beside(self.anchor_of(p)), move |sheet, window, cx| {
            let th = Theme::get(cx);
            let id: gpui::SharedString = p.id().into();
            let body = match p {
                Panel::Options => panels::options(tool, &values, window, &th, cx),
                Panel::Shelf => panels::shelf(window, &th, cx),
                Panel::Insert => {
                    let opener = opener.clone();
                    panels::insert(
                        "canvas.insert",
                        move |key, w, cx| {
                            overlay::close(w, cx, Panel::Insert.id());
                            match key {
                                "embed" => {
                                    opener.update(cx, |c, cx| c.open_panel(Panel::Embed, w, cx)).ok();
                                }
                                "photo" => super::dialogs::camera(w, cx),
                                _ => {}
                            }
                        },
                        &th,
                    )
                }
                Panel::Embed => panels::embed(&th, cx),
            };
            kit::frame(sheet, &id, "Canvas panel", body, cx)
        })
        // Deferred: closing from the chrome's own click handler runs this while the chrome is leased.
        .on_close(move |_, cx| {
            let me = me.clone();
            cx.defer(move |cx| {
                me.update(cx, |c, cx| {
                    if c.panel == Some(p) {
                        c.panel = None;
                        cx.notify();
                    }
                })
                .ok();
            });
        });
        overlay::open(window, cx, o);
        cx.notify();
    }

    pub(super) fn presets_bar(&mut self, th: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.weak_entity();
        div().occlude().child(super::presets::bar(th, self.preset, move |i| {
            let me = me.clone();
            Box::new(move |_, _, cx| {
                me.update(cx, |c, cx| {
                    c.preset = i;
                    cx.notify();
                })
                .ok();
            })
        }))
        .into_any_element()
    }
}
