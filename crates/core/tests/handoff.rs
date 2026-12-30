//! Taking over what the Tauri app left. The folders in `fixtures/tauri-handoff` were written by that
//! app's own engine; `repository_handoff.rs` in its repository says how to write them again.
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use futures::executor::block_on;
use myelin_core::{
    block::{BlockKind, sha256_hex},
    doc::Document,
    repository::{
        FsStorage, MEDIA_TTL_MS, OpKind, Repository, RepositoryConfig, SyncState,
        handoff::adopt,
        manifest::{Manifest, NodeKind},
        remote::{Error, Remote, Result, sync},
        sync::{Plan, SnapFile, Snapshot},
    },
};
use serde_json::{Value, json};

const PICTURE: &[u8] = b"a picture only an unsaved edit shows";
const JOURNALED_PICTURE: &[u8] = b"a picture only the journal knows";
const LOCAL: &str = "repositories/local";
const GITHUB: &str = "repositories/github/owner__repo__main";

type Files = BTreeMap<String, Vec<u8>>;

struct Home(PathBuf);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_all(root: &Path) -> Files {
    fn walk(root: &Path, dir: &Path, out: &mut Files) {
        for e in fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let key = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned();
                out.insert(key, fs::read(&path).unwrap());
            }
        }
    }
    let mut out = Files::new();
    walk(root, root, &mut out);
    out
}

fn fixture(name: &str) -> Files {
    read_all(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tauri-handoff")
            .join(name),
    )
}

impl Home {
    fn new(files: &Files) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let home = Self(
            std::env::temp_dir().join(format!("myelin-handoff-{}-{n}", std::process::id())),
        );
        fs::create_dir_all(&home.0).unwrap();
        for (key, bytes) in files {
            home.put(key, bytes);
        }
        home
    }

    fn put(&self, key: &str, bytes: &[u8]) {
        let path = self.0.join(key);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn files(&self) -> Files {
        let mut files = read_all(&self.0);
        files.remove("repositories/.handoff.lock");
        files
    }

    /// What the app does at every start.
    fn open(&self, config: &RepositoryConfig) -> io::Result<Repository<FsStorage>> {
        adopt(&self.0, config)?;
        let storage = FsStorage(self.0.join(config.storage_dir()));
        match config {
            RepositoryConfig::Local => Repository::open(storage),
            _ => Repository::open_tracked(storage),
        }
    }

    fn refuses(&self, config: &RepositoryConfig, reason: &str) {
        let before = self.files();
        for _ in 0..2 {
            let e = self.open(config).err().expect("a refusal").to_string();
            assert!(e.contains(reason), "{e}");
        }
        assert_eq!(self.files(), before, "a refusal changed something");
    }
}

fn github() -> RepositoryConfig {
    RepositoryConfig::GitHub {
        owner: "owner".into(),
        repo: "repo".into(),
        branch: "main".into(),
        credential_id: "default".into(),
    }
}

fn labels(d: &Document) -> Vec<String> {
    let mut labels: Vec<_> = d.flag_blocks().map(|flag| flag.2.to_owned()).collect();
    labels.sort();
    labels
}

fn flag(d: &mut Document, label: &str) {
    let layer = d
        .layers()
        .last()
        .map(|l| l.id)
        .unwrap_or_else(|| d.add_layer());
    let kind = BlockKind::Flag {
        type_id: "todo".into(),
        label: label.into(),
    };
    d.add_block(layer, [0.0, 0.0, 10.0, 10.0], kind).unwrap();
}

/// A repository in the cloud that counts what reaches it.
#[derive(Default)]
struct Cloud {
    files: RefCell<Files>,
    commits: Cell<u32>,
    offline: Cell<bool>,
    /// Every path added or removed since the start.
    uploaded: RefCell<Vec<String>>,
}

impl Cloud {
    fn new(files: Files) -> Self {
        Self {
            files: RefCell::new(files),
            ..Self::default()
        }
    }

