mod common;

use common::{Files, block, element, id, legacy};
use migrate::{Legacy, Report, What};
use myelin_core::{
    block::BlockKind,
    doc::Document,
    shape::Shape,
    stroke::{Body, HIGHLIGHT},
};
use yrs::{
    Any, ArrayPrelim, Doc, Map, MapPrelim, Out, Transact, Update, updates::decoder::Decode,
};

fn num(v: f64) -> Any {
    Any::from(v)
}

fn array(values: &[f64]) -> Any {
    Any::Array(values.iter().map(|&v| num(v)).collect::<Vec<_>>().into())
}

/// `[offset x, offset y, scale x, scale y, angle]`.
type Pose = [f64; 5];
const PLAIN: Pose = [0., 0., 1., 1., 0.];

fn posed([x, y, sx, sy, angle]: Pose) -> [(&'static str, Any); 5] {
    [
        ("offsetX", num(x)),
        ("offsetY", num(y)),
        ("scaleX", num(sx)),
        ("scaleY", num(sy)),
        ("rotation", num(angle)),
    ]
}

fn world([x, y, sx, sy, angle]: Pose, p: [f64; 2]) -> [f64; 2] {
    let (sin, cos) = angle.sin_cos();
    [
        x + cos * sx * p[0] - sin * sy * p[1],
        y + sin * sx * p[0] + cos * sy * p[1],
    ]
}

fn stroke<'a>(
    n: u32,
    points: &[f64],
    more: impl IntoIterator<Item = (&'a str, Any)>,
) -> MapPrelim {
    element(0, n, [("points", array(points))].into_iter().chain(more))
}

fn shape<'a>(
    n: u32,
    kind: &str,
    geom: &[f64],
    more: impl IntoIterator<Item = (&'a str, Any)>,
) -> MapPrelim {
    let own = [("shapeType", Any::from(kind)), ("geom", array(geom))];
    element(5, n, own.into_iter().chain(more))
}

/// The converted document, its stroke records by element number, and the report.
fn run(bytes: Vec<u8>) -> (Document, Vec<(u32, Vec<u8>)>, Report) {
    let source = Legacy::open(Some(&bytes), &[] as &[&[u8]]).unwrap();
    let done = migrate::convert(&source, &Files::default()).unwrap();
    let doc = Doc::new();
    doc.transact_mut()
        .apply_update(Update::decode_v1(&done.bytes[8..]).unwrap())
        .unwrap();
    let buckets = doc.get_or_insert_map("buckets");
    let txn = doc.transact();
    let mut records = Vec::new();
    for (_, bucket) in buckets.iter(&txn) {
        let Out::YMap(bucket) = bucket else { continue };
        let Some(Out::YArray(strokes)) = bucket.get(&txn, "strokes") else {
            continue;
        };
        for value in yrs::Array::iter(&strokes, &txn) {
            let Out::Any(Any::Buffer(b)) = value else {
                continue;
            };
            let n = u32::from_be_bytes(b[12..16].try_into().unwrap());
            records.push((n, b[16..].to_vec()));
        }
    }
    (Document::load(&done.bytes).unwrap(), records, done.report)
}

fn convert(elements: Vec<MapPrelim>) -> (Document, Vec<(u32, Vec<u8>)>, Report) {
    run(legacy(elements, |_, _| {}))
}

fn notes(report: &Report, n: u32) -> Vec<What> {
    (report.notes.iter())
        .filter(|note| note.element == Some(id(n)))
        .map(|note| note.what.clone())
        .collect()
}

#[track_caller]
fn record(records: &[(u32, Vec<u8>)], n: u32) -> Body<'_> {
    let (_, bytes) = records.iter().find(|r| r.0 == n).expect("a stroke");
    Body::parse(bytes).expect("a valid record")
}

/// Largest distance between the stored samples and where Tauri shows the points.
fn sample_error(body: Body, pose: Pose, points: &[f64]) -> f64 {
    let samples = body.samples().unwrap();
    assert_eq!(samples.len(), points.len() / 3);
    (samples.iter().zip(points.as_chunks::<3>().0))
        .map(|(sample, p)| {
            let [x, y] = world(pose, [p[0], p[1]]);
            (f64::from(sample.pos[0]) - x).hypot(f64::from(sample.pos[1]) - y)
        })
        .fold(0., f64::max)
}

