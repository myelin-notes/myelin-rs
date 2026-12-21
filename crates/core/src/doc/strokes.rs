use super::*;
mod cuts;
pub(super) use cuts::{CUTS, CutIndex, Piece, cut_source, recorded_cut_parents};

#[derive(Default)]
pub(super) struct Bases {
    // Share immutable buffers with yrs to avoid scanning the array on a UUID edit.
    slots: Vec<Option<Arc<[u8]>>>,
    // Only cut layers need a mapping from visible slots to source array indices.
    pub(super) physical: Option<Vec<u32>>,
    pub(super) foreign_sources: HashMap<Id, u32>,
    pieces: HashMap<Id, cuts::Piece>,
    canonical: HashMap<Id, Id>,
    pub(super) aliases: HashMap<Id, Vec<Id>>,
    pub(super) cut_sources: HashSet<Id>,
    pub(super) cut_parents: HashMap<Id, Id>,
    // Monotone local labels survive index shifts. A middle insert rebuilds
    // the layer, so append and drain are the only incremental operations.
    labels: Vec<u64>,
    positions: HashMap<Id, u64>,
    pub(super) edits: HashMap<Id, Edit>,
    pub(super) conversions: HashMap<Id, ([f32; 2], f32)>,
}

impl Bases {
    pub(super) fn reserve(&mut self, n: usize) {
        // Leave modest headroom so the first pen stroke after opening a
        // large document does not copy both full vectors.
        let n = n.saturating_add(n.min(1024) / 4);
        self.slots.reserve(n);
        self.positions.reserve(n);
        self.labels.reserve(n);
    }

    pub(super) fn push(&mut self, value: &Any) {
        let label = self
            .labels
            .last()
            .map_or(0, |last| ((last >> 32) + 1) << 32);
        self.labels.push(label);
        let record = match value {
            Any::Buffer(bytes) => record(bytes).map(|(id, _)| {
                self.positions.insert(id, label);
                bytes.clone()
            }),
            _ => None,
        };
        self.slots.push(record);
    }

    pub(super) fn append(&mut self, value: &Out) {
        match value {
            Out::Any(v) => self.push(v),
            _ => self.push(&Any::Null),
        }
    }

    pub(super) fn drain(&mut self, range: std::ops::Range<usize>) {
        self.labels.drain(range.clone());
        for bytes in self.slots.drain(range).flatten() {
            if let Some((id, _)) = record(&bytes) {
                self.positions.remove(&id);
                self.edits.remove(&id);
                self.conversions.remove(&id);
                self.foreign_sources.remove(&id);
            }
        }
    }

    pub(super) fn source_slot(&self, i: u32, id: Id) -> Option<u32> {
        if let Some(slot) = self.foreign_sources.get(&id) {
            return Some(*slot);
        }
        self.physical
            .as_ref()
            .map_or(Some(i), |slots| slots.get(i as usize).copied())
    }

    pub(super) fn park(&mut self, i: u32) {
        let len = self.slots.len() as u32;
        self.physical
            .get_or_insert_with(|| (0..len).collect())
            .remove(i as usize);
        self.drain(i as usize..i as usize + 1);
    }

    pub(super) fn is_piece(&self, id: Id) -> bool {
        self.pieces.contains_key(&id)
    }

    pub(super) fn get(&self, index: u32) -> Option<(Id, &[u8])> {
        record(self.slots.get(index as usize)?.as_deref()?)
    }
}

pub(super) fn record(bytes: &[u8]) -> Option<(Id, &[u8])> {
    let (id, samples) = bytes.split_first_chunk::<16>()?;
    if !stroke::valid_geometry(samples) {
        return None;
    }
    Some((Id::from_bytes(*id)?, samples))
}

impl Layer {
    pub fn stroke_index(&self, id: Id) -> Option<u32> {
        self.bases.position(id)
    }
}

// Allocate the shared containers when the layer is created. Concurrent first
// writes must target the same map, even when they edit different UUIDs.
pub(super) const FIELDS: [&str; 3] = ["strokeOffsets", "strokeColors", "strokeGeometry"];

pub(super) struct Properties([Option<MapRef>; 3]);

