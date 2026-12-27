//! The write queue and what a note still has to store.
#![cfg(not(target_family = "wasm"))]

use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use client::writer::{
    Next, Outcome, Queue, SaveState, Touched, Why, parse_viewports, save, transact,
};
use myelin_core::{
    doc::Document,
    repository::{MemStorage, Repository, Storage},
    synth,
};

/// Fails every write but the journal's once tripped, leaving a commit half done.
#[derive(Default)]
struct Flaky {
    inner: MemStorage,
    broken: Arc<AtomicBool>,
}

impl Storage for Flaky {
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        self.inner.read(key)
    }

    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        if self.broken.load(Ordering::SeqCst) && key != "journal.bin" {
            return Err(io::Error::other("disk full"));
        }
        self.inner.write(key, bytes)
    }

    fn delete(&self, key: &str) -> io::Result<()> {
        self.inner.delete(key)
    }

    fn list(&self, prefix: &str) -> io::Result<Vec<String>> {
        self.inner.list(prefix)
    }
}

struct Note {
    repo: Repository<Flaky>,
    broken: Arc<AtomicBool>,
    id: String,
    doc: Document,
    state: SaveState,
}

fn note() -> Note {
    let storage = Flaky::default();
    let broken = storage.broken.clone();
    let mut repo = Repository::open(storage).unwrap();
    let id = repo
        .create_document("n", None, &Document::new(), 1)
        .unwrap()
        .id;
    let mut doc = repo.load_document(&id).unwrap();
    let state = SaveState::new(&doc);
    let dirty = state.flag();
    doc.watch_local(move || dirty.store(true, Ordering::SeqCst));
    Note {
        repo,
        broken,
        id,
        doc,
        state,
    }
}

fn draw(doc: &mut Document) {
    let layer = doc
        .layers()
        .last()
        .map(|l| l.id)
        .unwrap_or_else(|| doc.add_layer());
    synth::fill(doc, layer, 0, 1);
}

fn strokes(doc: &Document) -> u32 {
    doc.layers().iter().map(|l| l.strokes()).sum()
}

impl Note {
    fn stored(&self) -> u32 {
        strokes(&self.repo.load_document(&self.id).unwrap())
    }
}

#[test]
fn queued_edits_run_in_the_order_issued() {
    let queue = Queue::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for i in 0..2000 {
            let seen = seen.clone();
            if queue.push(move || seen.lock().unwrap().push(i)) {
                let queue = queue.clone();
                scope.spawn(move || queue.drain());
            }
        }
    });
    assert_eq!(*seen.lock().unwrap(), (0..2000).collect::<Vec<_>>());
}

#[test]
fn edits_made_while_a_save_runs_are_saved_next() {
    let mut n = note();
    draw(&mut n.doc);
    let first = n.state.capture(&n.doc, Why::Timer).unwrap();
    draw(&mut n.doc);
    assert!(n.state.capture(&n.doc, Why::Timer).is_none());
    let (outcome, _) = save(&mut n.repo, &n.id, &first, 2).unwrap();
    assert_eq!(
        n.state
            .finished(first.lineage.state_vector(), Some(outcome)),
        Next::Done
    );
    assert!(n.state.dirty());
    assert_eq!(n.stored(), 1);
    let second = n.state.capture(&n.doc, Why::Timer).unwrap();
    let (outcome, _) = save(&mut n.repo, &n.id, &second, 3).unwrap();
    assert_eq!(
        n.state
            .finished(second.lineage.state_vector(), Some(outcome)),
        Next::Done
    );
    assert!(!n.state.unstored());
    assert_eq!(n.stored(), 2);
}

#[test]
fn a_failed_save_keeps_the_edits_and_later_writes_get_past_its_journal() {
    let mut n = note();
    draw(&mut n.doc);
    n.broken.store(true, Ordering::SeqCst);
    let lost = n.state.capture(&n.doc, Why::Timer).unwrap();
    assert!(save(&mut n.repo, &n.id, &lost, 2).is_err());
    assert_eq!(
        n.state.finished(lost.lineage.state_vector(), None),
        Next::RetryLater
    );
    assert!(n.state.dirty());
    n.broken.store(false, Ordering::SeqCst);
    assert!(n.repo.rename(&n.id, "blocked", 3).is_err(), "journal left");

    let repo = Mutex::new(n.repo);
    let id = n.id.clone();
    let mut upserted = Vec::new();
    transact(
        &repo,
        |r| {
            r.rename(&id, "new", 4)?;
            Ok(((), Touched::from(vec![id.clone()])))
        },
        |delta| upserted = delta.upserted,
    )
    .unwrap();
    assert_eq!(upserted[0].name, "new");
    n.repo = repo.into_inner().unwrap();

    draw(&mut n.doc);
    let next = n.state.capture(&n.doc, Why::Timer).unwrap();
    let (outcome, _) = save(&mut n.repo, &n.id, &next, 5).unwrap();
    n.state.finished(next.lineage.state_vector(), Some(outcome));
    assert_eq!(n.stored(), 2);
}

