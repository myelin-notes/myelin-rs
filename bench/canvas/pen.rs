//! `pen <write|read> n hz file`: handwriting through the real pen pipeline.
use super::{
    memory, ms,
    pen_source::{Pen, StrokeBuilder},
};
use editor::ink::Ink;
use myelin_core::{
    doc::{Document, ElementHandle},
    stroke::Body,
};
use std::time::Instant;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// One cursive fragment of 0.25 to 0.5 s with sensor noise and a pressure ramp.
fn stroke(doc: &mut Document, i: usize, hz: f32) -> usize {
    let mut rng = Rng(0x9E3779B97F4A7C15 ^ (i as u64 + 1).wrapping_mul(0x2545F4914F6CDD1D));
    let seconds = 0.25 + 0.25 * rng.next();
    let count = (seconds * hz) as usize;
    let speed = 80.0 + 70.0 * rng.next();
    let (amp, loops) = (6.0 + 8.0 * rng.next(), 4.0 + 4.0 * rng.next());
    let origin = [(i % 200) as f32 * 90.0, (i / 200) as f32 * 40.0];
    let base = 0.3 + 0.4 * rng.next();
    let mut builder = None;
    for j in 0..count {
        let t = j as f32 / hz;
        let a = t * loops * std::f32::consts::TAU;
        let pos = [
            origin[0] + t * speed + 0.5 * amp * a.sin() + 0.16 * (rng.next() - 0.5),
            origin[1] + amp * a.cos() + 0.16 * (rng.next() - 0.5),
        ];
        let ramp = (j.min(count - j) as f32 / (hz * 0.05)).min(1.0);
        let pressure = (base * ramp + 0.04 * (rng.next() - 0.5)).clamp(0.02, 1.0);
        builder
            .get_or_insert_with(|| StrokeBuilder::new(Pen::default(), pressure))
            .point(pos, pressure, 1.0, false);
    }
    let (mut record, _) = builder.unwrap().finish_record().unwrap();
    // NOSAMPLES measures what the retained input costs.
    if std::env::var_os("NOSAMPLES").is_some() {
        record.0 = Body::parse(&record.0)
            .unwrap()
            .header_and_line()
            .into_owned();
    }
    let layer = doc.layers()[0].id;
    doc.add_stroke_geometry(layer, &record).unwrap();
    count
}

fn project(doc: &Document) -> Ink {
    let mut ink = Ink::default();
    ink.sync(doc, &doc.layers()[0]);
    ink.clear_staged();
    drop(ink.take_patches());
    ink
}

pub fn run(args: &[String]) {
    let n: usize = args[3].parse().unwrap();
    let hz: f32 = args[4].parse().unwrap();
    let file = &args[5];
    let base = memory::memory();
    if args[2] == "write" {
        let mut doc = Document::new();
        doc.add_layer();
        let start = Instant::now();
        let samples: usize = (0..n).map(|i| stroke(&mut doc, i, hz)).sum();
        let build = ms(start);
        let layer = doc.layers()[0].id;
        let points: usize = doc.strokes(layer, 0).iter().map(Vec::len).sum();
        let bytes = doc.encode();
        std::fs::write(file, &bytes).unwrap();
        println!(
            "write n={n} hz={hz} samples={samples} points={points} build_ms={build:.0} commit_us={:.2} snapshot_bytes={}",
            build * 1000. / n as f64,
            bytes.len()
        );
        return;
    }
    let bytes = std::fs::read(file).unwrap();
    let len = bytes.len() as u64;
    let start = Instant::now();
    let mut doc = Document::load(&bytes).unwrap();
    let load = ms(start);
    drop(bytes);
    let start = Instant::now();
    let mut ink = project(&doc);
    let projection = ms(start);
    let after = memory::memory();
    let layer = doc.layers()[0].id;
    // Commit latency on the loaded document.
    let start = Instant::now();
    for i in 0..200 {
        stroke(&mut doc, n + i, hz);
        ink.sync(&doc, &doc.layers()[0]);
        ink.clear_staged();
    }
    let commit = ms(start) * 1000. / 200.;
    // A precise-eraser sweep across one row of strokes.
    let circles: Vec<_> = (0..200)
        .map(|k| ([k as f32 * 6.0, 40.0 * 20.0], 8.0))
        .collect();
    let start = Instant::now();
    for chunk in circles.chunks(4) {
        doc.cut_strokes(layer, chunk);
        ink.sync(&doc, &doc.layers()[0]);
        ink.clear_staged();
        drop(ink.take_patches());
        ink.take_clears();
    }
    let erase = ms(start);
    // Thickness over a row of selected strokes, then over every stroke.
    let mut restyle = |count: u32| {
        let targets: Vec<_> = (0..count.min(doc.layers()[0].strokes()))
            .map(|index| ElementHandle::Stroke { layer, index })
            .collect();
        let start = Instant::now();
        doc.set_ink_thickness(&targets, 9.0);
        ink.sync(&doc, &doc.layers()[0]);
        ink.clear_staged();
        drop(ink.take_patches());
        ink.take_clears();
        ms(start)
    };
    let (row, all) = (restyle(200), restyle(u32::MAX));
    println!("restyle n={n} hz={hz} strokes200_ms={row:.1} all_ms={all:.1}");
    println!(
        "read n={n} hz={hz} snapshot_bytes={len} load_ms={load:.1} project_ms={projection:.1} rss={} heap={} commit_us={commit:.1} erase_ms={erase:.1} strokes_after={}",
        after.0 - base.0,
        after.1 - base.1,
        doc.layers()[0].strokes()
    );
}
