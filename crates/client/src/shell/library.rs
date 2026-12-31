use editor::Editor;
use futures::StreamExt;
use gpui::{App, AppContext as _, Context, Entity, FocusHandle, Subscription, Window};
use ui::Layout;

use super::drag::Dragging;
use crate::{
    flags::FlagsPage,
    home::{Home, HomeEvent},
    panes::{PaneId, Rect, SplitId},
    settings::Settings,
    sidebar::{self, Sidebar},
    tab_strip::{Dragged, TabStrip},
    workspace::{OpenState, Opened, Workspace},
};

gpui::actions!(tabs, [CloseTab]);

pub fn bind_keys(cx: &mut App) {
    // `Action::CloseTab` keeps other actions off this key.
    cx.bind_keys([gpui::KeyBinding::new("secondary-w", CloseTab, None)]);
    // For the whole app, since a window only hears actions while what has its focus is drawn.
    cx.on_action(|_: &CloseTab, cx| {
        cx.defer(|cx| {
            let shell = cx
                .active_window()
                .and_then(|w| w.downcast::<LibraryShell>());
            if let Some(shell) = shell {
                shell
                    .update(cx, |shell, window, cx| shell.close_tab(window, cx))
                    .ok();
            }
        })
    });
}

/// A window with a library: its panes beside the sidebar, and which of them has the keys.
pub struct LibraryShell {
    pub(super) sidebar: Entity<Sidebar>,
    pub(super) workspace: Entity<Workspace>,
    pub(super) panes: Vec<PaneViews>,
    /// The pane whose elements have the plain focus handles.
    pub(super) focused: PaneId,
    /// Kept while the window is wider, as Tauri does.
    pub(super) drawer_open: bool,
    pub(super) drawer_focus: FocusHandle,
    /// What had the keys before the drawer took them.
    pub(super) drawer_opener: Option<FocusHandle>,
    pub(super) drag: Option<Dragging>,
    /// The split under the pointer's drag, and how far from its line the drag started.
    pub(super) resizing: Option<(SplitId, f32)>,
    /// As last drawn: each pane's bar, and where on it a dropped tab may split.
    pub(super) bars: Vec<(PaneId, Rect)>,
    pub(super) zones: Vec<(PaneId, Rect)>,
    /// Whether the system's back is the app's to handle, as last told to the platform.
    back_enabled: bool,
    _escape: Subscription,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum PageKind {
    Settings,
    Flags,
}

pub(super) enum Page {
    Settings,
    /// Made anew each time it opens.
    Flags(Entity<FlagsPage>),
}

pub(super) struct PaneViews {
    pub(super) id: PaneId,
    pub(super) editor: Entity<Editor>,
    pub(super) strip: Entity<TabStrip>,
    pub(super) home: Entity<Home>,
    pub(super) settings: Entity<Settings>,
    /// What stands over the tab.
    pub(super) page: Option<Page>,
    /// Around the content and the bar, to see the keyboard move into either.
    pub(super) body: FocusHandle,
    pub(super) bar: FocusHandle,
    /// No note is open, so the home page stands where the canvas would.
    pub(super) at_home: bool,
    _subscriptions: [Subscription; 5],
}

impl PaneViews {
    pub(super) fn page_kind(&self) -> Option<PageKind> {
        self.page.as_ref().map(|page| match page {
            Page::Settings => PageKind::Settings,
            Page::Flags(_) => PageKind::Flags,
        })
    }

