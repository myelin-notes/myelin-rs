use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};

use myelin_core::block::Segment;

pub struct Input<S> {
    pub stream: S,
    pub rate: u32,
    pub channels: usize,
}

/// Audio ready to play: recordings at 16 kHz mono, imports at the decoder's rate and channels.
#[derive(Clone)]
pub struct Clip {
    /// Interleaved.
    pub samples: Arc<[i16]>,
    pub rate: u32,
    pub channels: usize,
}

impl Clip {
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels.max(1)
    }

    pub fn seconds(&self) -> f32 {
        self.frames() as f32 / self.rate.max(1) as f32
    }
}

/// A compressed source being decoded off the main thread.
pub trait Decode {
    fn poll(&self) -> Option<Result<Clip, String>>;
}

pub trait Job {
    fn push(&self, samples: Vec<f32>);
    fn finish(&self);
    fn poll(&self) -> Option<Result<Vec<Segment>, String>>;
}

/// What the audio state machine needs from hardware; dropping a stream stops it.
pub trait Device {
    type Stream;
    type Job: Job;

    type Decode: Decode;

    /// False where there is no transcription engine, so `job` is never called.
    const TRANSCRIBES: bool;

    /// Starts capturing into `buf` at the device's own rate; `failed` is set if the stream dies later.
    fn input(
        &self,
        buf: Arc<Mutex<Vec<f32>>>,
        failed: Arc<AtomicBool>,
    ) -> Result<Input<Self::Stream>, String>;
    /// Plays `clip` from frame `pos`, advancing `pos` and setting `done` at the end.
    fn output(
        &self,
        clip: Clip,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    ) -> Result<Self::Stream, String>;
    fn job(&self) -> Self::Job;
    fn decode(&self, bytes: Arc<[u8]>) -> Self::Decode;
}

/// Resamples a clip to a device rate one stereo output frame at a time.
pub(super) struct Player {
    clip: Clip,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    at: f64,
    step: f64,
}

impl Player {
    pub fn new(clip: Clip, pos: Arc<AtomicUsize>, done: Arc<AtomicBool>, rate: f64) -> Self {
        Self {
            at: pos.load(Relaxed) as f64,
            step: f64::from(clip.rate) / rate,
            clip,
            pos,
            done,
        }
    }

    pub fn next(&mut self) -> [f32; 2] {
        let i = self.at as usize;
        if i + 1 >= self.clip.frames() {
            self.done.store(true, Relaxed);
            self.at += self.step;
            return [0.0; 2];
        }
        let (n, t) = (self.clip.channels, (self.at - i as f64) as f32);
        let channel = |c: usize| {
            let sample = |frame: usize| f32::from(self.clip.samples[frame * n + c.min(n - 1)]);
            (sample(i) + (sample(i + 1) - sample(i)) * t) / 32768.0
        };
        let out = [channel(0), channel(1)];
        self.at += self.step;
        out
    }

    pub fn store(&self) {
        self.pos
            .store((self.at as usize).min(self.clip.frames()), Relaxed);
    }
}
