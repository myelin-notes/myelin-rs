use std::collections::HashMap;

use myelin_core::{
    block::{
        AudioSource, BlockKind, ImageBlock, OutputSource, Page, Preset, Segment, Sizing,
        sha256_hex,
    },
    code::{Lang, RunOutput},
    doc::{Document, ElementHandle, HistoryResult, LayerId},
    node::{Kind, MarkEdit, NodeData, Pos},
    shape::Shape,
    stroke::{self, Geometry, HIGHLIGHT, simplify},
};
use yrs::{Any, Doc, Map, MapRef, Out, ReadTxn, Transact, Update, updates::decoder::Decode};

fn line(x: f32, y: f32) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..20).map(|i| [x + i as f32 * 5.0, y, 2.0]).collect();
    simplify(&mut pts, 1)
}

fn all(d: &Document) -> Vec<ElementHandle> {
    let mut out = Vec::new();
    for layer in d.layers() {
        out.extend((0..layer.strokes()).map(|index| ElementHandle::Stroke {
            layer: layer.id,
            index,
        }));
        out.extend(
            d.blocks(layer.id)
                .iter()
                .map(|b| ElementHandle::Block(b.id)),
        );
    }
    out
}

fn copy(d: &Document) -> myelin_core::doc::Clip {
    d.copy_elements(&all(d), &HashMap::new())
}

fn replica(bytes: &[u8]) -> Doc {
    let doc = Doc::new();
    doc.transact_mut()
        .apply_update(Update::decode_v1(&bytes[8..]).unwrap())
        .unwrap();
    doc
}

/// The raw records of a layer's blocks, by kind.
fn records(doc: &Doc, layer: LayerId) -> HashMap<String, (String, MapRef)> {
    let buckets = doc.get_or_insert_map("buckets");
    let txn = doc.transact();
    let Some(Out::YMap(bucket)) = buckets.get(&txn, &layer.to_string()) else {
        panic!()
    };
    let Some(Out::YMap(blocks)) = bucket.get(&txn, "blocks") else {
        return HashMap::new();
    };
    blocks
        .iter(&txn)
        .map(|(id, value)| {
            let Out::YMap(map) = value else { panic!() };
            let Some(Out::Any(Any::String(kind))) = map.get(&txn, "kind") else {
                panic!()
            };
            (kind.to_string(), (id.to_string(), map))
        })
        .collect()
}

fn geometry(d: &Document, layer: LayerId) -> Vec<Geometry> {
    let n = d.layers().iter().find(|l| l.id == layer).unwrap().strokes();
    (0..n)
        .map(|i| d.display_stroke(layer, i).unwrap())
        .collect()
}

fn run_output() -> RunOutput {
    RunOutput {
        language: Lang::Python,
        items: Vec::new(),
        dropped: 3,
        result: None,
    }
}

