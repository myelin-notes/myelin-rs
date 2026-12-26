mod common;

use common::KEYS;
use myelin_core::{
    block::{
        AudioSource, BlockKind, ImageBlock, OutputPlacement, OutputSource, Page, Preset,
        Segment, Sizing,
    },
    doc::{Document, ElementHandle},
    node::{Kind, NodeData},
    shape::Shape,
};
use yrs::{Any, Doc, In, Map, MapPrelim, ReadTxn, StateVector, Transact};

fn text(s: &str) -> BlockKind {
    BlockKind::Text {
        text: s.into(),
        size: 24.0,
        color: 2,
    }
}

fn latex() -> BlockKind {
    BlockKind::Latex {
        src: "x^2".into(),
        color: 0,
    }
}

#[test]
fn round_trip_all_kinds() {
    let mut d = Document::new();
    let l = d.add_layer();
    let pdf = BlockKind::Pdf {
        blob: d.blobs.insert(b"pdf".to_vec().into()),
        pages: vec![[612.0, 792.0], [595.0, 842.0]],
    };
    let transcript = vec![
        Segment {
            start: 0.0,
            end: 1.5,
            text: "hello".into(),
        },
        Segment {
            start: 1.5,
            end: 3.0,
            text: "wörld".into(),
        },
    ];
    let recording = d.blobs.insert(b"speech".to_vec().into());
    let ids = [
        d.add_block(l, [1.0, 2.0, 30.0, 4.0], text("hi")).unwrap(),
        d.add_block(l, [5.0, 6.0, 70.0, 8.0], latex()).unwrap(),
        d.add_block(l, [9.0, 10.0, 110.0, 12.0], pdf.clone())
            .unwrap(),
        d.add_block(
            l,
            [0.0, 0.0, 280.0, 64.0],
            BlockKind::Audio {
                blob: None,
                transcript: vec![],
            },
        )
        .unwrap(),
    ];
    assert!(d.set_audio_source(
        ids[3],
        AudioSource {
            blob: recording.clone(),
            codec: "opus".into(),
            mime_type: "audio/webm".into(),
            file_name: "a.webm".into(),
            duration: 3.0,
        }
    ));
    assert!(d.publish_audio_transcript(ids[3], &recording, &transcript));
    let audio = BlockKind::Audio {
        blob: Some(recording),
        transcript,
    };
    d.set_kind(ids[0], text("edited"));
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.blocks(l), d.blocks(l));
    assert_eq!(
        loaded.blocks(l).iter().map(|e| e.id).collect::<Vec<_>>(),
        [ids[2], ids[0], ids[1], ids[3]]
    );
    assert_eq!(loaded.blocks(l)[1].kind, text("edited"));
    assert_eq!(loaded.blocks(l)[0].kind, pdf);
    assert_eq!(loaded.blocks(l)[3].kind, audio);
}

#[test]
fn loaded_doc_adds_above_existing_blocks() {
    let mut d = Document::new();
    let l = d.add_layer();
    d.add_block(l, [0.0; 4], text("a"));
    let mut loaded = Document::load(&d.encode()).unwrap();
    let b = loaded.add_block(l, [0.0; 4], text("b")).unwrap();
    assert_eq!(loaded.blocks(l).last().unwrap().id, b);
    let again = Document::load(&loaded.encode()).unwrap();
    assert_eq!(again.blocks(l).last().unwrap().id, b);
}

#[test]
fn removing_layer_drops_blocks() {
    let mut d = Document::new();
    let (a, b) = (d.add_layer(), d.add_layer());
    let ea = d.add_block(a, [0.0; 4], text("a")).unwrap();
    d.add_block(b, [0.0; 4], text("b"));
    d.remove_layer(a);
    assert!(d.find_block(ea).is_none());
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(
        loaded
            .layers()
            .iter()
            .map(|l| loaded.blocks(l.id).len())
            .sum::<usize>(),
        1
    );
}

