use std::collections::HashMap;

use myelin_core::{
    block::{BlockKind, sha256_hex},
    doc::Document,
    repository::{
        Captured, IdSource, MemStorage, Node, NodeKind, Op, OpKind, Repository, SyncState,
        manifest::{Entry, Manifest},
        sync::{Plan, SnapFile, Snapshot, plan, replay},
    },
};

fn ids() -> IdSource {
    let mut n = 0;
    Box::new(move || {
        n += 1;
        format!("r{n}")
    })
}

fn repo() -> Repository<MemStorage> {
    Repository::open_with(MemStorage::default(), true, ids()).unwrap()
}

fn node(id: &str, parent: Option<&str>, kind: NodeKind) -> Node {
    let mut n = Node::new(id, id, kind, 1);
    n.parent_id = parent.map(Into::into);
    n
}

fn remote(entries: Vec<Entry>, files: &[(&str, Vec<u8>)]) -> Snapshot {
    let mut manifest = Manifest::default();
    for e in entries {
        let id = match &e {
            Entry::Live { node, .. } => node.id.clone(),
            Entry::Deleted { id, .. } => id.clone(),
        };
        manifest.entries.insert(id, e);
    }
    Snapshot {
        manifest,
        records: HashMap::new(),
        marker: true,
        files: files
            .iter()
            .map(|(k, v)| (k.to_string(), SnapFile::Bytes(v.clone())))
            .collect(),
        sync: SyncState::default(),
        corrupt: Vec::new(),
    }
}

fn live(n: Node) -> Entry {
    Entry::live(n, None)
}

fn run(c: &Captured, r: Snapshot) -> Plan {
    plan(c, r, || "gen".into()).unwrap()
}

fn doc_with_stroke(base: &Document, x: u32) -> Document {
    let mut d = Document::load(&base.encode()).unwrap();
    let l = d.layers()[0].id;
    d.add_stroke(l, &[[x, 0], [x + 1, 1]]);
    d
}

fn base_doc() -> Document {
    let mut d = Document::new();
    d.add_layer();
    d
}

fn stroke_count(bytes: &[u8]) -> usize {
    let d = Document::load(bytes).unwrap();
    d.strokes(d.layers()[0].id, 0).len()
}

fn bytes_of(p: &Plan, id: &str) -> Vec<u8> {
    p.snapshot.files[id].read().unwrap().into_owned()
}

#[test]
fn delete_cascades_and_removes_files() {
    let mut r = repo();
    for n in [
        node("f", None, NodeKind::Folder),
        node("c", Some("f"), NodeKind::File),
    ] {
        r.put_node(&n).unwrap();
    }
    r.delete("f").unwrap();
    let c = r.capture().unwrap();
    let rev = c
        .outbox
        .iter()
        .find(|o| o.kind == OpKind::DeleteNode)
        .unwrap()
        .queue_revision
        .clone();
    let rem = remote(
        vec![
            live(node("f", None, NodeKind::Folder)),
            live(node("c", Some("f"), NodeKind::File)),
            live(node("other", Some("c"), NodeKind::File)),
        ],
        &[("c", vec![1])],
    );
    let p = run(&c, rem);
    for id in ["f", "c", "other"] {
        assert_eq!(
            p.snapshot.manifest.deletion_id(id),
            Some(rev.as_str()),
            "{id}"
        );
    }
    assert!(p.deletions.contains(&"files/c.myelin".to_string()));
    assert!(!p.snapshot.files.contains_key("c"));
}

