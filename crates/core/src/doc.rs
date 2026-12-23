mod anchors;
mod audio;
mod autoformat;
mod copy;
mod destinations;
mod flags;
mod history;
mod identity;
mod import;
mod ink_style;
mod locks;
mod nodes;
mod page_ink;
mod palette;
mod pdf;
mod save;
pub use page_ink::UnresolvedInk;
pub use palette::FIRST_CUSTOM;
mod placement;
pub use placement::PaintRun;
mod strokes;
mod style;
pub use style::{CanvasColorMode, CanvasPattern, CanvasStyle, CanvasStyleEdit, CanvasTile};
mod tables;
mod text;
mod transforms;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock},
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
    Any, Array, ArrayPrelim, ArrayRef, DeepObservable, Doc, In, Map, MapPrelim, MapRef, Origin,
    Out, ReadTxn, StateVector, Transact, TransactionMut,
    encoding::write::Write,
    error::Error,
    types::{Change, EntryChange, Event, Events, PathSegment},
    undo::{Options as UndoOptions, UndoManager},
    updates::decoder::{Decode, Decoder, DecoderV1},
    updates::encoder::{Encoder, EncoderV1},
};

pub use crate::anchor::Anchor;
pub use audio::TranscriptSegment;
pub(crate) use audio::read_audio_transcript;
pub use autoformat::Autoformat;
pub use copy::Clip;
pub use flags::FlagEdit;
pub use history::HistoryResult;
pub use import::{Import, ImportBlock, ImportBody, ImportError, ImportPlace};
pub use page_ink::FallbackInk;
pub use pdf::{PDF_PAGE_GAP, PdfFrame, PdfPage, PdfPageSource, pdf_page_rects, pdf_page_scale};
pub(crate) use placement::{Marker, TOKEN, ordered};
pub use text::TextFace;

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

#[derive(Clone, Debug)]
pub struct StrokeSplice {
    pub old: std::ops::Range<usize>,
    pub count: usize,
}

pub struct Layer {
    pub id: LayerId,
    /// Derived bottom-to-top ordinal, never a persisted position.
    pub order: f64,
    placement: Option<Id>,
    pub visible: bool,
    locked: bool,
    key: Arc<str>,
    epoch: u64,
    stroke_bounds: Vec<[f32; 4]>,
    bases: strokes::Bases,
    imports: HashMap<Id, Id>,
    sources: u32,
    placements: placement::Placements,
    attached: Vec<placement::Attached>,
    removed: Vec<u32>,
    edited: Vec<Id>,
    edit_base: u64,
    splice_revision: u64,
    splices: Vec<StrokeSplice>,
    blocks: Vec<Block>,
}

impl Layer {
    pub fn splice_revision(&self) -> u64 {
        self.splice_revision
    }

    /// Ascending ranges in the projection immediately before the last cut batch.
    pub fn splices(&self) -> &[StrokeSplice] {
        &self.splices
    }

    /// One geometry entry per physical display slot, including holes.
    pub fn stroke_display_from(
        &self,
        from: u32,
    ) -> impl Iterator<Item = Option<stroke::Geometry>> + '_ {
        (from..self.strokes()).map(|index| self.bases.display(index))
    }

    /// Visible stroke slots, including malformed entries.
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

    // Keep at least a full layer of recent edits. Slow views that miss
    // this window rebuild from the current projection on their next sync.
    fn note_edit(&mut self, id: Id) {
        let window = self.stroke_bounds.len().max(1024);
        if self.edited.len() >= window.saturating_mul(2) {
            let discard = self.edited.len() - window;
            self.edited.drain(..discard);
            self.edit_base += discard as u64;
        }
        self.edited.push(id);
    }

    pub fn edit_cursor(&self) -> u64 {
        self.edit_base + self.edited.len() as u64
    }

    /// Resolve these UUIDs after removals. None means the reader fell behind.
    pub fn edits_since(&self, cursor: u64) -> Option<&[Id]> {
        self.edited
            .get(usize::try_from(cursor.checked_sub(self.edit_base)?).ok()?..)
    }

    /// Changes when the layer is rebuilt from yrs; per-stroke caches of it are stale then.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}

const REMOTE: &str = "remote";
const CUT: &str = "cut";
const LOCAL: &str = "canvas-edit";
const LAYOUT: &str = "layout";

/// Remote changes collected by the deep observer, applied to the caches after the update commits.
#[derive(Default)]
struct Pending {
    destinations: bool,
    page_ink: HashSet<Arc<str>>,
    page_ink_edits: HashMap<Arc<str>, HashSet<Id>>,
    page_ink_fresh: Option<Id>,
    layer_order: bool,
    /// Layers added, removed, or with their `strokes`/`blocks` collection replaced.
    layers: HashSet<Arc<str>>,
    meta: HashSet<Arc<str>>,
    strokes: Vec<(Arc<str>, Vec<Change>)>,
    edits: HashMap<Arc<str>, HashSet<Id>>,
    placement: HashMap<Arc<str>, HashSet<Id>>,
    geometry: HashSet<Arc<str>>,
    cuts: HashMap<Arc<str>, HashSet<Id>>,
    /// Piece UUIDs of new or changed cut entries, by bucket.
    pieces: Vec<(Arc<str>, Id)>,
    blocks: HashSet<(Arc<str>, Arc<str>)>,
    nodes: HashMap<(Arc<str>, Arc<str>), Dirty>,
}

