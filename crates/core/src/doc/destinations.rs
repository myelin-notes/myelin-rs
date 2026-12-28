//! Content stays in its original yrs parent. Only moved elements have an
//! assignment. A missing destination falls back to the last observed layer.
use super::*;
use std::borrow::Cow;
use std::collections::BTreeMap;

pub(super) const INK_PLACEMENT: &str = "inkPlacement";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Route {
    pub owner: Id,
    pub previous: Id,
    pub target: Id,
    pub ink: bool,
    pub conversion: [u32; 2],
    pub scale: u32,
}

impl Route {
    fn layers(self) -> [Id; 3] {
        [self.owner, self.previous, self.target]
    }

    pub(super) fn offset(self) -> [f32; 2] {
        self.conversion.map(f32::from_bits)
    }

    pub(super) fn affine(self) -> ([f32; 2], f32) {
        (self.offset(), f32::from_bits(self.scale))
    }

    pub(super) fn write(self, txn: &mut TransactionMut, map: &MapRef, id: Id) {
        map.insert(txn, id.to_string(), Any::Buffer(self.encode()));
    }

    fn encode(self) -> Arc<[u8]> {
        let scaled = self.ink && self.scale != 1f32.to_bits();
        let extended = self.ink && (self.offset() != [0.; 2] || scaled);
        let mut data = Vec::with_capacity(if scaled {
            64
        } else if extended {
            60
        } else {
            48
        });
        if extended {
            let flags = u8::from(scaled) << 1;
            data.extend([3, 1, flags, 0]);
        }
        for key in self.layers() {
            data.extend(key.as_bytes());
        }
        if extended {
            data.extend(self.conversion.into_iter().flat_map(u32::to_le_bytes));
        }
        if scaled {
            data.extend(self.scale.to_le_bytes());
        }
        data.into()
    }

    fn read(value: Out, ink: bool) -> Option<Self> {
        let Out::Any(Any::Buffer(data)) = value else {
            return None;
        };
        Self::decode(&data, ink)
    }

    pub(super) fn decode(data: &[u8], ink: bool) -> Option<Self> {
        let extended = ink && matches!(data.len(), 60 | 64);
        let (data, conversion, scale) = if extended {
            let flags = data[2];
            let scaled = flags & 2 != 0;
            if data[..2] != [3, 1]
                || flags & !2 != 0
                || data[3] != 0
                || scaled != (data.len() == 64)
            {
                return None;
            }
            let bits = |at| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
            let conversion = [bits(52)?, bits(56)?];
            if !conversion
                .into_iter()
                .map(f32::from_bits)
                .all(f32::is_finite)
            {
                return None;
            }
            let scale = if scaled {
                let scale = bits(60)?;
                if !matches!(f32::from_bits(scale), value if value.is_finite() && value > 0. && value != 1.)
                {
                    return None;
                }
                scale
            } else {
                1f32.to_bits()
            };
            (&data[4..52], conversion, scale)
        } else if data.len() == 48 {
            (data, [0; 2], 1f32.to_bits())
        } else {
            return None;
        };
        let id = |i| Id::from_bytes(data[i..i + 16].try_into().ok()?);
        Some(Self {
            owner: id(0)?,
            previous: id(16)?,
            target: id(32)?,
            ink,
            conversion,
            scale,
        })
    }
}

impl Route {
    /// Moves nothing: it only stops inheritance, which matters once something else in the layer
    /// moves. Until then it must not cost the layer a rebuild.
    fn stays(&self) -> bool {
        self.ink && self.layers() == [self.owner; 3] && self.affine() == ([0.; 2], 1.)
    }
}

/// An owner's cut records, read once for a batch.
pub(super) struct Cuts {
    parents: HashMap<Id, Id>,
    children: HashMap<Id, Vec<Id>>,
}

impl Cuts {
    fn new(parents: HashMap<Id, Id>, winner: impl Fn(Id) -> Id) -> Self {
        let children = children_of(&parents, winner);
        Self { parents, children }
    }
}

fn children_of(parents: &HashMap<Id, Id>, winner: impl Fn(Id) -> Id) -> HashMap<Id, Vec<Id>> {
    let mut children = HashMap::<Id, Vec<Id>>::new();
    for (&child, &parent) in parents {
        if winner(child) == child {
            children.entry(winner(parent)).or_default().push(child);
        }
    }
    children
}

