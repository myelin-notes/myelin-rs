use crate::{
    Cx, What,
    element::{Element, Fields, field, id_of, number},
};
use myelin_core::{
    block::{
        AudioSource, BlockKind, Id, ImageBlock, OutputPlacement, OutputSource, Segment, Sizing,
    },
    code::RunOutput,
    doc::ImportBlock,
    transform::Transform,
};
use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
use ratex_parser::parser::parse;
use ratex_types::{color::Color, math_style::MathStyle};
use std::{io::Cursor, panic::catch_unwind};
use yrs::{Any, Map, Out, ReadTxn};

/// How much larger Tauri draws a formula than RaTeX at the same size; waiting for the owner.
const TAURI_SIZE: f64 = 1.21;
const EMPTY_FORMULA: [f64; 2] = [140., 44.];
/// The editor lays out no longer source.
const MAX_FORMULA: usize = 4096;
const AUDIO_SIZE: [f64; 2] = [280., 64.];
const MAX_DEPTH: usize = 100;

/// A block at `origin` and `size`, turned by the element's angle and scaled about that corner.
fn block(
    cx: &mut Cx,
    e: &Element,
    origin: [f64; 2],
    size: [f64; 2],
    scale: [f64; 2],
    kind: BlockKind,
) -> Option<ImportBlock> {
    let rect = [origin[0], origin[1], size[0], size[1]].map(|v| v as f32);
    let transform = Transform::new([0.; 2], scale.map(|v| v as f32), e.pose.angle as f32);
    let finite = rect.iter().all(|v| v.is_finite());
    let (true, Some(transform)) = (finite && rect[2] >= 0. && rect[3] >= 0., transform) else {
        cx.note(e.id, What::Invisible("size"));
        return None;
    };
    let mut block = ImportBlock::new(rect, kind);
    block.transform = transform;
    Some(block)
}

/// False, with a note, when a zero scale hides the element.
fn scaled(cx: &mut Cx, e: &Element) -> bool {
    let shown = e.pose.scale.iter().all(|&v| v as f32 != 0.);
    if !shown {
        cx.note(e.id, What::Invisible("scale"));
    }
    shown
}

fn signs(e: &Element) -> [f64; 2] {
    e.pose.scale.map(|v| 1f64.copysign(v))
}

fn stretched(e: &Element, [w, h]: [f64; 2]) -> [f64; 2] {
    [w * e.pose.scale[0].abs(), h * e.pose.scale[1].abs()]
}

/// A string as Tauri reads it: anything else is empty.
fn text(cx: &mut Cx, txn: &impl ReadTxn, e: &Element, key: &'static str) -> String {
    match e.map.any(txn, key) {
        Some(Any::String(s)) => s.to_string(),
        None if !e.map.contains_key(txn, key) => String::new(),
        Some(Any::Null | Any::Undefined) => String::new(),
        _ => {
            cx.note(e.id, What::Repaired(key));
            String::new()
        }
    }
}

