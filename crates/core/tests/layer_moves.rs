mod common;

use myelin_core::{
    block::Id,
    doc::{Document, ElementHandle, LayerId, PaintRun},
    node::{Marks, Pos},
    stroke::pack_stroke,
};

struct Pair {
    page: Id,
    ink: Id,
}

fn setup() -> (Document, LayerId, LayerId, Pair) {
    let (mut d, page) = common::new_page(&[""]);
    let source = d.layers()[0].id;
    let target = d.add_layer();
    d.add_stroke(source, &pack_stroke(&[[0., 0., 1.], [50., 0., 1.]], 1));
    let ink = d.stroke_id(source, 0).unwrap();
    (d, source, target, Pair { page, ink })
}

fn reload(d: &Document) -> Document {
    Document::load(&d.encode()).unwrap()
}

fn exchange(a: &mut Document, b: &mut Document) {
    let mut a = a.session(Document::FORMAT).unwrap();
    let mut b = b.session(Document::FORMAT).unwrap();
    let x = a.update_since(&b.state_vector());
    let y = b.update_since(&a.state_vector());
    for _ in 0..2 {
        a.apply_update(&y).unwrap();
        b.apply_update(&x).unwrap();
    }
}

impl Pair {
    fn move_both(&self, d: &mut Document, from: LayerId, to: LayerId) {
        assert!(d.move_to_layer(&ElementHandle::Block(self.page), to));
        let index = d
            .layers()
            .iter()
            .find(|l| l.id == from)
            .unwrap()
            .stroke_index(self.ink)
            .unwrap();
        assert!(d.move_to_layer(&ElementHandle::Stroke { layer: from, index }, to));
    }

    fn check(&self, d: &Document, expected: Option<LayerId>) {
        assert_eq!(d.find_block(self.page).map(|(layer, _)| layer), expected);
        for l in d.layers() {
            let here = Some(l.id) == expected;
            assert_eq!(l.stroke_index(self.ink).is_some(), here);
            let mut blocks = 0;
            let mut strokes = 0;
            for run in l.paint_order() {
                match run {
                    PaintRun::Ink(..) => {}
                    PaintRun::Block(id) => blocks += usize::from(id == self.page),
                    PaintRun::Strokes(r) => {
                        strokes += r
                            .filter(|&i| d.stroke_id(l.id, i) == Some(self.ink))
                            .count()
                    }
                }
            }
            assert_eq!((blocks, strokes), (usize::from(here), usize::from(here)));
        }
    }
}

#[test]
fn concurrent_page_edit_survives_move_and_later_source_deletion() {
    let (mut a, src, dst, pair) = setup();
    let mut b = reload(&a);
    let node = a.nodes(pair.page)[0].id;
    pair.move_both(&mut a, src, dst);
    b.insert(
        pair.page,
        Pos { node: 0, at: 0 },
        "offline 🖋",
        &Marks::default(),
    )
    .unwrap();
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&a)] {
        pair.check(d, Some(dst));
        assert_eq!(common::texts(d, pair.page), ["offline 🖋"]);
        assert_eq!(d.nodes(pair.page)[0].id, node);
    }
    a.remove_layer(src);
    exchange(&mut a, &mut b);
    b.insert(
        pair.page,
        Pos { node: 0, at: 0 },
        "still editable ",
        &Marks::default(),
    )
    .unwrap();
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&a), &reload(&b)] {
        pair.check(d, Some(dst));
        assert_eq!(common::texts(d, pair.page), ["still editable offline 🖋"]);
        assert_eq!(d.nodes(pair.page)[0].id, node);
    }
}

#[test]
fn deleting_source_wins_over_unseen_move_out() {
    let (mut a, src, dst, pair) = setup();
    let mut b = reload(&a);
    a.remove_layer(src);
    pair.move_both(&mut b, src, dst);
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&a), &reload(&b)] {
        pair.check(d, None);
    }
}

#[test]
fn unseen_move_into_deleted_destination_falls_back_to_live_source() {
    let (mut a, src, dst, pair) = setup();
    let mut b = reload(&a);
    a.remove_layer(dst);
    pair.move_both(&mut b, src, dst);
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&a), &reload(&b)] {
        pair.check(d, Some(src));
    }
}

