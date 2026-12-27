mod apply;

pub use apply::Changes;

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    io,
    sync::Arc,
};

use serde_json::json;

use super::{
    Captured, MANIFEST, MARKER, RECOVERED_EDITS, SyncState, VERSION_ROOT,
    manifest::{DIR, Entry, Manifest, Node, NodeKind, SETTINGS_KEY, meta_key},
    outbox::{Op, OpKind},
    version_node, version_root,
};
use crate::{
    block::sha256_hex,
    doc::{Document, Relation},
};

const CONFLICT: &str = "conflict-";
const RECOVERED: &str = " (Recovered deleted file)";
const GENERATION: &str = "generation";
const TYPE_DOC: &str = "myelin";
const TYPE_MEDIA: &str = "media";

pub type Lazy = Arc<dyn Fn() -> io::Result<Vec<u8>> + Send + Sync>;

#[derive(Clone)]
pub enum SnapFile {
    Bytes(Vec<u8>),
    Lazy(Lazy),
}

impl SnapFile {
    pub fn read(&self) -> io::Result<Cow<'_, [u8]>> {
        match self {
            Self::Bytes(b) => Ok(Cow::Borrowed(b)),
            Self::Lazy(f) => f().map(Cow::Owned),
        }
    }
}

/// The remote repository as the network layer found it; `records` are its metadata files by key.
#[derive(Clone)]
pub struct Snapshot {
    pub manifest: Manifest,
    pub records: HashMap<String, Vec<u8>>,
    pub marker: bool,
    pub files: HashMap<String, SnapFile>,
    pub sync: SyncState,
    /// Record keys the remote holds but could not be read.
    pub corrupt: Vec<String>,
}

pub struct Plan {
    pub snapshot: Snapshot,
    pub additions: HashMap<String, Vec<u8>>,
    pub deletions: Vec<String>,
}

#[derive(PartialEq)]
pub(crate) enum Kind {
    Doc,
    Media,
    Opaque,
}

pub(crate) fn kind(n: &Node) -> Kind {
    match n.file_type.as_deref() {
        None | Some(TYPE_DOC) => Kind::Doc,
        Some(TYPE_MEDIA) => Kind::Media,
        Some(_) => Kind::Opaque,
    }
}

// ponytail: the local store only reads `.myelin` and `.media`, so opaque types get an extension key no one reads yet.
pub(crate) fn file_key(n: &Node) -> String {
    format!(
        "{DIR}{}.{}",
        n.id,
        n.file_type.as_deref().unwrap_or(TYPE_DOC)
    )
}

