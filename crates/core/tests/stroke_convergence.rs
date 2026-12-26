use myelin_core::{block::Id, doc::Document, stroke};

fn samples(dx: f32, dy: f32, color: u8) -> Vec<[u32; 2]> {
    stroke::pack_stroke(&[[1. + dx, 2. + dy, 1.], [7. + dx, 9. + dy, 2.]], color)
}

fn peers() -> (Document, Document, Id) {
    let mut a = Document::new();
    let layer = a.add_layer();
    a.add_stroke(layer, &samples(0., 0., 1));
    let id = a.stroke_id(layer, 0).unwrap();
    let b = Document::load(&a.encode()).unwrap();
    (a, b, id)
}

fn exchange(a: &mut Document, b: &mut Document) {
    let mut a = a.session(Document::FORMAT).unwrap();
    let mut b = b.session(Document::FORMAT).unwrap();
    let left = a.update_since(&b.state_vector());
    let right = b.update_since(&a.state_vector());
    for _ in 0..2 {
        a.apply_update(&right).unwrap();
        b.apply_update(&left).unwrap();
    }
}

fn verify(doc: &Document, id: Id, expected: &[[u32; 2]]) {
    let reopened = Document::load(&doc.encode()).unwrap();
    for d in [doc, &reopened] {
        let layer = &d.layers()[0];
        assert_eq!(layer.strokes(), 1);
        assert_eq!(d.stroke_id(layer.id, 0), Some(id));
        assert_eq!(d.stroke(layer.id, 0).unwrap(), expected);
        assert_eq!(d.strokes(layer.id, 0), [expected]);
        assert_eq!(layer.stroke_bounds(), &[stroke::bounds(expected)]);
    }
}

#[test]
fn concurrent_move_and_color_compose_across_incremental_updates() {
    let (mut a, mut b, id) = peers();
    let layer = a.layers()[0].id;
    assert_eq!(a.translate_strokes(layer, &[0], [4., -2.]), 1);
    assert_eq!(b.recolor_strokes(layer, &[0], 3), 1);
    exchange(&mut a, &mut b);
    for d in [&a, &b] {
        verify(d, id, &samples(4., -2., 3));
    }

    // Repeat after reopening, reversing writers to update existing overrides.
    let mut reopened = Document::load(&b.encode()).unwrap();
    assert_eq!(reopened.translate_strokes(layer, &[0], [-1., 0.25]), 1);
    assert_eq!(a.recolor_strokes(layer, &[0], 2), 1);
    exchange(&mut a, &mut reopened);
    for d in [&a, &reopened] {
        verify(d, id, &samples(3., -1.75, 2));
    }
}

#[test]
fn concurrent_delete_hides_edits_and_does_not_transfer_overrides_to_reused_index() {
    for edited in [false, true] {
        let (mut a, mut b, old) = peers();
        let layer = a.layers()[0].id;
        if edited {
            a.translate_strokes(layer, &[0], [2., 2.]);
            a.recolor_strokes(layer, &[0], 2);
            exchange(&mut a, &mut b);
        }
        a.remove_stroke(layer, 0);
        let fresh = samples(10., 20., 1);
        a.add_stroke(layer, &fresh);
        let new = a.stroke_id(layer, 0).unwrap();
        assert_ne!(old, new);
        assert_eq!(b.translate_strokes(layer, &[0], [4., 1.]), 1);
        assert_eq!(b.recolor_strokes(layer, &[0], 3), 1);
        exchange(&mut a, &mut b);
        for d in [&a, &b] {
            verify(d, new, &fresh);
        }
    }
}

