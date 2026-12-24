use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
};

use myelin_core::block::Id;
use myelin_core::doc::{Document, Layer, LayerId};
use myelin_core::stroke::{self, P3, dedupe, pack, rdp, unpack};
use myelin_core::transform::Affine;

pub const LEVELS: usize = 4;
const TOL: [f32; LEVELS - 1] = [0.5, 10.0, 20.0];
const SWITCH_ZOOM: [f32; LEVELS] = [f32::INFINITY, 1.0, 0.2, 0.1];
const MAX_CHUNK_POINTS: u32 = 4096;
const MAX_CHUNK_EXTENT: f32 = 2048.0;

#[derive(Clone, Debug)]
pub struct Chunk {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub ranges: [Range<u32>; LEVELS],
}

pub fn lod_level(zoom: f32) -> usize {
    (0..LEVELS)
        .rev()
        .find(|&k| zoom <= SWITCH_ZOOM[k])
        .unwrap_or(0)
}

pub fn visible_ranges(
    chunks: &[Chunk],
    k: usize,
    min: [f32; 2],
    max: [f32; 2],
    out: &mut Vec<Range<u32>>,
) {
    out.clear();
    for c in chunks {
        if c.max[0] < min[0] || c.min[0] > max[0] || c.max[1] < min[1] || c.min[1] > max[1] {
            continue;
        }
        let r = c.ranges[k].clone();
        match out.last_mut() {
            Some(last) if last.end == r.start => last.end = r.end,
            _ => out.push(r),
        }
    }
}

/// Subtract physical holes without reordering the drawing ranges.
pub fn exclude(ranges: &mut Vec<Range<u32>>, holes: &mut [Range<u32>]) {
    holes.sort_unstable_by_key(|h| h.start);
    exclude_sorted(ranges, holes);
}

fn exclude_sorted(ranges: &mut Vec<Range<u32>>, holes: &[Range<u32>]) {
    for mut r in std::mem::take(ranges) {
        let h = holes.partition_point(|hole| hole.end <= r.start);
        for hole in holes[h..].iter().take_while(|hole| hole.start < r.end) {
            if hole.start > r.start {
                ranges.push(r.start..hole.start);
            }
            r.start = r.start.max(hole.end);
        }
        if r.start < r.end {
            ranges.push(r);
        }
    }
}

/// A stroke being dragged, from its `base` bounds to `rect`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrokeDrag {
    pub layer: LayerId,
    pub index: u32,
    pub base: [f32; 4],
    pub rect: [f32; 4],
    /// Set for a rotation or a stretch, which the rects alone cannot describe.
    pub turn: Option<Affine>,
}

impl StrokeDrag {
    fn shift(&self) -> [f32; 2] {
        [self.rect[0] - self.base[0], self.rect[1] - self.base[1]]
    }
}

/// How a drag is drawn: pure translations redraw their uploaded records shifted by `by`; any other drag (a resize) is re-packed into `preview`.
#[derive(Default)]
pub struct DragPlan {
    pub by: [f32; 2],
    lod: usize,
    pub preview: Vec<[u32; 2]>,
    holes: Vec<Range<u32>>,
}

impl DragPlan {
    /// Every group member moves by the same offset, so the first drag's sets `by`; a drag that differs is previewed instead.
    pub fn start(&mut self, drags: &[StrokeDrag], lod: usize) {
        self.lod = lod;
        self.by = drags.first().map_or([0.0; 2], StrokeDrag::shift);
        self.preview.clear();
    }

    /// Hides the layer's dragged strokes from `ranges` and lists the translated ones in `moved`, merging neighbours into runs.
    pub fn layer(
        &mut self,
        doc: &Document,
        layer: LayerId,
        ink: &Ink,
        drags: &[StrokeDrag],
        ranges: &mut Vec<Range<u32>>,
        moved: &mut Vec<Range<u32>>,
    ) {
        moved.clear();
        self.holes.clear();
        let mut selected: Vec<_> = drags.iter().filter(|d| d.layer == layer).collect();
        selected.sort_unstable_by_key(|d| d.index);
        // Physical addresses can differ from both source and paint order.
        // Look up selected ranges only, without visiting every stroke.
        if selected.len() > 1
            && let Some(l) = doc.layers().iter().find(|l| l.id == layer)
        {
            let mut ordered = Vec::with_capacity(selected.len());
            for run in l.paint_order() {
                if let myelin_core::doc::PaintRun::Strokes(r) = run {
                    let start = selected.partition_point(|d| d.index < r.start);
                    let end = selected.partition_point(|d| d.index < r.end);
                    ordered.extend_from_slice(&selected[start..end]);
                }
            }
            selected = ordered;
        }
        for d in selected {
            let Some(hole) = ink.stroke_range(d.index as usize, self.lod) else {
                continue;
            };
            self.holes.push(hole.clone());
            let t = d.shift();
            if d.turn.is_none()
                && d.rect[2] == d.base[2]
                && d.rect[3] == d.base[3]
                && (t[0] - self.by[0]).abs() < 1e-3
                && (t[1] - self.by[1]).abs() < 1e-3
            {
                moved.push(hole);
            } else if let Some(l0) = doc.stroke(layer, d.index) {
                match d.turn {
                    Some(turn) => {
                        // The nib grows evenly, as the stored map draws it.
                        let [a, b, c, e] = turn.linear();
                        let k = (a * e - b * c).abs().sqrt();
                        mapped_records(
                            &l0,
                            |[x, y, r]| {
                                let [x, y] = turn.apply([x, y]);
                                [x, y, r * k]
                            },
                            &mut self.preview,
                        )
                    }
                    None => {
                        mapped_records(&l0, stroke::remap(d.base, d.rect), &mut self.preview)
                    }
                }
            }
        }
        exclude(ranges, &mut self.holes);

        moved.dedup_by(|next, prev| {
            (prev.end == next.start)
                .then(|| prev.end = next.end)
                .is_some()
        });
    }

