//! The window's top bars, overlaid on the editor or on the page that replaces it, so the canvas keeps its window-space coordinates.

#[cfg(not(target_family = "wasm"))]
mod divider;
#[cfg(not(target_family = "wasm"))]
mod drag;
#[cfg(not(target_family = "wasm"))]
mod drawer;
#[cfg(not(target_family = "wasm"))]
mod layout;
#[cfg(not(target_family = "wasm"))]
mod library;
mod single;

use editor::Editor;
use gpui::{
    App, Div, Entity, IntoElement, Role, Window, WindowControlArea, div, prelude::*, px,
};
use ui::{Layout, Theme, icon, icons};

use crate::settings::Settings;

#[cfg(not(target_family = "wasm"))]
pub use library::{LibraryShell, bind_keys};
pub use single::EditorShell;

// Short enough on macOS that the overlaid traffic lights centre in it.
pub const HEIGHT: f32 = if cfg!(target_os = "macos") { 32. } else { 40. };
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 78. } else { 0. };

/// The settings page over a pane, or over the whole of an `EditorShell`.
struct Page {
    settings: Entity<Settings>,
    open: bool,
}

impl Page {
    fn new(editor: Entity<Editor>, cx: &mut App) -> Self {
        Self {
            settings: cx.new(|cx| Settings::new(editor, cx)),
            open: false,
        }
    }

    /// Whether that changed anything.
    fn set(&mut self, open: bool, cx: &mut App) -> bool {
        if self.open == open {
            return false;
        }
        self.open = open;
        if !open {
            self.settings.update(cx, |s, cx| s.closed(cx));
        }
        true
    }
}

fn safe_area(cx: &App) -> gpui::Edges<gpui::Pixels> {
    cx.try_global::<editor::Insets>()
        .map(|i| i.0.safe_area)
        .unwrap_or_default()
}

/// Never shorter than the home button.
fn bar_height(layout: Layout, cx: &App) -> gpui::Pixels {
    match layout.comfortable() {
        true => px(HEIGHT).max(Theme::get(cx).space(layout).control_sm),
        false => px(HEIGHT),
    }
}

fn settings_button(open: bool, th: &Theme, cx: &App) -> gpui::Stateful<Div> {
    ui::mini_button(
        "tab-bar-settings",
        ui::t!(cx, tabBar.settings),
        icons::SETTINGS,
        open,
        th,
        Layout::get(cx),
    )
    .occlude()
}

fn title_bar(th: &Theme) -> Div {
    let p = &th.tokens.palette;
    div()
        .occlude()
        .absolute()
        .top_0()
        .flex()
        .items_center()
        .bg(p.surface)
        .pb(px(1.))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(1.))
                .bg(p.border),
        )
}

fn drag_window(bar: Div) -> Div {
    bar.window_control_area(WindowControlArea::Drag)
        // Windows does this itself for the drag area.
        .when(cfg!(target_os = "macos"), |d| {
            d.on_mouse_down(gpui::MouseButton::Left, |e, window, _| {
                match e.click_count {
                    2 => window.titlebar_double_click(),
                    _ => window.start_window_move(),
                }
            })
        })
}

// The Windows window is frameless, so the bar carries the caption buttons; the OS handles their clicks through hit-testing.
fn window_controls(window: &Window, cx: &App) -> impl IntoElement {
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
