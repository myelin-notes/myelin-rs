use super::*;

/// Remote changes collected by the deep observer, applied to the caches after the update commits.
#[derive(Default)]
pub(super) struct Pending {
    pub destinations: bool,
    page_ink: HashSet<Arc<str>>,
    pub page_ink_edits: HashMap<Arc<str>, HashSet<Id>>,
    pub page_ink_fresh: Option<Id>,
    pub layer_order: bool,
    /// Layers added, removed, or with their `strokes`/`blocks` collection replaced.
    pub layers: HashSet<Arc<str>>,
    meta: HashSet<Arc<str>>,
    strokes: Vec<(Arc<str>, Vec<Change>)>,
    edits: HashMap<Arc<str>, HashSet<Id>>,
    placement: HashMap<Arc<str>, HashSet<Id>>,
    geometry: HashSet<Arc<str>>,
    cuts: HashMap<Arc<str>, HashSet<Id>>,
    /// Piece UUIDs of new or changed cut entries, by bucket.
    pieces: Vec<(Arc<str>, Id)>,
    pub blocks: HashSet<(Arc<str>, Arc<str>)>,
    nodes: HashMap<(Arc<str>, Arc<str>), Dirty>,
}

/// Which of a page's nodes a remote update touched; `order` means the sequence may differ too.
#[derive(Default)]
struct Dirty {
    ids: HashSet<Id>,
    order: bool,
}

impl Pending {
    pub fn record(&mut self, txn: &TransactionMut, events: &Events) {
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

/// One projection of `Pending` into the caches: buckets either have what changed patched in or are read again whole.
struct Pass {
    p: Pending,
    /// Buckets to read again. Patching adds the ones it can't handle.
    rebuild: HashSet<Arc<str>>,
    /// Strokes that may be new to their bucket, for finding repeated UUIDs.
    arrived: Vec<(Arc<str>, Id)>,
    /// Blocks a route brought into view from a bucket without a layer. Kept apart from `p.blocks`, which would end a pure
    /// move.
    routed_blocks: Vec<(Arc<str>, Arc<str>)>,
    /// Every UUID is being settled, as some are in two buckets.
    settling: bool,
    /// The update replaced whole layers.
    everything: bool,
    shifted: bool,
    blocks_changed: bool,
    clash: bool,
}

/// The layer to patch, unless its bucket is to be read again.
fn patchable<'a>(
    layers: &'a mut [Layer],
    rebuild: &HashSet<Arc<str>>,
    key: &str,
) -> Option<&'a mut Layer> {
    layers
        .iter_mut()
        .find(|l| *l.key == *key && !rebuild.contains(key))
}

