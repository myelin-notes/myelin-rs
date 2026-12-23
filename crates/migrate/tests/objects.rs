mod common;

use common::*;
use image::{ImageFormat, RgbImage};
use migrate::{Report, What};
use myelin_core::block::{BlockKind, OutputPlacement, OutputSource};
use std::{io::Cursor, sync::Arc};
use yrs::{Any, MapPrelim};

const IMAGE: u8 = 2;
const LATEX: u8 = 6;
const AUDIO: u8 = 7;
const OUTPUT: u8 = 8;
const WIDGET: u8 = 10;

fn json(text: &str) -> Any {
    Any::from_json(text).unwrap()
}

fn buffer(bytes: Vec<u8>) -> Any {
    Any::Buffer(Arc::from(bytes))
}

fn missing() -> Any {
    buffer([b"\0myelin-media:".as_slice(), &[b'a'; 64]].concat())
}

fn encoded(w: u32, h: u32, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    RgbImage::new(w, h).write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn image(data: Any, natural: Option<[f64; 2]>, crop: [f64; 4]) -> Vec<(&'static str, Any)> {
    let mut fields = vec![("imageData", data)];
    if let Some([w, h]) = natural {
        fields.push(("naturalWidth", w.into()));
        fields.push(("naturalHeight", h.into()));
    }
    let keys = ["cropX", "cropY", "cropW", "cropH"];
    fields.extend(keys.into_iter().zip(crop.map(Any::from)));
    fields
}

fn has(report: &Report, what: What) -> bool {
    report.notes.iter().any(|n| n.what == what)
}

#[track_caller]
fn close(got: &[f32], want: &[f64]) {
    let near = |(g, w): (&f32, &f64)| (f64::from(*g) - w).abs() < 0.05;
    assert!(got.iter().zip(want).all(near), "{got:?} {want:?}");
}

#[test]
fn a_crop_past_the_source_keeps_the_visible_part_in_place() {
    let data = buffer(encoded(100, 50, ImageFormat::Png));
    let mut fields = image(data, Some([100., 50.]), [-10., 0., 40., 80.]);
    fields.extend([
        ("offsetX", 500.0.into()),
        ("scaleX", (-2.0).into()),
        ("rotation", std::f64::consts::FRAC_PI_2.into()),
    ]);
    let (doc, report) = convert(vec![element(IMAGE, 1, fields)]);
    let block = block(&doc, 1);
    // 10 source pixels right of the corner, mirrored, scaled by 2 and turned a quarter.
    close(&block.rect, &[500., -20., 60., 50.]);
    assert_eq!(block.transform.scale(), [-1., 1.]);
    let BlockKind::Image(image) = &block.kind else {
        panic!()
    };
    assert_eq!(image.crop, [0., 0., 30., 50.]);
    assert!(has(&report, What::Repaired("crop")));
}

#[test]
fn a_missing_size_is_read_from_the_file_as_it_shows() {
    let mut jpeg = encoded(40, 20, ImageFormat::Jpeg);
    // An EXIF segment with orientation 6, a quarter turn.
    let exif = b"\xff\xe1\x00\x22Exif\0\0MM\x00\x2a\x00\x00\x00\x08\x00\x01\
        \x01\x12\x00\x03\x00\x00\x00\x01\x00\x06\x00\x00\x00\x00\x00\x00";
    jpeg.splice(2..2, exif.iter().copied());
    let fields = image(buffer(jpeg), None, [0., 0., 20., 40.]);
    let (doc, _) = convert(vec![element(IMAGE, 1, fields)]);
    let BlockKind::Image(image) = &block(&doc, 1).kind else {
        panic!()
    };
    assert_eq!(image.source_size, [20, 40]);
}

#[test]
fn missing_media_is_kept_when_the_size_is_stored() {
    let kept = image(missing(), Some([10., 10.]), [0., 0., 10., 10.]);
    let lost = image(missing(), None, [0., 0., 10., 10.]);
    let (doc, report) = convert(vec![element(IMAGE, 1, kept), element(IMAGE, 2, lost)]);
    assert!(matches!(block(&doc, 1).kind, BlockKind::Image(_)));
    assert!(doc.find_block(id(2)).is_none());
    assert!(has(&report, What::Unreadable("size of missing media")));
}

#[test]
fn an_image_the_editor_cannot_decode_is_kept_and_reported() {
    let fields = image(buffer(b"BM123".to_vec()), Some([4., 4.]), [0., 0., 4., 4.]);
    let (doc, report) = convert(vec![element(IMAGE, 1, fields)]);
    assert!(doc.find_block(id(1)).is_some());
    assert!(has(&report, What::NotShown("image format")));
}

fn formula(n: u32, src: &str) -> MapPrelim {
    element(LATEX, n, [("latex", src.into()), ("offsetY", 100.0.into())])
}

#[test]
fn a_formula_keeps_its_glyph_size_in_the_middle_of_tauris_box() {
    let long = "x".repeat(5000);
    let (doc, report) = convert(vec![
        formula(1, "x"),
        formula(2, r"\sum_{i=0}^{n} i^2"),
        formula(3, ""),
        formula(4, &long),
    ]);
    // Natural sizes and Tauri box heights measured in Chrome and RaTeX.
    for (n, [w, h], line) in [(1, [9.14, 6.89], 24.), (2, [37.69, 49.43], 60.)] {
        let ink = [w * 1.21, h * 1.21];
        let y = 100. + (line - ink[1]) / 2.;
        close(&block(&doc, n).rect, &[0., y, ink[0], ink[1]]);
    }
    close(&block(&doc, 3).rect, &[0., 100., 140., 44.]);
    assert!(matches!(&block(&doc, 4).kind, BlockKind::Latex { src, .. } if *src == long));
    assert!(has(&report, What::NotShown("formula")));
}

#[test]
fn a_recording_keeps_its_transcript_and_creator() {
    let segments = r#"[{"startSeconds":1,"endSeconds":2,"text":" one "},
        {"startSeconds":1,"endSeconds":1.5,"text":"two"},
        {"startSeconds":-1,"endSeconds":0.5,"text":"zero"},
        {"startSeconds":"3","endSeconds":4,"text":"dropped"}]"#;
    let (mut doc, report) = convert(vec![element(
        AUDIO,
        1,
        [
            ("audioData", buffer(b"OggS rest".to_vec())),
            ("duration", f64::NAN.into()),
            ("transcriptSegments", json(segments)),
            ("creatorPeerId", "device".into()),
            ("transcribingPeerId", "other".into()),
        ],
    )]);
    let BlockKind::Audio { blob, transcript } = &block(&doc, 1).kind else {
        panic!()
    };
    assert!(blob.is_some());
    let text: Vec<_> = transcript.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(text, ["zero", "one", "two"]);
    assert_eq!(doc.audio_claim(id(1)), None);
    assert!(!report.notes.iter().any(|n| matches!(n.what, What::Lost(_))));
    assert!(!doc.is_local_audio(id(1)));
    doc.set_peer_id("device");
    assert!(doc.is_local_audio(id(1)));
}

