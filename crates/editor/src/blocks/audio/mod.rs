use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use gpui::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, Context, Div, Hsla, Role,
    SharedString, Stateful, Transformation, Window, div, prelude::*, px, radians, relative,
    svg,
};
use myelin_core::{
    block::{BlobId, BlockId, BlockKind},
    doc::{Document, ElementHandle},
};
use ui::{Theme, icons};
use web_time::Instant;

use super::{FRAME_RADIUS, PrepareCtx, text::TextRenderer};
use crate::{
    render::{Quad, target_color},
    session::{Session, Tool},
    view::CanvasView,
};

mod device;
pub mod dsp;
mod import;
#[cfg(not(target_family = "wasm"))]
mod native;
mod state;
#[cfg(not(target_family = "wasm"))]
pub mod transcribe;
#[cfg(target_family = "wasm")]
mod web;

#[cfg(not(target_family = "wasm"))]
pub type Platform = native::Cpal;
#[cfg(target_family = "wasm")]
pub type Platform = web::Web;

/// This device's stored id, set by the app; canvases stamp the recording slots they create with it.
pub struct PeerId(pub String);

impl gpui::Global for PeerId {}

pub use device::{Clip, Decode, Device, Input, Job};
pub(crate) use import::mime_of;
pub use state::{AudioIo, Button, Captions};
use state::{Bars, Notice, Status};

pub const NATURAL: [f32; 2] = [280.0, 64.0];
const BUTTON: f32 = 32.0;
const BUTTON_AT: [f32; 2] = [10.0, 16.0];
const BODY_AT: [f32; 2] = [52.0, 11.0];
const BODY_W: f32 = 214.0;
const CAPTIONS_AT: [f32; 2] = [242.0, 20.0];
const CAPTIONS_SIZE: f32 = 24.0;
const CAPTIONS_BODY_W: f32 = 180.0;
const PANEL_GAP: f32 = 6.0;
const PANEL_MAX_H: f32 = 160.0;
const PANEL_TEXT: f32 = 11.0;
const WAVE_H: f32 = 28.0;
const TIME_AT: f32 = 43.0;
const TIME_H: f32 = 10.0;
const BAR_W: f32 = 2.0;
const MIN_BAR: f32 = 3.0;
const RECORDING_BARS: usize = 40;

impl CanvasView {
    /// The app's input from its live session: the peer ids of the other devices in it.
    pub fn set_live_peers(&mut self, peers: HashSet<Arc<str>>, cx: &mut Context<Self>) {
        self.audio.set_live_peers(peers);
        cx.notify();
    }
}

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
        Self {
            peaks: HashMap::new(),
            start: Instant::now(),
        }
    }
}