/// What the writes of one `attach_together` run must know of each other.
#[derive(Default)]
pub(super) struct Deferred {
    /// The next insertion order on each page that gained ink.
    pub(super) orders: HashMap<BlockId, u32>,
    /// Layers whose hung ink already has its markers.
    pub(super) marked: HashSet<Id>,
}

impl Document {
    /// `move_together` for attaching and releasing: every stroke and ink is written before any is
    /// shown, so a batch costs one projection. `each` may only call `anchor`, `anchor_ink_to_pdf`,
    /// `anchor_block_to_pdf` or `unanchor` on its element. A block, whose place in the text moves
    /// what follows it, is shown at once, as with `move_together`.
    pub fn attach_together<T>(
        &mut self,
        elements: Vec<(ElementHandle, T)>,
        each: impl FnMut(&mut Self, ElementHandle, T) -> Option<ElementHandle>,
    ) -> Vec<ElementHandle> {
        self.together(elements, true, each)
    }

    /// Calls `each` once per element, a cut stroke's later pieces before those they were cut
    /// from, so that pieces moved together are never pinned for one another (D100). Stroke
    /// handles are resolved again just before their call, and the returned ones after the last.
    /// `each` only places elements: the cut records are read once, before the first call.
    pub fn move_together<T>(
        &mut self,
        elements: Vec<(ElementHandle, T)>,
        each: impl FnMut(&mut Self, ElementHandle, T) -> Option<ElementHandle>,
    ) -> Vec<ElementHandle> {
        self.together(elements, false, each)
    }

    fn together<T>(
        &mut self,
        elements: Vec<(ElementHandle, T)>,
        defer: bool,
        mut each: impl FnMut(&mut Self, ElementHandle, T) -> Option<ElementHandle>,
    ) -> Vec<ElementHandle> {
        let mut families = HashMap::<Id, Vec<(usize, usize)>>::new();
        let mut parents = HashMap::<Id, HashMap<Id, Id>>::new();
        let mut items = Vec::with_capacity(elements.len());
        {
            let txn = self.doc.transact();
            let winners: Vec<_> = self
                .layers
                .iter()
                .filter(|l| l.bases.has_aliases())
                .collect();
            let winner = |id| {
                winners
                    .iter()
                    .find_map(|layer| layer.bases.winner(id))
                    .unwrap_or(id)
            };
            // Where each piece's chain starts and how long it is, walked once.
            let mut known = HashMap::<Id, (Id, usize)>::new();
            let mut path = Vec::new();
            for (element, value) in elements {
                let piece = match element {
                    ElementHandle::Stroke { layer, index } => self
                        .stroke_id(layer, index)
                        .map(|id| (self.owner(layer, id), id)),
                    ElementHandle::Ink { id, .. } => {
                        self.registered_ink.get(&id).map(|entry| (entry.owner, id))
                    }
                    ElementHandle::Block(_) => None,
                };
                if let Some((owner, id)) = piece {
                    let parents = parents.entry(owner).or_insert_with(|| {
                        match self.buckets.get(&txn, &owner.to_string()) {
                            Some(Out::YMap(bucket)) => {
                                strokes::recorded_cut_parents(&txn, &bucket)
                            }
                            _ => HashMap::new(),
                        }
                    });
                    let mut at = winner(id);
                    let (root, mut depth) = loop {
                        if let Some(&found) = known.get(&at) {
                            break found;
                        }
                        match parents.get(&at) {
                            // The length check ends a cycle in malformed input.
                            Some(&parent) if path.len() < parents.len() => {
                                path.push(at);
                                at = winner(parent);
                            }
                            _ => break (at, 0),
                        }
                    };
                    for id in path.drain(..).rev() {
                        depth += 1;
                        known.insert(id, (root, depth));
                    }
                    let depth = known.get(&winner(id)).map_or(0, |found| found.1);
                    families.entry(root).or_default().push((items.len(), depth));
                }
                items.push(Some((element, piece.map(|piece| piece.1), value)));
            }
        }
        // Each family keeps the places it had among the other elements.
        let mut order: Vec<usize> = (0..items.len()).collect();
        for mut family in families.into_values() {
            let places: Vec<usize> = family.iter().map(|member| member.0).collect();
            family.sort_by_key(|member| std::cmp::Reverse(member.1));
            for (place, (item, _)) in places.into_iter().zip(family) {
                order[place] = item;
            }
        }
        let index_of = |doc: &Self, layer: LayerId, id: Id| {
            doc.layers.iter().find(|l| l.id == layer)?.stroke_index(id)
        };
        let winner = |id| {
            (self.layers.iter())
                .filter(|l| l.bases.has_aliases())
                .find_map(|layer| layer.bases.winner(id))
                .unwrap_or(id)
        };
        self.moving_cuts = parents
            .into_iter()
            .map(|(owner, parents)| (owner, Cuts::new(parents, winner)))
            .collect();
        let mut moved = Vec::with_capacity(items.len());
        for item in order {
            let Some((mut element, id, value)) = items[item].take() else {
                continue;
            };
            let waits = defer && !matches!(element, ElementHandle::Block(_));
            if waits {
                self.deferred.get_or_insert_default();
            } else {
                self.show_deferred();
            }
            if let ElementHandle::Stroke { layer, index } = &mut element
                && let Some(at) = id.and_then(|id| index_of(self, *layer, id))
            {
                *index = at;
            }
            if let Some(element) = each(self, element, value) {
                let id = match element {
                    // Not projected yet, so its index says nothing; it keeps its id.
                    ElementHandle::Stroke { .. } if waits => id,
                    ElementHandle::Stroke { layer, index } => self.stroke_id(layer, index),
                    _ => None,
                };
                moved.push((element, id));
            }
        }
        self.show_deferred();
        self.moving_cuts = HashMap::new();
        moved
            .into_iter()
            .filter_map(|(mut element, id)| {
                if let ElementHandle::Stroke { layer, index } = &mut element
                    && let Some(id) = id
                {
                    let at = index_of(self, *layer, id);
                    // One that never got its index cannot keep a stand-in.
                    *index = if defer { at? } else { at.unwrap_or(*index) };
                }
                Some(element)
            })
            .collect()
    }

