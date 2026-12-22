use super::*;
use std::ops::Range;

pub(in crate::doc) const CUTS: &str = "strokeCuts";

#[derive(Clone)]
pub(in crate::doc) struct Piece {
    source: Id,
    revision: Arc<str>,
    /// The source's solid centreline, at the reference width when `style` is set.
    samples: Arc<stroke::Geometry>,
    style: Option<stroke::Style>,
    span: Range<u64>,
    pub(super) inherited: Inherited,
    pub(super) alternate_revisions: Arc<[Arc<str>]>,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Inherited {
    pub(super) offset: [f32; 2],
    pub(super) color: Option<u8>,
    pub(super) width: Option<f32>,
}

#[derive(Default, Clone)]
struct Cuts {
    ranges: Vec<Range<u64>>,
    starts: Vec<(u64, Id)>,
    inherited: HashMap<Id, Inherited>,
    parents: HashMap<Id, Id>,
}

fn merge_parents(into: &mut HashMap<Id, Id>, from: HashMap<Id, Id>) {
    for (child, parent) in from {
        into.entry(child)
            .and_modify(|old| *old = (*old).min(parent))
            .or_insert(parent);
    }
}

/// A parent whose cut was undone is replaced by the source stroke, where the search goes on (D103).
fn reroot(parents: &mut HashMap<Id, Id>, root: impl Fn(Id) -> Id) {
    let orphans: Vec<_> = parents
        .iter()
        .filter(|(_, parent)| !parents.contains_key(parent))
        .map(|(&child, _)| (child, root(child)))
        .collect();
    parents.extend(orphans);
}

fn revision(id: Id, samples: &stroke::Geometry) -> Arc<str> {
    let hash = block::sha256_hex(samples.bytes().as_ref());
    format!("{id}/{hash}").into()
}

impl Piece {
    pub(in crate::doc) fn from_points(
        id: Id,
        points: stroke::Geometry,
        style: Option<stroke::Style>,
    ) -> Self {
        let samples = Arc::new(points);
        Self {
            source: id,
            // Style is left out, so restyling never changes which cuts apply.
            revision: revision(id, &samples),
            samples,
            style,
            span: 0..u64::MAX,
            inherited: Inherited::default(),
            alternate_revisions: Arc::default(),
        }
    }

    fn erasures(
        &self,
        circles: &[([f32; 2], f32)],
        width: Option<f32>,
    ) -> Option<(Vec<Range<u64>>, Vec<(u64, Id)>)> {
        let factor = stroke::factor(self.style.as_ref(), width);
        let gaps = self.samples.erased(self.span.clone(), circles, factor);
        if gaps.is_empty() {
            return None;
        }
        let mut mask = gaps.clone();
        if self.span.start > 0 {
            mask.insert(0, 0..self.span.start);
        }
        if self.span.end < u64::MAX {
            mask.push(self.span.end..u64::MAX);
        }
        let starts = self
            .samples
            .surviving(&mask)
            .into_iter()
            .skip(1)
            .map(|(span, _)| (span.start, Id::new()))
            .collect();
        Some((gaps, starts))
    }

    pub(in crate::doc) fn erase(
        &self,
        txn: &mut TransactionMut,
        cuts: &MapRef,
        id: Id,
        edit: &Edit,
        circles: &[([f32; 2], f32)],
    ) -> Option<Vec<Id>> {
        let (gaps, starts) = self.erasures(circles, edit.width)?;
        self.write(txn, cuts, &gaps, &starts, Some((id, Some(edit))));
        Some(starts.into_iter().map(|(_, id)| id).collect())
    }

    pub(in crate::doc) fn delete(&self, txn: &mut TransactionMut, cuts: &MapRef) {
        self.write(txn, cuts, std::slice::from_ref(&self.span), &[], None);
    }

    pub(in crate::doc) fn start(&self) -> u64 {
        self.span.start
    }

    pub(in crate::doc) fn key(&self, id: Id) -> String {
        format!("{id}/{}", self.revision)
    }

