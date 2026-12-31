//! A window's panes, their tabs and the notes they show: opening, saving, merging what sync brings in, and closing.

mod notes;

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
};

use editor::{Editor, NoteView, PeerId};
use futures::{StreamExt, channel::mpsc};
use gpui::{
    App, AppContext, AppLifecyclePhase, Context, Entity, EventEmitter, Global, Task, Window,
    WindowId,
};
use myelin_core::{block::BlockId, doc::Document, repository::NodeKind};
use ui::Layout;

use notes::Note;

use crate::{
    panes::{Axis, PaneId, Panes, SplitId},
    store::LibraryStore,
    sync::{self, RepoEvent, RepositorySync, SharedRepository},
    tabs::{Listing, Tab, TabId, Tabs},
    thumbnails::{self, Thumbnails},
    writer::{SaveState, ThumbnailDue, Viewports, Why, load_document, parse_viewports},
};

const VIEWPORT_FILE: &str = "viewport-state.json";
const THUMBNAIL_DIR: &str = "thumbnails";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// The repository hasn't opened yet.
    NotReady,
    Missing,
    /// A folder, or a file type this app can't open yet.
    Unsupported(String),
    Corrupt(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum OpenState {
    /// No note: the home page shows.
    #[default]
    Closed,
    /// The note on screen, if any, stays until this one is read.
    Loading(String),
    Open(String),
    Failed(String, OpenError),
}

impl OpenState {
    fn id(&self) -> Option<&str> {
        match self {
            Self::Closed => None,
            Self::Loading(id) | Self::Open(id) | Self::Failed(id, _) => Some(id),
        }
    }
}

struct Pane {
    id: PaneId,
    editor: Entity<Editor>,
    tabs: Tabs,
    /// Of the active tab.
    state: OpenState,
    opening: Option<Task<()>>,
    /// To go to once the note being read is on screen.
    flag: Option<BlockId>,
    /// Another window stored the note being read, so what was read may be stale.
    reread: bool,
}

impl Pane {
    fn new(id: PaneId, editor: Entity<Editor>) -> Self {
        Self {
            id,
            editor,
            tabs: Tabs::default(),
            state: OpenState::Closed,
            opening: None,
            flag: None,
            reread: false,
        }
    }
}

pub struct Workspace {
    sync: Entity<RepositorySync>,
    store: Entity<LibraryStore>,
    thumbnails: Entity<Thumbnails>,
    window: WindowId,
    panes: Vec<Pane>,
    layout: Panes,
    focused: PaneId,
    /// A torn-off window goes with its last tab.
    closes_when_empty: bool,
    /// Its window is gone, so it only waits for its notes to be stored.
    retired: bool,
    notes: Vec<Note>,
    next_key: u64,
    viewports: Rc<RefCell<Viewports>>,
    viewport_path: Option<PathBuf>,
    viewport_timer: Option<Task<()>>,
    changes: mpsc::UnboundedSender<u64>,
    save_failing: bool,
    pump: Option<Task<()>>,
}

/// A note's storage now holds an unrelated document, which the open copy is never merged into.
struct Replaced(u64);

impl EventEmitter<Replaced> for Workspace {}

/// What this pane shows was asked for, so it should be on screen rather than whatever page is over it.
pub struct Opened(pub PaneId);

impl EventEmitter<Opened> for Workspace {}

/// Every window's. They are kept past their windows until their notes are stored.
#[derive(Default)]
struct Workspaces(Vec<Entity<Workspace>>);

impl Global for Workspaces {}

/// Needs `sync::init` first.
pub fn init(editor: &Entity<Editor>, window: &mut Window, cx: &mut App) -> Entity<Workspace> {
    let editor = editor.clone();
    let first = cx.default_global::<Workspaces>().0.first().cloned();
    let workspace = cx.new(|cx| Workspace::new(editor, first, window, cx));
    cx.global_mut::<Workspaces>().0.push(workspace.clone());
    let quitting = workspace.downgrade();
    cx.on_app_quit(move |cx| {
        quitting.update(cx, |w, cx| w.flush(true, cx)).ok();
        async {}
    })
    .detach();
    let closing = workspace.downgrade();
    window.on_window_should_close(cx, move |window, cx| {
        closing.update(cx, |w, cx| w.retire(window, cx)).ok();
        true
    });
    workspace
}

/// Every pane's, in every window.
pub fn editors(cx: &App) -> Vec<Entity<Editor>> {
    let all = cx.try_global::<Workspaces>().into_iter().flat_map(|w| &w.0);
    all.flat_map(|w| w.read(cx).panes.iter().map(|p| p.editor.clone()))
        .collect()
}

/// Queues a save of every note with unsaved edits, in every window.
pub fn save_open_notes(cx: &mut App) {
    let all = cx.try_global::<Workspaces>().map(|w| w.0.clone());
    for workspace in all.unwrap_or_default() {
        workspace.update(cx, |w, cx| w.capture_all(Why::Leave, cx));
    }
}

/// `None` in a window without a library, such as a settings test.
pub fn of(window: WindowId, cx: &App) -> Option<Entity<Workspace>> {
    let all = &cx.try_global::<Workspaces>()?.0;
    all.iter().find(|w| w.read(cx).window == window).cloned()
}

impl Workspace {
    /// Shares the library, the thumbnails and the viewports with `first`, an open window's.
    fn new(
        editor: Entity<Editor>,
        first: Option<Entity<Self>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sync = sync::global(cx);
        let data = platform_adapter::app_data_dir();
        let shared = first.map(|w| {
            let w = w.read(cx);
            (w.thumbnails.clone(), w.store.clone(), w.viewports.clone())
        });
        let load_viewports = shared.is_none();
        let (thumbnails, store, viewports) = shared.unwrap_or_else(|| {
            let thumbnails = thumbnails::init(data.as_ref().map(|d| d.join(THUMBNAIL_DIR)), cx);
            let store = cx.new(|cx| LibraryStore::new(sync.clone(), thumbnails.clone(), cx));
            (thumbnails, store, Rc::default())
        });
        cx.subscribe_in(&sync, window, Self::on_repository).detach();
        cx.subscribe_in(&cx.entity(), window, Self::on_replaced)
            .detach();
        cx.observe_in(&store, window, |this, _, window, cx| {
            this.check_visible(window, cx)
        })
        .detach();

        let (changes, mut changed) = mpsc::unbounded::<u64>();
        cx.spawn(async move |this, cx| {
            while let Some(key) = changed.next().await {
                if this.update(cx, |this, cx| this.edited(key, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        // A backgrounded mobile app may be killed without further notice.
        let mut phases = platform_adapter::lifecycle::subscribe();
        cx.spawn(async move |this, cx| {
            while let Some(phase) = phases.next().await {
                if phase == AppLifecyclePhase::Background
                    && this.update(cx, |this, cx| this.flush(false, cx)).is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let viewport_path = data.map(|d| d.join(VIEWPORT_FILE));
        if let Some(path) = viewport_path.clone().filter(|_| load_viewports) {
            let read = sync.read(cx).run(cx, move || {
                std::fs::read(path)
                    .map(|bytes| parse_viewports(&bytes))
                    .unwrap_or_default()
            });
            cx.spawn(async move |this, cx| {
                let Ok(stored) = read.await else { return };
                this.update(cx, |this, _| {
                    let mut viewports = this.viewports.borrow_mut();
                    for (id, viewport) in stored {
                        viewports.entry(id).or_insert(viewport);
                    }
                })
                .ok();
            })
            .detach();
        }

        let layout = Panes::default();
        let focused = layout.top_left();
        Self {
            panes: vec![Pane::new(focused, editor)],
            layout,
            focused,
            sync,
            store,
            thumbnails,
            window: window.window_handle().window_id(),
            closes_when_empty: false,
            retired: false,
            notes: Vec::new(),
            next_key: 0,
            viewports,
            viewport_path,
            viewport_timer: None,
            changes,
            save_failing: false,
            pump: None,
        }
    }

    pub fn panes(&self) -> &Panes {
        &self.layout
    }

    pub fn focused(&self) -> PaneId {
        self.focused
    }

    fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    /// For a pane known to be there.
    fn pane_mut(&mut self, id: PaneId) -> &mut Pane {
        let found = self.panes.iter_mut().find(|p| p.id == id);
        found.expect("a pane of this window")
    }

    fn focused_pane(&self) -> &Pane {
        self.pane(self.focused).expect("a focused pane")
    }

    /// The focused pane's, as are `state`, `tabs` and `current`.
    pub fn editor(&self) -> &Entity<Editor> {
        &self.focused_pane().editor
    }

    pub fn editor_of(&self, pane: PaneId) -> Option<&Entity<Editor>> {
        self.pane(pane).map(|p| &p.editor)
    }

    pub fn library_store(&self) -> &Entity<LibraryStore> {
        &self.store
    }

    pub fn state(&self) -> &OpenState {
        &self.focused_pane().state
    }

    pub fn state_of(&self, pane: PaneId) -> Option<&OpenState> {
        self.pane(pane).map(|p| &p.state)
    }

    pub fn tabs(&self) -> &Tabs {
        &self.focused_pane().tabs
    }

    pub fn tabs_of(&self, pane: PaneId) -> Option<&Tabs> {
        self.pane(pane).map(|p| &p.tabs)
    }

    pub fn close_when_empty(&mut self) {
        self.closes_when_empty = true;
    }

    /// The id of the note on screen.
    pub fn current(&self) -> Option<&str> {
        self.current_of(self.focused)
    }

    pub fn current_of(&self, pane: PaneId) -> Option<&str> {
        let note = self.notes.iter().find(|n| n.pane == Some(pane));
        note.map(|n| n.id.as_str())
    }

    fn holding(&self, key: TabId) -> Option<PaneId> {
        let pane = self.panes.iter().find(|p| p.tabs.index(key).is_some());
        pane.map(|p| p.id)
    }

    pub fn focus_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        if self.focused != pane && self.pane(pane).is_some() {
            self.focused = pane;
            cx.notify();
        }
    }

    pub fn resize_split(&mut self, split: SplitId, at: f32, cx: &mut Context<Self>) {
        if self.layout.resize(split, at) {
            cx.notify();
        }
    }

    /// Shows a file of the current repository in its tab, or in a new one in the focused pane. A later call cancels one still loading.
    pub fn open_note(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = match self.listing(id, cx) {
            Listing::Shown(title) => Some(title),
            _ => None,
        };
        let has = |p: &&Pane| p.tabs.list().iter().any(|t| t.id == id);
        let pane = self.panes.iter().find(has).map_or(self.focused, |p| p.id);
        self.focused = pane;
        self.pane_mut(pane).flag = None;
        // A phone has no strip to switch with.
        let single = Layout::get(cx).phone();
        for tab in self.pane_mut(pane).tabs.open(id, title, single) {
            self.release(&tab.id, cx);
        }
        self.load(pane, id, window, cx);
        cx.emit(Opened(pane));
    }

    /// As `open_note`, then goes to one of the note's flags.
    pub fn open_flag(
        &mut self,
        id: &str,
        flag: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_note(id, window, cx);
        let pane = self.focused;
        self.pane_mut(pane).flag = Some(flag);
        self.go_to_flag(pane, cx);
    }

    fn go_to_flag(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        let p = self.pane_mut(pane);
        if !matches!(p.state, OpenState::Open(_)) {
            return;
        }
        let flag = p.flag.take();
        let note = self.notes.iter().find(|n| n.pane == Some(pane));
        if let (Some(flag), Some(note)) = (flag, note) {
            note.view.focus_flag(flag, cx);
        }
    }

    pub fn activate_tab(&mut self, key: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.holding(key) else {
            return;
        };
        self.focused = pane;
        self.pane_mut(pane).tabs.activate(key);
        self.show_active(pane, window, cx);
        cx.emit(Opened(pane));
    }

    pub fn close_tab(&mut self, key: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.holding(key) else {
            return;
        };
        let Some(tab) = self.pane_mut(pane).tabs.close(key) else {
            return;
        };
        self.release(&tab.id, cx);
        self.settle(&[pane], None, window, cx);
        // The last pane stays, on its home page.
        if self.tabs_of(pane).is_some_and(|t| t.list().is_empty()) {
            cx.emit(Opened(pane));
            self.close_if_empty(window, cx);
        }
        cx.notify();
    }

    /// Moves a tab to the gap before the one now at `slot` in `to`, which may be its own pane.
    pub fn move_tab(
        &mut self,
        key: TabId,
        to: PaneId,
        slot: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.holding(key) else {
            return;
        };
        if self.pane(to).is_none() {
            return;
        }
        if from != to {
            return self.transfer(key, to, slot, false, window, cx);
        }
        if self.pane_mut(from).tabs.reorder(key, slot) {
            cx.notify();
        }
    }

    /// Puts a tab in a new pane beside `target`. Splitting off a pane's only tab from itself leaves it empty.
    pub fn split_with_tab(
        &mut self,
        target: PaneId,
        axis: Axis,
        key: TabId,
        before: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.holding(key) else {
            return;
        };
        let Some(new) = self.layout.split(target, axis, before) else {
            return;
        };
        let source = self.pane_mut(from).editor.clone();
        let editor = cx.new(|cx| Editor::new(window, cx));
        source.update(cx, |source, cx| {
            editor.update(cx, |e, cx| e.take_preferences(source, cx))
        });
        sync::bind_swatches(&editor, cx);
        self.panes.push(Pane::new(new, editor));
        self.transfer(key, new, 0, from == target, window, cx);
    }

    fn transfer(
        &mut self,
        key: TabId,
        to: PaneId,
        slot: usize,
        // Whether the source stays even if this empties it.
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.holding(key) else {
            return;
        };
        let Some(tab) = self.pane_mut(from).tabs.close(key) else {
            return;
        };
        self.pane_mut(to).tabs.insert(tab, slot);
        self.focused = to;
        self.settle(&[to, from], keep.then_some(from), window, cx);
        cx.emit(Opened(to));
        cx.notify();
    }

    /// Puts panes whose tabs changed on screen as their tabs now are: an emptied one goes, unless it is `keep` or the last,
    /// and the rest show their active tab. A pane a note moved to is listed first, since showing another drops notes
    /// that are off screen.
    fn settle(
        &mut self,
        changed: &[PaneId],
        keep: Option<PaneId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // First, so that a note which moved is never on screen twice.
        for &pane in changed {
            let emptied = self.tabs_of(pane).is_some_and(|t| t.list().is_empty());
            if emptied && keep != Some(pane) && self.panes.len() > 1 {
                self.remove_pane(pane, cx);
            } else if self.shows_moved(pane) {
                self.blank(pane, window, cx);
            }
        }
        for &pane in changed {
            let Some(p) = self.pane(pane) else { continue };
            if p.state.id() != p.tabs.active().map(|t| t.id.as_str()) {
                self.show_active(pane, window, cx);
            }
        }
        self.prune(cx);
    }

    /// Whether the note on screen has its tab in another pane.
    fn shows_moved(&self, pane: PaneId) -> bool {
        let Some(id) = self.current_of(pane) else {
            return false;
        };
        let mut others = self.panes.iter().filter(|p| p.id != pane);
        others.any(|p| p.tabs.list().iter().any(|t| t.id == id))
    }

    /// Takes a pane away, unless it is the last.
    fn remove_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        let Some(at) = self.panes.iter().position(|p| p.id == pane) else {
            return;
        };
        if !self.layout.remove(pane) {
            return;
        }
        self.leave(pane, cx);
        let gone = self.panes.remove(at);
        gone.editor.update(cx, |e, cx| e.hide(cx));
        if self.focused == pane {
            self.focused = self.layout.top_left();
        }
        self.pane_mut(self.focused).tabs.inherit(gone.tabs);
        cx.notify();
    }

    /// Shows the home page, leaving the tabs open.
    pub fn show_home(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane(pane).is_none() {
            return;
        }
        self.focused = pane;
        self.pane_mut(pane).tabs.show_home();
        self.show_active(pane, window, cx);
        cx.emit(Opened(pane));
    }

    fn show_active(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        self.pane_mut(pane).flag = None;
        if let Some(id) = self.pane_mut(pane).tabs.active().map(|t| t.id.clone()) {
            return self.load(pane, &id, window, cx);
        }
        self.close(pane, window, cx);
        let p = self.pane_mut(pane);
        (p.opening, p.state) = (None, OpenState::Closed);
        cx.notify();
    }

    fn close_if_empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let empty = matches!(&self.panes[..], [only] if only.tabs.list().is_empty());
        if self.closes_when_empty && empty {
            self.retire(window, cx);
            window.remove_window();
        }
    }

    /// What only an open tab keeps going: a recording.
    fn release(&mut self, id: &str, cx: &mut Context<Self>) {
        let notes = self.notes.iter().filter(|n| n.id == id);
        let recording: Vec<_> = notes
            .filter(|n| n.view.recording(cx))
            .map(|n| (n.key, n.view.clone()))
            .collect();
        for (key, view) in recording {
            view.stop_recording(cx);
            self.capture(key, Why::Leave, cx);
        }
        self.prune(cx);
    }

    fn listing(&self, id: &str, cx: &App) -> Listing {
        let Some(library) = self.store.read(cx).library() else {
            return Listing::Absent;
        };
        match library.slot(id).and_then(|slot| library.handles(slot)) {
            Some((_, name)) => Listing::Shown(name.to_string()),
            None if library.contains(id) => Listing::Hidden,
            None => Listing::Absent,
        }
    }

    fn load(&mut self, pane: PaneId, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let p = self.pane_mut(pane);
        (p.opening, p.reread) = (None, false);
        if self.current_of(pane) == Some(id) {
            self.pane_mut(pane).state = OpenState::Open(id.to_owned());
            return cx.notify();
        }
        let Some(repository) = self.sync.read(cx).repository().cloned() else {
            return self.fail(pane, id, OpenError::NotReady, window, cx);
        };
        // Still recording or saving: that copy is the note.
        if let Some(i) = self
            .notes
            .iter()
            .position(|n| n.id == id && Arc::ptr_eq(&n.repository, &repository))
        {
            self.leave(pane, cx);
            self.notes[i].pane = Some(pane);
            self.show(pane, self.notes[i].view.clone(), window, cx);
            self.pane_mut(pane).state = OpenState::Open(id.to_owned());
            self.prune(cx);
            return cx.notify();
        }
        if matches!(self.listing(id, cx), Listing::Hidden) {
            return self.fail(pane, id, OpenError::Missing, window, cx);
        }
        self.pane_mut(pane).state = OpenState::Loading(id.to_owned());
        cx.notify();
        let (node, reading) = (id.to_owned(), repository.clone());
        let read = self.sync.read(cx).run(cx, move || {
            let mut repo = reading.lock().unwrap();
            repo.recover()
                .map_err(|e| OpenError::Corrupt(e.to_string()))?;
            let found = repo.get(&node).ok_or(OpenError::Missing)?;
            let file_type = found.file_type.as_deref();
            if found.kind == NodeKind::Folder || file_type.is_some_and(|t| t != "myelin") {
                return Err(OpenError::Unsupported(
                    file_type.unwrap_or("folder").to_owned(),
                ));
            }
            repo.read_document(&node, &Default::default())
                .map_err(|e| match e.kind() {
                    std::io::ErrorKind::NotFound => OpenError::Missing,
                    _ => OpenError::Corrupt(e.to_string()),
                })
        });
        let peer = cx.try_global::<PeerId>().map(|p| p.0.clone());
        let id = id.to_owned();
        self.pane_mut(pane).opening = Some(cx.spawn_in(window, async move |this, cx| {
            let Ok(read) = read.await else { return };
            let loaded = match read {
                Ok((bytes, media)) => cx
                    .background_spawn(
                        async move { load_document(&bytes, media, peer.as_deref()) },
                    )
                    .await
                    .map_err(OpenError::Corrupt),
                Err(e) => Err(e),
            };
            this.update_in(cx, |this, window, cx| match loaded {
                Ok(doc) => this.show_loaded(pane, id, repository, doc, window, cx),
                Err(e) => this.fail(pane, &id, e, window, cx),
            })
            .ok();
        }));
    }

    fn show_loaded(
        &mut self,
        pane: PaneId,
        id: String,
        repository: SharedRepository,
        doc: Document,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(self.listing(&id, cx), Listing::Hidden) {
            return self.fail(pane, &id, OpenError::Missing, window, cx);
        }
        self.leave(pane, cx);
        let key = self.next_key;
        self.next_key += 1;
        let save = SaveState::new(&doc);
        let empty = doc
            .layers()
            .iter()
            .all(|l| l.strokes() == 0 && doc.blocks(l.id).is_empty());
        let (flag, changes) = (save.flag(), self.changes.clone());
        let view = self
            .pane_mut(pane)
            .editor
            .clone()
            .update(cx, |e, cx| e.new_view(Some(doc), window, cx));
        view.edit_document(cx, |doc| {
            doc.watch_local(move || {
                flag.store(true, Ordering::SeqCst);
                let _ = changes.unbounded_send(key);
            })
        });
        let viewport = self.viewports.borrow().get(&id).copied();
        if let Some(v) = viewport {
            view.set_camera(v.zoom, [v.offset.x, v.offset.y], cx);
        }
        self.show(pane, view.clone(), window, cx);
        let observe = view.observe(cx, move |this, cx| this.viewed(key, cx));
        self.notes.push(Note {
            key,
            id: id.clone(),
            pane: Some(pane),
            repository,
            camera: view.camera(cx),
            view,
            save,
            edited: None,
            timer: None,
            thumbnail: ThumbnailDue::default(),
            thumbnail_timer: None,
            held: Vec::new(),
            _observe: observe,
        });
        if !empty {
            self.check_thumbnail(key, &id, cx);
        }
        self.pane_mut(pane).state = OpenState::Open(id);
        self.go_to_flag(pane, cx);
        self.prune(cx);
        if std::mem::take(&mut self.pane_mut(pane).reread) {
            self.merge(key, cx);
        }
        cx.notify();
    }

    fn show(
        &mut self,
        pane: PaneId,
        view: NoteView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Only the focused pane's canvas may take the keys.
        let keys = (pane != self.focused).then(|| window.focused(cx));
        self.pane_mut(pane).editor.clone().update(cx, |e, cx| {
            e.show(view, window, cx);
        });
        match keys {
            Some(Some(keys)) => window.focus(&keys, cx),
            Some(None) => window.blur(cx),
            None => {}
        }
    }

    /// Takes the pane's note off the screen, saving; the caller shows something else.
    fn leave(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        let Some(i) = self.notes.iter().position(|n| n.pane == Some(pane)) else {
            return;
        };
        self.notes[i].pane = None;
        let key = self.notes[i].key;
        let view = self.notes[i].view.clone();
        view.end_editing(cx);
        self.apply_held(key, cx);
        self.record_camera(key, cx);
        // Unsaved edits may not have reached `edited` yet.
        let unsaved = self.notes[i].save.dirty();
        self.notes[i].thumbnail_timer = None;
        if self.notes[i].thumbnail.take() || unsaved {
            self.draw_thumbnail(i, true, cx);
        }
        self.capture(key, Why::Leave, cx);
        if view.recording(cx) {
            self.pump_recordings(cx);
        }
    }

    /// Leaves the note on screen for a blank canvas, which nothing shows or saves.
    fn blank(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.current_of(pane).is_none() {
            return false;
        }
        self.leave(pane, cx);
        let editor = self.pane_mut(pane).editor.clone();
        let scratch = editor.update(cx, |e, cx| e.new_view(None, window, cx));
        self.show(pane, scratch, window, cx);
        true
    }

    fn close(&mut self, pane: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        if self.blank(pane, window, cx) {
            self.prune(cx);
        }
    }

    fn fail(
        &mut self,
        pane: PaneId,
        id: &str,
        error: OpenError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close(pane, window, cx);
        self.pane_mut(pane).state = OpenState::Failed(id.to_owned(), error);
        cx.notify();
    }

    /// Drops the documents nothing needs: off screen, stored and not recording.
    fn prune(&mut self, cx: &mut Context<Self>) {
        let mut i = 0;
        while i < self.notes.len() {
            let n = &self.notes[i];
            if n.pane.is_some() || n.save.unstored() || n.view.recording(cx) {
                i += 1;
                continue;
            }
            let note = self.notes.remove(i);
            self.discard(note.view, cx);
        }
        if self.retired && self.notes.is_empty() {
            let me = cx.entity_id();
            cx.defer(move |cx| {
                let all = &mut cx.global_mut::<Workspaces>().0;
                // The last one stays for the quit hook, which also commits deletes.
                if all.len() > 1 {
                    all.retain(|w| w.entity_id() != me);
                }
            });
        }
    }

    /// Lets go of everything the window showed, which is about to close.
    fn retire(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for pane in self.layout.ids() {
            for tab in self.pane_mut(pane).tabs.list().to_vec() {
                self.release(&tab.id, cx);
            }
            self.pane_mut(pane).tabs.clear();
            self.show_active(pane, window, cx);
        }
        self.viewport_timer = None;
        self.write_viewports(cx);
        self.retired = true;
        self.prune(cx);
    }

    /// Tells the other windows that a note they may show too has changed: they share its file, not its document.
    fn stored(&self, id: &str, cx: &mut Context<Self>) {
        let all = cx.global::<Workspaces>().0.iter();
        let others: Vec<_> = all.filter(|w| **w != cx.entity()).cloned().collect();
        for other in others {
            other.update(cx, |w, cx| {
                for pane in &mut w.panes {
                    pane.reread |= pane.state == OpenState::Loading(id.to_owned());
                }
                let notes = w.notes.iter().filter(|n| n.id == id);
                for key in notes.map(|n| n.key).collect::<Vec<_>>() {
                    w.merge(key, cx);
                }
            });
        }
    }

    fn on_repository(
        &mut self,
        _: &Entity<RepositorySync>,
        event: &RepoEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RepoEvent::Changed(delta) => {
                if delta.content.is_empty() {
                    return;
                }
                let Some(repository) = self.sync.read(cx).repository().cloned() else {
                    return;
                };
                let keys: Vec<u64> = self
                    .notes
                    .iter()
                    .filter(|n| {
                        Arc::ptr_eq(&n.repository, &repository) && delta.content.contains(&n.id)
                    })
                    .map(|n| n.key)
                    .collect();
                for key in keys {
                    self.merge(key, cx);
                }
                // What is being read may already be stale.
                let stale: Vec<_> = self
                    .panes
                    .iter()
                    .filter_map(|p| match &p.state {
                        OpenState::Loading(id) if delta.content.contains(id) => {
                            Some((p.id, id.clone()))
                        }
                        _ => None,
                    })
                    .collect();
                for (pane, id) in stale {
                    self.load(pane, &id, window, cx);
                }
            }
            RepoEvent::Switched => {
                for note in &self.notes {
                    if note.view.recording(cx) {
                        note.view.stop_recording(cx);
                    }
                }
                for pane in self.layout.ids() {
                    if pane != self.focused {
                        self.remove_pane(pane, cx);
                    }
                }
                self.pane_mut(self.focused).tabs.clear();
                self.show_active(self.focused, window, cx);
                self.capture_all(Why::Leave, cx);
                self.prune(cx);
                self.close_if_empty(window, cx);
            }
            RepoEvent::Opened { .. } => {}
        }
    }

    fn on_replaced(
        &mut self,
        _: &Entity<Self>,
        &Replaced(key): &Replaced,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.index(key) else { return };
        let view = self.notes[i].view.clone();
        if view.recording(cx) {
            view.stop_recording(cx);
        }
        view.end_editing(cx);
        // Unsaved edits are stored first, as a note of their own; `saved` then asks again.
        if self.notes[i].save.unstored() {
            return self.capture(key, Why::Timer, cx);
        }
        if let Some(pane) = self.notes[i].pane {
            let id = self.notes[i].id.clone();
            let opening_another = matches!(self.state_of(pane), Some(OpenState::Loading(_)));
            self.close(pane, window, cx);
            if !opening_another {
                self.load(pane, &id, window, cx);
            }
        } else {
            let note = self.notes.remove(i);
            self.discard(note.view, cx);
        }
    }

    /// Closes what a delete took away, and reopens it if the delete is undone.
    fn check_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).library().is_none() {
            return;
        }
        let (mut gone, mut renamed, mut changed) = (Vec::new(), false, Vec::new());
        for i in 0..self.panes.len() {
            let mut tabs = std::mem::take(&mut self.panes[i].tabs);
            let was = tabs.active().map(|t| t.key);
            let (taken, any) = tabs.follow(|id| self.listing(id, cx));
            if !taken.is_empty() || tabs.active().map(|t| t.key) != was {
                changed.push(self.panes[i].id);
            }
            self.panes[i].tabs = tabs;
            gone.extend(taken);
            renamed |= any;
        }
        for Tab { id, .. } in &gone {
            self.release(id, cx);
        }
        self.settle(&changed, None, window, cx);
        if !gone.is_empty() {
            self.close_if_empty(window, cx);
        }
        if renamed {
            cx.notify();
        }
    }

    /// Stores everything now, on this thread: for quitting, and for a mobile app going to the background.
    pub fn flush(&mut self, quitting: bool, cx: &mut Context<Self>) {
        let keys: Vec<u64> = self.notes.iter().map(|n| n.key).collect();
        for key in keys {
            let Some(i) = self.index(key) else { continue };
            let view = self.notes[i].view.clone();
            if quitting {
                if view.recording(cx) {
                    view.stop_recording(cx);
                }
                view.end_editing(cx);
            }
            self.record_camera(key, cx);
            let why = if quitting { Why::Quit } else { Why::Leave };
            self.capture(key, why, cx);
        }
        self.viewport_timer = None;
        self.write_viewports(cx);
        self.store.update(cx, |s, cx| s.commit_deletes(cx));
        self.sync.read(cx).drain();
    }
}
