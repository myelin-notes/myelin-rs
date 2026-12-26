use std::sync::Arc;

#[path = "../src/blocks/pdf/layout.rs"]
#[allow(dead_code)]
mod layout;
#[path = "../src/blocks/pdf/parse.rs"]
mod parse;

use layout::*;
use myelin_core::doc::pdf_page_rects;

const PAGES: [[f32; 2]; 3] = [[600.0, 800.0], [400.0, 300.0], [600.0, 800.0]];

#[test]
fn pages_stack_centred_with_gaps_along_either_axis() {
    assert_eq!(natural_size(&PAGES), [600.0, 1900.0 + 2.0 * GAP]);
    let rects = pdf_page_rects(&PAGES, [10.0, 20.0], 2.0, false);
    assert_eq!(rects[0], [10.0, 20.0, 1200.0, 1600.0]);
    assert_eq!(rects[1], [210.0, 20.0 + 2.0 * (800.0 + GAP), 800.0, 600.0]);
    assert_eq!(rects[2][1], rects[1][1] + 2.0 * (300.0 + GAP));
    let row = pdf_page_rects(&PAGES, [10.0, 20.0], 2.0, true);
    assert_eq!(row[1], [10.0 + 2.0 * (600.0 + GAP), 520.0, 800.0, 600.0]);
    assert_eq!(
        row[2],
        [row[1][0] + 2.0 * (400.0 + GAP), 20.0, 1200.0, 1600.0]
    );
}

#[test]
fn only_pages_in_view_are_visible() {
    let rects = pdf_page_rects(&PAGES, [0.0, 0.0], 1.0, false);
    let vis = |min, max| visible_pages(&rects, min, max).collect::<Vec<_>>();
    assert_eq!(vis([0.0, 0.0], [200.0, 100.0]), [0]);
    assert_eq!(vis([0.0, 790.0], [200.0, 850.0]), [0, 1]);
    assert_eq!(vis([0.0, 805.0], [200.0, 830.0]), Vec::<usize>::new());
    assert_eq!(vis([-500.0, -500.0], [-1.0, -1.0]), Vec::<usize>::new());
}

#[test]
fn tiles_cover_only_the_visible_part_of_the_page_and_clip_at_edges() {
    let size = [600.0, 800.0];
    // 2 px/pt: 512 pt tiles.
    let all = tiles(size, [-100.0, -100.0, 5000.0, 5000.0], 1);
    assert_eq!(all.len(), 4);
    let edge = Tile {
        bucket: 1,
        tx: 1,
        ty: 1,
    };
    assert!(all.contains(&edge));
    assert_eq!(edge.pts(size), [512.0, 512.0, 600.0, 800.0]);
    assert_eq!(edge.px(size), [176, 576]);

    let one = tiles(size, [10.0, 10.0, 512.0, 100.0], 1);
    assert_eq!(
        one,
        [Tile {
            bucket: 1,
            tx: 0,
            ty: 0
        }]
    );
    assert!(tiles(size, [700.0, 0.0, 900.0, 100.0], 1).is_empty());
}

#[test]
fn no_tiles_when_the_base_texture_is_sharp_enough() {
    let size = [600.0, 800.0];
    let view = [0.0, 0.0, 600.0, 800.0];
    assert!(tiles(size, view, -1).is_empty());
    assert!(!tiles(size, view, 0).is_empty());
    // A huge page caps the base density below 0.5 px/pt.
    assert!(!tiles([4000.0, 4000.0], [0.0, 0.0, 100.0, 100.0], -1).is_empty());
}

#[test]
fn ancestor_uv_addresses_the_same_region() {
    let size = [3000.0, 3000.0];
    let t = Tile {
        bucket: 2,
        tx: 5,
        ty: 3,
    };
    let a = t.ancestor(2);
    assert_eq!(
        a,
        Tile {
            bucket: 0,
            tx: 1,
            ty: 0
        }
    );
    let (ap, tp) = (a.pts(size), t.pts(size));
    let uv = sub_uv([ap[0], ap[1]], density(a.bucket), a.px(size), tp);
    // The child is 256 pt inside a 1024 pt ancestor.
    assert_eq!(uv, [(1280.0 - 1024.0) / 1024.0, 768.0 / 1024.0, 0.5, 1.0]);
}

#[test]
fn malformed_input_is_rejected_without_panicking() {
    let inputs: [&[u8]; 5] = [
        b"",
        b"%PDF-1.4\n",
        b"not a pdf at all",
        &[0xff; 4096],
        b"%PDF-1.4\n1 0 obj<</Type/Pages/Kids[]/Count 0>>endobj\ntrailer<</Root 1 0 R>>",
    ];
    for bytes in inputs {
        assert!(parse::page_sizes(&Arc::from(bytes)).is_err());
    }
}

