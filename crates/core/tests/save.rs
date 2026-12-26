use std::{collections::HashSet, sync::Arc};

use myelin_core::{
    block::{BlockKind, ImageBlock, Sizing},
    doc::{CanvasPattern, CanvasStyleEdit, Document, FlagEdit},
    repository::{MemStorage, OpKind, Repository},
};

fn stroke(doc: &mut Document, x: f32) {
    let layer = doc
        .layers()
        .last()
        .map(|l| l.id)
        .unwrap_or_else(|| doc.add_layer());
    myelin_core::synth::fill(doc, layer, x as u32, 1);
}

fn strokes(doc: &Document) -> u32 {
    doc.layers().iter().map(|l| l.strokes()).sum()
}

#[test]
fn a_save_merges_into_what_sync_wrote_meanwhile() {
    let mut repo = Repository::open(MemStorage::default()).unwrap();
    let mut doc = Document::new();
    stroke(&mut doc, 0.0);
    let id = repo.create_document("n", None, &doc, 1).unwrap().id;
    let mut open = repo.load_document(&id).unwrap();
    let saved = open.state_vector();

    let mut remote = repo.load_document(&id).unwrap();
    stroke(&mut remote, 10.0);
    repo.save_document(&id, &remote, 2).unwrap();

    stroke(&mut open, 20.0);
    let out = repo
        .save_update(&id, &open.update_since(&saved), &[], 3)
        .unwrap();
    assert!(out.changed);
    assert_eq!(strokes(&repo.load_document(&id).unwrap()), 3);
    assert_eq!(repo.get(&id).unwrap().modified_at, 3);

    let again = repo
        .save_update(&id, &open.update_since(&saved), &[], 4)
        .unwrap();
    assert!(!again.changed);

    let (bytes, _) = repo.read_document(&id, &HashSet::new()).unwrap();
    let diff = Document::diff_snapshot(&bytes, &open.state_vector()).unwrap();
    open.apply_remote(&diff).unwrap();
    assert_eq!(strokes(&open), 3);
}

#[test]
fn new_media_is_stored_with_the_edit_that_cites_it() {
    let mut repo = Repository::open(MemStorage::default()).unwrap();
    let id = repo
        .create_document("n", None, &Document::new(), 1)
        .unwrap()
        .id;
    let mut open = repo.load_document(&id).unwrap();
    let saved = open.state_vector();
    let bytes: Arc<[u8]> = vec![7u8; 16].into();
    let unused: Arc<[u8]> = vec![8u8; 16].into();
    let blob = open.blobs.insert(bytes.clone());
    let layer = open.add_layer();
    open.add_block(
        layer,
        [0.0, 0.0, 1.0, 1.0],
        BlockKind::Image(ImageBlock {
            blob: blob.clone(),
            source_size: [1, 1],
            crop: [0.0, 0.0, 1.0, 1.0],
            source_url: None,
        }),
    );
    let out = repo
        .save_update(&id, &open.update_since(&saved), &[bytes, unused], 2)
        .unwrap();
    assert_eq!(out.media, std::slice::from_ref(&blob));
    assert!(repo.read_media(&blob).unwrap().is_some());
}

#[test]
fn only_local_writes_are_reported() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    let mut doc = Document::new();
    doc.enable_canvas_history();
    let n = Arc::new(AtomicUsize::new(0));
    let seen = n.clone();
    doc.watch_local(move || {
        seen.fetch_add(1, Relaxed);
    });
    let mut other = Document::new();
    stroke(&mut other, 0.0);
    doc.apply_snapshot(&other.encode()).unwrap();
    assert_eq!(n.load(Relaxed), 0);
    stroke(&mut doc, 5.0);
    let local = n.load(Relaxed);
    assert!(local > 0);
    assert!(doc.canvas_undo(false));
    assert!(n.load(Relaxed) > local);
    assert_eq!(strokes(&doc), 1, "undo leaves the remote stroke");
}

