use myelin_core::{
    block::{BlockId, BlockKind, Page},
    doc::{Document, ElementHandle},
    node::{Kind, NodeData, Pos},
    stroke,
};

const FRAME: [f32; 4] = [100.0, 200.0, 700.0, 1000.0];

fn page(paras: &[&str]) -> (Document, BlockId) {
    let mut d = Document::new();
    let l = d.add_layer();
    let id = d
        .add_block(l, FRAME, BlockKind::Page(Page::custom()))
        .unwrap();
    for (i, p) in paras.iter().enumerate() {
        d.insert_node(id, i, NodeData::plain(Kind::Para, p))
            .unwrap();
    }
    (d, id)
}

fn line(x: f32, y: f32) -> Vec<[u32; 2]> {
    stroke::pack_stroke(&[[x, y, 2.0], [x + 40.0, y + 10.0, 2.0]], 1)
}

fn stroke_at(d: &mut Document, x: f32, y: f32) -> ElementHandle {
    let layer = d.layers()[0].id;
    d.add_stroke(layer, &line(x, y));
    ElementHandle::Stroke {
        layer,
        index: d.layers()[0].strokes() - 1,
    }
}

fn near(a: [f32; 4], b: [f32; 4]) {
    assert!(
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.1),
        "{a:?} != {b:?}"
    );
}

fn offsets(d: &Document, page: BlockId) -> Vec<usize> {
    d.page_slots(page).iter().map(|s| s.node).collect()
}

#[test]
fn anchor_follows_nodes_edited_before_it_and_collapses_when_its_node_is_deleted() {
    let (mut d, id) = page(&["first", "second", "third"]);
    let s = stroke_at(&mut d, 150.0, 300.0);
    d.anchor(&s, id, 1, [0.0, 80.0], false).unwrap();
    assert_eq!(offsets(&d, id), [1]);
    d.insert_node(id, 0, NodeData::plain(Kind::Para, "new"))
        .unwrap();
    assert_eq!(offsets(&d, id), [2]);
    d.insert(
        id,
        Pos { node: 2, at: 0 },
        "typing in it moves nothing ",
        &Default::default(),
    )
    .unwrap();
    d.split(id, Pos { node: 2, at: 3 }).unwrap();
    assert_eq!(offsets(&d, id), [2]);
    d.remove_node(id, 2).unwrap();
    assert_eq!(offsets(&d, id), [2], "collapses to where the node was");
    d.remove_node(id, 2).unwrap();
    d.remove_node(id, 2).unwrap();
    assert_eq!(offsets(&d, id), [2], "after the last node");
    d.page_undo_boundary(id);
    d.remove_node(id, 0).unwrap();
    assert_eq!(offsets(&d, id), [1]);
}

#[test]
fn concurrent_remote_node_edits_move_the_anchor() {
    let (mut a, id) = page(&["first", "second"]);
    let s = stroke_at(&mut a, 150.0, 300.0);
    a.anchor(&s, id, 1, [0.0, 80.0], true).unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    b.insert_node(id, 0, NodeData::plain(Kind::Para, "remote"))
        .unwrap();
    a.insert_node(id, 2, NodeData::plain(Kind::Para, "local"))
        .unwrap();
    a.apply_snapshot(&b.encode()).unwrap();
    b.apply_snapshot(&a.encode()).unwrap();
    assert_eq!(offsets(&a, id), [2]);
    assert_eq!(a.page_slots(id), b.page_slots(id));
}

#[test]
fn stroke_anchor_and_unlink_round_trip_preserves_world_position() {
    let (mut d, id) = page(&["some text"]);
    let s = stroke_at(&mut d, 150.0, 300.0);
    let before = d.bounds(&s).unwrap();
    let ink = d.anchor(&s, id, 1, [0.0, 37.3], false).unwrap();
    assert_eq!(d.layers()[0].strokes(), 0);
    near(d.bounds(&ink).unwrap(), before);
    assert_eq!(d.anchored(&ink), Some((id, false)));
    let back = d.unanchor(&ink).unwrap();
    near(d.bounds(&back).unwrap(), before);
    assert!(d.page_slots(id).is_empty());
    assert_eq!(d.anchored(&ink), None);
}

#[test]
fn anchored_elements_move_with_their_frame_and_their_origin() {
    let (mut d, id) = page(&["some text"]);
    let layer = d.layers()[0].id;
    let block = d
        .add_block(
            layer,
            [300.0, 400.0, 80.0, 30.0],
            BlockKind::Text {
                text: "t".into(),
                size: 20.0,
                color: 0,
            },
        )
        .unwrap();
    let s = stroke_at(&mut d, 150.0, 300.0);
    let (b0, i0) = (
        d.bounds(&ElementHandle::Block(block)).unwrap(),
        d.bounds(&s).unwrap(),
    );
    let ink = d.anchor(&s, id, 0, [0.0, 10.0], false).unwrap();
    d.anchor(&ElementHandle::Block(block), id, 0, [0.0, 10.0], true)
        .unwrap();
    d.set_rect(
        &ElementHandle::Block(id),
        [FRAME[0] + 50.0, FRAME[1] + 30.0, FRAME[2], FRAME[3]],
    );
    let moved = |r: [f32; 4]| [r[0] + 50.0, r[1] + 30.0, r[2], r[3]];
    near(d.bounds(&ink).unwrap(), moved(i0));
    near(d.bounds(&ElementHandle::Block(block)).unwrap(), moved(b0));
    // The text reflowed: the editor reports a new origin and both follow it.
    assert!(d.set_origins(&[
        (
            match ink {
                ElementHandle::Ink { id, .. } => id,
                _ => unreachable!(),
            },
            [0.0, 60.0]
        ),
        (block, [0.0, 60.0])
    ]));
    near(
        d.bounds(&ink).unwrap(),
        [i0[0] + 50.0, i0[1] + 80.0, i0[2], i0[3]],
    );
    assert_eq!(d.find_block(block).unwrap().1.rect[1], b0[1] + 80.0);
    assert_eq!(
        d.page_slots(id)
            .iter()
            .map(|s| s.gap.is_some())
            .collect::<Vec<_>>(),
        [false, true]
    );
}

