use std::sync::Arc;

use myelin_core::{
    anchor::PageInkPlacement,
    block::{BlockKind, Id, Page},
    doc::{Document, ElementHandle},
    node::{Kind, NodeData},
    stroke,
};
use yrs::{
    Any, Array, Doc, Map, MapRef, Out, ReadTxn, Transact, Update, updates::decoder::Decode,
};

fn replica(canvas: &Document) -> Doc {
    let bytes = canvas.encode();
    let replica = Doc::new();
    replica
        .transact_mut()
        .apply_update(
            Update::decode_v1(bytes.strip_prefix(b"MYELIN\x01\x01").unwrap()).unwrap(),
        )
        .unwrap();
    replica
}

fn bucket(doc: &Doc, owner: Id) -> MapRef {
    let txn = doc.transact();
    let buckets = txn.get_map("buckets").unwrap();
    let Some(Out::YMap(bucket)) = buckets.get(&txn, &owner.to_string()) else {
        panic!("missing owner bucket");
    };
    bucket
}

fn placements(doc: &Doc, owner: Id) -> MapRef {
    let Some(Out::YMap(placements)) = bucket(doc, owner).get(&doc.transact(), "inkPlacement")
    else {
        panic!("missing owner placement register");
    };
    placements
}

fn read_placement(doc: &Doc, owner: Id, id: Id) -> Arc<[u8]> {
    let Some(Out::Any(Any::Buffer(bytes))) =
        placements(doc, owner).get(&doc.transact(), &id.to_string())
    else {
        panic!("missing placement");
    };
    bytes
}

fn write_placement(canvas: &mut Document, owner: Id, id: Id, bytes: &[u8]) {
    let remote = replica(canvas);
    let before = remote.transact().state_vector();
    placements(&remote, owner).insert(
        &mut remote.transact_mut(),
        id.to_string(),
        Any::Buffer(bytes.into()),
    );
    let delta = remote.transact().encode_state_as_update_v1(&before);
    canvas
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&delta)
        .unwrap();
}

fn sync(sender: &mut Document, receiver: &mut Document) {
    let mut session = receiver.session(Document::FORMAT).unwrap();
    let delta = sender
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&session.state_vector());
    session.apply_update(&delta).unwrap();
}

fn backing(doc: &Doc, owner: Id) -> Vec<Arc<[u8]>> {
    let txn = doc.transact();
    let Some(Out::YMap(owner)) = txn
        .get_map("buckets")
        .unwrap()
        .get(&txn, &owner.to_string())
    else {
        panic!("missing owner bucket");
    };
    let Some(Out::YArray(strokes)) = owner.get(&txn, "strokes") else {
        panic!("missing strokes");
    };
    strokes
        .iter(&txn)
        .filter_map(|value| match value {
            Out::Any(Any::Buffer(bytes)) if bytes.len() != 33 => Some(bytes),
            _ => None,
        })
        .collect()
}

fn begin() -> (Document, Id, Id) {
    let mut canvas = Document::new();
    let owner = canvas.add_layer();
    canvas.add_stroke(
        owner,
        &stroke::pack_stroke(&[[16., 32., 0.0625], [96., 32., 0.0625]], 5),
    );
    let id = canvas.stroke_id(owner, 0).unwrap();
    (canvas, owner, id)
}

fn free_record(owner: Id, previous: Id, target: Id) -> Vec<u8> {
    let mut wire = vec![3, 1, 2, 0];
    for layer in [owner, previous, target] {
        wire.extend(layer.as_bytes());
    }
    // Offset (64, 128), conversion coefficient 1/4.
    wire.extend([0, 0, 0x80, 0x42, 0, 0, 0, 0x43, 0, 0, 0x80, 0x3e]);
    wire
}

