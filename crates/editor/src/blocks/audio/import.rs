use std::path::PathBuf;

use gpui::Context;
use myelin_core::{
    block::{AudioSource, BlockKind},
    doc::Document,
};

use super::{Clip, NATURAL};
use crate::{session::Session, view::CanvasView};

/// Codec recorded for imported bytes, which the platform decoder identifies from their content.
const IMPORTED_CODEC: &str = "encoded";

/// The MIME type of an audio file by its extension, or `None` for anything else.
pub(crate) fn mime_of(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "mp3" => "audio/mpeg",
        "m4a" | "m4b" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "webm" | "weba" => "audio/webm",
        "flac" => "audio/flac",
        "aif" | "aiff" => "audio/aiff",
        "caf" => "audio/x-caf",
        _ => return None,
    })
}

fn decode(bytes: &[u8]) -> Option<Clip> {
    #[cfg(not(target_family = "wasm"))]
    return platform_adapter::audio::decode(bytes)
        .inspect_err(|e| log::warn!("imported audio could not be decoded: {e}"))
        .ok()
        .map(|d| Clip {
            samples: d.samples.into(),
            rate: d.rate,
            channels: d.channels,
        });
    // The browser only decodes asynchronously and has no file drop; the card decodes on play.
    #[cfg(target_family = "wasm")]
    {
        let _ = bytes;
        None
    }
}

fn place(
    session: &mut Session,
    doc: &mut Document,
    at: [f32; 2],
    source: impl FnOnce(&mut Document) -> AudioSource,
) {
    let [x, y] = session.camera.screen_to_world(at);
    let [w, h] = NATURAL;
    doc.canvas_undo_boundary();
    let layer = session.active_layer(doc).unwrap_or_else(|| doc.add_layer());
    session.set_active_layer(doc, layer);
    let source = source(doc);
    let empty = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    if let Some(id) = doc.add_block(layer, [x - w / 2.0, y - h / 2.0, w, h], empty) {
        doc.set_audio_source(id, source);
    }
    doc.canvas_undo_boundary();
}

impl CanvasView {
    /// Adds a card holding the file's original bytes, centred on `at`; an undecodable file keeps duration 0.
    pub(crate) fn add_audio_file(
        &mut self,
        path: PathBuf,
        mime: &'static str,
        at: [f32; 2],
        cx: &mut Context<Self>,
    ) {
        let load = cx.background_executor().spawn(async move {
            let bytes: std::sync::Arc<[u8]> = std::fs::read(&path).ok()?.into();
            let name = path.file_name()?.to_string_lossy().into_owned();
            let clip = decode(&bytes);
            Some((bytes, name, clip))
        });
        cx.spawn(async move |this, cx| {
            let loaded = load.await;
            let _ = this.update(cx, |view, cx| {
                let Some((bytes, file_name, clip)) = loaded else {
                    ui::toast_error(ui::t!(cx, canvas.embedComposer.errors.embedFailed), cx);
                    return;
                };
                let mut blob = None;
                place(&mut view.session, &mut view.doc, at, |doc| {
                    let id = doc.blobs.insert(bytes);
                    blob = Some(id.clone());
                    AudioSource {
                        blob: id,
                        codec: IMPORTED_CODEC.into(),
                        mime_type: mime.into(),
                        file_name,
                        duration: clip.as_ref().map_or(0.0, |c| f64::from(c.seconds())),
                    }
                });
                if let (Some(blob), Some(clip)) = (blob, clip) {
                    view.audio.set_peaks(blob, &clip);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
