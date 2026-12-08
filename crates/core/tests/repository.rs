use std::sync::Arc;

use myelin_core::{
    block::{BlockKind, sha256_hex},
    doc::Document,
    repository::{FsStorage, MemStorage, Node, NodeKind, Repository, Storage, MEDIA_TTL_MS},
};

const DAY: u64 = 24 * 60 * 60 * 1000;

fn file(id: &str) -> Node {
    Node::new(id, id, NodeKind::File, 1)
}

fn doc_with_pdf(bytes: &[u8]) -> (Document, String) {
    let mut d = Document::new();
    let l = d.add_layer();
    let blob = d.blobs.insert(bytes.to_vec().into());
    d.add_block(l, [0.0, 0.0, 10.0, 10.0], BlockKind::Pdf { blob: blob.clone(), pages: vec![[1.0, 1.0]] }).unwrap();
    (d, blob.to_string())
}

struct Shared(Arc<MemStorage>);

impl Storage for Shared {
    fn read(&self, k: &str) -> std::io::Result<Option<Vec<u8>>> { self.0.read(k) }
    fn write(&self, k: &str, b: &[u8]) -> std::io::Result<()> { self.0.write(k, b) }
    fn delete(&self, k: &str) -> std::io::Result<()> { self.0.delete(k) }
    fn list(&self, p: &str) -> std::io::Result<Vec<String>> { self.0.list(p) }
}

#[test]
fn tombstone_is_never_resurrected() {
    let r = Repository::open(MemStorage::default()).unwrap();
    r.put_node(&file("a")).unwrap();
    r.delete("a", 5).unwrap();
    assert!(r.put_node(&file("a")).is_err());
    assert!(r.save_document("a", &Document::new(), 6).is_err());
    assert!(r.get("a").unwrap().is_none() && r.nodes().unwrap().is_empty());
}

#[test]
fn same_bytes_share_one_blob_and_one_file() {
    let s = Arc::new(MemStorage::default());
    let r = Repository::open(Shared(s.clone())).unwrap();
    let (a, ida) = doc_with_pdf(b"same");
    let (b, idb) = doc_with_pdf(b"same");
    assert_eq!(ida, idb);
    assert_eq!(ida, sha256_hex(b"same"));
    r.put_node(&file("a")).unwrap();
    r.put_node(&file("b")).unwrap();
    r.save_document("a", &a, 2).unwrap();
    r.save_document("b", &b, 2).unwrap();
    let media = s.list("files/").unwrap().iter().filter(|k| k.ends_with(".media")).count();
    assert_eq!(media, 1);
    assert_eq!(&*r.load_document("b").unwrap().blobs.get(&idb).unwrap(), b"same");
}

#[test]
fn cleanup_after_30_days_keeps_referenced_media() {
    let r = Repository::open(MemStorage::default()).unwrap();
    let (kept, kept_id) = doc_with_pdf(b"kept");
    let (gone, gone_id) = doc_with_pdf(b"gone");
    r.put_node(&file("k")).unwrap();
    r.put_node(&file("g")).unwrap();
    r.save_document("k", &kept, 0).unwrap();
    r.save_document("g", &gone, 0).unwrap();
    r.save_document("g", &Document::new(), 1).unwrap();
    assert!(r.cleanup_media(DAY).unwrap().is_empty());
    assert!(r.cleanup_media(DAY + MEDIA_TTL_MS - 1).unwrap().is_empty());
    assert_eq!(r.cleanup_media(DAY + MEDIA_TTL_MS).unwrap(), vec![gone_id.clone()]);
    assert!(r.read_media(&gone_id).unwrap().is_none());
    assert!(r.read_media(&kept_id).unwrap().is_some());
    assert!(r.get(&gone_id).unwrap().is_none());
}

#[test]
fn version_capture_restore_round_trip() {
    let r = Repository::open(MemStorage::default()).unwrap();
    r.put_node(&file("a")).unwrap();
    let (mut d, _) = doc_with_pdf(b"x");
    r.save_document("a", &d, 1).unwrap();
    let v1 = r.capture_version("a", 10).unwrap().unwrap();
    assert!(r.capture_version("a", 11).unwrap().is_none(), "unchanged bytes are not captured twice");
    d.add_layer();
    r.save_document("a", &d, 12).unwrap();
    r.restore_version("a", &v1.id, 20).unwrap();
    assert_eq!(r.load_document("a").unwrap().layers().len(), 1);
    assert_eq!(r.versions("a").unwrap().len(), 2, "restore keeps the replaced content");
    assert_eq!(r.nodes().unwrap().len(), 1, "versions and media stay hidden");
}

#[test]
fn documents_round_trip_on_both_backends() {
    let dir = std::env::temp_dir().join(format!("myelin-repo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    check_round_trip(Repository::open(MemStorage::default()).unwrap());
    check_round_trip(Repository::open(FsStorage(dir.clone())).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

fn check_round_trip<S: Storage>(r: Repository<S>) {
    let (d, blob) = doc_with_pdf(b"pdf bytes");
    r.put_node(&file("doc")).unwrap();
    r.save_document("doc", &d, 3).unwrap();
    let back = r.load_document("doc").unwrap();
    assert_eq!(back.encode(), d.encode());
    assert_eq!(&*back.blobs.get(&blob).unwrap(), b"pdf bytes");
    assert_eq!(r.get("doc").unwrap().unwrap().modified_at, 3);
}