#[test]
fn dragging_anchored_ink_keeps_its_gap_distance_and_unlinking_a_block_keeps_its_place() {
    let (mut d, id) = page(&["some text"]);
    let layer = d.layers()[0].id;
    let block = d
        .add_block(
            layer,
            [300.0, 400.0, 80.0, 30.0],
            BlockKind::Text {
                text: "t".into(),
                size: 20.0,
                color: 0,
            },
        )
        .unwrap();
    d.anchor(&ElementHandle::Block(block), id, 0, [0.0, 100.0], true)
        .unwrap();
    // Top at 400 is 100 below the origin at y = 300.
    assert_eq!(d.page_slots(id)[0].gap, Some(130.0));
    d.set_rect(&ElementHandle::Block(block), [310.0, 450.0, 80.0, 30.0]);
    assert_eq!(
        d.find_block(block).unwrap().1.rect,
        [310.0, 450.0, 80.0, 30.0]
    );
    d.unanchor(&ElementHandle::Block(block)).unwrap();
    let b = Document::load(&d.encode()).unwrap();
    assert_eq!(
        b.find_block(block).unwrap().1.rect,
        [310.0, 450.0, 80.0, 30.0]
    );
    assert!(b.find_block(block).unwrap().1.anchor.is_none());
}

#[test]
fn anchors_round_trip_and_ink_goes_with_its_frame() {
    let (mut d, id) = page(&["some text"]);
    let layer = d.layers()[0].id;
    let block = d
        .add_block(
            layer,
            [300.0, 400.0, 80.0, 30.0],
            BlockKind::Text {
                text: "t".into(),
                size: 20.0,
                color: 0,
            },
        )
        .unwrap();
    let s = stroke_at(&mut d, 150.0, 300.0);
    let ink = d.anchor(&s, id, 0, [0.0, 10.0], false).unwrap();
    d.anchor(&ElementHandle::Block(block), id, 1, [0.0, 10.0], true)
        .unwrap();
    let loaded = Document::load(&d.encode()).unwrap();
    assert_eq!(loaded.page_slots(id), d.page_slots(id));
    assert_eq!(
        loaded.find_block(block).unwrap().1.anchor,
        d.find_block(block).unwrap().1.anchor
    );
    assert_eq!(
        d.hit([170.0, 305.0], 4.0, true, |_| true),
        Some(ink.clone())
    );
    d.remove_block(id);
    assert_eq!(
        d.find_block(block).unwrap().1.rect,
        [300.0, 400.0, 80.0, 30.0]
    );
    assert!(d.find_block(block).unwrap().1.anchor.is_none());
    assert_eq!(d.bounds(&ink), None);
}

#[test]
fn sheets_follow_the_layout_and_overlap_centres_on_the_touched_sheet() {
    let p = Page {
        page_h: 400.0,
        ..Page::custom()
    };
    let rect = [0.0, 0.0, 300.0, 400.0 * 2.0 + Page::GAP];
    assert_eq!(p.sheets(rect).len(), 2);
    // Between the sheets nothing overlaps; a straddling element is centred on the first sheet it touches.
    assert_eq!(p.overlap(rect, [10.0, 410.0, 20.0, 20.0]), None);
    assert_eq!(
        p.overlap(rect, [10.0, 390.0, 20.0, 30.0]),
        Some([20.0, 395.0])
    );
    assert_eq!(
        Page {
            layout: myelin_core::block::Layout::Continuous,
            ..p
        }
        .sheets(rect),
        [rect]
    );
}

#[test]
fn stroke_keeps_uuid_through_geometry_and_anchor_changes() {
    let (mut d, frame) = page(&["abc"]);
    let layer = d.layers()[0].id;
    stroke_at(&mut d, 140.0, 275.0);
    stroke_at(&mut d, 155.0, 300.0);
    let id = d.stroke_id(layer, 0).unwrap();
    let neighbor = d.stroke_id(layer, 1).unwrap();
    assert_ne!(id, neighbor);
    d.translate_strokes(layer, &[0], [1.0, 2.0]);
    d.recolor_strokes(layer, &[0], 4);
    assert_eq!(d.stroke_id(layer, 0), Some(id));
    assert_eq!(d.stroke_id(layer, 1), Some(neighbor));
    let e = ElementHandle::Stroke { layer, index: 0 };
    let e = d.set_rect(&e, [135.0, 298.0, 70.0, 30.0]).unwrap();
    let ink = d.anchor(&e, frame, 0, [0.0, 80.0], false).unwrap();
    assert_eq!(ink, ElementHandle::Ink { page: frame, id });
    let mut d = Document::load(&d.encode()).unwrap();
    assert_eq!(d.ink(frame, id).unwrap().id, id);
    let free = d.unanchor(&ink).unwrap();
    let d = Document::load(&d.encode()).unwrap();
    let ElementHandle::Stroke { index, .. } = free else {
        panic!("expected free stroke");
    };
    assert_eq!(d.stroke_id(layer, index), Some(id));
    use myelin_core::doc::PaintRun;
    let order: Vec<_> = d.layers()[0]
        .paint_order()
        .into_iter()
        .filter_map(|run| match run {
            PaintRun::Strokes(range) => Some(range),
            _ => None,
        })
        .flatten()
        .map(|index| d.stroke_id(layer, index).unwrap())
        .collect();
    assert_eq!(order, [neighbor, id]);
}

#[test]
fn anchored_ink_keeps_insertion_order_on_both_peers() {
    let (mut a, frame) = page(&["line"]);
    let mut b = Document::load(&a.encode()).unwrap();
    let mut ids = Vec::new();
    for _ in 0..12 {
        let Some(ElementHandle::Ink { id, .. }) =
            a.add_anchored_stroke(frame, &line(160.0, 260.0), 0, [0.0, 60.0], false, 0.0)
        else {
            panic!("expected anchored ink");
        };
        ids.push(id);
        b.apply_snapshot(&a.encode()).unwrap();
    }
    for d in [&a, &b, &Document::load(&b.encode()).unwrap()] {
        assert_eq!(
            d.page_slots(frame).iter().map(|s| s.id).collect::<Vec<_>>(),
            ids
        );
    }
}