#[test]
fn rotated_pages_swap_dimensions() {
    let pdf = |rotate: u32| {
        format!(
            "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
             3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate {rotate}>>endobj\ntrailer<</Root 1 0 R/Size 4>>\n%%EOF"
        )
    };
    let size = |r| parse::page_sizes(&Arc::from(pdf(r).as_bytes())).unwrap();
    assert_eq!(size(0), [[200.0, 100.0]]);
    assert_eq!(size(90), [[100.0, 200.0]]);
}

#[test]
fn crop_takes_the_tile_region_from_a_larger_render() {
    // 4x3 image where every texel's channels hold its own index.
    let img: Vec<u8> = (0..12u8).flat_map(|i| [i; 4]).collect();
    let tile = crop(&img, 4, [1, 1], [2, 2]);
    assert_eq!(
        tile.as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[0])
            .collect::<Vec<_>>(),
        [5, 6, 9, 10]
    );
}

#[test]
fn downsample_averages_each_source_block() {
    let px = |v: u8| [v, v, v, 255];
    let img: Vec<u8> = [0, 100, 50, 50, 200, 0, 50, 50]
        .into_iter()
        .flat_map(px)
        .collect();
    assert_eq!(
        downsample(&img, [4, 2], [2, 1]),
        [75, 75, 75, 255, 50, 50, 50, 255]
    );
    // An uneven ratio still covers every source texel, so a flat image stays flat.
    let flat: Vec<u8> = std::iter::repeat_n(px(80), 7 * 5).flatten().collect();
    assert!(
        downsample(&flat, [7, 5], [3, 2])
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == px(80))
    );
}

#[test]
fn anchor_action_uses_the_front_pdf_and_selection_tracks_its_page_stack() {
    use editor::session::Session;
    use myelin_core::{
        anchor::BlockAnchorTarget,
        block::{BlockKind, Page},
        doc::{Document, ElementHandle},
    };

    let mut doc = Document::new();
    let back = doc.add_layer();
    let front = doc.add_layer();
    let text_page = doc
        .add_block(back, [0., 0., 200., 250.], BlockKind::Page(Page::custom()))
        .unwrap();
    let blob = doc.blobs.insert(b"synthetic PDF".as_slice().into());
    let pdf = doc
        .add_block(
            front,
            [0., 0., 200., 200.],
            BlockKind::Pdf {
                blob,
                pages: vec![[200., 200.]],
            },
        )
        .unwrap();
    let note = doc
        .add_block(
            front,
            [20., 30., 40., 50.],
            BlockKind::Flag {
                type_id: "flag".into(),
                label: "note".into(),
            },
        )
        .unwrap();
    let mut session = Session::default();
    session.selected = Some(ElementHandle::Block(note));
    session.toggle_anchor(&mut doc);
    let anchor = doc.find_block(note).unwrap().1.anchor.as_ref().unwrap();
    assert_ne!(anchor.frame, text_page);
    assert_eq!(anchor.frame, pdf);
    assert!(matches!(anchor.target, BlockAnchorTarget::Pdf(_)));

    session.selected = Some(ElementHandle::Block(pdf));
    doc.insert_pdf_blank(pdf, 1, [200., 300.]).unwrap();
    assert_eq!(session.selected_rect(&doc).unwrap().1, [0., 0., 200., 540.]);
}