    fn write(
        &self,
        txn: &mut TransactionMut,
        cuts: &MapRef,
        ranges: &[Range<u64>],
        starts: &[(u64, Id)],
        authored: Option<(Id, Option<&Edit>)>,
    ) {
        let mut gaps = Vec::new();
        for r in ranges {
            gaps.extend_from_slice(&r.start.to_le_bytes());
            gaps.extend_from_slice(&r.end.to_le_bytes());
        }
        let mut boundaries = Vec::new();
        for (i, id) in starts {
            boundaries.extend_from_slice(&i.to_le_bytes());
            boundaries.extend_from_slice(id.as_bytes());
        }
        let mut fields = HashMap::from([
            ("source".into(), Any::String(self.revision.clone())),
            ("gaps".into(), Any::Buffer(gaps.into())),
            ("starts".into(), Any::Buffer(boundaries.into())),
        ]);
        // Initial values are defaults, never competing explicit edits.
        if !starts.is_empty()
            && let Some((parent, edit)) = authored
        {
            if parent != self.source {
                fields.insert(
                    "parent".into(),
                    Any::Buffer(parent.as_bytes().as_slice().into()),
                );
            }
            if let Some(edit) = edit {
                if edit.offset != [0.; 2] {
                    let bits = edit.offset.map(|v| v.to_bits().to_le());
                    fields.insert(
                        "offset".into(),
                        Any::Buffer(bytemuck::bytes_of(&bits).into()),
                    );
                }
                if let Some(color) = edit.color {
                    fields.insert("color".into(), Any::from(color as f64));
                }
                if let Some(width) = edit.width {
                    fields.insert("width".into(), Any::from(f64::from(width)));
                }
            }
        }
        cuts.insert(txn, Id::new().to_string(), Any::Map(Arc::new(fields)));
    }
}

fn slot_id(slot: &Option<Arc<[u8]>>) -> Option<Id> {
    Some(record(slot.as_deref()?)?.0)
}

fn read(value: Out) -> Option<(Arc<str>, Cuts)> {
    let Out::Any(Any::Map(m)) = value else {
        return None;
    };
    let (Any::String(source), Any::Buffer(gaps), Any::Buffer(starts)) =
        (m.get("source")?, m.get("gaps")?, m.get("starts")?)
    else {
        return None;
    };
    if gaps.is_empty() || !gaps.len().is_multiple_of(16) || !starts.len().is_multiple_of(24) {
        return None;
    }
    let inherited = Inherited {
        offset: decode_offset(m.get("offset").cloned().map(Out::Any)).unwrap_or_default(),
        color: decode_color(m.get("color").cloned().map(Out::Any)),
        width: decode_width(m.get("width").cloned().map(Out::Any)),
    };
    let geometry_source = source.split_once('/')?.0.parse::<Id>().ok()?;
    let parent = match m.get("parent") {
        Some(Any::Buffer(bytes)) => Id::from_bytes(bytes.as_ref().try_into().ok()?)?,
        None => geometry_source,
        _ => return None,
    };
    let mut cut = Cuts::default();
    for bytes in gaps.chunks_exact(16) {
        let start = u64::from_le_bytes(bytes[..8].try_into().ok()?);
        let end = u64::from_le_bytes(bytes[8..].try_into().ok()?);
        if start >= end {
            return None;
        }
        cut.ranges.push(start..end);
    }
    for bytes in starts.chunks_exact(24) {
        let at = u64::from_le_bytes(bytes[..8].try_into().ok()?);
        let id = Id::from_bytes(bytes[8..].try_into().ok()?)?;
        cut.starts.push((at, id));
        cut.inherited.insert(id, inherited);
        cut.parents.insert(id, parent);
    }
    Some((source.clone(), cut))
}

/// One bucket's cuts grouped by source revision, read once for any number of expansions.
pub(in crate::doc) struct CutIndex {
    changes: HashMap<Arc<str>, Cuts>,
    pub(super) sources: HashSet<Id>,
}

impl CutIndex {
    pub(in crate::doc) fn read(txn: &impl ReadTxn, map: &MapRef) -> Option<Self> {
        let Some(Out::YMap(cuts)) = map.get(txn, CUTS) else {
            return None;
        };
        if cuts.len(txn) == 0 {
            return None;
        }
        let mut changes: HashMap<Arc<str>, Cuts> = HashMap::new();
        let mut sources = HashSet::new();
        // Descending, so the smallest operation UUID writes a piece's defaults last.
        let mut entries: Vec<_> = cuts.iter(txn).collect();
        entries.retain(|(key, _)| key.parse::<Id>().is_ok());
        entries.sort_unstable_by(|a, b| b.0.cmp(a.0));
        for (_, value) in entries {
            let Some((key, cut)) = read(value) else {
                continue;
            };
            let Some((source, _)) = key.split_once('/') else {
                continue;
            };
            let Ok(id) = source.parse::<Id>() else {
                continue;
            };
            sources.insert(id);
            let group = changes.entry(key).or_default();
            group.ranges.extend(cut.ranges);
            group.starts.extend(cut.starts);
            group.inherited.extend(cut.inherited);
            merge_parents(&mut group.parents, cut.parents);
        }
        Some(Self { changes, sources })
    }
}

impl Bases {
    pub(super) fn geometry_key(&self, id: Id) -> String {
        self.pieces
            .get(&id)
            .map_or_else(|| id.to_string(), |p| p.key(id))
    }

