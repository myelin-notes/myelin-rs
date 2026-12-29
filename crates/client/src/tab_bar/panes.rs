//! A window with a library: its panes laid out beside the sidebar, their bars and dividers, and tabs dragged between them.

use std::time::Duration;

use editor::Editor;
use futures::StreamExt;
use gpui::{
    Animation, AnimationExt as _, App, AppContext as _, ClickEvent, ColorExt as _, Context,
    DispatchPhase, Div, DragMoveEvent, Entity, FocusHandle, HitboxBehavior, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Role, SharedString,
    Subscription, Window, canvas, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use ui::{FormFactor, Layout, Theme, icons};

use super::{
    HEIGHT, Page, Shell, TRAFFIC_LIGHT_INSET, bar_height, drag_window, safe_area,
    settings_button, title_bar, window_controls,
};
use crate::{
    home::{Home, HomeEvent},
    panes::{Axis, Divider, Drop, MIN, PaneId, Rect, SplitId, drop_at},
    sidebar::{self, Sidebar, SyncLine},
    tab_strip::{self, Dragged, TabDrag, TabStrip},
    workspace::{self, OpenState, Opened, Workspace},
};

/// A drag this near a window edge has left the window.
const WINDOW_EDGE: f32 = 8.;
const KEY_STEP: f32 = 0.05;

pub(super) struct LibraryViews {
    pub(super) sidebar: Entity<Sidebar>,
    pub(super) sync_line: Entity<SyncLine>,
    pub(super) workspace: Entity<Workspace>,
    panes: Vec<PaneViews>,
    /// The pane whose elements have the plain focus handles.
    focused: PaneId,
    /// Kept while the window is wider, as Tauri does.
    pub(super) drawer_open: bool,
    pub(super) drawer_focus: FocusHandle,
    /// What had the keys before the drawer took them.
    pub(super) drawer_opener: Option<FocusHandle>,
    drag: Option<Dragging>,
    /// The split under the pointer's drag, and how far from its line the drag started.
    resizing: Option<(SplitId, f32)>,
    /// As last drawn: each pane's bar, and where on it a dropped tab may split.
    bars: Vec<(PaneId, Rect)>,
    zones: Vec<(PaneId, Rect)>,
    _escape: Subscription,
}

pub(super) struct PaneViews {
    id: PaneId,
    editor: Entity<Editor>,
    strip: Entity<TabStrip>,
    home: Entity<Home>,
    pub(super) page: Page,
    /// Around the content and the bar, to see the keyboard move into either.
    body: FocusHandle,
    bar: FocusHandle,
    /// No note is open, so the home page stands where the canvas would.
    at_home: bool,
    _subscriptions: [Subscription; 5],
}

struct Dragging {
    tab: TabDrag,
    over: Option<Over>,
}

#[derive(Clone, Copy)]
enum Over {
    Bar(PaneId, usize),
    Body(PaneId, Drop),
}

struct ResizeSplit(SplitId);

struct Nothing;

impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// Nonzero, since 0 is the scope of the focused pane and all that is outside panes.
fn scope(pane: PaneId) -> u64 {
    pane.0 + 1
}

impl LibraryViews {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Shell>) -> Option<Self> {
        let workspace = workspace::of(window.window_handle().window_id(), cx)?;
        let editor = workspace.read(cx).editor().clone();
        let sidebar = cx.new(|cx| Sidebar::new(workspace.clone(), window, cx));
        cx.subscribe_in(&sidebar, window, Shell::on_sidebar)
            .detach();
        cx.observe(&sidebar, |_, _, cx| cx.notify()).detach();
        cx.observe_in(&workspace, window, |this, _, window, cx| {
            this.sync_panes(window, cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&workspace, window, |this, _, event: &Opened, window, cx| {
            this.sync_panes(window, cx);
            this.show_page(event.0, false, window, cx);
        })
        .detach();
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
        let me = cx.weak_entity();
        // A drag holds no focus, so its Escape is caught before anything else sees it.
        let escape = cx.intercept_keystrokes(move |e, window, cx| {
            if e.keystroke.key != "escape" {
                return;
            }
            me.update(cx, |this, cx| {
                if this.end_drag(cx).is_some() {
                    cx.stop_active_drag(window);
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        let focused = workspace.read(cx).focused();
        // The first editor took the keys; the sidebar's tree isn't drawn yet.
        editor.update(cx, |e, cx| e.focus(window, cx));
        Some(Self {
            sidebar,
            sync_line: cx.new(SyncLine::new),
            workspace,
            panes: Vec::new(),
            focused,
            drawer_open: false,
            drawer_focus: cx.focus_handle(),
            drawer_opener: None,
            drag: None,
            resizing: None,
            bars: Vec::new(),
            zones: Vec::new(),
            _escape: escape,
        })
    }

    fn views(&self, pane: PaneId) -> Option<&PaneViews> {
        self.panes.iter().find(|p| p.id == pane)
    }

    pub(super) fn focused_views(&self) -> &PaneViews {
        self.views(self.focused).expect("the focused pane's views")
    }

    /// Phones and tablets list the library where the home page stands, except in a split or for a file that can't open.
    fn shows_library_page(&self, cx: &App) -> bool {
        let workspace = self.workspace.read(cx);
        Layout::get(cx).comfortable()
            && workspace.panes().ids().len() == 1
            && !matches!(workspace.state(), OpenState::Failed(..))
    }
}

impl Shell {
    pub(super) fn open_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_panes(window, cx);
        let Some(library) = &self.library else { return };
        let views = library.focused_views();
        if views.at_home && !Layout::get(cx).comfortable() {
            views.home.clone().update(cx, |h, cx| h.focus(window, cx));
        }
    }

    fn pane_views(
        workspace: &Entity<Workspace>,
        id: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneViews> {
        let editor = workspace.read(cx).editor_of(id)?.clone();
        let at_home = workspace.read(cx).current_of(id).is_none();
        let strip = cx.new(|cx| TabStrip::new(workspace.clone(), id, window, cx));
        let home = cx.new(|cx| Home::new(workspace.clone(), id, window, cx));
        let (body, bar) = (cx.focus_handle(), cx.focus_handle());
        let subscriptions = [
            cx.subscribe_in(
                &home,
                window,
                move |this, _, event, window, cx| match event {
                    HomeEvent::RepositorySettings => {
                        this.press_pane(id, window, cx);
                        this.reveal_repository(window, cx)
                    }
                },
            ),
            cx.subscribe(&strip, |this, _, &Dragged(tab), _| {
                if let Some(library) = &mut this.library {
                    library.drag = Some(Dragging { tab, over: None });
                }
            }),
            cx.subscribe_in(
                &editor,
                window,
                move |this, _, _: &editor::Pressed, window, cx| this.press_pane(id, window, cx),
            ),
            cx.on_focus_in(&body, window, move |this, window, cx| {
                this.focus_pane(id, window, cx)
            }),
            cx.on_focus_in(&bar, window, move |this, window, cx| {
                this.focus_pane(id, window, cx)
            }),
        ];
        Some(PaneViews {
            id,
            page: Page::new(editor.clone(), cx),
            editor,
            strip,
            home,
            body,
            bar,
            at_home,
            _subscriptions: subscriptions,
        })
    }

    /// Creates and drops pane views as the workspace's panes come and go, and follows its focus.
    fn sync_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &mut self.library else {
            return;
        };
        let workspace = library.workspace.clone();
        let ids = workspace.read(cx).panes().ids();
        let focused = workspace.read(cx).focused();
        let new: Vec<_> = ids
            .iter()
            .filter(|id| library.views(**id).is_none())
            .copied()
            .collect();
        let new: Vec<_> = new
            .into_iter()
            .filter_map(|id| Self::pane_views(&workspace, id, window, cx))
            .collect();
        let Some(library) = &mut self.library else {
            return;
        };
        library.panes.extend(new);
        // Keys that were in the pane losing focus, or nowhere, go with it.
        let mut follow = false;
        if library.focused != focused {
            ui::swap_focus_scope(scope(library.focused), scope(focused), cx);
            follow = window.focused(cx).is_none()
                || library.views(library.focused).is_some_and(|old| {
                    old.body.contains_focused(window, cx)
                        || old.bar.contains_focused(window, cx)
                        || old.editor.read(cx).is_focused(window, cx)
                });
            library.focused = focused;
        }
        library.panes.retain_mut(|p| {
            let keep = ids.contains(&p.id);
            if !keep {
                p.page.set(false, cx);
                ui::drop_focus_scope(scope(p.id), cx);
            }
            keep
        });
        let mut went_home = false;
        for p in &mut library.panes {
            let at_home = workspace.read(cx).current_of(p.id).is_none();
            let changed = std::mem::replace(&mut p.at_home, at_home) != at_home;
            went_home |= changed && at_home && p.id == focused;
        }
        if follow {
            self.focus_page(window, cx);
        } else if went_home {
            // The blank canvas the workspace put up was given the keys, and is not on screen.
            cx.defer_in(window, |this, window, cx| {
                let Some(library) = &this.library else { return };
                let views = library.focused_views();
                let lost = views.editor.read(cx).is_focused(window, cx)
                    || window.focused(cx).is_none();
                if lost && !views.page.open {
                    this.focus_page(window, cx);
                }
            });
        }
    }

    /// For keyboard focus entering a pane, which stays where it is.
    fn focus_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        let workspace = library.workspace.clone();
        workspace.update(cx, |w, cx| w.focus_pane(pane, cx));
        self.sync_panes(window, cx);
    }

    /// A press in another pane moves the keys to what it shows, before the pressed control has its say.
    fn press_pane(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        if library.workspace.read(cx).focused() == pane {
            return;
        }
        self.focus_pane(pane, window, cx);
        self.focus_page(window, cx);
    }

    pub(super) fn focus_pane_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        let views = library.focused_views();
        if views.page.open {
            return window.focus(&views.body, cx);
        }
        if !views.at_home {
            let editor = views.editor.clone();
            return editor.update(cx, |e, cx| e.focus(window, cx));
        }
        if library.shows_library_page(cx) {
            let focus = library.sidebar.read(cx).tree_focus().clone();
            return window.focus(&focus, cx);
        }
        views.home.clone().update(cx, |h, cx| h.focus(window, cx));
    }

    fn show_page(
        &mut self,
        pane: PaneId,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(library) = &mut self.library else {
            return;
        };
        let focused = library.focused == pane;
        let Some(views) = library.panes.iter_mut().find(|p| p.id == pane) else {
            return;
        };
        if !views.page.set(open, cx) {
            return;
        }
        if !open && focused {
            self.focus_page(window, cx);
        }
        cx.notify();
    }

    pub(super) fn reveal_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        self.show_page(library.focused, true, window, cx);
        self.settings()
            .clone()
            .update(cx, |s, cx| s.reveal_sync(window, cx));
    }

    /// The system's back: a menu or dialog, then the search, then a folder, then the note.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page().open {
            return match &self.library {
                Some(library) => self.show_page(library.focused, false, window, cx),
                None => self.close_page(window, cx),
            };
        }
        let Some(library) = &self.library else { return };
        if library.focused_views().at_home && library.shows_library_page(cx) {
            let sidebar = library.sidebar.clone();
            sidebar.update(cx, |s, cx| s.back(window, cx));
        } else {
            let (workspace, pane) = (library.workspace.clone(), library.focused);
            workspace.update(cx, |w, cx| w.show_home(pane, window, cx));
            self.sync_panes(window, cx);
            self.focus_page(window, cx);
        }
    }

    pub(super) fn library_back_enabled(&self, cx: &App) -> bool {
        self.library.as_ref().is_some_and(|l| {
            if !l.focused_views().at_home {
                return true;
            }
            if l.shows_library_page(cx) {
                return l.sidebar.read(cx).can_back(cx);
            }
            // An empty pane of a split has nowhere to go back to.
            !(Layout::get(cx).comfortable() && l.workspace.read(cx).panes().ids().len() > 1)
        })
    }

    /// The page over the tab goes first, as in Tauri.
    pub(super) fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page().open {
            return self.back(window, cx);
        }
        let Some(library) = &self.library else { return };
        library.workspace.clone().update(cx, |w, cx| {
            if let Some(key) = w.tabs().active().map(|t| t.key) {
                w.close_tab(key, window, cx);
            }
        });
    }

    pub(super) fn on_sidebar(
        &mut self,
        _: &Entity<Sidebar>,
        event: &sidebar::SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use sidebar::SidebarEvent;
        match event {
            SidebarEvent::Opened => {
                if self.library.as_ref().is_some_and(|l| l.drawer_open) {
                    self.close_drawer(false, window, cx);
                    self.focus_page(window, cx);
                }
            }
            SidebarEvent::Settings => {
                let Some(library) = &self.library else { return };
                self.show_page(library.focused, true, window, cx)
            }
            SidebarEvent::Dismiss => self.close_drawer(true, window, cx),
            SidebarEvent::RepositorySettings => {
                self.close_drawer(false, window, cx);
                self.reveal_repository(window, cx)
            }
        }
    }

    pub(super) fn render_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let layout = Layout::get(cx);
        let safe = safe_area(cx);
        let bar = bar_height(layout, cx);
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let library = self.library.as_ref().expect("a library");
        // Narrow windows have the drawer instead, and phones and tablets the full page.
        let column = (layout.form_factor == FormFactor::Desktop
            && !library.sidebar.read(cx).collapsed())
        .then(|| (library.sidebar.clone(), library.sync_line.clone()));
        let covered = column.as_ref().map_or(0., |(s, _)| s.read(cx).width());
        let size = window.viewport_size();
        let (width, height) = (size.width.as_f32(), size.height.as_f32());
        let workspace = library.workspace.clone();
        let panes = workspace.read(cx).panes();
        let (top_left, top_right) = (panes.top_left(), panes.top_right());
        let frame = panes.frame(
            Rect {
                min: [covered, 0.],
                max: [width, height],
            },
            window.scale_factor(),
        );
        let splits = frame.panes.len() > 1;
        let library_page = library.shows_library_page(cx);
        let focused = library.focused;
        let sidebar_view = library.sidebar.clone();

        let (mut bodies, mut bars, mut rings) = (Vec::new(), Vec::new(), Vec::new());
        let (mut bar_rects, mut zones) = (Vec::new(), Vec::new());
        for &(id, r) in &frame.panes {
            let Some(views) = self.library.as_ref().and_then(|l| l.views(id)) else {
                continue;
            };
            let (editor, strip, home) = (
                views.editor.clone(),
                views.strip.clone(),
                views.home.clone(),
            );
            let (settings, open) = (views.page.settings.clone(), views.page.open);
            let (body, bar_focus) = (views.body.clone(), views.bar.clone());
            let at_home = views.at_home;
            let [w, h] = r.size();
            let top = if r.min[1] == 0. { safe.top } else { px(0.) };
            let bar_h = bar + top;
            // The leftmost canvas starts at the window's edge, so the sidebar coming and going doesn't move it.
            let left = if r.min[0] == covered { 0. } else { r.min[0] };
            let beside = || {
                div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .left(px(r.min[0] - left))
            };
            editor.update(cx, |e, cx| match open || at_home {
                true => e.hide(cx),
                false => e.set_area(
                    editor::Area {
                        origin: [left, r.min[1]],
                        min: r.min,
                        max: r.max,
                    },
                    cx,
                ),
            });
            let content = if open {
                settings.update(cx, |s, _| s.covered = width - w);
                beside().top_0().child(settings)
            } else if at_home {
                let page = if library_page {
                    gpui::AnyView::from(sidebar_view.clone())
                } else {
                    home.update(cx, |h, _| h.covered = width - w);
                    gpui::AnyView::from(home)
                };
                beside().top(bar_h).child(page)
            } else {
                div()
                    .absolute()
                    .left(px(-left))
                    .top(px(-r.min[1]))
                    .w(px(width))
                    .h(px(height))
                    .child(editor)
            };
            let pane_scope = if id == focused { 0 } else { scope(id) };
            let body = div()
                .id(("pane", id.0))
                .absolute()
                .left(px(left))
                .top(px(r.min[1]))
                .w(px(r.max[0] - left))
                .h(px(h))
                .overflow_hidden()
                .track_focus(&body)
                // Or a press on bare page would take the keys from what the pane shows.
                .on_any_mouse_down(|_, window, _| window.prevent_default())
                .child(content)
                .child(watch_press(id, cx));
            bodies.push(ui::focus_scope(pane_scope, body));

            let start = if id == top_left { 0. } else { r.min[0] };
            let rect = Rect {
                min: [start, r.min[1]],
                max: [r.max[0], r.min[1] + bar_h.as_f32()],
            };
            bar_rects.push((id, rect));
            let mut zone = r;
            if !splits {
                zone.min[1] = rect.max[1];
            }
            zones.push((id, zone));
            strip.update(cx, |s, _| s.covered = open);
            let title_strip = self.strip_in_bar(id, strip, cx);
            let el = title_bar(&th)
                .when(id == top_left, drag_window)
                .id(("pane-bar", id.0))
                .left(px(start))
                .top(px(r.min[1]))
                .w(px(r.max[0] - start))
                .h(bar_h)
                .pt(top)
                .when(id == top_left, |d| {
                    d.pl(px(TRAFFIC_LIGHT_INSET) + safe.left)
                })
                .when(id != top_left && r.min[0] == 0., |d| d.pl(safe.left))
                .when(r.max[0] == width, |d| d.pr(safe.right))
                .when(splits && id != focused, |d| d.opacity(0.75))
                .track_focus(&bar_focus)
                .on_any_mouse_down(|_, window, _| window.prevent_default())
                .children((id == top_left).then(|| self.left_buttons(id, open, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .when(id != top_left, |d| d.pl_2())
                        .map(|d| match layout.phone() {
                            true => d.justify_center(),
                            false => d.justify_end(),
                        })
                        .child(title_strip),
                )
                // A phone's settings button is on the library page, as in Tauri.
                .children((id == top_right && !layout.phone()).then(|| {
                    let button = settings_button(open, &th, cx).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.focus_pane(id, window, cx);
                            this.show_page(id, !open, window, cx)
                        },
                    ));
                    div().flex().items_center().px_2().child(button)
                }))
                .when(cfg!(target_os = "windows") && id == top_right, |d| {
                    d.child(window_controls(window, cx))
                })
                .child(watch_press(id, cx));
            // The faded bar shows the page, not the canvas or nothing behind it.
            let backing = (splits && id != focused).then(|| boxed(rect).bg(p.page));
            bars.extend(backing.map(IntoElement::into_any_element));
            bars.push(ui::focus_scope(pane_scope, el).into_any_element());

            if splits && id == focused {
                rings.push(boxed(r).border_1().border_color(p.signal_ink.opacity(0.1)));
            }
        }
        if let Some(library) = &mut self.library {
            (library.bars, library.zones) = (bar_rects, zones);
            if !cx.has_active_drag() {
                library.drag = None;
            }
        }
        let panel = column.map(|(sidebar, sync_line)| {
            [
                sidebar::column(&sidebar, &sync_line, window, cx)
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
                    .child(sidebar::resize_handle(&sidebar, window, cx))
                    .into_any_element(),
            ]
        });
        let dividers: Vec<_> = frame
            .dividers
            .iter()
            .map(|d| self.divider(d, window, cx))
            .collect();
        let preview = self.drop_preview(cx);
        let drawer = self.drawer(window, cx);
        let me = cx.entity();
        div()
            .size_full()
            .relative()
            .on_drag_move::<TabDrag>(cx.listener(|this, e: &DragMoveEvent<TabDrag>, _, cx| {
                this.drag_moved(e.event.position, cx)
            }))
            .children(bodies)
            .children(panel.into_iter().flatten())
            .children(bars)
            .children(dividers)
            .children(rings)
            .children(preview)
            .children(drawer)
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        // Anywhere, since a tab let go of outside the window is torn off.
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture && e.button == MouseButton::Left
                            {
                                me.update(cx, |this, cx| {
                                    this.drag_ended(e.position, window, cx)
                                });
                            }
                        });
                    },
                )
                .absolute(),
            )
    }

    /// The sidebar's toggle and the home button, on the top-left pane's bar.
    fn left_buttons(&self, pane: PaneId, open: bool, cx: &mut Context<Self>) -> Div {
        let layout = Layout::get(cx);
        let th = Theme::get(cx);
        let library = self.library.as_ref().expect("a library");
        let drawer = layout.form_factor == FormFactor::SmallDesktop;
        let toggle = (drawer || layout.form_factor == FormFactor::Desktop).then(|| {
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
        let tabs = library.workspace.read(cx).tabs_of(pane);
        let at_home = tabs.is_none_or(|t| t.active().is_none());
        let home = ui::mini_button(
            "tab-bar-home",
            ui::t!(cx, tabBar.library),
            icons::HOUSE,
            at_home && !open,
            &th,
            layout,
        )
        .occlude()
        .on_click(cx.listener(move |this, _, window, cx| {
            this.show_page(pane, false, window, cx);
            if let Some(library) = &this.library {
                let workspace = library.workspace.clone();
                workspace.update(cx, |w, cx| w.show_home(pane, window, cx));
            }
        }));
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .px_2()
            .children(toggle)
            .child(home)
    }

    /// A pane's tabs, or on a phone the title of its note.
    fn strip_in_bar(
        &self,
        pane: PaneId,
        strip: Entity<TabStrip>,
        cx: &App,
    ) -> gpui::AnyElement {
        if !Layout::get(cx).phone() {
            // Down over the bar's bottom line, which the active tab breaks.
            return div()
                .h(px(tab_strip::TAB_HEIGHT))
                .mb(px(-1.))
                .child(strip)
                .into_any_element();
        }
        let th = Theme::get(cx);
        let library = self.library.as_ref().expect("a library");
        let tabs = library.workspace.read(cx).tabs_of(pane);
        let title: SharedString = match tabs.and_then(|t| t.active()) {
            Some(tab) => tab.title.clone().into(),
            None => ui::t!(cx, tabBar.library),
        };
        ui::named(div(), Role::Heading, "tab-bar-title", title.clone())
            .px_2()
            .text_center()
            .truncate()
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(th.tokens.palette.fg)
            .child(title)
            .into_any_element()
    }

    fn divider(
        &self,
        d: &Divider,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let th = Theme::get(cx);
        let p = &th.tokens.palette;
        let id = SharedString::from(format!("split-{}", d.split.0));
        let handle = ui::focus_handle(&id.clone().into(), cx);
        let library = self.library.as_ref().expect("a library");
        let lit = library.resizing.is_some_and(|r| r.0 == d.split)
            || (handle.is_focused(window) && window.last_input_was_keyboard());
        let (split, at, area) = (d.split, d.at, d.area);
        let row = d.axis == Axis::Row;
        let i = (!row) as usize;
        let (from, along) = (
            d.line.min[i],
            move |p: Point<Pixels>| {
                if row { p.x.as_f32() } else { p.y.as_f32() }
            },
        );
        let [w, h] = d.line.size();
        let hover = p.signal_ink.opacity(0.15);
        let tint = div()
            .size_full()
            .bg(if lit {
                p.signal_ink.opacity(0.2)
            } else {
                p.border
            })
            .group_hover_style(id.clone(), move |s| s.bg(hover));
        // Nothing else paints between two panes.
        let line = div().absolute().w(px(w)).h(px(h)).bg(p.page).child(tint);
        let workspace = library.workspace.clone();
        let resize = std::rc::Rc::new(move |to: f32, cx: &mut App| {
            workspace.update(cx, |w, cx| w.resize_split(split, to, cx));
        });
        let (set, step, reset, drag) = (resize.clone(), resize.clone(), resize.clone(), resize);
        let release = cx.listener(|this, _: &MouseUpEvent, _, cx| {
            if let Some(library) = &mut this.library
                && library.resizing.take().is_some()
            {
                cx.notify();
            }
        });
        let release = std::rc::Rc::new(release);
        let release_out = release.clone();
        ui::named(
            div(),
            Role::Splitter,
            id.clone(),
            ui::t!(cx, tabBar.resizeSplit),
        )
        .aria_numeric_value(f64::from(at * 100.))
        .aria_min_numeric_value(f64::from(MIN * 100.))
        .aria_max_numeric_value(f64::from((1. - MIN) * 100.))
        .track_focus(&handle)
        .tab_index(0)
        .group(id)
        .occlude()
        .absolute()
        .map(|el| match row {
            true => el
                .left(px(d.line.min[0] - 2.))
                .top(px(d.line.min[1]))
                .w(px(6.))
                .h(px(h))
                .cursor_col_resize()
                .child(line.left(px(2.))),
            false => el
                .left(px(d.line.min[0]))
                .top(px(d.line.min[1] - 2.))
                .w(px(w))
                .h(px(6.))
                .cursor_row_resize()
                .child(line.top(px(2.))),
        })
        .on_a11y_action(gpui::accesskit::Action::SetValue, move |data, _, cx| {
            if let Some(gpui::accesskit::ActionData::NumericValue(v)) = data {
                set(*v as f32 / 100., cx);
            }
        })
        .on_key_down(move |e: &KeyDownEvent, _, cx| {
            let to = match (e.keystroke.key.as_str(), row) {
                ("left", true) | ("up", false) => at - KEY_STEP,
                ("right", true) | ("down", false) => at + KEY_STEP,
                ("home", _) => MIN,
                ("end", _) => 1. - MIN,
                _ => return,
            };
            cx.stop_propagation();
            step(to, cx);
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                if let Some(library) = &mut this.library {
                    library.resizing = Some((split, along(e.position) - from));
                    cx.notify();
                }
            }),
        )
        .on_click(move |e: &ClickEvent, _, cx| {
            if e.click_count() == 2 {
                reset(0.5, cx);
            }
        })
        .on_drag(ResizeSplit(split), |_, _, _, cx| cx.new(|_| Nothing))
        .on_drag_move::<ResizeSplit>(cx.listener(
            move |this, e: &DragMoveEvent<ResizeSplit>, _, cx| {
                let grab = this.library.as_ref().and_then(|l| l.resizing);
                let Some((_, grab)) = grab.filter(|g| g.0 == split && e.drag(cx).0 == split)
                else {
                    return;
                };
                // Less the divider itself.
                let length = area.size()[i] - 1.;
                let to = (along(e.event.position) - grab - area.min[i]) / length;
                drag(to, cx);
            },
        ))
        .on_mouse_up(MouseButton::Left, move |e, window, cx| {
            release(e, window, cx)
        })
        .on_mouse_up_out(MouseButton::Left, move |e, window, cx| {
            release_out(e, window, cx)
        })
    }

    fn target(&self, at: Point<Pixels>, cx: &App) -> Option<Over> {
        let library = self.library.as_ref().filter(|l| !l.drawer_open)?;
        let point = [at.x.as_f32(), at.y.as_f32()];
        if let Some(&(pane, _)) = library.bars.iter().find(|b| b.1.contains(point)) {
            let slot = library.views(pane)?.strip.read(cx).slot_at(at.x, cx);
            return Some(Over::Bar(pane, slot));
        }
        let &(pane, zone) = library.zones.iter().find(|z| z.1.contains(point))?;
        Some(Over::Body(pane, drop_at(zone, point)))
    }

    fn drag_moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(library) = &self.library else { return };
        let Some(tab) = library.drag.as_ref().map(|d| d.tab) else {
            return;
        };
        for views in &library.panes {
            views.strip.read(cx).drag_scroll(at);
        }
        let over = self.target(at, cx);
        let Some(library) = &mut self.library else {
            return;
        };
        for views in &library.panes {
            let marker = match over {
                Some(Over::Bar(pane, slot)) if pane == views.id => Some(slot),
                _ => None,
            };
            let dragged = (views.id == tab.from).then_some(tab.key);
            views.strip.update(cx, |s, cx| {
                (s.marker, s.dragged) = (marker, dragged);
                cx.notify();
            });
        }
        library.drag = Some(Dragging { tab, over });
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) -> Option<TabDrag> {
        let library = self.library.as_mut()?;
        let drag = library.drag.take()?;
        for views in &library.panes {
            views.strip.update(cx, |s, cx| {
                (s.marker, s.dragged) = (None, None);
                cx.notify();
            });
        }
        cx.notify();
        Some(drag.tab)
    }

    fn drag_ended(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(TabDrag { key, from }) = self.end_drag(cx) else {
            return;
        };
        // Something else ended it.
        if !cx.stop_active_drag(window) {
            return;
        }
        let target = self.target(at, cx);
        let Some(library) = &self.library else { return };
        let workspace = library.workspace.clone();
        let Some(target) = target else {
            let edge = px(WINDOW_EDGE);
            let v = window.viewport_size();
            if (at.x <= edge
                || at.y <= edge
                || at.x >= v.width - edge
                || at.y >= v.height - edge)
                && let Some(views) = library.views(from)
            {
                let at = window.bounds().origin + at;
                views
                    .strip
                    .clone()
                    .update(cx, |s, cx| s.tear_off(key, at, window, cx));
            }
            return;
        };
        workspace.update(cx, |w, cx| match target {
            Over::Bar(pane, slot) => w.move_tab(key, pane, slot, window, cx),
            Over::Body(pane, Drop::Center) => w.move_tab(key, pane, usize::MAX, window, cx),
            Over::Body(pane, Drop::Edge { axis, before }) => {
                w.split_with_tab(pane, axis, key, before, window, cx)
            }
        });
    }

    /// Where a release over a pane would put the tab. Nothing here takes the pointer.
    fn drop_preview(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let library = self.library.as_ref()?;
        let Some(Over::Body(pane, drop)) = library.drag.as_ref()?.over else {
            return None;
        };
        let &(_, zone) = library.zones.iter().find(|z| z.0 == pane)?;
        let ink = Theme::get(cx).tokens.palette.signal_ink;
        let preview = boxed(zone);
        let preview = match drop {
            Drop::Center => preview
                .rounded(px(6.))
                .border_2()
                .border_color(ink.opacity(0.15)),
            Drop::Edge { axis, before } => {
                let row = axis == Axis::Row;
                let [w, h] = zone.size().map(|v| v / 2.);
                // Toward the far side, as CSS counts angles.
                let angle = match (row, before) {
                    (true, true) => 90.,
                    (true, false) => 270.,
                    (false, true) => 180.,
                    (false, false) => 0.,
                };
                let wash = div()
                    .absolute()
                    .map(|d| match (row, before) {
                        (true, true) => d.left_0().top_0().bottom_0().w(px(w)),
                        (true, false) => d.right_0().top_0().bottom_0().w(px(w)),
                        (false, true) => d.top_0().left_0().right_0().h(px(h)),
                        (false, false) => d.bottom_0().left_0().right_0().h(px(h)),
                    })
                    .bg(linear_gradient(
                        angle,
                        linear_color_stop(ink.opacity(0.12), 0.),
                        linear_color_stop(ink.opacity(0.), 1.),
                    ));
                // At the middle, on the dropped side of it.
                let off = if before { 0. } else { 2. };
                let line = div()
                    .absolute()
                    .rounded_full()
                    .bg(ink.opacity(0.4))
                    .map(|d| match row {
                        true => d.top_0().bottom_0().left(px(w - off)).w(px(2.)),
                        false => d.left_0().right_0().top(px(h - off)).h(px(2.)),
                    });
                preview.child(wash).child(line)
            }
        };
        let id = SharedString::from(format!("drop-preview-{}-{drop:?}", pane.0));
        Some(
            preview.with_animation(id, Animation::new(Duration::from_millis(100)), |el, t| {
                el.opacity(t)
            }),
        )
    }
}

fn boxed(r: Rect) -> Div {
    let [w, h] = r.size();
    div()
        .absolute()
        .left(px(r.min[0]))
        .top(px(r.min[1]))
        .w(px(w))
        .h(px(h))
}

/// Laid over a pane's content or bar, to hear presses there even on controls that block what is under them, but not
/// presses on whatever covers the pane.
fn watch_press(pane: PaneId, cx: &Context<Shell>) -> impl IntoElement {
    let me = cx.entity();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && hitbox.is_hovered(window) {
                    me.update(cx, |this, cx| this.press_pane(pane, window, cx));
                }
            });
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}
