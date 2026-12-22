use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize},
};

use myelin_core::block::Segment;

pub struct Input<S> {
    pub stream: S,
    pub rate: u32,
    pub channels: usize,
}

/// A block's stored audio, decoded only as it is heard or measured.
#[derive(Clone)]
pub struct Clip {
    pub bytes: Arc<[u8]>,
    /// The recorder's own 16 kHz mono PCM rather than a compressed import.
    pub pcm: bool,
}

pub struct Measured {
    pub seconds: f32,
    pub peaks: Vec<f32>,
}

/// A clip being measured off the main thread.
pub trait Measure {
    fn poll(&self) -> Option<Result<Measured, String>>;
}

pub trait Job {
    fn push(&self, samples: Vec<f32>);
    fn finish(&self);
    /// Transcribes a stored clip, reading it only as fast as the engine takes it.
    fn pull(&self, clip: Clip);
    fn poll(&self) -> Option<Result<Vec<Segment>, String>>;
}

/// What the audio state machine needs from hardware; dropping a stream stops it.
pub trait Device {
    type Stream;
    type Job: Job;

    type Measure: Measure;

    /// False where there is no transcription engine, so `job` is never called.
    const TRANSCRIBES: bool;

    /// Starts capturing into `buf` at the device's own rate; `failed` is set if the stream dies later.
    fn input(
        &self,
        buf: Arc<Mutex<Vec<f32>>>,
        failed: Arc<AtomicBool>,
    ) -> Result<Input<Self::Stream>, String>;
    /// Plays `clip` from millisecond `pos`, advancing `pos` and setting `done` at the end.
    fn output(
        &self,
        clip: Clip,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    ) -> Result<Self::Stream, String>;
    fn job(&self) -> Self::Job;
    fn measure(&self, clip: Clip) -> Self::Measure;
}