    pub fn finish(&mut self) {
        if !self.preview.is_empty() {
            self.preview.extend([[0; 2]; 2]);
        }
    }
}

const NO_STROKE: u32 = u32::MAX;

/// Per level, the first uploaded record and its contiguous replacements.
pub type Patches = [Vec<(u32, Vec<[u32; 2]>)>; LEVELS];

#[derive(Default)]
pub struct Ink {
    pub chunks: Vec<Chunk>,
    pub(crate) wide: BTreeMap<u32, Vec<stroke::Sample>>,
    // Empty until a replacement makes physical order differ from stacking.
    by_address: Vec<usize>,
    obsolete: u32,
    splice_revision: u64,
    pub strokes: u32,
    // Tombstones stay in the batches, drawing nothing.
    highlights: [Highlights; LEVELS],
    // Per ink stroke (tombstones included): where it starts at each level; it ends where the next one starts.
    starts: Vec<[u32; LEVELS]>,
    // A trim can stay in its old physical slot. Only shortened slots
    // need explicit live ends. The unused suffix contains zero records.
    trimmed: HashMap<u32, [u32; LEVELS]>,
    // Doc array index -> ink stroke; the doc array shrinks on removal while `starts` keeps tombstones.
    index: Vec<u32>,
    clears: Vec<(usize, Range<u32>)>,
    patches: Patches,
    base: [u32; LEVELS],
    staged: [Vec<[u32; 2]>; LEVELS],
    scratch: Scratch,
    lods: Lods,
    // Layer cursors for `sync`: doc entries added, removal and edit log entries applied, layer epoch.
    seen: u32,
    removed: usize,
    edited: u64,
    epoch: u64,
}

#[derive(Default)]
struct Scratch {
    pts: [Vec<P3>; LEVELS],
    stack: Vec<(usize, usize)>,
}

/// A stroke's coarser levels, packed, and its bounds including radius.
#[derive(Default)]
struct Lods {
    levels: [Vec<[u32; 2]>; LEVELS - 1],
    min: [f32; 2],
    max: [f32; 2],
    // Per level, whether this highlighter stroke covers itself and needs the highlight passes; see `self_overlaps`.
    overlaps: [bool; LEVELS],
}

impl Lods {
    fn bounds(&mut self, pts: impl Iterator<Item = P3>) {
        (self.min, self.max) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in pts {
            for a in 0..2 {
                self.min[a] = self.min[a].min(p[a] - p[2]);
                self.max[a] = self.max[a].max(p[a] + p[2]);
            }
        }
    }

    fn build(&mut self, l0: &[[u32; 2]], s: &mut Scratch) {
        let color = unpack(l0[0]).1;
        self.levels.iter_mut().for_each(Vec::clear);
        // Each dash is simplified alone, or a zoomed-out dashed line would join up.
        for run in l0.chunk_by(|_, next| unpack(*next).2) {
            s.pts[0].clear();
            s.pts[0].extend(run.iter().map(|w| unpack(*w).0));
            for k in 1..LEVELS {
                let mut out = std::mem::take(&mut s.pts[k]);
                rdp(&s.pts[k - 1], TOL[k - 1], &mut out, &mut s.stack);
                self.levels[k - 1]
                    .extend(out.iter().enumerate().map(|(i, p)| pack(*p, color, i > 0)));
                s.pts[k] = out;
            }
        }
        self.bounds(l0.iter().map(|w| unpack(*w).0));
        // Each level is checked, as simplifying can fold a stroke that wasn't.
        let highlight = is_highlight(l0[0]);
        self.overlaps = std::array::from_fn(|k| {
            highlight && self_overlaps(if k == 0 { l0 } else { &self.levels[k - 1] })
        });
    }
}

fn fit(words: &[[u32; 2]], len: usize, mut tolerance: f32) -> Vec<[u32; 2]> {
    let points: Vec<P3> = words.iter().map(|w| unpack(*w).0).collect();
    let color = unpack(words[0]).1;
    let (mut out, mut stack) = (Vec::new(), Vec::new());
    loop {
        tolerance *= 2.0;
        rdp(&points, tolerance, &mut out, &mut stack);
        if out.len() <= len {
            return out
                .iter()
                .enumerate()
                .map(|(i, p)| pack(*p, color, i > 0))
                .collect();
        }
    }
}

// Bounds the per-batch Lods held at once while building in parallel.
const BATCH: usize = 4096;
const PAR_MIN: usize = 64;

impl Ink {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Brings the ink up to date with `layer`, rebuilding when its epoch changed; GPU state built from the old ink is stale then.
    pub fn sync(&mut self, doc: &Document, layer: &Layer) {
        if self.epoch != layer.epoch()
            || layer.edits_since(self.edited).is_none()
            || (self.splice_revision != layer.splice_revision() && !self.rechunk(doc, layer))
        {
            *self = Ink {
                epoch: layer.epoch(),
                ..Ink::default()
            };
        }
        for &i in layer.removed().iter().skip(self.removed) {
            self.drop_slot(i);
            self.seen -= (i < self.seen) as u32;
        }
        // Resolve after deletions so several edits between frames address the
        // surviving stroke. Appends already carry their current properties.
        if self.seen > 0
            && let Some(ids) = layer.edits_since(self.edited)
            && !ids.is_empty()
        {
            let mut indices: Vec<_> = ids
                .iter()
                .filter_map(|&id| layer.stroke_index(id))
                .filter(|&i| i < self.seen)
                .collect();
            indices.sort_unstable();
            indices.dedup();
            let edits = indices
                .iter()
                .map(|&i| (i, doc.display_stroke(layer.id, i)));
            if !self.patch_edits(edits) {
                // A larger LOD no longer fits its old slot.
                *self = Ink {
                    epoch: layer.epoch(),
                    ..Ink::default()
                };
            }
        }
        self.splice_revision = layer.splice_revision();
        self.removed = layer.removed().len();
        self.edited = layer.edit_cursor();
        if layer.strokes() > self.seen {
            self.append(self.seen, layer.stroke_display_from(self.seen));
            self.seen = layer.strokes();
        }
    }

