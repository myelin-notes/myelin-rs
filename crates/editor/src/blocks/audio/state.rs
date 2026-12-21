use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use gpui::ScrollHandle;
use myelin_core::{
    block::{AUDIO_RATE, BlobId, Blobs, BlockId, BlockKind, Segment},
    doc::Document,
};
use web_time::Instant;

use super::{
    device::{Device, Job},
    dsp,
};

const NOTICE_SECS: f32 = 3.0;

/// Clips shorter than this are an accidental double click, not a recording.
const MIN_SAMPLES: usize = AUDIO_RATE as usize / 2;

// Streams are !Send on some platforms, so this stays on the main thread; callbacks touch only the Arcs.
struct Recording<D: Device> {
    id: BlockId,
    stream: Option<D::Stream>,
    buf: Arc<Mutex<Vec<f32>>>,
    started: Instant,
    failed: Arc<AtomicBool>,
    down: dsp::Downsampler,
    pcm: Vec<i16>,
    job: Option<D::Job>,
}

impl<D: Device> Recording<D> {
    /// Moves what the device has captured since the last call through the downsampler and into the job.
    fn pump(&mut self) {
        let tail = self
            .buf
            .lock()
            .map(|mut b| std::mem::take(&mut *b))
            .unwrap_or_default();
        let new = self.down.push(&tail);
        if let Some(job) = self.job.as_ref().filter(|_| !new.is_empty()) {
            job.push(new.iter().map(|s| f32::from(*s) / 32768.0).collect());
        }
        self.pcm.extend(new);
    }
}

struct Pending<J> {
    job: J,
    blob: BlobId,
    /// On-demand runs open the transcript when they land; live ones don't interrupt.
    show: bool,
}

pub struct Panel {
    pub scroll: ScrollHandle,
    /// Cleared when the reader scrolls the panel, set again on the next seek or reopen.
    pub follow: bool,
}