#[test]
fn deleted_id_is_not_resurrected_without_a_matching_restore() {
    let mut r = repo();
    r.put_node(&node("a", None, NodeKind::File)).unwrap();
    r.save_document("a", &base_doc(), 5).unwrap();
    let c = r.capture().unwrap();
    let rev = c
        .outbox
        .iter()
        .find(|o| matches!(o.kind, OpKind::PushNote { .. }))
        .unwrap()
        .queue_revision
        .clone();
    let rem = remote(vec![Entry::deleted("a", "gone")], &[]);
    let p = run(&c, rem);
    assert_eq!(p.snapshot.manifest.deletion_id("a"), Some("gone"));
    let copy = p
        .snapshot
        .manifest
        .node(&format!("conflict-{rev}"))
        .unwrap();
    assert_eq!(copy.name, "a (Recovered deleted file)");
    assert_eq!(bytes_of(&p, &copy.id), c.files["a"]);
    assert!(
        p.additions
            .contains_key(&format!("files/conflict-{rev}.myelin"))
    );
}

#[test]
fn restore_citing_the_tombstone_is_accepted() {
    let mut local = Manifest::default();
    local.entries.insert(
        "a".into(),
        Entry::live(node("a", None, NodeKind::File), Some("gone".into())),
    );
    let ops = [Op {
        kind: OpKind::UpsertNode,
        node_id: Some("a".into()),
        queue_revision: "q".into(),
    }];
    let mut m = remote(vec![Entry::deleted("a", "gone")], &[]).manifest;
    replay(&mut m, &local, &ops).unwrap();
    assert!(m.node("a").is_some());
    let mut m = remote(vec![Entry::deleted("a", "other")], &[]).manifest;
    replay(&mut m, &local, &ops).unwrap();
    assert!(m.node("a").is_none());
}

fn push(id: &str, rev: &str, base: Option<&str>) -> Op {
    Op {
        kind: OpKind::PushNote {
            base_file_revision: base.map(Into::into),
            replace_file: false,
        },
        node_id: Some(id.into()),
        queue_revision: rev.into(),
    }
}

fn opaque_capture(local: &[u8], base: Option<&str>) -> Captured {
    let mut n = node("p", None, NodeKind::File);
    n.name = "picture.png".into();
    n.file_type = Some("png".into());
    n.modified_at = 1_700_000_000_000;
    let mut manifest = Manifest::default();
    manifest.entries.insert("p".into(), live(n));
    Captured {
        manifest,
        outbox: vec![push("p", "q1", base)],
        files: HashMap::from([("p".into(), local.to_vec())]),
        synced: HashMap::new(),
    }
}

#[test]
fn diverged_non_canvas_file_becomes_a_conflicted_copy() {
    let mut orig = node("p", None, NodeKind::File);
    orig.file_type = Some("png".into());
    let p = run(
        &opaque_capture(b"mine", Some(&sha256_hex(b"old"))),
        remote(vec![live(orig.clone())], &[("p", b"theirs".to_vec())]),
    );
    assert_eq!(bytes_of(&p, "p"), b"theirs");
    assert_eq!(p.snapshot.manifest.node("p"), Some(&orig));
    let copy = p.snapshot.manifest.node("conflict-q1").unwrap();
    assert_eq!(copy.name, "picture (Conflicted copy 202311142213).png");
    assert_eq!(p.additions["files/conflict-q1.png"], b"mine");
    assert!(!p.additions.contains_key("files/p.png"));
    let fast = run(
        &opaque_capture(b"mine", Some(&sha256_hex(b"theirs"))),
        remote(vec![live(orig)], &[("p", b"theirs".to_vec())]),
    );
    assert_eq!(fast.additions["files/p.png"], b"mine");
}

#[test]
fn concurrent_canvas_edits_merge() {
    let base = base_doc();
    let theirs = doc_with_stroke(&base, 10);
    let mut r = repo();
    r.put_node(&node("a", None, NodeKind::File)).unwrap();
    r.save_document("a", &doc_with_stroke(&base, 50), 2)
        .unwrap();
    let c = r.capture().unwrap();
    let rem = remote(
        vec![live(node("a", None, NodeKind::File))],
        &[("a", theirs.encode())],
    );
    let p = run(&c, rem);
    assert_eq!(stroke_count(&bytes_of(&p, "a")), 2);
    assert_eq!(p.additions["files/a.myelin"], bytes_of(&p, "a"));
}

