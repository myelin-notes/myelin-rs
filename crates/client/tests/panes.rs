use client::panes::{Axis, Drop, MIN, PaneId, Panes, Rect, drop_at};

const WHOLE: Rect = Rect {
    min: [0., 0.],
    max: [1001., 601.],
};

/// Left | (top right over bottom right).
fn three() -> (Panes, [PaneId; 3]) {
    let mut panes = Panes::default();
    let a = panes.ids()[0];
    let b = panes.split(a, Axis::Row, false).unwrap();
    let c = panes.split(b, Axis::Column, false).unwrap();
    (panes, [a, b, c])
}

fn rect(min: [f32; 2], max: [f32; 2]) -> Rect {
    Rect { min, max }
}

#[test]
fn a_split_places_the_new_pane_and_removing_one_gives_its_sibling_the_room() {
    let (mut panes, [a, b, c]) = three();
    assert_eq!(panes.ids(), [a, b, c]);
    let d = panes.split(a, Axis::Row, true).unwrap();
    assert_eq!(panes.ids(), [d, a, b, c]);
    assert!(panes.remove(d));
    assert!(panes.remove(b));
    assert_eq!(panes.ids(), [a, c]);
    assert_eq!(
        panes.frame(WHOLE, 1.).panes,
        [
            (a, rect([0., 0.], [500., 601.])),
            (c, rect([501., 0.], [1001., 601.]))
        ]
    );
    assert!(panes.remove(a));
    assert!(!panes.remove(c), "the last one stays");
    assert_eq!(panes.ids(), [c]);
    assert!(panes.split(a, Axis::Row, false).is_none(), "gone");
    assert!(
        panes
            .split(c, Axis::Row, false)
            .is_some_and(|e| e != b && e != d)
    );
}

#[test]
fn nested_splits_meet_at_their_dividers_and_know_their_corners() {
    let (panes, [a, b, c]) = three();
    let frame = panes.frame(WHOLE, 1.);
    assert_eq!(
        frame.panes,
        [
            (a, rect([0., 0.], [500., 601.])),
            (b, rect([501., 0.], [1001., 300.])),
            (c, rect([501., 301.], [1001., 601.])),
        ]
    );
    let lines: Vec<_> = frame.dividers.iter().map(|d| (d.axis, d.line)).collect();
    assert_eq!(
        lines,
        [
            (Axis::Row, rect([500., 0.], [501., 601.])),
            (Axis::Column, rect([501., 300.], [1001., 301.])),
        ]
    );
    assert_eq!((panes.top_left(), panes.top_right()), (a, b));

    let mut stacked = Panes::default();
    let top = stacked.ids()[0];
    let bottom = stacked.split(top, Axis::Column, false).unwrap();
    assert_eq!((stacked.top_left(), stacked.top_right()), (top, top));
    let right = stacked.split(top, Axis::Row, false).unwrap();
    assert_eq!((stacked.top_left(), stacked.top_right()), (top, right));
    assert_ne!(bottom, right);
}

#[test]
fn edges_land_on_device_pixels() {
    let (panes, _) = three();
    for scale in [1., 1.25, 1.5, 2.] {
        let frame = panes.frame(rect([233.3, 0.], [1000.7, 599.9]), scale);
        let rects = frame.panes.iter().map(|p| p.1);
        for r in rects.chain(frame.dividers.iter().map(|d| d.line)) {
            for v in r.min.into_iter().chain(r.max) {
                let device = v * scale;
                assert!((device - device.round()).abs() < 0.001, "{v} at {scale}");
            }
        }
        let (a, line) = (frame.panes[0].1, frame.dividers[0].line);
        assert_eq!(
            (a.max[0], line.max[0]),
            (line.min[0], frame.panes[1].1.min[0])
        );
    }
}

#[test]
fn a_split_keeps_each_side_usable() {
    let (mut panes, [a, ..]) = three();
    let split = panes.frame(WHOLE, 1.).dividers[0].split;
    let width = |p: &Panes| p.frame(WHOLE, 1.).panes[0].1.size()[0];
    assert!(panes.resize(split, 0.));
    assert_eq!(width(&panes), (1000. * MIN).round());
    assert!(panes.resize(split, 2.));
    assert_eq!(width(&panes), (1000. * (1. - MIN)).round());
    assert!(!panes.resize(split, f32::NAN) && !panes.resize(split, 1.));
    panes.remove(a);
    assert!(!panes.resize(split, 0.5), "its split went with it");
}

#[test]
fn a_drop_splits_toward_the_nearest_close_edge() {
    let r = rect([100., 0.], [500., 200.]);
    let edge = |axis, before| Drop::Edge { axis, before };
    // The zone is 0.38 of the shorter side: 76.
    for (at, want) in [
        ([175., 100.], edge(Axis::Row, true)),
        ([177., 100.], Drop::Center),
        ([425., 100.], edge(Axis::Row, false)),
        ([300., 75.], edge(Axis::Column, true)),
        ([300., 125.], edge(Axis::Column, false)),
        ([300., 100.], Drop::Center),
        ([110., 5.], edge(Axis::Column, true)),
    ] {
        assert_eq!(drop_at(r, at), want, "{at:?}");
    }
}