#[test]
fn an_empty_slot_keeps_its_claim_and_belongs_to_no_made_up_device() {
    let (mut doc, _) = convert(vec![
        element(AUDIO, 1, [("transcribingPeerId", "other".into())]),
        element(AUDIO, 2, [("audioData", missing())]),
    ]);
    assert_eq!(doc.audio_claim(id(1)).as_deref(), Some("other"));
    assert!(!doc.is_local_audio(id(1)));
    doc.set_peer_id("");
    assert!(!doc.is_local_audio(id(1)));
    assert!(matches!(
        &block(&doc, 2).kind,
        BlockKind::Audio { blob: Some(_), .. }
    ));
}

#[test]
fn saved_output_is_shown_or_kept_as_it_was() {
    let good = r#"{"language":"python","items":[{"kind":"display","data":{"n":3},"metadata":{}}],
        "result":{"exitCode":0,"durationMs":12,"error":null,"cancelled":false}}"#;
    let unknown = r#"{"language":"cobol","items":[],"dropped":0,"result":null}"#;
    let (doc, report) = convert(vec![
        element(OUTPUT, 1, [("savedOutput", json(good))]),
        element(OUTPUT, 2, [("savedOutput", json(unknown))]),
        element(
            OUTPUT,
            3,
            [("frameUuid", uuid(7).into()), ("blockId", uuid(8).into())],
        ),
        element(OUTPUT, 4, [("frameUuid", uuid(7).into())]),
    ]);
    let source = |n| match &block(&doc, n).kind {
        BlockKind::CodeOutput { source, .. } => source.clone(),
        _ => panic!(),
    };
    assert!(matches!(source(1), OutputSource::Snapshot(o) if o.items.len() == 1));
    let pinned = OutputSource::Empty {
        placement: OutputPlacement::Pinned,
    };
    assert_eq!(source(2), pinned);
    assert!(doc.encode().windows(5).any(|w| w == b"cobol"));
    assert!(matches!(source(3), OutputSource::Live { node, .. } if node == id(8)));
    assert!(matches!(source(4), OutputSource::Empty { .. }));
    assert!(has(&report, What::Lost("output link")));
    assert!(!has(&report, What::Lost("saved output fields")));
}