    fn close_page(&mut self, cx: &mut App) {
        match self.page.take() {
            Some(Page::Settings) => self.settings.update(cx, |s, cx| s.closed(cx)),
            Some(Page::Flags(flags)) => flags.update(cx, |f, cx| f.close(cx)),
            None => {}
        }
    }
}

/// Nonzero, since 0 is the scope of the focused pane and all that is outside panes.
pub(super) fn scope(pane: PaneId) -> u64 {
    pane.0 + 1
}

impl LibraryShell {
    pub fn new(
        workspace: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Layout::update(window, cx);
        let sidebar = cx.new(|cx| Sidebar::new(workspace.clone(), window, cx));
        cx.subscribe_in(&sidebar, window, Self::on_sidebar).detach();
        cx.observe(&sidebar, |_, _, cx| cx.notify()).detach();
        cx.observe_in(&workspace, window, |this, _, window, cx| {
            this.sync_panes(window, cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&workspace, window, |this, _, event: &Opened, window, cx| {
            this.sync_panes(window, cx);
            this.show_page(event.0, None, window, cx);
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
        let mut this = Self {
            sidebar,
            focused: workspace.read(cx).focused(),
            workspace,
            panes: Vec::new(),
            drawer_open: false,
            drawer_focus: cx.focus_handle(),
            drawer_opener: None,
            drag: None,
            resizing: None,
            bars: Vec::new(),
            zones: Vec::new(),
            back_enabled: false,
            _escape: escape,
        };
        this.sync_panes(window, cx);
        this.focus_page(window, cx);
        this
    }

    pub fn sidebar(&self) -> &Entity<Sidebar> {
        &self.sidebar
    }

    /// The focused pane's.
    pub fn settings(&self) -> &Entity<Settings> {
        &self.focused_views().settings
    }

    pub(super) fn views(&self, pane: PaneId) -> Option<&PaneViews> {
        self.panes.iter().find(|p| p.id == pane)
    }

    pub(super) fn focused_views(&self) -> &PaneViews {
        self.views(self.focused).expect("the focused pane's views")
    }

    /// Phones and tablets list the library where the home page stands, except in a split or for a file that can't open.
    pub(super) fn shows_library_page(&self, cx: &App) -> bool {
        let workspace = self.workspace.read(cx);
        Layout::get(cx).comfortable()
            && workspace.panes().ids().len() == 1
            && !matches!(workspace.state(), OpenState::Failed(..))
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
                this.drag = Some(Dragging { tab, over: None });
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
            settings: cx.new(|cx| Settings::new(editor.clone(), cx)),
            page: None,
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
    pub(super) fn sync_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        let ids = workspace.read(cx).panes().ids();
        let focused = workspace.read(cx).focused();
        for &id in &ids {
            if self.views(id).is_none() {
                self.panes
                    .extend(Self::pane_views(&workspace, id, window, cx));
            }
        }
        // Keys that were in the pane losing focus, or nowhere, go with it.
        let mut follow = false;
        if self.focused != focused {
            ui::swap_focus_scope(scope(self.focused), scope(focused), cx);
            follow = window.focused(cx).is_none()
                || self.views(self.focused).is_some_and(|old| {
                    old.body.contains_focused(window, cx)
                        || old.bar.contains_focused(window, cx)
                        || old.editor.read(cx).is_focused(window, cx)
                });
            self.focused = focused;
        }
        self.panes.retain_mut(|p| {
            let keep = ids.contains(&p.id);
            if !keep {
                p.close_page(cx);
                ui::drop_focus_scope(scope(p.id), cx);
            }
            keep
        });
        let mut went_home = false;
        for p in &mut self.panes {
            let at_home = workspace.read(cx).current_of(p.id).is_none();
            let changed = std::mem::replace(&mut p.at_home, at_home) != at_home;
            went_home |= changed && at_home && p.id == focused;
        }
        if follow {
            self.focus_page(window, cx);
        } else if went_home {
            // The blank canvas the workspace put up was given the keys, and is not on screen.
            cx.defer_in(window, |this, window, cx| {
                let views = this.focused_views();
                let lost = views.editor.read(cx).is_focused(window, cx)
                    || window.focused(cx).is_none();
                if lost && views.page.is_none() {
                    this.focus_page(window, cx);
                }
            });
        }
    }

    /// For keyboard focus entering a pane, which stays where it is.
    pub(super) fn focus_pane(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.clone();
        workspace.update(cx, |w, cx| w.focus_pane(pane, cx));
        self.sync_panes(window, cx);
    }

    /// A press in another pane moves the keys to what it shows, before the pressed control has its say.
    pub(super) fn press_pane(
        &mut self,
        pane: PaneId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.read(cx).focused() == pane {
            return;
        }
        self.focus_pane(pane, window, cx);
        self.focus_page(window, cx);
    }

    /// Hands the keys to what the focused pane shows.
    pub(super) fn focus_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let views = self.focused_views();
        if views.page.is_some() {
            return window.focus(&views.body, cx);
        }
        if !views.at_home {
            let editor = views.editor.clone();
            return editor.update(cx, |e, cx| e.focus(window, cx));
        }
        if self.shows_library_page(cx) {
            let focus = self.sidebar.read(cx).tree_focus().clone();
            return window.focus(&focus, cx);
        }
        views.home.clone().update(cx, |h, cx| h.focus(window, cx));
    }

    pub(super) fn show_page(
        &mut self,
        pane: PaneId,
        page: Option<PageKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(views) = self.panes.iter_mut().find(|p| p.id == pane) else {
            return;
        };
        if views.page_kind() == page {
            return;
        }
        views.close_page(cx);
        views.page = page.map(|kind| match kind {
            PageKind::Settings => Page::Settings,
            PageKind::Flags => {
                let workspace = self.workspace.clone();
                Page::Flags(cx.new(|cx| FlagsPage::new(workspace, window, cx)))
            }
        });
        if page.is_none() && self.focused == pane {
            self.focus_page(window, cx);
        }
        cx.notify();
    }

    fn reveal_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(self.focused, Some(PageKind::Settings), window, cx);
        self.settings()
            .clone()
            .update(cx, |s, cx| s.reveal_sync(window, cx));
    }

    /// The system's back: a menu or dialog, then the search, then a folder, then the note.
    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Page::Flags(flags)) = &self.focused_views().page
            && flags.clone().update(cx, |f, cx| f.back(window, cx))
        {
            return;
        }
        if self.focused_views().page.is_some() {
            return self.show_page(self.focused, None, window, cx);
        }
        if self.focused_views().at_home && self.shows_library_page(cx) {
            let sidebar = self.sidebar.clone();
            sidebar.update(cx, |s, cx| s.back(window, cx));
        } else {
            let (workspace, pane) = (self.workspace.clone(), self.focused);
            workspace.update(cx, |w, cx| w.show_home(pane, window, cx));
            self.sync_panes(window, cx);
            self.focus_page(window, cx);
        }
    }

