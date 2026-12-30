//! Takes over a repository the Tauri app left, before anything here opens it.
//!
//! The two apps share `manifest.json`, `repository.json` and `files`, and nothing else: each keeps
//! its own journal, pending edits, sync state and upload queue, some under the same name.
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::Path,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    DOC_EXT, MANIFEST, OUTBOX, Repository, RepositoryConfig, SYNC, Storage, TYPE_DOC,
    manifest::{DIR, Manifest, SETTINGS_KEY, Settings, is_record},
    outbox::Op,
    read_json,
    storage::{JOURNAL, write_atomic},
};
use crate::doc::Document;

/// Canvases as they were before the Tauri app converted them.
pub(super) const ORIGINALS: &str = ".before-version-1";
/// Edits the Tauri app had not folded into their notes yet.
pub(super) const UPDATES: &str = ".native-updates";

const MARKER: &str = ".handoff.json";
const VERSION: u32 = 1;
/// Below `repositories`: what was taken out of use, never deleted.
const ASIDE: &str = ".tauri-handoff";
/// Below `repositories`: a move into `local` that the Tauri app has not finished.
const TAURI_MOVE: &str = ".local-move";
const TAURI_JOURNAL: &str = ".native-journal.json";
const TAURI_SYNC: &str = ".native-sync.json";
const TAURI_RECOVERY: &str = ".native-recovery-error";
const LEGACY_DOC: &str = "mcanvas";
const META: &str = ".meta.json";

/// The Tauri app's own bookkeeping, in the order it is set aside. The journal goes after the edits,
/// since it says which of them no longer count. `TAURI_SYNC` is last because every library that app
/// opened has it, so a takeover stopped halfway is still recognised.
const TAURI_STATE: [&str; 6] = [
    UPDATES,
    TAURI_JOURNAL,
    ".native-media-unused.json",
    ".converting",
    "outbox.json.sync-status.json",
    TAURI_SYNC,
];

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Marker {
    version: u32,
    /// The Tauri app's copy was set aside, so the repository is empty until the first download.
    #[serde(default)]
    from_remote: bool,
}

#[derive(Deserialize)]
struct Journal {
    #[serde(default)]
    metadata: Vec<Write>,
    files: Vec<Write>,
    #[serde(default)]
    sync: Option<Value>,
    #[serde(default)]
    updates: Vec<Update>,
}

#[derive(Deserialize)]
struct Write {
    name: String,
    #[serde(default)]
    staged: bool,
    #[serde(default)]
    converted: bool,
    #[serde(default)]
    bytes: Option<String>,
}

#[derive(Deserialize)]
struct Update {
    node_id: String,
    id: String,
    bytes: String,
}

#[derive(PartialEq)]
enum Queue {
    Empty,
    Tauri,
    Native,
    Unknown,
}