    fn state(&self) -> SyncState {
        let files = self.files.borrow();
        let revision = |key: &str| Some(sha256_hex(files.get(key)?));
        let mut sync = SyncState {
            head_revision: Some(format!("head-{}", self.commits.get())),
            ..SyncState::default()
        };
        for key in files.keys().filter(|k| !k.ends_with(".json")) {
            let id = key["files/".len()..].split('.').next().unwrap();
            sync.file_revisions.insert(id.into(), revision(key));
        }
        sync
    }
}

impl Remote for Cloud {
    async fn head(&self) -> Result<String> {
        if self.offline.get() {
            return Err(Error::Network("offline".into()));
        }
        Ok(format!("head-{}", self.commits.get()))
    }

    async fn download_snapshot(
        &self,
        _: &SyncState,
        _: &HashSet<String>,
        _: &HashMap<String, Vec<u8>>,
    ) -> Result<Snapshot> {
        let files = self.files.borrow();
        let records: HashMap<_, _> = (files.iter())
            .filter(|(k, _)| k.ends_with(".json") && *k != "manifest.json")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let (manifest, corrupt) = Manifest::from_records(&records);
        let contents = (manifest.live().filter(|n| n.kind == NodeKind::File))
            .map(|n| {
                let key = format!("files/{}.{}", n.id, n.file_type.as_deref().unwrap());
                (n.id.clone(), SnapFile::Bytes(files[&key].clone()))
            })
            .collect();
        Ok(Snapshot {
            manifest,
            records,
            marker: files.contains_key("manifest.json"),
            files: contents,
            sync: self.state(),
            corrupt,
        })
    }

    async fn upload(&self, plan: &Plan, _: &str) -> Result<SyncState> {
        for (key, bytes) in &plan.additions {
            self.files.borrow_mut().insert(key.clone(), bytes.clone());
            self.uploaded.borrow_mut().push(key.clone());
        }
        for key in &plan.deletions {
            self.files.borrow_mut().remove(key);
            self.uploaded.borrow_mut().push(format!("-{key}"));
        }
        self.commits.set(self.commits.get() + 1);
        Ok(self.state())
    }
}

#[test]
fn a_killed_local_library_keeps_its_last_edits_identity_and_history() {
    let old = fixture("local");
    let home = Home::new(&old);
    let mut repo = home.open(&RepositoryConfig::Local).unwrap();

    let mut doc = repo.load_document("note").unwrap();
    assert_eq!(labels(&doc), ["saved", "unsaved"]);
    let picture = sha256_hex(PICTURE);
    assert_eq!(&*repo.read_media(&picture).unwrap().unwrap(), PICTURE);
    let node = repo.get("note").unwrap().clone();
    assert_eq!(
        (node.tags, node.parent_id),
        (vec!["kept".into()], Some("folder".into()))
    );
    assert_eq!(repo.settings().colors["pen"], json!(["#123456"]));
    assert!(repo.manifest().deletion_id("gone").is_some());
    let versions = repo.versions("note");
    assert_eq!(versions.len(), 1);
    assert_eq!(
        labels(&repo.load_document(&versions[0].id).unwrap()),
        ["saved"]
    );

    // Everything but the folded note and that app's bookkeeping is the same file with the same bytes.
    let taken = home.files();
    for (key, bytes) in &old {
        let own = [".native-", "/note.myelin"]
            .iter()
            .any(|part| key.contains(part));
        assert!(
            taken.get(key) == Some(bytes) || (own && !key.contains(".before-version-1")),
            "{key} changed"
        );
    }
    // What was taken out of use is all still there.
    for (key, bytes) in old.iter().filter(|(key, _)| key.contains("/.native-")) {
        let aside = key.replace(LOCAL, "repositories/.tauri-handoff/local");
        assert_eq!(taken.get(&aside), Some(bytes), "{aside}");
        assert!(!taken.contains_key(key), "{key}");
    }

    let before = doc.state_vector();
    flag(&mut doc, "native");
    repo.save_update("note", &doc.update_since(&before), &doc.lineage(), &[], 9)
        .unwrap();
    drop(repo);
    let settled = home.files();
    let repo = home.open(&RepositoryConfig::Local).unwrap();
    assert_eq!(
        home.files(),
        settled,
        "a second start takes nothing over again"
    );
    assert_eq!(
        labels(&repo.load_document("note").unwrap()),
        ["native", "saved", "unsaved"]
    );
}