    pub(super) fn show_deferred(&mut self) {
        if self.deferred.take().is_some() {
            self.project_pending();
        }
    }

    /// Place a free stroke or block above the destination's current contents
    /// within its band. Resolve transient stroke indices before writing.
    pub fn move_to_layer(&mut self, element: &ElementHandle, destination: LayerId) -> bool {
        if self.is_locked(element) || self.layer_locked(destination) {
            return false;
        }
        let (from, id) = match *element {
            ElementHandle::Block(id) => match self.find_block(id) {
                Some((layer, _)) => (layer, id),
                None => return false,
            },
            ElementHandle::Stroke { layer, index } => match self.stroke_id(layer, index) {
                Some(id) => (layer, id),
                None => return false,
            },
            ElementHandle::Ink { .. } => return false,
        };
        if from == destination || !self.layers.iter().any(|l| l.id == destination) {
            return false;
        }
        let Some(bucket) = self.bucket_map(destination) else {
            return false;
        };
        let owner = self.owner(from, id);
        let mut txn = self.doc.transact_mut_with(CUT);
        let Some(array) = stroke_array(&txn, &bucket) else {
            return false;
        };
        let Some(Out::YMap(active)) = bucket.get(&txn, placement::ACTIVE) else {
            return false;
        };
        let routing = match element {
            ElementHandle::Stroke { .. } => {
                let Some(placements) = self.ink_placement(&txn, owner) else {
                    return false;
                };
                placements
            }
            _ => self.destinations.clone(),
        };
        if matches!(element, ElementHandle::Stroke { .. }) {
            let pins = self.pin_followers(&mut txn, owner, id);
            self.pinned.extend(pins);
        }
        self.forget_routes_markers(&mut txn, &HashSet::from([id]));
        let at = array.len(&txn);
        placement::Marker::write(&mut txn, &array, &active, at, id);
        let ink = matches!(element, ElementHandle::Stroke { .. });
        // In a document with a repeated UUID the map may hold another bucket's route.
        let previous =
            (self.routes.get(&(id, ink))).filter(|route| !ink || route.owner == owner);
        let (conversion, scale) = self
            .layers
            .iter()
            .find(|layer| layer.id == from)
            .and_then(|layer| layer.bases.conversions.get(&id))
            .copied()
            .unwrap_or(([0.; 2], 1.));
        Route {
            owner,
            previous: from,
            target: destination,
            ink,
            conversion: previous.map_or(conversion.map(f32::to_bits), |route| route.conversion),
            scale: previous.map_or(scale.to_bits(), |route| route.scale),
        }
        .write(&mut txn, &routing, id);
        drop(txn);
        self.project_pending();
        true
    }

