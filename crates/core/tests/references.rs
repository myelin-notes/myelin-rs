mod common;

use common::{new_page, page, sync};
use myelin_core::{
    block::{
        AudioSource, BlockKind, ImageBlock, OutputPlacement, OutputSource, Page, Preset,
        Segment, Sizing, sha256_hex,
    },
    doc::Document,
    node::{InlineObject, Kind, MarkEdit, Marks, NodeData, Pos},
    shape::Shape,
};

fn card(frame: myelin_core::block::BlockId, node: myelin_core::block::Id) -> BlockKind {
    BlockKind::CodeOutput {
        source: OutputSource::Live {
            frame,
            node,
            placement: OutputPlacement::Attached,
        },
        sizing: Sizing::Automatic,
    }
}

#[test]
fn an_output_card_keeps_its_link_through_source_moves_copies_and_deletion() {
    let (mut doc, frame) = new_page(&["before"]);
    let layer = doc.layers()[0].id;
    let code = NodeData::plain(
        Kind::Code {
            lang: "python".into(),
            id: None,
        },
        "print(1)",
    );
    doc.insert_node(frame, 1, code.clone()).unwrap();
    let source = doc.nodes(frame)[1].id;
    let out = doc
        .add_block(layer, [900., 0., 200., 80.], card(frame, source))
        .unwrap();
    let linked = |doc: &Document| {
        let provenance = doc.output_provenance(out).unwrap();
        (provenance.frame, provenance.node)
    };

    doc.move_node(frame, 1, 0).unwrap();
    assert_eq!(doc.nodes(frame)[0].id, source);
    // Copies get their own identity; the card stays with the original.
    doc.paste_nodes(
        frame,
        Pos { node: 1, at: 6 },
        Pos { node: 1, at: 6 },
        vec![NodeData::plain(Kind::Para, ""), code],
    )
    .unwrap();
    let copies: Vec<_> = doc
        .nodes(frame)
        .iter()
        .filter(|n| n.text == "print(1)")
        .map(|n| n.id)
        .collect();
    assert_eq!(copies.len(), 2);
    assert!(copies.contains(&source) && copies[0] != copies[1]);
    assert_eq!(linked(&doc), (frame, source));

    let second = doc
        .add_block(layer, [900., 100., 200., 80.], card(frame, source))
        .unwrap();
    let copied = doc.output_provenance(second).unwrap();
    assert_eq!((copied.frame, copied.node), (frame, source));

    doc.remove_block(frame);
    let doc = Document::load(&doc.encode()).unwrap();
    assert!(doc.find_block(frame).is_none());
    assert_eq!(linked(&doc), (frame, source));
    assert!(matches!(
        doc.find_block(out).unwrap().1.kind,
        BlockKind::CodeOutput {
            source: OutputSource::Live { .. },
            ..
        }
    ));
}

#[test]
fn re_adding_a_block_allocates_identity_and_keeps_external_targets() {
    let (mut doc, frame) = new_page(&["see "]);
    let layer = doc.layers()[0].id;
    let note = InlineObject::NoteLink {
        title: "Elsewhere".into(),
        note_id: Some("external-note".into()),
        page_frame_id: Some("external-frame".into()),
    };
    doc.insert_inline_object(frame, Pos { node: 0, at: 4 }, note.clone())
        .unwrap();
    doc.set_marks(
        frame,
        Pos { node: 0, at: 0 },
        Pos { node: 0, at: 3 },
        &MarkEdit::Link(Some("https://example.invalid/a".into())),
    )
    .unwrap();
    doc.insert_table(frame, 1, 1, 2).unwrap();
    let original = page(&doc, frame).nodes;
    let copy = doc
        .add_block(
            layer,
            [900., 0., 794., 1123.],
            BlockKind::Page(Page::preset(Preset::A4)),
        )
        .unwrap();
    for (index, node) in original.iter().enumerate() {
        doc.insert_node(copy, index, node.data()).unwrap();
    }
    let pasted = page(&doc, copy).nodes;
    assert_eq!(pasted[0].inline, [(4, note)]);
    assert_eq!(pasted[0].marks, original[0].marks);
    assert!(pasted.iter().all(|n| original.iter().all(|o| o.id != n.id)));
    let columns = |nodes: &[myelin_core::node::Node]| {
        nodes
            .iter()
            .find_map(|n| match &n.kind {
                Kind::Table(t) => Some(t.columns.clone()),
                _ => None,
            })
            .unwrap()
    };
    assert!(
        columns(&pasted)
            .iter()
            .all(|c| !columns(&original).contains(c))
    );

    let pdf = BlockKind::Pdf {
        blob: doc.blobs.insert(b"pdf".to_vec().into()),
        pages: vec![[1., 1.]],
    };
    let first = doc
        .add_block(layer, [0., 0., 10., 10.], pdf.clone())
        .unwrap();
    let again = doc.add_block(layer, [0., 0., 10., 10.], pdf).unwrap();
    assert_ne!(
        doc.pdf_original_pages(first).unwrap()[0].id,
        doc.pdf_original_pages(again).unwrap()[0].id
    );
}

