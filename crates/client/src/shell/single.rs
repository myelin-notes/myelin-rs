use editor::{Area, Editor, Rect};
use gpui::{Context, Entity, IntoElement, Render, Window, div, prelude::*, px};
use ui::{Layout, Theme};

use super::{
    TRAFFIC_LIGHT_INSET, bar_height, drag_window, safe_area, settings_button, title_bar,
    window_controls,
};
use crate::settings::Settings;

/// A window with one editor and no library, as on the web.
pub struct EditorShell {
    editor: Entity<Editor>,
    settings: Entity<Settings>,
    /// The settings stand over the editor.
    open: bool,
}

impl EditorShell {
    pub fn new(editor: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Layout::update(window, cx);
        Self {
            settings: cx.new(|cx| Settings::new(editor.clone(), cx)),
            open: false,
            editor,
        }
    }

    pub fn settings(&self) -> &Entity<Settings> {
        &self.settings
    }

    fn toggle_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        if !self.open {
            self.settings.update(cx, |s, cx| s.closed(cx));
            self.editor.update(cx, |e, cx| e.focus(window, cx));
        }
        cx.notify();
    }
}

impl Render for EditorShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The editor normally does this, but it isn't rendered while settings is open.
        Layout::update(window, cx);
        let (th, safe) = (Theme::get(cx), safe_area(cx));
        let open = self.open;
        let size = window.viewport_size();
        let content = if open {
            self.editor.update(cx, |e, cx| e.hide(cx));
            let settings = self.settings.clone();
            settings.update(cx, |s, _| s.width = size.width.as_f32());
            settings.into_any_element()
        } else {
            let area = Area {
                origin: [0.; 2],
                shown: Rect::sized([size.width.as_f32(), size.height.as_f32()]),
            };
            self.editor.update(cx, |e, cx| e.set_area(area, cx));
            self.editor.clone().into_any_element()
        };
        let button = settings_button(open, &th, cx)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_page(window, cx)));
        let bar = drag_window(title_bar(&th))
            .id("tab-bar")
            .left_0()
            .right_0()
            .h(bar_height(Layout::get(cx), cx) + safe.top)
            .pt(safe.top)
            .pl(px(TRAFFIC_LIGHT_INSET) + safe.left)
            .pr(safe.right)
            .child(div().flex_1())
            .child(div().flex().items_center().px_2().child(button))
            .when(cfg!(target_os = "windows"), |bar| {
                bar.child(window_controls(window, cx))
            });
        div()
            .size_full()
            .relative()
            .child(div().size_full().relative().child(content).child(bar))
            .child(ui::toasts(window, cx))
    }
}
