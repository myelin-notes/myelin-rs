use ui::scrollbar::{MIN_THUMB, scroll_for, thumb};

#[test]
fn thumb_spans_the_track_in_proportion_and_never_collapses() {
    assert_eq!(thumb(100., 100., 0., 0.), None);
    assert_eq!(thumb(100., 100., 100., 0.), Some((0., 50.)));
    assert_eq!(thumb(100., 100., 100., 100.), Some((50., 50.)));
    assert_eq!(thumb(100., 100., 100_000., 5.).unwrap().1, MIN_THUMB);
    assert_eq!(thumb(10., 10., 1000., 0.).unwrap().1, 10.);
}

#[test]
fn dragging_maps_thumb_travel_back_to_scroll_and_clamps() {
    let (track, viewport, max) = (100., 100., 300.);
    let (_, len) = thumb(track, viewport, max, 0.).unwrap();
    for s in [0., 120., 300.] {
        let (top, _) = thumb(track, viewport, max, s).unwrap();
        assert!((scroll_for(top, track, len, max) - s).abs() < 1e-3);
    }
    assert_eq!(scroll_for(-20., track, len, max), 0.);
    assert_eq!(scroll_for(500., track, len, max), max);
}
