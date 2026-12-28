//! The gpui-free half of saving and editing: one queue for every write, and what a note still has to store.

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use myelin_core::{
    block::BlobId,
    doc::{Document, Lineage},
    repository::{Node, Repository, Settings, Storage},
};
use serde::{Deserialize, Serialize};

type Job = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct Inner {
    jobs: Mutex<VecDeque<Job>>,
    running: Mutex<()>,
    scheduled: AtomicBool,
}

/// Runs jobs one at a time in the order they were pushed, on whichever thread drains it.
#[derive(Clone, Default)]
pub struct Queue(Arc<Inner>);

impl Queue {
    /// Returns whether the caller has to arrange a `drain`.
    #[must_use]
    pub fn push(&self, job: impl FnOnce() + Send + 'static) -> bool {
        self.0.jobs.lock().unwrap().push_back(Box::new(job));
        !self.0.scheduled.swap(true, Ordering::SeqCst)
    }

    /// Runs everything queued, after waiting out a drain already under way; quitting relies on that.
    pub fn drain(&self) {
        let _running = self.0.running.lock().unwrap();
        // Cleared first, so a push that this pass misses schedules another.
        self.0.scheduled.store(false, Ordering::SeqCst);
        let pop = || self.0.jobs.lock().unwrap().pop_front();
        while let Some(job) = pop() {
            job();
        }
    }
}

/// What a write changed.
#[derive(Default)]
pub struct Touched {
    /// Nodes created, changed or removed.
    pub ids: Vec<String>,
    /// Documents whose stored content changed other than by saving the open copy.
    pub content: Vec<String>,
}

impl From<Vec<String>> for Touched {
    fn from(ids: Vec<String>) -> Self {
        Self {
            ids,
            content: Vec::new(),
        }
    }
}

/// What the UI needs to catch up with the repository.
pub struct Delta {
    /// `upserted` is every node there is; any other is gone.
    pub full: bool,
    pub upserted: Vec<Node>,
    pub removed: Vec<String>,
    pub content: Vec<String>,
    pub settings: Settings,
    pub pending: usize,
}

impl Delta {
    pub fn of<S: Storage>(repo: &mut Repository<S>, mut touched: Touched) -> Self {
        let full = repo.take_recovered();
        if full {
            let all = || repo.manifest().live().map(|n| n.id.clone());
            touched.ids.extend(all());
            touched.ids.sort_unstable();
            touched.ids.dedup();
            touched.content = all().collect();
        }
        let (mut upserted, mut removed) = (Vec::new(), Vec::new());
        for id in touched.ids {
            match repo.get(&id) {
                Some(node) => upserted.push(node.clone()),
                None => removed.push(id),
            }
        }
        Self {
            full,
            upserted,
            removed,
            content: touched.content,
            settings: repo.settings().clone(),
            pending: repo.outbox().len(),
        }
    }
}

/// The one way the app writes. `report` runs under the lock, so deltas arrive in the order of the writes.
pub fn transact<S: Storage, T>(
    repo: &Mutex<Repository<S>>,
    edit: impl FnOnce(&mut Repository<S>) -> io::Result<(T, Touched)>,
    report: impl FnOnce(Delta),
) -> io::Result<T> {
    let mut repo = repo.lock().unwrap();
    let (result, touched) = match repo.recover().and_then(|()| edit(&mut repo)) {
        Ok((value, touched)) => (Ok(value), touched),
        Err(e) => (Err(e), Touched::default()),
    };
    report(Delta::of(&mut repo, touched));
    result
}

/// An open document's unsaved edits, lifted off it for a background write.
pub struct Capture {
    pub update: Vec<u8>,
    pub media: Vec<Arc<[u8]>>,
    /// The document's once this update is stored.
    pub lineage: Lineage,
}

pub enum Outcome {
    /// With the media now known to be stored.
    Stored(Vec<BlobId>),
    Incomplete,
    /// The note holds an unrelated document by now; the open copy was stored as the note with this id.
    Replaced(String),
    /// The note was deleted, so there is nothing left to store into.
    Gone,
}

