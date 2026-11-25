//! Render cache derived from stroke data: LOD levels, culling chunks, and a queue of records for the GPU.

use std::ops::Range;

use myelin_core::stroke::{P3, pack, rdp, unpack};

pub const LEVELS: usize = 3;
/// Cascaded RDP tolerances in world units for LOD levels 1.. (level 0 is the saved data).
const TOL: [f32; LEVELS - 1] = [0.5, 10.0];
/// Zoom at or below which each LOD level is used. LOD2 switches early (0.2), so its error can exceed half a pixel.
const SWITCH_ZOOM: [f32; LEVELS] = [f32::INFINITY, 1.0, 0.2];
const MAX_CHUNK_POINTS: u32 = 4096;
const MAX_CHUNK_EXTENT: f32 = 2048.0;

/// A group of sequential strokes: the culling unit. Ranges are point-record indices per LOD level.
#[derive(Clone, Debug)]
pub struct Chunk {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub ranges: [Range<u32>; LEVELS],
}

/// Largest LOD level whose switch zoom is at or above `zoom`.
pub fn lod_level(zoom: f32) -> usize {
    (0..LEVELS).rev().find(|&k| zoom <= SWITCH_ZOOM[k]).unwrap_or(0)
}

/// Ranges of level `k` for chunks overlapping the view, merging neighbours that touch.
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


#[derive(Default)]
pub struct Ink {
    pub chunks: Vec<Chunk>,
    pub strokes: u32,
    base: [u32; LEVELS],
    staged: [Vec<[u32; 2]>; LEVELS],
    lod: [Vec<P3>; LEVELS],
    stack: Vec<(usize, usize)>,
}

impl Ink {
    /// Adds one stroke from its L0 records, building the coarser levels.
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
            let at: [u32; LEVELS] = std::array::from_fn(|k| self.total(k));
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

    pub fn total(&self, k: usize) -> u32 {
        self.base[k] + self.staged[k].len() as u32
    }

    /// Level k records not yet handed to the GPU, and the index the first one belongs at.
    pub fn staged(&self, k: usize) -> (u32, &[[u32; 2]]) {
        (self.base[k], &self.staged[k])
    }

    /// Marks all staged records handed over.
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

/// Live stroke: confirmed points, the predicted tail, then the two zero records the shader reads past the end.
pub fn live_records<'a>(points: impl Iterator<Item = &'a P3>, out: &mut Vec<[u32; 2]>) {
    out.clear();
    out.extend(points.enumerate().map(|(i, p)| pack(*p, 0, i > 0)));
    if out.len() == 1 {
        out.push([out[0][0], out[0][1] | 1 << 30]);
    }
    if !out.is_empty() {
        out.extend([[0; 2]; 2]);
    }
}
