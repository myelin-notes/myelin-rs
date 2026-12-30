use gpui::{App, Context, IntoElement, KeyDownEvent, Role, Window, div, point, prelude::*, px};
use gpui_elements::editable_text::actions::Escape;
use ui::{FormFactor, Layout, Theme, icons};

use super::{HEIGHT, LibraryShell};
use crate::sidebar;

impl LibraryShell {
    pub(super) fn open_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drawer_open = true;
        self.drawer_opener = window.focused(cx);
        let drawer = self.drawer_focus.clone();
        window.focus(&drawer, cx);
        // Onto the tree once it has drawn; the drawer keeps the keys while there is none.
        let tree = self.sidebar.read(cx).tree_focus().clone();
        window.on_next_frame(move |window, cx| {
            if drawer.is_focused(window) && drawer.contains(&tree, window) {
                window.focus(&tree, cx);
            }
        });
        cx.notify();
    }

    /// Gives the keys back, unless something else is about to take them.
    pub(super) fn close_drawer(
        &mut self,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.drawer_open) {
            return;
        }
        let opener = self.drawer_opener.take();
        self.sidebar.update(cx, |s, cx| s.release_focus(cx));
        if restore {
            match opener {
                Some(opener) => window.focus(&opener, cx),
                None => self.focus_page(window, cx),
            }
        }
        cx.notify();
    }

    /// The sidebar over the content, in windows too narrow for the column.
    pub(super) fn drawer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if Layout::get(cx).form_factor != FormFactor::SmallDesktop {
            return None;
        }
        let th = Theme::get(cx);
        let open = self.drawer_open;
        let width = (window.viewport_size().width * 0.85).min(px(320.));
        let focus = self.drawer_focus.clone();
        let (sidebar, sync_line) = (self.sidebar.clone(), self.sync_line.clone());
        // Closing the open note can hand the keys to the blank canvas underneath.
        let editor = self.workspace.read(cx).editor();
        if open && editor.read(cx).is_focused(window, cx) {
            let tree = sidebar.read(cx).tree_focus().clone();
            window.on_next_frame(move |window, cx| window.focus(&tree, cx));
        }
        let me = cx.entity();
        let close = move |window: &mut Window, cx: &mut App| {
            me.update(cx, |this, cx| this.close_drawer(true, window, cx))
        };
        let label = ui::t!(cx, sidebar.close);
        let button = ui::mini_button(
            "drawer-close",
            label.clone(),
            icons::CLOSE,
            false,
            &th,
            Layout::get(cx),
        )
        .track_focus(&ui::focus_handle(&"drawer-close".into(), cx))
        .on_click({
            let close = close.clone();
            move |_, window, cx| close(window, cx)
        });
        let column = sidebar::column(&sidebar, &sync_line, window, cx)
            .flex_1()
            .min_h_0()
            .w_full();
        let layer = ui::presence("drawer-layer", open, &th, window, cx, |phase| {
            let live = phase.live;
            let p = &th.tokens.palette;
            let backdrop = ui::named(div(), Role::Button, "drawer-backdrop", label.clone())
                .absolute()
                .size_full()
                .bg(p.scrim)
                .when(live, |d| {
                    let close = close.clone();
                    d.occlude().on_click(move |_, window, cx| close(window, cx))
                });
            let trap = focus.clone();
            let keys = close.clone();
            let escape = close.clone();
            let panel = ui::named(div(), Role::Dialog, "drawer", ui::t!(cx, tabBar.library))
                .track_focus(&focus)
                .tab_group()
                .occlude()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(width)
                .translate(point(-width * (1. - phase.t), px(0.)))
                .flex()
                .flex_col()
                .bg(p.sidebar)
                .shadow(
                    th.tokens
                        .shadows
                        .elevated
                        .iter()
                        .map(|s| s.to_gpui())
                        .collect(),
                )
                // Menus, dialogs, fields and drags stop their own Escape before it gets here.
                .on_action(move |_: &Escape, window, cx| escape(window, cx))
                .on_key_down(move |e: &KeyDownEvent, window, cx| {
                    match e.keystroke.key.as_str() {
                        "escape" => {
                            cx.stop_propagation();
                            keys(window, cx);
                        }
                        // The cap only guards a drawer with no tab stop inside.
                        "tab" => {
                            cx.stop_propagation();
                            for _ in 0..256 {
                                if e.keystroke.modifiers.shift {
                                    window.focus_prev(cx)
                                } else {
                                    window.focus_next(cx)
                                }
                                if trap.contains_focused(window, cx) {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                })
                .child(
                    div()
                        .flex_none()
                        .h(px(HEIGHT))
                        .flex()
                        .items_center()
                        .justify_end()
                        .px_2()
                        .child(button),
                )
                .child(column);
            div()
                .size_full()
                .relative()
                .child(backdrop)
                .child(panel)
                .into_any_element()
        });
        // Absolute without an origin, a presence sits after whatever came before it.
        layer.map(|d| d.top_0().left_0())
    }
}
