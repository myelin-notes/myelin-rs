use editor::blocks::audio::dsp::{
    Downsampler, active_segment, decode, downsample, duration, encode, format_time, peaks,
};
use myelin_core::block::Segment;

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

fn reference(input: &[f32], channels: usize, in_rate: u32) -> Vec<i16> {
    let frames = input.len() / channels;
    let ratio = f64::from(in_rate) / 16_000.0;
    let mono = |f: usize| {
        input[f * channels..(f + 1) * channels].iter().sum::<f32>() / channels as f32
    };
    (0..(frames as f64 / ratio) as usize)
        .map(|i| {
            let start = (i as f64 * ratio) as usize;
            let end = (((i + 1) as f64 * ratio) as usize).clamp(start + 1, frames);
            let avg = (start..end).map(mono).sum::<f32>() / (end - start) as f32;
            (avg.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16
        })
        .collect()
}

#[test]
fn streaming_downsampler_matches_one_shot_for_any_chunking() {
    let mut seed = 12345u32;
    let mut noise = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1 << 23) as f32 - 1.0
    };
    for (channels, rate) in [
        (1, 16_000),
        (1, 48_000),
        (2, 44_100),
        (2, 48_000),
        (1, 8_000),
        (3, 22_050),
    ] {
        let input: Vec<f32> = (0..channels * 20_011).map(|_| noise()).collect();
        let whole = reference(&input, channels, rate);
        let one = downsample(&input, channels, rate);
        assert_eq!(one.len(), whole.len(), "{channels}ch {rate}Hz length");
        assert_eq!(
            one.iter().zip(&whole).position(|(a, b)| a != b),
            None,
            "{channels}ch {rate}Hz one-shot"
        );
        for chunk in [1, 7, 333, 4096, 100_000] {
            let mut d = Downsampler::new(channels, rate);
            let streamed: Vec<i16> = input.chunks(chunk).flat_map(|c| d.push(c)).collect();
            assert_eq!(
                streamed, whole,
                "{channels}ch {rate}Hz in chunks of {chunk}"
            );
        }
    }
}

#[test]
fn active_segment_is_start_inclusive_end_exclusive() {
    let seg = |start, end| Segment {
        start,
        end,
        text: String::new(),
    };
    let t = [seg(1.0, 2.0), seg(2.0, 3.0), seg(4.0, 5.0)];
    assert_eq!(active_segment(&t, 0.5), None);
    assert_eq!(active_segment(&t, 1.0), Some(0));
    assert_eq!(active_segment(&t, 2.0), Some(1));
    assert_eq!(active_segment(&t, 3.5), None);
    assert_eq!(active_segment(&t, 4.99), Some(2));
    assert_eq!(active_segment(&t, 5.0), None);
    assert_eq!(active_segment(&[], 1.0), None);
}
