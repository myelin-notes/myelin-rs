use editor::Covered;
use gpui::{
    Context, Entity, IntoElement, Render, Role, Window, WindowControlArea, div, prelude::*, px,
};
use ui::{FormFactor, Layout, Theme, icon, icons};

use crate::settings::Settings;
#[cfg(not(target_family = "wasm"))]
use crate::{
    sidebar::{self, Sidebar, SidebarEvent, SyncLine},
    workspace,
};

// Short enough on macOS that the overlaid traffic lights centre in it.
pub const HEIGHT: f32 = if cfg!(target_os = "macos") { 32. } else { 40. };
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 78. } else { 0. };

/// The window's top bar, overlaid on the editor, or on the settings page that replaces it while open, so the canvas keeps its window-space coordinates.
pub struct Shell {
    editor: Entity<editor::Editor>,
    settings: Entity<Settings>,
    settings_open: bool,
    #[cfg(not(target_family = "wasm"))]
    library: Option<(Entity<Sidebar>, Entity<SyncLine>)>,
}

impl Shell {
    pub fn settings(&self) -> &Entity<Settings> {
        &self.settings
    }

    pub fn new(
        editor: Entity<editor::Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = cx.new(|cx| Settings::new(editor.clone(), cx));
        #[cfg(not(target_family = "wasm"))]
        let library = workspace::try_global(cx).map(|workspace| {
            let sidebar = cx.new(|cx| Sidebar::new(editor.clone(), workspace, window, cx));
            cx.subscribe_in(&sidebar, window, Self::on_sidebar).detach();
            cx.observe(&sidebar, |_, _, cx| cx.notify()).detach();
            (sidebar, cx.new(SyncLine::new))
        });
        #[cfg(target_family = "wasm")]
        let _ = window;
        Self {
            editor,
            settings,
            settings_open: false,
            #[cfg(not(target_family = "wasm"))]
            library,
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn sidebar(&self) -> Option<&Entity<Sidebar>> {
        self.library.as_ref().map(|(sidebar, _)| sidebar)
    }

    fn show_settings(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open == open {
            return;
        }
        self.settings_open = open;
        if !open {
            self.settings.update(cx, |s, cx| s.closed(cx));
            self.editor.update(cx, |e, cx| e.focus(window, cx));
        }
        cx.notify();
    }

    #[cfg(not(target_family = "wasm"))]
    fn on_sidebar(
        &mut self,
        _: &Entity<Sidebar>,
        event: &SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // The editor keeps the focus it was just given.
            SidebarEvent::Opened if self.settings_open => {
                self.settings_open = false;
                self.settings.update(cx, |s, cx| s.closed(cx));
                cx.notify();
            }
            SidebarEvent::Opened => {}
            SidebarEvent::RepositorySettings => {
                self.show_settings(true, window, cx);
                self.settings.update(cx, |s, cx| s.reveal_sync(window, cx));
            }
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
            this.show_settings(!this.settings_open, window, cx)
        }));
        // Narrow windows and touch devices have no column; phase 5 gives the narrow ones a drawer.
        #[cfg(not(target_family = "wasm"))]
        let column = self
            .library
            .as_ref()
            .filter(|_| Layout::get(cx).form_factor == FormFactor::Desktop);
        #[cfg(not(target_family = "wasm"))]
        let toggle = column.map(|(sidebar, _)| {
            let collapsed = sidebar.read(cx).collapsed();
            let label = if collapsed {
                ui::t!(cx, sidebar.expand)
            } else {
                ui::t!(cx, sidebar.collapse)
            };
            let sidebar = sidebar.clone();
            ui::mini_button(
                "tab-bar-sidebar",
                label,
                icons::PANEL_LEFT,
                false,
                &th,
                Layout::get(cx),
            )
            .aria_expanded(!collapsed)
            .occlude()
            .on_click(move |_, _, cx| sidebar.update(cx, |s, cx| s.toggle_collapsed(cx)))
        });
        #[cfg(target_family = "wasm")]
        let toggle = None::<gpui::Div>;
        #[cfg(not(target_family = "wasm"))]
        let column = column.filter(|(sidebar, _)| !sidebar.read(cx).collapsed());
        #[cfg(not(target_family = "wasm"))]
        let covered = column.map_or(0., |(sidebar, _)| sidebar.read(cx).width());
        #[cfg(target_family = "wasm")]
        let covered = 0.;
        // The canvas keeps the whole window; its controls only need to know what is over it.
        if cx.try_global::<Covered>().is_none_or(|c| c.0 != covered) {
            window.defer(cx, move |_, cx| cx.set_global(Covered(covered)));
        }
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
            .child(div().flex().items_center().px_2().children(toggle))
            .child(div().flex_1())
            .child(div().flex().items_center().px_2().child(settings))
            .when(cfg!(target_os = "windows"), |bar| {
                bar.child(window_controls(window, cx))
            });
        let content = if self.settings_open {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .left(px(covered))
                .child(self.settings.clone())
                .into_any_element()
        } else {
            self.editor.clone().into_any_element()
        };
        #[cfg(not(target_family = "wasm"))]
        let panel = column.map(|(sidebar, sync_line)| {
            [
                sidebar::column(sidebar, sync_line, window, cx)
                    .absolute()
                    .top(px(HEIGHT))
                    .bottom_0()
                    .left_0()
                    .w(px(covered))
                    .into_any_element(),
                div()
                    .absolute()
                    .top(px(HEIGHT))
                    .bottom_0()
                    .left(px(covered - 1.))
                    .child(sidebar::resize_handle(sidebar, window, cx))
                    .into_any_element(),
            ]
        });
        #[cfg(target_family = "wasm")]
        let panel = None::<[gpui::AnyElement; 0]>;
        div()
            .size_full()
            .relative()
            .child(content)
            .children(panel.into_iter().flatten())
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
