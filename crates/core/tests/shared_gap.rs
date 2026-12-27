use myelin_core::{
    anchor::{PageInkPlacement, Slot},
    block::{BlockId, BlockKind, Page},
    doc::{Document, ElementHandle, PaintRun},
    eraser::{EraserMode, erase},
    node::{Kind, NodeData},
    shape::Shape,
    stroke,
};

const NODE: [u8; 16] = [0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 3];

/// Page ink payload: flags 0x15 (makes space, scaled, shared gap), no sticky position.
fn record(flags: u8) -> Vec<u8> {
    let mut b = vec![2, 1, flags, 0];
    b.extend([0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 1]); // page
    b.extend([0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 2]); // previous layer
    for v in [1f32, -2., 6., 8., 4.] {
        b.extend(v.to_le_bytes());
    }
    b.extend(83u32.to_le_bytes());
    b.extend(NODE);
    b.extend([0, 0]);
    b.extend(2f32.to_le_bytes()); // scale
    b.extend([0, 0, 0, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 9]); // reservation
    b.extend([0, 0, 0x20, 0x42]); // 40.0
    b
}

#[test]
fn a_shared_gap_is_twenty_bytes_after_the_scale() {
    let bytes = record(0x15);
    let place = PageInkPlacement::decode(&bytes).unwrap();
    let shared = place.placement.shared.as_deref().unwrap();
    assert_eq!(
        (shared.id.to_string().as_str(), shared.height, place.scale),
        ("00000000-0000-4000-8000-000000000009", 40., 2.)
    );
    assert_eq!(place.encode().unwrap(), bytes);

    let end = bytes.len();
    let without = |mut b: Vec<u8>| {
        b.truncate(end - 20);
        b
    };
    assert!(PageInkPlacement::decode(&without(record(0x05))).is_some());
    // The flag without its bytes, the bytes without the flag, and a reservation on ink without space.
    assert!(PageInkPlacement::decode(&without(bytes.clone())).is_none());
    assert!(PageInkPlacement::decode(&record(0x05)).is_none());
    assert!(PageInkPlacement::decode(&record(0x14)).is_none());
    for height in [f32::NAN, f32::INFINITY, -1.] {
        let mut b = bytes.clone();
        b[end - 4..].copy_from_slice(&height.to_le_bytes());
        assert!(PageInkPlacement::decode(&b).is_none(), "{height}");
    }
    let mut b = bytes.clone();
    b[end - 20..end - 4].fill(0);
    assert!(PageInkPlacement::decode(&b).is_none());
}

fn setup(makes_space: bool) -> (Document, myelin_core::block::BlockId) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 400., 600.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "text"))
        .unwrap();
    d.enable_canvas_history();
    let line = stroke::pack_stroke(&[[0., 50., 2.], [100., 90., 2.]], 1);
    d.add_anchored_stroke(page, &line, 0, [0., 40.], makes_space, 6.)
        .unwrap();
    d.canvas_undo_boundary();
    (d, page)
}

fn inks(d: &Document, page: myelin_core::block::BlockId) -> Vec<myelin_core::anchor::Ink> {
    match &d.find_block(page).unwrap().1.kind {
        BlockKind::Page(p) => p.ink.clone(),
        _ => unreachable!(),
    }
}

fn cut(d: &mut Document, page: myelin_core::block::BlockId, at: [f32; 2]) {
    let ink = inks(d, page)
        .into_iter()
        .find(|i| {
            let o = d.origin(i.id);
            i.hits([at[0] - o[0], at[1] - o[1]], 1.)
        })
        .expect("ink under the eraser");
    d.cut_registered_ink(page, ink.id, &[(at, 5.)]);
}

/// Each reservation the page's flow holds once, by id.
fn reserved(slots: &[Slot]) -> Vec<f32> {
    let mut seen = std::collections::HashSet::new();
    slots
        .iter()
        .filter(|s| s.shared.is_none_or(|id| seen.insert(id)))
        .filter_map(|s| s.gap)
        .collect()
}

fn whole_height(d: &Document, page: myelin_core::block::BlockId) -> f32 {
    d.page_slots(page)[0].gap.unwrap()
}

fn peer(d: &mut Document) -> Document {
    Document::load(&d.encode()).unwrap()
}

