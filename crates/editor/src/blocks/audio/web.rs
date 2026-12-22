use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use myelin_core::block::AUDIO_RATE;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{
    AudioContext, AudioProcessingEvent, HtmlAudioElement, MediaStream,
    MediaStreamAudioSourceNode, ScriptProcessorNode,
};

use super::{
    device::{Clip, Device, Input, Job, Measure, Measured},
    dsp,
};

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
            m.get_tracks()
                .iter()
                .for_each(|t| t.unchecked_into::<web_sys::MediaStreamTrack>().stop());
        }
        self.node.set_onaudioprocess(None);
        let _ = self.node.disconnect();
        if let Some(s) = &self.source {
            let _ = s.disconnect();
        }
    }
}

pub struct Capture {
    ctx: AudioContext,
    live: Rc<RefCell<Option<Live>>>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(l) = self.live.borrow_mut().take() {
            l.stop();
        }
        let _ = self.ctx.close();
    }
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
fn node(ctx: &AudioContext, inputs: u32, outputs: u32) -> Result<ScriptProcessorNode, String> {
    ctx.create_script_processor_with_buffer_size_and_number_of_input_channels_and_number_of_output_channels(BUFFER, inputs, outputs).map_err(err)
}

// The context is made here, inside the click, to satisfy the user-gesture rule; the mic arrives later, and a refusal sets `failed`.
fn input(buf: Arc<Mutex<Vec<f32>>>, failed: Arc<AtomicBool>) -> Result<Input<Stream>, String> {
    let ctx = context()?;
    let rate = ctx.sample_rate() as u32;
    let live: Rc<RefCell<Option<Live>>> = Rc::default();
    let weak = Rc::downgrade(&live);
    let devices = web_sys::window()
        .ok_or("no window")?
        .navigator()
        .media_devices()
        .map_err(err)?;
    let constraints = web_sys::MediaStreamConstraints::new();
    constraints.set_audio(&JsValue::TRUE);
    let request = devices
        .get_user_media_with_constraints(&constraints)
        .map_err(err)?;
    let ctx2 = ctx.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let opened = async {
            let media: MediaStream = wasm_bindgen_futures::JsFuture::from(request)
                .await
                .map_err(err)?
                .unchecked_into();
            let source = ctx2.create_media_stream_source(&media).map_err(err)?;
            let node = node(&ctx2, 1, 1)?;
            let on_audio = Closure::<dyn FnMut(AudioProcessingEvent)>::new(
                move |e: AudioProcessingEvent| {
                    if let (Ok(input), Ok(mut b)) = (e.input_buffer(), buf.lock())
                        && let Ok(ch) = input.get_channel_data(0)
                    {
                        b.extend(ch);
                    }
                },
            );
            node.set_onaudioprocess(Some(on_audio.as_ref().unchecked_ref()));
            source.connect_with_audio_node(&node).map_err(err)?;
            node.connect_with_audio_node(&ctx2.destination())
                .map_err(err)?;
            Ok::<_, String>(Live {
                media: Some(media),
                source: Some(source),
                node,
                _on_audio: on_audio,
            })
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
    Ok(Input {
        stream: Stream::Mic(Capture { ctx, live }),
        rate,
        channels: 1,
    })
}

/// The 44 bytes that make the recorder's PCM a file the browser plays.
fn wav_header(pcm: usize) -> [u8; 44] {
    let mut h = [0; 44];
    let fields: [&[u8]; 11] = [
        b"RIFF",
        &(36 + pcm as u32).to_le_bytes(),
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
        &[1, 0, 1, 0],
        &AUDIO_RATE.to_le_bytes(),
        &(AUDIO_RATE * 2).to_le_bytes(),
        &[2, 0],
        &[16, 0],
        b"data",
        &(pcm as u32).to_le_bytes(),
    ];
    let mut at = 0;
    for field in fields {
        h[at..at + field.len()].copy_from_slice(field);
        at += field.len();
    }
    h
}

/// The browser streams and seeks the file itself, as in the Tauri app's web player.
pub struct Playing {
    audio: HtmlAudioElement,
    url: String,
    pos: Arc<AtomicUsize>,
    _on_time: Closure<dyn FnMut()>,
    _on_end: Closure<dyn FnMut()>,
}

fn millis(audio: &HtmlAudioElement) -> usize {
    (audio.current_time() * 1000.0) as usize
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.pos.store(millis(&self.audio), Relaxed);
        self.audio.set_ontimeupdate(None);
        self.audio.set_onended(None);
        let _ = self.audio.pause();
        let _ = web_sys::Url::revoke_object_url(&self.url);
    }
}