pub(crate) fn image(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<ImportBlock> {
    let Some(Any::Buffer(data)) = e.map.any(txn, "imageData") else {
        cx.note(e.id, What::Invisible("no image data"));
        return None;
    };
    let crop = ["cropX", "cropY", "cropW", "cropH"].map(|key| match e.map.any(txn, key) {
        None => 0.,
        Some(v) => number(&v).unwrap_or(f64::NAN),
    });
    if crop[2] < 0. || crop[3] < 0. {
        cx.note(e.id, What::Undecided("negative crop"));
        return None;
    }
    if !crop.iter().all(|v| v.is_finite()) || crop[2] == 0. || crop[3] == 0. {
        cx.note(e.id, What::Invisible("crop"));
        return None;
    }
    if !scaled(cx, e) {
        return None;
    }
    let blob = cx.blob(e.id, &data);
    let stored = ["naturalWidth", "naturalHeight"].map(|key| {
        e.map
            .num(txn, key)
            .filter(|v| v.fract() == 0. && (1. ..=f64::from(u32::MAX)).contains(v))
    });
    let stored = match stored {
        [Some(w), Some(h)] => Some([w as u32, h as u32]),
        _ => None,
    };
    // Tauri draws the decoded picture, whatever size was stored with it.
    let natural = match (blob.bytes.as_deref().and_then(dimensions), stored) {
        (Some(size), stored) => {
            if stored != Some(size) {
                cx.note(e.id, What::Repaired("natural size"));
            }
            size
        }
        (None, Some(size)) => size,
        (None, None) => {
            cx.note(
                e.id,
                match blob.bytes {
                    None => What::Unreadable("size of missing media"),
                    Some(_) => What::Undecided("image size"),
                },
            );
            return None;
        }
    };
    if blob.bytes.as_deref().is_some_and(|b| !decodable(b)) {
        cx.note(e.id, What::NotShown("image format"));
    }
    let Some(inside) = inward(crop, natural) else {
        cx.note(e.id, What::Invisible("crop"));
        return None;
    };
    let [x, y, w, h] = inside.map(f64::from);
    if [x, y, w, h]
        .iter()
        .zip(crop)
        .any(|(a, b)| (a - b).abs() > 0.01)
    {
        cx.note(e.id, What::Repaired("crop"));
    }
    // What the source does not cover stays empty, so the picture keeps its place.
    let origin = e.pose.apply([x - crop[0], y - crop[1]]);
    let source_url = e.map.string(txn, "sourceUrl");
    let web = |url: &String| {
        let url = url.as_bytes();
        ["http://", "https://"].iter().any(|scheme| {
            (url.get(..scheme.len())).is_some_and(|s| s.eq_ignore_ascii_case(scheme.as_bytes()))
        })
    };
    if source_url.as_ref().is_some_and(|url| !web(url)) {
        cx.note(e.id, What::Repaired("sourceUrl"));
    }
    let source_url = source_url.filter(web);
    let kind = BlockKind::Image(ImageBlock {
        blob: blob.digest.as_str().into(),
        source_size: natural,
        crop: inside,
        source_url,
    });
    block(cx, e, origin, stretched(e, [w, h]), signs(e), kind)
}

/// The part of `[x, y, w, h]` inside the source, rounded so that `crop_uv` accepts it.
fn inward([x, y, w, h]: [f64; 4], natural: [u32; 2]) -> Option<[f32; 4]> {
    let axis = |from: f64, length: f64, side: u32| {
        let side = f64::from(side);
        let end = (from + length).min(side);
        let mut start = from.max(0.) as f32;
        while f64::from(start) >= side {
            start = start.next_down();
        }
        let start64 = f64::from(start);
        let mut size = (end - start64) as f32;
        while size > 0. && (f64::from(size) > end - start64 || start64 + f64::from(size) > side)
        {
            size = size.next_down();
        }
        (size > 0.).then_some([start, size])
    };
    let [x, w] = axis(x, w, natural[0])?;
    let [y, h] = axis(y, h, natural[1])?;
    Some([x, y, w, h])
}

/// Whether the editor has a decoder for it.
fn decodable(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP".as_slice()))
}

/// Pixel size as the editor shows it, with the EXIF orientation applied.
fn dimensions(bytes: &[u8]) -> Option<[u32; 2]> {
    use image::{ImageDecoder, ImageReader, metadata::Orientation as O};
    catch_unwind(|| {
        let reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        let mut decoder = reader.into_decoder().ok()?;
        let (w, h) = decoder.dimensions();
        let turned = matches!(
            decoder.orientation().ok()?,
            O::Rotate90 | O::Rotate270 | O::Rotate90FlipH | O::Rotate270FlipH
        );
        (w > 0 && h > 0).then_some(if turned { [h, w] } else { [w, h] })
    })
    .ok()
    .flatten()
}

/// RaTeX's size at 16 units per em, as the editor computes it.
fn formula_size(src: &str) -> Option<[f64; 2]> {
    if src.len() > MAX_FORMULA {
        return None;
    }
    let size = catch_unwind(|| {
        let options = LayoutOptions::default()
            .with_style(MathStyle::Display)
            .with_color(Color::WHITE);
        let laid = layout(&parse(src).ok()?, &options);
        validate_layout(&laid).ok()?;
        let list = to_display_list(&laid);
        Some([list.width * 16., (list.height + list.depth) * 16.])
    })
    .ok()??;
    size.iter()
        .all(|s| s.is_finite() && *s > 0. && *s < 1e5)
        .then_some(size)
}

pub(crate) fn latex(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<ImportBlock> {
    if !scaled(cx, e) {
        return None;
    }
    let src = text(cx, txn, e, "latex");
    let natural = (!src.trim().is_empty()).then(|| formula_size(&src));
    if natural == Some(None) {
        cx.note(e.id, What::NotShown("formula"));
    }
    let (size, down) = match natural.flatten() {
        Some([w, h]) => {
            // Tauri's box is at least a line of 1.2 × 1.21 × 16, with the ink in its middle.
            let line = (h * 1.21).max(1.2 * 1.21 * 16.).ceil();
            let size = [w * TAURI_SIZE, h * TAURI_SIZE];
            (size, (line - size[1]) / 2.)
        }
        None => (EMPTY_FORMULA, 0.),
    };
    let origin = e.pose.apply([0., down]);
    let kind = BlockKind::Latex { src, color: 0 };
    block(cx, e, origin, stretched(e, size), signs(e), kind)
}

/// What is left to write once the audio block is in the document.
pub(crate) struct Recording {
    source: Option<AudioSource>,
    segments: Vec<Segment>,
}

impl Recording {
    pub fn write(self, cx: &mut Cx, id: Id) {
        let Some(source) = self.source else { return };
        let digest = source.blob.clone();
        if !cx.target.set_audio_source(id, source) {
            cx.note(id, What::Lost("recording"));
        } else if !self.segments.is_empty()
            && !(cx.target).publish_audio_transcript(id, &digest, &self.segments)
        {
            cx.note(id, What::Lost("transcript"));
        }
    }
}

/// The entries Tauri shows, in an order core's sort by start time keeps.
fn segments(cx: &mut Cx, id: Id, value: Option<Any>) -> Vec<Segment> {
    let Some(Any::Array(items)) = value else {
        return Vec::new();
    };
    let mut found: Vec<Segment> = Vec::new();
    for item in items.iter() {
        let time = |key| field(item, key).and_then(number);
        let (Some(start), Some(end), Some(Any::String(text))) = (
            time("startSeconds"),
            time("endSeconds"),
            field(item, "text"),
        ) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let (mut start, mut end) = (start as f32, end as f32);
        if !start.is_finite() || !end.is_finite() {
            cx.note(id, What::Lost("transcript segment"));
            continue;
        }
        if start < 0. || end < start {
            cx.note(id, What::Repaired("transcript times"));
            start = start.max(0.);
        }
        end = end.max(start);
        found.push(Segment {
            start,
            end,
            text: text.into(),
        });
    }
    // Core orders segments by start, and equal starts by random ids.
    found.sort_by(|a, b| a.start.total_cmp(&b.start));
    for i in 1..found.len() {
        let least = found[i - 1].start.next_up();
        found[i].start = found[i].start.max(least);
        found[i].end = found[i].end.max(found[i].start);
    }
    found
}

/// The type of a recording saved without one, by its first bytes.
fn audio_mime(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x1a, 0x45, 0xdf, 0xa3, ..] => "audio/webm",
        [b'O', b'g', b'g', b'S', ..] => "audio/ogg",
        [b'I', b'D', b'3', ..] | [0xff, 0xfb, ..] => "audio/mpeg",
        [b'R', b'I', b'F', b'F', ..] => "audio/wav",
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => "audio/mp4",
        _ => "application/octet-stream",
    }
}

