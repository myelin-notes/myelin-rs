//! Playback, measuring and transcription input straight from stored bytes, without a sound device.
#![cfg(not(target_family = "wasm"))]

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use editor::blocks::audio::{Clip, dsp, stream, stream::Player, transcribe::speech};

const RATE: f64 = 16_000.0;

/// A recording whose sample `i` is `base + i`, so what is heard names where it came from.
fn ramp(base: i16, frames: usize) -> (Clip, Vec<i16>) {
    let pcm: Vec<i16> = (0..frames).map(|i| base + (i % 20_000) as i16).collect();
    let clip = Clip {
        bytes: dsp::encode(&pcm).into(),
        pcm: true,
    };
    (clip, pcm)
}

struct Playing {
    player: Player,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
}

fn play(clip: Clip, from_ms: usize, rate: f64) -> Playing {
    let (pos, done) = (
        Arc::new(AtomicUsize::new(from_ms)),
        Arc::new(AtomicBool::new(false)),
    );
    let player = Player::new(clip, pos.clone(), done.clone(), rate);
    Playing { player, pos, done }
}

impl Playing {
    /// Up to `n` frames as the device would hear them, waiting out the worker's silences.
    fn hear(&mut self, n: usize) -> Vec<i16> {
        let started = Instant::now();
        let mut out = Vec::new();
        while out.len() < n && !self.done.load(Relaxed) {
            let [left, _] = self.player.next();
            if left == 0.0 {
                assert!(started.elapsed() < Duration::from_secs(20), "no audio");
                std::thread::yield_now();
            } else {
                out.push((left * 32768.0) as i16);
            }
        }
        self.player.store();
        out
    }
}

#[test]
fn a_recording_plays_every_frame_and_then_ends() {
    let (clip, pcm) = ramp(1, 40_000);
    let mut p = play(clip, 0, RATE);
    // The last frame has nothing to interpolate towards.
    assert_eq!(p.hear(usize::MAX), pcm[..pcm.len() - 1]);
    assert!(p.done.load(Relaxed));
    assert_eq!(p.pos.load(Relaxed), 2499);
}

#[test]
fn playback_resumes_and_seeks_where_told() {
    let (clip, pcm) = ramp(1, 48_000);
    let mut first = play(clip.clone(), 0, RATE);
    assert_eq!(first.hear(16_000), pcm[..16_000]);
    let paused = first.pos.load(Relaxed);
    assert!(paused.abs_diff(1000) <= 1, "{paused}");
    drop(first);
    let mut again = play(clip.clone(), paused, RATE);
    assert_eq!(again.hear(3), pcm[paused * 16..][..3]);
    // Seeking while another stream is still running.
    let mut jumped = play(clip.clone(), 2500, RATE);
    assert_eq!(jumped.hear(3), pcm[40_000..][..3]);
    assert_eq!(again.hear(3), pcm[paused * 16 + 3..][..3]);
    let mut past = play(clip, 60_000, RATE);
    assert!(past.hear(1).is_empty() && past.done.load(Relaxed));
}

#[test]
fn two_clips_play_at_once() {
    let (a, b) = (ramp(1, 70_000), ramp(10_000, 70_000));
    let (mut x, mut y) = (play(a.0, 0, RATE), play(b.0, 0, RATE));
    for at in (0..60_000).step_by(3000) {
        assert_eq!(x.hear(3000), a.1[at..at + 3000]);
        assert_eq!(y.hear(3000), b.1[at..at + 3000]);
    }
}

#[test]
fn the_worker_decodes_only_a_little_ahead() {
    let (clip, _) = ramp(1, 16_000 * 600);
    let bytes = clip.bytes.clone();
    let blocks = stream::spawn(clip, 0);
    std::thread::sleep(Duration::from_millis(300));
    // Ten minutes would have been decoded by now were nothing holding the worker back.
    assert!(Arc::strong_count(&bytes) > 1, "it waits for the player");
    drop(blocks);
    let started = Instant::now();
    while Arc::strong_count(&bytes) > 1 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the worker stays"
        );
        std::thread::yield_now();
    }
}

#[test]
fn a_recording_is_measured_and_heard_in_blocks_as_it_would_be_whole() {
    let (clip, pcm) = ramp(-9000, 30_011);
    let measured = stream::measure(&clip).unwrap();
    assert_eq!(measured.seconds, 30_011.0 / 16_000.0);
    let whole = dsp::peaks(&pcm, dsp::BARS);
    for (got, want) in measured.peaks.iter().zip(&whole) {
        // Slices are at most a sixth of a bar wide, so a bar borrows little from its neighbours.
        assert!((got - want).abs() < 0.02, "{got} {want}");
    }
    let mut heard = Vec::new();
    speech(&clip, &AtomicBool::new(false), |s| {
        heard.extend_from_slice(s);
        Ok(())
    })
    .unwrap();
    let want: Vec<f32> = pcm.iter().map(|s| f32::from(*s) / 32768.0).collect();
    assert_eq!(heard, want);
    speech(&clip, &AtomicBool::new(true), |_| panic!("cancelled")).unwrap();
}

#[test]
fn a_spike_keeps_its_bar_however_long_the_clip() {
    let mut meter = dsp::Meter::new(2);
    let mut block = vec![100i16; 2 * 4096];
    for i in 0..1000 {
        block[0] = if i == 750 { i16::MIN } else { 100 };
        meter.push(&block);
    }
    assert_eq!(meter.frames(), 4_096_000);
    let peaks = meter.peaks(dsp::BARS);
    let loud: Vec<usize> = (0..dsp::BARS).filter(|&i| peaks[i] > 0.5).collect();
    assert_eq!(loud, [60]);
}

#[cfg(target_os = "macos")]
mod imported {
    use super::*;

    const CHIRP: &[u8] = include_bytes!("../../platform-adapter/tests/fixtures/chirp.mp3");

    fn import(bytes: &[u8]) -> Clip {
        Clip {
            bytes: bytes.into(),
            pcm: false,
        }
    }

    #[test]
    fn a_compressed_clip_plays_to_its_exact_end() {
        let measured = stream::measure(&import(CHIRP)).unwrap();
        // Four seconds plus the encoder's padding: 155 whole MP3 frames.
        assert_eq!(measured.seconds, 155.0 * 1152.0 / 44_100.0);
        let mut p = play(import(CHIRP), 3000, 44_100.0);
        while !p.done.load(Relaxed) {
            p.player.next();
        }
        p.player.store();
        let at = p.pos.load(Relaxed);
        assert!(at.abs_diff(4048) <= 1, "{at}");
    }

    #[test]
    fn a_damaged_file_ends_playback_instead_of_hanging() {
        let mut torn = CHIRP.to_vec();
        torn[CHIRP.len() / 2..].fill(0x5a);
        for bytes in [&torn[..], b"not audio at all"] {
            let mut p = play(import(bytes), 0, 44_100.0);
            let started = Instant::now();
            while !p.done.load(Relaxed) {
                p.player.next();
                assert!(started.elapsed() < Duration::from_secs(20));
            }
        }
    }
}
