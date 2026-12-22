use myelin_core::{
    block::{BlockId, BlockKind, Id},
    doc::{Document, ElementHandle, PdfPageSource},
};

fn fixture() -> (Document, BlockId, [Id; 3]) {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(b"fixture pdf".as_slice().into());
    let pdf = doc
        .add_block(
            layer,
            [0., 0., 200., 600.],
            BlockKind::Pdf {
                blob,
                pages: vec![[200., 200.]; 3],
            },
        )
        .unwrap();
    let [a, b, c] = order(&doc, pdf).try_into().unwrap();
    (doc, pdf, [a, b, c])
}

fn order(doc: &Document, pdf: BlockId) -> Vec<Id> {
    doc.pdf_pages(pdf)
        .unwrap()
        .into_iter()
        .map(|page| page.id)
        .collect()
}

#[test]
fn pdf_page_order_retains_original_identity_and_ignores_old_source_edits() {
    let (mut doc, pdf, [a, b, c]) = fixture();
    let old_blob = match &doc.find_block(pdf).unwrap().1.kind {
        BlockKind::Pdf { blob, .. } => blob.clone(),
        _ => unreachable!(),
    };
    let blank = doc.insert_pdf_blank(pdf, 1, [180., 190.]).unwrap();
    assert_eq!(order(&doc, pdf), [a, blank, b, c]);
    assert!(doc.move_pdf_page(pdf, a, 3));
    assert_eq!(order(&doc, pdf), [blank, b, c, a]);
    assert!(doc.remove_pdf_page(pdf, b));
    assert_eq!(order(&doc, pdf), [blank, c, a]);
    let sources: Vec<_> = doc
        .pdf_pages(pdf)
        .unwrap()
        .iter()
        .map(|p| p.source)
        .collect();
    assert_eq!(
        sources,
        [
            PdfPageSource::Blank,
            PdfPageSource::Original(2),
            PdfPageSource::Original(0)
        ]
    );
    assert_eq!(
        order(&Document::load(&doc.encode()).unwrap(), pdf),
        [blank, c, a]
    );
    assert!(doc.set_locked(&ElementHandle::Block(pdf), true));
    assert!(doc.insert_pdf_blank(pdf, 0, [1., 1.]).is_none());
    assert!(!doc.move_pdf_page(pdf, c, 0));
    assert!(!doc.remove_pdf_page(pdf, c));
    assert_eq!(order(&doc, pdf), [blank, c, a]);
    assert!(doc.set_locked(&ElementHandle::Block(pdf), false));
    let replacement = doc.blobs.insert(b"another pdf".as_slice().into());
    for blob in [replacement, old_blob] {
        doc.set_kind(
            pdf,
            BlockKind::Pdf {
                blob,
                pages: vec![[100., 100.]],
            },
        );
        assert_eq!(doc.pdf_pages(pdf).unwrap().len(), 1);
        assert!(![a, b, c, blank].contains(&order(&doc, pdf)[0]));
    }
}

#[test]
fn concurrent_pdf_placement_uses_one_winner_and_retains_other_page_edits() {
    let (mut a, pdf, [first, middle, last]) = fixture();
    let mut b = Document::load(&a.encode()).unwrap();
    assert!(a.move_pdf_page(pdf, middle, 0));
    let blank = a.insert_pdf_blank(pdf, 1, [100., 100.]).unwrap();
    assert!(b.move_pdf_page(pdf, middle, 2));
    assert!(b.remove_pdf_page(pdf, last));
    let second_blank = b.insert_pdf_blank(pdf, 0, [120., 120.]).unwrap();

    let left = a.encode();
    let right = b.encode();
    for _ in 0..2 {
        a.apply_snapshot(&right).unwrap();
        b.apply_snapshot(&left).unwrap();
    }

    let projected = order(&a, pdf);
    assert_eq!(projected, order(&b, pdf));
    assert_eq!(projected, order(&Document::load(&a.encode()).unwrap(), pdf));
    assert_eq!(projected.len(), 4);
    assert!(projected.contains(&first));
    assert!(projected.contains(&middle));
    assert!(projected.contains(&blank));
    assert!(projected.contains(&second_blank));
    assert!(!projected.contains(&last));
}

