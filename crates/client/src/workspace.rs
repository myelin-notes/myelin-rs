//! One pane's tabs and the note it shows: opening, saving, merging what sync brings in, and closing. Each window has one.

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use editor::{Editor, NoteView, PeerId};
use futures::{StreamExt, channel::mpsc};
use gpui::{
    App, AppContext, AppLifecyclePhase, Context, Entity, EventEmitter, Global, Subscription,
    Task, Window, WindowId,
};
use myelin_core::{
    doc::{Document, Relation},
    repository::{NodeKind, Snapshot, remote::oauth::now_ms, storage::write_atomic},
};
use ui::Layout;

use crate::{
    store::LibraryStore,
    sync::{self, RepoEvent, RepositorySync, SharedRepository},
    tabs::{Listing, Tab, TabId, Tabs},
    thumbnails::{self, Thumbnails},
    writer::{
        self, Next, Offset, SaveState, ThumbnailDue, Viewport, Viewports, Why, load_document,
        parse_viewports,
    },
};

/// The legacy app's autosave: this long after the last edit,
const DEBOUNCE: Duration = Duration::from_secs(1);
/// and at least this often while edits keep coming.
const MAX_WAIT: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(5);
const VIEWPORT_DELAY: Duration = Duration::from_millis(250);
const RECORDING_PUMP: Duration = Duration::from_secs(1);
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

/// A note whose document is in memory: the one on screen, or one still recording or saving.
struct Note {
    key: u64,
    id: String,
    repository: SharedRepository,
    view: NoteView,
    save: SaveState,
    /// The first and last edit not yet captured.
    edited: Option<(Instant, Instant)>,
    timer: Option<Task<()>>,
    thumbnail: ThumbnailDue,
    thumbnail_timer: Option<Task<()>>,
    /// Stored changes waiting for the open text box to close.
    held: Vec<Snapshot>,
    camera: (f32, [f32; 2]),
    _observe: Subscription,
}

pub struct Workspace {
    editor: Entity<Editor>,
    sync: Entity<RepositorySync>,
    store: Entity<LibraryStore>,
    thumbnails: Entity<Thumbnails>,
    window: WindowId,
    tabs: Tabs,
    /// A torn-off window goes with its last tab.
    closes_when_empty: bool,
    /// Its window is gone, so it only waits for its notes to be stored.
    retired: bool,
    /// Of the active tab.
    state: OpenState,
    /// The key of the note on screen.
    current: Option<u64>,
    notes: Vec<Note>,
    next_key: u64,
    opening: Option<Task<()>>,
    /// Another window stored the note being read, so what was read may be stale.
    reread: bool,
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

/// The user asked for a file, so it should be on screen rather than whatever page is over it.
pub struct Opened;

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