#[test]
fn inserting_a_page_cannot_duplicate_ink_with_foreign_sticky_positions() {
    let (mut d, frame) = page(&["line"]);
    let layer = d.layers()[0].id;
    d.add_anchored_stroke(frame, &line(160.0, 260.0), 0, [0.0, 60.0], false, 0.0)
        .unwrap();
    let kind = d.find_block(frame).unwrap().1.kind.clone();
    let before = d.encode();
    assert!(d.add_block(layer, FRAME, kind).is_none());
    assert_eq!(d.encode(), before);
    assert_eq!(d.blocks(layer).len(), 1);
}

#[test]
fn reanchor_validates_destination_before_mutating_and_preserves_ink_identity() {
    let (mut doc, first) = page(&["first"]);
    let layer = doc.add_layer();
    let second = doc
        .add_block(
            layer,
            [200., 400., 600., 800.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    doc.insert_node(second, 0, NodeData::plain(Kind::Para, "target"))
        .unwrap();
    let stroke = stroke_at(&mut doc, 232., 557.);
    let ink = doc.anchor(&stroke, first, 0, [0., 30.], false).unwrap();
    let ElementHandle::Ink { id, .. } = ink else {
        unreachable!()
    };
    let before = doc.encode();
    let world = doc.bounds(&ink).unwrap();
    assert!(doc.anchor(&ink, second, 9, [5., 10.], false).is_none());
    assert!(
        doc.anchor(&ink, second, 0, [9_000_000., 10.], false)
            .is_none()
    );

    assert_eq!(doc.encode(), before);
    assert_eq!(doc.anchored(&ink), Some((first, false)));

    let moved = doc.anchor(&ink, second, 0, [5., 10.], false).unwrap();
    assert_eq!(moved, ElementHandle::Ink { page: second, id });
    near(doc.bounds(&moved).unwrap(), world);
    assert!(doc.page_slots(first).is_empty());
    assert!(doc.layers().iter().all(|layer| layer.strokes() == 0));

    let mut peer = Document::load(&before).unwrap();
    peer.apply_snapshot(&doc.encode()).unwrap();
    assert!(peer.ink(first, id).is_none());
    assert_eq!(peer.ink(second, id), doc.ink(second, id));

    let released = doc.unanchor(&moved).unwrap();
    assert_eq!(released, ElementHandle::Stroke { layer, index: 0 });
    assert_eq!(doc.stroke_id(layer, 0), Some(id));
    near(doc.bounds(&released).unwrap(), world);
    peer.apply_snapshot(&doc.encode()).unwrap();
    assert!(peer.ink(second, id).is_none());
    assert_eq!(peer.stroke(layer, 0), doc.stroke(layer, 0));
}

#[test]
fn unseen_page_deletion_uses_the_authored_world_fallback_on_all_peers() {
    let (mut doc, frame) = page(&["first"]);
    let frame_layer = doc.layers()[0].id;
    let independent = doc.add_layer();
    let authored = [146., 289., 82., 21.];
    let id = doc
        .add_block(
            independent,
            authored,
            BlockKind::Latex {
                src: "x".into(),
                color: 1,
            },
        )
        .unwrap();
    let block = ElementHandle::Block(id);
    let mut deleting = Document::load(&doc.encode()).unwrap();
    deleting.remove_layer(frame_layer);

    doc.anchor(&block, frame, 0, [0., 50.], false).unwrap();
    let positioned = [155., 300., 82., 21.];
    doc.set_rect(&block, positioned).unwrap();
    doc.set_origins(&[(id, [0., 90.])]);
    near(doc.bounds(&block).unwrap(), [155., 340., 82., 21.]);
    assert!(doc.set_locked(&block, true));

    let before = doc.encode();
    doc.apply_snapshot(&deleting.encode()).unwrap();
    deleting.apply_snapshot(&before).unwrap();
    for replica in [&doc, &deleting, &Document::load(&doc.encode()).unwrap()] {
        assert_eq!(replica.anchored(&block), Some((frame, false)));
        assert!(replica.is_locked(&block));
        near(replica.bounds(&block).unwrap(), positioned);
    }
}

#[test]
fn removing_an_observed_target_layer_detaches_visible_dependents_in_place() {
    let (mut doc, frame) = page(&["first"]);
    let frame_layer = doc.layers()[0].id;
    let independent = doc.add_layer();
    let id = doc
        .add_block(
            independent,
            [146., 289., 82., 21.],
            BlockKind::Latex {
                src: "x".into(),
                color: 1,
            },
        )
        .unwrap();
    let block = ElementHandle::Block(id);
    doc.anchor(&block, frame, 0, [0., 50.], false).unwrap();
    doc.set_origins(&[(id, [0., 90.])]);
    let positioned = doc.bounds(&block).unwrap();
    let mut replica = Document::load(&doc.encode()).unwrap();

    doc.remove_layer(frame_layer);
    replica.apply_snapshot(&doc.encode()).unwrap();
    for peer in [&doc, &replica, &Document::load(&doc.encode()).unwrap()] {
        assert_eq!(peer.anchored(&block), None);
        near(peer.bounds(&block).unwrap(), positioned);
    }
}

#[test]
fn concurrent_reanchor_uses_one_owner_record_and_preserves_concurrent_style() {
    let (mut seed, original) = page(&["original"]);
    let owner = seed.layers()[0].id;
    let left_layer = seed.add_layer();
    let right_layer = seed.add_layer();
    let [left, right] = [left_layer, right_layer].map(|layer| {
        let page = seed
            .add_block(layer, FRAME, BlockKind::Page(Page::custom()))
            .unwrap();
        seed.insert_node(page, 0, NodeData::plain(Kind::Para, "target"))
            .unwrap();
        page
    });
    let handle = seed
        .add_anchored_stroke(original, &line(150., 300.), 0, [0., 20.], false, 0.)
        .unwrap();
    let ElementHandle::Ink { id, .. } = handle else {
        panic!("expected page ink")
    };
    let expected = seed.bounds(&handle).unwrap();
    let mut a = Document::load(&seed.encode()).unwrap();
    let mut b = Document::load(&seed.encode()).unwrap();
    let first = a.anchor(&handle, left, 0, [0., 10.], false).unwrap();
    b.anchor(&handle, right, 0, [0., 60.], false).unwrap();
    a.recolor_ink(left, id, 9);
    near(a.bounds(&first).unwrap(), expected);

    let x = a.encode();
    let y = b.encode();
    for _ in 0..2 {
        a.apply_snapshot(&y).unwrap();
        b.apply_snapshot(&x).unwrap();
    }
    let winner = [left, right]
        .into_iter()
        .find(|&page| a.ink(page, id).is_some())
        .unwrap();
    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(
            [original, left, right]
                .into_iter()
                .filter(|&page| doc.ink(page, id).is_some())
                .count(),
            1
        );
        let ink = doc.ink(winner, id).unwrap();
        assert_eq!(stroke::unpack(ink.points[0]).1, 9);
        near(
            doc.bounds(&ElementHandle::Ink { page: winner, id })
                .unwrap(),
            expected,
        );
    }
    let raw = yrs::Doc::new();
    use yrs::{Any, Map, Out, Transact, Update, updates::decoder::Decode};
    let buckets = raw.get_or_insert_map("buckets");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&a.encode()[Document::FORMAT.len()..]).unwrap())
        .unwrap();
    let txn = raw.transact();
    let Some(Out::YMap(bucket)) = buckets.get(&txn, &owner.to_string()) else {
        panic!()
    };
    let Some(Out::YMap(placements)) = bucket.get(&txn, "inkPlacement") else {
        panic!()
    };
    let Some(Out::Any(Any::Buffer(bytes))) = placements.get(&txn, &id.to_string()) else {
        panic!()
    };
    let placement = myelin_core::anchor::PageInkPlacement::decode(&bytes).unwrap();
    assert_eq!(placement.page, winner);
    let Some(Out::YMap(homes)) = bucket.get(&txn, "pageInk") else {
        panic!()
    };
    let Some(Out::YMap(home)) = homes.get(&txn, &original.to_string()) else {
        panic!()
    };
    let Some(Out::YMap(record)) = home.get(&txn, &id.to_string()) else {
        panic!()
    };
    let Some(Out::Any(Any::Buffer(geometry))) = record.get(&txn, "points") else {
        panic!()
    };
    assert_eq!(
        geometry.as_ref(),
        bytemuck::cast_slice::<_, u8>(&line(150., 300.))
    );
    a.remove_layer(owner);
    assert!(a.ink(winner, id).is_some());
    assert!(
        Document::load(&a.encode())
            .unwrap()
            .ink(winner, id)
            .is_some()
    );
}

