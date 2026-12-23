use std::sync::Arc;

use myelin_core::{
    block::{BlockKind, Id, Page},
    doc::{Document, ElementHandle, HistoryResult},
    node::{Kind, NodeData},
    stroke,
};
use yrs::{Any, Doc, Map, Out, ReadTxn, Transact, Update, updates::decoder::Decode};

fn owner_wire(canvas: &Document, owner: Id, ink: Id) -> Arc<[u8]> {
    let reader = Doc::new();
    let snapshot = canvas.encode();
    reader
        .transact_mut()
        .apply_update(
            Update::decode_v1(snapshot.strip_prefix(b"MYELIN\x01\x01").unwrap()).unwrap(),
        )
        .unwrap();
    let txn = reader.transact();
    let buckets = txn.get_map("buckets").unwrap();
    let Some(Out::YMap(bucket)) = buckets.get(&txn, &owner.to_string()) else {
        panic!("missing backing bucket");
    };
    let Some(Out::YMap(register)) = bucket.get(&txn, "inkPlacement") else {
        panic!("missing placement register");
    };
    let Some(Out::Any(Any::Buffer(bytes))) = register.get(&txn, &ink.to_string()) else {
        panic!("missing authored placement");
    };
    bytes
}

fn sync(sender: &mut Document, receiver: &mut Document) {
    let mut receiver = receiver.session(Document::FORMAT).unwrap();
    let delta = sender
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&receiver.state_vector());
    receiver.apply_update(&delta).unwrap();
}

fn pdf_fixture() -> (Document, Id, Id, Id, Id) {
    let mut canvas = Document::new();
    let owner = canvas.add_layer();
    let pdf_layer = canvas.add_layer();
    let source = canvas.blobs.insert(b"source".as_slice().into());
    let pdf = canvas
        .add_block(
            pdf_layer,
            [0., 0., 200., 440.],
            BlockKind::Pdf {
                blob: source,
                pages: vec![[200., 200.]; 2],
            },
        )
        .unwrap();
    let page = canvas.pdf_pages(pdf).unwrap()[1].id;
    (canvas, owner, pdf_layer, pdf, page)
}

#[test]
fn pdf_resize_reorder_and_page_restore_only_change_projection() {
    let (mut canvas, owner, pdf_layer, pdf, page) = pdf_fixture();
    canvas.add_stroke(
        owner,
        &stroke::pack_stroke(&[[20., 260., 2.], [60., 270., 2.]], 5),
    );
    let id = canvas.stroke_id(owner, 0).unwrap();
    let free = ElementHandle::Stroke {
        layer: owner,
        index: 0,
    };
    let authored = canvas.bounds(&free).unwrap();
    let mut peer = Document::load(&canvas.encode()).unwrap();

    let ink = canvas.anchor_ink_to_pdf(&free, pdf, page).unwrap();
    assert_eq!(ink, ElementHandle::Ink { page: pdf, id });
    assert_eq!(canvas.pdf_ink_target(pdf, id), Some(page));
    assert_eq!(canvas.bounds(&ink), Some(authored));
    let wire = owner_wire(&canvas, owner, id);
    assert_eq!(&wire[..4], &[3, 1, 0, 0]);
    assert_eq!(&wire[4..20], pdf.as_bytes());
    assert_eq!(&wire[20..36], page.as_bytes());
    assert_eq!(&wire[36..52], owner.as_bytes());
    assert_eq!(
        &wire[52..],
        &[
            0, 0, 0, 0, 0, 0, 0x70, 0xc3, 0, 0, 0x80, 0x3f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80,
            0x3f
        ]
    );
    sync(&mut canvas, &mut peer);
    assert_eq!(peer.bounds(&ink), Some(authored));
    assert_eq!(peer.pdf_ink()[0].layer, pdf_layer);

    assert!(canvas.move_pdf_page(pdf, page, 0));
    assert_eq!(canvas.bounds(&ink), Some([18., 18., 44., 14.]));
    canvas
        .set_rect(&ElementHandle::Block(pdf), [5., 7., 400., 880.])
        .unwrap();
    let resized = [41., 43., 88., 28.];
    assert_eq!(canvas.bounds(&ink), Some(resized));
    assert_eq!(owner_wire(&canvas, owner, id), wire);
    sync(&mut canvas, &mut peer);
    assert_eq!(peer.bounds(&ink), Some(resized));

    canvas.enable_canvas_history();
    assert!(canvas.remove_pdf_page(pdf, page));
    assert!(canvas.pdf_ink().is_empty());
    assert_eq!(canvas.fallback_ink()[0].layer, owner);
    assert_eq!(canvas.bounds(&ink), Some(authored));
    assert_eq!(owner_wire(&canvas, owner, id), wire);
    sync(&mut canvas, &mut peer);
    assert_eq!(peer.bounds(&ink), Some(authored));
    assert_eq!(
        Document::load(&canvas.encode()).unwrap().bounds(&ink),
        Some(authored),
    );

    assert_eq!(canvas.replay_canvas_history(false), HistoryResult::Applied);
    assert!(canvas.fallback_ink().is_empty());
    assert_eq!(canvas.pdf_ink().len(), 1);
    assert_eq!(canvas.bounds(&ink), Some(resized));
    assert_eq!(owner_wire(&canvas, owner, id), wire);
    sync(&mut canvas, &mut peer);
    assert_eq!(peer.bounds(&ink), Some(resized));
    assert_eq!(
        Document::load(&canvas.encode()).unwrap().bounds(&ink),
        Some(resized),
    );
}