fn blocked(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

/// Must succeed before the repository of `config` below `data` is opened. An error leaves every
/// note, edit and queue where it was, and says what to do.
pub fn adopt(data: &Path, config: &RepositoryConfig) -> io::Result<()> {
    if *config == RepositoryConfig::Unsupported {
        return Err(blocked(
            "this library syncs with a service that this version of Myelin cannot use yet, such as \
             Google Drive. Its notes are unchanged on this device and in that service",
        ));
    }
    let _lock = lock(&data.join("repositories"))?;
    let relative = config.storage_dir();
    let dir = data.join(&relative);
    let mut folder = data.to_owned();
    for part in relative.split('/') {
        folder.push(part);
        no_link(&folder)?;
    }
    no_link(&data.join("repositories").join(ASIDE))?;
    for name in [
        "files",
        MARKER,
        MANIFEST,
        SETTINGS_KEY,
        OUTBOX,
        SYNC,
        JOURNAL,
    ] {
        no_link(&dir.join(name))?;
    }
    let mut state = Vec::new();
    for name in TAURI_STATE.into_iter().chain([TAURI_RECOVERY]) {
        no_link(&dir.join(name))?;
        if dir.join(name).exists() {
            state.push(name);
        }
    }
    let marker: Option<Marker> = match read(&dir.join(MARKER))? {
        Some(bytes) => Some(
            serde_json::from_slice(&bytes)
                .ok()
                .filter(|marker: &Marker| marker.version == VERSION)
                .ok_or_else(|| {
                    blocked(format!(
                        "{} was written by a newer version of Myelin, or is damaged",
                        dir.join(MARKER).display()
                    ))
                })?,
        ),
        None => None,
    };
    let queue = queue(read(&dir.join(OUTBOX))?.as_deref());
    if queue == Queue::Unknown {
        return Err(blocked(format!(
            "{} is not in a format this version of Myelin knows. It was left as it is",
            dir.join(OUTBOX).display()
        )));
    }
    let tauri = !state.is_empty() || queue == Queue::Tauri;
    let aside = data
        .join("repositories")
        .join(ASIDE)
        .join(relative.trim_start_matches("repositories/"));
    let tracked = *config != RepositoryConfig::Local;

    if !tracked && marker.is_none() && (tauri || !dir.join(MANIFEST).exists()) {
        no_unmoved_library(data)?;
    }
    if !tauri {
        if tracked && marker.is_none() {
            let blank = queue == Queue::Empty && !dir.join(SYNC).exists();
            if blank && has_notes(&dir)? {
                return Err(blocked(format!(
                    "{} holds notes, but nothing that says which app they are from or what was \
                     synced. It was left as it is",
                    dir.display()
                )));
            }
            if blank && !dir.join(MANIFEST).exists() && aside.exists() {
                // Stopped between setting the copy aside and saying so.
                return mark(&dir, true);
            }
        }
        return Ok(());
    }

    let ours = queue == Queue::Native
        || dir.join(JOURNAL).exists()
        || (tracked && (marker.is_some() || dir.join(SYNC).exists()));
    if ours {
        return Err(blocked(format!(
            "both this app and the earlier Myelin app have unfinished work in {}. It was left as \
             it is. Move the folder to another place to go on",
            dir.display()
        )));
    }
    if tracked {
        // Nothing in the copy says which of its notes the remote has. Opened as it is, its first
        // sync would upload notes whose upload was given up, and keep unsent edits unseen.
        set_aside(&dir, &aside)?;
        return mark(&dir, true);
    }
    take_over_local(&dir, &aside, queue)?;
    mark(&dir, false)
}

// Two instances of the app may start together. `None` when there is nothing to take over.
fn lock(repositories: &Path) -> io::Result<Option<fs::File>> {
    let path = repositories.join(".handoff.lock");
    no_link(repositories)?;
    no_link(&path)?;
    if !repositories.exists() {
        return Ok(None);
    }
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.lock() {
        // Android, where the app only ever runs once.
        Err(e) if e.kind() == io::ErrorKind::Unsupported => {}
        r => r?,
    }
    Ok(Some(file))
}

fn mark(dir: &Path, from_remote: bool) -> io::Result<()> {
    let marker = Marker {
        version: VERSION,
        from_remote,
    };
    write(&dir.join(MARKER), &serde_json::to_vec(&marker)?)
}

impl<S: Storage> Repository<S> {
    /// Whether this holds nothing yet because the Tauri app's copy was set aside. Until the first
    /// sync it must not be shown as an empty library, nor edited as one.
    pub fn awaits_remote(&self) -> io::Result<bool> {
        Ok(self.sync.head_revision.is_none()
            && read_json::<Marker, _>(&self.s, MARKER)?
                .is_some_and(|marker| marker.from_remote))
    }
}

fn no_link(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(found) if found.file_type().is_symlink() => Err(blocked(format!(
            "{} is a link, which Myelin does not follow",
            path.display()
        ))),
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        r => r.map(Some),
    }
}

/// Durable, unlike a storage write: what it replaces is taken out of use right after.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic(path, bytes)?;
    // Windows only flushes a file that is open for writing.
    fs::OpenOptions::new().write(true).open(path)?.sync_all()?;
    sync_dir(path)
}

fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(dir) = path.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn names(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    let mut names = entries
        .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    Ok(names)
}

/// Moves `from` to `to`, or next to it when an earlier takeover already left something there.
fn set_aside(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut free = to.to_owned();
    let mut n = 1;
    while free.symlink_metadata().is_ok() {
        n += 1;
        let mut name = to.as_os_str().to_owned();
        name.push(format!("~{n}"));
        free = name.into();
    }
    fs::rename(from, &free)?;
    sync_dir(&free)?;
    sync_dir(from)
}

/// Whose upload queue it is. The kinds the two apps write have no name in common.
fn queue(bytes: Option<&[u8]>) -> Queue {
    let Some(bytes) = bytes else {
        return Queue::Empty;
    };
    let Ok(ops) = serde_json::from_slice::<Vec<Value>>(bytes) else {
        return Queue::Unknown;
    };
    let tauri = |op: &Value| match op["kind"].as_str() {
        Some("push-note" | "upsert-manifest-node" | "delete-manifest-node") => {
            op["nodeId"].is_string()
        }
        Some(
            "sync-custom-colors" | "sync-tag-registry" | "sync-pen-presets" | "sync-flag-types"
            | "sync-live-secret",
        ) => true,
        _ => false,
    };
    if ops.is_empty() {
        Queue::Empty
    } else if ops.iter().all(tauri) {
        Queue::Tauri
    } else if serde_json::from_slice::<Vec<Op>>(bytes).is_ok() {
        Queue::Native
    } else {
        Queue::Unknown
    }
}

fn is_note_file(name: &str) -> bool {
    !name.starts_with('.')
        && [META, DOC_EXT, ".media"]
            .iter()
            .any(|end| name.ends_with(end))
}

fn has_notes(dir: &Path) -> io::Result<bool> {
    Ok(names(&dir.join("files"))?
        .iter()
        .any(|name| is_note_file(name)))
}

/// Up to version 0.4.7 the Tauri app kept its local library in the data folder itself.
fn no_unmoved_library(data: &Path) -> io::Result<()> {
    let customized = |settings: Settings| {
        let empty = Settings::default();
        settings.colors != empty.colors
            || settings.tag_registry != empty.tag_registry
            || settings.pen_presets != empty.pen_presets
            || settings.flag_types != empty.flag_types
    };
    let found = data.join("repositories").join(TAURI_MOVE).exists()
        || has_notes(data)?
        || [UPDATES, TAURI_JOURNAL, TAURI_RECOVERY]
            .iter()
            .any(|name| data.join(name).exists())
        || lists_notes(data)?
        || read(&data.join(SETTINGS_KEY))?
            .is_some_and(|bytes| serde_json::from_slice(&bytes).map_or(true, customized));
    if found {
        return Err(blocked(format!(
            "the notes of the earlier Myelin app are still in {}. Open that app once, in a \
             version newer than 0.4.7, so it moves them to {}. Nothing was changed",
            data.display(),
            data.join("repositories/local").display()
        )));
    }
    Ok(())
}

/// Whether `manifest.json` names the notes itself, as it did before each had its own record.
fn lists_notes(dir: &Path) -> io::Result<bool> {
    let manifest: Value = read(&dir.join(MANIFEST))?
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    Ok(manifest["nodes"]
        .as_object()
        .is_some_and(|nodes| !nodes.is_empty()))
}

