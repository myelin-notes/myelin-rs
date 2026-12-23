//! Sparse references in the geometry sequence. Raw yrs offsets include markers,
//! source slots omit them, and visible indices also expand cuts.
use super::*;
use std::{collections::BTreeMap, ops::Range};

pub(super) const ACTIVE: &str = "placements";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaintRun {
    Strokes(Range<u32>),
    Block(BlockId),
    /// Ink attached to a page or PDF frame, in paint order.
    Ink(BlockId, Arc<[Id]>),
}

/// Attached ink this layer shows. Listed in the order it takes among its frame's other ink.
#[derive(Clone, PartialEq)]
pub(super) struct Attached {
    pub id: Id,
    pub frame: BlockId,
    pub aliases: Vec<Id>,
    /// The record's owner, source slot and piece start.
    pub key: (Id, u32, u64),
    /// Whether that slot is in this layer's own array.
    pub in_slot: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Marker {
    pub(crate) at: u32,
    pub(crate) id: Id,
    pub(crate) token: Id,
}

impl Marker {
    pub(crate) fn read(at: u32, value: &Out) -> Option<Self> {
        let Out::Any(Any::Buffer(b)) = value else {
            return None;
        };
        Self::decode(at, b)
    }

    pub(crate) fn decode(at: u32, b: &[u8]) -> Option<Self> {
        if b.len() != 33 || b[0] != 1 {
            return None;
        }
        Some(Self {
            at,
            id: Id::from_bytes(b[1..17].try_into().ok()?)?,
            token: Id::from_bytes(b[17..].try_into().ok()?)?,
        })
    }

    pub(super) fn write(
        txn: &mut TransactionMut,
        array: &ArrayRef,
        active: &MapRef,
        at: u32,
        id: Id,
    ) -> Self {
        let (marker, value) = Self::prepare(txn, active, at, id);
        array.insert(txn, at, value);
        marker
    }

    fn prepare(txn: &mut TransactionMut, active: &MapRef, at: u32, id: Id) -> (Self, Any) {
        let (marker, value) = Self::new(at, id);
        active.insert(txn, id.to_string(), marker.token_bytes());
        (marker, value)
    }

    pub(crate) fn token_bytes(&self) -> Any {
        Any::Buffer(Arc::from(self.token.as_bytes().as_slice()))
    }