#[test]
fn pen_annotates_blank_pdf_pages_and_erasers_follow_projection() {
    use editor::session::{EraserMode, Phase, Session, Tool};
    use myelin_core::{
        block::BlockKind,
        doc::{Document, ElementHandle},
    };
    use web_time::Instant;

    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(b"pdf ink fixture".as_slice().into());
    let frame = doc
        .add_block(
            layer,
            [0., 0., 200., 200.],
            BlockKind::Pdf {
                blob,
                pages: vec![[200., 200.]],
            },
        )
        .unwrap();
    let blank = doc.insert_pdf_blank(frame, 1, [200., 200.]).unwrap();
    let mut session = Session::default();
    for (phase, x) in [
        (Phase::Started, 20.),
        (Phase::Moved, 100.),
        (Phase::Ended, 180.),
    ] {
        session.pointer(&mut doc, 1, phase, [x, 300.], 0.5, false);
    }
    let ink = doc.pdf_ink();
    assert_eq!(ink.len(), 1);
    assert_eq!(doc.layers()[0].strokes(), 0);
    let id = ink[0].id;
    assert_eq!(doc.pdf_ink_target(frame, id), Some(blank));
    let handle = ElementHandle::Ink { page: frame, id };
    assert_eq!(doc.anchored(&handle), Some((frame, false)));

    doc.set_rect(&ElementHandle::Block(frame), [0., 0., 400., 400.])
        .unwrap();
    session.set_tool(Tool::Select);
    for phase in [Phase::Started, Phase::Ended] {
        session.pointer(&mut doc, 2, phase, [100., 600.], 0.5, false);
    }
    assert_eq!(session.selected_rect(&doc).unwrap().0, handle);

    session.set_tool(Tool::Eraser);
    session.eraser.mode = EraserMode::Precise;
    session.eraser.grow = false;
    session.eraser.radius = 8.;
    for phase in [Phase::Started, Phase::Ended] {
        session.pointer(&mut doc, 3, phase, [160., 600.], 0.5, false);
    }
    session.tick(&mut doc, Instant::now());
    assert_eq!(doc.pdf_ink().len(), 2);
    assert!(doc.hit([160., 600.], 0., true, |_| false).is_none());
    assert!(doc.pdf_ink().iter().any(|ink| ink.id == id));

    assert!(doc.remove_pdf_page(frame, blank));
    assert!(doc.pdf_ink().is_empty());
    let fallback = doc.fallback_ink();
    assert_eq!(fallback.len(), 2);
    let [x, y, right, bottom] = fallback[0].bounds;
    session.eraser.mode = EraserMode::Stroke;
    let at = [(x + right) / 2., (y + bottom) / 2.];
    for phase in [Phase::Started, Phase::Ended] {
        session.pointer(&mut doc, 4, phase, at, 0.5, false);
    }
    session.tick(&mut doc, Instant::now());
    assert_eq!(doc.fallback_ink().len(), 1);
}

#[test]
fn dragging_and_resizing_a_row_keeps_its_scale() {
    use editor::session::{Phase, Session, Tool};
    use myelin_core::{
        block::BlockKind,
        doc::{Document, ElementHandle},
    };

    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(b"row fixture".as_slice().into());
    let pdf = doc
        .add_block(
            layer,
            [0., 0., 100., 340.],
            BlockKind::Pdf {
                blob,
                pages: vec![[200., 300.]; 2],
            },
        )
        .unwrap();
    assert!(doc.set_pdf_horizontal(pdf, true));
    let mut session = Session::default();
    session.set_tool(Tool::Select);
    session.selected = Some(ElementHandle::Block(pdf));
    let shown = |doc: &Document, s: &Session| s.selected_rect(doc).unwrap().1;
    assert_eq!(shown(&doc, &session), [0., 0., 220., 150.]);
    // Move by its body, then grow it from the bottom-right corner to twice the size.
    for (pointer, from, to, want) in [
        (1, [50., 50.], [60., 70.], [10., 20., 220., 150.]),
        (2, [234., 174.], [454., 324.], [10., 20., 440., 300.]),
    ] {
        session.pointer(&mut doc, pointer, Phase::Started, from, 0.5, false);
        session.pointer(&mut doc, pointer, Phase::Moved, to, 0.5, false);
        assert_eq!(shown(&doc, &session), want, "preview");
        session.pointer(&mut doc, pointer, Phase::Ended, to, 0.5, false);
        assert_eq!(shown(&doc, &session), want, "committed");
    }
    assert_eq!(
        doc.pdf_frame(pdf, doc.find_block(pdf).unwrap().1.rect)
            .unwrap()
            .scale,
        1.
    );
}

#[test]
fn page_ink_follows_its_page_into_a_row() {
    use editor::session::{Phase, Session};
    use myelin_core::{block::BlockKind, doc::Document};

    let mut doc = Document::new();
    let layer = doc.add_layer();
    let blob = doc.blobs.insert(b"row ink fixture".as_slice().into());
    let kind = BlockKind::Pdf {
        blob,
        pages: vec![[200., 200.]; 2],
    };
    let pdf = doc.add_block(layer, [0., 0., 200., 440.], kind).unwrap();
    let mut session = Session::default();
    for (phase, x) in [(Phase::Started, 20.), (Phase::Ended, 180.)] {
        session.pointer(&mut doc, 1, phase, [x, 300.], 0.5, false);
    }
    let before = doc.pdf_ink()[0].bounds;
    assert!(doc.set_pdf_horizontal(pdf, true));
    let after = Document::load(&doc.encode()).unwrap().pdf_ink()[0].bounds;
    // The second page moves from below the first to its right.
    let moved: [f32; 4] = std::array::from_fn(|i| after[i] - before[i]);
    assert_eq!(moved, [240., -240., 240., -240.]);
}
