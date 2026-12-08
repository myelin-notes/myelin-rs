use std::collections::HashMap;

use gpui::{AnyElement, Context, Div, Hsla, Role, Stateful, Window, div, prelude::*, px, svg};
use myelin_core::{
    block::{BlobId, BlockKind},
    doc::{Document, ElementHandle},
};
use ui::{Theme, icons};
use web_time::Instant;

use super::PrepareCtx;
use crate::{
    render::{Quad, target_color},
    session::{Session, Tool},
    view::CanvasView,
};

pub mod dsp;
mod io;

pub use io::AudioIo;
use io::{Bars, Button, Status};

pub const NATURAL: [f32; 2] = [280.0, 64.0];
const RADIUS: f32 = 4.0;
const BUTTON: f32 = 32.0;
const BUTTON_AT: [f32; 2] = [10.0, 16.0];
const BODY_AT: [f32; 2] = [52.0, 11.0];
const BODY_W: f32 = 214.0;
const WAVE_H: f32 = 28.0;
const TIME_AT: f32 = 43.0;
const TIME_H: f32 = 10.0;
const BAR_W: f32 = 2.0;
const MIN_BAR: f32 = 3.0;
const RECORDING_BARS: usize = 40;

pub struct AudioRenderer {
    peaks: HashMap<BlobId, (Vec<f32>, bool)>,
    start: Instant,
}

fn tint(c: Hsla, alpha: f32, srgb: bool) -> [f32; 4] {
    let c = gpui::hsla_to_rgba(c);
    target_color([c.red, c.green, c.blue, c.alpha * alpha], srgb)
}

impl Default for AudioRenderer {
    fn default() -> Self {
        Self { peaks: HashMap::new(), start: Instant::now() }
    }
}

impl AudioRenderer {
    pub fn prepare(&mut self, ctx: &mut PrepareCtx, io: &AudioIo, client: u64, th: &Theme, srgb: bool) {
        let p = &th.tokens.palette;
        let rgb = if ctx.dark { [0.0; 3] } else { [28.0 / 255.0, 39.0 / 255.0, 56.0 / 255.0] };
        let shadow = |a: f32| target_color([rgb[0], rgb[1], rgb[2], a], srgb);
        for item in ctx.blocks {
            let BlockKind::Audio { blob } = &item.el.kind else { continue };
            let r = item.rect;
            let s = r[2] / NATURAL[0];
            let face = io.face(client, item.el.id, blob.as_deref(), ctx.blobs);
            ctx.quads.push(Quad::shadow(r, RADIUS, [0.0, s], 3.0 * s, 0.0, shadow(0.04)));
            ctx.quads.push(Quad::shadow(r, RADIUS, [0.0, 8.0 * s], 24.0 * s, -8.0 * s, shadow(0.1)));
            ctx.quads.push(Quad::rounded(r, RADIUS, tint(p.border_strong, 1.0, srgb)));
            let inner = [r[0] + s, r[1] + s, r[2] - 2.0 * s, r[3] - 2.0 * s];
            ctx.quads.push(Quad::rounded(inner, (RADIUS - s).max(0.0), ctx.card));
            if let Some(b) = face.button {
                let fill = match b {
                    Button::Stop => p.destructive,
                    _ => p.deep,
                };
                ctx.quads.push(Quad::rounded([r[0] + BUTTON_AT[0] * s, r[1] + BUTTON_AT[1] * s, BUTTON * s, BUTTON * s], BUTTON * s / 2.0, tint(fill, 1.0, srgb)));
            }
            let (x0, y0, h) = (r[0] + BODY_AT[0] * s, r[1] + BODY_AT[1] * s, WAVE_H * s);
            let track = tint(p.off, 0.5, srgb);
            let mut bar = |i: usize, n: usize, height: f32, color: [f32; 4]| {
                let gap = (BODY_W - n as f32 * BAR_W) / (n - 1) as f32;
                let bh = height.max(MIN_BAR * s);
                ctx.quads.push(Quad::rounded([x0 + i as f32 * (BAR_W + gap) * s, y0 + (h - bh) / 2.0, BAR_W * s, bh], s, color));
            };
            match face.bars {
                Bars::Flat => (0..dsp::BARS).for_each(|i| bar(i, dsp::BARS, 0.0, track)),
                Bars::Recording => {
                    let t = self.start.elapsed().as_secs_f32();
                    for i in 0..RECORDING_BARS {
                        let amp = 0.3 + 0.4 * (i as f32 * 0.2).sin().abs();
                        let v = 0.5 + amp * (t * (1.5 + (i % 5) as f32 * 0.3) + i as f32 * 0.4).sin();
                        bar(i, RECORDING_BARS, v * h * 0.85, tint(p.destructive, 0.5 + 0.5 * v, srgb));
                    }
                }
                Bars::Peaks { progress } => {
                    let blob = blob.as_ref().expect("peaks imply a blob");
                    let peaks = &mut self.peaks.entry(blob.clone()).or_insert_with(|| {
                        let pcm = ctx.blobs.get(blob).map(|b| dsp::decode(&b)).unwrap_or_default();
                        (dsp::peaks(&pcm, dsp::BARS), true)
                    });
                    peaks.1 = true;
                    let played = tint(p.deep, 1.0, srgb);
                    let gap = (BODY_W - dsp::BARS as f32 * BAR_W) / (dsp::BARS - 1) as f32;
                    for (i, peak) in peaks.0.iter().copied().enumerate() {
                        let end = i as f32 * (BAR_W + gap) + BAR_W;
                        bar(i, dsp::BARS, peak * h * 0.85, if end < BODY_W * progress { played } else { track });
                    }
                }
            }
        }
    }