    pub(crate) fn new(at: u32, id: Id) -> (Self, Any) {
        let token = Id::new();
        let mut bytes = Vec::with_capacity(33);
        bytes.push(1);
        bytes.extend(id.as_bytes());
        bytes.extend(token.as_bytes());

        (Self { at, id, token }, Any::Buffer(bytes.into()))
    }
}

pub(crate) const TOKEN: &str = "placement";

/// Records in order: each one's token picks its marker, and records without one follow in UUID order.
pub(crate) fn ordered(
    txn: &impl ReadTxn,
    order: &ArrayRef,
    records: &MapRef,
) -> Vec<(Id, Option<u32>, MapRef)> {
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    for (at, value) in order.iter(txn).enumerate() {
        let Some(marker) = Marker::read(at as u32, &value) else {
            continue;
        };
        let Some(Out::YMap(record)) = records.get(txn, &marker.id.to_string()) else {
            continue;
        };
        if record.get(txn, TOKEN) == Some(Out::Any(marker.token_bytes()))
            && seen.insert(marker.id)
        {
            ordered.push((marker.id, Some(marker.at), record));
        }
    }
    let placed = ordered.len();
    if placed < records.len(txn) as usize {
        for (key, value) in records.iter(txn) {
            if let (Ok(id), Out::YMap(record)) = (key.parse::<Id>(), value)
                && !seen.contains(&id)
            {
                ordered.push((id, None, record));
            }
        }
        ordered[placed..].sort_unstable_by_key(|(id, _, _)| *id);
    }
    ordered
}

/// The array index of one record's effective marker.
pub(crate) fn marker_at(
    txn: &impl ReadTxn,
    order: &ArrayRef,
    records: &MapRef,
    id: Id,
) -> Option<u32> {
    let Some(Out::YMap(record)) = records.get(txn, &id.to_string()) else {
        return None;
    };
    let Some(Out::Any(Any::Buffer(token))) = record.get(txn, TOKEN) else {
        return None;
    };
    order
        .iter(txn)
        .position(|value| {
            matches!(&value, Out::Any(Any::Buffer(b))
            if b.len() == 33 && b[0] == 1 && b[1..17] == *id.as_bytes() && b[17..] == *token)
        })
        .map(|at| at as u32)
}

/// Removes every observed marker of these records.
pub(crate) fn remove_markers(txn: &mut TransactionMut, order: &ArrayRef, ids: &[Id]) {
    let ids: HashSet<_> = ids.iter().collect();
    let mut runs: Vec<Range<u32>> = Vec::new();
    for (at, value) in (0..).zip(order.iter(txn)) {
        if Marker::read(at, &value).is_some_and(|marker| ids.contains(&marker.id)) {
            match runs.last_mut() {
                Some(run) if run.end == at => run.end += 1,
                _ => runs.push(at..at + 1),
            }
        }
    }
    for run in runs.into_iter().rev() {
        order.remove_range(txn, run.start, run.end - run.start);
    }
}

#[derive(Default)]
pub(super) struct Placements {
    pub(super) markers: Vec<Marker>,
    pub(super) active: HashMap<Id, Id>,
    pub(super) order: std::sync::OnceLock<Vec<PaintRun>>,
}

impl Placements {
    pub(super) fn refresh(
        &mut self,
        txn: &impl ReadTxn,
        map: &MapRef,
        keys: Option<&HashSet<Id>>,
    ) {
        self.order.take();
        let Some(Out::YMap(active)) = map.get(txn, ACTIVE) else {
            self.active.clear();
            return;
        };
        let mut read = |id: Id| {
            let value = active.get(txn, &id.to_string()).and_then(|v| match v {
                Out::Any(Any::Buffer(b)) => Id::from_bytes(b.as_ref().try_into().ok()?),
                _ => None,
            });
            if let Some(token) = value {
                self.active.insert(id, token);
            } else {
                self.active.remove(&id);
            }
        };
        if let Some(ids) = keys {
            for &id in ids {
                read(id);
            }
        } else {
            for m in &self.markers {
                read(m.id);
            }
        }
    }

    pub(super) fn append(&mut self, txn: &mut TransactionMut, map: &MapRef, id: Id) {
        self.order.take();
        let Some(array) = stroke_array(txn, map) else {
            return;
        };
        let active = match map.get(txn, ACTIVE) {
            Some(Out::YMap(m)) => m,
            None => map.insert(txn, ACTIVE, MapPrelim::default()),
            _ => return,
        };
        let marker = Marker::write(txn, &array, &active, array.len(txn), id);
        self.active.insert(id, marker.token);
        self.markers.push(marker);
    }

    // Remove observed references together with their targets. A concurrent
    // placement can still arrive later, but cannot make a deleted target live.
    pub(super) fn forget(
        &mut self,
        txn: &mut TransactionMut,
        map: &MapRef,
        ids: impl Iterator<Item = Id>,
    ) {
        if self.markers.is_empty() {
            return;
        }
        let ids: HashSet<_> = ids.filter(|id| self.active.contains_key(id)).collect();
        if ids.is_empty() {
            return;
        }
        let Some(array) = stroke_array(txn, map) else {
            return;
        };
        let Some(Out::YMap(active)) = map.get(txn, ACTIVE) else {
            return;
        };
        self.order.take();
        for id in &ids {
            active.remove(txn, &id.to_string());
            self.active.remove(id);
        }
        let mut removed = 0;
        self.markers.retain_mut(|m| {
            m.at -= removed;
            if ids.contains(&m.id) {
                array.remove(txn, m.at);
                removed += 1;
                false
            } else {
                true
            }
        });
    }