#[test]
fn deleting_observed_incoming_content_wins_over_a_subsequent_offline_move() {
    let (mut a, src, dst, pair) = setup();
    let third = a.add_layer();
    pair.move_both(&mut a, src, dst);
    let mut b = reload(&a);
    a.remove_layer(dst);
    pair.check(&a, None);
    pair.move_both(&mut b, dst, third);
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&a), &reload(&b)] {
        pair.check(d, None);
    }
}

#[test]
fn competing_destinations_converge_per_element() {
    let (mut a, src, dst, pair) = setup();
    let third = a.add_layer();
    let mut b = reload(&a);
    pair.move_both(&mut a, src, dst);
    pair.move_both(&mut b, src, third);
    exchange(&mut a, &mut b);
    let positions = |d: &Document| {
        let page = d.find_block(pair.page).unwrap().0;
        let ink: Vec<_> = d
            .layers()
            .iter()
            .filter(|l| l.stroke_index(pair.ink).is_some())
            .map(|l| l.id)
            .collect();
        assert_eq!(ink.len(), 1);
        assert!([dst, third].contains(&ink[0]));
        assert!([dst, third].contains(&page));
        (page, ink[0])
    };
    for d in [&b, &reload(&a), &reload(&b)] {
        assert_eq!(positions(&a), positions(d));
    }
}

#[test]
fn retained_bucket_supports_ink_edits_and_independent_splits() {
    let (mut a, src, dst, pair) = setup();
    let third = a.add_layer();
    pair.move_both(&mut a, src, dst);
    a.add_stroke(src, &pack_stroke(&[[0., 20., 1.], [100., 20., 1.]], 2));
    let other = a.stroke_id(src, 0).unwrap();
    a.remove_layer(src);
    let mut b = reload(&a);
    a.recolor_strokes(dst, &[0], 6);
    b.translate_strokes(dst, &[0], [0., 10.]);
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&b)] {
        assert_eq!(
            d.stroke(dst, 0).unwrap(),
            pack_stroke(&[[0., 10., 1.], [50., 10., 1.]], 6)
        );
        assert!(d.layers().iter().all(|l| l.stroke_index(other).is_none()));
    }
    a.cut_strokes(dst, &[([25., 10.], 3.)]);
    exchange(&mut a, &mut b);
    let pieces = |d: &Document| {
        d.layers()
            .iter()
            .find(|l| l.id == dst)
            .unwrap()
            .paint_order()
            .into_iter()
            .flat_map(|run| match run {
                PaintRun::Strokes(r) => r,
                _ => 0..0,
            })
            .map(|i| d.stroke_id(dst, i).unwrap())
            .collect::<Vec<_>>()
    };
    let split = pieces(&a);
    assert_eq!(split.len(), 2);
    assert_eq!(split[0], pair.ink);
    assert_eq!(split, pieces(&b));
    let i = b
        .layers()
        .iter()
        .find(|l| l.id == dst)
        .unwrap()
        .stroke_index(split[1])
        .unwrap();
    assert!(b.move_to_layer(
        &ElementHandle::Stroke {
            layer: dst,
            index: i
        },
        third
    ));
    b.remove_layer(dst);
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&b)] {
        assert_eq!(d.layers().len(), 1);
        assert_eq!(d.stroke_id(third, 0), Some(split[1]));
        assert_eq!(d.layers()[0].strokes(), 1);
        assert!(d.find_block(pair.page).is_none());
    }
}

#[test]
fn deleting_shared_source_only_removes_the_members_still_there() {
    let (mut a, src, dst, pair) = setup();
    let third = a.add_layer();
    assert!(a.move_to_layer(&ElementHandle::Block(pair.page), dst));
    let mut b = reload(&a);
    a.remove_layer(src);
    assert!(b.move_to_layer(
        &ElementHandle::Stroke {
            layer: src,
            index: 0
        },
        third
    ));
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&a), &reload(&b)] {
        assert_eq!(d.find_block(pair.page).unwrap().0, dst);
        assert!(
            d.layers()
                .iter()
                .all(|l| l.stroke_index(pair.ink).is_none())
        );
    }
}

