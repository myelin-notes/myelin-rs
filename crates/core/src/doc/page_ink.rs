use super::*;
use crate::anchor::{PageInkPlacement, PdfInkPlacement, Placement, PreviousInkLocation};
use crate::transform::Affine;
use yrs::{Assoc, IndexedSequence, StickyIndex};

mod copy;
mod remove;
mod shared_gap;
pub(super) use copy::{InkCopy, PastedFrame};

pub(super) const HOMES: &str = "pageInk";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnresolvedInk {
    pub id: Id,
    pub page: Id,
    pub owner: LayerId,
    pub authored_offset: [f32; 2],
}

/// Derived world geometry for retained ink while its shared page placement cannot resolve.
pub struct FallbackInk {
    pub id: Id,
    pub layer: LayerId,
    pub page: BlockId,
    pub points: Vec<[u32; 2]>,
    pub wide: Vec<stroke::Sample>,
    pub bounds: [f32; 4],
}

#[derive(Clone, PartialEq)]
pub(super) enum AttachedInk {
    Text(PageInkPlacement),
    Pdf(PdfInkPlacement),
}

impl AttachedInk {
    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        PageInkPlacement::decode(bytes)
            .map(Self::Text)
            .or_else(|| PdfInkPlacement::decode(bytes).map(Self::Pdf))
    }

    pub(super) fn frame(&self) -> Id {
        match self {
            Self::Text(place) => place.page,
            Self::Pdf(place) => place.frame,
        }
    }

    pub(super) fn previous(&self) -> PreviousInkLocation {
        match self {
            Self::Text(place) => place.previous,
            Self::Pdf(place) => place.previous,
        }
    }

    fn fallback(&self) -> ([f32; 2], f32) {
        match self {
            Self::Text(place) => (place.fallback, place.scale),
            Self::Pdf(place) => (place.fallback, place.fallback_scale),
        }
    }
}

#[derive(Clone)]
enum Backing {
    Page {
        home: MapRef,
        members: MapRef,
        source: Id,
    },
    Packed {
        array: ArrayRef,
        slot: StickyIndex,
        source: Id,
    },
}

pub(super) struct RegisteredInk {
    id: Id,
    pub(super) owner: Id,
    bucket: MapRef,
    backing: Backing,
    pub(super) placement: AttachedInk,
    cut: Option<strokes::SourcePiece>,
    suppressed: bool,
    inherited_from: Option<Id>,
}

impl RegisteredInk {
    pub(super) fn source(&self) -> Id {
        match &self.backing {
            Backing::Page { source, .. } | Backing::Packed { source, .. } => *source,
        }
    }

    pub(super) fn suppressed(&self) -> bool {
        self.suppressed
    }

    pub(super) fn packed(&self) -> bool {
        matches!(self.backing, Backing::Packed { .. })
    }

    pub(super) fn cached_release(
        &self,
        txn: &impl ReadTxn,
        buckets: &MapRef,
        route: destinations::Route,
        layers: &mut [Layer],
    ) -> bool {
        if !self.can_cache_release() || route.owner == route.target || route.page_home {
            return false;
        }
        let Backing::Packed {
            array,
            slot,
            source,
        } = &self.backing
        else {
            return false;
        };
        let Some(owner) = layers.iter().find(|layer| layer.id == route.owner) else {
            return false;
        };
        if !owner.bases.cut_sources.is_empty() || owner.stroke_index(self.id).is_some() {
            return false;
        }
        let Some(raw) = packed_index(txn, array, slot, *source) else {
            return false;
        };
        let source_slot = raw
            - owner
                .placements
                .markers
                .partition_point(|marker| marker.at < raw) as u32;
        let Some(bytes) = with_packed(txn, array, slot, *source, |bytes, _| Arc::from(bytes))
        else {
            return false;
        };
        let Some(target) = layers.iter_mut().find(|layer| layer.id == route.target) else {
            return false;
        };
        if target.stroke_index(self.id).is_some() || !target.bases.cut_sources.is_empty() {
            return false;
        }
        let len = target.strokes();
        let Some(Out::YMap(bucket)) = buckets.get(txn, &target.key) else {
            return false;
        };
        let Some(array) = stroke_array(txn, &bucket) else {
            return false;
        };
        let end = array.len(txn) - target.placements.markers.len() as u32;
        if target
            .bases
            .physical
            .as_ref()
            .and_then(|slots| slots.last())
            .is_some_and(|&last| last > end)
        {
            return false;
        }
        target
            .bases
            .physical
            .get_or_insert_with(|| (0..len).collect())
            .push(end);
        target.bases.push(&Any::Buffer(bytes));
        target.bases.foreign_sources.insert(self.id, source_slot);
        target.bases.conversions.insert(self.id, route.affine());
        target.imports.insert(self.id, route.owner);
        let properties = strokes::Properties::read(txn, &self.bucket);
        properties.refresh(txn, &mut target.bases, self.id);
        target.stroke_bounds.push([f32::NAN; 4]);
        target.refresh_stroke(len);
        target.placements.order.take();
        true
    }

    pub(super) fn can_cache_release(&self) -> bool {
        self.packed() && self.cut.is_none() && !self.suppressed
    }

    fn explicitly_locked(&self, txn: &impl ReadTxn) -> bool {
        std::iter::once(self.id)
            .chain(self.cut.iter().flat_map(|cut| cut.aliases.iter().copied()))
            .any(|key| locks::is_set(txn, &self.bucket, &format!("locked:{key}")))
            || matches!(&self.backing, Backing::Page { home, source, .. }
                if *source == self.id && locks::is_set(txn, home, "locked"))
    }

    fn properties(&self, txn: &impl ReadTxn) -> strokes::Edit {
        self.cut.as_ref().map_or_else(
            || strokes::Properties::read(txn, &self.bucket).direct(txn, self.id),
            |cut| cut.edit.clone(),
        )
    }
}

/// A geometry override waiting to be written: the owner's bucket, the key and the record.
pub(super) type GeometryWrite = (MapRef, String, Vec<u8>);
pub(super) type BakedInk = (Id, Id, Any, Option<GeometryWrite>);

pub(super) fn write_override(txn: &mut TransactionMut, (bucket, key, body): GeometryWrite) {
    strokes::Properties::read(txn, &bucket).write_geometry(txn, key, &body);
}

fn packed_value(txn: &impl ReadTxn, array: &ArrayRef, raw: u32, id: Id) -> Option<Arc<[u8]>> {
    let Out::Any(Any::Buffer(bytes)) = array.get(txn, raw)? else {
        return None;
    };
    (strokes::record(&bytes)?.0 == id).then_some(bytes)
}

fn with_packed<R>(
    txn: &impl ReadTxn,
    array: &ArrayRef,
    slot: &StickyIndex,
    id: Id,
    read: impl FnOnce(&[u8], &[u8]) -> R,
) -> Option<R> {
    slot.with_binary_item(txn, array, |bytes| {
        let (source, points) = strokes::record(bytes)?;
        (source == id).then(|| read(bytes, points))
    })?
}

fn packed_index(
    txn: &impl ReadTxn,
    array: &ArrayRef,
    slot: &StickyIndex,
    id: Id,
) -> Option<u32> {
    let at = slot.get_offset(txn)?;
    if !std::ptr::eq(at.branch.as_ref(), array.as_ref()) {
        return None;
    }
    packed_value(txn, array, at.index, id).map(|_| at.index)
}

fn backing_bytes(txn: &impl ReadTxn, backing: &Backing) -> Option<Arc<[u8]>> {
    match backing {
        Backing::Packed {
            array,
            slot,
            source,
        } => with_packed(txn, array, slot, *source, |bytes, _| Arc::from(bytes)),
        Backing::Page { home, source, .. } => {
            let Out::Any(Any::Buffer(bytes)) = home.get(txn, "points")? else {
                return None;
            };
            if !stroke::valid_geometry(&bytes) {
                return None;
            }
            let Any::Buffer(bytes) = stroke_blob_bytes(*source, &bytes) else {
                return None;
            };
            Some(bytes)
        }
    }
}