        Self {
            editor,
            sync,
            store,
            thumbnails,
            window: window.window_handle().window_id(),
            tabs: Tabs::default(),
            closes_when_empty: false,
            retired: false,
            state: OpenState::Closed,
            current: None,
            notes: Vec::new(),
            next_key: 0,
            opening: None,
            reread: false,
            viewports,
            viewport_path,
            viewport_timer: None,
            changes,
            save_failing: false,
            pump: None,
        }
    }

    pub fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    pub fn library_store(&self) -> &Entity<LibraryStore> {
        &self.store
    }

    pub fn state(&self) -> &OpenState {
        &self.state
    }

    pub fn tabs(&self) -> &Tabs {
        &self.tabs
    }

    pub fn close_when_empty(&mut self) {
        self.closes_when_empty = true;
    }

    /// The id of the note on screen.
    pub fn current(&self) -> Option<&str> {
        let key = self.current?;
        self.notes
            .iter()
            .find(|n| n.key == key)
            .map(|n| n.id.as_str())
    }

    fn index(&self, key: u64) -> Option<usize> {
        self.notes.iter().position(|n| n.key == key)
    }

    /// Shows a file of the current repository in its tab, or in a new one. A later call cancels one still loading.
    pub fn open_note(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = match self.listing(id, cx) {
            Listing::Shown(title) => Some(title),
            _ => None,
        };
        // A phone has no strip to switch with.
        for tab in self.tabs.open(id, title, Layout::get(cx).phone()) {
            self.release(&tab.id, cx);
        }
        self.load(id, window, cx);
        cx.emit(Opened);
    }

    pub fn activate_tab(&mut self, key: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.activate(key) {
            self.show_active(window, cx);
            cx.emit(Opened);
        }
    }

    pub fn close_tab(&mut self, key: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.tabs.active().map(|t| t.key);
        let Some(tab) = self.tabs.close(key) else {
            return;
        };
        self.release(&tab.id, cx);
        if active == Some(key) {
            self.show_active(window, cx);
        }
        self.close_if_empty(window, cx);
        cx.notify();
    }

    /// Moves a tab to the gap before the one now at `slot`.
    pub fn move_tab(&mut self, key: TabId, slot: usize, cx: &mut Context<Self>) {
        if self.tabs.reorder(key, slot) {
            cx.notify();
        }
    }

    /// Shows the home page, leaving the tabs open.
    pub fn show_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.show_home();
        self.show_active(window, cx);
    }

    fn show_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.active().map(|t| t.id.clone()) {
            return self.load(&id, window, cx);
        }
        self.opening = None;
        self.close(window, cx);
        self.state = OpenState::Closed;
        cx.notify();
    }

    fn close_if_empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closes_when_empty && self.tabs.list().is_empty() {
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

    fn load(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = None;
        self.reread = false;
        if self.current() == Some(id) {
            self.state = OpenState::Open(id.to_owned());
            return cx.notify();
        }
        let Some(repository) = self.sync.read(cx).repository().cloned() else {
            return self.fail(id, OpenError::NotReady, window, cx);
        };
        // Still recording or saving: that copy is the note.
        if let Some(note) = self
            .notes
            .iter()
            .find(|n| n.id == id && Arc::ptr_eq(&n.repository, &repository))
        {
            let (key, view) = (note.key, note.view.clone());
            self.leave(cx);
            self.show(view, window, cx);
            self.current = Some(key);
            self.state = OpenState::Open(id.to_owned());
            self.prune(cx);
            return cx.notify();
        }
        if self.hidden(id, cx) {
            return self.fail(id, OpenError::Missing, window, cx);
        }
        self.state = OpenState::Loading(id.to_owned());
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
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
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
                Ok(doc) => this.show_loaded(id, repository, doc, window, cx),
                Err(e) => this.fail(&id, e, window, cx),
            })
            .ok();
        }));
    }

    /// Whether a pending delete covers the node.
    fn hidden(&self, id: &str, cx: &App) -> bool {
        self.store
            .read(cx)
            .library()
            .is_some_and(|l| l.contains(id) && l.slot(id).is_none())
    }

    fn show_loaded(
        &mut self,
        id: String,
        repository: SharedRepository,
        doc: Document,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hidden(&id, cx) {
            return self.fail(&id, OpenError::Missing, window, cx);
        }
        self.leave(cx);
        let key = self.next_key;
        self.next_key += 1;
        let save = SaveState::new(&doc);
        let empty = doc
            .layers()
            .iter()
            .all(|l| l.strokes() == 0 && doc.blocks(l.id).is_empty());
        let (flag, changes) = (save.flag(), self.changes.clone());
        let view = self
            .editor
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
        self.show(view.clone(), window, cx);
        let observe = view.observe(cx, move |this, cx| this.viewed(key, cx));
        self.notes.push(Note {
            key,
            id: id.clone(),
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
        self.current = Some(key);
        if !empty {
            self.check_thumbnail(key, &id, cx);
        }
        self.state = OpenState::Open(id);
        self.prune(cx);
        if std::mem::take(&mut self.reread) {
            self.merge(key, cx);
        }
        cx.notify();
    }

    fn show(&mut self, view: NoteView, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| {
            e.show(view, window, cx);
        });
    }

    /// Takes the note on screen off it, saving; the caller shows something else.
    fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.current.take() else {
            return;
        };
        let Some(i) = self.index(key) else { return };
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
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.current.is_none() {
            return;
        }
        self.leave(cx);
        let scratch = self.editor.update(cx, |e, cx| e.new_view(None, window, cx));
        self.show(scratch, window, cx);
        self.prune(cx);
    }

    fn fail(
        &mut self,
        id: &str,
        error: OpenError,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close(window, cx);
        self.state = OpenState::Failed(id.to_owned(), error);
        cx.notify();
    }

    /// Drops the documents nothing needs: off screen, stored and not recording.
    fn prune(&mut self, cx: &mut Context<Self>) {
        let current = self.current;
        let mut i = 0;
        while i < self.notes.len() {
            let n = &self.notes[i];
            if Some(n.key) == current || n.save.unstored() || n.view.recording(cx) {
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
        for tab in self.tabs.list().to_vec() {
            self.release(&tab.id, cx);
        }
        self.tabs.clear();
        self.show_active(window, cx);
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
                w.reread |= w.state == OpenState::Loading(id.to_owned());
                let notes = w.notes.iter().filter(|n| n.id == id);
                for key in notes.map(|n| n.key).collect::<Vec<_>>() {
                    w.merge(key, cx);
                }
            });
        }
    }

    /// A large document takes a while to free, so not on the UI thread.
    fn discard(&mut self, view: NoteView, cx: &mut Context<Self>) {
        let doc = view.take_document(cx);
        cx.background_spawn(async move { drop(doc) }).detach();
    }

    /// Keeps recordings off screen moving into their documents until they stop.
    fn pump_recordings(&mut self, cx: &mut Context<Self>) {
        self.pump = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECORDING_PUMP).await;
                let more = this.update(cx, |this, cx| {
                    let mut recording = false;
                    for n in &this.notes {
                        if Some(n.key) != this.current && n.view.recording(cx) {
                            n.view.pump_audio(cx);
                            recording = true;
                        }
                    }
                    this.prune(cx);
                    recording
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn edited(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        let now = cx.background_executor().now();
        let note = &mut self.notes[i];
        note.edited.get_or_insert((now, now)).1 = now;
        if note.timer.is_none() {
            note.timer = Some(Self::autosave(key, cx));
        }
        if Some(key) == self.current {
            note.thumbnail.edited(now);
            if note.thumbnail_timer.is_none() {
                note.thumbnail_timer = Some(Self::thumbnail_timer(key, cx));
            }
        }
    }

    /// A note that was never given a thumbnail here, such as a synced one, gets one without being edited.
    fn check_thumbnail(&mut self, key: u64, id: &str, cx: &mut Context<Self>) {
        let Some(path) = self.thumbnails.read(cx).files().and_then(|f| f.path(id)) else {
            return;
        };
        let exists = cx.background_spawn(async move { path.exists() });
        cx.spawn(async move |this, cx| {
            if exists.await {
                return;
            }
            this.update(cx, |this, cx| {
                let Some(i) = this.index(key).filter(|_| this.current == Some(key)) else {
                    return;
                };
                let now = cx.background_executor().now();
                this.notes[i].thumbnail.missing(now);
                if this.notes[i].thumbnail_timer.is_none() {
                    this.notes[i].thumbnail_timer = Some(Self::thumbnail_timer(key, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    fn thumbnail_timer(key: u64, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Ok(Some(wait)) = this.update(cx, |this, cx| this.thumbnail_due(key, cx)) {
                cx.background_executor().timer(wait).await;
            }
        })
    }

    /// Draws the thumbnail if it is time, else says how long to wait.
    fn thumbnail_due(&mut self, key: u64, cx: &mut Context<Self>) -> Option<Duration> {
        let i = self.index(key)?;
        let now = cx.background_executor().now();
        let wait = self.notes[i].thumbnail.wait(now)?;
        if !wait.is_zero() {
            return Some(wait);
        }
        if self.notes[i].view.gesturing(cx) {
            self.notes[i].thumbnail.postpone(now);
        } else {
            self.notes[i].thumbnail.take();
            if self.draw_thumbnail(i, false, cx) {
                self.notes[i].thumbnail.incomplete(now);
            }
        }
        let wait = self.notes[i].thumbnail.wait(now);
        if wait.is_none() {
            self.notes[i].thumbnail_timer = None;
        }
        wait
    }

    /// Whether it lacked something that may yet load. Does nothing without a GPU.
    fn draw_thumbnail(&mut self, i: usize, leaving: bool, cx: &mut Context<Self>) -> bool {
        let note = &self.notes[i];
        let Some(shot) = note.view.thumbnail(leaving, cx) else {
            return false;
        };
        self.thumbnails
            .update(cx, |t, cx| t.store(&note.id, shot.pixels, cx));
        shot.incomplete
    }

    fn autosave(key: u64, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Ok(Some(wait)) = this.update(cx, |this, cx| this.save_due(key, cx)) {
                cx.background_executor().timer(wait).await;
            }
        })
    }

    /// Saves if it is time, else says how long to wait.
    fn save_due(&mut self, key: u64, cx: &mut Context<Self>) -> Option<Duration> {
        let i = self.index(key)?;
        let now = cx.background_executor().now();
        let (first, last) = self.notes[i].edited?;
        let due = (last + DEBOUNCE).min(first + MAX_WAIT);
        if now < due {
            return Some(due - now);
        }
        self.notes[i].timer = None;
        self.capture(key, Why::Timer, cx);
        None
    }

    fn capture(&mut self, key: u64, why: Why, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        let note = &mut self.notes[i];
        let Some(capture) = note.save.capture(note.view.document(cx), why) else {
            return;
        };
        note.edited = None;
        let id = note.save.kept().unwrap_or(&note.id).to_owned();
        let repository = note.repository.clone();
        let state = capture.lineage.state_vector();
        let done = self.sync.read(cx).write(cx, repository, move |r| {
            writer::save(r, &id, &capture, now_ms())
        });
        cx.spawn(async move |this, cx| {
            let Ok(result) = done.await else { return };
            this.update(cx, |this, cx| this.saved(key, state, result, cx))
                .ok();
        })
        .detach();
    }

    fn saved(
        &mut self,
        key: u64,
        state: Vec<u8>,
        result: std::io::Result<writer::Outcome>,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.index(key) else { return };
        let (outcome, error) = match result {
            Ok(outcome) => (Some(outcome), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let next = self.notes[i].save.finished(state, outcome);
        match next {
            Next::Done => {
                self.save_failing = false;
                self.stored(&self.notes[i].id, cx);
                // Edits made while it ran.
                if self.notes[i].save.dirty() && self.notes[i].timer.is_none() {
                    let now = cx.background_executor().now();
                    self.notes[i].edited.get_or_insert((now, now));
                    self.notes[i].timer = Some(Self::autosave(key, cx));
                }
            }
            Next::SaveNow => self.capture(key, Why::Timer, cx),
            Next::Replaced => cx.emit(Replaced(key)),
            Next::RetryLater | Next::Stuck => {
                if !std::mem::replace(&mut self.save_failing, true) {
                    let reason = error.unwrap_or_else(|| "incomplete history".into());
                    ui::toast_error(ui::t!(cx, library.noteSaveFailed, reason = reason), cx);
                }
                self.notes[i].timer = (next == Next::RetryLater).then(|| {
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(RETRY).await;
                        this.update(cx, |this, cx| {
                            if let Some(i) = this.index(key) {
                                this.notes[i].timer = None;
                                this.capture(key, Why::Timer, cx);
                            }
                        })
                        .ok();
                    })
                });
            }
            // Deleted: nothing to keep. Closing it, if it is on screen, is `check_visible`'s.
            Next::Gone => {
                if Some(key) != self.current {
                    let note = self.notes.remove(i);
                    self.discard(note.view, cx);
                }
            }
        }
        self.prune(cx);
    }

    fn viewed(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        if Some(key) != self.current {
            return;
        }
        self.record_camera(key, cx);
        if !self.notes[i].held.is_empty() && !self.notes[i].view.typing_in_box(cx) {
            self.apply_held(key, cx);
        }
    }

    fn record_camera(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        let camera = self.notes[i].view.camera(cx);
        if camera == self.notes[i].camera {
            return;
        }
        self.notes[i].camera = camera;
        let (zoom, [x, y]) = camera;
        let viewport = Viewport {
            zoom,
            offset: Offset { x, y },
        };
        self.viewports
            .borrow_mut()
            .insert(self.notes[i].id.clone(), viewport);
        self.viewport_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(VIEWPORT_DELAY).await;
            this.update(cx, |this, cx| this.write_viewports(cx)).ok();
        }));
    }

    fn write_viewports(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.viewport_path.clone() else {
            return;
        };
        let viewports = self.viewports.borrow().clone();
        drop(self.sync.read(cx).run(cx, move || {
            let written = serde_json::to_vec(&viewports)
                .map_err(std::io::Error::other)
                .and_then(|bytes| write_atomic(&path, &bytes));
            if let Err(e) = written {
                log::warn!("viewports were not saved: {e}");
            }
        }));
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
                if let OpenState::Loading(id) = &self.state
                    && delta.content.contains(id)
                {
                    let id = id.clone();
                    self.load(&id, window, cx);
                }
            }
            RepoEvent::Switched => {
                for note in &self.notes {
                    if note.view.recording(cx) {
                        note.view.stop_recording(cx);
                    }
                }
                self.tabs.clear();
                self.show_active(window, cx);
                let keys: Vec<u64> = self.notes.iter().map(|n| n.key).collect();
                for key in keys {
                    self.capture(key, Why::Leave, cx);
                }
                self.prune(cx);
                self.close_if_empty(window, cx);
            }
            RepoEvent::Opened { .. } => {}
        }
    }

    /// Brings stored changes into a document that is in memory.
    fn merge(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        let note = &self.notes[i];
        let (id, repository) = (note.id.clone(), note.repository.clone());
        let have = note.save.media().clone();
        let lineage = note.view.document(cx).lineage();
        let read = self.sync.read(cx).run(cx, move || {
            repository.lock().unwrap().read_document(&id, &have)
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok((bytes, media))) = read.await else {
                return;
            };
            // Only what is missing, so the UI thread has little to apply. `None` when replaced.
            let diff = cx
                .background_spawn(async move {
                    let stored = Document::load(&bytes)?.lineage();
                    (stored.relation(&lineage) == Relation::Same)
                        .then(|| Document::diff_snapshot(&bytes, &lineage.state_vector()))
                        .transpose()
                })
                .await;
            match diff {
                Ok(None) => {
                    this.update(cx, |_, cx| cx.emit(Replaced(key))).ok();
                }
                Ok(Some(diff)) => {
                    this.update(cx, |this, cx| {
                        if let Some(i) = this.index(key) {
                            this.notes[i].held.push((diff, media));
                            let view = &this.notes[i].view;
                            if Some(key) != this.current || !view.typing_in_box(cx) {
                                this.apply_held(key, cx);
                            }
                        }
                    })
                    .ok();
                }
                Err(e) => log::warn!("a synced change could not be read: {e}"),
            }
        })
        .detach();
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
        if Some(key) == self.current {
            let id = self.notes[i].id.clone();
            let opening_another = matches!(self.state, OpenState::Loading(_));
            self.close(window, cx);
            if !opening_another {
                self.load(&id, window, cx);
            }
        } else {
            let note = self.notes.remove(i);
            self.discard(note.view, cx);
        }
    }

    fn apply_held(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        let note = &mut self.notes[i];
        for (diff, media) in std::mem::take(&mut note.held) {
            match note.view.apply_remote(&diff, media, cx) {
                Ok(media) => note.save.merged(note.view.document(cx), media),
                Err(e) => log::warn!("a synced change could not be merged: {e}"),
            }
        }
    }

    /// Closes what a delete took away, and reopens it if the delete is undone.
    fn check_visible(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).library().is_none() {
            return;
        }
        let mut tabs = std::mem::take(&mut self.tabs);
        let was = tabs.active().map(|t| t.key);
        let (gone, changed) = tabs.follow(|id| self.listing(id, cx));
        self.tabs = tabs;
        for Tab { id, .. } in &gone {
            self.release(id, cx);
        }
        if self.tabs.active().map(|t| t.key) != was {
            self.show_active(window, cx);
        }
        if !gone.is_empty() {
            self.close_if_empty(window, cx);
        }
        if changed {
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
