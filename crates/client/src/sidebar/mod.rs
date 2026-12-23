//! The desktop sidebar's library tree. The shell places it; phase 5's drawer can place the same entity.

mod sync_line;
mod tree;

use std::{collections::HashSet, ops::Range, sync::Arc, time::Duration};

use editor::Editor;
use gpui::{
    AccessibleAction, AnyElement, App, ClickEvent, ColorExt as _, Context, Div, ElementId,
    Empty, Entity, EventEmitter, FocusHandle, Focusable as _, FontWeight, HighlightStyle,
    KeyDownEvent, MouseButton, Render, Role, ScrollStrategy, SharedString, StyleRefinement,
    StyledText, Subscription, Task, UniformListScrollHandle, Window, accesskit::ActionData,
    anchored, deferred, div, point, prelude::*, px, uniform_list,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage, TextChanged,
    actions::{Enter, Escape},
    text_input,
};
use myelin_core::repository::{RepositoryConfig, library::SortMode};
use ui::{Layout, Theme, icon, icons};

pub use sync_line::SyncLine;
pub use tree::{ExpandedFolders, Filter, Tree, TreeRow, match_ranges};

use crate::{
    prefs::Prefs,
    store::{LibraryState, LibraryStore},
    sync,
    workspace::{OpenError, OpenState, Workspace},
};

/// Tauri's key for the width.
pub const SIDEBAR_WIDTH: &str = "sidebar-width";
pub const MIN_WIDTH: f32 = 220.;
pub const MAX_WIDTH: f32 = 480.;
const DEFAULT_WIDTH: f32 = 288.;
const KEY_STEP: f32 = 16.;
pub const SEARCH_DEBOUNCE: Duration = Duration::from_millis(150);

pub const ROW_HEIGHT: f32 = 28.;
const PADDING: f32 = 8.;
const INDENT: f32 = 14.;
// A folder's chevron and its gap, which a file's icon lines up past.
const CHEVRON: f32 = 13.;
const GAP: f32 = 6.;
const GUIDE: f32 = 15.;

const TREE: &str = "sidebar-tree";
const NEW: &str = "sidebar-new";
const NEW_MENU: &str = "sidebar-new-menu";

pub enum SidebarEvent {
    /// A note was asked for, so whatever covers the canvas should go.
    Opened,
    RepositorySettings,
}

struct Renaming {
    id: Arc<str>,
    name: Arc<str>,
    input: Entity<EditableTextState>,
    _blur: Subscription,
}

struct Resize;