impl Panel {
    fn open() -> Self {
        Self {
            scroll: ScrollHandle::new(),
            follow: true,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Notice {
    NoSpeech,
    Failed,
}

struct Playback<S> {
    id: BlockId,
    /// `None` while paused; the position is kept.
    stream: Option<S>,
    pcm: Arc<[i16]>,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Record,
    Stop,
    Retry,
    Play,
    Pause,
}

pub enum Status {
    Tap,
    Waiting,
    Error,
    Time(String),
    Notice(Notice),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Captions {
    Transcribe,
    Busy,
    Show,
    Hide,
}

pub enum Bars {
    Flat,
    Recording,
    Peaks { progress: f32 },
}

pub struct Face {
    pub button: Option<Button>,
    pub status: Status,
    pub bars: Bars,
    pub captions: Option<Captions>,
}

pub struct AudioIo<D: Device = super::Platform> {
    dev: D,
    rec: Option<Recording<D>>,
    play: Option<Playback<D::Stream>>,
    failed: HashSet<BlockId>,
    jobs: HashMap<BlockId, Pending<D::Job>>,
    notices: HashMap<BlockId, (Notice, Instant)>,
    /// Blocks whose transcript is open.
    panels: HashMap<BlockId, Panel>,
}

pub(super) fn plays_as_pcm(doc: &Document, id: BlockId) -> bool {
    doc.audio_source(id)
        .is_none_or(|source| source.codec == myelin_core::block::AudioSource::RECORDING_CODEC)
}

impl<D: Device> AudioIo<D> {
    pub fn new(dev: D) -> Self {
        Self {
            dev,
            rec: None,
            play: None,
            failed: HashSet::new(),
            jobs: HashMap::new(),
            notices: HashMap::new(),
            panels: HashMap::new(),
        }
    }

    pub fn animating(&self) -> bool {
        self.rec.is_some()
            || self.play.as_ref().is_some_and(|p| p.stream.is_some())
            || !self.jobs.is_empty()
            || !self.notices.is_empty()
    }

    /// Drops streams and jobs whose block was deleted or changed, rewinds a clip that played to its end, feeds the live transcription and lands finished transcripts.
    pub fn sync(&mut self, doc: &mut Document) {
        let blob_of = |id| match doc.find_block(id) {
            Some((_, e)) => match &e.kind {
                BlockKind::Audio { blob, .. } => Some(blob.clone()),
                _ => None,
            },
            None => None,
        };
        if self
            .rec
            .as_ref()
            .is_some_and(|r| blob_of(r.id) != Some(None))
        {
            self.rec = None;
        }
        if let Some(r) = self.rec.take_if(|r| r.failed.load(Relaxed)) {
            self.failed.insert(r.id);
        }
        if let Some(p) = &self.play
            && (p.done.load(Relaxed) || blob_of(p.id).is_none_or(|b| b.is_none()))
        {
            self.play = None;
        }
        self.failed.retain(|id| blob_of(*id).is_some());
        self.panels.retain(|id, _| blob_of(*id).is_some());
        self.notices.retain(|id, (_, at)| {
            at.elapsed().as_secs_f32() < NOTICE_SECS && blob_of(*id).is_some()
        });
        if let Some(r) = &mut self.rec {
            r.pump();
        }
        let mut finished = Vec::new();
        self.jobs.retain(|id, p| {
            if blob_of(*id) != Some(Some(p.blob.clone())) {
                return false;
            }
            let Some(o) = p.job.poll() else { return true };
            finished.push((*id, p.blob.clone(), p.show, o));
            false
        });
        for (id, blob, show, outcome) in finished {
            match outcome {
                Ok(transcript) if !transcript.is_empty() => {
                    let saved = doc.publish_audio_transcript(id, &blob, &transcript);
                    if show && saved {
                        self.panels.insert(id, Panel::open());
                    }
                }
                Ok(_) => {
                    self.notices.insert(id, (Notice::NoSpeech, Instant::now()));
                }
                Err(e) => {
                    log::error!("transcription failed: {e}");
                    self.notices.insert(id, (Notice::Failed, Instant::now()));
                }
            }
        }
    }

    /// The button press: record or stop on an empty block, play or pause on a recorded one.
    pub fn toggle(&mut self, doc: &mut Document, id: BlockId) {
        let Some((_, e)) = doc.find_block(id) else {
            return;
        };
        let BlockKind::Audio { blob, .. } = &e.kind else {
            return;
        };
        match blob {
            None if self.rec.as_ref().is_some_and(|r| r.id == id) => self.stop_recording(doc),
            None if doc.is_local_audio(id) => self.start_recording(id),
            None => {}
            Some(blob) if self.rec.is_none() => {
                let blob = blob.clone();
                self.toggle_playback(doc, id, &blob);
            }
            Some(_) => {}
        }
    }

    fn start_recording(&mut self, id: BlockId) {
        self.play = None;
        self.failed.remove(&id);
        let buf = Arc::new(Mutex::new(Vec::new()));
        let failed = Arc::new(AtomicBool::new(false));
        match self.dev.input(buf.clone(), failed.clone()) {
            Ok(i) => {
                let job = D::TRANSCRIBES.then(|| self.dev.job());
                let down = dsp::Downsampler::new(i.channels, i.rate);
                self.rec = Some(Recording {
                    id,
                    stream: Some(i.stream),
                    buf,
                    started: Instant::now(),
                    failed,
                    down,
                    pcm: Vec::new(),
                    job,
                });
            }
            Err(e) => {
                log::error!("recording failed: {e}");
                self.failed.insert(id);
            }
        }
    }

    fn stop_recording(&mut self, doc: &mut Document) {
        let Some(mut r) = self.rec.take() else { return };
        r.stream = None;
        r.pump();
        if r.pcm.len() < MIN_SAMPLES {
            return;
        }
        let blob = doc.blobs.insert(dsp::encode(&r.pcm).into());
        if !doc.set_audio_source(
            r.id,
            myelin_core::block::AudioSource {
                blob: blob.clone(),
                codec: myelin_core::block::AudioSource::RECORDING_CODEC.into(),
                mime_type: "application/octet-stream".into(),
                file_name: "recording.pcm".into(),
                duration: r.pcm.len() as f64 / f64::from(AUDIO_RATE),
            },
        ) {
            return;
        }
        if let Some(job) = r.job {
            job.finish();
            self.jobs.insert(
                r.id,
                Pending {
                    job,
                    blob,
                    show: false,
                },
            );
        }
    }

    fn toggle_playback(&mut self, doc: &Document, id: BlockId, blob: &str) {
        if !plays_as_pcm(doc, id) {
            return;
        }
        if let Some(p) = self.play.as_mut().filter(|p| p.id == id) {
            if p.stream.take().is_none() {
                p.stream = self
                    .dev
                    .output(p.pcm.clone(), p.pos.clone(), p.done.clone())
                    .inspect_err(|e| log::error!("playback failed: {e}"))
                    .ok();
            }
            return;
        }
        let Some(bytes) = doc.blobs.get(blob) else {
            return;
        };
        let (pcm, pos, done) = (
            Arc::from(dsp::decode(&bytes)),
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let stream = self
            .dev
            .output(Arc::clone(&pcm), pos.clone(), done.clone())
            .inspect_err(|e| log::error!("playback failed: {e}"))
            .ok();
        self.play = Some(Playback {
            id,
            stream,
            pcm,
            pos,
            done,
        });
    }

    /// Starts a transcription of a recorded block that has no transcript yet.
    fn transcribe(&mut self, doc: &Document, id: BlockId) {
        let Some((_, e)) = doc.find_block(id) else {
            return;
        };
        let BlockKind::Audio {
            blob: Some(blob),
            transcript,
        } = &e.kind
        else {
            return;
        };
        if !D::TRANSCRIBES
            || !plays_as_pcm(doc, id)
            || !transcript.is_empty()
            || self.jobs.contains_key(&id)
        {
            return;
        }
        let Some(bytes) = doc.blobs.get(blob) else {
            return;
        };
        let job = self.dev.job();
        job.push(
            dsp::decode(&bytes)
                .iter()
                .map(|s| f32::from(*s) / 32768.0)
                .collect(),
        );
        job.finish();
        self.jobs.insert(
            id,
            Pending {
                job,
                blob: blob.clone(),
                show: true,
            },
        );
    }

    /// The captions button: shows or hides an existing transcript, else starts transcribing.
    pub fn toggle_captions(&mut self, doc: &Document, id: BlockId) {
        let has = doc.find_block(id).is_some_and(|(_, e)| matches!(&e.kind, BlockKind::Audio { transcript, .. } if !transcript.is_empty()));
        if !has {
            self.transcribe(doc, id);
        } else if self.panels.remove(&id).is_none() {
            self.panels.insert(id, Panel::open());
        }
    }

    pub fn panel(&self, id: BlockId) -> Option<&Panel> {
        self.panels.get(&id)
    }

    pub fn unfollow(&mut self, id: BlockId) {
        if let Some(p) = self.panels.get_mut(&id) {
            p.follow = false;
        }
    }

    /// Playback position of block `id` in seconds.
    pub fn position(&self, id: BlockId) -> f32 {
        self.play
            .as_ref()
            .filter(|p| p.id == id)
            .map_or(0.0, |p| p.pos.load(Relaxed) as f32 / AUDIO_RATE as f32)
    }

    /// Jumps block `id` to `secs` and plays from there.
    pub fn seek(&mut self, doc: &Document, id: BlockId, secs: f32) {
        let Some((_, e)) = doc.find_block(id) else {
            return;
        };
        let BlockKind::Audio {
            blob: Some(blob), ..
        } = &e.kind
        else {
            return;
        };
        if self.rec.is_some() {
            return;
        }
        if self.play.as_ref().is_none_or(|p| p.id != id) {
            self.toggle_playback(doc, id, blob);
        }
        if let Some(p) = self.panels.get_mut(&id) {
            p.follow = true;
        }
        let Some(p) = self.play.as_mut().filter(|p| p.id == id) else {
            return;
        };
        // A running stream keeps its own position, so it is replaced rather than nudged.
        p.stream = None;
        p.pos.store(
            ((secs.max(0.0) * AUDIO_RATE as f32) as usize).min(p.pcm.len()),
            Relaxed,
        );
        p.done.store(false, Relaxed);
        p.stream = self
            .dev
            .output(p.pcm.clone(), p.pos.clone(), p.done.clone())
            .inspect_err(|e| log::error!("playback failed: {e}"))
            .ok();
    }

    /// What block `id` looks like now: its button, caption, waveform and captions control.
    pub fn face(
        &self,
        local: bool,
        id: BlockId,
        blob: Option<&str>,
        transcript: &[Segment],
        blobs: &Blobs,
    ) -> Face {
        let recording = self.rec.as_ref().filter(|r| r.id == id);
        let plain = |button, status, bars| Face {
            button,
            status,
            bars,
            captions: None,
        };
        match (blob, recording) {
            (_, Some(r)) => plain(
                Some(Button::Stop),
                Status::Time(dsp::format_time(r.started.elapsed().as_secs_f32())),
                Bars::Recording,
            ),
            (None, None) if self.failed.contains(&id) => {
                plain(Some(Button::Retry), Status::Error, Bars::Flat)
            }
            (None, None) if local => plain(Some(Button::Record), Status::Tap, Bars::Flat),
            (None, None) => plain(None, Status::Waiting, Bars::Flat),
            (Some(blob), None) => {
                let total = blobs.get(blob).map_or(0.0, |b| dsp::duration(&b));
                let play = self.play.as_ref().filter(|p| p.id == id);
                let progress = play.map_or(0.0, |p| {
                    p.pos.load(Relaxed) as f32 / p.pcm.len().max(1) as f32
                });
                let button = if play.is_some_and(|p| p.stream.is_some()) {
                    Button::Pause
                } else {
                    Button::Play
                };
                let status = match self.notices.get(&id) {
                    Some((n, _)) => Status::Notice(*n),
                    None => Status::Time(format!(
                        "{} / {}",
                        dsp::format_time(progress * total),
                        dsp::format_time(total)
                    )),
                };
                let captions = if !transcript.is_empty() {
                    Some(if self.panels.contains_key(&id) {
                        Captions::Hide
                    } else {
                        Captions::Show
                    })
                } else if self.jobs.contains_key(&id) {
                    Some(Captions::Busy)
                } else {
                    D::TRANSCRIBES.then_some(Captions::Transcribe)
                };
                Face {
                    button: Some(button),
                    status,
                    bars: Bars::Peaks { progress },
                    captions,
                }
            }
        }
    }
}
