use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use gpui::ScrollHandle;
use myelin_core::{
    block::{AUDIO_RATE, BlobId, BlockId, BlockKind, Segment},
    doc::{Document, ElementHandle},
};
use web_time::Instant;

use super::{
    device::{Clip, Decode, Device, Job},
    dsp,
};

const NOTICE_SECS: f32 = 3.0;

/// Clips shorter than this are an accidental double click, not a recording.
const MIN_SAMPLES: usize = AUDIO_RATE as usize / 2;

fn recorded(bytes: &[u8]) -> Clip {
    Clip {
        samples: dsp::decode(bytes).into(),
        rate: AUDIO_RATE,
        channels: 1,
    }
}

/// Seconds of a recorded block, from the PCM itself or the duration stored at import.
pub(super) fn seconds(doc: &Document, id: BlockId) -> f32 {
    if let Some(source) = doc.audio_source(id).filter(|_| !is_pcm(doc, id)) {
        return source.duration as f32;
    }
    match doc.find_block(id).map(|(_, b)| &b.kind) {
        Some(BlockKind::Audio {
            blob: Some(blob), ..
        }) => doc.blobs.get(blob).map_or(0.0, |b| dsp::duration(&b)),
        _ => 0.0,
    }
}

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

/// What to do once a compressed clip has decoded.
enum Then {
    Play(f32),
    Transcribe,
}

struct Loading<T> {
    blob: BlobId,
    job: T,
    then: Then,
}