impl Document {
    pub(super) fn project_pending(&mut self) {
        if self.deferred.is_some() {
            return;
        }
        let mut p = std::mem::take(&mut *self.pending.lock().unwrap());
        let doc = self.doc.clone();
        let txn = doc.transact();
        let everything = !p.layers.is_empty();
        let settling = self.doubled;
        if settling {
            for (key, _) in self.buckets.iter(&txn) {
                p.layers.insert(key.into());
                p.page_ink.insert(key.into());
            }
        }
        let mut pass = Pass {
            arrived: self.arrivals(&mut p),
            rebuild: std::mem::take(&mut p.layers),
            p,
            routed_blocks: Vec::new(),
            settling,
            everything,
            shifted: false,
            blocks_changed: false,
            clash: false,
        };

        self.note_attached(&mut pass);
        let released = self.plan_released(&txn, &mut pass);
        self.plan_rebuilds(&mut pass);
        self.drop_markers(&mut pass);
        let previous = self.reroute(&txn, &mut pass);
        let moved = self.move_in_place(&txn, &mut pass, previous.as_ref(), &released);
        if !moved || released.len() != 1 {
            pass.rebuild
                .extend(released.into_iter().map(|(key, _)| key));
        }
        let mut affected = self.affected(&txn, &mut pass, previous.as_ref(), moved);
        pass.rebuild
            .extend(affected.iter().map(|id| Arc::from(id.to_string())));

        self.patch_placements(&txn, &mut pass);
        self.patch_cuts(&txn, &mut pass);
        self.patch_strokes(&txn, &mut pass);
        self.patch_edits(&txn, &mut pass);
        // Bumped before rebuilding so rebuilt layers carry a fresh epoch.
        self.epoch += (pass.shifted || !pass.rebuild.is_empty()) as u64;
        let live = self.rebuild_layers(&txn, &mut pass);
        if settling {
            self.settle(&txn, &live);
            affected = self.layers.iter().map(|l| l.id).collect();
        }
        if !affected.is_empty() {
            pass.clash |= destinations::project(
                &txn,
                &self.buckets,
                &mut self.layers,
                &self.routes,
                &live,
                &affected,
            );
        }
        self.patch_meta(&txn, &mut pass);
        self.patch_blocks(&txn, &mut pass);
        let rehang = self.reproject_ink(&txn, &mut pass, &live);
        if !pass.rebuild.is_empty() {
            self.layers
                .retain(|layer| !pass.rebuild.contains(&layer.key) || live.contains(&layer.id));
        }
        drop(txn);
        // A block moved in place takes its frame's ink along without reprojecting it.
        if moved && !self.registered_ink.is_empty() {
            self.hang_ink(None, None);
        } else if let Some(ids) = rehang {
            self.hang_ink(ids.as_ref(), pass.p.page_ink_fresh);
        }
        self.patch_nodes(&mut pass);

        self.blocks_rev += pass.blocks_changed as u64;
        self.relocate();
        let Pass { mut p, clash, .. } = pass;
        if p.layer_order || !pass.rebuild.is_empty() || !p.meta.is_empty() {
            self.sort();
        }
        p.blocks.extend(pass.routed_blocks);
        // Two register entries of one UUID stay, though neither may show and lose just now.
        self.doubled |= settling && clash;
        if !settling && (clash || self.repeated(&pass.arrived, &p.blocks, everything)) {
            self.doubled = true;
            self.project_pending();
        }
    }

    fn arrivals(&self, p: &mut Pending) -> Vec<(Arc<str>, Id)> {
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
        arrived
    }

