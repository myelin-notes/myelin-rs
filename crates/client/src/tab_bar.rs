use editor::Covered;
use gpui::{
    Context, Entity, IntoElement, Render, Role, Window, WindowControlArea, div, prelude::*, px,
};
use ui::{FormFactor, Layout, Theme, icon, icons};

use crate::settings::Settings;
#[cfg(not(target_family = "wasm"))]
use crate::{
    home::{Home, HomeEvent},
    sidebar::{self, Sidebar, SidebarEvent, SyncLine},
    workspace::{self, Workspace},
};

// Short enough on macOS that the overlaid traffic lights centre in it.
pub const HEIGHT: f32 = if cfg!(target_os = "macos") { 32. } else { 40. };
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 78. } else { 0. };

#[cfg(not(target_family = "wasm"))]
struct LibraryViews {
    sidebar: Entity<Sidebar>,
    sync_line: Entity<SyncLine>,
    home: Entity<Home>,
    workspace: Entity<Workspace>,
    /// No note is open, so the home page stands where the canvas would.
    at_home: bool,
}

/// The window's top bar, overlaid on the editor, or on the home or settings page that replaces it, so the canvas keeps its window-space coordinates.
pub struct Shell {
    editor: Entity<editor::Editor>,
    settings: Entity<Settings>,
    settings_open: bool,
    #[cfg(not(target_family = "wasm"))]
    library: Option<LibraryViews>,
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
            let sidebar =
                cx.new(|cx| Sidebar::new(editor.clone(), workspace.clone(), window, cx));
            cx.subscribe_in(&sidebar, window, Self::on_sidebar).detach();
            cx.observe(&sidebar, |_, _, cx| cx.notify()).detach();
            let home = cx.new(|cx| Home::new(workspace.clone(), window, cx));
            cx.subscribe_in(&home, window, |this, _, event, window, cx| match event {
                HomeEvent::RepositorySettings => this.reveal_repository(window, cx),
            })
            .detach();
            cx.observe_in(&workspace, window, Self::on_workspace)
                .detach();
            let at_home = workspace.read(cx).current().is_none();
            if at_home {
                home.update(cx, |h, cx| h.focus(window, cx));
            }
            LibraryViews {
                sidebar,
                sync_line: cx.new(SyncLine::new),
                home,
                workspace,
                at_home,
            }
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
        self.library.as_ref().map(|l| &l.sidebar)
    }

    /// Hands the keys back to whichever of the home page and the canvas is showing.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        if let Some(library) = self.library.as_ref().filter(|l| l.at_home) {
            return library.home.update(cx, |h, cx| h.focus(window, cx));
        }
        self.editor.update(cx, |e, cx| e.focus(window, cx));
    }

    #[cfg(not(target_family = "wasm"))]
    fn on_workspace(
        &mut self,
        workspace: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at_home = workspace.read(cx).current().is_none();
        let Some(library) = &mut self.library else {
            return;
        };
        if std::mem::replace(&mut library.at_home, at_home) == at_home {
            return;
        }
        if at_home {
            // The blank canvas the workspace put up was given the keys, and is not on screen.
            cx.defer_in(window, |this, window, cx| {
                let lost =
                    this.editor.read(cx).is_focused(window, cx) || window.focused(cx).is_none();
                if lost && !this.settings_open {
                    this.focus_page(window, cx);
                }
            });
        }
        cx.notify();
    }

    fn show_settings(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open == open {
            return;
        }
        self.settings_open = open;
        if !open {
            self.settings.update(cx, |s, cx| s.closed(cx));
            self.focus_page(window, cx);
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
            SidebarEvent::RepositorySettings => self.reveal_repository(window, cx),
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn reveal_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_settings(true, window, cx);
        self.settings.update(cx, |s, cx| s.reveal_sync(window, cx));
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
        let home = self.library.as_ref().map(|library| {
            ui::mini_button(
                "tab-bar-home",
                ui::t!(cx, tabBar.library),
                icons::HOUSE,
                library.at_home && !self.settings_open,
                &th,
                Layout::get(cx),
            )
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| {
                this.show_settings(false, window, cx);
                if let Some(library) = &this.library {
                    let workspace = library.workspace.clone();
                    workspace.update(cx, |w, cx| w.close_note(window, cx));
                }
            }))
        });
        #[cfg(target_family = "wasm")]
        let home = None::<gpui::Div>;
        #[cfg(not(target_family = "wasm"))]
        let toggle = column.map(|LibraryViews { sidebar, .. }| {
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
        let column = column.filter(|l| !l.sidebar.read(cx).collapsed());
        #[cfg(not(target_family = "wasm"))]
        let covered = column.map_or(0., |l| l.sidebar.read(cx).width());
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .px_2()
                    .children(toggle)
                    .children(home),
            )
            .child(div().flex_1())
            .child(div().flex().items_center().px_2().child(settings))
            .when(cfg!(target_os = "windows"), |bar| {
                bar.child(window_controls(window, cx))
            });
        #[cfg(not(target_family = "wasm"))]
        let page = self.library.as_ref().filter(|l| l.at_home).map(|l| {
            l.home.update(cx, |h, _| h.covered = covered);
            l.home.clone()
        });
        #[cfg(target_family = "wasm")]
        let page = None::<gpui::Empty>;
        let beside = || div().absolute().bottom_0().right_0().left(px(covered));
        let content = if self.settings_open {
            beside()
                .top_0()
                .child(self.settings.clone())
                .into_any_element()
        } else if let Some(home) = page {
            beside().top(px(HEIGHT)).child(home).into_any_element()
        } else {
            self.editor.clone().into_any_element()
        };
        #[cfg(not(target_family = "wasm"))]
        let panel = column.map(
            |LibraryViews {
                 sidebar, sync_line, ..
             }| {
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
            },
        );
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
