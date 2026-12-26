//! Runs a conversion over a repository and writes the results to a separate directory.
use crate::{
    Category, Class, Converted, Legacy, Media, Refused, Report, Revision,
    element::{Fields, Kind, id_of},
    media::digest,
    repository::{
        Fingerprint, Item, Listed, OpenError, Repository, RepositoryRefused, SETTINGS, Source,
        label, valid_component,
    },
};
use myelin_core::{
    block::Id,
    doc::{Document, ImportError},
    repository::Entry,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs, io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Component, Path, PathBuf},
};
use yrs::{Array, Out, updates::decoder::Decode};

/// Bump when the same source would convert differently, so finished documents are redone.
const CONVERTER: u32 = 1;
const MISSING: &str = "missing media";
const SKIPPED: &str = "skipped: ";
const CHANGED: &str = "the source changed during conversion";
const RECORDS: &str = ".migrate";
const TEMPORARY: &str = ".migrate.tmp";
/// The hashes of the files that belong to no document, inside [`RECORDS`].
const SHARED: &str = "shared.json";

/// The independent validator's answer for one converted document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Validation {
    Passed,
    /// Something needed for the comparison, such as a media file, is not there.
    Unavailable,
    /// The first difference nothing explains.
    Failed(crate::Finding),
    /// The first thing that could not be checked.
    NotValidated(crate::Finding),
}

/// Whether a result may replace the legacy document. Missing media does not hold it back (M4);
/// anything unchecked or lost does.
pub fn publishable(validation: Validation, report: &Report) -> bool {
    let worst = report.notes.iter().map(|n| n.what.category()).max();
    match validation {
        Validation::Passed => worst != Some(Category::Loss),
        Validation::Unavailable => worst <= Some(Category::Missing),
        _ => false,
    }
}

pub fn validate(legacy: &Legacy, converted: &Converted, media: &dyn Media) -> Validation {
    let verdict = crate::verify(legacy, converted, media);
    let mut result = Validation::Passed;
    for finding in &verdict.findings {
        match finding.class {
            Class::Approved => {}
            Class::Unexpected => return Validation::Failed(*finding),
            // A note says why the element is not there, or the media is missing.
            Class::Unavailable(why) if why == MISSING || why.starts_with(SKIPPED) => {
                if result == Validation::Passed {
                    result = Validation::Unavailable;
                }
            }
            Class::Unavailable(_) if !matches!(result, Validation::NotValidated(_)) => {
                result = Validation::NotValidated(*finding);
            }
            Class::Unavailable(_) => {}
        }
    }
    result
}

pub struct Tools<'a> {
    pub convert: &'a dyn Fn(&Legacy, &dyn Media) -> Result<Converted, ImportError>,
    pub validate: &'a dyn Fn(&Legacy, &Converted, &dyn Media) -> Validation,
}

pub struct Options<'a> {
    pub source: &'a Path,
    /// `None` writes nothing.
    pub out: Option<&'a Path>,
    pub document: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Group {
    Converted,
    AlreadyMigrated,
    Approved,
    Missing,
    Invalid,
    Unsupported,
    Loss,
    ValidationFailure,
    Refused,
    Recoverable,
    Failed,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Self::Converted => "converted",
            Self::AlreadyMigrated => "already migrated",
            Self::Approved => "converted with approved normalizations",
            Self::Missing => "missing dependencies",
            Self::Invalid => "invalid input repaired",
            Self::Unsupported => "unsupported content",
            Self::Loss => "unexpected loss",
            Self::ValidationFailure => "validation failure",
            Self::Refused => "refused",
            Self::Recoverable => "recoverable failure",
            Self::Failed => "failed",
        }
    }

    pub fn success(self) -> bool {
        self <= Self::Approved
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub element: Option<String>,
    pub kind: Option<String>,
    pub what: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Outcome {
    pub id: String,
    pub version: bool,
    pub group: Group,
    pub reason: Option<String>,
    pub findings: Vec<Finding>,
    pub elements: usize,
    pub written: bool,
    /// Finished by an earlier run, from the same source.
    pub skipped: bool,
    /// For a changed source, whether it holds the same edits as at the last run.
    pub same_history: Option<bool>,
}

#[derive(Debug, Default, Serialize)]
pub struct Summary {
    pub documents: Vec<Outcome>,
    /// Files that are not canvases, which are not converted or copied.
    pub other_files: usize,
    /// Outputs removed because their document is no longer in the source.
    pub removed: usize,
    /// Outputs of such documents that were edited since, and so were left alone.
    pub kept: usize,
    pub unreadable_settings: bool,
}

impl Summary {
    pub fn success(&self) -> bool {
        !self.unreadable_settings && self.documents.iter().all(|d| d.group.success())
    }
}

#[derive(Debug)]
pub enum RunError {
    Source(RepositoryRefused),
    /// The output is the source, inside it or around it.
    OutputOverlapsSource,
    /// A non-empty directory this tool did not make, or one with links in it.
    OutputNotOurs,
    UnknownDocument,
    Io(io::Error),
}

impl From<io::Error> for RunError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Written after a document's files are durable.
#[derive(Serialize, Deserialize)]
struct Record {
    converter: u32,
    id: String,
    /// SHA-256 of the written document.
    output: Option<String>,
    media: Vec<String>,
    source: Fingerprint,
    revision: Option<String>,
    outcome: Outcome,
}

/// Records which media files a conversion read, and whether reading failed.
struct Tracked<'a> {
    repository: &'a Repository,
    read: RefCell<BTreeMap<String, Option<String>>>,
    failed: Cell<bool>,
}

