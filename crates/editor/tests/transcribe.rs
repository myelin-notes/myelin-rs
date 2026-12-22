#![cfg(not(target_family = "wasm"))]

use std::time::{Duration, Instant};

use editor::blocks::audio::transcribe::{Job, Windower};
use myelin_core::block::Segment;

const RATE: usize = 16_000;

fn seg(start: f32, end: f32, text: &str) -> Segment {
    Segment {
        start,
        end,
        text: text.into(),
    }
}

fn secs(n: usize) -> Vec<f32> {
    vec![0.0; n * RATE]
}

#[test]
fn emits_all_but_last_advances_by_last_emitted_end_and_accumulates_offsets() {
    let mut windows = Vec::new();
    let mut call = 0;
    let mut w = Windower::new(|s: &[f32]| {
        windows.push(s.len());
        call += 1;
        Ok(match call {
            1 => vec![seg(0.0, 2.0, " a "), seg(2.0, 4.0, "b"), seg(4.0, 5.0, "c")],
            2 => vec![seg(0.5, 1.0, "d"), seg(1.0, 6.0, "e")],
            _ => vec![seg(0.0, 1.0, "e"), seg(1.0, 2.0, "  "), seg(2.0, 3.0, "f")],
        })
    });
    w.push(&secs(5)).unwrap();
    // 1 s remains after the advance to 4 s, so the next pass waits for 5 s more.
    w.push(&secs(4)).unwrap();
    w.push(&secs(1)).unwrap();
    let out = w.finish().unwrap();
    assert_eq!(windows, [5 * RATE, 6 * RATE, 5 * RATE]);
    let got: Vec<_> = out
        .iter()
        .map(|s| (s.start, s.end, s.text.as_str()))
        .collect();
    // Pass 2 advanced to the end of "d" (5 s in all), so pass 3 is offset by 5 s; blanks drop and text is trimmed.
    assert_eq!(
        got,
        [
            (0.0, 2.0, "a"),
            (2.0, 4.0, "b"),
            (4.5, 5.0, "d"),
            (5.0, 6.0, "e"),
            (7.0, 8.0, "f")
        ]
    );
}

#[test]
fn finish_flushes_everything_even_a_single_short_segment() {
    let mut w =
        Windower::new(|s: &[f32]| Ok(vec![seg(0.0, s.len() as f32 / RATE as f32, " hi ")]));
    w.push(&secs(1)).unwrap();
    assert_eq!(w.finish().unwrap(), [seg(0.0, 1.0, "hi")]);
    assert!(
        Windower::new(|_: &[f32]| Ok(vec![seg(0.0, 1.0, "x")]))
            .finish()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_single_segment_backs_off_until_the_window_cap_forces_it_out() {
    let mut windows = Vec::new();
    let mut w = Windower::new(|s: &[f32]| {
        windows.push(s.len() / RATE);
        Ok(vec![seg(0.0, s.len() as f32 / RATE as f32, "x")])
    });
    for _ in 0..30 {
        w.push(&secs(1)).unwrap();
    }
    // Retries at 5 s, then 10, 20 and the 30 s cap, where the lone segment is emitted.
    assert_eq!(w.finish().unwrap().len(), 1);
    assert_eq!(windows, [5, 10, 20, 30]);
}

#[test]
fn errors_from_inference_surface() {
    let mut w = Windower::new(|_: &[f32]| Err("boom".to_string()));
    assert_eq!(w.push(&secs(5)), Err("boom".into()));
}

fn wav_samples() -> Vec<f32> {
    let b = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/jfk.wav"
    ))
    .unwrap();
    assert_eq!(&b[8..12], b"WAVE");
    assert_eq!(
        (
            u16::from_le_bytes([b[22], b[23]]),
            u32::from_le_bytes(b[24..28].try_into().unwrap()),
            u16::from_le_bytes([b[34], b[35]])
        ),
        (1, 16_000, 16)
    );
    let mut at = 12;
    while &b[at..at + 4] != b"data" {
        at += 8 + u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()) as usize;
    }
    let len = u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()) as usize;
    b[at + 8..at + 8 + len]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
        .collect()
}

#[test]
fn transcribes_speech_with_the_embedded_model() {
    let job = Job::start();
    for chunk in wav_samples().chunks(RATE / 2) {
        job.push(chunk.to_vec());
    }
    job.finish();
    let started = Instant::now();
    let segments = loop {
        if let Some(out) = job.poll() {
            break out.unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(300),
            "transcription timed out"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let text = segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    assert!(text.contains("we choose to go to the moon"), "{text}");
    assert!(
        segments
            .windows(2)
            .all(|w| w[0].end <= w[1].start + 0.05 && w[0].start <= w[1].start),
        "{segments:?}"
    );
    assert!(segments.iter().all(|s| s.start <= s.end));
}

#[test]
fn a_stored_clip_is_taken_a_full_window_at_a_time() {
    let mut windows = Vec::new();
    let mut w = Windower::new(|s: &[f32]| {
        windows.push(s.len());
        // Speech in the first window, silence after it.
        Ok(match windows.len() {
            1 => vec![seg(0.0, 25.0, "a"), seg(25.0, 30.0, "cut")],
            _ => Vec::new(),
        })
    })
    .stored();
    for _ in 0..100 {
        w.push(&secs(1)).unwrap();
    }
    let out = w.finish().unwrap();
    assert_eq!(out.len(), 1);
    // The cut segment's audio is heard again, and silence does not pile up.
    assert_eq!(windows, [30, 30, 30, 15].map(|s| s * RATE));
}
