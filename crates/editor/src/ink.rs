use std::ops::Range;

use myelin_core::doc::{Document, Layer};
use myelin_core::stroke::{self, P3, dedupe, pack, rdp, unpack};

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
    (0..LEVELS).rev().find(|&k| zoom <= SWITCH_ZOOM[k]).unwrap_or(0)
}

pub fn visible_ranges(chunks: &[Chunk], k: usize, min: [f32; 2], max: [f32; 2], out: &mut Vec<Range<u32>>) {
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

/// Removes `hole` from every range, keeping the rest in order.
pub fn exclude(ranges: &mut Vec<Range<u32>>, hole: Range<u32>) {
    for r in std::mem::take(ranges) {
        if r.end <= hole.start || r.start >= hole.end {
            ranges.push(r);
            continue;
        }
        if r.start < hole.start {
            ranges.push(r.start..hole.start);
        }
        if r.end > hole.end {
            ranges.push(hole.end..r.end);
        }
    }
}

const NO_STROKE: u32 = u32::MAX;

#[derive(Default)]
pub struct Ink {
    pub chunks: Vec<Chunk>,
    pub strokes: u32,
    // Per ink stroke (tombstones included): where it starts at each level; it ends where the next one starts.
    starts: Vec<[u32; LEVELS]>,
    // Doc array index -> ink stroke; the doc array shrinks on removal while `starts` keeps tombstones.
    index: Vec<u32>,
    clears: Vec<(usize, Range<u32>)>,
    base: [u32; LEVELS],
    staged: [Vec<[u32; 2]>; LEVELS],
    scratch: Scratch,
    lods: Lods,
    // Layer cursors for `sync`: doc entries added, removal log entries applied, layer epoch.
    seen: u32,
    removed: usize,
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
}

impl Lods {
    fn build(&mut self, l0: &[[u32; 2]], s: &mut Scratch) {
        let color = unpack(l0[0]).1;
        s.pts[0].clear();
        s.pts[0].extend(l0.iter().map(|w| unpack(*w).0));
        for k in 1..LEVELS {
            let mut out = std::mem::take(&mut s.pts[k]);
            rdp(&s.pts[k - 1], TOL[k - 1], &mut out, &mut s.stack);
            s.pts[k] = out;
        }
        (self.min, self.max) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in &s.pts[0] {
            for a in 0..2 {
                self.min[a] = self.min[a].min(p[a] - p[2]);
                self.max[a] = self.max[a].max(p[a] + p[2]);
            }
        }
        for k in 1..LEVELS {
            self.levels[k - 1].clear();
            self.levels[k - 1].extend(s.pts[k].iter().enumerate().map(|(i, p)| pack(*p, color, i > 0)));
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
        if self.epoch != layer.epoch() {
            *self = Ink { epoch: layer.epoch(), ..Ink::default() };
        }
        for &i in &layer.removed()[self.removed..] {
            self.remove(i as usize);
            self.seen -= (i < self.seen) as u32;
        }
        self.removed = layer.removed().len();
        if layer.strokes() > self.seen {
            let strokes = doc.strokes(layer.id, self.seen as usize);
            let mut valid = strokes.iter().map(Vec::as_slice);
            let entries: Vec<_> = layer.stroke_bounds()[self.seen as usize..].iter().map(|b| if b[0].is_nan() { None } else { valid.next() }).collect();
            self.extend(&entries);
            self.seen = layer.strokes();
        }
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
                c.ranges[0].len() as u32 + l0.len() as u32 <= MAX_CHUNK_POINTS
                    && grown(0) <= MAX_CHUNK_EXTENT
                    && grown(1) <= MAX_CHUNK_EXTENT
            }
            None => false,
        };
        if !open {
            self.chunks.push(Chunk { min, max, ranges: at.map(|a| a..a) });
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
        self.strokes += 1;
    }

    /// Keeps `index` aligned with a doc entry that has no ink (malformed).
    pub fn skip(&mut self) {
        self.index.push(NO_STROKE);
    }

    pub fn stroke_range(&self, doc_index: usize, k: usize) -> Option<Range<u32>> {
        let s = *self.index.get(doc_index)? as usize;
        let start = self.starts.get(s)?[k];
        Some(start..self.starts.get(s + 1).map_or_else(|| self.total(k), |n| n[k]))
    }

    /// Zeroed records have cont = false, so the shader draws nothing for segments ending in them and neighbours are unaffected.
    // ponytail: tombstoned records keep their GPU memory until the next full rebuild; compact when waste passes a threshold.
    pub fn remove(&mut self, doc_index: usize) {
        let ranges: Vec<_> = (0..LEVELS).filter_map(|k| Some((k, self.stroke_range(doc_index, k)?))).collect();
        if doc_index < self.index.len() {
            self.index.remove(doc_index);
        }
        for (k, r) in ranges {
            match r.start.checked_sub(self.base[k]) {
                Some(s) => self.staged[k][s as usize..(s + r.len() as u32) as usize].fill([0; 2]),
                None => self.clears.push((k, r)),
            }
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
pub fn live_records<'a>(points: impl Iterator<Item = &'a P3>, color: u8, dashed: Option<f32>, out: &mut Vec<[u32; 2]>) {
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

/// Copy of a stroke's records mapped by `map` (see `stroke::remap`) for the drag preview; ends with two zero records like `live_records`.
/// Appends `l0` mapped through `map`; the caller ends the records with two zero words.
pub fn mapped_records(l0: &[[u32; 2]], map: impl Fn(P3) -> P3, out: &mut Vec<[u32; 2]>) {
    out.extend(l0.iter().map(|w| {
        let (p, color, cont) = unpack(*w);
        pack(map(p), color, cont)
    }));
}
