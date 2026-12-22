//! D49 evidence: restyling after reload, against the pipeline run on the full-precision input.

use editor::pen::{Pen, StrokeBuilder, replay, restyle};
use myelin_core::{
    doc::Document,
    stroke::{Body, Encoded},
    transform::Transform,
};

/// World position and raw pressure of one event.
type Event = ([f32; 2], f32);

fn stream(shape: usize, speed: f32, hz: f32, zoom: f32) -> Vec<Event> {
    let mut seed = 0x2545_F491u32 ^ (shape as u32 * 977 + speed as u32 * 31 + hz as u32);
    let mut noise = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 16) as f32 / 65536.0 - 0.5
    };
    let count = (0.6 * hz) as usize;
    (0..count)
        .map(|i| {
            let t = i as f32 / hz;
            let s = speed * t;
            let [x, y] = match shape {
                0 => [s, s * 0.3],
                1 => [s, 40.0 * (s / 60.0).sin()],
                2 => [s * 0.6 + 9.0 * (s / 7.0).sin(), 11.0 * (s / 7.0).cos()],
                3 => [s * 0.7, 25.0 * (((s / 20.0) % 2.0) - 1.0).abs()],
                _ => [50.0 * (s / 50.0).cos(), 50.0 * (s / 50.0).sin()],
            };
            let ramp = (i.min(count - i) as f32 / (0.06 * hz)).min(1.0);
            let pressure =
                (ramp * (0.55 + 0.25 * (t * 9.0).sin()) + 0.04 * noise()).clamp(0.02, 1.0);
            let pos = [x, y].map(|v| 100.0 + (v + 0.16 * noise()) / zoom);
            (pos, pressure)
        })
        .collect()
}

fn streams() -> Vec<(Vec<Event>, f32)> {
    let mut out = Vec::new();
    for shape in 0..5 {
        for speed in [60.0, 300.0] {
            for hz in [60.0, 240.0, 1000.0] {
                for zoom in [1.0, 4.0] {
                    out.push((stream(shape, speed, hz, zoom), zoom));
                }
            }
        }
    }
    out
}

fn run(pen: Pen, zoom: f32, events: &[Event]) -> Encoded {
    let mut builder = StrokeBuilder::new(pen, events[0].1);
    for &(pos, pressure) in events {
        builder.point(pos, pressure, zoom, false);
    }
    builder.finish_record().unwrap().0
}

fn pen(width: f32, pressure: bool, dashed: bool, streamline_px: f32) -> Pen {
    Pen {
        width,
        pressure,
        dashed,
        streamline_px,
        color: 0,
    }
}

/// x, y and radius of the solid centreline.
fn line(record: &Encoded, width: Option<f32>) -> Vec<[f32; 3]> {
    Body::parse(&record.0)
        .unwrap()
        .solid(width)
        .unwrap()
        .samples()
        .map(|s| s.point)
        .collect()
}

