use ui::controls::slider_value;

#[test]
fn snaps_clamps_and_survives_degenerate_tracks() {
    assert_eq!(slider_value(150., 100., 200., 0., 10., 1.), 2.5_f32.round());
    assert_eq!(slider_value(0., 100., 200., 2., 10., 2.), 2.);
    assert_eq!(slider_value(900., 100., 200., 2., 10., 3.), 10.);
    assert_eq!(slider_value(150., 100., 200., 1., 2., 0.), 1.25);
    assert_eq!(slider_value(150., 100., 0., 3., 9., 1.), 3.);
}