#[test]
fn unseen_target_deletion_retains_ink_for_explicit_reassignment() {
    let (mut doc, original) = page(&["original"]);
    let original_layer = doc.layers()[0].id;
    let layer = doc.add_layer();
    let target = doc
        .add_block(layer, FRAME, BlockKind::Page(Page::custom()))
        .unwrap();
    doc.insert_node(target, 0, NodeData::plain(Kind::Para, "target"))
        .unwrap();
    let recovery = doc
        .add_block(layer, FRAME, BlockKind::Page(Page::custom()))
        .unwrap();
    doc.insert_node(recovery, 0, NodeData::plain(Kind::Para, "recovery"))
        .unwrap();
    let handle = doc
        .add_anchored_stroke(original, &line(150., 300.), 0, [0., 20.], false, 0.)
        .unwrap();
    let ElementHandle::Ink { id, .. } = handle else {
        panic!("expected page ink")
    };
    let mut deleting = Document::load(&doc.encode()).unwrap();
    deleting.remove_block(target);
    doc.anchor(&handle, target, 0, [0., 30.], false).unwrap();
    let moved = doc.encode();
    doc.apply_snapshot(&deleting.encode()).unwrap();
    deleting.apply_snapshot(&moved).unwrap();
    let expected = line(150., 300.);
    let fallback_handle = ElementHandle::Ink { page: target, id };
    for peer in [&doc, &deleting, &Document::load(&doc.encode()).unwrap()] {
        let wire = peer.encode();
        let fallback = peer.fallback_ink();
        assert_eq!(fallback.len(), 1);
        assert_eq!(fallback[0].id, id);
        assert_eq!(fallback[0].layer, original_layer);
        assert_eq!(fallback[0].points, expected);
        assert_eq!(
            peer.hit([170., 305.], 4., true, |_| true),
            Some(ElementHandle::Block(recovery))
        );
        assert_eq!(
            peer.hit([170., 305.], 4., true, |_| false),
            Some(fallback_handle.clone())
        );
        assert_eq!(peer.encode(), wire);
    }
    doc.set_visible(original_layer, false);
    assert_ne!(
        doc.hit([170., 305.], 4., true, |_| false),
        Some(fallback_handle.clone())
    );
    doc.set_visible(original_layer, true);
    assert!(doc.set_layer_locked(original_layer, true));
    assert!(doc.is_locked(&fallback_handle));
    doc.remove(&fallback_handle);
    assert_eq!(doc.fallback_ink().len(), 1);
    assert!(doc.set_layer_locked(original_layer, false));
    let mut locked = Document::load(&doc.encode()).unwrap();
    assert!(locked.set_locked(&fallback_handle, true));
    doc.remove_layer(original_layer);
    locked.apply_snapshot(&doc.encode()).unwrap();
    assert_eq!(locked.unresolved_ink().len(), 1);
    assert!(
        locked
            .reassign_unresolved_ink(id, recovery, 0, [0., 20.])
            .is_none()
    );
    deleting.apply_snapshot(&doc.encode()).unwrap();
    let mut reopened = Document::load(&doc.encode()).unwrap();
    for peer in [&doc, &deleting, &reopened] {
        let unresolved = peer.unresolved_ink();
        assert_eq!(unresolved.len(), 1);
        assert_eq!(unresolved[0].id, id);
        assert_eq!(unresolved[0].page, target);
        assert!(peer.fallback_ink().is_empty());
        assert!(peer.ink(original, id).is_none());
    }
    let recovered = reopened
        .reassign_unresolved_ink(id, recovery, 0, [0., 20.])
        .unwrap();
    assert_eq!(recovered, ElementHandle::Ink { page: recovery, id });
    assert!(reopened.unresolved_ink().is_empty());
    assert!(reopened.bounds(&recovered).is_some());
}

