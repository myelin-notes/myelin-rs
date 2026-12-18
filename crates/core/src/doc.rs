mod anchors;
mod autoformat;
mod nodes;
mod tables;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex},
};

use crate::{
    anchor::Ink,
    block::{
        self, Blobs, Block, BlockId, BlockKind, Id, OutputEdit, OutputPlacement, OutputSource,
        Page, Sizing,
    },
    code::RunOutput,
    node::Node,
    stroke,
};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, DeepObservable, Doc, In, Map, MapPrelim, MapRef, Out,
    ReadTxn, StateVector, Transact, TransactionMut,
    error::Error,
    types::{Change, Event, Events, PathSegment},
    undo::{Options as UndoOptions, UndoManager},
    updates::decoder::Decode,
};

pub use crate::anchor::Anchor;
pub use autoformat::Autoformat;

pub type LayerId = Id;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ElementHandle {
    Block(BlockId),
    Stroke {
        layer: LayerId,
        index: u32,
    },
    /// A stroke anchored to a page's text, by its stable id.
    Ink {
        page: BlockId,
        id: Id,
    },
}

pub struct Layer {
    pub id: LayerId,
    pub order: f64,
    pub visible: bool,
    key: Arc<str>,
    epoch: u64,
    stroke_bounds: Vec<[f32; 4]>,
    removed: Vec<u32>,
    moved: Vec<MovedStroke>,
    blocks: Vec<Block>,
}

/// A local stroke removal that was a pure move: the stroke came back as entry `to`, shifted by `by` (whole 1/16 units, so its
/// packed records shift exactly), and caches of its old records can be shifted rather than rebuilt.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovedStroke {
    /// Position in `Layer::removed`.
    pub removal: usize,
    pub to: u32,
    pub by: [i32; 2],
}

impl Layer {
    /// Entries in the layer's stroke array, including malformed ones.
    pub fn strokes(&self) -> u32 {
        self.stroke_bounds.len() as u32
    }

    /// Per array entry: min x, min y, max x, max y including point radius; NaN for malformed entries.
    pub fn stroke_bounds(&self) -> &[[f32; 4]] {
        &self.stroke_bounds
    }

    /// Array indices of removals, local and remote, in order; reset when the layer is rebuilt from yrs.
    pub fn removed(&self) -> &[u32] {
        &self.removed
    }

    /// Ordered by `removal`; reset with `removed`.
    pub fn moved(&self) -> &[MovedStroke] {
        &self.moved
    }

