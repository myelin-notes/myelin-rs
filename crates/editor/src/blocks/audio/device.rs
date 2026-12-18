use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};

use myelin_core::block::{AUDIO_RATE, Segment};

pub struct Input<S> {
    pub stream: S,
    pub rate: u32,
    pub channels: usize,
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

    /// False where there is no transcription engine, so `job` is never called.
    const TRANSCRIBES: bool;

    /// Starts capturing into `buf` at the device's own rate; `failed` is set if the stream dies later.
    fn input(
        &self,
        buf: Arc<Mutex<Vec<f32>>>,
        failed: Arc<AtomicBool>,
    ) -> Result<Input<Self::Stream>, String>;
    /// Plays 16 kHz `pcm` from `pos`, advancing `pos` and setting `done` at the end.
    fn output(
        &self,
        pcm: Arc<[i16]>,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    ) -> Result<Self::Stream, String>;
    fn job(&self) -> Self::Job;
}

/// Resamples stored 16 kHz PCM to a device rate one output frame at a time.
pub(super) struct Player {
    pcm: Arc<[i16]>,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    at: f64,
    step: f64,
}

impl Player {
    pub fn new(
        pcm: Arc<[i16]>,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
        rate: f64,
    ) -> Self {
        Self {
            at: pos.load(Relaxed) as f64,
            step: f64::from(AUDIO_RATE) / rate,
            pcm,
            pos,
            done,
        }
    }

    pub fn next(&mut self) -> f32 {
        let i = self.at as usize;
        let v = match (self.pcm.get(i), self.pcm.get(i + 1)) {
            (Some(&a), Some(&b)) => {
                (f32::from(a) + (f32::from(b) - f32::from(a)) * (self.at - i as f64) as f32)
                    / 32768.0
            }
            _ => {
                self.done.store(true, Relaxed);
                0.0
            }
        };
        self.at += self.step;
        v
    }

    pub fn store(&self) {
        self.pos
            .store((self.at as usize).min(self.pcm.len()), Relaxed);
    }
}
