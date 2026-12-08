use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use myelin_core::{
    block::{AUDIO_RATE, Blobs, BlockId, BlockKind},
    doc::Document,
};
use web_time::Instant;

use super::dsp;

/// Clips shorter than this are an accidental double click, not a recording.
const MIN_SAMPLES: usize = AUDIO_RATE as usize / 2;

#[cfg(target_family = "wasm")]
mod device {
    use std::{
        cell::RefCell,
        rc::Rc,
        sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed}},
    };

    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use web_sys::{AudioContext, AudioProcessingEvent, MediaStream, MediaStreamAudioSourceNode, ScriptProcessorNode};

    use super::Player;

    const BUFFER: u32 = 4096;

    struct Live {
        media: Option<MediaStream>,
        source: Option<MediaStreamAudioSourceNode>,
        node: ScriptProcessorNode,
        _on_audio: Closure<dyn FnMut(AudioProcessingEvent)>,
    }

    impl Live {
        fn stop(self) {
            if let Some(m) = &self.media {
                m.get_tracks().iter().for_each(|t| t.unchecked_into::<web_sys::MediaStreamTrack>().stop());
            }
            self.node.set_onaudioprocess(None);
            let _ = self.node.disconnect();
            if let Some(s) = &self.source {
                let _ = s.disconnect();
            }
        }
    }

    pub struct Stream {
        ctx: AudioContext,
        live: Rc<RefCell<Option<Live>>>,
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            if let Some(l) = self.live.borrow_mut().take() {
                l.stop();
            }
            let _ = self.ctx.close();
        }
    }

    pub struct Input {
        pub stream: Stream,
        pub rate: u32,
        pub channels: usize,
    }

    fn err(e: JsValue) -> String {
        format!("{e:?}")
    }

    // Safari starts a context suspended unless it's made in the gesture itself, and gpui may dispatch the click later.
    fn context() -> Result<AudioContext, String> {
        let ctx = AudioContext::new().map_err(err)?;
        let _ = ctx.resume();
        Ok(ctx)
    }

    // ponytail: ScriptProcessorNode is deprecated but works everywhere without a separate module; move to an AudioWorklet.
    fn node(ctx: &AudioContext, inputs: u32) -> Result<ScriptProcessorNode, String> {
        ctx.create_script_processor_with_buffer_size_and_number_of_input_channels_and_number_of_output_channels(BUFFER, inputs, 1).map_err(err)
    }

    // The context is made here, inside the click, to satisfy the user-gesture rule; the mic arrives later, and a refusal sets `failed`.
    pub fn input(buf: Arc<Mutex<Vec<f32>>>, failed: Arc<AtomicBool>) -> Result<Input, String> {
        let ctx = context()?;
        let rate = ctx.sample_rate() as u32;
        let live: Rc<RefCell<Option<Live>>> = Rc::default();
        let weak = Rc::downgrade(&live);
        let devices = web_sys::window().ok_or("no window")?.navigator().media_devices().map_err(err)?;
        let constraints = web_sys::MediaStreamConstraints::new();
        constraints.set_audio(&JsValue::TRUE);
        let request = devices.get_user_media_with_constraints(&constraints).map_err(err)?;
        let ctx2 = ctx.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let opened = async {
                let media: MediaStream = wasm_bindgen_futures::JsFuture::from(request).await.map_err(err)?.unchecked_into();
                let source = ctx2.create_media_stream_source(&media).map_err(err)?;
                let node = node(&ctx2, 1)?;
                let on_audio = Closure::<dyn FnMut(AudioProcessingEvent)>::new(move |e: AudioProcessingEvent| {
                    if let (Ok(input), Ok(mut b)) = (e.input_buffer(), buf.lock())
                        && let Ok(ch) = input.get_channel_data(0)
                    {
                        b.extend(ch);
                    }
                });
                node.set_onaudioprocess(Some(on_audio.as_ref().unchecked_ref()));
                source.connect_with_audio_node(&node).map_err(err)?;
                node.connect_with_audio_node(&ctx2.destination()).map_err(err)?;
                Ok::<_, String>(Live { media: Some(media), source: Some(source), node, _on_audio: on_audio })
            }
            .await;
            match (opened, weak.upgrade()) {
                (Ok(l), Some(slot)) => *slot.borrow_mut() = Some(l),
                (Ok(l), None) => l.stop(),
                (Err(e), _) => {
                    log::error!("microphone: {e}");
                    failed.store(true, Relaxed);
                }
            }
        });
        Ok(Input { stream: Stream { ctx, live }, rate, channels: 1 })
    }

    pub fn output(pcm: Arc<[i16]>, pos: Arc<AtomicUsize>, done: Arc<AtomicBool>) -> Result<Stream, String> {
        let ctx = context()?;
        let node = node(&ctx, 0)?;
        let mut player = Player::new(pcm, pos, done, ctx.sample_rate().into());
        let on_audio = Closure::<dyn FnMut(AudioProcessingEvent)>::new(move |e: AudioProcessingEvent| {
            let Ok(out) = e.output_buffer() else { return };
            let mut data = vec![0.0; out.length() as usize];
            data.iter_mut().for_each(|s| *s = player.next());
            player.store();
            let _ = out.copy_to_channel(&data, 0);
        });
        node.set_onaudioprocess(Some(on_audio.as_ref().unchecked_ref()));
        node.connect_with_audio_node(&ctx.destination()).map_err(err)?;
        let live = Live { media: None, source: None, node, _on_audio: on_audio };
        Ok(Stream { ctx, live: Rc::new(RefCell::new(Some(live))) })
    }
}