#[test]
fn a_widget_over_the_writer_limits_is_copied_whole() {
    let html = "é".repeat(400_000);
    let (doc, _) = convert(vec![element(
        WIDGET,
        1,
        [("html", html.as_str().into()), ("state", "{broken".into())],
    )]);
    let BlockKind::Widget {
        html: got, state, ..
    } = &block(&doc, 1).kind
    else {
        panic!()
    };
    assert_eq!(**got, *html);
    assert_eq!(state.as_deref(), Some("{broken"));
}

/// A JPEG whose EXIF orientation turns it by a quarter.
fn turned(w: u32, h: u32) -> Vec<u8> {
    let plain = encoded(w, h, ImageFormat::Jpeg);
    let exif = b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
    let length = (exif.len() as u16 + 2).to_be_bytes();
    [&plain[..2], &[0xff, 0xe1], &length, exif, &plain[2..]].concat()
}

#[test]
fn a_photo_stored_with_its_unturned_size_is_not_stretched() {
    // Tauri's OneNote import stores 40 × 20 for a photo that is drawn 20 × 40.
    let photo = buffer(turned(40, 20));
    let fields = image(photo, Some([40., 20.]), [0., 0., 40., 20.]);
    let (doc, report) = verified(vec![element(IMAGE, 1, fields)], &Files::default());
    let block = block(&doc, 1);
    let BlockKind::Image(image) = &block.kind else {
        panic!()
    };
    assert_eq!(image.source_size, [20, 40]);
    close(&image.crop, &[0., 0., 20., 20.]);
    close(&block.rect[2..], &[20., 20.]);
    assert!(has(&report, What::Repaired("natural size")));
}

#[test]
fn transcript_segments_keep_their_order_when_starts_are_equal() {
    let segments = r#"[
        {"startSeconds": 1, "endSeconds": 2, "text": "a"},
        {"startSeconds": 1, "endSeconds": 1, "text": "b"},
        {"startSeconds": 1, "endSeconds": 0.5, "text": "c"},
        {"startSeconds": -1, "endSeconds": 3, "text": "first"}
    ]"#;
    for _ in 0..10 {
        let fields = [
            ("audioData", buffer(b"OggS".to_vec())),
            ("mimeType", "audio/ogg".into()),
            ("transcriptSegments", json(segments)),
        ];
        let (doc, report) = verified(vec![element(AUDIO, 1, fields)], &Files::default());
        let BlockKind::Audio { transcript, .. } = &block(&doc, 1).kind else {
            panic!()
        };
        let texts: Vec<_> = transcript.iter().map(|s| &*s.text).collect();
        assert_eq!(texts, ["first", "a", "b", "c"]);
        assert!(has(&report, What::Repaired("transcript times")));
    }
}

#[test]
fn a_field_tauri_no_longer_reads_is_reported() {
    let old = [("transcript", "hello".into()), ("later", Any::Null)];
    let (_, report) = convert(vec![
        element(AUDIO, 1, old),
        element(LATEX, 2, [("latex", "x".into()), ("later", 1.0.into())]),
    ]);
    let noted: Vec<_> = (report.notes.iter())
        .filter(|n| matches!(n.what, What::Undecided(_)))
        .map(|n| (n.element, n.what.clone()))
        .collect();
    assert_eq!(
        noted,
        [
            (Some(id(1)), What::Undecided("old transcript")),
            (Some(id(2)), What::Undecided("unknown field")),
        ]
    );
}

#[test]
fn only_a_web_address_is_kept_as_the_source_of_an_image() {
    for (url, kept) in [
        ("HTTPS://a.b/c", true),
        ("javascript:alert(1)", false),
        ("http:é", false),
    ] {
        let data = buffer(encoded(4, 4, ImageFormat::Png));
        let mut fields = image(data, Some([4., 4.]), [0., 0., 4., 4.]);
        fields.push(("sourceUrl", url.into()));
        let (doc, report) = convert(vec![element(IMAGE, 1, fields)]);
        let BlockKind::Image(image) = &block(&doc, 1).kind else {
            panic!()
        };
        assert_eq!(image.source_url.as_deref(), kept.then_some(url));
        assert_eq!(has(&report, What::Repaired("sourceUrl")), !kept);
    }
}
