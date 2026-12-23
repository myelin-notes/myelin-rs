mod common;

use base64::{Engine, engine::general_purpose::STANDARD};
use migrate::{
    Converted, Legacy, Media, Note, Report, What,
    output::{self, Group, Options, Outcome, RunError, Summary, Tools, Validation},
    repository::{RepositoryRefused, label},
};
use myelin_core::{
    doc::{CanvasPattern, CanvasStyleEdit, CanvasTile, Document, ImportError},
    repository::{FsStorage, Repository},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};
use yrs::{Doc, Map, ReadTxn, StateVector, Transact};

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("migrate-test-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("source/files")).unwrap();
        fs::write(path.join("source/manifest.json"), br#"{"version":4}"#).unwrap();
        Self(path)
    }

    fn source(&self) -> PathBuf {
        self.0.join("source")
    }

    fn out(&self) -> PathBuf {
        self.0.join("out")
    }

    fn put(&self, path: &str, bytes: &[u8]) {
        let path = self.source().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// A canvas with its metadata.
    fn note(&self, n: u32, bytes: &[u8]) -> String {
        let id = common::uuid(n);
        self.put(&format!("files/{id}.meta.json"), &meta(&id, Value::Null));
        self.put(&format!("files/{id}.myelin"), bytes);
        id
    }

    fn output(&self, id: &str) -> PathBuf {
        self.out().join(format!("files/{id}.myelin"))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn meta(id: &str, system: Value) -> Vec<u8> {
    let node = json!({
        "id": id, "name": "Secret title", "type": "file", "fileType": "mcanvas",
        "parentId": null, "tags": [], "createdAt": 1, "modifiedAt": 2.5, "system": system,
    });
    serde_json::to_vec(&json!({"version": 1, "node": node, "links": [], "restoredFrom": null}))
        .unwrap()
}

/// A canvas with a pattern, then an edit of it as a separate update.
fn canvas() -> (Vec<u8>, Vec<u8>) {
    let doc = Doc::new();
    let map = doc.get_or_insert_map("canvasStyle");
    map.insert(&mut doc.transact_mut(), "pattern", "grid");
    let base = doc
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let seen = doc.transact().state_vector();
    map.insert(&mut doc.transact_mut(), "pattern", "dots");
    let delta = doc.transact().encode_state_as_update_v1(&seen);
    (base, delta)
}

fn pattern(bytes: &[u8]) -> Option<CanvasPattern> {
    Document::load(bytes).unwrap().canvas_style().pattern
}

fn passed(_: &Legacy, _: &Converted, _: &dyn Media) -> Validation {
    Validation::Passed
}

struct Run<'a> {
    document: Option<&'a str>,
    write: bool,
}

const CONVERT: Run = Run {
    document: None,
    write: true,
};

fn run_with(temp: &Temp, how: Run, tools: Tools) -> Result<Summary, RunError> {
    let (source, out) = (temp.source(), temp.out());
    let options = Options {
        source: &source,
        out: how.write.then_some(out.as_path()),
        document: how.document,
    };
    output::run(&options, &tools)
}

fn run(temp: &Temp) -> Summary {
    let tools = Tools {
        convert: &migrate::convert,
        validate: &passed,
    };
    run_with(temp, CONVERT, tools).unwrap()
}

fn outcome<'a>(summary: &'a Summary, id: &str) -> &'a Outcome {
    (summary.documents.iter())
        .find(|d| d.id == label(id))
        .expect("listed")
}

/// Every file below `root` with its content.
fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
            } else {
                files.insert(path.clone(), fs::read(path).unwrap());
            }
        }
    }
    files
}

fn modified(root: &Path) -> Vec<std::time::SystemTime> {
    tree(root)
        .keys()
        .map(|p| fs::metadata(p).unwrap().modified().unwrap())
        .collect()
}