    pub(in crate::doc) fn has_cuts(&self) -> bool {
        self.physical.is_some()
    }

    pub(in crate::doc) fn holds_piece(&self, piece: &super::SourcePiece) -> bool {
        self.pieces
            .get(&piece.id)
            .is_some_and(|held| held.revision == piece.piece.revision)
    }

    fn piece(&self, index: u32) -> Option<Piece> {
        let (id, base) = self.get(index)?;
        let geometry = self.edits.get(&id).and_then(|e| e.geometry.as_deref());
        if geometry.is_none()
            && let Some(piece) = self.pieces.get(&id)
        {
            return Some(piece.clone());
        }
        let body = stroke::Body::parse(geometry.unwrap_or(base))?;
        let inherited = self.pieces.get(&id).map(|p| p.inherited);
        Some(Piece {
            inherited: inherited.unwrap_or_default(),
            ..Piece::from_points(id, body.line()?, body.style)
        })
    }

    pub(in crate::doc) fn expand(
        &mut self,
        txn: &impl ReadTxn,
        map: &MapRef,
        bounds: &mut Vec<[f32; 4]>,
    ) {
        if let Some(cuts) = CutIndex::read(txn, map) {
            self.expand_with(txn, map, &cuts, bounds);
            self.cut_sources = cuts.sources;
        }
    }

