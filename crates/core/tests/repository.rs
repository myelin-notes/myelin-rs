use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use myelin_core::{
    block::{BlockKind, sha256_hex},
    doc::Document,
    repository::{
        FsStorage, MEDIA_TTL_MS, MemStorage, Node, NodeKind, Op, OpKind, Repository,
        SettingKind, Storage, storage::Op as Write,
    },
};

const DAY: u64 = 24 * 60 * 60 * 1000;

fn file(id: &str) -> Node {
    Node::new(id, id, NodeKind::File, 1)
}

fn doc_with_pdf(bytes: &[u8]) -> (Document, String) {
    let mut d = Document::new();
    let l = d.add_layer();
    let blob = d.blobs.insert(bytes.to_vec().into());
    d.add_block(
        l,
        [0.0, 0.0, 10.0, 10.0],
        BlockKind::Pdf {
            blob: blob.clone(),
            pages: vec![[1.0, 1.0]],
        },
    )
    .unwrap();
    (d, blob.to_string())
}

struct Shared(Arc<MemStorage>);

impl Storage for Shared {
    fn read(&self, k: &str) -> std::io::Result<Option<Vec<u8>>> {
        self.0.read(k)
    }
    fn write(&self, k: &str, b: &[u8]) -> std::io::Result<()> {
        self.0.write(k, b)
    }
    fn delete(&self, k: &str) -> std::io::Result<()> {
        self.0.delete(k)
    }
    fn list(&self, p: &str) -> std::io::Result<Vec<String>> {
        self.0.list(p)
    }
}

// Fails every write or delete once the budget is spent, like a crash between journal steps.
struct Crashy(Arc<MemStorage>, Arc<AtomicUsize>);

impl Crashy {
    fn new(inner: &Arc<MemStorage>) -> (Self, Arc<AtomicUsize>) {
        let budget = Arc::new(AtomicUsize::new(usize::MAX));
        (Self(inner.clone(), budget.clone()), budget)
    }

    fn spend(&self) -> std::io::Result<()> {
        let left = self.1.load(Ordering::SeqCst);
        if left == 0 {
            return Err(std::io::Error::other("crash"));
        }
        self.1.store(left.saturating_sub(1), Ordering::SeqCst);
        Ok(())
    }
}

impl Storage for Crashy {
    fn read(&self, k: &str) -> std::io::Result<Option<Vec<u8>>> {
        self.0.read(k)
    }
    fn write(&self, k: &str, b: &[u8]) -> std::io::Result<()> {
        self.spend()?;
        self.0.write(k, b)
    }
    fn delete(&self, k: &str) -> std::io::Result<()> {
        self.spend()?;
        self.0.delete(k)
    }
    fn list(&self, p: &str) -> std::io::Result<Vec<String>> {
        self.0.list(p)
    }
}

fn ids() -> myelin_core::repository::IdSource {
    let mut n = 0;
    Box::new(move || {
        n += 1;
        format!("r{n}")
    })
}

fn tracked(s: &Arc<MemStorage>) -> Repository<Shared> {
    Repository::open_with(Shared(s.clone()), true, ids()).unwrap()
}

fn kinds(r: &Repository<Shared>) -> Vec<OpKind> {
    r.outbox().iter().map(|o| o.kind.clone()).collect()
}

#[test]
fn journal_crash_recovers_the_whole_batch() {
    let inner = Arc::new(MemStorage::default());
    inner.write("c", b"old").unwrap();
    let (s, budget) = Crashy::new(&inner);
    budget.store(2, Ordering::SeqCst);
    let batch = [
        Write::Put("a".into(), b"1".to_vec()),
        Write::Put("b".into(), b"2".to_vec()),
        Write::Delete("c".into()),
    ];
    assert!(s.apply(&batch).is_err());
    assert!(inner.read("b").unwrap().is_none(), "crashed mid-batch");
    Shared(inner.clone()).recover().unwrap();
    assert_eq!(inner.read("a").unwrap().unwrap(), b"1");
    assert_eq!(inner.read("b").unwrap().unwrap(), b"2");
    assert!(inner.read("c").unwrap().is_none());
    assert!(inner.read("journal.bin").unwrap().is_none());
}