/// A wavy line of `n` points starting at `from`.
fn wave(n: usize, from: [f64; 2]) -> Vec<f64> {
    (0..n)
        .flat_map(|i| {
            let t = i as f64;
            [
                from[0] + t * 3.217,
                from[1] + (t * 0.31).sin() * 27.13,
                0.2 + 0.6 * (t * 0.11).sin().abs(),
            ]
        })
        .collect()
}

#[test]
fn the_pose_places_samples_and_scales_the_nib() {
    let points = wave(40, [12., -7.]);
    let poses: [Pose; 5] = [
        PLAIN,
        [120., -45.5, 1., 1., 0.],
        [30., 40., 2., 2., 0.],
        [-300., 90., -1., 1., 0.],
        [50., 60., 1.5, 0.5, 0.9],
    ];
    let elements = poses
        .iter()
        .zip(1..)
        .map(|(&pose, n)| {
            let style = [
                ("size", num(8.)),
                ("stabilization", num(0.25)),
                ("dashed", Any::Bool(true)),
            ];
            stroke(n, &points, posed(pose).into_iter().chain(style))
        })
        .collect();
    let (_, records, report) = convert(elements);
    assert_eq!(report.notes, []);
    for (&pose, n) in poses.iter().zip(1..) {
        let body = record(&records, n);
        let style = body.style.unwrap();
        assert!(sample_error(body, pose, &points) < 0.05, "{pose:?}");
        assert_eq!((style.width, style.streamline_px), (8., 1.5));
        assert!(style.dashed && !style.pressure);
        let [sx, sy] = [pose[2] as f32, pose[3] as f32];
        let (sin, cos) = (pose[4] as f32).sin_cos();
        let expected = [cos * sx, sin * sx, -sin * sy, cos * sy];
        for (got, want) in style.linear().iter().zip(expected) {
            assert!((got - want).abs() < 1e-5, "{pose:?} {:?}", style.linear());
        }
    }
}

#[test]
fn bounds_follow_the_pose_and_the_constant_nib() {
    let points: Vec<f64> = (0..=10)
        .flat_map(|i| [f64::from(i) * 10., 0., 0.])
        .collect();
    let pose = [10., 20., 2., 2., std::f64::consts::FRAC_PI_2];
    let (_, records, _) = convert(vec![stroke(
        1,
        &points,
        posed(pose).into_iter().chain([("size", num(8.))]),
    )]);
    // Pressure off is a radius of half the width; the line turns to run down from (10, 20).
    let [x0, y0, x1, y1] = record(&records, 1).bounds(None).unwrap();
    for (got, want) in [(x0, 2.), (y0, 12.), (x1, 18.), (y1, 228.)] {
        assert!((got - want).abs() < 0.2, "{got} {want}");
    }
}

#[test]
fn positions_survive_large_offsets() {
    let near = wave(60, [0., 0.]);
    let far = wave(60, [1e6, -1e6]);
    let cases: [(Pose, &[f64]); 6] = [
        ([1_000_000.03, -999_999.97, 1., 1., 0.], &near),
        ([-1_000_000.03, 999_999.97, 1., 1., 0.], &far),
        ([1e6 + 0.4, 1e6 + 0.7, 1., 1., 1.1], &near),
        ([1e6 + 0.4, 1e6 + 0.7, -2., 2., 0.], &near),
        ([0.3, 0.2, 1., 1., 0.], &far),
        ([-1e6, 1e6, 1., 1., std::f64::consts::PI], &far),
    ];
    let elements = (cases.iter().zip(1..))
        .map(|(&(pose, points), n)| stroke(n, points, posed(pose)))
        .collect();
    let (_, records, _) = convert(elements);
    for (&(pose, points), n) in cases.iter().zip(1..) {
        let body = record(&records, n);
        let error = sample_error(body, pose, points);
        println!("case {n}: {error:.4}");
        // f32 holds 1e6 to 0.03 an axis, and 2e6 to 0.06.
        assert!(error < 0.1, "case {n}: {error}");
        // The drawn line still ends where the last point is.
        let p = &points[points.len() - 3..];
        let [x, y] = world(pose, [p[0], p[1]]);
        let line = body.line().unwrap();
        let last = line.samples().last().unwrap().point;
        let off = (f64::from(last[0]) - x).hypot(f64::from(last[1]) - y);
        assert!(off < 0.15, "case {n}: {off}");
    }
}

