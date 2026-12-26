mod common;

use common::sync;
use myelin_core::{
    block::{BlockId, BlockKind, Id, OutputEdit, Page, Sizing},
    doc::{Document, ElementHandle, HistoryResult, LayerId},
};
use std::collections::HashMap;

const START: [f32; 4] = [20., 260., 40., 20.];

/// A PDF of two pages, the second 240 below the first, and a label on the second.
fn labelled(stretch: [f32; 2]) -> (Document, LayerId, BlockId, BlockId, Id) {
    let mut d = Document::new();
    let layer = d.add_layer();
    let blob = d.blobs.insert(b"stretched pdf".as_slice().into());
    let pages = vec![[200., 200.]; 2];
    let pdf = d
        .add_block(layer, [0., 0., 200., 440.], BlockKind::Pdf { blob, pages })
        .unwrap();
    if stretch != [1.; 2] {
        assert!(d.edit_block_transform(pdf, None, Some(stretch), None));
    }
    let kind = BlockKind::Latex {
        src: "x".into(),
        color: 0,
    };
    let label = d.add_block(layer, START, kind).unwrap();
    let page = d.pdf_pages(pdf).unwrap()[1].id;
    assert!(d.anchor_block_to_pdf(label, pdf, page));
    (d, layer, pdf, label, page)
}

fn rect(d: &Document, id: BlockId) -> [f32; 4] {
    d.find_block(id).unwrap().1.rect
}

#[track_caller]
fn near(a: [f32; 4], b: [f32; 4]) {
    let close = |(a, b): (f32, f32)| (a - b).abs() <= 1e-3 * b.abs().max(1.);
    assert!(a.into_iter().zip(b).all(close), "{a:?} != {b:?}");
}

fn stretch(d: &mut Document, pdf: BlockId, by: [f32; 2]) {
    assert!(d.edit_block_transform(pdf, None, Some(by), None));
}

/// The stored anchor, from the block's own record.
fn stored(d: &Document, id: BlockId) -> String {
    format!("{:?}", d.find_block(id).unwrap().1.anchor)
}

/// Tauri shows an element of natural size `n` at `pdf + F * (page + anchor)`, sized `n * S * F`, F being
/// the PDF's scale and S = `scaleX`, `scaleY`. One number for S * F cannot give both axes back.
#[test]
fn a_block_keeps_both_of_tauris_anchor_scales_through_every_later_pdf_scale() {
    let (natural, anchor, s) = ([40., 20.], [20., 20.], [1.25, 0.6]);
    let shown = |f: [f32; 2]| {
        [
            f[0] * anchor[0],
            f[1] * (240. + anchor[1]),
            natural[0] * s[0] * f[0],
            natural[1] * s[1] * f[1],
        ]
    };
    let first = [1.5, 0.75];
    let (mut d, _, pdf, label, page) = labelled(first);
    let e = ElementHandle::Block(label);
    d.unanchor(&e).unwrap();
    d.set_rect(&e, shown(first)).unwrap();
    assert!(d.anchor_block_to_pdf(label, pdf, page));
    near(rect(&d, label), shown(first));
    let anchored = stored(&d, label);

    for f in [[3., 0.75], [0.3, 2.7], [1e-3, 1e3], [1., 1.], first] {
        stretch(&mut d, pdf, f);
        near(rect(&d, label), shown(f));
        near(rect(&Document::load(&d.encode()).unwrap(), label), shown(f));
        assert_eq!(stored(&d, label), anchored, "projection writes nothing");
        // What a single scale, taken from the width, would show.
        let single = natural[1] * s[1] * first[1] * (f[0] / first[0]);
        if f != first {
            assert!((single - shown(f)[3]).abs() > 0.1 * shown(f)[3]);
        }
    }
}

