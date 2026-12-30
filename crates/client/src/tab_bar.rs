#[cfg(not(target_family = "wasm"))]
mod panes;

use gpui::{
    AnyElement, Context, Div, Entity, IntoElement, Render, Role, Window, WindowControlArea,
    div, prelude::*, px,
};
#[cfg(not(target_family = "wasm"))]
use gpui::{KeyDownEvent, point};
#[cfg(not(target_family = "wasm"))]
use gpui_elements::editable_text::actions::Escape;
#[cfg(not(target_family = "wasm"))]
use ui::FormFactor;
use ui::{Layout, Theme, icon, icons};

use crate::settings::Settings;
#[cfg(not(target_family = "wasm"))]
use crate::sidebar::{self, Sidebar};
#[cfg(not(target_family = "wasm"))]
use panes::LibraryViews;

// Short enough on macOS that the overlaid traffic lights centre in it.
pub const HEIGHT: f32 = if cfg!(target_os = "macos") { 32. } else { 40. };
const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 78. } else { 0. };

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

/// The settings page over a pane, or over the window where there is no library.
struct Page {
    settings: Entity<Settings>,
    open: bool,
}

impl Page {
    fn new(editor: Entity<editor::Editor>, cx: &mut Context<Shell>) -> Self {
        Self {
            settings: cx.new(|cx| Settings::new(editor, cx)),
            open: false,
        }
    }

    /// Whether that changed anything.
    fn set(&mut self, open: bool, cx: &mut Context<Shell>) -> bool {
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

/// The window's top bars, overlaid on the editor, or on the home or settings page that replaces it, so the canvas keeps its window-space coordinates.
pub struct Shell {
    /// A window without a library has one editor and no panes.
    alone: Option<(Entity<editor::Editor>, Page)>,
    #[cfg(not(target_family = "wasm"))]
    library: Option<LibraryViews>,
    /// Whether the system's back is the app's to handle, as last told to the platform.
    back_enabled: bool,
}

impl Shell {
    fn page(&self) -> &Page {
        #[cfg(not(target_family = "wasm"))]
        if let Some(library) = &self.library {
            return &library.focused_views().page;
        }
        &self.alone.as_ref().expect("a library or an editor").1
    }

    /// The focused pane's.
    pub fn settings(&self) -> &Entity<Settings> {
        &self.page().settings
    }

    pub fn new(
        editor: Entity<editor::Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Layout::update(window, cx);
        #[cfg(not(target_family = "wasm"))]
        let library = LibraryViews::new(window, cx);
        #[cfg(target_family = "wasm")]
        let library = None::<()>;
        let alone = library
            .is_none()
            .then(|| (editor.clone(), Page::new(editor, cx)));
        let mut this = Self {
            alone,
            #[cfg(not(target_family = "wasm"))]
            library,
            back_enabled: false,
        };
        #[cfg(not(target_family = "wasm"))]
        this.open_panes(window, cx);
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

    /// Hands the keys to what the focused pane shows.
    fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        if self.library.is_some() {
            return self.focus_pane_page(window, cx);
        }
        if let Some((editor, _)) = &self.alone {
            editor.update(cx, |e, cx| e.focus(window, cx));
        }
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

    /// Whether [`Self::back`] has anything to do; otherwise the system backgrounds the app.
    pub fn back_enabled(&self) -> bool {
        self.back_enabled
    }

    fn update_back(&mut self, cx: &mut Context<Self>) {
        #[cfg(not(target_family = "wasm"))]
        let enabled = self.page().open || self.library_back_enabled(cx);
        #[cfg(target_family = "wasm")]
        let enabled = false;
        if std::mem::replace(&mut self.back_enabled, enabled) != enabled {
            platform_adapter::back::set_enabled(enabled);
        }
        let _ = cx;
    }

    fn close_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, page)) = &mut self.alone else {
            return;
        };
        if page.set(false, cx) {
            self.focus_page(window, cx);
            cx.notify();
        }
    }

    fn render_alone(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let layout = Layout::get(cx);
        let safe = safe_area(cx);
        let bar_height = bar_height(layout, cx) + safe.top;
        let th = Theme::get(cx);
        let (editor, page) = self.alone.as_ref().expect("no library");
        let (editor, open) = (editor.clone(), page.open);
        let settings = page.settings.clone();
        let button =
            settings_button(open, &th, cx).on_click(cx.listener(|this, _, window, cx| {
                let Some((_, page)) = &mut this.alone else {
                    return;
                };
                match page.open {
                    true => this.close_page(window, cx),
                    false => {
                        page.set(true, cx);
                        cx.notify();
                    }
                }
            }));
        let size = window.viewport_size();
        editor.update(cx, |e, cx| match open {
            true => e.hide(cx),
            false => e.set_area(
                editor::Area {
                    origin: [0.; 2],
                    shown: editor::Rect::sized([size.width.as_f32(), size.height.as_f32()]),
                },
                cx,
            ),
        });
        settings.update(cx, |s, _| s.width = size.width.as_f32());
        let content = match open {
            true => settings.into_any_element(),
            false => editor.into_any_element(),
        };
        let bar = drag_window(title_bar(&th))
            .id("tab-bar")
            .left_0()
            .right_0()
            .h(bar_height)
            .pt(safe.top)
            .pl(px(TRAFFIC_LIGHT_INSET) + safe.left)
            .pr(safe.right)
            .child(div().flex_1())
            .child(div().flex().items_center().px_2().child(button))
            .when(cfg!(target_os = "windows"), |bar| {
                bar.child(window_controls(window, cx))
            });
        div().size_full().relative().child(content).child(bar)
    }
}

fn safe_area(cx: &gpui::App) -> gpui::Edges<gpui::Pixels> {
    cx.try_global::<editor::Insets>()
        .map(|i| i.0.safe_area)
        .unwrap_or_default()
}

/// Never shorter than the home button.
fn bar_height(layout: Layout, cx: &gpui::App) -> gpui::Pixels {
    match layout.comfortable() {
        true => px(HEIGHT).max(Theme::get(cx).space(layout).control_sm),
        false => px(HEIGHT),
    }
}

fn settings_button(open: bool, th: &Theme, cx: &gpui::App) -> gpui::Stateful<Div> {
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

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The editor normally does this, but it isn't rendered while settings is open.
        Layout::update(window, cx);
        self.update_back(cx);
        #[cfg(not(target_family = "wasm"))]
        let root: AnyElement = match self.library {
            Some(_) => self.render_panes(window, cx),
            None => self.render_alone(window, cx),
        }
        .into_any_element();
        #[cfg(target_family = "wasm")]
        let root: AnyElement = self.render_alone(window, cx).into_any_element();
        div()
            .size_full()
            .relative()
            .child(root)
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
        let editor = library.workspace.read(cx).editor();
        if open && editor.read(cx).is_focused(window, cx) {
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
