use myelin_core::{
    doc::{Document, Target},
    element::ElementKind,
    stroke::{Builder, bounds, simplify, unpack},
};

fn line(x: f32, y: f32, color: u8) -> Vec<[u32; 2]> {
    let mut pts: Vec<_> = (0..20).map(|i| [x + i as f32 * 5.0, y, 2.0]).collect();
    simplify(&mut pts, color)
}

fn stroke_at(layer: myelin_core::doc::LayerId, index: u32) -> Option<Target> {
    Some(Target::Stroke { layer, index })
}

#[test]
fn hit_picks_topmost_stroke_within_tolerance_and_skips_hidden() {
    let mut d = Document::new();
    let (lo, hi) = (d.add_layer(), d.add_layer());
    d.add_stroke(lo, &line(0.0, 0.0, 1));
    d.add_stroke(lo, &line(0.0, 0.0, 2));
    d.add_stroke(hi, &line(0.0, 100.0, 3));
    let hit = |d: &Document, p| d.hit(p, 6.0, true, |_| true);

    assert_eq!(hit(&d, [50.0, 1.0]), stroke_at(lo, 1));
    assert_eq!(hit(&d, [50.0, 100.0]), stroke_at(hi, 0));
    // Radius 2 plus 6 of tolerance.
    assert_eq!(hit(&d, [50.0, 7.9]), stroke_at(lo, 1));
    assert_eq!(hit(&d, [50.0, 8.5]), None);

    d.set_visible(hi, false);
    assert_eq!(hit(&d, [50.0, 100.0]), None);
}

#[test]
fn stroke_beats_element_below_it_in_the_same_layer() {
    let mut d = Document::new();
    let l = d.add_layer();
    let el = d.add_element(l, [0.0, -20.0, 200.0, 40.0], ElementKind::Latex { src: "x".into(), color: 0 }).unwrap();
    d.add_stroke(l, &line(0.0, 0.0, 1));
    assert_eq!(d.hit([50.0, 0.0], 6.0, true, |_| true), stroke_at(l, 0));
    assert_eq!(d.hit([50.0, 15.0], 6.0, true, |_| true), Some(Target::Element(el)));
}

#[test]
fn move_stroke_readds_translated_points_on_top_and_logs_removal() {
    let mut d = Document::new();
    let l = d.add_layer();
    let (first, second) = (line(0.0, 0.0, 4), line(0.0, 50.0, 5));
    d.add_stroke(l, &first);
    d.add_stroke(l, &second);

    assert_eq!(d.move_stroke(l, 0, [20.0, 30.0]), Some(1));
    assert_eq!(d.move_stroke(l, 9, [1.0, 1.0]), None);
    let layer = &d.layers()[0];
    assert_eq!(layer.removed(), [0]);
    assert_eq!(layer.strokes(), 2);
    assert_eq!(d.stroke(l, 0), Some(second));
    let moved = d.stroke(l, 1).unwrap();
    for (a, b) in first.iter().zip(&moved) {
        let ((pa, ca, ka), (pb, cb, kb)) = (unpack(*a), unpack(*b));
        assert_eq!((pb[0] - pa[0], pb[1] - pa[1], pb[2], cb, kb), (20.0, 30.0, pa[2], ca, ka));
    }
}

#[test]
fn remove_stroke_target_keeps_bounds_in_sync() {
    let mut d = Document::new();
    let l = d.add_layer();
    for i in 0..3 {
        d.add_stroke(l, &line(0.0, i as f32 * 100.0, 1));
    }
    let b = d.layers()[0].stroke_bounds().to_vec();
    d.remove(&Target::Stroke { layer: l, index: 1 });
    let layer = &d.layers()[0];
    assert_eq!((layer.strokes(), layer.removed()), (2, &[1][..]));
    assert_eq!(layer.stroke_bounds(), [b[0], b[2]]);
    assert_eq!(d.strokes(l, 0).len(), 2);
    assert_eq!(d.stroke(l, 1).map(|s| bounds(&s)), Some(b[2]));
}

#[test]
fn streamline_smooths_but_ends_on_input() {
    let mut b = Builder::new(0.5);
    b.point([0.0, 0.0], 0.5, 1.0, false);
    b.point([10.0, 0.0], 0.5, 1.0, false);
    let mid = b.points().last().unwrap()[0];
    assert!(mid > 0.0 && mid < 10.0);
    b.point([20.0, 0.0], 0.5, 1.0, false);
    assert_eq!(b.finish().last().unwrap()[..2], [20.0, 0.0]);
}

#[test]
fn streamline_independent_of_event_rate() {
    let end_after = |n: u32| {
        let mut b = Builder::new(0.5);
        b.point([0.0, 0.0], 0.5, 1.0, false);
        for i in 1..=n {
            let f = i as f32 / n as f32;
            b.point([20.0 * f, 5.0 * f], 0.5, 1.0, false);
        }
        b.points().last().unwrap()[0]
    };
    let (slow, fast) = (end_after(20), end_after(1000));
    assert!(slow < 19.0 && (slow - fast).abs() < 0.6, "{slow} vs {fast}");
}

#[test]
fn live_settled_prefix_is_stable_and_matches_commit() {
    let mut b = Builder::new(0.5);
    b.point([0.0, 0.0], 0.5, 1.0, false);
    let mut prev: Vec<[f32; 3]> = Vec::new();
    for i in 1..400 {
        let x = i as f32 * 2.0;
        let y = 100.0 + 40.0 * (x / 30.0).sin() + ((i * 7919) % 13) as f32 * 0.2;
        b.point([x, y], 0.5, 1.0, false);
        let cur: Vec<_> = b.points().copied().collect();
        let stable = prev.len().saturating_sub(70).min(cur.len());
        assert_eq!(cur[..stable], prev[..stable]);
        prev = cur;
    }
    assert!(prev.len() > 70, "points should have settled");
    // A predicted point never changes the committed stroke.
    b.point([800.0, 100.0], 0.5, 1.0, true);
    b.point([800.0, 100.0], 0.5, 1.0, false);
    let pts = b.finish();
    // The endpoint can make the last live point collinear, so only the rest must match.
    assert!(pts.len() >= prev.len());
    for (a, b) in pts.iter().zip(&prev[..prev.len() - 1]) {
        assert!((a[0] - b[0]).abs() <= 1.0 / 16.0 && (a[1] - b[1]).abs() <= 1.0 / 16.0);
    }
}