#[test]
fn malformed_blocks_are_skipped() {
    let yd = Doc::new();
    let layers = yd.get_or_insert_map("layers");
    let buckets = yd.get_or_insert_map("buckets");
    {
        let mut txn = yd.transact_mut();
        let any = |a: Any| In::from(a);
        let el = |fields: &[(&str, Any)]| {
            MapPrelim::from_iter(fields.iter().map(|(k, v)| (k.to_string(), any(v.clone()))))
        };
        let good = [
            ("kind", "latex".into()),
            ("x", 1.0.into()),
            ("y", 1.0.into()),
            ("w", 5.0.into()),
            ("h", 5.0.into()),
            ("src", "a".into()),
        ];
        layers.insert(&mut txn, KEYS[9], MapPrelim::default());
        let bucket = buckets.insert(&mut txn, KEYS[9], MapPrelim::default());
        let blocks = bucket.insert(&mut txn, "blocks", MapPrelim::default());
        blocks.insert(&mut txn, KEYS[0], el(&good));
        blocks.insert(
            &mut txn,
            KEYS[2],
            el(&[("kind", "video".into()), ("x", 0.0.into())]),
        );
        blocks.insert(
            &mut txn,
            KEYS[3],
            el(&[
                ("kind", "latex".into()),
                ("x", f64::NAN.into()),
                ("y", 0.0.into()),
                ("w", 1.0.into()),
                ("h", 1.0.into()),
                ("src", "".into()),
            ]),
        );
        blocks.insert(
            &mut txn,
            KEYS[4],
            el(&[
                ("kind", "latex".into()),
                ("x", 0.0.into()),
                ("y", 0.0.into()),
                ("w", (-1.0).into()),
                ("h", 1.0.into()),
                ("src", "".into()),
            ]),
        );
        blocks.insert(
            &mut txn,
            KEYS[5],
            el(&[
                ("kind", "pdf".into()),
                ("x", 0.0.into()),
                ("y", 0.0.into()),
                ("w", 1.0.into()),
                ("h", 1.0.into()),
                ("blob", "b".into()),
                ("pages", Any::Buffer(vec![0u8; 5].into())),
            ]),
        );
        blocks.insert(&mut txn, KEYS[6], In::from(Any::from(3.0)));
    }
    let bytes = [
        b"MYELIN\x01\x01".as_slice(),
        &yd.transact()
            .encode_state_as_update_v1(&StateVector::default()),
    ]
    .concat();
    let d = Document::load(&bytes).unwrap();
    let ids: Vec<_> = d
        .blocks(KEYS[9].parse().unwrap())
        .iter()
        .map(|e| e.id.to_string())
        .collect();
    assert_eq!(ids, [KEYS[0]]);
}

#[test]
fn hit_picks_topmost_visible() {
    let mut d = Document::new();
    let (lo, hi) = (d.add_layer(), d.add_layer());
    let a = d.add_block(lo, [0.0, 0.0, 50.0, 50.0], text("a")).unwrap();
    let b = d.add_block(lo, [0.0, 0.0, 50.0, 50.0], text("b")).unwrap();
    let top = d.add_block(hi, [0.0, 0.0, 20.0, 20.0], latex()).unwrap();
    let hit = |d: &Document, p, accept: fn(&BlockKind) -> bool| d.hit(p, 0.0, false, accept);
    let p = [10.0, 10.0];
    assert_eq!(hit(&d, p, |_| true), Some(ElementHandle::Block(top)));
    assert_eq!(
        hit(&d, [30.0, 30.0], |_| true),
        Some(ElementHandle::Block(b))
    );
    assert_eq!(
        hit(&d, p, |k| matches!(k, BlockKind::Text { .. })),
        Some(ElementHandle::Block(b))
    );
    d.set_visible(hi, false);
    assert_eq!(hit(&d, p, |_| true), Some(ElementHandle::Block(b)));
    d.remove(&ElementHandle::Block(b));
    assert_eq!(hit(&d, p, |_| true), Some(ElementHandle::Block(a)));
}

#[test]
fn earlier_text_stays_above_later_pdf() {
    let mut d = Document::new();
    let l = d.add_layer();
    let top = d.add_block(l, [0.0, 0.0, 50.0, 50.0], text("a")).unwrap();
    let pdf = BlockKind::Pdf {
        blob: "b1".repeat(32).into(),
        pages: vec![[10.0, 10.0]],
    };
    let back = d.add_block(l, [20.0, 20.0, 50.0, 50.0], pdf).unwrap();
    assert_eq!(
        d.hit([60., 60.], 0., false, |_| true),
        Some(ElementHandle::Block(back))
    );
    assert_eq!(
        d.hit([30.0, 30.0], 0.0, false, |_| true),
        Some(ElementHandle::Block(top))
    );
}