    pub(super) fn raw(&self, source: u32) -> u32 {
        let mut lo = 0;
        let mut hi = self.markers.len();
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.markers[mid].at - mid as u32 <= source {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        source + lo as u32
    }

    fn remove(&mut self, at: u32, n: u32) -> u32 {
        let start = self.markers.partition_point(|m| m.at < at);
        let end = self.markers.partition_point(|m| m.at < at + n);
        self.markers.drain(start..end);
        for m in &mut self.markers[start..] {
            m.at -= n;
        }
        n - (end - start) as u32
    }

    pub(super) fn remove_sources(
        &mut self,
        txn: &mut TransactionMut,
        array: &ArrayRef,
        run: Range<u32>,
    ) {
        self.order.take();
        if self.markers.is_empty() {
            array.remove_range(txn, run.start, run.end - run.start);
            return;
        }
        let mut end = run.end;
        while end > run.start {
            let last = self.raw(end - 1);
            let i = self.markers.partition_point(|m| m.at < last);
            let first = if i == 0 {
                0
            } else {
                self.markers[i - 1].at + 1
            };
            let n = (end - run.start).min(last + 1 - first);
            array.remove_range(txn, last + 1 - n, n);
            self.remove(last + 1 - n, n);
            end -= n;
        }
    }

    // Translate raw sequence events before the geometry cache sees them.
    pub(super) fn filter(&mut self, ops: &mut Vec<Change>, dirty: &mut HashSet<Id>) -> bool {
        self.order.take();
        let mut geometry = Vec::new();
        // Cursors refer to different versions of the sequence. Walk the
        // original marker positions once instead of shifting the suffix for
        // each individual splice. Preserve the tail-append fast path.
        let mut old_at = 0;
        let mut at = 0;
        let mut changed = false;
        let prefix = match ops.first() {
            Some(Change::Retain(n)) => *n,
            _ => 0,
        };
        let split = self.markers.partition_point(|m| m.at < prefix);
        let mut remaining = self.markers.split_off(split).into_iter().peekable();
        let mut first = true;
        for op in std::mem::take(ops) {
            match op {
                Change::Retain(n) | Change::Removed(n) => {
                    let keep = matches!(op, Change::Retain(_));
                    let mut count = n - if first { split as u32 } else { 0 };
                    while let Some(mut m) = remaining.next_if(|m| m.at < old_at + n) {
                        count -= 1;
                        if keep {
                            m.at = at + (m.at - old_at);
                            self.markers.push(m);
                        } else {
                            changed = true;
                        }
                    }
                    old_at += n;
                    if keep {
                        at += n;
                        if count > 0 {
                            if let Some(Change::Retain(prev)) = geometry.last_mut() {
                                *prev += count;
                            } else {
                                geometry.push(Change::Retain(count));
                            }
                        }
                    } else if count > 0 {
                        geometry.push(Change::Removed(count));
                    }
                }
                Change::Added(mut items) => {
                    items.retain(|v| {
                        let marker = Marker::read(at, v);
                        at += 1;
                        if let Some(m) = marker {
                            dirty.insert(m.id);
                            self.markers.push(m);
                            changed = true;
                            false
                        } else {
                            true
                        }
                    });
                    if !items.is_empty() {
                        geometry.push(Change::Added(items));
                    }
                }
            }
            first = false;
        }
        self.markers.extend(remaining.map(|mut marker| {
            marker.at = at + (marker.at - old_at);
            marker
        }));
        if matches!(geometry.last(), Some(Change::Retain(_))) {
            geometry.pop();
        }
        *ops = geometry;
        changed
    }
}

impl Layer {
    fn source_slot(&self, i: u32) -> u32 {
        self.bases.physical.as_ref().map_or(i, |v| v[i as usize])
    }

    fn boundary(&self, source: u32) -> u32 {
        self.bases
            .physical
            .as_ref()
            .map_or(source.min(self.strokes()), |v| {
                v.partition_point(|&s| s < source) as u32
            })
    }

