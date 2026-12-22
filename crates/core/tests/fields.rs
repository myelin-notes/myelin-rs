//! Persisted fields after a reload and an incremental sync.

mod common;

use common::*;
use myelin_core::{
    block::{AudioSource, BlockId, BlockKind, Layout, LineSpacing, Page, Preset, Segment},
    doc::{Document, ElementHandle, TextFace},
    node::{Kind, MarkEdit, Marks, NodeData, Pos},
    stroke::pack_stroke,
};

/// Applies `edit` to `a`, then checks the reloaded document and a replica fed only the new updates.
fn persisted(a: &mut Document, edit: impl FnOnce(&mut Document), check: impl Fn(&Document)) {
    let mut b = Document::load(&a.encode()).unwrap();
    let seen = b.session(Document::FORMAT).unwrap().state_vector();
    edit(a);
    let update = a.session(Document::FORMAT).unwrap().update_since(&seen);
    b.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    check(&Document::load(&a.encode()).unwrap());
    check(&b);
}

#[test]
fn a_moved_stroke_keeps_its_offset() {
    let mut a = Document::new();
    let layer = a.add_layer();
    a.add_stroke(layer, &pack_stroke(&[[10., 20., 1.], [40., 20., 1.]], 1));
    let stroke = ElementHandle::Stroke { layer, index: 0 };
    let [x, y, w, h] = a.bounds(&stroke).unwrap();
    persisted(
        &mut a,
        |d| assert_eq!(d.translate_strokes(layer, &[0], [5.5, -3.25]), 1),
        |d| assert_eq!(d.bounds(&stroke), Some([x + 5.5, y - 3.25, w, h])),
    );
}

#[test]
fn a_text_boxs_face_persists() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let text = BlockKind::Text {
        text: "hi".into(),
        size: 24.,
        color: 0,
    };
    let face = TextFace {
        family: Some("serif".into()),
        bold: false,
        italic: true,
    };
    let id = a
        .add_text_block(layer, [0., 0., 100., 40.], text, &face)
        .unwrap();
    persisted(&mut a, |_| {}, |d| assert_eq!(d.text_face(id), face));
    persisted(
        &mut a,
        |d| {
            assert!(d.style_text_block(id, &MarkEdit::Family(Some("monospace".into()))));
            assert!(d.style_text_block(id, &MarkEdit::Italic(false)));
        },
        |d| {
            let face = d.text_face(id);
            assert_eq!(
                (face.family.as_deref(), face.italic),
                (Some("monospace"), false)
            );
        },
    );
}

#[test]
fn page_frame_settings_persist() {
    let (mut a, id) = new_page(&["kept"]);
    for settings in [
        Page {
            name: "Lab notes".into(),
            layout: Layout::Continuous,
            page_numbers: true,
            line_spacing: LineSpacing::Double,
            margin: 96.,
            ..Page::preset(Preset::Letter)
        },
        Page {
            page_h: 900.,
            ..Page::custom()
        },
    ] {
        persisted(
            &mut a,
            |d| d.set_kind(id, BlockKind::Page(settings.clone())),
            |d| {
                let p = page(d, id);
                assert_eq!(
                    (&p.name, p.preset, p.page_h, p.margin, p.layout),
                    (
                        &settings.name,
                        settings.preset,
                        settings.page_h,
                        settings.margin,
                        settings.layout
                    )
                );
                assert_eq!(
                    (p.page_numbers, p.line_spacing),
                    (settings.page_numbers, settings.line_spacing)
                );
                assert_eq!(texts(d, id), ["kept"]);
            },
        );
    }
}

fn kinds(d: &Document, id: BlockId) -> Vec<Kind> {
    d.nodes(id).iter().map(|n| n.kind.clone()).collect()
}