#[test]
fn change_and_outbox_commit_together_across_a_crash() {
    let inner = Arc::new(MemStorage::default());
    let (s, budget) = Crashy::new(&inner);
    let mut r = Repository::open_with(s, true, ids()).unwrap();
    budget.store(2, Ordering::SeqCst);
    assert!(r.put_node(&file("a")).is_err());
    assert!(
        r.get("a").is_none() && !r.is_dirty(),
        "memory unchanged after a failed commit"
    );
    let r = tracked(&inner);
    assert!(r.get("a").is_some());
    assert_eq!(kinds(&r), vec![OpKind::UpsertNode]);
}

#[test]
fn coalescing_bumps_revision_and_replace_clears_base() {
    let s = Arc::new(MemStorage::default());
    let seeded = Op {
        kind: OpKind::PushNote {
            base_file_revision: Some("b1".into()),
            replace_file: false,
        },
        node_id: Some("a".into()),
        queue_revision: "old".into(),
    };
    s.write("outbox.json", &serde_json::to_vec(&[seeded]).unwrap())
        .unwrap();
    let mut r = tracked(&s);
    r.put_node(&file("a")).unwrap();
    r.save_document("a", &Document::new(), 2).unwrap();
    let pushes: Vec<_> = r
        .outbox()
        .iter()
        .filter(|o| matches!(o.kind, OpKind::PushNote { .. }))
        .collect();
    assert_eq!(pushes.len(), 1);
    assert_ne!(pushes[0].queue_revision, "old");
    assert!(
        matches!(
            &pushes[0].kind,
            OpKind::PushNote {
                base_file_revision: Some(_),
                replace_file: false
            }
        ),
        "plain re-queue keeps the base"
    );
    let (d, _) = doc_with_pdf(b"x");
    r.save_document("a", &d, 3).unwrap();
    r.capture_version("a", 4).unwrap();
    r.save_document("a", &Document::new(), 5).unwrap();
    let v = r.versions("a")[0].id.clone();
    r.restore_version("a", &v, 6).unwrap();
    let push = r
        .outbox()
        .iter()
        .find(|o| {
            o.node_id.as_deref() == Some("a") && matches!(o.kind, OpKind::PushNote { .. })
        })
        .unwrap();
    assert_eq!(
        push.kind,
        OpKind::PushNote {
            base_file_revision: None,
            replace_file: true
        }
    );
    assert_eq!(
        r.outbox()
            .iter()
            .filter(|o| o.node_id.as_deref() == Some("a") && o.kind == OpKind::UpsertNode)
            .count(),
        1
    );
}

#[test]
fn settings_ops_coalesce_per_kind() {
    let s = Arc::new(MemStorage::default());
    let mut r = tracked(&s);
    r.set_setting(SettingKind::Colors, serde_json::json!({}))
        .unwrap();
    r.set_setting(SettingKind::Colors, serde_json::json!({"pen": ["#fff"]}))
        .unwrap();
    r.set_setting(SettingKind::LiveSecret, serde_json::json!("k"))
        .unwrap();
    assert_eq!(r.outbox().len(), 2);
    assert_eq!(tracked(&s).settings().live_secret.as_deref(), Some("k"));
}

#[test]
fn flag_types_survive_reopening() {
    let s = Arc::new(MemStorage::default());
    let types = serde_json::json!([{ "id": "todo", "name": "To do", "color": "#22c55e" }]);
    tracked(&s)
        .set_setting(SettingKind::FlagTypes, types.clone())
        .unwrap();
    assert_eq!(tracked(&s).settings().flag_types, types);
}

#[test]
fn ack_keeps_ops_requeued_after_capture() {
    let s = Arc::new(MemStorage::default());
    let mut r = tracked(&s);
    r.put_node(&file("a")).unwrap();
    r.put_node(&file("b")).unwrap();
    let cap = r.capture().unwrap();
    r.put_node(&file("a")).unwrap();
    let revs: Vec<_> = cap
        .outbox
        .iter()
        .map(|o| o.queue_revision.clone())
        .collect();
    r.ack(&revs).unwrap();
    assert_eq!(r.outbox().len(), 1);
    assert_eq!(r.outbox()[0].node_id.as_deref(), Some("a"));
    let revs: Vec<_> = r
        .outbox()
        .iter()
        .map(|o| o.queue_revision.clone())
        .collect();
    r.ack(&revs).unwrap();
    assert!(!r.is_dirty() && tracked(&s).outbox().is_empty());
}