#[test]
fn unfolded_deltas_are_converted_into_a_copy_rust_opens_and_a_rerun_does_nothing() {
    let temp = Temp::new();
    let (base, delta) = canvas();
    let id = temp.note(1, &base);
    temp.put(&format!(".native-updates/{id}/a.update"), &delta);
    temp.put("repository.json", br#"{"version":1}"#);
    let before = tree(&temp.source());

    let summary = run(&temp);
    assert!(summary.success(), "{summary:?}");
    assert!(outcome(&summary, &id).written);
    let copy = Repository::open(FsStorage(temp.out())).unwrap();
    assert_eq!(copy.get(&id).unwrap().file_type.as_deref(), Some("myelin"));
    let document = copy.load_document(&id).unwrap();
    assert_eq!(document.canvas_style().pattern, Some(CanvasPattern::Dots));
    assert_eq!(tree(&temp.source()), before);

    let (files, times) = (tree(&temp.out()), modified(&temp.out()));
    // Opening the copy above added nothing, so any change below is the rerun's.
    let summary = run(&temp);
    assert!(summary.success() && outcome(&summary, &id).skipped);
    assert_eq!(tree(&temp.out()), files);
    assert_eq!(modified(&temp.out()), times);
}

#[test]
fn a_dry_run_writes_nothing_and_an_unvalidated_result_is_neither_success_nor_written() {
    let temp = Temp::new();
    let id = temp.note(1, &canvas().0);
    let tools = |validate| Tools {
        convert: &migrate::convert,
        validate,
    };
    let dry = Run {
        write: false,
        ..CONVERT
    };
    let summary = run_with(&temp, dry, tools(&passed)).unwrap();
    assert!(summary.success() && !temp.out().exists());

    let unchecked = migrate::Finding {
        element: None,
        field: "anything",
        class: migrate::Class::Unavailable("a test"),
    };
    let unvalidated =
        |_: &Legacy, _: &Converted, _: &dyn Media| Validation::NotValidated(unchecked);
    let summary = run_with(&temp, CONVERT, tools(&unvalidated)).unwrap();
    assert!(!summary.success());
    assert!(!temp.output(&id).exists());
}

#[test]
fn a_pending_journal_is_applied_without_touching_the_source() {
    let temp = Temp::new();
    let (base, delta) = canvas();
    let latest = Legacy::open(Some(&base), &[&delta]).unwrap().encode();
    // Before the rename: the new file is still in staging, over a delta it replaces.
    let staged = temp.note(1, &base);
    temp.put(&format!("files/.{staged}.myelin.journal.tmp"), &latest);
    temp.put(&format!(".native-updates/{staged}/old.update"), b"junk");
    // Part way through: the file is renamed, the journal is still there.
    let renamed = temp.note(2, &latest);
    // Only in the journal: a new note, and a delta for it.
    let new = common::uuid(3);
    let journal = json!({
        "files": [
            {"name": format!("{staged}.myelin"), "staged": true},
            {"name": format!("{renamed}.myelin"), "staged": true},
            {"name": format!("{new}.myelin"), "bytes": STANDARD.encode(&base)},
        ],
        "updates": [{"node_id": new, "id": "b", "bytes": STANDARD.encode(&delta)}],
        "metadata": [{
            "name": format!("files/{new}.meta.json"),
            "bytes": STANDARD.encode(meta(&new, Value::Null)),
        }],
    });
    temp.put(
        ".native-journal.json",
        &serde_json::to_vec(&journal).unwrap(),
    );
    let before = tree(&temp.source());

    let summary = run(&temp);
    assert!(summary.success(), "{summary:?}");
    assert_eq!(summary.documents.len(), 3);
    for id in [&staged, &renamed, &new] {
        let bytes = fs::read(temp.output(id)).unwrap();
        assert_eq!(pattern(&bytes), Some(CanvasPattern::Dots));
    }
    assert_eq!(tree(&temp.source()), before);
}

#[test]
fn repositories_in_doubt_are_refused_whole() {
    let refusal = |prepare: &dyn Fn(&Temp)| {
        let temp = Temp::new();
        temp.note(1, &canvas().0);
        prepare(&temp);
        let tools = Tools {
            convert: &migrate::convert,
            validate: &passed,
        };
        let result = run_with(&temp, CONVERT, tools);
        assert!(!temp.out().exists());
        match result {
            Err(RunError::Source(refused)) => refused,
            other => panic!("{other:?}"),
        }
    };
    use RepositoryRefused as R;
    let put = |path: &'static str, bytes: &'static [u8]| move |t: &Temp| t.put(path, bytes);
    assert_eq!(
        refusal(&put(".native-recovery-error", b"x")),
        R::RecoveryRequired
    );
    assert_eq!(
        refusal(&put("manifest.json", br#"{"version":3,"nodes":{"a":{}}}"#)),
        R::LegacyManifest
    );
    assert_eq!(
        refusal(&put("manifest.json", br#"{"version":5}"#)),
        R::UnknownVersion
    );
    assert_eq!(refusal(&put(".native-journal.json", b"{")), R::BadJournal);
    let escaping = br#"{"files":[{"name":"../x.myelin","bytes":""}]}"#;
    assert_eq!(
        refusal(&put(".native-journal.json", escaping)),
        R::BadJournal
    );
    #[cfg(unix)]
    assert_eq!(
        refusal(&|t: &Temp| {
            let files = t.source().join("files");
            fs::rename(&files, t.0.join("elsewhere")).unwrap();
            std::os::unix::fs::symlink(t.0.join("elsewhere"), files).unwrap();
        }),
        R::Symlink
    );
}

#[test]
fn every_bad_document_is_reported_and_none_stops_the_others() {
    let temp = Temp::new();
    let base = canvas().0;
    let good = temp.note(1, &base);
    let truncated = temp.note(2, &base[..base.len() - 1]);
    let missing = temp.note(3, &base);
    fs::remove_file(temp.source().join(format!("files/{missing}.myelin"))).unwrap();
    temp.put("files/My private diary.myelin", &base);
    let traversal = common::uuid(4);
    temp.put(
        &format!("files/{traversal}.meta.json"),
        &meta("../../outside", Value::Null),
    );
    let linked = temp.note(5, &base);
    #[cfg(unix)]
    {
        let path = temp.source().join(format!("files/{linked}.myelin"));
        fs::write(temp.0.join("outside"), &base).unwrap();
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(temp.0.join("outside"), path).unwrap();
    }
    let panics = temp.note(6, &base);
    let untagged = temp.note(7, &base);
    temp.put(
        &format!("files/{untagged}.meta.json"),
        &serde_json::to_vec(&json!({"version": 1, "node": {"id": untagged, "type": "file"}}))
            .unwrap(),
    );

    let calls = Cell::new(0);
    let convert = |legacy: &Legacy, media: &dyn Media| {
        // Ids are visited in order; the second document to reach conversion is the last note.
        calls.set(calls.get() + 1);
        assert!(calls.get() != 2, "Secret title");
        migrate::convert(legacy, media)
    };
    let tools = Tools {
        convert: &convert,
        validate: &passed,
    };
    let summary = run_with(&temp, CONVERT, tools).unwrap();

    assert!(!summary.success());
    assert_eq!(summary.documents.len(), 8, "{summary:?}");
    assert_eq!(outcome(&summary, &good).group, Group::Converted);
    for id in [
        &truncated,
        &missing,
        "My private diary",
        &traversal,
        &untagged,
    ] {
        assert_eq!(outcome(&summary, id).group, Group::Refused, "{id}");
    }
    #[cfg(unix)]
    assert_eq!(outcome(&summary, &linked).group, Group::Refused);
    assert_eq!(outcome(&summary, &panics).group, Group::Failed);
    let printed = output::render(&summary) + &json!(summary).to_string();
    assert!(!printed.contains("diary") && !printed.contains("Secret"));
    // The bad records stay out, so the copy still opens.
    let copy = Repository::open(FsStorage(temp.out())).unwrap();
    assert!(copy.get(&good).is_some());
}

#[test]
fn the_output_cannot_overlap_the_source_or_take_over_a_directory() {
    let temp = Temp::new();
    temp.note(1, &canvas().0);
    let before = tree(&temp.source());
    let at = |out: PathBuf| {
        let source = temp.source();
        let options = Options {
            source: &source,
            out: Some(&out),
            document: None,
        };
        let tools = Tools {
            convert: &migrate::convert,
            validate: &passed,
        };
        output::run(&options, &tools)
    };
    for out in [
        temp.source(),
        temp.source().join("new/deeper"),
        temp.0.clone(),
        temp.0.join("missing/../source/new"),
    ] {
        assert!(at(out.clone()).is_err(), "{out:?}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(temp.source(), temp.0.join("alias")).unwrap();
        assert!(matches!(
            at(temp.0.join("alias/new")),
            Err(RunError::OutputOverlapsSource)
        ));
    }
    let foreign = temp.0.join("foreign");
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("manifest.json"), b"keep").unwrap();
    assert!(matches!(at(foreign.clone()), Err(RunError::OutputNotOurs)));
    assert_eq!(fs::read(foreign.join("manifest.json")).unwrap(), b"keep");
    assert_eq!(tree(&temp.source()), before);
}

#[test]
fn a_source_that_changes_during_conversion_is_abandoned() {
    let temp = Temp::new();
    let (base, delta) = canvas();
    let id = temp.note(1, &base);
    let validate = |_: &Legacy, _: &Converted, _: &dyn Media| {
        temp.put(&format!(".native-updates/{id}/a.update"), &delta);
        Validation::Passed
    };
    let tools = Tools {
        convert: &migrate::convert,
        validate: &validate,
    };
    let summary = run_with(&temp, CONVERT, tools).unwrap();
    assert_eq!(outcome(&summary, &id).group, Group::Recoverable);
    assert!(!temp.output(&id).exists());
    assert!(run(&temp).success());
}

#[test]
fn an_interrupted_or_damaged_output_is_redone() {
    let temp = Temp::new();
    let id = temp.note(1, &canvas().0);
    run(&temp);
    let leftover = temp.out().join(format!("files/.{id}.myelin.migrate.tmp"));
    fs::write(&leftover, b"half").unwrap();
    for entry in fs::read_dir(temp.out().join(".migrate")).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let summary = run(&temp);
    assert!(!outcome(&summary, &id).skipped && outcome(&summary, &id).written);
    assert!(!leftover.exists());

    fs::write(temp.output(&id), b"MYELIN").unwrap();
    assert!(!outcome(&run(&temp), &id).skipped);
    assert!(pattern(&fs::read(temp.output(&id)).unwrap()).is_some());
}

#[test]
fn a_changed_source_is_redone_and_its_history_compared() {
    let temp = Temp::new();
    let (base, delta) = canvas();
    let id = temp.note(1, &base);
    let gone = temp.note(2, &base);
    let update = format!(".native-updates/{id}/a.update");
    temp.put(&update, &delta);
    run(&temp);

    // Tauri folds the delta into the file: other bytes, the same edits.
    let folded = Legacy::open(Some(&base), &[&delta]).unwrap().encode();
    temp.put(&format!("files/{id}.myelin"), &folded);
    fs::remove_file(temp.source().join(update)).unwrap();
    for name in [format!("{gone}.myelin"), format!("{gone}.meta.json")] {
        fs::remove_file(temp.source().join("files").join(name)).unwrap();
    }
    let summary = run(&temp);
    assert_eq!(outcome(&summary, &id).same_history, Some(true));
    assert!(!outcome(&summary, &id).skipped);
    assert_eq!(summary.removed, 1);
    assert!(!temp.output(&gone).exists());

    temp.put(&format!("files/{id}.myelin"), &base);
    assert_eq!(outcome(&run(&temp), &id).same_history, Some(false));
}

#[test]
fn versions_are_converted_and_stay_restorable() {
    let temp = Temp::new();
    let (base, delta) = canvas();
    let id = temp.note(1, &Legacy::open(Some(&base), &[delta]).unwrap().encode());
    let version = common::uuid(2);
    let system = json!({
        "kind": "file-version", "sourceFileId": id, "sourceFileType": "mcanvas",
        "sourceRevision": sha(&base), "byteLength": base.len(), "capturedAt": 1,
    });
    temp.put(
        &format!("files/{version}.meta.json"),
        &meta(&version, system),
    );
    temp.put(&format!("files/{version}.myelin"), &base);
    let summary = run(&temp);
    assert!(summary.success() && outcome(&summary, &version).written);
    let mut copy = Repository::open(FsStorage(temp.out())).unwrap();
    copy.restore_version(&id, &version, 10).unwrap();
    let restored = copy.load_document(&id).unwrap();
    assert_eq!(restored.canvas_style().pattern, Some(CanvasPattern::Grid));
}

/// A result whose tile is the media file `name`, noting what reading it showed.
fn tiled(name: &str, media: &dyn Media) -> Result<Converted, ImportError> {
    let mut document = Document::new();
    let tile = CanvasTile {
        blob: name.into(),
        world_size: [8., 8.],
    };
    assert!(document.edit_canvas_style(CanvasStyleEdit::Tile(Some(Some(tile)))));
    let what = match media.read(name).unwrap() {
        None => Some(What::MissingMedia),
        Some(bytes) if sha(&bytes) != name => Some(What::CorruptMedia),
        Some(_) => None,
    };
    let notes = what.map(|what| Note {
        element: None,
        what,
    });
    Ok(Converted {
        bytes: document.encode(),
        media: Vec::new(),
        report: Report {
            notes: notes.into_iter().collect(),
            ..Report::default()
        },
    })
}

#[test]
fn missing_and_corrupt_media_convert_but_never_count_as_success() {
    let temp = Temp::new();
    let id = temp.note(1, &canvas().0);
    let name = sha(b"picture");
    let convert = |_: &Legacy, media: &dyn Media| tiled(&name, media);
    let validate = |_: &Legacy, converted: &Converted, _: &dyn Media| {
        if converted.report.notes.is_empty() {
            Validation::Passed
        } else {
            Validation::Unavailable
        }
    };
    let go = || {
        let tools = Tools {
            convert: &convert,
            validate: &validate,
        };
        run_with(&temp, CONVERT, tools).unwrap()
    };
    let copied = temp.out().join(format!("files/{name}.media"));

    for stored in [None, Some(&b"damaged"[..])] {
        if let Some(bytes) = stored {
            temp.put(&format!("files/{name}.media"), bytes);
        }
        let summary = go();
        assert_eq!(outcome(&summary, &id).group, Group::Missing);
        assert!(!summary.success() && outcome(&summary, &id).written);
        assert!(temp.output(&id).exists() && !copied.exists());
        assert!(outcome(&go(), &id).skipped, "nothing to redo yet");
    }

    temp.put(&format!("files/{name}.media"), b"picture");
    assert!(go().success());
    assert_eq!(fs::read(&copied).unwrap(), b"picture");
    assert!(outcome(&go(), &id).skipped);
}

#[cfg(unix)]
#[test]
fn a_write_failure_is_recoverable() {
    use std::os::unix::fs::PermissionsExt;
    let temp = Temp::new();
    let id = temp.note(1, &canvas().0);
    run(&temp);
    fs::remove_file(temp.output(&id)).unwrap();
    let files = temp.out().join("files");
    fs::set_permissions(&files, fs::Permissions::from_mode(0o500)).unwrap();
    let summary = run(&temp);
    fs::set_permissions(&files, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(outcome(&summary, &id).group, Group::Recoverable);
    assert!(!outcome(&summary, &id).written);
    assert!(run(&temp).success());
}

/// The real converter and validator over every document in `tests/fixtures/tauri`.
#[test]
fn a_repository_of_tauri_documents_is_converted_and_reported() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tauri");
    let temp = Temp::new();
    let mut names = Vec::new();
    for entry in fs::read_dir(&fixtures).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "yjs") {
            names.push(path.file_stem().unwrap().to_str().unwrap().to_owned());
        }
        for media in fs::read_dir(&path).into_iter().flatten() {
            let media = media.unwrap().path();
            let digest = media.file_stem().unwrap().to_str().unwrap();
            temp.put(&format!("files/{digest}.media"), &fs::read(&media).unwrap());
        }
    }
    names.sort();
    let ids: Vec<_> = (1..)
        .zip(&names)
        .map(|(n, name)| {
            let id = temp.note(n, &fs::read(fixtures.join(format!("{name}.yjs"))).unwrap());
            for i in 1.. {
                let Ok(update) = fs::read(fixtures.join(format!("{name}.{i}.update"))) else {
                    break;
                };
                temp.put(&format!(".native-updates/{id}/{i}.update"), &update);
            }
            id
        })
        .collect();
    let before = tree(&temp.source());
    let tools = || Tools {
        convert: &migrate::convert,
        validate: &output::validate,
    };
    let summary = run_with(&temp, CONVERT, tools()).unwrap();
    assert_eq!(tree(&temp.source()), before);
    assert_eq!(summary.documents.len(), names.len());

    let mut approved = 0;
    let copy = Repository::open(FsStorage(temp.out())).unwrap();
    for (name, id) in names.iter().zip(&ids) {
        let o = outcome(&summary, id);
        let (group, written) = match name.as_str() {
            "07-page-nodes" => (Group::Unsupported, true),
            "23-invalid" => (Group::Unsupported, false),
            "23-invalid-null-points" => (Group::Invalid, false),
            "14-latex" | "19-content-formats" => (Group::Unsupported, true),
            "08-tables" | "10-anchors" | "12-pdf-pages" | "24-onenote" => {
                (Group::Invalid, true)
            }
            _ if o.group == Group::Approved => (Group::Approved, true),
            _ => (Group::Converted, true),
        };
        assert_eq!((o.group, o.written), (group, written), "{name}: {o:?}");
        assert_eq!(temp.output(id).exists(), written, "{name}");
        assert!(!written || copy.load_document(id).is_ok(), "{name}");
        approved += usize::from(group == Group::Approved);
    }
    assert_eq!(approved, 5);

    let first = tree(&temp.out());
    let again = run_with(&temp, CONVERT, tools()).unwrap();
    for (name, id) in names.iter().zip(&ids) {
        let o = outcome(&again, id);
        assert_eq!(o.skipped, outcome(&summary, id).written, "{name}");
    }
    assert_eq!(tree(&temp.out()), first);

    // What the tool wrote is refused as a source, one document at a time.
    let done = Temp::new();
    let id = done.note(1, &fs::read(temp.output(&ids[0])).unwrap());
    let summary = run_with(&done, CONVERT, tools()).unwrap();
    assert_eq!(outcome(&summary, &id).group, Group::AlreadyMigrated);
}

#[test]
fn a_repository_upgraded_by_an_older_tauri_opens() {
    let temp = Temp::new();
    let id = temp.note(1, &canvas().0);
    // Kept beside the current marker as a backup of the old manifest.
    temp.put("manifest.legacy.json", br#"{"version":3,"nodes":{"a":{}}}"#);
    assert!(outcome(&run(&temp), &id).written);
}

#[test]
fn a_rerun_leaves_edited_documents_and_removes_what_the_source_dropped() {
    let temp = Temp::new();
    let (base, delta) = canvas();
    let (edited, gone) = (temp.note(1, &base), temp.note(2, &base));
    let folder = common::uuid(3);
    let record = json!({"version": 1, "links": [], "restoredFrom": null, "node": {
        "id": folder, "name": "Folder", "type": "folder", "parentId": null, "tags": [],
        "createdAt": 1, "modifiedAt": 2,
    }});
    let folder = format!("files/{folder}.meta.json");
    temp.put(&folder, &serde_json::to_vec(&record).unwrap());
    let tombstone = format!("files/{}.meta.json", common::uuid(4));
    let deleted =
        json!({"version": 1, "id": common::uuid(4), "deleted": true, "deletionId": "x"});
    temp.put(&tombstone, &serde_json::to_vec(&deleted).unwrap());
    temp.put("repository.json", br#"{"version":1}"#);
    run(&temp);
    assert!(temp.out().join(&folder).exists() && temp.out().join(&tombstone).exists());

    let mut work = Vec::new();
    for id in [&edited, &gone] {
        let mut document = Document::load(&fs::read(temp.output(id)).unwrap()).unwrap();
        document.add_layer();
        work.push(document.encode());
        fs::write(temp.output(id), work.last().unwrap()).unwrap();
        fs::remove_file(temp.source().join(format!("files/{gone}.meta.json"))).ok();
        fs::remove_file(temp.source().join(format!("files/{gone}.myelin"))).ok();
    }
    temp.put(&format!(".native-updates/{edited}/a.update"), &delta);
    fs::remove_file(temp.source().join(&folder)).unwrap();
    fs::remove_file(temp.source().join("repository.json")).unwrap();
    let summary = run(&temp);
    assert_eq!(outcome(&summary, &edited).group, Group::Refused);
    assert!(!summary.success());
    assert_eq!((summary.kept, summary.removed), (1, 2));
    for (id, bytes) in [&edited, &gone].into_iter().zip(&work) {
        assert_eq!(&fs::read(temp.output(id)).unwrap(), bytes);
    }
    assert!(!temp.out().join(&folder).exists());
    assert!(!temp.out().join("repository.json").exists());
    assert!(temp.out().join(&tombstone).exists());
}

#[test]
fn metadata_that_changes_after_listing_is_not_recorded_as_done() {
    let temp = Temp::new();
    let (first, second) = (temp.note(1, &canvas().0), temp.note(2, &canvas().0));
    let renamed = String::from_utf8(meta(&second, Value::Null))
        .unwrap()
        .replace("Secret title", "New title");
    let convert = |legacy: &Legacy, media: &dyn Media| {
        temp.put(&format!("files/{second}.meta.json"), renamed.as_bytes());
        migrate::convert(legacy, media)
    };
    let tools = Tools {
        convert: &convert,
        validate: &passed,
    };
    let summary = run_with(&temp, CONVERT, tools).unwrap();
    assert!(outcome(&summary, &first).written);
    assert_eq!(outcome(&summary, &second).group, Group::Recoverable);
    assert!(outcome(&run(&temp), &second).written);
    let copied = temp.out().join(format!("files/{second}.meta.json"));
    assert!(fs::read_to_string(copied).unwrap().contains("New title"));

    // Damaged metadata would stop the whole copy from opening.
    fs::write(temp.out().join(format!("files/{first}.meta.json")), b"{").unwrap();
    assert!(!outcome(&run(&temp), &first).skipped);
    assert!(Repository::open(FsStorage(temp.out())).is_ok());
}
