use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize},
};

use super::{
    device::{Device, Input, Player},
    transcribe,
};
use cpal::{
    FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

fn failed(e: impl std::fmt::Display) {
    log::error!("audio stream: {e}");
}

fn record<T: SizedSample>(
    dev: &cpal::Device,
    cfg: &StreamConfig,
    buf: Arc<Mutex<Vec<f32>>>,
) -> Result<Stream, cpal::BuildStreamError>
where
    f32: FromSample<T>,
{
    dev.build_input_stream(
        cfg,
        move |data: &[T], _| {
            if let Ok(mut b) = buf.lock() {
                b.extend(data.iter().map(|s| f32::from_sample(*s)));
            }
        },
        failed,
        None,
    )
}

fn input(buf: Arc<Mutex<Vec<f32>>>) -> Result<Input<Stream>, String> {
    let dev = cpal::default_host()
        .default_input_device()
        .ok_or("no input device")?;
    let supported = dev.default_input_config().map_err(|e| e.to_string())?;
    let cfg = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => record::<f32>(&dev, &cfg, buf),
        SampleFormat::I16 => record::<i16>(&dev, &cfg, buf),
        SampleFormat::U16 => record::<u16>(&dev, &cfg, buf),
        f => return Err(format!("unsupported sample format {f:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Input {
        stream,
        rate: cfg.sample_rate.0,
        channels: usize::from(cfg.channels),
    })
}

fn play<T: SizedSample + FromSample<f32>>(
    dev: &cpal::Device,
    cfg: &StreamConfig,
    pcm: Arc<[i16]>,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
) -> Result<Stream, cpal::BuildStreamError> {
    let channels = usize::from(cfg.channels).max(1);
    let mut player = Player::new(pcm, pos, done, f64::from(cfg.sample_rate.0));
    dev.build_output_stream(
        cfg,
        move |out: &mut [T], _| {
            for frame in out.chunks_mut(channels) {
                frame.fill(T::from_sample(player.next()));
            }
            player.store();
        },
        failed,
        None,
    )
}

fn output(
    pcm: Arc<[i16]>,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
) -> Result<Stream, String> {
    let dev = cpal::default_host()
        .default_output_device()
        .ok_or("no output device")?;
    let supported = dev.default_output_config().map_err(|e| e.to_string())?;
    let cfg = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => play::<f32>(&dev, &cfg, pcm, pos, done),
        SampleFormat::I16 => play::<i16>(&dev, &cfg, pcm, pos, done),
        SampleFormat::U16 => play::<u16>(&dev, &cfg, pcm, pos, done),
        f => return Err(format!("unsupported sample format {f:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

#[derive(Default)]
pub struct Cpal;

impl Device for Cpal {
    type Stream = Stream;
    type Job = transcribe::Job;
    const TRANSCRIBES: bool = true;

    fn input(
        &self,
        buf: Arc<Mutex<Vec<f32>>>,
        _: Arc<AtomicBool>,
    ) -> Result<Input<Stream>, String> {
        input(buf)
    }
    fn output(
        &self,
        pcm: Arc<[i16]>,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    ) -> Result<Stream, String> {
        output(pcm, pos, done)
    }
    fn job(&self) -> transcribe::Job {
        transcribe::Job::start()
    }
}

impl super::device::Job for transcribe::Job {
    fn push(&self, samples: Vec<f32>) {
        self.push(samples);
    }
    fn finish(&self) {
        self.finish();
    }
    fn poll(&self) -> Option<Result<Vec<myelin_core::block::Segment>, String>> {
        self.poll()
    }
}