#[test]
fn capture_carries_pending_file_bytes() {
    let s = Arc::new(MemStorage::default());
    let mut r = tracked(&s);
    let (d, blob) = doc_with_pdf(b"pdf");
    r.put_node(&file("a")).unwrap();
    r.save_document("a", &d, 2).unwrap();
    let cap = r.capture().unwrap();
    assert_eq!(cap.files["a"], d.encode());
    assert_eq!(cap.files[&blob], b"pdf");
    assert!(cap.manifest.node("a").is_some());
}

#[test]
fn local_only_repository_queues_nothing() {
    let s = Arc::new(MemStorage::default());
    let mut r = Repository::open(Shared(s.clone())).unwrap();
    r.put_node(&file("a")).unwrap();
    r.save_document("a", &Document::new(), 2).unwrap();
    r.delete("a").unwrap();
    assert!(!r.is_dirty() && s.read("outbox.json").unwrap().is_none());
}

#[test]
fn sync_state_commits_with_the_ack() {
    let s = Arc::new(MemStorage::default());
    let mut r = tracked(&s);
    r.put_node(&file("a")).unwrap();
    let revs: Vec<_> = r
        .outbox()
        .iter()
        .map(|o| o.queue_revision.clone())
        .collect();
    let mut st = r.sync_state().clone();
    st.head_revision = Some("h1".into());
    r.finish_sync(&revs, Some(st)).unwrap();
    let r = tracked(&s);
    assert_eq!(r.sync_state().head_revision.as_deref(), Some("h1"));
    assert!(!r.is_dirty());
}

#[test]
fn tombstone_yields_only_to_a_restore_citing_its_deletion_id() {
    let s = Arc::new(MemStorage::default());
    let mut r = tracked(&s);
    r.put_node(&file("a")).unwrap();
    r.delete("a").unwrap();
    let del = r
        .outbox()
        .iter()
        .find(|o| o.kind == OpKind::DeleteNode)
        .unwrap()
        .queue_revision
        .clone();
    assert!(r.put_node(&file("a")).is_err());
    assert!(r.restore_node(&file("a"), "other").is_err());
    assert!(r.save_document("a", &Document::new(), 6).is_err());
    assert!(r.get("a").is_none() && r.nodes().is_empty());
    r.restore_node(&file("a"), &del).unwrap();
    let r = tracked(&s);
    assert!(r.get("a").is_some());
    assert!(
        matches!(&r.capture().unwrap().manifest.entries["a"], myelin_core::repository::Entry::Live { restored_from: Some(d), .. } if *d == del)
    );
}

#[test]
fn deleting_a_folder_tombstones_descendants_with_one_revision() {
    let s = Arc::new(MemStorage::default());
    let mut r = tracked(&s);
    let mut f = file("f");
    f.kind = NodeKind::Folder;
    let mut mid = f.clone();
    mid.id = "m".into();
    mid.parent_id = Some("f".into());
    let mut leaf = file("l");
    leaf.parent_id = Some("m".into());
    for n in [&f, &mid, &leaf, &file("keep")] {
        r.put_node(n).unwrap();
    }
    r.delete("f").unwrap();
    let del = r
        .outbox()
        .iter()
        .find(|o| o.kind == OpKind::DeleteNode)
        .unwrap()
        .queue_revision
        .clone();
    let r = tracked(&s);
    let ents = r.capture().unwrap().manifest.entries;
    for id in ["f", "m", "l"] {
        assert!(
            matches!(&ents[id], myelin_core::repository::Entry::Deleted { deletion_id, .. } if *deletion_id == del)
        );
    }
    assert_eq!(r.nodes().len(), 1);
}