/// One pass over a bucket's packed records, by array index and by UUID.
struct PackedRecords {
    slots: HashMap<u32, (Id, yrs::ID)>,
    first: HashMap<Id, u32>,
}

impl PackedRecords {
    fn read(txn: &impl ReadTxn, array: &ArrayRef) -> Self {
        let mut records = Self {
            slots: HashMap::new(),
            first: HashMap::new(),
        };
        array.for_each_binary(txn, |raw, item, bytes| {
            if let Some((source, _)) = strokes::record(bytes) {
                records.slots.insert(raw, (source, item));
                records.first.entry(source).or_insert(raw);
            }
            true
        });
        records
    }
}

fn locate_packed(
    txn: &impl ReadTxn,
    bucket: &MapRef,
    layers: &[Layer],
    owner: Id,
    id: Id,
    // Absent until the second lookup in a bucket, so a single lookup builds nothing.
    reads: &mut HashMap<Id, Option<PackedRecords>>,
) -> Option<Backing> {
    let array = stroke_array(txn, bucket)?;
    let index = match reads.entry(owner) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(None);
            None
        }
        std::collections::hash_map::Entry::Occupied(entry) => Some(
            &*entry
                .into_mut()
                .get_or_insert_with(|| PackedRecords::read(txn, &array)),
        ),
    };
    let home = layers.iter().find(|layer| layer.id == owner);
    let candidate = home.and_then(|home| {
        let at = layers.iter().find_map(|layer| {
            let at = layer.stroke_index(id)?;
            (layer.id == owner || layer.imports.get(&id) == Some(&owner))
                .then(|| layer.bases.source_slot(at, id))?
        })?;
        let raw = home.placements.raw(at);
        let source = match index {
            Some(index) => index.slots.get(&raw)?.0,
            None => {
                let Out::Any(Any::Buffer(bytes)) = array.get(txn, raw)? else {
                    return None;
                };
                strokes::record(&bytes)?.0
            }
        };
        let is_piece = layers.iter().any(|layer| layer.bases.is_piece(id));
        (source == id || is_piece).then_some((raw, source))
    });
    let (slot, source) = match index {
        Some(index) => {
            let (raw, source) = match candidate {
                Some(found) => found,
                None => (*index.first.get(&id)?, id),
            };
            let item = index.slots.get(&raw)?.1;
            (StickyIndex::from_id(item, Assoc::After), source)
        }
        None => {
            let (raw, source) = candidate.or_else(|| {
                let mut found = None;
                array.for_each_binary(txn, |raw, _, bytes| {
                    if strokes::record(bytes).is_some_and(|(source, _)| source == id) {
                        found = Some((raw, id));
                    }
                    found.is_none()
                });
                found
            })?;
            (array.sticky_index(txn, raw, Assoc::After)?, source)
        }
    };
    Some(Backing::Packed {
        array,
        slot,
        source,
    })
}

pub(super) fn source_page_home(
    txn: &impl ReadTxn,
    bucket: &MapRef,
    homes: &MapRef,
    id: Id,
    hint: Option<Id>,
    cut_parents: &mut Option<HashMap<Id, Id>>,
) -> Option<(Id, MapRef, MapRef)> {
    if let Some((home, members)) = page_home(txn, homes, id, hint) {
        return Some((id, home, members));
    }
    let parents = cut_parents.get_or_insert_with(|| strokes::recorded_cut_parents(txn, bucket));
    let mut candidate = id;
    for _ in 0..parents.len() {
        candidate = *parents.get(&candidate)?;
        if let Some((home, members)) = page_home(txn, homes, candidate, None) {
            return Some((candidate, home, members));
        }
    }
    None
}

pub(super) fn page_home(
    txn: &impl ReadTxn,
    homes: &MapRef,
    id: Id,
    hint: Option<Id>,
) -> Option<(MapRef, MapRef)> {
    let key = id.to_string();
    let members = hint
        .and_then(|page| match homes.get(txn, &page.to_string()) {
            Some(Out::YMap(members)) if members.contains_key(txn, &key) => Some(members),
            _ => None,
        })
        .or_else(|| {
            homes.iter(txn).find_map(|(_, value)| {
                let Out::YMap(members) = value else {
                    return None;
                };
                members.contains_key(txn, &key).then_some(members)
            })
        })?;
    let Out::YMap(home) = members.get(txn, &key)? else {
        return None;
    };
    Some((home, members))
}

impl Document {
    pub(super) fn prepare_page_ink(
        &self,
        page: Id,
        id: Id,
        previous: PreviousInkLocation,
        place: Placement,
        displacement: [f32; 2],
        fallback: [f32; 2],
        scale: f32,
    ) -> Option<Any> {
        let (layer, _) = self.find_block(page)?;
        let page_data = page_of(&self.layers, layer, page)?;
        let order = if let Some(AttachedInk::Text(existing)) =
            self.registered_ink.get(&id).map(|entry| &entry.placement)
            && existing.page == page
        {
            existing.order
        } else {
            page_data
                .ink
                .last()
                .map_or(Some(0), |ink| ink.order.checked_add(1))?
        };
        let placement = PageInkPlacement {
            page,
            previous,
            placement: place,
            displacement,
            fallback,
            order,
            scale,
        };
        Some(Any::Buffer(placement.encode()?.into()))
    }

    pub(super) fn write_page_ink(
        &self,
        txn: &mut TransactionMut,
        owner: Id,
        page: Id,
        id: Id,
        body: &[u8],
        placement: Any,
    ) -> Option<()> {
        let register = self.ink_placement(txn, owner)?;
        let Some(Out::YMap(bucket)) = self.buckets.get(txn, &owner.to_string()) else {
            return None;
        };
        let Some(Out::YMap(homes)) = bucket.get(txn, HOMES) else {
            return None;
        };
        let page = page.to_string();
        let members = match homes.get(txn, &page) {
            Some(Out::YMap(members)) => members,
            _ => homes.insert(txn, page, MapPrelim::default()),
        };
        let key = id.to_string();
        members.insert(
            txn,
            key.clone(),
            MapPrelim::from_iter([("points", In::from(Any::Buffer(Arc::from(body))))]),
        );
        register.insert(txn, key, placement);
        Some(())
    }

