use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use editor::blocks::audio::{
    AudioIo, Button, Captions, Clip, Device, Input, Job, Measure, Measured,
};
use myelin_core::{
    block::{AudioSource, BlockId, BlockKind, Segment},
    doc::{Document, ElementHandle},
};

type Outcome = Result<Vec<Segment>, String>;

#[derive(Default)]
struct World {
    mic: Option<Arc<Mutex<Vec<f32>>>>,
    streams: Vec<Weak<()>>,
    done: Option<Arc<AtomicBool>>,
    outcome: Rc<RefCell<Option<Outcome>>>,
    pulled: Rc<RefCell<Vec<Clip>>>,
    played: Vec<(Clip, Arc<AtomicUsize>)>,
    heard: Rc<RefCell<usize>>,
}

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<World>>);

struct FakeJob(
    Rc<RefCell<Option<Outcome>>>,
    Rc<RefCell<usize>>,
    Rc<RefCell<Vec<Clip>>>,
);

struct FakeMeasure;

impl Measure for FakeMeasure {
    fn poll(&self) -> Option<Result<Measured, String>> {
        Some(Ok(Measured {
            seconds: 2.0,
            peaks: vec![1.0; 80],
        }))
    }
}

impl Job for FakeJob {
    fn push(&self, samples: Vec<f32>) {
        *self.1.borrow_mut() += samples.len();
    }
    fn finish(&self) {}
    fn pull(&self, clip: Clip) {
        // A recording's two bytes are one sample.
        if clip.pcm {
            *self.1.borrow_mut() += clip.bytes.len() / 2;
        }
        self.2.borrow_mut().push(clip);
    }
    fn poll(&self) -> Option<Outcome> {
        self.0.borrow_mut().take()
    }
}