    /// Imported strokes draw above the array's records unless a marker places them, whatever
    /// their index, so a later append reads the same as after a reload.
    fn above(&self) -> Vec<u32> {
        let mut imported: Vec<_> = self
            .imports
            .keys()
            .filter_map(|&id| {
                let i = self.stroke_index(id)?;
                (self.bases.get(i)?.0 == id).then_some(i)
            })
            .collect();
        imported.sort_unstable();
        imported
    }

    /// The visible index ink parked from source slot `source` would take.
    fn parked_boundary(&self, source: u32, start: u64) -> u32 {
        let mut at = self.boundary(source);
        while at < self.strokes()
            && self.source_slot(at) == source
            && (self.bases.get(at)).is_some_and(|(id, _)| self.bases.piece_start(id) < start)
        {
            at += 1;
        }
        at
    }

    // Only explicit placements and block references require lookup. Gaps are
    // emitted as whole ranges even when the layer has millions of strokes.
    pub(super) fn stack(&self) -> Vec<(PaintRun, Option<u32>)> {
        let p = &self.placements;
        let mut back = Vec::new();
        let mut front = Vec::new();
        let blocks: HashMap<_, _> = self
            .blocks
            .iter()
            .map(|b| (b.id, b.kind.is_background()))
            .collect();
        let mut seen = HashSet::new();
        // Only markers that name neither a block nor a stroke here can name attached ink.
        let mut ink_keys = HashMap::new();
        if p.markers
            .iter()
            .any(|m| !blocks.contains_key(&m.id) && self.stroke_index(m.id).is_none())
        {
            for (a, ink) in self.attached.iter().enumerate() {
                for (rank, &key) in std::iter::once(&ink.id).chain(&ink.aliases).enumerate() {
                    ink_keys.insert(key, (a, rank as u32));
                }
            }
        }
        let mut ink_marks = Vec::new();
        // Resolve each marker once. Sort compact slot indices, leaving the
        // original sequence in drawing order even if the slots are shuffled.
        let mut moved = Vec::with_capacity(p.markers.len());
        for (k, m) in p.markers.iter().enumerate() {
            if p.active.get(&m.id) == Some(&m.token)
                && !blocks.contains_key(&m.id)
                && let Some(i) = self.stroke_index(m.id)
            {
                let Some((id, _)) = self.bases.get(i) else {
                    continue;
                };
                let rank = if id == m.id {
                    0
                } else {
                    let Some(pos) = self
                        .bases
                        .aliases
                        .get(&id)
                        .and_then(|v| v.iter().position(|&a| a == m.id))
                    else {
                        continue;
                    };
                    pos + 1
                };
                moved.push((i, rank as u32, k));
            } else if p.active.get(&m.id) == Some(&m.token)
                && let Some(&(a, rank)) = ink_keys.get(&m.id)
            {
                ink_marks.push((a, rank, k));
            }
        }
        ink_marks.sort_unstable();
        ink_marks.dedup_by_key(|m| m.0);
        let mut ink_winners = vec![None; p.markers.len()];
        let mut marked = vec![false; self.attached.len()];
        for &(a, _, k) in &ink_marks {
            ink_winners[k] = Some(a);
            marked[a] = true;
        }
        let entry = |a: usize, at| {
            let ink = &self.attached[a];
            (PaintRun::Ink(ink.frame, Arc::from([ink.id])), at)
        };
        let mut slotted = Vec::new();
        let mut hung = HashMap::<BlockId, Vec<usize>>::new();
        for (a, ink) in self.attached.iter().enumerate() {
            match (marked[a], ink.in_slot) {
                (true, _) => {}
                (_, true) => slotted.push(((ink.key.1, ink.key.2), a)),
                _ => hung.entry(ink.frame).or_default().push(a),
            }
        }
        slotted.sort_unstable();
        let mut slotted = slotted.into_iter().peekable();
        let mut at = 0;
        moved.sort_unstable();
        moved.dedup_by_key(|m| m.0);
        let mut winners = vec![None; p.markers.len()];
        for &(i, _, k) in &moved {
            winners[k] = Some(i);
        }
        let mut skips: Vec<_> = moved.into_iter().map(|m| m.0).collect();
        let mut above = self.above();
        above.retain(|i| skips.binary_search(i).is_err());
        skips.extend(&above);
        skips.sort_unstable();
        let mut skips = skips.into_iter().peekable();
        let mut gap = |end: u32, out: &mut Vec<_>| {
            while let Some(i) = skips.next_if(|&i| i < end) {
                if at < i {
                    out.push((PaintRun::Strokes(at..i), None));
                }
                at = i + 1;
            }
            if at < end {
                out.push((PaintRun::Strokes(at..end), None));
            }
            at = end;
        };
        // Parked ink whose slot lies before source position `end`, with the strokes under it.
        macro_rules! slots_before {
            ($end:expr) => {
                while let Some(((source, start), a)) = slotted.next_if(|s| s.0.0 < $end) {
                    gap(self.parked_boundary(source, start), &mut front);
                    front.push(entry(a, Some(p.raw(source))));
                }
            };
        }
        for (k, m) in p.markers.iter().enumerate() {
            let run = if let Some(i) = winners[k] {
                PaintRun::Strokes(i..i + 1)
            } else if let Some(a) = ink_winners[k] {
                entry(a, None).0
            } else if let Some(&background) = blocks.get(&m.id)
                && p.active.get(&m.id) == Some(&m.token)
                && seen.insert(m.id)
            {
                if background {
                    back.push((PaintRun::Block(m.id), Some(m.at)));
                    let inks = hung.get(&m.id).into_iter().flatten();
                    back.extend(inks.map(|&a| entry(a, None)));
                    continue;
                }
                PaintRun::Block(m.id)
            } else {
                continue;
            };
            let source = m.at - k as u32;
            slots_before!(source);
            gap(self.boundary(source), &mut front);
            front.push((run, Some(m.at)));
        }
        slots_before!(u32::MAX);
        gap(self.strokes(), &mut front);
        front.extend(
            above
                .into_iter()
                .map(|i| (PaintRun::Strokes(i..i + 1), None)),
        );
        for b in &self.blocks {
            if !seen.contains(&b.id) {
                let band = if b.kind.is_background() {
                    &mut back
                } else {
                    &mut front
                };
                band.push((PaintRun::Block(b.id), None));
                let inks = hung.get(&b.id).into_iter().flatten();
                band.extend(inks.map(|&a| entry(a, None)));
            }
        }
        back.extend(front);
        back
    }