    /// `expand` with cuts already read; the caller records `cut_sources`.
    pub(super) fn expand_with(
        &mut self,
        txn: &impl ReadTxn,
        map: &MapRef,
        cuts: &CutIndex,
        bounds: &mut Vec<[f32; 4]>,
    ) {
        let sources = &cuts.sources;
        let mut used_revisions = HashSet::new();
        let mut take = |key: &Arc<str>| {
            let cut = cuts.changes.get(key)?;
            used_revisions.insert(key.clone()).then(|| cut.clone())
        };
        let props = Properties::read(txn, map);
        let mut physical = Vec::with_capacity(self.slots.len());
        let old_slots = std::mem::take(&mut self.slots);
        let old_bounds = std::mem::take(bounds);
        self.slots.reserve(old_slots.len());
        bounds.reserve(old_bounds.len());
        let mut pending = Vec::new();
        for (original, (slot, b)) in old_slots.into_iter().zip(old_bounds).enumerate() {
            pending.push((slot, Some(b)));
            let root = slot_id(&pending[0].0);
            let mut parents = HashMap::new();
            while let Some((slot, initial)) = pending.pop() {
                let index = self.slots.len() as u32;
                self.slots.push(slot);
                let mut split = || {
                    let (id, _) = self.get(index)?;
                    if !sources.contains(&id)
                        && !self
                            .aliases
                            .get(&id)
                            .is_some_and(|ids| ids.iter().any(|a| sources.contains(a)))
                    {
                        return None;
                    }
                    let mut piece = self.piece(index)?;
                    if piece.source != id {
                        return None;
                    }
                    // Each source revision can expand once, even for cyclic input.
                    let mut group = take(&piece.revision).unwrap_or_default();
                    if let Some(aliases) = self.aliases.get(&id) {
                        let (_, hash) = piece.revision.split_once('/')?;
                        let mut alternates = Vec::new();
                        for alias in aliases {
                            let key: Arc<str> = format!("{alias}/{hash}").into();
                            if let Some(other) = take(&key) {
                                group.ranges.extend(other.ranges);
                                group.starts.extend(other.starts);
                                group.inherited.extend(other.inherited);
                                merge_parents(&mut group.parents, other.parents);
                                alternates.push(key);
                            }
                        }
                        piece.alternate_revisions = alternates.into();
                    }
                    if group.ranges.is_empty() {
                        return None;
                    }
                    merge_parents(&mut parents, group.parents);
                    group.ranges.sort_unstable_by_key(|r| r.start);
                    group.starts.sort_unstable();
                    // Only strictly overlapping gaps create aliases. Deleting
                    // the ink between two existing gaps just touches both.
                    let mut clusters: Vec<Range<u64>> = Vec::new();
                    for gap in &group.ranges {
                        if let Some(last) = clusters.last_mut()
                            && gap.start < last.end
                        {
                            last.end = last.end.max(gap.end);
                        } else {
                            clusters.push(gap.clone());
                        }
                    }
                    let runs = piece.samples.surviving(&group.ranges);
                    let mut used = HashSet::new();
                    let mut children = Vec::with_capacity(runs.len());
                    for (span, points) in runs {
                        let pos = group.starts.partition_point(|(s, _)| *s <= span.start);
                        let child = if pos == 0 {
                            id
                        } else {
                            group.starts[pos - 1].1
                        };
                        // A malformed set of boundaries must not hide a live neighbor.
                        if !used.insert(child)
                            || (child != id && self.positions.contains_key(&child))
                        {
                            return None;
                        }
                        let mut aliases = Vec::new();
                        if pos > 1 {
                            let boundary = group.starts[pos - 1].0;
                            let cluster = clusters.partition_point(|g| g.end < boundary);
                            let gap = clusters.get(cluster).filter(|g| g.start < boundary);
                            // Starts at one boundary lose to the greatest UUID too (D104).
                            for &(_, alias) in
                                group.starts[..pos - 1].iter().rev().take_while(|(at, _)| {
                                    *at == boundary || gap.is_some_and(|g| *at > g.start)
                                })
                            {
                                if alias != id
                                    && !self.positions.contains_key(&alias)
                                    && used.insert(alias)
                                {
                                    aliases.push(alias);
                                }
                            }
                        }
                        let inherited = group
                            .inherited
                            .get(&child)
                            .copied()
                            .unwrap_or(piece.inherited);
                        children.push((child, span, points, aliases, inherited));
                    }
                    Some((id, piece, children))
                };
                let Some((id, piece, children)) = split() else {
                    physical.push(original as u32);
                    bounds.push(initial.unwrap_or_else(|| {
                        self.display(index).map_or([f32::NAN; 4], |p| p.bounds())
                    }));
                    continue;
                };
                self.slots.pop();
                self.positions.remove(&id);

                self.edits.remove(&id);
                self.pieces.remove(&id);
                for (child, span, points, aliases, inherited) in children.into_iter().rev() {
                    if !aliases.is_empty() {
                        for &alias in &aliases {
                            self.canonical.insert(alias, child);
                        }
                        self.aliases.insert(child, aliases);
                    }
                    let body = stroke::encode_record(piece.style, &points, &[]);
                    let Any::Buffer(bytes) = stroke_blob_bytes(child, &body.0) else {
                        unreachable!()
                    };
                    self.pieces.insert(
                        child,
                        Piece {
                            span,
                            inherited,
                            ..piece.clone()
                        },
                    );
                    self.positions.insert(child, 0);
                    props.refresh(txn, self, child);
                    pending.push((Some(bytes), None));
                }
            }
            if let Some(root) = root {
                reroot(&mut parents, |_| root);
            }
            merge_parents(&mut self.cut_parents, parents);
        }
        let mut rank = 0u32;
        self.labels = physical
            .iter()
            .enumerate()
            .map(|(i, &slot)| {
                rank = if i > 0 && physical[i - 1] == slot {
                    rank + 1
                } else {
                    0
                };
                ((slot as u64) << 32) | rank as u64
            })
            .collect();
        for (i, slot) in self.slots.iter().enumerate() {
            if let Some((id, _)) = slot.as_deref().and_then(record) {
                self.positions.insert(id, self.labels[i]);
            }
        }
        self.physical = Some(physical);
    }
}

impl Document {
    pub fn cut_strokes(&mut self, layer: LayerId, circles: &[([f32; 2], f32)]) {
        if circles.is_empty() || self.layer_locked(layer) {
            return;
        }
        let Some(map) = self.bucket_map(layer) else {
            return;
        };
        let Some(l) = self.layers.iter().find(|l| l.id == layer) else {
            return;
        };
        let mut txn = self.doc.transact_mut_with(CUT);
        let Some(Out::YMap(cuts)) = map.get(&txn, CUTS) else {
            return;
        };
        let mut children = Vec::new();
        // Most strokes miss the whole sweep, so they are tested against its hull first.
        let mut hull = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &([x, y], r) in circles {
            hull = [
                hull[0].min(x - r),
                hull[1].min(y - r),
                hull[2].max(x + r),
                hull[3].max(y + r),
            ];
        }
        for (i, &[x0, y0, x1, y1]) in l.stroke_bounds.iter().enumerate() {
            if x1 < hull[0] || y1 < hull[1] || x0 > hull[2] || y0 > hull[3] {
                continue;
            }
            let i = i as u32;
            let mut local = Vec::new();
            for &([x, y], r) in circles {
                if !x.is_finite()
                    || !y.is_finite()
                    || !r.is_finite()
                    || r < 0.
                    || x < x0 - r
                    || y < y0 - r
                    || x > x1 + r
                    || y > y1 + r
                {
                    continue;
                }
                let Some((id, _)) = l.bases.get(i) else { break };
                let ([dx, dy], scale) = l.bases.display_transform(id, l.bases.edits.get(&id));
                let center = [(x - dx) / scale, (y - dy) / scale];
                let radius = r / scale;
                if center.iter().all(|v| v.is_finite()) && radius.is_finite() {
                    local.push((center, radius));
                }
            }
            if local.is_empty() {
                continue;
            }
            let Some((id, _)) = l.bases.get(i) else {
                continue;
            };
            if self.stroke_lock(&txn, l, id) {
                continue;
            }
            let Some(piece) = l.bases.piece(i) else {
                continue;
            };
            let width = l.bases.edits.get(&id).and_then(|edit| edit.width);
            let Some((gaps, starts)) = piece.erasures(&local, width) else {
                continue;
            };
            if let Some(&owner) = l.imports.get(&id) {
                let Some(Out::YMap(bucket)) = self.buckets.get(&txn, &owner.to_string()) else {
                    continue;
                };
                let Some(Out::YMap(source_cuts)) = bucket.get(&txn, CUTS) else {
                    continue;
                };
                piece.write(
                    &mut txn,
                    &source_cuts,
                    &gaps,
                    &starts,
                    Some((id, l.bases.edits.get(&id))),
                );
            } else {
                piece.write(
                    &mut txn,
                    &cuts,
                    &gaps,
                    &starts,
                    Some((id, l.bases.edits.get(&id))),
                );
            }
            if !starts.is_empty() && !l.placements.markers.is_empty() {
                children.push((i, starts));
            }
        }
        // Implicit siblings already expand in their source slot. Explicit
        // ones need independent markers at the position observed by this peer.
        // Work backwards so later inserts never invalidate an earlier offset.
        if !children.is_empty()
            && let Some(array) = stroke_array(&txn, &map)
            && let Some(Out::YMap(active)) = map.get(&txn, placement::ACTIVE)
        {
            for (run, at) in l.stack().into_iter().rev() {
                let (PaintRun::Strokes(range), Some(at)) = (run, at) else {
                    continue;
                };
                if let Ok(i) = children.binary_search_by_key(&range.start, |c| c.0) {
                    for &(_, child) in children[i].1.iter().rev() {
                        placement::Marker::write(&mut txn, &array, &active, at + 1, child);
                    }
                }
            }
        }
        drop(txn);
        self.project_pending();
    }