    pub(super) fn refresh_registered_ink(
        txn: &impl ReadTxn,
        buckets: &MapRef,
        registry: (
            &mut HashMap<Id, RegisteredInk>,
            &mut HashMap<Arc<str>, HashSet<Id>>,
        ),
        layers: &[Layer],
        whole: &HashSet<Arc<str>>,
        mut edits: HashMap<Arc<str>, HashMap<Id, Option<Id>>>,
        origins: &mut HashMap<Id, [f32; 2]>,
    ) -> HashSet<Id> {
        let (records, awaiting) = registry;
        for key in whole {
            if let Some(pending) = awaiting.remove(key) {
                edits
                    .entry(key.clone())
                    .or_default()
                    .extend(pending.into_iter().map(|id| (id, None)));
            }
        }
        if !whole.is_empty() {
            for (id, entry) in records.iter() {
                let owner = entry.owner.to_string();
                if whole.contains(owner.as_str()) {
                    edits
                        .entry(Arc::from(owner))
                        .or_default()
                        .entry(*id)
                        .or_insert(None);
                }
            }
        }
        for key in whole {
            let Some((_, homes, register)) = Self::page_ink_maps(txn, buckets, key) else {
                continue;
            };
            let dirty = edits.entry(key.clone()).or_default();
            for (id, value) in register.iter(txn) {
                if let (Ok(id), Out::Any(Any::Buffer(bytes))) = (id.parse(), value)
                    && AttachedInk::decode(&bytes).is_some()
                {
                    dirty.entry(id).or_insert(None);
                }
            }
            for (page, members) in homes.iter(txn) {
                let (Ok(page), Out::YMap(members)) = (page.parse::<Id>(), members) else {
                    continue;
                };
                dirty.extend(
                    members
                        .keys(txn)
                        .filter_map(|id| Some((id.parse().ok()?, Some(page)))),
                );
            }
        }
        let mut changed = HashSet::new();
        let mut reads = HashMap::new();
        for (owner, ids) in edits {
            let Ok(owner_id) = owner.parse::<Id>() else {
                continue;
            };
            let maps = Self::page_ink_maps(txn, buckets, &owner);
            let mut cut_parents = None;
            for (id, hint) in ids {
                let old = records.remove(&id);
                let key = id.to_string();
                let placement = maps.as_ref().and_then(|(_, _, register)| {
                    let Out::Any(Any::Buffer(bytes)) = register.get(txn, &key)? else {
                        return None;
                    };
                    AttachedInk::decode(&bytes)
                });
                let wanted = placement.is_some();
                let next = maps.as_ref().and_then(|(bucket, homes, _)| {
                    let placement = placement?;
                    let backing = old
                        .as_ref()
                        .filter(|old| old.owner == owner_id)
                        .and_then(|old| match &old.backing {
                            Backing::Page {
                                members, source, ..
                            } if hint.is_none() && !whole.contains(&owner) => {
                                let Out::YMap(home) = members.get(txn, &source.to_string())?
                                else {
                                    return None;
                                };
                                Some(Backing::Page {
                                    home,
                                    members: members.clone(),
                                    source: *source,
                                })
                            }
                            Backing::Packed {
                                array,
                                slot,
                                source,
                            } if stroke_array(txn, bucket).as_ref() == Some(array)
                                && with_packed(txn, array, slot, *source, |_, _| ())
                                    .is_some() =>
                            {
                                Some(old.backing.clone())
                            }
                            _ => None,
                        })
                        .or_else(|| {
                            let (source, home, members) = source_page_home(
                                txn,
                                bucket,
                                homes,
                                id,
                                hint,
                                &mut cut_parents,
                            )?;
                            Some(Backing::Page {
                                home,
                                members,
                                source,
                            })
                        })
                        .or_else(|| {
                            locate_packed(txn, bucket, layers, owner_id, id, &mut reads)
                        })?;
                    Some(RegisteredInk {
                        id,
                        owner: owner_id,
                        bucket: bucket.clone(),
                        backing,
                        placement,
                        cut: None,
                        suppressed: false,
                        inherited_from: None,
                    })
                });
                if old.as_ref().map(|entry| &entry.placement)
                    != next.as_ref().map(|entry| &entry.placement)
                {
                    origins.remove(&id);
                }
                if old.is_some() || next.is_some() {
                    changed.insert(id);
                }
                if wanted && next.is_none() {
                    awaiting.entry(owner.clone()).or_default().insert(id);
                } else if let Some(pending) = awaiting.get_mut(&owner) {
                    pending.remove(&id);
                    if pending.is_empty() {
                        awaiting.remove(&owner);
                    }
                }
                if let Some(next) = next {
                    records.insert(id, next);
                }
            }
        }
        Self::refresh_cut_placements(txn, records, &mut changed);
        changed
    }

    fn refresh_cut_placements(
        txn: &impl ReadTxn,
        records: &mut HashMap<Id, RegisteredInk>,
        changed: &mut HashSet<Id>,
    ) {
        let affected: HashSet<_> = changed.iter().copied().collect();
        let former: Vec<_> = records
            .iter()
            .filter_map(|(&id, entry)| {
                entry
                    .inherited_from
                    .filter(|parent| affected.contains(parent))
                    .map(|_| id)
            })
            .collect();
        for id in former {
            records.remove(&id);
            changed.insert(id);
        }
        let mut groups = HashMap::new();
        let mut cut_indexes = HashMap::new();
        for &id in &affected {
            let Some(entry) = records.get(&id) else {
                continue;
            };
            if cut_indexes
                .entry(entry.owner)
                .or_insert_with(|| strokes::CutIndex::read(txn, &entry.bucket))
                .is_none()
            {
                continue;
            }
            groups
                .entry((entry.owner, entry.source()))
                .or_insert_with(|| (entry.backing.clone(), entry.bucket.clone()));
        }
        let mut members: HashMap<_, Vec<Id>> = HashMap::new();
        if !groups.is_empty() {
            for (&id, entry) in records.iter() {
                let key = (entry.owner, entry.source());
                if groups.contains_key(&key) {
                    members.entry(key).or_default().push(id);
                }
            }
        }
        for ((owner, source), (backing, bucket)) in groups {
            let Some(bytes) = backing_bytes(txn, &backing) else {
                continue;
            };
            let Some(Some(cuts)) = cut_indexes.get(&owner) else {
                continue;
            };
            let Some(pieces) = strokes::source_pieces(txn, &bucket, cuts, source, bytes) else {
                continue;
            };
            let Some(Out::YMap(register)) = bucket.get(txn, destinations::INK_PLACEMENT) else {
                continue;
            };
            let placement = |id: Id| match register.get(txn, &id.to_string()) {
                Some(Out::Any(Any::Buffer(bytes))) => Some(AttachedInk::decode(&bytes)),
                _ => None,
            };
            let aliases: HashMap<_, _> = pieces
                .items
                .iter()
                .map(|piece| (piece.id, &piece.aliases))
                .collect();
            let authored = |id| {
                std::iter::once(id)
                    .chain(
                        aliases
                            .get(&id)
                            .into_iter()
                            .flat_map(|aliases| aliases.iter().copied()),
                    )
                    .find_map(placement)
            };
            let mut resolved: HashMap<Id, Option<AttachedInk>> = HashMap::new();
            let mut assignments = HashMap::new();
            for piece in &pieces.items {
                let id = piece.id;
                let mut current = id;
                let mut path = Vec::new();
                let placed = loop {
                    if let Some(found) = resolved.get(&current) {
                        break found.clone();
                    }
                    if let Some(found) = authored(current) {
                        break found;
                    }
                    if current == source || path.len() > pieces.parents.len() {
                        break None;
                    }
                    path.push(current);
                    let parent = pieces.parents.get(&current).copied().unwrap_or(source);
                    current = pieces.aliases.get(&parent).copied().unwrap_or(parent);
                    if current != source && !pieces.parents.contains_key(&current) {
                        current = source;
                    }
                };
                for id in path {
                    resolved.insert(id, placed.clone());
                }
                assignments.insert(id, (placed, authored(id).is_none()));
            }
            for id in members.get(&(owner, source)).into_iter().flatten() {
                if let Some(entry) = records.get_mut(id) {
                    entry.suppressed = true;
                    changed.insert(entry.id);
                }
            }
            for piece in pieces.items {
                let id = piece.id;
                let Some((Some(placement), inherited)) = assignments.remove(&id) else {
                    continue;
                };
                records.insert(
                    id,
                    RegisteredInk {
                        id,
                        owner,
                        bucket: bucket.clone(),
                        backing: backing.clone(),
                        placement,
                        cut: Some(piece),
                        suppressed: false,
                        inherited_from: inherited.then_some(source),
                    },
                );
                changed.insert(id);
            }
        }
    }

    fn page_ink_maps(
        txn: &impl ReadTxn,
        buckets: &MapRef,
        owner: &str,
    ) -> Option<(MapRef, MapRef, MapRef)> {
        let Out::YMap(bucket) = buckets.get(txn, owner)? else {
            return None;
        };
        match (
            bucket.get(txn, HOMES),
            bucket.get(txn, destinations::INK_PLACEMENT),
        ) {
            (Some(Out::YMap(homes)), Some(Out::YMap(register))) => {
                Some((bucket, homes, register))
            }
            _ => None,
        }
    }