    pub fn paint_order(&self) -> Vec<PaintRun> {
        if self.placements.markers.is_empty()
            && self.blocks.is_empty()
            && self.imports.is_empty()
            && self.attached.is_empty()
        {
            return if self.strokes() == 0 {
                Vec::new()
            } else {
                vec![PaintRun::Strokes(0..self.strokes())]
            };
        }
        self.placements
            .order
            .get_or_init(|| self.build_order())
            .clone()
    }

    fn build_order(&self) -> Vec<PaintRun> {
        let mut order = Vec::new();
        let mut inks: Option<(BlockId, Vec<Id>)> = None;
        for (run, _) in self.stack() {
            if let PaintRun::Ink(frame, ids) = &run {
                match &mut inks {
                    Some((at, batch)) if at == frame => batch.extend_from_slice(ids),
                    _ => {
                        let done = inks.replace((*frame, ids.to_vec()));
                        order.extend(done.map(|(f, ids)| PaintRun::Ink(f, ids.into())));
                    }
                }
                continue;
            }
            order.extend(inks.take().map(|(f, ids)| PaintRun::Ink(f, ids.into())));
            if let PaintRun::Strokes(next) = &run
                && let Some(PaintRun::Strokes(prev)) = order.last_mut()
                && prev.end == next.start
            {
                prev.end = next.end;
            } else {
                order.push(run);
            }
        }
        order.extend(inks.map(|(f, ids)| PaintRun::Ink(f, ids.into())));
        order
    }
}

// A gap in the raw sequence is sufficient except inside a projected split.
// There, materialize the implicit siblings in that source slot too.
#[derive(Default)]
struct Moves {
    gaps: BTreeMap<u32, Vec<Id>>,
    splits: BTreeMap<u32, BTreeMap<u32, Vec<Id>>>,
    /// Inserted among the unmarked strokes above the array, by how many of them stay below.
    lifted: BTreeMap<usize, Vec<Id>>,
}

impl Layer {
    /// Attached ink no marker or slot places here: it paints directly above its frame.
    pub(super) fn hung(&self) -> impl Iterator<Item = Id> {
        self.stack().into_iter().filter_map(|run| match run {
            (PaintRun::Ink(_, ids), None) => Some(ids[0]),
            _ => None,
        })
    }

