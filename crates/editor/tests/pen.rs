use editor::{
    palette::CustomColor,
    pen::{Pen, StrokeBuilder},
    session::{Phase, Session, Tool},
};
use myelin_core::{
    doc::Document,
    stroke::{HIGHLIGHT, pack, unpack},
};

fn last_xy(b: StrokeBuilder) -> [f32; 2] {
    let p = unpack(*b.finish().unwrap().0.last().unwrap()).0;
    [p[0], p[1]]
}

fn draw(s: &mut Session, d: &mut Document, pressure: impl Fn(usize) -> f32) -> Vec<[u32; 2]> {
    let at = |i: usize| [10.0 + i as f32 * 4.0, 50.0 + (i as f32 * 0.7).sin() * 12.0];
    s.pointer(d, 1, Phase::Started, at(0), pressure(0), false);
    for i in 1..60 {
        s.pointer(d, 1, Phase::Moved, at(i), pressure(i), false);
    }
    s.pointer(d, 1, Phase::Ended, at(60), pressure(60), false);
    let layer = s.active_layer(d).unwrap();
    d.strokes(layer, 0).pop().unwrap()
}

#[test]
fn dashed_stroke_breaks_into_dashes() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.pen.dashed = true;
    let breaks = draw(&mut s, &mut d, |_| 0.5)
        .iter()
        .filter(|w| !unpack(**w).2)
        .count();
    assert!(breaks > 2, "{breaks} dashes");
    let solid = draw(&mut Session::default(), &mut Document::new(), |_| 0.5)
        .iter()
        .filter(|w| !unpack(**w).2)
        .count();
    assert_eq!(solid, 1);
}

#[test]
fn stroke_commits_with_pen_colour() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.pen.color = s.palette.add([10, 200, 30]).unwrap();
    let pts = draw(&mut s, &mut d, |_| 0.5);
    assert!(pts.iter().all(|w| unpack(*w).1 == s.pen.color));
    s.pen.dashed = true;
    s.pen.color = 3;
    assert!(
        draw(&mut s, &mut d, |_| 0.5)
            .iter()
            .all(|w| unpack(*w).1 == 3)
    );
}

#[test]
fn pressure_off_ignores_input_pressure() {
    let radii = |on: bool| {
        let mut s = Session::default();
        s.pen.pressure = on;
        let pts = draw(&mut s, &mut Document::new(), |i| {
            0.1 + 0.8 * (i % 7) as f32 / 7.0
        });
        pts.iter().map(|w| unpack(*w).0[2]).collect::<Vec<_>>()
    };
    let off = radii(false);
    assert!(
        off.windows(2).all(|w| (w[0] - w[1]).abs() < 1e-2),
        "{off:?}"
    );
    let on = radii(true);
    assert!(on.iter().any(|r| (r - on[0]).abs() > 0.05));
}

#[test]
fn stabilization_smooths_the_path() {
    let path = |n: u8| {
        let mut s = Session::default();
        s.pen.stabilization = n;
        draw(&mut s, &mut Document::new(), |_| 0.5)
            .iter()
            .map(|w| unpack(*w).0[1])
            .collect::<Vec<_>>()
    };
    let (raw, smooth) = (path(0), path(10));
    let span = |v: &[f32]| {
        v.iter().fold(f32::MIN, |a, b| a.max(*b)) - v.iter().fold(f32::MAX, |a, b| a.min(*b))
    };
    assert!(span(&smooth) < span(&raw));
}

#[test]
fn add_dedupes_visible_and_fills_up() {
    let mut s = Session::default();
    assert_eq!(s.palette.add([1, 2, 3]), Some(9));
    assert_eq!(s.palette.add([1, 2, 3]), Some(9));
    assert_eq!(s.palette.add([4, 5, 6]), Some(10));
    for i in 0..117 {
        assert!(s.palette.add([200, 0, i as u8]).is_some());
    }
    assert_eq!(s.palette.custom().len(), 119);
    assert_eq!(s.palette.add([9, 9, 9]), None);
}

#[test]
fn remove_hides_but_keeps_slot_allocated() {
    let mut s = Session::default();
    let a = s.palette.add([1, 2, 3]).unwrap();
    s.palette.remove(a);
    assert_eq!(
        s.palette.custom(),
        [CustomColor {
            index: a,
            rgb: [1, 2, 3],
            hidden: true
        }]
    );
    assert_eq!(s.palette.add([1, 2, 3]), Some(a + 1));
    s.reset();
    assert_eq!(s.palette.custom().len(), 2);
}