    /// Before `moved` gets a new placement, writes its current one for every other piece of a cut
    /// stroke that follows it (D100). Returns what was written.
    pub(super) fn pin_followers(
        &self,
        txn: &mut TransactionMut,
        owner: Id,
        moved: Id,
    ) -> Vec<(Id, Arc<[u8]>)> {
        let mut pinned = Vec::new();
        let Some(Out::YMap(bucket)) = self.buckets.get(txn, &owner.to_string()) else {
            return pinned;
        };
        let held = self.moving_cuts.get(&owner);
        let parents = held.map_or_else(
            || Cow::Owned(strokes::recorded_cut_parents(txn, &bucket)),
            |cuts| Cow::Borrowed(&cuts.parents),
        );
        let Some(register) = self.ink_placement(txn, owner) else {
            return pinned;
        };
        if parents.is_empty() {
            return pinned;
        }
        // Looked up per id rather than gathered, which would cost every move the whole document.
        // A piece's aliases stay in its owner layer or go with it to the layer importing it.
        let layers: Vec<_> = self
            .layers
            .iter()
            .filter(|l| l.id == owner || !l.imports.is_empty())
            .collect();
        let winner = |id| layers.iter().find_map(|l| l.bases.winner(id)).unwrap_or(id);
        let aliases = |id: Id| {
            let listed = layers.iter().find_map(|l| l.bases.aliases.get(&id));
            listed.map(Vec::as_slice).unwrap_or_else(|| {
                self.registered_ink
                    .get(&id)
                    .map_or(&[], |entry| entry.cut_aliases())
            })
        };
        let own = |txn: &TransactionMut, id: Id| {
            std::iter::once(id)
                .chain(aliases(id).iter().copied())
                .find_map(|key| match register.get(txn, &key.to_string()) {
                    Some(Out::Any(Any::Buffer(bytes)))
                        if Route::decode(&bytes, true).is_some_and(|r| r.owner == owner)
                            || page_ink::AttachedInk::decode(&bytes).is_some() =>
                    {
                        Some(bytes)
                    }
                    _ => None,
                })
        };
        let moved = winner(moved);
        let mut at = moved;
        let mut current = own(txn, at);
        for _ in 0..parents.len() {
            let Some(&parent) = parents.get(&at).filter(|_| current.is_none()) else {
                break;
            };
            at = winner(parent);
            current = own(txn, at);
        }
        // Ink that never moved is pinned by a route back to its owner.
        let current = current.unwrap_or_else(|| {
            Route {
                owner,
                previous: owner,
                target: owner,
                ink: true,
                conversion: [0; 2],
                scale: 1f32.to_bits(),
            }
            .encode()
        });
        let children = held.map_or_else(
            || Cow::Owned(children_of(&parents, winner)),
            |cuts| Cow::Borrowed(&cuts.children),
        );
        let mut pending = vec![moved];
        let mut seen = HashSet::from([moved]);
        while let Some(id) = pending.pop() {
            for &child in children.get(&id).into_iter().flatten() {
                if !seen.insert(child) || own(txn, child).is_some() {
                    continue;
                }
                pending.push(child);
                let shown = self.registered_ink.contains_key(&child)
                    || self.layers.iter().any(|l| l.stroke_index(child).is_some());
                if shown {
                    pinned.push((child, current.clone()));
                }
            }
        }
        for (id, value) in &pinned {
            register.insert(txn, id.to_string(), Any::Buffer(value.clone()));
        }
        pinned
    }

    pub(super) fn forget_routes_markers(&self, txn: &mut TransactionMut, ids: &HashSet<Id>) {
        self.forget_markers_outside(txn, ids, None);
    }