/// Stores a capture and records a version when one is due.
pub fn save<S: Storage>(
    repo: &mut Repository<S>,
    id: &str,
    capture: &Capture,
    now: u64,
) -> io::Result<(Outcome, Touched)> {
    let saved = repo.save_update(id, &capture.update, &capture.lineage, &capture.media, now);
    let saved = match saved {
        Ok(saved) => saved,
        Err(_) if repo.get(id).is_none() => return Ok((Outcome::Gone, Touched::default())),
        Err(e) => return Err(e),
    };
    if saved.incomplete {
        return Ok((Outcome::Incomplete, Touched::default()));
    }
    let mut touched = Touched::default();
    if let Some(kept) = saved.kept {
        touched.ids.push(kept.clone());
        return Ok((Outcome::Replaced(kept), touched));
    }
    if saved.changed {
        // The edits are stored; a missed version is not a failed save.
        if let Err(e) = repo.capture_version_if_due(id, now) {
            log::warn!("no version of {id} was recorded: {e}");
        }
        touched.ids.push(id.to_owned());
    }
    Ok((Outcome::Stored(saved.media), touched))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The autosave timer, which waits for a save already running.
    Timer,
    /// The note is being left.
    Leave,
    /// Nothing will run after this, so whatever isn't confirmed stored goes again, whole.
    Quit,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Done,
    /// The open copy is stale and has to be read again.
    Replaced,
    /// The whole document has to be sent, at once.
    SaveNow,
    RetryLater,
    /// Sending everything did not help either; wait for another edit.
    Stuck,
    Gone,
}

pub struct SaveState {
    /// The state vector storage is known to hold.
    saved: Vec<u8>,
    media: HashSet<BlobId>,
    dirty: Arc<AtomicBool>,
    in_flight: usize,
    sent_everything: bool,
    kept: Option<String>,
}

impl SaveState {
    /// For a document just read from storage.
    pub fn new(doc: &Document) -> Self {
        Self {
            saved: doc.state_vector(),
            media: doc.blobs.iter().map(|(id, _)| id.clone()).collect(),
            dirty: Arc::default(),
            in_flight: 0,
            sent_everything: false,
            kept: None,
        }
    }

    /// The note that already took the edits of a replaced one, and gets those made since too.
    pub fn kept(&self) -> Option<&str> {
        self.kept.as_deref()
    }

    /// Set by the document's local-change watch.
    pub fn flag(&self) -> Arc<AtomicBool> {
        self.dirty.clone()
    }

    pub fn dirty(&self) -> bool {
        self.dirty.load(Ordering::SeqCst)
    }

    /// Whether some edit is not yet confirmed stored.
    pub fn unstored(&self) -> bool {
        self.dirty() || self.in_flight > 0
    }

    pub fn media(&self) -> &HashSet<BlobId> {
        &self.media
    }

    /// Every capture reaches back to what is confirmed stored, so none depends on another landing.
    pub fn capture(&mut self, doc: &Document, why: Why) -> Option<Capture> {
        let due = match why {
            Why::Timer => self.dirty() && self.in_flight == 0,
            Why::Leave => self.dirty(),
            Why::Quit => self.unstored(),
        };
        if !due {
            return None;
        }
        self.dirty.store(false, Ordering::SeqCst);
        self.in_flight += 1;
        let from: &[u8] = if why == Why::Quit { &[] } else { &self.saved };
        Some(Capture {
            update: doc.update_since(from),
            media: doc
                .blobs
                .iter()
                .filter(|(id, _)| why == Why::Quit || !self.media.contains(*id))
                .map(|(_, bytes)| bytes.clone())
                .collect(),
            lineage: doc.lineage(),
        })
    }