fn sync(a: &mut Document, b: &mut Document) {
    let left = a.session(Document::FORMAT).unwrap();
    let from_a = left.state_vector();
    drop(left);
    let from_b = b.session(Document::FORMAT).unwrap().state_vector();
    let to_b = a.session(Document::FORMAT).unwrap().update_since(&from_b);
    let to_a = b.session(Document::FORMAT).unwrap().update_since(&from_a);
    a.session(Document::FORMAT)
        .unwrap()
        .apply_update(&to_a)
        .unwrap();
    b.session(Document::FORMAT)
        .unwrap()
        .apply_update(&to_b)
        .unwrap();
}

#[test]
fn cutting_space_ink_keeps_one_reservation_through_reload_peers_and_undo() {
    let (mut d, page) = setup(true);
    let height = whole_height(&d, page);
    let mut watcher = peer(&mut d);
    cut(&mut d, page, [50., 70.]);
    let slots = d.page_slots(page);
    assert_eq!(slots.len(), 2);
    assert_eq!(reserved(&slots), [height]);
    let id = slots[0].shared.unwrap();
    // Cutting a fragment again stays in the same reservation.
    cut(&mut d, page, [20., 58.]);
    let slots = d.page_slots(page);
    assert_eq!(slots.len(), 3);
    assert!(slots.iter().all(|s| s.shared == Some(id)));
    sync(&mut d, &mut watcher);
    for doc in [&watcher, &peer(&mut d)] {
        assert_eq!(doc.page_slots(page), slots);
        assert_eq!(inks(doc, page), inks(&d, page));
    }
    // Some members deleted: the rest keep the space.
    for ink in inks(&d, page).iter().take(2) {
        d.remove_ink(page, ink.id);
    }
    assert_eq!(reserved(&d.page_slots(page)), [height]);
    while d.canvas_undo(false) && d.page_slots(page).len() != 1 {}
    let slots = d.page_slots(page);
    assert_eq!(
        (slots.len(), slots[0].shared, slots[0].gap),
        (1, None, Some(height))
    );
    assert_eq!(peer(&mut d).page_slots(page), slots);
}

#[test]
fn trimming_and_ink_without_space_get_no_reservation() {
    let (mut d, page) = setup(true);
    let height = whole_height(&d, page);
    cut(&mut d, page, [100., 90.]);
    let slots = d.page_slots(page);
    assert_eq!((slots.len(), slots[0].shared), (1, None));
    assert!(slots[0].gap.unwrap() < height);

    let (mut d, page) = setup(false);
    cut(&mut d, page, [50., 70.]);
    let slots = d.page_slots(page);
    assert_eq!(slots.len(), 2);
    assert!(slots.iter().all(|s| s.gap.is_none() && s.shared.is_none()));
}

#[test]
fn concurrent_cuts_agree_on_the_reservation() {
    let (mut a, page) = setup(true);
    let height = whole_height(&a, page);
    let mut b = peer(&mut a);
    cut(&mut a, page, [30., 62.]);
    cut(&mut b, page, [70., 78.]);
    sync(&mut a, &mut b);
    let slots = a.page_slots(page);
    assert_eq!(slots.len(), 3);
    assert_eq!(reserved(&slots), [height]);
    assert_eq!(b.page_slots(page), slots);
    assert_eq!(peer(&mut a).page_slots(page), slots);
}

#[test]
fn a_reanchored_piece_drops_the_reservation_and_the_others_keep_it() {
    // Whichever write wins the parent's register, the other fragment stays put.
    for _ in 0..8 {
        let (mut a, page) = setup(true);
        let height = whole_height(&a, page);
        let parent = inks(&a, page)[0].id;
        let mut b = peer(&mut a);
        cut(&mut a, page, [50., 70.]);
        let moved = ElementHandle::Ink { page, id: parent };
        assert!(b.anchor(&moved, page, 1, [0., 80.], true).is_some());
        sync(&mut a, &mut b);
        let slots = a.page_slots(page);
        assert_eq!(b.page_slots(page), slots);
        assert_eq!(peer(&mut a).page_slots(page), slots);
        assert_eq!(slots.len(), 2);
        let other = slots.iter().find(|s| s.id != parent).unwrap();
        assert_eq!((other.node, other.gap), (0, Some(height)));
        assert!(other.shared.is_some());
    }

    let (mut d, page) = setup(true);
    cut(&mut d, page, [50., 70.]);
    let first = inks(&d, page)[0].id;
    let piece = ElementHandle::Ink { page, id: first };
    assert!(d.anchor(&piece, page, 1, [0., 80.], true).is_some());
    let slots = d.page_slots(page);
    assert_eq!(slots.iter().filter(|s| s.shared.is_some()).count(), 1);
    assert_eq!(reserved(&slots).len(), 2);
}