    /// Makes the strokes those of `want`, given what it `have`: each an id and a mark that changes with its look.
    // ponytail: a stroke put between others rebuilds them all; place it out of order if cutting a heavily inked page lags.
    pub(crate) fn follow(
        &mut self,
        have: &mut Vec<(Id, u64)>,
        want: Vec<(Id, u64)>,
        geometry: impl Fn(Id) -> Option<stroke::Geometry>,
    ) {
        let kept: HashSet<Id> = want.iter().map(|w| w.0).collect();
        for i in (0..have.len())
            .rev()
            .filter(|&i| !kept.contains(&have[i].0))
        {
            self.drop_slot(i as u32);
        }
        have.retain(|h| kept.contains(&h.0));
        let in_order =
            have.len() <= want.len() && have.iter().zip(&want).all(|(h, w)| h.0 == w.0);
        let edits: Vec<_> = (0u32..)
            .zip(have.iter().zip(&want))
            .filter(|(_, (h, w))| h.1 != w.1)
            .map(|(i, (_, w))| (i, geometry(w.0)))
            .collect();
        if !in_order || edits.len() * 2 > have.len() || !self.patch_edits(edits) {
            *self = Self::default();
            have.clear();
        }
        let new = have.len();
        self.append(new as u32, want[new..].iter().map(|w| geometry(w.0)));
        *have = want;
    }

    fn append(&mut self, from: u32, entries: impl Iterator<Item = Option<stroke::Geometry>>) {
        let entries: Vec<_> = entries
            .enumerate()
            .map(|(i, geometry)| match geometry {
                Some(stroke::Geometry::Packed(words)) => Some(words),
                Some(stroke::Geometry::Wide(samples)) => {
                    self.wide.insert(from + i as u32, samples);
                    None
                }
                None => None,
            })
            .collect();
        self.extend(&entries.iter().map(Option::as_deref).collect::<Vec<_>>());
    }

    fn drop_slot(&mut self, i: u32) {
        self.remove(i as usize);
        let tail = self.wide.split_off(&i);
        self.wide.extend(
            tail.into_iter()
                .filter_map(|(index, samples)| (index > i).then(|| (index - 1, samples))),
        );
    }

    fn patch_edits(
        &mut self,
        edits: impl IntoIterator<Item = (u32, Option<stroke::Geometry>)>,
    ) -> bool {
        let mut records = Vec::new();
        for (index, geometry) in edits {
            match geometry {
                Some(stroke::Geometry::Packed(words)) => {
                    if self.wide.contains_key(&index) {
                        return false;
                    }
                    records.push((index, words));
                }
                Some(stroke::Geometry::Wide(samples)) => {
                    if self.slot_range(index as usize, 0).is_some() {
                        return false;
                    }
                    self.wide.insert(index, samples);
                }
                None => {
                    if self.slot_range(index as usize, 0).is_some() {
                        return false;
                    }
                    self.wide.remove(&index);
                }
            }
        }
        #[cfg(not(target_family = "wasm"))]
        if records.len() >= PAR_MIN {
            use rayon::prelude::*;
            for batch in records.chunks(BATCH) {
                let levels: Vec<_> = batch
                    .par_iter()
                    .map_init(Scratch::default, |scratch, (_, points)| {
                        let mut lods = Lods::default();
                        lods.build(points, scratch);
                        lods
                    })
                    .collect();
                for ((i, points), lods) in batch.iter().zip(&levels) {
                    if !self.patch(*i as usize, points, lods) {
                        return false;
                    }
                }
            }
            return true;
        }
        let mut lods = std::mem::take(&mut self.lods);
        for (i, points) in records {
            lods.build(&points, &mut self.scratch);
            if !self.patch(i as usize, &points, &lods) {
                return false;
            }
        }
        self.lods = lods;
        true
    }

    fn patch(&mut self, index: usize, points: &[[u32; 2]], lods: &Lods) -> bool {
        let mut ends = [0; LEVELS];
        let mut shortened = false;
        for k in 0..LEVELS {
            let Some(range) = self.slot_range(index, k) else {
                return false;
            };
            let mut words = if k == 0 { points } else { &lods.levels[k - 1] };
            // ponytail: a thicker stroke can keep more vertices than its coarse slot holds; it is
            // simplified harder until the next rebuild, rather than rebuilding the layer now.
            let fitted;
            if range.len() < words.len() {
                // `fit` joins what it is given, so a broken stroke is rebuilt instead.
                let broken = words.iter().skip(1).any(|w| !unpack(*w).2);
                if k == 0 || range.len() < 2 || broken {
                    return false;
                }
                fitted = fit(words, range.len(), TOL[k - 1]);
                words = &fitted;
            }
            let pad = range.len() - words.len();
            shortened |= pad != 0;
            ends[k] = range.start + words.len() as u32;
            if k == 0 {
                let slot = self.chunk_at(range.start);
                let chunk = &mut self.chunks[slot];
                for a in 0..2 {
                    chunk.min[a] = chunk.min[a].min(lods.min[a]);
                    chunk.max[a] = chunk.max[a].max(lods.max[a]);
                }
            }
            if let Some(start) = range.start.checked_sub(self.base[k]) {
                self.staged[k][start as usize..start as usize + words.len()]
                    .copy_from_slice(words);
                let end = start as usize + words.len();
                self.staged[k][end..end + pad].fill([0; 2]);
            } else {
                let patches = &mut self.patches[k];
                if let Some((start, run)) = patches.last_mut()
                    && *start + run.len() as u32 == range.start
                {
                    run.extend_from_slice(words);
                } else {
                    patches.push((range.start, words.to_vec()));
                }
                if pad != 0 {
                    let (_, run) = patches.last_mut().unwrap();
                    run.resize(run.len() + pad, [0; 2]);
                }
            }
            self.highlights[k].replace(range, lods.overlaps[k]);
        }
        let slot = self.index[index];
        if shortened {
            self.trimmed.insert(slot, ends);
        } else {
            self.trimmed.remove(&slot);
        }
        true
    }

