//! The library. On desktop it is the sidebar column or drawer; on phones and tablets the same entity is the full page.

mod dialogs;
mod dnd;
mod menu;
mod page;
mod sync_line;
mod tags;
mod tree;

use std::{cell::Cell, collections::HashSet, ops::Range, rc::Rc, sync::Arc, time::Duration};

use editor::Editor;
use gpui::{
    AccessibleAction, AnyElement, App, ClickEvent, ColorExt as _, Context, Div, ElementId,
    Empty, Entity, EventEmitter, FocusHandle, Focusable as _, FontWeight, HighlightStyle,
    KeyDownEvent, MouseButton, Pixels, Point, Render, Role, ScrollStrategy, SharedString,
    StyleRefinement, StyledText, Subscription, Task, UniformListScrollHandle, Window,
    accesskit::ActionData, anchored, canvas, deferred, div, point, prelude::*, px,
    uniform_list,
};
use gpui_elements::editable_text::{
    EditableTextState, StringStorage, TextChanged,
    actions::{Enter, Escape, NavDown, NavUp},
    text_input,
};
use myelin_core::repository::{
    RepositoryConfig,
    library::{Library, SortMode, TagEntry, normalize_tag},
};
use ui::{Layout, Theme, icon, icons};

pub(crate) use dialogs::Dialogs;
pub use dnd::HOVER_OPEN;
pub(crate) use menu::{
    Act, Entry, Then, focus_menu, item_entries, popup, template_entries, templates,
};
pub use sync_line::SyncLine;
pub use tags::{MAX_HEIGHT as TAGS_MAX_HEIGHT, MIN_HEIGHT as TAGS_MIN_HEIGHT, TAGS_HEIGHT};
pub(crate) use tree::glyph;
pub use tree::{ExpandedFolders, Filter, TEMPLATES_PLACEHOLDER, Tree, TreeRow, match_ranges};

use crate::{
    home::read_cards,
    prefs::Prefs,
    store::{LibraryState, LibraryStore, SharedRepositoryId},
    sync, thumbnails,
    workspace::{OpenState, Workspace},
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
/// The file type of the notes this app can open.
pub(crate) const NOTE_TYPE: &str = "myelin";

pub enum SidebarEvent {
    /// A note was asked for, so whatever covers the canvas should go.
    Opened,
    RepositorySettings,
    /// The page's own settings button, on phones.
    Settings,
    /// Escape in the empty search field, which would otherwise keep it to itself.
    Dismiss,
}

/// A name being edited where the item is listed.
pub(crate) struct Renaming {
    pub(crate) id: Arc<str>,
    name: Arc<str>,
    input: Entity<EditableTextState>,
    _blur: Subscription,
}

impl Renaming {
    /// Takes the keys, with the whole name selected.
    pub(crate) fn start<T: 'static>(
        id: Arc<str>,
        name: Arc<str>,
        window: &mut Window,
        cx: &mut Context<T>,
        blur: fn(&mut T, &mut Context<T>),
    ) -> Self {
        let input = cx.new(|cx| EditableTextState::new(StringStorage::from(&*name), cx));
        input.update(cx, |s, cx| s.select_document(cx));
        let handle = input.focus_handle(cx);
        window.focus(&handle, cx);
        let _blur = cx.on_blur(&handle, window, move |this, _, cx| blur(this, cx));
        Self {
            id,
            name,
            input,
            _blur,
        }
    }

    /// Tauri's rules: a blank or unchanged name cancels.
    pub(crate) fn commit(self, store: &Entity<LibraryStore>, cx: &mut App) {
        let typed = self.input.read(cx).as_str().trim().to_owned();
        if !typed.is_empty() && typed != *self.name {
            store.update(cx, |s, cx| s.rename(&self.id, &typed, cx));
        }
    }

    /// The underlined field; `text_id` is for the input inside it.
    pub(crate) fn field(
        &self,
        id: &'static str,
        text_id: &'static str,
        label: SharedString,
        th: &Theme,
    ) -> Div {
        div()
            .border_b_1()
            .border_color(th.tokens.palette.signal_ink)
            .child(
                ui::named(div(), Role::TextInput, id, label).child(
                    text_input(text_id)
                        .state(self.input.downgrade())
                        .caret_color(th.recipes.field.caret)
                        .selection_color(th.recipes.field.selection)
                        .whitespace_nowrap()
                        .w_full(),
                ),
            )
    }
}

struct Resize;