    pub(super) fn project_registered_ink(
        txn: &impl ReadTxn,
        buckets: &MapRef,
        records: &HashMap<Id, RegisteredInk>,
        layers: &mut [Layer],
        projection: (&mut HashMap<Id, Id>, &mut BTreeSet<Id>),
        origins: &mut HashMap<Id, [f32; 2]>,
        changed: Option<HashSet<Id>>,
    ) {
        let (projected, unprojected) = projection;
        let ids = changed.unwrap_or_else(|| {
            records
                .keys()
                .chain(projected.keys())
                .chain(unprojected.iter())
                .copied()
                .collect()
        });
        let mut by_page = HashMap::<Id, Vec<(Id, &RegisteredInk)>>::new();
        let mut previous_pages = HashSet::new();
        for &id in &ids {
            if let Some(page) = projected.remove(&id) {
                previous_pages.insert(page);
            }
            if let Some(entry) = records.get(&id).filter(|entry| !entry.suppressed) {
                by_page
                    .entry(entry.placement.frame())
                    .or_default()
                    .push((id, entry));
            }
        }
        for layer in layers.iter_mut() {
            for block in &mut layer.blocks {
                let BlockKind::Page(page) = &mut block.kind else {
                    continue;
                };
                if previous_pages.contains(&block.id) {
                    page.ink.retain(|ink| !ids.contains(&ink.id));
                }
                let Some(entries) = by_page.remove(&block.id) else {
                    continue;
                };
                let owner = layer.imports.get(&block.id).copied().unwrap_or(layer.id);
                let Some(Out::YMap(bucket)) = buckets.get(txn, &owner.to_string()) else {
                    continue;
                };
                let Some(Out::YMap(blocks)) = bucket.get(txn, "blocks") else {
                    continue;
                };
                let Some(Out::YMap(record)) = blocks.get(txn, &block.id.to_string()) else {
                    continue;
                };
                let batch = entries.len() > 1;
                for (id, entry) in entries {
                    let AttachedInk::Text(place) = &entry.placement else {
                        continue;
                    };
                    if !Self::anchor_resolves(txn, &record, &place.placement.pos) {
                        continue;
                    }
                    let Some(points) =
                        Self::posed_points(txn, entry, (place.displacement, place.scale))
                    else {
                        continue;
                    };
                    let [x, y] = place.fallback;
                    let [dx, dy] = place.displacement;
                    origins
                        .entry(id)
                        .or_insert([x - dx - block.rect[0], y - dy - block.rect[1]]);
                    let ink =
                        Ink::from_geometry(id, place.order, place.placement.clone(), points);
                    if batch {
                        page.ink.push(ink);
                    } else {
                        let at = page
                            .ink
                            .partition_point(|other| (other.order, other.id) < (ink.order, id));
                        page.ink.insert(at, ink);
                    }
                    projected.insert(id, block.id);
                }
                if batch {
                    page.ink.sort_unstable_by_key(|ink| (ink.order, ink.id));
                }
            }
        }
        for id in ids {
            if projected.contains_key(&id) {
                unprojected.remove(&id);
            } else {
                origins.remove(&id);
                if records.get(&id).is_some_and(|entry| !entry.suppressed) {
                    unprojected.insert(id);
                } else {
                    unprojected.remove(&id);
                }
            }
        }
    }

    pub fn fallback_ink(&self) -> Vec<FallbackInk> {
        if self.unprojected_ink.is_empty() {
            return Vec::new();
        }
        let txn = self.doc.transact();
        let mut rects = Default::default();
        self.unprojected_ink
            .iter()
            .filter_map(|&id| self.read_fallback_ink(&txn, id, &mut rects))
            .collect()
    }

    pub fn fallback_ink_layer(&self, page: BlockId, id: Id) -> Option<LayerId> {
        self.fallback_ink_layer_in(&self.doc.transact(), page, id, &mut Default::default())
    }

    pub(super) fn fallback_ink_layer_in(
        &self,
        txn: &impl ReadTxn,
        page: BlockId,
        id: Id,
        rects: &mut pdf::PdfRects,
    ) -> Option<LayerId> {
        let entry = self.registered_ink.get(&id)?;
        (entry.placement.frame() == page
            && self.unprojected_ink.contains(&id)
            && match entry.placement {
                AttachedInk::Text(_) => true,
                AttachedInk::Pdf(place) => self.pdf_ink_affine(txn, &place, rects).is_none(),
            })
        .then(|| self.fallback_layer(entry))?
    }

    fn pdf_ink_affine(
        &self,
        txn: &impl ReadTxn,
        place: &PdfInkPlacement,
        rects: &mut pdf::PdfRects,
    ) -> Option<([f32; 2], f32)> {
        let ([x, y, _, _], scale) =
            self.pdf_page_rect_in(txn, place.frame, place.page, rects)?;
        place.projected_affine([x, y], scale)
    }

    /// Resolved PDF annotations in world coordinates. Missing targets are exposed by fallback_ink.
    pub fn pdf_ink(&self) -> Vec<FallbackInk> {
        if self.unprojected_ink.is_empty() {
            return Vec::new();
        }
        let txn = self.doc.transact();
        let mut rects = Default::default();
        self.unprojected_ink
            .iter()
            .filter_map(|&id| self.read_pdf_ink(&txn, id, &mut rects))
            .collect()
    }

    pub(super) fn read_pdf_ink(
        &self,
        txn: &impl ReadTxn,
        id: Id,
        rects: &mut pdf::PdfRects,
    ) -> Option<FallbackInk> {
        let entry = self.registered_ink.get(&id)?;
        let AttachedInk::Pdf(place) = &entry.placement else {
            return None;
        };
        if entry.suppressed {
            return None;
        }
        let layer = self.find_block(place.frame)?.0;
        let affine = self.pdf_ink_affine(txn, place, rects)?;
        Self::world_ink(txn, entry, layer, affine)
    }

    pub fn pdf_ink_target(&self, frame: Id, id: Id) -> Option<Id> {
        let entry = self.registered_ink.get(&id)?;
        match entry.placement {
            AttachedInk::Pdf(place) if !entry.suppressed && place.frame == frame => {
                Some(place.page)
            }
            _ => None,
        }
    }

    fn fallback_layer(&self, entry: &RegisteredInk) -> Option<LayerId> {
        let previous = match entry.placement.previous() {
            PreviousInkLocation::Layer(layer) => Some(layer),
            PreviousInkLocation::Page(page) => self
                .find_block(page)
                .filter(|(_, block)| {
                    matches!(block.kind, BlockKind::Page(_) | BlockKind::Pdf { .. })
                })
                .map(|(layer, _)| layer),
        };
        previous
            .into_iter()
            .chain([entry.owner])
            .find(|id| self.layers.iter().any(|layer| layer.id == *id))
    }

    pub(super) fn read_fallback_ink(
        &self,
        txn: &impl ReadTxn,
        id: Id,
        rects: &mut pdf::PdfRects,
    ) -> Option<FallbackInk> {
        let entry = self.registered_ink.get(&id)?;
        let layer = self.fallback_ink_layer_in(txn, entry.placement.frame(), id, rects)?;
        Self::world_ink(txn, entry, layer, entry.placement.fallback())
    }

    fn world_ink(
        txn: &impl ReadTxn,
        entry: &RegisteredInk,
        layer: LayerId,
        affine: ([f32; 2], f32),
    ) -> Option<FallbackInk> {
        let points = Self::posed_points(txn, entry, affine)?;
        let bounds = points.bounds();
        let (points, wide) = match points {
            stroke::Geometry::Packed(points) => (points, Vec::new()),
            stroke::Geometry::Wide(points) => (Vec::new(), points),
        };
        Some(FallbackInk {
            id: entry.id,
            layer,
            page: entry.placement.frame(),
            points,
            wide,
            bounds,
        })
    }

    pub fn unresolved_ink(&self) -> Vec<UnresolvedInk> {
        let txn = self.doc.transact();
        let mut rects = Default::default();
        self.unprojected_ink
            .iter()
            .filter_map(|&id| {
                let entry = self.registered_ink.get(&id)?;
                if let AttachedInk::Pdf(place) = entry.placement
                    && self.pdf_ink_affine(&txn, &place, &mut rects).is_some()
                {
                    return None;
                }
                Some(UnresolvedInk {
                    id,
                    page: entry.placement.frame(),
                    owner: entry.owner,
                    authored_offset: entry.placement.fallback().0,
                })
            })
            .collect()
    }