    pub(in crate::doc) fn erase_routed(
        &self,
        txn: &mut TransactionMut,
        l: &Layer,
        indices: impl Iterator<Item = u32>,
    ) {
        let mut by_owner = HashMap::<Id, HashSet<Id>>::new();
        for index in indices {
            let Some((id, _)) = l.bases.get(index) else {
                continue;
            };
            let owner = l.imports.get(&id).copied().unwrap_or(l.id);
            if let Some(piece) = l.bases.pieces.get(&id) {
                if let Some(Out::YMap(map)) = self.buckets.get(txn, &owner.to_string())
                    && let Some(Out::YMap(cuts)) = map.get(txn, CUTS)
                {
                    piece.write(txn, &cuts, std::slice::from_ref(&piece.span), &[], None);
                }
                continue;
            } else {
                by_owner.entry(owner).or_default().insert(id);
            }
            self.remove_ink_route(txn, owner, id);
        }
        let mut dead = HashSet::new();
        for (owner, ids) in by_owner {
            let Some(Out::YMap(map)) = self.buckets.get(txn, &owner.to_string()) else {
                continue;
            };
            let Some(array) = stroke_array(txn, &map) else {
                continue;
            };
            let props = Properties::read(txn, &map);
            let mut runs: Vec<Range<u32>> = Vec::new();
            for (at, item) in array.iter(txn).enumerate() {
                let Out::Any(Any::Buffer(b)) = item else {
                    continue;
                };
                let Some((id, _)) = record(&b).filter(|(id, _)| ids.contains(id)) else {
                    continue;
                };
                dead.insert(id);
                let at = at as u32;
                if let Some(r) = runs.last_mut()
                    && r.end == at
                {
                    r.end += 1;
                } else {
                    runs.push(at..at + 1);
                }
            }
            for r in runs.into_iter().rev() {
                array.remove_range(txn, r.start, r.end - r.start);
            }
            if !props.empty(txn) {
                for id in ids {
                    props.remove(txn, id);
                }
            }
        }
        self.forget_routes_markers(txn, &dead);
    }

