//! Stroke store: committed strokes live only as packed, simplified control points in GPU buffers.

use std::ops::Range;

use gpui_wgpu::wgpu;

pub const LEVELS: usize = 3;
/// Cascaded RDP tolerances in world units, one per LOD level.
pub const TOL: [f32; LEVELS] = [0.1, 0.5, 10.0];
const MAX_CHUNK_POINTS: u32 = 4096;
const MAX_CHUNK_EXTENT: f32 = 2048.0;
const MIN_CAP: u64 = 4096;
const POINT_BYTES: u64 = 8;

/// A raw or simplified sample: world x, y and radius.
pub type P3 = [f32; 3];

// shortcut: positions limited to ±131072 world units; move to per-chunk origins if canvases grow larger
pub fn pack(p: P3, color: u8, cont: bool) -> [u32; 2] {
    const LIM: f32 = (1 << 21) as f32;
    let q = |v: f32| ((v * 16.0).round().clamp(-LIM, LIM - 1.0) as i32 as u32) & 0x3f_ffff;
    let r = (p[2] * 16.0).round().clamp(0.0, 1023.0) as u32;
    [q(p[0]) | r << 22, q(p[1]) | (color as u32) << 22 | (cont as u32) << 30]
}

#[cfg(test)]
pub fn unpack(w: [u32; 2]) -> (P3, u8, bool) {
    let s = |v: u32| ((v << 10) as i32 >> 10) as f32 / 16.0;
    ([s(w[0]), s(w[1]), (w[0] >> 22) as f32 / 16.0], (w[1] >> 22) as u8, w[1] >> 30 & 1 == 1)
}

/// `p += 0.3 * (raw - p)`; returns the radius for a stroke `width`.
pub fn radius(width: f32, ema: &mut f32, raw: f32) -> f32 {
    *ema += 0.3 * (raw - *ema);
    width * (0.25 + 0.5 * *ema)
}

/// Drops consecutive samples closer than 1/16 unit, keeping the last sample as the endpoint.
pub fn dedupe(pts: &mut Vec<P3>) {
    let mut n = 0;
    for i in 0..pts.len() {
        if n == 0 || (pts[i][0] - pts[n - 1][0]).hypot(pts[i][1] - pts[n - 1][1]) >= 1.0 / 16.0 {
            pts[n] = pts[i];
            n += 1;
        }
    }
    if n > 1 && pts.last() != Some(&pts[n - 1]) {
        pts[n - 1] = *pts.last().unwrap();
    }
    pts.truncate(n);
}

fn dist_to_segment(p: P3, a: P3, b: P3) -> f32 {
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ap = [p[0] - a[0], p[1] - a[1], p[2] - a[2]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if len2 > 0.0 { ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len2).clamp(0.0, 1.0) } else { 0.0 };
    let d = [ap[0] - t * ab[0], ap[1] - t * ab[1], ap[2] - t * ab[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
}

/// Iterative 3-D Ramer–Douglas–Peucker over (x, y, r); always keeps both endpoints.
pub fn rdp(src: &[P3], tol: f32, out: &mut Vec<P3>, scratch: &mut Vec<(usize, usize)>) {
    out.clear();
    if src.len() <= 2 {
        out.extend_from_slice(src);
        return;
    }
    let mut keep = vec![false; src.len()];
    keep[0] = true;
    keep[src.len() - 1] = true;
    scratch.clear();
    scratch.push((0, src.len() - 1));
    while let Some((lo, hi)) = scratch.pop() {
        let (mut far, mut far_d) = (0, 0.0);
        for i in lo + 1..hi {
            let d = dist_to_segment(src[i], src[lo], src[hi]);
            if d > far_d {
                (far, far_d) = (i, d);
            }
        }
        if far_d > tol {
            keep[far] = true;
            scratch.push((lo, far));
            scratch.push((far, hi));
        }
    }
    out.extend(src.iter().zip(&keep).filter(|(_, k)| **k).map(|(p, _)| *p));
}

/// A group of sequential strokes: the culling unit. Ranges are point-record indices per LOD level.
#[derive(Clone, Debug)]
pub struct Chunk {
    pub min: [f32; 2],
    pub max: [f32; 2],
    pub ranges: [Range<u32>; LEVELS],
}

/// Zoom at or below which each LOD level is used. LOD2 switches early (0.2), so its error can exceed half a pixel.
const SWITCH_ZOOM: [f32; LEVELS] = [f32::INFINITY, 1.0, 0.2];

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

struct Level {
    buf: wgpu::Buffer,
    cap: u64,
    len: u32,
    staged: Vec<[u32; 2]>,
    bind_group: wgpu::BindGroup,
}

pub fn points_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ink-points-layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

pub fn points_buffer(device: &wgpu::Device, cap: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ink-points"),
        size: cap * POINT_BYTES,
        usage: usage | wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    })
}