    /// Whether [`Self::back`] has anything to do; otherwise the system backgrounds the app.
    pub fn back_enabled(&self) -> bool {
        self.back_enabled
    }

    pub(super) fn update_back(&mut self, cx: &App) {
        let enabled = self.can_back(cx);
        if std::mem::replace(&mut self.back_enabled, enabled) != enabled {
            platform_adapter::back::set_enabled(enabled);
        }
    }

    fn can_back(&self, cx: &App) -> bool {
        let views = self.focused_views();
        if views.page.is_some() || !views.at_home {
            return true;
        }
        if self.shows_library_page(cx) {
            return self.sidebar.read(cx).can_back(cx);
        }
        // An empty pane of a split has nowhere to go back to.
        !(Layout::get(cx).comfortable() && self.workspace.read(cx).panes().ids().len() > 1)
    }

    /// The page over the tab goes first, as in Tauri.
    fn close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focused_views().page.is_some() {
            return self.show_page(self.focused, None, window, cx);
        }
        self.workspace.clone().update(cx, |w, cx| {
            if let Some(key) = w.tabs().active().map(|t| t.key) {
                w.close_tab(key, window, cx);
            }
        });
    }

    fn on_sidebar(
        &mut self,
        _: &Entity<Sidebar>,
        event: &sidebar::SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use sidebar::SidebarEvent;
        match event {
            SidebarEvent::Opened => {
                if self.drawer_open {
                    self.close_drawer(false, window, cx);
                    self.focus_page(window, cx);
                }
            }
            SidebarEvent::Settings => {
                self.show_page(self.focused, Some(PageKind::Settings), window, cx)
            }
            SidebarEvent::Flags => {
                self.show_page(self.focused, Some(PageKind::Flags), window, cx)
            }
            SidebarEvent::Dismiss => self.close_drawer(true, window, cx),
            SidebarEvent::RepositorySettings => {
                self.close_drawer(false, window, cx);
                self.reveal_repository(window, cx)
            }
        }
    }
}