fn decode_offset(value: Option<Out>) -> Option<[f32; 2]> {
    let Out::Any(Any::Buffer(b)) = value? else {
        return None;
    };
    if b.len() != 8 {
        return None;
    }
    let bits: [u32; 2] = bytemuck::pod_read_unaligned(&b);
    let offset = bits.map(|v| f32::from_bits(u32::from_le(v)));
    offset.iter().all(|v| v.is_finite()).then_some(offset)
}

fn decode_color(value: Option<Out>) -> Option<u8> {
    number(value)
        .filter(|v| (0.0..=127.0).contains(v) && v.fract() == 0.)
        .map(|v| v as u8)
}

impl Properties {
    pub(super) fn read(txn: &impl ReadTxn, layer: &MapRef) -> Self {
        Self(FIELDS.map(|name| match layer.get(txn, name) {
            Some(Out::YMap(map)) => Some(map),
            _ => None,
        }))
    }

    pub(super) fn empty(&self, txn: &impl ReadTxn) -> bool {
        self.0.iter().flatten().all(|m| m.len(txn) == 0)
    }

    pub(super) fn load(&self, txn: &impl ReadTxn, bases: &mut Bases) {
        let mut ids = HashSet::new();
        for map in self.0.iter().flatten() {
            ids.extend(map.keys(txn).filter_map(|key| key.parse::<Id>().ok()));
        }
        for id in ids {
            self.refresh(txn, bases, id);
        }
    }

    pub(super) fn refresh(&self, txn: &impl ReadTxn, bases: &mut Bases, id: Id) {
        if !bases.positions.contains_key(&id) {
            return;
        }
        let piece = bases.pieces.get(&id);
        let inherited = piece.map(|p| p.inherited).unwrap_or_default();
        let keys =
            || std::iter::once(id).chain(bases.aliases.get(&id).into_iter().flatten().copied());
        let value = |i: usize, key: Id| self.0[i].as_ref()?.get(txn, &key.to_string());
        let offset = keys()
            .find_map(|key| decode_offset(value(0, key)))
            .unwrap_or(inherited.offset);
        let color = keys()
            .find_map(|key| decode_color(value(1, key)))
            .or(inherited.color);
        let geometry = keys().find_map(|key| {
            let address = piece.map_or_else(|| key.to_string(), |p| p.key(key));
            let map = self.0[2].as_ref()?;
            let value = map.get(txn, &address).or_else(|| {
                piece?
                    .alternate_revisions
                    .iter()
                    .find_map(|rev| map.get(txn, &format!("{key}/{rev}")))
            })?;
            match value {
                Out::Any(Any::Buffer(b)) if stroke::valid_geometry(&b) => Some(b),
                _ => None,
            }
        });
        if offset == [0.; 2] && color.is_none() && geometry.is_none() {
            bases.edits.remove(&id);
        } else {
            bases.edits.insert(
                id,
                Edit {
                    offset,
                    color,
                    geometry,
                },
            );
        }
    }

    pub(super) fn direct(&self, txn: &impl ReadTxn, id: Id) -> Edit {
        let key = id.to_string();
        let value = |i: usize| self.0[i].as_ref()?.get(txn, &key);
        let geometry = match value(2) {
            Some(Out::Any(Any::Buffer(bytes))) if stroke::valid_geometry(&bytes) => Some(bytes),
            _ => None,
        };
        Edit {
            offset: decode_offset(value(0)).unwrap_or_default(),
            color: decode_color(value(1)),
            geometry,
        }
    }

    pub(super) fn write_geometry(
        &self,
        txn: &mut TransactionMut,
        key: String,
        points: &stroke::Geometry,
    ) {
        if let Some(map) = &self.0[2] {
            map.insert(txn, key, Any::Buffer(Arc::from(points.bytes().as_ref())));
        }
    }

    pub(super) fn write_color(&self, txn: &mut TransactionMut, id: Id, color: u8) {
        if let Some(map) = &self.0[1] {
            map.insert(txn, id.to_string(), i16::from(stroke::palette_index(color)));
        }
    }

