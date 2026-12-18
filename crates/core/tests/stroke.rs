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
    let (p, ..) = unpack(pack([1e9, -1e9, 500.0], 1, false));
    assert_eq!(p, [131072.0 - 1.0 / 16.0, -131072.0, 63.9375]);
    assert_eq!(pack([0.0; 3], 0, false), [0, 0]);
    assert_eq!(
        unpack(pack([0.03, -0.03, 0.0], 0, false)).0,
        [0.0, -0.0, 0.0]
    );
    assert_eq!(
        unpack(pack([0.04, -0.04, 0.0], 0, false)).0,
        [0.0625, -0.0625, 0.0]
    );
}

#[test]
fn rdp_keeps_endpoints_and_tolerance() {
    let (mut out, mut st) = (Vec::new(), Vec::new());
    let line: Vec<P3> = (0..50).map(|i| [i as f32, 0.0, 1.0]).collect();
    rdp(&line, 0.1, &mut out, &mut st);
    assert_eq!(out, vec![line[0], line[49]]);

    let mut bump = line.clone();
    bump[25][1] = 1.0;
    rdp(&bump, 0.5, &mut out, &mut st);
    assert!(out.len() > 2 && out.contains(&bump[25]));
    rdp(&bump, 2.0, &mut out, &mut st);
    assert_eq!(out.len(), 2);

    let mut thick = line.clone();
    thick[25][2] = 5.0;
    rdp(&thick, 2.0, &mut out, &mut st);
    assert!(out.len() > 2 && out.contains(&thick[25]));
    rdp(&[[1.0, 1.0, 1.0]], 1.0, &mut out, &mut st);
    assert_eq!(out.len(), 1);
}

#[test]
fn dedupe_drops_close_samples_keeps_end() {
    let mut v: Vec<P3> = vec![
        [0.0, 0.0, 1.0],
        [0.01, 0.0, 1.0],
        [0.02, 0.0, 1.0],
        [5.0, 0.0, 1.0],
        [5.01, 0.0, 2.0],
    ];
    dedupe(&mut v);
    assert_eq!(v, vec![[0.0, 0.0, 1.0], [5.01, 0.0, 2.0]]);
}

#[test]
fn dash_splits_by_arclength_with_cont_flags() {
    let d = dash(&[[0.0, 0.0, 1.0], [10.0, 0.0, 3.0]], 2.0, 3.0);
    // Dashes cover [0,2] and [5,7]; the trailing gap adds nothing.
    let xs: Vec<_> = d.iter().map(|(p, c)| (p[0], *c)).collect();
    assert_eq!(xs, [(0.0, false), (2.0, true), (5.0, false), (7.0, true)]);
    assert!((d[1].0[2] - 1.4).abs() < 1e-5 && (d[2].0[2] - 2.0).abs() < 1e-5);
}

#[test]
fn dash_bends_stay_connected_and_gaps_can_span_vertices() {
    let d = dash(
        &[[0.0, 0.0, 1.0], [3.0, 0.0, 1.0], [3.0, 10.0, 1.0]],
        5.0,
        4.0,
    );
    // First dash bends at the corner; the gap [5,9] runs to arclength 9, the second dash starts at y=6.
    assert_eq!(
        d.iter().map(|(p, c)| (p[0], p[1], *c)).collect::<Vec<_>>(),
        [
            (0.0, 0.0, false),
            (3.0, 0.0, true),
            (3.0, 2.0, true),
            (3.0, 6.0, false),
            (3.0, 10.0, true)
        ]
    );
}

#[test]
fn dash_tiny_input_packs_to_a_valid_stroke() {
    assert!(dash(&[], 2.0, 3.0).is_empty());
    for pts in [vec![[1.0, 1.0, 2.0]], vec![[1.0, 1.0, 2.0]; 3]] {
        let l0 = pack_dashed(&dash(&pts, 2.0, 3.0), 0);
        assert!(l0.len() >= 2 && !unpack(l0[0]).2 && unpack(l0[1]).2);
    }
}

#[test]
fn hits_skip_dash_gaps() {
    let l0 = pack_dashed(&dash(&[[0.0, 0.0, 1.0], [20.0, 0.0, 1.0]], 4.0, 6.0), 0);
    assert!(hits(&l0, [2.0, 0.0], 0.0));
    assert!(!hits(&l0, [8.0, 0.0], 0.0));
    assert!(hits(&l0, [11.0, 0.0], 0.0));
}

fn row(xs: &[(f32, bool)]) -> Vec<[u32; 2]> {
    xs.iter()
        .map(|&(x, cont)| pack([x, 0.0, 1.0], 2, cont))
        .collect()
}

fn xs(l0: &[[u32; 2]]) -> Vec<(f32, bool)> {
    l0.iter().map(|w| (unpack(*w).0[0], unpack(*w).2)).collect()
}

#[test]
fn erase_runs_cuts_between_sparse_samples_and_respects_breaks() {
    let runs_of = |l0: &[[u32; 2]], c, r| {
        erase_runs(l0, c, r).map(|runs| runs.iter().map(|r| xs(r)).collect::<Vec<_>>())
    };
    let line = row(&[(0.0, false), (100.0, true)]);
    // No stored sample is inside, but the cut still lands near the circle's edge (radius 10 + point radius 1).
    assert_eq!(
        runs_of(&line, [50.0, 0.0], 10.0),
        Some(vec![
            vec![(0.0, false), (38.0, true)],
            vec![(62.0, false), (100.0, true)]
        ])
    );
    assert_eq!(runs_of(&line, [50.0, 200.0], 10.0), None);
    assert_eq!(runs_of(&line, [50.0, 0.0], 500.0), Some(vec![]));

    // A cont = false record starts a new run even where nothing was erased; collinear samples simplify away.
    let dashed = row(&[
        (0.0, false),
        (10.0, true),
        (50.0, false),
        (60.0, true),
        (90.0, true),
    ]);
    assert_eq!(
        runs_of(&dashed, [90.0, 0.0], 1.0),
        Some(vec![
            vec![(0.0, false), (10.0, true)],
            vec![(50.0, false), (86.0, true)]
        ])
    );
}
