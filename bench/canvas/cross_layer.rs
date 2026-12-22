use super::{
    ink::{Ink, LEVELS},
    ms, points,
};
use myelin_core::{
    block::{BlockKind, Id, Page},
    doc::{Document, ElementHandle, LayerId, PaintRun},
    node::{Kind, NodeData},
};
use std::{collections::HashMap, time::Instant};

#[derive(Default)]
struct Cache {
    ink: HashMap<LayerId, Ink>,
}

struct Sync {
    rebuilt: usize,
    staged: usize,
    sentinel_staged: usize,
}

impl Cache {
    fn sync(&mut self, doc: &Document, sentinel: LayerId) -> Sync {
        let mut sync = Sync {
            rebuilt: 0,
            staged: 0,
            sentinel_staged: 0,
        };
        for layer in doc.layers() {
            let ink = self.ink.entry(layer.id).or_default();
            sync.rebuilt += usize::from(ink.epoch() != layer.epoch());
            ink.sync(doc, layer);
            let bytes: usize = (0..LEVELS)
                .map(|k| std::mem::size_of_val(ink.staged(k).1))
                .sum();
            sync.staged += bytes;
            if layer.id == sentinel {
                sync.sentinel_staged = bytes;
            }
            ink.clear_staged();
        }
        sync
    }
}

fn layer(doc: &Document, id: LayerId) -> &myelin_core::doc::Layer {
    doc.layers().iter().find(|layer| layer.id == id).unwrap()
}

fn order(doc: &Document, id: LayerId) -> Vec<Id> {
    let mut ordered = Vec::new();
    for run in layer(doc, id).paint_order() {
        match run {
            PaintRun::Block(block) => ordered.push(block),
            PaintRun::Ink(_, ids) => ordered.extend(ids.iter()),
            PaintRun::Strokes(range) => {
                ordered.extend(range.map(|index| doc.stroke_id(id, index).unwrap()))
            }
        }
    }
    ordered
}

struct Replicas {
    local: Document,
    peer: Document,
    local_cache: Cache,
    peer_cache: Cache,
    sentinel: LayerId,
}

impl Replicas {
    fn new(local: Document, sentinel: LayerId) -> Self {
        let peer = Document::load(&local.encode()).unwrap();
        let mut result = Self {
            local,
            peer,
            local_cache: Cache::default(),
            peer_cache: Cache::default(),
            sentinel,
        };
        result.local_cache.sync(&result.local, sentinel);
        result.peer_cache.sync(&result.peer, sentinel);
        result
    }

    fn step(&mut self, case: &str, step: usize, operation: impl FnOnce(&mut Document)) {
        let before = self.peer.session(Document::FORMAT).unwrap().state_vector();
        let local_epoch = layer(&self.local, self.sentinel).epoch();
        let peer_epoch = layer(&self.peer, self.sentinel).epoch();
        let started = Instant::now();
        operation(&mut self.local);
        let local_ms = ms(started);
        let started = Instant::now();
        let local = self.local_cache.sync(&self.local, self.sentinel);
        let local_ink_ms = ms(started);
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
        let peer = self.peer_cache.sync(&self.peer, self.sentinel);
        let remote_ink_ms = ms(started);

        assert_eq!(layer(&self.local, self.sentinel).epoch(), local_epoch);
        assert_eq!(layer(&self.peer, self.sentinel).epoch(), peer_epoch);
        assert_eq!(local.sentinel_staged, peer.sentinel_staged);
        println!(
            "{case},{step},{local_ms:.3},{remote_ms:.3},{local_ink_ms:.3},{remote_ink_ms:.3},{},{},{},{},{},{}",
            local.rebuilt,
            peer.rebuilt,
            local.staged,
            peer.staged,
            local.sentinel_staged,
            delta.len()
        );
    }

    fn verify(&self, id: Id, expected_layer: LayerId) {
        let reloaded = Document::load(&self.local.encode()).unwrap();
        for id_layer in self.local.layers().iter().map(|layer| layer.id) {
            let expected = layer(&self.local, id_layer);
            for doc in [&self.local, &self.peer, &reloaded] {
                let actual = layer(doc, id_layer);
                assert_eq!(
                    actual.stroke_index(id).is_some(),
                    id_layer == expected_layer
                );
                assert_eq!(actual.strokes(), expected.strokes());
                assert_eq!(order(doc, id_layer), order(&self.local, id_layer));
            }
        }
    }
}

fn text(doc: &mut Document, layer: LayerId) -> Id {
    doc.add_block(
        layer,
        [1., 2., 80., 24.],
        BlockKind::Text {
            text: "cross-layer".into(),
            size: 16.,
            color: 1,
        },
    )
    .unwrap()
}

fn move_stroke(doc: &mut Document, id: Id, from: LayerId, to: LayerId) {
    let index = layer(doc, from).stroke_index(id).unwrap();
    assert!(doc.move_to_layer(&ElementHandle::Stroke { layer: from, index }, to));
    assert!(layer(doc, to).stroke_index(id).is_some());
}