    /// `forget_routes_markers`, leaving the order the ids have in layer `keep`.
    pub(super) fn forget_markers_outside(
        &self,
        txn: &mut TransactionMut,
        ids: &HashSet<Id>,
        keep: Option<Id>,
    ) {
        if ids.is_empty() {
            return;
        }
        let keys: Vec<_> = ids.iter().map(ToString::to_string).collect();
        let buckets: Vec<_> = self
            .buckets
            .iter(txn)
            .filter_map(|(key, value)| {
                let Out::YMap(bucket) = value else {
                    return None;
                };
                Some((key.to_owned(), bucket))
            })
            .collect();
        let keep = keep.map(|id| id.to_string());
        for (key, bucket) in buckets {
            if keep.as_deref() == Some(&*key) {
                continue;
            }
            let Some(array) = stroke_array(txn, &bucket) else {
                continue;
            };
            let Some(Out::YMap(active)) = bucket.get(txn, placement::ACTIVE) else {
                continue;
            };
            let observed = keys.iter().any(|key| active.contains_key(txn, key));
            let layer = self.layers.iter().find(|layer| layer.key.as_ref() == key);
            let marker_matches = |m: &placement::Marker| ids.contains(&m.id);
            let marker_positions = match layer {
                Some(layer) => {
                    let markers: Vec<_> = layer
                        .placements
                        .markers
                        .iter()
                        .filter(|m| marker_matches(m))
                        .collect();
                    // Each lookup walks the array, so many markers share one scan.
                    if markers.len() <= 8
                        && markers.iter().all(|m| {
                            array
                                .get(txn, m.at)
                                .and_then(|value| placement::Marker::read(m.at, &value))
                                .is_some_and(|found| found.token == m.token)
                        })
                    {
                        markers.iter().map(|m| m.at).collect()
                    } else {
                        scan_markers(txn, &array, marker_matches)
                    }
                }
                None if observed => scan_markers(txn, &array, marker_matches),
                None => continue,
            };
            for key in &keys {
                active.remove(txn, key);
            }
            // Adjacent markers leave in one removal.
            let mut runs: Vec<std::ops::Range<u32>> = Vec::new();
            for at in marker_positions {
                match runs.last_mut() {
                    Some(run) if run.end == at => run.end += 1,
                    _ => runs.push(at..at + 1),
                }
            }
            for run in runs.into_iter().rev() {
                array.remove_range(txn, run.start, run.end - run.start);
            }
        }
    }

    pub(super) fn ink_placement(&self, txn: &impl ReadTxn, owner: Id) -> Option<MapRef> {
        let Out::YMap(bucket) = self.buckets.get(txn, &owner.to_string())? else {
            return None;
        };
        let Out::YMap(placement) = bucket.get(txn, INK_PLACEMENT)? else {
            return None;
        };
        Some(placement)
    }

    pub(super) fn remove_ink_route(&self, txn: &mut TransactionMut, owner: Id, id: Id) {
        if let Some(placement) = self.ink_placement(txn, owner) {
            placement.remove(txn, &id.to_string());
        }
    }

    pub(super) fn owner(&self, layer: Id, id: Id) -> Id {
        self.layers
            .iter()
            .find(|l| l.id == layer)
            .and_then(|l| l.imports.get(&id))
            .copied()
            .unwrap_or(layer)
    }
}

fn scan_markers(
    txn: &impl ReadTxn,
    array: &ArrayRef,
    matches: impl Fn(&placement::Marker) -> bool,
) -> Vec<u32> {
    array
        .iter(txn)
        .enumerate()
        .filter_map(|(at, value)| {
            let marker = placement::Marker::read(at as u32, &value)?;
            matches(&marker).then_some(marker.at)
        })
        .collect()
}

/// Keyed by UUID and whether it is a stroke's: a block may share the UUID.
pub(super) type Routes = BTreeMap<(Id, bool), Route>;

/// Also tells whether two buckets have a route for one stroke, which only `settle_repeats` can
/// decide; `shadowed` carries its decision.
pub(super) fn read_routes(
    txn: &impl ReadTxn,
    blocks: &MapRef,
    buckets: &MapRef,
    shadowed: &HashSet<(Id, Id)>,
) -> (Routes, bool) {
    let mut clash = false;
    let mut routes: Routes = blocks
        .iter(txn)
        .filter_map(|(key, v)| Some(((key.parse().ok()?, false), Route::read(v, false)?)))
        .collect();
    for (owner, bucket) in buckets.iter(txn) {
        let (Ok(owner), Out::YMap(bucket)) = (owner.parse::<Id>(), bucket) else {
            continue;
        };
        let Some(Out::YMap(placements)) = bucket.get(txn, INK_PLACEMENT) else {
            continue;
        };
        for (key, v) in placements.iter(txn) {
            let Some(route) = Route::read(v, true).filter(|r| r.owner == owner) else {
                continue;
            };
            let Ok(id) = key.parse() else { continue };
            if shadowed.contains(&(owner, id)) {
                continue;
            }
            // The smaller bucket, whatever order they come in, until the holder is known.
            let held = routes.entry((id, true)).or_insert(route);
            clash |= held.owner != owner;
            if owner < held.owner {
                *held = route;
            }
        }
    }
    (routes, clash)
}