pub struct Sidebar {
    editor: Entity<Editor>,
    workspace: Entity<Workspace>,
    store: Entity<LibraryStore>,
    width: f32,
    /// Pointer and width when a resize drag began.
    grab: Option<(f32, f32)>,
    collapsed: bool,
    sort: SortMode,
    tree: Tree,
    search: Entity<EditableTextState>,
    /// The debounced query the rows show.
    query: String,
    debounce: Option<Task<()>>,
    collapsed_results: HashSet<Arc<str>>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    renaming: Option<Renaming>,
    /// Created, and waiting to show up in the library to be renamed.
    pending_rename: Option<String>,
    /// The press now down ended a rename, so its click does nothing.
    swallow_click: bool,
    after_delete: Option<usize>,
    new_menu: bool,
    opened: OpenState,
    /// Opened by pointer, so the tree takes focus back once the note has taken it.
    keep_focus: Option<Arc<str>>,
    repository: Option<crate::sync::SharedRepository>,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

fn stored_width(cx: &App) -> f32 {
    cx.try_global::<Prefs>()
        .and_then(|p| p.get::<f32>(SIDEBAR_WIDTH))
        .map_or(DEFAULT_WIDTH, |w| w.clamp(MIN_WIDTH, MAX_WIDTH))
}

fn sort_name(sort: SortMode, cx: &App) -> (SharedString, &'static str) {
    match sort {
        SortMode::NameAsc => (ui::t!(cx, library.sortModes.name_asc), icons::SORT_A_Z),
        SortMode::NameDesc => (ui::t!(cx, library.sortModes.name_desc), icons::SORT_Z_A),
        SortMode::Modified => (ui::t!(cx, library.sortModes.modified), icons::CLOCK),
        SortMode::Created => (ui::t!(cx, library.sortModes.created), icons::CALENDAR_PLUS),
    }
}

impl Sidebar {
    pub fn new(
        editor: Entity<Editor>,
        workspace: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = workspace.read(cx).library_store().clone();
        cx.default_global::<ExpandedFolders>();
        cx.observe_in(&store, window, |this, _, window, cx| {
            this.rebuild(cx);
            this.start_pending_rename(window, cx);
        })
        .detach();
        cx.observe_in(&workspace, window, Self::on_workspace)
            .detach();
        // For the refresh button.
        cx.observe(&sync::global(cx), |_, _, cx| cx.notify())
            .detach();
        let search = cx.new(|cx| EditableTextState::new(StringStorage::from(""), cx));
        cx.subscribe(&search, |this, _, _: &TextChanged, cx| {
            this.search_changed(cx)
        })
        .detach();
        let mut this = Self {
            editor,
            workspace,
            store,
            width: stored_width(cx),
            grab: None,
            collapsed: false,
            sort: SortMode::default(),
            tree: Tree::default(),
            search,
            query: String::new(),
            debounce: None,
            collapsed_results: HashSet::new(),
            focus: ui::focus_handle(&TREE.into(), cx),
            scroll: UniformListScrollHandle::new(),
            renaming: None,
            pending_rename: None,
            swallow_click: false,
            after_delete: None,
            new_menu: false,
            opened: OpenState::Scratch,
            keep_focus: None,
            repository: None,
        };
        this.rebuild(cx);
        this
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn collapsed(&self) -> bool {
        self.collapsed
    }

    pub fn toggle_collapsed(&mut self, cx: &mut Context<Self>) {
        self.collapsed = !self.collapsed;
        self.new_menu = false;
        cx.notify();
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    pub fn tree_focus(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn scroll_handle(&self) -> &UniformListScrollHandle {
        &self.scroll
    }

    pub fn renaming(&self) -> Option<&str> {
        self.renaming.as_ref().map(|r| &*r.id)
    }

    fn filter(&self) -> Filter<'_> {
        Filter {
            query: &self.query,
            // Phase 3b's tags panel fills these.
            tags: &[],
            collapsed: &self.collapsed_results,
        }
    }

    pub fn rebuild(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        // Another repository's ids mean nothing here.
        let repository = store.repository().cloned();
        let same = match (&self.repository, &repository) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            self.tree.clear();
            self.renaming = None;
            self.pending_rename = None;
            self.after_delete = None;
            self.collapsed_results.clear();
            self.repository = repository;
        }
        let Some(library) = store.library() else {
            self.tree.clear();
            return cx.notify();
        };
        let filter = Filter {
            query: &self.query,
            tags: &[],
            collapsed: &self.collapsed_results,
        };
        let expanded = &cx.global::<ExpandedFolders>().0;
        self.tree.rebuild(library, self.sort, expanded, filter);
        if let Some(at) = self.after_delete.take() {
            self.tree
                .move_to(at.min(self.tree.rows().len().saturating_sub(1)), false);
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|r| !library.contains(&r.id))
        {
            self.renaming = None;
        }
        cx.notify();
    }

    fn on_workspace(
        &mut self,
        workspace: Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = workspace.read(cx).state().clone();
        if state != self.opened {
            if let OpenState::Failed(_, error) = &state {
                let text = match error {
                    OpenError::NotReady => ui::t!(cx, library.notReady),
                    OpenError::Missing => ui::t!(cx, library.openMissing),
                    OpenError::Unsupported(kind) => {
                        ui::t!(cx, library.openUnsupported, r#type = kind)
                    }
                    OpenError::Corrupt(reason) => {
                        ui::t!(cx, library.openCorrupt, reason = reason)
                    }
                };
                ui::toast_error(text, cx);
                self.keep_focus = None;
            }
            self.opened = state;
        }
        if let OpenState::Open(id) = &self.opened
            && self.keep_focus.as_deref() == Some(id.as_str())
        {
            self.keep_focus = None;
            if self.editor.read(cx).is_focused(window, cx) {
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }

    fn open(
        &mut self,
        id: Arc<str>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // So that a second failed attempt at the same note is reported again.
        self.opened = OpenState::Scratch;
        self.keep_focus = (!keyboard).then(|| id.clone());
        self.workspace
            .update(cx, |w, cx| w.open_note(&id, window, cx));
        // Already on screen, so nothing else will hand the canvas the keys.
        if keyboard && self.workspace.read(cx).current() == Some(&*id) {
            self.editor.update(cx, |e, cx| e.focus(window, cx));
        }
        cx.emit(SidebarEvent::Opened);
    }

    pub fn toggle_folder(&mut self, id: &Arc<str>, cx: &mut Context<Self>) {
        let ids = if self.filter().active() {
            &mut self.collapsed_results
        } else {
            &mut cx.global_mut::<ExpandedFolders>().0
        };
        if !ids.remove(id) {
            ids.insert(id.clone());
        }
        self.rebuild(cx);
    }

    fn activate(
        &mut self,
        at: usize,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.tree.rows().get(at) else {
            return;
        };
        let (id, folder) = (row.id.clone(), row.folder);
        if folder {
            self.toggle_folder(&id, cx);
        } else {
            self.open(id, keyboard, window, cx);
        }
    }

    fn row_clicked(
        &mut self,
        id: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::take(&mut self.swallow_click) {
            return;
        }
        let Some(at) = self.tree.index_of(id) else {
            return;
        };
        let modifiers = event.modifiers();
        if !self.tree.click(at, modifiers.secondary(), modifiers.shift) {
            self.activate(at, false, window, cx);
        }
        cx.notify();
    }

    fn reveal_cursor(&self) {
        if let Some(at) = self.tree.cursor_index() {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            return;
        }
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let delete = (key == "delete" && !m.modified())
            || (cfg!(target_os = "macos") && key == "backspace" && m.platform);
        if delete {
            cx.stop_propagation();
            return self.delete_selection(window, cx);
        }
        if m.control || m.alt || m.platform || m.function {
            return;
        }
        let len = self.tree.rows().len();
        if len == 0 {
            return;
        }
        // With no row yet, the keys start from the open note.
        let at = self.tree.cursor_index();
        let start = || {
            let open = self.workspace.read(cx).current();
            open.and_then(|id| self.tree.index_of(id))
        };
        match key {
            "up" | "down" => {
                let to = match at {
                    Some(at) if key == "up" => at.saturating_sub(1),
                    Some(at) => (at + 1).min(len - 1),
                    None => start().unwrap_or(if key == "up" { len - 1 } else { 0 }),
                };
                self.tree.move_to(to, m.shift);
            }
            "left" | "right" if !m.shift => {
                let Some(at) = at else { return };
                let row = &self.tree.rows()[at];
                let (id, folder, expanded, depth) =
                    (row.id.clone(), row.folder, row.expanded, row.depth);
                if key == "left" {
                    if folder && expanded {
                        self.toggle_folder(&id, cx);
                    } else if let Some(parent) = self.tree.parent_of(at) {
                        self.tree.move_to(parent, false);
                    }
                } else if folder && !expanded {
                    self.toggle_folder(&id, cx);
                } else if self
                    .tree
                    .rows()
                    .get(at + 1)
                    .is_some_and(|r| r.depth > depth)
                {
                    self.tree.move_to(at + 1, false);
                }
            }
            "enter" if !m.shift => {
                if let Some(at) = at {
                    self.activate(at, true, window, cx);
                }
            }
            "f2" if !m.shift => {
                if let Some(id) = self.tree.cursor().map(str::to_owned) {
                    self.start_rename(&id, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        self.reveal_cursor();
        cx.notify();
    }

    /// Deletes the selected rows, which the store can undo for a few seconds.
    pub fn delete_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.tree.selection();
        let first = ids.first().and_then(|id| self.tree.index_of(id));
        if first.is_none() || self.store.read(cx).library().is_none() {
            return;
        }
        self.after_delete = first;
        let ids = ids.iter().map(|id| id.to_string()).collect();
        self.store.update(cx, |s, cx| s.delete(ids, cx));
        // Closing a deleted open note puts focus on the blank canvas.
        let focus = self.focus.clone();
        window.defer(cx, move |window, cx| window.focus(&focus, cx));
    }

    pub fn start_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.tree.index_of(id) else {
            return;
        };
        let row = &self.tree.rows()[at];
        if row.templates_root {
            return;
        }
        let (id, name) = (row.id.clone(), row.name.clone());
        let input = cx.new(|cx| EditableTextState::new(StringStorage::from(&*name), cx));
        input.update(cx, |s, cx| s.select_document(cx));
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
        let blur = cx.on_blur(&handle, window, |this, _, cx| this.end_rename(true, cx));
        self.renaming = Some(Renaming {
            id,
            name,
            input,
            _blur: blur,
        });
        self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Tauri's rules: a blank or unchanged name cancels.
    fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        let typed = renaming.input.read(cx).as_str().trim().to_owned();
        if commit && !typed.is_empty() && typed != *renaming.name {
            self.store
                .update(cx, |s, cx| s.rename(&renaming.id, &typed, cx));
        }
        cx.notify();
    }

    fn start_pending_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.pending_rename.clone() else {
            return;
        };
        let Some(at) = self.tree.index_of(&id) else {
            return;
        };
        self.pending_rename = None;
        self.tree.move_to(at, false);
        self.start_rename(&id, window, cx);
    }

    pub fn new_note(
        &mut self,
        parent: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create(false, parent, window, cx);
    }

    pub fn new_folder(
        &mut self,
        parent: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create(true, parent, window, cx);
    }

    fn create(
        &mut self,
        folder: bool,
        parent: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base = if folder {
            ui::t!(cx, library.createNew.unnamedFolder)
        } else {
            ui::t!(cx, library.createNew.untitledCanvas)
        };
        let Some(library) = self.store.read(cx).library() else {
            return ui::toast_error(ui::t!(cx, library.notReady), cx);
        };
        let name = library.unique_name(&base, parent.as_deref().and_then(|p| library.slot(p)));
        let created = self.store.update(cx, |s, cx| {
            if folder {
                s.create_folder(&name, parent.as_deref(), cx)
            } else {
                s.create_note(&name, parent.as_deref(), cx)
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(id) = created.await else { return };
            this.update_in(cx, |this, window, cx| {
                if let Some(parent) = parent {
                    cx.global_mut::<ExpandedFolders>().0.insert(parent);
                }
                // The new row has to be on screen to be named.
                if !this.search.read(cx).as_str().is_empty() {
                    this.clear_search(cx);
                }
                this.apply_query(String::new(), cx);
                this.pending_rename = Some(id);
                this.rebuild(cx);
                this.start_pending_rename(window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).as_str().trim().to_owned();
        cx.notify();
        if query.is_empty() {
            self.debounce = None;
            return self.apply_query(query, cx);
        }
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            this.update(cx, |this, cx| this.apply_query(query, cx)).ok();
        }));
    }

    fn apply_query(&mut self, query: String, cx: &mut Context<Self>) {
        if query == self.query {
            return;
        }
        self.query = query;
        self.collapsed_results.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.rebuild(cx);
    }

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search.update(cx, |s, cx| s.emplace("", cx));
    }

    fn cycle_sort(&mut self, cx: &mut Context<Self>) {
        self.sort = match self.sort {
            SortMode::NameAsc => SortMode::NameDesc,
            SortMode::NameDesc => SortMode::Modified,
            SortMode::Modified => SortMode::Created,
            SortMode::Created => SortMode::NameAsc,
        };
        self.rebuild(cx);
    }

    fn resize(&mut self, width: f32, cx: &mut Context<Self>) {
        self.width = width.clamp(MIN_WIDTH, MAX_WIDTH);
        cx.notify();
    }

    // Once per drag or key press, not per pointer move, since every save writes the file.
    fn store_width(&mut self, cx: &mut Context<Self>) {
        if cx.has_global::<Prefs>() && stored_width(cx) != self.width {
            cx.global_mut::<Prefs>().set(SIDEBAR_WIDTH, self.width);
        }
    }

    fn set_new_menu(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.new_menu = open;
        let id: ElementId = if open { NEW_MENU } else { NEW }.into();
        if open {
            // The menu has to be drawn before it can take focus.
            window.on_next_frame(move |window, cx| ui::focus(&id, window, cx));
        } else {
            ui::focus(&id, window, cx);
        }
        cx.notify();
    }
}

fn header_button(
    id: &'static str,
    label: SharedString,
    glyph: &'static str,
    th: &Theme,
    cx: &App,
) -> gpui::Stateful<Div> {
    ui::mini_button(id, label.clone(), glyph, false, th, Layout::get(cx))
        .track_focus(&ui::focus_handle(&id.into(), cx))
        .size(px(24.))
        .rounded(px(6.))
        .tooltip(ui::tip(label, None))
}

impl Sidebar {
    fn search_field(&self, th: &Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        let focused = self.search.focus_handle(cx).is_focused(window);
        let label = ui::t!(cx, sidebar.searchPlaceholder);
        let typed = !self.search.read(cx).as_str().is_empty();
        let clear = typed.then(|| {
            header_button(
                "sidebar-search-clear",
                ui::t!(cx, common.clear),
                icons::CLOSE,
                th,
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| this.clear_search(cx)))
        });
        let field = ui::named(div(), Role::SearchInput, "sidebar-search", label.clone())
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(34.))
            .px(px(10.))
            .rounded(px(10.))
            .border_1()
            .bg(p.card.opacity(0.7))
            .border_color(if focused { p.signal_ink } else { p.border })
            .when(focused, |d| d.bg(p.card))
            .child(icon(
                icons::SEARCH,
                px(14.),
                if focused { p.signal_ink } else { p.muted },
            ))
            .child(
                div().flex_1().min_w_0().text_color(p.fg).child(
                    text_input("sidebar-search-text")
                        .state(self.search.downgrade())
                        .placeholder(label)
                        .placeholder_color(p.muted)
                        .caret_color(th.recipes.field.caret)
                        .selection_color(th.recipes.field.selection)
                        .whitespace_nowrap()
                        .w_full(),
                ),
            )
            .children(clear);
        div()
            .flex_none()
            .px(px(10.))
            .pt(px(10.))
            .pb(px(8.))
            .child(field)
    }

    fn header(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        let status = sync::global(cx).read(cx).status();
        let refreshable =
            matches!(status.config, RepositoryConfig::GitHub { .. }) && !status.initializing;
        let pending = status.refresh_pending;
        let refresh = refreshable.then(|| {
            let label = ui::t!(cx, library.refreshRepository.label);
            if pending {
                ui::named(div(), Role::Button, "sidebar-refresh", label)
                    .aria_disabled(true)
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::repository::spinner(
                        "sidebar-refresh-spin",
                        px(14.),
                        p.muted,
                        cx.reduce_motion(),
                    ))
            } else {
                header_button("sidebar-refresh", label, icons::REFRESH, th, cx).on_click(
                    cx.listener(|_, _, _, cx| {
                        sync::global(cx).update(cx, |s, cx| s.sync_now(cx));
                    }),
                )
            }
        });
        let (name, glyph) = sort_name(self.sort, cx);
        let sort = header_button(
            "sidebar-sort",
            ui::t!(cx, library.sortLabel, label = name),
            glyph,
            th,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.cycle_sort(cx)));
        let open = self.new_menu;
        let new = header_button(
            NEW,
            ui::t!(cx, library.createNew.button),
            icons::PLUS,
            th,
            cx,
        )
        .aria_expanded(open)
        .on_click(cx.listener(move |this, _, window, cx| this.set_new_menu(!open, window, cx)));
        let explorer = ui::t!(cx, sidebar.explorer);
        div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .pl(px(14.))
            .pr(px(10.))
            .py(px(6.))
            .child(
                th.text(div(), &th.recipes.text.eyebrow)
                    .child(SharedString::from(explorer.to_uppercase())),
            )
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .children(refresh)
                    .child(sort)
                    .child(
                        div()
                            .child(new)
                            .children(open.then(|| self.new_popup(th, cx))),
                    ),
            )
    }

    fn new_popup(&self, th: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let me = cx.entity();
        let note = ui::t!(cx, library.createNew.canvas);
        let folder = ui::t!(cx, library.createNew.folder);
        let items = vec![
            ("sidebar-new-note".into(), note.clone()),
            ("sidebar-new-folder".into(), folder.clone()),
        ];
        let menu = ui::menu(th)
            .id(NEW_MENU)
            .child(
                ui::menu_item("sidebar-new-note", icons::CANVAS, note, th, cx).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.set_new_menu(false, window, cx);
                        this.new_note(None, window, cx);
                    }),
                ),
            )
            .child(
                ui::menu_item("sidebar-new-folder", icons::FOLDER_PLUS, folder, th, cx)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.set_new_menu(false, window, cx);
                        this.new_folder(None, window, cx);
                    })),
            );
        let menu = ui::menu_nav(menu, NEW_MENU.into(), items, cx, move |window, cx| {
            me.update(cx, |this, cx| this.set_new_menu(false, window, cx))
        });
        let backdrop = div().size(px(10_000.)).occlude().on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| this.set_new_menu(false, window, cx)),
        );
        div()
            .child(deferred(
                anchored().position(point(px(0.), px(0.))).child(backdrop),
            ))
            .child(
                deferred(
                    anchored()
                        .offset(point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )
                .priority(1),
            )
    }

    fn message(th: &Theme, text: SharedString) -> Div {
        div().px(px(14.)).py(px(8.)).child(
            th.text(div(), &th.recipes.text.muted)
                .text_size(px(12.))
                .child(text),
        )
    }

    fn body(&self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.store.read(cx).state(cx);
        let open_settings = |cx: &mut Context<Self>| {
            div().px(px(14.)).child(
                div().flex().child(
                    ui::button(
                        "sidebar-open-settings",
                        ui::t!(cx, sidebar.openSettings),
                        false,
                        th,
                    )
                    .on_click(
                        cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::RepositorySettings)),
                    ),
                ),
            )
        };
        match state {
            LibraryState::Loading => {
                Self::message(th, ui::t!(cx, library.repositoryLoading)).into_any_element()
            }
            LibraryState::SetupRequired => div()
                .child(Self::message(
                    th,
                    ui::t!(cx, library.explorerTree.repositorySetupRequired),
                ))
                .child(open_settings(cx))
                .into_any_element(),
            LibraryState::Unavailable => {
                let error = sync::global(cx).read(cx).status().last_error.clone();
                div()
                    .child(Self::message(
                        th,
                        ui::t!(cx, library.explorerTree.unavailable),
                    ))
                    .children(error.map(|e| Self::message(th, e.into())))
                    .child(open_settings(cx))
                    .into_any_element()
            }
            LibraryState::Ready if self.tree.rows().is_empty() => {
                let filter = self.filter();
                let text = if !filter.query.is_empty() {
                    ui::t!(cx, library.explorerTree.emptySearch)
                } else if !filter.tags.is_empty() {
                    ui::t!(cx, library.explorerTree.emptyFilter)
                } else {
                    ui::t!(cx, library.explorerTree.emptyDefault)
                };
                ui::named(
                    Self::message(th, text.clone()),
                    Role::Status,
                    "sidebar-empty",
                    text,
                )
                .into_any_element()
            }
            LibraryState::Ready => self.list(th, window, cx).into_any_element(),
        }
    }

    fn list(&self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let label = ui::t!(cx, sidebar.explorer);
        let ring = self.tree.cursor().is_none();
        let shadow = th.recipes.focus.color;
        let handle = self.scroll.0.borrow().base_handle.clone();
        let bar = ui::scrollbar::scrollbar(
            "sidebar-scrollbar",
            label.clone(),
            &handle,
            th,
            window,
            cx,
        );
        let rows = uniform_list(
            "sidebar-rows",
            self.tree.rows().len(),
            cx.processor(Self::render_rows),
        )
        .track_scroll(&self.scroll)
        .size_full();
        div()
            .size_full()
            .relative()
            .child(
                ui::named(div(), Role::Tree, TREE, label)
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .when(ring, |d| {
                        d.focus_visible_style(move |s| s.border_color(shadow))
                    })
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .size_full()
                    .px(px(5.))
                    .pb(px(8.))
                    .on_key_down(cx.listener(Self::key_down))
                    .child(rows),
            )
            .children(bar)
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let th = Theme::get(cx);
        let workspace = self.workspace.read(cx);
        let current = match workspace.state() {
            OpenState::Loading(id) => Some(id.clone()),
            _ => workspace.current().map(str::to_owned),
        };
        let keyboard = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let terms: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let templates = ui::t!(cx, library.templates.title);
        let range = range.start..range.end.min(self.tree.rows().len());
        range
            .map(|at| {
                let row = &self.tree.rows()[at];
                let state = RowState {
                    current: current.as_deref() == Some(&*row.id),
                    selected: self.tree.is_selected(&row.id),
                    cursor: self.tree.cursor() == Some(&*row.id),
                    ring: keyboard,
                };
                let name: SharedString = if row.templates_root {
                    templates.clone()
                } else {
                    row.name.clone().into()
                };
                let rename = self.renaming.as_ref().filter(|r| r.id == row.id);
                self.render_row(row, name, state, rename, &terms, &th, cx)
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_row(
        &self,
        row: &TreeRow,
        name: SharedString,
        state: RowState,
        rename: Option<&Renaming>,
        terms: &[String],
        th: &Theme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = &th.tokens.palette;
        let depth = f32::from(row.depth);
        let left = PADDING + depth * INDENT + if row.folder { 0. } else { CHEVRON + GAP };
        let color = row.color.map_or(p.folder[0], |[r, g, b]| {
            let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.0);
            gpui::rgb_to_hsla(gpui::Rgba::new(r, g, b, 1.0))
        });
        let glyph_color = if row.folder && !row.templates_root {
            color
        } else if row.templates_root {
            p.signal_ink
        } else {
            p.muted
        };
        let label: AnyElement = match rename {
            Some(renaming) => div()
                .flex_1()
                .min_w_0()
                .border_b_1()
                .border_color(p.signal_ink)
                .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                    cx.stop_propagation();
                    this.end_rename(true, cx);
                    window.focus(&this.focus, cx);
                }))
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    this.end_rename(false, cx);
                    window.focus(&this.focus, cx);
                }))
                .child(
                    ui::named(div(), Role::TextInput, "sidebar-rename", name.clone()).child(
                        text_input("sidebar-rename-text")
                            .state(renaming.input.downgrade())
                            .caret_color(th.recipes.field.caret)
                            .selection_color(th.recipes.field.selection)
                            .whitespace_nowrap()
                            .w_full(),
                    ),
                )
                .into_any_element(),
            None => {
                let found = match_ranges(&name, terms);
                let text = if found.is_empty() {
                    name.clone().into_any_element()
                } else {
                    let mark = HighlightStyle {
                        color: Some(p.fg),
                        background_color: Some(p.accent.opacity(0.35)),
                        font_weight: Some(FontWeight::MEDIUM),
                        ..Default::default()
                    };
                    StyledText::new(name.clone())
                        .with_highlights(found.into_iter().map(|r| (r, mark)))
                        .into_any_element()
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(text)
                    .into_any_element()
            }
        };
        let end = if state.current {
            Some(ui::controls::node(th).into_any_element())
        } else if row.folder && row.files > 0 {
            Some(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(row.files.to_string())
                    .into_any_element(),
            )
        } else {
            None
        };
        let id = row.id.clone();
        let renaming = rename.is_some();
        let ring = th.recipes.focus.color;
        ui::named(
            div(),
            Role::TreeItem,
            SharedString::from(format!("sidebar-row-{}", row.id)),
            name,
        )
        .aria_level(usize::from(row.depth) + 1)
        .aria_selected(state.selected)
        .when(row.folder, |d| d.aria_expanded(row.expanded))
        .when(state.cursor, |d| d.aria_active_descendant())
        .relative()
        .flex()
        .items_center()
        .gap(px(GAP))
        .w_full()
        .h(px(ROW_HEIGHT))
        .pl(px(left))
        .pr(px(8.))
        .rounded(px(7.))
        .border_1()
        .border_color(if state.cursor && state.ring {
            ring
        } else {
            gpui::transparent_black()
        })
        .cursor_pointer()
        .text_color(if state.current { p.fg } else { p.fg_soft })
        .when(state.selected, |d| d.bg(p.press))
        .when(state.current, |d| {
            d.bg(p.card)
                .shadow(th.tokens.shadows.card.iter().map(|s| s.to_gpui()).collect())
        })
        .when(!state.current && !state.selected, |d| {
            let (hover, fg) = (p.hover, p.fg);
            d.hover_style(move |s| s.bg(hover).text_color(fg))
        })
        // The row's own border is 1 px of its padding.
        .children((0..row.depth).map(|level| {
            div()
                .absolute()
                .top(px(-1.))
                .bottom(px(-1.))
                .left(px(GUIDE - 1. + f32::from(level) * INDENT))
                .w(px(1.))
                .bg(p.border)
        }))
        .when(row.folder, |d| {
            let chevron = if row.expanded {
                icons::DOWN
            } else {
                icons::CHEVRON_RIGHT
            };
            d.child(icon(chevron, px(CHEVRON), p.muted))
        })
        .child(icon(row.glyph, px(15.), glyph_color))
        .child(label)
        .children(end)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                this.swallow_click = this.renaming.is_some();
                if renaming {
                    window.prevent_default();
                } else {
                    this.end_rename(true, cx);
                }
            }),
        )
        .on_click(cx.listener(move |this, e, window, cx| this.row_clicked(&id, e, window, cx)))
        .into_any_element()
    }
}