#[test]
fn observed_page_ink_deletion_cannot_be_resurrected_by_late_reanchor() {
    let (mut a, original) = page(&["original"]);
    let layer = a.add_layer();
    let target = a
        .add_block(layer, FRAME, BlockKind::Page(Page::custom()))
        .unwrap();
    a.insert_node(target, 0, NodeData::plain(Kind::Para, "target"))
        .unwrap();
    let handle = a
        .add_anchored_stroke(original, &line(150., 300.), 0, [0., 20.], false, 0.)
        .unwrap();
    let ElementHandle::Ink { id, .. } = handle else {
        panic!("expected page ink")
    };
    let mut b = Document::load(&a.encode()).unwrap();
    a.remove_block(original);
    b.anchor(&handle, target, 0, [0., 30.], false).unwrap();
    let deleted = a.encode();
    a.apply_snapshot(&b.encode()).unwrap();
    b.apply_snapshot(&deleted).unwrap();
    for peer in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert!(peer.ink(target, id).is_none());
        assert!(peer.unresolved_ink().is_empty());
    }
}

#[test]
fn page_ink_placement_resolves_after_its_sticky_node_arrives() {
    let (mut seed, original) = page(&["original"]);
    let layer = seed.add_layer();
    let target = seed
        .add_block(layer, FRAME, BlockKind::Page(Page::custom()))
        .unwrap();
    seed.insert_node(target, 0, NodeData::plain(Kind::Para, "target"))
        .unwrap();
    let handle = seed
        .add_anchored_stroke(original, &line(150., 300.), 0, [0., 20.], false, 0.)
        .unwrap();
    let ElementHandle::Ink { id, .. } = handle else {
        panic!("expected page ink")
    };
    let mut editing = Document::load(&seed.encode()).unwrap();
    let mut receiving = Document::load(&seed.encode()).unwrap();
    let seed_vector = receiving.session(Document::FORMAT).unwrap().state_vector();
    editing
        .insert_node(target, 0, NodeData::plain(Kind::Para, "late node"))
        .unwrap();
    let mut anchoring = Document::load(&editing.encode()).unwrap();
    anchoring
        .anchor(&handle, target, 0, [0., 25.], false)
        .unwrap();
    let node_vector = editing.session(Document::FORMAT).unwrap().state_vector();
    let anchor_update = anchoring
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&node_vector);
    let node_update = editing
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&seed_vector);

    receiving
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&anchor_update)
        .unwrap();
    assert!(receiving.ink(target, id).is_none());
    assert_eq!(receiving.unresolved_ink()[0].id, id);
    assert_eq!(receiving.fallback_ink()[0].id, id);
    receiving
        .session(Document::FORMAT)
        .unwrap()
        .apply_update(&node_update)
        .unwrap();
    assert!(receiving.ink(target, id).is_some());
    assert!(receiving.unresolved_ink().is_empty());
    assert!(receiving.fallback_ink().is_empty());
    assert!(
        Document::load(&receiving.encode())
            .unwrap()
            .ink(target, id)
            .is_some()
    );
}

#[test]
fn raw_yrs_undo_and_redo_restore_page_ink_placement() {
    use yrs::{Doc, ReadTxn, Transact, Update, undo::UndoManager, updates::decoder::Decode};

    let (mut author, original) = page(&["original"]);
    let layer = author.add_layer();
    let target = author
        .add_block(layer, FRAME, BlockKind::Page(Page::custom()))
        .unwrap();
    author
        .insert_node(target, 0, NodeData::plain(Kind::Para, "target"))
        .unwrap();
    let handle = author
        .add_anchored_stroke(original, &line(150., 300.), 0, [0., 20.], false, 0.)
        .unwrap();
    let ElementHandle::Ink { id, .. } = handle else {
        panic!("expected page ink")
    };
    let mut peer = Document::load(&author.encode()).unwrap();

    let raw = Doc::new();
    let buckets = raw.get_or_insert_map("buckets");
    let layers = raw.get_or_insert_map("layers");
    let order = raw.get_or_insert_array("layerOrder");
    let destinations = raw.get_or_insert_map("destinations");
    raw.transact_mut()
        .apply_update(Update::decode_v1(&author.encode()[Document::FORMAT.len()..]).unwrap())
        .unwrap();
    let mut undo = UndoManager::<()>::new();
    undo.expand_scope(&raw, &layers);
    undo.expand_scope(&raw, &order);
    undo.expand_scope(&raw, &buckets);
    undo.expand_scope(&raw, &destinations);

    author.anchor(&handle, target, 0, [0., 40.], false).unwrap();
    let delta = author
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&raw.transact().state_vector());
    raw.transact_mut()
        .apply_update(Update::decode_v1(&delta).unwrap())
        .unwrap();

    for (step, winner) in [target, original, target].into_iter().enumerate() {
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
        let loser = if winner == target { original } else { target };
        for replica in [&peer, &Document::load(&peer.encode()).unwrap()] {
            assert!(replica.ink(winner, id).is_some());
            assert!(replica.ink(loser, id).is_none());
        }
    }
}

#[test]
fn owner_home_replacement_invalidates_cached_page_ink_membership() {
    use yrs::{
        Any, Doc, In, Map, MapPrelim, Out, ReadTxn, Transact, Update, updates::decoder::Decode,
    };

    let (mut peer, frame) = page(&["original"]);
    let owner = peer.layers()[0].id;
    let handle = peer
        .add_anchored_stroke(frame, &line(150., 300.), 0, [0., 20.], false, 0.)
        .unwrap();
    let ElementHandle::Ink { id, .. } = handle else {
        panic!("expected page ink")
    };
    let raw = Doc::new();
    let buckets = raw.get_or_insert_map("buckets");
    let mut txn = raw.transact_mut();
    txn.apply_update(Update::decode_v1(&peer.encode()[Document::FORMAT.len()..]).unwrap())
        .unwrap();
    let Some(Out::YMap(bucket)) = buckets.get(&txn, &owner.to_string()) else {
        panic!()
    };
    let points = line(200., 350.);
    let member = MapPrelim::from_iter([(
        "points",
        In::from(Any::Buffer(bytemuck::cast_slice::<_, u8>(&points).into())),
    )]);
    let members = MapPrelim::from_iter([(id.to_string(), In::from(member))]);
    let homes = MapPrelim::from_iter([(frame.to_string(), In::from(members))]);
    bucket.insert(&mut txn, "pageInk", homes);

    let mut session = peer.session(Document::FORMAT).unwrap();
    session
        .apply_update(&txn.encode_state_as_update_v1(&session.state_vector()))
        .unwrap();
    let reopened = Document::load(&peer.encode()).unwrap();
    near(
        peer.bounds(&handle).unwrap(),
        reopened.bounds(&handle).unwrap(),
    );
    assert!(peer.bounds(&handle).unwrap()[0] > 195.);
}