pub(super) fn involved(routes: &Routes) -> HashSet<Arc<str>> {
    routes
        .values()
        .filter(|r| !r.stays())
        .flat_map(|r| r.layers())
        .map(|id| Arc::from(id.to_string()))
        .collect()
}

pub(super) fn single_route_change(routes: &Routes, previous: &Routes) -> Option<(Id, Route)> {
    let mut changed = routes
        .iter()
        .filter(|(id, route)| previous.get(id) != Some(route));
    let (&(id, _), &route) = changed.next()?;
    if changed.next().is_some() || previous.keys().any(|id| !routes.contains_key(id)) {
        return None;
    }
    Some((id, route))
}

fn layer_pair(layers: &mut [Layer], src: usize, dst: usize) -> (&mut Layer, &mut Layer) {
    debug_assert_ne!(src, dst);
    if src < dst {
        let (l, r) = layers.split_at_mut(dst);
        (&mut l[src], &mut r[0])
    } else {
        let (l, r) = layers.split_at_mut(src);
        (&mut r[0], &mut l[dst])
    }
}

fn transfer_block(from: &mut Layer, to: &mut Layer, at: usize) {
    let block = from.blocks.remove(at);
    let pos = to
        .blocks
        .partition_point(|other| other.stack_key() < block.stack_key());
    to.blocks.insert(pos, block);
}

pub(super) fn move_cached_block(layers: &mut [Layer], id: Id, route: Route) -> bool {
    let from = layers.iter().position(|l| l.id == route.previous);
    let to = layers.iter().position(|l| l.id == route.target);
    let (Some(from), Some(to)) = (from, to) else {
        return false;
    };
    if from == to || layers.iter().any(|l| l.stroke_index(id).is_some()) {
        return false;
    }
    let (from, to) = layer_pair(layers, from, to);
    if from.imports.get(&id).copied().unwrap_or(from.id) != route.owner
        || to.blocks.iter().any(|b| b.id == id)
    {
        return false;
    }
    let Some(at) = from.blocks.iter().position(|b| b.id == id) else {
        return false;
    };
    transfer_block(from, to, at);
    from.imports.remove(&id);
    if to.id != route.owner {
        to.imports.insert(id, route.owner);
    }
    from.placements.order.take();
    to.placements.order.take();
    true
}

pub(super) fn project_stroke_move(
    layers: &mut [Layer],
    txn: &impl ReadTxn,
    buckets: &MapRef,
    id: Id,
    route: Route,
) -> bool {
    if route.affine() != ([0.; 2], 1.) {
        return false;
    }
    let Some(owner) = layers.iter().find(|l| l.id == route.owner) else {
        return false;
    };
    if !owner.bases.cut_sources.is_empty() {
        return false;
    }
    let Some(target) = layers.iter().position(|l| l.id == route.target) else {
        return false;
    };
    let Some((source, index)) = layers.iter().enumerate().find_map(|(i, l)| {
        let index = l.stroke_index(id)?;
        let original_owner = l.imports.get(&id).copied().unwrap_or(l.id);
        (original_owner == route.owner
            && l.bases.get(index).is_some_and(|(found, _)| found == id))
        .then_some((i, index))
    }) else {
        return false;
    };
    if source == target {
        return true;
    }
    let (from, to) = layer_pair(layers, source, target);
    if to.stroke_index(id).is_some() {
        return false;
    }
    let Some(Out::YMap(bucket)) = buckets.get(txn, &to.key) else {
        return false;
    };
    let Some(array) = stroke_array(txn, &bucket) else {
        return false;
    };

    let returning = to.id == route.owner;
    let (at, slot) = if returning {
        let Some(&slot) = from.bases.foreign_sources.get(&id) else {
            return false;
        };
        let raw = to.placements.raw(slot);
        if !array.get(txn, raw).is_some_and(|value| {
            matches!(value, Out::Any(Any::Buffer(bytes)) if strokes::record(&bytes).is_some_and(|(found, _)| found == id))
        }) {
            return false;
        }
        let Some(physical) = &to.bases.physical else {
            return false;
        };
        (physical.partition_point(|&i| i < slot), slot)
    } else {
        let slot = array.len(txn) - to.placements.markers.len() as u32;
        if to
            .bases
            .physical
            .as_ref()
            .and_then(|v| v.last())
            .is_some_and(|&i| i > slot)
        {
            return false;
        }
        (to.strokes() as usize, slot)
    };
    let Some(label) = to.bases.insertion_label(at) else {
        return false;
    };
    if at < to.strokes() as usize {
        // Include the neighbor so Ink can replace the containing chunk.
        to.splices.clear();
        to.splices.push(StrokeSplice {
            old: at..at + 1,
            count: 2,
        });
        to.splice_revision += 1;
    }
    from.bases
        .transfer_to(index, id, &mut to.bases, (at, slot, label), returning);
    to.stroke_bounds
        .insert(at, from.stroke_bounds.remove(index as usize));
    from.removed.push(index);
    from.imports.remove(&id);
    if !returning {
        to.imports.insert(id, route.owner);
    }
    from.placements.order.take();
    to.placements.order.take();
    true
}