    /// `outcome` is `None` for a write that failed.
    pub fn finished(&mut self, state: Vec<u8>, outcome: Option<Outcome>) -> Next {
        self.in_flight -= 1;
        match outcome {
            Some(Outcome::Stored(media)) => {
                self.saved = state;
                self.media.extend(media);
                self.sent_everything = false;
                match self.kept {
                    Some(_) => Next::Replaced,
                    None => Next::Done,
                }
            }
            Some(Outcome::Replaced(kept)) => {
                self.kept = Some(kept);
                self.saved = state;
                self.sent_everything = false;
                Next::Replaced
            }
            Some(Outcome::Gone) => Next::Gone,
            Some(Outcome::Incomplete) => {
                self.dirty.store(true, Ordering::SeqCst);
                if std::mem::replace(&mut self.sent_everything, true) {
                    return Next::Stuck;
                }
                self.saved.clear();
                self.media.clear();
                Next::SaveNow
            }
            None => {
                self.dirty.store(true, Ordering::SeqCst);
                Next::RetryLater
            }
        }
    }

    /// Records that `doc` has merged what storage holds, with the media that came along.
    pub fn merged(&mut self, doc: &Document, media: Vec<BlobId>) {
        self.media.extend(media);
        if !self.unstored() {
            self.saved = doc.state_vector();
        }
    }
}

/// A stored note as a document ready to edit.
pub fn load_document(
    bytes: &[u8],
    media: Vec<Arc<[u8]>>,
    peer: Option<&str>,
) -> Result<Document, String> {
    let mut doc = Document::load(bytes).map_err(|e| e.to_string())?;
    for bytes in media {
        doc.blobs.insert(bytes);
    }
    if let Some(peer) = peer {
        doc.set_peer_id(peer);
    }
    doc.enable_canvas_history();
    Ok(doc)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Offset {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    pub zoom: f32,
    pub offset: Offset,
}

/// Where each note was last looked at, by note id.
pub type Viewports = BTreeMap<String, Viewport>;

/// Entries that don't read are dropped rather than losing the whole file.
pub fn parse_viewports(bytes: &[u8]) -> Viewports {
    serde_json::from_slice::<BTreeMap<String, serde_json::Value>>(bytes)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(id, v)| Some((id, serde_json::from_value(v).ok()?)))
        .filter(|(_, v): &(String, Viewport)| v.zoom > 0.0)
        .collect()
}

/// A thumbnail follows the last edit by this much,
pub const THUMBNAIL_AFTER_EDIT: Duration = Duration::from_secs(30);
/// and a note opened without one by this much.
pub const THUMBNAIL_WHEN_MISSING: Duration = Duration::from_secs(3);
const THUMBNAIL_RETRY: Duration = Duration::from_secs(1);
const THUMBNAIL_RETRIES: u8 = 3;

/// When a note on screen is next due a thumbnail.
#[derive(Default)]
pub struct ThumbnailDue {
    at: Option<Instant>,
    retries: u8,
}

impl ThumbnailDue {
    pub fn edited(&mut self, now: Instant) {
        (self.at, self.retries) = (Some(now + THUMBNAIL_AFTER_EDIT), 0);
    }

    pub fn missing(&mut self, now: Instant) {
        self.at.get_or_insert(now + THUMBNAIL_WHEN_MISSING);
    }

    /// Now is a bad moment, such as halfway through a drag.
    pub fn postpone(&mut self, now: Instant) {
        self.at = Some(now + THUMBNAIL_RETRY);
    }

    /// The one just taken lacked something still loading; asks for another, a few times at most.
    pub fn incomplete(&mut self, now: Instant) {
        if self.retries < THUMBNAIL_RETRIES {
            self.retries += 1;
            self.postpone(now);
        }
    }

    /// How long until it is due, zero if it is; `None` when nothing is pending.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        Some(self.at?.saturating_duration_since(now))
    }

    /// Takes the pending one, if any: it is being drawn now, or never will be.
    pub fn take(&mut self) -> bool {
        self.at.take().is_some()
    }
}