#[test]
fn incoming_falls_back_to_previous_layer_after_original_bucket_loses_its_layer() {
    let (mut a, src, dst, pair) = setup();
    let third = a.add_layer();
    pair.move_both(&mut a, src, dst);
    a.remove_layer(src);
    let mut b = reload(&a);
    a.remove_layer(third);
    pair.move_both(&mut b, dst, third);
    exchange(&mut a, &mut b);
    for d in [&a, &b, &reload(&a), &reload(&b)] {
        pair.check(d, Some(dst));
    }
}

#[test]
fn independent_reader_sees_only_metadata_on_layers_and_sparse_destinations() {
    use yrs::{Any, Array, Doc, Map, Out, Transact, Update, updates::decoder::Decode};
    let (mut d, src, dst, pair) = setup();
    let raw = Doc::new();
    let records = raw.get_or_insert_map("layers");
    let buckets = raw.get_or_insert_map("buckets");
    let routes = raw.get_or_insert_map("destinations");
    let merge = |d: &Document| {
        raw.transact_mut()
            .apply_update(Update::decode_v1(&d.encode()[8..]).unwrap())
            .unwrap();
    };
    merge(&d);
    assert_eq!(routes.len(&raw.transact()), 0);
    pair.move_both(&mut d, src, dst);
    d.remove_layer(src);
    merge(&d);
    let txn = raw.transact();
    assert!(!records.contains_key(&txn, &src.to_string()));
    let Out::YMap(visible) = records.get(&txn, &dst.to_string()).unwrap() else {
        panic!()
    };
    assert!(!visible.contains_key(&txn, "blocks"));
    assert!(!visible.contains_key(&txn, "strokes"));
    let Out::YMap(bucket) = buckets.get(&txn, &src.to_string()).unwrap() else {
        panic!()
    };
    let Out::YMap(blocks) = bucket.get(&txn, "blocks").unwrap() else {
        panic!()
    };
    assert!(blocks.contains_key(&txn, &pair.page.to_string()));
    let Out::YArray(array) = bucket.get(&txn, "strokes").unwrap() else {
        panic!()
    };
    assert_eq!(array.len(&txn), 1);
    let Some(Out::Any(Any::Buffer(base))) = array.get(&txn, 0) else {
        panic!()
    };
    assert_eq!(&base[..16], pair.ink.as_bytes());
    let expected = [src.as_bytes().as_slice(), src.as_bytes(), dst.as_bytes()].concat();
    assert!(!routes.contains_key(&txn, &pair.ink.to_string()));
    let Some(Out::YMap(ink_placement)) = bucket.get(&txn, "inkPlacement") else {
        panic!()
    };
    for (map, id) in [(routes, pair.page), (ink_placement, pair.ink)] {
        let Out::Any(Any::Buffer(record)) = map.get(&txn, &id.to_string()).unwrap() else {
            panic!()
        };
        assert_eq!(record.as_ref(), expected.as_slice());
    }
}