#[test]
fn unknown_fields_survive_a_round_trip() {
    let s = Arc::new(MemStorage::default());
    let raw = br#"{"version":1,"node":{"id":"a","name":"a","type":"file","tags":[],"createdAt":1,"modifiedAt":1,"futureField":{"x":1}},"links":[]}"#;
    s.write("files/a.meta.json", raw).unwrap();
    s.write("repository.json", br#"{"version":1,"newSetting":[1]}"#)
        .unwrap();
    let mut r = tracked(&s);
    let mut n = r.get("a").unwrap().clone();
    n.name = "renamed".into();
    r.put_node(&n).unwrap();
    r.set_setting(SettingKind::PenPresets, serde_json::json!([]))
        .unwrap();
    let meta: serde_json::Value =
        serde_json::from_slice(&s.read("files/a.meta.json").unwrap().unwrap()).unwrap();
    assert_eq!(meta["node"]["futureField"]["x"], 1);
    assert_eq!(meta["node"]["name"], "renamed");
    let set: serde_json::Value =
        serde_json::from_slice(&s.read("repository.json").unwrap().unwrap()).unwrap();
    assert_eq!(set["newSetting"], serde_json::json!([1]));
}

#[test]
fn same_bytes_share_one_blob_and_one_file() {
    let s = Arc::new(MemStorage::default());
    let mut r = Repository::open(Shared(s.clone())).unwrap();
    let (a, ida) = doc_with_pdf(b"same");
    let (b, idb) = doc_with_pdf(b"same");
    assert_eq!(ida, idb);
    assert_eq!(ida, sha256_hex(b"same"));
    r.put_node(&file("a")).unwrap();
    r.put_node(&file("b")).unwrap();
    r.save_document("a", &a, 2).unwrap();
    r.save_document("b", &b, 2).unwrap();
    let media = s
        .list("files/")
        .unwrap()
        .iter()
        .filter(|k| k.ends_with(".media"))
        .count();
    assert_eq!(media, 1);
    assert_eq!(
        &*r.load_document("b").unwrap().blobs.get(&idb).unwrap(),
        b"same"
    );
}

#[test]
fn cleanup_after_30_days_keeps_referenced_media() {
    let mut r = Repository::open(MemStorage::default()).unwrap();
    let (kept, kept_id) = doc_with_pdf(b"kept");
    let (gone, gone_id) = doc_with_pdf(b"gone");
    r.put_node(&file("k")).unwrap();
    r.put_node(&file("g")).unwrap();
    r.save_document("k", &kept, 0).unwrap();
    r.save_document("g", &gone, 0).unwrap();
    r.save_document("g", &Document::new(), 1).unwrap();
    assert!(r.cleanup_media(DAY).unwrap().is_empty());
    assert!(r.cleanup_media(DAY + MEDIA_TTL_MS - 1).unwrap().is_empty());
    assert_eq!(
        r.cleanup_media(DAY + MEDIA_TTL_MS).unwrap(),
        vec![gone_id.clone()]
    );
    assert!(r.read_media(&gone_id).unwrap().is_none());
    assert!(r.read_media(&kept_id).unwrap().is_some());
    assert!(r.get(&gone_id).is_none());
}

#[test]
fn version_capture_restore_round_trip() {
    let mut r = Repository::open(MemStorage::default()).unwrap();
    r.put_node(&file("a")).unwrap();
    let (mut d, _) = doc_with_pdf(b"x");
    r.save_document("a", &d, 1).unwrap();
    let v1 = r.capture_version("a", 10).unwrap().unwrap();
    assert!(
        r.capture_version("a", 11).unwrap().is_none(),
        "unchanged bytes are not captured twice"
    );
    d.add_layer();
    r.save_document("a", &d, 12).unwrap();
    r.restore_version("a", &v1.id, 20).unwrap();
    assert_eq!(r.load_document("a").unwrap().layers().len(), 1);
    assert_eq!(
        r.versions("a").len(),
        2,
        "restore keeps the replaced content"
    );
    assert_eq!(r.nodes().len(), 1, "versions and media stay hidden");
}

#[test]
fn documents_round_trip_on_both_backends() {
    let dir = std::env::temp_dir().join(format!("myelin-repo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    check_round_trip(Repository::open(MemStorage::default()).unwrap());
    check_round_trip(Repository::open(FsStorage(dir.clone())).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

fn check_round_trip<S: Storage>(mut r: Repository<S>) {
    let (d, blob) = doc_with_pdf(b"pdf bytes");
    r.put_node(&file("doc")).unwrap();
    r.save_document("doc", &d, 3).unwrap();
    let back = r.load_document("doc").unwrap();
    assert_eq!(back.encode(), d.encode());
    assert_eq!(&*back.blobs.get(&blob).unwrap(), b"pdf bytes");
    assert_eq!(r.get("doc").unwrap().modified_at, 3);
}

#[test]
fn corrupt_canvas_cannot_be_queued_as_a_version() {
    let storage = Arc::new(MemStorage::default());
    let mut r = tracked(&storage);
    r.put_node(&file("a")).unwrap();
    let queued = r.outbox().len();
    for bytes in [b"MYELIN\x01\x01\x00\x00extra".as_slice(), &[0, 0]] {
        storage.write("files/a.myelin", bytes).unwrap();
        assert_eq!(
            r.capture_version("a", 1).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        assert!(r.versions("a").is_empty());
        assert_eq!(r.outbox().len(), queued);
    }
}

#[test]
fn plain_digest_text_does_not_protect_media_but_corrupt_snapshot_stops_cleanup() {
    let storage = Arc::new(MemStorage::default());
    let mut repo = Repository::open(Shared(storage.clone())).unwrap();
    let (pdf, id) = doc_with_pdf(b"typed digest");
    repo.put_node(&file("test")).unwrap();
    repo.save_document("test", &pdf, 0).unwrap();

    let mut text = Document::new();
    let layer = text.add_layer();
    text.add_block(
        layer,
        [0., 0., 300., 20.],
        BlockKind::Text {
            text: id.clone(),
            size: 12.,
            color: 1,
        },
    )
    .unwrap();
    repo.save_document("test", &text, 1).unwrap();
    assert!(repo.cleanup_media(DAY).unwrap().is_empty());

    let key = storage
        .list("files/")
        .unwrap()
        .into_iter()
        .find(|item| item.contains("test") && !item.ends_with(".json"))
        .unwrap();
    storage.write(&key, b"malformed snapshot").unwrap();
    assert!(repo.cleanup_media(DAY + MEDIA_TTL_MS).is_err());
    assert!(repo.read_media(&id).unwrap().is_some());

    repo.save_document("test", &text, 2).unwrap();
    assert_eq!(repo.cleanup_media(DAY + MEDIA_TTL_MS).unwrap(), [id]);
}

#[test]
fn saving_verified_content_repairs_a_corrupt_blob_at_the_same_digest() {
    let storage = Arc::new(MemStorage::default());
    let mut repo = Repository::open(Shared(storage.clone())).unwrap();
    let (doc, id) = doc_with_pdf(b"verified bytes");
    repo.put_node(&file("repair")).unwrap();
    repo.save_document("repair", &doc, 0).unwrap();
    storage
        .write(&format!("files/{id}.media"), b"corrupt bytes")
        .unwrap();
    assert!(repo.read_media(&id).is_err());
    repo.save_document("repair", &doc, 1).unwrap();
    assert_eq!(
        repo.read_media(&id).unwrap().unwrap().as_ref(),
        b"verified bytes"
    );
}

#[test]
fn batch_delete_is_all_or_nothing_across_a_crash() {
    let ids: Vec<String> = (0..4).map(|i| format!("n{i}")).collect();
    // 0 fails before the journal is durable; anything later must finish the whole batch.
    for spend in [0, 1, 3, 9] {
        let inner = Arc::new(MemStorage::default());
        let (s, budget) = Crashy::new(&inner);
        let mut r = Repository::open_with(s, true, self::ids()).unwrap();
        for id in &ids {
            r.put_node(&file(id)).unwrap();
        }
        budget.store(spend, Ordering::SeqCst);
        assert!(r.delete_many(&ids).is_err());
        assert!(ids.iter().all(|id| r.get(id).is_some()));
        let r = tracked(&inner);
        let left = ids.iter().filter(|id| r.get(id).is_some()).count();
        let deletes = kinds(&r)
            .iter()
            .filter(|k| **k == OpKind::DeleteNode)
            .count();
        let want = if spend == 0 { (4, 0) } else { (0, 4) };
        assert_eq!((left, deletes), want, "budget {spend}");
    }
}

#[test]
fn deleting_a_synced_image_removes_its_bytes() {
    let inner = Arc::new(MemStorage::default());
    let mut r = tracked(&inner);
    let mut pic = file("pic");
    pic.file_type = Some("png".into());
    r.put_node(&pic).unwrap();
    inner.write("files/pic.png", b"pixels").unwrap();
    r.delete_many(&["pic"]).unwrap();
    assert!(inner.read("files/pic.png").unwrap().is_none());
}

#[test]
fn many_reads_keep_the_order_of_their_keys() {
    let dir = std::env::temp_dir().join(format!("myelin-read-many-{}", std::process::id()));
    let s = FsStorage(dir.clone());
    let keys: Vec<String> = (0..601).map(|i| format!("files/{i}")).collect();
    for key in keys.iter().skip(1) {
        s.write(key, key.as_bytes()).unwrap();
    }
    let got = s.read_many(&keys).unwrap();
    assert_eq!(got[0], None);
    for (key, bytes) in keys.iter().zip(&got).skip(1) {
        assert_eq!(bytes.as_deref(), Some(key.as_bytes()));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
