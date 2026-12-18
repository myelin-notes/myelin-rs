use std::sync::Arc;

#[path = "../src/blocks/pdf/layout.rs"]
#[allow(dead_code)]
mod layout;
#[path = "../src/blocks/pdf/parse.rs"]
mod parse;

use layout::*;

const PAGES: [[f32; 2]; 3] = [[600.0, 800.0], [400.0, 300.0], [600.0, 800.0]];

#[test]
fn pages_stack_with_gaps_and_scale_uniformly() {
    assert_eq!(natural_size(&PAGES), [600.0, 1900.0 + 2.0 * GAP]);
    let rects = page_rects(&PAGES, [10.0, 20.0, 1200.0, 0.0]);
    assert_eq!(rects[0], [10.0, 20.0, 1200.0, 1600.0]);
    assert_eq!(rects[1], [10.0, 20.0 + 2.0 * (800.0 + GAP), 800.0, 600.0]);
    assert_eq!(rects[2][1], rects[1][1] + 2.0 * (300.0 + GAP));
}

#[test]
fn only_pages_in_view_are_visible() {
    let rects = page_rects(&PAGES, [0.0, 0.0, 600.0, 0.0]);
    let vis = |min, max| visible_pages(&rects, min, max).collect::<Vec<_>>();
    assert_eq!(vis([0.0, 0.0], [100.0, 100.0]), [0]);
    assert_eq!(vis([0.0, 790.0], [100.0, 850.0]), [0, 1]);
    assert_eq!(vis([0.0, 805.0], [100.0, 830.0]), Vec::<usize>::new());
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
