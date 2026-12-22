#![cfg(target_os = "macos")]

use std::sync::Arc;

use platform_adapter::audio::{Decoder, open};

const WEBM: &[u8] = include_bytes!("fixtures/tone.webm");
/// Four seconds of a rising tone, so every position sounds different.
const CHIRPS: [(&str, &[u8]); 3] = [
    ("webm", include_bytes!("fixtures/chirp.webm")),
    ("mp3", include_bytes!("fixtures/chirp.mp3")),
    ("m4a", include_bytes!("fixtures/chirp.m4a")),
];

fn rest(d: &mut dyn Decoder) -> Result<Vec<i16>, String> {
    let (mut all, mut block) = (Vec::new(), Vec::new());
    loop {
        d.read(&mut block)?;
        if block.is_empty() {
            return Ok(all);
        }
        assert!(block.len() <= 8192 * d.channels(), "a block is bounded");
        all.extend_from_slice(&block);
    }
}

fn decode(bytes: &[u8]) -> Result<(Vec<i16>, u32, usize), String> {
    let mut d = open(Arc::from(bytes))?;
    Ok((rest(&mut *d)?, d.rate(), d.channels()))
}

/// Upward zero crossings per second of the first channel.
fn pitch(samples: &[i16], rate: u32, channels: usize) -> f64 {
    let left: Vec<i16> = samples.iter().step_by(channels).copied().collect();
    let ups = left.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
    ups as f64 * f64::from(rate) / left.len() as f64
}

#[test]
fn compressed_imports_and_webm_recordings_decode_to_the_same_tone() {
    for (name, bytes, rate, channels) in [
        ("webm", WEBM, 48_000, 1),
        ("mp3", &include_bytes!("fixtures/tone.mp3")[..], 44_100, 2),
        ("m4a", include_bytes!("fixtures/tone.m4a"), 44_100, 1),
    ] {
        let (samples, got_rate, got_channels) =
            decode(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((got_rate, got_channels), (rate, channels), "{name}");
        let seconds = samples.len() as f64 / channels as f64 / f64::from(rate);
        assert!((0.28..0.4).contains(&seconds), "{name}: {seconds}");
        let pitch = pitch(&samples, rate, channels);
        assert!((420.0..460.0).contains(&pitch), "{name}: {pitch}");
    }
}

#[test]
fn a_seek_reads_what_decoding_from_the_start_would() {
    for (name, bytes) in CHIRPS {
        let mut d = open(Arc::from(bytes)).unwrap();
        let (rate, channels) = (u64::from(d.rate()), d.channels());
        let whole = rest(&mut *d).unwrap();
        let frames = (whole.len() / channels) as u64;
        assert!(frames.abs_diff(4 * rate) < rate / 10, "{name}: {frames}");
        // Forwards, backwards, to the start, and after the end had been reached.
        for at in [rate * 3, rate / 2 + 7, 0, frames - 100, rate * 2 + 1] {
            d.seek(at).unwrap();
            let got = rest(&mut *d).unwrap();
            let want = &whole[at as usize * channels..];
            assert_eq!(got.len(), want.len(), "{name} at {at}");
            let worst = got.iter().zip(want).map(|(a, b)| a.abs_diff(*b)).max();
            // Lossy codecs restarted mid-stream only approach the original state.
            assert!(worst.unwrap_or(0) < 400, "{name} at {at}: {worst:?}");
        }
        d.seek(frames + rate).unwrap();
        assert!(rest(&mut *d).unwrap().is_empty(), "{name}: past the end");
    }
}

#[test]
fn damaged_input_is_an_error_not_a_crash() {
    assert!(decode(b"not audio at all").is_err());
    assert!(decode(&WEBM[..40]).is_err());
    // A recording cut off mid-cluster keeps what was written.
    assert!(!decode(&WEBM[..WEBM.len() - 100]).unwrap().0.is_empty());
    for (name, bytes) in CHIRPS {
        let whole = decode(bytes).unwrap().0.len();
        let mut torn = bytes.to_vec();
        torn[bytes.len() / 2..bytes.len() / 2 + 600].fill(0x5a);
        // Whatever the codec makes of the damage, it stops and stays in bounds.
        if let Ok((samples, ..)) = decode(&torn) {
            assert!(samples.len() <= whole + whole / 4, "{name}");
        }
    }
}
