//! Playback and measuring straight from a clip's stored bytes, a block at a time.
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
};

use myelin_core::block::AUDIO_RATE;
use platform_adapter::audio::Decoder;

use super::{Clip, Measured, dsp};

/// Blocks decoded ahead of the device; at 4096 frames each, under a second at 48 kHz.
pub const AHEAD: usize = 8;

/// The recorder's own 16 kHz mono PCM, behind the same interface as the platform decoders.
struct Pcm {
    bytes: Arc<[u8]>,
    at: usize,
}

impl Decoder for Pcm {
    fn rate(&self) -> u32 {
        AUDIO_RATE
    }

    fn channels(&self) -> usize {
        1
    }

    fn read(&mut self, out: &mut Vec<i16>) -> Result<(), String> {
        let end = (self.at + 8192).min(self.bytes.len() / 2 * 2);
        out.clear();
        out.extend(dsp::decode(&self.bytes[self.at..end]));
        self.at = end;
        Ok(())
    }

    fn seek(&mut self, frame: u64) -> Result<(), String> {
        let len = (self.bytes.len() / 2) as u64;
        self.at = frame.min(len) as usize * 2;
        Ok(())
    }
}

/// A decoder over the clip's bytes; it stays on the thread that opened it.
pub fn open(clip: &Clip) -> Result<Box<dyn Decoder>, String> {
    if clip.pcm {
        return Ok(Box::new(Pcm {
            bytes: clip.bytes.clone(),
            at: 0,
        }));
    }
    platform_adapter::audio::open(clip.bytes.clone())
}

/// One pass over the clip for its exact length and waveform.
pub fn measure(clip: &Clip) -> Result<Measured, String> {
    let mut decoder = open(clip)?;
    let mut meter = dsp::Meter::new(decoder.channels());
    let mut block = Vec::new();
    loop {
        decoder.read(&mut block)?;
        if block.is_empty() {
            break;
        }
        meter.push(&block);
    }
    Ok(Measured {
        seconds: meter.frames() as f32 / decoder.rate().max(1) as f32,
        peaks: meter.peaks(dsp::BARS),
    })
}

pub struct Block {
    rate: u32,
    channels: usize,
    /// Interleaved.
    samples: Vec<i16>,
}

fn decode_into(clip: &Clip, from_ms: usize, to: &SyncSender<Block>) -> Result<(), String> {
    let mut decoder = open(clip)?;
    let (rate, channels) = (decoder.rate(), decoder.channels().max(1));
    if from_ms > 0 {
        decoder.seek(from_ms as u64 * u64::from(rate) / 1000)?;
    }
    loop {
        let mut samples = Vec::new();
        decoder.read(&mut samples)?;
        let block = Block {
            rate,
            channels,
            samples,
        };
        // A failed send means the player is gone.
        if block.samples.is_empty() || to.send(block).is_err() {
            return Ok(());
        }
    }
}

/// Decodes from `from_ms` on a worker that waits whenever `AHEAD` blocks are unplayed and ends when the receiver drops.
pub fn spawn(clip: Clip, from_ms: usize) -> Receiver<Block> {
    let (send, receive) = sync_channel(AHEAD);
    std::thread::spawn(move || {
        if let Err(e) = decode_into(&clip, from_ms, &send) {
            log::error!("audio playback: {e}");
        }
    });
    receive
}

/// Resamples the decoded blocks to a device rate one stereo output frame at a time.
pub struct Player {
    blocks: Receiver<Block>,
    block: Block,
    /// Next sample of `block`.
    next: usize,
    /// The frames either side of the playhead, and how far it is from the first to the second.
    pair: [[f32; 2]; 2],
    primed: u8,
    frac: f64,
    consumed: u64,
    out_rate: f64,
    from_ms: usize,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
}

impl Player {
    /// Plays `clip` from the millisecond in `pos`, keeping `pos` current and setting `done` at the end.
    pub fn new(
        clip: Clip,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
        out_rate: f64,
    ) -> Self {
        let from_ms = pos.load(Relaxed);
        Self {
            blocks: spawn(clip, from_ms),
            block: Block {
                rate: 0,
                channels: 1,
                samples: Vec::new(),
            },
            next: 0,
            pair: [[0.0; 2]; 2],
            primed: 0,
            frac: 0.0,
            consumed: 0,
            out_rate,
            from_ms,
            pos,
            done,
        }
    }

    /// The next decoded frame, or none while the worker is behind or once the clip is over.
    fn frame(&mut self) -> Option<[f32; 2]> {
        if self.next >= self.block.samples.len() {
            match self.blocks.try_recv() {
                Ok(block) => (self.block, self.next) = (block, 0),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    self.done.store(true, Relaxed);
                    return None;
                }
            }
        }
        let frame = &self.block.samples[self.next..self.next + self.block.channels];
        self.next += self.block.channels;
        let sample = |c: usize| f32::from(frame[c.min(frame.len() - 1)]) / 32768.0;
        Some([sample(0), sample(1)])
    }

    /// Silence until the first block arrives and after the last frame.
    pub fn next(&mut self) -> [f32; 2] {
        while self.primed < 2 || self.frac >= 1.0 {
            let Some(frame) = self.frame() else {
                return [0.0; 2];
            };
            self.pair = [self.pair[1], frame];
            if self.primed < 2 {
                self.primed += 1;
            } else {
                self.frac -= 1.0;
                self.consumed += 1;
            }
        }
        let [a, b] = self.pair;
        let t = self.frac as f32;
        self.frac += f64::from(self.block.rate) / self.out_rate;
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }

    pub fn store(&self) {
        if self.block.rate > 0 {
            let played = self.consumed * 1000 / u64::from(self.block.rate);
            self.pos.store(self.from_ms + played as usize, Relaxed);
        }
    }
}