pub(crate) fn audio(
    cx: &mut Cx,
    txn: &impl ReadTxn,
    e: &Element,
) -> Option<(ImportBlock, Recording)> {
    if !scaled(cx, e) {
        return None;
    }
    let kind = BlockKind::Audio {
        blob: None,
        transcript: Vec::new(),
    };
    // Tauri's card ignores mirroring, so only its size is scaled.
    let size = stretched(e, AUDIO_SIZE);
    let mut block = block(cx, e, e.pose.offset, size, [1.; 2], kind)?;
    let segments = segments(cx, e.id, e.map.any(txn, "transcriptSegments"));
    let source = match e.map.any(txn, "audioData") {
        Some(Any::Buffer(data)) => {
            let blob = cx.blob(e.id, &data);
            let mut mime = text(cx, txn, e, "mimeType");
            if mime.is_empty() {
                cx.note(e.id, What::Repaired("mimeType"));
                mime = audio_mime(blob.bytes.as_deref().unwrap_or_default()).into();
            }
            let mut duration = e.map.num(txn, "duration").unwrap_or(0.);
            if !duration.is_finite() || duration < 0. {
                cx.note(e.id, What::Repaired("duration"));
                duration = 0.;
            }
            Some(AudioSource {
                blob: blob.digest.as_str().into(),
                codec: "encoded".into(),
                mime_type: mime,
                file_name: text(cx, txn, e, "fileName"),
                duration,
            })
        }
        other => {
            if !matches!(other, None | Some(Any::Null | Any::Undefined)) {
                cx.note(e.id, What::Repaired("audioData"));
            }
            if !segments.is_empty() {
                cx.note(e.id, What::Lost("transcript without audio"));
            }
            None
        }
    };
    // Empty rather than absent, or core would give the slot to a made-up device.
    block.creator = Some(text(cx, txn, e, "creatorPeerId"));
    let transcriber = text(cx, txn, e, "transcribingPeerId");
    block.transcriber = Some(transcriber).filter(|t| !t.is_empty() && segments.is_empty());
    Some((block, Recording { source, segments }))
}

