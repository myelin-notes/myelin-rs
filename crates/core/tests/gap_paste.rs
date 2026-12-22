use std::collections::HashMap;

use myelin_core::{
    anchor::Ink,
    block::{BlockId, BlockKind, Page},
    doc::{Document, ElementHandle, PaintRun},
    node::{Kind, NodeData},
    stroke,
};

fn line(y: f32, color: u8) -> Vec<[u32; 2]> {
    stroke::pack_stroke(&[[10., y, 2.], [90., y, 2.]], color)
}

fn inks(d: &Document, page: BlockId) -> Vec<Ink> {
    match &d.find_block(page).unwrap().1.kind {
        BlockKind::Page(p) => p.ink.clone(),
        _ => unreachable!(),
    }
}

fn other_page(d: &Document, not: BlockId) -> BlockId {
    d.layers()
        .iter()
        .flat_map(|l| d.blocks(l.id))
        .find(|b| b.id != not && matches!(b.kind, BlockKind::Page(_) | BlockKind::Pdf { .. }))
        .unwrap()
        .id
}

fn shown(d: &Document, page: BlockId) -> Vec<[f32; 4]> {
    let [x, y, ..] = d.find_block(page).unwrap().1.rect;
    inks(d, page)
        .iter()
        .map(|i| {
            let [b0, b1, b2, b3] = d.bounds(&ElementHandle::Ink { page, id: i.id }).unwrap();
            [b0 - x, b1 - y, b2, b3]
        })
        .collect()
}

#[test]
fn ink_copied_with_its_page_stays_attached_at_the_same_nodes() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 400., 600.], BlockKind::Page(Page::custom()))
        .unwrap();
    for i in 0..3 {
        d.insert_node(page, i, NodeData::plain(Kind::Para, "text"))
            .unwrap();
    }
    d.enable_canvas_history();
    d.add_anchored_stroke(page, &line(50., 1), 1, [0., 40.], true, 6.)
        .unwrap();
    d.add_anchored_stroke(page, &line(60., 2), 2, [0., 40.], false, 0.)
        .unwrap();
    d.add_anchored_stroke(page, &line(70., 3), 0, [0., 40.], false, 0.)
        .unwrap();
    // A converted free stroke carries a scale once its block is resized; lock one too.
    let ids: Vec<_> = inks(&d, page).iter().map(|i| i.id).collect();
    d.recolor_ink(page, ids[1], 5);
    assert!(d.set_locked(&ElementHandle::Ink { page, id: ids[2] }, true));
    d.remove_node(page, 1).unwrap();
    let source = d.page_slots(page);
    let clip = d.copy_elements(&[ElementHandle::Block(page)], &HashMap::new());
    d.canvas_undo_boundary();
    let pasted = d.paste_elements(&clip, layer, [500., 100.]);
    let copy = other_page(&d, page);
    // The page carries its ink, so only the page is handed back.
    assert_eq!(pasted.len(), 1);
    assert_eq!(d.layers()[0].strokes(), 0);
    let check = |d: &Document| {
        let slots = d.page_slots(copy);
        assert_eq!(slots.len(), 3);
        for (a, b) in source.iter().zip(&slots) {
            assert_ne!(a.id, b.id);
            assert_eq!((a.node, a.gap), (b.node, b.gap));
        }
        assert_eq!(shown(d, copy), shown(d, page));
        let colors: Vec<_> = inks(d, copy)
            .iter()
            .map(|i| stroke::unpack(i.points[0]).1)
            .collect();
        assert_eq!(colors, [1, 5, 3]);
        let locked: Vec<_> = inks(d, copy)
            .iter()
            .map(|i| {
                d.is_locked(&ElementHandle::Ink {
                    page: copy,
                    id: i.id,
                })
            })
            .collect();
        assert_eq!(locked, [false, false, true]);
    };
    check(&d);
    check(&Document::load(&d.encode()).unwrap());
    let mut peer = Document::new();
    peer.apply_snapshot(&d.encode()).unwrap();
    check(&peer);
    // Its sticky positions belong to the new page: deleting a node there holds the place.
    let mut edited = Document::load(&d.encode()).unwrap();
    edited.remove_node(copy, 0).unwrap();
    assert_eq!(edited.page_slots(copy)[2].node, 0);
    assert_eq!(edited.page_slots(copy).len(), 3);
    assert!(d.canvas_undo(false));
    assert!(d.find_block(copy).is_none());
    assert_eq!(d.page_slots(page), source);
    assert!(d.canvas_undo(true));
    check(&d);
}