// Old edges can still have a projected import that the rebuild must discard.
pub(super) fn affected_component(
    routes: &Routes,
    previous: Option<&Routes>,
    mut affected: HashSet<Id>,
    // Whether a stay route coming or going changes what inherits a page placement.
    repaged: impl Fn(Id, Option<Route>, Option<Route>) -> bool,
) -> HashSet<Id> {
    let mut neighbors = HashMap::<Id, Vec<Id>>::new();
    let mut connect = |route: Route| {
        let [owner, previous, target] = route.layers();
        neighbors
            .entry(owner)
            .or_default()
            .extend([previous, target]);
        neighbors.entry(previous).or_default().push(owner);
        neighbors.entry(target).or_default().push(owner);
    };
    let moving: HashSet<Id> = routes
        .values()
        .chain(previous.into_iter().flat_map(|old| old.values()))
        .filter(|route| !route.stays())
        .flat_map(|route| route.layers())
        .collect();
    // A stay route coming or going changes nothing in a layer where nothing else moves.
    let still = |route: Option<Route>| {
        route.is_none_or(|route| route.stays() && !moving.contains(&route.owner))
    };
    let quiet = |id, old, new| still(old) && still(new) && !repaged(id, old, new);
    for (&key, &route) in routes {
        connect(route);
        if let Some(old) = previous.map(|old| old.get(&key))
            && old != Some(&route)
            && !quiet(key.0, old.copied(), Some(route))
        {
            affected.extend(route.layers());
        }
    }
    if let Some(previous) = previous {
        for (&key, &route) in previous {
            let new = routes.get(&key);
            if new != Some(&route) && !quiet(key.0, Some(route), new.copied()) {
                connect(route);
                affected.extend(route.layers());
            }
        }
    }

    let mut pending: Vec<_> = affected.iter().copied().collect();
    while let Some(id) = pending.pop() {
        if let Some(adjacent) = neighbors.get(&id) {
            pending.extend(adjacent.iter().copied().filter(|&id| affected.insert(id)));
        }
    }
    affected
}

