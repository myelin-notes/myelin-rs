use gpui::{
    Context, Entity, IntoElement, Render, Role, Window, WindowControlArea, div, prelude::*, px,
};
use ui::{Layout, Theme, icon, icons};

use crate::settings::Settings;

// Short enough on macOS that the overlaid traffic lights centre in it.
pub const HEIGHT: f32 = if cfg!(target_os = "macos") { 32. } else { 40. };
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 78. } else { 0. };

/// The window's top bar, overlaid on the editor, or on the settings page that replaces it while open, so the canvas keeps its window-space coordinates.
pub struct Shell {
    editor: Entity<editor::Editor>,
    settings: Entity<Settings>,
    settings_open: bool,
}

impl Shell {
    pub fn settings(&self) -> &Entity<Settings> {
        &self.settings
    }

    pub fn new(editor: Entity<editor::Editor>, cx: &mut Context<Self>) -> Self {
        let settings = cx.new(|cx| Settings::new(editor.clone(), cx));
        Self {
            editor,
            settings,
            settings_open: false,
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The editor normally does this, but it isn't rendered while settings is open.
        Layout::update(window, cx);
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let settings = ui::mini_button(
            "tab-bar-settings",
            ui::t!(cx, tabBar.settings),
            icons::SETTINGS,
            self.settings_open,
            &th,
            Layout::get(cx),
        )
        .occlude()
        .on_click(cx.listener(|this, _, window, cx| {
            this.settings_open = !this.settings_open;
            if !this.settings_open {
                this.settings.update(cx, |s, cx| s.closed(cx));
                this.editor.update(cx, |e, cx| e.focus(window, cx));
            }
            cx.notify();
        }));
        let bar = div()
            .id("tab-bar")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(HEIGHT))
            .pl(px(TRAFFIC_LIGHT_INSET))
            .flex()
            .items_center()
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .window_control_area(WindowControlArea::Drag)
            .child(div().flex_1())
            .child(div().flex().items_center().px_2().child(settings))
            .when(cfg!(target_os = "windows"), |bar| {
                bar.child(window_controls(window, cx))
            });
        let content = if self.settings_open {
            self.settings.clone().into_any_element()
        } else {
            self.editor.clone().into_any_element()
        };
        div()
            .size_full()
            .relative()
            .child(content)
            .child(bar)
            .child(ui::toasts(window, cx))
    }
}

// The Windows window is frameless, so the bar carries the caption buttons; the OS handles their clicks through hit-testing.
fn window_controls(window: &Window, cx: &Context<Shell>) -> impl IntoElement {
    let th = Theme::get(cx);
    let p = &th.tokens.palette;
    let maximized = window.is_maximized();
    let button = |id: &'static str, label, glyph, area| {
        ui::named(div(), Role::Button, id, label)
            .occlude()
            .group(id)
            .window_control_area(area)
            .flex()
            .items_center()
            .justify_center()
            .w(px(46.))
            .h_full()
            .child(
                icon(glyph, px(14.), p.muted).when(id == "window-close", |i| {
                    i.group_hover_style(id, |s| s.text_color(gpui::white()))
                }),
            )
    };
    let (max_label, max_glyph) = if maximized {
        (ui::t!(cx, windowControls.restore), icons::RESTORE)
    } else {
        (ui::t!(cx, windowControls.maximize), icons::MAXIMIZE)
    };
    div()
        .flex()
        .h_full()
        .child(
            button(
                "window-minimize",
                ui::t!(cx, windowControls.minimize),
                icons::MINIMIZE,
                WindowControlArea::Min,
            )
            .hover_style(|s| s.bg(p.hover)),
        )
        .child(
            button(
                "window-maximize",
                max_label,
                max_glyph,
                WindowControlArea::Max,
            )
            .hover_style(|s| s.bg(p.hover)),
        )
        // Windows' own close-button red, so it reads as native in both themes.
        .child(
            button(
                "window-close",
                ui::t!(cx, common.close),
                icons::CLOSE,
                WindowControlArea::Close,
            )
            .hover_style(|s| s.bg(gpui::rgb(0xc42b1c))),
        )
}