enum New {
    Folder,
    /// Blank, or a copy of a template.
    Note(Option<Arc<str>>),
}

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
    menu: Option<menu::Menu>,
    dialogs: Entity<dialogs::Dialogs>,
    drag: Option<dnd::Drag>,
    tags: tags::Tags,
    /// Where the tree was last drawn, which a drag has to be inside.
    tree_bounds: Rc<Cell<gpui::Bounds<Pixels>>>,
    _escape: Subscription,
    opened: OpenState,
    /// Opened by pointer, so the tree takes focus back once the note has taken it.
    keep_focus: Option<Arc<str>>,
    repository: SharedRepositoryId,
    page: page::Page,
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
            this.refresh_tags(cx);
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
        let me = cx.weak_entity();
        // A drag holds no focus, so its Escape is caught before anything else sees it.
        let escape = cx.intercept_keystrokes(move |e, window, cx| {
            if e.keystroke.key != "escape" || !cx.has_active_drag() {
                return;
            }
            me.update(cx, |this, cx| {
                if this.drag.is_some() {
                    this.cancel_drag(window, cx);
                    cx.stop_propagation();
                }
            })
            .ok();
        });
        cx.observe(&thumbnails::global(cx), |_, _, cx| cx.notify())
            .detach();
        cx.observe_global_in::<editor::Insets>(window, |this, window, cx| {
            this.insets_changed(window, cx)
        })
        .detach();
        Layout::update(window, cx);
        cx.observe_global_in::<Layout>(window, |this, _, cx| {
            let paged = Layout::get(cx).comfortable();
            if paged != this.page.shown {
                this.page.shown = paged;
                this.menu = None;
                this.rebuild(cx);
            }
        })
        .detach();
        let focus = ui::focus_handle(&TREE.into(), cx);
        let dialogs = cx.new(|_| dialogs::Dialogs::new(store.clone(), focus.clone()));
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
            focus,
            scroll: UniformListScrollHandle::new(),
            renaming: None,
            pending_rename: None,
            swallow_click: false,
            after_delete: None,
            menu: None,
            dialogs,
            drag: None,
            tags: tags::Tags::new(cx),
            tree_bounds: Rc::default(),
            _escape: escape,
            opened: OpenState::Closed,
            keep_focus: None,
            repository: SharedRepositoryId::default(),
            page: page::Page::new(Layout::get(cx).comfortable()),
        };
        this.refresh_tags(cx);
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
        self.menu = None;
        self.dialogs.update(cx, |d, cx| d.clear(cx));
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
            tags: &self.tags.active,
            collapsed: &self.collapsed_results,
        }
    }

    pub fn rebuild(&mut self, cx: &mut Context<Self>) {
        // Another repository's ids mean nothing here.
        if self.repository.changed(self.store.read(cx).repository()) {
            self.tree.clear();
            self.renaming = None;
            self.pending_rename = None;
            self.after_delete = None;
            self.collapsed_results.clear();
            self.menu = None;
            self.dialogs.update(cx, |d, cx| d.clear(cx));
            self.drag = None;
            self.tags.active.clear();
            self.page.forget();
        }
        self.page.dirty = true;
        let Some(library) = self.store.read(cx).library() else {
            self.tree.clear();
            self.page.recents.clear();
            return cx.notify();
        };
        let filter = Filter {
            query: &self.query,
            tags: &self.tags.active,
            collapsed: &self.collapsed_results,
        };
        if self.page.shown {
            let folder = self.page.follow_folder(library);
            self.tree.browse(library, folder, self.sort, filter);
            self.page.recents = read_cards(library, page::RECENT_LIMIT, cx);
        } else {
            let expanded = &cx.global::<ExpandedFolders>().0;
            self.tree.rebuild(library, self.sort, expanded, filter);
        }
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
        if let Some(menu::Target::Row(id) | menu::Target::Recent(id)) =
            self.menu.as_ref().map(|m| &m.target)
            && id.as_ref() != TEMPLATES_PLACEHOLDER
            && library.slot(id).is_none()
        {
            self.menu = None;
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
            self.opened = state;
        }
        if let OpenState::Open(id) | OpenState::Failed(id, _) = &self.opened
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
        self.keep_focus = (!keyboard && !self.page.shown).then(|| id.clone());
        self.workspace
            .update(cx, |w, cx| w.open_note(&id, window, cx));
        // Already on screen, so nothing else will hand the canvas the keys.
        if keyboard && self.workspace.read(cx).current() == Some(&*id) {
            self.editor.update(cx, |e, cx| e.focus(window, cx));
        }
        cx.emit(SidebarEvent::Opened);
    }

    /// What closes with the drawer: the tree no longer takes the keys back, and no menu waits for it.
    pub(crate) fn release_focus(&mut self, cx: &mut Context<Self>) {
        self.keep_focus = None;
        self.menu = None;
        cx.notify();
    }

    pub fn toggle_folder(&mut self, id: &Arc<str>, cx: &mut Context<Self>) {
        if id.as_ref() == TEMPLATES_PLACEHOLDER {
            return self.open_templates(cx);
        }
        if self.page.shown {
            return self.enter(Some(id.clone()), cx);
        }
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

    /// Creates the templates folder on first use, so an unsynced device can't add a second one.
    fn open_templates(&mut self, cx: &mut Context<Self>) {
        let created = self.store.update(cx, |s, cx| s.ensure_templates_root(cx));
        cx.spawn(async move |this, cx| {
            let Some(id) = created.await else { return };
            this.update(cx, |this, cx| {
                if this.page.shown {
                    return this.enter(Some(id.into()), cx);
                }
                cx.global_mut::<ExpandedFolders>().0.insert(id.into());
                this.rebuild(cx);
            })
            .ok();
        })
        .detach();
    }

    fn new_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let created = self.store.update(cx, |s, cx| s.ensure_templates_root(cx));
        cx.spawn_in(window, async move |this, cx| {
            let Some(root) = created.await else { return };
            this.update_in(cx, |this, window, cx| {
                this.create(New::Note(None), Some(root.into()), window, cx)
            })
            .ok();
        })
        .detach();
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
            self.reveal(at);
        }
    }

    fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            return;
        }
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if (key == "f10" && m.shift) || key == "menu" {
            cx.stop_propagation();
            return self.open_cursor_menu(window, cx);
        }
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
        self.delete_ids(ids, window, cx);
    }

    fn delete_ids(&mut self, ids: Vec<Arc<str>>, window: &mut Window, cx: &mut Context<Self>) {
        let first = ids.first().and_then(|id| self.tree.index_of(id));
        if ids.is_empty() || self.store.read(cx).library().is_none() {
            return;
        }
        // A row from outside the selection goes without disturbing it.
        self.after_delete = first.filter(|_| ids.iter().any(|id| self.tree.is_selected(id)));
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
        self.begin_rename(id, name, false, window, cx);
        self.reveal(at);
    }

    fn begin_rename(
        &mut self,
        id: Arc<str>,
        name: Arc<str>,
        recent: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.page.renaming_recent = recent;
        self.renaming = Some(Renaming::start(id, name, window, cx, |this, cx| {
            this.end_rename(true, cx)
        }));
        cx.notify();
    }

    /// Scrolls the list so that row `at` is on screen.
    fn reveal(&self, at: usize) {
        if self.page.shown {
            self.page.reveal(at);
        } else {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(renaming) = self.renaming.take() else {
            return;
        };
        if commit {
            renaming.commit(&self.store, cx);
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
        self.create(New::Note(None), parent, window, cx);
    }

    pub fn new_folder(
        &mut self,
        parent: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create(New::Folder, parent, window, cx);
    }

    fn create(
        &mut self,
        what: New,
        parent: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base = match what {
            New::Folder => ui::t!(cx, library.createNew.unnamedFolder),
            New::Note(_) => ui::t!(cx, library.createNew.untitledCanvas),
        };
        let Some(library) = self.store.read(cx).library() else {
            return ui::toast_error(ui::t!(cx, library.notReady), cx);
        };
        let name = library.unique_name(&base, parent.as_deref().and_then(|p| library.slot(p)));
        let created = self.store.update(cx, |s, cx| {
            let parent = parent.as_deref();
            match &what {
                New::Folder => s.create_folder(&name, parent, cx),
                New::Note(None) => s.create_note(&name, parent, cx),
                New::Note(Some(template)) => {
                    s.create_from_template(template, &name, parent, cx)
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(id) = created.await else { return };
            this.update_in(cx, |this, window, cx| {
                // The new row has to be on screen to be named.
                if let (Some(parent), Some(library)) = (parent, this.store.read(cx).library())
                    && let Some(slot) = library.slot(&parent)
                {
                    let chain: Vec<Arc<str>> = library
                        .folder_chain(slot)
                        .into_iter()
                        .filter_map(|s| Some(library.handles(s)?.0.clone()))
                        .collect();
                    if this.page.shown {
                        this.page.trail = chain.clone();
                    }
                    cx.global_mut::<ExpandedFolders>().0.extend(chain);
                } else if this.page.shown {
                    this.page.trail.clear();
                }
                if !this.search.read(cx).as_str().is_empty() {
                    this.clear_search(cx);
                }
                this.apply_query(String::new(), cx);
                this.tags.active.clear();
                this.pending_rename = Some(id);
                this.rebuild(cx);
                this.start_pending_rename(window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Whether any of the sidebar's text fields may have the keys.
    fn typing(&self, window: &Window, cx: &App) -> bool {
        self.search.focus_handle(cx).is_focused(window)
            || self.renaming.is_some()
            || self.adding_tag()
            || self.dialogs.read(cx).is_open()
    }

    /// Whether selected rows are tinted: only while the tree, or something opened from it, is in use.
    pub fn shows_selection(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window)
            || self.renaming.is_some()
            || self.dialogs.read(cx).is_open()
            || matches!(&self.menu, Some(m) if matches!(m.target, menu::Target::Row(_)))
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
        self.page.to_top();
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

/// A row's name, with what the search found marked.
fn marked_name(name: SharedString, terms: &[String], th: &Theme) -> Div {
    let p = &th.tokens.palette;
    let mark = HighlightStyle {
        color: Some(p.fg),
        background_color: Some(p.accent.opacity(0.35)),
        font_weight: Some(FontWeight::MEDIUM),
        ..Default::default()
    };
    let found = match_ranges(&name, terms);
    div()
        .min_w_0()
        .truncate()
        .child(StyledText::new(name).with_highlights(found.into_iter().map(|r| (r, mark))))
}

fn message(th: &Theme, text: SharedString) -> Div {
    div().px(px(14.)).py(px(8.)).child(
        th.text(div(), &th.recipes.text.muted)
            .text_size(px(12.))
            .child(text),
    )
}

impl Sidebar {
    pub fn move_destinations(&self, cx: &App) -> Vec<Option<String>> {
        let found = self.dialogs.read(cx).move_destinations().into_iter();
        found.map(|d| d.map(str::to_owned)).collect()
    }

    pub fn open_move(
        &mut self,
        ids: Vec<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialogs
            .update(cx, |d, cx| d.open_move(ids, window, cx));
    }

    fn search_field(&self, th: &Theme, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = &th.tokens.palette;
        let focused = self.search.focus_handle(cx).is_focused(window);
        let label = ui::t!(cx, sidebar.searchPlaceholder);
        let typed = !self.search.read(cx).as_str().is_empty();
        let paged = self.page.shown;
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
            .h(px(if paged { 48. } else { 34. }))
            .px(px(if paged { 14. } else { 10. }))
            .rounded(px(if paged { 16. } else { 10. }))
            .when(paged, |d| d.text_size(px(16.)))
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
            // The first Escape empties the field; the next is the drawer's.
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                cx.stop_propagation();
                if this.search.read(cx).as_str().is_empty() {
                    cx.emit(SidebarEvent::Dismiss);
                } else {
                    this.clear_search(cx);
                }
            }))
            .when(!paged, |d| d.px(px(10.)).pt(px(10.)).pb(px(8.)))
            .child(field)
    }

    fn refresh_button(
        &self,
        size: f32,
        th: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = &th.tokens.palette;
        let status = sync::global(cx).read(cx).status();
        let refreshable =
            matches!(status.config, RepositoryConfig::GitHub { .. }) && !status.initializing;
        let pending = status.refresh_pending;
        refreshable.then(|| {
            let label = ui::t!(cx, library.refreshRepository.label);
            if pending {
                ui::named(div(), Role::Button, "sidebar-refresh", label)
                    .aria_disabled(true)
                    .size(px(size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::repository::spinner(
                        "sidebar-refresh-spin",
                        px(14.),
                        p.muted,
                        cx.reduce_motion(),
                    ))
                    .into_any_element()
            } else {
                header_button("sidebar-refresh", label, icons::REFRESH, th, cx)
                    .size(px(size))
                    .on_click(cx.listener(|_, _, _, cx| {
                        sync::global(cx).update(cx, |s, cx| s.sync_now(cx));
                    }))
                    .into_any_element()
            }
        })
    }

    fn sort_button(&self, th: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let (name, glyph) = sort_name(self.sort, cx);
        header_button(
            "sidebar-sort",
            ui::t!(cx, library.sortLabel, label = name),
            glyph,
            th,
            cx,
        )
        .on_click(cx.listener(|this, _, _, cx| this.cycle_sort(cx)))
    }

    fn header(&self, th: &Theme, cx: &mut Context<Self>) -> Div {
        let refresh = self.refresh_button(24., th, cx);
        let sort = self.sort_button(th, cx);
        let open = matches!(
            self.menu.as_ref().map(|m| &m.target),
            Some(menu::Target::Header)
        );
        let new = header_button(
            NEW,
            ui::t!(cx, library.createNew.button),
            icons::PLUS,
            th,
            cx,
        )
        .aria_expanded(open)
        .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
            this.open_menu(menu::Target::Header, None, e.is_keyboard(), window, cx)
        }));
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
                            .children(open.then(|| self.menu_layer(th, cx)).flatten()),
                    ),
            )
    }

    /// What shows in place of the rows until the library is ready.
    fn not_ready(&self, th: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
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
        Some(match self.store.read(cx).state(cx) {
            LibraryState::Loading => {
                message(th, ui::t!(cx, library.repositoryLoading)).into_any_element()
            }
            LibraryState::SetupRequired => div()
                .child(message(
                    th,
                    ui::t!(cx, library.explorerTree.repositorySetupRequired),
                ))
                .child(open_settings(cx))
                .into_any_element(),
            LibraryState::Unavailable => {
                let error = sync::global(cx).read(cx).status().last_error.clone();
                div()
                    .child(message(th, ui::t!(cx, library.explorerTree.unavailable)))
                    .children(error.map(|e| message(th, e.into())))
                    .child(open_settings(cx))
                    .into_any_element()
            }
            LibraryState::Ready => return None,
        })
    }

    fn body(&self, th: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(state) = self.not_ready(th, cx) {
            return state;
        }
        match self.nothing_listed() {
            true => {
                let filter = self.filter();
                let text = if !filter.query.is_empty() {
                    ui::t!(cx, library.explorerTree.emptySearch)
                } else if !filter.tags.is_empty() {
                    ui::t!(cx, library.explorerTree.emptyFilter)
                } else {
                    ui::t!(cx, library.explorerTree.emptyDefault)
                };
                let empty = ui::named(
                    message(th, text.clone()),
                    Role::Status,
                    "sidebar-empty",
                    text,
                );
                if self.tree.rows().is_empty() {
                    return empty.into_any_element();
                }
                // Under the templates placeholder.
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .h(px(ROW_HEIGHT + 2.))
                            .child(self.list(th, window, cx)),
                    )
                    .child(empty)
                    .into_any_element()
            }
            false => self.list(th, window, cx).into_any_element(),
        }
    }

    fn nothing_listed(&self) -> bool {
        let rows = self.tree.rows();
        rows.iter().all(|r| r.id.as_ref() == TEMPLATES_PLACEHOLDER)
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

    fn row_label(&self, row: &TreeRow, cx: &App) -> SharedString {
        match row.templates_root {
            true => ui::t!(cx, library.templates.title),
            false => row.name.clone().into(),
        }
    }

    fn glyph_color(row: &TreeRow, th: &Theme) -> gpui::Hsla {
        let p = &th.tokens.palette;
        match (row.templates_root, row.folder) {
            (true, _) => p.signal_ink,
            (false, true) => row.color.map_or(p.folder[0], ui::color_picker::srgb),
            (false, false) => p.muted,
        }
    }

    fn search_terms(&self) -> Vec<String> {
        let words = self.query.split_whitespace();
        words.map(str::to_lowercase).collect()
    }

    /// The field in place of the name being edited; Enter and Escape hand the keys back to the list.
    fn rename_field(
        &self,
        renaming: &Renaming,
        name: SharedString,
        th: &Theme,
        cx: &Context<Self>,
    ) -> Div {
        renaming
            .field("sidebar-rename", "sidebar-rename-text", name, th)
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
            OpenState::Loading(id) | OpenState::Failed(id, _) => Some(id.clone()),
            _ => workspace.current().map(str::to_owned),
        };
        let keyboard = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let tint = self.shows_selection(window, cx);
        let drop_on = self.drop_target().flatten().map(str::to_owned);
        let dragged = self.drag.as_ref().map(|d| d.origin.clone());
        let terms = self.search_terms();
        let range = range.start..range.end.min(self.tree.rows().len());
        range
            .map(|at| {
                let row = &self.tree.rows()[at];
                let state = RowState {
                    current: current.as_deref() == Some(&*row.id),
                    selected: self.tree.is_selected(&row.id),
                    tint: tint && self.tree.is_selected(&row.id),
                    cursor: self.tree.cursor() == Some(&*row.id),
                    ring: keyboard,
                    drop: drop_on.as_deref() == Some(&*row.id),
                    dragged: dragged.as_deref() == Some(&*row.id),
                };
                let name = self.row_label(row, cx);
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
        let label = match rename {
            Some(renaming) => self.rename_field(renaming, name.clone(), th, cx),
            None => marked_name(name.clone(), terms, th),
        }
        .flex_1()
        .min_w_0();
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
        let drag = (!renaming && !row.templates_root).then(|| dnd::DragRows { id: id.clone() });
        let me = cx.entity();
        let menu_id = id.clone();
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
        .when(state.tint, |d| d.bg(p.press))
        .when(state.current, |d| {
            d.bg(p.card)
                .shadow(th.tokens.shadows.card.iter().map(|s| s.to_gpui()).collect())
        })
        .when(state.drop, |d| {
            d.bg(p.accent.opacity(0.18)).border_color(p.signal_ink)
        })
        .when(state.dragged, |d| d.opacity(0.4))
        .when(!state.current && !state.tint && !state.drop, |d| {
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
        .child(icon(row.glyph, px(15.), Self::glyph_color(row, th)))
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
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                window.prevent_default();
                let target = menu::Target::Row(menu_id.clone());
                this.open_menu(target, Some(e.position), false, window, cx);
            }),
        )
        .on_click(cx.listener(move |this, e, window, cx| this.row_clicked(&id, e, window, cx)))
        .when_some(drag, |d, drag| {
            d.on_drag(drag, move |drag, offset, _, cx| {
                me.update(cx, |this, cx| this.begin_drag(&drag.id, offset, cx))
            })
        })
        .into_any_element()
    }
}

#[derive(Clone, Copy)]
struct RowState {
    current: bool,
    selected: bool,
    tint: bool,
    cursor: bool,
    ring: bool,
    drop: bool,
    dragged: bool,
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A release outside the tree ends the drag without telling anyone.
        if !cx.has_active_drag() {
            self.drag = None;
        }
        let th = Theme::get(cx);
        if self.page.shown {
            return self.render_page(&th, window, cx);
        }
        let p = &th.tokens.palette;
        let search = self.search_field(&th, window, cx);
        let header = self.header(&th, cx);
        let body = self.body(&th, window, cx);
        let ready = self.store.read(cx).state(cx) == LibraryState::Ready;
        let root = self.drop_target() == Some(None);
        let bounds = self.tree_bounds.clone();
        let body = div()
            .id("sidebar-explorer")
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(body)
            // Laid over the tree, so showing it moves nothing.
            .when(root, |d| {
                d.child(
                    div()
                        .absolute()
                        .size_full()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(p.signal_ink)
                        .bg(p.accent.opacity(0.08)),
                )
            })
            .on_drag_move::<dnd::DragRows>(cx.listener(
                |this, e: &gpui::DragMoveEvent<dnd::DragRows>, _, cx| {
                    this.drag_moved(e.event.position, cx)
                },
            ))
            .on_drop::<dnd::DragRows>(cx.listener(|this, _, _, cx| this.drop_rows(cx)))
            .when(ready, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                        window.prevent_default();
                        let at = Some(e.position);
                        this.open_menu(menu::Target::Empty, at, false, window, cx);
                    }),
                )
            });
        let tags = ready.then(|| self.tags_panel(&th, window, cx));
        // The header draws its own menu under its button.
        let menu = self
            .menu
            .as_ref()
            .is_some_and(|m| !matches!(m.target, menu::Target::Header))
            .then(|| self.menu_layer(&th, cx))
            .flatten();
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(th.tokens.fonts.ui.clone())
            .text_size(px(13.))
            .text_color(p.fg)
            .child(search)
            .child(header)
            .child(body)
            .children(tags)
            .children(menu)
            .child(self.dialogs.clone())
            .into_any_element()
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
    // A reused view leaves its nodes out of the accessibility tree, and a field's own changes don't redraw it.
    let view = if window.is_a11y_active() || sidebar.read(cx).typing(window, cx) {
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