fn large(n: usize, p: usize, history: usize) {
    let mut doc = Document::new();
    let source = doc.add_layer();
    let target = doc.add_layer();
    let sentinel = doc.add_layer();
    doc.add_stroke(sentinel, &points(0, p, 0.));
    for id in [source, target] {
        for i in 0..n {
            doc.add_stroke(id, &points(i, p, 0.));
        }
    }
    let stroke = doc.stroke_id(source, (n / 2) as u32).unwrap();
    let block = text(&mut doc, source);
    let base = doc.encode().len();
    let mut r = Replicas::new(doc, sentinel);
    let sample = points(n, p, 0.);
    let case = format!("{n}x{p}");
    r.step(&format!("{case}_pristine_append"), 0, |doc| {
        doc.add_stroke(target, &sample)
    });
    r.step(&format!("{case}_stroke_move"), 0, |doc| {
        move_stroke(doc, stroke, source, target)
    });
    r.step(&format!("{case}_routed_append"), 0, |doc| {
        doc.add_stroke(target, &sample)
    });
    r.verify(stroke, target);
    r.step(&format!("{case}_unrelated_append"), 0, |doc| {
        doc.add_stroke(sentinel, &sample)
    });
    r.step(&format!("{case}_block_move"), 0, |doc| {
        assert!(doc.move_to_layer(&ElementHandle::Block(block), target));
    });
    let mut from = target;
    let mut to = source;
    for step in 1..=history {
        r.step(&format!("{case}_history"), step, |doc| {
            move_stroke(doc, stroke, from, to)
        });
        std::mem::swap(&mut from, &mut to);
    }
    r.verify(stroke, from);
    assert_eq!(
        r.peer.find_block(block).map(|(layer, _)| layer),
        Some(target)
    );
    eprintln!(
        "{case}: snapshot base {base}, after {} moves and 3 appends {}",
        history + 2,
        r.local.encode().len()
    );
}

fn routed(count: usize, n: usize) {
    let mut doc = Document::new();
    let ids: Vec<_> = (0..count).map(|_| doc.add_layer()).collect();
    let sentinel = doc.add_layer();
    doc.add_stroke(sentinel, &points(0, 12, 0.));
    for id in &ids {
        for i in 0..n {
            doc.add_stroke(*id, &points(i, 12, 0.));
        }
    }
    for pair in ids.chunks_exact(2) {
        let stroke = doc.stroke_id(pair[0], 0).unwrap();
        move_stroke(&mut doc, stroke, pair[0], pair[1]);
    }
    let stroke = doc.stroke_id(ids[0], (n / 2) as u32).unwrap();
    let mut r = Replicas::new(doc, sentinel);
    r.step("many_routed_move", 0, |doc| {
        move_stroke(doc, stroke, ids[0], ids[1])
    });
    r.step("many_routed_append", 0, |doc| {
        doc.add_stroke(ids[1], &points(n, 12, 0.))
    });
    r.verify(stroke, ids[1]);
}

pub fn run() {
    println!(
        "case,step,local_ms,remote_ms,local_ink_ms,remote_ink_ms,local_rebuilt,remote_rebuilt,local_staged_bytes,remote_staged_bytes,sentinel_bytes,delta_bytes"
    );
    large(10_000, 12, 240);
    large(100_000, 96, 0);
    routed(16, 1_000);
}

pub fn conversion() {
    println!(
        "case,step,local_ms,remote_ms,local_ink_ms,remote_ink_ms,local_rebuilt,remote_rebuilt,local_staged_bytes,remote_staged_bytes,sentinel_bytes,delta_bytes"
    );
    for trial in 1..=3 {
        let mut doc = Document::new();
        let source = doc.add_layer();
        let target = doc.add_layer();
        let sentinel = doc.add_layer();
        for i in 0..100_000 {
            doc.add_stroke(source, &points(i, 96, 0.0));
        }
        doc.add_stroke(sentinel, &points(0, 12, 0.0));
        let page = doc
            .add_block(
                target,
                [0.0, 0.0, 500.0, 800.0],
                BlockKind::Page(Page::custom()),
            )
            .unwrap();
        doc.insert_node(page, 0, NodeData::plain(Kind::Para, "page"))
            .unwrap();
        let index = 50_000;
        let id = doc.stroke_id(source, index).unwrap();
        let mut replicas = Replicas::new(doc, sentinel);
        replicas.step("anchor", trial, |doc| {
            assert_eq!(
                doc.anchor(
                    &ElementHandle::Stroke {
                        layer: source,
                        index
                    },
                    page,
                    0,
                    [0.; 2],
                    false
                ),
                Some(ElementHandle::Ink { page, id })
            );
        });
        for doc in [&replicas.local, &replicas.peer] {
            assert!(doc.ink(page, id).is_some());
            assert!(layer(doc, source).stroke_index(id).is_none());
        }
        replicas.step("release", trial, |doc| {
            assert!(doc.unanchor(&ElementHandle::Ink { page, id }).is_some());
        });
        replicas.verify(id, target);
    }
}
