mod common;

use myelin_core::{
    doc::{Document, ElementHandle},
    node::{Marks, Pos},
    stroke::pack_stroke,
};

fn line(y: f32) -> Vec<[u32; 2]> {
    pack_stroke(&[[0., y, 1.], [50., y, 1.]], 1)
}

#[test]
fn routed_stroke_uses_projected_layer_lock_and_preserves_explicit_lock() {
    let mut doc = Document::new();
    let source = doc.add_layer();
    let dest = doc.add_layer();
    doc.add_stroke(source, &line(0.));
    doc.add_stroke(dest, &line(20.));
    let original = ElementHandle::Stroke {
        layer: source,
        index: 0,
    };
    let id = doc.stroke_id(source, 0).unwrap();

    assert!(doc.move_to_layer(&original, dest));
    let index = doc.layers()[1].stroke_index(id).unwrap();
    let moved = ElementHandle::Stroke { layer: dest, index };
    assert!(doc.set_layer_locked(source, true));
    assert!(!doc.is_locked(&moved));
    assert!(doc.set_layer_locked(dest, true));
    assert!(doc.is_locked(&moved));
    assert!(doc.set_locked(&moved, true));
    doc.set_visible(dest, false);
    assert!(!doc.layers()[1].visible);

    doc = Document::load(&doc.encode()).unwrap();
    let index = doc.layers()[1].stroke_index(id).unwrap();
    let moved = ElementHandle::Stroke { layer: dest, index };
    assert!(doc.set_layer_locked(dest, false));
    assert!(doc.is_locked(&moved));
    let before = doc.encode();
    assert!(!doc.set_stroke_geometry(dest, index, &line(50.)));
    doc.cut_strokes(dest, &[([20., 0.], 4.)]);
    doc.remove_layer(dest);
    assert_eq!(doc.encode(), before);

    let unlocked_index = 1 - index;
    assert_eq!(doc.recolor_strokes(dest, &[0, 1], 5), 1);
    assert_eq!(
        doc.stroke(dest, unlocked_index).unwrap()[0],
        pack_stroke(&[[0., 20., 1.], [50., 20., 1.]], 5)[0]
    );
    assert!(doc.set_locked(&moved, false));
    doc.remove_layer(dest);
    assert_eq!(doc.layers().len(), 1);
}

#[test]
fn lock_guards_local_page_edits_but_accepts_concurrent_peer_text() {
    let (mut doc, page) = common::new_page(&[""]);
    let layer = doc.layers()[0].id;
    let mut peer = Document::load(&doc.encode()).unwrap();
    let handle = ElementHandle::Block(page);
    let at = Pos { node: 0, at: 0 };
    assert!(doc.set_layer_locked(layer, true));
    assert!(doc.is_locked(&handle));
    assert!(doc.insert(page, at, "blocked", &Marks::default()).is_none());
    doc.add_stroke(layer, &line(0.));
    assert_eq!(doc.layers()[0].strokes(), 0);

    peer.insert(page, at, "offline edit", &Marks::default())
        .unwrap();
    let mut local = doc.session(Document::FORMAT).unwrap();
    let mut remote = peer.session(Document::FORMAT).unwrap();
    let outgoing = local.update_since(&remote.state_vector());
    let incoming = remote.update_since(&local.state_vector());
    local.apply_update(&incoming).unwrap();
    remote.apply_update(&outgoing).unwrap();

    for replica in [&doc, &peer] {
        assert!(replica.is_locked(&handle));
        assert_eq!(common::texts(replica, page), ["offline edit"]);
    }
    assert!(
        peer.insert(page, at, "also blocked", &Marks::default())
            .is_none()
    );
}

#[test]
fn page_deletion_and_kind_conversion_refuse_locked_embedded_ink() {
    let (mut doc, page) = common::new_page(&[""]);
    let handle = ElementHandle::Block(page);
    let ink = doc
        .add_anchored_stroke(page, &line(20.), 0, [0.; 2], false, 0.)
        .unwrap();
    assert!(doc.set_locked(&ink, true));
    let before = doc.encode();
    doc.remove_block(page);
    doc.set_kind(
        page,
        myelin_core::block::BlockKind::Text {
            text: String::new(),
            size: 16.,
            color: 1,
        },
    );
    assert_eq!(doc.encode(), before);
    assert!(doc.bounds(&handle).is_some());
}

