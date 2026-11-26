use myelin_core::{
    canvas::{Canvas, Phase},
    stroke::unpack,
};
use web_time::Instant;

#[test]
fn pen_stroke_commits_in_world_space() {
    let mut c = Canvas::new();
    (c.camera.zoom, c.camera.offset) = (2.0, [10.0, 20.0]);
    c.pen(1, Phase::Started, [100.0, 50.0], 0.5, false);
    for pos in [[120.0, 80.0], [160.0, 60.0], [200.0, 120.0]] {
        c.pen(1, Phase::Moved, pos, 0.5, false);
    }
    c.pen(2, Phase::Started, [900.0, 900.0], 0.5, false);
    c.pen(2, Phase::Moved, [950.0, 900.0], 0.5, false);
    c.pen(1, Phase::Ended, [220.0, 100.0], 0.5, false);

    let id = c.active_layer().unwrap();
    assert_eq!(c.doc.layers().len(), 1);
    let strokes = c.doc.strokes(&id, 0);
    assert_eq!(strokes.len(), 1);
    let pts: Vec<_> = strokes[0].iter().map(|w| unpack(*w)).collect();
    assert!(pts.len() >= 3);
    assert_eq!(pts[0].0[..2], [100.0 / 2.0 - 10.0, 50.0 / 2.0 - 20.0]);
    let last = pts.last().unwrap().0;
    assert_eq!(last[..2], [220.0 / 2.0 - 10.0, 100.0 / 2.0 - 20.0]);
    assert!(pts.iter().enumerate().all(|(i, p)| p.2 == (i > 0)));

    c.pen(3, Phase::Started, [0.0, 0.0], 0.5, false);
    c.pen(3, Phase::Moved, [10.0, 10.0], 0.5, false);
    c.pen(3, Phase::Cancelled, [10.0, 10.0], 0.5, false);
    assert_eq!(c.doc.strokes(&id, 0).len(), 1);
}

#[test]
fn palm_rejection_then_pinch_zooms() {
    let mut c = Canvas::new();
    let now = Instant::now();
    c.pen(1, Phase::Started, [10.0, 10.0], 0.5, false);
    c.touch(1, Phase::Started, [100.0, 100.0], now);
    c.touch(2, Phase::Started, [200.0, 100.0], now);
    c.touch(1, Phase::Moved, [50.0, 100.0], now);
    c.touch(2, Phase::Moved, [250.0, 100.0], now);
    assert_eq!((c.camera.zoom, c.camera.offset), (1.0, [0.0; 2]));
    c.pen(1, Phase::Ended, [20.0, 20.0], 0.5, false);
    c.touch(1, Phase::Ended, [50.0, 100.0], now);
    c.touch(2, Phase::Ended, [250.0, 100.0], now);

    c.touch(1, Phase::Started, [100.0, 100.0], now);
    c.touch(2, Phase::Started, [200.0, 100.0], now);
    c.touch(1, Phase::Moved, [50.0, 100.0], now);
    c.touch(2, Phase::Moved, [250.0, 100.0], now);
    assert!(c.camera.zoom > 1.5);
}

#[test]
fn removing_active_layer_falls_back_to_top() {
    let mut c = Canvas::new();
    let (a, b) = (c.doc.add_layer(), c.doc.add_layer());
    c.set_active_layer(&a);
    assert_eq!(c.active_layer(), Some(a.clone()));
    c.doc.remove_layer(&a);
    assert_eq!(c.active_layer(), Some(b.clone()));
    c.pen(1, Phase::Started, [0.0, 0.0], 0.5, false);
    c.pen(1, Phase::Ended, [30.0, 30.0], 0.5, false);
    assert_eq!(c.doc.strokes(&b, 0).len(), 1);
}

#[test]
fn streamline_smooths_but_ends_on_input() {
    let mut c = Canvas::new();
    c.pen(1, Phase::Started, [0.0, 0.0], 0.5, false);
    c.pen(1, Phase::Moved, [10.0, 0.0], 0.5, false);
    let mid = c.live_points().last().unwrap()[0];
    assert!(mid > 0.0 && mid < 10.0);
    c.pen(1, Phase::Ended, [20.0, 0.0], 0.5, false);
    let id = c.active_layer().unwrap();
    let last = unpack(*c.doc.strokes(&id, 0)[0].last().unwrap()).0;
    assert_eq!(last[..2], [20.0, 0.0]);
}

#[test]
fn streamline_independent_of_event_rate() {
    let end_after = |n: u32| {
        let mut c = Canvas::new();
        c.pen(1, Phase::Started, [0.0, 0.0], 0.5, false);
        for i in 1..=n {
            let f = i as f32 / n as f32;
            c.pen(1, Phase::Moved, [20.0 * f, 5.0 * f], 0.5, false);
        }
        c.live_points().last().unwrap()[0]
    };
    let (slow, fast) = (end_after(20), end_after(1000));
    assert!(slow < 19.0 && (slow - fast).abs() < 0.6, "{slow} vs {fast}");
}

#[test]
fn live_settled_prefix_is_stable_and_matches_commit() {
    let mut c = Canvas::new();
    c.pen(1, Phase::Started, [0.0, 0.0], 0.5, false);
    let mut prev: Vec<[f32; 3]> = Vec::new();
    for i in 1..400 {
        let x = i as f32 * 2.0;
        let y = 100.0 + 40.0 * (x / 30.0).sin() + ((i * 7919) % 13) as f32 * 0.2;
        c.pen(1, Phase::Moved, [x, y], 0.5, false);
        let cur: Vec<_> = c.live_points().copied().collect();
        let stable = prev.len().saturating_sub(70).min(cur.len());
        assert_eq!(cur[..stable], prev[..stable]);
        prev = cur;
    }
    assert!(prev.len() > 70, "points should have settled");
    c.pen(1, Phase::Ended, [800.0, 100.0], 0.5, true);
    let id = c.active_layer().unwrap();
    let pts: Vec<_> = c.doc.strokes(&id, 0)[0].iter().map(|w| unpack(*w).0).collect();
    // The endpoint can make the last live point collinear, so only the rest must match.
    assert!(pts.len() >= prev.len());
    for (a, b) in pts.iter().zip(&prev[..prev.len() - 1]) {
        assert!((a[0] - b[0]).abs() <= 1.0 / 16.0 && (a[1] - b[1]).abs() <= 1.0 / 16.0);
    }
}
