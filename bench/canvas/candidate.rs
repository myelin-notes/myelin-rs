use super::{Metrics, Words, ink::Ink, mem, ms, points, stroke};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Instant,
};
use uuid::Uuid;
use yrs::{
    Any, Array, ArrayRef, DeepObservable, Doc, Map, MapPrelim, MapRef, Out, ReadTxn,
    StateVector, Transact, Update,
    encoding::write::Write,
    types::{Change, Event, PathSegment},
    undo::UndoManager,
    updates::{
        decoder::Decode,
        encoder::{Encoder, EncoderV1},
    },
};

#[derive(Copy, Clone, PartialEq, Debug)]
enum Model {
    A,
    B,
    C,
}
use Model::*;
fn id(i: usize) -> Uuid {
    Uuid::from_u128(0x12345678_9abc_4def_8123_000000000000 + i as u128 + 1)
}
fn key(u: Uuid) -> String {
    u.to_string()
}
fn buf(v: Out) -> Arc<[u8]> {
    let Out::Any(Any::Buffer(b)) = v else {
        panic!()
    };
    b
}
fn record(u: Uuid, words: &[[u32; 2]], prefix: bool) -> Any {
    let bytes: &[u8] = bytemuck::cast_slice(words);
    if prefix {
        Any::Buffer(u.as_bytes().iter().chain(bytes).copied().collect())
    } else {
        Any::Buffer(bytes.into())
    }
}
const GEO: usize = 0;
const POS: usize = 1;
const COLOR: usize = 2;
const ANCHOR: usize = 3;
const ORDER: usize = 4;
const DEAD: usize = 5;
const FIELDS: [&str; 6] = ["points", "offset", "color", "anchor", "order", "dead"];

