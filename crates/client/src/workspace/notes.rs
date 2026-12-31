//! The notes a workspace holds in memory, on screen or off: saving, merging, thumbnails and viewports.

use std::time::{Duration, Instant};

use editor::NoteView;
use gpui::{AppContext as _, Context, Subscription, Task};
use myelin_core::{
    doc::{Document, Relation},
    repository::{Snapshot, remote::oauth::now_ms, storage::write_atomic},
};

use super::{OpenState, Replaced, Workspace, Workspaces};
use crate::{
    panes::PaneId,
    sync::SharedRepository,
    writer::{self, Next, Offset, SaveState, ThumbnailDue, Viewport, Why},
};

/// The legacy app's autosave: this long after the last edit,
const DEBOUNCE: Duration = Duration::from_secs(1);
/// and at least this often while edits keep coming.
const MAX_WAIT: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(5);
const VIEWPORT_DELAY: Duration = Duration::from_millis(250);
const RECORDING_PUMP: Duration = Duration::from_secs(1);

/// A note whose document is in memory: one on screen, or one still recording or saving.
pub(super) struct Note {
    pub(super) key: u64,
    pub(super) id: String,
    /// The pane it is on screen in.
    pub(super) pane: Option<PaneId>,
    pub(super) repository: SharedRepository,
    pub(super) view: NoteView,
    pub(super) save: SaveState,
    /// The first and last edit not yet captured.
    pub(super) edited: Option<(Instant, Instant)>,
    pub(super) timer: Option<Task<()>>,
    pub(super) thumbnail: ThumbnailDue,
    pub(super) thumbnail_timer: Option<Task<()>>,
    /// Stored changes waiting for the open text box to close.
    pub(super) held: Vec<Snapshot>,
    pub(super) camera: (f32, [f32; 2]),
    pub(super) _observe: Subscription,
}

impl Workspace {
    pub(super) fn index(&self, key: u64) -> Option<usize> {
        self.notes.iter().position(|n| n.key == key)
    }

    pub(super) fn capture_all(&mut self, why: Why, cx: &mut Context<Self>) {
        let keys: Vec<u64> = self.notes.iter().map(|n| n.key).collect();
        for key in keys {
            self.capture(key, why, cx);
        }
    }

    pub(super) fn capture(&mut self, key: u64, why: Why, cx: &mut Context<Self>) {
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
                if self.notes[i].pane.is_none() {
                    let note = self.notes.remove(i);
                    self.discard(note.view, cx);
                }
            }
        }
        self.prune(cx);
    }

    /// Tells the other windows that a note they may show too has changed: they share its file, not its document.
    fn stored(&self, id: &str, cx: &mut Context<Self>) {
        let all = cx.global::<Workspaces>().0.iter();
        let others: Vec<_> = all.filter(|w| **w != cx.entity()).cloned().collect();
        for other in others {
            other.update(cx, |w, cx| {
                for pane in &mut w.panes {
                    pane.reread |= matches!(&pane.state, OpenState::Loading(of, _) if of == id);
                }
                let notes = w.notes.iter().filter(|n| n.id == id);
                for key in notes.map(|n| n.key).collect::<Vec<_>>() {
                    w.merge(key, cx);
                }
            });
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

    pub(super) fn edited(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        let now = cx.background_executor().now();
        let note = &mut self.notes[i];
        note.edited.get_or_insert((now, now)).1 = now;
        if note.timer.is_none() {
            note.timer = Some(Self::autosave(key, cx));
        }
        if note.pane.is_some() {
            note.thumbnail.edited(now);
            if note.thumbnail_timer.is_none() {
                note.thumbnail_timer = Some(Self::thumbnail_timer(key, cx));
            }
        }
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

    pub(super) fn viewed(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        if self.notes[i].pane.is_none() {
            return;
        }
        self.record_camera(key, cx);
        if !self.notes[i].held.is_empty() && !self.notes[i].view.typing_in_box(cx) {
            self.apply_held(key, cx);
        }
    }

    pub(super) fn record_camera(&mut self, key: u64, cx: &mut Context<Self>) {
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

    pub(super) fn write_viewports(&mut self, cx: &mut Context<Self>) {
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

    /// Brings stored changes into a document that is in memory.
    pub(super) fn merge(&mut self, key: u64, cx: &mut Context<Self>) {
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
                            let note = &this.notes[i];
                            if note.pane.is_none() || !note.view.typing_in_box(cx) {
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

    pub(super) fn apply_held(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(i) = self.index(key) else { return };
        let note = &mut self.notes[i];
        for (diff, media) in std::mem::take(&mut note.held) {
            match note.view.apply_remote(&diff, media, cx) {
                Ok(media) => note.save.merged(note.view.document(cx), media),
                Err(e) => log::warn!("a synced change could not be merged: {e}"),
            }
        }
    }

    /// A note that was never given a thumbnail here, such as a synced one, gets one without being edited.
    pub(super) fn check_thumbnail(&mut self, key: u64, id: &str, cx: &mut Context<Self>) {
        let Some(path) = self.thumbnails.read(cx).files().and_then(|f| f.path(id)) else {
            return;
        };
        let exists = cx.background_spawn(async move { path.exists() });
        cx.spawn(async move |this, cx| {
            if exists.await {
                return;
            }
            this.update(cx, |this, cx| {
                let Some(i) = this.index(key).filter(|&i| this.notes[i].pane.is_some()) else {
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
    pub(super) fn draw_thumbnail(
        &mut self,
        i: usize,
        leaving: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let note = &self.notes[i];
        let Some(shot) = note.view.thumbnail(leaving, cx) else {
            return false;
        };
        self.thumbnails
            .update(cx, |t, cx| t.store(&note.id, shot.pixels, cx));
        shot.incomplete
    }

    /// Keeps recordings off screen moving into their documents until they stop.
    pub(super) fn pump_recordings(&mut self, cx: &mut Context<Self>) {
        self.pump = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECORDING_PUMP).await;
                let more = this.update(cx, |this, cx| {
                    let mut recording = false;
                    for n in &this.notes {
                        if n.pane.is_none() && n.view.recording(cx) {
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

    /// A large document takes a while to free, so not on the UI thread.
    pub(super) fn discard(&mut self, view: NoteView, cx: &mut Context<Self>) {
        let doc = view.take_document(cx);
        cx.background_spawn(async move { drop(doc) }).detach();
    }
}