struct Playback<S> {
    id: BlockId,
    /// `None` while paused; the position is kept.
    stream: Option<S>,
    clip: Clip,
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

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Captions {
    Transcribe,
    Busy,
    /// Another live device holds the transcription claim.
    Remote(Arc<str>),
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
    loading: HashMap<BlockId, Loading<D::Decode>>,
    /// Waveforms of compressed clips, measured one at a time; empty where one cannot be decoded.
    peaks: HashMap<BlobId, Vec<f32>>,
    measuring: Option<(BlobId, D::Decode)>,
    notices: HashMap<BlockId, (Notice, Instant)>,
    /// Blocks whose transcript is open.
    panels: HashMap<BlockId, Panel>,
    live_peers: HashSet<Arc<str>>,
    /// Claims held by live peers, as of the last `sync`.
    remote: HashMap<BlockId, Arc<str>>,
}

/// Whether the block's bytes are the recorder's own PCM rather than a compressed import.
pub(super) fn is_pcm(doc: &Document, id: BlockId) -> bool {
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
            loading: HashMap::new(),
            peaks: HashMap::new(),
            measuring: None,
            notices: HashMap::new(),
            panels: HashMap::new(),
            live_peers: HashSet::new(),
            remote: HashMap::new(),
        }
    }

    /// The other devices in the live session; without presence none of their claims is active.
    pub fn set_live_peers(&mut self, peers: HashSet<Arc<str>>) {
        self.live_peers = peers;
    }

    fn remote_claim(&self, doc: &Document, id: BlockId) -> Option<Arc<str>> {
        doc.audio_claim(id)
            .filter(|c| **c != *doc.peer_id() && self.live_peers.contains(c))
    }

    /// Records which claims are live elsewhere and restarts our own that have no job, as after a restart.
    fn sync_claims(&mut self, doc: &mut Document) {
        self.remote.clear();
        let mut resume = Vec::new();
        for block in doc.layers().iter().flat_map(|l| doc.blocks(l.id)) {
            if !matches!(&block.kind, BlockKind::Audio { blob: Some(_), transcript } if transcript.is_empty())
            {
                continue;
            }
            let id = block.id;
            if let Some(peer) = self.remote_claim(doc, id) {
                self.remote.insert(id, peer);
            } else if D::TRANSCRIBES
                && doc.audio_claim(id).as_deref() == Some(doc.peer_id())
                && !doc.is_locked(&ElementHandle::Block(id))
            {
                resume.push(id);
            }
        }
        for id in resume {
            self.transcribe(doc, id);
        }
    }

    pub fn animating(&self) -> bool {
        self.rec.is_some()
            || self.play.as_ref().is_some_and(|p| p.stream.is_some())
            || !self.jobs.is_empty()
            || !self.loading.is_empty()
            || self.measuring.is_some()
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
        // Blocks whose job ended without one to land.
        let mut ended = Vec::new();
        if let Some(r) = self.rec.take_if(|r| blob_of(r.id) != Some(None)) {
            ended.push(r.id);
        }
        if let Some(r) = self.rec.take_if(|r| r.failed.load(Relaxed)) {
            self.failed.insert(r.id);
            ended.push(r.id);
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
        let mut decoded = Vec::new();
        self.loading.retain(|id, l| {
            if blob_of(*id) != Some(Some(l.blob.clone())) {
                ended.push(*id);
                return false;
            }
            let Some(clip) = l.job.poll() else {
                return true;
            };
            let then = std::mem::replace(&mut l.then, Then::Transcribe);
            decoded.push((*id, l.blob.clone(), then, clip));
            false
        });
        let mut finished = Vec::new();
        self.jobs.retain(|id, p| {
            if blob_of(*id) != Some(Some(p.blob.clone())) {
                ended.push(*id);
                return false;
            }
            let Some(o) = p.job.poll() else { return true };
            finished.push((*id, p.blob.clone(), p.show, o));
            false
        });
        for (id, blob, then, clip) in decoded {
            if let Ok(clip) = &clip
                && !self.peaks.contains_key(&blob)
            {
                self.set_peaks(blob.clone(), clip);
            }
            match (then, clip) {
                (Then::Play(at), Ok(clip)) if self.rec.is_none() => self.start(id, clip, at),
                (Then::Play(_), Ok(_)) => {}
                (Then::Transcribe, Ok(clip)) => self.begin_job(id, blob, &clip),
                (then, Err(e)) => {
                    log::error!("audio could not be decoded: {e}");
                    if matches!(then, Then::Transcribe) {
                        ended.push(id);
                        self.notices.insert(id, (Notice::Failed, Instant::now()));
                    }
                }
            }
        }
        self.measure(doc);
        for (id, blob, show, outcome) in finished {
            match outcome {
                Ok(transcript) if !transcript.is_empty() => {
                    let saved = doc.publish_audio_transcript(id, &blob, &transcript);
                    if show && saved {
                        self.panels.insert(id, Panel::open());
                    }
                    if !saved {
                        ended.push(id);
                    }
                }
                Ok(_) => {
                    ended.push(id);
                    self.notices.insert(id, (Notice::NoSpeech, Instant::now()));
                }
                Err(e) => {
                    log::error!("transcription failed: {e}");
                    ended.push(id);
                    self.notices.insert(id, (Notice::Failed, Instant::now()));
                }
            }
        }
        for id in ended {
            doc.release_audio_transcription(id);
        }
        self.sync_claims(doc);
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
            None if doc.is_local_audio(id) => self.start_recording(doc, id),
            None => {}
            Some(blob) if self.rec.is_none() => {
                let blob = blob.clone();
                self.toggle_playback(doc, id, &blob);
            }
            Some(_) => {}
        }
    }

    fn start_recording(&mut self, doc: &mut Document, id: BlockId) {
        self.play = None;
        self.failed.remove(&id);
        let buf = Arc::new(Mutex::new(Vec::new()));
        let failed = Arc::new(AtomicBool::new(false));
        match self.dev.input(buf.clone(), failed.clone()) {
            Ok(i) => {
                let job = D::TRANSCRIBES.then(|| self.dev.job());
                if job.is_some() {
                    doc.claim_audio_transcription(id);
                }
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
            doc.release_audio_transcription(r.id);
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
            doc.release_audio_transcription(r.id);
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

    /// Waveform of a compressed clip, once measured.
    pub fn peaks(&self, blob: &str) -> Option<&[f32]> {
        self.peaks
            .get(blob)
            .map(Vec::as_slice)
            .filter(|p| !p.is_empty())
    }

    pub(super) fn set_peaks(&mut self, blob: BlobId, clip: &Clip) {
        self.peaks
            .insert(blob, dsp::peaks(&clip.samples, dsp::BARS));
    }

    fn measure(&mut self, doc: &Document) {
        if let Some((blob, job)) = &self.measuring {
            let Some(clip) = job.poll() else { return };
            let blob = blob.clone();
            self.measuring = None;
            match clip {
                Ok(clip) => self.set_peaks(blob, &clip),
                Err(_) => drop(self.peaks.insert(blob, Vec::new())),
            }
        }
        for block in doc.layers().iter().flat_map(|l| doc.blocks(l.id)) {
            let BlockKind::Audio {
                blob: Some(blob), ..
            } = &block.kind
            else {
                continue;
            };
            if self.peaks.contains_key(blob) || is_pcm(doc, block.id) {
                continue;
            }
            if let Some(bytes) = doc.blobs.get(blob) {
                self.measuring = Some((blob.clone(), self.dev.decode(bytes)));
                return;
            }
        }
    }

    fn start(&mut self, id: BlockId, clip: Clip, at: f32) {
        let frame = (at.max(0.0) * clip.rate as f32) as usize;
        let (pos, done) = (
            Arc::new(AtomicUsize::new(frame.min(clip.frames()))),
            Arc::new(AtomicBool::new(false)),
        );
        let stream = self
            .dev
            .output(clip.clone(), pos.clone(), done.clone())
            .inspect_err(|e| log::error!("playback failed: {e}"))
            .ok();
        self.play = Some(Playback {
            id,
            stream,
            clip,
            pos,
            done,
        });
    }

    /// Plays block `id` from `at` seconds: at once for a recording, after decoding for an import.
    fn load(&mut self, doc: &Document, id: BlockId, blob: &BlobId, at: f32) {
        let Some(bytes) = doc.blobs.get(blob) else {
            return;
        };
        self.play = None;
        self.loading
            .retain(|_, l| matches!(l.then, Then::Transcribe));
        if is_pcm(doc, id) {
            return self.start(id, recorded(&bytes), at);
        }
        let job = self.dev.decode(bytes);
        let then = Then::Play(at);
        let blob = blob.clone();
        self.loading.insert(id, Loading { blob, job, then });
    }

    fn toggle_playback(&mut self, doc: &Document, id: BlockId, blob: &BlobId) {
        if let Some(p) = self.play.as_mut().filter(|p| p.id == id) {
            if p.stream.take().is_none() {
                p.stream = self
                    .dev
                    .output(p.clip.clone(), p.pos.clone(), p.done.clone())
                    .inspect_err(|e| log::error!("playback failed: {e}"))
                    .ok();
            }
            return;
        }
        if self.pending_play(id) {
            self.loading.remove(&id);
            return;
        }
        self.load(doc, id, blob, 0.0);
    }

    fn pending_play(&self, id: BlockId) -> bool {
        self.loading
            .get(&id)
            .is_some_and(|l| matches!(l.then, Then::Play(_)))
    }

    fn begin_job(&mut self, id: BlockId, blob: BlobId, clip: &Clip) {
        let samples: Vec<f32> = clip
            .samples
            .iter()
            .map(|s| f32::from(*s) / 32768.0)
            .collect();
        let speech = if clip.rate == AUDIO_RATE && clip.channels == 1 {
            samples
        } else {
            dsp::Downsampler::new(clip.channels, clip.rate)
                .push(&samples)
                .into_iter()
                .map(|s| f32::from(s) / 32768.0)
                .collect()
        };
        let job = self.dev.job();
        job.push(speech);
        job.finish();
        self.jobs.insert(
            id,
            Pending {
                job,
                blob,
                show: true,
            },
        );
    }

    /// Starts a transcription of a recorded block that has no transcript yet.
    fn transcribe(&mut self, doc: &mut Document, id: BlockId) {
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
            || !transcript.is_empty()
            || self.jobs.contains_key(&id)
            || self.loading.contains_key(&id)
            || self.remote_claim(doc, id).is_some()
        {
            return;
        }
        let Some(bytes) = doc.blobs.get(blob) else {
            return;
        };
        let blob = blob.clone();
        doc.claim_audio_transcription(id);
        if is_pcm(doc, id) {
            return self.begin_job(id, blob, &recorded(&bytes));
        }
        let job = self.dev.decode(bytes);
        let then = Then::Transcribe;
        self.loading.insert(id, Loading { blob, job, then });
    }

    /// The captions button: shows or hides an existing transcript, else starts transcribing.
    pub fn toggle_captions(&mut self, doc: &mut Document, id: BlockId) {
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
        self.play.as_ref().filter(|p| p.id == id).map_or(0.0, |p| {
            p.pos.load(Relaxed) as f32 / p.clip.rate.max(1) as f32
        })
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
        if let Some(p) = self.panels.get_mut(&id) {
            p.follow = true;
        }
        // A running stream keeps its own position, so it is replaced rather than nudged.
        match self.play.take_if(|p| p.id == id) {
            Some(p) => self.start(id, p.clip, secs),
            None => self.load(doc, id, blob, secs),
        }
    }

    /// What block `id` looks like now: its button, caption, waveform and captions control.
    pub fn face(
        &self,
        local: bool,
        id: BlockId,
        blob: Option<&str>,
        transcript: &[Segment],
        total: f32,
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
            (Some(_), None) => {
                let play = self.play.as_ref().filter(|p| p.id == id);
                let progress = play.map_or(0.0, |p| {
                    p.pos.load(Relaxed) as f32 / p.clip.frames().max(1) as f32
                });
                let button =
                    if play.is_some_and(|p| p.stream.is_some()) || self.pending_play(id) {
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
                } else if self.jobs.contains_key(&id)
                    || self.loading.contains_key(&id) && !self.pending_play(id)
                {
                    Some(Captions::Busy)
                } else if let Some(peer) = self.remote.get(&id) {
                    Some(Captions::Remote(peer.clone()))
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