/// One of every element kind, with the stored fields the typed readers know and one they don't.
fn rich() -> (Document, LayerId) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let blob = d.blobs.insert(b"media".to_vec().into());
    let page = d
        .add_block(
            layer,
            [0., 0., 794., 1123.],
            BlockKind::Page(Page::preset(Preset::A4)),
        )
        .unwrap();
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "abcdef"))
        .unwrap();
    d.set_marks(
        page,
        Pos { node: 0, at: 1 },
        Pos { node: 0, at: 4 },
        &MarkEdit::Bold(true),
    )
    .unwrap();
    d.insert_table(page, 1, 2, 2).unwrap();
    d.add_anchored_stroke(page, &line(100., 200.), 0, [0., 40.], false, 0.)
        .unwrap();
    let text = d
        .add_block(
            layer,
            [900., 0., 100., 30.],
            BlockKind::Text {
                text: "hello".into(),
                size: 24.,
                color: 3,
            },
        )
        .unwrap();
    assert!(d.format_text_block(text, 1..3, &MarkEdit::Italic(true)));
    for kind in [
        BlockKind::Latex {
            src: "x^2".into(),
            color: 2,
        },
        BlockKind::Flag {
            type_id: "t".into(),
            label: "l".into(),
        },
        BlockKind::Shape {
            shape: Shape::Line([[0., 0.], [1., 1.]]),
            color: 4,
            size: 2.,
            dashed: true,
            filled: false,
        },
        BlockKind::Image(ImageBlock {
            blob: blob.clone(),
            source_size: [10, 10],
            crop: [1., 1., 5., 5.],
            source_url: Some("https://example.com/a.png".into()),
        }),
        BlockKind::Audio {
            blob: None,
            transcript: Vec::new(),
        },
        BlockKind::CodeOutput {
            source: OutputSource::Snapshot(run_output()),
            sizing: Sizing::Manual,
        },
        BlockKind::Widget {
            html: "<title>é</title>".into(),
            state: Some(r#"{"n":1}"#.into()),
            sizing: Sizing::Manual,
        },
        BlockKind::Pdf {
            blob: blob.clone(),
            pages: vec![[600., 800.], [600., 800.], [600., 800.]],
        },
    ] {
        d.add_block(layer, [900., 50., 100., 100.], kind).unwrap();
    }
    let find = |d: &Document, f: fn(&BlockKind) -> bool| {
        d.blocks(layer).iter().find(|b| f(&b.kind)).unwrap().id
    };
    let audio = find(&d, |k| matches!(k, BlockKind::Audio { .. }));
    assert!(d.set_audio_source(
        audio,
        AudioSource {
            blob: blob.clone(),
            codec: "opus".into(),
            mime_type: "audio/ogg".into(),
            file_name: "talk.ogg".into(),
            duration: 2.5,
        }
    ));
    assert!(d.publish_audio_transcript(
        audio,
        &sha256_hex(b"media"),
        &[Segment {
            start: 0.,
            end: 1.,
            text: "hi".into()
        }]
    ));
    let pdf = find(&d, |k| matches!(k, BlockKind::Pdf { .. }));
    let originals = d.pdf_original_pages(pdf).unwrap();
    assert!(d.set_pdf_file_name(pdf, "paper.pdf"));
    assert!(d.set_pdf_extracted_text(
        pdf,
        &[
            (originals[0].id, "one".into()),
            (originals[2].id, "three".into())
        ]
    ));
    assert!(d.set_pdf_horizontal(pdf, true));
    let blank = d.insert_pdf_blank(pdf, 1, [300., 400.]).unwrap();
    assert!(d.move_pdf_page(pdf, originals[2].id, 0));
    assert!(d.remove_pdf_page(pdf, originals[1].id));
    assert_eq!(d.pdf_pages(pdf).unwrap()[2].id, blank);
    assert!(d.edit_block_transform(text, Some([4., 5.]), Some([2., -1.]), Some(0.5)));

    // A field written by a newer version.
    let peer = replica(&d.encode());
    for (kind, (_, map)) in records(&peer, layer) {
        map.insert(&mut peer.transact_mut(), "future", format!("kept {kind}"));
    }
    d.apply_snapshot(&framed(&peer)).unwrap();
    (d, layer)
}

fn framed(doc: &Doc) -> Vec<u8> {
    let update = doc
        .transact()
        .encode_state_as_update_v1(&yrs::StateVector::default());
    [Document::FORMAT.as_slice(), &update].concat()
}