#[test]
fn streamline_smooths_but_ends_on_input() {
    let mut b = StrokeBuilder::new(Pen::default(), 0.5);
    b.point([0.0, 0.0], 0.5, 1.0, false);
    b.point([10.0, 0.0], 0.5, 1.0, false);
    let mid = b.points().last().unwrap()[0];
    assert!(mid > 0.0 && mid < 10.0);
    b.point([20.0, 0.0], 0.5, 1.0, false);
    assert_eq!(last_xy(b), [20.0, 0.0]);
}

#[test]
fn streamline_independent_of_event_rate() {
    let end_after = |n: u32| {
        let mut b = StrokeBuilder::new(Pen::default(), 0.5);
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
    let mut b = StrokeBuilder::new(Pen::default(), 0.5);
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
    let pts: Vec<_> = b.finish().unwrap().0.iter().map(|w| unpack(*w).0).collect();
    // The endpoint can make the last live point collinear, so only the rest must match.
    assert!(pts.len() >= prev.len());
    for (a, b) in pts.iter().zip(&prev[..prev.len() - 1]) {
        let b = unpack(pack(*b, 0, false)).0;
        assert!((a[0] - b[0]).abs() <= 1.0 / 16.0 && (a[1] - b[1]).abs() <= 1.0 / 16.0);
    }
}

#[test]
fn removing_the_selected_custom_colour_falls_back_to_ink() {
    let mut s = Session::default();
    let a = s.add_color([1, 2, 3]).unwrap();
    assert_eq!(s.pen.color, a);
    s.remove_color(a);
    assert_eq!(s.pen.color, 0);
    assert!(s.palette.custom()[0].hidden);
}

#[test]
fn removing_another_colour_keeps_the_selection() {
    let mut s = Session::default();
    let a = s.add_color([1, 2, 3]).unwrap();
    let b = s.add_color([4, 5, 6]).unwrap();
    s.select_color(2);
    s.remove_color(a);
    assert_eq!(s.pen.color, 2);
    s.select_color(b);
    s.remove_color(a);
    assert_eq!(s.pen.color, b);
}

#[test]
fn add_color_fails_without_changing_selection_when_full() {
    let mut s = Session::default();
    for i in 0..119 {
        s.add_color([200, 0, i as u8]).unwrap();
    }
    let sel = s.pen.color;
    assert_eq!(s.add_color([9, 9, 9]), None);
    assert_eq!(s.pen.color, sel);
}

#[test]
fn pen_size_and_stabilization_clamp_at_both_ends() {
    let mut s = Session::default();
    for (v, size) in [(0.0, 1.0), (400.0, 40.0), (12.0, 12.0)] {
        s.set_pen_size(v);
        assert_eq!(s.pen.size, size);
    }
    for (v, st) in [(-3.0, 0), (99.0, 10), (4.0, 4)] {
        s.set_stabilization(v);
        assert_eq!(s.pen.stabilization, st);
    }
}

#[test]
fn holding_a_closed_stroke_snaps_it_to_a_shape_that_follows_the_pen() {
    use myelin_core::{block::BlockKind, shape::Shape};
    use std::time::Duration;
    use web_time::Instant;
    let (mut d, mut s) = (Document::new(), Session::default());
    let pts = [
        [100.0, 100.0],
        [300.0, 100.0],
        [300.0, 250.0],
        [100.0, 250.0],
        [100.0, 103.0],
    ];
    s.pointer(&mut d, 1, Phase::Started, pts[0], 0.5, false);
    for w in pts.windows(2) {
        for k in 1..=20 {
            let t = k as f32 / 20.0;
            s.pointer(
                &mut d,
                1,
                Phase::Moved,
                [
                    w[0][0] + (w[1][0] - w[0][0]) * t,
                    w[0][1] + (w[1][1] - w[0][1]) * t,
                ],
                0.5,
                false,
            );
        }
    }
    let t0 = Instant::now();
    s.tick(&mut d, t0);
    s.tick(&mut d, t0 + Duration::from_millis(300));
    assert!(s.live_points().next().is_some(), "not held long enough");
    s.tick(&mut d, t0 + Duration::from_millis(700));
    assert!(s.live_points().next().is_none());
    let l = s.active_layer(&d).unwrap();
    let id = d.blocks(l)[0].id;
    // The pen sits at the top-left corner, so the opposite corner stays put while it drags.
    s.pointer(&mut d, 1, Phase::Moved, [60.0, 70.0], 0.5, false);
    s.pointer(&mut d, 1, Phase::Ended, [60.0, 70.0], 0.5, false);
    assert!(d.strokes(l, 0).is_empty());
    let b = &d.blocks(l)[0];
    assert_eq!(b.id, id);
    assert!(matches!(
        b.kind,
        BlockKind::Shape {
            shape: Shape::Rect,
            ..
        }
    ));
    assert!(
        (b.rect[0] - 60.0).abs() < 1.0 && (b.rect[1] - 70.0).abs() < 1.0,
        "{:?}",
        b.rect
    );
    assert!((b.rect[0] + b.rect[2] - 300.0).abs() < 6.0, "{:?}", b.rect);
}

#[test]
fn a_moving_pen_never_snaps() {
    use std::time::Duration;
    use web_time::Instant;
    let (mut d, mut s) = (Document::new(), Session::default());
    let t0 = Instant::now();
    s.pointer(&mut d, 1, Phase::Started, [0.0, 0.0], 0.5, false);
    for i in 1..40 {
        s.pointer(&mut d, 1, Phase::Moved, [i as f32 * 10.0, 0.0], 0.5, false);
        s.tick(&mut d, t0 + Duration::from_millis(i * 100));
    }
    s.pointer(&mut d, 1, Phase::Ended, [400.0, 0.0], 0.5, false);
    let l = s.active_layer(&d).unwrap();
    assert_eq!(d.strokes(l, 0).len(), 1);
    assert!(d.blocks(l).is_empty());
}

#[test]
fn highlighter_strokes_are_flagged_fixed_width_and_keep_the_flag_when_recoloured() {
    let (mut d, mut s) = (Document::new(), Session::default());
    s.set_tool(Tool::Highlighter);
    let pts = draw(&mut s, &mut d, |i| 0.1 + 0.8 * (i % 7) as f32 / 7.0);
    assert!(
        pts.iter()
            .all(|w| unpack(*w).1 & HIGHLIGHT != 0 && (unpack(*w).0[2] - 18.0).abs() < 0.1)
    );
    s.set_tool(Tool::Pen);
    draw(&mut s, &mut d, |_| 0.5);
    s.set_tool(Tool::Select);
    s.pointer(&mut d, 2, Phase::Started, [0.0, 0.0], 0.5, false);
    s.pointer(&mut d, 2, Phase::Moved, [300.0, 120.0], 0.5, false);
    s.pointer(&mut d, 2, Phase::Ended, [300.0, 120.0], 0.5, false);
    assert_eq!(s.group().len(), 2);
    s.set_ink_color(&mut d, 5);
    let l = s.active_layer(&d).unwrap();
    let mut flags: Vec<_> = (0..2)
        .map(|i| {
            d.stroke(l, i)
                .unwrap()
                .iter()
                .map(|w| unpack(*w).1)
                .collect::<Vec<_>>()
        })
        .collect();
    flags.sort();
    assert!(flags[0].iter().all(|c| *c == 5) && flags[1].iter().all(|c| *c == 5 | HIGHLIGHT));
}

#[test]
fn a_slow_curve_keeps_its_shape_when_every_step_is_tiny() {
    for (hz, zoom, speed) in [
        (1000.0, 4.0, 150.0),
        (240.0, 4.0, 40.0),
        (1000.0, 1.0, 40.0),
    ] {
        let radius = 80.0 / zoom;
        let step = speed / hz / 80.0;
        let mut b = StrokeBuilder::new(Pen::default(), 0.5);
        let mut angle = 0.0f32;
        while angle < std::f32::consts::TAU {
            b.point(
                [radius * angle.cos(), radius * angle.sin()],
                0.5,
                zoom,
                false,
            );
            angle += step;
        }
        let points: Vec<_> = b.points().copied().collect();
        // Settled points and the live tail both stay on the circle, within a screen pixel.
        for w in points.windows(2) {
            let mid = [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0];
            let off = (mid[0].hypot(mid[1]) - radius).abs() * zoom;
            assert!(off < 1.0, "{hz} Hz, zoom {zoom}: {off} px off the circle");
        }
        let reach = |axis: usize| {
            points.iter().map(|p| p[axis]).fold(f32::MIN, f32::max)
                - points.iter().map(|p| p[axis]).fold(f32::MAX, f32::min)
        };
        assert!(reach(0) > 1.95 * radius && reach(1) > 1.95 * radius);
    }
}