fn output(clip: Clip, pos: Arc<AtomicUsize>, done: Arc<AtomicBool>) -> Result<Playing, String> {
    let parts = web_sys::js_sys::Array::new();
    if clip.pcm {
        let header = wav_header(clip.bytes.len());
        parts.push(&web_sys::js_sys::Uint8Array::from(&header[..]));
    }
    parts.push(&web_sys::js_sys::Uint8Array::from(&clip.bytes[..]));
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts).map_err(err)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(err)?;
    let audio = HtmlAudioElement::new_with_src(&url).map_err(err)?;
    audio.set_current_time(pos.load(Relaxed) as f64 / 1000.0);
    let (element, at) = (audio.clone(), pos.clone());
    let on_time = Closure::<dyn FnMut()>::new(move || at.store(millis(&element), Relaxed));
    let ended = done.clone();
    let on_end = Closure::<dyn FnMut()>::new(move || ended.store(true, Relaxed));
    audio.set_ontimeupdate(Some(on_time.as_ref().unchecked_ref()));
    audio.set_onended(Some(on_end.as_ref().unchecked_ref()));
    let started = audio.play().map_err(err)?;
    let playing = Playing {
        audio,
        url,
        pos,
        _on_time: on_time,
        _on_end: on_end,
    };
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = wasm_bindgen_futures::JsFuture::from(started).await {
            // A pause before playback starts rejects too, and by then nothing reads `done`.
            log::warn!("playback did not start: {e:?}");
            done.store(true, Relaxed);
        }
    });
    Ok(playing)
}

pub enum Stream {
    Mic(Capture),
    File(Playing),
}

pub struct NoJob;

impl Job for NoJob {
    fn push(&self, _: Vec<f32>) {}
    fn finish(&self) {}
    fn pull(&self, _: Clip) {}
    fn poll(&self) -> Option<Result<Vec<myelin_core::block::Segment>, String>> {
        None
    }
}

#[derive(Default)]
pub struct Web;

impl Device for Web {
    type Stream = Stream;
    type Job = NoJob;
    type Measure = Measuring;
    const TRANSCRIBES: bool = false;

    fn input(
        &self,
        buf: Arc<Mutex<Vec<f32>>>,
        failed: Arc<AtomicBool>,
    ) -> Result<Input<Stream>, String> {
        input(buf, failed)
    }
    fn output(
        &self,
        clip: Clip,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    ) -> Result<Stream, String> {
        output(clip, pos, done).map(Stream::File)
    }
    fn job(&self) -> NoJob {
        NoJob
    }
    fn measure(&self, clip: Clip) -> Measuring {
        let done: Rc<RefCell<Option<Result<Measured, String>>>> = Rc::default();
        let slot = done.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let measured = measure(&clip).await;
            *slot.borrow_mut() = Some(measured);
        });
        Measuring(done)
    }
}

// ponytail: `decodeAudioData` only decodes whole files, so measuring holds the PCM for a moment, as the Tauri app's waveform did; streaming it needs WebCodecs and a demuxer.
async fn measure(clip: &Clip) -> Result<Measured, String> {
    if clip.pcm {
        let mut meter = dsp::Meter::new(1);
        for block in clip.bytes.chunks(8192) {
            meter.push(&dsp::decode(block));
        }
        return Ok(Measured {
            seconds: dsp::duration(&clip.bytes),
            peaks: meter.peaks(dsp::BARS),
        });
    }
    let ctx = AudioContext::new().map_err(err)?;
    let buffer = web_sys::js_sys::Uint8Array::from(&clip.bytes[..]).buffer();
    let decoded =
        wasm_bindgen_futures::JsFuture::from(ctx.decode_audio_data(&buffer).map_err(err)?)
            .await;
    let _ = ctx.close();
    let decoded: web_sys::AudioBuffer = decoded.map_err(err)?.unchecked_into();
    let mut meter = dsp::Meter::new(1);
    let data = decoded.get_channel_data(0).map_err(err)?;
    for block in data.chunks(8192) {
        let pcm: Vec<i16> = block
            .iter()
            .map(|v| (v.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
            .collect();
        meter.push(&pcm);
    }
    Ok(Measured {
        seconds: decoded.duration() as f32,
        peaks: meter.peaks(dsp::BARS),
    })
}

pub struct Measuring(Rc<RefCell<Option<Result<Measured, String>>>>);

impl Measure for Measuring {
    fn poll(&self) -> Option<Result<Measured, String>> {
        self.0.borrow_mut().take()
    }
}