    pub fn take_patches(&mut self) -> Patches {
        std::mem::take(&mut self.patches)
    }

    pub fn highlights(&self, k: usize) -> &Highlights {
        &self.highlights[k]
    }

    pub fn add(&mut self, l0: &[[u32; 2]]) {
        if l0.is_empty() {
            return;
        }
        let mut lods = std::mem::take(&mut self.lods);
        lods.build(l0, &mut self.scratch);
        self.push(l0, &lods);
        self.lods = lods;
    }

    /// `None` entries are malformed doc entries, kept aligned like `skip`.
    pub fn extend(&mut self, entries: &[Option<&[[u32; 2]]>]) {
        // Rayon's dispatch costs more than it saves on small batches, e.g. per-frame appends while drawing.
        // ponytail: wasm builds sequentially; render runs on the browser main thread, where rayon's blocking wait traps. Parallelize by building on workers and applying results on a later frame.
        if cfg!(target_family = "wasm") || entries.len() < PAR_MIN {
            for e in entries {
                match e {
                    Some(l0) => self.add(l0),
                    None => self.skip(),
                }
            }
            return;
        }
        #[cfg(not(target_family = "wasm"))]
        for batch in entries.chunks(BATCH) {
            use rayon::prelude::*;
            let lods: Vec<Option<Lods>> = batch
                .par_iter()
                .map_init(Scratch::default, |s, e| {
                    e.filter(|l0| !l0.is_empty()).map(|l0| {
                        let mut l = Lods::default();
                        l.build(l0, s);
                        l
                    })
                })
                .collect();
            for (e, l) in batch.iter().zip(&lods) {
                match (e, l) {
                    (Some(l0), Some(l)) => self.push(l0, l),
                    (Some(_), None) => {}
                    (None, _) => self.skip(),
                }
            }
        }
    }

    fn push(&mut self, l0: &[[u32; 2]], lods: &Lods) {
        let (min, max) = (lods.min, lods.max);
        let at: [u32; LEVELS] = std::array::from_fn(|k| self.total(k));
        self.index.push(self.starts.len() as u32);
        self.starts.push(at);
        let open = match self.chunks.last() {
            Some(c) => {
                let grown = |a: usize| max[a].max(c.max[a]) - min[a].min(c.min[a]);
                c.ranges[0].end == at[0]
                    && c.ranges[0].len() as u32 + l0.len() as u32 <= MAX_CHUNK_POINTS
                    && grown(0) <= MAX_CHUNK_EXTENT
                    && grown(1) <= MAX_CHUNK_EXTENT
            }
            None => false,
        };
        if !open {
            if !self.by_address.is_empty() {
                self.by_address.push(self.chunks.len());
            }
            self.chunks.push(Chunk {
                min,
                max,
                ranges: at.map(|a| a..a),
            });
        }
        let chunk = self.chunks.last_mut().unwrap();
        for a in 0..2 {
            chunk.min[a] = chunk.min[a].min(min[a]);
            chunk.max[a] = chunk.max[a].max(max[a]);
        }
        self.staged[0].extend_from_slice(l0);
        for k in 1..LEVELS {
            self.staged[k].extend_from_slice(&lods.levels[k - 1]);
        }
        for k in 0..LEVELS {
            chunk.ranges[k].end = self.base[k] + self.staged[k].len() as u32;
        }
        // A highlight that can't cover a pixel twice draws like any ink.
        for k in (0..LEVELS).filter(|&k| lods.overlaps[k]) {
            let r = at[k]..self.total(k);
            self.highlights[k].push(r, [min[0], min[1], max[0], max[1]]);
        }
        self.strokes += 1;
    }

    /// Keeps `index` aligned with a doc entry that has no ink (malformed).
    pub fn skip(&mut self) {
        self.index.push(NO_STROKE);
    }

    pub fn stroke_range(&self, doc_index: usize, k: usize) -> Option<Range<u32>> {
        let mut range = self.slot_range(doc_index, k)?;
        if let Some(ends) = self.trimmed.get(&self.index[doc_index]) {
            range.end = ends[k];
        }
        Some(range)
    }

    fn slot_range(&self, doc_index: usize, k: usize) -> Option<Range<u32>> {
        let s = *self.index.get(doc_index)? as usize;
        let start = self.starts.get(s)?[k];
        Some(
            start
                ..self
                    .starts
                    .get(s + 1)
                    .map_or_else(|| self.total(k), |n| n[k]),
        )
    }