#[derive(Default)]
struct Changes {
    seq: Vec<Change>,
    dirty: HashSet<Uuid>,
}
struct Entry {
    index: usize,
    birth: u32,
    original: Option<Arc<[u8]>>,
    bounds: [f32; 4],
    rank: Option<i64>,
    ink: usize,
    command: usize,
}
struct Canvas {
    model: Model,
    doc: Doc,
    seq: ArrayRef,
    maps: [MapRef; 6],
    changes: Arc<Mutex<Changes>>,
    ids: Vec<Uuid>,
    rows: HashMap<Uuid, Entry>,
    draw: Vec<Uuid>,
    commands: Vec<[std::ops::Range<u32>; 4]>,
    ranks: usize,
    next: std::cell::Cell<u32>,
    ink: Ink,
    physical: Vec<Uuid>,
    reverse: bool,
    inline: bool,
}
fn number(v: Option<Out>) -> Option<f64> {
    match v {
        Some(Out::Any(Any::Number(n))) => n.as_f64(),
        _ => None,
    }
}
impl Canvas {
    fn new(model: Model) -> Self {
        let doc = Doc::new();
        let seq = doc.get_or_insert_array("sequence");
        let maps = FIELDS.map(|k| doc.get_or_insert_map(k));
        Self {
            model,
            doc,
            seq,
            maps,
            changes: Default::default(),
            ids: vec![],
            rows: HashMap::new(),
            draw: vec![],
            commands: vec![],
            ranks: 0,
            next: Default::default(),
            ink: Ink::default(),
            physical: vec![],
            inline: model != A && std::env::var_os("SEQUENCE").is_none(),
            reverse: model != A && std::env::var_os("FORWARD").is_none(),
        }
    }
    fn watch(&self) {
        let c = self.changes.clone();
        self.seq.observe_deep("order", move |txn, events| {
            for e in events.iter() {
                if let Event::Array(a) = e {
                    c.lock().unwrap().seq.extend_from_slice(a.delta(txn));
                }
            }
        });
        for m in &self.maps {
            let c = self.changes.clone();
            m.observe_deep("properties", move |txn, events| {
                let mut changes = c.lock().unwrap();
                for e in events.iter() {
                    if let Some(PathSegment::Key(k)) = e.path().front() {
                        changes.dirty.insert(Uuid::parse_str(k).unwrap());
                    } else if let Event::Map(m) = e {
                        changes
                            .dirty
                            .extend(m.keys(txn).keys().map(|k| Uuid::parse_str(k).unwrap()));
                    }
                }
            });
        }
    }
    fn history(&self) -> UndoManager<()> {
        let mut h = UndoManager::new();
        h.expand_scope(&self.doc, &self.seq);
        for m in &self.maps {
            h.expand_scope(&self.doc, m)
        }
        h
    }
    fn ranked(data: &Any, birth: u32) -> Any {
        let Any::Buffer(b) = data else { unreachable!() };
        Any::Buffer(
            birth
                .to_le_bytes()
                .iter()
                .chain(b.iter())
                .copied()
                .collect(),
        )
    }
    fn add(&self, u: Uuid, w: &[[u32; 2]]) {
        let mut t = self.doc.transact_mut();
        let data = record(u, w, self.model == A);
        if self.model == A {
            let birth = self.next.get();
            self.next.set(birth.checked_add(1).unwrap());
            self.seq.push_back(&mut t, Self::ranked(&data, birth));
        } else {
            // Interleaved map writes split the sequence into separate yrs items.
            let data = if self.inline {
                let birth = self.next.get();
                self.next.set(birth.checked_add(1).unwrap());
                Self::ranked(&data, birth)
            } else {
                let at = if self.reverse { 0 } else { self.seq.len(&t) };
                self.seq
                    .insert(&mut t, at, Any::Buffer(u.as_bytes().as_slice().into()));
                data
            };
            if self.model == C {
                self.maps[GEO].insert(&mut t, key(u), data);
            } else {
                self.maps[GEO].insert(&mut t, key(u), MapPrelim::from_iter([("points", data)]));
            }
        }
    }
    fn field(&self, t: &impl ReadTxn, k: &str, field: usize) -> Option<Out> {
        if self.model == B {
            let Out::YMap(m) = self.maps[GEO].get(t, k)? else {
                panic!()
            };
            m.get(t, FIELDS[field])
        } else {
            self.maps[field].get(t, k)
        }
    }
    fn set(&self, ids: &[Uuid], field: usize, value: Any) {
        let mut t = self.doc.transact_mut();
        for &u in ids {
            let k = key(u);
            let v = if self.inline && field == GEO {
                Self::ranked(&value, self.rows[&u].birth)
            } else {
                value.clone()
            };
            if self.model == B {
                let Some(Out::YMap(m)) = self.maps[GEO].get(&t, &k) else {
                    panic!()
                };
                m.insert(&mut t, FIELDS[field], v);
            } else {
                self.maps[field].insert(&mut t, k, v);
            }
        }
    }
    fn delete(&self, start: usize, count: usize) {
        let mut t = self.doc.transact_mut();
        let at = if self.reverse {
            self.ids.len() - start - count
        } else {
            start
        };
        if !self.inline {
            self.seq.remove_range(&mut t, at as u32, count as u32);
        }
        for &u in &self.ids[start..start + count] {
            let k = key(u);
            if self.model == B {
                // Removing the parent loses a concurrent child replacement on undo.
                let Some(Out::YMap(m)) = self.maps[GEO].get(&t, &k) else {
                    panic!()
                };
                m.insert(&mut t, "dead", true);
                continue;
            }
            for m in &self.maps[..DEAD] {
                m.remove(&mut t, &k);
            }
            // Removing a flat-map key alone races a concurrent geometry assignment.
            if self.inline && self.model == C {
                self.maps[DEAD].insert(&mut t, k, true);
            }
        }
    }
    fn words(&self, t: &impl ReadTxn, u: Uuid) -> Words {
        let k = key(u);
        let mut words: Words = if let Some(data) = self.field(t, &k, GEO) {
            bytemuck::pod_collect_to_vec(&buf(data)[if self.inline { 4 } else { 0 }..])
        } else {
            bytemuck::pod_collect_to_vec(&self.rows[&u].original.as_ref().unwrap()[20..])
        };
        let pos = self
            .field(t, &k, POS)
            .map(|v| bytemuck::pod_read_unaligned::<[f32; 2]>(&buf(v)));
        let color = number(self.field(t, &k, COLOR)).map(|n| n as u8);
        if color.is_some() || pos.is_some() {
            let [dx, dy] = pos.unwrap_or_default();
            for w in &mut words {
                let ([x, y, r], c, cont) = stroke::unpack(*w);
                *w = stroke::pack([x + dx, y + dy, r], color.unwrap_or(c), cont);
            }
        }
        words
    }
    fn refresh(&mut self) {
        let Changes { seq, mut dirty } = std::mem::take(&mut *self.changes.lock().unwrap());
        let mut pos = 0;
        let mut first = self.ids.len();
        let mut discarded = vec![];
        let had_ranks = self.ranks != 0;
        let mut reorder = !seq.is_empty() && self.ranks != 0;
        let initial = self.rows.is_empty();
        if self.inline {
            let t = self.doc.transact();
            let mut removed = Vec::new();
            let mut added = Vec::new();
            for &u in &dirty {
                let k = key(u);
                let live =
                    self.maps[GEO].contains_key(&t, &k) && self.field(&t, &k, DEAD).is_none();
                match (live, self.rows.get(&u)) {
                    (false, Some(old)) => removed.push(old.index),
                    (true, None) => {
                        let data = buf(self.field(&t, &k, GEO).unwrap());
                        let birth = u32::from_le_bytes(data[..4].try_into().unwrap());
                        added.push((birth, u));
                    }
                    _ => {}
                }
            }
            removed.sort_unstable();
            for i in removed.into_iter().rev() {
                first = first.min(i);
                let old = self.rows.remove(&self.ids.remove(i)).unwrap();
                self.ranks -= usize::from(old.rank.is_some());
                discarded.push(old.ink);
            }
            added.sort_unstable();
            self.rows.reserve(added.len());
            for (birth, u) in added {
                let index = if initial {
                    self.ids.len()
                } else {
                    self.ids
                        .partition_point(|o| (self.rows[o].birth, *o) < (birth, u))
                };
                first = first.min(index);
                self.ids.insert(index, u);
                self.rows.insert(
                    u,
                    Entry {
                        index,
                        birth,
                        original: None,
                        bounds: [0.; 4],
                        rank: None,
                        command: 0,
                        ink: usize::MAX,
                    },
                );
            }
            reorder |= had_ranks && (first < self.ids.len() || !discarded.is_empty());
        }
        for delta in seq {
            match delta {
                Change::Retain(n) => pos += n as usize,
                Change::Removed(n) => {
                    let at = if self.reverse {
                        self.ids.len() - pos - n as usize
                    } else {
                        pos
                    };
                    first = first.min(at);
                    for u in self.ids.drain(at..at + n as usize) {
                        let old = self.rows.remove(&u).unwrap();
                        self.ranks -= usize::from(old.rank.is_some());
                        discarded.push(old.ink);
                    }
                }
                Change::Added(mut v) => {
                    let at = if self.reverse {
                        v.reverse();
                        self.ids.len() - pos
                    } else {
                        pos
                    };
                    first = first.min(at);
                    let len = v.len();
                    self.rows.reserve(len);
                    let incoming = v.into_iter().map(|v| {
                        let raw = buf(v);
                        let (birth, uuid) = if self.model == A {
                            (
                                u32::from_le_bytes(raw[..4].try_into().unwrap()),
                                &raw[4..20],
                            )
                        } else {
                            (0, &raw[..16])
                        };
                        let u = Uuid::from_slice(uuid).unwrap();
                        if !initial {
                            dirty.insert(u);
                        }
                        assert!(
                            self.rows
                                .insert(
                                    u,
                                    Entry {
                                        index: 0,
                                        birth,
                                        original: (self.model == A).then_some(raw),
                                        bounds: [0.; 4],
                                        rank: None,
                                        command: 0,
                                        ink: usize::MAX
                                    }
                                )
                                .is_none()
                        );
                        u
                    });
                    self.ids.splice(at..at, incoming);
                    pos += len;
                }
            }
        }
        for i in first..self.ids.len() {
            self.rows.get_mut(&self.ids[i]).unwrap().index = i;
        }
        let changed = if initial {
            self.ids.clone()
        } else {
            dirty.retain(|u| self.rows.contains_key(u));
            let mut changed: Vec<_> = dirty.into_iter().collect();
            changed.sort_unstable_by_key(|u| self.rows[u].index);
            changed
        };
        let txn = self.doc.transact();
        let mut batch = Vec::with_capacity(changed.len());
        for &u in &changed {
            let words = self.words(&txn, u);
            let rank = number(self.field(&txn, &key(u), ORDER)).map(|x| x as i64);
            let row = self.rows.get_mut(&u).unwrap();
            self.next
                .set(self.next.get().max(row.birth.checked_add(1).unwrap()));
            row.bounds = stroke::bounds(&words);
            if row.rank != rank {
                self.ranks =
                    self.ranks + usize::from(rank.is_some()) - usize::from(row.rank.is_some());
                row.rank = rank;
                reorder = true;
            }
            if row.ink != usize::MAX {
                discarded.push(row.ink);
            }
            batch.push(words);
        }
        discarded.sort_unstable();
        for &i in discarded.iter().rev() {
            self.ink.remove(i);
            self.physical.remove(i);
        }
        if let Some(&start) = discarded.first() {
            for i in start..self.physical.len() {
                self.rows.get_mut(&self.physical[i]).unwrap().ink = i;
            }
        }
        for &u in &changed {
            self.rows.get_mut(&u).unwrap().ink = self.physical.len();
            self.physical.push(u);
        }
        self.ink
            .extend(&batch.iter().map(|w| Some(w.as_slice())).collect::<Vec<_>>());
        self.ink.clear_staged();
        self.ink.take_clears();
        // Explicit ranks use a UUID tie break. Batch inserts normally extend
        // an already sorted tail, including the first insert after a reorder.
        let order = |u: &Uuid| {
            let r = &self.rows[u];
            (
                r.rank.unwrap_or(if self.inline || self.model == A {
                    r.birth as i64
                } else {
                    r.index as i64
                }),
                *u,
            )
        };
        let mut start = first;
        if reorder
            && first == self.draw.len()
            && self.ids.len() == first + 1
            && changed.len() == 1
        {
            let u = self.ids[first];
            start = self.draw.partition_point(|o| order(o) < order(&u));
            self.draw.insert(start, u);
        } else if reorder {
            self.draw.clone_from(&self.ids);
            self.draw.sort_by_key(order);
            start = 0;
        } else if self.ranks == 0 {
            self.draw.truncate(first);
            self.draw.extend_from_slice(&self.ids[first..]);
        }
        // Ink slots are physical. Ordered ranges point to the live LOD records.
        self.commands.truncate(start);
        for i in start..self.draw.len() {
            let row = self.rows.get_mut(&self.draw[i]).unwrap();
            row.command = i;
            self.commands.push(std::array::from_fn(|k| {
                self.ink.stroke_range(row.ink, k).unwrap()
            }));
        }
        for u in &changed {
            let row = &self.rows[u];
            if row.command < start {
                self.commands[row.command] =
                    std::array::from_fn(|k| self.ink.stroke_range(row.ink, k).unwrap());
            }
        }
    }
    fn hydrate(&mut self) {
        let txn = self.doc.transact();
        if self.inline {
            self.changes.lock().unwrap().dirty.extend(
                self.maps[GEO]
                    .iter(&txn)
                    .map(|(k, _)| Uuid::parse_str(k).unwrap()),
            );
        } else {
            self.changes
                .lock()
                .unwrap()
                .seq
                .push(Change::Added(self.seq.iter(&txn).collect()));
        }
        drop(txn);
        self.refresh();
        self.watch();
    }
    fn encode(&self, sv: &StateVector) -> Vec<u8> {
        self.doc.transact().encode_state_as_update_v1(sv)
    }
    fn save(&self) -> Vec<u8> {
        let mut encoder = EncoderV1::new();
        encoder.write_all(myelin_core::doc::Document::FORMAT);
        self.doc
            .transact()
            .encode_state_as_update(&StateVector::default(), &mut encoder);
        encoder.to_vec()
    }
    fn raw(&self, bytes: &[u8]) {
        self.doc
            .transact_mut_with("remote")
            .apply_update(Update::decode_v1(bytes).unwrap())
            .unwrap();
    }
    fn receive(&mut self, bytes: &[u8]) {
        self.raw(bytes);
        self.refresh();
    }
    fn load(model: Model, bytes: &[u8]) -> Self {
        let mut d = Self::new(model);
        d.raw(
            bytes
                .strip_prefix(myelin_core::doc::Document::FORMAT)
                .unwrap(),
        );
        d.hydrate();
        d
    }
}

