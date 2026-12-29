use editor::Covered;
use gpui::{
    Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Render, Role, Window,
    WindowControlArea, div, point, prelude::*, px,
};
#[cfg(not(target_family = "wasm"))]
use gpui_elements::editable_text::actions::Escape;
use ui::{FormFactor, Layout, Theme, icon, icons};

use crate::settings::Settings;
#[cfg(not(target_family = "wasm"))]
use crate::{
    home::{Home, HomeEvent},
    sidebar::{self, Sidebar, SidebarEvent, SyncLine},
    tab_strip::{self, TabStrip},
    workspace::{self, OpenState, Opened, Workspace},
};
#[cfg(not(target_family = "wasm"))]
use futures::StreamExt;

// Short enough on macOS that the overlaid traffic lights centre in it.
pub const HEIGHT: f32 = if cfg!(target_os = "macos") { 32. } else { 40. };
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 78. } else { 0. };

#[cfg(not(target_family = "wasm"))]
struct LibraryViews {
    sidebar: Entity<Sidebar>,
    sync_line: Entity<SyncLine>,
    home: Entity<Home>,
    tabs: Entity<TabStrip>,
    workspace: Entity<Workspace>,
    /// No note is open, so the home page stands where the canvas would.
    at_home: bool,
    /// Kept while the window is wider, as Tauri does.
    drawer_open: bool,
    drawer_focus: FocusHandle,
    /// What had the keys before the drawer took them.
    drawer_opener: Option<FocusHandle>,
}

#[cfg(not(target_family = "wasm"))]
gpui::actions!(tabs, [CloseTab]);

#[cfg(not(target_family = "wasm"))]
pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([gpui::KeyBinding::new("secondary-w", CloseTab, None)]);
    // For the whole app, since a window only hears actions while what has its focus is drawn.
    cx.on_action(|_: &CloseTab, cx| {
        cx.defer(|cx| {
            let shell = cx.active_window().and_then(|w| w.downcast::<Shell>());
            if let Some(shell) = shell {
                shell
                    .update(cx, |shell, window, cx| shell.close_tab(window, cx))
                    .ok();
            }
        })
    });
}