    pub fn reassign_unresolved_ink(
        &mut self,
        id: Id,
        page: Id,
        node: usize,
        origin: [f32; 2],
    ) -> Option<ElementHandle> {
        if !self.unprojected_ink.contains(&id) || self.is_locked(&ElementHandle::Block(page)) {
            return None;
        }
        let entry = self.registered_ink.get(&id)?;
        let previous = entry.placement.frame();
        let txn = self.doc.transact();
        // Without a surviving layer the ink is invisible, so its own lock is checked directly.
        if matches!(entry.placement, AttachedInk::Pdf(place) if self.pdf_ink_affine(&txn, &place, &mut Default::default()).is_some())
            || entry.explicitly_locked(&txn)
            || self
                .fallback_layer(entry)
                .is_some_and(|layer| self.layer_locked(layer))
        {
            return None;
        }
        let frame = self.frame_rect(page)?;
        let (fallback, scale) = entry.placement.fallback();
        let (space_before, makes_space) = match &entry.placement {
            AttachedInk::Text(place) => {
                (place.placement.space_before, place.placement.makes_space)
            }
            AttachedInk::Pdf(_) => (0., false),
        };
        let displacement = [
            fallback[0] - frame[0] - origin[0],
            fallback[1] - frame[1] - origin[1],
        ];
        Self::posed_points(&txn, entry, (displacement, scale))?;
        let write = match self.frame_change(None, Some(page))? {
            Some(map) => Some(Self::mapped_override(&txn, entry, (fallback, scale), map)?),
            None => None,
        };
        let owner = entry.owner;
        drop(txn);
        let placement = self.prepare_page_ink(
            page,
            id,
            PreviousInkLocation::Page(previous),
            Placement {
                pos: self.page_anchor(page, node, true)?,
                space_before,
                makes_space,
                shared: None,
            },
            displacement,
            fallback,
            scale,
        )?;
        self.write_registered_placement(owner, id, page, placement, write)
    }

    /// The record in effect: the geometry override, else the cut piece, else the backing.
    fn home_record(txn: &impl ReadTxn, entry: &RegisteredInk) -> Option<Arc<[u8]>> {
        entry
            .properties(txn)
            .geometry
            .or_else(|| Self::backing_record(txn, entry))
    }

    fn backing_record(txn: &impl ReadTxn, entry: &RegisteredInk) -> Option<Arc<[u8]>> {
        if let Some(cut) = &entry.cut {
            return Some(strokes::record(&cut.points)?.1.into());
        }
        match &entry.backing {
            Backing::Page { home, .. } => match home.get(txn, "points")? {
                Out::Any(Any::Buffer(bytes)) => Some(bytes),
                _ => None,
            },
            Backing::Packed {
                array,
                slot,
                source,
            } => with_packed(txn, array, slot, *source, |_, body| Arc::from(body)),
        }
    }

    /// `home_record`, with the samples a resize override left behind.
    fn resampled_record(txn: &impl ReadTxn, entry: &RegisteredInk) -> Option<Arc<[u8]>> {
        let record = Self::home_record(txn, entry)?;
        let resampled = Self::backing_record(txn, entry)
            .and_then(|backing| stroke::resampled(&record, &backing));
        Some(resampled.map_or(record, Into::into))
    }

    /// The colour and width registers in effect, and the offset after `affine`.
    fn posed_registers(
        txn: &impl ReadTxn,
        entry: &RegisteredInk,
        offset: [f32; 2],
    ) -> ([f32; 2], Option<u8>, Option<f32>) {
        let props = entry.properties(txn);
        let color = props.color.or_else(|| match &entry.backing {
            Backing::Page { home, .. } => number(home.get(txn, "color"))
                .filter(|&v| (0. ..=127.).contains(&v))
                .map(|v| v as u8),
            _ => None,
        });
        let [x, y] = props.offset;
        ([offset[0] + x, offset[1] + y], color, props.width)
    }

    fn posed_points(
        txn: &impl ReadTxn,
        entry: &RegisteredInk,
        (offset, scale): ([f32; 2], f32),
    ) -> Option<stroke::Geometry> {
        let (offset, color, width) = Self::posed_registers(txn, entry, offset);
        stroke::Body::parse(&Self::home_record(txn, entry)?)?
            .display(width)?
            .placed(offset, scale, color)
    }

    /// Registered ink as a world record, for copying; `None` for inline page ink.
    pub(super) fn detached_ink(&self, txn: &impl ReadTxn, id: Id) -> Option<Vec<u8>> {
        let entry = self.registered_ink.get(&id)?;
        let (offset, scale) = self.registered_world_affine(txn, entry)?;
        let (offset, color, width) = Self::posed_registers(txn, entry, offset);
        let record = Self::resampled_record(txn, entry)?;
        Some(stroke::posed(&record, scale, offset, color, width)?.into_owned())
    }

    pub(super) fn registered_ink_home(
        &self,
        txn: &impl ReadTxn,
        page: Id,
        id: Id,
        rects: &mut pdf::PdfRects,
    ) -> Option<MapRef> {
        let entry = self.registered_ink.get(&id)?;
        if let Backing::Page { home, source, .. } = &entry.backing
            && *source == id
            && self.registered_ink_visible_with(txn, page, id, rects)
        {
            return Some(home.clone());
        }
        None
    }

    pub(super) fn registered_ink_visible(&self, page: Id, id: Id) -> bool {
        self.registered_ink_visible_in(&self.doc.transact(), page, id)
    }

    pub(super) fn registered_ink_visible_in(
        &self,
        txn: &impl ReadTxn,
        page: Id,
        id: Id,
    ) -> bool {
        self.registered_ink_visible_with(txn, page, id, &mut Default::default())
    }

    fn registered_ink_visible_with(
        &self,
        txn: &impl ReadTxn,
        page: Id,
        id: Id,
        rects: &mut pdf::PdfRects,
    ) -> bool {
        let Some(entry) = self.registered_ink.get(&id) else {
            return false;
        };
        !entry.suppressed
            && entry.placement.frame() == page
            && (self.ink(page, id).is_some()
                || self.fallback_ink_layer_in(txn, page, id, rects).is_some()
                || matches!(entry.placement, AttachedInk::Pdf(place) if self.pdf_ink_affine(txn, &place, rects).is_some()))
    }

    pub(super) fn registered_stroke_lock(
        &self,
        txn: &impl ReadTxn,
        page: Id,
        id: Id,
        rects: &mut pdf::PdfRects,
    ) -> bool {
        self.registered_ink_visible_with(txn, page, id, rects)
            && self
                .registered_ink
                .get(&id)
                .is_some_and(|entry| entry.explicitly_locked(txn))
    }

    pub(super) fn set_registered_stroke_lock(
        &mut self,
        page: Id,
        id: Id,
        locked: bool,
    ) -> bool {
        if !self.registered_ink_visible(page, id) {
            return false;
        }
        let entry = &self.registered_ink[&id];
        let key = format!("locked:{id}");
        let mut txn = self.doc.transact_mut_with(LOCAL);
        if let Some(cut) = &entry.cut {
            for alias in &cut.aliases {
                entry.bucket.remove(&mut txn, &format!("locked:{alias}"));
            }
        }
        if let Backing::Page { home, source, .. } = &entry.backing
            && *source == id
        {
            home.remove(&mut txn, "locked");
        }
        if locked {
            entry.bucket.insert(&mut txn, key, true);
        } else {
            entry.bucket.remove(&mut txn, &key);
        }
        true
    }

    /// Resizes anchored ink between two rects of its current coordinate space.
    pub(super) fn resize_registered_ink(
        &mut self,
        page: Id,
        id: Id,
        from: [f32; 4],
        to: [f32; 4],
    ) -> bool {
        let txn = self.doc.transact();
        if !self.registered_ink_visible_in(&txn, page, id) {
            return false;
        }
        let entry = &self.registered_ink[&id];
        let ([x, y], scale) = match &entry.placement {
            AttachedInk::Text(place) if self.projected_ink.contains_key(&id) => {
                (place.displacement, place.scale)
            }
            AttachedInk::Text(_) => return false,
            AttachedInk::Pdf(place) => self
                .pdf_ink_affine(&txn, place, &mut Default::default())
                .unwrap_or_else(|| entry.placement.fallback()),
        };
        let [dx, dy] = entry.properties(&txn).offset;
        let local = |[a, b, w, h]: [f32; 4]| {
            [
                (a - x - dx) / scale,
                (b - y - dy) / scale,
                w / scale,
                h / scale,
            ]
        };
        let Some(body) = Self::home_record(&txn, entry)
            .and_then(|bytes| strokes::resized_record(&bytes, local(from), local(to)))
        else {
            return true;
        };
        drop(txn);
        let mut txn = self.doc.transact_mut_with(CUT);
        let key = entry
            .cut
            .as_ref()
            .map_or_else(|| id.to_string(), |piece| piece.piece.key(id));
        strokes::Properties::read(&txn, &entry.bucket).write_geometry(&mut txn, key, &body);
        drop(txn);
        self.project_pending();
        true
    }

