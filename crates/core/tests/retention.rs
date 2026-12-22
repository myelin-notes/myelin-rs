use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use myelin_core::{
    block::{AudioSource, BlockKind, ImageBlock, Page, Preset, sha256_hex},
    doc::{CanvasStyleEdit, CanvasTile, Document},
    node::{Kind, NodeData},
    repository::{MEDIA_TTL_MS, MemStorage, Node, NodeKind, Repository, Storage},
};
use yrs::{Any, Doc, Map, MapPrelim, ReadTxn, Transact, Update, updates::decoder::Decode};

const DAY: u64 = 24 * 60 * 60 * 1000;
const LATE: u64 = DAY + MEDIA_TTL_MS;

fn file(id: &str) -> Node {
    Node::new(id, id, NodeKind::File, 1)
}

fn image(blob: Arc<str>) -> BlockKind {
    BlockKind::Image(ImageBlock {
        blob,
        source_size: [2, 2],
        crop: [0., 0., 2., 2.],
        source_url: None,
    })
}

/// One block or setting per typed reference, and the digests they name.
fn every_reference() -> (Document, Vec<String>) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let mut ids = Vec::new();
    let mut blob = |d: &mut Document, name: &str| {
        let id = d.blobs.insert(name.as_bytes().to_vec().into());
        ids.push(id.to_string());
        id
    };
    let rect = [0., 0., 10., 10.];
    let id = blob(&mut d, "image");
    d.add_block(layer, rect, image(id)).unwrap();
    let id = blob(&mut d, "pdf");
    d.add_block(
        layer,
        rect,
        BlockKind::Pdf {
            blob: id,
            pages: vec![[1., 1.]],
        },
    )
    .unwrap();
    let id = blob(&mut d, "recording");
    let empty = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    let recorded = d.add_block(layer, rect, empty).unwrap();
    assert!(d.set_audio_source(
        recorded,
        AudioSource {
            blob: id,
            codec: AudioSource::RECORDING_CODEC.into(),
            mime_type: "application/octet-stream".into(),
            file_name: "recording.pcm".into(),
            duration: 1.,
        }
    ));
    let id = blob(&mut d, "encoded audio");
    let block = d
        .add_block(
            layer,
            rect,
            BlockKind::Audio {
                blob: None,
                transcript: Vec::new(),
            },
        )
        .unwrap();
    assert!(d.set_audio_source(
        block,
        AudioSource {
            blob: id,
            codec: "opus".into(),
            mime_type: "audio/webm".into(),
            file_name: "a.webm".into(),
            duration: 1.,
        }
    ));
    let id = blob(&mut d, "tile");
    assert!(
        d.edit_canvas_style(CanvasStyleEdit::Tile(Some(Some(CanvasTile {
            blob: id,
            world_size: [8., 8.],
        }))))
    );
    let id = blob(&mut d, "figure");
    let page = d
        .add_block(layer, rect, BlockKind::Page(Page::preset(Preset::A4)))
        .unwrap();
    d.insert_node(
        page,
        0,
        NodeData::new(Kind::Figure {
            src: format!("blob:{id}"),
            alt: String::new(),
            width: None,
            aspect: None,
            caption: String::new().into(),
        }),
    )
    .unwrap();
    (d, ids)
}

#[test]
fn a_version_retains_every_kind_of_typed_reference_until_it_is_deleted() {
    let mut repo = Repository::open(MemStorage::default()).unwrap();
    let (doc, ids) = every_reference();
    repo.put_node(&file("a")).unwrap();
    repo.save_document("a", &doc, 0).unwrap();
    let version = repo.capture_version("a", 1).unwrap().unwrap();
    repo.save_document("a", &Document::new(), 2).unwrap();
    assert!(repo.cleanup_media(DAY).unwrap().is_empty());
    assert!(repo.cleanup_media(LATE).unwrap().is_empty());
    let restored = repo.load_document(&version.id).unwrap();
    assert!(ids.iter().all(|id| restored.blobs.get(id).is_some()));

    repo.delete(&version.id).unwrap();
    assert!(repo.cleanup_media(LATE).unwrap().is_empty());
    let mut removed = repo.cleanup_media(LATE + MEDIA_TTL_MS).unwrap();
    removed.sort();
    let mut expected = ids.clone();
    expected.sort();
    assert_eq!(removed, expected);
}

