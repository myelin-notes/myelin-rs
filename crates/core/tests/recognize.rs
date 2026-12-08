use myelin_core::{recognize::recognize, shape::Shape};
use std::f32::consts::TAU;

// Deterministic wobble standing in for a shaky hand.
fn jitter(i: usize, amp: f32) -> f32 {
    ((i as f32 * 12.9898).sin() * 43758.547).fract() * amp
}

fn trace(corners: &[[f32; 2]], per_edge: usize, closed: bool) -> Vec<[f32; 2]> {
    let n = corners.len();
    let edges = if closed { n } else { n - 1 };
    let mut out = Vec::new();
    for e in 0..edges {
        let (a, b) = (corners[e], corners[(e + 1) % n]);
        for k in 0..per_edge {
            let t = k as f32 / per_edge as f32;
            let i = out.len();
            out.push([a[0] + (b[0] - a[0]) * t + jitter(i, 1.5), a[1] + (b[1] - a[1]) * t + jitter(i + 7, 1.5)]);
        }
    }
    out.push(if closed { out[0] } else { corners[n - 1] });
    out
}

#[test]
fn wobbly_line_snaps_and_near_horizontal_flattens() {
    let (shape, rect) = recognize(&trace(&[[0.0, 100.0], [200.0, 108.0]], 40, false)).unwrap();
    let Shape::Line([a, b]) = shape else { panic!("{shape:?}") };
    assert_eq!(a[1], b[1], "within 5 degrees is flattened");
    assert!(rect[2] > 180.0);
    let (diag, _) = recognize(&trace(&[[0.0, 0.0], [150.0, 150.0]], 40, false)).unwrap();
    let Shape::Line([a, b]) = diag else { panic!("{diag:?}") };
    assert_ne!(a[1], b[1]);
}

#[test]
fn closed_strokes_become_ellipse_rect_or_triangle() {
    let circle: Vec<_> = (0..=80)
        .map(|i| {
            let a = i as f32 / 80.0 * TAU;
            [200.0 + 80.0 * a.cos() + jitter(i, 1.5), 200.0 + 80.0 * a.sin() + jitter(i + 3, 1.5)]
        })
        .collect();
    assert_eq!(recognize(&circle).unwrap().0, Shape::Ellipse);
    let square = trace(&[[0.0, 0.0], [120.0, 0.0], [120.0, 90.0], [0.0, 90.0]], 20, true);
    let (shape, rect) = recognize(&square).unwrap();
    assert_eq!(shape, Shape::Rect);
    assert!((rect[2] - 120.0).abs() < 5.0 && (rect[3] - 90.0).abs() < 5.0);
    let tri = trace(&[[0.0, 100.0], [60.0, 0.0], [120.0, 100.0]], 25, true);
    assert!(matches!(recognize(&tri).unwrap().0, Shape::Triangle(_)));
}

#[test]
fn scribbles_and_tiny_strokes_are_left_alone() {
    let zigzag = trace(&[[0.0, 0.0], [40.0, 50.0], [80.0, 0.0], [120.0, 50.0], [160.0, 0.0]], 12, false);
    assert!(recognize(&zigzag).is_none());
    let arc: Vec<_> = (0..=30)
        .map(|i| {
            let a = i as f32 / 30.0 * 2.0;
            [100.0 * a.cos(), 100.0 * a.sin()]
        })
        .collect();
    assert!(recognize(&arc).is_none());
    assert!(recognize(&trace(&[[0.0, 0.0], [10.0, 0.0]], 20, false)).is_none(), "under the minimum line span");
    assert!(recognize(&[[0.0, 0.0]; 20]).is_none());
}