// Build the properties independently of Document's writer. Exercise both
// initial projection and the observer path when only a property map changes.
#[test]
fn sparse_fields_project_independently_and_ignore_malformed_values() {
    use yrs::{
        Any, Doc, Map, Out, ReadTxn, StateVector, Transact, Update, updates::decoder::Decode,
    };
    let (a, mut reader, id) = peers();
    let layer = a.layers()[0].id;
    let raw = Doc::new();
    let root = raw.get_or_insert_map("buckets");
    let bytes = a.encode();
    raw.transact_mut()
        .apply_update(Update::decode_v1(&bytes[8..]).unwrap())
        .unwrap();
    let Out::YMap(map) = root.get(&raw.transact(), &layer.to_string()).unwrap() else {
        panic!()
    };
    let field = |name| {
        let Out::YMap(m) = map.get(&raw.transact(), name).unwrap() else {
            panic!()
        };
        m
    };
    let offset = field("strokeOffsets");
    let color = field("strokeColors");
    let geometry = field("strokeGeometry");
    let deliver = |reader: &mut Document| {
        let update = raw
            .transact()
            .encode_state_as_update_v1(&StateVector::default());
        reader
            .session(Document::FORMAT)
            .unwrap()
            .apply_update(&update)
            .unwrap();
    };
    {
        let mut txn = raw.transact_mut();
        // Two little-endian floats, 4 and -2.
        offset.insert(
            &mut txn,
            id.to_string(),
            Any::Buffer(vec![0, 0, 128, 64, 0, 0, 0, 192].into()),
        );
        color.insert(&mut txn, id.to_string(), 3.);
        geometry.insert(&mut txn, id.to_string(), Any::Buffer(vec![0; 7].into()));
    }
    deliver(&mut reader);
    verify(&reader, id, &samples(4., -2., 3));
    {
        let mut txn = raw.transact_mut();
        offset.insert(&mut txn, id.to_string(), Any::Buffer(vec![255; 8].into()));
        color.insert(&mut txn, id.to_string(), 256.);
        let replacement = samples(8., 3., 2);
        let bytes: Vec<u8> = replacement
            .iter()
            .flatten()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        geometry.insert(&mut txn, id.to_string(), Any::Buffer(bytes.into()));
    }
    deliver(&mut reader);
    verify(&reader, id, &samples(8., 3., 2));
    geometry.remove(&mut raw.transact_mut(), &id.to_string());
    deliver(&mut reader);
    verify(&reader, id, &samples(0., 0., 1));
}

#[test]
fn disjoint_removals_keep_the_uuid_index_in_sync_on_both_peers() {
    let (mut a, mut b, _) = peers();
    let layer = a.layers()[0].id;
    for i in 1..12 {
        a.add_stroke(layer, &samples(i as f32, 0., 1));
    }
    exchange(&mut a, &mut b);
    let old: Vec<_> = (0..12).map(|i| a.stroke_id(layer, i).unwrap()).collect();
    a.replace_strokes(layer, &[0, 1, 3, 7, 8, 9, 11], &[samples(30., 0., 1)]);
    exchange(&mut a, &mut b);
    let tail = a.stroke_id(layer, 5).unwrap();
    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        let l = &doc.layers()[0];
        assert_eq!(l.strokes(), 6);
        for (i, id) in old.iter().enumerate() {
            let position = [2, 4, 5, 6, 10]
                .iter()
                .position(|&k| k == i)
                .map(|i| i as u32);
            assert_eq!(l.stroke_index(*id), position);
            if let Some(k) = position {
                assert_eq!(doc.stroke_id(layer, k), Some(*id));
            }
        }
        assert_eq!(l.stroke_index(tail), Some(5));
    }
}