#[test]
fn an_anchor_made_at_equal_scales_follows_an_unequal_one_and_the_layout_scale() {
    let (mut d, _, pdf, label, page) = labelled([1., 1.]);
    near(rect(&d, label), START);
    stretch(&mut d, pdf, [2., 0.5]);
    near(rect(&d, label), [40., 130., 80., 10.]);
    // The PDF's own box doubles as well.
    d.set_rect(&ElementHandle::Block(pdf), [0., 0., 400., 880.])
        .unwrap();
    near(rect(&d, label), [80., 260., 160., 20.]);
    assert!(d.move_pdf_page(pdf, page, 0));
    near(rect(&d, label), [80., 20., 160., 20.]);
    near(
        rect(&Document::load(&d.encode()).unwrap(), label),
        [80., 20., 160., 20.],
    );
}

#[test]
fn mirrored_pdfs_scale_by_size_and_collapsed_ones_leave_the_block_where_it_was_authored() {
    let (mut d, _, pdf, label, _) = labelled([1., 1.]);
    stretch(&mut d, pdf, [-2., 0.5]);
    near(rect(&d, label), [-40., 130., 80., 10.]);
    for flat in [[0., 1.], [1., 0.]] {
        stretch(&mut d, pdf, flat);
        near(rect(&d, label), START);
        near(rect(&Document::load(&d.encode()).unwrap(), label), START);
        let (layer, page) = (d.layers()[0].id, d.pdf_pages(pdf).unwrap()[0].id);
        let kind = d.find_block(label).unwrap().1.kind.clone();
        let other = d.add_block(layer, START, kind).unwrap();
        assert!(!d.anchor_block_to_pdf(other, pdf, page));
        d.remove_block(other);
    }
    stretch(&mut d, pdf, [1., 1.]);
    near(rect(&d, label), START);
}

#[test]
fn edits_detaching_and_long_resize_cycles_do_not_drift_or_scale_twice() {
    let (mut d, _, pdf, label, _) = labelled([2., 0.5]);
    let e = ElementHandle::Block(label);
    // The block's own transform stays apart from the scale the PDF gives its box.
    assert!(d.edit_block_transform(label, Some([3., 4.]), Some([-1.5, 0.5]), Some(0.7)));
    let own = d.find_block(label).unwrap().1.transform;
    d.set_rect(&e, [50., 140., 60., 30.]).unwrap();
    near(rect(&d, label), [50., 140., 60., 30.]);
    let anchored = stored(&d, label);
    for i in 0..60_u8 {
        stretch(
            &mut d,
            pdf,
            [0.3 + f32::from(i) / 7., 4. / f32::from(i + 1)],
        );
        if i % 10 == 0 {
            d = Document::load(&d.encode()).unwrap();
        }
    }
    assert_eq!(stored(&d, label), anchored);
    stretch(&mut d, pdf, [2., 0.5]);
    near(rect(&d, label), [50., 140., 60., 30.]);
    // Rewriting the anchor at each scale keeps the size too.
    for by in [[4., 1.], [0.7, 3.1], [2., 0.5]] {
        stretch(&mut d, pdf, by);
        let now = rect(&d, label);
        d.set_rect(&e, now).unwrap();
        near(rect(&d, label), now);
    }
    near(rect(&d, label), [50., 140., 60., 30.]);
    assert_eq!(d.find_block(label).unwrap().1.transform, own);

    stretch(&mut d, pdf, [3., 1.]);
    let shown = rect(&d, label);
    d.unanchor(&e).unwrap();
    near(rect(&d, label), shown);
    stretch(&mut d, pdf, [1., 1.]);
    near(rect(&Document::load(&d.encode()).unwrap(), label), shown);
}

#[test]
fn a_missing_page_takes_edits_and_returns_with_both_scales() {
    let (mut d, _, pdf, label, page) = labelled([2., 0.5]);
    d.enable_canvas_history();
    assert!(d.remove_pdf_page(pdf, page));
    near(rect(&d, label), START);
    d.canvas_undo_boundary();
    // 20 right and 10 down is 10 and 20 page points.
    d.set_rect(&ElementHandle::Block(label), [40., 270., 40., 20.])
        .unwrap();
    near(rect(&d, label), [40., 270., 40., 20.]);
    let mut peer = Document::load(&d.encode()).unwrap();
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    near(rect(&d, label), START);
    assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
    near(rect(&d, label), START);
    stretch(&mut d, pdf, [4., 0.25]);
    near(rect(&d, label), [40., 130., 80., 10.]);

    sync(&mut d, &mut peer);
    let shown = rect(&d, label);
    near(rect(&peer, label), shown);
    near(rect(&Document::load(&peer.encode()).unwrap(), label), shown);
}