/// The window's top bar, overlaid on the editor, or on the home or settings page that replaces it, so the canvas keeps its window-space coordinates.
pub struct Shell {
    editor: Entity<editor::Editor>,
    settings: Entity<Settings>,
    settings_open: bool,
    #[cfg(not(target_family = "wasm"))]
    library: Option<LibraryViews>,
    /// Whether the system's back is the app's to handle, as last told to the platform.
    back_enabled: bool,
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
        Layout::update(window, cx);
        let settings = cx.new(|cx| Settings::new(editor.clone(), cx));
        #[cfg(not(target_family = "wasm"))]
        let library = workspace::of(window.window_handle().window_id(), cx).map(|workspace| {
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
            cx.subscribe_in(&workspace, window, |this, _, _: &Opened, window, cx| {
                this.show_settings(false, window, cx)
            })
            .detach();
            let tabs =
                cx.new(|cx| TabStrip::new(editor.clone(), workspace.clone(), window, cx));
            let at_home = workspace.read(cx).current().is_none();
            cx.observe_global::<editor::Insets>(|_, cx| cx.notify())
                .detach();
            let mut presses = platform_adapter::back::subscribe();
            cx.spawn_in(window, async move |this, cx| {
                while presses.next().await.is_some() {
                    if this
                        .update_in(cx, |this, window, cx| this.back(window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            if at_home && !Layout::get(cx).comfortable() {
                home.update(cx, |h, cx| h.focus(window, cx));
            }
            LibraryViews {
                sidebar,
                sync_line: cx.new(SyncLine::new),
                home,
                tabs,
                workspace,
                at_home,
                drawer_open: false,
                drawer_focus: cx.focus_handle(),
                drawer_opener: None,
            }
        });
        #[cfg(target_family = "wasm")]
        let _ = window;
        let mut this = Self {
            editor,
            settings,
            settings_open: false,
            #[cfg(not(target_family = "wasm"))]
            library,
            back_enabled: false,
        };
        // Phones and tablets have no home page to focus: the library takes its place.
        if Layout::get(cx).comfortable() {
            this.focus_page(window, cx);
        }
        this
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn sidebar(&self) -> Option<&Entity<Sidebar>> {
        self.library.as_ref().map(|l| &l.sidebar)
    }

    /// Hands the keys back to whichever of the home page and the canvas is showing.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        if let Some(library) = self.library.as_ref().filter(|l| l.at_home) {
            if Self::shows_library_page(library, cx) {
                let focus = library.sidebar.read(cx).tree_focus().clone();
                return window.focus(&focus, cx);
            }
            return library.home.update(cx, |h, cx| h.focus(window, cx));
        }
        self.editor.update(cx, |e, cx| e.focus(window, cx));
    }

    /// Phones and tablets list the library where the home page stands, except for a file that can't open.
    #[cfg(not(target_family = "wasm"))]
    fn shows_library_page(library: &LibraryViews, cx: &Context<Self>) -> bool {
        Layout::get(cx).comfortable()
            && !matches!(library.workspace.read(cx).state(), OpenState::Failed(..))
    }

    #[cfg(not(target_family = "wasm"))]
    fn open_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &mut self.library else {
            return;
        };
        library.drawer_open = true;
        library.drawer_opener = window.focused(cx);
        let drawer = library.drawer_focus.clone();
        window.focus(&drawer, cx);
        // Onto the tree once it has drawn; the drawer keeps the keys while there is none.
        let tree = library.sidebar.read(cx).tree_focus().clone();
        window.on_next_frame(move |window, cx| {
            if drawer.is_focused(window) && drawer.contains(&tree, window) {
                window.focus(&tree, cx);
            }
        });
        cx.notify();
    }

    /// Gives the keys back, unless something else is about to take them.
    #[cfg(not(target_family = "wasm"))]
    fn close_drawer(&mut self, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &mut self.library else {
            return;
        };
        if !std::mem::take(&mut library.drawer_open) {
            return;
        }
        let opener = library.drawer_opener.take();
        library.sidebar.update(cx, |s, cx| s.release_focus(cx));
        if restore {
            match opener {
                Some(opener) => window.focus(&opener, cx),
                None => self.focus_page(window, cx),
            }
        }
        cx.notify();
    }

    /// The system's back: a menu or dialog, then the search, then a folder, then the note.
    #[cfg(not(target_family = "wasm"))]
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            return self.show_settings(false, window, cx);
        }
        let Some(library) = &self.library else { return };
        if library.at_home && Self::shows_library_page(library, cx) {
            let sidebar = library.sidebar.clone();
            sidebar.update(cx, |s, cx| s.back(window, cx));
        } else {
            let workspace = library.workspace.clone();
            workspace.update(cx, |w, cx| w.show_home(window, cx));
            self.focus_page(window, cx);
        }
    }

    /// Whether [`Self::back`] has anything to do; otherwise the system backgrounds the app.
    pub fn back_enabled(&self) -> bool {
        self.back_enabled
    }