    /// Zeroed records have cont = false, so the shader draws nothing for segments ending in them and neighbours are unaffected.
    // ponytail: tombstoned records keep their GPU memory until the next full rebuild; compact when waste passes a threshold.
    pub fn remove(&mut self, doc_index: usize) {
        let ranges: Vec<_> = (0..LEVELS)
            .filter_map(|k| Some((k, self.stroke_range(doc_index, k)?)))
            .collect();
        if doc_index < self.index.len() {
            self.trimmed.remove(&self.index.remove(doc_index));
        }
        for (k, r) in ranges {
            match r.start.checked_sub(self.base[k]) {
                Some(s) => {
                    self.staged[k][s as usize..(s + r.len() as u32) as usize].fill([0; 2])
                }
                None => self.clear(k, r),
            }
        }
    }

    // A selection is removed highest first, so its ranges join the one just before them at their level; one GPU fill per run.
    fn clear(&mut self, k: usize, r: Range<u32>) {
        match self.clears.iter_mut().rev().take(LEVELS).find(|c| c.0 == k) {
            Some(c) if c.1.start == r.end => c.1.start = r.start,
            Some(c) if c.1.end == r.start => c.1.end = r.end,
            _ => self.clears.push((k, r)),
        }
    }

    pub fn take_clears(&mut self) -> Vec<(usize, Range<u32>)> {
        std::mem::take(&mut self.clears)
    }

    pub fn total(&self, k: usize) -> u32 {
        self.base[k] + self.staged[k].len() as u32
    }

    pub fn staged(&self, k: usize) -> (u32, &[[u32; 2]]) {
        (self.base[k], &self.staged[k])
    }

    pub fn clear_staged(&mut self) {
        for k in 0..LEVELS {
            self.base[k] += self.staged[k].len() as u32;
            self.staged[k].clear();
            if self.staged[k].capacity() > 1 << 16 {
                self.staged[k] = Vec::new();
            }
        }
    }
}

/// Ends with two zero records: the shader reads i+1 and i+2. `dashed` is the pen size when dashing.
pub fn live_records<'a>(
    points: impl Iterator<Item = &'a P3>,
    color: u8,
    dashed: Option<f32>,
    out: &mut Vec<[u32; 2]>,
) {
    out.clear();
    let mut pts: Vec<P3> = points.copied().collect();
    dedupe(&mut pts);
    match dashed {
        Some(size) => {
            let (on, off) = stroke::dash_pattern(size);
            out.extend(stroke::pack_dashed(&stroke::dash(&pts, on, off), color));
        }
        None => out.extend(stroke::pack_stroke(&pts, color)),
    }
    if !out.is_empty() {
        out.extend([[0; 2]; 2]);
    }
}

/// Whether drawing one stroke's `records` segment by segment would visibly cover pixels twice. The band, out to its AA
/// fringe L = r + 1, folds where ink.wgsl's spline turns at a radius R < L, doubling ½(L - R)² per radian turned; one
/// unbroken fold past 3 square units shows (measured: clean renders stay under 1.5, visible folds start near 6, also at
/// zoom 4). Otherwise the band only meets itself where parts at least πr apart along it (a U-turn at radius r) come within 2r.
// ponytail: the fringe is 1 unit at zoom 1; zoomed out it is wider, so near-limit turns may double-blend a faint fringe. Radius is the stroke's widest, exact for the fixed-width highlighter.
pub fn self_overlaps(records: &[[u32; 2]]) -> bool {
    let pts: Vec<[f32; 2]> = records
        .iter()
        .map(|w| unpack(*w).0)
        .map(|p| [p[0], p[1]])
        .collect();
    let r = records.iter().fold(0.0f32, |m, w| m.max(unpack(*w).0[2]));
    if pts.len() < 3 || r <= 0.0 {
        return false;
    }
    let cont = |i: usize| unpack(records[i]).2;
    let (add, sub, mul) = (
        |a: [f32; 2], b: [f32; 2]| [a[0] + b[0], a[1] + b[1]],
        |a: [f32; 2], b: [f32; 2]| [a[0] - b[0], a[1] - b[1]],
        |a: [f32; 2], k: f32| [a[0] * k, a[1] * k],
    );
    let dist = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    // Same tangent as ink.wgsl's `cr_tangent`.
    let tangent = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        let (da, dc) = (dist(a, b).sqrt().max(1e-3), dist(b, c).sqrt().max(1e-3));
        add(
            sub(mul(sub(b, a), 1.0 / da), mul(sub(c, a), 1.0 / (da + dc))),
            mul(sub(c, b), 1.0 / dc),
        )
    };
    let limit = r + 1.0;
    let mut folded = 0.0f32;
    for i in 0..pts.len() - 1 {
        if !cont(i + 1) {
            continue;
        }
        let (p1, p2) = (pts[i], pts[i + 1]);
        let p0 = if i > 0 && cont(i) {
            pts[i - 1]
        } else {
            sub(mul(p1, 2.0), p2)
        };
        let p3 = if i + 2 < pts.len() && cont(i + 2) {
            pts[i + 2]
        } else {
            sub(mul(p2, 2.0), p1)
        };
        let d1 = dist(p1, p2).sqrt();
        let (m1, m2) = (mul(tangent(p0, p1, p2), d1), mul(tangent(p1, p2, p3), d1));
        // Turn between tangents at k/16, so a reversal concentrated at a point isn't stepped over; radius = chord / turn.
        const SAMPLES: usize = 16;
        let weigh = |w: [f32; 4]| {
            add(
                add(mul(p1, w[0]), mul(m1, w[1])),
                add(mul(p2, w[2]), mul(m2, w[3])),
            )
        };
        let at = |t: f32| {
            let (t2, t3) = (t * t, t * t * t);
            let pos = weigh([
                2.0 * t3 - 3.0 * t2 + 1.0,
                t3 - 2.0 * t2 + t,
                3.0 * t2 - 2.0 * t3,
                t3 - t2,
            ]);
            (
                pos,
                weigh([
                    6.0 * t2 - 6.0 * t,
                    3.0 * t2 - 4.0 * t + 1.0,
                    6.0 * t - 6.0 * t2,
                    3.0 * t2 - 2.0 * t,
                ]),
            )
        };
        let (mut pos, mut tan) = at(0.0);
        for k in 1..=SAMPLES {
            let (p, d) = at(k as f32 / SAMPLES as f32);
            if d == [0.0; 2] {
                continue;
            }
            let turn = (tan[0] * d[1] - tan[1] * d[0])
                .atan2(tan[0] * d[0] + tan[1] * d[1])
                .abs();
            let radius = dist(pos, p) / turn;
            if radius < limit {
                folded += 0.5 * (limit - radius).powi(2) * turn;
                if folded > 3.0 {
                    return true;
                }
            } else {
                folded = 0.0;
            }
            (pos, tan) = (p, d);
        }
    }
    let mut arc = vec![0.0f32; pts.len()];
    for i in 1..pts.len() {
        arc[i] = arc[i - 1] + dist(pts[i - 1], pts[i]);
    }
    let reach = 2.1 * r;
    let mut segs: Vec<(f32, usize)> = (0..pts.len() - 1)
        .filter(|&i| cont(i + 1))
        .map(|i| (pts[i][0].min(pts[i + 1][0]), i))
        .collect();
    segs.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    for (n, &(_, i)) in segs.iter().enumerate() {
        let max_x = pts[i][0].max(pts[i + 1][0]) + reach;
        for &(_, j) in segs[n + 1..].iter().take_while(|s| s.0 <= max_x) {
            let (lo, hi) = (i.min(j), i.max(j));
            if arc[hi] - arc[lo + 1] >= std::f32::consts::PI * r
                && segment_distance([pts[lo], pts[lo + 1]], [pts[hi], pts[hi + 1]]) < reach
            {
                return true;
            }
        }
    }
    false
}