#[test]
fn pressure_is_used_only_when_tauri_used_it() {
    let flags = [
        (Some(true), None, true),
        (Some(true), Some(true), true),
        (Some(true), Some(false), false),
        (Some(false), None, false),
        (None, None, false),
    ];
    let elements = (flags.iter().zip(1..))
        .map(|(&(has, simulate, _), n)| {
            let fields = [("hasPressure", has), ("simulatePressure", simulate)];
            let fields = fields.into_iter().filter_map(|(k, v)| Some((k, v?.into())));
            stroke(n, &[0., 0., 0.7, 9., 0., 0.7], fields)
        })
        .collect();
    let (_, records, _) = convert(elements);
    for (&(.., expected), n) in flags.iter().zip(1..) {
        assert_eq!(record(&records, n).style.unwrap().pressure, expected, "{n}");
    }
}

#[test]
fn damaged_points_are_dropped_and_noted() {
    let bad = Any::Array(
        vec![
            num(0.),
            num(0.),
            num(0.5),
            Any::Null,
            num(5.),
            num(0.5),
            num(f64::NAN),
            num(5.),
            num(0.5),
            num(10.),
            num(0.),
            num(1.5),
            num(20.),
            num(0.),
            num(-1.),
            num(99.),
        ]
        .into(),
    );
    let (_, records, report) = convert(vec![element(0, 1, [("points", bad)])]);
    let samples = record(&records, 1).samples().unwrap();
    let got: Vec<_> = samples.iter().map(|s| (s.pos[0], s.pressure)).collect();
    assert_eq!(got.len(), 3);
    assert_eq!((got[0].0, got[1].0, got[2].0), (0., 10., 20.));
    assert_eq!(got[1].1, 1.);
    assert!((got[2].1 - 0.5).abs() < 0.001);
    assert_eq!(
        notes(&report, 1),
        [What::Repaired("points"), What::Repaired("pressure")]
    );
}

#[test]
fn a_y_array_of_points_reads_like_a_plain_one() {
    let points = [0., 0., 0.5, 30., 4., 0.5];
    let shared = MapPrelim::from_iter([
        ("type", yrs::In::from(num(0.))),
        ("uuid", yrs::In::from(Any::from(common::uuid(2)))),
        ("points", yrs::In::from(ArrayPrelim::from(points.map(num)))),
    ]);
    let (_, records, report) = convert(vec![stroke(1, &points, []), shared]);
    assert_eq!(report.notes, []);
    assert_eq!(records[0].1, records[1].1);
}

#[test]
fn strokes_that_show_nothing_or_cannot_be_held_are_skipped_with_a_note() {
    let line = [0., 0., 0.5, 30., 4., 0.5];
    let (_, records, report) = convert(vec![
        stroke(1, &line, [("size", num(0.))]),
        stroke(2, &line, [("size", num(f64::NAN))]),
        stroke(3, &line, [("size", Any::Null)]),
        stroke(4, &line, [("scaleX", num(0.))]),
        stroke(5, &[1., 2.], []),
        stroke(6, &[], []),
        element(0, 7, [("points", Any::from("nope"))]),
        stroke(8, &[0., 0., 0.5, 9e6, 0., 0.5], []),
        stroke(9, &line, [("offsetX", num(1e30))]),
        stroke(10, &line, [("size", num(1e7)), ("stabilization", num(7.))]),
    ]);
    assert_eq!(records.len(), 1);
    let style = record(&records, 10).style.unwrap();
    assert_eq!((style.width, style.streamline_px), (10_000., 6.));
    for n in 1..=3 {
        assert_eq!(notes(&report, n), [What::Invisible("size")]);
    }
    assert_eq!(notes(&report, 4), [What::Invisible("scale")]);
    assert!(notes(&report, 5).contains(&What::Invisible("points")));
    assert_eq!(notes(&report, 6), [What::Invisible("points")]);
    assert!(notes(&report, 7).contains(&What::Invisible("points")));
    for n in [8, 9] {
        assert_eq!(notes(&report, n), [What::Lost("coordinates out of range")]);
    }
    assert_eq!(
        notes(&report, 10),
        [What::Repaired("stabilization"), What::Repaired("size")]
    );
}