#[test]
fn ink_copied_with_its_pdf_follows_the_fresh_page() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let blob = d.blobs.insert(b"source".as_slice().into());
    let pdf = d
        .add_block(
            layer,
            [0., 0., 300., 600.],
            BlockKind::Pdf {
                blob,
                pages: vec![[200., 200.]; 2],
            },
        )
        .unwrap();
    let pages = d.pdf_pages(pdf).unwrap();
    for (n, color) in [(1, 1), (0, 2), (1, 3)] {
        let geometry = stroke::Geometry::Packed(line(100. + 200. * n as f32, color));
        d.add_pdf_ink(pdf, pages[n].id, layer, &geometry).unwrap();
    }
    // Bottom to top.
    let looks = |d: &Document, frame: BlockId| -> Vec<_> {
        let inks = d.pdf_ink();
        d.layers()[0]
            .paint_order()
            .into_iter()
            .filter_map(|run| match run {
                PaintRun::Ink(at, ids) if at == frame => Some(ids),
                _ => None,
            })
            .flat_map(|ids| ids.to_vec())
            .map(|id| {
                let ink = inks.iter().find(|i| i.id == id).unwrap();
                (ink.bounds, stroke::unpack(ink.points[0]).1)
            })
            .collect()
    };
    let clip = d.copy_elements(&[ElementHandle::Block(pdf)], &HashMap::new());
    d.paste_elements(&clip, layer, [500., 0.]);
    let copy = other_page(&d, pdf);
    let moved: Vec<_> = looks(&d, pdf)
        .into_iter()
        .map(|([a, b, c, e], color)| ([a + 500., b, c + 500., e], color))
        .collect();
    for doc in [&d, &Document::load(&d.encode()).unwrap()] {
        assert_eq!(looks(doc, copy), moved);
        assert_eq!(doc.layers()[0].strokes(), 0);
    }
    // Its own page: moving the copy takes the ink with it, and the source keeps its ink.
    let [x, y, w, h] = d.find_block(copy).unwrap().1.rect;
    d.set_rect(&ElementHandle::Block(copy), [x, y + 50., w, h]);
    assert_eq!(looks(&d, copy)[0].0[1], moved[0].0[1] + 50.);
    assert_eq!(looks(&d, pdf).len(), 3);
}

#[test]
fn ink_whose_node_has_not_arrived_pastes_where_it_shows() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let page = d
        .add_block(layer, [0., 0., 400., 600.], BlockKind::Page(Page::custom()))
        .unwrap();
    let mut peer = Document::load(&d.encode()).unwrap();
    peer.insert_node(page, 0, NodeData::plain(Kind::Para, "unseen"))
        .unwrap();
    let before = peer.session(Document::FORMAT).unwrap().state_vector();
    peer.add_anchored_stroke(page, &line(80., 1), 0, [0., 40.], false, 0.)
        .unwrap();
    let ink = peer
        .session(Document::FORMAT)
        .unwrap()
        .update_since(&before);
    d.session(Document::FORMAT)
        .unwrap()
        .apply_update(&ink)
        .unwrap();
    let fallback = d.fallback_ink().remove(0);
    let clip = d.copy_elements(&[ElementHandle::Block(page)], &HashMap::new());
    d.paste_elements(&clip, layer, [500., 0.]);
    assert_eq!(d.layers()[0].strokes(), 1);
    assert_eq!(
        d.stroke(layer, 0).map(|p| stroke::bounds(&p)[0]),
        Some(fallback.bounds[0] + 500.)
    );
}

#[test]
fn a_conversion_scale_survives_the_page_copy() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let blob = d.blobs.insert(b"source".as_slice().into());
    let kind = BlockKind::Pdf {
        blob,
        pages: vec![[200., 200.]],
    };
    let pdf = d.add_block(layer, [0., 0., 200., 200.], kind).unwrap();
    let sheet = d.pdf_pages(pdf).unwrap()[0].id;
    let geometry = stroke::Geometry::Packed(line(100., 1));
    d.add_pdf_ink(pdf, sheet, layer, &geometry).unwrap();
    d.set_rect(&ElementHandle::Block(pdf), [0., 0., 400., 400.]);
    let page = d
        .add_block(
            layer,
            [600., 0., 400., 600.],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    d.insert_node(page, 0, NodeData::plain(Kind::Para, "text"))
        .unwrap();
    let id = d.pdf_ink()[0].id;
    d.anchor(
        &ElementHandle::Ink { page: pdf, id },
        page,
        0,
        [0., 40.],
        false,
    )
    .unwrap();
    let source = shown(&d, page);
    assert_eq!(source[0][2], 168.);
    let clip = d.copy_elements(&[ElementHandle::Block(page)], &HashMap::new());
    d.paste_elements(&clip, layer, [0., 900.]);
    let copy = other_page(&d, page);
    let copy = if matches!(d.find_block(copy).unwrap().1.kind, BlockKind::Page(_)) {
        copy
    } else {
        d.blocks(layer).last().unwrap().id
    };
    assert_eq!(shown(&d, copy), source);
    assert_eq!(shown(&Document::load(&d.encode()).unwrap(), copy), source);
}
