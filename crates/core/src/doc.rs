//! The document: a yrs doc holding layers of stroke blobs.

use std::sync::Arc;

use yrs::{
    Any, Array, ArrayPrelim, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector, Transact,
    error::Error,
    updates::decoder::Decode,
};

pub type LayerId = Arc<str>;

pub struct Layer {
    pub id: LayerId,
    pub order: f64,
    pub visible: bool,
    /// Entries in the layer's stroke array, including malformed ones.
    pub strokes: u32,
}

pub struct Document {
    doc: Doc,
    root: MapRef,
    layers: Vec<Layer>,
    counter: u32,
    epoch: u64,
}

fn number(v: Option<Out>) -> Option<f64> {
    match v {
        Some(Out::Any(Any::Number(n))) => n.as_f64(),
        _ => None,
    }
}

fn read_strokes(txn: &impl ReadTxn, layer: &MapRef, from: usize) -> Vec<Vec<[u32; 2]>> {
    let Some(Out::YArray(arr)) = layer.get(txn, "strokes") else { return Vec::new() };
    (from as u32..arr.len(txn))
        .filter_map(|i| arr.get(txn, i))
        .filter_map(|v| match v {
            Out::Any(Any::Buffer(b)) if b.len() >= 16 && b.len() % 8 == 0 => Some(bytemuck::pod_collect_to_vec(&b)),
            _ => None,
        })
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
        Self { doc, root, layers: Vec::new(), counter: 0, epoch: 0 }
    }

    pub fn load(bytes: &[u8]) -> Result<Self, Error> {
        let mut doc = Self::new();
        doc.apply_update(bytes)?;
        Ok(doc)
    }

    pub fn encode(&self) -> Vec<u8> {
        self.doc.transact().encode_state_as_update_v1(&StateVector::default())
    }

    /// shortcut: rebuilds every layer cache from yrs; make it observer-driven/incremental when live sync lands.
    pub fn apply_update(&mut self, update: &[u8]) -> Result<(), Error> {
        let update = yrs::Update::decode_v1(update)?;
        self.doc.transact_mut().apply_update(update)?;
        let txn = self.doc.transact();
        let layers: Vec<Layer> = self
            .root
            .iter(&txn)
            .filter_map(|(id, v)| {
                let Out::YMap(m) = v else { return None };
                let strokes = match m.get(&txn, "strokes") {
                    Some(Out::YArray(a)) => a.len(&txn),
                    _ => 0,
                };
                Some(Layer {
                    id: id.into(),
                    order: number(m.get(&txn, "order")).unwrap_or(0.0),
                    visible: !matches!(m.get(&txn, "visible"), Some(Out::Any(Any::Bool(false)))),
                    strokes,
                })
            })
            .collect();
        drop(txn);
        self.layers = layers;
        self.epoch += 1;
        self.sort();
        Ok(())
    }

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// Changes whenever the layers were rebuilt from yrs; anything cached per stroke is stale then.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    fn layer_map(&self, id: &str) -> Option<MapRef> {
        match self.root.get(&self.doc.transact(), id) {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        }
    }

    fn sort(&mut self) {
        self.layers.sort_by(|a, b| a.order.total_cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    }

    pub fn add_layer(&mut self) -> LayerId {
        let id: LayerId = format!("{:x}-{}", self.doc.client_id().get(), self.counter).into();
        self.counter += 1;
        let order = self.layers.last().map_or(0.0, |l| l.order + 1.0);
        let layer = MapPrelim::from_iter([
            ("order", In::from(Any::from(order))),
            ("visible", In::from(Any::from(true))),
            ("strokes", In::from(ArrayPrelim::default())),
        ]);
        self.root.insert(&mut self.doc.transact_mut(), id.clone(), layer);
        self.layers.push(Layer { id: id.clone(), order, visible: true, strokes: 0 });
        id
    }

    pub fn remove_layer(&mut self, id: &str) {
        self.root.remove(&mut self.doc.transact_mut(), id);
        self.layers.retain(|l| &*l.id != id);
    }

    /// `index` = position in bottom->top order after the move.
    // shortcut: f64 midpoints run out of precision after ~50 repeated inserts between the same pair; renormalise orders then.
    pub fn move_layer(&mut self, id: &str, index: usize) {
        let (Some(map), Some(pos)) = (self.layer_map(id), self.layers.iter().position(|l| &*l.id == id)) else { return };
        let others: Vec<f64> = self.layers.iter().filter(|l| &*l.id != id).map(|l| l.order).collect();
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

    pub fn set_visible(&mut self, id: &str, visible: bool) {
        let (Some(map), Some(layer)) = (self.layer_map(id), self.layers.iter_mut().find(|l| &*l.id == id)) else { return };
        map.insert(&mut self.doc.transact_mut(), "visible", visible);
        layer.visible = visible;
    }

    pub fn add_stroke(&mut self, id: &str, l0: &[[u32; 2]]) {
        let (Some(map), Some(layer)) = (self.layer_map(id), self.layers.iter_mut().find(|l| &*l.id == id)) else { return };
        let mut txn = self.doc.transact_mut();
        let strokes = match map.get(&txn, "strokes") {
            Some(Out::YArray(a)) => a,
            _ => map.insert(&mut txn, "strokes", ArrayPrelim::default()),
        };
        strokes.push_back(&mut txn, blob_bytes(l0));
        layer.strokes += 1;
    }

    /// Valid strokes among the layer's array entries at index `from` and later.
    pub fn strokes(&self, id: &str, from: usize) -> Vec<Vec<[u32; 2]>> {
        self.layer_map(id).map_or(Vec::new(), |m| read_strokes(&self.doc.transact(), &m, from))
    }
}