// Move cached values between projections only. Each target gets a deterministic
// index, while the marker sequence determines paint order.
pub(super) fn project(
    txn: &impl ReadTxn,
    buckets: &MapRef,
    layers: &mut [Layer],
    routes: &Routes,
    live: &HashSet<Id>,
    affected: &HashSet<Id>,
) -> bool {
    // Whether a destination already holds what was to move there.
    let mut clash = false;
    let indices: HashMap<_, _> = layers
        .iter()
        .enumerate()
        .filter(|(_, l)| affected.contains(&l.id))
        .map(|(i, l)| (l.id, i))
        .collect();
    // Resolve D10 before moving any slot. An alias can win only when no
    // canonical or higher-priority alias assignment was observed.
    let mut assignments = BTreeMap::new();
    for (&(key, _), &route) in routes {
        let Some(&source) = indices.get(&route.owner) else {
            continue;
        };
        let bucket = &layers[source];
        let canonical = if route.ink {
            bucket
                .stroke_index(key)
                .and_then(|i| bucket.bases.get(i))
                .map_or(key, |v| v.0)
        } else {
            key
        };
        let rank = if canonical == key {
            0
        } else {
            let Some(rank) = bucket
                .bases
                .aliases
                .get(&canonical)
                .and_then(|a| a.iter().position(|&id| id == key))
            else {
                continue;
            };
            rank + 1
        };
        let entry = assignments
            .entry((canonical, route.ink))
            .or_insert((rank, route));
        if rank < entry.0 {
            *entry = (rank, route);
        }
    }
    for (&owner, &index) in &indices {
        let layer = &layers[index];
        if layer.bases.cut_parents.is_empty() {
            continue;
        }
        let Some(Out::YMap(bucket)) = buckets.get(txn, &layer.key) else {
            continue;
        };
        let Some(Out::YMap(register)) = bucket.get(txn, INK_PLACEMENT) else {
            continue;
        };
        let canonical = |id| {
            layer
                .stroke_index(id)
                .and_then(|index| layer.bases.get(index))
                .map_or(id, |(id, _)| id)
        };
        // Read from the bucket's own register: an ancestor another bucket holds (D111) still
        // places the pieces cut from it. `Some(None)` is a page placement.
        let own = |id: Id| {
            std::iter::once(id)
                .chain(layer.bases.aliases.get(&id).into_iter().flatten().copied())
                .find_map(|key| match register.get(txn, &key.to_string()) {
                    Some(Out::Any(Any::Buffer(bytes))) => {
                        if page_ink::AttachedInk::decode(&bytes).is_some() {
                            Some(None)
                        } else {
                            Route::decode(&bytes, true)
                                .filter(|route| route.owner == owner)
                                .map(Some)
                        }
                    }
                    _ => None,
                })
        };
        let mut resolved = HashMap::new();
        let mut inherited = Vec::new();
        for &child in layer.bases.cut_parents.keys() {
            let child = canonical(child);
            if layer.stroke_index(child).is_none() {
                continue;
            }
            let mut current = child;
            let mut path = Vec::new();
            let route = loop {
                if let Some(found) = resolved.get(&current) {
                    break *found;
                }
                if let Some(found) = own(current) {
                    break found;
                }
                if path.len() > layer.bases.cut_parents.len() {
                    break None;
                }
                let Some(&parent) = layer.bases.cut_parents.get(&current) else {
                    break None;
                };
                path.push(current);
                current = canonical(parent);
            };
            for id in path {
                resolved.insert(id, route);
            }
            if let Some(route) = route {
                inherited.push((child, route));
            }
        }
        assignments.extend(
            inherited
                .into_iter()
                .map(|(id, route)| ((id, true), (usize::MAX, route))),
        );
    }
    for ((id, _), (_, route)) in assignments {
        let Some(dest) = [route.target, route.previous, route.owner]
            .into_iter()
            .find(|l| live.contains(l))
        else {
            continue;
        };
        if route.ink
            && route.affine() != ([0.; 2], 1.)
            && let Some(&source) = indices.get(&route.owner)
            && let Some(index) = layers[source].stroke_index(id)
        {
            let layer = &mut layers[source];
            layer.bases.conversions.insert(id, route.affine());
            layer.refresh_stroke(index);
        }
        if dest == route.owner {
            continue;
        }
        let (Some(&src), Some(&dst)) = (indices.get(&route.owner), indices.get(&dest)) else {
            continue;
        };
        let (from, to) = layer_pair(layers, src, dst);
        if from.imports.contains_key(&id) {
            continue;
        }
        if !route.ink
            && let Some(at) = from.blocks.iter().position(|b| b.id == id)
        {
            if to.blocks.iter().any(|b| b.id == id) {
                // A cached destination still holds what it took before; that is no repeat.
                clash |= to.imports.get(&id) != Some(&route.owner);
                continue;
            }
            transfer_block(from, to, at);
        } else if route.ink
            && let Some(index) = from.stroke_index(id)
        {
            clash |= to.stroke_index(id).is_some() && to.imports.get(&id) != Some(&route.owner);
            if !from.bases.get(index).is_some_and(|v| v.0 == id)
                || to.stroke_index(id).is_some()
            {
                continue;
            }
            from.bases.transfer(index, id, &mut to.bases, to.sources);
            to.stroke_bounds
                .push(from.stroke_bounds.remove(index as usize));
        } else {
            continue;
        }
        to.imports.insert(id, route.owner);
        from.placements.order.take();
        to.placements.order.take();
    }
    clash
}
