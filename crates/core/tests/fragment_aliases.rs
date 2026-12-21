use myelin_core::{
    block::Id,
    doc::{Document, LayerId},
    stroke,
};

fn split(x: f32) -> (Document, Document, LayerId, Id, Id) {
    let mut a = Document::new();
    let layer = a.add_layer();
    a.add_stroke(
        layer,
        &stroke::pack_stroke(&[[0., 0., 1.], [240., 0., 1.]], 1),
    );
    a.translate_strokes(layer, &[0], [3., 6.]);
    a.recolor_strokes(layer, &[0], 2);
    let mut b = Document::load(&a.encode()).unwrap();
    a.cut_strokes(layer, &[([83., 6.], 5.)]);
    b.cut_strokes(layer, &[([x + 3., 6.], 5.)]);
    let aid = a.stroke_id(layer, 1).unwrap();
    let bid = b.stroke_id(layer, 1).unwrap();
    assert_ne!(aid, bid);
    (a, b, layer, aid, bid)
}

fn exchange(a: &mut Document, b: &mut Document) {
    let mut a = a.session(Document::FORMAT).unwrap();
    let mut b = b.session(Document::FORMAT).unwrap();
    let l = a.update_since(&b.state_vector());
    let r = b.update_since(&a.state_vector());
    for _ in 0..2 {
        b.apply_update(&l).unwrap();
        a.apply_update(&r).unwrap();
    }
}

#[test]
fn offline_edits_through_either_uuid_override_inherited_values() {
    for x in [80., 88.] {
        let (mut a, mut b, l, left, right) = split(x);
        a.translate_strokes(l, &[1], [0., 10.]);
        b.recolor_strokes(l, &[1], 7);
        exchange(&mut a, &mut b);
        let expected = if x == 80. { left.max(right) } else { right };
        for d in [&a, &b, &Document::load(&a.encode()).unwrap()] {
            assert_eq!(d.layers()[0].strokes(), 2);
            assert_eq!(d.stroke_id(l, 1), Some(expected));
            for id in [left, right] {
                assert_eq!(d.layers()[0].stroke_index(id), Some(1));
            }
            let (p, c, _) = stroke::unpack(d.stroke(l, 1).unwrap()[0]);
            assert_eq!((p[1], c), (16., 7));
        }
        a.remove_stroke(l, 0);
        exchange(&mut a, &mut b);
        assert_eq!(b.layers()[0].stroke_index(left), Some(0));
        b.remove_stroke(l, 0);
        exchange(&mut a, &mut b);
        assert_eq!(a.layers()[0].stroke_index(left), None);
        assert_eq!(a.layers()[0].stroke_index(right), None);
    }
}

#[test]
fn canonical_explicit_edit_wins_and_later_edit_clears_the_other_key() {
    let (mut a, mut b, l, left, right) = split(88.);
    a.recolor_strokes(l, &[1], 5);
    b.recolor_strokes(l, &[1], 6);
    exchange(&mut a, &mut b);
    for d in [&a, &b] {
        assert_eq!(d.stroke_id(l, 1), Some(right));
        assert_eq!(stroke::unpack(d.stroke(l, 1).unwrap()[0]).1, 6);
    }
    let index = a.layers()[0].stroke_index(left).unwrap();
    a.recolor_strokes(l, &[index], 9);
    exchange(&mut a, &mut b);
    let d = Document::load(&b.encode()).unwrap();
    assert_eq!(stroke::unpack(d.stroke(l, 1).unwrap()[0]).1, 9);

    use yrs::{Doc, Map, Out, Transact, Update, updates::decoder::Decode};
    let raw = Doc::new();
    let buckets = raw.get_or_insert_map("buckets");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&d.encode()[8..]).unwrap())
        .unwrap();
    let txn = raw.transact();
    let Out::YMap(layer) = buckets.get(&txn, &l.to_string()).unwrap() else {
        panic!()
    };
    let Out::YMap(colors) = layer.get(&txn, "strokeColors").unwrap() else {
        panic!()
    };
    assert!(colors.contains_key(&txn, &right.to_string()));
    assert!(!colors.contains_key(&txn, &left.to_string()));
}