impl Media for Tracked<'_> {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        let result = Media::read(self.repository, name);
        match &result {
            Ok(bytes) => {
                let found = bytes.as_deref().map(digest);
                self.read.borrow_mut().insert(name.into(), found);
            }
            // A link or a directory in a media file's place is damage, not a failing disk.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {}
            Err(_) => self.failed.set(true),
        }
        result
    }
}

/// The media a version 1 snapshot refers to.
fn references(snapshot: &[u8]) -> Option<BTreeSet<String>> {
    let update = yrs::Update::decode_v1(snapshot.get(8..)?).ok()?;
    let mut found = BTreeSet::new();
    update.visit_binary_values(|value| {
        if let Some(hash) = value.strip_prefix(b"MYELIN-MEDIA\x01")
            && hash.len() == 32
        {
            found.insert(hash.iter().map(|b| format!("{b:02x}")).collect());
        }
    });
    Some(found)
}

/// Resolves `path`, of which only the start needs to exist.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let mut existing = path.as_path();
    let mut rest = Vec::new();
    loop {
        match fs::canonicalize(existing) {
            Ok(mut found) => {
                found.extend(rest.iter().rev());
                return Ok(found);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // `..` after a missing part, or a dangling link, could lead anywhere.
                let last = existing.components().next_back();
                let (Some(Component::Normal(name)), Some(parent), Err(_)) =
                    (last, existing.parent(), existing.symlink_metadata())
                else {
                    return Err(e);
                };
                rest.push(name.to_owned());
                existing = parent;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Whether `inner` is `outer` or below it, by file identity so letter case does not matter.
fn within(inner: &Path, outer: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let identity = |p: &Path| fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        let outer = identity(outer);
        outer.is_some() && inner.ancestors().any(|p| identity(p) == outer)
    }
    #[cfg(not(unix))]
    inner.starts_with(outer)
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(path)?.sync_all()?;
    Ok(())
}

/// Puts `bytes` at `path` so that the name only ever holds a whole file.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use io::Write;
    let regular = path.symlink_metadata().is_ok_and(|m| m.is_file());
    if regular && fs::read(path)? == bytes {
        return Ok(());
    }
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let temporary = parent.join(format!(".{}{TEMPORARY}", name.to_string_lossy()));
    remove(&temporary)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    if let Err(error) = written.and_then(|()| fs::rename(&temporary, path)) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    sync_directory(parent)
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

struct Output {
    root: PathBuf,
}

impl Output {
    // ponytail: no lock, so two runs on one output at once can fail each other's writes.
    fn create(path: &Path, source: &Path) -> Result<Self, RunError> {
        let root = resolve(path)?;
        if within(&root, source) || within(source, &root) {
            return Err(RunError::OutputOverlapsSource);
        }
        fs::create_dir_all(&root)?;
        let ours = root.join(RECORDS).symlink_metadata().is_ok();
        if !ours && fs::read_dir(&root)?.next().is_some() {
            return Err(RunError::OutputNotOurs);
        }
        for name in [RECORDS, "files"] {
            let directory = root.join(name);
            match directory.symlink_metadata() {
                Ok(m) if m.is_dir() => {}
                Ok(_) => return Err(RunError::OutputNotOurs),
                Err(_) => fs::create_dir(&directory)?,
            }
        }
        sync_directory(&root)?;
        for directory in [root.clone(), root.join(RECORDS), root.join("files")] {
            for entry in fs::read_dir(directory)? {
                let entry = entry?;
                if entry.file_name().to_string_lossy().ends_with(TEMPORARY) {
                    remove(&entry.path())?;
                }
            }
        }
        Ok(Self { root })
    }

    fn file(&self, name: String) -> PathBuf {
        self.root.join("files").join(name)
    }

    fn record_path(&self, id: &str) -> PathBuf {
        let name = format!("{}.json", digest(id.as_bytes()));
        self.root.join(RECORDS).join(name)
    }

    fn record(&self, id: &str) -> Option<Record> {
        let bytes = fs::read(self.record_path(id)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn save(&self, record: &Record) -> io::Result<()> {
        let bytes = serde_json::to_vec(record)?;
        write(&self.record_path(&record.id), &bytes)
    }

    fn has(&self, id: &str) -> bool {
        [format!("{id}.myelin"), format!("{id}.meta.json")]
            .into_iter()
            .any(|name| self.file(name).symlink_metadata().is_ok())
    }

    /// Takes a document out of the output, its record first.
    fn retract(&self, id: &str) -> io::Result<()> {
        remove(&self.record_path(id))?;
        remove(&self.file(format!("{id}.meta.json")))?;
        remove(&self.file(format!("{id}.myelin")))?;
        sync_directory(&self.root.join("files"))
    }

    /// Whether the files a record names are still what was written.
    fn holds(&self, record: &Record) -> bool {
        let matches = |name: String, hash: &str| {
            fs::read(self.file(name)).is_ok_and(|bytes| digest(&bytes) == hash)
        };
        (record.output.as_deref())
            .is_some_and(|hash| matches(format!("{}.myelin", record.id), hash))
            && fs::read(self.file(format!("{}.meta.json", record.id)))
                .is_ok_and(|bytes| serde_json::from_slice::<Entry>(&bytes).is_ok())
            && (record.media.iter()).all(|hash| matches(format!("{hash}.media"), hash))
    }

    /// Whether someone has worked in a document since it was written, unlike a damaged one.
    fn edited(&self, record: &Record) -> bool {
        record.output.as_ref().is_some_and(|hash| {
            fs::read(self.file(format!("{}.myelin", record.id)))
                .is_ok_and(|bytes| digest(&bytes) != *hash && Document::load(&bytes).is_ok())
        })
    }

    fn put_media(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        write(&self.file(format!("{name}.media")), bytes)?;
        let node = json!({
            "id": name, "name": name, "type": "file", "fileType": "media", "parentId": null,
            "tags": [], "createdAt": 0, "modifiedAt": 0, "system": {"kind": "media"},
        });
        let record = json!({"version": 1, "node": node, "links": [], "restoredFrom": null});
        write(
            &self.file(format!("{name}.meta.json")),
            &serde_json::to_vec(&record)?,
        )
    }
}

/// A Tauri metadata record as the Rust repository reads it. `document` is the converted bytes.
pub(crate) fn rust_record(mut record: Value, document: Option<&[u8]>) -> Value {
    if let Some(node) = record["node"].as_object_mut() {
        let rename = |value: Option<&mut Value>| {
            if let Some(value) = value
                && value == "mcanvas"
            {
                *value = "myelin".into();
            }
        };
        rename(node.get_mut("fileType"));
        // Rust reads these as unsigned integers and will not open a repository otherwise.
        for key in ["createdAt", "modifiedAt"] {
            if let Some(value) = node.get_mut(key)
                && value.as_u64().is_none()
            {
                *value = (value.as_f64().unwrap_or(0.) as u64).into();
            }
        }
        if let Some(system) = node.get_mut("system").and_then(Value::as_object_mut) {
            rename(system.get_mut("sourceFileType"));
            let version = system.get("kind").and_then(Value::as_str) == Some("file-version");
            if let Some(bytes) = document.filter(|_| version) {
                system.insert("sourceRevision".into(), digest(bytes).into());
                system.insert("byteLength".into(), bytes.len().into());
            }
        }
    }
    record
}

/// The notes of a report, with the kind of each element they name.
fn findings(legacy: &Legacy, report: &Report) -> Vec<Finding> {
    let mut kinds: HashMap<Id, Kind> = HashMap::new();
    if !report.notes.is_empty() {
        let txn = legacy.read();
        if let Some(elements) = yrs::ReadTxn::get_array(&txn, crate::source::ELEMENTS) {
            for value in elements.iter(&txn) {
                if let Out::YMap(map) = value
                    && let Some(uuid) = map.string(&txn, "uuid")
                    && let Some(kind) = map.num(&txn, "type").and_then(Kind::read)
                {
                    kinds.entry(id_of(&uuid)).or_insert(kind);
                }
            }
        }
    }
    (report.notes.iter())
        .map(|note| Finding {
            element: note.element.map(|id| id.to_string()),
            kind: (note.element.and_then(|id| kinds.get(&id))).map(|k| format!("{k:?}")),
            what: serde_json::to_value(&note.what).unwrap_or_default(),
        })
        .collect()
}

fn group(notes: impl Iterator<Item = Category>, validation: Validation) -> Group {
    let noted = notes
        .map(|category| match category {
            Category::Approved => Group::Approved,
            Category::Missing => Group::Missing,
            Category::Invalid => Group::Invalid,
            Category::Unsupported => Group::Unsupported,
            Category::Loss => Group::Loss,
        })
        .max()
        .unwrap_or(Group::Converted);
    match validation {
        Validation::Passed => noted,
        Validation::Unavailable if noted.success() => Group::Missing,
        Validation::Unavailable => noted,
        Validation::Failed(_) => Group::ValidationFailure,
        Validation::NotValidated(_) if noted.success() => Group::ValidationFailure,
        Validation::NotValidated(_) => noted,
    }
}

/// What one document turned into, before anything is written.
struct Done {
    bytes: Vec<u8>,
    inline: Vec<(String, Vec<u8>)>,
}

struct Attempt {
    outcome: Outcome,
    done: Option<Done>,
    source: Fingerprint,
    revision: Option<Revision>,
}

fn refusal(outcome: &mut Outcome, group: Group, reason: impl Into<String>) {
    outcome.group = group;
    outcome.reason = Some(reason.into());
}

fn io_failure(outcome: &mut Outcome, error: &io::Error) {
    if error.kind() == io::ErrorKind::InvalidData {
        refusal(
            outcome,
            Group::Refused,
            "link or non-file in the repository",
        );
    } else {
        refusal(
            outcome,
            Group::Recoverable,
            format!("I/O: {}", error.kind()),
        );
    }
}

fn attempt(
    repository: &Repository,
    tools: &Tools,
    source: Source,
    version: bool,
    mut outcome: Outcome,
) -> Attempt {
    let tracked = Tracked {
        repository,
        read: RefCell::default(),
        failed: Cell::new(false),
    };
    let mut fingerprint = source.fingerprint;
    let mut revision = None;
    let done = catch_unwind(AssertUnwindSafe(|| {
        let base = source.base.as_deref();
        // Tauri cannot restore an empty version, so it is not an empty canvas.
        let base = base.filter(|b| !(version && b.is_empty() && source.updates.is_empty()));
        let legacy = match Legacy::open(base, &source.updates) {
            Ok(legacy) => legacy,
            Err(Refused::AlreadyMigrated) => {
                outcome.group = Group::AlreadyMigrated;
                return base.map(|bytes| Done {
                    bytes: bytes.to_vec(),
                    inline: Vec::new(),
                });
            }
            Err(refused) => {
                refusal(&mut outcome, Group::Refused, format!("{refused:?}"));
                return None;
            }
        };
        revision = Some(legacy.revision());
        let converted = match (tools.convert)(&legacy, &tracked) {
            Ok(converted) => converted,
            Err(_) => {
                refusal(
                    &mut outcome,
                    Group::Failed,
                    "the converted content was refused",
                );
                return None;
            }
        };
        let validation = (tools.validate)(&legacy, &converted, &tracked);
        let notes = converted.report.notes.iter().map(|n| n.what.category());
        outcome.group = group(notes, validation);
        outcome.reason = match validation {
            Validation::Failed(at) => Some(("differs", at)),
            Validation::NotValidated(at) => Some(("not validated", at)),
            _ => None,
        }
        .map(|(what, at)| match at.element {
            Some(id) => format!("{what}: {} of {id}", at.field),
            None => format!("{what}: {}", at.field),
        });
        outcome.findings = findings(&legacy, &converted.report);
        outcome.elements = converted.report.elements;
        publishable(validation, &converted.report).then_some(Done {
            bytes: converted.bytes,
            inline: converted.media,
        })
    }));
    let done = done.unwrap_or_else(|_| {
        refusal(&mut outcome, Group::Failed, "the converter panicked");
        None
    });
    for (name, hash) in tracked.read.into_inner() {
        fingerprint.0.insert(format!("media/{name}"), hash);
    }
    if let Some(done) = &done {
        match references(&done.bytes) {
            Some(references) => {
                for name in references {
                    if done.inline.iter().any(|(inline, _)| *inline == name) {
                        continue;
                    }
                    match repository.media_digest(&name) {
                        Ok(found) => {
                            if found.as_ref() != Some(&name) {
                                outcome.group = outcome.group.max(Group::Missing);
                            }
                            fingerprint.0.insert(format!("media/{name}"), found);
                        }
                        Err(_) => tracked.failed.set(true),
                    }
                }
            }
            None => refusal(
                &mut outcome,
                Group::Failed,
                "the converted bytes do not decode",
            ),
        }
    }
    if tracked.failed.get() {
        refusal(&mut outcome, Group::Recoverable, "I/O while reading media");
    }
    Attempt {
        done: done.filter(|_| !tracked.failed.get()),
        outcome,
        source: fingerprint,
        revision,
    }
}

/// Copies the media `done` refers to and the source still has, then the document itself.
fn publish(
    repository: &Repository,
    output: &Output,
    listed: &Listed,
    done: &Done,
    record: &mut Record,
) -> io::Result<()> {
    let inline: HashMap<&str, &[u8]> = (done.inline.iter())
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    for name in references(&done.bytes).unwrap_or_default() {
        let stored;
        let bytes = match inline.get(name.as_str()) {
            Some(bytes) => Some(*bytes),
            None => {
                stored = match Media::read(repository, &name) {
                    Err(e) if e.kind() == io::ErrorKind::InvalidData => None,
                    read => read?,
                };
                stored.as_deref()
            }
        };
        if let Some(bytes) = bytes.filter(|bytes| digest(bytes) == name) {
            output.put_media(&name, bytes)?;
            record.media.push(name);
        }
    }
    let id = &listed.id;
    write(&output.file(format!("{id}.myelin")), &done.bytes)?;
    let metadata = rust_record(listed.record.clone().unwrap_or_default(), Some(&done.bytes));
    write(
        &output.file(format!("{id}.meta.json")),
        &serde_json::to_vec(&metadata)?,
    )?;
    record.output = Some(digest(&done.bytes));
    Ok(())
}

fn document(
    repository: &Repository,
    output: Option<&Output>,
    tools: &Tools,
    listed: &Listed,
) -> Outcome {
    let version = matches!(listed.item, Item::Version { .. });
    let mut outcome = Outcome {
        id: label(&listed.id),
        version,
        group: Group::Converted,
        reason: None,
        findings: Vec::new(),
        elements: 0,
        written: false,
        skipped: false,
        same_history: None,
    };
    let problem = match listed.item {
        Item::Unlisted => Some("no readable metadata"),
        Item::BadMetadata => Some("unreadable metadata"),
        _ => None,
    };
    if let Some(problem) = problem {
        refusal(&mut outcome, Group::Refused, problem);
        if let Some(output) = output
            && valid_component(&listed.id)
            && output
                .record(&listed.id)
                .is_some_and(|r| !output.edited(&r))
            && let Err(error) = output.retract(&listed.id)
        {
            io_failure(&mut outcome, &error);
        }
        return outcome;
    }
    let previous = output.and_then(|o| o.record(&listed.id));
    if let (Some(output), Some(previous)) = (output, &previous)
        && previous.converter == CONVERTER
        && previous.outcome.written
        && repository
            .unchanged(&listed.id, &previous.source)
            .unwrap_or(false)
        && output.holds(previous)
    {
        return Outcome {
            skipped: true,
            ..previous.outcome.clone()
        };
    }
    if let (Some(output), Some(previous)) = (output, &previous)
        && output.edited(previous)
    {
        refusal(
            &mut outcome,
            Group::Refused,
            "the output was edited since the last run and was left alone",
        );
        return outcome;
    }
    let source = match repository.load(&listed.id) {
        Ok(source) if source.fingerprint.0.get("metadata") != Some(&listed.metadata) => {
            refusal(&mut outcome, Group::Recoverable, CHANGED);
            return outcome;
        }
        Ok(source) => source,
        Err(error) => {
            io_failure(&mut outcome, &error);
            return outcome;
        }
    };
    let mut attempt = attempt(repository, tools, source, version, outcome);
    let outcome = &mut attempt.outcome;
    if !repository
        .unchanged(&listed.id, &attempt.source)
        .unwrap_or(false)
    {
        refusal(outcome, Group::Recoverable, CHANGED);
        attempt.done = None;
    }
    if let Some(previous) = &previous
        && previous.source != attempt.source
    {
        let before = (previous.revision.as_deref())
            .and_then(from_hex)
            .and_then(|bytes| Revision::decode(&bytes));
        outcome.same_history = before.zip(attempt.revision.as_ref()).map(|(a, b)| a == *b);
    }
    let Some(output) = output else {
        return attempt.outcome;
    };
    let mut record = Record {
        converter: CONVERTER,
        id: listed.id.clone(),
        output: None,
        media: Vec::new(),
        source: attempt.source,
        revision: (attempt.revision)
            .map(|r| r.encode().iter().map(|b| format!("{b:02x}")).collect()),
        outcome: attempt.outcome,
    };
    let result = (|| {
        if output.has(&record.id) {
            output.retract(&record.id)?;
        }
        if let Some(done) = &attempt.done {
            // Whatever an interrupted run leaves behind has a record that says it is unfinished.
            output.save(&record)?;
            publish(repository, output, listed, done, &mut record)?;
            record.outcome.written = true;
        }
        output.save(&record)
    })();
    if let Err(error) = result {
        record.outcome.written = false;
        io_failure(&mut record.outcome, &error);
        // The record may be what failed; without one the next run redoes the document.
        let _ = output
            .retract(&record.id)
            .and_then(|()| output.save(&record));
    }
    record.outcome
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Folders, settings and the marker, without which the copy does not open as it was.
/// Without an output, only reports what could not be copied.
fn skeleton(
    repository: &Repository,
    output: Option<&Output>,
    records: &[(String, Value)],
    whole: bool,
    summary: &mut Summary,
) -> io::Result<()> {
    let mut files = BTreeMap::new();
    for (id, record) in records {
        let record = serde_json::to_vec(&rust_record(record.clone(), None))?;
        files.insert(format!("files/{id}.meta.json"), record);
    }
    match repository.read(SETTINGS) {
        Ok(Some(bytes)) => {
            if serde_json::from_slice::<myelin_core::repository::Settings>(&bytes).is_err() {
                summary.unreadable_settings = true;
            } else {
                files.insert(SETTINGS.into(), bytes);
            }
        }
        Ok(None) => {}
        Err(e) if e.kind() == io::ErrorKind::InvalidData => summary.unreadable_settings = true,
        Err(e) => return Err(e),
    }
    let Some(output) = output else {
        return Ok(());
    };
    write(&output.root.join("manifest.json"), br#"{"version":4}"#)?;
    let shared = output.root.join(RECORDS).join(SHARED);
    let mut known: BTreeMap<String, String> = (fs::read(&shared).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if whole {
        let ours = |name: &str| {
            name == SETTINGS || name.strip_prefix("files/").is_some_and(valid_component)
        };
        for (name, hash) in std::mem::take(&mut known) {
            let path = output.root.join(&name);
            if !files.contains_key(&name)
                && ours(&name)
                && fs::read(&path).is_ok_and(|bytes| digest(&bytes) == hash)
            {
                remove(&path)?;
                summary.removed += 1;
            }
        }
    }
    known.extend(
        files
            .iter()
            .map(|(name, bytes)| (name.clone(), digest(bytes))),
    );
    write(&shared, &serde_json::to_vec(&known)?)?;
    for (name, bytes) in &files {
        write(&output.root.join(name), bytes)?;
    }
    Ok(())
}

/// Removes what earlier runs wrote for documents the source no longer has.
fn remove_stale(
    output: &Output,
    present: &HashSet<&str>,
    summary: &mut Summary,
) -> io::Result<()> {
    for entry in fs::read_dir(output.root.join(RECORDS))? {
        let bytes = fs::read(entry?.path())?;
        if let Ok(record) = serde_json::from_slice::<Record>(&bytes)
            && valid_component(&record.id)
            && !present.contains(record.id.as_str())
        {
            if output.edited(&record) {
                summary.kept += 1;
            } else {
                output.retract(&record.id)?;
                summary.removed += 1;
            }
        }
    }
    Ok(())
}

/// Converts one document at a time, so memory is bounded by the largest.
pub fn run(options: &Options, tools: &Tools) -> Result<Summary, RunError> {
    let repository = Repository::open(options.source).map_err(|error| match error {
        OpenError::Refused(refused) => RunError::Source(refused),
        OpenError::Io(error) => RunError::Io(error),
    })?;
    let listing = repository.list()?;
    let wanted = |listed: &&Listed| {
        options.document.is_none_or(|id| {
            listed.id == id
                || label(&listed.id) == id
                || matches!(&listed.item, Item::Version { of } if of == id)
        })
    };
    if options.document.is_some() && !listing.documents.iter().any(|d| wanted(&d)) {
        return Err(RunError::UnknownDocument);
    }
    let output = (options.out)
        .map(|out| Output::create(out, repository.root()))
        .transpose()?;
    let mut summary = Summary {
        other_files: listing.other_files,
        ..Summary::default()
    };
    let whole = options.document.is_none();
    skeleton(
        &repository,
        output.as_ref(),
        &listing.records,
        whole,
        &mut summary,
    )?;
    if let Some(output) = &output
        && whole
    {
        let present = listing.documents.iter().map(|d| d.id.as_str()).collect();
        remove_stale(output, &present, &mut summary)?;
    }
    for listed in listing.documents.iter().filter(wanted) {
        let outcome = document(&repository, output.as_ref(), tools, listed);
        summary.documents.push(outcome);
    }
    Ok(summary)
}

/// Only fixed words and ids, so nothing of a document can reach the terminal.
pub fn render(summary: &Summary) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    let mut groups: BTreeMap<Group, Vec<&Outcome>> = BTreeMap::new();
    for outcome in &summary.documents {
        groups.entry(outcome.group).or_default().push(outcome);
    }
    for (group, documents) in groups {
        let _ = writeln!(text, "{}: {}", group.title(), documents.len());
        for d in documents {
            let _ = write!(text, "  {}", d.id);
            if d.version {
                text.push_str(" (version)");
            }
            if let Some(reason) = &d.reason {
                let _ = write!(text, ": {reason}");
            }
            if d.skipped {
                text.push_str(" [done earlier]");
            }
            if let Some(same) = d.same_history {
                let history = if same { "same" } else { "different" };
                let _ = write!(text, " [source changed, {history} history]");
            }
            text.push('\n');
            for f in &d.findings {
                let _ = writeln!(
                    text,
                    "    {} {} {}",
                    f.element.as_deref().unwrap_or("canvas"),
                    f.kind.as_deref().unwrap_or("-"),
                    f.what
                );
            }
        }
    }
    let written = summary.documents.iter().filter(|d| d.written).count();
    let _ = writeln!(
        text,
        "documents: {}, written: {written}, other files not copied: {}, stale outputs removed: {}",
        summary.documents.len(),
        summary.other_files,
        summary.removed
    );
    if summary.kept > 0 {
        let _ = writeln!(
            text,
            "edited outputs without a source, left alone: {}",
            summary.kept
        );
    }
    if summary.unreadable_settings {
        text.push_str("repository settings are unreadable and were not copied\n");
    }
    text
}
