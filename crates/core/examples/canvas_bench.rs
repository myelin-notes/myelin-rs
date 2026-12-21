use myelin_core::{doc::Document, synth};
use std::time::Instant;

// Measure peak RSS of target/release/examples/canvas_bench 100000 resident
// to exclude save/load and diff work.
fn main() {
    let mut args = std::env::args().skip(1);
    let n: u32 = args
        .next()
        .unwrap_or_else(|| "100000".into())
        .parse()
        .unwrap();
    assert!(n > 0);
    let mode = args.next();
    if mode.as_deref() == Some("samples") {
        return compare_samples(n);
    }
    let mut doc = Document::new();
    let layer = doc.add_layer();
    let start = Instant::now();
    synth::fill(&mut doc, layer, 0, n);
    let fill = start.elapsed();
    assert_eq!(doc.layers()[0].strokes(), n);
    println!("strokes={n} generate_simplify_insert={fill:?}");
    if mode.as_deref() == Some("resident") {
        return;
    }

    let start = Instant::now();
    let bytes = doc.encode();
    let save = start.elapsed();
    drop(doc);
    let start = Instant::now();
    let mut doc = Document::load(&bytes).unwrap();
    let load = start.elapsed();
    assert_eq!(doc.layers()[0].strokes(), n);
    println!("snapshot_bytes={} save={save:?} load={load:?}", bytes.len());

    let stroke = doc.stroke(layer, n / 2).unwrap();
    drop(bytes);
    let before = doc.session(Document::FORMAT).unwrap().state_vector();
    doc.add_stroke(layer, &stroke);
    let session = doc.session(Document::FORMAT).unwrap();
    let insert = session.update_since(&before);
    let after = session.state_vector();
    doc.remove_stroke(layer, n / 2);
    let remove = doc.session(Document::FORMAT).unwrap().update_since(&after);
    println!(
        "sample_bytes={} append_delta_bytes={} delete_delta_bytes={}",
        stroke.len() * 8,
        insert.len(),
        remove.len()
    );

    let count = n.min(1000);
    let start = Instant::now();
    for _ in 0..count {
        doc.add_stroke(layer, &stroke);
    }
    let append = start.elapsed() / count;
    let start = Instant::now();
    for _ in 0..count {
        doc.remove_stroke(layer, n / 2);
    }
    let remove = start.elapsed() / count;
    assert_eq!(doc.layers()[0].strokes(), n);
    println!("operations_each={count} mean_append={append:?} mean_middle_delete={remove:?}");
}

fn compare_samples(n: u32) {
    use flate2::{Compression, write::DeflateEncoder};
    use myelin_core::stroke;
    use std::io::Write;

    let mut raw = DeflateEncoder::new(std::io::sink(), Compression::fast());
    let mut packed = DeflateEncoder::new(std::io::sink(), Compression::fast());
    let mut source_count = 0;
    let mut render_count = 0;
    synth::generate(0, n, |points, color| {
        source_count += points.len();
        raw.write_all(bytemuck::cast_slice(points)).unwrap();
        let words = stroke::simplify(points, color);
        render_count += words.len();
        packed.write_all(bytemuck::cast_slice(&words)).unwrap();
    });
    raw.try_finish().unwrap();
    packed.try_finish().unwrap();
    println!(
        "source_xyr_bytes={} deflated={} packed_bytes={} deflated={}",
        source_count * 12,
        raw.total_out(),
        render_count * 8,
        packed.total_out()
    );
}