#[test]
fn a_stored_note_missing_history_gets_the_whole_document_once() {
    let mut n = note();
    draw(&mut n.doc);
    let first = n.state.capture(&n.doc, Why::Timer).unwrap();
    let (outcome, _) = save(&mut n.repo, &n.id, &first, 2).unwrap();
    n.state
        .finished(first.lineage.state_vector(), Some(outcome));
    // Something replaces the file with one that lacks what was saved.
    n.repo.save_document(&n.id, &Document::new(), 3).unwrap();

    draw(&mut n.doc);
    let partial = n.state.capture(&n.doc, Why::Timer).unwrap();
    let (outcome, _) = save(&mut n.repo, &n.id, &partial, 4).unwrap();
    assert_eq!(
        n.state
            .finished(partial.lineage.state_vector(), Some(outcome)),
        Next::SaveNow
    );
    let whole = n.state.capture(&n.doc, Why::Timer).unwrap();
    let (outcome, _) = save(&mut n.repo, &n.id, &whole, 5).unwrap();
    assert_eq!(
        n.state
            .finished(whole.lineage.state_vector(), Some(outcome)),
        Next::Done
    );
    assert_eq!(n.stored(), 2);

    // A second refusal in a row is reported rather than retried for ever.
    for expected in [Next::SaveNow, Next::Stuck] {
        n.state.flag().store(true, Ordering::SeqCst);
        let c = n.state.capture(&n.doc, Why::Timer).unwrap();
        let next = n
            .state
            .finished(c.lineage.state_vector(), Some(Outcome::Incomplete));
        assert_eq!(next, expected);
    }
}

#[test]
fn a_note_deleted_with_its_save_queued_stays_deleted() {
    let mut n = note();
    draw(&mut n.doc);
    let capture = n.state.capture(&n.doc, Why::Leave).unwrap();
    n.repo.delete(&n.id).unwrap();
    let (outcome, touched) = save(&mut n.repo, &n.id, &capture, 3).unwrap();
    assert!(touched.ids.is_empty());
    assert_eq!(
        n.state
            .finished(capture.lineage.state_vector(), Some(outcome)),
        Next::Gone
    );
    assert!(n.repo.get(&n.id).is_none());
}

#[test]
fn quitting_resends_what_a_running_save_has_not_confirmed() {
    let mut n = note();
    draw(&mut n.doc);
    let _running = n.state.capture(&n.doc, Why::Timer).unwrap();
    assert!(n.state.capture(&n.doc, Why::Leave).is_none());
    let last = n.state.capture(&n.doc, Why::Quit).unwrap();
    save(&mut n.repo, &n.id, &last, 2).unwrap();
    assert_eq!(n.stored(), 1);
}

#[test]
fn a_bad_viewport_entry_does_not_lose_the_others() {
    let read = parse_viewports(
        br#"{"a":{"zoom":2,"offset":{"x":1,"y":3}},"b":{"zoom":0,"offset":{"x":0,"y":0}},"c":7}"#,
    );
    assert_eq!(read.keys().collect::<Vec<_>>(), ["a"]);
}

#[test]
fn a_failed_delete_finished_by_a_later_write_is_reported() {
    let mut n = note();
    let kept = n.repo.create_folder("f", None, 2).unwrap().id;
    n.broken.store(true, Ordering::SeqCst);
    let repo = Mutex::new(n.repo);
    let id = n.id.clone();
    let failed = transact(
        &repo,
        |r| r.delete_many(&[&id]).map(|ids| ((), Touched::from(ids))),
        |delta| assert!(!delta.full && delta.removed.is_empty()),
    );
    assert!(failed.is_err());
    n.broken.store(false, Ordering::SeqCst);
    let mut reports = Vec::new();
    for name in ["a", "b"] {
        let edit = |r: &mut Repository<Flaky>| {
            r.rename(&kept, name, 3)?;
            Ok(((), Touched::from(vec![kept.clone()])))
        };
        transact(&repo, edit, |delta| reports.push(delta)).unwrap();
    }
    assert!(reports[0].full && !reports[1].full);
    let left: Vec<&str> = reports[0].upserted.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(left, [kept.as_str()]);
}