#[test]
fn pdf_attachment_resolves_its_stable_page_and_preserves_fallback() {
    let (mut doc, pdf, [_, page, _]) = fixture();
    let layer = doc.layers()[0].id;
    let world = [10., 260., 35., 50.];
    let annotation = doc
        .add_block(
            layer,
            world,
            myelin_core::block::BlockKind::Flag {
                label: "note".into(),
                type_id: "flag".into(),
            },
        )
        .unwrap();
    let handle = ElementHandle::Block(annotation);
    assert!(doc.anchor_block_to_pdf(annotation, pdf, page));
    assert_eq!(doc.bounds(&handle), Some(world));
    assert!(doc.move_pdf_page(pdf, page, 0));
    assert_eq!(doc.bounds(&handle), Some([10., 20., 35., 50.]));

    let mut peer = Document::load(&doc.encode()).unwrap();
    doc.set_rect(&ElementHandle::Block(pdf), [5., 7., 400., 1_280.])
        .unwrap();
    assert_eq!(doc.bounds(&handle), Some([25., 47., 70., 100.]));
    peer.apply_snapshot(&doc.encode()).unwrap();
    assert_eq!(peer.bounds(&handle), doc.bounds(&handle));
    doc.enable_canvas_history();
    assert!(doc.remove_pdf_page(pdf, page));
    assert_eq!(doc.bounds(&handle), Some(world));
    assert_eq!(
        doc.replay_canvas_history(false),
        myelin_core::doc::HistoryResult::Applied
    );
    assert_eq!(doc.bounds(&handle), Some([25., 47., 70., 100.]));
    assert_eq!(
        doc.replay_canvas_history(true),
        myelin_core::doc::HistoryResult::Applied
    );
    assert_eq!(doc.bounds(&handle), Some(world));
    assert_eq!(
        Document::load(&doc.encode()).unwrap().bounds(&handle),
        Some(world)
    );
}

#[test]
fn resizing_and_detaching_an_annotation_on_an_inserted_pdf_page_persists_world_rect() {
    let (mut doc, pdf, _) = fixture();
    let page = doc.insert_pdf_blank(pdf, 0, [200., 180.]).unwrap();
    let layer = doc.layers()[0].id;
    let world = [10., 20., 35., 50.];
    let annotation = doc
        .add_block(
            layer,
            world,
            myelin_core::block::BlockKind::Flag {
                label: "note".into(),
                type_id: "flag".into(),
            },
        )
        .unwrap();
    let handle = ElementHandle::Block(annotation);
    assert!(doc.anchor_block_to_pdf(annotation, pdf, page));
    doc.set_rect(&ElementHandle::Block(pdf), [0., 0., 400., 1_280.])
        .unwrap();
    let changed = [60., 80., 90., 110.];
    doc.set_rect(&handle, changed).unwrap();
    assert_eq!(doc.bounds(&handle), Some(changed));
    doc.unanchor(&handle).unwrap();
    assert_eq!(
        Document::load(&doc.encode()).unwrap().bounds(&handle),
        Some(changed)
    );
}

#[test]
fn inserted_pdf_page_extends_hit_bounds_and_removal_shrinks_them() {
    let (mut doc, pdf, _) = fixture();
    let probe = [90., 820.];
    assert!(doc.hit(probe, 0., false, |_| true).is_none());
    let blank = doc.insert_pdf_blank(pdf, 3, [200., 200.]).unwrap();
    assert_eq!(
        doc.hit(probe, 0., false, |_| true),
        Some(ElementHandle::Block(pdf))
    );
    assert!(doc.remove_pdf_page(pdf, blank));
    assert!(doc.hit(probe, 0., false, |_| true).is_none());
}