#[test]
fn scaled_ink_round_trips_between_a_blank_pdf_page_free_ink_and_text() {
    let (mut canvas, owner, pdf_layer, pdf, _) = pdf_fixture();
    let blank = canvas.insert_pdf_blank(pdf, 0, [200., 200.]).unwrap();
    let mut free = canvas
        .add_pdf_ink(
            pdf,
            blank,
            owner,
            &stroke::Geometry::Packed(stroke::pack_stroke(
                &[[20., 30., 2.], [60., 40., 2.]],
                5,
            )),
        )
        .unwrap();
    let ElementHandle::Ink { id, .. } = free else {
        panic!("expected authored ink");
    };
    let text = canvas
        .add_block(owner, [0., 0., 500., 500.], BlockKind::Page(Page::custom()))
        .unwrap();
    canvas
        .insert_node(text, 0, NodeData::plain(Kind::Para, "text"))
        .unwrap();

    canvas
        .set_rect(&ElementHandle::Block(pdf), [0., 0., 400., 1320.])
        .unwrap();
    let expected = [36., 56., 88., 28.];
    for _ in 0..3 {
        assert_eq!(canvas.pdf_ink_target(pdf, id), Some(blank));
        assert_eq!(canvas.bounds(&free), Some(expected));
        free = canvas.unanchor(&free).unwrap();
        let ElementHandle::Stroke { layer, index } = free else {
            panic!("expected released stroke");
        };
        assert_eq!(layer, pdf_layer);
        assert_eq!(canvas.stroke_id(layer, index), Some(id));
        assert_eq!(canvas.bounds(&free), Some(expected));
        assert!(canvas.pdf_ink().is_empty());

        let ink = canvas.anchor(&free, text, 1, [0., 0.], false).unwrap();
        assert_eq!(ink, ElementHandle::Ink { page: text, id });
        assert_eq!(canvas.bounds(&ink), Some(expected));
        free = canvas.anchor_ink_to_pdf(&ink, pdf, blank).unwrap();
        assert_eq!(free, ElementHandle::Ink { page: pdf, id });
        assert!(canvas.ink(text, id).is_none());
        assert_eq!(canvas.layers().iter().map(|l| l.strokes()).sum::<u32>(), 0);
    }
    let reopened = Document::load(&canvas.encode()).unwrap();
    let annotation = &reopened.pdf_ink()[0];
    assert_eq!(annotation.id, id);
    assert_eq!(annotation.wide[0].point, [40., 60., 4.]);
    assert!(annotation.wide.iter().all(|point| point.color == 5));
    assert_eq!(reopened.bounds(&free), Some(expected));
}

/// Tauri shows an anchored point `p` at `pdf + F * (page + anchor + S * p)`, with F the PDF's scale
/// and S the anchor's, both per axis.
#[test]
fn ink_on_a_stretched_pdf_keeps_both_of_tauris_anchor_scales() {
    let (mut canvas, owner, _, pdf, page) = pdf_fixture();
    // The second page starts 240 points down.
    let shown = |f: [f32; 2], s: [f32; 2], [x, y]: [f32; 2]| {
        [f[0] * (10. + s[0] * x), f[1] * (240. + 20. + s[1] * y)]
    };
    let (f, s) = ([1.5, 0.75], [2., 0.5]);
    assert!(canvas.edit_block_transform(pdf, None, Some(f), None));
    let (from, to) = (shown(f, s, [0., 0.]), shown(f, s, [40., 80.]));
    canvas.add_stroke(
        owner,
        &stroke::pack_stroke(&[[from[0], from[1], 0.], [to[0], to[1], 0.]], 5),
    );
    let free = ElementHandle::Stroke {
        layer: owner,
        index: 0,
    };
    let ink = canvas.anchor_ink_to_pdf(&free, pdf, page).unwrap();
    let id = canvas.stroke_id(owner, 0);
    assert!(id.is_none(), "attached ink is no free stroke");
    let near = |d: &Document, f| {
        let [x, y, w, h] = d.bounds(&ink).unwrap();
        let (a, b) = (shown(f, s, [0., 0.]), shown(f, s, [40., 80.]));
        for (got, want) in [x, y, x + w, y + h]
            .into_iter()
            .zip([a[0], a[1], b[0], b[1]])
        {
            assert!((got - want).abs() < 0.1, "{got} for {want}");
        }
    };
    near(&canvas, f);
    // Each axis follows the PDF alone, and nothing about the ink is written.
    let ElementHandle::Ink { id, .. } = ink else {
        unreachable!()
    };
    let wire = owner_wire(&canvas, owner, id);
    for f in [[3., 0.75], [3., 4.], [0.25, 4.], [1.5, 0.75]] {
        assert!(canvas.edit_block_transform(pdf, None, Some(f), None));
        near(&canvas, f);
        near(&Document::load(&canvas.encode()).unwrap(), f);
    }
    assert_eq!(owner_wire(&canvas, owner, id), wire);
}
