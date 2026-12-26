use editor::session::{EraserMode, Phase, Session, Tool, scrub};
use myelin_core::{
    doc::Document,
    stroke::{pack_stroke, unpack},
};
use web_time::Instant;

fn line(y: f32) -> Vec<[u32; 2]> {
    pack_stroke(&[[0.0, y, 1.0], [100.0, y, 1.0]], 0)
}

fn drag(s: &mut Session, d: &mut Document, from: [f32; 2], to: [f32; 2]) {
    s.pointer(d, 1, Phase::Started, from, 0.5, false);
    s.pointer(d, 1, Phase::Moved, to, 0.5, false);
    s.pointer(d, 1, Phase::Ended, to, 0.5, false);
    s.tick(d, Instant::now());
}

#[test]
fn scrub_grows_when_fast_caps_and_decays_when_slow() {
    let mut boost = 1.0;
    for _ in 0..4 {
        boost = scrub(boost, 200.0, 20.0);
    }
    assert!(boost > 1.5 && boost < 3.0, "{boost}");
    assert_eq!(scrub(boost, 5000.0, 1.0), 3.0);
    assert_eq!(scrub(1.0, 0.5, 100.0), 1.0);
    let slow = scrub(3.0, 1.0, 250.0);
    assert!(
        (slow - (1.0 + 2.0 * (-1.0f32).exp())).abs() < 1e-5,
        "{slow}"
    );
}

#[test]
fn erases_across_visible_layers_and_skips_hidden() {
    let (mut d, mut s) = (Document::new(), Session::default());
    let (a, b, hidden) = (d.add_layer(), d.add_layer(), d.add_layer());
    d.add_stroke(a, &line(50.0));
    d.add_stroke(b, &line(52.0));
    d.add_stroke(b, &line(300.0));
    d.add_stroke(hidden, &line(50.0));
    d.set_visible(hidden, false);
    s.set_tool(Tool::Eraser);
    drag(&mut s, &mut d, [50.0, 50.0], [60.0, 50.0]);
    assert_eq!(
        (
            d.layers()[0].strokes(),
            d.layers()[1].strokes(),
            d.layers()[2].strokes()
        ),
        (0, 1, 1)
    );
}

#[test]
fn precise_cuts_a_sparse_stroke_at_the_circle() {
    let (mut d, mut s) = (Document::new(), Session::default());
    let layer = d.add_layer();
    d.add_stroke(layer, &line(50.0));
    s.set_tool(Tool::Eraser);
    s.eraser.mode = EraserMode::Precise;
    s.eraser.radius = 12.0;
    s.eraser.grow = false;
    drag(&mut s, &mut d, [50.0, 50.0], [50.0, 50.0]);
    let xs: Vec<Vec<f32>> = d
        .strokes(layer, 0)
        .iter()
        .map(|l0| l0.iter().map(|w| unpack(*w).0[0]).collect())
        .collect();
    assert_eq!(xs, [vec![0.0, 36.0], vec![64.0, 100.0]]);
    // Just clear of the stroke's edge.
    drag(&mut s, &mut d, [20.0, 64.0], [20.0, 64.0]);
    assert_eq!(d.layers()[0].strokes(), 2);
}

#[test]
fn hardware_eraser_waits_for_the_lift_and_is_not_the_previous_tool() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.set_tool(Tool::Highlighter);
    s.set_tool(Tool::Pen);
    let at = Instant::now();
    s.pen_input(
        &mut d,
        1,
        Phase::Started,
        false,
        [10.0, 10.0],
        0.5,
        false,
        at,
    );
    s.pen_input(&mut d, 1, Phase::Moved, true, [20.0, 10.0], 0.5, false, at);
    assert_eq!(s.tool, Tool::Pen);
    s.pen_input(&mut d, 1, Phase::Ended, true, [30.0, 10.0], 0.5, false, at);
    assert_eq!((s.tool, s.selected_tool()), (Tool::Eraser, Tool::Pen));
    s.pen_input(
        &mut d,
        2,
        Phase::Started,
        false,
        [10.0, 10.0],
        0.5,
        false,
        at,
    );
    assert_eq!(s.tool, Tool::Pen);
    s.pen_input(&mut d, 2, Phase::Ended, false, [10.0, 10.0], 0.5, false, at);
    s.switch_previous();
    assert_eq!(s.selected_tool(), Tool::Highlighter);
}

#[test]
fn a_dash_gap_of_page_and_pdf_ink_erases_like_one_of_free_ink() {
    use myelin_core::{
        block::{BlockKind, Page},
        node::{Kind, NodeData},
        stroke,
    };
    let style = stroke::Style {
        width: 4.,
        pressure: false,
        dashed: true,
        streamline_px: 0.,
        zoom: 1.,
        scale: 1.,
        map: None,
        pipeline: stroke::PIPELINE,
    };
    let dashed = |y: f32| {
        let line = stroke::Geometry::Packed(pack_stroke(&[[0., y, 20.], [190., y, 20.]], 1));
        stroke::encode_record(Some(style), &line, &[])
    };
    for mode in [EraserMode::Stroke, EraserMode::Precise] {
        let mut d = Document::new();
        let layer = d.add_layer();
        let kind = BlockKind::Page(Page::custom());
        let page = d.add_block(layer, [0., 0., 400., 100.], kind).unwrap();
        d.insert_node(page, 0, NodeData::plain(Kind::Para, "text"))
            .unwrap();
        d.add_anchored_stroke_geometry(page, &dashed(50.), 0, [0., 0.])
            .unwrap();
        let kind = BlockKind::Pdf {
            blob: d.blobs.insert(b"dashes".as_slice().into()),
            pages: vec![[200., 200.]],
        };
        let pdf = d.add_block(layer, [0., 200., 200., 200.], kind).unwrap();
        let sheet = d.pdf_pages(pdf).unwrap()[0].id;
        d.add_pdf_ink(pdf, sheet, layer, &dashed(250.)).unwrap();
        let drawn = |d: &Document| {
            let page_ink = match &d.find_block(page).unwrap().1.kind {
                BlockKind::Page(p) => p.ink.iter().map(|i| i.points.clone()).collect(),
                _ => Vec::new(),
            };
            let pdf_ink: Vec<_> = d.pdf_ink().into_iter().map(|i| i.points.clone()).collect();
            (page_ink, pdf_ink)
        };
        let before: (Vec<_>, Vec<_>) = drawn(&d);
        // x = 22 falls between the first two dashes.
        for points in before.0.iter().chain(&before.1) {
            let y = unpack(points[0]).0[1];
            assert!(!stroke::hits(points, [22., y], 1.));
        }
        let mut s = Session::default();
        s.set_tool(Tool::Eraser);
        s.eraser.mode = mode;
        s.eraser.radius = 3.;
        s.eraser.grow = false;
        drag(&mut s, &mut d, [22., 50.], [22., 50.]);
        drag(&mut s, &mut d, [22., 250.], [22., 250.]);
        let after = drawn(&d);
        let left = if mode == EraserMode::Stroke { 0 } else { 2 };
        assert_eq!((after.0.len(), after.1.len()), (left, left), "{mode:?}");
    }
}
