use myelin_core::stroke::*;

#[test]
fn pack_round_trip() {
    for (p, color, cont) in [
        ([0.0, 0.0, 0.0], 0, false),
        ([-12.5, 100.0625, 3.75], 7, true),
        ([-131072.0, 131072.0 - 1.0 / 16.0, 63.9375], 255, true),
    ] {
        assert_eq!(unpack(pack(p, color, cont)), (p, color, cont));
    }
    // Clamped: out-of-range position and radius.
    let (p, ..) = unpack(pack([1e9, -1e9, 500.0], 1, false));
    assert_eq!(p, [131072.0 - 1.0 / 16.0, -131072.0, 63.9375]);
    assert_eq!(pack([0.0; 3], 0, false), [0, 0]);
    // Quantised to 1/16.
    assert_eq!(unpack(pack([0.03, -0.03, 0.0], 0, false)).0, [0.0, -0.0, 0.0]);
    assert_eq!(unpack(pack([0.04, -0.04, 0.0], 0, false)).0, [0.0625, -0.0625, 0.0]);
}

#[test]
fn rdp_keeps_endpoints_and_tolerance() {
    let (mut out, mut st) = (Vec::new(), Vec::new());
    let line: Vec<P3> = (0..50).map(|i| [i as f32, 0.0, 1.0]).collect();
    rdp(&line, 0.1, &mut out, &mut st);
    assert_eq!(out, vec![line[0], line[49]]);

    // A bump of 1 unit survives tol 0.5 but not tol 2.
    let mut bump = line.clone();
    bump[25][1] = 1.0;
    rdp(&bump, 0.5, &mut out, &mut st);
    assert!(out.len() > 2 && out.contains(&bump[25]));
    rdp(&bump, 2.0, &mut out, &mut st);
    assert_eq!(out.len(), 2);

    // Radius alone counts as deviation.
    let mut thick = line.clone();
    thick[25][2] = 5.0;
    rdp(&thick, 2.0, &mut out, &mut st);
    assert!(out.len() > 2 && out.contains(&thick[25]));
    rdp(&[[1.0, 1.0, 1.0]], 1.0, &mut out, &mut st);
    assert_eq!(out.len(), 1);
}

#[test]
fn dedupe_drops_close_samples_keeps_end() {
    let mut v: Vec<P3> = vec![[0.0, 0.0, 1.0], [0.01, 0.0, 1.0], [0.02, 0.0, 1.0], [5.0, 0.0, 1.0], [5.01, 0.0, 2.0]];
    dedupe(&mut v);
    assert_eq!(v, vec![[0.0, 0.0, 1.0], [5.01, 0.0, 2.0]]);
}
