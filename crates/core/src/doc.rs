use std::sync::Arc;

use crate::{
    element::{self, Blobs, Element, ElementId, ElementKind, Id},
    stroke,
};
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, Doc, In, Map, MapPrelim, MapRef, Out, ReadTxn, StateVector, Transact,
    error::Error,
    updates::decoder::Decode,
};

pub type LayerId = Id;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Target {
    Element(ElementId),
    Stroke { layer: LayerId, index: u32 },
}

pub struct Layer {
    pub id: LayerId,
    pub order: f64,
    pub visible: bool,
    stroke_bounds: Vec<[f32; 4]>,
    removed: Vec<u32>,
    elements: Vec<Element>,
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

    /// Array indices of local removals in order; reset when the layer is rebuilt from yrs.
    pub fn removed(&self) -> &[u32] {
        &self.removed
    }
}

pub struct Document {
    doc: Doc,
    root: MapRef,
    layers: Vec<Layer>,
    counter: u32,
    epoch: u64,
    elements_rev: u64,
    pub blobs: Blobs,
}

fn number(v: Option<Out>) -> Option<f64> {
    match v {
        Some(Out::Any(Any::Number(n))) => n.as_f64(),
        _ => None,
    }
}

fn parse_stroke(v: Out) -> Option<Vec<[u32; 2]>> {
    match v {
        Out::Any(Any::Buffer(b)) if b.len() >= 16 && b.len() % 8 == 0 => Some(bytemuck::pod_collect_to_vec(&b)),
        _ => None,
    }
}

fn stroke_array(txn: &impl ReadTxn, layer: &MapRef) -> Option<ArrayRef> {
    match layer.get(txn, "strokes") {
        Some(Out::YArray(a)) => Some(a),
        _ => None,
    }
}