fn color_of(doc: &Document, n: u32) -> u8 {
    let BlockKind::Shape { color, .. } = block(doc, n).kind else {
        panic!("not a shape")
    };
    u8::try_from(color).unwrap()
}

fn rgba(doc: &Document, color: u8) -> [u8; 4] {
    let slot = color & !HIGHLIGHT;
    doc.colors().iter().find(|c| c.0 == slot).expect("custom").1
}

#[test]
fn colours_are_read_as_canvas_reads_them() {
    let opaque = [
        ("#1a2b3c", [26, 43, 60]),
        (" #1A2B3C ", [26, 43, 60]),
        ("#abc", [170, 187, 204]),
        ("RGB(1,2,3)", [1, 2, 3]),
        ("rgb(1 2 3)", [1, 2, 3]),
        ("rgb(1 2 3 / 100%)", [1, 2, 3]),
        ("Red", [255, 0, 0]),
        ("black", [0, 0, 0]),
        ("hsl(120, 100%, 25%)", [0, 128, 0]),
        ("rgb(25,28,30)", [25, 28, 30]),
    ];
    let highlight = [
        "rgba(9,8,7,0.3)",
        "rgba(9, 8, 7, .3)",
        "rgb(9 8 7 / 30%)",
        "#0908074d",
        "#0908074c",
    ];
    let other = [
        "rgba(1,2,3,0.5)",
        "transparent",
        "#00000000",
        "rgb(1 2 3 / 0)",
    ];
    let texts = (opaque.iter().map(|c| c.0))
        .chain(highlight)
        .chain(other)
        .chain(["#191C1E", "not a colour", "#12", "rgb(1,2,3,x)", ""]);
    let elements = (texts.zip(1..))
        .map(|(text, n)| shape(n, "line", &[0., 0., 1., 1.], [("color", text.into())]))
        .collect();
    let (doc, _, report) = convert(elements);
    let mut n = 0;
    for (text, [r, g, b]) in opaque {
        n += 1;
        let color = color_of(&doc, n);
        assert_eq!(color & HIGHLIGHT, 0, "{text}");
        assert_eq!(rgba(&doc, color), [r, g, b, 255], "{text}");
    }
    for text in highlight {
        n += 1;
        let color = color_of(&doc, n);
        assert_eq!(color & HIGHLIGHT, HIGHLIGHT, "{text}");
        assert_eq!(rgba(&doc, color), [9, 8, 7, 255], "{text}");
    }
    for _ in other {
        n += 1;
        assert!(doc.find_block(id(n)).is_none());
        assert_eq!(notes(&report, n), [What::Undecided("color alpha")]);
    }
    n += 1;
    assert_eq!(color_of(&doc, n), 0);
    for _ in 0..4 {
        n += 1;
        assert_eq!(rgba(&doc, color_of(&doc, n)), [0, 0, 0, 255]);
        assert_eq!(notes(&report, n), [What::Repaired("color")]);
    }
}

#[test]
fn stroke_colour_defaults_to_literal_black_and_carries_the_highlight() {
    let line = [0., 0., 0.5, 30., 4., 0.5];
    let (doc, records, _) = convert(vec![
        stroke(1, &line, []),
        stroke(2, &line, [("color", "rgba(9,8,7,0.3)".into())]),
    ]);
    let color = |n| {
        record(&records, n)
            .line()
            .unwrap()
            .samples()
            .next()
            .unwrap()
            .color
    };
    assert_eq!(rgba(&doc, color(1)), [0, 0, 0, 255]);
    assert_eq!(color(2) & HIGHLIGHT, HIGHLIGHT);
    assert_eq!(rgba(&doc, color(2)), [9, 8, 7, 255]);
}