#[test]
fn watched_updates_rebuild_every_local_change() {
    use std::sync::Mutex;
    let mut doc = Document::new();
    doc.enable_canvas_history();
    let mut copy = Document::load(&doc.encode()).unwrap();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let sink = sent.clone();
    doc.watch_updates(move |update| sink.lock().unwrap().push(update));

    let layer = doc.add_layer();
    let id = doc
        .add_block(
            layer,
            [0.0, 0.0, 10.0, 10.0],
            BlockKind::Widget {
                html: "<p>".into(),
                state: None,
                sizing: Sizing::Automatic,
            },
        )
        .unwrap();
    let flag = doc
        .add_block(
            layer,
            [20.0, 0.0, 10.0, 10.0],
            BlockKind::Flag {
                type_id: "todo".into(),
                label: "old".into(),
            },
        )
        .unwrap();
    stroke(&mut doc, 5.0);
    doc.canvas_undo_boundary();
    stroke(&mut doc, 9.0);
    assert!(doc.canvas_undo(false));
    // Local, though outside undo.
    assert!(doc.set_widget_state(id, Some("7")));
    doc.edit_flags(&HashSet::from([flag]), &FlagEdit::Rename("new".into()));
    assert!(doc.edit_canvas_style(CanvasStyleEdit::Pattern(Some(CanvasPattern::Grid))));

    let mut other = Document::new();
    stroke(&mut other, 0.0);
    let local = sent.lock().unwrap().len();
    doc.apply_snapshot(&other.encode()).unwrap();
    assert_eq!(sent.lock().unwrap().len(), local);

    for update in sent.lock().unwrap().iter() {
        copy.apply_remote(update).unwrap();
    }
    assert!(copy.apply_snapshot(&other.encode()).unwrap());
    assert!(!copy.apply_snapshot(&other.encode()).unwrap());
    assert_eq!(copy.state_vector(), doc.state_vector());
    assert_eq!(strokes(&copy), strokes(&doc));
    for id in [id, flag] {
        assert_eq!(
            copy.find_block(id).unwrap().1.kind,
            doc.find_block(id).unwrap().1.kind
        );
    }
    assert_eq!(copy.canvas_style(), doc.canvas_style());
}

#[test]
fn versions_follow_the_interval_and_are_capped() {
    let mut repo = Repository::open(MemStorage::default()).unwrap();
    let mut doc = Document::new();
    let id = repo.create_document("n", None, &doc, 0).unwrap().id;
    let gap = 10 * 60 * 1000;
    assert!(repo.capture_version_if_due(&id, gap).unwrap().is_some());
    stroke(&mut doc, 0.0);
    repo.save_document(&id, &doc, gap + 1).unwrap();
    assert!(repo.capture_version_if_due(&id, gap + 2).unwrap().is_none());
}

#[test]
fn the_33rd_version_drops_exactly_the_oldest_and_tells_sync() {
    let mut repo = Repository::open_tracked(MemStorage::default()).unwrap();
    let mut doc = Document::new();
    let id = repo.create_document("n", None, &doc, 0).unwrap().id;
    let gap = 10 * 60 * 1000;
    let mut kept = Vec::new();
    for i in 1..=32 {
        stroke(&mut doc, i as f32);
        repo.save_document(&id, &doc, i * gap).unwrap();
        kept.push(
            repo.capture_version_if_due(&id, i * gap)
                .unwrap()
                .unwrap()
                .id,
        );
    }
    stroke(&mut doc, 100.0);
    repo.save_document(&id, &doc, 33 * gap).unwrap();
    let newest = repo.capture_version_if_due(&id, 33 * gap).unwrap().unwrap();

    let oldest = kept.remove(0);
    kept.push(newest.id);
    kept.reverse();
    let now: Vec<String> = repo.versions(&id).into_iter().map(|v| v.id).collect();
    assert_eq!(now, kept);
    assert!(
        repo.outbox().iter().any(|op| {
            op.kind == OpKind::DeleteNode && op.node_id.as_deref() == Some(&oldest)
        })
    );
}

#[test]
fn an_update_on_missing_history_writes_nothing() {
    let mut repo = Repository::open(MemStorage::default()).unwrap();
    let mut doc = Document::new();
    stroke(&mut doc, 0.0);
    let ahead = doc.state_vector();
    stroke(&mut doc, 10.0);
    let id = repo
        .create_document("n", None, &Document::new(), 1)
        .unwrap()
        .id;

    let out = repo
        .save_update(&id, &doc.update_since(&ahead), &[], 2)
        .unwrap();
    assert!(out.incomplete && !out.changed);
    assert_eq!(repo.get(&id).unwrap().modified_at, 1);

    let out = repo
        .save_update(&id, &doc.update_since(&[]), &[], 3)
        .unwrap();
    assert!(out.changed && !out.incomplete);
    assert_eq!(strokes(&repo.load_document(&id).unwrap()), 2);
}