#[test]
fn media_is_uploaded_once_with_its_document() {
    let mut r = repo();
    r.put_node(&node("a", None, NodeKind::File)).unwrap();
    let mut d = base_doc();
    let l = d.layers()[0].id;
    let blob = d.blobs.insert(b"pdf".to_vec().into());
    d.add_block(
        l,
        [0.0; 4],
        BlockKind::Pdf {
            blob: blob.clone(),
            pages: vec![[1.0, 1.0]],
        },
    )
    .unwrap();
    r.save_document("a", &d, 2).unwrap();
    let c = r.capture().unwrap();
    let rem = remote(vec![live(node("a", None, NodeKind::File))], &[]);
    let p = run(&c, rem);
    assert_eq!(p.additions[&format!("files/{blob}.media")], b"pdf");
    assert!(p.snapshot.manifest.node(&blob).is_some());
    assert!(p.additions.contains_key("files/a.myelin"));
}

#[test]
fn folder_ancestry_cycle_is_an_error() {
    let mut local = Manifest::default();
    local
        .entries
        .insert("a".into(), live(node("a", Some("a"), NodeKind::Folder)));
    let c = Captured {
        manifest: local,
        outbox: vec![Op {
            kind: OpKind::UpsertNode,
            node_id: Some("a".into()),
            queue_revision: "q".into(),
        }],
        files: HashMap::new(),
        synced: HashMap::new(),
    };
    assert!(plan(&c, remote(vec![], &[]), || "g".into()).is_err());
}

#[test]
fn generation_changes_only_when_something_does() {
    let mut r = repo();
    r.put_node(&node("a", None, NodeKind::Folder)).unwrap();
    let first = run(&r.capture().unwrap(), remote(vec![], &[]));
    let generation = || first.snapshot.manifest.settings.extra["generation"].clone();
    assert_eq!(generation(), "gen");
    let empty = Captured {
        manifest: Manifest::default(),
        outbox: vec![],
        files: HashMap::new(),
        synced: HashMap::new(),
    };
    let again = plan(&empty, first.snapshot.clone(), || "new".into()).unwrap();
    assert!(again.additions.is_empty() && again.deletions.is_empty());
    assert_eq!(
        again.snapshot.manifest.settings.extra["generation"],
        generation()
    );
}

#[test]
fn apply_merges_remote_state_and_keeps_edits_made_during_the_sync() {
    let base = base_doc();
    let mut r = repo();
    r.put_node(&node("a", None, NodeKind::File)).unwrap();
    r.save_document("a", &doc_with_stroke(&base, 50), 2)
        .unwrap();
    r.put_node(&node("gone", None, NodeKind::File)).unwrap();
    r.save_document("gone", &base, 2).unwrap();
    let synced: Vec<_> = r
        .outbox()
        .iter()
        .filter(|o| o.node_id.as_deref() == Some("gone"))
        .map(|o| o.queue_revision.clone())
        .collect();
    r.ack(&synced).unwrap();
    let c = r.capture().unwrap();
    let rem = remote(
        vec![
            live(node("a", None, NodeKind::File)),
            live(node("new", None, NodeKind::File)),
            Entry::deleted("gone", "d"),
        ],
        &[
            ("a", doc_with_stroke(&base, 10).encode()),
            ("new", base.encode()),
        ],
    );
    let p = run(&c, rem);
    r.save_document(
        "a",
        &doc_with_stroke(&Document::load(&c.files["a"]).unwrap(), 90),
        3,
    )
    .unwrap();
    let sync = SyncState {
        head_revision: Some("h".into()),
        ..SyncState::default()
    };
    let ch = r.apply_plan(&c, p, sync).unwrap();
    assert!(ch.changed.contains(&"new".to_string()));
    assert_eq!(r.sync_state().head_revision.as_deref(), Some("h"));
    assert!(r.sync_state().last_remote_sync_at.is_some());
    assert_eq!(stroke_count(&r.load_document("a").unwrap().encode()), 3);
    assert!(r.load_document("new").is_ok());
    // "gone" is tombstoned remotely, so another device removed it.
    assert!(r.get("gone").is_none() && ch.deleted.contains(&"gone".to_string()));
    let kept: Vec<_> = r
        .outbox()
        .iter()
        .map(|o| (o.node_id.clone().unwrap(), o.kind.clone()))
        .collect();
    assert!(kept.iter().any(|(id, k)| id == "a"
        && matches!(
            k,
            OpKind::PushNote {
                base_file_revision: Some(_),
                ..
            }
        )));
    assert!(kept.iter().all(|(id, _)| id == "a"));
}