/// The shape's vertices as version 1 shows them.
fn shown(doc: &Document, n: u32) -> (Shape, Vec<[f32; 2]>) {
    let block = block(doc, n);
    let BlockKind::Shape { shape, .. } = block.kind else {
        panic!("not a shape")
    };
    let path = shape.path(block.rect);
    let path = match block.affine() {
        Some(affine) => path.into_iter().map(|p| affine.apply(p)).collect(),
        None => path,
    };
    (shape, path)
}

#[track_caller]
fn matches(path: &[[f32; 2]], pose: Pose, local: &[[f64; 2]]) {
    assert_eq!(path.len(), local.len());
    for (got, &p) in path.iter().zip(local) {
        let want = world(pose, p);
        for i in 0..2 {
            assert!(
                (f64::from(got[i]) - want[i]).abs() < 0.01,
                "{path:?} {want:?}"
            );
        }
    }
}

#[test]
fn shapes_keep_their_vertices_under_any_pose() {
    let upright = [[5., 6.], [45., 6.], [45., 26.], [5., 26.]];
    let edited = [[-12., -3.], [40., 0.], [10., 8.], [0., 20.]];
    let triangle = [[0., -9.], [30., 25.], [-7., 25.]];
    let line = [[20., 4.], [-6., 4.]];
    let poses: [Pose; 4] = [
        PLAIN,
        [100., 200., 1., 1., 0.7],
        [-40., 8., -2., 0.5, 0.],
        [3., 4., 1.5, -3., 2.4],
    ];
    for pose in poses {
        let (doc, _, report) = convert(vec![
            shape(1, "rect", upright.as_flattened(), posed(pose)),
            shape(2, "rect", &[5., 6., 40., 20.], posed(pose)),
            shape(3, "rect", edited.as_flattened(), posed(pose)),
            shape(4, "triangle", triangle.as_flattened(), posed(pose)),
            shape(5, "line", line.as_flattened(), posed(pose)),
        ]);
        assert_eq!(report.notes, []);
        for n in [1, 2] {
            let (kind, path) = shown(&doc, n);
            assert_eq!(kind, Shape::Rect);
            matches(&path, pose, &upright);
        }
        let (kind, path) = shown(&doc, 3);
        assert!(matches!(kind, Shape::Quad(_)));
        matches(&path, pose, &edited);
        matches(&shown(&doc, 4).1, pose, &triangle);
        matches(&shown(&doc, 5).1, pose, &line);
    }
}

#[test]
fn a_rect_starting_at_another_corner_stays_a_quad() {
    let turned = [10., 0., 10., 5., 0., 5., 0., 0.];
    let (doc, ..) = convert(vec![shape(1, "rect", &turned, [])]);
    let (kind, path) = shown(&doc, 1);
    assert!(matches!(kind, Shape::Quad(_)));
    matches(&path, PLAIN, &[[10., 0.], [10., 5.], [0., 5.], [0., 0.]]);
}

#[test]
fn ellipses_and_flat_shapes() {
    let (doc, _, report) = convert(vec![
        shape(
            1,
            "ellipse",
            &[-4., 2., 20., 10.],
            posed([7., 9., 1., 1., 0.]),
        ),
        shape(2, "ellipse", &[10., 10., -4., -6.], []),
        shape(
            3,
            "line",
            &[5., 8., 5., 8.],
            [("filled", Any::Bool(true)), ("size", num(-2.))],
        ),
        shape(4, "triangle", &[0., 3., 9., 3., 4., 3.], []),
        element(5, 5, []),
    ]);
    assert_eq!(block(&doc, 1).rect, [3., 11., 20., 10.]);
    assert_eq!(block(&doc, 2).rect, [6., 4., 4., 6.]);
    assert_eq!(notes(&report, 2), [What::Repaired("shape geometry")]);
    let (kind, path) = shown(&doc, 3);
    assert!(matches!(kind, Shape::Line(_)));
    matches(&path, PLAIN, &[[5., 8.], [5., 8.]]);
    let BlockKind::Shape { size, filled, .. } = block(&doc, 3).kind else {
        panic!()
    };
    assert_eq!((size, filled), (1., false));
    assert_eq!(notes(&report, 3), [What::Repaired("size")]);
    matches(&shown(&doc, 4).1, PLAIN, &[[0., 3.], [9., 3.], [4., 3.]]);
    assert!(matches!(shown(&doc, 5).0, Shape::Rect));
    assert_eq!(block(&doc, 5).rect, [0.; 4]);
}