#[test]
fn history_rejects_a_compound_step_atomically_until_peer_unlocks() {
    use myelin_core::doc::HistoryResult;

    let (mut left, mut right, page) = common::pair(&["base"]);
    let layer = left.layers()[0].id;
    left.enable_canvas_history();
    left.canvas_undo_boundary();
    left.insert(page, Pos { node: 0, at: 4 }, " edit", &Marks::default())
        .unwrap();
    left.add_stroke(layer, &line(20.));
    left.canvas_undo_boundary();
    assert!(right.set_layer_locked(layer, true));
    left.apply_snapshot(&right.encode()).unwrap();

    let before = left.encode();
    assert!(
        matches!(left.replay_canvas_history(false), HistoryResult::Locked(id) if id == layer || id == page)
    );
    assert_eq!(left.encode(), before);
    assert!(right.set_layer_locked(layer, false));
    left.apply_snapshot(&right.encode()).unwrap();
    assert_eq!(left.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(left.nodes(page)[0].text, "base");
    assert_eq!(left.layers()[0].strokes(), 0);
    assert_eq!(left.replay_canvas_history(true), HistoryResult::Applied);
    assert_eq!(left.nodes(page)[0].text, "base edit");
    assert_eq!(left.layers()[0].strokes(), 1);
}

#[test]
fn history_can_reverse_a_locally_authored_lock() {
    use myelin_core::doc::HistoryResult;

    let (mut doc, page) = common::new_page(&["base"]);
    let target = ElementHandle::Block(page);
    assert!(doc.set_locked(&target, true));
    assert!(doc.is_locked(&target));
    assert_eq!(doc.replay_canvas_history(false), HistoryResult::Applied);
    assert!(!doc.is_locked(&target));
    assert_eq!(doc.replay_canvas_history(true), HistoryResult::Applied);
    assert!(doc.is_locked(&target));
}

#[test]
fn ink_placement_history_checks_previous_layer_and_future_page_locks() {
    use myelin_core::doc::HistoryResult;

    let (mut doc, page) = common::new_page(&["base"]);
    let source = doc.add_layer();
    doc.add_stroke(source, &line(20.));
    let stroke = ElementHandle::Stroke {
        layer: source,
        index: 0,
    };
    let id = doc.stroke_id(source, 0).unwrap();
    let target = ElementHandle::Block(page);
    let mut peer = Document::load(&doc.encode()).unwrap();
    doc.enable_canvas_history();
    doc.canvas_undo_boundary();
    let ink = doc.anchor(&stroke, page, 0, [0.; 2], false).unwrap();

    assert!(peer.set_layer_locked(source, true));
    doc.apply_snapshot(&peer.encode()).unwrap();
    assert!(!doc.is_locked(&ink));
    assert_eq!(
        doc.replay_canvas_history(false),
        HistoryResult::Locked(source)
    );
    assert!(doc.ink(page, id).is_some());

    assert!(peer.set_layer_locked(source, false));
    doc.apply_snapshot(&peer.encode()).unwrap();
    assert_eq!(doc.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(doc.stroke_id(source, 0), Some(id));
    assert!(doc.ink(page, id).is_none());

    assert!(peer.set_locked(&target, true));
    doc.apply_snapshot(&peer.encode()).unwrap();
    let before = doc.encode();
    assert_eq!(doc.replay_canvas_history(true), HistoryResult::Locked(page));
    assert_eq!(doc.encode(), before);

    assert!(peer.set_locked(&target, false));
    doc.apply_snapshot(&peer.encode()).unwrap();
    assert_eq!(doc.replay_canvas_history(true), HistoryResult::Applied);
    assert!(doc.ink(page, id).is_some());
}

#[test]
fn pdf_ink_property_history_uses_the_resolved_or_fallback_layer() {
    use myelin_core::{block::BlockKind, doc::HistoryResult};

    for fallback in [false, true] {
        let mut doc = Document::new();
        let owner = doc.add_layer();
        let prior = doc.add_layer();
        let target = doc.add_layer();
        let blob = doc.blobs.insert(b"fixture pdf".as_slice().into());
        let frame = doc
            .add_block(
                target,
                [0., 0., 200., 200.],
                BlockKind::Pdf {
                    blob,
                    pages: vec![[200., 200.]; 2],
                },
            )
            .unwrap();
        let page = doc.pdf_pages(frame).unwrap()[0].id;
        doc.add_stroke(owner, &line(20.));
        let id = doc.stroke_id(owner, 0).unwrap();
        assert!(doc.move_to_layer(
            &ElementHandle::Stroke {
                layer: owner,
                index: 0
            },
            prior
        ));
        let ink = doc
            .anchor_ink_to_pdf(
                &ElementHandle::Stroke {
                    layer: prior,
                    index: 0,
                },
                frame,
                page,
            )
            .unwrap();
        let mut peer = Document::load(&doc.encode()).unwrap();
        doc.enable_canvas_history();
        doc.recolor_ink(frame, id, 5);

        let visible_layer = if fallback {
            assert!(peer.remove_pdf_page(frame, page));
            prior
        } else {
            target
        };
        assert!(peer.set_layer_locked(owner, true));
        assert!(peer.set_layer_locked(visible_layer, true));
        doc.apply_snapshot(&peer.encode()).unwrap();
        assert_eq!(doc.fallback_ink_layer(frame, id), fallback.then_some(prior));
        assert!(doc.is_locked(&ink));
        let before = doc.encode();
        assert_eq!(doc.replay_canvas_history(false), HistoryResult::Locked(id));
        assert_eq!(doc.encode(), before);

        assert!(peer.set_layer_locked(visible_layer, false));
        doc.apply_snapshot(&peer.encode()).unwrap();
        assert!(!doc.is_locked(&ink));
        assert_eq!(doc.replay_canvas_history(false), HistoryResult::Applied);
        assert_eq!(doc.replay_canvas_history(true), HistoryResult::Applied);
    }
}