#[test]
fn apply_recovers_an_edit_queued_after_capture_on_a_remotely_deleted_file() {
    let mut r = repo();
    r.put_node(&node("a", None, NodeKind::File)).unwrap();
    r.save_document("a", &base_doc(), 2).unwrap();
    let c = r.capture().unwrap();
    let p = run(&c, remote(vec![Entry::deleted("a", "gone")], &[]));
    r.save_document("a", &doc_with_stroke(&base_doc(), 1), 3)
        .unwrap();
    r.apply_plan(&c, p, SyncState::default()).unwrap();
    assert!(r.get("a").is_none());
    let rec = r
        .nodes()
        .into_iter()
        .find(|n| n.name.ends_with("(Recovered deleted file)"))
        .unwrap()
        .id
        .clone();
    assert!(r.load_document(&rec).is_ok());
    assert!(
        r.outbox()
            .iter()
            .all(|o| o.node_id.as_deref() == Some(rec.as_str()))
    );
    assert!(
        r.outbox()
            .iter()
            .any(|o| matches!(o.kind, OpKind::PushNote { .. }))
    );
}

#[test]
fn canvas_admission_precedes_upload_shortcuts() {
    let n = node("a", None, NodeKind::File);
    let mut r = repo();
    r.put_node(&n).unwrap();
    r.save_document("a", &base_doc(), 1).unwrap();
    let mut c = r.capture().unwrap();
    let existing = |bytes| remote(vec![live(n.clone())], &[("a", bytes)]);
    let reject = |c: &Captured, snapshot| {
        assert!(
            matches!(plan(c, snapshot, || "g".into()), Err(e) if e.kind() == std::io::ErrorKind::InvalidData)
        );
    };
    reject(&c, existing(vec![]));
    let valid = c.files["a"].clone();
    c.files.insert("a".into(), vec![0, 0]);
    reject(&c, existing(vec![0, 0]));
    reject(&c, remote(vec![], &[]));
    reject(&c, remote(vec![Entry::deleted("a", "d")], &[]));
    c.files.insert("a".into(), valid);
    for op in &mut c.outbox {
        if let OpKind::PushNote { replace_file, .. } = &mut op.kind {
            *replace_file = true;
        }
    }
    reject(&c, existing(vec![0, 0]));
}

#[test]
fn invalid_first_download_does_not_publish_manifest_or_sync_head() {
    for bytes in [vec![], vec![0, 0], b"MYELIN\x01\x01\x00\x00extra".to_vec()] {
        let mut r = repo();
        let c = r.capture().unwrap();
        let p = run(
            &c,
            remote(vec![live(node("a", None, NodeKind::File))], &[("a", bytes)]),
        );
        let sync = SyncState {
            head_revision: Some("bad".into()),
            ..SyncState::default()
        };
        assert_eq!(
            r.apply_plan(&c, p, sync).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert!(r.capture().unwrap().manifest.node("a").is_none());
        assert!(r.sync_state().head_revision.is_none());
    }
}
