//! Shared two-replica recorder for the deep-cuts, page-heavy and pdf-scale workloads.
use super::{
    ink::{Ink, LEVELS},
    memory, ms,
};
use myelin_core::{
    block::{BlockKind, Id},
    doc::{Document, LayerId, PaintRun},
    stroke::Geometry,
};
use std::{
    collections::{BTreeMap, HashMap},
    time::Instant,
};

const COLUMNS: [&str; 15] = [
    "local_ms",
    "remote_ms",
    "local_ink_ms",
    "remote_ink_ms",
    "local_attached_ms",
    "local_rebuilt",
    "remote_rebuilt",
    "local_staged_bytes",
    "remote_staged_bytes",
    "local_patched_bytes",
    "remote_patched_bytes",
    "delta_bytes",
    "snapshot_bytes",
    "load_ms",
    "load_alloc_bytes",
];
const DELTA: usize = 11;

#[derive(Default)]
struct Cache(HashMap<LayerId, Ink>);

impl Cache {
    /// Rebuilt layers, staged bytes and patched bytes.
    fn sync(&mut self, doc: &Document) -> [f64; 3] {
        let mut out = [0.; 3];
        for layer in doc.layers() {
            let ink = self.0.entry(layer.id).or_default();
            out[0] += f64::from(u8::from(ink.epoch() != layer.epoch()));
            ink.sync(doc, layer);
            for k in 0..LEVELS {
                out[1] += std::mem::size_of_val(ink.staged(k).1) as f64;
            }
            for level in ink.take_patches() {
                for (_, words) in level {
                    out[2] += std::mem::size_of_val(&words[..]) as f64;
                }
            }
            ink.take_clears();
            ink.clear_staged();
        }
        out
    }
}

/// Where each visible UUID lives and what it draws; panics on a second visible instance.
#[derive(PartialEq)]
pub struct Visible {
    pub ink: BTreeMap<Id, (u8, Id, Geometry)>,
    order: Vec<(LayerId, Vec<Id>)>,
}

pub fn visible(doc: &Document) -> Visible {
    let mut out = Visible {
        ink: BTreeMap::new(),
        order: Vec::new(),
    };
    let mut add =
        |id, value| assert!(out.ink.insert(id, value).is_none(), "{id} visible twice");
    for layer in doc.layers() {
        for i in 0..layer.strokes() {
            if let Some(id) = doc.stroke_id(layer.id, i) {
                let points = doc.display_stroke(layer.id, i).expect("undrawable stroke");
                add(id, (0, layer.id, points));
            }
        }
        for block in doc.blocks(layer.id) {
            if let BlockKind::Page(page) = &block.kind {
                for ink in &page.ink {
                    add(ink.id, (1, block.id, ink.geometry()));
                }
            }
        }
        let mut order = Vec::new();
        for run in layer.paint_order() {
            match run {
                PaintRun::Block(id) => order.push(id),
                PaintRun::Ink(_, ids) => order.extend(ids.iter()),
                PaintRun::Strokes(range) => {
                    order.extend(range.filter_map(|i| doc.stroke_id(layer.id, i)))
                }
            }
        }
        out.order.push((layer.id, order));
    }
    for (kind, inks) in [(2, doc.pdf_ink()), (3, doc.fallback_ink())] {
        for ink in inks {
            let geometry = if ink.wide.is_empty() {
                Geometry::Packed(ink.points)
            } else {
                Geometry::Wide(ink.wide)
            };
            add(ink.id, (kind, ink.page, geometry));
        }
    }
    out
}

pub struct Replicas {
    pub local: Document,
    peer: Document,
    local_cache: Cache,
    peer_cache: Cache,
    /// Full three-way comparison after every step; otherwise only after the last one.
    verify: bool,
}

impl Replicas {
    pub fn new(snapshot: &[u8], verify: bool) -> Self {
        let mut result = Self {
            local: Document::load(snapshot).unwrap(),
            peer: Document::load(snapshot).unwrap(),
            local_cache: Cache::default(),
            peer_cache: Cache::default(),
            verify,
        };
        result.local.enable_canvas_history();
        result.local_cache.sync(&result.local);
        result.peer_cache.sync(&result.peer);
        result
    }