    pub(in crate::doc) fn replace_with_cuts(
        &mut self,
        layer: LayerId,
        indices: &[u32],
        added: &[Vec<[u32; 2]>],
    ) {
        let Some(map) = self.bucket_map(layer) else {
            return;
        };
        let Some(l) = self.layers.iter().find(|l| l.id == layer) else {
            return;
        };
        let Some(physical) = &l.bases.physical else {
            return;
        };
        let mut txn = self.doc.transact_mut_with(CUT);
        let Some(array) = stroke_array(&txn, &map) else {
            return;
        };
        if !l.imports.is_empty()
            || indices.iter().any(|&index| {
                l.bases
                    .get(index)
                    .is_some_and(|(id, _)| l.bases.duplicated.contains(&id))
            })
        {
            self.erase_routed(&mut txn, l, indices.iter().copied());
            for words in added {
                array.push_back(&mut txn, fragment_blob(Id::new(), words));
            }
            drop(txn);
            self.project_pending();
            return;
        }
        let Some(Out::YMap(cuts)) = map.get(&txn, CUTS) else {
            return;
        };
        let props = Properties::read(&txn, &map);
        let mut removed = BTreeSet::new();
        let mut dead = HashSet::new();
        for &index in indices {
            let Some(&slot) = physical.get(index as usize) else {
                continue;
            };
            if let Some((id, _)) = l.bases.get(index) {
                if let Some(piece) = l.bases.pieces.get(&id) {
                    piece.write(
                        &mut txn,
                        &cuts,
                        std::slice::from_ref(&piece.span),
                        &[],
                        None,
                    );
                    continue;
                }
                props.remove(&mut txn, id);
                if self.routes.contains_key(&(id, true)) {
                    dead.insert(id);
                }
            }
            removed.insert(slot);
        }
        for slot in removed.into_iter().rev() {
            array.remove(&mut txn, l.placements.raw(slot));
        }
        self.forget_routes_markers(&mut txn, &dead);
        for id in dead {
            self.remove_ink_route(&mut txn, layer, id);
        }
        for words in added {
            array.push_back(&mut txn, fragment_blob(Id::new(), words));
        }
        drop(txn);
        self.project_pending();
    }
}

pub(in crate::doc) fn recorded_cut_parents(
    txn: &impl ReadTxn,
    bucket: &MapRef,
) -> HashMap<Id, Id> {
    let Some(Out::YMap(cuts)) = bucket.get(txn, CUTS) else {
        return HashMap::new();
    };
    let mut parents = HashMap::new();
    let mut sources = HashMap::new();
    // Not `read`: this runs for every piece that moves, and only needs who started whom.
    for (key, value) in cuts.iter(txn) {
        if key.parse::<Id>().is_err() {
            continue;
        }
        let Out::Any(Any::Map(fields)) = value else {
            continue;
        };
        let Some(Any::Buffer(starts)) = fields.get("starts") else {
            continue;
        };
        let Some(Any::String(source)) = fields.get("source") else {
            continue;
        };
        let Some(Ok(source)) = source.split_once('/').map(|(id, _)| id.parse::<Id>()) else {
            continue;
        };
        let parent = match fields.get("parent") {
            Some(Any::Buffer(bytes)) => bytes.as_ref().try_into().ok().and_then(Id::from_bytes),
            _ => Some(source),
        };
        let Some(parent) = parent else {
            continue;
        };
        for start in starts.chunks_exact(24) {
            if let Some(child) = start[8..].try_into().ok().and_then(Id::from_bytes) {
                sources.insert(child, source);
                let old = parents.entry(child).or_insert(parent);
                *old = parent.min(*old);
            }
        }
    }
    // A resized piece is the geometry source of its own pieces, so follow to the stroke.
    reroot(&mut parents, |mut id| {
        for _ in 0..sources.len() {
            match sources.get(&id) {
                Some(&source) if source != id => id = source,
                _ => break,
            }
        }
        id
    });
    parents
}

/// The piece UUIDs a cut entry introduces.
pub(in crate::doc) fn cut_pieces(value: &Out) -> impl Iterator<Item = Id> {
    let starts = match value {
        Out::Any(Any::Map(fields)) => match fields.get("starts") {
            Some(Any::Buffer(starts)) => Some(starts.clone()),
            _ => None,
        },
        _ => None,
    };
    let count = starts.as_ref().map_or(0, |s| s.len() / 24);
    (0..count).filter_map(move |i| {
        let bytes = starts.as_ref()?.get(i * 24 + 8..i * 24 + 24)?;
        Id::from_bytes(bytes.try_into().ok()?)
    })
}

pub(in crate::doc) fn cut_source(value: Out) -> Option<Id> {
    let Out::Any(Any::Map(fields)) = value else {
        return None;
    };
    let Any::String(source) = fields.get("source")? else {
        return None;
    };
    source.split_once('/')?.0.parse().ok()
}

impl Layer {
    // Reproject only the source slots changed in this transaction. Unknown
    // sources and mixed structural updates use the authoritative full reader.
    pub(in crate::doc) fn reproject_cuts(
        &mut self,
        txn: &impl ReadTxn,
        map: &MapRef,
        ids: HashSet<Id>,
    ) -> bool {
        let Some(array) = stroke_array(txn, map) else {
            return false;
        };
        let mut slots = BTreeSet::new();
        for id in ids {
            let Some(i) = self.stroke_index(id) else {
                return false;
            };
            slots.insert(self.bases.physical.as_ref().map_or(i, |v| v[i as usize]));
        }
        let props = Properties::read(txn, map);
        let cuts = CutIndex::read(txn, map);
        self.placements.order.take();
        self.splices.clear();
        let n = self.strokes();
        let bases = &mut self.bases;
        let physical = bases.physical.get_or_insert_with(|| (0..n).collect());
        // Every edit is in the indices from before the cut, so each vector is rebuilt just once.
        let (mut slot_edits, mut physical_edits) = (Vec::new(), Vec::new());
        let (mut label_edits, mut bound_edits) = (Vec::new(), Vec::new());
        // Seeking walks the array, so many slots share one pass over it.
        let mut items = (slots.len() > 8).then(|| (array.iter(txn), 0));
        for slot in slots {
            let start = physical.partition_point(|&s| s < slot);
            let end = physical.partition_point(|&s| s <= slot);
            let at = self.placements.raw(slot);
            let item = match &mut items {
                Some((items, next)) => {
                    let item = items.nth((at - *next) as usize);
                    *next = at + 1;
                    item
                }
                None => array.get(txn, at),
            };
            let Some(item) = item else {
                return false;
            };
            let mut sub = Bases::default();
            sub.append(&item);
            let Some((root, _)) = sub.get(0) else {
                return false;
            };
            props.refresh(txn, &mut sub, root);
            let mut bounds = vec![stroke_bounds(&item)];
            if sub.edits.contains_key(&root) {
                bounds[0] = sub.display(0).map_or([f32::NAN; 4], |p| p.bounds());
            }
            if let Some(cuts) = &cuts {
                sub.expand_with(txn, map, cuts, &mut bounds);
            }
            let count = bounds.len();
            let old = start..end;
            let label = bases.labels[start] & 0xffff_ffff_0000_0000;
            for i in old.clone() {
                let Some((id, _)) = bases.slots[i].as_deref().and_then(record) else {
                    return false;
                };
                bases.positions.remove(&id);
                bases.edits.remove(&id);
                bases.pieces.remove(&id);
                if let Some(aliases) = bases.aliases.remove(&id) {
                    for a in aliases {
                        bases.canonical.remove(&a);
                    }
                }
            }
            for (id, rank) in sub.positions {
                if bases.positions.insert(id, label + rank).is_some() {
                    return false;
                }
            }
            bases.aliases.extend(sub.aliases);
            bases.canonical.extend(sub.canonical);
            bases.edits.extend(sub.edits);
            bases.pieces.extend(sub.pieces);
            physical_edits.push((old.clone(), vec![slot; count]));
            slot_edits.push((old.clone(), sub.slots));
            label_edits.push((old.clone(), (label..label + count as u64).collect()));
            bound_edits.push((old.clone(), bounds));
            self.splices.push(StrokeSplice { old, count });
        }
        splice_all(physical, physical_edits);
        splice_all(&mut bases.slots, slot_edits);
        splice_all(&mut bases.labels, label_edits);
        splice_all(&mut self.stroke_bounds, bound_edits);
        if let Some(cuts) = cuts {
            bases.cut_sources.extend(cuts.sources);
        }
        self.splice_revision += 1;
        true
    }
}

/// Replaces ascending, disjoint ranges of `values` in one pass.
fn splice_all<T>(values: &mut Vec<T>, mut edits: Vec<(Range<usize>, Vec<T>)>) {
    if edits.len() == 1
        && let Some((old, new)) = edits.pop()
    {
        values.splice(old, new);
        return;
    }
    let grown: usize = edits.iter().map(|(_, new)| new.len()).sum();
    let shrunk: usize = edits.iter().map(|(old, _)| old.len()).sum();
    let mut rest = std::mem::take(values).into_iter();
    values.reserve(rest.len() + grown - shrunk);
    let mut at = 0;
    for (old, new) in edits {
        values.extend(rest.by_ref().take(old.start - at));
        rest.by_ref().take(old.len()).for_each(drop);
        values.extend(new);
        at = old.end;
    }
    values.extend(rest);
}