    pub(super) fn remove(&self, txn: &mut TransactionMut, id: Id) {
        let key = id.to_string();
        for map in self.0.iter().flatten() {
            map.remove(txn, &key);
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct Edit {
    pub(super) offset: [f32; 2],
    pub(super) color: Option<u8>,
    pub(super) geometry: Option<Arc<[u8]>>,
}

impl Bases {
    pub(super) fn points(&self, index: u32) -> Option<Vec<[u32; 2]>> {
        match self.display(index)? {
            stroke::Geometry::Packed(words) => Some(words),
            stroke::Geometry::Wide(_) => None,
        }
    }

    pub(super) fn display(&self, index: u32) -> Option<stroke::Geometry> {
        let (id, base) = self.get(index)?;
        let edit = self.edits.get(&id);
        let bytes = edit.and_then(|e| e.geometry.as_deref()).unwrap_or(base);
        let geometry = stroke::Geometry::read(bytes)?;
        let (offset, scale) = self.display_transform(id, edit);
        let color = edit.and_then(|edit| edit.color);
        if offset == [0.; 2] && scale == 1. && color.is_none() {
            return Some(geometry);
        }
        geometry.placed(offset, scale, color)
    }

    pub(super) fn display_scale(&self, id: Id) -> f32 {
        self.conversions.get(&id).map_or(1., |(_, scale)| *scale)
    }

    fn display_transform(&self, id: Id, edit: Option<&Edit>) -> ([f32; 2], f32) {
        let [x, y] = edit.map_or([0.; 2], |edit| edit.offset);
        let ([dx, dy], scale) = self.conversions.get(&id).copied().unwrap_or(([0.; 2], 1.));
        ([x + dx, y + dy], scale)
    }

    pub(super) fn position(&self, id: Id) -> Option<u32> {
        let label = *self
            .positions
            .get(&id)
            .or_else(|| self.positions.get(self.canonical.get(&id)?))?;
        let guess = (label >> 32) as usize;
        if self.labels.get(guess) == Some(&label) {
            return Some(guess as u32);
        }
        self.labels.binary_search(&label).ok().map(|i| i as u32)
    }
}

pub(super) struct SourcePiece {
    pub id: Id,
    pub points: Arc<[u8]>,
    pub piece: Piece,
    pub edit: Edit,
    pub aliases: Vec<Id>,
}

pub(super) struct SourcePieces {
    pub items: Vec<SourcePiece>,
    pub parents: HashMap<Id, Id>,
    pub aliases: HashMap<Id, Id>,
}

pub(super) fn source_pieces(
    txn: &impl ReadTxn,
    bucket: &MapRef,
    cuts: &CutIndex,
    id: Id,
    bytes: Arc<[u8]>,
) -> Option<SourcePieces> {
    let mut bases = Bases::default();
    bases.push(&Any::Buffer(bytes));
    let mut bounds = vec![[f32::NAN; 4]];
    Properties::read(txn, bucket).refresh(txn, &mut bases, id);
    bases.expand_with(txn, bucket, cuts, &mut bounds);
    if !cuts.sources.contains(&id) || (bases.pieces.is_empty() && !bases.slots.is_empty()) {
        return None;
    }
    let mut out = Vec::new();
    for (index, bytes) in bases.slots.iter().enumerate() {
        let Some((id, _)) = bases.get(index as u32) else {
            continue;
        };
        let Some(piece) = bases.pieces.get(&id) else {
            continue;
        };
        let Some(points) = bytes.clone() else {
            continue;
        };
        out.push(SourcePiece {
            id,
            points,
            piece: piece.clone(),
            edit: bases.edits.get(&id).cloned().unwrap_or_default(),
            aliases: bases.aliases.get(&id).cloned().unwrap_or_default(),
        });
    }
    Some(SourcePieces {
        items: out,
        parents: bases.cut_parents,
        aliases: bases.canonical,
    })
}

impl Layer {
    pub(super) fn refresh_stroke(&mut self, i: u32) {
        self.stroke_bounds[i as usize] = self
            .bases
            .display(i)
            .map_or([f32::NAN; 4], |geometry| geometry.bounds());
    }
}

enum Mutation<'a> {
    Translate([f32; 2]),
    Recolor(u8),
    Geometry(&'a [u8]),
}

impl Mutation<'_> {
    fn field(&self) -> &'static str {
        match self {
            Self::Translate(_) => FIELDS[0],
            Self::Recolor(_) => FIELDS[1],
            Self::Geometry(_) => FIELDS[2],
        }
    }

    fn apply(&self, edit: &mut Edit) -> Any {
        match *self {
            Self::Translate([dx, dy]) => {
                edit.offset[0] += dx;
                edit.offset[1] += dy;
                let bits = edit.offset.map(|v| v.to_bits().to_le());
                Any::Buffer(bytemuck::bytes_of(&bits).into())
            }
            Self::Recolor(color) => {
                edit.color = Some(color);
                Any::from(color as f64)
            }
            Self::Geometry(points) => {
                let bytes: Arc<[u8]> = points.into();
                edit.geometry = Some(bytes.clone());
                Any::Buffer(bytes)
            }
        }
    }
}

impl Document {
    /// Change a single shared property per UUID in one transaction. Missing or
    /// malformed slots cannot receive a property belonging to another stroke.
    fn edit_strokes(&mut self, layer: LayerId, indices: &[u32], mutation: Mutation) -> u32 {
        if self.layer_locked(layer) {
            return 0;
        }
        let indices = self.unlocked_strokes(layer, indices);
        let color = match mutation {
            Mutation::Recolor(color) if !indices.is_empty() => self.color_entry(color),
            _ => None,
        };
        let Some(map) = self.bucket_map(layer) else {
            return 0;
        };
        let Some(l) = self.layers.iter_mut().find(|l| l.id == layer) else {
            return 0;
        };
        let recut = matches!(mutation, Mutation::Geometry(_))
            && indices.iter().any(|&i| {
                l.bases.get(i).is_some_and(|(id, _)| {
                    l.bases.cut_sources.contains(&id)
                        || l.bases.aliases.get(&id).is_some_and(|aliases| {
                            aliases
                                .iter()
                                .any(|alias| l.bases.cut_sources.contains(alias))
                        })
                })
            });
        let mut txn = if recut {
            self.doc.transact_mut_with(CUT)
        } else {
            self.doc.transact_mut_with(LOCAL)
        };
        let Some(Out::YMap(props)) = map.get(&txn, mutation.field()) else {
            return 0;
        };
        if let Some(color) = &color {
            color.write(&mut txn);
        }
        let mut count = 0;
        let mut last = None;
        for &i in indices.iter() {
            if last.is_some_and(|prev| i <= prev) {
                continue;
            }
            last = Some(i);
            let Some((id, _)) = l.bases.get(i) else {
                continue;
            };
            let owned;
            let props = if let Some(owner) = l.imports.get(&id) {
                let Some(Out::YMap(bucket)) = self.buckets.get(&txn, &owner.to_string()) else {
                    continue;
                };
                let Some(Out::YMap(m)) = bucket.get(&txn, mutation.field()) else {
                    continue;
                };
                owned = m;
                &owned
            } else {
                &props
            };
            let v = mutation.apply(l.bases.edits.entry(id).or_default());
            let key = if matches!(mutation, Mutation::Geometry(_)) {
                l.bases.geometry_key(id)
            } else {
                id.to_string()
            };
            if let Some(aliases) = l.bases.aliases.get(&id) {
                for &alias in aliases {
                    let old = if matches!(mutation, Mutation::Geometry(_)) {
                        l.bases.pieces[&id].key(alias)
                    } else {
                        alias.to_string()
                    };
                    props.remove(&mut txn, &old);
                }
            }
            props.insert(&mut txn, key, v);
            if !matches!(mutation, Mutation::Recolor(_)) {
                l.refresh_stroke(i);
            }
            l.note_edit(id);
            count += 1;
        }
        drop(txn);
        if recut {
            self.project_pending();
        }
        count
    }