    fn background(&self, id: BlockId) -> bool {
        self.blocks
            .iter()
            .any(|b| b.id == id && b.kind.is_background())
    }

    fn plan_moves(
        &self,
        selected: &[ElementHandle],
        higher: bool,
        // The length of the shared array.
        len: u32,
    ) -> BTreeMap<u32, Vec<Id>> {
        let mut blocks = HashSet::new();
        let mut strokes = BTreeSet::new();
        let mut inks = HashSet::new();
        for e in selected {
            match e {
                ElementHandle::Block(id) => {
                    blocks.insert(*id);
                }
                ElementHandle::Stroke { layer, index } if *layer == self.id => {
                    strokes.insert(*index);
                }
                ElementHandle::Ink { id, .. } => {
                    inks.insert(*id);
                }
                _ => {}
            }
        }
        let order = self.stack();
        let mut moves = Moves::default();
        let mut explicit = HashSet::new();
        // The unmarked ones among `above` end the stack.
        let mut above = self.above();
        if !above.is_empty() {
            let unmarked: HashSet<_> = order
                .iter()
                .filter_map(|run| match run {
                    (PaintRun::Strokes(r), None) => Some(r.clone()),
                    _ => None,
                })
                .flatten()
                .collect();
            above.retain(|i| unmarked.contains(i));
        }
        let rank: HashMap<u32, usize> = above.iter().copied().zip(0..).collect();
        // Page frames and PDFs lead the order and only trade places among themselves.
        let (mut background, mut foreground): (Vec<_>, Vec<_>) = order
            .into_iter()
            .partition(|(run, _)| matches!(run, PaintRun::Block(id) if self.background(*id)));
        for band in [&mut background, &mut foreground] {
            if !higher {
                band.reverse();
            }
            let mut pending = Vec::new();
            for (run, marker) in band.iter() {
                // Only inspect selected slots and their immediate neighbors.
                let mut cross = |pending: &mut Vec<Id>, index: Option<u32>| {
                    if pending.is_empty() {
                        return;
                    }
                    if !higher {
                        pending.reverse();
                    }
                    let side = u32::from(higher);
                    let gap = if let Some(at) = marker {
                        *at + side
                    } else if let Some(&k) = index.and_then(|i| rank.get(&i)) {
                        match k + side as usize {
                            0 => len,
                            under => {
                                moves.lifted.entry(under).or_default().append(pending);
                                return;
                            }
                        }
                    } else if let Some(i) = index {
                        let slot = self.source_slot(i);
                        let boundary = i + side;
                        if boundary != self.boundary(slot + side) {
                            moves
                                .splits
                                .entry(slot)
                                .or_default()
                                .entry(boundary)
                                .or_default()
                                .append(pending);
                            return;
                        }
                        self.placements.raw(slot) + side
                    } else {
                        pending.clear();
                        return;
                    };
                    moves.gaps.entry(gap).or_default().append(pending);
                };
                match run {
                    PaintRun::Block(id) if blocks.contains(id) => pending.push(*id),
                    PaintRun::Block(_) => cross(&mut pending, None),
                    PaintRun::Ink(_, ids) if inks.contains(&ids[0]) => pending.push(ids[0]),
                    PaintRun::Ink(..) => cross(&mut pending, None),
                    PaintRun::Strokes(r) => {
                        if marker.is_some() {
                            explicit.insert(r.start);
                        }
                        let mut at = if higher { r.start } else { r.end };
                        let mut visit = |i: u32| {
                            let edge = if higher { i } else { i + 1 };
                            if at != edge {
                                cross(&mut pending, Some(if higher { at } else { at - 1 }));
                            }
                            if let Some((id, _)) = self.bases.get(i) {
                                pending.push(id);
                            }
                            at = if higher { i + 1 } else { i };
                        };
                        let selected = strokes.range(r.clone()).copied();
                        if higher {
                            selected.for_each(&mut visit);
                        } else {
                            selected.rev().for_each(&mut visit);
                        }
                        if (higher && at < r.end) || (!higher && at > r.start) {
                            cross(&mut pending, Some(if higher { at } else { at - 1 }));
                        }
                    }
                }
            }
        }
        let moved: HashSet<_> = moves
            .gaps
            .values()
            .chain(moves.splits.values().flat_map(|m| m.values()))
            .chain(moves.lifted.values())
            .flatten()
            .copied()
            .collect();
        for (slot, mut inserts) in moves.splits {
            let gap = moves.gaps.entry(self.placements.raw(slot)).or_default();
            for i in self.boundary(slot)..self.boundary(slot + 1) {
                if let Some(ids) = inserts.remove(&i) {
                    gap.extend(ids);
                }
                if !explicit.contains(&i)
                    && !rank.contains_key(&i)
                    && let Some((id, _)) = self.bases.get(i)
                    && !moved.contains(&id)
                {
                    gap.push(id);
                }
            }
        }
        if !moves.lifted.is_empty() {
            let gap = moves.gaps.entry(len).or_default();
            for (k, &i) in above.iter().enumerate() {
                gap.extend(moves.lifted.remove(&k).unwrap_or_default());
                if let Some((id, _)) = self.bases.get(i)
                    && !moved.contains(&id)
                {
                    gap.push(id);
                }
            }
            gap.extend(moves.lifted.into_values().flatten());
        }
        moves.gaps
    }
}

impl Document {
    /// Gives the hung ink of `layer` markers at the bottom of the foreground, where it already
    /// paints, so something can be ordered against it.
    pub(super) fn mark_hung(&mut self, layer: LayerId) {
        let Some(hung) = self
            .layers
            .iter()
            .find(|l| l.id == layer && !l.attached.is_empty())
            .map(|l| l.hung().collect::<Vec<_>>())
            .filter(|hung| !hung.is_empty())
        else {
            return;
        };
        let Some(map) = self.bucket_map(layer) else {
            return;
        };
        let mut txn = self.doc.transact_mut_with(CUT);
        let (Some(array), Some(Out::YMap(active))) =
            (stroke_array(&txn, &map), map.get(&txn, ACTIVE))
        else {
            return;
        };
        let markers: Vec<_> = hung
            .iter()
            .zip(0..)
            .map(|(&id, at)| Marker::prepare(&mut txn, &active, at, id).1)
            .collect();
        array.insert_range(&mut txn, 0, markers);
        drop(txn);
        self.project_pending();
    }

