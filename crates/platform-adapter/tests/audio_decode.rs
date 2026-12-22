#![cfg(target_os = "macos")]

use platform_adapter::audio::decode;

/// Upward zero crossings per second of the first channel.
fn pitch(d: &platform_adapter::audio::Decoded) -> f64 {
    let left: Vec<i16> = d.samples.iter().step_by(d.channels).copied().collect();
    let ups = left.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
    ups as f64 * f64::from(d.rate) / left.len() as f64
}

#[test]
fn compressed_imports_and_webm_recordings_decode_to_the_same_tone() {
    for (name, bytes, rate, channels) in [
        ("webm", &include_bytes!("fixtures/tone.webm")[..], 48_000, 1),
        ("mp3", include_bytes!("fixtures/tone.mp3"), 44_100, 2),
        ("m4a", include_bytes!("fixtures/tone.m4a"), 44_100, 1),
    ] {
        let d = decode(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((d.rate, d.channels), (rate, channels), "{name}");
        let seconds = d.samples.len() as f64 / d.channels as f64 / f64::from(d.rate);
        assert!((0.28..0.4).contains(&seconds), "{name}: {seconds}");
        assert!((420.0..460.0).contains(&pitch(&d)), "{name}: {}", pitch(&d));
    }
}

#[test]
fn damaged_input_is_an_error_not_a_crash() {
    assert!(decode(b"not audio at all").is_err());
    let webm = include_bytes!("fixtures/tone.webm");
    assert!(decode(&webm[..40]).is_err());
    // A recording cut off mid-cluster keeps what was written.
    assert!(
        !decode(&webm[..webm.len() - 100])
            .unwrap()
            .samples
            .is_empty()
    );
}
