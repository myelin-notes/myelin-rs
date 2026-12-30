use myelin_core::camera::*;
use web_time::{Duration, Instant};

#[test]
fn zoom_around_keeps_anchor_fixed() {
    let mut cam = Camera::default();
    (cam.offset, cam.zoom) = ([13.0, -40.0], 0.7);
    let anchor = [300.0, 220.0];
    let world = cam.screen_to_world(anchor);
    for z in [0.2, 3.0, 99.0, 0.001] {
        cam.zoom_around(anchor, z);
        let w = cam.screen_to_world(anchor);
        assert!((w[0] - world[0]).abs() < 1e-3 && (w[1] - world[1]).abs() < 1e-3);
    }
    assert_eq!(cam.zoom, MIN_ZOOM);
}

#[test]
fn inertia_runs_then_stops() {
    let t0 = Instant::now();
    let mut cam = Camera::default();
    cam.begin_pan(t0);
    for i in 1..=5u32 {
        cam.pan_by([10.0, 0.0], t0 + Duration::from_millis(i as u64 * 8));
    }
    cam.end_pan(t0 + Duration::from_millis(45));
    assert!(cam.inertia_running());
    let mut t = t0 + Duration::from_millis(45);
    let start = cam.offset[0];
    for _ in 0..2000 {
        t += Duration::from_millis(16);
        cam.tick(t);
    }
    assert!(!cam.inertia_running() && cam.offset[0] > start);
}

#[test]
fn slow_or_stale_pan_has_no_inertia() {
    let t0 = Instant::now();
    let mut cam = Camera::default();
    cam.begin_pan(t0);
    cam.pan_by([10.0, 0.0], t0 + Duration::from_millis(8));
    cam.end_pan(t0 + Duration::from_millis(500));
    assert!(!cam.inertia_running());
}

#[test]
fn center_on_puts_the_point_mid_viewport() {
    let mut cam = Camera::default();
    cam.zoom = 2.0;
    let view = Rect {
        min: [200.0, 0.0],
        max: [800.0, 600.0],
    };
    cam.center_on([100.0, -50.0], view);
    assert_eq!(cam.screen_to_world([500.0, 300.0]), [100.0, -50.0]);
}
