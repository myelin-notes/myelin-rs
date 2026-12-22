mod common;

use common::{layout, node, nodes};
use editor::blocks::page::{
    export::{Anchored, Item, Overlay, PT, file_stem, outline, overlays, sheets},
    layout::{Geometry, Glyph, Laid, ShapedLine, ShapedRun, Shaper, number_pages},
    para::Style,
};
use editor::palette::Palette;
use myelin_core::{
    block::{BlockKind, Page},
    doc::Document,
    node::{Kind, Marks, Node, Pos},
    stroke,
    table::Table,
};

/// 6 wide per char at size 12, 8 at 16; one line per paragraph.
struct Fake;

impl Shaper for Fake {
    fn shape(
        &self,
        text: &str,
        styles: &[(usize, Style)],
        size: f32,
        line_h: f32,
        _: f32,
    ) -> Vec<ShapedLine> {
        let cw = size / 2.0;
        let glyphs = text
            .chars()
            .enumerate()
            .map(|(i, _)| Glyph {
                id: 1,
                pos: [i as f32 * cw, line_h * 0.8],
            })
            .collect();
        let stops = text
            .char_indices()
            .map(|(i, _)| (i, i as f32 * cw))
            .chain([(text.len(), text.chars().count() as f32 * cw)])
            .collect();
        vec![ShapedLine {
            text: 0..text.len(),
            width: text.chars().count() as f32 * cw,
            h: line_h,
            runs: vec![ShapedRun {
                font: 0,
                style: styles.first().map_or_else(Style::default, |r| r.1),
                text: 0..text.len(),
                glyphs,
            }],
            stops,
        }]
    }
}

use common::G;

fn two_sheets(first: &str, second: &str) -> Vec<Node> {
    nodes(&[(Kind::Para, first), (Kind::Break, ""), (Kind::Para, second)])
}

fn laid(ns: &[Node], g: &Geometry) -> Laid {
    let mut l = layout(ns, g, &Fake);
    number_pages(&mut l, g, &Fake);
    l
}

fn texts(items: &[Item]) -> Vec<(String, f32, f32)> {
    let r = |v: f32| (v * 100.0).round() / 100.0;
    items
        .iter()
        .filter_map(|i| {
            if let Item::Text { text, x, y, .. } = i {
                Some((text.clone(), r(*x), r(*y)))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn each_sheet_gets_its_own_words_in_points_and_a_page_number() {
    let s = sheets(
        &laid(&two_sheets("Hello world", "second"), &G),
        &G,
        &[],
        &[],
        &Palette::default(),
        &Fake,
    );
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].size, [200.0 * PT, 200.0 * PT]);
    let (base, num_y, num_x) = (30.6, 142.5, 72.75);
    assert_eq!(
        texts(&s[0].items),
        [
            ("Hello".into(), 15.0, base),
            ("world".into(), 51.0, base),
            ("1".into(), num_x, num_y)
        ]
    );
    // the second sheet is positioned from its own top, not the frame's
    assert_eq!(
        texts(&s[1].items),
        [("second".into(), 15.0, base), ("2".into(), num_x, num_y)]
    );
}

#[test]
fn continuous_frames_export_one_tall_sheet() {
    let g = Geometry {
        continuous: true,
        ..G
    };
    let l = laid(&common::paras(&["word"; 30]), &g);
    let s = sheets(&l, &g, &[], &[], &Palette::default(), &Fake);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].size, [200.0 * PT, l.height * PT]);
    assert_eq!(texts(&s[0].items).len(), 30);
}