#[test]
fn competing_pdf_targets_converge_as_one_atomic_attachment() {
    use myelin_core::anchor::BlockAnchorTarget;

    let (mut left, pdf, [first, second, third]) = fixture();
    let layer = left.layers()[0].id;
    let world = [8., 20., 35., 45.];
    let annotation = left
        .add_block(
            layer,
            world,
            BlockKind::Flag {
                label: "note".into(),
                type_id: "flag".into(),
            },
        )
        .unwrap();
    let mut right = Document::load(&left.encode()).unwrap();
    let handle = ElementHandle::Block(annotation);
    assert!(left.anchor_block_to_pdf(annotation, pdf, first));
    assert!(right.anchor_block_to_pdf(annotation, pdf, second));
    assert!(right.edit_block_transform(annotation, Some([3., 4.]), None, None));
    let a = left.encode();
    let b = right.encode();
    left.apply_snapshot(&b).unwrap();
    right.apply_snapshot(&a).unwrap();
    let anchor = |doc: &Document| {
        let block = doc.find_block(annotation).unwrap().1;
        assert_eq!(block.transform.translation(), [3., 4.]);
        let target = &block.anchor.as_ref().unwrap().target;
        let BlockAnchorTarget::Pdf(pdf) = target else {
            panic!("expected PDF placement")
        };
        *pdf
    };
    let winner = anchor(&left);
    assert_eq!(winner, anchor(&right));
    assert_eq!(winner.world, world);
    assert_eq!(
        winner.point,
        if winner.page == first {
            [8., 20.]
        } else {
            [8., -220.]
        }
    );
    // Bounds are what shows, the stored translation included.
    assert_eq!(left.bounds(&handle), Some([11., 24., 35., 45.]));
    assert!(left.move_pdf_page(pdf, third, 0));
    assert_eq!(left.bounds(&handle), Some([11., 264., 35., 45.]));
    let loaded = Document::load(&left.encode()).unwrap();
    assert_eq!(anchor(&loaded), winner);
    assert_eq!(loaded.bounds(&handle), left.bounds(&handle));
}

#[test]
fn redo_cannot_reattach_to_a_pdf_locked_by_a_peer() {
    use myelin_core::doc::HistoryResult;
    let (mut doc, pdf, [page, _, _]) = fixture();
    let layer = doc.layers()[0].id;
    let annotation = doc
        .add_block(
            layer,
            [8., 20., 35., 45.],
            BlockKind::Flag {
                label: "note".into(),
                type_id: "flag".into(),
            },
        )
        .unwrap();
    let mut peer = Document::load(&doc.encode()).unwrap();
    doc.enable_canvas_history();
    assert!(doc.anchor_block_to_pdf(annotation, pdf, page));
    assert_eq!(doc.replay_canvas_history(false), HistoryResult::Applied);
    assert!(peer.set_locked(&ElementHandle::Block(pdf), true));
    doc.apply_snapshot(&peer.encode()).unwrap();
    assert_eq!(doc.replay_canvas_history(true), HistoryResult::Locked(pdf));
    assert!(doc.find_block(annotation).unwrap().1.anchor.is_none());
}