/// Brings the Tauri app's unfinished local work into the shared files, then takes its bookkeeping
/// out of use. There is no other copy of a local library, so whatever cannot be read stops this.
/// Every step can run again.
fn take_over_local(dir: &Path, aside: &Path, queue: Queue) -> io::Result<()> {
    let unread = |what: String| {
        blocked(format!(
            "{what}. The library in {} was not taken over. Open it in the earlier Myelin app to \
             repair it",
            dir.display()
        ))
    };
    if let Some(problem) = read(&dir.join(TAURI_RECOVERY))? {
        return Err(unread(String::from_utf8_lossy(&problem).into_owned()));
    }
    let manifest = read(&dir.join(MANIFEST))?.unwrap_or_default();
    let version = serde_json::from_slice::<Value>(&manifest)
        .ok()
        .and_then(|manifest| manifest["version"].as_u64());
    if version.is_some_and(|version| version > 4) || lists_notes(dir)? {
        return Err(unread("Its format is not the one both apps share".into()));
    }
    let journal: Option<Journal> = read(&dir.join(TAURI_JOURNAL))?
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()
        .map_err(|_| unread("Its last change cannot be read".into()))?;
    let pending = pending_after(dir, journal.as_ref())
        .map_err(|e| unread(format!("Its last change cannot be read ({e})")))?;

    // Everything is read and checked before the first write.
    let mut records = HashMap::new();
    for name in names(&dir.join("files"))? {
        let key = format!("{DIR}{name}");
        if is_record(&key) && !name.starts_with('.') {
            no_link(&dir.join(&key))?;
            records.extend(read(&dir.join(&key))?.map(|bytes| (key, bytes)));
        }
    }
    records.extend(read(&dir.join(SETTINGS_KEY))?.map(|bytes| (SETTINGS_KEY.into(), bytes)));
    let mut marker_written = false;
    for (name, bytes) in &pending.metadata {
        if name == MANIFEST {
            marker_written = true;
        } else {
            records.insert(name.clone(), bytes.clone());
        }
    }
    if !records.is_empty() && !records.contains_key(SETTINGS_KEY) {
        return Err(unread(format!("{SETTINGS_KEY} is missing")));
    }
    let (manifest, corrupt) = Manifest::from_records(&records);
    if !corrupt.is_empty() {
        return Err(unread(format!("{} cannot be read", corrupt.join(", "))));
    }
    let sync = match pending.sync {
        Some(sync) => sync,
        None => match read(&dir.join(TAURI_SYNC))? {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| unread(format!("{TAURI_SYNC} cannot be read")))?,
            None => Value::Null,
        },
    };
    let given_up = |id: &str| sync["unconverted"].get(id).is_some();
    let old = manifest
        .live()
        .filter(|node| node.file_type.as_deref() == Some(LEGACY_DOC) && !given_up(&node.id))
        .count();
    if old > 0 {
        return Err(unread(format!(
            "{old} of its notes are still in the old format and have to be converted there first"
        )));
    }

    let mut folded = Vec::new();
    for (id, updates) in &pending.updates {
        // Those of deleted notes, and of notes that could not be converted, are only set aside.
        if manifest
            .node(id)
            .is_none_or(|node| node.file_type.as_deref() != Some(TYPE_DOC))
        {
            continue;
        }
        let problem = || {
            let name = manifest.node(id).map_or(id.as_str(), |node| &node.name);
            unread(format!("The unsaved edits of \"{name}\" cannot be read"))
        };
        let file = format!("{id}{DOC_EXT}");
        let base = match pending.files.get(&file) {
            Some(bytes) => bytes.clone(),
            None => read(&dir.join("files").join(&file))?,
        };
        let mut doc = base
            .and_then(|bytes| Document::load(&bytes).ok())
            .ok_or_else(problem)?;
        for update in updates {
            if !update.is_empty() {
                doc.apply_snapshot(update).map_err(|_| problem())?;
            }
        }
        folded.push((file, doc.encode()));
    }

    for (name, bytes) in &pending.files {
        let path = dir.join("files").join(name);
        match bytes {
            Some(bytes) => write(&path, bytes)?,
            None if path.exists() => fs::remove_file(&path)?,
            None => {}
        }
    }
    for (file, bytes) in folded {
        write(&dir.join("files").join(file), &bytes)?;
    }
    for (name, bytes) in pending.metadata {
        write(&dir.join(name), &bytes)?;
    }
    if marker_written || version.is_none() {
        write(&dir.join(MANIFEST), super::MARKER)?;
    }
    if queue == Queue::Tauri {
        set_aside(&dir.join(OUTBOX), &aside.join(OUTBOX))?;
    }
    for name in TAURI_STATE {
        if dir.join(name).exists() {
            set_aside(&dir.join(name), &aside.join(name))?;
        }
    }
    Ok(())
}