    fn update_back(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        let enabled = self.settings_open
            || self.library.as_ref().is_some_and(|l| {
                !l.at_home
                    || !Self::shows_library_page(l, cx)
                    || l.sidebar.read(cx).can_back(cx)
            });
        #[cfg(target_family = "wasm")]
        let enabled = false;
        if std::mem::replace(&mut self.back_enabled, enabled) != enabled {
            platform_adapter::back::set_enabled(enabled);
        }
        let _ = cx;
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

    /// The page over the tab goes first, as in Tauri.
    #[cfg(not(target_family = "wasm"))]
    fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open {
            return self.show_settings(false, window, cx);
        }
        let Some(library) = &self.library else { return };
        library.workspace.clone().update(cx, |w, cx| {
            if let Some(key) = w.tabs().active().map(|t| t.key) {
                w.close_tab(key, window, cx);
            }
        });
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
            SidebarEvent::Opened => {
                if self.library.as_ref().is_some_and(|l| l.drawer_open) {
                    self.close_drawer(false, window, cx);
                    self.focus_page(window, cx);
                }
            }
            SidebarEvent::Settings => self.show_settings(true, window, cx),
            SidebarEvent::Dismiss => self.close_drawer(true, window, cx),
            SidebarEvent::RepositorySettings => {
                self.close_drawer(false, window, cx);
                self.reveal_repository(window, cx)
            }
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
        self.update_back(cx);
        let layout = Layout::get(cx);
        let safe = cx
            .try_global::<editor::Insets>()
            .map(|i| i.0.safe_area)
            .unwrap_or_default();
        // Never shorter than the home button.
        let bar = match layout.comfortable() {
            true => px(HEIGHT).max(Theme::get(cx).space(layout).control_sm),
            false => px(HEIGHT),
        };
        let bar_height = bar + safe.top;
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
        #[cfg(not(target_family = "wasm"))]
        let phone_library = layout.phone() && self.library.is_some();
        #[cfg(target_family = "wasm")]
        let phone_library = false;
        // Narrow windows have the drawer instead, and phones and tablets the full page.
        #[cfg(not(target_family = "wasm"))]
        let column = self
            .library
            .as_ref()
            .filter(|_| layout.form_factor == FormFactor::Desktop);
        #[cfg(not(target_family = "wasm"))]
        let home = self.library.as_ref().map(|library| {
            ui::mini_button(
                "tab-bar-home",
                ui::t!(cx, tabBar.library),
                icons::HOUSE,
                library.workspace.read(cx).tabs().active().is_none() && !self.settings_open,
                &th,
                Layout::get(cx),
            )
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| {
                this.show_settings(false, window, cx);
                if let Some(library) = &this.library {
                    let workspace = library.workspace.clone();
                    workspace.update(cx, |w, cx| w.show_home(window, cx));
                }
            }))
        });
        #[cfg(target_family = "wasm")]
        let home = None::<gpui::Div>;
        #[cfg(not(target_family = "wasm"))]
        let narrow = self
            .library
            .as_ref()
            .filter(|_| layout.form_factor == FormFactor::SmallDesktop);
        #[cfg(not(target_family = "wasm"))]
        let toggle = column.or(narrow).map(|library| {
            let drawer = narrow.is_some();
            let shown = if drawer {
                library.drawer_open
            } else {
                !library.sidebar.read(cx).collapsed()
            };
            let label = if shown {
                ui::t!(cx, sidebar.collapse)
            } else {
                ui::t!(cx, sidebar.expand)
            };
            ui::mini_button(
                "tab-bar-sidebar",
                label,
                icons::PANEL_LEFT,
                false,
                &th,
                layout,
            )
            .aria_expanded(shown)
            .occlude()
            .on_click(cx.listener(move |this, _, window, cx| {
                if drawer {
                    this.open_drawer(window, cx);
                } else if let Some(library) = &this.library {
                    library.sidebar.update(cx, |s, cx| s.toggle_collapsed(cx));
                }
            }))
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
        if Covered::get(window, cx) != covered {
            window.defer(cx, move |window, cx| Covered::set(covered, window, cx));
        }
        #[cfg(not(target_family = "wasm"))]
        let tabs = self.library.as_ref().map(|l| {
            if layout.phone() {
                let active = l.workspace.read(cx).tabs().active();
                let title = match active.map(|t| t.title.clone()) {
                    Some(title) => title.into(),
                    None => ui::t!(cx, tabBar.library),
                };
                return ui::named(div(), Role::Heading, "tab-bar-title", title.clone())
                    .px_2()
                    .text_center()
                    .truncate()
                    .font_family(th.tokens.fonts.ui.clone())
                    .text_size(px(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(p.fg)
                    .child(title)
                    .into_any_element();
            }
            l.tabs.update(cx, |t, _| t.covered = self.settings_open);
            // Down over the bar's bottom line, which the active tab breaks.
            div()
                .h(px(tab_strip::TAB_HEIGHT))
                .mb(px(-1.))
                .child(l.tabs.clone())
                .into_any_element()
        });
        #[cfg(target_family = "wasm")]
        let tabs = None::<gpui::Empty>;
        let bar = div()
            .id("tab-bar")
            .occlude()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(bar_height)
            .pt(safe.top)
            .pl(px(TRAFFIC_LIGHT_INSET) + safe.left)
            .pr(safe.right)
            .flex()
            .items_center()
            .bg(p.surface)
            .pb(px(1.))
            .window_control_area(WindowControlArea::Drag)
            // Windows does this itself for the drag area.
            .when(cfg!(target_os = "macos"), |d| {
                d.on_mouse_down(gpui::MouseButton::Left, |e, window, _| {
                    match e.click_count {
                        2 => window.titlebar_double_click(),
                        _ => window.start_window_move(),
                    }
                })
            })
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(1.))
                    .bg(p.border),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .px_2()
                    .children(toggle)
                    .children(home),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .map(|d| {
                        if layout.phone() {
                            d.justify_center()
                        } else {
                            d.justify_end()
                        }
                    })
                    .children(tabs),
            )
            .children(
                // A phone's settings button is on the library page, as in Tauri.
                (!phone_library).then(|| div().flex().items_center().px_2().child(settings)),
            )
            .when(cfg!(target_os = "windows"), |bar| {
                bar.child(window_controls(window, cx))
            });
        #[cfg(not(target_family = "wasm"))]
        let page = self.library.as_ref().filter(|l| l.at_home).map(|l| {
            if Self::shows_library_page(l, cx) {
                return gpui::AnyView::from(l.sidebar.clone());
            }
            l.home.update(cx, |h, _| h.covered = covered);
            gpui::AnyView::from(l.home.clone())
        });
        #[cfg(target_family = "wasm")]
        let page = None::<gpui::Empty>;
        let beside = || div().absolute().bottom_0().right_0().left(px(covered));
        let content = if self.settings_open {
            beside()
                .top_0()
                .child(self.settings.clone())
                .into_any_element()
        } else if let Some(page) = page {
            beside().top(bar_height).child(page).into_any_element()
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
        #[cfg(not(target_family = "wasm"))]
        let drawer = self.drawer(window, cx);
        #[cfg(target_family = "wasm")]
        let drawer = None::<gpui::Empty>;
        div()
            .size_full()
            .relative()
            .child(content)
            .children(panel.into_iter().flatten())
            .child(bar)
            .children(drawer)
            .child(ui::toasts(window, cx))
    }
}

#[cfg(not(target_family = "wasm"))]
impl Shell {
    /// The sidebar over the content, in windows too narrow for the column.
    fn drawer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let library = self
            .library
            .as_ref()
            .filter(|_| Layout::get(cx).form_factor == FormFactor::SmallDesktop)?;
        let th = Theme::get(cx);
        let open = library.drawer_open;
        let width = (window.viewport_size().width * 0.85).min(px(320.));
        let focus = library.drawer_focus.clone();
        let (sidebar, sync_line) = (library.sidebar.clone(), library.sync_line.clone());
        // Closing the open note can hand the keys to the blank canvas underneath.
        if open && self.editor.read(cx).is_focused(window, cx) {
            let tree = sidebar.read(cx).tree_focus().clone();
            window.on_next_frame(move |window, cx| window.focus(&tree, cx));
        }
        let me = cx.entity();
        let close = move |window: &mut Window, cx: &mut gpui::App| {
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
