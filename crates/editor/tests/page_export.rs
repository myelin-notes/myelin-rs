use editor::blocks::page::{
    export::{Anchored, Item, PT, file_stem, outline, sheets},
    layout::{Geometry, Glyph, Laid, ShapeCache, ShapedLine, ShapedRun, Shaper, layout, number_pages},
    markdown::{PAGE_BREAK, Style, parse},
};
use myelin_core::{
    block::{BlockKind, Page},
    doc::Document,
    stroke,
    table::{EMBED, Table},
};

/// 6 wide per char at size 12, 8 at 16; one line per paragraph.
struct Fake;

impl Shaper for Fake {
    fn shape(&self, text: &str, _: &[(usize, Style)], size: f32, line_h: f32, _: f32) -> Vec<ShapedLine> {
        let cw = size / 2.0;
        let glyphs = text.chars().enumerate().map(|(i, _)| Glyph { id: 1, pos: [i as f32 * cw, line_h * 0.8] }).collect();
        let stops = text.char_indices().map(|(i, _)| (i, i as f32 * cw)).chain([(text.len(), text.chars().count() as f32 * cw)]).collect();
        vec![ShapedLine { text: 0..text.len(), width: text.chars().count() as f32 * cw, runs: vec![ShapedRun { font: 0, style: Style::default(), text: 0..text.len(), glyphs }], stops }]
    }
}

const G: Geometry = Geometry { width: 200.0, page_h: 200.0, margin: 20.0, continuous: false };

fn laid(src: &str, g: &Geometry) -> Laid {
    let mut l = layout(parse(src), &[], g, &Fake, &mut ShapeCache::default());
    number_pages(&mut l, g, &Fake);
    l
}

fn texts(items: &[Item]) -> Vec<(String, f32, f32)> {
    let r = |v: f32| (v * 100.0).round() / 100.0;
    items.iter().filter_map(|i| if let Item::Text { text, x, y, .. } = i { Some((text.clone(), r(*x), r(*y))) } else { None }).collect()
}

#[test]
fn each_sheet_gets_its_own_words_in_points_and_a_page_number() {
    let src = format!("Hello world\n\n{PAGE_BREAK}\n\nsecond\n");
    let s = sheets(&laid(&src, &G), &G, &[]);
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].size, [200.0 * PT, 200.0 * PT]);
    let (base, num_y, num_x) = (30.6, 142.5, 72.75);
    assert_eq!(texts(&s[0].items), [("Hello".into(), 15.0, base), ("world".into(), 51.0, base), ("1".into(), num_x, num_y)]);
    // the second sheet is positioned from its own top, not the frame's
    assert_eq!(texts(&s[1].items), [("second".into(), 15.0, base), ("2".into(), num_x, num_y)]);
}

#[test]
fn continuous_frames_export_one_tall_sheet() {
    let g = Geometry { continuous: true, ..G };
    let l = laid(&"word\n\n".repeat(30), &g);
    let s = sheets(&l, &g, &[]);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].size, [200.0 * PT, l.height * PT]);
    assert_eq!(texts(&s[0].items).len(), 30);
}

#[test]
fn anchored_ink_lands_on_the_sheet_it_overlaps() {
    let mut d = Document::new();
    let layer = d.add_layer();
    let src = format!("a\n\n{PAGE_BREAK}\n\nb\n");
    let id = d.add_block(layer, [0.0, 0.0, 200.0, 440.0], BlockKind::Page(Page { text: src.clone(), page_h: 200.0, margin: 20.0, ..Page::custom() })).unwrap();
    // frame y 310 is on the second sheet (240..440); the origin sits at frame y 300
    let world = stroke::pack_stroke(&[[50.0, 310.0, 2.0], [100.0, 310.0, 2.0]], 2);
    d.add_anchored_stroke(id, &world, 0, [0.0, 300.0], false, 0.0).unwrap();
    let BlockKind::Page(p) = &d.find_block(id).unwrap().1.kind else { panic!() };
    let s = sheets(&laid(&src, &G), &G, &[Anchored { ink: &p.ink[0], origin: [0.0, 300.0] }]);
    let fills = |i: usize| s[i].items.iter().filter_map(|i| if let Item::Fill { pts, color } = i { Some((pts.clone(), *color)) } else { None }).collect::<Vec<_>>();
    assert!(fills(0).is_empty());
    let (pts, color) = &fills(1)[0];
    let (x0, x1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    let (y0, y1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    let near = |a: f32, b: f32| (a - b).abs() < 0.05;
    assert!(near(x0, 48.0 * PT) && near(x1, 102.0 * PT) && near(y0, (310.0 - 240.0 - 2.0) * PT) && near(y1, (310.0 - 240.0 + 2.0) * PT), "{x0} {x1} {y0} {y1}");
    assert_eq!(*color, [245, 140, 26]);
}

#[test]
fn a_dot_outlines_as_a_circle_and_a_stroke_stays_within_its_radius() {
    let dot = outline(&stroke::pack_stroke(&[[10.0, 10.0, 3.0]], 0));
    assert!(dot.len() > 8 && dot.iter().all(|p| ((p[0] - 10.0).hypot(p[1] - 10.0) - 3.0).abs() < 0.1));
    let bent = outline(&stroke::pack_stroke(&[[0.0, 0.0, 1.0], [10.0, 0.0, 1.0], [10.0, 10.0, 1.0]], 0));
    let d = |p: &[f32; 2]| ((p[0] - 5.0).abs().max(0.0), p[1]);
    assert!(bent.iter().all(|p| p[0] >= -1.1 && p[0] <= 11.1 && p[1] >= -1.1 && p[1] <= 11.1), "{:?}", bent.iter().map(d).collect::<Vec<_>>());
    assert!(outline(&[]).is_empty());
}

#[test]
fn file_stems_drop_path_characters() {
    assert_eq!(file_stem(" a/b:c? "), "a-b-c-");
    assert_eq!(file_stem("   "), "Page Frame");
}

#[test]
fn markdown_export_writes_tables_as_gfm() {
    let t = Table { columns: vec!["a".into(), "b".into()], align: vec![Default::default(); 2], header: vec!["H1".into(), "H2".into()], rows: vec![vec!["x".into(), "y|z".into()]] };
    let p = Page { tables: vec![t], text: format!("# Title\n{EMBED}\nafter"), ..Page::custom() };
    assert_eq!(p.markdown(0..p.text.len()), "# Title\n\n| H1 | H2 |\n| --- | --- |\n| x | y\\|z |\n\nafter");
}