impl AudioRenderer {
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        ctx: &mut PrepareCtx,
        text: &mut TextRenderer,
        io: &AudioIo,
        doc: &Document,
        th: &Theme,
        srgb: bool,
        cx: &App,
    ) {
        let p = &th.tokens.palette;
        for item in ctx.blocks {
            let BlockKind::Audio { blob, transcript } = &item.el.kind else {
                continue;
            };
            let r = item.rect;
            let s = r[2] / NATURAL[0];
            let face = io.face(
                doc.is_local_audio(item.el.id),
                item.el.id,
                blob.as_deref(),
                transcript,
                state::seconds(doc, item.el.id),
            );
            let body_w = if face.captions.is_some() {
                CAPTIONS_BODY_W
            } else {
                BODY_W
            };
            ctx.frame_shadow(r, srgb);
            ctx.quads.push(Quad::rounded(r, FRAME_RADIUS, ctx.card));
            if let Some(b) = face.button {
                let fill = match b {
                    Button::Stop => p.destructive,
                    _ => p.deep,
                };
                ctx.quads.push(Quad::rounded(
                    [
                        r[0] + BUTTON_AT[0] * s,
                        r[1] + BUTTON_AT[1] * s,
                        BUTTON * s,
                        BUTTON * s,
                    ],
                    BUTTON * s / 2.0,
                    tint(fill, 1.0, srgb),
                ));
            }
            let (x0, y0, h) = (r[0] + BODY_AT[0] * s, r[1] + BODY_AT[1] * s, WAVE_H * s);
            let track = tint(p.off, 0.5, srgb);
            let mut bar = |i: usize, n: usize, height: f32, color: [f32; 4]| {
                let gap = (body_w - n as f32 * BAR_W) / (n - 1) as f32;
                let bh = height.max(MIN_BAR * s);
                ctx.quads.push(Quad::rounded(
                    [
                        x0 + i as f32 * (BAR_W + gap) * s,
                        y0 + (h - bh) / 2.0,
                        BAR_W * s,
                        bh,
                    ],
                    s,
                    color,
                ));
            };
            match face.bars {
                Bars::Flat => (0..dsp::BARS).for_each(|i| bar(i, dsp::BARS, 0.0, track)),
                Bars::Recording => {
                    let t = self.start.elapsed().as_secs_f32();
                    for i in 0..RECORDING_BARS {
                        let amp = 0.3 + 0.4 * (i as f32 * 0.2).sin().abs();
                        let v = 0.5
                            + amp * (t * (1.5 + (i % 5) as f32 * 0.3) + i as f32 * 0.4).sin();
                        bar(
                            i,
                            RECORDING_BARS,
                            v * h * 0.85,
                            tint(p.destructive, 0.5 + 0.5 * v, srgb),
                        );
                    }
                }
                Bars::Peaks { progress } => {
                    let blob = blob.as_ref().expect("peaks imply a blob");
                    let heights = if state::is_pcm(doc, item.el.id) {
                        let peaks = self.peaks.entry(blob.clone()).or_insert_with(|| {
                            let pcm = ctx
                                .blobs
                                .get(blob)
                                .map(|b| dsp::decode(&b))
                                .unwrap_or_default();
                            (dsp::peaks(&pcm, dsp::BARS), true)
                        });
                        peaks.1 = true;
                        Some(peaks.0.as_slice())
                    } else {
                        io.peaks(blob)
                    };
                    let played = tint(p.deep, 1.0, srgb);
                    let gap = (body_w - dsp::BARS as f32 * BAR_W) / (dsp::BARS - 1) as f32;
                    for i in 0..dsp::BARS {
                        let peak = heights.map_or(0.0, |h| h[i]);
                        let end = i as f32 * (BAR_W + gap) + BAR_W;
                        bar(
                            i,
                            dsp::BARS,
                            peak * h * 0.85,
                            if end < body_w * progress {
                                played
                            } else {
                                track
                            },
                        );
                    }
                }
            }
            let (label, color) = match face.status {
                Status::Tap => (ui::t!(cx, canvas.audioPlayer.tapToRecord), p.muted),
                Status::Waiting => {
                    (ui::t!(cx, canvas.audioPlayer.waitingForRecording), p.muted)
                }
                Status::Error => (
                    ui::t!(cx, canvas.audioPlayer.micUnavailable),
                    p.destructive_text,
                ),
                Status::Time(t) => (t.into(), p.muted),
                Status::Notice(Notice::NoSpeech) => {
                    (ui::t!(cx, canvas.audioPlayer.noSpeechDetected), p.muted)
                }
                Status::Notice(Notice::Failed) => (
                    ui::t!(cx, canvas.audioPlayer.transcriptionFailed),
                    p.destructive_text,
                ),
            };
            text.label(
                ctx,
                item.el.id,
                &label,
                TIME_H * s,
                body_w * s,
                [x0, r[1] + TIME_AT * s],
                tint(color, 1.0, srgb),
            );
        }
    }

    pub fn end_frame(&mut self) {
        self.peaks.retain(|_, p| std::mem::take(&mut p.1));
    }
}