/// Everything about a block that a copy must keep; ids and positions differ.
fn summary(d: &Document, layer: LayerId) -> Vec<String> {
    let mut out: Vec<String> = d
        .blocks(layer)
        .iter()
        .map(|b| {
            let mut kind = b.kind.clone();
            let extra = match &mut kind {
                BlockKind::Page(page) => {
                    page.ink.clear();
                    let nodes: Vec<_> = page
                        .nodes
                        .drain(..)
                        .map(|n| (n.id, n.kind, n.text, n.marks))
                        .collect();
                    format!("{nodes:?}")
                }
                BlockKind::Text { .. } => format!("{:?}", d.text_block_runs(b.id)),
                BlockKind::Audio { .. } => format!(
                    "{:?} {:?}",
                    d.audio_source(b.id),
                    d.audio_transcript(b.id)
                        .into_iter()
                        .map(|s| s.segment)
                        .collect::<Vec<_>>()
                ),
                BlockKind::Pdf { .. } => format!(
                    "{:?} {:?} {:?}",
                    d.pdf_file_name(b.id),
                    d.pdf_horizontal(b.id),
                    d.pdf_pages(b.id)
                        .unwrap()
                        .into_iter()
                        .map(|p| (p.source, p.size, d.pdf_extracted_text(b.id, p.id)))
                        .collect::<Vec<_>>()
                ),
                _ => String::new(),
            };
            format!(
                "{kind:?} {extra} {:?} {:?} {}",
                b.transform,
                &b.rect[2..],
                d.is_locked(&ElementHandle::Block(b.id))
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn every_kind_and_unread_field_survives_a_paste_into_another_document() {
    let (mut source, from) = rich();
    let text = source
        .blocks(from)
        .iter()
        .find(|b| matches!(b.kind, BlockKind::Text { .. }))
        .unwrap()
        .id;
    assert!(source.set_locked(&ElementHandle::Block(text), true));
    let before = source.encode();
    let clip = copy(&source);
    assert_eq!(source.encode(), before, "copying writes nothing");

    let mut target = Document::new();
    let to = target.add_layer();
    target.enable_canvas_history();
    let mut peer = Document::load(&target.encode()).unwrap();
    let empty = target.encode();
    let pasted = target.paste_elements(&clip, to, [10., 20.]);
    assert_eq!(pasted.len(), 10);
    assert_eq!(
        target.blobs.get(&sha256_hex(b"media")).unwrap()[..],
        *b"media"
    );

    assert_eq!(summary(&target, to), summary(&source, from));
    // The anchored stroke stays attached to its copied page.
    let page = source.blocks(from)[0].id;
    let BlockKind::Page(p) = &source.blocks(from)[0].kind else {
        panic!()
    };
    let shown = source
        .bounds(&ElementHandle::Ink {
            page,
            id: p.ink[0].id,
        })
        .unwrap();
    let copy = target.blocks(to)[0].id;
    let BlockKind::Page(p) = &target.blocks(to)[0].kind else {
        panic!()
    };
    let ink = ElementHandle::Ink {
        page: copy,
        id: p.ink[0].id,
    };
    let got = target.bounds(&ink).unwrap();
    assert_eq!(got, [shown[0] + 10., shown[1] + 20., shown[2], shown[3]]);

    let old = records(&replica(&source.encode()), from);
    let copied = replica(&target.encode());
    let new = records(&copied, to);
    assert_eq!(new.len(), old.len());
    for (kind, (id, map)) in &new {
        assert_ne!(id, &old[kind].0, "{kind}");
        let txn = copied.transact();
        assert_eq!(
            map.get(&txn, "future"),
            Some(Out::Any(Any::from(format!("kept {kind}")))),
        );
    }
    // Copies of a PDF share no page identity with the source.
    let pdf = |d: &Document, l| {
        let id = d
            .blocks(l)
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Pdf { .. }))
            .unwrap()
            .id;
        d.pdf_pages(id)
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect::<Vec<_>>()
    };
    assert!(
        pdf(&target, to)
            .iter()
            .all(|id| !pdf(&source, from).contains(id))
    );

    let state = peer.session(Document::FORMAT).unwrap().state_vector();
    let update = target
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&state);
    peer.session(Document::FORMAT)
        .unwrap()
        .apply_update(&update)
        .unwrap();
    let reloaded = Document::load(&target.encode()).unwrap();
    for doc in [&peer, &reloaded] {
        assert_eq!(summary(doc, to), summary(&target, to));
        assert_eq!(geometry(doc, to), geometry(&target, to));
    }

    // One step, even though a copy is locked.
    assert_eq!(target.replay_canvas_history(false), HistoryResult::Applied);
    assert!(target.blocks(to).is_empty());
    assert!(geometry(&target, to).is_empty());
    assert_eq!(target.replay_canvas_history(false), HistoryResult::Empty);
    let undone = Document::load(&target.encode()).unwrap();
    assert!(undone.blocks(to).is_empty() && geometry(&undone, to).is_empty());
    assert!(empty.len() < target.encode().len());
    assert_eq!(target.replay_canvas_history(true), HistoryResult::Applied);
    assert_eq!(summary(&target, to), summary(&reloaded, to));
}

#[test]
fn a_stroke_copies_what_is_shown_as_new_backing() {
    let mut d = Document::new();
    let layer = d.add_layer();
    d.add_stroke(layer, &line(0., 0.));
    let highlight = {
        let mut pts = vec![[0., 50., 4.], [90., 50., 4.]];
        simplify(&mut pts, 5 | HIGHLIGHT)
    };
    d.add_stroke(layer, &highlight);
    assert_eq!(d.translate_strokes(layer, &[0], [7., 9.]), 1);
    assert_eq!(d.recolor_strokes(layer, &[0, 1], 7), 2);
    d.cut_strokes(layer, &[([50., 9.], 6.)]);
    let shown = geometry(&d, layer);
    assert_eq!(shown.len(), 3, "the first stroke was split");

    let clip = copy(&d);
    let pasted = d.paste_elements(&clip, layer, [0., 100.]);
    assert_eq!(pasted.len(), 3);
    let after = geometry(&Document::load(&d.encode()).unwrap(), layer);
    assert_eq!(&after[..3], &shown[..]);
    for (copy, original) in after[3..].iter().zip(&shown) {
        let moved = original.mapped(|[x, y, r]| [x, y + 100., r], None).unwrap();
        assert_eq!(*copy, moved);
        let color = copy.samples().next().unwrap().color;
        assert_eq!(stroke::palette_index(color), 7);
    }
    assert!(stroke::is_highlight(
        after[5].samples().next().unwrap().color
    ));
    // The copies are whole strokes: cutting one leaves its source alone.
    d.cut_strokes(layer, &[([20., 109.], 6.)]);
    assert_eq!(&geometry(&d, layer)[..3], &shown[..]);
}

#[test]
fn paste_keeps_stacking_and_leaves_locked_layers_and_others_alone() {
    let mut d = Document::new();
    d.enable_canvas_history();
    let bottom = d.add_layer();
    let top = d.add_layer();
    d.add_stroke(bottom, &line(0., 0.));
    let latex = BlockKind::Latex {
        src: "x".into(),
        color: 1,
    };
    d.add_block(bottom, [0., 0., 5., 5.], latex).unwrap();
    d.add_stroke(bottom, &line(0., 10.));
    let page = BlockKind::Page(Page::custom());
    d.add_block(bottom, [0., 0., 50., 50.], page).unwrap();
    let clip = copy(&d);

    assert!(d.set_layer_locked(top, true));
    let before = d.encode();
    assert!(d.paste_elements(&clip, top, [0.; 2]).is_empty());
    assert_eq!(d.encode(), before);
    assert!(d.set_layer_locked(top, false));

    let epoch = d.epoch();
    assert_eq!(d.paste_elements(&clip, top, [0.; 2]).len(), 4);
    assert_eq!(d.epoch(), epoch, "appending shifts no existing handle");
    let kinds = |d: &Document, id: LayerId| {
        let layer = d.layers().iter().find(|l| l.id == id).unwrap();
        layer
            .paint_order()
            .into_iter()
            .map(|run| match run {
                myelin_core::doc::PaintRun::Strokes(r) => format!("strokes {}", r.len()),
                myelin_core::doc::PaintRun::Ink(_, ids) => format!("ink {}", ids.len()),
                myelin_core::doc::PaintRun::Block(id) => {
                    let block = d.find_block(id).unwrap().1;
                    format!("{:?}", std::mem::discriminant(&block.kind))
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds(&d, top), kinds(&d, bottom));
    let reloaded = Document::load(&d.encode()).unwrap();
    assert_eq!(kinds(&reloaded, top), kinds(&d, bottom));
}

#[test]
fn a_lock_added_after_a_paste_still_blocks_its_undo() {
    let mut d = Document::new();
    d.enable_canvas_history();
    let layer = d.add_layer();
    for y in [0., 10., 20.] {
        d.add_stroke(layer, &line(0., y));
    }
    let clip = copy(&d);
    let pasted = d.paste_elements(&clip, layer, [0., 100.]);
    let mut peer = Document::load(&d.encode()).unwrap();
    // The second record of the one inserted run, not the first.
    assert!(peer.set_locked(&pasted[1], true));
    d.apply_snapshot(&peer.encode()).unwrap();
    let before = d.encode();
    assert!(matches!(
        d.replay_canvas_history(false),
        HistoryResult::Locked(_)
    ));
    assert_eq!(d.encode(), before);
}

#[test]
fn a_locked_stroke_copy_stays_locked_and_its_paste_still_undoes() {
    let mut d = Document::new();
    let layer = d.add_layer();
    d.add_stroke(layer, &line(0., 0.));
    assert!(d.set_locked(&ElementHandle::Stroke { layer, index: 0 }, true));
    d.enable_canvas_history();
    let clip = copy(&d);
    let pasted = d.paste_elements(&clip, layer, [0., 100.]);
    assert!(Document::load(&d.encode()).unwrap().is_locked(&pasted[0]));
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(geometry(&d, layer).len(), 1);
}