    /// Rendered nib width; `None` for bare geometry and ink that isn't shown.
    pub(super) fn registered_thickness(&self, page: Id, id: Id) -> Option<f32> {
        let entry = self.registered_ink.get(&id)?;
        if entry.placement.frame() != page {
            return None;
        }
        let txn = self.doc.transact();
        let (_, scale) = self.registered_world_affine(&txn, entry)?;
        let style = stroke::Body::parse(&Self::home_record(&txn, entry)?)?.style?;
        Some(entry.properties(&txn).width.unwrap_or(style.width) * style.scale * scale)
    }

    pub(super) fn thicken_registered_ink(&mut self, targets: &[(Id, Id)], thickness: f32) {
        let txn = self.doc.transact();
        let writes: Vec<_> = targets
            .iter()
            .filter_map(|&(page, id)| {
                let entry = self.registered_ink.get(&id)?;
                let current = self.registered_thickness(page, id)?;
                let width = entry.properties(&txn).width;
                let style = stroke::Body::parse(&Self::home_record(&txn, entry)?)?.style?;
                let width = width.unwrap_or(style.width) * (thickness / current);
                (width > 0.).then_some((id, width.min(stroke::MAX_WIDTH)))
            })
            .collect();
        drop(txn);
        if writes.is_empty() {
            return;
        }
        let mut txn = self.doc.transact_mut_with(CUT);
        for (id, width) in writes {
            let entry = &self.registered_ink[&id];
            strokes::Properties::read(&txn, &entry.bucket).write_width(&mut txn, id, width);
        }
        drop(txn);
        self.project_pending();
    }

    pub(super) fn recolor_registered_ink(&mut self, page: Id, id: Id, color: u8) -> bool {
        if !self.registered_ink_visible(page, id) {
            return false;
        }
        let palette = self.color_entry(color);
        let entry = &self.registered_ink[&id];
        let mut txn = self.doc.transact_mut_with(CUT);
        if let Some(palette) = &palette {
            palette.write(&mut txn);
        }
        strokes::Properties::read(&txn, &entry.bucket).write_color(&mut txn, id, color);
        drop(txn);
        self.project_pending();
        true
    }

    /// Cuts an anchored stroke in its backing coordinate space.
    /// Returns false for legacy page-local records handled by the caller.
    pub fn cut_registered_ink(
        &mut self,
        page: BlockId,
        id: Id,
        circles: &[([f32; 2], f32)],
    ) -> bool {
        self.cut_registered_inks(&[(page, id)], circles).is_empty()
    }

    /// `cut_registered_ink` for many strokes, in one transaction and one projection.
    /// Returns the legacy page-local records among them, which the caller cuts.
    pub fn cut_registered_inks(
        &mut self,
        inks: &[(BlockId, Id)],
        circles: &[([f32; 2], f32)],
    ) -> Vec<(BlockId, Id)> {
        let txn = self.doc.transact();
        let mut rects = Default::default();
        let (mut targets, mut legacy) = (Vec::new(), Vec::new());
        for &(page, id) in inks {
            let Some(entry) = self
                .registered_ink
                .get(&id)
                .filter(|entry| entry.placement.frame() == page && !entry.suppressed)
            else {
                legacy.push((page, id));
                continue;
            };
            if self.is_locked_with(&txn, &ElementHandle::Ink { page, id }, &mut rects) {
                continue;
            }
            if let Some(affine) = self.registered_world_affine(&txn, entry) {
                targets.push((entry, affine));
            }
        }
        drop(txn);
        if targets.is_empty() {
            return legacy;
        }
        let mut txn = self.doc.transact_mut_with(CUT);
        let mut changed = false;
        for (entry, ([x, y], scale)) in targets {
            let id = entry.id;
            let Some(Out::YMap(cuts)) = entry.bucket.get(&txn, strokes::CUTS) else {
                continue;
            };
            let edit = entry.properties(&txn);
            let [dx, dy] = edit.offset;
            let local: Vec<_> = circles
                .iter()
                .filter_map(|&([cx, cy], radius)| {
                    let center = [(cx - x - dx) / scale, (cy - y - dy) / scale];
                    let radius = radius / scale;
                    (center.into_iter().all(f32::is_finite)
                        && radius.is_finite()
                        && radius >= 0.)
                        .then_some((center, radius))
                })
                .collect();
            let owned;
            let piece = if let Some(cut) = &entry.cut
                && edit.geometry.is_none()
            {
                &cut.piece
            } else {
                let Some(bytes) = Self::home_record(&txn, entry) else {
                    continue;
                };
                let Some(body) = stroke::Body::parse(&bytes) else {
                    continue;
                };
                let Some(line) = body.line() else {
                    continue;
                };
                owned = strokes::Piece::from_points(id, line, body.style);
                &owned
            };
            if let Some(children) = piece.erase(&mut txn, &cuts, id, &edit, &local) {
                self.share_gap(&mut txn, entry, &children);
                changed = true;
            }
        }
        drop(txn);
        if changed {
            self.project_pending();
        }
        legacy
    }

    /// Anchored ink's centreline in world coordinates, dash gaps filled; `None` for legacy page-local records.
    pub fn solid_ink(&self, page: BlockId, id: Id) -> Option<stroke::Geometry> {
        let entry = self
            .registered_ink
            .get(&id)
            .filter(|entry| entry.placement.frame() == page && !entry.suppressed)?;
        let txn = self.doc.transact();
        let (offset, scale) = self.registered_world_affine(&txn, entry)?;
        let (offset, color, width) = Self::posed_registers(&txn, entry, offset);
        stroke::Body::parse(&Self::home_record(&txn, entry)?)?
            .solid(width)?
            .placed(offset, scale, color)
    }

    pub(super) fn dead_page_ink(&self, txn: &mut TransactionMut, id: Id) {
        self.dead_page_inks(txn, &[id]);
    }

    fn dead_page_inks(&self, txn: &mut TransactionMut, ids: &[Id]) {
        let mut packed: Vec<(&ArrayRef, HashMap<yrs::ID, Id>)> = Vec::new();
        for &id in ids {
            let Some(entry) = self.registered_ink.get(&id) else {
                continue;
            };
            // Membership is independent of the register. A delayed placement
            // cannot display a deleted record.
            if let Some(cut) = &entry.cut {
                if let Some(Out::YMap(cuts)) = entry.bucket.get(txn, strokes::CUTS) {
                    cut.piece.delete(txn, &cuts);
                }
                // The placement can still be the surviving descendants' ancestor.
                continue;
            }
            match &entry.backing {
                Backing::Page { members, .. } => {
                    members.remove(txn, &id.to_string());
                }
                Backing::Packed {
                    array,
                    slot,
                    source,
                } => {
                    if let Some(item) = slot.item_id(txn) {
                        match packed.iter_mut().find(|(other, _)| *other == array) {
                            Some((_, items)) => {
                                items.insert(item, *source);
                            }
                            None => packed.push((array, HashMap::from([(item, *source)]))),
                        }
                    }
                }
            }
            strokes::Properties::read(txn, &entry.bucket).remove(txn, id);
            self.remove_ink_route(txn, entry.owner, id);
        }
        for (array, mut items) in packed {
            let mut runs: Vec<std::ops::Range<u32>> = Vec::new();
            array.for_each_binary(txn, |at, item, bytes| {
                if items.remove(&item).is_some_and(|id| {
                    strokes::record(bytes).is_some_and(|(found, _)| found == id)
                }) {
                    match runs.last_mut() {
                        Some(run) if run.end == at => run.end += 1,
                        _ => runs.push(at..at + 1),
                    }
                }
                !items.is_empty()
            });
            for run in runs.into_iter().rev() {
                array.remove_range(txn, run.start, run.end - run.start);
            }
        }
    }