impl Device for Fake {
    type Stream = Rc<()>;
    type Job = FakeJob;
    type Measure = FakeMeasure;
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
        clip: Clip,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    ) -> Result<Rc<()>, String> {
        let stream = Rc::new(());
        let mut w = self.0.borrow_mut();
        w.done = Some(done);
        w.played.push((clip, pos));
        w.streams.push(Rc::downgrade(&stream));
        Ok(stream)
    }

    fn job(&self) -> FakeJob {
        let w = self.0.borrow();
        FakeJob(w.outcome.clone(), w.heard.clone(), w.pulled.clone())
    }

    fn measure(&self, _: Clip) -> FakeMeasure {
        FakeMeasure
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
        0.0,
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

#[test]
fn an_imported_clip_streams_to_play_seek_and_transcribe_and_edits_survive_reload() {
    let (fake, mut io, mut doc, id) = setup();
    let import = |doc: &mut Document, bytes: &[u8]| {
        let blob = doc.blobs.insert(bytes.to_vec().into());
        assert!(doc.set_audio_source(
            id,
            AudioSource {
                blob,
                codec: "encoded".into(),
                mime_type: "audio/mpeg".into(),
                file_name: "memo.mp3".into(),
                duration: 2.0,
            },
        ));
    };
    import(&mut doc, b"first");
    assert_eq!(button(&io, &doc, id), Some(Button::Play));
    io.toggle(&mut doc, id);
    assert_eq!(button(&io, &doc, id), Some(Button::Pause));
    let (clip, pos) = fake.0.borrow().played[0].clone();
    assert!(
        !clip.pcm && *clip.bytes == *b"first",
        "the stored bytes, undecoded"
    );
    pos.store(500, Relaxed);
    assert_eq!(io.position(id), 0.5);
    // A seek during playback replaces the stream, which starts where asked.
    io.seek(&doc, id, 1.5);
    assert_eq!(io.position(id), 1.5);
    assert!(fake.0.borrow().streams[0].upgrade().is_none());
    assert_eq!(fake.0.borrow().played[1].1.load(Relaxed), 1500);
    assert_eq!(button(&io, &doc, id), Some(Button::Pause));
    io.toggle(&mut doc, id);
    io.toggle(&mut doc, id);
    assert_eq!(fake.0.borrow().played[2].1.load(Relaxed), 1500, "resumes");
    io.sync(&mut doc);
    io.sync(&mut doc);
    assert_eq!(io.peaks(&kind(&doc, id).0.unwrap()).unwrap().len(), 80);

    io.toggle_captions(&mut doc, id);
    let pulled = fake.0.borrow().pulled.borrow().clone();
    assert!(pulled.len() == 1 && !pulled[0].pcm && *pulled[0].bytes == *b"first");
    let said = Segment {
        start: 0.0,
        end: 1.0,
        text: "helo".into(),
    };
    *fake.0.borrow().outcome.borrow_mut() = Some(Ok(vec![said]));
    io.sync(&mut doc);
    let segment = doc.audio_transcript(id)[0].id;
    assert!(doc.edit_audio_segment(id, segment, 3..3, "l"));

    let mut reloaded = Document::load(&doc.encode()).unwrap();
    assert_eq!(kind(&reloaded, id).1[0].text, "hello");
    let source = reloaded.audio_source(id).unwrap();
    assert_eq!((&*source.file_name, source.duration), ("memo.mp3", 2.0));

    import(&mut reloaded, b"second");
    io.sync(&mut reloaded);
    assert!(kind(&reloaded, id).1.is_empty());
    let again = Document::load(&reloaded.encode()).unwrap();
    assert!(again.audio_transcript(id).is_empty());
    assert_eq!(kind(&again, id).1, Vec::new());
}

#[test]
fn a_recording_is_claimed_until_its_transcription_ends() {
    let (fake, mut io, mut doc, id) = setup();
    let me = doc.peer_id().to_owned();
    let claim = |doc: &Document| doc.audio_claim(id).map(|c| c.to_string());

    io.toggle(&mut doc, id);
    assert_eq!(claim(&doc).as_deref(), Some(&*me));
    io.toggle(&mut doc, id);
    assert_eq!(claim(&doc), None, "too short to keep");

    record_a_second(&fake, &mut io, &mut doc, id);
    io.sync(&mut doc);
    assert_eq!(claim(&doc).as_deref(), Some(&*me), "still running");
    *fake.0.borrow().outcome.borrow_mut() = Some(Err("no model".into()));
    io.sync(&mut doc);
    assert_eq!(claim(&doc), None);
    assert_eq!(*fake.0.borrow().heard.borrow(), 16_000, "not retried");

    io.toggle_captions(&mut doc, id);
    assert_eq!(claim(&doc).as_deref(), Some(&*me));
    *fake.0.borrow().outcome.borrow_mut() = Some(Ok(Vec::new()));
    io.sync(&mut doc);
    assert_eq!(claim(&doc), None, "no speech");
}

#[test]
fn a_recording_locked_before_it_ends_is_kept_with_its_transcript() {
    let (fake, mut io, mut doc, id) = setup();
    assert!(doc.set_locked(&ElementHandle::Block(id), true));
    record_a_second(&fake, &mut io, &mut doc, id);
    let said = vec![Segment {
        start: 0.0,
        end: 1.0,
        text: "kept".into(),
    }];
    *fake.0.borrow().outcome.borrow_mut() = Some(Ok(said.clone()));
    io.sync(&mut doc);
    let (blob, transcript) = kind(&Document::load(&doc.encode()).unwrap(), id);
    assert!(blob.is_some());
    assert_eq!(transcript, said);
}

#[test]
fn an_interrupted_transcription_resumes_on_its_device_and_shows_on_live_peers() {
    let (fake, mut io, mut doc, id) = setup();
    let me = doc.peer_id().to_owned();
    record_a_second(&fake, &mut io, &mut doc, id);
    let saved = doc.encode();
    let bytes = doc.blobs.get(&kind(&doc, id).0.unwrap()).unwrap();
    drop(io);
    let heard = || *fake.0.borrow().heard.borrow();
    let captions = |io: &AudioIo<Fake>, doc: &Document| {
        let (blob, transcript) = kind(doc, id);
        io.face(false, id, blob.as_deref(), &transcript, 1.0)
            .captions
    };
    let open = |peer: &str| {
        let mut doc = Document::load(&saved).unwrap();
        doc.set_peer_id(peer);
        doc.blobs.insert(bytes.clone());
        (AudioIo::new(fake.clone()), doc)
    };

    // Another device leaves the claim alone, and may take over once its owner is gone.
    let (mut phone, mut theirs) = open("phone");
    phone.set_live_peers([me.as_str().into()].into());
    phone.sync(&mut theirs);
    assert_eq!(
        captions(&phone, &theirs),
        Some(Captions::Remote(me.as_str().into()))
    );
    phone.toggle_captions(&mut theirs, id);
    assert_eq!(heard(), 16_000);
    phone.set_live_peers(Default::default());
    phone.sync(&mut theirs);
    assert_eq!(captions(&phone, &theirs), Some(Captions::Transcribe));
    assert_eq!(heard(), 16_000, "never picked up unasked");

    // The claiming device resumes even when the recording was locked meanwhile.
    let (mut again, mut mine) = open(&me);
    let block = ElementHandle::Block(id);
    assert!(mine.set_locked(&block, true));
    again.sync(&mut mine);
    again.sync(&mut mine);
    assert_eq!(heard(), 32_000);
    assert_eq!(captions(&again, &mine), Some(Captions::Busy));
    let said = Segment {
        start: 0.0,
        end: 1.0,
        text: "hello".into(),
    };
    *fake.0.borrow().outcome.borrow_mut() = Some(Ok(vec![said]));
    again.sync(&mut mine);
    assert_eq!(mine.audio_claim(id), None);
    assert_eq!(captions(&again, &mine), Some(Captions::Hide));
}