#[test]
fn page_node_kinds_and_their_attributes_persist() {
    let (mut a, id) = new_page(&[]);
    let quote = |callout: Option<&str>| Kind::Quote {
        callout: callout.map(Into::into),
    };
    let mut expected = vec![
        Kind::Heading(3),
        Kind::Bullet { level: 2 },
        Kind::Ordered { level: 1, start: 7 },
        Kind::Task {
            level: 2,
            checked: true,
        },
        quote(Some("warning")),
        Kind::Code {
            lang: "rust".into(),
        },
        Kind::Math,
        Kind::Rule,
        Kind::Break,
    ];
    persisted(
        &mut a,
        |d| {
            for (i, kind) in expected.iter().enumerate() {
                let text = if kind.is_text() { "x" } else { "" };
                d.insert_node(id, i, NodeData::plain(kind.clone(), text))
                    .unwrap();
            }
        },
        |d| {
            assert_eq!(kinds(d, id), expected);
            assert_eq!(d.nodes(id)[6].text, "x", "math source");
        },
    );
    let changes = [
        (0, Kind::Heading(2)),
        (
            3,
            Kind::Task {
                level: 3,
                checked: false,
            },
        ),
        (4, quote(Some("tip"))),
        (
            5,
            Kind::Code {
                lang: "python".into(),
            },
        ),
    ];
    for (i, kind) in &changes {
        expected[*i] = kind.clone();
    }
    persisted(
        &mut a,
        |d| {
            for (i, kind) in changes {
                d.set_node_kind(id, i, kind).unwrap();
            }
        },
        |d| assert_eq!(kinds(d, id), expected),
    );
}

#[test]
fn figure_source_alt_formula_and_decoration_marks_persist() {
    let (mut a, id) = new_page(&["under strike code"]);
    let figure = Kind::Figure {
        src: "https://example.com/a.png".into(),
        alt: "A plot".into(),
        width: None,
        aspect: None,
        caption: Box::new(NodeData::new(Kind::Para)),
    };
    let at = |node, at| Pos { node, at };
    persisted(
        &mut a,
        |d| {
            for (from, to, edit) in [
                (0, 5, MarkEdit::Underline(true)),
                (6, 12, MarkEdit::Strike(true)),
                (13, 17, MarkEdit::Code(true)),
            ] {
                d.set_marks(id, at(0, from), at(0, to), &edit).unwrap();
            }
            d.insert_object(id, at(0, 17), "x^2").unwrap();
            d.insert_node(id, 1, NodeData::new(figure.clone())).unwrap();
        },
        |d| {
            let node = &d.nodes(id)[0];
            let mut from = 0;
            let marked: Vec<_> = node
                .marks
                .iter()
                .filter_map(|(len, m)| {
                    let run = &node.text[from..from + len];
                    from += len;
                    (*m != Marks::default()).then_some((run, m.underline, m.strike, m.code))
                })
                .collect();
            assert_eq!(
                marked,
                [
                    ("under", true, false, false),
                    ("strike", false, true, false),
                    ("code", false, false, true)
                ]
            );
            assert_eq!(node.objects, [(17, "x^2".to_string())]);
            assert_eq!(kinds(d, id)[1], figure);
        },
    );
    persisted(
        &mut a,
        |d| {
            d.set_figure(id, 1, "https://example.com/b.png", "Another", "")
                .unwrap();
            d.set_object(id, 0, 17, "y_1").unwrap();
        },
        |d| {
            assert!(matches!(&kinds(d, id)[1], Kind::Figure { src, alt, .. }
                if src == "https://example.com/b.png" && alt == "Another"));
            assert_eq!(d.nodes(id)[0].objects, [(17, "y_1".to_string())]);
        },
    );
}

fn audio_block(d: &mut Document) -> BlockId {
    let layer = d.add_layer();
    d.add_block(
        layer,
        [0., 0., 280., 64.],
        BlockKind::Audio {
            blob: None,
            transcript: Vec::new(),
        },
    )
    .unwrap()
}