#[test]
fn observed_deletion_beats_a_concurrent_edit_for_every_block_kind() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let blob = a.blobs.insert(b"media".to_vec().into());
    let digest = sha256_hex(b"media");
    let segment = Segment {
        start: 0.,
        end: 1.,
        text: "words".into(),
    };
    let kinds = [
        BlockKind::Page(Page::preset(Preset::A4)),
        BlockKind::Text {
            text: "text".into(),
            size: 12.,
            color: 1,
        },
        BlockKind::Image(ImageBlock {
            blob: blob.clone(),
            source_size: [2, 2],
            crop: [0., 0., 2., 2.],
            source_url: None,
        }),
        BlockKind::Latex {
            src: "x".into(),
            color: 1,
        },
        BlockKind::Flag {
            type_id: "t".into(),
            label: "l".into(),
        },
        BlockKind::Pdf {
            blob: blob.clone(),
            pages: vec![[1., 1.]],
        },
        BlockKind::Audio {
            blob: None,
            transcript: Vec::new(),
        },
        BlockKind::Shape {
            shape: Shape::Rect,
            color: 0,
            size: 2.,
            dashed: false,
            filled: false,
        },
        BlockKind::CodeOutput {
            source: OutputSource::Empty {
                placement: OutputPlacement::Attached,
            },
            sizing: Sizing::Automatic,
        },
    ];
    let ids: Vec<_> = kinds
        .into_iter()
        .map(|kind| a.add_block(layer, [0., 0., 10., 10.], kind).unwrap())
        .collect();
    let [frame, text, image, latex, flag, pdf, audio, shape, output] = ids[..] else {
        panic!()
    };
    a.insert_node(frame, 0, NodeData::plain(Kind::Para, "node"))
        .unwrap();
    assert!(a.set_audio_source(
        audio,
        AudioSource {
            blob,
            codec: "encoded".into(),
            mime_type: "audio/mpeg".into(),
            file_name: "a.mp3".into(),
            duration: 1.,
        }
    ));
    assert!(a.publish_audio_transcript(audio, &digest, &[segment]));
    let mut b = Document::load(&a.encode()).unwrap();
    for &id in &ids {
        a.remove_block(id);
    }

    b.insert(frame, Pos { node: 0, at: 0 }, "late ", &Marks::default())
        .unwrap();
    assert!(b.edit_text_block(text, 0..0, "late "));
    assert!(b.edit_block_transform(image, None, Some([-1., 1.]), None));
    for (id, kind) in [
        (
            latex,
            BlockKind::Latex {
                src: "y".into(),
                color: 1,
            },
        ),
        (
            flag,
            BlockKind::Flag {
                type_id: "t".into(),
                label: "late".into(),
            },
        ),
        (
            shape,
            BlockKind::Shape {
                shape: Shape::Ellipse,
                color: 0,
                size: 2.,
                dashed: true,
                filled: false,
            },
        ),
    ] {
        b.set_kind(id, kind);
    }
    let original = b.pdf_original_pages(pdf).unwrap()[0].id;
    assert!(b.set_pdf_extracted_text(pdf, &[(original, "late".into())]));
    let caption = b.audio_transcript(audio)[0].id;
    assert!(b.edit_audio_segment(audio, caption, 0..0, "late "));
    b.set_rect(
        &myelin_core::doc::ElementHandle::Block(output),
        [5., 5., 10., 10.],
    )
    .unwrap();

    sync(&mut a, &mut b);
    for doc in [&a, &b, &Document::load(&b.encode()).unwrap()] {
        assert!(doc.blocks(layer).is_empty());
    }
}