#[test]
fn a_concurrent_stretch_and_attachment_edit_agree_everywhere_and_a_copy_stays_free() {
    let (mut a, layer, pdf, label, _) = labelled([1., 1.]);
    let mut b = Document::load(&a.encode()).unwrap();
    stretch(&mut a, pdf, [2., 0.5]);
    b.set_rect(&ElementHandle::Block(label), [30., 270., 50., 10.])
        .unwrap();
    sync(&mut a, &mut b);
    for d in [&a, &b, &Document::load(&b.encode()).unwrap()] {
        near(rect(d, label), [60., 135., 100., 5.]);
    }
    let clip = a.copy_elements(&[ElementHandle::Block(label)], &HashMap::new());
    let [ElementHandle::Block(copy)] = a.paste_elements(&clip, layer, [0., 0.])[..] else {
        panic!()
    };
    near(
        [0., 0., rect(&a, copy)[2], rect(&a, copy)[3]],
        [0., 0., 100., 5.],
    );
    let free = rect(&a, copy);
    stretch(&mut a, pdf, [1., 1.]);
    near(rect(&a, copy), free);
}

#[test]
fn an_edit_without_its_page_follows_the_turn_and_mirroring_of_the_pdf() {
    let quarter = std::f32::consts::FRAC_PI_2;
    for (scale, turn) in [([-2., 1.], 0.), ([2., 1.], quarter), ([-0.5, -3.], 0.7)] {
        let (mut d, _, pdf, label, page) = labelled([1., 1.]);
        d.edit_block_transform(pdf, None, Some(scale), Some(turn));
        let e = ElementHandle::Block(label);
        d.set_rect(&e, rect(&d, label)).unwrap();
        let [x, y, w, h] = rect(&d, label);
        let mut peer = Document::load(&d.encode()).unwrap();
        d.enable_canvas_history();
        assert!(d.remove_pdf_page(pdf, page));
        sync(&mut d, &mut peer);
        let moved = [x + 20., y - 5., w, h];
        peer.set_rect(&e, moved).unwrap();
        sync(&mut d, &mut peer);
        assert_eq!(d.replay_canvas_history(false), HistoryResult::Applied);
        near(rect(&d, label), moved);
    }
}

#[test]
fn a_block_on_a_stretched_pdf_moves_with_the_page_the_pdf_hangs_in() {
    let (mut d, layer, pdf, label, _) = labelled([2., 0.5]);
    let kind = BlockKind::Page(Page::custom());
    let page = d.add_block(layer, [0., 0., 900., 900.], kind).unwrap();
    d.anchor(&ElementHandle::Block(pdf), page, 0, [0., 0.], false)
        .unwrap();
    let [x, y, w, h] = rect(&d, label);
    d.set_rect(&ElementHandle::Block(page), [100., 30., 900., 900.])
        .unwrap();
    near(rect(&d, label), [x + 100., y + 30., w, h]);
    let fresh = Document::load(&d.encode()).unwrap();
    near(rect(&fresh, label), rect(&d, label));
}

#[test]
fn a_card_on_a_collapsed_pdf_refuses_a_resize_it_could_not_keep() {
    let (mut d, layer, pdf, _, page) = labelled([1., 1.]);
    let kind = BlockKind::Widget {
        html: "<p>".into(),
        state: None,
        sizing: Sizing::Automatic,
    };
    let card = d.add_block(layer, START, kind).unwrap();
    assert!(d.anchor_block_to_pdf(card, pdf, page));
    stretch(&mut d, pdf, [0., 1.]);
    let before = d.encode();
    d.set_output_rect(card, [70., 80., 300., 200.], OutputEdit::Resize);
    assert_eq!(d.encode(), before);
    near(rect(&d, card), START);
}