/// The buttons and transcript, drawn as real controls over the GPU card; the rest of the card stays click-through.
pub fn overlay(
    io: &AudioIo,
    doc: &Document,
    session: &Session,
    window: &Window,
    cx: &mut Context<CanvasView>,
) -> Option<AnyElement> {
    let th = Theme::get(cx);
    let p = &th.tokens.palette;
    let vp = window.viewport_size();
    let mut out = div().absolute().size_full();
    let mut any = false;
    let blocks: Vec<_> = doc
        .layers()
        .iter()
        .filter(|l| l.visible)
        .flat_map(|l| doc.blocks(l.id))
        .map(|b| (b, session.block_rect(b)))
        .collect();
    for (i, &(b, r)) in blocks.iter().enumerate() {
        let BlockKind::Audio { blob, transcript } = &b.kind else {
            continue;
        };
        let (o, z) = session.block_view(b);
        // Controls float above the GPU canvas, so hide any that a block drawn later covers.
        let covered = |at: [f32; 2], size: f32| {
            let k = r[2] / NATURAL[0];
            let (x0, y0, side) = (r[0] + at[0] * k, r[1] + at[1] * k, size * k);
            blocks[i + 1..].iter().any(|(_, q)| {
                x0 < q[0] + q[2] && q[0] < x0 + side && y0 < q[1] + q[3] && q[1] < y0 + side
            })
        };
        let (x, y, s) = ((r[0] + o[0]) * z, (r[1] + o[1]) * z, r[2] / NATURAL[0] * z);
        if x > vp.width.as_f32()
            || y > vp.height.as_f32()
            || x + r[2] * z < 0.0
            || y + r[3] * z < 0.0
        {
            continue;
        }
        let face = io.face(
            doc.is_local_audio(b.id),
            b.id,
            blob.as_deref(),
            transcript,
            state::seconds(doc, b.id),
        );
        let id = b.id;
        if let Some(button) = face.button.filter(|_| !covered(BUTTON_AT, BUTTON)) {
            let (icon, label) = match button {
                Button::Record => (icons::MIC, ui::t!(cx, canvas.audioPlayer.startRecording)),
                Button::Stop => (icons::SQUARE, ui::t!(cx, canvas.audioPlayer.stopRecording)),
                Button::Retry => (icons::MIC, ui::t!(cx, canvas.audioPlayer.tryRecordingAgain)),
                Button::Play => (icons::PLAY, ui::t!(cx, canvas.audioPlayer.playAudio)),
                Button::Pause => (icons::PAUSE, ui::t!(cx, canvas.audioPlayer.pauseAudio)),
            };
            let button_el = ui::named(
                div(),
                Role::Button,
                gpui::SharedString::from(format!("audio-{id}")),
                label,
            )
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
            .child(
                svg()
                    .path(icon)
                    .size(px(16.0 * s))
                    .flex_none()
                    .text_color(p.on_deep),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.audio.toggle(&mut this.doc, id);
                cx.notify();
            }));
            out = out.child(button_el);
        }
        if let Some(c) = face
            .captions
            .filter(|_| !covered(CAPTIONS_AT, CAPTIONS_SIZE))
        {
            out = out.child(captions_button(
                c,
                id,
                (x, y, s),
                p.muted,
                p.fg,
                p.hover,
                cx,
            ));
        }
        if let Some(panel) = io.panel(id).filter(|_| !transcript.is_empty()) {
            let active = dsp::active_segment(transcript, io.position(id));
            if panel.follow
                && let Some(a) = active
            {
                panel.scroll.scroll_to_item(a);
            }
            let rows = transcript.iter().enumerate().map(|(i, seg)| {
                let time = dsp::format_time(seg.start);
                let start = seg.start;
                let seek = ui::named(
                    div(),
                    Role::Button,
                    SharedString::from(format!("audio-seek-{id}-{i}")),
                    ui::t!(cx, canvas.audioPlayer.playFrom, time = time),
                )
                .flex_none()
                .text_color(p.muted)
                .cursor_pointer()
                .hover_style(|d| d.text_color(p.fg))
                .child(time)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.audio.seek(&this.doc, id, start);
                    cx.notify();
                }));
                div()
                    .flex()
                    .gap(px(8.0 * s))
                    .px(px(4.0 * s))
                    .py(px(2.0 * s))
                    .mx(px(-4.0 * s))
                    .rounded(px(4.0 * s))
                    .when(active == Some(i), |d| d.bg(p.hover))
                    .child(seek)
                    .child(div().min_w_0().child(seg.text.clone()))
            });
            let panel_el = ui::named(
                div(),
                Role::List,
                SharedString::from(format!("audio-transcript-{id}")),
                ui::t!(cx, canvas.audioPlayer.showTranscript),
            )
            .absolute()
            .left(px(x))
            .top(px(y + (NATURAL[1] + PANEL_GAP) * s))
            .w(px(NATURAL[0] * s))
            .max_h(px(PANEL_MAX_H * s))
            .overflow_y_scroll()
            .track_scroll(&panel.scroll)
            .py(px(10.0 * s))
            .px(px(12.0 * s))
            .bg(p.card)
            .border(px(s))
            .border_color(p.border_strong)
            .rounded(px(10.0 * s))
            .shadow(vec![
                BoxShadow::new(
                    px(0.0),
                    px(8.0 * s),
                    gpui::hsla(0.0, 0.0, 0.0, if th.dark { 0.4 } else { 0.18 }),
                )
                .blur_radius(px(24.0 * s))
                .spread_radius(px(-8.0 * s)),
            ])
            .text_size(px(PANEL_TEXT * s))
            .line_height(relative(1.5))
            .text_color(p.fg)
            .occlude()
            .on_scroll_wheel(cx.listener(move |this, _, _, _| this.audio.unfollow(id)))
            .children(rows);
            out = out.child(panel_el);
        }
        any = true;
    }
    any.then(|| out.into_any_element())
}