    pub fn end_frame(&mut self) {
        self.peaks.retain(|_, p| std::mem::take(&mut p.1));
    }
}

/// The button and caption, drawn as real controls over the GPU card; the rest of the card stays click-through.
pub fn overlay(io: &AudioIo, doc: &Document, session: &Session, window: &Window, track: &dyn Fn(Stateful<Div>) -> Stateful<Div>, cx: &mut Context<CanvasView>) -> Option<AnyElement> {
    let th = Theme::get(cx);
    let p = &th.tokens.palette;
    let (o, z) = (session.camera.offset, session.camera.zoom);
    let vp = window.viewport_size();
    let mut out = div().absolute().size_full();
    let mut any = false;
    for layer in doc.layers().iter().filter(|l| l.visible) {
        for b in doc.blocks(layer.id) {
            let BlockKind::Audio { blob } = &b.kind else { continue };
            let r = session.block_rect(b);
            let (x, y, s) = ((r[0] + o[0]) * z, (r[1] + o[1]) * z, r[2] / NATURAL[0] * z);
            if x > vp.width.as_f32() || y > vp.height.as_f32() || x + r[2] * z < 0.0 || y + r[3] * z < 0.0 {
                continue;
            }
            let face = io.face(doc.client_id(), b.id, blob.as_deref(), &doc.blobs);
            let id = b.id;
            if let Some(button) = face.button {
                let (icon, label) = match button {
                    Button::Record => (icons::MIC, ui::t!(cx, canvas.audioPlayer.startRecording)),
                    Button::Stop => (icons::SQUARE, ui::t!(cx, canvas.audioPlayer.stopRecording)),
                    Button::Retry => (icons::MIC, ui::t!(cx, canvas.audioPlayer.tryRecordingAgain)),
                    Button::Play => (icons::PLAY, ui::t!(cx, canvas.audioPlayer.playAudio)),
                    Button::Pause => (icons::PAUSE, ui::t!(cx, canvas.audioPlayer.pauseAudio)),
                };
                let button_el =
                    ui::named(div(), Role::Button, gpui::SharedString::from(format!("audio-{id}")), label)
                        .absolute()
                        .left(px(x + BUTTON_AT[0] * s))
                        .top(px(y + BUTTON_AT[1] * s))
                        .size(px(BUTTON * s))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .occlude()
                        .cursor_pointer()
                        .child(svg().path(icon).size(px(16.0 * s)).flex_none().text_color(p.on_deep))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.audio.toggle(&mut this.doc, id);
                            cx.notify();
                        }));
                out = out.child(track(button_el));
            }
            let (text, color) = match face.status {
                Status::Tap => (ui::t!(cx, canvas.audioPlayer.tapToRecord), p.muted),
                Status::Waiting => (ui::t!(cx, canvas.audioPlayer.waitingForRecording), p.muted),
                Status::Error => (ui::t!(cx, canvas.audioPlayer.micUnavailable), p.destructive_text),
                Status::Time(t) => (t.into(), p.muted),
            };
            out = out.child(
                div()
                    .absolute()
                    .left(px(x + BODY_AT[0] * s))
                    .top(px(y + TIME_AT * s))
                    .w(px(BODY_W * s))
                    .h(px(TIME_H * s))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(TIME_H * s))
                    .line_height(px(TIME_H * s))
                    .text_color(color)
                    .child(text),
            );
            any = true;
        }
    }
    any.then(|| out.into_any_element())
}

/// Adds an empty audio block centred in the view on the active layer and selects it.
pub fn insert(view: &mut CanvasView, viewport: [f32; 2]) {
    let (doc, s) = (&mut view.doc, &mut view.session);
    let (min, max) = s.camera.visible(viewport);
    let at = [(min[0] + max[0] - NATURAL[0]) / 2.0, (min[1] + max[1] - NATURAL[1]) / 2.0];
    let layer = s.active_layer(doc).unwrap_or_else(|| doc.add_layer());
    s.set_active_layer(doc, layer);
    if let Some(id) = doc.add_block(layer, [at[0], at[1], NATURAL[0], NATURAL[1]], BlockKind::Audio { blob: None }) {
        s.set_tool(Tool::Select);
        s.selected = Some(ElementHandle::Block(id));
    }
}