#[cfg(not(target_family = "wasm"))]
mod device {
    use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize}};

    use cpal::{
        FromSample, Sample, SampleFormat, SizedSample, StreamConfig,
        traits::{DeviceTrait, HostTrait, StreamTrait},
    };
    use super::Player;

    pub use cpal::Stream;

    pub struct Input {
        pub stream: Stream,
        pub rate: u32,
        pub channels: usize,
    }

    fn failed(e: impl std::fmt::Display) {
        log::error!("audio stream: {e}");
    }

    fn record<T: SizedSample>(dev: &cpal::Device, cfg: &StreamConfig, buf: Arc<Mutex<Vec<f32>>>) -> Result<Stream, cpal::BuildStreamError>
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

    pub fn input(buf: Arc<Mutex<Vec<f32>>>, _: Arc<AtomicBool>) -> Result<Input, String> {
        let dev = cpal::default_host().default_input_device().ok_or("no input device")?;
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
        Ok(Input { stream, rate: cfg.sample_rate.0, channels: usize::from(cfg.channels) })
    }

    fn play<T: SizedSample + FromSample<f32>>(dev: &cpal::Device, cfg: &StreamConfig, pcm: Arc<[i16]>, pos: Arc<AtomicUsize>, done: Arc<AtomicBool>) -> Result<Stream, cpal::BuildStreamError> {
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

    pub fn output(pcm: Arc<[i16]>, pos: Arc<AtomicUsize>, done: Arc<AtomicBool>) -> Result<Stream, String> {
        let dev = cpal::default_host().default_output_device().ok_or("no output device")?;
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
}

/// Resamples stored 16 kHz PCM to a device rate one output frame at a time.
struct Player {
    pcm: Arc<[i16]>,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    at: f64,
    step: f64,
}

impl Player {
    fn new(pcm: Arc<[i16]>, pos: Arc<AtomicUsize>, done: Arc<AtomicBool>, rate: f64) -> Self {
        Self { at: pos.load(Relaxed) as f64, step: f64::from(AUDIO_RATE) / rate, pcm, pos, done }
    }

    fn next(&mut self) -> f32 {
        let i = self.at as usize;
        let v = match (self.pcm.get(i), self.pcm.get(i + 1)) {
            (Some(&a), Some(&b)) => (f32::from(a) + (f32::from(b) - f32::from(a)) * (self.at - i as f64) as f32) / 32768.0,
            _ => {
                self.done.store(true, Relaxed);
                0.0
            }
        };
        self.at += self.step;
        v
    }

    fn store(&self) {
        self.pos.store((self.at as usize).min(self.pcm.len()), Relaxed);
    }
}

// Streams are !Send on some platforms, so this stays on the main thread; callbacks touch only the Arcs.
struct Recording {
    id: BlockId,
    stream: device::Stream,
    buf: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    channels: usize,
    started: Instant,
    failed: Arc<AtomicBool>,
}

struct Playback {
    id: BlockId,
    /// `None` while paused; the position is kept.
    stream: Option<device::Stream>,
    pcm: Arc<[i16]>,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Record,
    Stop,
    Retry,
    Play,
    Pause,
}

pub enum Status {
    Tap,
    Waiting,
    Error,
    Time(String),
}

pub enum Bars {
    Flat,
    Recording,
    Peaks { progress: f32 },
}

pub struct Face {
    pub button: Option<Button>,
    pub status: Status,
    pub bars: Bars,
}

#[derive(Default)]
pub struct AudioIo {
    rec: Option<Recording>,
    play: Option<Playback>,
    failed: HashSet<BlockId>,
}

impl AudioIo {
    pub fn animating(&self) -> bool {
        self.rec.is_some() || self.play.as_ref().is_some_and(|p| p.stream.is_some())
    }

    /// Drops streams whose block was deleted or changed, and rewinds a clip that played to its end.
    pub fn sync(&mut self, doc: &Document) {
        let blob_of = |id| match doc.find_block(id) {
            Some((_, e)) => match &e.kind {
                BlockKind::Audio { blob } => Some(blob.clone()),
                _ => None,
            },
            None => None,
        };
        if self.rec.as_ref().is_some_and(|r| blob_of(r.id) != Some(None)) {
            self.rec = None;
        }
        if let Some(r) = self.rec.take_if(|r| r.failed.load(Relaxed)) {
            self.failed.insert(r.id);
        }
        if let Some(p) = &self.play
            && (p.done.load(Relaxed) || blob_of(p.id).is_none_or(|b| b.is_none()))
        {
            self.play = None;
        }
        self.failed.retain(|id| blob_of(*id).is_some());
    }

    /// The button press: record or stop on an empty block, play or pause on a recorded one.
    pub fn toggle(&mut self, doc: &mut Document, id: BlockId) {
        let client = doc.client_id();
        let Some((_, e)) = doc.find_block(id) else { return };
        let BlockKind::Audio { blob } = &e.kind else { return };
        match blob {
            None if self.rec.as_ref().is_some_and(|r| r.id == id) => self.stop_recording(doc),
            None if e.id.client == client => self.start_recording(id),
            None => {}
            Some(blob) if self.rec.is_none() => {
                let blob = blob.clone();
                self.toggle_playback(doc, id, &blob);
            }
            Some(_) => {}
        }
    }

    fn start_recording(&mut self, id: BlockId) {
        self.play = None;
        self.failed.remove(&id);
        let buf = Arc::new(Mutex::new(Vec::new()));
        let failed = Arc::new(AtomicBool::new(false));
        match device::input(buf.clone(), failed.clone()) {
            Ok(i) => self.rec = Some(Recording { id, stream: i.stream, buf, rate: i.rate, channels: i.channels, started: Instant::now(), failed }),
            Err(e) => {
                log::error!("recording failed: {e}");
                self.failed.insert(id);
            }
        }
    }

    fn stop_recording(&mut self, doc: &mut Document) {
        let Some(r) = self.rec.take() else { return };
        drop(r.stream);
        let samples = r.buf.lock().map(|mut b| std::mem::take(&mut *b)).unwrap_or_default();
        let pcm = dsp::downsample(&samples, r.channels, r.rate);
        if pcm.len() < MIN_SAMPLES {
            return;
        }
        let blob = doc.blobs.insert(dsp::encode(&pcm).into());
        doc.set_kind(r.id, BlockKind::Audio { blob: Some(blob) });
    }

    fn toggle_playback(&mut self, doc: &Document, id: BlockId, blob: &str) {
        if let Some(p) = self.play.as_mut().filter(|p| p.id == id) {
            if p.stream.take().is_none() {
                p.stream = device::output(p.pcm.clone(), p.pos.clone(), p.done.clone()).inspect_err(|e| log::error!("playback failed: {e}")).ok();
            }
            return;
        }
        let Some(bytes) = doc.blobs.get(blob) else { return };
        let (pcm, pos, done) = (Arc::from(dsp::decode(&bytes)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
        let stream = device::output(Arc::clone(&pcm), pos.clone(), done.clone()).inspect_err(|e| log::error!("playback failed: {e}")).ok();
        self.play = Some(Playback { id, stream, pcm, pos, done });
    }

    /// What block `id` looks like now: its button, caption and waveform.
    pub fn face(&self, client: u64, id: BlockId, blob: Option<&str>, blobs: &Blobs) -> Face {
        let recording = self.rec.as_ref().filter(|r| r.id == id);
        match (blob, recording) {
            (_, Some(r)) => Face { button: Some(Button::Stop), status: Status::Time(dsp::format_time(r.started.elapsed().as_secs_f32())), bars: Bars::Recording },
            (None, None) if self.failed.contains(&id) => Face { button: Some(Button::Retry), status: Status::Error, bars: Bars::Flat },
            (None, None) if id.client == client => Face { button: Some(Button::Record), status: Status::Tap, bars: Bars::Flat },
            (None, None) => Face { button: None, status: Status::Waiting, bars: Bars::Flat },
            (Some(blob), None) => {
                let total = blobs.get(blob).map_or(0.0, |b| dsp::duration(&b));
                let play = self.play.as_ref().filter(|p| p.id == id);
                let progress = play.map_or(0.0, |p| p.pos.load(Relaxed) as f32 / p.pcm.len().max(1) as f32);
                let button = if play.is_some_and(|p| p.stream.is_some()) { Button::Pause } else { Button::Play };
                Face {
                    button: Some(button),
                    status: Status::Time(format!("{} / {}", dsp::format_time(progress * total), dsp::format_time(total))),
                    bars: Bars::Peaks { progress },
                }
            }
        }
    }
}
