use myelin_core::block::AUDIO_RATE;

pub const BARS: usize = 80;

/// Mono 16 kHz PCM from interleaved samples, averaging channels and box-filtering to the new rate.
pub fn downsample(input: &[f32], channels: usize, in_rate: u32) -> Vec<i16> {
    let channels = channels.max(1);
    let frames = input.len() / channels;
    let ratio = f64::from(in_rate) / f64::from(AUDIO_RATE);
    let n = (frames as f64 / ratio) as usize;
    let mono = |f: usize| input[f * channels..(f + 1) * channels].iter().sum::<f32>() / channels as f32;
    (0..n)
        .map(|i| {
            let start = (i as f64 * ratio) as usize;
            let end = (((i + 1) as f64 * ratio) as usize).clamp(start + 1, frames);
            let avg = (start..end).map(mono).sum::<f32>() / (end - start) as f32;
            (avg.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
        })
        .collect()
}

pub fn encode(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

pub fn decode(bytes: &[u8]) -> Vec<i16> {
    bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect()
}

/// Peak magnitude of each of `bars` equal slices, scaled so the loudest is 1: raw mic levels without gain control are too quiet to show.
pub fn peaks(pcm: &[i16], bars: usize) -> Vec<f32> {
    let raw: Vec<f32> = (0..bars).map(|i| pcm[i * pcm.len() / bars..(i + 1) * pcm.len() / bars].iter().map(|s| f32::from(s.unsigned_abs())).fold(0.0, f32::max)).collect();
    let top = raw.iter().copied().fold(0.0, f32::max);
    raw.iter().map(|p| if top > 0.0 { p / top } else { 0.0 }).collect()
}

/// Seconds of audio in a stored blob.
pub fn duration(bytes: &[u8]) -> f32 {
    (bytes.len() / 2) as f32 / AUDIO_RATE as f32
}

pub fn format_time(secs: f32) -> String {
    let s = secs.max(0.0) as u32;
    format!("{}:{:02}", s / 60, s % 60)
}