pub fn points_bind_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, buf: &wgpu::Buffer) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ink-points-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
    })
}

const LEVEL_USAGE: wgpu::BufferUsages = wgpu::BufferUsages::COPY_DST.union(wgpu::BufferUsages::COPY_SRC);

pub struct Ink {
    layout: wgpu::BindGroupLayout,
    levels: [Level; LEVELS],
    pub chunks: Vec<Chunk>,
    pub strokes: u32,
    // Scratch reused by every commit.
    lod: [Vec<P3>; LEVELS],
    stack: Vec<(usize, usize)>,
}

impl Ink {
    pub fn new(device: &wgpu::Device, layout: wgpu::BindGroupLayout) -> Self {
        let levels = std::array::from_fn(|_| {
            let buf = points_buffer(device, MIN_CAP, LEVEL_USAGE);
            let bind_group = points_bind_group(device, &layout, &buf);
            Level { buf, cap: MIN_CAP, len: 0, staged: Vec::new(), bind_group }
        });
        Self { layout, levels, chunks: Vec::new(), strokes: 0, lod: Default::default(), stack: Vec::new() }
    }

    /// Drops all strokes and their GPU memory.
    pub fn clear(&mut self, device: &wgpu::Device) {
        *self = Self::new(device, self.layout.clone());
    }

    pub fn bind_group(&self, level: usize) -> &wgpu::BindGroup {
        &self.levels[level].bind_group
    }

    pub fn l0_points(&self) -> u32 {
        self.total(0)
    }

    fn total(&self, k: usize) -> u32 {
        self.levels[k].len + self.levels[k].staged.len() as u32
    }

    pub fn gpu_bytes(&self) -> u64 {
        self.levels.iter().map(|l| l.cap * POINT_BYTES).sum()
    }

    pub fn point_bytes(&self) -> u64 {
        (0..LEVELS).map(|k| self.total(k) as u64 * POINT_BYTES).sum()
    }

