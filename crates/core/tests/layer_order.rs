use myelin_core::doc::{Document, LayerId};
use yrs::{Any, Array, Doc, Map, Out, Transact, Update, updates::decoder::Decode};

fn ids(doc: &Document) -> Vec<LayerId> {
    doc.layers()
        .iter()
        .enumerate()
        .map(|(i, l)| {
            assert_eq!(l.order, i as f64);
            l.id
        })
        .collect()
}

fn sync(a: &mut Document, b: &mut Document) {
    let mut x = a.session(Document::FORMAT).unwrap();
    let mut y = b.session(Document::FORMAT).unwrap();
    let dx = x.update_since(&y.state_vector());
    let dy = y.update_since(&x.state_vector());
    for _ in 0..2 {
        x.apply_update(&dy).unwrap();
        y.apply_update(&dx).unwrap();
    }
}

#[test]
fn repeated_insertion_at_one_gap_has_no_precision_limit() {
    let mut a = Document::new();
    let mut expected: Vec<_> = (0..5).map(|_| a.add_layer()).collect();
    let mut b = Document::load(&a.encode()).unwrap();
    let epoch = b.epoch();
    for _ in 0..256 {
        let id = expected.pop().unwrap();
        expected.insert(2, id);
        a.move_layer(id, 2);
        assert_eq!(ids(&a), expected);
    }
    sync(&mut a, &mut b);
    assert_eq!(b.epoch(), epoch);
    assert_eq!(ids(&b), expected);
    assert_eq!(ids(&Document::load(&a.encode()).unwrap()), expected);
}

#[test]
fn concurrent_layer_moves_keep_one_placement_per_layer() {
    let mut a = Document::new();
    let [w, x, y, z] = std::array::from_fn(|_| a.add_layer());
    let mut b = Document::load(&a.encode()).unwrap();
    a.move_layer(x, 3);
    b.move_layer(y, 0);
    sync(&mut a, &mut b);
    assert_eq!(ids(&a), [y, w, z, x]);
    assert_eq!(ids(&b), ids(&a));
    a.move_layer(w, 3);
    b.move_layer(w, 0);
    sync(&mut a, &mut b);
    assert_eq!(ids(&a), ids(&b));
    assert!(ids(&a) == [w, y, z, x] || ids(&a) == [y, z, x, w]);
    a.move_layer(w, 2);
    b.remove_layer(w);
    sync(&mut a, &mut b);
    for d in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(ids(d), [y, z, x]);
    }
}

#[test]
fn layer_wire_uses_binary_marker_and_independent_token() {
    let mut d = Document::new();
    let a = d.add_layer();
    let b = d.add_layer();
    d.shift_layer(a, isize::MAX);
    let raw = Doc::new();
    let layers = raw.get_or_insert_map("layers");
    let order = raw.get_or_insert_array("layerOrder");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&d.encode()[8..]).unwrap())
        .unwrap();
    let txn = raw.transact();
    assert_eq!(order.len(&txn), 2);
    for (i, id) in [b, a].into_iter().enumerate() {
        let Out::Any(Any::Buffer(record)) = order.get(&txn, i as u32).unwrap() else {
            panic!()
        };
        let Out::YMap(layer) = layers.get(&txn, &id.to_string()).unwrap() else {
            panic!()
        };
        let Out::Any(Any::Buffer(token)) = layer.get(&txn, "placement").unwrap() else {
            panic!()
        };
        assert_eq!(record.len(), 33);
        assert_eq!(record[0], 1);
        assert_eq!(&record[1..17], id.as_bytes());
        assert_eq!(&record[17..], token.as_ref());
        assert!(!layer.contains_key(&txn, "order"));
    }
}

#[test]
fn missing_marker_then_append_and_late_delivery_match_reload() {
    use yrs::ReadTxn;
    let mut a = Document::new();
    let orphan = a.add_layer();
    let raw = Doc::new();
    let order = raw.get_or_insert_array("layerOrder");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&a.encode()[8..]).unwrap())
        .unwrap();
    let Out::Any(marker) = order.get(&raw.transact(), 0).unwrap() else {
        panic!()
    };
    order.remove(&mut raw.transact_mut(), 0);
    let apply = |doc: &mut Document| {
        let mut session = doc.session(Document::FORMAT).unwrap();
        let delta = raw
            .transact()
            .encode_state_as_update_v1(&session.state_vector());
        session.apply_update(&delta).unwrap();
    };
    apply(&mut a);
    let fresh = a.add_layer();
    assert_eq!(ids(&a), ids(&Document::load(&a.encode()).unwrap()));
    assert_eq!(ids(&a), [fresh, orphan]);
    raw.transact_mut()
        .apply_update(Update::decode_v1(&a.encode()[8..]).unwrap())
        .unwrap();
    order.insert(&mut raw.transact_mut(), 0, marker);
    apply(&mut a);
    assert_eq!(ids(&a), [orphan, fresh]);
    assert_eq!(ids(&a), ids(&Document::load(&a.encode()).unwrap()));
}

#[test]
fn yrs_undo_restores_both_layer_roots_on_peer() {
    use yrs::{ReadTxn, undo::UndoManager};
    let mut a = Document::new();
    let [x, y, z] = std::array::from_fn(|_| a.add_layer());
    let mut b = Document::load(&a.encode()).unwrap();
    let raw = Doc::new();
    let layers = raw.get_or_insert_map("layers");
    let seq = raw.get_or_insert_array("layerOrder");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&a.encode()[8..]).unwrap())
        .unwrap();
    let mut undo = UndoManager::<()>::new();
    undo.expand_scope(&raw, &layers);
    undo.expand_scope(&raw, &seq);
    a.move_layer(x, 2);
    let update = a
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&raw.transact().state_vector());
    raw.transact_mut()
        .apply_update(Update::decode_v1(&update).unwrap())
        .unwrap();
    for (step, expected) in [[y, z, x], [x, y, z], [y, z, x]].into_iter().enumerate() {
        if step == 1 {
            assert!(undo.undo_blocking());
        } else if step == 2 {
            assert!(undo.redo_blocking());
        }
        let mut session = b.session(Document::FORMAT).unwrap();
        let delta = raw
            .transact()
            .encode_state_as_update_v1(&session.state_vector());
        session.apply_update(&delta).unwrap();
        assert_eq!(ids(&b), expected);
        assert_eq!(ids(&Document::load(&b.encode()).unwrap()), expected);
    }
}