/// Which of a page's nodes a remote update touched; `order` means the sequence may differ too.
#[derive(Default)]
struct Dirty {
    ids: HashSet<Id>,
    order: bool,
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
                    let keys = m
                        .keys(txn)
                        .keys()
                        .filter(|key| key.as_ref() != style::METADATA);
                    self.layers.extend(keys.clone().cloned());
                    self.page_ink.extend(keys.cloned());
                }
                continue;
            };
            if layer.as_ref() == style::METADATA {
                continue;
            }
            match (e, field.as_deref(), key(2)) {
                (Event::Map(m), None, _) => {
                    if m.keys(txn).keys().any(|k| {
                        matches!(
                            &**k,
                            "strokes"
                                | "blocks"
                                | strokes::CUTS
                                | placement::ACTIVE
                                | destinations::INK_PLACEMENT
                        ) || strokes::FIELDS.contains(&&**k)
                    }) {
                        self.layers.insert(layer.clone());
                    }
                    if m.keys(txn).contains_key(destinations::INK_PLACEMENT) {
                        self.destinations = true;
                        self.page_ink.insert(layer.clone());
                    }
                    self.meta.insert(layer);
                }
                (Event::Map(map), Some(destinations::INK_PLACEMENT), None) => {
                    let length = |value: &Out| match value {
                        Out::Any(Any::Buffer(bytes)) => bytes.len(),
                        _ => 0,
                    };
                    for (id, change) in map.keys(txn) {
                        let (old, new) = match change {
                            EntryChange::Inserted(value) => (0, length(value)),
                            EntryChange::Removed(value) => (length(value), 0),
                            EntryChange::Updated(old, new) => (length(old), length(new)),
                        };
                        self.destinations |=
                            matches!(old, 48 | 60 | 64) || matches!(new, 48 | 60 | 64);
                        let is_page = old > 48 || new > 48;
                        if is_page && let Ok(id) = id.parse() {
                            self.page_ink_edits
                                .entry(layer.clone())
                                .or_default()
                                .insert(id);
                        }
                    }
                }
                (Event::Map(m), Some(placement::ACTIVE), None) => {
                    self.placement
                        .entry(layer)
                        .or_default()
                        .extend(m.keys(txn).keys().filter_map(|k| k.parse::<Id>().ok()));
                }
                (Event::Map(m), Some(strokes::CUTS), None) => {
                    for change in m.keys(txn).values() {
                        let (first, other) = match change {
                            EntryChange::Inserted(value) | EntryChange::Removed(value) => {
                                (value, None)
                            }
                            EntryChange::Updated(old, new) => (old, Some(new)),
                        };
                        let new = match change {
                            EntryChange::Removed(_) => None,
                            _ => Some(other.unwrap_or(first)),
                        };
                        let pieces = new.into_iter().flat_map(strokes::cut_pieces);
                        self.pieces.extend(pieces.map(|id| (layer.clone(), id)));
                        for value in std::iter::once(first).chain(other) {
                            if let Some(id) = strokes::cut_source(value.clone()) {
                                self.cuts.entry(layer.clone()).or_default().insert(id);
                            } else {
                                self.layers.insert(layer.clone());
                            }
                        }
                    }
                }
                (Event::Map(m), Some(name), None) if strokes::FIELDS.contains(&name) => {
                    if name == strokes::FIELDS[2] {
                        self.geometry.insert(layer.clone());
                    }
                    self.edits.entry(layer).or_default().extend(
                        m.keys(txn)
                            .keys()
                            .filter_map(|key| key.split('/').next()?.parse::<Id>().ok()),
                    );
                }
                (Event::Array(a), Some("strokes"), None) => {
                    self.strokes.push((layer, a.delta(txn).to_vec()))
                }
                (Event::Map(m), Some("blocks"), None) => self
                    .blocks
                    .extend(m.keys(txn).keys().map(|k| (layer.clone(), k.clone()))),
                (event, Some("blocks"), Some(b))
                    if matches!(key(3).as_deref(), Some(block::NODES | block::NODE_ORDER)) =>
                {
                    let dirty = self.nodes.entry((layer, b)).or_default();
                    if key(3).as_deref() == Some(block::NODE_ORDER) {
                        dirty.order = true;
                    } else if let Some(id) = key(4) {
                        if let Ok(id) = id.parse() {
                            dirty.ids.insert(id);
                        }
                        dirty.order |= path.len() == 5
                            && matches!(event, Event::Map(m) if m.keys(txn).contains_key(TOKEN));
                    } else if let Event::Map(m) = event {
                        dirty.order = true;
                        dirty
                            .ids
                            .extend(m.keys(txn).keys().filter_map(|id| id.parse::<Id>().ok()));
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
    buckets: MapRef,
    layer_records: MapRef,
    destinations: MapRef,
    routes: destinations::Routes,
    registered_ink: HashMap<Id, page_ink::RegisteredInk>,
    awaiting_ink: HashMap<Arc<str>, HashSet<Id>>,
    projected_ink: HashMap<Id, Id>,
    unprojected_ink: BTreeSet<Id>,
    routed: HashSet<Arc<str>>,
    /// Placements written for pieces that did not move, which a lock on them must not hold back.
    pinned: HashSet<(Id, Arc<[u8]>)>,
    /// Each owner's cut parents and children, held only while `move_together` runs.
    moving_cuts: HashMap<Id, destinations::Cuts>,
    /// While set, attaching and releasing ink waits to be projected.
    deferred: Option<destinations::Deferred>,
    /// Some UUID is in two buckets (D111). Every change then rebuilds everything, which only a
    /// broken writer's documents pay for.
    doubled: bool,
    /// The `(bucket, UUID)` of the strokes another bucket holds.
    shadowed: HashSet<(Id, Id)>,
    layer_order: ArrayRef,
    layers: Vec<Layer>,
    peer: Arc<str>,
    epoch: u64,
    blocks_rev: u64,
    node_rev: u64,
    pending: Arc<Mutex<Pending>>,
    undo: Option<UndoManager<()>>,
    undo_origin: Arc<OnceLock<Origin>>,
    /// Frame-local origin of each anchored element, resolved by the editor from the page layout.
    origins: HashMap<Id, [f32; 2]>,
    declared_colors: Vec<(u8, [u8; 4])>,
    /// Entry for the next `edit_block` transaction.
    block_color: Option<palette::ColorEntry>,
    pub blobs: Blobs,
}

fn undo_manager() -> UndoManager<()> {
    let start = web_time::Instant::now();
    let now = move || 1 + start.elapsed().as_millis() as u64;
    UndoManager::with_options(UndoOptions {
        capture_timeout_millis: 500,
        tracked_origins: HashSet::from([LOCAL.into(), CUT.into()]),
        capture_transaction: None,
        timestamp: Arc::new(now),
        init_undo_stack: Vec::new(),
        init_redo_stack: Vec::new(),
    })
}

pub(crate) fn number(v: Option<Out>) -> Option<f64> {
    match v {
        Some(Out::Any(Any::Number(n))) => n.as_f64(),
        _ => None,
    }
}

fn stroke_bounds_of(value: &Any) -> [f32; 4] {
    match value {
        Any::Buffer(bytes) => strokes::record(bytes)
            .map_or([f32::NAN; 4], |(_, body)| stroke_bounds_for_wire(body)),
        _ => [f32::NAN; 4],
    }
}

fn stroke_bounds(v: &Out) -> [f32; 4] {
    let Out::Any(Any::Buffer(bytes)) = v else {
        return [f32::NAN; 4];
    };
    let Some((_, samples)) = strokes::record(bytes) else {
        return [f32::NAN; 4];
    };
    stroke_bounds_for_wire(samples)
}

fn stroke_bounds_for_wire(body: &[u8]) -> [f32; 4] {
    stroke::Body::parse(body)
        .and_then(|body| body.bounds(None))
        .unwrap_or([f32::NAN; 4])
}

fn stroke_blob(id: Id, points: &[[u32; 2]]) -> Any {
    stroke_blob_bytes(id, stroke::sample_bytes(points).as_ref())
}

/// An erased outline fragment, restylable like pen ink.
fn fragment_blob(id: Id, points: &[[u32; 2]]) -> Any {
    stroke_blob_bytes(id, &stroke::constant_width(points))
}

fn stroke_blob_bytes(id: Id, samples: &[u8]) -> Any {
    Any::Buffer(id.as_bytes().iter().chain(samples).copied().collect())
}

fn stroke_array(txn: &impl ReadTxn, layer: &MapRef) -> Option<ArrayRef> {
    match layer.get(txn, "strokes") {
        Some(Out::YArray(a)) => Some(a),
        _ => None,
    }
}

fn layer_meta(txn: &impl ReadTxn, m: &MapRef) -> (Option<Id>, bool, bool) {
    (
        m.get(txn, "placement").and_then(|v| match v {
            Out::Any(Any::Buffer(bytes)) => Id::from_bytes(bytes.as_ref().try_into().ok()?),
            _ => None,
        }),
        !matches!(m.get(txn, "visible"), Some(Out::Any(Any::Bool(false)))),
        locks::is_set(txn, m, "locked"),
    )
}

fn parse_layer(
    txn: &impl ReadTxn,
    key: Arc<str>,
    id: LayerId,
    m: &MapRef,
    metadata: &MapRef,
    epoch: u64,
) -> Layer {
    let mut bases = strokes::Bases::default();
    let mut placements = placement::Placements::default();
    let mut stroke_bounds: Vec<_> = stroke_array(txn, m).map_or(Vec::new(), |a| {
        bases.reserve(a.len(txn) as usize);
        a.iter(txn)
            .enumerate()
            .filter_map(|(i, v)| {
                if let Some(marker) = placement::Marker::read(i as u32, &v) {
                    placements.markers.push(marker);
                    return None;
                }
                let bounds = bases.append(&v).and_then(|body| body.bounds(None));
                Some(bounds.unwrap_or([f32::NAN; 4]))
            })
            .collect()
    });
    let sources = stroke_bounds.len() as u32;
    strokes::Properties::read(txn, m).load(txn, &mut bases);
    for &id in bases.edits.keys() {
        if let Some(i) = bases.position(id) {
            stroke_bounds[i as usize] = bases.display(i).map_or([f32::NAN; 4], |g| g.bounds());
        }
    }
    bases.expand(txn, m, &mut stroke_bounds);
    bases.park_shadowed(&mut stroke_bounds);
    placements.refresh(txn, m, None);
    let mut blocks = Vec::new();
    if let Some(Out::YMap(em)) = m.get(txn, "blocks") {
        for (eid, v) in em.iter(txn) {
            let Out::YMap(e) = v else { continue };
            let Ok(eid) = eid.parse::<BlockId>() else {
                continue;
            };
            if let Some(el) = block::parse(txn, eid, &e) {
                blocks.push(el);
            }
        }
        blocks.sort_by_key(Block::stack_key);
    }
    let (placement, visible, locked) = layer_meta(txn, metadata);
    Layer {
        id,
        order: 0.,
        placement,
        visible,
        locked,
        key,
        epoch,
        stroke_bounds,
        bases,
        imports: HashMap::new(),
        attached: Vec::new(),
        sources,
        placements,
        removed: Vec::new(),
        edited: Vec::new(),
        edit_base: 0,
        splice_revision: 0,
        splices: Vec::new(),
        blocks,
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

fn format_error() -> Error {
    yrs::encoding::read::Error::Custom("missing or unsupported Myelin canvas format".into())
        .into()
}

pub struct CanvasSession<'a>(&'a mut Document);

impl CanvasSession<'_> {
    pub fn state_vector(&self) -> StateVector {
        self.0.doc.transact().state_vector()
    }

    pub fn update_since(&self, state: &StateVector) -> Vec<u8> {
        self.0.doc.transact().encode_state_as_update_v1(state)
    }

    pub fn apply_update(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.0.apply_update(bytes)
    }
}

impl Document {
    pub fn new() -> Self {
        let mut doc = Doc::new();
        while doc.client_id().get() == 0 {
            doc = Doc::new();
        }
        let buckets = doc.get_or_insert_map("buckets");
        let layer_records = doc.get_or_insert_map("layers");
        let pending = Arc::new(Mutex::new(Pending::default()));
        let layer_order = doc.get_or_insert_array("layerOrder");
        let destinations = doc.get_or_insert_map("destinations");
        let undo_origin = Arc::new(OnceLock::<Origin>::new());
        let route_sink = pending.clone();
        destinations.observe_deep("route", move |_, _| {
            route_sink.lock().unwrap().destinations = true
        });
        let metadata_sink = pending.clone();
        let metadata_undo = undo_origin.clone();
        layer_records.observe_deep("metadata", move |txn, events| {
            if txn.origin().is_some_and(|o| {
                o.as_ref() == REMOTE.as_bytes() || metadata_undo.get() == Some(o)
            }) {
                metadata_sink.lock().unwrap().record(txn, events);
            }
        });
        let order_sink = pending.clone();
        let order_undo = undo_origin.clone();
        layer_order.observe_deep("order", move |txn, _| {
            if txn
                .origin()
                .is_some_and(|o| o.as_ref() == REMOTE.as_bytes() || order_undo.get() == Some(o))
            {
                order_sink.lock().unwrap().layer_order = true;
            }
        });
        let sink = pending.clone();
        let bucket_undo = undo_origin.clone();
        buckets.observe_deep("cache", move |txn, events| {
            if txn.origin().is_some_and(|o| {
                o.as_ref() == REMOTE.as_bytes()
                    || o.as_ref() == CUT.as_bytes()
                    || bucket_undo.get() == Some(o)
            }) {
                sink.lock().unwrap().record(txn, events);
            }
        });
        Self {
            doc,
            buckets,
            layer_records,
            destinations,
            routes: destinations::Routes::new(),
            registered_ink: HashMap::new(),
            awaiting_ink: HashMap::new(),
            projected_ink: HashMap::new(),
            unprojected_ink: BTreeSet::new(),
            routed: HashSet::new(),
            pinned: HashSet::new(),
            moving_cuts: HashMap::new(),
            deferred: None,
            doubled: false,
            shadowed: HashSet::new(),
            layer_order,
            layers: Vec::new(),
            peer: Id::new().to_string().into(),
            epoch: 0,
            blocks_rev: 0,
            node_rev: 0,
            pending,
            undo: None,
            undo_origin,
            origins: HashMap::new(),
            declared_colors: Vec::new(),
            block_color: None,
            blobs: Blobs::default(),
        }
    }

    /// Begins capture of local edits for the current editing session.
    pub fn enable_canvas_history(&mut self) {
        if self.undo.is_some() {
            return;
        }
        let mut undo = undo_manager();
        undo.expand_scope(&self.doc, &self.layer_records);
        undo.expand_scope(&self.doc, &self.layer_order);
        undo.expand_scope(&self.doc, &self.buckets);
        undo.expand_scope(&self.doc, &self.destinations);
        let _ = self.undo_origin.set(undo.as_origin());
        self.undo = Some(undo);
    }

    /// Ends the current typing or gesture step.
    pub fn canvas_undo_boundary(&mut self) {
        if let Some(undo) = &mut self.undo {
            undo.reset();
        }
    }

    /// Replays one local step and projects changed roots through their normal observers.
    pub fn canvas_undo(&mut self, redo: bool) -> bool {
        self.replay_canvas_history(redo) == HistoryResult::Applied
    }

    pub const FORMAT: &'static [u8; 8] = b"MYELIN\x01\x01";

    pub(crate) fn snapshot_payload(bytes: &[u8]) -> Result<&[u8], Error> {
        let payload = bytes.strip_prefix(Self::FORMAT).ok_or_else(format_error)?;
        if payload.len() < 2 {
            return Err(yrs::encoding::read::Error::EndOfBuffer(2).into());
        }
        Ok(payload)
    }

    pub fn load(bytes: &[u8]) -> Result<Self, Error> {
        let payload = Self::snapshot_payload(bytes)?;
        let mut doc = Self::new();
        doc.apply_update(payload)?;
        Ok(doc)
    }

    pub fn encode(&self) -> Vec<u8> {
        let txn = self.doc.transact();
        let mut encoder = EncoderV1::new();
        encoder.write_all(Self::FORMAT);
        let sv = StateVector::default();
        // Only the v1 convenience method includes out-of-order pending changes.
        if txn.store().pending_update().is_some() || txn.store().pending_ds().is_some() {
            encoder.write_all(&txn.encode_state_as_update_v1(&sv));
        } else {
            txn.encode_state_as_update(&sv, &mut encoder);
        }
        encoder.to_vec()
    }

    pub fn apply_snapshot(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.apply_update(Self::snapshot_payload(bytes)?)
    }

    /// The caller must bind the peer to this document before exchanging raw updates.
    pub fn session(&mut self, peer_format: &[u8]) -> Result<CanvasSession<'_>, Error> {
        if peer_format != Self::FORMAT {
            return Err(format_error());
        }
        Ok(CanvasSession(self))
    }

    pub(crate) fn validate_snapshot(bytes: &[u8]) -> Result<(), Error> {
        let update = Self::decode_update(Self::snapshot_payload(bytes)?)?;
        Self::validate_update_roots(&update, None)
    }

    pub(crate) fn validate_update_roots(
        update: &yrs::Update,
        store: Option<&yrs::Store>,
    ) -> Result<(), Error> {
        use yrs::block::ItemContent;

        if update.validate_root_items(store, |name, keyed, content| {
            let deleted = matches!(content, ItemContent::Deleted(_));
            let bytes = match content {
                ItemContent::Any(values) => {
                    values.iter().all(|value| matches!(value, Any::Buffer(_)))
                }
                ItemContent::Binary(_) => true,
                _ => false,
            };
            match name {
                "layers" | "buckets" => keyed,
                "layerOrder" => !keyed && (deleted || bytes),
                "destinations" => keyed && (deleted || bytes),
                _ => false,
            }
        }) {
            Ok(())
        } else {
            Err(yrs::encoding::read::Error::Custom("invalid canvas root item".into()).into())
        }
    }

    pub(crate) fn decode_update(update: &[u8]) -> Result<yrs::Update, Error> {
        let mut decoder = DecoderV1::from(update);
        let update = yrs::Update::decode(&mut decoder)?;
        if !decoder.read_to_end()?.is_empty() {
            return Err(yrs::encoding::read::Error::Custom(
                "trailing canvas update bytes".into(),
            )
            .into());
        }
        Ok(update)
    }

    fn apply_update(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let update = Self::decode_update(bytes)?;
        let mut txn = self.doc.transact_mut_with(REMOTE);
        if let Err(error) = Self::validate_update_roots(&update, Some(ReadTxn::store(&txn))) {
            // D75: a held item must not veto the honest update it waits for. Discarded items
            // never integrated, so the state vector still asks for them.
            let store = yrs::WriteTxn::store_mut(&mut txn);
            let held = store.swap_pending_update(None);
            if held.is_none() || Self::validate_update_roots(&update, Some(store)).is_err() {
                store.swap_pending_update(held);
                return Err(error);
            }
        }
        txn.apply_update(update)?;
        drop(txn);
        self.project_pending();
        Ok(())
    }

    fn is_unrouted_tail(&self, txn: &impl ReadTxn, key: &str, ops: &[Change]) -> bool {
        let (at, added) = match ops {
            [Change::Retain(at), Change::Added(added)] => (*at, added),
            [Change::Added(added)] => (0, added),
            _ => return false,
        };
        let Some(layer) = self.layers.iter().find(|layer| layer.key.as_ref() == key) else {
            return false;
        };
        let Some(Out::YMap(bucket)) = self.buckets.get(txn, key) else {
            return false;
        };
        if layer
            .bases
            .physical
            .as_ref()
            .map_or(layer.strokes() != at, |slots| {
                slots.last().is_some_and(|&last| last > at)
            })
        {
            return false;
        }
        let mut seen = HashSet::new();
        stroke_array(txn, &bucket).is_some_and(|array| {
            array.len(txn) as usize
                == at as usize + added.len() + layer.placements.markers.len()
        }) && added.iter().all(|item| {
            let Out::Any(Any::Buffer(bytes)) = item else {
                return false;
            };
            strokes::record(bytes).is_some_and(|(id, _)| {
                !self.routes.contains_key(&(id, true))
                    && !layer.bases.cut_sources.contains(&id)
                    && layer.stroke_index(id).is_none()
                    && seen.insert(id)
            })
        })
    }

    fn project_pending(&mut self) {
        if self.deferred.is_some() {
            return;
        }
        let mut p = std::mem::take(&mut *self.pending.lock().unwrap());
        let txn = self.doc.transact();
        let everything = !p.layers.is_empty();
        let settling = self.doubled;
        if settling {
            for (key, _) in self.buckets.iter(&txn) {
                p.layers.insert(key.into());
                p.page_ink.insert(key.into());
            }
        }
        let mut arrived = std::mem::take(&mut p.pieces);
        if self.layers.len() > 1 {
            for (key, ops) in &p.strokes {
                for op in ops {
                    let Change::Added(items) = op else {
                        continue;
                    };
                    arrived.extend(items.iter().filter_map(|item| {
                        let Out::Any(Any::Buffer(bytes)) = item else {
                            return None;
                        };
                        if placement::Marker::read(0, item).is_some() {
                            return None;
                        }
                        Some((key.clone(), strokes::record(bytes)?.0))
                    }));
                }
            }
        }
        let mut rebuild = p.layers;
        for (key, ops) in &p.strokes {
            let Ok(owner) = key.parse::<Id>() else {
                continue;
            };
            let awaiting = self.awaiting_ink.get(key);
            for op in ops {
                match op {
                    Change::Added(items) if awaiting.is_some() => {
                        let awaiting = awaiting.unwrap();
                        let layer = self.layers.iter().find(|layer| layer.id == owner);
                        for item in items {
                            let Out::Any(Any::Buffer(bytes)) = item else {
                                continue;
                            };
                            let Some((id, _)) = strokes::record(bytes) else {
                                continue;
                            };
                            if awaiting.contains(&id) {
                                p.page_ink_edits.entry(key.clone()).or_default().insert(id);
                            }
                            if layer.is_some_and(|layer| layer.bases.cut_sources.contains(&id))
                            {
                                p.page_ink.insert(key.clone());
                            }
                        }
                    }
                    Change::Removed(_) => {
                        if self
                            .registered_ink
                            .values()
                            .any(|entry| entry.owner == owner)
                        {
                            p.page_ink.insert(key.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut pending_release = Vec::new();
        for (key, edits) in &p.page_ink_edits {
            let Ok(owner) = key.parse::<Id>() else {
                continue;
            };
            let register = self.ink_placement(&txn, owner);
            for &id in edits {
                let Some(entry) = self
                    .registered_ink
                    .get(&id)
                    .filter(|entry| entry.owner == owner)
                else {
                    continue;
                };
                let value = register
                    .as_ref()
                    .and_then(|map| map.get(&txn, &id.to_string()));
                let Some(Out::Any(Any::Buffer(bytes))) = value else {
                    rebuild.insert(key.clone());
                    continue;
                };
                if page_ink::AttachedInk::decode(&bytes).is_some() {
                    continue;
                }
                if entry.can_cache_release()
                    && destinations::Route::decode(&bytes, true)
                        .is_some_and(|route| route.owner == owner && route.target != owner)
                {
                    pending_release.push((key.clone(), id));
                } else {
                    rebuild.insert(key.clone());
                }
            }
        }
        for (key, ids) in &p.edits {
            for &id in ids {
                if let Some(entry) = self.registered_ink.get(&id) {
                    let edits = p.page_ink_edits.entry(key.clone()).or_default();
                    edits.extend([entry.source(), id]);
                }
            }
        }
        for owner in p.cuts.keys() {
            if self
                .registered_ink
                .values()
                .any(|entry| entry.owner.to_string() == **owner)
                || p.page_ink_edits.contains_key(owner)
                || self.awaiting_ink.contains_key(owner)
            {
                rebuild.insert(owner.clone());
                p.page_ink.insert(owner.clone());
            }
        }
        for key in &p.geometry {
            if self
                .layers
                .iter()
                .any(|l| l.key == *key && l.bases.has_cuts())
            {
                rebuild.insert(key.clone());
            }
        }
        // So can a placement that now attaches it.
        for (key, ids) in &p.page_ink_edits {
            arrived.extend(ids.iter().map(|&id| (key.clone(), id)));
        }
        let node_dirty = p.nodes;
        let (mut shifted, mut blocks_changed) = (false, false);
        for (key, ops) in &mut p.strokes {
            if !rebuild.contains(key)
                && let Some(l) = self.layers.iter_mut().find(|l| l.key == *key)
            {
                let mut dirty = HashSet::new();
                blocks_changed |= l.placements.filter(ops, &mut dirty);
                if !dirty.is_empty() {
                    p.placement.entry(key.clone()).or_default().extend(dirty);
                }
            }
        }
        p.strokes.retain(|(_, ops)| !ops.is_empty());
        let mut clash = false;
        let previous_routes = (p.destinations || !rebuild.is_empty()).then(|| {
            let (routes, twice) = destinations::read_routes(
                &txn,
                &self.destinations,
                &self.buckets,
                &HashSet::new(),
            );
            clash = twice;
            self.routed = destinations::involved(&routes);
            std::mem::replace(&mut self.routes, routes)
        });
        // A route can bring a copy into view from a bucket without a layer. Kept apart from
        // `p.blocks`, which would end a pure move.
        let mut routed_blocks = Vec::new();
        if !everything
            && !settling
            && let Some(previous) = &previous_routes
        {
            for (&(id, ink), route) in &self.routes {
                if previous.get(&(id, ink)) == Some(route) {
                    continue;
                }
                let owner: Arc<str> = route.owner.to_string().into();
                if ink {
                    arrived.push((owner, id));
                } else {
                    routed_blocks.push((owner, id.to_string().into()));
                }
            }
        }
        let pure_move = rebuild.is_empty()
            && p.strokes.is_empty()
            && p.cuts.is_empty()
            && p.geometry.is_empty()
            && p.blocks.is_empty()
            && p.edits.is_empty()
            && node_dirty.is_empty();
        let mut stroke_moved = false;
        let moved = pure_move
            && previous_routes
                .as_ref()
                .and_then(|previous| destinations::single_route_change(&self.routes, previous))
                .is_some_and(|(id, route)| {
                    p.placement
                        .values()
                        .all(|ids| ids.len() == 1 && ids.contains(&id))
                        && p.placement
                            .get(route.target.to_string().as_str())
                            .is_some_and(|ids| ids.len() == 1 && ids.contains(&id))
                        && {
                            if route.ink {
                                if let [(_, released)] = pending_release.as_slice()
                                    && *released == id
                                    && let Some(entry) = self.registered_ink.get(&id)
                                {
                                    stroke_moved = entry.cached_release(
                                        &txn,
                                        &self.buckets,
                                        route,
                                        &mut self.layers,
                                    );
                                    return stroke_moved;
                                }
                                stroke_moved = destinations::project_stroke_move(
                                    &mut self.layers,
                                    &txn,
                                    &self.buckets,
                                    id,
                                    route,
                                );
                                stroke_moved
                            } else {
                                destinations::move_cached_block(&mut self.layers, id, route)
                            }
                        }
                });
        shifted |= stroke_moved;
        blocks_changed |= moved;
        if !moved || pending_release.len() != 1 {
            rebuild.extend(pending_release.into_iter().map(|(key, _)| key));
        }
        let affected: HashSet<_> = rebuild
            .iter()
            .chain(p.cuts.keys())
            .chain(p.geometry.iter())
            .chain(p.blocks.iter().map(|(key, _)| key))
            .chain(p.strokes.iter().filter_map(|(key, ops)| {
                (!self.is_unrouted_tail(&txn, key, ops)).then_some(key)
            }))
            .filter(|key| self.routed.contains(*key))
            .filter_map(|key| key.parse().ok())
            .collect();
        let affected = if !affected.is_empty() || (previous_routes.is_some() && !moved) {
            let repaged =
                |id, old: Option<destinations::Route>, new: Option<_>| match (old, new) {
                    // A pinned piece stops inheriting the page it may be showing on.
                    (_, Some(_)) => {
                        let winner = self.layers.iter().find_map(|l| l.bases.winner(id));
                        self.registered_ink.contains_key(&winner.unwrap_or(id))
                    }
                    // One replaced by a page placement is handled as page ink; one removed may inherit.
                    (Some(old), None) => {
                        self.registered_ink
                            .values()
                            .any(|entry| entry.owner == old.owner)
                            && self.ink_placement(&txn, old.owner).is_some_and(|map| {
                                !matches!(map.get(&txn, &id.to_string()),
                                    Some(Out::Any(Any::Buffer(bytes)))
                                        if page_ink::AttachedInk::decode(&bytes).is_some())
                            })
                    }
                    (None, None) => false,
                };
            destinations::affected_component(
                &self.routes,
                previous_routes.as_ref(),
                affected,
                repaged,
            )
        } else {
            affected
        };
        rebuild.extend(affected.iter().map(|id| Arc::from(id.to_string())));
        for (key, keys) in p.placement {
            if !rebuild.contains(&key)
                && let Some(l) = self.layers.iter_mut().find(|l| l.key == key)
                && let Some(Out::YMap(map)) = self.buckets.get(&txn, &key)
            {
                l.placements.refresh(&txn, &map, Some(&keys));
                blocks_changed = true;
            }
        }
        for (key, ids) in p.cuts {
            if rebuild.contains(&key) {
                continue;
            }
            if !p.geometry.contains(&key)
                && !p.strokes.iter().any(|(k, _)| *k == key)
                && let Some(layer) = self.layers.iter_mut().find(|l| l.key == key)
                && let Some(Out::YMap(map)) = self.buckets.get(&txn, &key)
                && layer.reproject_cuts(&txn, &map, ids)
            {
                shifted = true;
            } else {
                rebuild.insert(key);
            }
        }
        for (key, ops) in &p.strokes {
            let Some(l) = self.layers.iter_mut().find(|l| l.key == *key) else {
                continue;
            };
            if rebuild.contains(key) {
                continue;
            }
            let mut i = 0;
            if let Some(physical) = &mut l.bases.physical {
                // A layer with split pieces has different physical and visible lengths.
                // A raw tail append still avoids rebuilding other strokes.
                let (at, tail) = match ops.as_slice() {
                    [Change::Retain(n), Change::Added(v)] => (*n, v),
                    [Change::Added(v)] => (0, v),
                    _ => {
                        rebuild.insert(key.clone());
                        continue;
                    }
                };
                let Some(Out::YMap(m)) = self.buckets.get(&txn, key) else {
                    continue;
                };
                if stroke_array(&txn,&m).is_none_or(|a|a.len(&txn) as usize != at as usize + tail.len() + l.placements.markers.len())
                    || tail.iter().any(|value|matches!(value,Out::Any(Any::Buffer(b)) if strokes::record(b).is_some_and(|(id,_)|l.bases.cut_sources.contains(&id)))) {
                    rebuild.insert(key.clone());
                    continue;
                }
                physical.extend(at..at + tail.len() as u32);
                i = l.stroke_bounds.len();
            }

            for op in ops {
                match op {
                    Change::Retain(n) if !l.bases.has_cuts() => i += *n as usize,
                    Change::Retain(_) => i = l.stroke_bounds.len(),
                    Change::Removed(n) => {
                        let n = (*n as usize).min(l.stroke_bounds.len().saturating_sub(i));
                        l.stroke_bounds.drain(i..i + n);
                        l.bases.drain(i..i + n);

                        l.removed.extend(std::iter::repeat_n(i as u32, n));
                        shifted |= n > 0;
                    }
                    // ponytail: an insert below existing strokes (concurrent appends) rebuilds that layer; splice into Ink if it shows up in profiles.
                    Change::Added(v) if i == l.stroke_bounds.len() => {
                        // A peer can send a map edit before the originating
                        // client's array insertion reaches this replica.
                        let props = match self.buckets.get(&txn, key) {
                            Some(Out::YMap(m)) => Some(strokes::Properties::read(&txn, &m))
                                .filter(|p| !p.empty(&txn)),
                            _ => None,
                        };
                        for item in v {
                            l.bases.append(item);
                            l.stroke_bounds.push(stroke_bounds(item));
                            let index = l.strokes() - 1;
                            if let Some(props) = &props
                                && let Some((id, _)) = l.bases.get(index)
                            {
                                props.refresh(&txn, &mut l.bases, id);
                                l.refresh_stroke(index);
                            }
                        }
                        i += v.len();
                        if !l.bases.shadowed.is_empty() {
                            rebuild.insert(key.clone());
                            break;
                        }
                    }
                    Change::Added(_) => {
                        rebuild.insert(key.clone());
                        break;
                    }
                }
            }
        }
        for (key, ids) in p.edits {
            if rebuild.contains(&key) {
                continue;
            }
            let Some(Out::YMap(m)) = self.buckets.get(&txn, &key) else {
                continue;
            };
            let props = strokes::Properties::read(&txn, &m);
            let Ok(owner) = key.parse::<Id>() else {
                continue;
            };
            for id in ids {
                let Some(layer) = self.layers.iter_mut().find(|l| {
                    l.imports.get(&id) == Some(&owner)
                        || (l.id == owner && l.stroke_index(id).is_some())
                }) else {
                    continue;
                };
                if let Some(i) = layer.stroke_index(id)
                    && let Some((id, _)) = layer.bases.get(i)
                {
                    props.refresh(&txn, &mut layer.bases, id);
                    layer.refresh_stroke(i);
                    layer.note_edit(id);
                }
            }
        }
        // Bumped before rebuilding so rebuilt layers carry a fresh epoch.
        self.epoch += (shifted || !rebuild.is_empty()) as u64;
        let mut live = HashSet::new();
        for key in &rebuild {
            let old = self
                .layers
                .iter()
                .position(|l| l.key == *key)
                .map(|i| self.layers.remove(i));
            blocks_changed = true;
            let (Some(Out::YMap(m)), Ok(id)) =
                (self.buckets.get(&txn, key), key.parse::<LayerId>())
            else {
                continue;
            };
            let meta = match self.layer_records.get(&txn, key) {
                Some(Out::YMap(meta)) => {
                    live.insert(id);
                    meta
                }
                _ if self.routed.contains(key)
                    || p.page_ink.contains(key)
                    || p.page_ink_edits.contains_key(key)
                    || self.registered_ink.values().any(|entry| entry.owner == id) =>
                {
                    m.clone()
                }
                _ => continue,
            };
            let mut layer = parse_layer(&txn, key.clone(), id, &m, &meta, self.epoch);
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
        let mut affected = affected;
        if settling {
            let taken;
            (self.shadowed, taken) = identity::settle_repeats(
                &txn,
                &mut self.layers,
                &self.destinations,
                &self.buckets,
                &live,
            );
            self.doubled = taken;
            // Routes and registers are read again, less what is shadowed.
            let (routes, _) = destinations::read_routes(
                &txn,
                &self.destinations,
                &self.buckets,
                &self.shadowed,
            );
            self.routed = destinations::involved(&routes);
            self.routes = routes;
            affected = self.layers.iter().map(|l| l.id).collect();
            self.registered_ink.clear();
            self.awaiting_ink.clear();
        }
        if !affected.is_empty() {
            clash |= destinations::project(
                &txn,
                &self.buckets,
                &mut self.layers,
                &self.routes,
                &live,
                &affected,
            );
        }
        for key in p.meta.iter().filter(|k| !rebuild.contains(*k)) {
            let (Some(l), Some(Out::YMap(m))) = (
                self.layers.iter_mut().find(|l| l.key == *key),
                self.layer_records.get(&txn, key),
            ) else {
                continue;
            };
            (l.placement, l.visible, l.locked) = layer_meta(&txn, &m);
        }
        let mut changed = HashMap::<_, HashMap<Id, _>>::new();
        for (key, bkey) in p.blocks.iter().filter(|(k, _)| !rebuild.contains(k)) {
            if let Ok(id) = bkey.parse() {
                changed.entry(key).or_default().insert(id, bkey);
            }
        }
        for (key, mut ids) in changed {
            let Some(l) = self.layers.iter_mut().find(|l| l.key == *key) else {
                continue;
            };
            let Some(Out::YMap(layer)) = self.buckets.get(&txn, key) else {
                continue;
            };
            let Some(Out::YMap(blocks)) = layer.get(&txn, "blocks") else {
                continue;
            };
            blocks_changed = true;
            let mut parse = |id, key: &Arc<str>, old: Option<&Block>| {
                let Out::YMap(map) = blocks.get(&txn, key)? else {
                    return None;
                };
                let mut b = block::parse(&txn, id, &map)?;
                if let BlockKind::Page(page) = &mut b.kind {
                    let was = match old.map(|b| &b.kind) {
                        Some(BlockKind::Page(op)) => op.nodes.as_slice(),
                        _ => &[],
                    };
                    stamp(&mut self.node_rev, was, &mut page.nodes);
                }
                Some(b)
            };
            let old_len = l.blocks.len();
            let mut reorder = false;
            l.blocks.retain_mut(|old| {
                let Some(key) = ids.remove(&old.id) else {
                    return true;
                };
                let Some(b) = parse(old.id, key, Some(old)) else {
                    return false;
                };
                reorder |= b.stack_key() != old.stack_key();
                *old = b;
                true
            });
            if reorder || !ids.is_empty() || l.blocks.len() != old_len {
                l.placements.order.take();
            }
            if reorder || !ids.is_empty() {
                l.blocks
                    .extend(ids.into_iter().filter_map(|(id, key)| parse(id, key, None)));
                l.blocks.sort_by_key(Block::stack_key);
            }
        }
        for key in &rebuild {
            if self
                .registered_ink
                .values()
                .any(|entry| entry.owner.to_string() == **key)
            {
                p.page_ink.insert(key.clone());
            }
        }
        let mut rehang = None;
        let reproject_pages = ((!rebuild.is_empty() || !p.blocks.is_empty())
            && !self.registered_ink.is_empty())
            || (!node_dirty.is_empty() && self.projected_ink.len() < self.registered_ink.len());
        if !p.page_ink.is_empty() || !p.page_ink_edits.is_empty() || reproject_pages {
            let changed = Self::refresh_registered_ink(
                &txn,
                &self.buckets,
                (&mut self.registered_ink, &mut self.awaiting_ink),
                &self.layers,
                &p.page_ink,
                p.page_ink_edits,
                &mut self.origins,
                p.page_ink_fresh,
                &self.shadowed,
                &mut clash,
            );
            if reproject_pages || !changed.is_empty() {
                let parked = if reproject_pages {
                    self.registered_ink.keys().copied().collect()
                } else {
                    changed.clone()
                };
                let parked = parked.into_iter().filter_map(|id| {
                    let entry = self.registered_ink.get(&id)?;
                    (!entry.suppressed()).then_some((entry.owner, id))
                });
                let shifted = Self::park_free_ink(&mut self.layers, parked);
                self.epoch += u64::from(shifted);
                if !rebuild.is_empty() {
                    self.layers.retain(|layer| {
                        !rebuild.contains(&layer.key) || live.contains(&layer.id)
                    });
                }
                let rehang_ids = (!reproject_pages).then(|| changed.clone());
                Self::project_registered_ink(
                    &txn,
                    &self.buckets,
                    &self.registered_ink,
                    &mut self.layers,
                    (&mut self.projected_ink, &mut self.unprojected_ink),
                    &mut self.origins,
                    (!reproject_pages).then_some(changed),
                );
                rehang = Some(rehang_ids);
                blocks_changed = true;
            }
        }
        if !rebuild.is_empty() {
            self.layers
                .retain(|layer| !rebuild.contains(&layer.key) || live.contains(&layer.id));
        }
        drop(txn);
        // A block moved in place takes its frame's ink along without reprojecting it.
        if moved && !self.registered_ink.is_empty() {
            self.hang_ink(None, None);
        } else if let Some(ids) = rehang {
            self.hang_ink(ids.as_ref(), p.page_ink_fresh);
        }
        let node_pages: Vec<_> = node_dirty
            .into_iter()
            .filter(|(k, _)| !rebuild.contains(&k.0) && !p.blocks.contains(k))
            .collect();
        for ((key, bkey), dirty) in node_pages {
            let Ok(bid) = bkey.parse::<BlockId>() else {
                continue;
            };
            let Some((layer, _)) = self.find_block(bid) else {
                continue;
            };
            if self.owner(layer, bid).to_string() != key.as_ref() {
                continue;
            }
            if dirty.order || !self.reread_some(layer, bid, &dirty.ids) {
                blocks_changed |= self.reorder_nodes(layer, bid, Some(&dirty.ids));
            } else {
                blocks_changed = true;
            }
        }
        self.blocks_rev += blocks_changed as u64;
        self.relocate();
        if p.layer_order || !rebuild.is_empty() || !p.meta.is_empty() {
            self.sort();
        }
        p.blocks.extend(routed_blocks);
        // Two register entries of one UUID stay, though neither may show and lose just now.
        self.doubled |= settling && clash;
        if !settling && (clash || self.repeated(&arrived, &p.blocks, everything)) {
            self.doubled = true;
            self.project_pending();
        }
    }

    /// Takes each `(owner, id)` stroke that is attached elsewhere out of its layer.
    fn park_free_ink(layers: &mut [Layer], inks: impl Iterator<Item = (Id, Id)>) -> bool {
        let inks: Vec<_> = inks.collect();
        let mut changed = false;
        for layer in layers {
            let mut gone: Vec<u32> = inks
                .iter()
                .filter_map(|&(owner, id)| {
                    let index = layer.stroke_index(id)?;
                    (layer.bases.get(index).is_some_and(|(key, _)| key == id)
                        && layer.imports.get(&id).copied().unwrap_or(layer.id) == owner)
                        .then(|| {
                            layer.imports.remove(&id);
                            index
                        })
                })
                .collect();
            if gone.is_empty() {
                continue;
            }
            gone.sort_unstable();
            layer.bases.park(&gone);
            strokes::remove_sorted(&mut layer.stroke_bounds, &gone);
            layer.placements.order.take();
            // Replayed one at a time, so highest first keeps each index valid.
            layer.removed.extend(gone.into_iter().rev());
            changed = true;
        }
        changed
    }

    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// Bumps when a remote update shifts stroke indices or rebuilds a layer; stroke handles from before are stale then.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    fn layer_record(&self, id: LayerId) -> Option<MapRef> {
        match self
            .layer_records
            .get(&self.doc.transact(), &id.to_string())
        {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        }
    }

    fn bucket_map(&self, id: LayerId) -> Option<MapRef> {
        match self.buckets.get(&self.doc.transact(), &id.to_string()) {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        }
    }

    fn layer_markers(&self, txn: &impl ReadTxn) -> Vec<placement::Marker> {
        self.layer_order
            .iter(txn)
            .enumerate()
            .filter_map(|(at, v)| placement::Marker::read(at as u32, &v))
            .collect()
    }

    fn sort(&mut self) {
        let mut positions = HashMap::new();
        for marker in self.layer_markers(&self.doc.transact()) {
            positions
                .entry((marker.id, marker.token))
                .or_insert(marker.at);
        }
        self.layers.sort_by_key(|l| {
            let at = l
                .placement
                .and_then(|token| positions.get(&(l.id, token)).copied());
            (at.unwrap_or(u32::MAX), l.id)
        });
        for (index, l) in self.layers.iter_mut().enumerate() {
            l.order = index as f64;
        }
    }

    pub fn add_layer(&mut self) -> LayerId {
        let id = Id::new();
        let mut txn = self.doc.transact_mut_with(LOCAL);
        let (marker, value) = placement::Marker::new(self.layer_order.len(&txn), id);
        self.layer_order.push_back(&mut txn, value);
        let metadata = MapPrelim::from_iter([
            ("placement", In::from(marker.token_bytes())),
            ("visible", In::from(Any::from(true))),
        ]);
        let layer = MapPrelim::from_iter([
            ("strokes", In::from(ArrayPrelim::default())),
            (strokes::FIELDS[0], In::from(MapPrelim::default())),
            (strokes::FIELDS[1], In::from(MapPrelim::default())),
            (strokes::FIELDS[2], In::from(MapPrelim::default())),
            (strokes::FIELDS[3], In::from(MapPrelim::default())),
            (strokes::CUTS, In::from(MapPrelim::default())),
            (placement::ACTIVE, In::from(MapPrelim::default())),
            (destinations::INK_PLACEMENT, In::from(MapPrelim::default())),
            ("blocks", In::from(MapPrelim::default())),
        ]);
        let key: Arc<str> = id.to_string().into();
        self.layer_records.insert(&mut txn, key.clone(), metadata);
        self.buckets.insert(&mut txn, key.clone(), layer);
        drop(txn);
        self.layers.push(Layer {
            id,
            order: self.layers.len() as f64,
            placement: Some(marker.token),
            visible: true,
            locked: false,
            key,
            epoch: self.epoch,
            stroke_bounds: Vec::new(),
            bases: strokes::Bases::default(),
            imports: HashMap::new(),
            attached: Vec::new(),
            sources: 0,
            placements: placement::Placements::default(),
            removed: Vec::new(),
            edited: Vec::new(),
            edit_base: 0,
            splice_revision: 0,
            splices: Vec::new(),
            blocks: Vec::new(),
        });
        // A layer can have a valid token before its sequence record arrives.
        // Keep unresolved entries at the same end as a fresh projection.
        self.sort();
        id
    }

    pub fn remove_layer(&mut self, id: LayerId) {
        let Some(layer) = self.layers.iter().find(|l| l.id == id) else {
            return;
        };
        if layer.locked
            || layer
                .blocks
                .iter()
                .any(|block| self.block_delete_locked(block.id))
            || self.layer_has_locked_stroke(layer)
        {
            return;
        }
        let pages: HashSet<_> = layer
            .blocks
            .iter()
            .filter(|block| matches!(block.kind, BlockKind::Page(_) | BlockKind::Pdf { .. }))
            .map(|block| block.id)
            .collect();
        let detached = self.attachments_to(&pages, Some(id));
        let keep_bucket = self
            .layers
            .iter()
            .any(|l| l.imports.values().any(|&owner| owner == id))
            || self.retains_page_ink(id, &pages);
        let mut dead: HashSet<_> = layer.blocks.iter().map(|block| block.id).collect();
        if !keep_bucket {
            dead.extend(
                self.routes
                    .iter()
                    .filter(|(_, route)| route.owner == id)
                    .map(|(&(id, _), _)| id),
            );
        }
        let mut txn = self.doc.transact_mut_with(CUT);
        for page in &pages {
            self.delete_observed_page_ink(&mut txn, *page);
        }
        self.forget_routes_markers(&mut txn, &dead);
        for id in dead {
            if let Some(route) = self.routes.get(&(id, true)) {
                self.remove_ink_route(&mut txn, route.owner, id);
            }
            self.destinations.remove(&mut txn, &id.to_string());
        }
        for (_, map, rect) in &detached {
            Self::write_unanchor(&mut txn, map, *rect);
        }
        // A layer can contain data owned by several buckets. Delete only the
        // contents visible here, preserving other layers' shared text parents.
        if keep_bucket || !layer.imports.is_empty() {
            for block in &layer.blocks {
                let owner = layer.imports.get(&block.id).copied().unwrap_or(id);
                if (owner != id || keep_bucket)
                    && let Some(Out::YMap(m)) = self.buckets.get(&txn, &owner.to_string())
                    && let Some(Out::YMap(blocks)) = m.get(&txn, "blocks")
                {
                    blocks.remove(&mut txn, &block.id.to_string());
                }
            }
            let indices = (0..layer.strokes()).filter(|&i| {
                keep_bucket
                    || layer
                        .bases
                        .get(i)
                        .is_some_and(|(uuid, _)| layer.imports.contains_key(&uuid))
            });
            self.erase_routed(&mut txn, layer, indices);
        }
        if !keep_bucket {
            self.buckets.remove(&mut txn, &id.to_string());
        }
        for marker in self
            .layer_markers(&txn)
            .into_iter()
            .rev()
            .filter(|m| m.id == id)
        {
            self.layer_order.remove(&mut txn, marker.at);
        }
        self.layer_records.remove(&mut txn, &id.to_string());
        drop(txn);
        self.pending
            .lock()
            .unwrap()
            .layers
            .insert(layer.key.clone());
        for (id, _, _) in detached {
            self.origins.remove(&id);
        }
        self.project_pending();
    }

    /// `index` = position in bottom->top order after the move.
    pub fn move_layer(&mut self, id: LayerId, index: usize) {
        if self.layer_locked(id) {
            return;
        }
        let Some(pos) = self.layers.iter().position(|l| l.id == id) else {
            return;
        };
        let index = index.min(self.layers.len() - 1);
        if index == pos {
            return;
        }
        let Some(map) = self.layer_record(id) else {
            return;
        };
        let before = self.layers.iter().filter(|l| l.id != id).nth(index);
        let mut txn = self.doc.transact_mut_with(LOCAL);
        let markers = self.layer_markers(&txn);
        let gap = markers
            .iter()
            .find(|m| before.is_some_and(|l| l.id == m.id && l.placement == Some(m.token)))
            .map_or(self.layer_order.len(&txn), |m| m.at);
        let mut at = gap;
        for m in markers.iter().rev().filter(|m| m.id == id) {
            self.layer_order.remove(&mut txn, m.at);
            at -= u32::from(m.at < gap);
        }
        let (marker, value) = placement::Marker::new(at, id);
        self.layer_order.insert(&mut txn, at, value);
        map.insert(&mut txn, "placement", marker.token_bytes());
        drop(txn);
        self.layers[pos].placement = Some(marker.token);
        self.sort();
    }

    /// Moves one step up (`delta > 0`) or down the stack; a no-op at either end.
    pub fn shift_layer(&mut self, id: LayerId, delta: isize) {
        let Some(pos) = self.layers.iter().position(|l| l.id == id) else {
            return;
        };
        let to = pos.saturating_add_signed(delta).min(self.layers.len() - 1);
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
            self.layer_record(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return;
        };
        map.insert(&mut self.doc.transact_mut_with(LOCAL), "visible", visible);
        layer.visible = visible;
    }

    pub fn stroke_id(&self, layer: LayerId, index: u32) -> Option<Id> {
        Some(
            self.layers
                .iter()
                .find(|l| l.id == layer)?
                .bases
                .get(index)?
                .0,
        )
    }

    pub fn add_stroke(&mut self, id: LayerId, l0: &[[u32; 2]]) {
        self.insert_stroke(id, Id::new(), l0);
    }

    fn insert_stroke(&mut self, id: LayerId, stroke: Id, l0: &[[u32; 2]]) {
        if l0.len() >= 2 {
            self.insert_stroke_record(id, stroke_blob(stroke, l0), stroke::bounds(l0));
        }
    }

    pub fn add_stroke_geometry(
        &mut self,
        layer: LayerId,
        geometry: &impl stroke::Record,
    ) -> Option<Id> {
        let bytes = geometry.record();
        let bounds = stroke::Body::parse(&bytes)?.bounds(None)?;
        if self.layer_locked(layer) || !self.layers.iter().any(|entry| entry.id == layer) {
            return None;
        }
        let id = Id::new();
        self.insert_stroke_record(layer, stroke_blob_bytes(id, &bytes), bounds);
        Some(id)
    }

    fn insert_stroke_record(&mut self, id: LayerId, value: Any, bounds: [f32; 4]) {
        if self.layer_locked(id) {
            return;
        }
        let color = match &value {
            Any::Buffer(bytes) if !self.declared_colors.is_empty() => strokes::record(bytes)
                .and_then(|(_, body)| stroke::first_color(body))
                .and_then(|color| self.color_entry(color)),
            _ => None,
        };
        let (Some(map), Some(layer)) = (
            self.bucket_map(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return;
        };
        let mut txn = self.doc.transact_mut_with(LOCAL);
        if let Some(color) = &color {
            color.write(&mut txn);
        }
        let strokes = match map.get(&txn, "strokes") {
            Some(Out::YArray(a)) => a,
            _ => map.insert(&mut txn, "strokes", ArrayPrelim::default()),
        };
        if layer.bases.has_cuts() {
            layer
                .bases
                .physical
                .as_mut()
                .unwrap()
                .push(strokes.len(&txn) - layer.placements.markers.len() as u32);
        }
        layer.placements.order.take();
        layer.bases.push(&value);
        strokes.push_back(&mut txn, value);
        layer.stroke_bounds.push(bounds);
    }

    /// Removes the strokes at ascending `indices` and adds `added` on top of the layer, in one transaction.
    // ponytail: fragments land on top of the layer instead of where the stroke was; insert in place once the stroke caches track inserts.
    pub fn replace_strokes(&mut self, id: LayerId, indices: &[u32], added: &[Vec<[u32; 2]>]) {
        if self.layer_locked(id) || added.iter().any(|v| v.len() < 2) {
            return;
        }
        let unlocked = self.unlocked_strokes(id, indices);
        if !added.is_empty() && unlocked.len() != indices.len() {
            return;
        }
        let indices = unlocked.as_ref();
        if self.layers.iter().any(|l| l.id == id && l.bases.has_cuts()) {
            self.replace_with_cuts(id, indices, added);
            return;
        }
        let (Some(map), Some(layer)) = (
            self.bucket_map(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return;
        };
        let mut txn = self.doc.transact_mut_with(LOCAL);
        let strokes = match map.get(&txn, "strokes") {
            Some(Out::YArray(a)) => a,
            _ if added.is_empty() => return,
            _ => map.insert(&mut txn, "strokes", ArrayPrelim::default()),
        };
        let props = strokes::Properties::read(&txn, &map);

        layer.placements.order.take();
        layer.placements.forget(
            &mut txn,
            &map,
            indices
                .iter()
                .filter_map(|&i| layer.bases.get(i).map(|v| v.0)),
        );
        let mut end = layer.strokes();
        let mut pending: Option<std::ops::Range<u32>> = None;
        let mut remove = |run: std::ops::Range<u32>| {
            if !props.empty(&txn) {
                for i in run.clone() {
                    if let Some((uuid, _)) = layer.bases.get(i) {
                        props.remove(&mut txn, uuid);
                    }
                }
            }
            layer
                .placements
                .remove_sources(&mut txn, &strokes, run.clone());
            let range = run.start as usize..run.end as usize;
            layer.stroke_bounds.drain(range.clone());
            layer.bases.drain(range);
            layer.removed.extend(run.rev());
        };
        for &i in indices.iter().rev() {
            if i >= end {
                continue;
            }
            end = i;
            match &mut pending {
                Some(run) if run.start == i + 1 => run.start = i,
                _ => {
                    if let Some(run) = pending.replace(i..i + 1) {
                        remove(run);
                    }
                }
            }
        }
        if let Some(run) = pending {
            remove(run);
        }
        let added: Vec<_> = added
            .iter()
            .map(|l0| fragment_blob(Id::new(), l0))
            .collect();
        layer
            .stroke_bounds
            .extend(added.iter().map(stroke_bounds_of));
        let len = strokes.len(&txn);
        strokes.insert_range(
            &mut txn,
            len,
            added.into_iter().inspect(|value| {
                layer.bases.push(value);
            }),
        );
        drop(txn);
        if self.doubled {
            self.project_pending();
        }
    }

    /// Does nothing for an out-of-range index.
    pub fn remove_stroke(&mut self, id: LayerId, index: u32) {
        if self.is_locked(&ElementHandle::Stroke { layer: id, index }) {
            return;
        }
        if self.layers.iter().any(|l| l.id == id && l.bases.has_cuts()) {
            self.replace_with_cuts(id, &[index], &[]);
            return;
        }
        let (Some(map), Some(layer)) = (
            self.bucket_map(id),
            self.layers.iter_mut().find(|l| l.id == id),
        ) else {
            return;
        };
        if index as usize >= layer.stroke_bounds.len() {
            return;
        }
        let mut txn = self.doc.transact_mut_with(LOCAL);
        if let Some(a) = stroke_array(&txn, &map) {
            if let Some((uuid, _)) = layer.bases.get(index) {
                strokes::Properties::read(&txn, &map).remove(&mut txn, uuid);
                layer
                    .placements
                    .forget(&mut txn, &map, std::iter::once(uuid));
            }
            layer
                .placements
                .remove_sources(&mut txn, &a, index..index + 1);
            layer.stroke_bounds.remove(index as usize);
            layer.bases.drain(index as usize..index as usize + 1);

            layer.removed.push(index);
        }
        drop(txn);
        // Another bucket's record of this UUID now shows (D111).
        if self.doubled {
            self.project_pending();
        }
    }

    /// `None` for a missing or malformed entry.
    pub fn stroke(&self, id: LayerId, index: u32) -> Option<Vec<[u32; 2]>> {
        self.layers.iter().find(|l| l.id == id)?.bases.points(index)
    }

    pub fn display_stroke(&self, layer: LayerId, index: u32) -> Option<stroke::Geometry> {
        self.layers
            .iter()
            .find(|entry| entry.id == layer)?
            .bases
            .display(index)
    }

    pub fn remove(&mut self, e: &ElementHandle) {
        match e {
            ElementHandle::Block(id) => self.remove_block(*id),
            ElementHandle::Stroke { layer, index } => self.remove_stroke(*layer, *index),
            ElementHandle::Ink { page, id } => self.remove_ink(*page, *id),
        }
    }

    /// The stored transform of a page or PDF, which everything hung on it is drawn through.
    pub fn frame_affine(&self, frame: BlockId) -> Option<crate::transform::Affine> {
        self.find_block(frame).and_then(|(_, b)| b.affine())
    }

    /// `p` in the layout space of `frame`; unchanged without a transform, `None` when collapsed.
    pub fn frame_point(&self, frame: BlockId, p: [f32; 2]) -> Option<[f32; 2]> {
        match self.frame_affine(frame) {
            Some(affine) => affine.inverse().map(|inverse| inverse.apply(p)),
            None => Some(p),
        }
    }

    /// [x, y, w, h] in world units, as shown; `None` for a missing or malformed element.
    pub fn bounds(&self, e: &ElementHandle) -> Option<[f32; 4]> {
        let ElementHandle::Ink { page, .. } = e else {
            return match e {
                ElementHandle::Block(id) => self.find_block(*id)?.1.visual_bounds(),
                _ => self.layout_bounds(e),
            };
        };
        let ElementHandle::Ink { id, .. } = e else {
            return None;
        };
        let bounds = self.layout_bounds(e)?;
        Some(
            self.ink_affine(*page, *id)
                .map_or(bounds, |affine| affine.bounds(bounds)),
        )
    }

    /// The authored box, before any stored block or frame transform.
    pub fn layout_bounds(&self, e: &ElementHandle) -> Option<[f32; 4]> {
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
                if let Some(([ox, oy], ink)) = self.ink_origin(*page, *id) {
                    let b = ink.bounds;
                    return Some([b[0] + ox, b[1] + oy, b[2] - b[0], b[3] - b[1]]);
                }
                let txn = self.doc.transact();
                let ink = self
                    .read_pdf_ink(&txn, *id, &mut Default::default())
                    .or_else(|| self.read_fallback_ink(&txn, *id, &mut Default::default()))?;
                let [x, y, right, bottom] = ink.bounds;
                (ink.page == *page).then_some([x, y, right - x, bottom - y])
            }
        }
    }

    /// Stroke placement and uniform resizing preserve the original handle and stacking order.
    pub fn set_rect(&mut self, e: &ElementHandle, rect: [f32; 4]) -> Option<ElementHandle> {
        if self.is_locked(e) {
            return None;
        }
        match e {
            ElementHandle::Block(id) => {
                self.set_block_rect(*id, rect);
                Some(e.clone())
            }
            ElementHandle::Stroke { layer, index } => {
                let from = self.layout_bounds(e)?;
                if !rect.iter().all(|v| v.is_finite()) {
                    return None;
                }
                let changed = if from[2..] == rect[2..] {
                    self.translate_strokes(
                        *layer,
                        &[*index],
                        [rect[0] - from[0], rect[1] - from[1]],
                    ) == 1
                } else {
                    self.resize_stroke(*layer, *index, from, rect)
                };
                changed.then(|| e.clone())
            }
            ElementHandle::Ink { page, id } => {
                // Layout units run along the frame's axes, so a world rect needs the full map.
                if self.ink_affine(*page, *id).is_some() {
                    let from = self.bounds(e)?;
                    let map = crate::transform::Affine::between(from, rect);
                    return (from == rect || self.transform_ink(&[(*page, *id)], map) == 1)
                        .then(|| e.clone());
                }
                if self.pdf_ink_target(*page, *id).is_some() {
                    let from = self.layout_bounds(e)?;
                    return self
                        .resize_registered_ink(*page, *id, from, rect)
                        .then(|| e.clone());
                }
                let ([ox, oy], ink) = self.ink_origin(*page, *id)?;
                let b = ink.bounds;
                let from = [b[0], b[1], b[2] - b[0], b[3] - b[1]];
                let to = [rect[0] - ox, rect[1] - oy, rect[2], rect[3]];
                self.resize_registered_ink(*page, *id, from, to)
                    .then(|| e.clone())
            }
        }
    }

    pub fn strokes(&self, id: LayerId, from: usize) -> Vec<Vec<[u32; 2]>> {
        let Some(l) = self.layers.iter().find(|l| l.id == id) else {
            return Vec::new();
        };
        (from..l.strokes() as usize)
            .filter_map(|i| l.bases.points(i as u32))
            .collect()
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

    fn block_kind_color(&mut self, kind: &BlockKind) -> Option<palette::ColorEntry> {
        let (BlockKind::Shape { color, .. }
        | BlockKind::Text { color, .. }
        | BlockKind::Latex { color, .. }) = kind
        else {
            return None;
        };
        self.color_entry(u8::try_from(*color).ok()?)
    }

    /// A page starts without nodes whatever `kind` holds; add them with `insert_node`.
    pub fn add_block(
        &mut self,
        layer: LayerId,
        rect: [f32; 4],
        kind: BlockKind,
    ) -> Option<BlockId> {
        self.add_block_with(layer, rect, kind, Vec::new())
    }

    /// A text box with its own face, in one undo step.
    pub fn add_text_block(
        &mut self,
        layer: LayerId,
        rect: [f32; 4],
        kind: BlockKind,
        face: &TextFace,
    ) -> Option<BlockId> {
        matches!(kind, BlockKind::Text { .. }).then_some(())?;
        self.add_block_with(layer, rect, kind, face.fields())
    }

    fn add_block_with(
        &mut self,
        layer: LayerId,
        rect: [f32; 4],
        mut kind: BlockKind,
        extra: Vec<(&'static str, Any)>,
    ) -> Option<BlockId> {
        if self.layer_locked(layer)
            || !block::admit(&mut kind, None)
            || !block::valid_rect(rect)
        {
            return None;
        }
        if let BlockKind::Page(p) = &mut kind {
            // The ink's sticky positions belong to the source page's node array.
            if !p.ink.is_empty() {
                return None;
            }
            p.nodes.clear();
        }
        let color = self.block_kind_color(&kind);
        let map = self.bucket_map(layer)?;
        let id = Id::new();
        let existing = self.blocks(layer);
        let boundary = existing.partition_point(|b| b.kind.is_background());
        let at = if kind.is_background() {
            boundary
        } else {
            existing.len()
        };
        // Both bands are sorted independently. Preserve the layer-wide
        // insertion rank if a later kind change crosses the boundary.
        let order = existing[..boundary]
            .last()
            .into_iter()
            .chain(existing.last())
            .map(|b| b.order)
            .max()
            .map_or(Some(0), |rank| rank.checked_add(1))?;
        let mut txn = self.doc.transact_mut_with(LOCAL);
        if let Some(color) = &color {
            color.write(&mut txn);
        }
        let blocks = match map.get(&txn, "blocks") {
            Some(Out::YMap(m)) => m,
            _ => map.insert(&mut txn, "blocks", MapPrelim::default()),
        };
        let fields = block::rect_fields(rect)
            .into_iter()
            .chain([("order", Any::from(f64::from(order)))])
            .chain(block::kind_fields(&kind))
            .chain(extra)
            .chain(match &kind {
                BlockKind::Pdf { blob, pages } => {
                    Some(("pdfSource", block::write_pdf_source(blob, pages, None)))
                }
                _ => None,
            });
        let fields = fields.map(|(k, v)| {
            if k == "text"
                && let Any::String(value) = &v
            {
                (k, In::from(yrs::TextPrelim::new(value.as_ref())))
            } else {
                (k, In::from(v))
            }
        });
        let row = blocks.insert(&mut txn, id.to_string(), MapPrelim::from_iter(fields));
        Self::create_shared(&mut txn, &row, &kind, &self.peer);
        self.layers
            .iter_mut()
            .find(|l| l.id == layer)?
            .placements
            .append(&mut txn, &map, id);
        drop(txn);
        let l = self.layers.iter_mut().find(|l| l.id == layer)?;
        l.blocks.insert(
            at,
            Block {
                id,
                order,
                rect,
                kind,
                anchor: None,
                transform: crate::transform::Transform::IDENTITY,
            },
        );
        self.blocks_rev += 1;
        Some(id)
    }

    /// The containers a kind's concurrent first writes must share, and a recording slot's owner.
    fn create_shared(
        txn: &mut yrs::TransactionMut,
        row: &MapRef,
        kind: &BlockKind,
        peer: &str,
    ) {
        let mut ensure = |map: &MapRef, key: &str, value: In| {
            if map.get(txn, key).is_none() {
                map.insert(txn, key, value);
            }
        };
        let empty = || In::from(MapPrelim::default());
        match kind {
            BlockKind::Audio { .. } => {
                ensure(row, audio::CREATOR, In::from(Any::from(peer)));
                ensure(row, audio::CAPTIONS, empty());
            }
            BlockKind::Pdf { .. } => {
                ensure(row, pdf::PAGE_TEXT, empty());
                ensure(row, pdf::ORDER, In::from(pdf::order_prelim()));
            }
            BlockKind::Page(_) => {
                ensure(row, block::NODES, empty());
                ensure(
                    row,
                    block::NODE_ORDER,
                    In::from(yrs::ArrayPrelim::default()),
                );
            }
            _ => {}
        }
    }

    fn block_map(&self, layer: LayerId, id: BlockId) -> Option<MapRef> {
        let layer = self.owner(layer, id);
        let Some(Out::YMap(blocks)) =
            self.bucket_map(layer)?.get(&self.doc.transact(), "blocks")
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
        origin: &'static str,
        f: impl FnOnce(&mut Block, &mut dyn FnMut(&'static str, Any)),
    ) {
        let color = self.block_color.take();
        if self.is_locked(&ElementHandle::Block(id)) {
            return;
        }
        let Some((layer, _)) = self.find_block(id) else {
            return;
        };
        let Some(map) = self.block_map(layer, id) else {
            return;
        };
        let Some(l) = self.layers.iter_mut().find(|l| l.id == layer) else {
            return;
        };
        let Some(el) = l.blocks.iter_mut().find(|e| e.id == id) else {
            return;
        };
        let mut txn = self.doc.transact_mut_with(origin);
        if let Some(color) = &color {
            color.write(&mut txn);
        }
        let mut wrote = false;
        let before = el.stack_key();
        let was = std::mem::discriminant(&el.kind);
        f(el, &mut |k, v| {
            if k == "text"
                && let Any::String(value) = &v
            {
                Self::write_block_text(&mut txn, &map, value);
            } else {
                map.insert(&mut txn, k, v);
            }
            wrote = true;
        });
        if was != std::mem::discriminant(&el.kind) {
            Self::create_shared(&mut txn, &map, &el.kind, &self.peer);
        }
        drop(txn);
        if before != el.stack_key() {
            l.placements.order.take();
            l.blocks.sort_by_key(Block::stack_key);
        }
        self.blocks_rev += wrote as u64;
    }

    fn write_rect(
        el: &mut Block,
        rect: [f32; 4],
        at: Option<[f32; 2]>,
        pdf_anchor: Option<crate::anchor::BlockAnchor>,
        into_frame: Option<crate::transform::Affine>,
        write: &mut dyn FnMut(&'static str, Any),
    ) {
        if !block::valid_rect(rect) {
            return;
        }
        if let Some(anchor) = pdf_anchor {
            if let Some(value) = anchor.encode() {
                write("anchorTarget", value);
                el.anchor = Some(anchor);
                el.rect = rect;
            }
            return;
        }
        let mut before = el.rect;
        let mut after = rect;
        if let Some(anchor) = &mut el.anchor
            && anchor.text().is_some()
        {
            let local = |p: [f32; 2]| into_frame.map_or(p, |inverse| inverse.apply(p));
            let [x, y] = at.unwrap_or_else(|| {
                let shown = local([el.rect[0], el.rect[1]]);
                [shown[0] - anchor.d[0], shown[1] - anchor.d[1]]
            });
            before[..2].copy_from_slice(&anchor.d);
            if el.rect[..2] == rect[..2] {
                after[..2].copy_from_slice(&anchor.d);
            } else {
                [after[0], after[1]] = local([after[0], after[1]]);
                after[0] -= x;
                after[1] -= y;
            }
            anchor.d = [after[0], after[1]];
            if el.rect[..2] != rect[..2] {
                anchor.fallback = [rect[0], rect[1]];
            }
            if el.rect[..2] != rect[..2]
                && let Some(value) = anchor.encode()
            {
                write("anchorTarget", value);
            }
            before[..2].copy_from_slice(&el.rect[..2]);
            after[..2].copy_from_slice(&rect[..2]);
        }
        let old = block::rect_fields(before);
        for (o, n) in old.iter().zip(block::rect_fields(after)) {
            if o.1 != n.1 {
                write(n.0, n.1);
            }
        }
        el.rect = rect;
    }

    /// Updates a persisted height derived by text layout outside local history.
    pub fn set_block_layout_height(&mut self, id: BlockId, height: f32) -> bool {
        let Some((_, block)) = self.find_block(id) else {
            return false;
        };
        if !matches!(block.kind, BlockKind::Page(_) | BlockKind::Text { .. })
            || self.is_locked(&ElementHandle::Block(id))
            || !height.is_finite()
            || height < 0.0
            || height == block.rect[3]
        {
            return false;
        }
        let mut rect = block.rect;
        rect[3] = height;
        if self.set_pdf_anchor_rect(id, rect, LAYOUT) {
            return true;
        }
        let at = self.anchor_origin(id);
        let into_frame = self.anchor_inverse(id);
        self.edit_block(id, LAYOUT, |el, write| {
            Self::write_rect(el, rect, at, None, into_frame, write)
        });
        self.relocate();
        true
    }

    fn set_block_rect(&mut self, id: BlockId, rect: [f32; 4]) {
        if self.set_pdf_anchor_rect(id, rect, LOCAL) {
            return;
        }
        let at = self.anchor_origin(id);
        let into_frame = self.anchor_inverse(id);
        self.edit_block(id, LOCAL, |el, write| {
            Self::write_rect(el, rect, at, None, into_frame, write)
        });
        self.relocate();
    }

    /// Commit a gesture from the displayed rectangle. A fitted size can differ from the
    /// stored one during a move, just as an attached position can differ during a resize.
    pub fn set_output_rect(&mut self, id: BlockId, rect: [f32; 4], edit: OutputEdit) {
        let at = self.anchor_origin(id);
        let pdf = self.updated_pdf_anchor(id, rect);
        let hangs = self.find_block(id).and_then(|(_, b)| b.anchor.as_ref());
        // Shown from its anchor, which a collapsed PDF cannot update.
        if pdf.is_none() && hangs.is_some_and(|a| a.text().is_none()) {
            return;
        }
        let into_frame = self.anchor_inverse(id);
        self.edit_block(id, LOCAL, |el, write| {
            let (source, sizing) = match &mut el.kind {
                BlockKind::CodeOutput { source, sizing } => (Some(source), sizing),
                BlockKind::Widget { sizing, .. } => (None, sizing),
                _ => return,
            };
            match edit {
                OutputEdit::Pin => {
                    if let Some(
                        OutputSource::Live { placement, .. }
                        | OutputSource::Empty { placement },
                    ) = source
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
            Self::write_rect(el, rect, at, pdf, into_frame, write);
        });
    }

    pub fn output_provenance(&self, id: BlockId) -> Option<block::OutputProvenance> {
        let (layer, block) = self.find_block(id)?;
        let BlockKind::CodeOutput { source, .. } = &block.kind else {
            return None;
        };
        let map = self.block_map(layer, id)?;
        map.get(&self.doc.transact(), "provenance")
            .and_then(block::OutputProvenance::read)
            .or_else(|| match *source {
                OutputSource::Live { frame, node, .. } => {
                    Some(block::OutputProvenance { frame, node })
                }
                _ => None,
            })
    }

    /// The authored payload, including a snapshot variant this editor cannot display.
    pub fn saved_output_payload(&self, id: BlockId) -> Option<String> {
        let (layer, block) = self.find_block(id)?;
        if !matches!(block.kind, BlockKind::CodeOutput { .. }) {
            return None;
        }
        block::string(
            self.block_map(layer, id)?
                .get(&self.doc.transact(), "saved"),
        )
        .filter(|payload| !payload.is_empty())
    }

    /// Saves what a running widget handed over, `None` to clear it. This is use of the widget and not
    /// an edit of the canvas, so it is outside undo and a lock does not stop it; `set_kind` is the
    /// undoable way to replace the state. False when nothing could be saved.
    pub fn set_widget_state(&mut self, id: BlockId, state: Option<&str>) -> bool {
        let Some((layer, block)) = self.find_block(id) else {
            return false;
        };
        let BlockKind::Widget { state: old, .. } = &block.kind else {
            return false;
        };
        if old.as_deref() == state {
            return true;
        }
        if !block::widget_state_fits(state) {
            return false;
        }
        let Some(map) = self.block_map(layer, id) else {
            return false;
        };
        let value = state.map_or(Any::Null, Any::from);
        map.insert(&mut self.doc.transact_mut_with(REMOTE), "state", value);
        self.project_pending();
        true
    }

    /// Persist the displayed rect and unlink a live card in one update, retaining its sizing mode.
    pub fn snapshot_output(&mut self, id: BlockId, rect: [f32; 4], output: RunOutput) -> bool {
        let at = self.anchor_origin(id);
        let pdf = self.updated_pdf_anchor(id, rect);
        let into_frame = self.anchor_inverse(id);
        let mut saved = false;
        self.edit_block(id, LOCAL, |el, write| {
            let BlockKind::CodeOutput {
                source: OutputSource::Live { frame, node, .. },
                sizing,
            } = el.kind
            else {
                return;
            };
            write("provenance", block::OutputProvenance { frame, node }.wire());
            Self::write_rect(el, rect, at, pdf, into_frame, write);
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

    pub fn audio_source(&self, id: BlockId) -> Option<block::AudioSource> {
        let (layer, block) = self.find_block(id)?;
        if !matches!(block.kind, BlockKind::Audio { .. }) {
            return None;
        }
        self.block_map(layer, id)?
            .get(&self.doc.transact(), "audio_source")
            .and_then(block::AudioSource::read)
    }

    /// Saves the original encoded source and shows the captions stored for it.
    pub fn set_audio_source(&mut self, id: BlockId, source: block::AudioSource) -> bool {
        let Some(value) = source.wire() else {
            return false;
        };
        let mut written = false;
        // Captions stay with their recording, so an earlier one comes back with its own.
        let captions = self
            .find_block(id)
            .and_then(|(layer, _)| self.block_map(layer, id))
            .map(|map| audio::read_audio_transcript(&self.doc.transact(), &map, &source.blob))
            .unwrap_or_default();
        self.edit_block(id, LOCAL, |block, write| {
            let BlockKind::Audio { blob, transcript } = &mut block.kind else {
                return;
            };
            *transcript = captions.into_iter().map(|record| record.segment).collect();
            *blob = Some(source.blob);
            write("audio_source", value);
            written = true;
        });
        written
    }

    /// The array position in the PDF source record is the immutable source page index.
    pub fn pdf_original_pages(&self, id: BlockId) -> Option<Vec<block::PdfOriginalPage>> {
        let (layer, block) = self.find_block(id)?;
        if !matches!(block.kind, BlockKind::Pdf { .. }) {
            return None;
        }
        let map = self.block_map(layer, id)?;
        let (_, pages) = block::read_pdf_source(map.get(&self.doc.transact(), "pdfSource")?)?;
        Some(pages)
    }

    /// A page's nodes are never touched here; edit them with the node methods.
    pub fn set_kind(&mut self, id: BlockId, mut kind: BlockKind) {
        if !block::admit(&mut kind, self.find_block(id).map(|(_, b)| &b.kind)) {
            return;
        }
        if !matches!(kind, BlockKind::Page(_))
            && self
                .find_block(id)
                .is_some_and(|(_, block)| matches!(block.kind, BlockKind::Page(_)))
            && self.block_delete_locked(id)
        {
            return;
        }
        // A new page kind or PDF source changes which attached ink resolves.
        let reframed = self.find_block(id).and_then(|(layer, block)| {
            let pdf = matches!(block.kind, BlockKind::Pdf { .. })
                || matches!(kind, BlockKind::Pdf { .. });
            (pdf || matches!(block.kind, BlockKind::Page(_))
                != matches!(kind, BlockKind::Page(_)))
            .then(|| self.owner(layer, id))
        });
        let originals = if matches!(kind, BlockKind::Pdf { .. }) {
            self.pdf_original_pages(id)
        } else {
            None
        };
        self.block_color = self.block_kind_color(&kind);
        let mut became_page = false;
        self.edit_block(id, LOCAL, |el, write| {
            if let BlockKind::Page(new) = &mut kind {
                if let BlockKind::Page(old) = &el.kind {
                    new.nodes.clone_from(&old.nodes);
                    new.ink.clone_from(&old.ink);
                } else {
                    new.nodes.clear();
                    new.ink.clear();
                    became_page = true;
                }
            }
            // The reader drops an anchor the new kind cannot hold; keep the block where it shows.
            if el
                .anchor
                .as_ref()
                .is_some_and(|a| !block::anchor_fits(&a.target, &kind))
            {
                el.anchor = None;
                write("anchorTarget", Any::Null);
                for (k, v) in block::rect_fields(el.rect) {
                    write(k, v);
                }
            }
            if let BlockKind::Audio { blob: old, .. } = &el.kind
                && !matches!(&kind, BlockKind::Audio { blob, .. } if old == blob)
            {
                write("audio_source", Any::Null);
            }
            match (&el.kind, &kind) {
                (
                    BlockKind::Pdf {
                        blob: before,
                        pages: old_pages,
                    },
                    BlockKind::Pdf {
                        blob: after,
                        pages: new_pages,
                    },
                ) if before == after => {
                    if old_pages.len() != new_pages.len() {
                        return;
                    }
                    if old_pages != new_pages || originals.is_none() {
                        write(
                            "pdfSource",
                            block::write_pdf_source(after, new_pages, originals.as_deref()),
                        );
                    }
                }
                (_, BlockKind::Pdf { blob, pages }) => {
                    write("pdfSource", block::write_pdf_source(blob, pages, None));
                }
                (BlockKind::Pdf { .. }, _) => write("pdfSource", Any::Null),
                _ => {}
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
        // A block that was a page before still has its nodes.
        if became_page && let Some((layer, _)) = self.find_block(id) {
            self.reorder_nodes(layer, id, None);
        }
        self.relocate();
        if let Some(owner) = reframed
            && !self.registered_ink.is_empty()
        {
            self.pending
                .lock()
                .unwrap()
                .blocks
                .insert((Arc::from(owner.to_string()), Arc::from(id.to_string())));
            self.project_pending();
        }
    }

    pub fn remove_block(&mut self, id: BlockId) {
        self.remove_blocks(&[id]);
    }

    /// `remove_block` for many blocks, in one transaction and one projection.
    pub fn remove_blocks(&mut self, ids: &[BlockId]) {
        let unlocked: Vec<_> = ids
            .iter()
            .copied()
            .filter(|&id| !self.block_delete_locked(id))
            .collect();
        self.delete_blocks(&unlocked, CUT);
    }

    fn delete_blocks(&mut self, ids: &[BlockId], origin: &'static str) {
        let mut doomed = HashSet::new();
        let found: Vec<_> = ids
            .iter()
            .filter_map(|&id| {
                let (layer, _) = self.find_block(id)?;
                let bucket = self.bucket_map(self.owner(layer, id))?;
                doomed.insert(id).then_some((id, bucket))
            })
            .collect();
        if found.is_empty() {
            return;
        }
        let detached = self.attachments_to(&doomed, None);
        let mut txn = self.doc.transact_mut_with(origin);
        for (_, map, rect) in &detached {
            Self::write_unanchor(&mut txn, map, *rect);
        }
        self.forget_routes_markers(&mut txn, &doomed);
        for (id, bucket) in found {
            let Some(Out::YMap(blocks)) = bucket.get(&txn, "blocks") else {
                continue;
            };
            self.destinations.remove(&mut txn, &id.to_string());
            self.delete_observed_page_ink(&mut txn, id);
            blocks.remove(&mut txn, &id.to_string());
        }
        drop(txn);
        for (id, _, _) in detached {
            self.origins.remove(&id);
        }
        self.project_pending();
    }
}

impl Document {
    // shortcut: linear scan, fine to ~10k blocks; add a spatial index beyond that.
    // Test in reverse paint order.
    pub fn hit(
        &self,
        world: [f32; 2],
        tol: f32,
        strokes: bool,
        accept: impl Fn(&BlockKind) -> bool,
    ) -> Option<ElementHandle> {
        self.hit_where(world, tol, strokes, |b| {
            accept(&b.kind) && self.block_contains(b, world, tol)
        })
    }

    pub fn block_contains(&self, block: &Block, point: [f32; 2], tolerance: f32) -> bool {
        if matches!(block.kind, BlockKind::Pdf { .. })
            && let Some([x, y, w, h]) = self.pdf_display_rect(block.id, block.rect)
        {
            let point = match block.affine() {
                Some(affine) => match affine.inverse() {
                    Some(inverse) => inverse.apply(point),
                    None => return block.contains(point, tolerance),
                },
                None => point,
            };
            return point[0] >= x && point[0] <= x + w && point[1] >= y && point[1] <= y + h;
        }
        block.contains(point, tolerance)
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
        let fallback = if strokes {
            self.fallback_ink()
        } else {
            Vec::new()
        };
        let pdf_ink: HashMap<_, _> = if strokes {
            self.pdf_ink()
                .into_iter()
                .map(|ink| (ink.id, ink))
                .collect()
        } else {
            HashMap::new()
        };
        // Built once per frame however many runs its ink is split into.
        let mut page_ink = HashMap::new();
        for l in self.layers.iter().rev().filter(|l| l.visible) {
            for ink in fallback.iter().rev().filter(|ink| ink.layer == l.id) {
                if near(&ink.bounds)
                    && (if ink.wide.is_empty() {
                        stroke::hits(&ink.points, world, tol)
                    } else {
                        stroke::Geometry::Wide(ink.wide.clone()).hits(world, tol)
                    })
                {
                    return Some(ElementHandle::Ink {
                        page: ink.page,
                        id: ink.id,
                    });
                }
            }
            let blocks: HashMap<_, _> = l.blocks.iter().map(|b| (b.id, b)).collect();
            for run in l.paint_order().into_iter().rev() {
                match run {
                    PaintRun::Strokes(range) if strokes => {
                        for index in range.rev() {
                            if near(&l.stroke_bounds[index as usize])
                                && l.bases
                                    .solid(index)
                                    .is_some_and(|geometry| geometry.hits(world, tol))
                            {
                                return Some(ElementHandle::Stroke { layer: l.id, index });
                            }
                        }
                    }
                    PaintRun::Block(id) => {
                        if hits(blocks[&id]) {
                            return Some(ElementHandle::Block(id));
                        }
                    }
                    PaintRun::Ink(page, ids) if strokes => {
                        let b = blocks[&page];
                        // Ink hung on a transformed frame is tested in the frame's layout space.
                        let (world, tol) = match b.affine() {
                            None => (world, tol),
                            Some(affine) => match affine.inverse() {
                                Some(inverse) => {
                                    let [sx, sy] = affine.stretch();
                                    (inverse.apply(world), tol / sx.min(sy))
                                }
                                None => continue,
                            },
                        };
                        let own = page_ink
                            .entry(page)
                            .or_insert_with(|| anchors::page_ink_by_id(b));
                        if let Some(id) = self.hit_ink(b, own, &pdf_ink, &ids, world, tol) {
                            return Some(ElementHandle::Ink { page, id });
                        }
                    }
                    _ => {}
                }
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
                id: None,
            },
            "echo",
        ),
    )
    .unwrap();
    let expected_provenance = block::OutputProvenance {
        frame,
        node: doc.nodes(frame)[0].id,
    };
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
    peer.session(Document::FORMAT)
        .unwrap()
        .apply_update(&updates[0])
        .unwrap();
    peer.set_origins(&[(card, origin)]);
    assert_eq!(peer.output_provenance(card), Some(expected_provenance));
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
    peer.remove_block(frame);
    let mut reopened = Document::load(&peer.encode()).unwrap();
    assert_eq!(reopened.output_provenance(card), Some(expected_provenance));
    let payload = r#"{"kind":"future-output","mime":"example/format"}"#;
    let raw = reopened.block_map(layer, card).unwrap();
    raw.insert(
        &mut reopened.doc.transact_mut_with(REMOTE),
        "saved",
        payload,
    );
    reopened.project_pending();
    assert!(reopened.find_block(card).is_some());
    assert_eq!(
        reopened.saved_output_payload(card).as_deref(),
        Some(payload)
    );
    assert_eq!(
        Document::load(&reopened.encode())
            .unwrap()
            .saved_output_payload(card)
            .as_deref(),
        Some(payload)
    );
}