#[test]
fn late_alias_updates_invalidate_the_canonical_slot() {
    let (mut a, mut b, l, alias, canonical) = split(88.);
    let mut offline = Document::load(&a.encode()).unwrap();
    exchange(&mut a, &mut b);
    let epoch = a.layers()[0].epoch();
    let cursor = a.layers()[0].edit_cursor();
    offline.recolor_strokes(l, &[1], 10);
    exchange(&mut a, &mut offline);
    assert_eq!(a.layers()[0].epoch(), epoch);
    assert_eq!(a.layers()[0].edits_since(cursor).unwrap(), [canonical]);
    assert_eq!(a.layers()[0].stroke_index(alias), Some(1));
    assert_eq!(stroke::unpack(a.stroke(l, 1).unwrap()[0]).1, 10);
    assert_eq!(
        a.strokes(l, 0),
        Document::load(&a.encode()).unwrap().strokes(l, 0)
    );
}

#[test]
fn deleting_a_middle_piece_does_not_alias_its_sibling() {
    let (mut a, mut b, l, left, right) = split(150.);
    exchange(&mut a, &mut b);
    assert_eq!(a.layers()[0].strokes(), 3);
    a.remove_stroke(l, 1);
    exchange(&mut a, &mut b);
    for d in [&a, &b] {
        assert_eq!(d.layers()[0].stroke_index(left), None);
        assert_eq!(d.layers()[0].stroke_index(right), Some(1));
    }
}

#[test]
fn offline_geometry_and_a_further_cut_follow_the_surviving_alias() {
    let (mut a, mut b, l, alias, canonical) = split(88.);
    let replacement = stroke::pack_stroke(&[[120., 0., 1.], [230., 0., 1.]], 3);
    assert!(a.set_stroke_geometry(l, 1, &replacement));
    a.cut_strokes(l, &[([173., 6.], 5.)]);
    let child = a.stroke_id(l, 2).unwrap();
    exchange(&mut a, &mut b);
    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(doc.layers()[0].strokes(), 3);
        assert_eq!(doc.layers()[0].stroke_index(alias), Some(1));
        assert_eq!(doc.stroke_id(l, 1), Some(canonical));
        assert_eq!(doc.stroke_id(l, 2), Some(child));
        assert_eq!(doc.stroke(l, 2), a.stroke(l, 2));
    }
}

#[test]
fn replacing_one_merged_piece_preserves_its_independent_sibling() {
    let (mut a, mut b, l, _, _) = split(88.);
    let first = stroke::pack_stroke(&[[120., 0., 1.], [230., 0., 1.]], 3);
    assert!(a.set_stroke_geometry(l, 1, &first));
    a.cut_strokes(l, &[([173., 6.], 5.)]);
    exchange(&mut a, &mut b);
    let next = stroke::pack_stroke(&[[120., 0., 1.], [260., 0., 1.]], 3);
    assert!(b.set_stroke_geometry(l, 1, &next));
    let loaded = Document::load(&b.encode()).unwrap();
    assert_eq!(loaded.layers()[0].strokes(), 3);
    assert_eq!(b.layers()[0].strokes(), loaded.layers()[0].strokes());
    assert_eq!(b.strokes(l, 0), loaded.strokes(l, 0));
}

#[test]
fn moved_alias_survives_a_wider_concurrent_cut_and_source_deletion() {
    let (mut a, mut b, src, alias, canonical) = split(88.);
    let dst = a.add_layer();
    assert!(a.move_to_layer(
        &myelin_core::doc::ElementHandle::Stroke {
            layer: src,
            index: 1
        },
        dst
    ));
    exchange(&mut a, &mut b);
    for doc in [&a, &b] {
        assert_eq!(doc.stroke_id(dst, 0), Some(canonical));
        assert_eq!(
            doc.layers()
                .iter()
                .find(|l| l.id == dst)
                .unwrap()
                .stroke_index(alias),
            Some(0)
        );
    }
    a.remove_layer(src);
    exchange(&mut a, &mut b);
    for doc in [&a, &b, &Document::load(&b.encode()).unwrap()] {
        assert_eq!(doc.stroke_id(dst, 0), Some(canonical));
        assert_eq!(doc.layers()[0].strokes(), 1);
    }
}