#[test]
fn malformed_shapes_are_skipped_with_a_note() {
    let (doc, _, report) = convert(vec![
        shape(1, "hexagon", &[0., 0., 1., 1.], []),
        shape(2, "line", &[0., 0., 1.], []),
        shape(3, "triangle", &[0., 0., 1., 1., 2., f64::NAN], []),
        shape(4, "rect", &[0., 0., 1., 1., 2., 2.], []),
        element(5, 5, [("geom", Any::from("x"))]),
        shape(6, "ellipse", &[0., 0., 1e300, 1.], []),
        shape(7, "line", &[-1e308, 0., 1e308, 1.], []),
        shape(8, "rect", &[0., 0., 1., 1.], [("scaleY", num(0.))]),
    ]);
    for n in 1..=8 {
        assert!(doc.find_block(id(n)).is_none(), "{n}");
        assert_eq!(notes(&report, n).len(), 1, "{n}");
    }
}

/// Loops `tall` units high in 2,000 samples, as a hand draws them at a high zoom.
fn loops(tall: f64) -> Vec<f64> {
    (0..2000)
        .flat_map(|i| {
            let t = f64::from(i) * std::f64::consts::TAU / 40.;
            [tall * (t * 0.08 + t.cos() / 3.), tall / 2. * t.sin(), 0.5]
        })
        .collect()
}

#[test]
fn small_writing_keeps_its_height() {
    for tall in [5., 25., 200.] {
        let bytes = legacy(
            vec![stroke(1, &loops(tall), [("size", num(tall / 20.))])],
            |_, _| {},
        );
        let (_, records, _) = run(bytes);
        let line = Body::parse(&records[0].1).unwrap().solid(None).unwrap();
        // Without the ends, which always land on the input.
        let inner: Vec<_> = line.samples().map(|s| s.point).collect();
        let inner = &inner[inner.len() / 10..inner.len() * 9 / 10];
        let y = |pick: fn(f32, f32) -> f32| inner.iter().map(|p| p[1]).reduce(pick).unwrap();
        let height = f64::from(y(f32::max) - y(f32::min));
        assert!(height > 0.85 * tall, "{height} of {tall}");
    }
}

#[test]
fn enlarged_ink_and_filled_lines_pass_the_validator() {
    let points = loops(30.);
    let elements = [8., 10., 40.].iter().zip(1..).map(|(&s, n)| {
        stroke(
            n,
            &points[..180],
            [("scaleX", num(s)), ("scaleY", num(-s / 2.))],
        )
    });
    let mut elements: Vec<_> = elements.collect();
    let filled = [("filled", Any::from(true))];
    elements.push(shape(9, "line", &[0., 0., 100., 50.], filled));
    common::verified(elements, &Files::default());
}

#[test]
fn colours_past_the_palette_take_the_nearest_and_are_counted() {
    let strokes = (0..130).map(|n| {
        let points = Any::Array([0., 0., 1., 9., 9., 1.].map(Any::from).to_vec().into());
        let colour = Any::from(format!("#{:02x}0000", n + 100));
        element(0, n + 1, [("points", points), ("color", colour)])
    });
    let (.., report) = convert(strokes.collect());
    let nearest = |n: &&migrate::Note| n.what == What::NearestColor;
    assert!(report.notes.iter().any(|n| nearest(&n)));
    assert_eq!(report.notes.iter().filter(|n| !nearest(n)).count(), 0);
}