    /// Translate ascending indices in place at the precision of packed coordinates.
    pub fn translate_strokes(&mut self, layer: LayerId, indices: &[u32], d: [f32; 2]) -> u32 {
        if !d.iter().all(|v| v.is_finite()) {
            return 0;
        }
        let by = d.map(|v| (v * 16.).round() as i32 as f32 / 16.);
        self.edit_strokes(layer, indices, Mutation::Translate(by))
    }

    /// Change only the palette index, preserving the highlighter bit.
    pub fn recolor_strokes(&mut self, layer: LayerId, indices: &[u32], color: u8) -> u32 {
        self.edit_strokes(
            layer,
            indices,
            Mutation::Recolor(stroke::palette_index(color)),
        )
    }

    /// Packed samples before translation and palette overrides, suitable
    /// for editing with set_stroke_geometry.
    pub fn stroke_geometry(&self, layer: LayerId, index: u32) -> Option<Vec<[u32; 2]>> {
        let bases = &self.layers.iter().find(|l| l.id == layer)?.bases;
        let (id, base) = bases.get(index)?;
        let bytes = bases
            .edits
            .get(&id)
            .and_then(|e| e.geometry.as_deref())
            .unwrap_or(base);
        stroke::is_packed(bytes).then(|| stroke::sample_words(bytes))
    }