#[test]
fn background_bands_follow_layers_concurrent_inserts_and_kind_changes() {
    use myelin_core::block::Page;
    let mut a = Document::new();
    let lower = a.add_layer();
    let upper = a.add_layer();
    let rect = [0., 0., 100., 100.];
    let pdf = || BlockKind::Pdf {
        blob: "b1".repeat(32).into(),
        pages: vec![[10., 10.]],
    };
    let front = a.add_block(lower, rect, text("front")).unwrap();
    let frame = a
        .add_block(lower, rect, BlockKind::Page(Page::custom()))
        .unwrap();
    let top = a.add_block(upper, rect, pdf()).unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    let back = a.add_block(lower, rect, pdf()).unwrap();
    let next = b.add_block(lower, rect, latex()).unwrap();
    common::sync(&mut a, &mut b);
    let check = |doc: &Document, ids| {
        assert_eq!(
            doc.blocks(lower).iter().map(|b| b.id).collect::<Vec<_>>(),
            ids
        );
        assert_eq!(
            doc.hit([10., 10.], 0., false, |_| true),
            Some(ElementHandle::Block(top))
        );
    };
    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        check(doc, [frame, back, front, next]);
    }
    a.set_kind(front, pdf());
    check(&a, [front, frame, back, next]);
    {
        let from = a.session(Document::FORMAT).unwrap();
        let mut to = b.session(Document::FORMAT).unwrap();
        let delta = from.update_since(&to.state_vector());
        to.apply_update(&delta).unwrap();
        to.apply_update(&delta).unwrap();
    }
    check(&b, [front, frame, back, next]);
    b.set_kind(front, text("restored"));
    common::sync(&mut a, &mut b);
    for doc in [&a, &b, &Document::load(&b.encode()).unwrap()] {
        check(doc, [frame, back, front, next]);
    }
}

#[test]
fn image_crop_and_flag_references_survive_peer_projection_and_reload() {
    use myelin_core::{block::ImageBlock, repository::manifest::Settings};
    let mut local = Document::new();
    let layer = local.add_layer();
    let blob = local.blobs.insert(b"original image bytes".to_vec().into());
    let mut image = ImageBlock {
        blob,
        source_size: [400, 300],
        crop: [12.25, 20.5, 100.5, 60.75],
        source_url: Some("https://example.test/source-image".into()),
    };
    let image_id = local
        .add_block(layer, [8., 16., 50., 30.], BlockKind::Image(image.clone()))
        .unwrap();
    let flag_kind = BlockKind::Flag {
        type_id: "review-reminder".into(),
        label: "Review 📝".into(),
    };
    let flag = local
        .add_block(layer, [100., 20., 20., 20.], flag_kind.clone())
        .unwrap();
    let mut peer = Document::load(&local.encode()).unwrap();

    image.crop[0] += 0.5;
    local.set_kind(image_id, BlockKind::Image(image.clone()));
    peer.apply_snapshot(&local.encode()).unwrap();
    for doc in [&peer, &Document::load(&peer.encode()).unwrap()] {
        assert_eq!(
            doc.find_block(image_id).unwrap().1.kind,
            BlockKind::Image(image.clone())
        );
        assert_eq!(
            doc.find_block(image_id).unwrap().1.rect,
            [8., 16., 50., 30.]
        );
        assert_eq!(doc.find_block(flag).unwrap().1.kind, flag_kind);
    }
    assert_eq!(image.crop_uv().unwrap()[0], 12.75 / 400.);
    image.crop[2] = 500.;
    let before = peer.encode();
    peer.set_kind(image_id, BlockKind::Image(image));
    assert_eq!(peer.encode(), before);

    let mut settings = Settings::default();
    settings.flag_types = serde_json::json!([{ "id": "default" }]);
    assert_eq!(
        settings.resolve_flag_type("review-reminder").unwrap()["id"],
        "default"
    );
    settings.flag_types = serde_json::json!([{ "id": "default" }, { "id": "review-reminder" }]);
    assert_eq!(
        settings.resolve_flag_type("review-reminder").unwrap()["id"],
        "review-reminder"
    );
    assert_eq!(peer.encode(), before);
}