#[test]
fn open_undo_keeps_media_referenced_and_can_restore_it_after_collection() {
    let mut repo = Repository::open(MemStorage::default()).unwrap();
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(b"undone".to_vec().into());
    let block = doc
        .add_block(layer, [0., 0., 10., 10.], image(blob.clone()))
        .unwrap();
    repo.put_node(&file("a")).unwrap();
    doc.enable_canvas_history();
    doc.remove_block(block);
    // The session's own saves still carry the deleted value that undo needs.
    repo.save_document("a", &doc, 0).unwrap();
    repo.cleanup_media(DAY).unwrap();
    assert!(repo.cleanup_media(LATE).unwrap().is_empty());

    // Another copy without that history lets the media go; undo brings it back.
    repo.save_document("a", &Document::load(&doc.encode()).unwrap(), 1)
        .unwrap();
    repo.cleanup_media(LATE).unwrap();
    assert_eq!(
        repo.cleanup_media(LATE + MEDIA_TTL_MS).unwrap(),
        [blob.to_string()]
    );
    assert!(doc.canvas_undo(false));
    assert!(doc.find_block(block).is_some());
    repo.save_document("a", &doc, 2).unwrap();
    let back = repo.load_document("a").unwrap();
    assert_eq!(&*back.blobs.get(&blob).unwrap(), b"undone");
}

#[test]
fn a_reference_in_a_pending_update_is_retained() {
    let bytes = b"pending".to_vec();
    let digest = sha256_hex(&bytes);
    let mut repo = Repository::open(MemStorage::default()).unwrap();
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(bytes.into());
    let block = doc
        .add_block(layer, [0., 0., 10., 10.], image(blob))
        .unwrap();
    repo.put_node(&file("a")).unwrap();
    repo.save_document("a", &doc, 0).unwrap();
    doc.remove_block(block);

    // A peer's reference whose parent map has not arrived yet.
    let peer = Doc::new();
    peer.transact_mut()
        .apply_update(Update::decode_v1(&doc.encode()[8..]).unwrap())
        .unwrap();
    let layers = peer.get_or_insert_map("layers");
    let parent = layers.insert(
        &mut peer.transact_mut(),
        "12345678-9abc-4def-8123-000000000001",
        MapPrelim::default(),
    );
    let before = peer.transact().state_vector();
    let mut reference = b"MYELIN-MEDIA\x01".to_vec();
    reference
        .extend((0..32).map(|i| u8::from_str_radix(&digest[2 * i..2 * i + 2], 16).unwrap()));
    parent.insert(
        &mut peer.transact_mut(),
        "future",
        Any::from(vec![Any::Buffer(reference.into())]),
    );
    let child = peer.transact().encode_state_as_update_v1(&before);
    doc.session(Document::FORMAT)
        .unwrap()
        .apply_update(&child)
        .unwrap();
    assert_eq!(doc.layers().len(), 1);
    repo.save_document("a", &doc, 1).unwrap();
    repo.cleanup_media(DAY).unwrap();
    assert!(repo.cleanup_media(LATE).unwrap().is_empty());
    assert!(repo.read_media(&digest).unwrap().is_some());
}

// Fails every write once the budget is spent, like a disk filling up part way through a batch.
struct Full(Arc<MemStorage>, Arc<AtomicUsize>);

impl Storage for Full {
    fn read(&self, key: &str) -> std::io::Result<Option<Vec<u8>>> {
        self.0.read(key)
    }
    fn write(&self, key: &str, bytes: &[u8]) -> std::io::Result<()> {
        let left = self.1.load(Ordering::SeqCst);
        if left == 0 {
            return Err(std::io::Error::other("full"));
        }
        self.1.store(left - 1, Ordering::SeqCst);
        self.0.write(key, bytes)
    }
    fn delete(&self, key: &str) -> std::io::Result<()> {
        self.0.delete(key)
    }
    fn list(&self, prefix: &str) -> std::io::Result<Vec<String>> {
        self.0.list(prefix)
    }
}

#[test]
fn collection_cannot_overtake_a_journaled_save_that_has_not_been_applied() {
    let inner = Arc::new(MemStorage::default());
    let budget = Arc::new(AtomicUsize::new(usize::MAX));
    let mut repo = Repository::open(Full(inner.clone(), budget.clone())).unwrap();
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(b"journaled".to_vec().into());
    repo.put_node(&file("a")).unwrap();
    doc.add_block(layer, [0., 0., 10., 10.], image(blob.clone()))
        .unwrap();
    repo.save_document("a", &doc, 0).unwrap();
    repo.save_document("a", &Document::new(), 1).unwrap();
    assert!(repo.cleanup_media(DAY).unwrap().is_empty());

    // Only the journal gets written.
    budget.store(1, Ordering::SeqCst);
    assert!(repo.save_document("a", &doc, 2).is_err());
    budget.store(usize::MAX, Ordering::SeqCst);
    assert!(repo.cleanup_media(LATE).is_err());
    drop(repo);

    let mut repo = Repository::open(Full(inner, budget)).unwrap();
    assert_eq!(repo.load_document("a").unwrap().encode(), doc.encode());
    assert!(repo.cleanup_media(LATE + MEDIA_TTL_MS).unwrap().is_empty());
    assert!(repo.read_media(&blob).unwrap().is_some());
}
