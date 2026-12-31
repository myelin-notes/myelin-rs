pub mod config;
mod edit;
mod flags;
pub mod handoff;
pub mod library;
pub mod manifest;
pub mod note_json;
pub mod outbox;
pub mod remote;
mod save;
pub mod storage;
pub mod sync;

use std::{
    collections::{HashMap, HashSet},
    io,
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use web_time::{SystemTime, UNIX_EPOCH};

use crate::{block::sha256_hex, doc::Document};
pub use config::RepositoryConfig;
pub use flags::{FlagListing, FlagRef, NoteFlag, UnreadableNotes, new_uuid};
use manifest::{DIR, SETTINGS_KEY, meta_key};
pub use manifest::{Entry, Manifest, Node, NodeKind, Settings};
pub use outbox::{Op, OpKind, SettingKind};
pub use save::{Saved, Snapshot};
pub use storage::{FsStorage, MemStorage, Storage};
use storage::{Op as Write, read_json};

pub const MEDIA_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const VERSION_ROOT: &str = "version-history-root";
const VERSION_ROOT_NAME: &str = ".myelin-version-history";
const UNUSED: &str = ".media-unused.json";
const MANIFEST: &str = "manifest.json";
const MARKER: &[u8] = br#"{"version":4}"#;
const OUTBOX: &str = "outbox.json";
const SYNC: &str = "sync.json";
const DOC_EXT: &str = ".myelin";
const MEDIA_EXT: &str = ".media";
const TYPE_DOC: &str = "myelin";
const TYPE_MEDIA: &str = "media";
/// Names the note that keeps edits made to a document which has since been replaced.
const RECOVERED_EDITS: &str = " (Recovered edits)";
const KIND: &str = "kind";
const KIND_MEDIA: &str = "media";
const KIND_VERSION: &str = "file-version";
const KIND_ROOT: &str = VERSION_ROOT;
const SRC_ID: &str = "sourceFileId";
const SRC_REV: &str = "sourceRevision";
const CAPTURED: &str = "capturedAt";
const BYTE_LEN: &str = "byteLength";

fn refs(bytes: &[u8]) -> io::Result<HashSet<String>> {
    crate::extract::media_references(bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn err(kind: io::ErrorKind, msg: &str) -> io::Error {
    io::Error::new(kind, msg.to_string())
}

fn content(id: &str) -> String {
    format!("{DIR}{id}{DOC_EXT}")
}

fn media(id: &str) -> String {
    format!("{DIR}{id}{MEDIA_EXT}")
}

fn push() -> OpKind {
    OpKind::PushNote {
        base_file_revision: None,
        replace_file: false,
    }
}

pub type IdSource = Box<dyn FnMut() -> String + Send>;

fn default_ids() -> IdSource {
    static N: AtomicU64 = AtomicU64::new(0);
    Box::new(|| {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        sha256_hex(format!("{t}:{}", N.fetch_add(1, Ordering::Relaxed)).as_bytes())
    })
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncState {
    pub last_remote_sync_at: Option<u64>,
    pub head_revision: Option<String>,
    pub file_revisions: HashMap<String, Option<String>>,
    pub file_ids: HashMap<String, String>,
    pub document_generations: HashMap<String, String>,
    pub metadata_entries: HashMap<String, Value>,
    pub basis_id: Option<String>,
}

pub struct Captured {
    pub manifest: Manifest,
    pub outbox: Vec<Op>,
    pub files: HashMap<String, Vec<u8>>,
    /// The remote revision of each file that this device last took in.
    pub synced: HashMap<String, Option<String>>,
}

#[derive(Default)]
struct Change {
    writes: Vec<Write>,
    entries: Vec<(String, Entry)>,
    queue: Vec<(OpKind, Option<String>, String)>,
    settings: Option<Settings>,
}

pub struct Repository<S> {
    s: S,
    manifest: Manifest,
    outbox: Vec<Op>,
    sync: SyncState,
    tracked: bool,
    ids: IdSource,
    /// A failed commit was finished later, so what callers were told of it is wrong.
    recovered: bool,
}

impl<S: Storage> Repository<S> {
    /// A local-only repository: nothing is queued for sync.
    pub fn open(s: S) -> io::Result<Self> {
        Self::open_with(s, false, default_ids())
    }

    /// A repository whose edits are queued for sync.
    pub fn open_tracked(s: S) -> io::Result<Self> {
        Self::open_with(s, true, default_ids())
    }

    pub fn open_with(s: S, tracked: bool, ids: IdSource) -> io::Result<Self> {
        s.recover()?;
        let mut init = Vec::new();
        if s.read(MANIFEST)?.is_none() {
            init.push(Write::Put(MANIFEST.into(), MARKER.to_vec()));
        }
        if s.read(SETTINGS_KEY)?.is_none() {
            init.push(Write::Put(
                SETTINGS_KEY.into(),
                serde_json::to_vec(&Settings::default())?,
            ));
        }
        s.apply(&init)?;
        let manifest = Manifest::load(&s)?;
        let outbox = read_json(&s, OUTBOX)?.unwrap_or_default();
        let sync = read_json(&s, SYNC)?.unwrap_or_default();
        Ok(Self {
            s,
            manifest,
            outbox,
            sync,
            tracked,
            ids,
            recovered: false,
        })
    }

    pub fn settings(&self) -> &Settings {
        &self.manifest.settings
    }

    pub fn outbox(&self) -> &[Op] {
        &self.outbox
    }

    pub fn is_dirty(&self) -> bool {
        !self.outbox.is_empty()
    }

    pub fn sync_state(&self) -> &SyncState {
        &self.sync
    }

    /// Returns the queue revision, which a deletion also uses as its `deletionId`.
    fn queue(&mut self, c: &mut Change, kind: OpKind, id: Option<&str>) -> String {
        let rev = (self.ids)();
        if self.tracked {
            c.queue.push((kind, id.map(Into::into), rev.clone()));
        }
        rev
    }

    fn commit(&mut self, mut c: Change) -> io::Result<()> {
        for (id, e) in &c.entries {
            c.writes
                .push(Write::Put(meta_key(id), serde_json::to_vec(e)?));
        }
        let mut outbox = None;
        if !c.queue.is_empty() {
            let mut o = self.outbox.clone();
            outbox::queue_all(&mut o, c.queue);
            c.writes
                .push(Write::Put(OUTBOX.into(), serde_json::to_vec(&o)?));
            outbox = Some(o);
        }
        if let Some(st) = &c.settings {
            c.writes
                .push(Write::Put(SETTINGS_KEY.into(), serde_json::to_vec(st)?));
        }
        self.s.apply(&c.writes)?;
        self.manifest.entries.extend(c.entries);
        if let Some(o) = outbox {
            self.outbox = o;
        }
        if let Some(st) = c.settings {
            self.manifest.settings = st;
        }
        Ok(())
    }

    pub fn set_setting(&mut self, kind: SettingKind, value: Value) -> io::Result<()> {
        let mut c = Change::default();
        let mut st = self.manifest.settings.clone();
        st.set(kind, value);
        c.settings = Some(st);
        self.queue(&mut c, OpKind::SyncSetting(kind), None);
        self.commit(c)
    }

    /// Drops acknowledged ops only if their revision is unchanged, so an op re-queued since capture stays.
    pub fn ack(&mut self, revisions: &[String]) -> io::Result<()> {
        self.finish_sync(revisions, None)
    }

    pub fn finish_sync(
        &mut self,
        revisions: &[String],
        sync: Option<SyncState>,
    ) -> io::Result<()> {
        let acked: HashSet<&String> = revisions.iter().collect();
        let kept: Vec<Op> = self
            .outbox
            .iter()
            .filter(|o| !acked.contains(&o.queue_revision))
            .cloned()
            .collect();
        let mut batch = Vec::new();
        if kept.len() != self.outbox.len() {
            batch.push(Write::Put(OUTBOX.into(), serde_json::to_vec(&kept)?));
        }
        if let Some(st) = &sync {
            batch.push(Write::Put(SYNC.into(), serde_json::to_vec(st)?));
        }
        self.s.apply(&batch)?;
        self.outbox = kept;
        if let Some(st) = sync {
            self.sync = st;
        }
        Ok(())
    }

    pub fn capture(&self) -> io::Result<Captured> {
        let mut files = HashMap::new();
        for op in &self.outbox {
            let (OpKind::PushNote { .. }, Some(id)) = (&op.kind, &op.node_id) else {
                continue;
            };
            if self.manifest.node(id).is_none() {
                continue;
            }
            if let Some(b) = self.s.read(&content(id))?.or(self.s.read(&media(id))?) {
                files.insert(id.clone(), b);
            }
        }
        Ok(Captured {
            manifest: self.manifest.clone(),
            outbox: self.outbox.clone(),
            files,
            synced: self.sync.file_revisions.clone(),
        })
    }

    /// `None` for missing and deleted nodes.
    pub fn get(&self, id: &str) -> Option<&Node> {
        self.manifest.node(id)
    }

    fn live(&self, id: &str) -> io::Result<Node> {
        self.get(id)
            .cloned()
            .ok_or_else(|| err(io::ErrorKind::NotFound, "no such node"))
    }

    // A tombstone yields only to a restore citing its deletion id.
    fn entry_for(&self, node: &Node, restore: Option<&str>) -> io::Result<Entry> {
        if node.id.is_empty()
            || !node
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(err(io::ErrorKind::InvalidInput, "bad node id"));
        }
        let mut extra = Default::default();
        let restored_from = match self.manifest.entries.get(&node.id) {
            Some(Entry::Deleted { deletion_id, .. }) if restore == Some(deletion_id) => {
                Some(deletion_id.clone())
            }
            Some(Entry::Deleted { .. }) => {
                return Err(err(io::ErrorKind::AlreadyExists, "node was deleted"));
            }
            Some(Entry::Live {
                restored_from,
                extra: x,
                ..
            }) => {
                extra = x.clone();
                restored_from.clone()
            }
            None => None,
        };
        let mut e = Entry::live(node.clone(), restored_from);
        if let Entry::Live { extra: x, .. } = &mut e {
            *x = extra;
        }
        Ok(e)
    }

    pub fn put_node(&mut self, node: &Node) -> io::Result<()> {
        self.write_node(node, None)
    }

    pub fn restore_node(&mut self, node: &Node, deletion_id: &str) -> io::Result<()> {
        self.write_node(node, Some(deletion_id))
    }

    fn write_node(&mut self, node: &Node, restore: Option<&str>) -> io::Result<()> {
        let mut c = Change::default();
        c.entries
            .push((node.id.clone(), self.entry_for(node, restore)?));
        self.queue(&mut c, OpKind::UpsertNode, Some(&node.id));
        self.commit(c)
    }

    /// Live nodes without a `system` marker.
    pub fn nodes(&self) -> Vec<&Node> {
        self.manifest
            .live()
            .filter(|n| n.system.is_none())
            .collect()
    }

    pub fn save_document(&mut self, id: &str, doc: &Document, now: u64) -> io::Result<()> {
        let mut c = Change::default();
        let node = self.live(id)?;
        self.stage_document(&mut c, node, doc, now)?;
        self.commit(c)
    }

    fn stage_document(
        &mut self,
        c: &mut Change,
        mut node: Node,
        doc: &Document,
        now: u64,
    ) -> io::Result<()> {
        let id = node.id.clone();
        let bytes = doc.encode();
        for r in refs(&bytes)? {
            if let Some(b) = doc.blobs.get(&r) {
                self.stage_media(c, &r, &b)?;
            }
        }
        c.writes.push(Write::Put(content(&id), bytes));
        node.modified_at = now;
        node.file_type.get_or_insert_with(|| TYPE_DOC.into());
        c.entries.push((id.clone(), self.entry_for(&node, None)?));
        self.queue(c, push(), Some(&id));
        self.queue(c, OpKind::UpsertNode, Some(&id));
        Ok(())
    }

    pub fn load_document(&self, id: &str) -> io::Result<Document> {
        self.live(id)?;
        let bytes = self
            .s
            .read(&content(id))?
            .ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        let mut doc = Document::load(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        for r in refs(&bytes)? {
            // ponytail: missing or corrupt media is skipped, leaving the element broken; no repair path yet.
            if let Some(b) = self.read_media(&r).ok().flatten() {
                doc.blobs.insert(b);
            }
        }
        Ok(doc)
    }

    // Equal bytes recreate removed media, citing the tombstone it replaces.
    fn stage_media(&mut self, c: &mut Change, id: &str, bytes: &[u8]) -> io::Result<()> {
        if self
            .s
            .read(&media(id))?
            .is_some_and(|stored| sha256_hex(&stored) == id)
        {
            return Ok(());
        }
        let mut node = Node::new(id, id, NodeKind::File, 0);
        node.file_type = Some(TYPE_MEDIA.into());
        node.system = Some(json!({ KIND: KIND_MEDIA }));
        let restore = self.manifest.deletion_id(id).map(str::to_owned);
        c.entries
            .push((id.into(), self.entry_for(&node, restore.as_deref())?));
        c.writes.push(Write::Put(media(id), bytes.to_vec()));
        self.queue(c, push(), Some(id));
        self.queue(c, OpKind::UpsertNode, Some(id));
        Ok(())
    }

    pub fn read_media(&self, id: &str) -> io::Result<Option<std::sync::Arc<[u8]>>> {
        let Some(b) = self.s.read(&media(id))? else {
            return Ok(None);
        };
        if sha256_hex(&b) != id {
            return Err(err(io::ErrorKind::InvalidData, "media hash mismatch"));
        }
        Ok(Some(b.into()))
    }

    /// Tombstones media unreferenced by any stored document or version for `MEDIA_TTL_MS`; returns the removed ids.
    pub fn cleanup_media(&mut self, now: u64) -> io::Result<Vec<String>> {
        // What the Tauri app kept there can cite media in a format this app cannot read.
        for kept in [handoff::ORIGINALS, handoff::UPDATES] {
            if !self.s.list(&format!("{kept}/"))?.is_empty() {
                return Ok(Vec::new());
            }
        }
        let mut used = HashSet::new();
        for k in self.s.list(DIR)? {
            if k.ends_with(DOC_EXT) {
                let bytes = self.s.read(&k)?.ok_or_else(|| {
                    err(
                        io::ErrorKind::NotFound,
                        "document disappeared during media scan",
                    )
                })?;
                used.extend(refs(&bytes)?);
            }
        }
        let mut since: HashMap<String, u64> = read_json(&self.s, UNUSED)?.unwrap_or_default();
        let candidates: Vec<String> = self
            .manifest
            .live()
            .filter(|n| n.system(KIND) == Some(&json!(KIND_MEDIA)) && !used.contains(&n.id))
            .map(|n| n.id.clone())
            .collect();
        let mut c = Change::default();
        let mut expired = Vec::new();
        let mut keep = HashMap::new();
        for id in candidates {
            let t = since.remove(&id).unwrap_or(now);
            if now.saturating_sub(t) >= MEDIA_TTL_MS {
                expired.push(id);
            } else {
                keep.insert(id, t);
            }
        }
        let removed = self.delete_into(&mut c, &expired);
        c.writes
            .push(Write::Put(UNUSED.into(), serde_json::to_vec(&keep)?));
        self.commit(c)?;
        Ok(removed)
    }

    /// Newest first.
    pub fn versions(&self, id: &str) -> Vec<Node> {
        let mut v: Vec<_> = self
            .manifest
            .live()
            .filter(|n| {
                n.system(KIND) == Some(&json!(KIND_VERSION))
                    && n.system(SRC_ID) == Some(&json!(id))
            })
            .cloned()
            .collect();
        v.sort_by_key(|n| {
            std::cmp::Reverse((n.system(CAPTURED).and_then(Value::as_u64), n.id.clone()))
        });
        v
    }

    /// `None` when the latest version already holds identical bytes.
    pub fn capture_version(&mut self, id: &str, now: u64) -> io::Result<Option<Node>> {
        let mut c = Change::default();
        let v = self.capture_into(&mut c, id, now)?;
        self.commit(c)?;
        Ok(v)
    }

    fn capture_into(&mut self, c: &mut Change, id: &str, now: u64) -> io::Result<Option<Node>> {
        let src = self.live(id)?;
        let bytes = self
            .s
            .read(&content(id))?
            .ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        Document::validate_snapshot(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let rev = sha256_hex(&bytes);
        if self
            .versions(id)
            .first()
            .is_some_and(|v| v.system(SRC_REV) == Some(&json!(rev)))
        {
            return Ok(None);
        }
        if self.get(VERSION_ROOT).is_none() {
            c.entries.push((
                VERSION_ROOT.into(),
                self.entry_for(&version_root(now), None)?,
            ));
            self.queue(c, OpKind::UpsertNode, Some(VERSION_ROOT));
        }
        let v = version_node(&src, &bytes, now);
        let vid = v.id.clone();
        c.writes.push(Write::Put(content(&vid), bytes));
        c.entries.push((vid.clone(), self.entry_for(&v, None)?));
        self.queue(c, push(), Some(&vid));
        self.queue(c, OpKind::UpsertNode, Some(&vid));
        Ok(Some(v))
    }

    /// Captures the current content first, so a restore can itself be undone.
    pub fn restore_version(&mut self, id: &str, version: &str, now: u64) -> io::Result<()> {
        let mut node = self.live(id)?;
        let v = self.live(version)?;
        if v.system(SRC_ID) != Some(&json!(id)) {
            return Err(err(
                io::ErrorKind::InvalidInput,
                "version belongs to another file",
            ));
        }
        let bytes = self
            .s
            .read(&content(version))?
            .ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        if v.system(SRC_REV) != Some(&json!(sha256_hex(&bytes))) {
            return Err(err(io::ErrorKind::InvalidData, "version hash mismatch"));
        }
        let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
        let mut restored = Document::load(&bytes).map_err(invalid)?;
        let current = self
            .s
            .read(&content(id))?
            .ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        let current = Document::load(&current).map_err(invalid)?;
        restored.restore_over(&current.lineage()).map_err(invalid)?;
        let mut c = Change::default();
        self.capture_into(&mut c, id, now)?;
        c.writes.push(Write::Put(content(id), restored.encode()));
        node.modified_at = now;
        c.entries.push((id.into(), self.entry_for(&node, None)?));
        self.queue(
            &mut c,
            OpKind::PushNote {
                base_file_revision: None,
                replace_file: true,
            },
            Some(id),
        );
        self.queue(&mut c, OpKind::UpsertNode, Some(id));
        self.commit(c)
    }
}

fn version_root(now: u64) -> Node {
    let mut root = Node::new(VERSION_ROOT, VERSION_ROOT_NAME, NodeKind::Folder, now);
    root.system = Some(json!({ KIND: KIND_ROOT }));
    root
}

/// The record of a version of `src` holding `bytes`.
fn version_node(src: &Node, bytes: &[u8], now: u64) -> Node {
    let (id, rev) = (&src.id, sha256_hex(bytes));
    let vid = sha256_hex(format!("{id}:{rev}:{now}").as_bytes());
    let mut v = Node::new(&vid, &src.name, NodeKind::File, now);
    v.file_type = Some(TYPE_DOC.into());
    v.parent_id = Some(VERSION_ROOT.into());
    v.system = Some(
        json!({ KIND: KIND_VERSION, SRC_ID: id, SRC_REV: rev, CAPTURED: now, BYTE_LEN: bytes.len() }),
    );
    v
}