#[test]
fn anchored_ink_lands_on_the_sheet_it_overlaps() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let id = d
        .add_block(
            layer,
            [0.0, 0.0, 200.0, 440.0],
            BlockKind::Page(Page {
                page_h: 200.0,
                margin: 20.0,
                ..Page::custom()
            }),
        )
        .unwrap();
    // frame y 310 is on the second sheet (240..440); the origin sits at frame y 300
    let world = stroke::pack_stroke(&[[50.0, 310.0, 2.0], [100.0, 310.0, 2.0]], 2);
    d.add_anchored_stroke(id, &world, 0, [0.0, 300.0], false, 0.0)
        .unwrap();
    let BlockKind::Page(p) = &d.find_block(id).unwrap().1.kind else {
        panic!()
    };
    let s = sheets(
        &laid(&two_sheets("a", "b"), &G),
        &G,
        &[Anchored {
            ink: &p.ink[0],
            origin: [0.0, 300.0],
        }],
        &[Overlay::Anchored(p.ink[0].id)],
        &Palette::default(),
        &Fake,
    );
    let fills = |i: usize| {
        s[i].items
            .iter()
            .filter_map(|i| {
                if let Item::Fill { pts, color, .. } = i {
                    Some((pts.clone(), *color))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    assert!(fills(0).is_empty());
    let (pts, color) = &fills(1)[0];
    let (x0, x1) = pts
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    let (y0, y1) = pts
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    let near = |a: f32, b: f32| (a - b).abs() < 0.05;
    assert!(
        near(x0, 48.0 * PT)
            && near(x1, 102.0 * PT)
            && near(y0, (310.0 - 240.0 - 2.0) * PT)
            && near(y1, (310.0 - 240.0 + 2.0) * PT),
        "{x0} {x1} {y0} {y1}"
    );
    assert_eq!(*color, [245, 140, 26]);
}

#[test]
fn custom_coloured_anchored_ink_exports_and_uploads_the_same_colour() {
    let mut d = Document::new();
    let slot = d.declare_color([10, 200, 30, 255]);
    let layer = d.add_layer();
    let id = d
        .add_block(
            layer,
            [0.0, 0.0, 200.0, 440.0],
            BlockKind::Page(Page {
                page_h: 200.0,
                margin: 20.0,
                ..Page::custom()
            }),
        )
        .unwrap();
    let world = stroke::pack_stroke(&[[50.0, 100.0, 2.0], [100.0, 100.0, 2.0]], slot);
    d.add_anchored_stroke(id, &world, 0, [0.0, 0.0], false, 0.0)
        .unwrap();
    let BlockKind::Page(p) = &d.find_block(id).unwrap().1.kind else {
        panic!()
    };
    let export = |pal: &Palette| {
        let s = sheets(
            &laid(&two_sheets("a", "b"), &G),
            &G,
            &[Anchored {
                ink: &p.ink[0],
                origin: [0.0, 0.0],
            }],
            &[Overlay::Anchored(p.ink[0].id)],
            pal,
            &Fake,
        );
        s[0].items
            .iter()
            .find_map(|i| {
                if let Item::Fill { color, .. } = i {
                    Some(*color)
                } else {
                    None
                }
            })
            .unwrap()
    };
    let pal = Palette::of(&d);
    assert_eq!(export(&pal), [10, 200, 30]);
    assert_eq!(pal.table([1, 2, 3])[slot as usize].0, [10, 200, 30]);
}

#[test]
fn a_dot_outlines_as_a_circle_and_a_stroke_stays_within_its_radius() {
    let dot = outline(&stroke::pack_stroke(&[[10.0, 10.0, 3.0]], 0));
    assert!(
        dot.len() > 8
            && dot
                .iter()
                .all(|p| ((p[0] - 10.0).hypot(p[1] - 10.0) - 3.0).abs() < 0.1)
    );
    let bent = outline(&stroke::pack_stroke(
        &[[0.0, 0.0, 1.0], [10.0, 0.0, 1.0], [10.0, 10.0, 1.0]],
        0,
    ));
    let d = |p: &[f32; 2]| ((p[0] - 5.0).abs().max(0.0), p[1]);
    assert!(
        bent.iter()
            .all(|p| p[0] >= -1.1 && p[0] <= 11.1 && p[1] >= -1.1 && p[1] <= 11.1),
        "{:?}",
        bent.iter().map(d).collect::<Vec<_>>()
    );
    assert!(outline(&[]).is_empty());
}

#[test]
fn file_stems_drop_path_characters() {
    assert_eq!(file_stem(" a/b:c? "), "a-b-c-");
    assert_eq!(file_stem("   "), "Page Frame");
}

#[test]
fn markdown_export_writes_tables_as_gfm() {
    let t = Table {
        columns: vec!["a".into(), "b".into()],
        align: vec![Default::default(); 2],
        header: vec!["H1".into(), "H2".into()],
        rows: vec![vec!["x".into(), "y|z".into()]],
        col_style: vec![Vec::new(); 2],
        ratios: Vec::new(),
        widths: Vec::new(),
        head: vec![0],
        cells: Vec::new(),
    };
    let p = Page {
        nodes: vec![
            node(0, Kind::Heading(1), "Title"),
            node(1, Kind::Table(t.into()), ""),
            node(2, Kind::Para, "after"),
        ],
        ..Page::custom()
    };
    assert_eq!(
        p.markdown(Pos { node: 0, at: 0 }, Pos { node: 2, at: 5 }),
        "# Title\n\n| H1 | H2 |\n| --- | --- |\n| x | y\\|z |\n\nafter"
    );
    // A range trims its first and last node.
    assert_eq!(
        p.markdown(Pos { node: 0, at: 1 }, Pos { node: 0, at: 4 }),
        "# itl"
    );
}

fn count(o: &[Overlay]) -> (usize, usize, usize) {
    o.iter().fold((0, 0, 0), |(i, t, l), o| match o {
        Overlay::Ink { .. } => (i + 1, t, l),
        Overlay::Anchored(_) => (i, t, l),
        Overlay::Text { .. } => (i, t + 1, l),
        Overlay::Latex { .. } => (i, t, l + 1),
    })
}

#[test]
fn overlays_are_what_visible_layers_put_over_the_frame() {
    let mut d = Document::new();
    let (shown, hidden) = (d.add_layer(), d.add_layer());
    let frame = d
        .add_block(
            shown,
            [100.0, 100.0, 200.0, 200.0],
            BlockKind::Page(Page {
                page_h: 200.0,
                ..Page::custom()
            }),
        )
        .unwrap();
    d.add_block(
        shown,
        [0.0, 0.0, 200.0, 200.0],
        BlockKind::Page(Page::custom()),
    )
    .unwrap();
    let text = |s: &str| BlockKind::Text {
        text: s.into(),
        size: 12.0,
        color: 0,
    };
    d.add_block(shown, [150.0, 150.0, 50.0, 20.0], text("in"))
        .unwrap();
    d.add_block(shown, [500.0, 500.0, 50.0, 20.0], text("far"))
        .unwrap();
    d.add_block(shown, [150.0, 150.0, 50.0, 20.0], text("  "))
        .unwrap();
    d.add_block(
        shown,
        [150.0, 150.0, 50.0, 20.0],
        BlockKind::Latex {
            src: "x".into(),
            color: 0,
        },
    )
    .unwrap();
    d.add_block(hidden, [150.0, 150.0, 50.0, 20.0], text("hid"))
        .unwrap();
    d.add_stroke(
        shown,
        &stroke::pack_stroke(&[[120.0, 120.0, 2.0], [140.0, 120.0, 2.0]], 0),
    );
    d.add_stroke(
        shown,
        &stroke::pack_stroke(&[[900.0, 900.0, 2.0], [910.0, 900.0, 2.0]], 0),
    );
    d.add_stroke(
        hidden,
        &stroke::pack_stroke(&[[120.0, 120.0, 2.0], [140.0, 120.0, 2.0]], 0),
    );
    d.set_visible(hidden, false);
    let o = overlays(&d, frame);
    assert_eq!(
        count(&o),
        (1, 1, 1),
        "other frames, far, blank and hidden are out"
    );
    let Overlay::Text { rect, .. } = o
        .iter()
        .find(|o| matches!(o, Overlay::Text { .. }))
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(*rect, [50.0, 50.0, 50.0, 20.0], "frame coordinates");
}

#[test]
fn an_overlay_across_the_page_gap_lands_clipped_on_both_sheets_and_one_in_the_gap_on_neither() {
    let l = laid(&two_sheets("a", "b"), &G);
    let text = |y: f32| Overlay::Text {
        rect: [10.0, y, 100.0, 15.0],
        text: "gap".into(),
        size: 12.0,
        color: 0,
        face: Default::default(),
        runs: Vec::new(),
    };
    let ink = Overlay::Ink {
        geometry: stroke::Geometry::Packed(stroke::pack_stroke(
            &[[50.0, 190.0, 2.0], [50.0, 250.0, 2.0]],
            0,
        )),
        origin: [0.0, 0.0],
        bounds: [48.0, 188.0, 52.0, 252.0],
    };
    let math = Overlay::Latex {
        rect: [10.0, 190.0, 40.0, 60.0],
        src: "x".into(),
    };
    let s = sheets(
        &l,
        &G,
        &[],
        &[text(195.0), text(215.0), ink, math],
        &Palette::default(),
        &Fake,
    );
    let on = |i: usize| {
        (
            texts(&s[i].items).iter().filter(|t| t.0 == "gap").count(),
            s[i].items
                .iter()
                .filter(|i| matches!(i, Item::Fill { .. }))
                .count(),
            s[i].items
                .iter()
                .filter(|i| matches!(i, Item::Picture { .. }))
                .count(),
        )
    };
    // the line at 195 ends past the first sheet's bottom (200) and the one at 215 sits in the gap
    assert_eq!((on(0), on(1)), ((1, 1, 1), (0, 1, 1)));
    let Some(Item::Picture { rect, .. }) = s[1]
        .items
        .iter()
        .find(|i| matches!(i, Item::Picture { .. }))
    else {
        panic!()
    };
    assert_eq!(
        rect[1],
        (190.0 - 240.0) * PT,
        "positioned from the second sheet's top"
    );
}

#[test]
fn an_underlined_text_box_exports_its_line_in_the_run_colour() {
    let marks = Marks {
        underline: true,
        ..Marks::default()
    }
    .with(|e| e.color = Some(2));
    let o = Overlay::Text {
        rect: [20.0, 30.0, 150.0, 15.0],
        text: "hi".into(),
        size: 12.0,
        color: 6,
        face: Default::default(),
        runs: vec![("hi".into(), marks)],
    };
    let page = laid(&common::paras(&["x"]), &G);
    let s = sheets(&page, &G, &[], &[o], &Palette::default(), &Fake);
    let orange = [245, 140, 26];
    let ink = |i: &Item| match i {
        Item::Text { color, text, .. } => text == "hi" && *color == orange,
        _ => false,
    };
    assert!(s[0].items.iter().any(ink));
    assert!(
        s[0].items
            .iter()
            .any(|i| matches!(i, Item::Rect { color, .. } if *color == orange))
    );
}

#[test]
fn a_text_block_emits_its_words_at_their_point_positions() {
    let o = Overlay::Text {
        rect: [20.0, 30.0, 150.0, 15.0],
        text: "hi you".into(),
        size: 12.0,
        color: 6,
        face: Default::default(),
        runs: Vec::new(),
    };
    let s = sheets(
        &laid(&common::paras(&["x"]), &G),
        &G,
        &[],
        &[o],
        &Palette::default(),
        &Fake,
    );
    let Some(Item::Text {
        x,
        y,
        text,
        size,
        color,
        ..
    }) = s[0]
        .items
        .iter()
        .rev()
        .find(|i| matches!(i, Item::Text { text, .. } if text == "hi"))
    else {
        panic!()
    };
    // baseline is 0.8 of the 15.6 px line below the block's top
    assert_eq!(
        (text.as_str(), *x, *y, *size, *color),
        ("hi", 15.0, 31.86, 9.0, [51, 102, 230])
    );
    assert!(s[0].items.iter().any(
        |i| matches!(i, Item::Text { x, text, .. } if text == "you" && (*x - 28.5).abs() < 1e-3)
    ));
}

#[test]
fn export_paints_ink_and_boxes_in_the_order_the_screen_does() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let frame = d
        .add_block(
            layer,
            [0.0, 0.0, 200.0, 440.0],
            BlockKind::Page(Page {
                page_h: 200.0,
                ..Page::custom()
            }),
        )
        .unwrap();
    let [first, second] = [1, 2].map(|color| {
        let line = stroke::pack_stroke(&[[50.0, 50.0, 2.0], [100.0, 50.0, 2.0]], color);
        d.add_anchored_stroke(frame, &line, 0, [0.0; 2], false, 0.0)
            .unwrap()
    });
    let text = BlockKind::Text {
        text: "box".into(),
        size: 12.0,
        color: 0,
    };
    d.add_block(layer, [50.0, 40.0, 50.0, 20.0], text).unwrap();
    let palette = Palette::default();
    let painted = |d: &Document| {
        let BlockKind::Page(p) = &d.find_block(frame).unwrap().1.kind else {
            panic!()
        };
        let ink: Vec<_> = p
            .ink
            .iter()
            .map(|ink| Anchored {
                ink,
                origin: [0.0; 2],
            })
            .collect();
        sheets(
            &laid(&[], &G),
            &G,
            &ink,
            &overlays(d, frame),
            &palette,
            &Fake,
        )[0]
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fill { color, .. } => Some(*color),
            Item::Text { text, .. } if text == "box" => Some([0; 3]),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    let [a, b] = [1, 2].map(|color| palette.resolve(color, [26; 3]).0);
    assert_eq!(painted(&d), [a, b, [0; 3]]);
    assert!(d.reorder(layer, std::slice::from_ref(&first), true));
    assert_eq!(painted(&d), [b, a, [0; 3]]);
    // Above the box, not only above the other ink.
    assert!(d.reorder(layer, std::slice::from_ref(&second), true));
    assert!(d.reorder(layer, std::slice::from_ref(&second), true));
    assert_eq!(painted(&d), [a, [0; 3], b]);
}