    /// Move each selected run one unselected neighbor within its own band.
    pub fn reorder(
        &mut self,
        layer: LayerId,
        selected: &[ElementHandle],
        higher: bool,
    ) -> bool {
        let Some(l) = self.layers.iter().find(|l| l.id == layer) else {
            return false;
        };
        if l.locked {
            return false;
        }
        let unlocked: Vec<_> = {
            let txn = self.doc.transact();
            selected
                .iter()
                .filter(|e| !self.is_locked_in(&txn, e))
                .cloned()
                .collect()
        };
        let Some(map) = self.bucket_map(layer) else {
            return false;
        };
        let picked = |ink: &Id| {
            unlocked
                .iter()
                .any(|e| matches!(e, ElementHandle::Ink { id, .. } if id == ink))
        };
        // Nothing crosses them unless they are picked or something comes down to them.
        if !higher || l.hung().any(|ink| picked(&ink)) {
            self.mark_hung(layer);
        }
        let Some(l) = self.layers.iter().find(|l| l.id == layer) else {
            return false;
        };
        let moves = {
            let txn = self.doc.transact();
            let Some(array) = stroke_array(&txn, &map) else {
                return false;
            };
            l.plan_moves(&unlocked, higher, array.len(&txn))
        };
        if moves.is_empty() {
            return false;
        }
        let mut txn = self.doc.transact_mut_with(CUT);
        let Some(array) = stroke_array(&txn, &map) else {
            return false;
        };
        let Some(Out::YMap(active)) = map.get(&txn, ACTIVE) else {
            return false;
        };
        let mut moved: HashSet<_> = moves.values().flatten().copied().collect();
        for id in moves.values().flatten() {
            let attached = l.attached.iter().find(|ink| ink.id == *id);
            if let Some(aliases) = attached
                .map(|ink| &ink.aliases)
                .or_else(|| l.bases.aliases.get(id))
            {
                for alias in aliases {
                    moved.insert(*alias);
                    active.remove(&mut txn, &alias.to_string());
                }
            }
        }
        let old: Vec<_> = l
            .placements
            .markers
            .iter()
            .filter(|m| moved.contains(&m.id))
            .map(|m| m.at)
            .collect();
        let mut end = old.len();
        while end > 0 {
            let mut start = end - 1;
            while start > 0 && old[start - 1] + 1 == old[start] {
                start -= 1;
            }
            array.remove_range(&mut txn, old[start], (end - start) as u32);
            end = start;
        }
        for (gap, ids) in moves.into_iter().rev() {
            let at = gap - old.partition_point(|&i| i < gap) as u32;
            let records: Vec<_> = ids
                .into_iter()
                .enumerate()
                .map(|(offset, id)| {
                    Marker::prepare(&mut txn, &active, at + offset as u32, id).1
                })
                .collect();
            array.insert_range(&mut txn, at, records);
        }
        drop(txn);
        self.project_pending();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yrs_undo_and_redo_restore_order_without_rebuilding_geometry() {
        let mut d = Document::new();
        let layer = d.add_layer();
        d.add_stroke(
            layer,
            &stroke::pack_stroke(&[[0., 0., 1.], [20., 0., 1.]], 1),
        );
        let id = d
            .add_block(
                layer,
                [0., 0., 20., 20.],
                BlockKind::Latex {
                    src: "x".into(),
                    color: 0,
                },
            )
            .unwrap();
        let epoch = d.layers[0].epoch();
        let mut undo = undo_manager();
        undo.include_origin(CUT);
        undo.expand_scope(&d.doc, &d.buckets);
        let sink = d.pending.clone();
        let origin = undo.as_origin();
        d.buckets
            .observe_deep("placement-undo-test", move |txn, events| {
                if txn.origin() == Some(&origin) {
                    sink.lock().unwrap().record(txn, events);
                }
            });
        let original = d.layers[0].paint_order();
        assert!(d.reorder(layer, &[ElementHandle::Block(id)], false));
        let changed = d.layers[0].paint_order();
        assert_ne!(original, changed);
        let mut peer = Document::load(&d.encode()).unwrap();
        for redo in [false, true] {
            assert!(if redo {
                undo.redo_blocking()
            } else {
                undo.undo_blocking()
            });
            d.project_pending();
            let expected = if redo { &changed } else { &original };
            assert_eq!(&d.layers[0].paint_order(), expected);
            assert_eq!(d.layers[0].epoch(), epoch);
            peer.apply_snapshot(&d.encode()).unwrap();
            assert_eq!(&peer.layers[0].paint_order(), expected);
        }
    }
}