#[test]
fn standalone_text_merges_unicode_and_independent_formatting() {
    use myelin_core::node::MarkEdit;

    let mut left = Document::new();
    let layer = left.add_layer();
    let id = left
        .add_block(layer, [0., 0., 100., 35.], text("é🖋z"))
        .unwrap();
    let mut right = Document::load(&left.encode()).unwrap();
    assert!(left.edit_text_block(id, 0..0, "λ\n"));
    assert!(right.format_text_block(id, 2..6, &MarkEdit::Bold(true)));
    assert!(!right.edit_text_block(id, 3..4, "invalid byte boundary"));

    let local = left.encode();
    left.apply_snapshot(&right.encode()).unwrap();
    right.apply_snapshot(&local).unwrap();
    for doc in [&left, &right, &Document::load(&left.encode()).unwrap()] {
        assert_eq!(doc.find_block(id).unwrap().1.kind, text("λ\né🖋z"));
        let runs = doc.text_block_runs(id).unwrap();
        assert_eq!(
            runs.iter().map(|(s, _)| s.as_str()).collect::<String>(),
            "λ\né🖋z"
        );
        assert_eq!(
            runs.iter()
                .filter(|(_, marks)| marks.bold)
                .map(|(s, _)| s.as_str())
                .collect::<String>(),
            "🖋"
        );
    }

    // Insertion after the bold character inherits its marks.
    left.set_kind(id, text("λ\né🖋fin"));
    let runs = left.text_block_runs(id).unwrap();
    assert_eq!(
        runs.iter()
            .filter(|(_, marks)| marks.bold)
            .map(|(s, _)| s.as_str())
            .collect::<String>(),
        "🖋fin"
    );
}

#[test]
fn audio_source_keeps_original_media_through_caption_updates_and_reload() {
    use myelin_core::block::{AudioSource, Segment};

    let mut doc = Document::new();
    let layer = doc.add_layer();
    let id = doc
        .add_block(
            layer,
            [0., 0., 100., 45.],
            BlockKind::Audio {
                blob: None,
                transcript: Vec::new(),
            },
        )
        .unwrap();
    let mut peer = Document::load(&doc.encode()).unwrap();
    let source = AudioSource {
        blob: doc
            .blobs
            .insert(std::sync::Arc::from(&b"original recording"[..])),
        codec: "opus".into(),
        mime_type: "audio/webm;codecs=opus".into(),
        file_name: "field recording.webm".into(),
        duration: 4.125,
    };
    assert!(doc.set_audio_source(id, source.clone()));
    peer.apply_snapshot(&doc.encode()).unwrap();
    let speech = Segment {
        start: 0.5,
        end: 1.25,
        text: "speech".into(),
    };
    assert!(peer.publish_audio_transcript(id, &source.blob, std::slice::from_ref(&speech)));
    let captioned = BlockKind::Audio {
        blob: Some(source.blob.clone()),
        transcript: vec![speech],
    };
    doc.apply_snapshot(&peer.encode()).unwrap();
    for view in [&doc, &peer, &Document::load(&doc.encode()).unwrap()] {
        assert_eq!(view.find_block(id).unwrap().1.kind, captioned);
        assert_eq!(view.audio_source(id), Some(source.clone()));
    }
    assert_eq!(
        &*doc.blobs.get(&source.blob).unwrap(),
        b"original recording"
    );
    let before = doc.encode();
    assert!(!doc.set_audio_source(
        id,
        AudioSource {
            duration: f64::INFINITY,
            ..source
        }
    ));
    assert_eq!(doc.encode(), before);
}