    /// Replace packed geometry in the original local coordinates. Concurrent
    /// placement and palette changes remain independent of this assignment.
    pub fn set_stroke_geometry(
        &mut self,
        layer: LayerId,
        index: u32,
        points: &[[u32; 2]],
    ) -> bool {
        if points.len() < 2 {
            return false;
        }
        self.edit_strokes(
            layer,
            &[index],
            Mutation::Geometry(stroke::sample_bytes(points).as_ref()),
        ) == 1
    }

    pub(super) fn resize_stroke(
        &mut self,
        layer: LayerId,
        index: u32,
        from: [f32; 4],
        to: [f32; 4],
    ) -> bool {
        let Some(l) = self.layers.iter().find(|l| l.id == layer) else {
            return false;
        };
        let Some((id, base)) = l.bases.get(index) else {
            return false;
        };
        let edit = l.bases.edits.get(&id);
        let ([x, y], scale) = l.bases.display_transform(id, edit);
        let local =
            |[a, b, w, h]: [f32; 4]| [(a - x) / scale, (b - y) / scale, w / scale, h / scale];
        let map = stroke::remap(local(from), local(to));
        let bytes = edit.and_then(|e| e.geometry.as_deref()).unwrap_or(base);
        let Some(geometry) =
            stroke::Geometry::read(bytes).and_then(|geometry| geometry.mapped(map, None))
        else {
            return false;
        };
        self.edit_strokes(layer, &[index], Mutation::Geometry(&geometry.bytes())) == 1
    }
}

impl Bases {
    // Moved slots share their immutable packed storage. The bucket's original
    // physical slot remains authoritative for cutting or removing the stroke.
    pub(super) fn transfer(&mut self, i: u32, id: Id, to: &mut Bases, end: u32) {
        let at = to.slots.len();
        self.transfer_to(i, id, to, (at, end, to.insertion_label(at).unwrap()), false);
    }

    pub(super) fn insertion_label(&self, at: usize) -> Option<u64> {
        let next = self.labels.get(at).copied();
        let prev = at.checked_sub(1).map(|i| self.labels[i]);
        match (prev, next) {
            (Some(prev), Some(next)) if next - prev > 1 => Some(prev + (next - prev) / 2),
            (None, Some(next)) if next > 0 => Some(next / 2),
            (Some(prev), None) => ((prev >> 32) + 1).checked_mul(1 << 32),
            (None, None) => Some(0),
            _ => None,
        }
    }

    pub(super) fn transfer_to(
        &mut self,
        i: u32,
        id: Id,
        to: &mut Bases,
        (at, slot, label): (usize, u32, u64),
        returning: bool,
    ) {
        let n = self.slots.len() as u32;
        let physical = self.physical.get_or_insert_with(|| (0..n).collect());
        let source = physical.remove(i as usize);
        let original = self.foreign_sources.remove(&id).unwrap_or(source);
        let value = self.slots.remove(i as usize).unwrap();
        self.labels.remove(i as usize);
        self.positions.remove(&id);

        let len = to.slots.len() as u32;
        to.physical
            .get_or_insert_with(|| (0..len).collect())
            .insert(at, slot);
        to.labels.insert(at, label);
        to.positions.insert(id, label);
        to.slots.insert(at, Some(value));
        if !returning {
            to.foreign_sources.insert(id, original);
        }
        if let Some(edit) = self.edits.remove(&id) {
            to.edits.insert(id, edit);
        }
        if let Some(transform) = self.conversions.remove(&id) {
            to.conversions.insert(id, transform);
        }
        if let Some(piece) = self.pieces.remove(&id) {
            to.pieces.insert(id, piece);
        }
        if let Some(aliases) = self.aliases.remove(&id) {
            for &alias in &aliases {
                self.canonical.remove(&alias);
                to.canonical.insert(alias, id);
            }
            to.aliases.insert(id, aliases);
        }
        if self.cut_sources.contains(&id) {
            to.cut_sources.insert(id);
        }
    }
}