#[test]
fn override_arriving_before_the_array_item_applies_on_insert() {
    use yrs::{Doc, Map, Out, ReadTxn, Transact, Update, updates::decoder::Decode};
    let mut origin = Document::new();
    let layer = origin.add_layer();
    let mut receiver = Document::load(&origin.encode()).unwrap();
    let initial = receiver.session(Document::FORMAT).unwrap().state_vector();
    origin.add_stroke(layer, &samples(0., 0., 1));
    let id = origin.stroke_id(layer, 0).unwrap();
    let insert = origin
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&initial);

    // A second writer sees the insert, but its own client clock is independent.
    let other = Doc::new();
    let buckets = other.get_or_insert_map("buckets");
    other
        .transact_mut()
        .apply_update(Update::decode_v1(&origin.encode()[8..]).unwrap())
        .unwrap();
    let before = other.transact().state_vector();
    let Out::YMap(m) = buckets.get(&other.transact(), &layer.to_string()).unwrap() else {
        panic!()
    };
    let Out::YMap(colors) = m.get(&other.transact(), "strokeColors").unwrap() else {
        panic!()
    };
    colors.insert(&mut other.transact_mut(), id.to_string(), 3.);
    let property = other.transact().encode_state_as_update_v1(&before);
    receiver
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&property)
        .unwrap();
    assert_eq!(receiver.layers()[0].strokes(), 0);
    receiver
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&insert)
        .unwrap();
    verify(&receiver, id, &samples(0., 0., 3));
}

#[test]
fn geometry_replacement_composes_with_placement_and_palette_across_peers() {
    let (mut a, mut b, id) = peers();
    let layer = a.layers()[0].id;
    a.translate_strokes(layer, &[0], [3., 5.]);
    a.recolor_strokes(layer, &[0], 4);
    let local = samples(7., 8., stroke::HIGHLIGHT | 1);
    assert!(b.set_stroke_geometry(layer, 0, &local));
    exchange(&mut a, &mut b);
    for doc in [&a, &b] {
        verify(doc, id, &samples(10., 13., stroke::HIGHLIGHT | 4));
        assert_eq!(doc.stroke_geometry(layer, 0).unwrap(), local);
    }
    let left = samples(-1., 4., 1);
    let right = samples(2., 6., 3);
    assert!(a.set_stroke_geometry(layer, 0, &left));
    assert!(b.set_stroke_geometry(layer, 0, &right));
    exchange(&mut a, &mut b);
    let winner = a.stroke_geometry(layer, 0).unwrap();
    assert!(winner == left || winner == right);
    assert_eq!(b.stroke_geometry(layer, 0).unwrap(), winner);
    assert_eq!(a.stroke(layer, 0), b.stroke(layer, 0));
}

#[test]
fn resizing_after_translation_does_not_clip_the_original_local_geometry() {
    use myelin_core::doc::ElementHandle;
    let mut d = Document::new();
    let layer = d.add_layer();
    let original = stroke::pack_stroke(&[[131050., 1., 1.], [131060., 1., 1.]], 2);
    d.add_stroke(layer, &original);
    assert_eq!(d.translate_strokes(layer, &[0], [-131000., 0.]), 1);
    let handle = ElementHandle::Stroke { layer, index: 0 };
    assert_eq!(
        d.set_rect(&handle, [49., 0., 36., 6.]),
        Some(handle.clone())
    );
    assert_eq!(d.bounds(&handle), Some([49., 0., 36., 6.]));
    let geometry = d.display_stroke(layer, 0).unwrap();
    assert!(matches!(geometry, stroke::Geometry::Wide(_)));
    assert_eq!(geometry.samples().last().unwrap().point, [82., 3., 3.]);
    let bytes = d.encode();
    assert!(!d.set_stroke_geometry(layer, 0, &original[..1]));
    assert_eq!(d.translate_strokes(layer, &[0], [f32::NAN, 0.]), 0);
    assert_eq!(d.encode(), bytes);
    assert_eq!(d.display_stroke(layer, 0).unwrap(), geometry);
}