fn segment_distance(p: [[f32; 2]; 2], q: [[f32; 2]; 2]) -> f32 {
    let orient = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let crosses = |p: [[f32; 2]; 2], q: [[f32; 2]; 2]| {
        orient(p[0], p[1], q[0]) * orient(p[0], p[1], q[1]) < 0.0
    };
    if crosses(p, q) && crosses(q, p) {
        return 0.0;
    }
    let to_segment = |x: [f32; 2], [a, b]: [[f32; 2]; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((x[0] - a[0]) * dx + (x[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (x[0] - a[0] - t * dx).hypot(x[1] - a[1] - t * dy)
    };
    to_segment(p[0], q)
        .min(to_segment(p[1], q))
        .min(to_segment(q[0], p))
        .min(to_segment(q[1], p))
}

fn is_highlight(w: [u32; 2]) -> bool {
    stroke::is_highlight(unpack(w).1)
}

/// Ascending record ranges of highlighter batches: consecutive strokes whose bounds miss each other, so one set of draws never blends them over themselves.
#[derive(Default)]
pub struct Highlights {
    runs: Vec<Range<u32>>,
    union: [f32; 4],
}

impl Highlights {
    // Moving an otherwise unchanged highlighter can make it intersect
    // its old batch. Isolate that stroke and preserve both neighbors.
    fn replace(&mut self, r: Range<u32>, overlaps: bool) {
        let mut i = self.runs.partition_point(|b| b.end <= r.start);
        if let Some(batch) = self.runs.get(i).cloned().filter(|b| b.start < r.end) {
            if overlaps && batch == r {
                if i + 1 == self.runs.len() {
                    self.union = [f32::MIN, f32::MIN, f32::MAX, f32::MAX];
                }
                return;
            }
            self.runs.remove(i);
            if batch.start < r.start {
                self.runs.insert(i, batch.start..r.start);
                i += 1;
            }
            if r.end < batch.end {
                self.runs.insert(i, r.end..batch.end);
            }
        } else if !overlaps {
            return;
        }
        if overlaps {
            self.runs.insert(i, r);
        }
        // The last batch may have changed. Force the next append to start a fresh one.
        self.union = [f32::MIN, f32::MIN, f32::MAX, f32::MAX];
    }

    pub fn push(&mut self, r: Range<u32>, b: [f32; 4]) {
        let u = self.union;
        let apart = b[2] < u[0] || b[0] > u[2] || b[3] < u[1] || b[1] > u[3];
        match self.runs.last_mut() {
            Some(last) if last.end == r.start && apart => {
                last.end = r.end;
                self.union = [
                    u[0].min(b[0]),
                    u[1].min(b[1]),
                    u[2].max(b[2]),
                    u[3].max(b[3]),
                ];
            }
            _ => {
                self.runs.push(r);
                self.union = b;
            }
        }
    }

    pub fn rebuild(&mut self, records: &[[u32; 2]]) {
        self.runs.clear();
        let mut i = 0;
        while i < records.len() {
            let n = 1 + records[i + 1..]
                .iter()
                .take_while(|w| unpack(**w).2)
                .count();
            if is_highlight(records[i]) {
                self.push(i as u32..(i + n) as u32, stroke::bounds(&records[i..i + n]));
            }
            i += n;
        }
    }

    pub fn covers(&self, r: &Range<u32>) -> bool {
        self.runs
            .get(self.runs.partition_point(|b| b.end <= r.start))
            .is_some_and(|b| b.start <= r.start && r.end <= b.end)
    }

    /// The consecutive pieces of `range` in order, each flagged true when it is a batch clipped to `range`.
    pub fn split(&self, range: Range<u32>) -> impl Iterator<Item = (Range<u32>, bool)> + '_ {
        let runs = if range.is_empty() {
            &[][..]
        } else {
            &self.runs[self.runs.partition_point(|h| h.end <= range.start)..]
        };
        let mut batches = runs.iter().take_while(move |h| h.start < range.end);
        let (mut at, end) = (range.start, range.end);
        let mut queued = None;
        std::iter::from_fn(move || {
            if let Some(b) = queued.take() {
                return Some((b, true));
            }
            match batches.next() {
                Some(h) => {
                    let b = h.start.max(range.start)..h.end.min(end);
                    let gap = at..b.start;
                    at = b.end;
                    if gap.is_empty() {
                        Some((b, true))
                    } else {
                        queued = Some(b);
                        Some((gap, false))
                    }
                }
                None => {
                    let gap = at..end;
                    at = end;
                    (!gap.is_empty()).then_some((gap, false))
                }
            }
        })
    }
}

/// Appends `l0` mapped through `map` (see `stroke::remap`) for the drag preview; the caller ends the records with two zero words.
pub fn mapped_records(l0: &[[u32; 2]], map: impl Fn(P3) -> P3, out: &mut Vec<[u32; 2]>) {
    out.extend(l0.iter().map(|w| {
        let (p, color, cont) = unpack(*w);
        pack(map(p), color, cont)
    }));
}

impl Ink {
    fn chunk_at(&self, start: u32) -> usize {
        if self.by_address.is_empty() {
            self.chunks.partition_point(|c| c.ranges[0].end <= start)
        } else {
            self.by_address[self
                .by_address
                .partition_point(|&i| self.chunks[i].ranges[0].end <= start)]
        }
    }

    // Replacement records append physically, but take the retired chunks'
    // place in draw order. Fall back to a fresh projection for a missed batch.
    fn rechunk(&mut self, doc: &Document, layer: &Layer) -> bool {
        if self.splice_revision + 1 != layer.splice_revision()
            || self.removed != layer.removed().len()
            || self.seen == 0
            || !self.wide.is_empty()
        {
            return false;
        }
        struct Region {
            chunks: Range<usize>,
            old: Range<usize>,
            delta: isize,
        }
        let mut regions: Vec<Region> = Vec::new();
        let slot = |i| self.slot_range(i, 0).map(|r| r.start);
        for splice in layer.splices() {
            let Some(first) = slot(splice.old.start) else {
                return false;
            };
            let Some(last) = slot(splice.old.end - 1) else {
                return false;
            };
            let lo = self.chunk_at(first);
            let hi = self.chunk_at(last);
            let delta = splice.count as isize - splice.old.len() as isize;
            let mut end = splice.old.end;
            while slot(end).is_some_and(|s| self.chunks[hi].ranges[0].contains(&s)) {
                end += 1;
            }
            // A skipped slot has no address. It may hide more live slots
            // in this same chunk, so its boundary is ambiguous.
            if end < self.index.len() && slot(end).is_none() {
                return false;
            }
            if let Some(prev) = regions.last_mut()
                && prev.chunks.end > lo
            {
                prev.chunks.end = hi + 1;
                prev.old.end = end;
                prev.delta += delta;
            } else {
                let mut start = splice.old.start;
                while start > 0
                    && slot(start - 1).is_some_and(|s| self.chunks[lo].ranges[0].contains(&s))
                {
                    start -= 1;
                }
                if start > 0 && slot(start - 1).is_none() {
                    return false;
                }
                regions.push(Region {
                    chunks: lo..hi + 1,
                    old: start..end,
                    delta,
                });
            }
        }
        let mut shift = 0isize;
        let mut chunk_shift = 0isize;
        self.by_address.clear();
        for region in regions {
            let start = region.old.start.checked_add_signed(shift).unwrap();
            let old_end = region.old.end.checked_add_signed(shift).unwrap();
            shift += region.delta;
            let end = region.old.end.checked_add_signed(shift).unwrap();
            if end > layer.strokes() as usize {
                return false;
            }
            let from = region.chunks.start.checked_add_signed(chunk_shift).unwrap();
            let to = from + region.chunks.len();
            for c in &self.chunks[from..to] {
                self.obsolete += c.ranges[0].len() as u32;
            }
            if self.obsolete > MAX_CHUNK_POINTS && self.obsolete > self.total(0) / 2 {
                return false;
            }
            let mut ordered = std::mem::take(&mut self.chunks);
            let before = self.index.len();
            let mut records = Vec::with_capacity(end - start);
            for i in start..end {
                match doc.display_stroke(layer.id, i as u32) {
                    Some(stroke::Geometry::Wide(_)) => return false,
                    Some(stroke::Geometry::Packed(words)) => records.push(Some(words)),
                    None => records.push(None),
                }
            }
            self.extend(&records.iter().map(Option::as_deref).collect::<Vec<_>>());
            let replacement = self.index.split_off(before);
            for old in self.index.splice(start..old_end, replacement) {
                self.trimmed.remove(&old);
            }
            chunk_shift += self.chunks.len() as isize - region.chunks.len() as isize;
            ordered.splice(from..to, self.chunks.drain(..));
            self.chunks = ordered;
        }
        self.by_address.extend(0..self.chunks.len());
        self.by_address
            .sort_unstable_by_key(|&i| self.chunks[i].ranges[0].start);
        self.seen = self.index.len() as u32;
        true
    }
}

impl Ink {
    /// Append visible records for a logical run. Only look up its two ends.
    /// Replacement chunks are ordered logically even when the GPU addresses wrap.
    pub fn visible_run(
        &self,
        slots: Range<u32>,
        k: usize,
        min: [f32; 2],
        max: [f32; 2],
        out: &mut Vec<Range<u32>>,
    ) {
        if slots.start == 0 && slots.end as usize == self.index.len() && out.is_empty() {
            visible_ranges(&self.chunks, k, min, max, out);
            return;
        }
        let mut indices = slots
            .map(|i| i as usize)
            .filter(|&i| self.index.get(i).is_some_and(|&s| s != NO_STROKE));
        let Some(first) = indices.next() else { return };
        let last = indices.next_back().unwrap_or(first);
        let lo = self.chunk_at(self.slot_range(first, 0).unwrap().start);
        let hi = self.chunk_at(self.slot_range(last, 0).unwrap().start);
        for i in lo..=hi {
            let c = &self.chunks[i];
            if c.max[0] < min[0] || c.min[0] > max[0] || c.max[1] < min[1] || c.min[1] > max[1]
            {
                continue;
            }
            let mut r = c.ranges[k].clone();
            if i == lo {
                r.start = self.slot_range(first, k).unwrap().start;
            }
            if i == hi {
                r.end = self.slot_range(last, k).unwrap().end;
            }
            match out.last_mut() {
                Some(prev) if prev.end == r.start => prev.end = r.end,
                _ => out.push(r),
            }
        }
    }
}

impl DragPlan {
    pub fn exclude_dragged(&self, ranges: &mut Vec<Range<u32>>) {
        if !self.holes.is_empty() {
            exclude_sorted(ranges, &self.holes);
        }
    }
}

#[cfg(test)]
mod outliers {
    use super::*;

    #[test]
    fn upload_projection_keeps_wide_records_and_both_adjacent_packed_slots() {
        let mut doc = Document::new();
        let layer = doc.add_layer();
        let normal = stroke::pack_stroke(&[[0., 0., 2.], [10., 0., 2.]], 1);
        doc.add_stroke(layer, &normal);
        let wide = stroke::from_pen_points(
            &[[150_000.5, 0.25, 100.25], [150_100.5, 0.25, 100.25]],
            3,
            None,
        )
        .unwrap();
        doc.add_stroke_geometry(layer, &wide).unwrap();
        doc.add_stroke(layer, &normal);
        let mut ink = Ink::default();
        ink.sync(&doc, &doc.layers()[0]);
        assert_eq!(ink.stroke_range(0, 0).unwrap().len(), 2);
        assert!(ink.stroke_range(1, 0).is_none());
        assert_eq!(ink.stroke_range(2, 0).unwrap().len(), 2);
        let [x, y, radius, flags] = ink.wide[&1][1].gpu_words();
        assert_eq!(
            [x, y, radius].map(f32::from_bits),
            [150_100.5, 0.25, 100.25]
        );
        assert_eq!(flags, 3 | 256);
        doc.remove_stroke(layer, 0);
        ink.sync(&doc, &doc.layers()[0]);
        assert_eq!(ink.wide.keys().copied().collect::<Vec<_>>(), [0]);
        assert_eq!(ink.stroke_range(1, 0).unwrap().len(), 2);
    }
}

#[cfg(test)]
mod following {
    use super::*;

    #[test]
    fn followed_strokes_match_their_source_after_any_change() {
        let mut seed = 7u32;
        let mut roll = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % n
        };
        let look = |mark: u64| {
            let wide = if mark.is_multiple_of(11) { 1e6 } else { 0. };
            let n = 2 + mark as usize % 9;
            let points = (0..n).map(|i| stroke::Sample {
                point: [
                    wide + (i * 40) as f32,
                    ((mark * 7 + i as u64 * 31) % 90) as f32,
                    2.,
                ],
                color: 1,
                connected: i > 0,
            });
            (!mark.is_multiple_of(13))
                .then(|| stroke::Geometry::from_samples(points.collect()).unwrap())
        };
        let (mut ink, mut have) = (Ink::default(), Vec::new());
        let mut gpu: [Vec<[u32; 2]>; LEVELS] = Default::default();
        let mut want: Vec<(Id, u64)> = Vec::new();
        let (mut mark, mut patched) = (0, 0);
        for _ in 0..600 {
            mark += 1;
            let at = roll(want.len() + 1);
            match roll(8) {
                0 => want.insert(at, (Id::new(), mark)),
                1 | 2 if at < want.len() => drop(want.remove(at)),
                3 | 4 if at < want.len() => want[at].1 = mark,
                5 if at < want.len() => want.swap(at, 0),
                _ => want.push((Id::new(), mark)),
            }
            let looks: HashMap<_, _> = want.iter().copied().collect();
            ink.follow(&mut have, want.clone(), |id| look(looks[&id]));

            for (k, patches) in ink.take_patches().into_iter().enumerate() {
                let (base, staged) = ink.staged(k);
                gpu[k].truncate(base as usize);
                assert_eq!(gpu[k].len(), base as usize);
                gpu[k].extend_from_slice(staged);
                patched += patches.len();
                for (start, words) in patches {
                    gpu[k][start as usize..][..words.len()].copy_from_slice(&words);
                }
            }
            for (k, r) in ink.take_clears() {
                gpu[k][r.start as usize..r.end as usize].fill([0; 2]);
            }
            ink.clear_staged();

            for (i, &(_, mark)) in want.iter().enumerate() {
                let drawn = ink
                    .stroke_range(i, 0)
                    .map(|r| gpu[0][r.start as usize..r.end as usize].to_vec());
                let wide = ink.wide.get(&(i as u32)).cloned();
                match look(mark) {
                    Some(stroke::Geometry::Packed(words)) => {
                        assert_eq!((drawn, wide), (Some(words), None))
                    }
                    Some(stroke::Geometry::Wide(samples)) => {
                        assert_eq!((drawn, wide), (None, Some(samples)))
                    }
                    None => assert_eq!((drawn, wide), (None, None)),
                }
            }
        }
        assert!(patched > 0);
    }
}