#[test]
fn routing_rebuilds_only_the_affected_component() {
    let (mut a, source, target, pair) = setup();
    let next = a.add_layer();
    let unrelated_source = a.add_layer();
    let unrelated_target = a.add_layer();
    let points = pack_stroke(&[[2., 1., 1.], [52., 1., 1.]], 2);
    a.add_stroke(unrelated_source, &points);
    let unrelated = a.stroke_id(unrelated_source, 0).unwrap();
    assert!(a.move_to_layer(
        &ElementHandle::Stroke {
            layer: unrelated_source,
            index: 0,
        },
        unrelated_target,
    ));
    pair.move_both(&mut a, source, target);
    let mut b = reload(&a);
    let epochs = |doc: &Document| {
        [unrelated_source, unrelated_target].map(|id| {
            doc.layers()
                .iter()
                .find(|layer| layer.id == id)
                .unwrap()
                .epoch()
        })
    };
    let local_epochs = epochs(&a);
    let remote_epochs = epochs(&b);
    let other_ink = |doc: &Document| {
        doc.layers()
            .iter()
            .find(|layer| layer.id == unrelated_target)
            .unwrap()
            .stroke_index(unrelated)
    };

    pair.move_both(&mut a, target, next);
    exchange(&mut a, &mut b);
    for doc in [&a, &b, &reload(&a)] {
        pair.check(doc, Some(next));
        assert_eq!(other_ink(doc), Some(0));
    }
    assert_eq!(epochs(&a), local_epochs);
    assert_eq!(epochs(&b), remote_epochs);

    let next_epoch = b
        .layers()
        .iter()
        .find(|layer| layer.id == next)
        .unwrap()
        .epoch();
    a.add_stroke(next, &points);
    let order = |doc: &Document| {
        let layer = doc.layers().iter().find(|layer| layer.id == next).unwrap();
        layer
            .paint_order()
            .into_iter()
            .filter_map(|run| match run {
                PaintRun::Strokes(range) => {
                    Some(range.map(|i| doc.stroke_id(next, i).unwrap()))
                }
                PaintRun::Ink(..) => None,
                PaintRun::Block(_) => None,
            })
            .flatten()
            .collect::<Vec<_>>()
    };
    let expected = order(&a);
    assert_eq!(expected.len(), 2);
    assert_eq!(expected[0], pair.ink);
    exchange(&mut a, &mut b);
    assert_eq!(
        b.layers()
            .iter()
            .find(|layer| layer.id == next)
            .unwrap()
            .epoch(),
        next_epoch
    );
    assert_eq!(order(&b), expected);
    assert_eq!(order(&reload(&b)), expected);
    assert_eq!(epochs(&a), local_epochs);
    assert_eq!(epochs(&b), remote_epochs);
}

#[test]
fn moving_a_foreground_block_preserves_both_ink_epochs() {
    let mut a = Document::new();
    let source = a.add_layer();
    let target = a.add_layer();
    let points = pack_stroke(&[[2., 1., 1.], [52., 1., 1.]], 2);
    a.add_stroke(source, &points);
    a.add_stroke(target, &points);
    let block = a
        .add_block(
            source,
            [1., 2., 80., 24.],
            myelin_core::block::BlockKind::Text {
                text: "route me".into(),
                size: 16.,
                color: 1,
            },
        )
        .unwrap();
    let mut b = reload(&a);
    let epochs = |doc: &Document| {
        doc.layers()
            .iter()
            .map(|layer| layer.epoch())
            .collect::<Vec<_>>()
    };
    let local_epochs = epochs(&a);
    let peer_epochs = epochs(&b);
    for destination in [target, source, target, source] {
        assert!(a.move_to_layer(&ElementHandle::Block(block), destination));
        exchange(&mut a, &mut b);
        for doc in [&a, &b, &reload(&b)] {
            assert_eq!(
                doc.find_block(block).map(|(layer, _)| layer),
                Some(destination)
            );
            for layer in doc.layers() {
                let mut expected = vec![PaintRun::Strokes(0..1)];
                if layer.id == destination {
                    expected.push(PaintRun::Block(block));
                }
                assert_eq!(layer.paint_order(), expected);
            }
        }
        assert_eq!(epochs(&a), local_epochs);
        assert_eq!(epochs(&b), peer_epochs);
    }
}

