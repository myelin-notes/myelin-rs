use editor::blocks::audio::dsp::{decode, downsample, duration, encode, format_time, peaks};

#[test]
fn downsample_averages_channels_and_changes_rate() {
    // 48 kHz stereo, left = 1.0, right = 0.0: three frames collapse to one 16 kHz sample of 0.5.
    let stereo: Vec<f32> = (0..96).flat_map(|_| [1.0, 0.0]).collect();
    let out = downsample(&stereo, 2, 48_000);
    assert_eq!(out.len(), 32);
    assert!(out.iter().all(|s| (i32::from(*s) - 16383).abs() <= 1));
}

#[test]
fn downsample_of_a_slow_source_repeats_samples() {
    let out = downsample(&[0.5; 80], 1, 8_000);
    assert_eq!(out.len(), 160);
}

#[test]
fn peaks_are_relative_to_the_loudest_slice() {
    let mut pcm = vec![0i16; 8];
    pcm[1] = -200;
    pcm[6] = 400;
    assert_eq!(peaks(&pcm, 2), vec![0.5, 1.0]);
    assert_eq!(peaks(&[], 3), vec![0.0; 3]);
}

#[test]
fn pcm_round_trips_and_times_format() {
    let pcm = [0, 1, -1, i16::MAX, i16::MIN];
    assert_eq!(decode(&encode(&pcm)), pcm);
    assert_eq!(duration(&vec![0; 64_000]), 2.0);
    assert_eq!(format_time(0.0), "0:00");
    assert_eq!(format_time(75.9), "1:15");
}
