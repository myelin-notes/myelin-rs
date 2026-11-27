use std::ops::Range;

use myelin_core::stroke::{P3, dedupe, pack, rdp, unpack};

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
    lod: [Vec<P3>; LEVELS],
    stack: Vec<(usize, usize)>,
}

impl Ink {
    pub fn add(&mut self, l0: &[[u32; 2]]) {
        let Some(first) = l0.first() else { return };
        let color = unpack(*first).1;
        self.lod[0].clear();
        self.lod[0].extend(l0.iter().map(|w| unpack(*w).0));
        for k in 1..LEVELS {
            let mut out = std::mem::take(&mut self.lod[k]);
            rdp(&self.lod[k - 1], TOL[k - 1], &mut out, &mut self.stack);
            self.lod[k] = out;
        }
        let (mut min, mut max) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in &self.lod[0] {
            for a in 0..2 {
                min[a] = min[a].min(p[a] - p[2]);
                max[a] = max[a].max(p[a] + p[2]);
            }
        }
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
            self.staged[k].extend(self.lod[k].iter().enumerate().map(|(i, p)| pack(*p, color, i > 0)));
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

/// Ends with two zero records: the shader reads i+1 and i+2.
pub fn live_records<'a>(points: impl Iterator<Item = &'a P3>, out: &mut Vec<[u32; 2]>) {
    out.clear();
    let mut pts: Vec<P3> = points.copied().collect();
    dedupe(&mut pts);
    out.extend(pts.iter().enumerate().map(|(i, p)| pack(*p, 0, i > 0)));
    if out.len() == 1 {
        out.push([out[0][0], out[0][1] | 1 << 30]);
    }
    if !out.is_empty() {
        out.extend([[0; 2]; 2]);
    }
}

/// Copy of a stroke's records mapped by `map` (see `stroke::remap`) for the drag preview; ends with two zero records like `live_records`.
pub fn mapped_records(l0: &[[u32; 2]], map: impl Fn(P3) -> P3, out: &mut Vec<[u32; 2]>) {
    out.clear();
    out.extend(l0.iter().map(|w| {
        let (p, color, cont) = unpack(*w);
        pack(map(p), color, cont)
    }));
    out.extend([[0; 2]; 2]);
}