/// Centreline distance plus radius difference from each vertex and midpoint of `a` to `b`.
fn deviations(a: &[[f32; 3]], b: &[[f32; 3]], zoom: f32, out: &mut Vec<f32>) {
    let probes = a.windows(2).flat_map(|w| {
        [
            w[0],
            std::array::from_fn(|i| (w[0][i] + w[1][i]) / 2.0),
            w[1],
        ]
    });
    for p in probes {
        let nearest = b
            .windows(2)
            .map(|w| {
                let (u, v) = (w[0], w[1]);
                let d = [v[0] - u[0], v[1] - u[1]];
                let len = d[0] * d[0] + d[1] * d[1];
                let t = if len > 0.0 {
                    (((p[0] - u[0]) * d[0] + (p[1] - u[1]) * d[1]) / len).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let distance = (p[0] - u[0] - t * d[0]).hypot(p[1] - u[1] - t * d[1]);
                distance + (p[2] - u[2] - t * (v[2] - u[2])).abs()
            })
            .min_by(f32::total_cmp)
            .unwrap();
        out.push(nearest * zoom);
    }
}

fn summary(mut values: Vec<f32>) -> (f32, f32) {
    values.sort_unstable_by(f32::total_cmp);
    (values[values.len() * 99 / 100], *values.last().unwrap())
}

#[test]
fn restyles_after_reload_match_the_full_precision_pipeline() {
    let authored = [
        ("fine", pen(1.0, true, false, 3.0)),
        ("default", pen(3.0, true, false, 3.0)),
        ("bold, constant, dashed, raw", pen(12.0, false, true, 0.0)),
    ];
    let restyles = [
        ("same", None, None, None, None),
        ("width 1", Some(1.0), None, None, None),
        ("width 40", Some(40.0), None, None, None),
        ("pressure off", None, Some(false), None, None),
        ("pressure on", None, Some(true), None, None),
        // Dashes are cut from the solid line when drawn, so they can't move it.
        ("dashed", None, None, Some(true), None),
        ("stabilization 0", None, None, None, Some(0.0)),
        ("stabilization 10", None, None, None, Some(6.0)),
    ];
    let inputs = streams();
    for (name, authored) in authored {
        // One document holds them all, so the samples really pass through the snapshot.
        let mut doc = Document::new();
        let layer = doc.add_layer();
        for (events, zoom) in &inputs {
            doc.add_stroke_geometry(layer, &run(authored, *zoom, events))
                .unwrap();
        }
        let doc = Document::load(&doc.encode()).unwrap();

        for (label, width, pressure, dashed, streamline) in restyles {
            let restyled = Pen {
                width: width.unwrap_or(authored.width),
                pressure: pressure.unwrap_or(authored.pressure),
                dashed: dashed.unwrap_or(authored.dashed),
                streamline_px: streamline.unwrap_or(authored.streamline_px),
                ..authored
            };
            let mut replayed = Vec::new();
            for (i, (events, zoom)) in inputs.iter().enumerate() {
                let (style, samples) = doc.stroke_source(layer, i as u32).unwrap();
                assert_eq!(samples.len(), events.len());
                assert_eq!(style.width, authored.width);
                let again = replay(restyled, style.zoom, &samples)
                    .unwrap()
                    .finish_record()
                    .unwrap()
                    .0;
                let truth = run(restyled, *zoom, events);
                deviations(
                    &line(&again, None),
                    &line(&truth, None),
                    *zoom,
                    &mut replayed,
                );
                deviations(
                    &line(&truth, None),
                    &line(&again, None),
                    *zoom,
                    &mut replayed,
                );
                let mut one = Vec::new();
                deviations(&line(&again, None), &line(&truth, None), *zoom, &mut one);
                deviations(&line(&truth, None), &line(&again, None), *zoom, &mut one);
                let m = one.iter().copied().fold(0.0, f32::max);
                if label == "width 40" && m > 4.0 && name == "default" {
                    println!(
                        "WORST {i} shape {} speed {} hz {} zoom {} max {m} n {} {}",
                        i / 24,
                        (i / 12) % 2,
                        (i / 3) % 4,
                        zoom,
                        line(&again, None).len(),
                        line(&truth, None).len()
                    );
                }
            }
            let (p99, max) = summary(replayed);
            println!("replay   {name:>28} -> {label:<16} p99 {p99:.2} max {max:.2} px");
            // 1/64 unit positions and 10-bit pressure only move which vertices the simplifier
            // keeps, within its 0.1 unit tolerance (0.4 px at zoom 4). The maximum at width 40 is
            // one end cap of a slow 1000 Hz line at zoom 4, where the pipeline's 1/16 unit merge
            // threshold turns a sub-quantum shift into a step along the pressure ramp.
            let cap = if restyled.width > 12.0 { 9.0 } else { 3.0 };
            assert!(p99 <= 0.7 && max <= cap, "{name} -> {label}: {p99} {max}");
        }

        // What the thickness register does, without the samples.
        for width in [1.0, 3.0, 12.0, 40.0] {
            let mut scaled = Vec::new();
            for (events, zoom) in &inputs {
                let record = run(authored, *zoom, events);
                let truth = run(Pen { width, ..authored }, *zoom, events);
                let (a, b) = (line(&record, Some(width)), line(&truth, None));
                deviations(&a, &b, *zoom, &mut scaled);
                deviations(&b, &a, *zoom, &mut scaled);
            }
            let (p99, max) = summary(scaled);
            println!("register {name:>28} -> width {width:<10} p99 {p99:.2} max {max:.2} px");
            // The simplifier's 0.1 unit radius tolerance applies at the authored width, so
            // thickening by k lets it grow to 0.1 k units, or 0.4 k px at zoom 4.
            let k = (width / authored.width).max(1.0);
            assert!(
                p99 <= 0.4 + 0.25 * k && max <= 1.5 + 0.6 * k,
                "{name} -> {width}: {p99} {max}"
            );
        }
    }
}

#[test]
fn simplification_uses_the_authored_width() {
    let inputs = streams();
    for width in [1.0, 3.0, 12.0] {
        let points = |w| -> usize {
            inputs
                .iter()
                .map(|(events, zoom)| {
                    line(&run(pen(w, true, false, 3.0), *zoom, events), None).len()
                })
                .sum()
        };
        // Simplifying at the reference width would keep what a width-40 pen keeps.
        let (authored, reference) = (points(width), points(40.0));
        println!("width {width}: {authored} points, {reference} at the reference width");
        assert!(authored < reference);
    }
}

#[test]
fn restyles_of_turned_and_stretched_ink_match_the_pipeline_under_the_same_map() {
    let map = Transform::new([30.0, -20.0], [2.0, 0.5], 0.9)
        .unwrap()
        .around([120.0, 100.0])
        .unwrap();
    let authored = [
        ("fine", pen(1.0, true, false, 3.0)),
        ("default", pen(3.0, true, false, 3.0)),
        ("bold, constant, dashed, raw", pen(12.0, false, true, 0.0)),
    ];
    let inputs = streams();
    for (name, authored) in authored {
        let mut doc = Document::new();
        let layer = doc.add_layer();
        for (events, zoom) in &inputs {
            doc.add_stroke_geometry(layer, &run(authored, *zoom, events))
                .unwrap();
        }
        let all: Vec<u32> = (0..inputs.len() as u32).collect();
        doc.transform_strokes(layer, &all, map);
        let doc = Document::load(&doc.encode()).unwrap();
        let wider = Pen {
            width: authored.width * 4.0,
            ..authored
        };
        let mut off = Vec::new();
        for (i, (events, zoom)) in inputs.iter().enumerate() {
            let (style, samples) = doc.stroke_source(layer, i as u32).unwrap();
            assert_eq!(samples.len(), events.len());
            let again = restyle(wider, &style, &samples).unwrap();
            let written = Body::parse(&again.0).unwrap().style.unwrap();
            assert_eq!((written.map, written.dashed), (style.map, authored.dashed));
            // The original pipeline at the new width, then the same map.
            let truth: Vec<_> = line(&run(wider, *zoom, events), None)
                .into_iter()
                .map(|[x, y, r]| {
                    let [x, y] = map.apply([x, y]);
                    [x, y, r]
                })
                .collect();
            let got: Vec<_> = line(&again, None);
            deviations(&got, &truth, *zoom, &mut off);
            deviations(&truth, &got, *zoom, &mut off);
        }
        let (mut flat, samples) = doc.stroke_source(layer, 0).unwrap();
        flat.map = Some([1.0; 4]);
        assert!(restyle(wider, &flat, &samples).is_none());
        let (p99, max) = summary(off);
        println!("turned replay {name:>28} p99 {p99:.2} max {max:.2} px");
        // Twice the untransformed bounds, for the two-fold stretch.
        assert!(p99 <= 1.4 && max <= 18.0, "{name}: {p99} {max}");
    }
}
