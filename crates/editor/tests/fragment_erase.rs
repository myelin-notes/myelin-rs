use editor::session::{EraserMode, Phase, Session, Tool};
use myelin_core::{
    doc::Document,
    stroke::{pack_stroke, unpack},
};
use web_time::Instant;

#[test]
fn precise_erase_cuts_translated_ink_twice_and_keeps_the_first_identity() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let hidden = doc.add_layer();
    doc.set_visible(hidden, false);
    let original = pack_stroke(&[[0., 0., 1.], [150., 0., 1.]], 1);
    doc.add_stroke(layer, &original);
    doc.add_stroke(layer, &original);
    doc.add_stroke(hidden, &original);
    doc.translate_strokes(layer, &[0], [10., 30.]);
    doc.translate_strokes(hidden, &[0], [10., 30.]);
    doc.recolor_strokes(layer, &[0], 4);
    let first = doc.stroke_id(layer, 0).unwrap();
    let neighbor = doc.stroke_id(layer, 1).unwrap();

    let mut session = Session::default();
    session.set_tool(Tool::Eraser);
    session.eraser.mode = EraserMode::Precise;
    session.eraser.grow = false;
    session.eraser.radius = 8.;
    session.camera.zoom = 2.;
    for (phase, x) in [
        (Phase::Started, 100.),
        (Phase::Moved, 240.),
        (Phase::Ended, 240.),
    ] {
        session.pointer(&mut doc, 1, phase, [x, 60.], 0.5, false);
    }
    session.tick(&mut doc, Instant::now());

    let ids = [0, 1, 2, 3].map(|i| doc.stroke_id(layer, i).unwrap());
    assert_eq!(ids[0], first);
    assert_eq!(ids[3], neighbor);
    assert_eq!(std::collections::HashSet::from(ids).len(), 4);
    for d in [&doc, &Document::load(&doc.encode()).unwrap()] {
        assert_eq!(d.strokes(hidden, 0).len(), 1);
        assert_eq!(d.strokes(layer, 0).len(), 4);
        assert_eq!([0, 1, 2, 3].map(|i| d.stroke_id(layer, i).unwrap()), ids);
        assert_eq!(d.stroke(layer, 3).unwrap(), original);
        for (index, (start, end)) in [(10., 44.), (56., 114.), (126., 160.)]
            .into_iter()
            .enumerate()
        {
            let points = d.stroke(layer, index as u32).unwrap();
            assert_eq!(unpack(points[0]).0, [start, 30., 1.]);
            assert_eq!(unpack(*points.last().unwrap()).0, [end, 30., 1.]);
            assert!(points.iter().all(|&point| unpack(point).1 == 4));
        }
    }
    doc.translate_strokes(layer, &[1], [0., 4.]);
    assert_eq!(
        [0, 1, 2].map(|i| unpack(doc.stroke(layer, i).unwrap()[0]).0[1]),
        [30., 34., 30.]
    );
}

#[test]
fn eraser_uses_full_precision_stroke_geometry() {
    use myelin_core::stroke::{Geometry, from_pen_points};
    for (mode, remainder) in [(EraserMode::Stroke, 0), (EraserMode::Precise, 2)] {
        let mut doc = Document::new();
        let layer = doc.add_layer();
        let geometry = from_pen_points(
            &[[150_000.5, 0.25, 100.25], [150_500.5, 0.25, 100.25]],
            3,
            None,
        )
        .unwrap();
        doc.add_stroke_geometry(layer, &geometry).unwrap();
        let mut session = Session::default();
        session.set_tool(Tool::Eraser);
        session.eraser.mode = mode;
        session.eraser.grow = false;
        session.eraser.radius = 8.;
        let point = [150_250.5, 90.];
        for phase in [Phase::Started, Phase::Ended] {
            session.pointer(&mut doc, 1, phase, point, 0.5, false);
        }
        session.tick(&mut doc, Instant::now());
        assert_eq!(doc.layers()[0].strokes(), remainder);
        for index in 0..remainder {
            let fragment = doc.display_stroke(layer, index).unwrap();
            assert!(matches!(fragment, Geometry::Wide(_)));
            assert!(!fragment.hits(point, 8.));
        }
    }
}