#[test]
fn pdf_original_identities_survive_metadata_edits_and_reload() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc
        .blobs
        .insert(std::sync::Arc::from(&b"first PDF source"[..]));
    let kind = BlockKind::Pdf {
        blob: blob.clone(),
        pages: vec![[100., 150.], [200., 250.]],
    };
    let first = doc
        .add_block(layer, [0., 0., 100., 400.], kind.clone())
        .unwrap();
    let copy = doc.add_block(layer, [0., 0., 100., 400.], kind).unwrap();
    let originals = doc.pdf_original_pages(first).unwrap();
    assert_eq!(originals[0].source_index, 0);
    assert_eq!(originals[1].source_index, 1);
    assert_ne!(doc.pdf_original_pages(copy).unwrap()[0].id, originals[0].id);
    doc.set_kind(
        first,
        BlockKind::Pdf {
            blob,
            pages: vec![[110., 155.], [200., 250.]],
        },
    );
    let peer = Document::load(&doc.encode()).unwrap();
    let edited = peer.pdf_original_pages(first).unwrap();
    assert_eq!(edited[0].id, originals[0].id);
    assert_eq!(edited[0].size, [110., 155.]);
    let new_blob = doc
        .blobs
        .insert(std::sync::Arc::from(&b"replacement PDF source"[..]));
    doc.set_kind(
        first,
        BlockKind::Pdf {
            blob: new_blob,
            pages: vec![[110., 155.]],
        },
    );
    let replacement = doc.pdf_original_pages(first).unwrap();
    assert_eq!(replacement.len(), 1);
    assert_ne!(replacement[0].id, originals[0].id);
}

#[test]
fn shared_captions_merge_and_stay_with_their_recording() {
    use myelin_core::block::{AudioSource, Segment};
    let mut left = Document::new();
    let layer = left.add_layer();
    let id = left
        .add_block(
            layer,
            [0., 0., 100., 40.],
            BlockKind::Audio {
                blob: None,
                transcript: Vec::new(),
            },
        )
        .unwrap();
    let blob = left.blobs.insert(std::sync::Arc::from(&b"audio one"[..]));
    let source = AudioSource {
        blob: blob.clone(),
        duration: 2.,
        codec: "opus".into(),
        mime_type: "audio/webm".into(),
        file_name: "one.webm".into(),
    };
    assert!(left.set_audio_source(id, source.clone()));
    assert!(left.publish_audio_transcript(
        id,
        &blob,
        &[Segment {
            start: 0.5,
            end: 1.5,
            text: "é".into(),
        }]
    ));
    let segment = left.audio_transcript(id)[0].id;
    let mut right = Document::load(&left.encode()).unwrap();
    assert!(left.edit_audio_segment(id, segment, 0..0, "("));
    assert!(right.edit_audio_segment(id, segment, 2..2, ")"));
    let snapshot = left.encode();
    left.apply_snapshot(&right.encode()).unwrap();
    right.apply_snapshot(&snapshot).unwrap();
    let expected = left.audio_transcript(id);
    assert_eq!(expected[0].segment.text, "(é)");
    assert_eq!(expected, right.audio_transcript(id));

    let replacement = left.blobs.insert(std::sync::Arc::from(&b"audio two"[..]));
    assert!(left.set_audio_source(
        id,
        AudioSource {
            blob: replacement,
            ..source.clone()
        }
    ));
    let old = &expected[0].segment;
    assert!(!left.publish_audio_transcript(id, &blob, std::slice::from_ref(old)));
    assert!(right.edit_audio_segment(id, segment, 4..4, "!"));
    left.apply_snapshot(&right.encode()).unwrap();
    assert!(left.audio_transcript(id).is_empty());
    assert!(
        Document::load(&left.encode())
            .unwrap()
            .audio_transcript(id)
            .is_empty()
    );

    // The first recording's captions are still stored, so going back shows them as a reload does.
    assert!(left.set_audio_source(id, source));
    let shown = &left.find_block(id).unwrap().1.kind;
    let reloaded = Document::load(&left.encode()).unwrap();
    assert_eq!(shown, &reloaded.find_block(id).unwrap().1.kind);
    assert!(matches!(shown, BlockKind::Audio { transcript, .. } if transcript.len() == 1));
}