/// `value` as `JSON.stringify` writes it; `None` when nested too deeply.
fn json(value: &Any, depth: usize) -> Option<serde_json::Value> {
    use serde_json::Value;
    if depth > MAX_DEPTH {
        return None;
    }
    Some(match value {
        Any::Null | Any::Undefined => Value::Null,
        Any::Bool(v) => Value::Bool(*v),
        Any::Number(yrs::any::Number::Int(v)) => Value::from(*v),
        // JavaScript writes a whole number without a fraction.
        Any::Number(yrs::any::Number::Float(v))
            if v.fract() == 0. && v.abs() <= yrs::any::Number::F64_MAX_SAFE_INTEGER =>
        {
            Value::from(*v as i64)
        }
        Any::Number(yrs::any::Number::Float(v)) => Value::from(*v),
        Any::String(s) => Value::from(s.as_ref()),
        Any::Buffer(bytes) => Value::from(bytes.to_vec()),
        Any::Array(items) => {
            Value::Array((items.iter().map(|v| json(v, depth + 1))).collect::<Option<_>>()?)
        }
        Any::Map(map) => {
            let mut keys: Vec<_> = map.iter().filter(|(_, v)| **v != Any::Undefined).collect();
            keys.sort_unstable_by_key(|(k, _)| *k);
            Value::Object(
                (keys.into_iter())
                    .map(|(k, v)| Some((k.clone(), json(v, depth + 1)?)))
                    .collect::<Option<_>>()?,
            )
        }
    })
}

/// Whether everything `original` says is still in `kept`.
fn keeps(kept: &serde_json::Value, original: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (kept, original) {
        (Value::Object(kept), Value::Object(original)) => original
            .iter()
            .all(|(k, v)| kept.get(k).map_or(v.is_null(), |found| keeps(found, v))),
        (Value::Array(kept), Value::Array(original)) => {
            kept.len() == original.len() && kept.iter().zip(original).all(|(a, b)| keeps(a, b))
        }
        _ => kept == original,
    }
}

/// The stored size of a card, which Tauri does not scale.
fn card_size(cx: &mut Cx, txn: &impl ReadTxn, e: &Element, default: [f64; 2]) -> [f64; 2] {
    let mut side = |key, default| match e.map.any(txn, key) {
        None => default,
        Some(value) => number(&value)
            .filter(|v| *v >= 0. && (*v as f32).is_finite())
            .unwrap_or_else(|| {
                cx.note(e.id, What::Repaired(key));
                default
            }),
    };
    [side("width", default[0]), side("height", default[1])]
}

fn sizing(txn: &impl ReadTxn, e: &Element) -> Sizing {
    if e.map.is(txn, "autoSize", false) {
        Sizing::Manual
    } else {
        Sizing::Automatic
    }
}

