use myelin_core::block::{AUDIO_RATE, Segment};

pub const BARS: usize = 80;

/// Chunk-fed mono 16 kHz converter: averaging channels and box-filtering to the new rate, with output independent of how the input is chunked.
pub struct Downsampler {
    channels: usize,
    ratio: f64,
    partial: Vec<f32>,
    mono: Vec<f32>,
    base: usize,
    next: usize,
}

impl Downsampler {
    pub fn new(channels: usize, in_rate: u32) -> Self {
        Self {
            channels: channels.max(1),
            ratio: f64::from(in_rate) / f64::from(AUDIO_RATE),
            partial: Vec::new(),
            mono: Vec::new(),
            base: 0,
            next: 0,
        }
    }

    /// Feeds interleaved samples and returns the output samples they complete.
    pub fn push(&mut self, input: &[f32]) -> Vec<i16> {
        self.partial.extend_from_slice(input);
        let whole = self.partial.len() / self.channels * self.channels;
        let c = self.channels as f32;
        self.mono.extend(
            self.partial[..whole]
                .chunks_exact(self.channels)
                .map(|f| f.iter().sum::<f32>() / c),
        );
        self.partial.drain(..whole);
        let have = self.base + self.mono.len();
        let mut out = Vec::new();
        loop {
            let start = (self.next as f64 * self.ratio) as usize;
            let end = (((self.next + 1) as f64 * self.ratio) as usize).max(start + 1);
            // A trailing partial window is dropped, as a one-shot conversion would.
            if end > have || ((self.next + 1) as f64 * self.ratio) > have as f64 {
                break;
            }
            let avg = self.mono[start - self.base..end - self.base]
                .iter()
                .sum::<f32>()
                / (end - start) as f32;
            out.push((avg.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16);
            self.next += 1;
        }
        let keep = (self.next as f64 * self.ratio) as usize;
        self.mono.drain(..keep - self.base);
        self.base = keep;
        out
    }
}

pub fn downsample(input: &[f32], channels: usize, in_rate: u32) -> Vec<i16> {
    Downsampler::new(channels, in_rate).push(input)
}

pub fn encode(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

pub fn decode(bytes: &[u8]) -> Vec<i16> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes(*b))
        .collect()
}

/// Peak magnitude of each of `bars` equal slices, scaled so the loudest is 1: raw mic levels without gain control are too quiet to show.
pub fn peaks(pcm: &[i16], bars: usize) -> Vec<f32> {
    let raw: Vec<f32> = (0..bars)
        .map(|i| {
            pcm[i * pcm.len() / bars..(i + 1) * pcm.len() / bars]
                .iter()
                .map(|s| f32::from(s.unsigned_abs()))
                .fold(0.0, f32::max)
        })
        .collect();
    let top = raw.iter().copied().fold(0.0, f32::max);
    raw.iter()
        .map(|p| if top > 0.0 { p / top } else { 0.0 })
        .collect()
}

/// Finest slices kept while measuring, many per waveform bar.
const SLICES: usize = 4096;

/// `peaks` of audio fed block by block, in memory that does not grow with its length.
pub struct Meter {
    channels: usize,
    slices: Vec<i16>,
    /// Frames each slice covers; doubles whenever the slices are full.
    width: u64,
    frames: u64,
}

impl Meter {
    pub fn new(channels: usize) -> Self {
        Self {
            channels: channels.max(1),
            slices: Vec::new(),
            width: 1,
            frames: 0,
        }
    }

    pub fn push(&mut self, interleaved: &[i16]) {
        for frame in interleaved.chunks_exact(self.channels) {
            let loud = frame.iter().fold(0, |m, s| m.max(s.saturating_abs()));
            let at = (self.frames / self.width) as usize;
            if at < self.slices.len() {
                self.slices[at] = self.slices[at].max(loud);
            } else if at < SLICES {
                self.slices.push(loud);
            } else {
                self.slices = self.slices.chunks(2).map(|p| p[0].max(p[1])).collect();
                self.width *= 2;
                self.slices.push(loud);
            }
            self.frames += 1;
        }
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn peaks(&self, bars: usize) -> Vec<f32> {
        peaks(&self.slices, bars)
    }
}

/// Seconds of audio in a stored blob.
pub fn duration(bytes: &[u8]) -> f32 {
    (bytes.len() / 2) as f32 / AUDIO_RATE as f32
}

pub fn format_time(secs: f32) -> String {
    let s = secs.max(0.0) as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Index of the segment covering `secs`; segments are in playback order.
pub fn active_segment(segments: &[Segment], secs: f32) -> Option<usize> {
    let i = segments.iter().rposition(|s| secs >= s.start)?;
    (secs < segments[i].end).then_some(i)
}