fn read_strokes(txn: &impl ReadTxn, layer: &MapRef, from: usize) -> Vec<Vec<[u32; 2]>> {
    let Some(arr) = stroke_array(txn, layer) else { return Vec::new() };
    (from as u32..arr.len(txn)).filter_map(|i| arr.get(txn, i)).filter_map(parse_stroke).collect()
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
        let blobs = Blobs::new(doc.client_id().get());
        Self { doc, root, layers: Vec::new(), counter: 0, epoch: 0, elements_rev: 0, blobs }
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
        let mut max_counter = None;
        let layers: Vec<Layer> = self
            .root
            .iter(&txn)
            .filter_map(|(id, v)| {
                let Out::YMap(m) = v else { return None };
                let id = id.parse::<LayerId>().ok()?;
                max_counter = max_counter.max(Some(id.counter));
                let stroke_bounds = stroke_array(&txn, &m).map_or(Vec::new(), |a| {
                    (0..a.len(&txn)).map(|i| a.get(&txn, i).and_then(parse_stroke).map_or([f32::NAN; 4], |l0| stroke::bounds(&l0))).collect()
                });
                let mut elements = Vec::new();
                if let Some(Out::YMap(em)) = m.get(&txn, "elements") {
                    for (eid, v) in em.iter(&txn) {
                        let Out::YMap(e) = v else { continue };
                        let Ok(eid) = eid.parse::<ElementId>() else { continue };
                        if let Some(el) = element::parse(&txn, eid, &e) {
                            max_counter = max_counter.max(Some(eid.counter));
                            elements.push(el);
                        }
                    }
                    elements.sort_by_key(|e| e.id);
                }
                Some(Layer {
                    id,
                    order: number(m.get(&txn, "order")).unwrap_or(0.0),
                    visible: !matches!(m.get(&txn, "visible"), Some(Out::Any(Any::Bool(false)))),
                    stroke_bounds,
                    removed: Vec::new(),
                    elements,
                })
            })
            .collect();
        drop(txn);
        // New ids must sort above loaded elements, which is also their z-order.
        if let Some(c) = max_counter {
            self.counter = self.counter.max(c + 1);
        }
        self.layers = layers;
        self.epoch += 1;
        self.elements_rev += 1;
        self.sort();
        Ok(())
    }

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// Bumps when layers are rebuilt from yrs; per-stroke caches are stale then.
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
        self.layers.sort_by(|a, b| a.order.total_cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    }

    pub fn client_id(&self) -> u64 {
        self.doc.client_id().get()
    }

    fn new_id(&mut self) -> Id {
        self.counter += 1;
        Id { client: self.client_id(), counter: self.counter - 1 }
    }

    pub fn add_layer(&mut self) -> LayerId {
        let id = self.new_id();
        let order = self.layers.last().map_or(0.0, |l| l.order + 1.0);
        let layer = MapPrelim::from_iter([
            ("order", In::from(Any::from(order))),
            ("visible", In::from(Any::from(true))),
            ("strokes", In::from(ArrayPrelim::default())),
            ("elements", In::from(MapPrelim::default())),
        ]);
        self.root.insert(&mut self.doc.transact_mut(), id.to_string(), layer);
        self.layers.push(Layer { id, order, visible: true, stroke_bounds: Vec::new(), removed: Vec::new(), elements: Vec::new() });
        id
    }

    pub fn remove_layer(&mut self, id: LayerId) {
        self.root.remove(&mut self.doc.transact_mut(), &id.to_string());
        let before = self.layers.len();
        self.layers.retain(|l| l.id != id);
        self.elements_rev += (self.layers.len() != before) as u64;
    }

    /// `index` = position in bottom->top order after the move.
    // shortcut: f64 midpoints run out of precision after ~50 repeated inserts between the same pair; renormalise orders then.
    pub fn move_layer(&mut self, id: LayerId, index: usize) {
        let (Some(map), Some(pos)) = (self.layer_map(id), self.layers.iter().position(|l| l.id == id)) else { return };
        let others: Vec<f64> = self.layers.iter().filter(|l| l.id != id).map(|l| l.order).collect();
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

    pub fn set_visible(&mut self, id: LayerId, visible: bool) {
        let (Some(map), Some(layer)) = (self.layer_map(id), self.layers.iter_mut().find(|l| l.id == id)) else { return };
        map.insert(&mut self.doc.transact_mut(), "visible", visible);
        layer.visible = visible;
    }

    pub fn add_stroke(&mut self, id: LayerId, l0: &[[u32; 2]]) {
        let (Some(map), Some(layer)) = (self.layer_map(id), self.layers.iter_mut().find(|l| l.id == id)) else { return };
        let mut txn = self.doc.transact_mut();
        let strokes = match map.get(&txn, "strokes") {
            Some(Out::YArray(a)) => a,
            _ => map.insert(&mut txn, "strokes", ArrayPrelim::default()),
        };
        strokes.push_back(&mut txn, blob_bytes(l0));
        layer.stroke_bounds.push(stroke::bounds(l0));
    }

    /// Does nothing for an out-of-range index.
    pub fn remove_stroke(&mut self, id: LayerId, index: u32) {
        let (Some(map), Some(layer)) = (self.layer_map(id), self.layers.iter_mut().find(|l| l.id == id)) else { return };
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

    /// Returns the moved stroke's new index; it is re-added on top of the layer.
    pub fn move_stroke(&mut self, layer: LayerId, index: u32, [dx, dy]: [f32; 2]) -> Option<u32> {
        let l0 = self.stroke(layer, index)?;
        let moved: Vec<_> = l0
            .iter()
            .map(|w| {
                let ([x, y, r], color, cont) = stroke::unpack(*w);
                stroke::pack([x + dx, y + dy, r], color, cont)
            })
            .collect();
        self.remove_stroke(layer, index);
        self.add_stroke(layer, &moved);
        Some(self.layers.iter().find(|l| l.id == layer).map_or(0, |l| l.strokes() - 1))
    }

    pub fn remove(&mut self, t: &Target) {
        match t {
            Target::Element(id) => self.remove_element(*id),
            Target::Stroke { layer, index } => self.remove_stroke(*layer, *index),
        }
    }

    pub fn strokes(&self, id: LayerId, from: usize) -> Vec<Vec<[u32; 2]>> {
        self.layer_map(id).map_or(Vec::new(), |m| read_strokes(&self.doc.transact(), &m, from))
    }
}

impl Document {
    pub fn elements(&self, layer: LayerId) -> &[Element] {
        self.layers.iter().find(|l| l.id == layer).map_or(&[], |l| &l.elements)
    }

    /// Bumps on any element change, local or remote.
    pub fn elements_rev(&self) -> u64 {
        self.elements_rev
    }

    // shortcut: linear scan over all elements; add an id index past ~10k elements.
    pub fn find_element(&self, id: ElementId) -> Option<(LayerId, &Element)> {
        self.layers.iter().find_map(|l| l.elements.iter().find(|e| e.id == id).map(|e| (l.id, e)))
    }

    pub fn add_element(&mut self, layer: LayerId, rect: [f32; 4], kind: ElementKind) -> Option<ElementId> {
        let map = self.layer_map(layer)?;
        let id = self.new_id();
        let mut txn = self.doc.transact_mut();
        let elements = match map.get(&txn, "elements") {
            Some(Out::YMap(m)) => m,
            _ => map.insert(&mut txn, "elements", MapPrelim::default()),
        };
        let fields = element::rect_fields(rect).into_iter().chain(element::kind_fields(&kind));
        elements.insert(&mut txn, id.to_string(), MapPrelim::from_iter(fields.map(|(k, v)| (k, In::from(v)))));
        drop(txn);
        let l = self.layers.iter_mut().find(|l| l.id == layer)?;
        l.elements.push(Element { id, rect, kind });
        self.elements_rev += 1;
        Some(id)
    }

    fn element_map(&self, layer: LayerId, id: ElementId) -> Option<MapRef> {
        let Some(Out::YMap(elements)) = self.layer_map(layer)?.get(&self.doc.transact(), "elements") else { return None };
        match elements.get(&self.doc.transact(), &id.to_string()) {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        }
    }

    fn edit_element(&mut self, id: ElementId, f: impl FnOnce(&mut Element, &mut dyn FnMut(&'static str, Any))) {
        let Some((layer, _)) = self.find_element(id) else { return };
        let Some(map) = self.element_map(layer, id) else { return };
        let Some(el) = self.layers.iter_mut().filter(|l| l.id == layer).flat_map(|l| &mut l.elements).find(|e| e.id == id) else { return };
        let mut txn = self.doc.transact_mut();
        let mut wrote = false;
        f(el, &mut |k, v| {
            map.insert(&mut txn, k, v);
            wrote = true;
        });
        drop(txn);
        self.elements_rev += wrote as u64;
    }

    pub fn set_rect(&mut self, id: ElementId, rect: [f32; 4]) {
        self.edit_element(id, |el, write| {
            let old = element::rect_fields(el.rect);
            for (o, n) in old.iter().zip(element::rect_fields(rect)) {
                if o.1 != n.1 {
                    write(n.0, n.1);
                }
            }
            el.rect = rect;
        });
    }

    pub fn set_kind(&mut self, id: ElementId, kind: ElementKind) {
        self.edit_element(id, |el, write| {
            let same = std::mem::discriminant(&el.kind) == std::mem::discriminant(&kind);
            let old = if same { element::kind_fields(&el.kind) } else { Vec::new() };
            for (k, v) in element::kind_fields(&kind) {
                if !old.iter().any(|(ok, ov)| *ok == k && *ov == v) {
                    write(k, v);
                }
            }
            el.kind = kind;
        });
    }

    pub fn remove_element(&mut self, id: ElementId) {
        let Some((layer, _)) = self.find_element(id) else { return };
        if let Some(Out::YMap(elements)) = self.layer_map(layer).and_then(|m| m.get(&self.doc.transact(), "elements")) {
            elements.remove(&mut self.doc.transact_mut(), &id.to_string());
        }
        if let Some(l) = self.layers.iter_mut().find(|l| l.id == layer) {
            l.elements.retain(|e| e.id != id);
        }
        self.elements_rev += 1;
    }
}

impl Document {
    // shortcut: linear scan, fine to ~10k elements; add a spatial index beyond that.
    // Ink draws above elements, so within a layer strokes are tested first.
    pub fn hit(&self, world: [f32; 2], tol: f32, strokes: bool, accept: impl Fn(&ElementKind) -> bool) -> Option<Target> {
        let inside = |r: [f32; 4]| world[0] >= r[0] && world[0] <= r[0] + r[2] && world[1] >= r[1] && world[1] <= r[1] + r[3];
        let near = |b: &[f32; 4]| world[0] >= b[0] - tol && world[0] <= b[2] + tol && world[1] >= b[1] - tol && world[1] <= b[3] + tol;
        for l in self.layers.iter().rev().filter(|l| l.visible) {
            let stroke = strokes.then(|| {
                let bounds = l.stroke_bounds().iter().enumerate().rev();
                bounds.filter(|(_, b)| near(b)).find(|(i, _)| self.stroke(l.id, *i as u32).is_some_and(|l0| stroke::hits(&l0, world, tol)))
            });
            if let Some(Some((index, _))) = stroke {
                return Some(Target::Stroke { layer: l.id, index: index as u32 });
            }
            if let Some(e) = l.elements.iter().rev().find(|e| accept(&e.kind) && inside(e.rect)) {
                return Some(Target::Element(e.id));
            }
        }
        None
    }
}