/// Adds an empty audio block centred in the view on the active layer and selects it.
pub fn insert(view: &mut CanvasView, viewport: [f32; 2]) {
    let (doc, s) = (&mut view.doc, &mut view.session);
    let (min, max) = s.camera.visible(viewport);
    let at = [
        (min[0] + max[0] - NATURAL[0]) / 2.0,
        (min[1] + max[1] - NATURAL[1]) / 2.0,
    ];
    let layer = s.active_layer(doc).unwrap_or_else(|| doc.add_layer());
    s.set_active_layer(doc, layer);
    if let Some(id) = doc.add_block(
        layer,
        [at[0], at[1], NATURAL[0], NATURAL[1]],
        BlockKind::Audio {
            blob: None,
            transcript: Vec::new(),
        },
    ) {
        s.set_tool(Tool::Select);
        s.selected = Some(ElementHandle::Block(id));
    }
}

fn captions_button(
    c: Captions,
    id: BlockId,
    (x, y, s): (f32, f32, f32),
    muted: Hsla,
    fg: Hsla,
    hover: Hsla,
    cx: &mut Context<CanvasView>,
) -> Stateful<Div> {
    let (icon, label) = match &c {
        Captions::Transcribe => (icons::CAPTIONS, ui::t!(cx, canvas.audioPlayer.transcribe)),
        Captions::Busy => (icons::LOADER, ui::t!(cx, canvas.audioPlayer.transcribing)),
        Captions::Remote(peer) => (
            icons::LOADER,
            ui::t!(
                cx,
                canvas.audioPlayer.transcribingOn,
                peer = short_peer(peer)
            ),
        ),
        Captions::Show => (
            icons::CAPTIONS,
            ui::t!(cx, canvas.audioPlayer.showTranscript),
        ),
        Captions::Hide => (
            icons::CAPTIONS,
            ui::t!(cx, canvas.audioPlayer.hideTranscript),
        ),
    };
    let glyph = svg()
        .path(icon)
        .size(px(14.0 * s))
        .flex_none()
        .text_color(if c == Captions::Hide { fg } else { muted });
    let busy = matches!(c, Captions::Busy | Captions::Remote(_));
    let glyph = match busy {
        true => glyph
            .with_animation(
                SharedString::from(format!("audio-spin-{id}")),
                Animation::new(std::time::Duration::from_secs(1)).repeat(),
                |g, t| {
                    g.with_transformation(Transformation::rotate(radians(
                        t * std::f32::consts::TAU,
                    )))
                },
            )
            .into_any_element(),
        false => glyph.into_any_element(),
    };
    let el = ui::named(
        div(),
        Role::Button,
        SharedString::from(format!("audio-captions-{id}")),
        label,
    )
    .absolute()
    .left(px(x + CAPTIONS_AT[0] * s))
    .top(px(y + CAPTIONS_AT[1] * s))
    .size(px(CAPTIONS_SIZE * s))
    .rounded(px(6.0 * s))
    .flex()
    .items_center()
    .justify_center()
    .occlude()
    .child(glyph);
    match busy {
        true => el,
        false => el
            .cursor_pointer()
            .when(c == Captions::Hide, |d| d.bg(hover))
            .hover_style(|d| d.bg(hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.audio.toggle_captions(&mut this.doc, id);
                cx.notify();
            })),
    }
}

fn short_peer(peer: &str) -> String {
    let chars: Vec<char> = peer.chars().collect();
    if chars.len() <= 12 {
        return peer.into();
    }
    let part = |c: &[char]| c.iter().collect::<String>();
    format!(
        "{}...{}",
        part(&chars[..8]),
        part(&chars[chars.len() - 4..])
    )
}
