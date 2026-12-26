use myelin_core::{
    doc::Document,
    stroke::{self, Geometry},
};

#[test]
fn full_precision_outliers_keep_coverage_and_cut_a_long_segment() {
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let geometry = stroke::from_pen_points(
        &[[150_000.5, 0.25, 100.25], [450_000.5, 0.25, 100.25]],
        6,
        None,
    )
    .unwrap();
    assert!(matches!(geometry, Geometry::Wide(_)));
    let id = doc.add_stroke_geometry(layer, &geometry).unwrap();
    let mut doc = Document::load(&doc.encode()).unwrap();
    assert_eq!(doc.stroke_id(layer, 0), Some(id));
    assert_eq!(doc.display_stroke(layer, 0).unwrap(), geometry);
    assert_eq!(
        doc.layers()[0].stroke_bounds()[0],
        [149_900.25, -100., 450_100.75, 100.5]
    );
    assert!(geometry.hits([200_000.5, 90.], 0.));
    assert!(!geometry.hits([200_000.5, 101.], 0.));
    let circle = ([300_000.5, 90.], 6.);
    doc.cut_strokes(layer, &[circle]);
    assert_eq!(doc.layers()[0].strokes(), 2);
    let doc = Document::load(&doc.encode()).unwrap();
    assert_eq!(doc.stroke_id(layer, 0), Some(id));
    for index in 0..2 {
        let fragment = doc.display_stroke(layer, index).unwrap();
        assert!(matches!(fragment, Geometry::Wide(_)));
        assert!(!fragment.hits(circle.0, circle.1));
        assert!(fragment.samples().count() <= 3);
        assert!(fragment.samples().all(|sample| sample.point[2] == 100.25));
    }
}