    pub(super) fn delete_observed_page_ink(&self, txn: &mut TransactionMut, page: Id) {
        let Some((_, block)) = self.find_block(page) else {
            return;
        };
        match &block.kind {
            BlockKind::Page(page) => {
                let ids: Vec<_> = page.ink.iter().map(|ink| ink.id).collect();
                self.dead_page_inks(txn, &ids);
            }
            BlockKind::Pdf { .. } => {
                let ids = self.resolved_pdf_ink_ids(txn, page);
                self.dead_page_inks(txn, &ids);
            }
            _ => {}
        }
    }

    pub(super) fn resolved_pdf_ink_ids(&self, txn: &impl ReadTxn, frame: BlockId) -> Vec<Id> {
        let mut rects = Default::default();
        self.unprojected_ink.iter().copied().filter(|id| {
            matches!(self.registered_ink[id].placement,
                AttachedInk::Pdf(place) if place.frame == frame && self.pdf_ink_affine(txn, &place, &mut rects).is_some())
        }).collect()
    }

    pub(super) fn retains_page_ink(&self, owner: Id, deleting: &HashSet<Id>) -> bool {
        let txn = self.doc.transact();
        let mut rects = Default::default();
        self.registered_ink.values().any(|entry| {
            entry.owner == owner && (!deleting.contains(&entry.placement.frame()) ||
                matches!(entry.placement, AttachedInk::Pdf(place) if self.pdf_ink_affine(&txn, &place, &mut rects).is_none()))
        })
    }

    pub(super) fn reanchor_registered(
        &mut self,
        id: Id,
        previous: Id,
        page: Id,
        at: [f32; 2],
        place: Placement,
    ) -> Option<ElementHandle> {
        let record = self.registered_ink.get(&id)?;
        let (fallback, scale) = self.registered_world_affine(&self.doc.transact(), record)?;
        let displacement = [fallback[0] - at[0], fallback[1] - at[1]];
        Self::posed_points(&self.doc.transact(), record, (displacement, scale))?;
        let from = Some(previous).filter(|&p| self.fallback_ink_layer(p, id).is_none());
        let write = self.moved_between(id, from, Some(page))?;
        let record = self.registered_ink.get(&id)?;
        let placement = self.prepare_page_ink(
            page,
            id,
            PreviousInkLocation::Page(previous),
            place,
            displacement,
            fallback,
            scale,
        )?;
        self.write_registered_placement(record.owner, id, page, placement, write)
    }

    pub(super) fn release_registered(&mut self, page: Id, id: Id) -> Option<ElementHandle> {
        let entry = self.registered_ink.get(&id)?;
        let layer = self
            .fallback_ink_layer(page, id)
            .or_else(|| self.find_block(page).map(|(layer, _)| layer))?;
        let (offset, scale) = self.registered_world_affine(&self.doc.transact(), entry)?;
        if !offset.into_iter().all(f32::is_finite) {
            return None;
        }
        let owner = entry.owner;
        let from = Some(page).filter(|_| self.fallback_ink_layer(page, id).is_none());
        let write = self.moved_between(id, from, None)?;
        let route = destinations::Route {
            owner,
            previous: layer,
            target: layer,
            ink: true,
            page_home: !entry.packed(),
            conversion: offset.map(f32::to_bits),
            scale: scale.to_bits(),
        };
        let bucket = self.bucket_map(layer)?;
        let mut txn = self.doc.transact_mut_with(CUT);
        let register = self.ink_placement(&txn, owner)?;
        let array = stroke_array(&txn, &bucket)?;
        let Some(Out::YMap(active)) = bucket.get(&txn, placement::ACTIVE) else {
            return None;
        };
        self.forget_routes_markers(&mut txn, &HashSet::from([id]));
        let at = array.len(&txn);
        Marker::write(&mut txn, &array, &active, at, id);
        route.write(&mut txn, &register, id);
        if let Some(write) = write {
            write_override(&mut txn, write);
        }
        drop(txn);
        self.project_pending();
        Some(ElementHandle::Stroke {
            layer,
            index: self
                .layers
                .iter()
                .find(|l| l.id == layer)?
                .stroke_index(id)?,
        })
    }

    /// The frame transform anchored ink is drawn through; none once it shows at its fallback.
    pub fn ink_affine(&self, page: BlockId, id: Id) -> Option<Affine> {
        self.frame_affine(page)
            .filter(|_| self.fallback_ink_layer(page, id).is_none())
    }

    /// Layout space of `from` into that of `to`, where `None` is the world. The inner `None`
    /// means nothing moves.
    pub(super) fn frame_change(
        &self,
        from: Option<BlockId>,
        to: Option<BlockId>,
    ) -> Option<Option<Affine>> {
        if from == to {
            return Some(None);
        }
        let out = from.and_then(|frame| self.frame_affine(frame));
        let into = match to.and_then(|frame| self.frame_affine(frame)) {
            Some(affine) => Some(affine.inverse()?),
            None => None,
        };
        Some(match (out, into) {
            (Some(out), Some(into)) => Some(out.then(into)),
            (out, into) => out.or(into),
        })
    }

    /// The geometry override that applies `map`, given in the space the ink is shown in.
    fn mapped_override(
        txn: &impl ReadTxn,
        entry: &RegisteredInk,
        ([x, y], scale): ([f32; 2], f32),
        map: Affine,
    ) -> Option<GeometryWrite> {
        let [dx, dy] = entry.properties(txn).offset;
        let body = map
            .seen_from([x + dx, y + dy], scale)
            .override_record(&Self::home_record(txn, entry)?)?;
        let key = entry
            .cut
            .as_ref()
            .map_or_else(|| entry.id.to_string(), |cut| cut.piece.key(entry.id));
        Some((entry.bucket.clone(), key, body))
    }

    /// `frame_change` for registered ink: the override to write, if any.
    fn moved_between(
        &self,
        id: Id,
        from: Option<BlockId>,
        to: Option<BlockId>,
    ) -> Option<Option<GeometryWrite>> {
        let Some(map) = self.frame_change(from, to)? else {
            return Some(None);
        };
        let entry = self.registered_ink.get(&id)?;
        let txn = self.doc.transact();
        let affine = self.registered_world_affine(&txn, entry)?;
        Self::mapped_override(&txn, entry, affine, map).map(Some)
    }

    /// Rotates, scales or mirrors anchored ink by a world map, in one transaction.
    pub fn transform_ink(&mut self, targets: &[(BlockId, Id)], affine: Affine) -> u32 {
        if affine.inverse().is_none() {
            return 0;
        }
        let txn = self.doc.transact();
        let mut rects = Default::default();
        let (mut writes, mut inline) = (Vec::new(), Vec::new());
        for &(page, id) in targets {
            let element = ElementHandle::Ink { page, id };
            if self.is_locked_with(&txn, &element, &mut rects) {
                continue;
            }
            let local = match self.frame_affine(page) {
                Some(frame) => match frame.inverse() {
                    Some(inverse) => frame.then(affine).then(inverse),
                    None => continue,
                },
                None => affine,
            };
            match self.registered_ink.get(&id) {
                Some(entry) if self.registered_ink_visible_with(&txn, page, id, &mut rects) => {
                    if self
                        .fallback_ink_layer_in(&txn, page, id, &mut rects)
                        .is_none()
                    {
                        let at = self.world_affine_with(&txn, entry, &mut rects);
                        writes.extend(
                            at.and_then(|at| Self::mapped_override(&txn, entry, at, local)),
                        );
                    }
                }
                _ => inline.push((page, id, local)),
            }
        }
        drop(txn);
        let mut count = writes.len() as u32;
        if !writes.is_empty() {
            let mut txn = self.doc.transact_mut_with(CUT);
            for write in writes {
                write_override(&mut txn, write);
            }
            drop(txn);
            self.project_pending();
        }
        for (page, id, local) in inline {
            let Some(([x, y], ink)) = self.ink_origin(page, id) else {
                continue;
            };
            let [ox, oy] = [x, y];
            let body = ink.geometry().bytes().into_owned();
            let Some(line) = local
                .seen_from([ox, oy], 1.)
                .override_record(&body)
                .and_then(|body: Vec<u8>| stroke::Body::parse(&body)?.line())
            else {
                continue;
            };
            self.set_ink_geometry(page, id, line);
            count += 1;
        }
        count
    }