pub(crate) fn output(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<ImportBlock> {
    if !scaled(cx, e) {
        return None;
    }
    let saved = match e.map.get(txn, "savedOutput") {
        None | Some(Out::Any(Any::Null | Any::Undefined)) => None,
        Some(Out::Any(value)) => {
            let Some(value) = json(&value, 0) else {
                cx.note(e.id, What::Undecided("saved output too deep"));
                return None;
            };
            Some(value)
        }
        Some(_) => {
            cx.note(e.id, What::Undecided("saved output"));
            return None;
        }
    };
    let placement = if e.map.is(txn, "detached", true) {
        OutputPlacement::Pinned
    } else {
        OutputPlacement::Attached
    };
    let frame = text(cx, txn, e, "frameUuid");
    let node = text(cx, txn, e, "blockId");
    let linked = !frame.is_empty() || !node.is_empty();
    let mut raw = None;
    let source = match saved {
        Some(saved) => {
            if linked {
                cx.note(e.id, What::Lost("output link"));
            }
            let mut filled = saved.clone();
            if let Some(map) = filled.as_object_mut() {
                map.entry("dropped").or_insert(0.into());
            }
            match serde_json::from_value::<RunOutput>(filled) {
                Ok(output) => {
                    let kept = serde_json::to_value(&output).unwrap_or_default();
                    if !keeps(&kept, &saved) {
                        cx.note(e.id, What::Lost("saved output fields"));
                    }
                    OutputSource::Snapshot(output)
                }
                Err(_) => {
                    cx.note(e.id, What::NotShown("saved output"));
                    raw = Some(saved.to_string());
                    OutputSource::Empty {
                        placement: OutputPlacement::Pinned,
                    }
                }
            }
        }
        None if !frame.is_empty() && !node.is_empty() => OutputSource::Live {
            frame: id_of(&frame),
            node: id_of(&node),
            placement,
        },
        None => {
            if linked {
                cx.note(e.id, What::Lost("output link"));
            }
            OutputSource::Empty { placement }
        }
    };
    let kind = BlockKind::CodeOutput {
        source,
        sizing: sizing(txn, e),
    };
    let size = card_size(cx, txn, e, [360., 220.]);
    let mut block = block(cx, e, e.pose.offset, size, e.pose.scale, kind)?;
    block.saved = raw;
    Some(block)
}

pub(crate) fn flag(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<ImportBlock> {
    // Core only moves a flag, so a group resize or turn does not show.
    if e.pose.scale != [1.; 2] || e.pose.angle != 0. {
        cx.note(e.id, What::NotShown("flag scale"));
    }
    let kind = BlockKind::Flag {
        type_id: text(cx, txn, e, "flagTypeId"),
        label: text(cx, txn, e, "label"),
    };
    let rect = [e.pose.offset[0], e.pose.offset[1], 0., 0.].map(|v| v as f32);
    Some(ImportBlock::new(rect, kind))
}

pub(crate) fn widget(cx: &mut Cx, txn: &impl ReadTxn, e: &Element) -> Option<ImportBlock> {
    if !scaled(cx, e) {
        return None;
    }
    let state = match e.map.any(txn, "state") {
        Some(Any::String(state)) => Some(state),
        None if !e.map.contains_key(txn, "state") => None,
        Some(Any::Null | Any::Undefined) => None,
        _ => {
            cx.note(e.id, What::Repaired("state"));
            None
        }
    };
    let kind = BlockKind::Widget {
        html: text(cx, txn, e, "html").into(),
        state,
        sizing: sizing(txn, e),
    };
    let size = card_size(cx, txn, e, [640., 416.]);
    block(cx, e, e.pose.offset, size, e.pose.scale, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fractional_crop_stays_readable() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        for i in 0..100_000 {
            // Every other source is past the integers f32 holds.
            let max = if i % 2 == 0 { 8000. } else { 4e9 };
            let natural = [0; 2].map(|_| 1 + (random() * max) as u32);
            let [w, h] = natural.map(f64::from);
            let (x, y) = (random() * w * 0.9, random() * h * 0.9);
            // Half reach the edge exactly, the case naive rounding hides.
            let (cw, ch) = if i % 4 < 2 {
                (w - x, h - y)
            } else {
                (random() * (w - x), random() * (h - y))
            };
            let Some(crop) = inward([x, y, cw, ch], natural) else {
                // Only a sliver f32 cannot express may vanish.
                assert!(cw < w * 1e-6 || ch < h * 1e-6, "{x} {cw} {w}");
                continue;
            };
            let image = ImageBlock {
                blob: "0".repeat(64).into(),
                source_size: natural,
                crop,
                source_url: None,
            };
            assert!(image.crop_uv().is_some(), "{natural:?} {crop:?}");
        }
    }
}