#[test]
fn edits_during_fallback_survive_remote_page_restoration_at_a_new_scale() {
    use myelin_core::doc::HistoryResult;
    let (mut doc, pdf, [page, _, _]) = fixture();
    let layer = doc.layers()[0].id;
    let annotation = doc
        .add_block(
            layer,
            [8., 20., 35., 45.],
            BlockKind::Flag {
                label: "note".into(),
                type_id: "flag".into(),
            },
        )
        .unwrap();
    let handle = ElementHandle::Block(annotation);
    assert!(doc.anchor_block_to_pdf(annotation, pdf, page));
    let mut peer = Document::load(&doc.encode()).unwrap();
    peer.enable_canvas_history();
    assert!(peer.remove_pdf_page(pdf, page));
    doc.apply_snapshot(&peer.encode()).unwrap();
    doc.enable_canvas_history();
    doc.set_rect(&handle, [13., 24., 40., 50.]).unwrap();
    doc.canvas_undo_boundary();
    doc.set_rect(&handle, [18., 26., 50., 55.]).unwrap();
    assert_eq!(doc.replay_canvas_history(false), HistoryResult::Applied);
    assert_eq!(doc.bounds(&handle), Some([13., 24., 40., 50.]));
    assert_eq!(doc.replay_canvas_history(true), HistoryResult::Applied);
    assert_eq!(doc.bounds(&handle), Some([18., 26., 50., 55.]));
    assert_eq!(peer.replay_canvas_history(false), HistoryResult::Applied);
    peer.set_rect(&ElementHandle::Block(pdf), [0., 0., 400., 1280.])
        .unwrap();
    let a = doc.encode();
    let b = peer.encode();
    doc.apply_snapshot(&b).unwrap();
    peer.apply_snapshot(&a).unwrap();
    assert_eq!(doc.bounds(&handle), Some([36., 52., 100., 110.]));
    assert_eq!(peer.bounds(&handle), doc.bounds(&handle));
    assert_eq!(
        Document::load(&doc.encode()).unwrap().bounds(&handle),
        doc.bounds(&handle)
    );
}

#[test]
fn page_layout_is_sparse_validated_and_carries_anchored_blocks() {
    let (mut doc, pdf, [_, b, _]) = fixture();
    let layer = doc.layers()[0].id;
    let note = doc
        .add_block(
            layer,
            [10., 250., 20., 20.],
            BlockKind::Flag {
                type_id: "flag".into(),
                label: "note".into(),
            },
        )
        .unwrap();
    assert!(doc.anchor_block_to_pdf(note, pdf, b));
    let at = |doc: &Document| doc.find_block(note).unwrap().1.rect;
    assert_eq!(at(&doc), [10., 250., 20., 20.]);
    let mut peer = Document::load(&doc.encode()).unwrap();

    assert!(
        !doc.set_pdf_horizontal(pdf, false),
        "vertical is the default"
    );
    assert!(doc.set_pdf_horizontal(pdf, true));
    assert_eq!(at(&doc), [250., 10., 20., 20.]);
    peer.apply_snapshot(&doc.encode()).unwrap();
    assert!(peer.pdf_horizontal(pdf));
    assert_eq!(at(&peer), [250., 10., 20., 20.]);

    assert!(peer.set_pdf_horizontal(pdf, false));
    doc.apply_snapshot(&peer.encode()).unwrap();
    assert!(!doc.pdf_horizontal(pdf));
    assert_eq!(at(&doc), [10., 250., 20., 20.]);
}

#[test]
fn concurrent_removal_of_every_page_leaves_the_first_original_usable() {
    let (mut doc, pdf, [a, b, c]) = fixture();
    let mut peer = Document::load(&doc.encode()).unwrap();
    assert!(doc.remove_pdf_page(pdf, a) && doc.remove_pdf_page(pdf, b));
    assert!(!doc.remove_pdf_page(pdf, c), "the last page stays");
    assert!(peer.remove_pdf_page(pdf, c));
    doc.apply_snapshot(&peer.encode()).unwrap();
    peer.apply_snapshot(&doc.encode()).unwrap();
    assert_eq!(order(&doc, pdf), [a]);
    assert_eq!(order(&peer, pdf), [a]);

    let blank = doc.insert_pdf_blank(pdf, 1, [100., 100.]).unwrap();
    peer.apply_snapshot(&doc.encode()).unwrap();
    let reloaded = Document::load(&doc.encode()).unwrap();
    for replica in [&doc, &peer, &reloaded] {
        assert_eq!(order(replica, pdf), [a, blank]);
    }
}