    /// Commits a stroke: dedupe, build the LOD pyramid, pack into staging. `raw` is consumed as scratch.
    pub fn add_stroke(&mut self, raw: &mut Vec<P3>, color: u8) {
        dedupe(raw);
        if raw.is_empty() {
            return;
        }
        #[allow(clippy::needless_range_loop)] // `k` also indexes the previous level
        for k in 0..LEVELS {
            let mut out = std::mem::take(&mut self.lod[k]);
            let src: &[P3] = if k == 0 { raw } else { &self.lod[k - 1] };
            rdp(src, TOL[k], &mut out, &mut self.stack);
            if out.len() == 1 {
                out.push(out[0]);
            }
            self.lod[k] = out;
        }
        let (mut min, mut max) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in &self.lod[0] {
            for a in 0..2 {
                min[a] = min[a].min(p[a] - p[2]);
                max[a] = max[a].max(p[a] + p[2]);
            }
        }
        let l0 = self.lod[0].len() as u32;
        let open = match self.chunks.last() {
            Some(c) => {
                let grown = |a: usize| max[a].max(c.max[a]) - min[a].min(c.min[a]);
                c.ranges[0].len() as u32 + l0 <= MAX_CHUNK_POINTS && grown(0) <= MAX_CHUNK_EXTENT && grown(1) <= MAX_CHUNK_EXTENT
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
        for k in 0..LEVELS {
            let staged = &mut self.levels[k].staged;
            staged.extend(self.lod[k].iter().enumerate().map(|(i, p)| pack(*p, color, i > 0)));
            chunk.ranges[k].end = self.levels[k].len + staged.len() as u32;
        }
        self.strokes += 1;
    }

    /// Uploads staged records, growing (doubling) buffers as needed; call once per frame.
    pub fn flush(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        for lv in &mut self.levels {
            if lv.staged.is_empty() {
                continue;
            }
            // Two zero records must always follow the last one: the shader reads i+1 and i+2.
            let need = lv.len as u64 + lv.staged.len() as u64 + 2;
            if need > lv.cap {
                let cap = (lv.cap * 2).max(need);
                let buf = points_buffer(device, cap, LEVEL_USAGE);
                let mut enc = device.create_command_encoder(&Default::default());
                enc.copy_buffer_to_buffer(&lv.buf, 0, &buf, 0, lv.len as u64 * POINT_BYTES);
                queue.submit([enc.finish()]);
                lv.bind_group = points_bind_group(device, &self.layout, &buf);
                (lv.buf, lv.cap) = (buf, cap);
            }
            queue.write_buffer(&lv.buf, lv.len as u64 * POINT_BYTES, bytemuck::cast_slice(&lv.staged));
            lv.len += lv.staged.len() as u32;
            lv.staged.clear();
            if lv.staged.capacity() > 1 << 16 {
                lv.staged = Vec::new();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trip() {
        for (p, color, cont) in [
            ([0.0, 0.0, 0.0], 0, false),
            ([-12.5, 100.0625, 3.75], 7, true),
            ([-131072.0, 131071.9375, 63.9375], 255, true),
        ] {
            assert_eq!(unpack(pack(p, color, cont)), (p, color, cont));
        }
        // Clamped: out-of-range position and radius.
        let (p, ..) = unpack(pack([1e9, -1e9, 500.0], 1, false));
        assert_eq!(p, [131071.9375, -131072.0, 63.9375]);
        assert_eq!(pack([0.0; 3], 0, false), [0, 0]);
        // Quantised to 1/16.
        assert_eq!(unpack(pack([0.03, -0.03, 0.0], 0, false)).0, [0.0, -0.0, 0.0]);
        assert_eq!(unpack(pack([0.04, -0.04, 0.0], 0, false)).0, [0.0625, -0.0625, 0.0]);
    }

    #[test]
    fn rdp_keeps_endpoints_and_tolerance() {
        let (mut out, mut st) = (Vec::new(), Vec::new());
        let line: Vec<P3> = (0..50).map(|i| [i as f32, 0.0, 1.0]).collect();
        rdp(&line, 0.1, &mut out, &mut st);
        assert_eq!(out, vec![line[0], line[49]]);

        // A bump of 1 unit survives tol 0.5 but not tol 2.
        let mut bump = line.clone();
        bump[25][1] = 1.0;
        rdp(&bump, 0.5, &mut out, &mut st);
        assert!(out.len() > 2 && out.contains(&bump[25]));
        rdp(&bump, 2.0, &mut out, &mut st);
        assert_eq!(out.len(), 2);

        // Radius alone counts as deviation.
        let mut thick = line.clone();
        thick[25][2] = 5.0;
        rdp(&thick, 2.0, &mut out, &mut st);
        assert!(out.len() > 2 && out.contains(&thick[25]));
        rdp(&[[1.0, 1.0, 1.0]], 1.0, &mut out, &mut st);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn dedupe_drops_close_samples_keeps_end() {
        let mut v: Vec<P3> = vec![[0.0, 0.0, 1.0], [0.01, 0.0, 1.0], [0.02, 0.0, 1.0], [5.0, 0.0, 1.0], [5.01, 0.0, 2.0]];
        dedupe(&mut v);
        assert_eq!(v, vec![[0.0, 0.0, 1.0], [5.01, 0.0, 2.0]]);
    }

    #[test]
    fn lod_selection() {
        assert_eq!(lod_level(5.0), 0);
        assert_eq!(lod_level(1.0), 1); // 0.5 * 1.0 <= 0.5
        assert_eq!(lod_level(0.2), 2);
        assert_eq!(lod_level(0.05), 2);
        assert_eq!(lod_level(0.4), 1);
    }

    #[test]
    fn adjacent_chunk_ranges_merge() {
        let c = |x: f32, a: u32, b: u32| Chunk {
            min: [x, 0.0],
            max: [x + 10.0, 10.0],
            ranges: std::array::from_fn(|_| a..b),
        };
        let chunks = [c(0.0, 0, 5), c(20.0, 5, 9), c(40.0, 9, 12), c(60.0, 12, 15)];
        let mut out = Vec::new();
        visible_ranges(&chunks, 0, [-1.0, -1.0], [100.0, 100.0], &mut out);
        assert_eq!(out, vec![0..15]);
        visible_ranges(&chunks, 0, [-1.0, -1.0], [25.0, 5.0], &mut out);
        assert_eq!(out, vec![0..9]);
        visible_ranges(&chunks, 0, [-1.0, -1.0], [5.0, 5.0], &mut out);
        assert_eq!(out, vec![0..5]);
        // A culled chunk in the middle splits the draw.
        let gap = [chunks[0].clone(), chunks[3].clone()];
        visible_ranges(&gap, 0, [-1.0, -1.0], [100.0, 100.0], &mut out);
        assert_eq!(out, vec![0..5, 12..15]);
    }
}