#[test]
fn ordinary_stroke_routes_preserve_epochs_and_restore_owner_slot() {
    fn ids(doc: &Document, layer: Id) -> Vec<Id> {
        let layer = doc.layers().iter().find(|l| l.id == layer).unwrap();
        layer
            .paint_order()
            .iter()
            .flat_map(|run| match run {
                PaintRun::Strokes(r) => r.clone(),
                PaintRun::Ink(..) => 0..0,
                PaintRun::Block(_) => 0..0,
            })
            .map(|index| doc.stroke_id(layer.id, index).unwrap())
            .collect()
    }

    let mut a = Document::new();
    let owner = a.add_layer();
    let target = a.add_layer();
    let points = pack_stroke(&[[2., 1., 1.], [52., 1., 1.]], 2);
    for _ in 0..3 {
        a.add_stroke(owner, &points);
        a.add_stroke(target, &points);
    }
    let home = ids(&a, owner);
    let away = ids(&a, target);
    let id = home[1];
    let mut b = reload(&a);
    let epochs = |doc: &Document| [doc.layers()[0].epoch(), doc.layers()[1].epoch()];
    let local = epochs(&a);
    let remote = epochs(&b);

    for (from, to) in [
        (owner, target),
        (target, owner),
        (owner, target),
        (target, owner),
    ] {
        let index = a
            .layers()
            .iter()
            .find(|l| l.id == from)
            .unwrap()
            .stroke_index(id)
            .unwrap();
        assert!(a.move_to_layer(&ElementHandle::Stroke { layer: from, index }, to));
        exchange(&mut a, &mut b);
        assert_eq!(epochs(&a), local);
        assert_eq!(epochs(&b), remote);
        let expected_owner = if to == owner {
            vec![home[0], home[2], id]
        } else {
            vec![home[0], home[2]]
        };
        let mut expected_target = away.clone();
        if to == target {
            expected_target.push(id);
        }
        for doc in [&a, &b, &reload(&b)] {
            assert_eq!(ids(doc, owner), expected_owner);
            assert_eq!(ids(doc, target), expected_target);
        }
    }
    let index = a.layers()[0].stroke_index(id).unwrap();
    a.remove_stroke(owner, index);
    exchange(&mut a, &mut b);
    for doc in [&a, &b, &reload(&b)] {
        assert_eq!(ids(doc, owner), [home[0], home[2]]);
        assert_eq!(ids(doc, target), away);
    }
}

#[test]
fn repeated_moves_retain_one_live_marker_per_object_until_deletion() {
    use yrs::{Any, Array, Doc, Map, Out, Transact, Update, updates::decoder::Decode};

    fn live_records(doc: &Document) -> (usize, u32) {
        let raw = Doc::new();
        let buckets = raw.get_or_insert_map("buckets");
        let destinations = raw.get_or_insert_map("destinations");
        raw.transact_mut()
            .apply_update(Update::decode_v1(&doc.encode()[Document::FORMAT.len()..]).unwrap())
            .unwrap();
        let txn = raw.transact();
        let mut markers = 0;
        let mut routes = destinations.len(&txn);
        for (_, value) in buckets.iter(&txn) {
            let Out::YMap(bucket) = value else { continue };
            let Some(Out::YArray(strokes)) = bucket.get(&txn, "strokes") else {
                continue;
            };
            if let Some(Out::YMap(placements)) = bucket.get(&txn, "inkPlacement") {
                routes += placements.len(&txn);
            }
            markers += strokes.iter(&txn).filter(|item| {
                matches!(item, Out::Any(Any::Buffer(bytes)) if bytes.len() == 33 && bytes[0] == 1)
            }).count();
        }
        (markers, routes)
    }

    let (mut a, source, target, pair) = setup();
    let mut b = reload(&a);
    for (from, to) in [(source, target), (target, source)]
        .into_iter()
        .cycle()
        .take(41)
    {
        pair.move_both(&mut a, from, to);
        exchange(&mut a, &mut b);
        pair.check(&b, Some(to));
        for doc in [&a, &b, &reload(&a)] {
            assert_eq!(live_records(doc), (2, 2));
        }
    }

    let moved_index = a.layers()[1].stroke_index(pair.ink).unwrap();
    a.remove_stroke(target, moved_index);
    a.remove_block(pair.page);
    exchange(&mut a, &mut b);
    for doc in [&a, &b, &reload(&a)] {
        pair.check(doc, None);
        assert_eq!(live_records(doc), (0, 0));
    }
}

#[test]
fn raw_yrs_undo_restores_an_observed_cross_layer_placement() {
    use yrs::{Doc, ReadTxn, Transact, Update, undo::UndoManager, updates::decoder::Decode};

    let (mut author, source, target, pair) = setup();
    let alternate = author.add_layer();
    pair.move_both(&mut author, source, target);
    let mut peer = reload(&author);

    let raw = Doc::new();
    let layers = raw.get_or_insert_map("layers");
    let order = raw.get_or_insert_array("layerOrder");
    let buckets = raw.get_or_insert_map("buckets");
    let destinations = raw.get_or_insert_map("destinations");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&author.encode()[Document::FORMAT.len()..]).unwrap())
        .unwrap();
    let mut undo = UndoManager::<()>::new();
    undo.expand_scope(&raw, &layers);
    undo.expand_scope(&raw, &order);
    undo.expand_scope(&raw, &buckets);
    undo.expand_scope(&raw, &destinations);

    pair.move_both(&mut author, target, alternate);
    let delta = author
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&raw.transact().state_vector());
    raw.transact_mut()
        .apply_update(Update::decode_v1(&delta).unwrap())
        .unwrap();

    for (step, expected) in [alternate, target, alternate].into_iter().enumerate() {
        if step == 1 {
            assert!(undo.undo_blocking());
        } else if step == 2 {
            assert!(undo.redo_blocking());
        }
        let mut session = peer.session(Document::FORMAT).unwrap();
        let delta = raw
            .transact()
            .encode_state_as_update_v1(&session.state_vector());
        session.apply_update(&delta).unwrap();
        session.apply_update(&delta).unwrap();
        pair.check(&peer, Some(expected));
        pair.check(&reload(&peer), Some(expected));
    }
}