#[test]
fn a_change_only_the_journal_holds_survives_with_its_picture() {
    let old = fixture("journal");
    let journal = format!("{LOCAL}/.native-journal.json");
    assert!(old.contains_key(&journal));
    let whole = Home::new(&old);
    let mut repo = whole.open(&RepositoryConfig::Local).unwrap();
    let doc = repo.load_document("note").unwrap();
    assert_eq!(labels(&doc), ["journaled", "saved", "unsaved"]);
    // Early and late scans.
    for day in [0, 1, 29, 30, 31, 365] {
        let now = 1_000 + day * (MEDIA_TTL_MS / 30);
        assert_eq!(repo.cleanup_media(now).unwrap(), Vec::<String>::new());
    }
    for picture in [PICTURE, JOURNALED_PICTURE] {
        assert_eq!(
            &*repo.read_media(&sha256_hex(picture)).unwrap().unwrap(),
            picture
        );
    }
    drop(repo);

    // Stopped after any step, the next start reaches the same notes.
    let done = whole.files();
    let state = [
        ".native-updates/note",
        ".native-journal.json",
        ".native-sync.json",
    ];
    for stopped in 0..=state.len() {
        let home = Home::new(&old);
        for key in [
            "files/note.myelin",
            "files/note.meta.json",
            "repository.json",
        ] {
            home.put(&format!("{LOCAL}/{key}"), &done[&format!("{LOCAL}/{key}")]);
        }
        for name in &state[..stopped] {
            let to = home.0.join("repositories/.tauri-handoff/local").join(name);
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::rename(home.0.join(LOCAL).join(name), to).unwrap();
        }
        let repo = home.open(&RepositoryConfig::Local).unwrap();
        let doc = repo.load_document("note").unwrap();
        assert_eq!(labels(&doc), ["journaled", "saved", "unsaved"], "{stopped}");
    }
}

#[test]
fn a_journaled_file_replaces_the_edits_it_already_contains() {
    let mut old = fixture("local");
    let saved = old[&format!("{LOCAL}/files/note.myelin")].clone();
    old.insert(format!("{LOCAL}/files/.note.myelin.journal.tmp"), saved);
    let journal = json!({"files": [{"name": "note.myelin", "staged": true}]});
    old.insert(
        format!("{LOCAL}/.native-journal.json"),
        journal.to_string().into(),
    );
    let home = Home::new(&old);
    let repo = home.open(&RepositoryConfig::Local).unwrap();
    assert_eq!(labels(&repo.load_document("note").unwrap()), ["saved"]);
}

#[test]
fn local_work_that_cannot_be_read_stops_the_takeover_and_changes_nothing() {
    let old = fixture("local");
    let update = (old.keys())
        .find(|k| k.contains(".native-updates/"))
        .unwrap()
        .clone();
    let node = |kind: &str| {
        json!({"version": 1, "links": [], "node": {"id": "old", "name": "Old", "type": "file", "fileType": kind, "parentId": null, "tags": [], "createdAt": 1, "modifiedAt": 1}}).to_string()
    };
    let cases: [(&str, &str, String, &str); 9] = [
        (
            "a recovery error",
            ".native-recovery-error",
            "Metadata is damaged".into(),
            "Metadata is damaged",
        ),
        (
            "a journal",
            ".native-journal.json",
            "{".into(),
            "last change cannot be read",
        ),
        (
            "a journal that leaves the folder",
            ".native-journal.json",
            json!({"files": [{"name": "../escape", "bytes": ""}]}).to_string(),
            "bad file name",
        ),
        (
            "a record",
            "files/other.meta.json",
            "{".into(),
            "files/other.meta.json cannot be read",
        ),
        (
            "an unconverted note",
            "files/old.meta.json",
            node("mcanvas"),
            "old format",
        ),
        (
            "sync state",
            ".native-sync.json",
            "{".into(),
            ".native-sync.json cannot be read",
        ),
        ("a queue", "outbox.json", "{".into(), "not in a format"),
        (
            "a queue from somewhere else",
            "outbox.json",
            r#"[{"kind":"push-note","nodeId":"a"},{"kind":"later"}]"#.into(),
            "not in a format",
        ),
        (
            "a newer library",
            "manifest.json",
            r#"{"version":5}"#.into(),
            "not the one both apps share",
        ),
    ];
    for (what, key, bytes, reason) in cases {
        println!("{what}");
        let home = Home::new(&old);
        home.put(&format!("{LOCAL}/{key}"), bytes.as_bytes());
        home.refuses(&RepositoryConfig::Local, reason);
    }
    for damaged in [update.as_str(), "repositories/local/files/note.myelin"] {
        let home = Home::new(&old);
        home.put(damaged, b"MYELIN\x01\x01damaged");
        home.refuses(
            &RepositoryConfig::Local,
            "The unsaved edits of \"note.myelin\"",
        );
    }

    // The converter gave this one up, so waiting for it would lock the library for good.
    let home = Home::new(&old);
    home.put(
        &format!("{LOCAL}/files/old.meta.json"),
        node("mcanvas").as_bytes(),
    );
    home.put(&format!("{LOCAL}/files/old.myelin"), b"old bytes");
    home.put(
        &format!("{LOCAL}/.native-sync.json"),
        br#"{"unconverted":{"old":"damaged"}}"#,
    );
    let repo = home.open(&RepositoryConfig::Local).unwrap();
    assert!(repo.get("old").is_some());
    assert_eq!(
        home.files()[&format!("{LOCAL}/files/old.myelin")],
        b"old bytes"
    );
}