#[test]
fn scaled_free_text_cycles_keep_owner_bytes_and_the_full_footprint() {
    let (mut canvas, owner, id) = begin();
    let target = canvas.add_layer();
    let page = canvas
        .add_block(
            target,
            [50., 100., 400., 400.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    canvas
        .insert_node(page, 0, NodeData::plain(Kind::Para, "text"))
        .unwrap();
    let original = backing(&replica(&canvas), owner);
    let mut peer = Document::load(&canvas.encode()).unwrap();

    write_placement(&mut canvas, owner, id, &free_record(owner, owner, owner));
    let expected = [[68., 136., 0.015625], [88., 136., 0.015625]];
    let mut layer = owner;
    let mut index = 0;
    let bounds = [67.984375, 135.984375, 20.03125, 0.03125];
    for _ in 0..3 {
        let free = canvas.display_stroke(layer, index).unwrap();
        assert_eq!(
            free.samples().map(|s| s.point).collect::<Vec<_>>(),
            expected
        );
        let ink = canvas
            .anchor(
                &ElementHandle::Stroke { layer, index },
                page,
                1,
                [0., 20.],
                false,
            )
            .unwrap();
        assert_eq!(ink, ElementHandle::Ink { page, id });
        assert_eq!(canvas.bounds(&ink), Some(bounds));
        assert_eq!(canvas.layers().iter().map(|l| l.strokes()).sum::<u32>(), 0);
        sync(&mut canvas, &mut peer);
        assert_eq!(peer.bounds(&ink), Some(bounds));
        let text_wire = read_placement(&replica(&canvas), owner, id);
        let len = u16::from_le_bytes([text_wire[76], text_wire[77]]) as usize;
        assert_eq!(text_wire[2] & 4, 4);
        assert_eq!(&text_wire[78 + len..], &[0, 0, 0x80, 0x3e]);

        let ElementHandle::Stroke {
            layer: next,
            index: at,
        } = canvas.unanchor(&ink).unwrap()
        else {
            panic!("expected free stroke");
        };
        (layer, index) = (next, at);
        assert_eq!(canvas.stroke_id(layer, index), Some(id));
        assert_eq!(
            &read_placement(&replica(&canvas), owner, id)[60..],
            &[0, 0, 0x80, 0x3e]
        );
    }

    sync(&mut canvas, &mut peer);
    for read in [&canvas, &peer, &Document::load(&canvas.encode()).unwrap()] {
        assert_eq!(read.stroke_id(layer, index), Some(id));
        assert_eq!(read.layers().iter().map(|l| l.strokes()).sum::<u32>(), 1);
        let geometry = read.display_stroke(layer, index).unwrap();
        assert_eq!(
            geometry.samples().map(|s| s.point).collect::<Vec<_>>(),
            expected
        );
        assert!(geometry.samples().all(|s| s.color == 5));
        assert_eq!(backing(&replica(read), owner), original);
        assert!(backing(&replica(read), target).is_empty());
    }
}

#[test]
fn malformed_free_scale_cannot_replace_identity_projection() {
    let (mut canvas, owner, id) = begin();
    let fixture = free_record(owner, owner, owner);
    let mut malformed: Vec<_> = [0., -1., 1., f32::INFINITY, f32::NAN]
        .into_iter()
        .map(|value: f32| {
            let mut bytes = fixture.clone();
            bytes[60..].copy_from_slice(&value.to_le_bytes());
            bytes
        })
        .collect();
    malformed.push(fixture[..60].to_vec());
    let mut unflagged = fixture;
    unflagged[2] = 0;
    malformed.push(unflagged);
    for bytes in malformed {
        write_placement(&mut canvas, owner, id, &bytes);
        assert_eq!(&*read_placement(&replica(&canvas), owner, id), bytes);
        let reopened = Document::load(&canvas.encode()).unwrap();
        for doc in [&canvas, &reopened] {
            let projected = doc.display_stroke(owner, 0).unwrap();
            assert_eq!(
                projected.samples().next().unwrap().point,
                [16., 32., 0.0625]
            );
        }
    }
}

#[test]
fn precise_erase_inverts_the_scale_for_the_eraser_radius() {
    let (mut scaled, owner, id) = begin();
    let mut unscaled = Document::load(&scaled.encode()).unwrap();
    unscaled.cut_strokes(owner, &[([56., 36.], 5.)]);

    write_placement(&mut scaled, owner, id, &free_record(owner, owner, owner));
    scaled.cut_strokes(owner, &[([78., 137.], 1.25)]);

    assert_eq!(unscaled.layers()[0].strokes(), 2);
    assert_eq!(scaled.layers()[0].strokes(), 2);
    assert_eq!(scaled.stroke_id(owner, 0), Some(id));
    for index in 0..2 {
        let expected: Vec<_> = unscaled
            .display_stroke(owner, index)
            .unwrap()
            .samples()
            .map(|s| {
                let [x, y, radius] = s.point;
                [x / 4. + 64., y / 4. + 128., radius / 4.]
            })
            .collect();
        let actual: Vec<_> = scaled
            .display_stroke(owner, index)
            .unwrap()
            .samples()
            .map(|s| s.point)
            .collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn text_scale_extension_follows_the_exact_sticky_index() {
    let fixture = [
        2, 1, 7, 0, 0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0,
        0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0x80, 0x3f, 0, 0, 0,
        0xc0, // displacement (1, -2)
        0, 0, 0xc0, 0x40, 0, 0, 0, 0x41, // fallback (6, 8)
        0, 0, 0x80, 0x40, 83, 0, 0, 0, // gap and order
        0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 3, // anchored node
        4, 0, 0, 42, 3, 0, // sticky length and yrs position
        0, 0, 0x80, 0x3e, // coefficient 1/4
    ];
    let decoded = PageInkPlacement::decode(&fixture).unwrap();
    assert_eq!(decoded.scale, 0.25);
    assert_eq!(decoded.encode().unwrap(), fixture);

    for value in [0., -1., 1., f32::INFINITY, f32::NAN] {
        let mut invalid = fixture;
        invalid[82..].copy_from_slice(&value.to_le_bytes());
        assert!(PageInkPlacement::decode(&invalid).is_none());
    }
    let mut wrong_length = fixture;
    wrong_length[76] = 5;
    assert!(PageInkPlacement::decode(&wrong_length).is_none());
    let mut unflagged = fixture;
    unflagged[2] = 3;
    assert!(PageInkPlacement::decode(&unflagged).is_none());
    let legacy = &unflagged[..82];
    let identity = PageInkPlacement::decode(legacy).unwrap();
    assert_eq!(identity.scale, 1.);
    assert_eq!(identity.encode().unwrap(), legacy);
}