fn stored_ink_geometry(doc: &Document, id: myelin_core::block::Id) -> Vec<Vec<u8>> {
    use yrs::{Any, Array, Doc, Map, Out, ReadTxn, Transact, Update, updates::decoder::Decode};
    let raw = Doc::new();
    raw.transact_mut()
        .apply_update(Update::decode_v1(&doc.encode()[Document::FORMAT.len()..]).unwrap())
        .unwrap();
    let txn = raw.transact();
    let mut records = Vec::new();
    for (_, bucket) in txn.get_map("buckets").unwrap().iter(&txn) {
        let Out::YMap(bucket) = bucket else {
            continue;
        };
        if let Some(Out::YArray(strokes)) = bucket.get(&txn, "strokes") {
            for item in strokes.iter(&txn) {
                if let Out::Any(Any::Buffer(bytes)) = item
                    && bytes.starts_with(id.as_bytes())
                {
                    records.push(bytes[16..].to_vec());
                }
            }
        }
        if let Some(Out::YMap(homes)) = bucket.get(&txn, "pageInk") {
            for (_, value) in homes.iter(&txn) {
                if let Out::YMap(members) = value
                    && let Some(Out::YMap(record)) = members.get(&txn, &id.to_string())
                    && let Some(Out::Any(Any::Buffer(bytes))) = record.get(&txn, "points")
                {
                    records.push(bytes.to_vec());
                }
            }
        }
    }
    records
}