fn bad(msg: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn revision(bytes: &[u8]) -> Option<String> {
    (!bytes.is_empty()).then(|| sha256_hex(bytes))
}

/// What the document in `ours` is to the one in `theirs`.
fn relation(ours: &[u8], theirs: &[u8]) -> io::Result<Relation> {
    if ours == theirs {
        return Ok(Relation::Same);
    }
    let lineage = |bytes| Document::load(bytes).map(|d| d.lineage()).map_err(bad);
    Ok(lineage(ours)?.relation(&lineage(theirs)?))
}

fn merge(existing: Option<&[u8]>, incoming: &[u8], replace: bool) -> io::Result<Vec<u8>> {
    if let Some(existing) = existing {
        Document::snapshot_payload(existing).map_err(bad)?;
        Document::snapshot_payload(incoming).map_err(bad)?;
        if !replace && incoming != existing {
            let mut d = Document::load(existing).map_err(bad)?;
            d.apply_snapshot(incoming).map_err(bad)?;
            return Ok(d.encode());
        }
    }
    Document::validate_snapshot(incoming).map_err(bad)?;
    Ok(incoming.to_vec())
}

fn set_live(m: &mut Manifest, id: &str, node: Node, restored: Option<String>) {
    let (kept, extra) = match m.entries.get(id) {
        Some(Entry::Live {
            restored_from,
            extra,
            ..
        }) => (restored_from.clone(), extra.clone()),
        _ => (None, Default::default()),
    };
    let mut e = Entry::live(node, restored.or(kept));
    if let Entry::Live { extra: x, .. } = &mut e {
        *x = extra;
    }
    m.entries.insert(id.into(), e);
}

// Citing the tombstone lets every other device accept the restore.
fn restore(m: &mut Manifest, id: &str, node: Node) {
    let from = m.deletion_id(id).map(str::to_owned);
    set_live(m, id, node, from);
}

// ponytail: legacy named this in local time; UTC keeps it pure, so the minute can differ by the user's offset.
fn stamp(ms: u64) -> String {
    let min = ms / 60_000;
    let z = (min / 1440) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + (month <= 2) as i64;
    format!(
        "{year:04}{month:02}{day:02}{:02}{:02}",
        min / 60 % 24,
        min % 60
    )
}

fn conflicted_name(name: &str, ms: u64) -> String {
    let suffix = format!(" (Conflicted copy {})", stamp(ms));
    match name.rfind('.').filter(|i| *i > 0 && i + 1 < name.len()) {
        Some(i) => format!("{}{suffix}{}", &name[..i], &name[i..]),
        None => format!("{name}{suffix}"),
    }
}

/// Applies queued ops onto `m`, a tombstone yielding only to a restore that cites it.
pub fn replay(m: &mut Manifest, local: &Manifest, ops: &[Op]) -> io::Result<()> {
    // Shared by a run of deletions; anything that can move or add nodes drops it.
    let mut children = None;
    for op in ops {
        let id = op.node_id.as_deref().unwrap_or("");
        match &op.kind {
            OpKind::UpsertNode | OpKind::PushNote { .. } => {
                children = None;
                let Some(Entry::Live { restored_from, .. }) = local.entries.get(id) else {
                    continue;
                };
                if let Some(d) = m.deletion_id(id) {
                    if restored_from.as_deref() != Some(d) {
                        continue;
                    }
                    m.entries.remove(id);
                }
                let mut pending = vec![id.to_owned()];
                let mut seen = HashSet::new();
                while let Some(cur) = pending.pop() {
                    if !seen.insert(cur.clone()) {
                        return Err(bad("Repository folder ancestry contains a cycle"));
                    }
                    let Some(node) = local.node(&cur).filter(|_| m.deletion_id(&cur).is_none())
                    else {
                        continue;
                    };
                    let mut node = node.clone();
                    if let Some(p) = node.parent_id.clone().filter(|p| m.node(p).is_none()) {
                        if local.node(&p).is_none() || m.deletion_id(&p).is_some() {
                            node.parent_id = None;
                        } else {
                            pending.push(p);
                        }
                    }
                    set_live(
                        m,
                        &cur,
                        node,
                        if cur == id {
                            restored_from.clone()
                        } else {
                            None
                        },
                    );
                }
            }
            OpKind::DeleteNode => {
                let map = children.get_or_insert_with(|| m.children());
                for i in m.subtree_in(map, id) {
                    m.entries
                        .insert(i.clone(), Entry::deleted(&i, &op.queue_revision));
                }
            }
            OpKind::SyncSetting(k) => m.settings.set(*k, local.settings.get(*k)),
        }
    }
    Ok(())
}

/// What to upload so `remote` absorbs the captured ops; `generation` supplies a fresh id when anything changed.
pub fn plan(
    captured: &Captured,
    mut remote: Snapshot,
    generation: impl FnOnce() -> String,
) -> io::Result<Plan> {
    if remote.corrupt.iter().any(|k| k == SETTINGS_KEY) {
        remote.manifest.settings = captured.manifest.settings.clone();
    }
    let previous = remote.manifest.clone();
    let previous_records = std::mem::take(&mut remote.records);
    replay(&mut remote.manifest, &captured.manifest, &captured.outbox)?;
    let mut additions = HashMap::new();
    for op in &captured.outbox {
        let OpKind::PushNote {
            base_file_revision,
            replace_file,
        } = &op.kind
        else {
            continue;
        };
        let Some(src) = op.node_id.as_deref() else {
            continue;
        };
        let Some(mut node) = captured.manifest.node(src).cloned() else {
            continue;
        };
        let mut id = src.to_owned();
        let k = kind(&node);
        // Media is named by content, so it comes back under its own id, never as a recovered copy.
        if k == Kind::Media && remote.manifest.node(&id).is_none() {
            restore(&mut remote.manifest, &id, node.clone());
        }
        let deleted =
            remote.manifest.node(&id).is_none() && remote.manifest.deletion_id(&id).is_some();
        let relation = match (remote.files.get(&id), captured.files.get(src)) {
            (Some(old), Some(local)) if k == Kind::Doc => relation(local, &old.read()?)?,
            _ => Relation::Same,
        };
        let replaced = matches!(relation, Relation::Older | Relation::Unrelated);
        // Either way the edits have no document to go into, and become a note of their own.
        let recovered = deleted || replaced;
        if recovered {
            id = format!("{CONFLICT}{}", op.queue_revision);
            node.id = id.clone();
            node.name
                .push_str(if deleted { RECOVERED } else { RECOVERED_EDITS });
            if node
                .parent_id
                .as_deref()
                .is_some_and(|p| remote.manifest.node(p).is_none())
            {
                node.parent_id = None;
            }
            set_live(&mut remote.manifest, &id, node.clone(), None);
        } else if remote.manifest.node(&id).is_none() {
            continue;
        }
        let local = captured
            .files
            .get(src)
            .ok_or_else(|| bad("Queued repository file is missing"))?;
        let mut overwritten = None;
        let old = remote.files.get(&id).map(SnapFile::read).transpose()?;
        let old = old.as_deref();
        let replacement = recovered || *replace_file || k == Kind::Media;
        let bytes = if k == Kind::Doc {
            let restored = relation == Relation::Newer;
            // Edits that the restoring device never had would be gone.
            if let (true, Some(old)) = (restored, old)
                && captured.synced.get(&id) != remote.sync.file_revisions.get(&id)
            {
                let version = version_node(&node, old, node.modified_at);
                let manifest = &mut remote.manifest;
                if manifest.node(VERSION_ROOT).is_none() {
                    set_live(manifest, VERSION_ROOT, version_root(node.modified_at), None);
                }
                set_live(manifest, &version.id, version.clone(), None);
                additions.insert(file_key(&version), old.to_vec());
                overwritten = Some((version.id, SnapFile::Bytes(old.to_vec())));
            }
            merge(old, local, recovered || restored)?
        } else {
            let old = old.unwrap_or_default();
            if !replacement && *base_file_revision != revision(old) && *old != **local {
                let cid = format!("{CONFLICT}{}", op.queue_revision);
                let mut copy = node.clone();
                copy.id = cid.clone();
                copy.name = conflicted_name(&node.name, node.modified_at);
                match previous.entries.get(&id) {
                    Some(e) => remote.manifest.entries.insert(id.clone(), e.clone()),
                    None => remote.manifest.entries.remove(&id),
                };
                additions.insert(file_key(&copy), local.clone());
                remote
                    .manifest
                    .entries
                    .insert(cid.clone(), Entry::live(copy, None));
                remote.files.insert(cid, SnapFile::Bytes(local.clone()));
                continue;
            }
            local.clone()
        };
        if old.unwrap_or_default() != bytes {
            additions.insert(file_key(&node), bytes.clone());
        }
        remote.files.insert(id, SnapFile::Bytes(bytes));
        remote.files.extend(overwritten);
    }
    let mut deletions = Vec::new();
    for n in previous.live() {
        if n.kind == NodeKind::File && remote.manifest.node(&n.id).is_none() {
            deletions.push(file_key(n));
            remote.files.remove(&n.id);
        }
    }
    let mut records = previous_records.clone();
    for id in previous
        .entries
        .keys()
        .chain(remote.manifest.entries.keys())
    {
        let next = remote.manifest.entries.get(id);
        if let (Some(e), true) = (next, previous.entries.get(id) != next) {
            records.insert(meta_key(id), serde_json::to_vec(e)?);
        }
    }
    records.insert(
        SETTINGS_KEY.into(),
        serde_json::to_vec(&remote.manifest.settings)?,
    );
    for (k, v) in &records {
        if previous_records.get(k) != Some(v) {
            additions.insert(k.clone(), v.clone());
        }
    }
    if !remote.marker {
        additions.insert(MANIFEST.into(), MARKER.to_vec());
    }
    remote.marker = true;
    if !additions.is_empty() || !deletions.is_empty() {
        remote
            .manifest
            .settings
            .extra
            .insert(GENERATION.into(), json!(generation()));
        let st = serde_json::to_vec(&remote.manifest.settings)?;
        records.insert(SETTINGS_KEY.into(), st.clone());
        additions.insert(SETTINGS_KEY.into(), st);
    }
    remote.records = records;
    Ok(Plan {
        snapshot: remote,
        additions,
        deletions,
    })
}