#[test]
fn assignments_from_the_wrong_register_do_not_move_content() {
    use yrs::{Any, Doc, Map, Out, ReadTxn, Transact, Update, updates::decoder::Decode};

    let (mut peer, source, target, pair) = setup();
    let raw = Doc::new();
    let blocks = raw.get_or_insert_map("destinations");
    let buckets = raw.get_or_insert_map("buckets");
    let mut txn = raw.transact_mut();
    txn.apply_update(Update::decode_v1(&peer.encode()[Document::FORMAT.len()..]).unwrap())
        .unwrap();
    let Some(Out::YMap(bucket)) = buckets.get(&txn, &source.to_string()) else {
        panic!()
    };
    let Some(Out::YMap(ink)) = bucket.get(&txn, "inkPlacement") else {
        panic!()
    };
    let route = Any::Buffer(
        [
            source.as_bytes().as_slice(),
            source.as_bytes(),
            target.as_bytes(),
        ]
        .concat()
        .into(),
    );
    blocks.insert(&mut txn, pair.ink.to_string(), route.clone());
    ink.insert(&mut txn, pair.page.to_string(), route);
    let mut session = peer.session(Document::FORMAT).unwrap();
    session
        .apply_update(&txn.encode_state_as_update_v1(&session.state_vector()))
        .unwrap();

    pair.check(&peer, Some(source));
    pair.check(&reload(&peer), Some(source));
}

#[test]
fn canvas_history_orders_text_routing_and_layer_order_without_undoing_peer_edits() {
    let (mut doc, source, target, pair) = setup();
    let mut local = reload(&doc);
    local.enable_canvas_history();
    local
        .insert(
            pair.page,
            Pos { node: 0, at: 0 },
            "local",
            &Marks::default(),
        )
        .unwrap();
    local.canvas_undo_boundary();
    pair.move_both(&mut local, source, target);
    local.canvas_undo_boundary();
    local.move_layer(target, 0);
    assert!(local.set_block_layout_height(pair.page, 480.));

    doc.insert(pair.page, Pos { node: 0, at: 0 }, "peer", &Marks::default())
        .unwrap();
    exchange(&mut local, &mut doc);

    assert!(local.canvas_undo(false));
    assert_eq!(local.layers()[0].id, source);
    assert_eq!(local.find_block(pair.page).unwrap().1.rect[3], 480.);
    pair.check(&local, Some(target));
    assert!(local.canvas_undo(false));
    pair.check(&local, Some(source));
    assert!(local.canvas_undo(false));
    assert_eq!(local.nodes(pair.page)[0].text, "peer");
    assert!(!local.canvas_undo(false));
    assert!(local.canvas_undo(true));
    assert!(local.canvas_undo(true));
    assert!(local.canvas_undo(true));
    assert_eq!(local.layers()[0].id, target);
    pair.check(&local, Some(target));

    exchange(&mut local, &mut doc);
    pair.check(&doc, Some(target));
    assert_eq!(local.nodes(pair.page)[0].text, doc.nodes(pair.page)[0].text);
    assert_eq!(doc.find_block(pair.page).unwrap().1.rect[3], 480.);
    assert_eq!(doc.layers()[0].id, target);
    let mut reopened = reload(&local);
    pair.check(&reopened, Some(target));
    assert_eq!(reopened.layers()[0].id, target);
    assert!(!reopened.canvas_undo(false));
}