#[test]
fn editing_preserves_the_packed_array_item_and_writes_separate_fields() {
    use yrs::{Any, Array, Doc, Map, Out, Transact, Update, updates::decoder::Decode};
    let (mut d, _, id) = peers();
    let layer = d.layers()[0].id;
    let raw = Doc::new();
    let buckets = raw.get_or_insert_map("buckets");
    let import = |doc: &Document| {
        raw.transact_mut()
            .apply_update(Update::decode_v1(&doc.encode()[8..]).unwrap())
            .unwrap();
    };
    import(&d);
    let Out::YMap(m) = buckets.get(&raw.transact(), &layer.to_string()).unwrap() else {
        panic!()
    };
    let Out::YArray(array) = m.get(&raw.transact(), "strokes").unwrap() else {
        panic!()
    };
    let before = array.get(&raw.transact(), 0).unwrap();
    d.translate_strokes(layer, &[0], [4., -2.]);
    d.recolor_strokes(layer, &[0], 3);
    d.set_stroke_geometry(layer, 0, &samples(0., 1., 1));
    import(&d);
    let txn = raw.transact();
    assert_eq!(array.len(&txn), 1);
    assert_eq!(array.get(&txn, 0).unwrap(), before);
    let property = |name| {
        let Out::YMap(p) = m.get(&txn, name).unwrap() else {
            panic!()
        };
        p.get(&txn, &id.to_string()).unwrap()
    };
    assert_eq!(
        property("strokeOffsets"),
        Out::Any(Any::Buffer(vec![0, 0, 128, 64, 0, 0, 0, 192].into()))
    );
    assert_eq!(property("strokeColors"), Out::Any(Any::from(3.)));
    let Out::Any(Any::Buffer(geometry)) = property("strokeGeometry") else {
        panic!()
    };
    assert_eq!(geometry.len(), 16);
}

#[test]
fn precise_cuts_survive_incremental_delivery_and_repeated_fragment_edits() {
    let mut a = Document::new();
    let layer = a.add_layer();
    let line = stroke::pack_stroke(&[[0., 0., 1.], [200., 0., 1.]], stroke::HIGHLIGHT | 1);
    a.add_stroke(layer, &line);
    a.add_stroke(layer, &line);
    a.translate_strokes(layer, &[0], [10., 40.]);
    a.recolor_strokes(layer, &[0], 4);
    let first = a.stroke_id(layer, 0).unwrap();
    let neighbor = a.stroke_id(layer, 1).unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    a.cut_strokes(layer, &[([110., 40.], 5.)]);
    exchange(&mut a, &mut b);
    assert_eq!(b.layers()[0].strokes(), 3);
    let second = b.stroke_id(layer, 1).unwrap();
    assert_ne!(second, first);
    b.cut_strokes(layer, &[([165., 40.], 6.)]);
    exchange(&mut a, &mut b);
    let third = b.stroke_id(layer, 2).unwrap();
    a.translate_strokes(layer, &[1], [0., 20.]);
    b.recolor_strokes(layer, &[2], 7);
    exchange(&mut a, &mut b);
    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(doc.strokes(layer, 0), a.strokes(layer, 0));
        assert_eq!(doc.layers()[0].strokes(), 4);
        for (i, id) in [first, second, third, neighbor].into_iter().enumerate() {
            assert_eq!(doc.stroke_id(layer, i as u32), Some(id));
            assert_eq!(doc.layers()[0].stroke_index(id), Some(i as u32));
        }
        assert_eq!(stroke::unpack(doc.stroke(layer, 1).unwrap()[0]).0[1], 60.);
        assert_eq!(
            stroke::unpack(doc.stroke(layer, 2).unwrap()[0]).1,
            stroke::HIGHLIGHT | 7
        );
    }
    // Entirely erasing the first run leaves independently editable siblings.
    a.cut_strokes(
        layer,
        &[([50., 40.], 36.), ([90., 40.], 35.), ([10., 40.], 20.)],
    );
    exchange(&mut a, &mut b);
    for doc in [&a, &b] {
        assert_eq!(doc.layers()[0].stroke_index(first), None);
        assert_eq!(doc.stroke_id(layer, 0), Some(second));
        assert_eq!(doc.stroke_id(layer, 2), Some(neighbor));
    }
}