    /// `count` is the expected number of visible UUIDs after the operation.
    pub fn step(
        &mut self,
        record: &mut Record,
        name: &'static str,
        count: usize,
        operation: impl FnOnce(&mut Document),
    ) {
        self.local.canvas_undo_boundary();
        let before = self.peer.session(Document::FORMAT).unwrap().state_vector();
        let started = Instant::now();
        operation(&mut self.local);
        let local_ms = ms(started);
        let started = Instant::now();
        let local = self.local_cache.sync(&self.local);
        let local_ink_ms = ms(started);
        // The view asks for PDF and fallback ink on every prepared frame.
        let started = Instant::now();
        std::hint::black_box((self.local.pdf_ink(), self.local.fallback_ink()));
        let attached_ms = ms(started);
        let delta = self
            .local
            .session(Document::FORMAT)
            .unwrap()
            .update_since(&before);
        let started = Instant::now();
        self.peer
            .session(Document::FORMAT)
            .unwrap()
            .apply_update(&delta)
            .unwrap();
        let remote_ms = ms(started);
        let started = Instant::now();
        let peer = self.peer_cache.sync(&self.peer);
        let remote_ink_ms = ms(started);

        let snapshot = self.local.encode();
        let alloc = memory::memory().1;
        let started = Instant::now();
        let reloaded = Document::load(&snapshot).unwrap();
        let load_ms = ms(started);
        let load_alloc = memory::memory().1.saturating_sub(alloc);
        record.add(
            name,
            [
                local_ms,
                remote_ms,
                local_ink_ms,
                remote_ink_ms,
                attached_ms,
                local[0],
                peer[0],
                local[1],
                peer[1],
                local[2],
                peer[2],
                delta.len() as f64,
                snapshot.len() as f64,
                load_ms,
                load_alloc as f64,
            ],
        );
        if self.verify && !name.starts_with("probe_") {
            self.check(&reloaded, name, count);
        }
    }

    fn check(&self, reloaded: &Document, name: &str, count: usize) {
        let expected = visible(&self.local);
        assert_eq!(expected.ink.len(), count, "{name}: visible UUIDs");
        assert!(expected == visible(&self.peer), "{name}: peer differs");
        assert!(expected == visible(reloaded), "{name}: reload differs");
    }

    /// Every replica keeps one instance per UUID and the peer matches a reload. Returns how many
    /// UUIDs the undoing replica draws differently from them, which should be zero.
    pub fn diverged(&self, count: usize) -> usize {
        let local = visible(&self.local);
        let peer = visible(&self.peer);
        let reloaded = visible(&Document::load(&self.local.encode()).unwrap());
        assert!(peer == reloaded, "peer differs from reload");
        assert_eq!([local.ink.len(), peer.ink.len()], [count; 2]);
        local
            .ink
            .iter()
            .filter(|(id, value)| peer.ink.get(id) != Some(value))
            .count()
    }

    pub fn finish(&self, count: usize) {
        let reloaded = Document::load(&self.local.encode()).unwrap();
        self.check(&reloaded, "final", count);
    }
}

#[derive(Default)]
pub struct Record(Vec<(&'static str, Vec<[f64; COLUMNS.len()]>)>);

pub fn header(keys: &str) {
    println!("{keys},step,trials,{}", COLUMNS.join(","));
}

impl Record {
    fn add(&mut self, name: &'static str, row: [f64; COLUMNS.len()]) {
        match self.0.iter_mut().find(|(n, _)| *n == name) {
            Some((_, rows)) => rows.push(row),
            None => self.0.push((name, vec![row])),
        }
    }

    pub fn delta(&self, name: &str) -> f64 {
        median(&self.0.iter().find(|(n, _)| *n == name).unwrap().1, DELTA)
    }

    /// Medians per step, in step order.
    pub fn print(&self, keys: &str) {
        for (name, rows) in &self.0 {
            let values: Vec<_> = (0..COLUMNS.len())
                .map(|i| {
                    let v = median(rows, i);
                    if COLUMNS[i].ends_with("_ms") {
                        format!("{v:.3}")
                    } else {
                        format!("{v:.0}")
                    }
                })
                .collect();
            println!("{keys},{name},{},{}", rows.len(), values.join(","));
        }
    }
}

fn median(rows: &[[f64; COLUMNS.len()]], column: usize) -> f64 {
    let mut values: Vec<_> = rows.iter().map(|r| r[column]).collect();
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// Comma-separated argument, or the default.
pub fn list(args: &[String], at: usize, default: &str) -> Vec<String> {
    args.get(at)
        .map_or(default, String::as_str)
        .split(',')
        .map(str::to_owned)
        .collect()
}