fn conversion_race(page_born: bool) {
    let (mut a, first_page) = page(&["first page"]);
    let owner = a.layers()[0].id;
    let target = a.add_layer();
    let destination = a.add_layer();
    let second_page = a
        .add_block(
            target,
            [200., 400., 700., 800.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    a.insert_node(second_page, 0, NodeData::plain(Kind::Para, "other page"))
        .unwrap();
    let source = line(150., 300.);
    let stroke = if page_born {
        let ink = a
            .add_anchored_stroke(first_page, &source, 0, [0.0, 20.0], false, 0.)
            .unwrap();
        a.unanchor(&ink).unwrap()
    } else {
        stroke_at(&mut a, 150., 300.)
    };
    let ElementHandle::Stroke { index, .. } = stroke else {
        panic!("expected a free stroke");
    };
    let id = a.stroke_id(owner, index).unwrap();
    let expected_geometry = stored_ink_geometry(&a, id);
    assert_eq!(expected_geometry.len(), 1);

    let mut b = Document::load(&a.encode()).unwrap();
    assert!(a.move_to_layer(&stroke, destination));
    assert_eq!(
        b.anchor(&stroke, second_page, 0, [0.0, 20.0], false),
        Some(ElementHandle::Ink {
            page: second_page,
            id
        })
    );
    assert_eq!(stored_ink_geometry(&b, id), expected_geometry);
    let b_wire = b.encode();
    b.apply_snapshot(&a.encode()).unwrap();
    a.apply_snapshot(&b_wire).unwrap();
    a.apply_snapshot(&b_wire).unwrap();
    let c = Document::load(&a.encode()).unwrap();
    let place = |doc: &Document| {
        let places: Vec<_> = doc
            .layers()
            .iter()
            .filter_map(|layer| {
                layer.stroke_index(id).map(|index| ElementHandle::Stroke {
                    layer: layer.id,
                    index,
                })
            })
            .chain([first_page, second_page].into_iter().filter_map(|page| {
                doc.ink(page, id)
                    .is_some()
                    .then_some(ElementHandle::Ink { page, id })
            }))
            .collect();
        assert_eq!(places.len(), 1);
        assert_eq!(stored_ink_geometry(doc, id), expected_geometry);
        places[0].clone()
    };
    let winner = place(&a);
    assert_eq!(place(&b), winner);
    assert_eq!(place(&c), winner);

    // The same record is reusable in either direction once both replicas saw the winner.
    let anchored = if let ElementHandle::Stroke { .. } = winner {
        a.anchor(&winner, second_page, 0, [0., 20.], false).unwrap()
    } else {
        winner
    };
    a.set_origins(&[(id, [0., 20.])]);
    let expected = a.bounds(&anchored).unwrap();
    let mut ink = anchored;
    for _ in 0..8 {
        let free = a.unanchor(&ink).unwrap();
        near(a.bounds(&free).unwrap(), expected);
        ink = a.anchor(&free, second_page, 0, [0., 20.], false).unwrap();
        a.set_origins(&[(id, [0., 20.])]);
        near(a.bounds(&ink).unwrap(), expected);
        assert_eq!(stored_ink_geometry(&a, id), expected_geometry);
    }
    a.remove_layer(owner);
    assert!(a.ink(second_page, id).is_some());
    assert_eq!(stored_ink_geometry(&a, id), expected_geometry);
    let free = a.unanchor(&ink).unwrap();
    let reopened = Document::load(&a.encode()).unwrap();
    assert_eq!(reopened.bounds(&free), a.bounds(&free));
    a.remove(&free);
    assert!(stored_ink_geometry(&a, id).is_empty());
    assert!(a.layers().iter().all(|l| l.stroke_index(id).is_none()));
}

#[test]
fn packed_ink_route_and_anchor_converge_on_one_permanent_record() {
    conversion_race(false);
}

#[test]
fn page_born_ink_route_and_reanchor_converge_on_one_permanent_record() {
    conversion_race(true);
}

#[test]
fn concurrent_erase_and_anchor_project_only_surviving_pieces() {
    for radius in [5., 200.] {
        let mut a = Document::new();
        let owner = a.add_layer();
        let target = a.add_layer();
        let page = a
            .add_block(
                target,
                [0., 0., 300., 300.],
                BlockKind::Page(Page::custom()),
            )
            .unwrap();
        a.insert_node(page, 0, NodeData::plain(Kind::Para, "p"))
            .unwrap();
        a.add_stroke(
            owner,
            &stroke::pack_stroke(&[[0., 0., 1.], [200., 0., 1.]], 1),
        );
        let mut b = Document::load(&a.encode()).unwrap();
        let free = ElementHandle::Stroke {
            layer: owner,
            index: 0,
        };
        let anchored = a.anchor(&free, page, 0, [0., 0.], false).unwrap();
        assert_eq!(a.bounds(&anchored).unwrap()[2], 202.);
        b.cut_strokes(owner, &[([100., 0.], radius)]);
        let layer = |d: &Document| d.layers().iter().find(|l| l.id == owner).unwrap().strokes();
        let a_wire = a.encode();
        a.apply_snapshot(&b.encode()).unwrap();
        b.apply_snapshot(&a_wire).unwrap();
        let reload = Document::load(&a.encode()).unwrap();
        for doc in [&a, &b, &reload] {
            let BlockKind::Page(page) = &doc.find_block(page).unwrap().1.kind else {
                panic!("page");
            };
            assert_eq!(layer(doc), 0);
            assert_eq!(page.ink.len(), if radius == 5. { 2 } else { 0 });
            for piece in &page.ink {
                assert!(piece.bounds[2] - piece.bounds[0] < 100.);
            }
        }
    }
}

#[test]
fn deferred_packed_placement_resolves_after_membership_arrives() {
    let mut a = Document::new();
    let owner = a.add_layer();
    let target = a.add_layer();
    let page = a
        .add_block(
            target,
            [0., 0., 300., 300.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    a.insert_node(page, 0, NodeData::plain(Kind::Para, "p"))
        .unwrap();
    let mut c = Document::load(&a.encode()).unwrap();
    let before = c.session(Document::FORMAT).unwrap().state_vector();
    a.add_stroke(
        owner,
        &stroke::pack_stroke(&[[0., 0., 1.], [200., 0., 1.]], 1),
    );
    let birth = a.session(Document::FORMAT).unwrap().update_since(&before);
    let seen_birth = a.session(Document::FORMAT).unwrap().state_vector();
    let mut b = Document::load(&a.encode()).unwrap();
    let id = b.stroke_id(owner, 0).unwrap();
    b.anchor(
        &ElementHandle::Stroke {
            layer: owner,
            index: 0,
        },
        page,
        0,
        [0., 0.],
        false,
    )
    .unwrap();
    let placed = b
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&seen_birth);

    c.session(Document::FORMAT)
        .unwrap()
        .apply_update(&placed)
        .unwrap();
    assert!(c.ink(page, id).is_none());
    assert_eq!(c.layers()[0].strokes(), 0);
    c.session(Document::FORMAT)
        .unwrap()
        .apply_update(&birth)
        .unwrap();
    let reload = Document::load(&c.encode()).unwrap();
    for doc in [&b, &c, &reload] {
        assert!(doc.ink(page, id).is_some());
        assert_eq!(doc.layers()[0].strokes(), 0);
    }
}

#[test]
fn nested_cut_inherits_the_observed_fragment_placement() {
    let (mut a, left) = page(&["left"]);
    let layer = a.layers()[0].id;
    let right = a
        .add_block(
            layer,
            [100., 400., 450., 500.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    a.insert_node(right, 0, NodeData::plain(Kind::Para, "right"))
        .unwrap();
    a.add_stroke(
        layer,
        &stroke::pack_stroke(&[[0., 0., 1.], [200., 0., 1.]], 1),
    );
    let original = a.stroke_id(layer, 0).unwrap();
    a.cut_strokes(layer, &[([50., 0.], 5.)]);
    let child = a.stroke_id(layer, 1).unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    b.cut_strokes(layer, &[([150., 0.], 5.)]);
    let grandchild = b.stroke_id(layer, 2).unwrap();
    for (index, target) in [(1, right), (0, left)] {
        a.anchor(
            &ElementHandle::Stroke { layer, index },
            target,
            0,
            [0.; 2],
            false,
        )
        .unwrap();
    }
    let a_wire = a.encode();
    a.apply_snapshot(&b.encode()).unwrap();
    b.apply_snapshot(&a_wire).unwrap();

    for doc in [&a, &b, &Document::load(&a.encode()).unwrap()] {
        assert_eq!(doc.layers()[0].strokes(), 0);
        assert!(doc.ink(left, original).is_some());
        assert!(doc.ink(left, grandchild).is_none());
        assert!(doc.ink(right, child).is_some());
        assert!(doc.ink(right, grandchild).is_some());
        assert_eq!(stored_ink_geometry(doc, original).len(), 1);
        assert!(stored_ink_geometry(doc, child).is_empty());
    }
}

#[test]
fn page_born_cut_pieces_share_geometry_through_release_and_reanchor() {
    let (mut doc, frame) = page(&["ink"]);
    let layer = doc.layers()[0].id;
    let words = stroke::pack_stroke(&[[20., 250., 1.], [220., 250., 1.]], 1);
    let ink = doc
        .add_anchored_stroke(frame, &words, 0, [0.; 2], false, 0.)
        .unwrap();
    let ElementHandle::Ink { id, .. } = ink else {
        panic!("ink");
    };
    assert!(doc.cut_registered_ink(frame, id, &[([120., 250.], 5.)]));
    let BlockKind::Page(page) = &doc.find_block(frame).unwrap().1.kind else {
        panic!("page");
    };
    assert_eq!(page.ink.len(), 2);
    let child = page.ink.iter().find(|piece| piece.id != id).unwrap().id;
    let original = stored_ink_geometry(&doc, id);
    let free = doc
        .unanchor(&ElementHandle::Ink {
            page: frame,
            id: child,
        })
        .unwrap();
    assert!(doc.ink(frame, child).is_none());
    assert!(doc.ink(frame, id).is_some());
    assert!(doc.layers()[0].stroke_index(child).is_some());
    let reloaded = Document::load(&doc.encode()).unwrap();
    assert!(reloaded.layers()[0].stroke_index(child).is_some());
    let destination = doc.add_layer();
    assert!(doc.move_to_layer(&free, destination));
    let index = doc
        .layers()
        .iter()
        .find(|l| l.id == destination)
        .unwrap()
        .stroke_index(child)
        .unwrap();
    doc.anchor(
        &ElementHandle::Stroke {
            layer: destination,
            index,
        },
        frame,
        0,
        [0.; 2],
        false,
    )
    .unwrap();
    for doc in [&doc, &Document::load(&doc.encode()).unwrap()] {
        assert_eq!(stored_ink_geometry(doc, id), original);
        assert!(stored_ink_geometry(doc, child).is_empty());
        assert!(doc.ink(frame, id).is_some());
        assert!(doc.ink(frame, child).is_some());
        assert!(doc.layers().iter().all(|l| l.stroke_index(child).is_none()));
        assert_eq!(doc.layers()[0].id, layer);
    }
}

#[test]
fn conversion_displacement_and_sparse_style_survive_route_and_undo() {
    let (mut doc, page) = page(&["one"]);
    let owner = doc.layers()[0].id;
    let destination = doc.add_layer();
    let sentinel = doc.add_layer();
    doc.add_stroke(sentinel, &line(-30., 30.));
    let sentinel_epoch = doc.layers()[2].epoch();
    let stroke = stroke_at(&mut doc, 150., 300.);
    let id = doc.stroke_id(owner, 0).unwrap();
    doc.translate_strokes(owner, &[0], [3., 5.]);
    doc.recolor_strokes(owner, &[0], 7);
    let original = stored_ink_geometry(&doc, id);
    doc.enable_canvas_history();
    doc.canvas_undo_boundary();
    let ink = doc.anchor(&stroke, page, 0, [0.; 2], false).unwrap();
    doc.set_origins(&[(id, [10., 12.])]);
    let position = doc.bounds(&ink).unwrap();
    doc.canvas_undo_boundary();
    let free = doc.unanchor(&ink).unwrap();
    near(doc.bounds(&free).unwrap(), position);
    assert!(doc.canvas_undo(false));
    assert!(doc.ink(page, id).is_some());
    assert!(doc.canvas_undo(true));
    near(doc.bounds(&free).unwrap(), position);
    assert!(doc.move_to_layer(&free, destination));
    let index = doc.layers()[1].stroke_index(id).unwrap();
    let moved = ElementHandle::Stroke {
        layer: destination,
        index,
    };
    near(doc.bounds(&moved).unwrap(), position);
    let points = doc.stroke(destination, index).unwrap();
    assert_eq!(stroke::unpack(points[0]).1, 7);
    assert_eq!(doc.layers()[2].epoch(), sentinel_epoch);
    let reopened = Document::load(&doc.encode()).unwrap();
    near(reopened.bounds(&moved).unwrap(), position);
    assert_eq!(stored_ink_geometry(&reopened, id), original);
}

#[test]
fn routed_fragment_anchors_after_its_visible_owner_is_deleted() {
    let (mut doc, frame) = page(&["target"]);
    let destination = doc.layers()[0].id;
    let owner = doc.add_layer();
    let words = stroke::pack_stroke(&[[0., 0., 1.], [200., 0., 1.]], 1);
    doc.add_stroke(owner, &words);
    let source = doc.stroke_id(owner, 0).unwrap();
    doc.cut_strokes(owner, &[([100., 0.], 5.)]);
    let child = doc.stroke_id(owner, 1).unwrap();
    assert!(doc.move_to_layer(
        &ElementHandle::Stroke {
            layer: owner,
            index: 1
        },
        destination
    ));
    doc.remove_layer(owner);
    let index = doc.layers()[0].stroke_index(child).unwrap();
    let free = ElementHandle::Stroke {
        layer: destination,
        index,
    };
    assert_eq!(
        doc.anchor(&free, frame, 0, [0.; 2], false),
        Some(ElementHandle::Ink {
            page: frame,
            id: child
        })
    );
    let reopened = Document::load(&doc.encode()).unwrap();
    for peer in [&doc, &reopened] {
        assert_eq!(peer.layers().len(), 1);
        assert!(peer.ink(frame, child).is_some());
        assert!(peer.layers()[0].stroke_index(child).is_none());
        assert_eq!(stored_ink_geometry(peer, source).len(), 1);
        assert!(stored_ink_geometry(peer, child).is_empty());
    }
}

#[test]
fn full_precision_page_ink_keeps_identity_and_geometry_when_cut_and_released() {
    let (mut doc, frame) = page(&["outliers"]);
    let layer = doc.layers()[0].id;
    let world = stroke::from_pen_points(
        &[[150_000.5, 300.25, 100.25], [150_500.5, 300.25, 100.25]],
        5,
        None,
    )
    .unwrap();
    let id = doc.add_stroke_geometry(layer, &world).unwrap();
    let free = ElementHandle::Stroke { layer, index: 0 };
    let bounds = doc.bounds(&free).unwrap();
    let ink = doc.anchor(&free, frame, 0, [0., 0.], false).unwrap();
    assert_eq!(ink, ElementHandle::Ink { page: frame, id });
    assert_eq!(doc.bounds(&ink), Some(bounds));
    assert!(doc.cut_registered_ink(frame, id, &[([150_250.5, 390.], 8.)]));
    let mut doc = Document::load(&doc.encode()).unwrap();
    let released = doc.unanchor(&ink).unwrap();
    let ElementHandle::Stroke { layer, index } = released else {
        unreachable!()
    };
    assert_eq!(doc.stroke_id(layer, index), Some(id));
    let fragment = doc.display_stroke(layer, index).unwrap();
    assert!(matches!(fragment, stroke::Geometry::Wide(_)));
    assert_eq!(
        fragment.samples().next().unwrap().point,
        [150_000.5, 300.25, 100.25]
    );
    assert!(!fragment.hits([150_250.5, 390.], 8.));
}
