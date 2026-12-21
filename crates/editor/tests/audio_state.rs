use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use editor::blocks::audio::{AudioIo, Button, Device, Input, Job};
use myelin_core::{
    block::{BlockId, BlockKind, Segment},
    doc::Document,
};

type Outcome = Result<Vec<Segment>, String>;

#[derive(Default)]
struct World {
    mic: Option<Arc<Mutex<Vec<f32>>>>,
    streams: Vec<Weak<()>>,
    done: Option<Arc<AtomicBool>>,
    outcome: Rc<RefCell<Option<Outcome>>>,
}

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<World>>);

struct FakeJob(Rc<RefCell<Option<Outcome>>>);

impl Job for FakeJob {
    fn push(&self, _: Vec<f32>) {}
    fn finish(&self) {}
    fn poll(&self) -> Option<Outcome> {
        self.0.borrow_mut().take()
    }
}

impl Device for Fake {
    type Stream = Rc<()>;
    type Job = FakeJob;
    const TRANSCRIBES: bool = true;

    fn input(
        &self,
        buf: Arc<Mutex<Vec<f32>>>,
        _: Arc<AtomicBool>,
    ) -> Result<Input<Rc<()>>, String> {
        let stream = Rc::new(());
        let mut w = self.0.borrow_mut();
        w.mic = Some(buf);
        w.streams.push(Rc::downgrade(&stream));
        Ok(Input {
            stream,
            rate: 16_000,
            channels: 1,
        })
    }

    fn output(
        &self,
        _: Arc<[i16]>,
        _: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    ) -> Result<Rc<()>, String> {
        let stream = Rc::new(());
        let mut w = self.0.borrow_mut();
        w.done = Some(done);
        w.streams.push(Rc::downgrade(&stream));
        Ok(stream)
    }

    fn job(&self) -> FakeJob {
        FakeJob(self.0.borrow().outcome.clone())
    }
}

fn setup() -> (Fake, AudioIo<Fake>, Document, BlockId) {
    let fake = Fake::default();
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let id = doc
        .add_block(
            layer,
            [0.0, 0.0, 280.0, 64.0],
            BlockKind::Audio {
                blob: None,
                transcript: Vec::new(),
            },
        )
        .unwrap();
    (fake.clone(), AudioIo::new(fake), doc, id)
}

fn kind(doc: &Document, id: BlockId) -> (Option<Arc<str>>, Vec<Segment>) {
    match &doc.find_block(id).unwrap().1.kind {
        BlockKind::Audio { blob, transcript } => (blob.clone(), transcript.clone()),
        _ => unreachable!(),
    }
}

fn button(io: &AudioIo<Fake>, doc: &Document, id: BlockId) -> Option<Button> {
    let (blob, transcript) = kind(doc, id);
    io.face(
        doc.is_local_audio(id),
        id,
        blob.as_deref(),
        &transcript,
        &doc.blobs,
    )
    .button
}

fn record_a_second(fake: &Fake, io: &mut AudioIo<Fake>, doc: &mut Document, id: BlockId) {
    io.toggle(doc, id);
    fake.0
        .borrow()
        .mic
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .extend(std::iter::repeat_n(0.25, 16_000));
    io.toggle(doc, id);
}

#[test]
fn recording_stops_into_a_blob_and_then_plays_and_pauses() {
    let (fake, mut io, mut doc, id) = setup();
    assert_eq!(button(&io, &doc, id), Some(Button::Record));
    io.toggle(&mut doc, id);
    assert_eq!(button(&io, &doc, id), Some(Button::Stop));
    fake.0
        .borrow()
        .mic
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .extend(std::iter::repeat_n(0.25, 16_000));
    io.toggle(&mut doc, id);
    assert!(kind(&doc, id).0.is_some());
    assert_eq!(button(&io, &doc, id), Some(Button::Play));
    assert!(
        fake.0.borrow().streams[0].upgrade().is_none(),
        "the mic closes on stop"
    );

    io.toggle(&mut doc, id);
    assert_eq!(button(&io, &doc, id), Some(Button::Pause));
    io.toggle(&mut doc, id);
    assert_eq!(button(&io, &doc, id), Some(Button::Play));
    assert!(fake.0.borrow().streams[1].upgrade().is_none());
}

#[test]
fn a_double_click_is_not_a_recording() {
    let (fake, mut io, mut doc, id) = setup();
    io.toggle(&mut doc, id);
    fake.0
        .borrow()
        .mic
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .extend([0.5; 100]);
    io.toggle(&mut doc, id);
    assert_eq!(kind(&doc, id).0, None);
    assert_eq!(button(&io, &doc, id), Some(Button::Record));
}

#[test]
fn a_remote_client_cannot_record_into_someone_elses_block() {
    let (_, _, doc, id) = setup();
    let mut remote = Document::new();
    remote.apply_snapshot(&doc.encode()).unwrap();
    let fake = Fake::default();
    let mut io = AudioIo::new(fake.clone());
    io.toggle(&mut remote, id);
    assert!(fake.0.borrow().mic.is_none());
    assert_eq!(button(&io, &remote, id), None);
}

#[test]
fn deleting_the_block_drops_its_streams_and_animation() {
    let (fake, mut io, mut doc, id) = setup();
    io.toggle(&mut doc, id);
    assert!(io.animating());
    doc.remove_block(id);
    io.sync(&mut doc);
    assert!(!io.animating());
    assert!(fake.0.borrow().streams[0].upgrade().is_none());
}

#[test]
fn a_clip_that_plays_to_its_end_rewinds() {
    let (fake, mut io, mut doc, id) = setup();
    record_a_second(&fake, &mut io, &mut doc, id);
    io.toggle(&mut doc, id);
    assert_eq!(button(&io, &doc, id), Some(Button::Pause));
    fake.0.borrow().done.as_ref().unwrap().store(true, Relaxed);
    io.sync(&mut doc);
    assert_eq!(button(&io, &doc, id), Some(Button::Play));
    assert_eq!(io.position(id), 0.0);
}

#[test]
fn a_finished_job_writes_its_transcript_onto_the_block() {
    let (fake, mut io, mut doc, id) = setup();
    record_a_second(&fake, &mut io, &mut doc, id);
    io.sync(&mut doc);
    assert!(io.animating(), "the job is pending");
    let seg = Segment {
        start: 0.0,
        end: 1.0,
        text: "hello".into(),
    };
    *fake.0.borrow().outcome.borrow_mut() = Some(Ok(vec![seg.clone()]));
    io.sync(&mut doc);
    assert_eq!(kind(&doc, id).1, vec![seg]);
    assert!(!io.animating());
}

#[test]
fn a_job_for_a_replaced_clip_is_discarded() {
    let (fake, mut io, mut doc, id) = setup();
    record_a_second(&fake, &mut io, &mut doc, id);
    doc.set_kind(
        id,
        BlockKind::Audio {
            blob: None,
            transcript: Vec::new(),
        },
    );
    *fake.0.borrow().outcome.borrow_mut() = Some(Ok(vec![Segment {
        start: 0.0,
        end: 1.0,
        text: "stale".into(),
    }]));
    io.sync(&mut doc);
    assert_eq!(kind(&doc, id), (None, Vec::new()));
    assert!(!io.animating());
}