#[test]
fn free_born_ink_reserves_one_gap_and_replicates_incrementally() {
    let (mut d, page) = setup(false);
    let layer = d.layers()[0].id;
    d.remove_ink(page, inks(&d, page)[0].id);
    d.add_stroke(
        layer,
        &stroke::pack_stroke(&[[0., 50., 2.], [100., 90., 2.]], 1),
    );
    let element = ElementHandle::Stroke { layer, index: 0 };
    d.anchor(&element, page, 0, [0., 40.], true).unwrap();
    let height = whole_height(&d, page);
    let mut watcher = peer(&mut d);
    cut(&mut d, page, [50., 70.]);
    sync(&mut d, &mut watcher);
    let slots = d.page_slots(page);
    assert_eq!((slots.len(), reserved(&slots)), (2, vec![height]));
    for doc in [&watcher, &peer(&mut d)] {
        assert_eq!(doc.page_slots(page), slots);
        assert_eq!(inks(doc, page), inks(&d, page));
    }
}

/// A rectangle, or `kind`, at [50, 60, 100, 80], reserving space in a page between two other blocks.
fn shape_setup() -> (Document, BlockId, BlockId, [BlockId; 2]) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 400., 600.], BlockKind::Page(Page::custom()))
        .unwrap();
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "text"))
        .unwrap();
    d.enable_canvas_history();
    let rect = |d: &mut Document, rect, color| {
        let kind = BlockKind::Shape {
            shape: Shape::Rect,
            color,
            size: 4.,
            dashed: false,
            filled: false,
        };
        d.add_block(layer, rect, kind).unwrap()
    };
    let below = rect(&mut d, [300., 300., 10., 10.], 1);
    let shape = rect(&mut d, [50., 60., 100., 80.], 3);
    let above = rect(&mut d, [300., 400., 10., 10.], 1);
    d.anchor(&ElementHandle::Block(shape), page, 0, [0., 40.], true)
        .unwrap();
    d.canvas_undo_boundary();
    (d, page, shape, [below, above])
}

fn precise(d: &mut Document, at: [f32; 2]) {
    erase(d, &[(at, 10.)], EraserMode::Precise);
}

#[test]
fn precise_erasing_an_anchored_shape_leaves_attached_ink_sharing_its_gap() {
    let (mut d, page, shape, [below, above]) = shape_setup();
    let slots_before = d.page_slots(page);
    let order_before = d.layers()[0].paint_order();
    let mut other = peer(&mut d);
    precise(&mut d, [100., 60.]);

    assert!(d.find_block(shape).is_none());
    assert_eq!(d.layers()[0].strokes(), 0);
    let pieces = inks(&d, page);
    // The cut top edge and the three whole edges.
    assert_eq!(pieces.len(), 5);
    let slots = d.page_slots(page);
    assert_eq!(reserved(&slots), [100.]);
    assert!(slots.iter().all(|s| s.shared.is_some() && s.node == 0));
    let mut union = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for ink in &pieces {
        assert!((ink.place.space_before, d.origin(ink.id)) == (20., [0., 40.]));
        assert!(!d.solid_ink(page, ink.id).unwrap().hits([100., 60.], 1.));
        assert_eq!(stroke::unpack(ink.points[0]).1, 3);
        let [x, y, w, h] = d.bounds(&ElementHandle::Ink { page, id: ink.id }).unwrap();
        union = [
            union[0].min(x),
            union[1].min(y),
            union[2].max(x + w),
            union[3].max(y + h),
        ];
    }
    assert_eq!(union, [48., 58., 152., 142.]);
    let ids: Vec<_> = pieces.iter().map(|i| i.id).collect();
    let order = d.layers()[0].paint_order();
    assert!(
        matches!(&order[..], [PaintRun::Block(p), PaintRun::Block(b), PaintRun::Ink(_, run), PaintRun::Block(a)]
            if (*p, *b, *a) == (page, below, above)
                && run.len() == ids.len() && ids.iter().all(|id| run.contains(id))),
        "{order:?}"
    );
    let loaded = peer(&mut d);
    assert_eq!(loaded.page_slots(page), slots);
    assert_eq!(loaded.layers()[0].paint_order(), order);

    // The pieces are ink from here on, and keep the one gap.
    d.canvas_undo_boundary();
    precise(&mut d, [150., 100.]);
    assert_eq!(inks(&d, page).len(), 6);
    assert_eq!(reserved(&d.page_slots(page)), [100.]);
    assert!(d.canvas_undo(false));

    assert!(d.canvas_undo(false));
    assert!(d.find_block(shape).is_some() && inks(&d, page).is_empty());
    assert_eq!(d.page_slots(page), slots_before);
    assert_eq!(d.layers()[0].paint_order(), order_before);

    // Concurrent erasers agree on the reservation.
    let mut left = peer(&mut other);
    for d in [&mut left, &mut other] {
        d.set_origins(&[(shape, [0., 40.])]);
    }
    precise(&mut left, [50., 100.]);
    precise(&mut other, [100., 60.]);
    sync(&mut left, &mut other);
    assert_eq!(reserved(&left.page_slots(page)), [100.]);
}

