use super::{Metrics, mem, ms, points};
use editor::ink::Ink;
use myelin_core::{doc::Document, stroke};
use std::time::Instant;

struct Canvas {
    doc: Document,
    ink: Ink,
}

impl Canvas {
    fn refresh(&mut self) {
        self.ink.sync(&self.doc, &self.doc.layers()[0]);
        self.ink.clear_staged();
        drop(self.ink.take_patches());
        self.ink.take_clears();
    }

    fn project(doc: Document) -> Self {
        let mut canvas = Self {
            doc,
            ink: Ink::default(),
        };
        canvas.refresh();
        canvas
    }

    fn edit(
        &mut self,
        peer: &mut Canvas,
        out: &mut Metrics,
        keys: [&'static str; 3],
        edit: impl FnOnce(&mut Document),
    ) {
        let before = self.doc.session(Document::FORMAT).unwrap().state_vector();
        let start = Instant::now();
        edit(&mut self.doc);
        self.refresh();
        out.insert(keys[0], ms(start));
        let update = self
            .doc
            .session(Document::FORMAT)
            .unwrap()
            .update_since(&before);
        out.insert(keys[1], update.len() as f64);
        let start = Instant::now();
        peer.doc
            .session(Document::FORMAT)
            .unwrap()
            .apply_update(&update)
            .unwrap();
        peer.refresh();
        out.insert(keys[2], ms(start));
        assert_eq!(
            self.doc.layers()[0].stroke_bounds(),
            peer.doc.layers()[0].stroke_bounds()
        );
    }
}

pub fn run(n: usize, p: usize, f: usize, out: &mut Metrics) {
    assert!(n >= 100 && p >= 3 && f <= 100);
    let end = n as u32;
    let count = (n * f / 100) as u32;
    let bytes = if let Ok(file) = std::env::var("SNAP_IN") {
        std::fs::read(file).unwrap()
    } else {
        let start = Instant::now();
        let mut doc = Document::new();
        let layer = doc.add_layer();
        for i in 0..n {
            doc.add_stroke(layer, &points(i, p, 0.));
        }
        let mut canvas = Canvas::project(doc);
        out.insert("build_ms", ms(start));
        if count > 0 {
            let indices: Vec<_> = (end - count..end).collect();
            let start = Instant::now();
            assert_eq!(
                canvas.doc.translate_strokes(layer, &indices, [8., 4.]),
                count
            );
            canvas.refresh();
            out.insert("move_bulk_ms", ms(start));
            let start = Instant::now();
            assert_eq!(canvas.doc.recolor_strokes(layer, &indices, 2), count);
            canvas.refresh();
            out.insert("color_bulk_ms", ms(start));
        }
        let start = Instant::now();
        let bytes = canvas.doc.encode();
        out.insert("save_ms", ms(start));
        out.insert("bytes", bytes.len() as f64);
        drop(canvas);
        if let Ok(file) = std::env::var("SNAP_OUT") {
            std::fs::write(file, &bytes).unwrap();
            return;
        }
        bytes
    };
    let start = Instant::now();
    let mut local = Canvas::project(Document::load(&bytes).unwrap());
    out.insert("load_ms", ms(start));
    mem(out, "loaded");
    let mut peer = Canvas::project(Document::load(&bytes).unwrap());
    drop(bytes);
    mem(out, "peer");

    let layer = local.doc.layers()[0].id;
    let original = local.doc.stroke_id(layer, end - 1).unwrap();
    let (dx, dy, color) = if count > 0 { (8., 4., 2) } else { (0., 0., 1) };
    let expected = |offset: f32, x: f32, y: f32, color: u8| {
        let mut words = points(n - 1, p, offset);
        for word in &mut words {
            let ([a, b, r], _, cont) = stroke::unpack(*word);
            *word = stroke::pack([a + x, b + y, r], color, cont);
        }
        words
    };
    assert_eq!(
        peer.doc.stroke(layer, end - 1).unwrap(),
        expected(0., dx, dy, color)
    );
    let appended = points(n, p, 0.);
    local.edit(
        &mut peer,
        out,
        ["append_ms", "append_bytes", "append_remote_ms"],
        |doc| doc.add_stroke(layer, &appended),
    );
    let append_id = local.doc.stroke_id(layer, end).unwrap();
    assert_eq!(peer.doc.stroke(layer, end).unwrap(), appended);
    let originals: Vec<_> = (end - 100..end).collect();
    local.edit(
        &mut peer,
        out,
        ["move_ms", "move_bytes", "move_remote_ms"],
        |doc| {
            assert_eq!(doc.translate_strokes(layer, &originals, [4., 2.]), 100);
        },
    );
    assert_eq!(
        peer.doc.stroke(layer, end - 1).unwrap(),
        expected(0., dx + 4., dy + 2., color)
    );
    assert_eq!(peer.doc.stroke_id(layer, end - 1), Some(original));
    local.edit(
        &mut peer,
        out,
        ["color_ms", "color_bytes", "color_remote_ms"],
        |doc| {
            assert_eq!(doc.recolor_strokes(layer, &originals, 3), 100);
        },
    );
    for canvas in [&local, &peer] {
        assert_eq!(canvas.doc.stroke_id(layer, end - 1), Some(original));
        assert_eq!(canvas.doc.stroke_id(layer, end), Some(append_id));
        assert_eq!(canvas.doc.stroke(layer, end).unwrap(), appended);
    }
    assert_eq!(
        peer.doc.stroke(layer, end - 1).unwrap(),
        expected(0., dx + 4., dy + 2., 3)
    );
    let mut replacement = points(n - 1, p, 2.);
    let mut projected = expected(2., dx + 4., dy + 2., 3);
    local.edit(
        &mut peer,
        out,
        ["replace_ms", "replace_bytes", "replace_remote_ms"],
        |doc| {
            assert!(doc.set_stroke_geometry(layer, end - 1, &replacement));
        },
    );
    assert_eq!(peer.doc.stroke(layer, end - 1).unwrap(), projected);
    assert_eq!(peer.doc.stroke_id(layer, end - 1), Some(original));
    replacement.truncate(3 * p / 4);
    projected.truncate(replacement.len());
    local.edit(
        &mut peer,
        out,
        ["erase_ms", "erase_bytes", "erase_remote_ms"],
        |doc| {
            assert!(doc.set_stroke_geometry(layer, end - 1, &replacement));
        },
    );
    assert_eq!(peer.doc.stroke(layer, end - 1).unwrap(), projected);
    assert_eq!(peer.doc.stroke_id(layer, end - 1), Some(original));
    mem(out, "history");
    out.insert("before_delete_bytes", local.doc.encode().len() as f64);
    local.edit(
        &mut peer,
        out,
        ["delete_ms", "delete_bytes", "delete_remote_ms"],
        |doc| {
            doc.replace_strokes(layer, &originals, &[]);
        },
    );
    mem(out, "delete");
    out.insert("deleted_bytes", local.doc.encode().len() as f64);
    for canvas in [&local, &peer] {
        assert_eq!(canvas.doc.layers()[0].strokes(), end - 99);
        assert_eq!(canvas.doc.stroke_id(layer, end - 100), Some(append_id));
        assert_eq!(canvas.doc.stroke(layer, end - 100).unwrap(), appended);
    }
    // A real split differs from the tail-trim storage microbenchmark above.
    let mid = n / 4;
    let anchor = stroke::unpack(points(mid, p, 0.)[p / 2]).0;
    let source = local.doc.stroke_id(layer, mid as u32).unwrap();
    let old_count = local.doc.layers()[0].strokes();
    local.edit(
        &mut peer,
        out,
        ["split_ms", "split_bytes", "split_remote_ms"],
        |doc| {
            doc.cut_strokes(layer, &[([anchor[0], anchor[1]], 2.)]);
        },
    );
    for canvas in [&local, &peer] {
        assert!(canvas.doc.layers()[0].strokes() > old_count);
        assert_eq!(canvas.doc.stroke_id(layer, mid as u32), Some(source));
        assert_eq!(
            canvas.doc.stroke_id(layer, mid as u32 + 1),
            local.doc.stroke_id(layer, mid as u32 + 1)
        );
    }
}

pub fn check() {
    let mut a = Document::new();
    let layer = a.add_layer();
    a.add_stroke(layer, &points(0, 16, 0.));
    let id = a.stroke_id(layer, 0).unwrap();
    let mut b = Document::load(&a.encode()).unwrap();
    a.translate_strokes(layer, &[0], [4., 2.]);
    b.recolor_strokes(layer, &[0], 3);
    let left = a.encode();
    a.apply_snapshot(&b.encode()).unwrap();
    b.apply_snapshot(&left).unwrap();
    let mut expected = points(0, 16, 0.);
    for word in &mut expected {
        let ([x, y, radius], _, cont) = stroke::unpack(*word);
        *word = stroke::pack([x + 4., y + 2., radius], 3, cont);
    }
    for doc in [a, b] {
        assert_eq!(doc.layers()[0].strokes(), 1);
        assert_eq!(doc.stroke_id(layer, 0), Some(id));
        assert_eq!(doc.stroke(layer, 0).unwrap(), expected);
    }
}