/// What the journal and the unsaved edits still have to change.
struct Pending {
    /// By name in `files`. `None` removes the file.
    files: BTreeMap<String, Option<Vec<u8>>>,
    metadata: BTreeMap<String, Vec<u8>>,
    sync: Option<Value>,
    /// By note.
    updates: BTreeMap<String, Vec<Vec<u8>>>,
}

/// Works out what replaying `journal` leaves, by the Tauri app's rules (`apply_journal` in its
/// `store.rs`), without changing anything.
fn pending_after(dir: &Path, journal: Option<&Journal>) -> io::Result<Pending> {
    let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_owned());
    let safe = |name: &str| {
        !name.is_empty()
            && !matches!(name, "." | "..")
            && (name.bytes())
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    let decode = |bytes: &str| STANDARD.decode(bytes).map_err(|_| invalid("bad bytes"));
    let headed = |bytes: &[u8]| bytes.starts_with(b"MYELIN");

    let mut updates: BTreeMap<String, Vec<(String, Vec<u8>)>> = BTreeMap::new();
    for id in names(&dir.join(UPDATES))? {
        let folder = dir.join(UPDATES).join(&id);
        no_link(&folder)?;
        for name in names(&folder)? {
            if name.ends_with(".update") {
                no_link(&folder.join(&name))?;
                let bytes = fs::read(folder.join(&name))?;
                updates.entry(id.clone()).or_default().push((name, bytes));
            }
        }
    }
    let mut pending = Pending {
        files: BTreeMap::new(),
        metadata: BTreeMap::new(),
        sync: None,
        updates: BTreeMap::new(),
    };
    if let Some(journal) = journal {
        for file in &journal.files {
            if !safe(&file.name) {
                return Err(invalid("bad file name"));
            }
            let path = dir.join("files").join(&file.name);
            let staged = dir.join(format!("files/.{}.journal.tmp", file.name));
            no_link(&path)?;
            no_link(&staged)?;
            let bytes = match &file.bytes {
                Some(bytes) => Some(decode(bytes)?),
                // Already in place when an earlier replay was stopped.
                None if file.staged => Some(match read(&staged)? {
                    Some(bytes) => bytes,
                    None => read(&path)?.ok_or_else(|| invalid("a staged file is missing"))?,
                }),
                None => None,
            };
            if let Some(id) = file.name.strip_suffix(DOC_EXT) {
                // The new file has those edits in it, or takes their place.
                match &bytes {
                    Some(bytes) if !file.converted => {
                        if let Some(updates) = updates.get_mut(id) {
                            updates.retain(|(_, update)| headed(update) != headed(bytes));
                        }
                    }
                    _ => drop(updates.remove(id)),
                }
            }
            pending.files.insert(file.name.clone(), bytes);
        }
        for update in &journal.updates {
            if !safe(&update.node_id) || !safe(&update.id) {
                return Err(invalid("bad edit name"));
            }
            let name = format!("{}.update", update.id);
            let of_note = updates.entry(update.node_id.clone()).or_default();
            of_note.retain(|(other, _)| *other != name);
            of_note.push((name, decode(&update.bytes)?));
        }
        for record in &journal.metadata {
            let known = record.name == MANIFEST
                || record.name == SETTINGS_KEY
                || (is_record(&record.name) && safe(&record.name[DIR.len()..]));
            if !known {
                return Err(invalid("bad record name"));
            }
            let bytes = record.bytes.as_deref().ok_or_else(|| invalid("no bytes"))?;
            pending.metadata.insert(record.name.clone(), decode(bytes)?);
        }
        pending.sync = journal.sync.clone();
    }
    pending.updates = (updates.into_iter())
        .filter(|(_, updates)| !updates.is_empty())
        .map(|(id, updates)| (id, updates.into_iter().map(|(_, bytes)| bytes).collect()))
        .collect();
    Ok(pending)
}