    /// Marks the attached ink that array changes may have touched.
    fn note_attached(&self, pass: &mut Pass) {
        let Pass { p, .. } = pass;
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
                        if self.registered_ink.owns_any(owner) {
                            p.page_ink.insert(key.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// The attached strokes let go of in a way that `move_in_place` may handle. Others put their bucket up for a rebuild.
    fn plan_released(&self, txn: &impl ReadTxn, pass: &mut Pass) -> Vec<(Arc<str>, Id)> {
        let Pass { p, rebuild, .. } = pass;
        let mut pending_release = Vec::new();
        for (key, edits) in &p.page_ink_edits {
            let Ok(owner) = key.parse::<Id>() else {
                continue;
            };
            let register = self.ink_placement(txn, owner);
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
                    .and_then(|map| map.get(txn, &id.to_string()));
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
        pending_release
    }

    fn plan_rebuilds(&self, pass: &mut Pass) {
        let Pass {
            p,
            rebuild,
            arrived,
            ..
        } = pass;
        for (key, ids) in &p.edits {
            for &id in ids {
                if let Some(entry) = self.registered_ink.get(&id) {
                    let edits = p.page_ink_edits.entry(key.clone()).or_default();
                    edits.extend([entry.source(), id]);
                }
            }
        }
        for owner in p.cuts.keys() {
            if owner
                .parse()
                .is_ok_and(|id| self.registered_ink.owns_any(id))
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
        // A placement can bring a stroke into a bucket as an array insert does.
        for (key, ids) in &p.page_ink_edits {
            arrived.extend(ids.iter().map(|&id| (key.clone(), id)));
        }
    }

    /// Takes placement markers out of the array changes, which leaves those of strokes.
    fn drop_markers(&mut self, pass: &mut Pass) {
        let Pass {
            p,
            rebuild,
            blocks_changed,
            ..
        } = pass;
        for (key, ops) in &mut p.strokes {
            if !rebuild.contains(key)
                && let Some(l) = self.layers.iter_mut().find(|l| l.key == *key)
            {
                let mut dirty = HashSet::new();
                *blocks_changed |= l.placements.filter(ops, &mut dirty);
                if !dirty.is_empty() {
                    p.placement.entry(key.clone()).or_default().extend(dirty);
                }
            }
        }
        p.strokes.retain(|(_, ops)| !ops.is_empty());
    }

    /// Reads the routes again if they may have changed, and returns the ones before.
    fn reroute(&mut self, txn: &impl ReadTxn, pass: &mut Pass) -> Option<destinations::Routes> {
        let Pass {
            p,
            rebuild,
            arrived,
            routed_blocks,
            settling,
            everything,
            clash,
            ..
        } = pass;
        let previous_routes = (p.destinations || !rebuild.is_empty()).then(|| {
            let (routes, twice) = destinations::read_routes(
                txn,
                &self.destinations,
                &self.buckets,
                &HashSet::new(),
            );
            *clash = twice;
            self.routed = destinations::involved(&routes);
            std::mem::replace(&mut self.routes, routes)
        });
        if !*everything
            && !*settling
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
        previous_routes
    }

    /// Whether all that happened is one element changing layers, done without reading a bucket again.
    fn move_in_place(
        &mut self,
        txn: &impl ReadTxn,
        pass: &mut Pass,
        previous: Option<&destinations::Routes>,
        released: &[(Arc<str>, Id)],
    ) -> bool {
        let Pass {
            p,
            rebuild,
            shifted,
            blocks_changed,
            ..
        } = pass;
        let pure_move = rebuild.is_empty()
            && p.strokes.is_empty()
            && p.cuts.is_empty()
            && p.geometry.is_empty()
            && p.blocks.is_empty()
            && p.edits.is_empty()
            && p.nodes.is_empty();
        let mut stroke_moved = false;
        let moved = pure_move
            && previous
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
                                if let [(_, released)] = released
                                    && *released == id
                                    && let Some(entry) = self.registered_ink.get(&id)
                                {
                                    stroke_moved = entry.cached_release(
                                        txn,
                                        &self.buckets,
                                        route,
                                        &mut self.layers,
                                    );
                                    return stroke_moved;
                                }
                                stroke_moved = destinations::project_stroke_move(
                                    &mut self.layers,
                                    txn,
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
        *shifted |= stroke_moved;
        *blocks_changed |= moved;
        moved
    }

    /// The layers whose routed contents must be placed again.
    fn affected(
        &self,
        txn: &impl ReadTxn,
        pass: &mut Pass,
        previous: Option<&destinations::Routes>,
        moved: bool,
    ) -> HashSet<Id> {
        let Pass { p, rebuild, .. } = pass;
        let affected: HashSet<_> = rebuild
            .iter()
            .chain(p.cuts.keys())
            .chain(p.geometry.iter())
            .chain(p.blocks.iter().map(|(key, _)| key))
            .chain(p.strokes.iter().filter_map(|(key, ops)| {
                (!self.is_unrouted_tail(txn, key, ops)).then_some(key)
            }))
            .filter(|key| self.routed.contains(*key))
            .filter_map(|key| key.parse().ok())
            .collect();
        if !affected.is_empty() || (previous.is_some() && !moved) {
            let repaged =
                |id, old: Option<destinations::Route>, new: Option<_>| match (old, new) {
                    // A pinned piece stops inheriting the page it may be showing on.
                    (_, Some(_)) => {
                        let winner = self.layers.iter().find_map(|l| l.bases.winner(id));
                        self.registered_ink.contains_key(&winner.unwrap_or(id))
                    }
                    // One replaced by a page placement is handled as page ink; one removed may inherit.
                    (Some(old), None) => {
                        self.registered_ink.owns_any(old.owner)
                            && self.ink_placement(txn, old.owner).is_some_and(|map| {
                                !matches!(map.get(txn, &id.to_string()),
                                    Some(Out::Any(Any::Buffer(bytes)))
                                        if page_ink::AttachedInk::decode(&bytes).is_some())
                            })
                    }
                    (None, None) => false,
                };
            destinations::affected_component(&self.routes, previous, affected, repaged)
        } else {
            affected
        }
    }

    fn patch_placements(&mut self, txn: &impl ReadTxn, pass: &mut Pass) {
        let Pass {
            p,
            rebuild,
            blocks_changed,
            ..
        } = pass;
        for (key, keys) in std::mem::take(&mut p.placement) {
            if let Some(l) = patchable(&mut self.layers, rebuild, &key)
                && let Some(Out::YMap(map)) = self.buckets.get(txn, &key)
            {
                l.placements.refresh(txn, &map, Some(&keys));
                *blocks_changed = true;
            }
        }
    }

    fn patch_cuts(&mut self, txn: &impl ReadTxn, pass: &mut Pass) {
        let Pass {
            p,
            rebuild,
            shifted,
            ..
        } = pass;
        for (key, ids) in std::mem::take(&mut p.cuts) {
            if rebuild.contains(&key) {
                continue;
            }
            if !p.geometry.contains(&key)
                && !p.strokes.iter().any(|(k, _)| *k == key)
                && let Some(layer) = self.layers.iter_mut().find(|l| l.key == key)
                && let Some(Out::YMap(map)) = self.buckets.get(txn, &key)
                && layer.reproject_cuts(txn, &map, ids)
            {
                *shifted = true;
            } else {
                rebuild.insert(key);
            }
        }
    }

    fn patch_strokes(&mut self, txn: &impl ReadTxn, pass: &mut Pass) {
        let Pass {
            p,
            rebuild,
            shifted,
            ..
        } = pass;
        for (key, ops) in &p.strokes {
            let Some(l) = patchable(&mut self.layers, rebuild, key) else {
                continue;
            };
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
                let Some(Out::YMap(m)) = self.buckets.get(txn, key) else {
                    continue;
                };
                if stroke_array(txn,&m).is_none_or(|a|a.len(txn) as usize != at as usize + tail.len() + l.placements.markers.len())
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
                        *shifted |= n > 0;
                    }
                    // ponytail: an insert below existing strokes (concurrent appends) rebuilds that layer; splice into Ink if it shows up in profiles.
                    Change::Added(v) if i == l.stroke_bounds.len() => {
                        // A peer can send a map edit before the originating
                        // client's array insertion reaches this replica.
                        let props = match self.buckets.get(txn, key) {
                            Some(Out::YMap(m)) => Some(strokes::Properties::read(txn, &m))
                                .filter(|p| !p.empty(txn)),
                            _ => None,
                        };
                        for item in v {
                            l.bases.append(item);
                            l.stroke_bounds.push(stroke_bounds(item));
                            let index = l.strokes() - 1;
                            if let Some(props) = &props
                                && let Some((id, _)) = l.bases.get(index)
                            {
                                props.refresh(txn, &mut l.bases, id);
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
    }

    fn patch_edits(&mut self, txn: &impl ReadTxn, pass: &mut Pass) {
        let Pass { p, rebuild, .. } = pass;
        for (key, ids) in std::mem::take(&mut p.edits) {
            if rebuild.contains(&key) {
                continue;
            }
            let Some(Out::YMap(m)) = self.buckets.get(txn, &key) else {
                continue;
            };
            let props = strokes::Properties::read(txn, &m);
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
                    props.refresh(txn, &mut layer.bases, id);
                    layer.refresh_stroke(i);
                    layer.note_edit(id);
                }
            }
        }
    }

    /// Reads the buckets again and returns the layers among them; the rest only hold what others show.
    fn rebuild_layers(&mut self, txn: &impl ReadTxn, pass: &mut Pass) -> HashSet<Id> {
        let Pass {
            p,
            rebuild,
            blocks_changed,
            ..
        } = pass;
        let mut live = HashSet::new();
        for key in rebuild.iter() {
            let old = self
                .layers
                .iter()
                .position(|l| l.key == *key)
                .map(|i| self.layers.remove(i));
            *blocks_changed = true;
            let (Some(Out::YMap(m)), Ok(id)) =
                (self.buckets.get(txn, key), key.parse::<LayerId>())
            else {
                continue;
            };
            let meta = match self.layer_records.get(txn, key) {
                Some(Out::YMap(meta)) => {
                    live.insert(id);
                    meta
                }
                _ if self.routed.contains(key)
                    || p.page_ink.contains(key)
                    || p.page_ink_edits.contains_key(key)
                    || self.registered_ink.owns_any(id) =>
                {
                    m.clone()
                }
                _ => continue,
            };
            let mut layer = parse_layer(txn, key.clone(), id, &m, &meta, self.epoch);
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
        live
    }

    /// Decides which copy of each repeated UUID shows.
    fn settle(&mut self, txn: &impl ReadTxn, live: &HashSet<Id>) {
        let taken;
        (self.shadowed, taken) = identity::settle_repeats(
            txn,
            &mut self.layers,
            &self.destinations,
            &self.buckets,
            live,
        );
        self.doubled = taken;
        // Routes and registers are read again, less what is shadowed.
        let (routes, _) =
            destinations::read_routes(txn, &self.destinations, &self.buckets, &self.shadowed);
        self.routed = destinations::involved(&routes);
        self.routes = routes;
        self.registered_ink.clear();
        self.awaiting_ink.clear();
    }

    fn patch_meta(&mut self, txn: &impl ReadTxn, pass: &mut Pass) {
        let Pass { p, rebuild, .. } = pass;
        for key in &p.meta {
            let (Some(l), Some(Out::YMap(m))) = (
                patchable(&mut self.layers, rebuild, key),
                self.layer_records.get(txn, key),
            ) else {
                continue;
            };
            (l.placement, l.visible, l.locked) = layer_meta(txn, &m);
        }
    }

    fn patch_blocks(&mut self, txn: &impl ReadTxn, pass: &mut Pass) {
        let Pass {
            p,
            rebuild,
            blocks_changed,
            ..
        } = pass;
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
            let Some(Out::YMap(layer)) = self.buckets.get(txn, key) else {
                continue;
            };
            let Some(Out::YMap(blocks)) = layer.get(txn, "blocks") else {
                continue;
            };
            *blocks_changed = true;
            let mut parse = |id, key: &Arc<str>, old: Option<&Block>| {
                let Out::YMap(map) = blocks.get(txn, key)? else {
                    return None;
                };
                let mut b = block::parse(txn, id, &map)?;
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
    }

    /// Places attached ink again after a change to it or to what it hangs on. Returns the strokes to hang, `Some(None)` being all.
    fn reproject_ink(
        &mut self,
        txn: &impl ReadTxn,
        pass: &mut Pass,
        live: &HashSet<Id>,
    ) -> Option<Option<HashSet<Id>>> {
        let Pass {
            p,
            rebuild,
            blocks_changed,
            clash,
            ..
        } = pass;
        for key in rebuild.iter() {
            if key.parse().is_ok_and(|id| self.registered_ink.owns_any(id)) {
                p.page_ink.insert(key.clone());
            }
        }
        let mut rehang = None;
        let reproject_pages = ((!rebuild.is_empty() || !p.blocks.is_empty())
            && !self.registered_ink.is_empty())
            || (!p.nodes.is_empty() && self.projected_ink.len() < self.registered_ink.len());
        if !p.page_ink.is_empty() || !p.page_ink_edits.is_empty() || reproject_pages {
            let changed = Self::refresh_registered_ink(
                txn,
                &self.buckets,
                (&mut self.registered_ink, &mut self.awaiting_ink),
                &self.layers,
                &p.page_ink,
                std::mem::take(&mut p.page_ink_edits),
                &mut self.origins,
                p.page_ink_fresh,
                &self.shadowed,
                clash,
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
                    txn,
                    &self.buckets,
                    &self.registered_ink,
                    &mut self.layers,
                    (&mut self.projected_ink, &mut self.unprojected_ink),
                    &mut self.origins,
                    (!reproject_pages).then_some(changed),
                );
                rehang = Some(rehang_ids);
                *blocks_changed = true;
            }
        }
        rehang
    }

    fn patch_nodes(&mut self, pass: &mut Pass) {
        let Pass {
            p,
            rebuild,
            blocks_changed,
            ..
        } = pass;
        let node_pages: Vec<_> = std::mem::take(&mut p.nodes)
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
                *blocks_changed |= self.reorder_nodes(layer, bid, Some(&dirty.ids));
            } else {
                *blocks_changed = true;
            }
        }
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
}