#[test]
fn shape_pieces_stay_put_in_a_turned_frame() {
    let (mut d, page, shape, _) = shape_setup();
    assert!(d.edit_block_transform(page, Some([20., 30.]), Some([2., 2.]), Some(0.5)));
    assert!(d.edit_block_transform(shape, Some([5., 7.]), Some([1.5, 1.5]), Some(0.4)));
    let gap = reserved(&d.page_slots(page));
    let block = d.find_block(shape).unwrap().1.clone();
    let [x, y, w, h] = block.rect;
    let shown = |p: [f32; 2]| block.affine().unwrap().apply(p);
    // Quarter points of every edge, bar the one the eraser takes.
    let mut kept = Vec::new();
    for t in [0.25, 0.75] {
        kept.extend([
            shown([x + w * t, y]),
            shown([x + w * t, y + h]),
            shown([x, y + h * t]),
            shown([x + w, y + h * t]),
        ]);
    }
    let cut = shown([x + w / 2., y]);
    precise(&mut d, cut);
    let into = d.frame_affine(page).unwrap().inverse().unwrap();
    let pieces = inks(&d, page);
    let hit = |p: [f32; 2]| {
        let at = into.apply(p);
        let solid = |i: &myelin_core::anchor::Ink| d.solid_ink(page, i.id).unwrap();
        pieces.iter().any(|i| solid(i).hits(at, 0.5))
    };
    assert!(kept.into_iter().all(hit));
    assert!(!hit(cut));
    assert_eq!(reserved(&d.page_slots(page)), gap);
}

#[test]
fn precise_erasing_respects_the_locks_of_an_anchored_shape_and_its_page() {
    for lock_page in [false, true] {
        let (mut d, page, shape, _) = shape_setup();
        let locked = if lock_page { page } else { shape };
        assert!(d.set_locked(&ElementHandle::Block(locked), true));
        let before = d.page_slots(page);
        precise(&mut d, [100., 60.]);
        assert!(d.find_block(shape).is_some() && inks(&d, page).is_empty());
        assert_eq!(d.page_slots(page), before);
    }
}

#[test]
fn precise_erasing_a_shape_on_a_pdf_page_leaves_ink_on_that_page() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let blob = d.blobs.insert(b"source".as_slice().into());
    let pdf = d
        .add_block(
            layer,
            [0., 0., 200., 440.],
            BlockKind::Pdf {
                blob,
                pages: vec![[200., 200.]; 2],
            },
        )
        .unwrap();
    let on = d.pdf_pages(pdf).unwrap()[1].id;
    let kind = BlockKind::Shape {
        shape: Shape::Rect,
        color: 3,
        size: 4.,
        dashed: false,
        filled: false,
    };
    let shape = d.add_block(layer, [50., 260., 100., 80.], kind).unwrap();
    assert!(d.anchor_block_to_pdf(shape, pdf, on));
    precise(&mut d, [100., 260.]);
    assert!(d.find_block(shape).is_none() && d.layers()[0].strokes() == 0);
    let loaded = peer(&mut d);
    let ink = loaded.pdf_ink();
    assert_eq!(ink.len(), 5);
    assert!(
        ink.iter()
            .all(|i| loaded.pdf_ink_target(pdf, i.id) == Some(on))
    );
}