#[test]
fn a_library_that_never_moved_is_not_hidden_by_an_empty_one() {
    let moved = fixture("local");
    let prefix = format!("{LOCAL}/");
    let unmoved: Files = (moved.iter())
        .map(|(k, v)| (k.strip_prefix(&prefix).unwrap_or(k).to_owned(), v.clone()))
        .collect();
    let home = Home::new(&unmoved);
    home.refuses(&RepositoryConfig::Local, "newer than 0.4.7");
    assert!(!home.0.join(LOCAL).exists());

    let home = Home::new(&Files::new());
    home.put("repositories/.local-move/record.json", b"{}");
    home.refuses(&RepositoryConfig::Local, "newer than 0.4.7");

    // An empty library an older version left there is not notes, and nor are other files.
    let home = Home::new(&moved);
    home.put("manifest.json", br#"{"version":4}"#);
    home.put(
        "repository.json",
        br#"{"version":1,"colors":{"pen":[],"highlighter":[],"text":[],"folder":[]}}"#,
    );
    home.put(".native-sync.json", b"{}");
    home.open(&RepositoryConfig::Local).unwrap();
    home.open(&RepositoryConfig::Local).unwrap();
}

#[test]
fn a_synced_copy_is_replaced_by_the_remote_and_none_of_its_queue_is_sent() {
    let old = fixture("github");
    let queue: Value = serde_json::from_slice(&old[&format!("{GITHUB}/outbox.json")]).unwrap();
    for kind in ["push-note", "upsert-manifest-node", "delete-manifest-node"] {
        assert!(
            queue
                .as_array()
                .unwrap()
                .iter()
                .any(|op| op["kind"] == kind),
            "{kind}"
        );
    }
    let home = Home::new(&old);
    let cloud = Cloud::new(fixture("remote"));
    let remote = cloud.files.borrow().clone();
    cloud.offline.set(true);

    // Without a connection it waits, however often it is started.
    for _ in 0..2 {
        let mut repo = home.open(&github()).unwrap();
        assert!(repo.awaits_remote().unwrap());
        assert!(block_on(sync(&mut repo, &cloud)).is_err());
        assert!(repo.awaits_remote().unwrap());
        assert!(!repo.is_dirty() && repo.sync_state().last_remote_sync_at.is_none());
    }
    let aside: Files = (home.files().into_iter())
        .filter_map(|(k, v)| {
            Some((
                k.strip_prefix("repositories/.tauri-handoff/github/")?
                    .to_owned(),
                v,
            ))
        })
        .collect();
    let expected: Files = (old.iter())
        .map(|(k, v)| (k.replace("repositories/github/", ""), v.clone()))
        .collect();
    assert_eq!(aside, expected, "the old copy is kept whole");

    cloud.offline.set(false);
    let mut repo = home.open(&github()).unwrap();
    block_on(sync(&mut repo, &cloud)).unwrap();
    assert!(!repo.awaits_remote().unwrap());
    assert_eq!(labels(&repo.load_document("synced").unwrap()), ["synced"]);
    assert!(repo.get("deleted").is_some(), "its deletion was given up");
    assert!(repo.get("note").is_none(), "its upload was given up");
    for day in [0, 31, 62] {
        assert!(
            repo.cleanup_media(1_000 + day * (MEDIA_TTL_MS / 30))
                .unwrap()
                .is_empty()
        );
    }
    block_on(sync(&mut repo, &cloud)).unwrap();
    // The first sync writes the settings back in this app's key order, with the same values.
    assert_eq!(*cloud.uploaded.borrow(), ["repository.json"]);
    let settings = |files: &Files| {
        let mut settings: Value = serde_json::from_slice(&files["repository.json"]).unwrap();
        settings.as_object_mut().unwrap().remove("generation");
        settings
    };
    assert_eq!(settings(&cloud.files.borrow()), settings(&remote));
    let notes = |files: &Files| {
        let mut files = files.clone();
        files.remove("repository.json");
        files
    };
    assert_eq!(notes(&cloud.files.borrow()), notes(&remote));

    // This app's own queue outlives a restart.
    let mut doc = repo.load_document("seen").unwrap();
    let before = doc.state_vector();
    flag(&mut doc, "native");
    repo.save_update("seen", &doc.update_since(&before), &doc.lineage(), &[], 9)
        .unwrap();
    repo.delete("synced").unwrap();
    let queued = repo.outbox().to_vec();
    drop(repo);
    let mut repo = home.open(&github()).unwrap();
    assert_eq!(repo.outbox(), queued);
    assert!(queued.iter().any(|op| op.kind == OpKind::DeleteNode));
    block_on(sync(&mut repo, &cloud)).unwrap();
    let uploaded = cloud.uploaded.borrow();
    assert!(uploaded.contains(&"files/seen.myelin".into()));
    assert!(uploaded.contains(&"-files/synced.myelin".into()));
    assert!(
        !uploaded
            .iter()
            .any(|key| key.contains("note") || key.contains("deleted"))
    );
}

#[test]
fn a_stopped_replacement_of_a_synced_copy_goes_on() {
    let old = fixture("github");
    let aside =
        |k: &str| k.replace("repositories/github", "repositories/.tauri-handoff/github");
    let home = Home::new(&old.iter().map(|(k, v)| (aside(k), v.clone())).collect());
    // Even with the new folder made, but not yet marked.
    fs::create_dir_all(home.0.join(GITHUB)).unwrap();
    assert!(home.open(&github()).unwrap().awaits_remote().unwrap());

    // An earlier copy that was set aside is not written over.
    let mut both = old.clone();
    both.insert(aside(&format!("{GITHUB}/earlier")), b"kept".to_vec());
    let home = Home::new(&both);
    home.open(&github()).unwrap();
    let files = home.files();
    assert_eq!(files[&aside(&format!("{GITHUB}/earlier"))], b"kept");
    let second = aside(&format!("{GITHUB}~2/outbox.json"));
    assert_eq!(files[&second], old[&format!("{GITHUB}/outbox.json")]);
}

#[test]
fn unclear_and_native_state_is_never_taken_for_the_earlier_apps() {
    let old = fixture("github");
    let native = br#"[{"kind":"upsert-node","nodeId":"a","queueRevision":"r"}]"#;
    for (key, bytes, reason) in [
        (
            "journal.bin",
            b"\0".as_slice(),
            "both this app and the earlier",
        ),
        ("sync.json", b"{}", "both this app and the earlier"),
        ("outbox.json", native, "both this app and the earlier"),
        ("outbox.json", b"{", "not in a format"),
        (
            ".handoff.json",
            br#"{"version":1,"fromRemote":true}"#,
            "both this app and the earlier",
        ),
        (".handoff.json", br#"{"version":2}"#, "newer version"),
    ] {
        let home = Home::new(&old);
        home.put(&format!("{GITHUB}/{key}"), bytes);
        home.refuses(&github(), reason);
    }

    // Notes with no sign of whose they are or what was synced.
    let home = Home::new(&old);
    fs::remove_file(home.0.join(GITHUB).join(".native-sync.json")).unwrap();
    fs::remove_file(home.0.join(GITHUB).join("outbox.json")).unwrap();
    home.refuses(&github(), "nothing that says which app");

    // A queue alone is enough when it can only be the earlier app's.
    let home = Home::new(&old);
    fs::remove_file(home.0.join(GITHUB).join(".native-sync.json")).unwrap();
    assert!(home.open(&github()).unwrap().awaits_remote().unwrap());

    // This app's own repository, with work a crash left in its journal.
    let home = Home::new(&Files::new());
    let mut repo = home.open(&github()).unwrap();
    assert!(!repo.awaits_remote().unwrap());
    repo.create_document("n", None, &Document::new(), 1)
        .unwrap();
    let queued = repo.outbox().to_vec();
    drop(repo);
    home.put(&format!("{GITHUB}/journal.bin"), b"");
    assert_eq!(home.open(&github()).unwrap().outbox(), queued);
}

#[test]
fn a_provider_without_a_client_is_refused_and_left_alone() {
    let drive = json!({"kind": "google-drive", "folderName": "Myelin", "folderId": "folder", "credentialId": "default"});
    let config: RepositoryConfig = serde_json::from_value(drive).unwrap();
    assert_eq!(config, RepositoryConfig::Unsupported);
    let home = Home::new(&fixture("local"));
    home.refuses(&config, "Google Drive");
    let drive = "repositories/google-drive/folder/outbox.json";
    let before = home.files()[drive].clone();
    home.open(&RepositoryConfig::Local).unwrap();
    assert_eq!(home.files()[drive], before);
}

#[cfg(unix)]
#[test]
fn links_are_refused() {
    let outside = Home::new(&Files::new());
    for link in [
        "repositories/local/files",
        "repositories/local/.native-updates",
        "repositories/.tauri-handoff",
    ] {
        let home = Home::new(&fixture("local"));
        let path = home.0.join(link);
        if path.exists() {
            fs::rename(&path, home.0.join("kept")).unwrap();
        }
        std::os::unix::fs::symlink(&outside.0, &path).unwrap();
        assert!(home.open(&RepositoryConfig::Local).is_err(), "{link}");
    }
    assert!(outside.files().is_empty());
}

/// Why the takeover comes first: what the plain reader does with the same folders.
#[test]
fn the_plain_reader_does_not_understand_the_earlier_apps_state() {
    let home = Home::new(&fixture("local"));
    let mut repo = Repository::open(FsStorage(home.0.join(LOCAL))).unwrap();
    assert_eq!(
        labels(&repo.load_document("note").unwrap()),
        ["saved"],
        "without the last edit"
    );
    // It cannot see what that edit cites either, so it must not collect.
    let picture = sha256_hex(PICTURE);
    for day in [0, 31] {
        repo.cleanup_media(1_000 + day * (MEDIA_TTL_MS / 30))
            .unwrap();
    }
    assert!(repo.read_media(&picture).unwrap().is_some());

    let home = Home::new(&fixture("github"));
    let root = home.0.join(GITHUB);
    let e = Repository::open_tracked(FsStorage(root.clone()))
        .err()
        .unwrap();
    assert!(e.to_string().contains("unknown variant"), "{e}");
    // Dropping the queue alone would send what it held.
    fs::remove_file(root.join("outbox.json")).unwrap();
    // It has no upload for this type, and would stop there.
    fs::remove_file(root.join("files/sheet.meta.json")).unwrap();
    let cloud = Cloud::new(fixture("remote"));
    let mut repo = Repository::open_tracked(FsStorage(root)).unwrap();
    for _ in 0..2 {
        block_on(sync(&mut repo, &cloud)).unwrap();
    }
    assert!(
        cloud
            .uploaded
            .borrow()
            .contains(&"files/note.myelin".into())
    );
}