#[test]
fn a_transcription_claim_persists_until_a_transcript_and_stays_outside_undo() {
    let mut a = Document::new();
    a.set_peer_id("laptop");
    let id = audio_block(&mut a);
    a.enable_canvas_history();
    let claim = |d: &Document| d.audio_claim(id).map(|c| c.to_string());
    persisted(
        &mut a,
        |d| {
            assert!(d.claim_audio_transcription(id));
            assert!(!d.canvas_undo(false), "a claim is not an undo step");
        },
        |d| assert_eq!(claim(d).as_deref(), Some("laptop")),
    );

    let blob = a.blobs.insert(std::sync::Arc::from(&b"speech"[..]));
    assert!(a.set_audio_source(
        id,
        AudioSource {
            blob: blob.clone(),
            codec: "encoded".into(),
            mime_type: "audio/mpeg".into(),
            file_name: "a.mp3".into(),
            duration: 1.,
        }
    ));
    // Only the claiming device may give it up.
    let mut other = Document::load(&a.encode()).unwrap();
    other.set_peer_id("phone");
    assert!(!other.release_audio_transcription(id));

    persisted(
        &mut a,
        |d| assert!(d.release_audio_transcription(id)),
        |d| assert_eq!(claim(d), None),
    );
    assert!(a.claim_audio_transcription(id));
    let said = Segment {
        start: 0.,
        end: 1.,
        text: "hello".into(),
    };
    persisted(
        &mut a,
        |d| assert!(d.publish_audio_transcript(id, &blob, std::slice::from_ref(&said))),
        |d| {
            assert_eq!(claim(d), None);
            assert_eq!(d.audio_transcript(id)[0].segment, said);
        },
    );
    assert!(
        !a.claim_audio_transcription(id),
        "nothing left to transcribe"
    );
    // Undo reaches the import, never the transcript that landed after it.
    assert!(a.canvas_undo(false));
    assert!(a.canvas_undo(true));
    assert_eq!(a.audio_transcript(id)[0].segment, said);
    assert_eq!(claim(&a), None);
}

#[test]
fn a_locked_or_malformed_claim_is_refused_and_a_paste_drops_it() {
    use yrs::{Any, Map, Out, ReadTxn, Transact};

    let mut a = Document::new();
    a.set_peer_id("laptop");
    let id = audio_block(&mut a);
    let block = ElementHandle::Block(id);
    assert!(a.set_locked(&block, true));
    assert!(!a.claim_audio_transcription(id));
    assert!(a.set_locked(&block, false));
    assert!(a.claim_audio_transcription(id));
    assert!(a.set_locked(&block, true));
    assert!(!a.release_audio_transcription(id));
    assert!(a.set_locked(&block, false));

    let copied = a.copy_elements(std::slice::from_ref(&block), &Default::default());
    let layer = a.layers()[0].id;
    let pasted = a.paste_elements(&copied, layer, [10., 10.]);
    let [ElementHandle::Block(copy)] = pasted[..] else {
        panic!("{pasted:?}")
    };
    assert_eq!(
        (a.audio_claim(copy), a.audio_claim(id).is_some()),
        (None, true)
    );

    for bad in [Any::from(""), Any::from(7.0), Any::Null] {
        let raw = yrs::Doc::new();
        let buckets = raw.get_or_insert_map("buckets");
        raw.transact_mut()
            .apply_update(
                yrs::updates::decoder::Decode::decode_v1(&a.encode()[Document::FORMAT.len()..])
                    .unwrap(),
            )
            .unwrap();
        let before = raw.transact().state_vector();
        {
            let mut txn = raw.transact_mut();
            let Some(Out::YMap(bucket)) = buckets
                .iter(&txn)
                .map(|(_, v)| v)
                .find(|v| matches!(v, Out::YMap(m) if m.get(&txn, "blocks").is_some()))
            else {
                panic!("no bucket")
            };
            let Some(Out::YMap(blocks)) = bucket.get(&txn, "blocks") else {
                panic!("no blocks")
            };
            let Some(Out::YMap(map)) = blocks.get(&txn, &id.to_string()) else {
                panic!("no block")
            };
            map.insert(&mut txn, "transcribingPeerId", bad.clone());
        }
        let update = yrs::ReadTxn::encode_state_as_update_v1(&raw.transact(), &before);
        let mut read = Document::load(&a.encode()).unwrap();
        read.session(Document::FORMAT)
            .unwrap()
            .apply_update(&update)
            .unwrap();
        assert_eq!(read.audio_claim(id), None, "{bad:?}");
    }
}
