mod storage;

use std::{
    collections::{HashMap, HashSet},
    io,
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{block::sha256_hex, doc::Document};
pub use storage::{FsStorage, MemStorage, Storage};

pub const MEDIA_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const VERSION_ROOT: &str = "version-history-root";
const VERSION_ROOT_NAME: &str = ".myelin-version-history";
const UNUSED: &str = ".media-unused.json";
const MANIFEST: &str = "manifest.json";
const SETTINGS: &str = "repository.json";
const DIR: &str = "files/";
const META_EXT: &str = ".meta.json";
const DOC_EXT: &str = ".myelin";
const MEDIA_EXT: &str = ".media";
const TYPE_DOC: &str = "myelin";
const TYPE_MEDIA: &str = "media";
const KIND: &str = "kind";
const KIND_MEDIA: &str = "media";
const KIND_VERSION: &str = "file-version";
const KIND_ROOT: &str = VERSION_ROOT;
const SRC_ID: &str = "sourceFileId";
const SRC_REV: &str = "sourceRevision";
const CAPTURED: &str = "capturedAt";
const BYTE_LEN: &str = "byteLength";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    File,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: NodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_type: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub tags: Vec<String>,
    pub created_at: u64,
    pub modified_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl Node {
    pub fn new(id: &str, name: &str, kind: NodeKind, now: u64) -> Self {
        Self { id: id.into(), name: name.into(), kind, file_type: None, parent_id: None, tags: Vec::new(), created_at: now, modified_at: now, system: None, color: None }
    }

    pub fn system(&self, key: &str) -> Option<&Value> {
        self.system.as_ref()?.get(key)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Sidecar {
    Tombstone { version: u32, id: String, deleted: bool, #[serde(rename = "deletionId")] deletion_id: String },
    Live { version: u32, node: Node },
}

fn err(kind: io::ErrorKind, msg: &str) -> io::Error {
    io::Error::new(kind, msg.to_string())
}

fn meta(id: &str) -> String {
    format!("{DIR}{id}{META_EXT}")
}

fn content(id: &str) -> String {
    format!("{DIR}{id}{DOC_EXT}")
}

fn media(id: &str) -> String {
    format!("{DIR}{id}{MEDIA_EXT}")
}

// ponytail: byte-scans for 64-hex-char runs instead of parsing the document; a false hit only keeps media longer.
fn refs(bytes: &[u8]) -> HashSet<String> {
    let mut out = HashSet::new();
    for run in bytes.split(|b| !matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        out.extend(run.windows(64).map(|w| String::from_utf8_lossy(w).into_owned()));
    }
    out
}

pub struct Repository<S> {
    s: S,
}

impl<S: Storage> Repository<S> {
    pub fn open(s: S) -> io::Result<Self> {
        if s.read(MANIFEST)?.is_none() {
            s.write(MANIFEST, br#"{"version":4}"#)?;
        }
        if s.read(SETTINGS)?.is_none() {
            s.write(SETTINGS, br#"{"version":1}"#)?;
        }
        Ok(Self { s })
    }

    pub fn settings(&self) -> io::Result<Value> {
        Ok(serde_json::from_slice(&self.s.read(SETTINGS)?.unwrap_or_default())?)
    }

    pub fn set_settings(&self, v: &Value) -> io::Result<()> {
        self.s.write(SETTINGS, &serde_json::to_vec(v)?)
    }

    fn sidecar(&self, id: &str) -> io::Result<Option<Sidecar>> {
        self.s.read(&meta(id))?.map(|b| Ok(serde_json::from_slice(&b)?)).transpose()
    }

    /// `None` for missing and deleted nodes.
    pub fn get(&self, id: &str) -> io::Result<Option<Node>> {
        Ok(match self.sidecar(id)? {
            Some(Sidecar::Live { node, .. }) => Some(node),
            _ => None,
        })
    }

    fn live(&self, id: &str) -> io::Result<Node> {
        self.get(id)?.ok_or_else(|| err(io::ErrorKind::NotFound, "no such node"))
    }

    fn put(&self, node: &Node) -> io::Result<()> {
        self.s.write(&meta(&node.id), &serde_json::to_vec(&Sidecar::Live { version: 1, node: node.clone() })?)
    }

    pub fn put_node(&self, node: &Node) -> io::Result<()> {
        if node.id.is_empty() || !node.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(err(io::ErrorKind::InvalidInput, "bad node id"));
        }
        if matches!(self.sidecar(&node.id)?, Some(Sidecar::Tombstone { .. })) {
            return Err(err(io::ErrorKind::AlreadyExists, "node was deleted"));
        }
        self.put(node)
    }

    fn all(&self) -> io::Result<Vec<Node>> {
        let mut out = Vec::new();
        for k in self.s.list(DIR)? {
            if k.ends_with(META_EXT) {
                if let Some(Sidecar::Live { node, .. }) = self.s.read(&k)?.map(|b| serde_json::from_slice(&b)).transpose()? {
                    out.push(node);
                }
            }
        }
        Ok(out)
    }

    /// Live nodes without a `system` marker.
    pub fn nodes(&self) -> io::Result<Vec<Node>> {
        Ok(self.all()?.into_iter().filter(|n| n.system.is_none()).collect())
    }

    fn tombstone(&self, id: &str, now: u64) -> io::Result<()> {
        let deletion_id = sha256_hex(format!("{id}:{now}").as_bytes());
        self.s.write(&meta(id), &serde_json::to_vec(&Sidecar::Tombstone { version: 1, id: id.into(), deleted: true, deletion_id })?)?;
        self.s.delete(&content(id))?;
        self.s.delete(&media(id))
    }

    pub fn delete(&self, id: &str, now: u64) -> io::Result<()> {
        if self.sidecar(id)?.is_none() {
            return Err(err(io::ErrorKind::NotFound, "no such node"));
        }
        self.tombstone(id, now)
    }

    pub fn save_document(&self, id: &str, doc: &Document, now: u64) -> io::Result<()> {
        let mut node = self.live(id)?;
        let bytes = doc.encode();
        for r in refs(&bytes) {
            if let Some(b) = doc.blobs.get(&r) {
                self.put_media(&r, &b)?;
            }
        }
        self.s.write(&content(id), &bytes)?;
        node.modified_at = now;
        node.file_type.get_or_insert_with(|| TYPE_DOC.into());
        self.put(&node)
    }

    pub fn load_document(&self, id: &str) -> io::Result<Document> {
        self.live(id)?;
        let bytes = self.s.read(&content(id))?.ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        let mut doc = Document::load(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        for r in refs(&bytes) {
            // ponytail: missing or corrupt media is skipped, leaving the element broken; no repair path yet.
            if let Some(b) = self.read_media(&r).ok().flatten() {
                doc.blobs.insert(b);
            }
        }
        Ok(doc)
    }

    // The sidecar is rewritten whenever the bytes are, so equal bytes recreate removed media.
    fn put_media(&self, id: &str, bytes: &Arc<[u8]>) -> io::Result<()> {
        if self.s.read(&media(id))?.is_some() {
            return Ok(());
        }
        self.s.write(&media(id), bytes)?;
        let mut node = Node::new(id, id, NodeKind::File, 0);
        node.file_type = Some(TYPE_MEDIA.into());
        node.system = Some(json!({ KIND: KIND_MEDIA }));
        self.put(&node)
    }

    pub fn read_media(&self, id: &str) -> io::Result<Option<Arc<[u8]>>> {
        let Some(b) = self.s.read(&media(id))? else { return Ok(None) };
        if sha256_hex(&b) != id {
            return Err(err(io::ErrorKind::InvalidData, "media hash mismatch"));
        }
        Ok(Some(b.into()))
    }

    /// Tombstones media unreferenced by any stored document or version for `MEDIA_TTL_MS`; returns the removed ids.
    pub fn cleanup_media(&self, now: u64) -> io::Result<Vec<String>> {
        let mut used = HashSet::new();
        for k in self.s.list(DIR)? {
            if k.ends_with(DOC_EXT) {
                used.extend(refs(&self.s.read(&k)?.unwrap_or_default()));
            }
        }
        let mut since: HashMap<String, u64> = serde_json::from_slice(&self.s.read(UNUSED)?.unwrap_or_else(|| b"{}".to_vec()))?;
        let mut removed = Vec::new();
        let mut keep = HashMap::new();
        for n in self.all()? {
            if n.system(KIND) != Some(&json!(KIND_MEDIA)) || used.contains(&n.id) {
                continue;
            }
            let t = since.remove(&n.id).unwrap_or(now);
            if now.saturating_sub(t) >= MEDIA_TTL_MS {
                self.tombstone(&n.id, now)?;
                removed.push(n.id);
            } else {
                keep.insert(n.id, t);
            }
        }
        self.s.write(UNUSED, &serde_json::to_vec(&keep)?)?;
        Ok(removed)
    }

    /// Newest first.
    pub fn versions(&self, id: &str) -> io::Result<Vec<Node>> {
        let mut v: Vec<_> = self.all()?.into_iter().filter(|n| n.system(KIND) == Some(&json!(KIND_VERSION)) && n.system(SRC_ID) == Some(&json!(id))).collect();
        v.sort_by_key(|n| std::cmp::Reverse((n.system(CAPTURED).and_then(Value::as_u64), n.id.clone())));
        Ok(v)
    }

    /// `None` when the latest version already holds identical bytes.
    pub fn capture_version(&self, id: &str, now: u64) -> io::Result<Option<Node>> {
        let src = self.live(id)?;
        let bytes = self.s.read(&content(id))?.ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        let rev = sha256_hex(&bytes);
        if self.versions(id)?.first().is_some_and(|v| v.system(SRC_REV) == Some(&json!(rev))) {
            return Ok(None);
        }
        if self.get(VERSION_ROOT)?.is_none() {
            let mut root = Node::new(VERSION_ROOT, VERSION_ROOT_NAME, NodeKind::Folder, now);
            root.system = Some(json!({ KIND: KIND_ROOT }));
            self.put_node(&root)?;
        }
        let vid = sha256_hex(format!("{id}:{rev}:{now}").as_bytes());
        let mut v = Node::new(&vid, &src.name, NodeKind::File, now);
        v.file_type = Some(TYPE_DOC.into());
        v.parent_id = Some(VERSION_ROOT.into());
        v.system = Some(json!({ KIND: KIND_VERSION, SRC_ID: id, SRC_REV: rev, CAPTURED: now, BYTE_LEN: bytes.len() }));
        self.s.write(&content(&vid), &bytes)?;
        self.put_node(&v)?;
        Ok(Some(v))
    }

    /// Captures the current content first, so a restore can itself be undone.
    pub fn restore_version(&self, id: &str, version: &str, now: u64) -> io::Result<()> {
        let mut node = self.live(id)?;
        let v = self.live(version)?;
        if v.system(SRC_ID) != Some(&json!(id)) {
            return Err(err(io::ErrorKind::InvalidInput, "version belongs to another file"));
        }
        let bytes = self.s.read(&content(version))?.ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        if v.system(SRC_REV) != Some(&json!(sha256_hex(&bytes))) {
            return Err(err(io::ErrorKind::InvalidData, "version hash mismatch"));
        }
        self.capture_version(id, now)?;
        self.s.write(&content(id), &bytes)?;
        node.modified_at = now;
        self.put(&node)
    }
}