#[derive(Clone, Copy)]
struct RowState {
    current: bool,
    selected: bool,
    cursor: bool,
    ring: bool,
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let search = self.search_field(&th, window, cx);
        let header = self.header(&th, cx);
        let body = self.body(&th, window, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(13.))
            .text_color(th.tokens.palette.fg)
            .child(search)
            .child(header)
            // Phase 3b's tags panel goes under the tree.
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// The drag strip on the panel's right edge. It reaches over the canvas, so it never covers the tree's scrollbar.
pub fn resize_handle(sidebar: &Entity<Sidebar>, window: &Window, cx: &App) -> impl IntoElement {
    let th = Theme::get(cx);
    let width = sidebar.read(cx).width;
    let dragging = sidebar.read(cx).grab.is_some();
    let id = "sidebar-resize";
    let handle = ui::focus_handle(&id.into(), cx);
    let focused = handle.is_focused(window) && window.last_input_was_keyboard();
    let line = th.tokens.palette.signal_ink;
    let update = |f: fn(&mut Sidebar, f32, &mut Context<Sidebar>)| {
        let sidebar = sidebar.clone();
        move |x: f32, cx: &mut App| sidebar.update(cx, |s, cx| f(s, x, cx))
    };
    let press = update(|s, x, cx| {
        s.grab = Some((x, s.width));
        cx.notify();
    });
    let drag = update(|s, x, cx| {
        if let Some((from, start)) = s.grab {
            s.resize(start + x - from, cx);
        }
    });
    let release = update(|s, _, cx| {
        if s.grab.take().is_some() {
            s.store_width(cx);
            cx.notify();
        }
    });
    let release_out = release.clone();
    let set = update(|s, x, cx| {
        s.resize(x, cx);
        s.store_width(cx);
    });
    let step = update(|s, by, cx| {
        s.resize(s.width + by, cx);
        s.store_width(cx);
    });
    ui::named(div(), Role::Splitter, id, ui::t!(cx, sidebar.resize))
        .aria_numeric_value(f64::from(width))
        .aria_min_numeric_value(f64::from(MIN_WIDTH))
        .aria_max_numeric_value(f64::from(MAX_WIDTH))
        .track_focus(&handle)
        .tab_index(0)
        .group(id)
        .occlude()
        .w(px(6.))
        .h_full()
        .cursor_col_resize()
        .child(
            div()
                .w(px(1.))
                .h_full()
                .when(dragging || focused, |d| d.bg(line))
                .group_hover_style(id, move |s| s.bg(line)),
        )
        .on_a11y_action(AccessibleAction::SetValue, move |data, _, cx| {
            if let Some(ActionData::NumericValue(v)) = data {
                set(*v as f32, cx);
            }
        })
        .on_key_down(move |e, _, cx| {
            let by = match e.keystroke.key.as_str() {
                "left" => -KEY_STEP,
                "right" => KEY_STEP,
                _ => return,
            };
            cx.stop_propagation();
            step(by, cx);
        })
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            press(e.position.x.as_f32(), cx)
        })
        .on_drag(Resize, |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move::<Resize>(move |e, _, cx| drag(e.event.position.x.as_f32(), cx))
        .on_mouse_up(MouseButton::Left, move |_, _, cx| release(0., cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| release_out(0., cx))
}

/// The panel as the shell shows it: the tree, repainted only when it changes, over the sync line.
pub fn column(
    sidebar: &Entity<Sidebar>,
    sync_line: &Entity<SyncLine>,
    window: &Window,
    cx: &App,
) -> Div {
    let th = Theme::get(cx);
    let view = gpui::AnyView::from(sidebar.clone());
    // A reused view leaves its nodes out of the accessibility tree, so only cache when nothing reads it.
    let view = if window.is_a11y_active() {
        view.into_any_element()
    } else {
        view.cached(StyleRefinement::default().size_full())
            .into_any_element()
    };
    div()
        .occlude()
        .flex()
        .flex_col()
        .bg(th.tokens.palette.sidebar)
        .child(div().flex_1().min_h_0().child(view))
        .child(sync_line.clone())
}