#[test]
fn original_pdf_extraction_validates_page_identity_and_survives_reload() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(std::sync::Arc::from(&b"PDF data"[..]));
    let id = doc
        .add_block(
            layer,
            [0., 0., 40., 50.],
            BlockKind::Pdf {
                blob,
                pages: vec![[40., 50.], [70., 90.]],
            },
        )
        .unwrap();
    let first = doc.pdf_original_pages(id).unwrap()[0].id;
    let second = doc.pdf_original_pages(id).unwrap()[1].id;
    assert!(doc.set_pdf_file_name(id, "original.pdf"));
    let mut peer = Document::load(&doc.encode()).unwrap();
    assert!(doc.set_pdf_extracted_text(id, &[(first, "élan".into())]));
    assert!(peer.set_pdf_extracted_text(id, &[(second, "Second page".into())]));
    doc.apply_snapshot(&peer.encode()).unwrap();
    let loaded = Document::load(&doc.encode()).unwrap();
    assert_eq!(loaded.pdf_file_name(id).as_deref(), Some("original.pdf"));
    assert_eq!(
        loaded.pdf_extracted_text(id, first).as_deref(),
        Some("élan")
    );
    assert_eq!(
        loaded.pdf_extracted_text(id, second).as_deref(),
        Some("Second page")
    );
    let blob = doc.blobs.insert(std::sync::Arc::from(&b"Another PDF"[..]));
    doc.set_kind(
        id,
        BlockKind::Pdf {
            blob,
            pages: vec![[40., 50.]],
        },
    );
    assert!(!doc.set_pdf_extracted_text(id, &[(first, "late extraction".into())]));
    assert!(doc.pdf_extracted_text(id, first).is_none());
}

#[test]
fn every_kind_change_matches_a_reload() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let blob = d.blobs.insert(b"media".to_vec().into());
    let image = BlockKind::Image(ImageBlock {
        blob: blob.clone(),
        source_size: [4, 4],
        crop: [0., 0., 4., 4.],
        source_url: None,
    });
    let kinds = [
        text("hi"),
        latex(),
        image,
        BlockKind::Page(Page::preset(Preset::A4)),
        BlockKind::Pdf {
            blob,
            pages: vec![[10., 10.]],
        },
        BlockKind::Audio {
            blob: None,
            transcript: Vec::new(),
        },
        BlockKind::Flag {
            type_id: "t".into(),
            label: "l".into(),
        },
        BlockKind::CodeOutput {
            source: OutputSource::Empty {
                placement: OutputPlacement::Pinned,
            },
            sizing: Sizing::Manual,
        },
        BlockKind::Shape {
            shape: Shape::Rect,
            color: 1,
            size: 2.,
            dashed: false,
            filled: true,
        },
    ];
    for from in &kinds {
        for to in &kinds {
            let id = d
                .add_block(layer, [0., 0., 100., 100.], from.clone())
                .unwrap();
            d.set_kind(id, to.clone());
            // And back, so what a first visit left behind is read again.
            for _ in 0..2 {
                let loaded = Document::load(&d.encode()).unwrap();
                let seen = |d: &Document| {
                    let mut block = d.find_block(id).unwrap().1.clone();
                    if let BlockKind::Page(page) = &mut block.kind {
                        page.nodes.iter_mut().for_each(|n| n.rev = 0);
                    }
                    block
                };
                assert_eq!(seen(&loaded), seen(&d), "{from:?} {to:?}");
                if matches!(d.find_block(id).unwrap().1.kind, BlockKind::Page(_)) {
                    d.insert_node(id, 0, NodeData::plain(Kind::Para, "n"))
                        .unwrap();
                }
                let now = d.find_block(id).unwrap().1.kind.clone();
                d.set_kind(id, from.clone());
                d.set_kind(id, now);
            }
            d.remove_block(id);
        }
    }
}

#[test]
fn a_kind_that_cannot_hold_the_anchor_drops_it_live() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = BlockKind::Page(Page::preset(Preset::A4));
    let frame = d
        .add_block(layer, [0., 0., 794., 1123.], page.clone())
        .unwrap();
    let id = d.add_block(layer, [10., 10., 40., 40.], latex()).unwrap();
    d.anchor(&ElementHandle::Block(id), frame, 0, [0., 0.], false)
        .unwrap();
    d.set_kind(id, page);
    d.set_kind(id, latex());
    let block = d.find_block(id).unwrap().1;
    assert!(block.anchor.is_none());
    assert_eq!(
        Document::load(&d.encode())
            .unwrap()
            .find_block(id)
            .unwrap()
            .1,
        block
    );
}