fn offset(x: u32, y: u32) -> Any {
    Any::Buffer(bytemuck::bytes_of(&[x as f32, y as f32]).into())
}
fn color(c: u8) -> Any {
    Any::from(c as f64)
}
fn edit(
    a: &mut Canvas,
    b: &mut Canvas,
    out: &mut Metrics,
    keys: [&'static str; 3],
    f: impl FnOnce(&Canvas),
) {
    let sv = a.doc.transact().state_vector();
    let start = Instant::now();
    f(a);
    a.refresh();
    out.insert(keys[0], ms(start));
    let bytes = a.encode(&sv);
    out.insert(keys[1], bytes.len() as f64);
    let start = Instant::now();
    b.receive(&bytes);
    out.insert(keys[2], ms(start));
    assert_eq!(a.draw, b.draw);
}
include!("churn.rs");

pub fn run(model: &str, n: usize, p: usize, f: usize, out: &mut Metrics) {
    let model = match model {
        "A" => A,
        "B" => B,
        "C" => C,
        _ => panic!(),
    };
    let bytes = if let Ok(file) = std::env::var("SNAP_IN") {
        std::fs::read(file).unwrap()
    } else {
        let start = Instant::now();
        let mut d = Canvas::new(model);
        for i in 0..n {
            d.add(id(i), &points(i, p, 0.));
        }
        d.hydrate();
        out.insert("build_ms", ms(start));
        if let Ok(track) = std::env::var("CHURN") {
            d.churn(n, p, f, track == "1", out);
            return;
        }
        let mut history = d.history();
        if f != 0 {
            let ids = &(n - n * f / 100..n).map(id).collect::<Vec<_>>();
            for (field, v, k) in [
                (POS, offset(8, 4), "move_bulk_ms"),
                (COLOR, color(2), "color_bulk_ms"),
            ] {
                history.reset();
                let start = Instant::now();
                d.set(ids, field, v);
                d.refresh();
                out.insert(k, ms(start));
            }
        }
        let start = Instant::now();
        let bytes = d.save();
        out.insert("save_ms", ms(start));
        out.insert("bytes", bytes.len() as f64);
        if let Ok(file) = std::env::var("SNAP_OUT") {
            std::fs::write(file, bytes).unwrap();
            return;
        }
        bytes
    };
    let start = Instant::now();
    let mut a = Canvas::load(model, &bytes);
    out.insert("load_ms", ms(start));
    mem(out, "loaded");
    let mut b = Canvas::load(model, &bytes);
    drop(bytes);
    mem(out, "peer");
    let mut h = a.history();
    let last = id(n - 1);
    let ids: Vec<_> = (n - 100..n).map(id).collect();
    let (x, y) = if f == 0 { (4, 2) } else { (12, 6) };
    let appended = points(n, p, 0.);
    let mut replacement = points(n - 1, p, 2.);
    macro_rules! step {
        ($name:literal,$op:expr) => {{
            h.reset();
            edit(
                &mut a,
                &mut b,
                out,
                [
                    concat!($name, "_ms"),
                    concat!($name, "_bytes"),
                    concat!($name, "_remote_ms"),
                ],
                $op,
            );
        }};
    }
    step!("append", |d| d.add(id(n), &appended));
    step!("move", |d| d.set(&ids, POS, offset(x, y)));
    step!("color", |d| d.set(&ids, COLOR, color(3)));
    step!("replace", |d| d.set(
        &[last],
        GEO,
        record(last, &replacement, false)
    ));
    replacement.truncate(3 * p / 4);
    step!("erase", |d| d.set(
        &[last],
        GEO,
        record(last, &replacement, false)
    ));
    let check = |d: &Canvas| {
        let w = d.words(&d.doc.transact(), last);
        assert_eq!(w.len(), replacement.len());
        for (word, source) in w.iter().zip(&replacement) {
            let ([sx, sy, r], _, cont) = stroke::unpack(*source);
            assert_eq!(
                *word,
                stroke::pack([sx + x as f32, sy + y as f32, r], 3, cont)
            );
        }
    };
    check(&a);
    check(&b);
    mem(out, "history");
    out.insert("before_delete_bytes", a.save().len() as f64);
    step!("delete", |d| d.delete(n - 100, 100));
    assert_eq!(a.rows.len(), n - 99);
    mem(out, "delete");
    out.insert("deleted_bytes", a.save().len() as f64);
    step!("undo", |_| assert!(h.undo_blocking()));
    check(&a);
    check(&b);
    mem(out, "undo");
    step!("redo", |_| assert!(h.redo_blocking()));
    for d in [&a, &b] {
        assert_eq!(d.rows.len(), n - 99);
        assert_eq!(d.draw.last(), Some(&id(n)));
    }
    mem(out, "redo");
    h.clear_undo();
    h.clear_redo();
    mem(out, "cleared");
    out.insert("cleared_bytes", a.save().len() as f64);
    // Profile order changes separately from ordinary property updates.
    step!("front", |d| d.set(
        &[id(0)],
        ORDER,
        Any::from((n + 10) as f64)
    ));
    assert_eq!(b.draw.last(), Some(&id(0)));
    step!("after_order", |d| d.add(id(n + 1), &appended));
    assert_eq!(a.draw.last(), Some(&id(0)));
}

fn compare(a: &Canvas, b: &Canvas) {
    assert_eq!(a.draw, b.draw);
    assert_eq!(a.draw.len(), a.rows.len());
    assert_eq!(a.ids.len(), a.rows.len());
    for d in [a, b] {
        assert_eq!(d.commands.len(), d.draw.len());
        for (i, u) in d.draw.iter().enumerate() {
            let row = &d.rows[u];
            assert_eq!(row.command, i);
            for k in 0..4 {
                assert_eq!(d.commands[i][k], d.ink.stroke_range(row.ink, k).unwrap());
            }
        }
    }
    for u in &a.draw {
        assert_eq!(
            a.words(&a.doc.transact(), *u),
            b.words(&b.doc.transact(), *u)
        );
        assert_eq!(a.rows[u].bounds, b.rows[u].bounds);
        for field in [POS, COLOR, ANCHOR, ORDER] {
            assert_eq!(
                a.field(&a.doc.transact(), &key(*u), field),
                b.field(&b.doc.transact(), &key(*u), field)
            );
        }
    }
}
pub fn check() {
    for model in [A, B, C] {
        for case in 0..8 {
            let base = Canvas::new(model);
            for i in 0..4 {
                base.add(id(i), &points(i, 12, 0.));
            }
            let bytes = base.save();
            let mut a = Canvas::load(model, &bytes);
            let mut b = Canvas::load(model, &bytes);
            let u = id(1);
            let mut h = a.history();
            match case {
                0 => {
                    a.set(&[u], POS, offset(4, 2));
                    b.set(&[u], COLOR, color(3));
                }
                1 => {
                    a.set(&[u], GEO, record(u, &points(1, 7, 3.), false));
                    b.set(&[u], GEO, record(u, &points(1, 9, 4.), false));
                }
                2 => {
                    a.delete(1, 1);
                    b.set(&[u], GEO, record(u, &points(1, 8, 3.), false));
                }
                3 => {
                    a.delete(1, 1);
                    b.set(&[u], POS, offset(1, 2));
                }
                4 => {
                    a.set(&[u], ORDER, Any::from(9.));
                    b.set(&[u], ORDER, Any::from(-1.));
                }
                5 => {
                    a.set(&[u], ANCHOR, Any::from(key(id(0))));
                    b.set(&[u], POS, offset(2, 3));
                }
                6 => {
                    a.add(id(4), &points(4, 12, 0.));
                    b.add(id(5), &points(5, 12, 0.));
                }
                _ => {
                    a.set(&[u], GEO, record(u, &points(1, 8, 1.), false));
                    b.set(&[u], COLOR, color(3));
                }
            }
            a.refresh();
            b.refresh();
            let left = a.encode(&b.doc.transact().state_vector());
            let right = b.encode(&a.doc.transact().state_vector());
            a.receive(&right);
            b.receive(&left);
            b.receive(&left);
            compare(&a, &b);
            compare(&a, &Canvas::load(model, &a.save()));
            match case {
                0 => {
                    let ([x, y, _], c, _) = stroke::unpack(a.words(&a.doc.transact(), u)[0]);
                    assert_eq!((x, y, c), (244.25, 2.75, 3));
                    assert!(h.undo_blocking());
                    a.refresh();
                    assert_eq!(stroke::unpack(a.words(&a.doc.transact(), u)[0]).1, 3);
                }
                1 => assert!(matches!(a.words(&a.doc.transact(), u).len(), 7 | 9)),
                2 | 3 => assert!(!a.rows.contains_key(&u)),
                4 => assert!(a.draw.first() == Some(&u) || a.draw.last() == Some(&u)),
                5 => {
                    assert!(a.field(&a.doc.transact(), &key(u), ANCHOR).is_some());
                    assert!(a.field(&a.doc.transact(), &key(u), POS).is_some());
                }
                6 => assert_eq!(a.rows.len(), 6),
                _ => {
                    let words = a.words(&a.doc.transact(), u);
                    assert_eq!(words.len(), 8);
                    assert_eq!(stroke::unpack(words[0]).1, 3);
                }
            }
        }
        for field in [POS, GEO, ORDER] {
            let mut a = Canvas::new(model);
            for i in 0..4 {
                a.add(id(i), &points(i, 12, 0.));
            }
            a.hydrate();
            let u = id(2);
            a.set(
                &[u],
                field,
                match field {
                    POS => offset(8, 4),
                    GEO => record(u, &points(2, 9, 0.), false),
                    _ => Any::from(-2.),
                },
            );
            a.refresh();
            let mut b = Canvas::load(model, &a.save());
            let mut h = a.history();
            a.delete(2, 1);
            a.refresh();
            b.set(
                &[u],
                field,
                match field {
                    POS => offset(1, 2),
                    GEO => record(u, &points(2, 8, 0.), false),
                    _ => Any::from(9.),
                },
            );
            b.refresh();
            let left = a.encode(&b.doc.transact().state_vector());
            let right = b.encode(&a.doc.transact().state_vector());
            a.receive(&right);
            b.receive(&left);
            assert!(!a.rows.contains_key(&u));
            compare(&a, &b);
            let orphan =
                a.model != B && a.maps[field].get(&a.doc.transact(), &key(u)).is_some();
            assert!(h.undo_blocking());
            a.refresh();
            let update = a.encode(&b.doc.transact().state_vector());
            b.receive(&update);
            compare(&a, &b);
            compare(&b, &Canvas::load(model, &b.save()));
            assert!(b.rows.contains_key(&u));
            if field == GEO {
                assert_eq!(a.words(&a.doc.transact(), u).len(), 8);
            }
            println!(
                "{model:?} delete vs {} orphan={} restored_len={}",
                FIELDS[field],
                orphan,
                a.words(&a.doc.transact(), u).len()
            );
            assert!(h.redo_blocking());
            a.refresh();
            let update = a.encode(&b.doc.transact().state_vector());
            b.receive(&update);
            compare(&a, &b);
            assert!(!b.rows.contains_key(&u));
        }
        println!("{model:?} passed");
    }
}