    /// The linear part of what is drawn: the record's map and the frame it hangs in.
    pub(super) fn registered_map(&self, page: BlockId, id: Id) -> Option<[f32; 4]> {
        let entry = self.registered_ink.get(&id)?;
        let txn = self.doc.transact();
        Some(
            stroke::Body::parse(&Self::home_record(&txn, entry)?)?
                .style?
                .linear(),
        )
        .filter(|_| entry.placement.frame() == page)
    }

    /// Before `page` leaves a transformed PDF, moves its ink's fallback to where it shows.
    pub(super) fn bake_pdf_fallbacks(&self, frame: BlockId, page: Id) -> Vec<BakedInk> {
        let Some(affine) = self.frame_affine(frame) else {
            return Vec::new();
        };
        let txn = self.doc.transact();
        let mut rects = Default::default();
        let mut out = Vec::new();
        for &id in &self.unprojected_ink {
            let Some(entry) = self.registered_ink.get(&id) else {
                continue;
            };
            let AttachedInk::Pdf(mut place) = entry.placement else {
                continue;
            };
            if entry.suppressed || place.frame != frame || place.page != page {
                continue;
            }
            let Some(([x, y], scale)) = self.pdf_ink_affine(&txn, &place, &mut rects) else {
                continue;
            };
            let [dx, dy] = entry.properties(&txn).offset;
            let shown = affine.apply([x + dx, y + dy]);
            place.fallback = [shown[0] - dx, shown[1] - dy];
            place.fallback_scale = scale;
            let turn = affine.turning();
            let write = (!turn.is_identity_linear())
                .then(|| {
                    // About the ink's own zero, the translation being in the fallback.
                    Self::mapped_override(&txn, entry, ([-dx, -dy], 1.), turn)
                })
                .flatten();
            if let Some(bytes) = place.encode() {
                out.push((entry.owner, id, Any::Buffer(bytes.into()), write));
            }
        }
        out
    }

    pub(super) fn write_baked(&self, txn: &mut TransactionMut, baked: Vec<BakedInk>) {
        for (owner, id, placement, write) in baked {
            if let Some(register) = self.ink_placement(txn, owner) {
                register.insert(txn, id.to_string(), placement);
            }
            if let Some(write) = write {
                write_override(txn, write);
            }
        }
    }

    fn registered_world_affine(
        &self,
        txn: &impl ReadTxn,
        entry: &RegisteredInk,
    ) -> Option<([f32; 2], f32)> {
        self.world_affine_with(txn, entry, &mut Default::default())
    }

    fn world_affine_with(
        &self,
        txn: &impl ReadTxn,
        entry: &RegisteredInk,
        rects: &mut pdf::PdfRects,
    ) -> Option<([f32; 2], f32)> {
        if !self.registered_ink_visible_with(txn, entry.placement.frame(), entry.id, rects) {
            return None;
        }
        match &entry.placement {
            AttachedInk::Pdf(place) => Some(
                self.pdf_ink_affine(txn, place, rects)
                    .unwrap_or_else(|| entry.placement.fallback()),
            ),
            AttachedInk::Text(place) => {
                Some(self.ink_origin(place.page, entry.id).map_or_else(
                    || entry.placement.fallback(),
                    |([x, y], _)| {
                        (
                            [x + place.displacement[0], y + place.displacement[1]],
                            place.scale,
                        )
                    },
                ))
            }
        }
    }

    fn prepare_pdf_ink(
        &self,
        frame: BlockId,
        page: Id,
        previous: PreviousInkLocation,
        (offset, scale): ([f32; 2], f32),
    ) -> Option<Any> {
        let ([x, y, _, _], page_scale) = self.pdf_page_rect(frame, page)?;
        let place = PdfInkPlacement {
            frame,
            page,
            previous,
            displacement: [(offset[0] - x) / page_scale, (offset[1] - y) / page_scale],
            reference_scale: page_scale / scale,
            fallback: offset,
            fallback_scale: scale,
        };
        Some(Any::Buffer(place.encode()?.into()))
    }

    /// Author ink on the PDF without storing a second copy of its geometry.
    pub fn anchor_ink_to_pdf(
        &mut self,
        element: &ElementHandle,
        frame: BlockId,
        page: Id,
    ) -> Option<ElementHandle> {
        if self.is_locked(element) || self.is_locked(&ElementHandle::Block(frame)) {
            return None;
        }
        let (id, owner, previous, affine, write) = match *element {
            ElementHandle::Stroke { layer, index } => {
                let id = self.stroke_id(layer, index)?;
                let bases = &self.layers.iter().find(|l| l.id == layer)?.bases;
                self.display_stroke(layer, index)?;
                let offset = bases
                    .conversions
                    .get(&id)
                    .map_or([0.; 2], |(offset, _)| *offset);
                let scale = bases.display_scale(id);
                let write = match self.frame_change(None, Some(frame))? {
                    Some(map) => Some(self.stroke_override(layer, index, map)?),
                    None => None,
                };
                (
                    id,
                    self.owner(layer, id),
                    PreviousInkLocation::Layer(layer),
                    (offset, scale),
                    write,
                )
            }
            ElementHandle::Ink { page, id } => {
                let entry = self.registered_ink.get(&id)?;
                if entry.placement.frame() != page {
                    return None;
                }
                let affine = self.registered_world_affine(&self.doc.transact(), entry)?;
                let from = Some(page).filter(|_| self.fallback_ink_layer(page, id).is_none());
                let write = self.moved_between(id, from, Some(frame))?;
                let previous = PreviousInkLocation::Page(page);
                (id, entry.owner, previous, affine, write)
            }
            ElementHandle::Block(_) => return None,
        };
        let placement = self.prepare_pdf_ink(frame, page, previous, affine)?;
        let mut txn = self.doc.transact_mut_with(CUT);
        let register = self.ink_placement(&txn, owner)?;
        self.forget_routes_markers(&mut txn, &HashSet::from([id]));
        register.insert(&mut txn, id.to_string(), placement);
        if let Some(write) = write {
            write_override(&mut txn, write);
        }
        drop(txn);
        self.project_pending();
        Some(ElementHandle::Ink { page: frame, id })
    }

    /// Commit a newly drawn stroke directly to an original or blank PDF page.
    pub fn add_pdf_ink(
        &mut self,
        frame: BlockId,
        page: Id,
        layer: LayerId,
        world: &impl stroke::Record,
    ) -> Option<ElementHandle> {
        let body = world.record();
        if self.layer_locked(layer)
            || self.is_locked(&ElementHandle::Block(frame))
            || !stroke::valid_geometry(&body)
        {
            return None;
        }
        let id = Id::new();
        let placement = self.prepare_pdf_ink(
            frame,
            page,
            PreviousInkLocation::Layer(layer),
            ([0.; 2], 1.),
        )?;
        let color = stroke::first_color(&body).and_then(|color| self.color_entry(color));
        let mut txn = self.doc.transact_mut_with(CUT);
        if let Some(color) = &color {
            color.write(&mut txn);
        }
        self.write_page_ink(&mut txn, layer, frame, id, &body, placement)?;
        drop(txn);
        self.project_pending();
        Some(ElementHandle::Ink { page: frame, id })
    }

    pub(super) fn write_registered_placement(
        &mut self,
        owner: Id,
        id: Id,
        page: Id,
        placement: Any,
        write: Option<GeometryWrite>,
    ) -> Option<ElementHandle> {
        let mut txn = self.doc.transact_mut_with(CUT);
        let map = self.ink_placement(&txn, owner)?;
        map.insert(&mut txn, id.to_string(), placement);
        if let Some(write) = write {
            write_override(&mut txn, write);
        }
        drop(txn);
        self.project_pending();
        Some(ElementHandle::Ink { page, id })
    }
}
