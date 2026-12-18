use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};

use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{
    AudioContext, AudioProcessingEvent, MediaStream, MediaStreamAudioSourceNode,
    ScriptProcessorNode,
};

use super::device::{Device, Input, Job, Player};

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
            let node = node(&ctx2, 1)?;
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
        stream: Stream { ctx, live },
        rate,
        channels: 1,
    })
}

fn output(
    pcm: Arc<[i16]>,
    pos: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
) -> Result<Stream, String> {
    let ctx = context()?;
    let node = node(&ctx, 0)?;
    let mut player = Player::new(pcm, pos, done, ctx.sample_rate().into());
    let on_audio =
        Closure::<dyn FnMut(AudioProcessingEvent)>::new(move |e: AudioProcessingEvent| {
            let Ok(out) = e.output_buffer() else { return };
            let mut data = vec![0.0; out.length() as usize];
            data.iter_mut().for_each(|s| *s = player.next());
            player.store();
            let _ = out.copy_to_channel(&data, 0);
        });
    node.set_onaudioprocess(Some(on_audio.as_ref().unchecked_ref()));
    node.connect_with_audio_node(&ctx.destination())
        .map_err(err)?;
    let live = Live {
        media: None,
        source: None,
        node,
        _on_audio: on_audio,
    };
    Ok(Stream {
        ctx,
        live: Rc::new(RefCell::new(Some(live))),
    })
}

pub struct NoJob;

impl Job for NoJob {
    fn push(&self, _: Vec<f32>) {}
    fn finish(&self) {}
    fn poll(&self) -> Option<Result<Vec<myelin_core::block::Segment>, String>> {
        None
    }
}

#[derive(Default)]
pub struct Web;

impl Device for Web {
    type Stream = Stream;
    type Job = NoJob;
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
        pcm: Arc<[i16]>,
        pos: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
    ) -> Result<Stream, String> {
        output(pcm, pos, done)
    }
    fn job(&self) -> NoJob {
        NoJob
    }
}
