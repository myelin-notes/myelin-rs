//! Read-only access to a Tauri repository directory, as Tauri would see it after opening it.
use crate::{Media, media::digest, output::rust_record};
use base64::{Engine, engine::general_purpose::STANDARD};
use myelin_core::repository::Entry;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

const JOURNAL: &str = ".native-journal.json";
const UPDATES: &str = ".native-updates";
const META: &str = ".meta.json";
pub(crate) const SETTINGS: &str = "repository.json";

/// Why nothing in a repository was converted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum RepositoryRefused {
    NotARepository,
    RecoveryRequired,
    /// A `manifest.json` from before sidecar metadata, which current Tauri would overwrite.
    LegacyManifest,
    UnknownVersion,
    BadJournal,
    Symlink,
}

#[derive(Debug)]
pub enum OpenError {
    Refused(RepositoryRefused),
    Io(io::Error),
}

impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        // `check` reports a symlink or a non-file this way.
        match error.kind() {
            io::ErrorKind::InvalidData => Self::Refused(RepositoryRefused::Symlink),
            _ => Self::Io(error),
        }
    }
}

impl From<RepositoryRefused> for OpenError {
    fn from(refused: RepositoryRefused) -> Self {
        Self::Refused(refused)
    }
}

#[derive(Deserialize)]
struct Journal {
    #[serde(default)]
    metadata: Vec<JournalWrite>,
    files: Vec<JournalWrite>,
    #[serde(default)]
    updates: Vec<JournalUpdate>,
}

#[derive(Deserialize)]
struct JournalWrite {
    name: String,
    #[serde(default)]
    staged: bool,
    bytes: Option<String>,
}

#[derive(Deserialize)]
struct JournalUpdate {
    node_id: String,
    id: String,
    bytes: String,
}

/// What the pending journal will put at a path.
enum Pending {
    Bytes(Vec<u8>),
    Staged(String),
    Deleted,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Canvas,
    Version {
        of: String,
    },
    /// Content no readable metadata claims.
    Unlisted,
    BadMetadata,
}

#[derive(Debug)]
pub struct Listed {
    /// A file name in the repository; print [`label`] instead.
    pub id: String,
    pub item: Item,
    /// The `files/<id>.meta.json` record of a canvas or version.
    pub record: Option<Value>,
    /// SHA-256 of that file.
    pub(crate) metadata: Option<String>,
}

#[derive(Debug, Default)]
pub struct Listing {
    /// Sorted by id.
    pub documents: Vec<Listed>,
    /// Metadata of folders and deleted nodes, copied as they are.
    pub records: Vec<(String, Value)>,
    /// Files that are not canvases, which are not converted or copied.
    pub other_files: usize,
}

/// SHA-256 of each input of one document, `None` for a file that is not there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Fingerprint(pub BTreeMap<String, Option<String>>);

pub struct Source {
    pub base: Option<Vec<u8>>,
    pub updates: Vec<Vec<u8>>,
    pub fingerprint: Fingerprint,
}

pub struct Repository {
    root: PathBuf,
    journal: Option<String>,
    pending: HashMap<String, Pending>,
    /// Documents whose stored deltas the journal removes.
    folded: HashSet<String>,
    deltas: HashMap<String, BTreeMap<String, Vec<u8>>>,
}