    /// Changes when the layer is rebuilt from yrs; per-stroke caches of it are stale then.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

const REMOTE: &str = "remote";

/// Remote changes collected by the deep observer, applied to the caches after the update commits.
#[derive(Default)]
struct Pending {
    /// Layers added, removed, or with their `strokes`/`blocks` collection replaced.
    layers: HashSet<Arc<str>>,
    meta: HashSet<Arc<str>>,
    strokes: Vec<(Arc<str>, Vec<Change>)>,
    blocks: HashSet<(Arc<str>, Arc<str>)>,
    nodes: HashMap<(Arc<str>, Arc<str>), Dirty>,
}

/// Which of a page's nodes a remote update touched, by array index.
enum Dirty {
    All,
    Some(BTreeSet<usize>),
}

impl Pending {
    fn record(&mut self, txn: &TransactionMut, events: &Events) {
        for e in events.iter() {
            let path = e.path();
            let key = |i: usize| match path.get(i) {
                Some(PathSegment::Key(k)) => Some(k.clone()),
                _ => None,
            };
            let (Some(layer), field) = (key(0), key(1)) else {
                if let Event::Map(m) = e {
                    self.layers.extend(m.keys(txn).keys().cloned());
                }
                continue;
            };
            match (e, field.as_deref(), key(2)) {
                (Event::Map(m), None, _) => {
                    if m.keys(txn)
                        .keys()
                        .any(|k| matches!(&**k, "strokes" | "blocks"))
                    {
                        self.layers.insert(layer.clone());
                    }
                    self.meta.insert(layer);
                }
                (Event::Array(a), Some("strokes"), None) => {
                    self.strokes.push((layer, a.delta(txn).to_vec()))
                }
                (Event::Map(m), Some("blocks"), None) => self
                    .blocks
                    .extend(m.keys(txn).keys().map(|k| (layer.clone(), k.clone()))),
                (_, Some("blocks"), Some(b)) if key(3).as_deref() == Some("nodes") => {
                    let d = self
                        .nodes
                        .entry((layer, b))
                        .or_insert_with(|| Dirty::Some(BTreeSet::new()));
                    match (path.get(4), &mut *d) {
                        (Some(PathSegment::Index(i)), Dirty::Some(set)) => {
                            drop(set.insert(*i as usize))
                        }
                        (Some(PathSegment::Index(_)), Dirty::All) => {}
                        _ => *d = Dirty::All,
                    }
                }
                (_, Some("blocks"), Some(b)) => drop(self.blocks.insert((layer, b))),
                _ => {}
            }
        }
    }
}

pub struct Document {
    doc: Doc,
    root: MapRef,
    layers: Vec<Layer>,
    counter: u32,
    epoch: u64,
    blocks_rev: u64,
    node_rev: u64,
    /// Array indices of malformed entries in each page's nodes array, which the cache leaves out.
    skips: HashMap<BlockId, Vec<u32>>,
    pending: Arc<Mutex<Pending>>,
    undo: HashMap<BlockId, UndoManager<()>>,
    /// Frame-local origin of each anchored element, resolved by the editor from the page layout.
    origins: HashMap<Id, [f32; 2]>,
    pub blobs: Blobs,
}

fn undo_manager() -> UndoManager<()> {
    let now = || {
        web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    };
    UndoManager::with_options(UndoOptions {
        capture_timeout_millis: 500,
        tracked_origins: HashSet::new(),
        capture_transaction: None,
        timestamp: Arc::new(now),
        init_undo_stack: Vec::new(),
        init_redo_stack: Vec::new(),
    })
}

fn number(v: Option<Out>) -> Option<f64> {
    match v {
        Some(Out::Any(Any::Number(n))) => n.as_f64(),
        _ => None,
    }
}

fn stroke_bytes(v: &Out) -> Option<&[u8]> {
    match v {
        Out::Any(Any::Buffer(b)) if b.len() >= 16 && b.len() % 8 == 0 => Some(b),
        _ => None,
    }
}

fn parse_stroke(v: Out) -> Option<Vec<[u32; 2]>> {
    stroke_bytes(&v).map(bytemuck::pod_collect_to_vec)
}

// Arc'd buffers are almost always 8-aligned, so this rarely needs the copy.
fn stroke_bounds(v: &Out) -> [f32; 4] {
    match stroke_bytes(v).map(bytemuck::try_cast_slice) {
        Some(Ok(l0)) => stroke::bounds(l0),
        Some(Err(_)) => stroke::bounds(&parse_stroke(v.clone()).unwrap()),
        None => [f32::NAN; 4],
    }
}

fn stroke_array(txn: &impl ReadTxn, layer: &MapRef) -> Option<ArrayRef> {
    match layer.get(txn, "strokes") {
        Some(Out::YArray(a)) => Some(a),
        _ => None,
    }
}

fn layer_meta(txn: &impl ReadTxn, m: &MapRef) -> (f64, bool) {
    (
        number(m.get(txn, "order")).unwrap_or(0.0),
        !matches!(m.get(txn, "visible"), Some(Out::Any(Any::Bool(false)))),
    )
}

fn parse_layer(
    txn: &impl ReadTxn,
    key: Arc<str>,
    id: LayerId,
    m: &MapRef,
    epoch: u64,
    max_counter: &mut Option<u32>,
    skips: &mut HashMap<BlockId, Vec<u32>>,
) -> Layer {
    let stroke_bounds = stroke_array(txn, m).map_or(Vec::new(), |a| {
        a.iter(txn).map(|v| stroke_bounds(&v)).collect()
    });
    let mut blocks = Vec::new();
    if let Some(Out::YMap(em)) = m.get(txn, "blocks") {
        for (eid, v) in em.iter(txn) {
            let Out::YMap(e) = v else { continue };
            let Ok(eid) = eid.parse::<BlockId>() else {
                continue;
            };
            if let Some(el) = block::parse(txn, eid, &e, skips) {
                *max_counter = (*max_counter).max(Some(eid.counter));
                blocks.push(el);
            }
        }
        blocks.sort_by_key(|e| e.id);
    }
    let (order, visible) = layer_meta(txn, m);
    Layer {
        id,
        order,
        visible,
        key,
        epoch,
        stroke_bounds,
        removed: Vec::new(),
        moved: Vec::new(),
        blocks,
    }
}

fn read_strokes(txn: &impl ReadTxn, layer: &MapRef, from: usize) -> Vec<Vec<[u32; 2]>> {
    let Some(arr) = stroke_array(txn, layer) else {
        return Vec::new();
    };
    (from as u32..arr.len(txn))
        .filter_map(|i| arr.get(txn, i))
        .filter_map(parse_stroke)
        .collect()
}

fn blob_bytes(l0: &[[u32; 2]]) -> Any {
    Any::Buffer(Arc::from(bytemuck::cast_slice::<_, u8>(l0)))
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

impl Document {
    pub fn new() -> Self {
        let doc = Doc::new();
        let root = doc.get_or_insert_map("layers");
        let pending = Arc::new(Mutex::new(Pending::default()));
        let sink = pending.clone();
        root.observe_deep("cache", move |txn, events| {
            if txn
                .origin()
                .is_some_and(|o| o.as_ref() == REMOTE.as_bytes())
            {
                sink.lock().unwrap().record(txn, events);
            }
        });
        Self {
            doc,
            root,
            layers: Vec::new(),
            counter: 0,
            epoch: 0,
            blocks_rev: 0,
            node_rev: 0,
            skips: HashMap::new(),
            pending,
            undo: HashMap::new(),
            origins: HashMap::new(),
            blobs: Blobs::default(),
        }
    }

    pub fn load(bytes: &[u8]) -> Result<Self, Error> {
        let mut doc = Self::new();
        doc.apply_update(bytes)?;
        Ok(doc)
    }

    pub fn encode(&self) -> Vec<u8> {
        self.doc
            .transact()
            .encode_state_as_update_v1(&StateVector::default())
    }

    pub fn apply_update(&mut self, update: &[u8]) -> Result<(), Error> {
        let update = yrs::Update::decode_v1(update)?;
        self.doc.transact_mut_with(REMOTE).apply_update(update)?;
        let p = std::mem::take(&mut *self.pending.lock().unwrap());
        let txn = self.doc.transact();
        let mut rebuild = p.layers;
        let node_dirty = p.nodes;
        let blocks_seen = p.blocks.clone();
        let (mut shifted, mut blocks_changed) = (false, false);
        for (key, ops) in &p.strokes {
            let Some(l) = self.layers.iter_mut().find(|l| l.key == *key) else {
                continue;
            };
            if rebuild.contains(key) {
                continue;
            }
            let mut i = 0;
            for op in ops {
                match op {
                    Change::Retain(n) => i += *n as usize,
                    Change::Removed(n) => {
                        let n = (*n as usize).min(l.stroke_bounds.len().saturating_sub(i));
                        l.stroke_bounds.drain(i..i + n);
                        l.removed.extend(std::iter::repeat_n(i as u32, n));
                        shifted |= n > 0;
                    }
                    // ponytail: an insert below existing strokes (concurrent appends) rebuilds that layer; splice into Ink if it shows up in profiles.
                    Change::Added(v) if i == l.stroke_bounds.len() => {
                        l.stroke_bounds.extend(v.iter().map(stroke_bounds));
                        i += v.len();
                    }
                    Change::Added(_) => {
                        rebuild.insert(key.clone());
                        break;
                    }
                }
            }
        }
        let mut max_counter = None;
        // Bumped before rebuilding so rebuilt layers carry a fresh epoch.
        self.epoch += (shifted || !rebuild.is_empty()) as u64;
        for key in &rebuild {
            let old = self
                .layers
                .iter()
                .position(|l| l.key == *key)
                .map(|i| self.layers.remove(i));
            blocks_changed = true;
            let (Some(Out::YMap(m)), Ok(id)) =
                (self.root.get(&txn, key), key.parse::<LayerId>())
            else {
                continue;
            };
            max_counter = max_counter.max(Some(id.counter));
            let mut layer = parse_layer(
                &txn,
                key.clone(),
                id,
                &m,
                self.epoch,
                &mut max_counter,
                &mut self.skips,
            );
            for b in &mut layer.blocks {
                if let BlockKind::Page(p) = &mut b.kind {
                    let was = old
                        .as_ref()
                        .and_then(|o| o.blocks.iter().find(|ob| ob.id == b.id));
                    let was = match was.map(|b| &b.kind) {
                        Some(BlockKind::Page(op)) => op.nodes.as_slice(),
                        _ => &[],
                    };
                    stamp(&mut self.node_rev, was, &mut p.nodes);
                }
            }
            self.layers.push(layer);
        }
        for key in p.meta.iter().filter(|k| !rebuild.contains(*k)) {
            let (Some(l), Some(Out::YMap(m))) = (
                self.layers.iter_mut().find(|l| l.key == *key),
                self.root.get(&txn, key),
            ) else {
                continue;
            };
            (l.order, l.visible) = layer_meta(&txn, &m);
        }
        for (key, bkey) in p.blocks.iter().filter(|(k, _)| !rebuild.contains(k)) {
            let (Some(l), Ok(bid)) = (
                self.layers.iter_mut().find(|l| l.key == *key),
                bkey.parse::<BlockId>(),
            ) else {
                continue;
            };
            let parsed = match self.root.get(&txn, key) {
                Some(Out::YMap(m)) => match m.get(&txn, "blocks") {
                    Some(Out::YMap(bm)) => match bm.get(&txn, bkey) {
                        Some(Out::YMap(e)) => block::parse(&txn, bid, &e, &mut self.skips),
                        _ => None,
                    },
                    _ => None,
                },
                _ => None,
            };
            blocks_changed = true;
            let mut parsed = parsed;
            if let Some(Block {
                kind: BlockKind::Page(p),
                ..
            }) = &mut parsed
            {
                let was = match l.blocks.iter().find(|b| b.id == bid).map(|b| &b.kind) {
                    Some(BlockKind::Page(op)) => op.nodes.as_slice(),
                    _ => &[],
                };
                stamp(&mut self.node_rev, was, &mut p.nodes);
            }
            match (l.blocks.binary_search_by_key(&bid, |b| b.id), parsed) {
                (Ok(i), Some(b)) => l.blocks[i] = b,
                (Ok(i), None) => drop(l.blocks.remove(i)),
                (Err(i), Some(b)) => {
                    max_counter = max_counter.max(Some(bid.counter));
                    l.blocks.insert(i, b);
                }
                (Err(_), None) => {}
            }
        }
        drop(txn);
        let node_pages: Vec<_> = node_dirty
            .into_iter()
            .filter(|(k, _)| !rebuild.contains(&k.0) && !blocks_seen.contains(k))
            .collect();
        for ((key, bkey), dirty) in node_pages {
            let (Some(l), Ok(bid)) = (
                self.layers.iter().find(|l| l.key == key),
                bkey.parse::<BlockId>(),
            ) else {
                continue;
            };
            let layer = l.id;
            let all = match dirty {
                Dirty::All => true,
                Dirty::Some(set) => !self.reread_some(layer, bid, &set),
            };
            if all {
                blocks_changed |= self.reread_all(layer, bid);
            } else {
                blocks_changed = true;
            }
        }
        // New ids must sort above loaded blocks, which is also their z-order.
        if let Some(c) = max_counter {
            self.counter = self.counter.max(c + 1);
        }
        self.blocks_rev += blocks_changed as u64;
        self.relocate();
        self.sort();
        Ok(())
    }

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// Bumps when a remote update shifts stroke indices or rebuilds a layer; stroke handles from before are stale then.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    fn layer_map(&self, id: LayerId) -> Option<MapRef> {
        match self.root.get(&self.doc.transact(), &id.to_string()) {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        }
    }

    fn sort(&mut self) {
        self.layers
            .sort_by(|a, b| a.order.total_cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    }

    pub fn client_id(&self) -> u64 {
        self.doc.client_id().get()
    }

    fn new_id(&mut self) -> Id {
        self.counter += 1;
        Id {
            client: self.client_id(),
            counter: self.counter - 1,
        }
    }

    pub fn add_layer(&mut self) -> LayerId {
        let id = self.new_id();
        let order = self.layers.last().map_or(0.0, |l| l.order + 1.0);
        let layer = MapPrelim::from_iter([
            ("order", In::from(Any::from(order))),
            ("visible", In::from(Any::from(true))),
            ("strokes", In::from(ArrayPrelim::default())),
            ("blocks", In::from(MapPrelim::default())),
        ]);
        let key: Arc<str> = id.to_string().into();
        self.root
            .insert(&mut self.doc.transact_mut(), key.clone(), layer);
        self.layers.push(Layer {
            id,
            order,
            visible: true,
            key,
            epoch: self.epoch,
            stroke_bounds: Vec::new(),
            removed: Vec::new(),
            moved: Vec::new(),
            blocks: Vec::new(),
        });
        id
    }

    pub fn remove_layer(&mut self, id: LayerId) {
        self.root
            .remove(&mut self.doc.transact_mut(), &id.to_string());
        let before = self.layers.len();
        self.layers.retain(|l| l.id != id);
        self.blocks_rev += (self.layers.len() != before) as u64;
    }

    /// `index` = position in bottom->top order after the move.
    // shortcut: f64 midpoints run out of precision after ~50 repeated inserts between the same pair; renormalise orders then.
    pub fn move_layer(&mut self, id: LayerId, index: usize) {
        let (Some(map), Some(pos)) = (
            self.layer_map(id),
            self.layers.iter().position(|l| l.id == id),
        ) else {
            return;
        };
        let others: Vec<f64> = self
            .layers
            .iter()
            .filter(|l| l.id != id)
            .map(|l| l.order)
            .collect();
        let index = index.min(others.len());
        let order = match (index.checked_sub(1).map(|i| others[i]), others.get(index)) {
            (Some(lo), Some(hi)) => (lo + hi) / 2.0,
            (Some(lo), None) => lo + 1.0,
            (None, Some(hi)) => hi - 1.0,
            (None, None) => return,
        };
        map.insert(&mut self.doc.transact_mut(), "order", order);
        self.layers[pos].order = order;
        self.sort();
    }

    /// Moves one step up (`delta > 0`) or down the stack; a no-op at either end.
    pub fn shift_layer(&mut self, id: LayerId, delta: isize) {
        let Some(pos) = self.layers.iter().position(|l| l.id == id) else {
            return;
        };
        let to = (pos as isize + delta).clamp(0, self.layers.len() as isize - 1) as usize;
        if to != pos {
            self.move_layer(id, to);
        }
    }

    pub fn toggle_visible(&mut self, id: LayerId) {
        if let Some(l) = self.layers.iter().find(|l| l.id == id) {
            self.set_visible(id, !l.visible);
        }
    }

    pub fn set_visible(&mut self, id: LayerId, visible: bool) {
        let (Some(map), Some(layer)) = (
            self.layer_map(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return;
        };
        map.insert(&mut self.doc.transact_mut(), "visible", visible);
        layer.visible = visible;
    }

    pub fn add_stroke(&mut self, id: LayerId, l0: &[[u32; 2]]) {
        let (Some(map), Some(layer)) = (
            self.layer_map(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return;
        };
        let mut txn = self.doc.transact_mut();
        let strokes = match map.get(&txn, "strokes") {
            Some(Out::YArray(a)) => a,
            _ => map.insert(&mut txn, "strokes", ArrayPrelim::default()),
        };
        strokes.push_back(&mut txn, blob_bytes(l0));
        layer.stroke_bounds.push(stroke::bounds(l0));
    }

    /// Moves the strokes at ascending `indices` by `d` and re-adds them on top of the layer in their order, in one transaction;
    /// returns how many moved (malformed ones stay put). `set_rect` per stroke walks the array several times each.
    pub fn translate_strokes(&mut self, id: LayerId, indices: &[u32], d: [f32; 2]) -> u32 {
        let by = d.map(|v| (v * 16.0).round() as i32);
        let d = by.map(|v| v as f32 / 16.0);
        self.readd_strokes(id, indices, Some(by), |p, color| {
            ([p[0] + d[0], p[1] + d[1], p[2]], color)
        })
    }

    /// Recolours the strokes at ascending `indices`, re-adding them on top like `translate_strokes`.
    // ponytail: recolouring raises the strokes above their neighbours; replace in place once the stroke caches track inserts.
    pub fn recolor_strokes(&mut self, id: LayerId, indices: &[u32], color: u8) -> u32 {
        self.readd_strokes(id, indices, None, |p, old| (p, stroke::recolor(old, color)))
    }

    /// `by` marks a pure move, so caches can shift the strokes' records instead of rebuilding them.
    fn readd_strokes(
        &mut self,
        id: LayerId,
        indices: &[u32],
        by: Option<[i32; 2]>,
        map_point: impl Fn(stroke::P3, u8) -> (stroke::P3, u8),
    ) -> u32 {
        let (Some(map), Some(layer)) = (
            self.layer_map(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return 0;
        };
        let mut txn = self.doc.transact_mut();
        let Some(a) = stroke_array(&txn, &map) else {
            return 0;
        };
        let mut want = indices.iter().copied().peekable();
        let mut found: Vec<(u32, Vec<[u32; 2]>)> = Vec::new();
        for (i, v) in a.iter(&txn).enumerate() {
            if want.next_if(|&k| k as usize == i).is_some()
                && let Some(l0) = parse_stroke(v)
            {
                found.push((i as u32, l0));
            }
            if want.peek().is_none() {
                break;
            }
        }
        // Highest first, in runs, so each removal leaves the indices below it valid; `removed` logs them one by one in that order.
        let mut removal = vec![0; found.len()];
        let mut hi = found.len();
        while hi > 0 {
            let mut lo = hi - 1;
            while lo > 0 && found[lo - 1].0 + 1 == found[lo].0 {
                lo -= 1;
            }
            let (start, end) = (found[lo].0, found[hi - 1].0 + 1);
            a.remove_range(&mut txn, start, end - start);
            layer.stroke_bounds.drain(start as usize..end as usize);
            for f in (lo..hi).rev() {
                removal[f] = layer.removed.len();
                layer.removed.push(found[f].0);
            }
            hi = lo;
        }
        let first = layer.stroke_bounds.len() as u32;
        if let Some(by) = by {
            layer
                .moved
                .extend(
                    removal
                        .iter()
                        .enumerate()
                        .rev()
                        .map(|(f, &removal)| MovedStroke {
                            removal,
                            to: first + f as u32,
                            by,
                        }),
                );
        }
        let moved: Vec<Vec<[u32; 2]>> = found
            .into_iter()
            .map(|(_, l0)| {
                l0.iter()
                    .map(|w| {
                        let (p, color, cont) = stroke::unpack(*w);
                        let (p, color) = map_point(p, color);
                        stroke::pack(p, color, cont)
                    })
                    .collect()
            })
            .collect();
        layer
            .stroke_bounds
            .extend(moved.iter().map(|l0| stroke::bounds(l0)));
        let len = a.len(&txn);
        a.insert_range(&mut txn, len, moved.iter().map(|l0| blob_bytes(l0)));
        moved.len() as u32
    }

    /// Removes the strokes at ascending `indices` and adds `added` on top of the layer, in one transaction.
    // ponytail: fragments land on top of the layer instead of where the stroke was; insert in place once the stroke caches track inserts.
    pub fn replace_strokes(&mut self, id: LayerId, indices: &[u32], added: &[Vec<[u32; 2]>]) {
        let (Some(map), Some(layer)) = (
            self.layer_map(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return;
        };
        let mut txn = self.doc.transact_mut();
        let strokes = match map.get(&txn, "strokes") {
            Some(Out::YArray(a)) => a,
            _ if added.is_empty() => return,
            _ => map.insert(&mut txn, "strokes", ArrayPrelim::default()),
        };
        let n = layer.stroke_bounds.len();
        for &i in indices.iter().rev().filter(|&&i| (i as usize) < n) {
            strokes.remove(&mut txn, i);
            layer.stroke_bounds.remove(i as usize);
            layer.removed.push(i);
        }
        layer
            .stroke_bounds
            .extend(added.iter().map(|l0| stroke::bounds(l0)));
        let len = strokes.len(&txn);
        strokes.insert_range(&mut txn, len, added.iter().map(|l0| blob_bytes(l0)));
    }

    /// Does nothing for an out-of-range index.
    pub fn remove_stroke(&mut self, id: LayerId, index: u32) {
        let (Some(map), Some(layer)) = (
            self.layer_map(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return;
        };
        if index as usize >= layer.stroke_bounds.len() {
            return;
        }
        let mut txn = self.doc.transact_mut();
        if let Some(a) = stroke_array(&txn, &map) {
            a.remove(&mut txn, index);
            layer.stroke_bounds.remove(index as usize);
            layer.removed.push(index);
        }
    }

    /// `None` for a missing or malformed entry.
    pub fn stroke(&self, id: LayerId, index: u32) -> Option<Vec<[u32; 2]>> {
        let txn = self.doc.transact();
        parse_stroke(stroke_array(&txn, &self.layer_map(id)?)?.get(&txn, index)?)
    }

    pub fn remove(&mut self, e: &ElementHandle) {
        match e {
            ElementHandle::Block(id) => self.remove_block(*id),
            ElementHandle::Stroke { layer, index } => self.remove_stroke(*layer, *index),
            ElementHandle::Ink { page, id } => self.remove_ink(*page, *id),
        }
    }

    /// [x, y, w, h] in world units; `None` for a missing or malformed element.
    pub fn bounds(&self, e: &ElementHandle) -> Option<[f32; 4]> {
        match e {
            ElementHandle::Block(id) => self.find_block(*id).map(|(_, b)| b.rect),
            ElementHandle::Stroke { layer, index } => {
                let [x0, y0, x1, y1] = *self
                    .layers
                    .iter()
                    .find(|l| l.id == *layer)?
                    .stroke_bounds
                    .get(*index as usize)?;
                [x0, y0, x1, y1].iter().all(|v| v.is_finite()).then_some([
                    x0,
                    y0,
                    x1 - x0,
                    y1 - y0,
                ])
            }
            ElementHandle::Ink { page, id } => {
                let ([ox, oy], ink) = self.ink_origin(*page, *id)?;
                let b = ink.bounds;
                Some([b[0] + ox, b[1] + oy, b[2] - b[0], b[3] - b[1]])
            }
        }
    }

    /// A stroke is translated and uniformly scaled onto `rect`, then re-added on top of its layer, so the returned handle has a new index.
    pub fn set_rect(&mut self, e: &ElementHandle, rect: [f32; 4]) -> Option<ElementHandle> {
        match e {
            ElementHandle::Block(id) => {
                self.set_block_rect(*id, rect);
                Some(e.clone())
            }
            ElementHandle::Stroke { layer, index } => {
                let map = stroke::remap(self.bounds(e)?, rect);
                let moved: Vec<_> = self
                    .stroke(*layer, *index)?
                    .iter()
                    .map(|w| {
                        let (p, color, cont) = stroke::unpack(*w);
                        stroke::pack(map(p), color, cont)
                    })
                    .collect();
                self.remove_stroke(*layer, *index);
                self.add_stroke(*layer, &moved);
                let index = self.layers.iter().find(|l| l.id == *layer)?.strokes() - 1;
                Some(ElementHandle::Stroke {
                    layer: *layer,
                    index,
                })
            }
            ElementHandle::Ink { page, id } => {
                let ([ox, oy], ink) = self.ink_origin(*page, *id)?;
                let b = ink.bounds;
                let map = stroke::remap(
                    [b[0], b[1], b[2] - b[0], b[3] - b[1]],
                    [rect[0] - ox, rect[1] - oy, rect[2], rect[3]],
                );
                let points: Vec<_> = ink
                    .points
                    .iter()
                    .map(|w| {
                        let (p, color, cont) = stroke::unpack(*w);
                        stroke::pack(map(p), color, cont)
                    })
                    .collect();
                self.set_ink_points(*page, *id, points);
                Some(e.clone())
            }
        }
    }

    pub fn strokes(&self, id: LayerId, from: usize) -> Vec<Vec<[u32; 2]>> {
        self.layer_map(id)
            .map_or(Vec::new(), |m| read_strokes(&self.doc.transact(), &m, from))
    }
}

impl Document {
    pub fn blocks(&self, layer: LayerId) -> &[Block] {
        self.layers
            .iter()
            .find(|l| l.id == layer)
            .map_or(&[], |l| &l.blocks)
    }

    /// Bumps on any block change, local or remote.
    pub fn blocks_rev(&self) -> u64 {
        self.blocks_rev
    }

    // shortcut: linear scan over all blocks; add an id index past ~10k blocks.
    pub fn find_block(&self, id: BlockId) -> Option<(LayerId, &Block)> {
        self.layers
            .iter()
            .find_map(|l| l.blocks.iter().find(|e| e.id == id).map(|e| (l.id, e)))
    }

    /// A page starts without nodes whatever `kind` holds; add them with `insert_node`.
    pub fn add_block(
        &mut self,
        layer: LayerId,
        rect: [f32; 4],
        mut kind: BlockKind,
    ) -> Option<BlockId> {
        if let BlockKind::Page(p) = &mut kind {
            p.nodes.clear();
        }
        let map = self.layer_map(layer)?;
        let id = self.new_id();
        let mut txn = self.doc.transact_mut();
        let blocks = match map.get(&txn, "blocks") {
            Some(Out::YMap(m)) => m,
            _ => map.insert(&mut txn, "blocks", MapPrelim::default()),
        };
        let fields = block::rect_fields(rect)
            .into_iter()
            .chain(block::kind_fields(&kind));
        let fields = fields
            .map(|(k, v)| (k, In::from(v)))
            .chain(block::page_nodes_prelim(&kind));
        blocks.insert(&mut txn, id.to_string(), MapPrelim::from_iter(fields));
        drop(txn);
        let l = self.layers.iter_mut().find(|l| l.id == layer)?;
        l.blocks.push(Block {
            id,
            rect,
            kind,
            anchor: None,
        });
        self.blocks_rev += 1;
        Some(id)
    }

    fn block_map(&self, layer: LayerId, id: BlockId) -> Option<MapRef> {
        let Some(Out::YMap(blocks)) =
            self.layer_map(layer)?.get(&self.doc.transact(), "blocks")
        else {
            return None;
        };
        match blocks.get(&self.doc.transact(), &id.to_string()) {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        }
    }

    fn edit_block(
        &mut self,
        id: BlockId,
        f: impl FnOnce(&mut Block, &mut dyn FnMut(&'static str, Any)),
    ) {
        let Some((layer, _)) = self.find_block(id) else {
            return;
        };
        let Some(map) = self.block_map(layer, id) else {
            return;
        };
        let Some(el) = self
            .layers
            .iter_mut()
            .filter(|l| l.id == layer)
            .flat_map(|l| &mut l.blocks)
            .find(|e| e.id == id)
        else {
            return;
        };
        let mut txn = self.doc.transact_mut();
        let mut wrote = false;
        f(el, &mut |k, v| {
            map.insert(&mut txn, k, v);
            wrote = true;
        });
        drop(txn);
        self.blocks_rev += wrote as u64;
    }

    fn write_rect(
        el: &mut Block,
        rect: [f32; 4],
        at: [f32; 2],
        write: &mut dyn FnMut(&'static str, Any),
    ) {
        // An anchored block stores its displacement from the anchor's world origin.
        let stored = |r: [f32; 4]| [r[0] - at[0], r[1] - at[1], r[2], r[3]];
        let old = block::rect_fields(stored(el.rect));
        for (o, n) in old.iter().zip(block::rect_fields(stored(rect))) {
            if o.1 != n.1 {
                write(n.0, n.1);
            }
        }
        el.rect = rect;
        if let Some(a) = &mut el.anchor {
            a.d = [rect[0] - at[0], rect[1] - at[1]];
        }
    }

    fn set_block_rect(&mut self, id: BlockId, rect: [f32; 4]) {
        let at = self.anchor_origin(id).unwrap_or([0.0; 2]);
        self.edit_block(id, |el, write| Self::write_rect(el, rect, at, write));
        self.relocate();
    }

    /// Commit a gesture from the displayed rectangle. A fitted size can differ from the
    /// stored one during a move, just as an attached position can differ during a resize.
    pub fn set_output_rect(&mut self, id: BlockId, rect: [f32; 4], edit: OutputEdit) {
        let at = self.anchor_origin(id).unwrap_or([0.0; 2]);
        self.edit_block(id, |el, write| {
            let BlockKind::CodeOutput { source, sizing } = &mut el.kind else {
                return;
            };
            match edit {
                OutputEdit::Pin => {
                    if let OutputSource::Live { placement, .. }
                    | OutputSource::Empty { placement } = source
                        && *placement == OutputPlacement::Attached
                    {
                        *placement = OutputPlacement::Pinned;
                        write("detached", Any::from(true));
                    }
                }
                OutputEdit::Resize if *sizing == Sizing::Automatic => {
                    *sizing = Sizing::Manual;
                    write("auto_size", Any::from(false));
                }
                OutputEdit::Resize => {}
            }
            Self::write_rect(el, rect, at, write);
        });
    }

    /// Persist the displayed rect and unlink a live card in one update, retaining its sizing mode.
    pub fn snapshot_output(&mut self, id: BlockId, rect: [f32; 4], output: RunOutput) -> bool {
        let at = self.anchor_origin(id).unwrap_or([0.0; 2]);
        let mut saved = false;
        self.edit_block(id, |el, write| {
            let BlockKind::CodeOutput {
                source: OutputSource::Live { .. },
                sizing,
            } = el.kind
            else {
                return;
            };
            Self::write_rect(el, rect, at, write);
            el.kind = BlockKind::CodeOutput {
                source: OutputSource::Snapshot(output),
                sizing,
            };
            for (key, value) in block::kind_fields(&el.kind) {
                write(key, value);
            }
            saved = true;
        });
        saved
    }

    /// A page's nodes are never touched here; edit them with the node methods.
    pub fn set_kind(&mut self, id: BlockId, mut kind: BlockKind) {
        self.edit_block(id, |el, write| {
            if let (BlockKind::Page(new), BlockKind::Page(old)) = (&mut kind, &el.kind) {
                new.nodes.clone_from(&old.nodes);
                new.ink.clone_from(&old.ink);
            }
            let same = std::mem::discriminant(&el.kind) == std::mem::discriminant(&kind);
            let old = if same {
                block::kind_fields(&el.kind)
            } else {
                Vec::new()
            };
            for (k, v) in block::kind_fields(&kind) {
                if !old.iter().any(|(ok, ov)| *ok == k && *ov == v) {
                    write(k, v);
                }
            }
            el.kind = kind;
        });
    }

    fn page_mut(&mut self, layer: LayerId, id: BlockId) -> Option<&mut Page> {
        page_of_mut(&mut self.layers, layer, id)
    }

    pub fn remove_block(&mut self, id: BlockId) {
        let Some((layer, _)) = self.find_block(id) else {
            return;
        };
        for child in self.anchored_blocks(id) {
            self.unanchor(&ElementHandle::Block(child));
        }
        self.undo.remove(&id);
        self.skips.remove(&id);
        if let Some(Out::YMap(blocks)) = self
            .layer_map(layer)
            .and_then(|m| m.get(&self.doc.transact(), "blocks"))
        {
            blocks.remove(&mut self.doc.transact_mut(), &id.to_string());
        }
        if let Some(l) = self.layers.iter_mut().find(|l| l.id == layer) {
            l.blocks.retain(|e| e.id != id);
        }
        self.blocks_rev += 1;
    }
}

impl Document {
    // shortcut: linear scan, fine to ~10k blocks; add a spatial index beyond that.
    // Ink draws above blocks, so within a layer strokes are tested first.
    pub fn hit(
        &self,
        world: [f32; 2],
        tol: f32,
        strokes: bool,
        accept: impl Fn(&BlockKind) -> bool,
    ) -> Option<ElementHandle> {
        self.hit_where(world, tol, strokes, |b| {
            accept(&b.kind) && b.contains(world, tol)
        })
    }

    /// Test blocks in paint order with caller-supplied geometry, retaining the usual ink precedence.
    pub fn hit_where(
        &self,
        world: [f32; 2],
        tol: f32,
        strokes: bool,
        hits: impl Fn(&Block) -> bool,
    ) -> Option<ElementHandle> {
        let near = |b: &[f32; 4]| {
            world[0] >= b[0] - tol
                && world[0] <= b[2] + tol
                && world[1] >= b[1] - tol
                && world[1] <= b[3] + tol
        };
        for l in self.layers.iter().rev().filter(|l| l.visible) {
            let stroke = strokes.then(|| {
                let bounds = l.stroke_bounds().iter().enumerate().rev();
                bounds.filter(|(_, b)| near(b)).find(|(i, _)| {
                    self.stroke(l.id, *i as u32)
                        .is_some_and(|l0| stroke::hits(&l0, world, tol))
                })
            });
            if let Some(Some((index, _))) = stroke {
                return Some(ElementHandle::Stroke {
                    layer: l.id,
                    index: index as u32,
                });
            }
            let ink = strokes
                .then(|| {
                    l.blocks
                        .iter()
                        .rev()
                        .find_map(|b| self.hit_ink(b, world, tol))
                })
                .flatten();
            if ink.is_some() {
                return ink;
            }
            if let Some(e) = l.blocks.iter().rev().find(|e| hits(e)) {
                return Some(ElementHandle::Block(e.id));
            }
        }
        None
    }
}

pub(super) fn page_of(layers: &[Layer], layer: LayerId, id: BlockId) -> Option<&Page> {
    match layers
        .iter()
        .filter(|l| l.id == layer)
        .flat_map(|l| &l.blocks)
        .find(|b| b.id == id)
        .map(|b| &b.kind)
    {
        Some(BlockKind::Page(p)) => Some(p),
        _ => None,
    }
}

pub(super) fn page_of_mut(
    layers: &mut [Layer],
    layer: LayerId,
    id: BlockId,
) -> Option<&mut Page> {
    match layers
        .iter_mut()
        .filter(|l| l.id == layer)
        .flat_map(|l| &mut l.blocks)
        .find(|b| b.id == id)
        .map(|b| &mut b.kind)
    {
        Some(BlockKind::Page(p)) => Some(p),
        _ => None,
    }
}

/// Gives `new` the rev of the old node with the same id and content, and a fresh one otherwise.
fn stamp(rev: &mut u64, old: &[Node], new: &mut [Node]) {
    let by_id: HashMap<Id, &Node> = old.iter().map(|n| (n.id, n)).collect();
    for n in new {
        n.rev = match by_id.get(&n.id) {
            Some(o) if o.same_content(n) => o.rev,
            _ => {
                *rev += 1;
                *rev
            }
        };
    }
}

#[test]
fn anchored_output_snapshot_reaches_peers_in_one_update() {
    use crate::{
        code::Lang,
        node::{Kind, NodeData},
    };

    let mut doc = Document::new();
    let layer = doc.add_layer();
    let frame = doc
        .add_block(
            layer,
            [100.0, 50.0, 600.0, 800.0],
            BlockKind::Page(Page::custom()),
        )
        .unwrap();
    doc.insert_node(
        frame,
        0,
        NodeData::plain(
            Kind::Code {
                lang: "bash".into(),
            },
            "echo",
        ),
    )
    .unwrap();
    let source = OutputSource::Live {
        frame,
        node: doc.nodes(frame)[0].id,
        placement: OutputPlacement::Pinned,
    };
    let card = doc
        .add_block(
            layer,
            [800.0, 300.0, 200.0, 100.0],
            BlockKind::CodeOutput {
                source,
                sizing: Sizing::Automatic,
            },
        )
        .unwrap();
    let origin = [20.0, 80.0];
    doc.anchor(&ElementHandle::Block(card), frame, 0, origin, false)
        .unwrap();
    let mut peer = Document::load(&doc.encode()).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    doc.doc
        .observe_update_v1("snapshot", move |_, e| tx.send(e.update.clone()).unwrap())
        .unwrap();

    let shown = [820.0, 360.0, 420.0, 220.0];
    let output = RunOutput {
        language: Lang::Bash,
        items: vec![],
        dropped: 0,
        result: None,
    };
    assert!(doc.snapshot_output(card, shown, output.clone()));
    let updates = rx.try_iter().collect::<Vec<_>>();
    assert_eq!(updates.len(), 1);
    peer.apply_update(&updates[0]).unwrap();
    peer.set_origins(&[(card, origin)]);
    let block = peer.find_block(card).unwrap().1;
    assert_eq!(block.rect, shown);
    assert_eq!(block.anchor.as_ref().unwrap().frame, frame);
    assert_eq!(
        block.kind,
        BlockKind::CodeOutput {
            source: OutputSource::Snapshot(output),
            sizing: Sizing::Automatic
        }
    );
}