/// Tauri's rule for a name that is safe as one path component.
pub(crate) fn valid_component(name: &str) -> bool {
    !matches!(name, "" | "." | "..")
        && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// An id as it may be printed: other file names could carry a note's title.
pub fn label(id: &str) -> String {
    let generated = |s: &str| {
        matches!(s.len(), 36 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
    };
    if generated(id.strip_prefix("conflict-").unwrap_or(id)) {
        id.into()
    } else {
        format!("unnamed-{}", &digest(id.as_bytes())[..12])
    }
}

impl Repository {
    pub fn open(root: &Path) -> Result<Self, OpenError> {
        let root = fs::canonicalize(root).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => RepositoryRefused::NotARepository.into(),
            _ => OpenError::Io(error),
        })?;
        let mut repository = Self {
            root,
            journal: None,
            pending: HashMap::new(),
            folded: HashSet::new(),
            deltas: HashMap::new(),
        };
        // Either may be a directory entry of any kind; its presence is what counts.
        let present = |name: &str| repository.root.join(name).symlink_metadata().is_ok();
        if present(".native-recovery-error") {
            return Err(RepositoryRefused::RecoveryRequired.into());
        }
        let files = repository.directory("files")?;
        repository.directory(UPDATES)?;
        if let Some(bytes) = repository.disk(JOURNAL)? {
            repository.journal = Some(digest(&bytes));
            repository
                .replay(&bytes)
                .ok_or(RepositoryRefused::BadJournal)?;
        }
        match repository.read("manifest.json")? {
            Some(bytes) => {
                let marker: Value = serde_json::from_slice(&bytes)
                    .map_err(|_| RepositoryRefused::UnknownVersion)?;
                match marker["version"].as_u64() {
                    Some(4) => {}
                    Some(1..=3) => {
                        if marker["nodes"].as_object().is_some_and(|n| !n.is_empty()) {
                            return Err(RepositoryRefused::LegacyManifest.into());
                        }
                    }
                    _ => return Err(RepositoryRefused::UnknownVersion.into()),
                }
            }
            None if files.is_none() => return Err(RepositoryRefused::NotARepository.into()),
            None => {}
        }
        Ok(repository)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The effect of Tauri's `apply_journal`, in its order, kept in memory. `None` if Tauri
    /// could not replay it.
    fn replay(&mut self, bytes: &[u8]) -> Option<()> {
        let journal: Journal = serde_json::from_slice(bytes).ok()?;
        for write in journal.files {
            if !valid_component(&write.name) {
                return None;
            }
            let path = format!("files/{}", write.name);
            if let Some(bytes) = write.bytes {
                let bytes = STANDARD.decode(bytes).ok()?;
                self.pending.insert(path, Pending::Bytes(bytes));
            } else if write.staged {
                let staged = format!("files/.{}.journal.tmp", write.name);
                // A missing staging file was already renamed by an interrupted replay.
                if self.root.join(&staged).symlink_metadata().is_ok() {
                    self.pending.insert(path, Pending::Staged(staged));
                }
            } else {
                self.pending.insert(path, Pending::Deleted);
            }
            if let Some(id) = write.name.strip_suffix(".myelin") {
                self.folded.insert(id.into());
            }
        }
        for update in journal.updates {
            if !valid_component(&update.node_id) || !valid_component(&update.id) {
                return None;
            }
            let bytes = STANDARD.decode(update.bytes).ok()?;
            let deltas = self.deltas.entry(update.node_id).or_default();
            deltas.insert(format!("{}.update", update.id), bytes);
        }
        for write in journal.metadata {
            let sidecar = (write.name.strip_prefix("files/"))
                .and_then(|n| n.strip_suffix(META))
                .is_some_and(valid_component);
            if !sidecar && write.name != SETTINGS && write.name != "manifest.json" {
                return None;
            }
            let bytes = STANDARD.decode(write.bytes?).ok()?;
            self.pending.insert(write.name, Pending::Bytes(bytes));
        }
        Some(())
    }

    /// `false` when there is nothing there. A symlink anywhere below the root is `InvalidData`.
    fn check(&self, relative: &str, directory: bool) -> io::Result<bool> {
        let mut path = self.root.clone();
        let mut parts = relative.split('/').peekable();
        while let Some(part) = parts.next() {
            path.push(part);
            let kind = match path.symlink_metadata() {
                Ok(metadata) => metadata.file_type(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e),
            };
            let as_expected = if parts.peek().is_some() || directory {
                kind.is_dir()
            } else {
                kind.is_file()
            };
            if !as_expected {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        Ok(true)
    }

    fn disk(&self, relative: &str) -> io::Result<Option<Vec<u8>>> {
        if !self.check(relative, false)? {
            return Ok(None);
        }
        fs::read(self.root.join(relative)).map(Some)
    }

    /// A file as it will be once the journal is replayed.
    pub(crate) fn read(&self, relative: &str) -> io::Result<Option<Vec<u8>>> {
        match self.pending.get(relative) {
            Some(Pending::Bytes(bytes)) => Ok(Some(bytes.clone())),
            Some(Pending::Staged(staged)) => self.disk(staged),
            Some(Pending::Deleted) => Ok(None),
            None => self.disk(relative),
        }
    }

    /// Names in a directory on disk; names that are not UTF-8 are replaced, so never found again.
    fn directory(&self, relative: &str) -> io::Result<Option<Vec<String>>> {
        if !self.check(relative, true)? {
            return Ok(None);
        }
        fs::read_dir(self.root.join(relative))?
            .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<_>>()
            .map(Some)
    }

    pub fn list(&self) -> io::Result<Listing> {
        let mut names: BTreeSet<String> = self
            .directory("files")?
            .unwrap_or_default()
            .into_iter()
            .collect();
        for (path, pending) in &self.pending {
            if let Some(name) = path.strip_prefix("files/") {
                match pending {
                    Pending::Deleted => names.remove(name),
                    _ => names.insert(name.into()),
                };
            }
        }
        let mut listing = Listing::default();
        let mut claimed = HashSet::new();
        let add = |listing: &mut Listing, id: &str, item, found: Option<(Value, String)>| {
            let (record, metadata) = found.unzip();
            listing.documents.push(Listed {
                id: id.into(),
                item,
                record,
                metadata,
            });
        };
        for name in &names {
            let Some(id) = name.strip_suffix(META) else {
                continue;
            };
            let record = match self.read(&format!("files/{name}")) {
                Ok(Some(bytes)) => (serde_json::from_slice::<Value>(&bytes).ok())
                    .map(|record| (record, digest(&bytes))),
                Err(e) if e.kind() != io::ErrorKind::InvalidData => return Err(e),
                _ => None,
            };
            let record = record.filter(|(r, _)| {
                // One record Rust cannot parse stops the whole copy from opening.
                let parses =
                    serde_json::from_value::<Entry>(rust_record(r.clone(), None)).is_ok();
                let owner = if r["deleted"] == true {
                    &r["id"]
                } else {
                    &r["node"]["id"]
                };
                parses && r["version"] == 1 && owner.as_str() == Some(id) && valid_component(id)
            });
            let Some((record, hash)) = record else {
                claimed.insert(id.to_owned());
                add(&mut listing, id, Item::BadMetadata, None);
                continue;
            };
            if record["deleted"] == true {
                // Without it a device that was offline could bring the note back.
                listing.records.push((id.into(), record));
                continue;
            }
            let node = &record["node"];
            let canvas = |v: &Value| matches!(v.as_str(), Some("mcanvas" | "myelin"));
            let is_canvas =
                canvas(&node["fileType"]) || canvas(&node["system"]["sourceFileType"]);
            match (node["type"].as_str(), node["system"]["kind"].as_str()) {
                (Some("folder"), _) => listing.records.push((id.into(), record)),
                (Some("file"), Some("media")) => {}
                (Some("file"), kind) if is_canvas => {
                    claimed.insert(id.to_owned());
                    let item = match kind {
                        Some("file-version") => Item::Version {
                            of: node["system"]["sourceFileId"]
                                .as_str()
                                .unwrap_or_default()
                                .into(),
                        },
                        _ => Item::Canvas,
                    };
                    add(&mut listing, id, item, Some((record, hash)));
                }
                (Some("file"), _) => listing.other_files += 1,
                _ => {
                    claimed.insert(id.to_owned());
                    add(&mut listing, id, Item::BadMetadata, None);
                }
            }
        }
        let mut unlisted: BTreeSet<String> = (names.iter())
            .filter_map(|n| n.strip_suffix(".myelin"))
            .map(str::to_owned)
            .collect();
        for id in self.directory(UPDATES)?.unwrap_or_default() {
            if !self.folded.contains(&id)
                && self.stored_deltas(&id).map_or(true, |d| !d.is_empty())
            {
                unlisted.insert(id);
            }
        }
        unlisted.extend(self.deltas.keys().cloned());
        for id in unlisted.difference(&claimed.into_iter().collect()) {
            add(&mut listing, id, Item::Unlisted, None);
        }
        listing.documents.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(listing)
    }

    fn stored_deltas(&self, id: &str) -> io::Result<Vec<String>> {
        // Tauri ignores what is not a directory here.
        let path = self.root.join(UPDATES).join(id);
        if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Ok(Vec::new());
        }
        let names = self.directory(&format!("{UPDATES}/{id}"))?;
        Ok((names.unwrap_or_default().into_iter())
            .filter(|n| Path::new(n).extension().is_some_and(|e| e == "update"))
            .collect())
    }

    /// The document's exact current state. `id` must come from [`Repository::list`].
    pub fn load(&self, id: &str) -> io::Result<Source> {
        if !valid_component(id) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut fingerprint = Fingerprint::default();
        let mut record = |name: String, bytes: Option<&[u8]>| {
            fingerprint.0.insert(name, bytes.map(digest));
        };
        let base = self.read(&format!("files/{id}.myelin"))?;
        record("base".into(), base.as_deref());
        record(
            "metadata".into(),
            self.read(&format!("files/{id}{META}"))?.as_deref(),
        );
        let mut deltas = BTreeMap::new();
        if !self.folded.contains(id) {
            for name in self.stored_deltas(id)? {
                if let Some(bytes) = self.disk(&format!("{UPDATES}/{id}/{name}"))? {
                    deltas.insert(name, bytes);
                }
            }
        }
        for (name, bytes) in self.deltas.get(id).into_iter().flatten() {
            deltas.insert(name.clone(), bytes.clone());
        }
        for (name, bytes) in &deltas {
            record(format!("update/{name}"), Some(bytes));
        }
        Ok(Source {
            base,
            updates: deltas.into_values().collect(),
            fingerprint,
        })
    }

    pub(crate) fn media_digest(&self, name: &str) -> io::Result<Option<String>> {
        match self.read_media(name) {
            // A link or a directory in its place is not the file.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => Ok(None),
            read => Ok(read?.as_deref().map(digest)),
        }
    }

    fn read_media(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        self.read(&format!("files/{name}.media"))
    }

    /// Re-reads every input of `id` and compares it with what was read before.
    pub fn unchanged(&self, id: &str, before: &Fingerprint) -> io::Result<bool> {
        if self.disk(JOURNAL)?.as_deref().map(digest) != self.journal {
            return Ok(false);
        }
        let mut now = self.load(id)?.fingerprint;
        for key in before.0.keys() {
            if let Some(media) = key.strip_prefix("media/") {
                now.0.insert(key.clone(), self.media_digest(media)?);
            }
        }
        Ok(now == *before)
    }
}

impl Media for Repository {
    fn read(&self, digest: &str) -> io::Result<Option<Vec<u8>>> {
        self.read_media(digest)
    }
}
