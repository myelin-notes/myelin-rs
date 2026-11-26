pub const GAP: f32 = 40.0;
pub const TILE_PX: u32 = 1024;
const BASE_PX_PER_PT: f32 = 0.5;
const BASE_MAX_PX: f32 = 1024.0;

/// Pages stacked vertically, left-aligned, in PDF points.
pub fn natural_size(pages: &[[f32; 2]]) -> [f32; 2] {
    let w = pages.iter().map(|p| p[0]).fold(0.0, f32::max);
    let h = pages.iter().map(|p| p[1]).sum::<f32>() + GAP * pages.len().saturating_sub(1) as f32;
    [w, h]
}

/// World units per PDF point for an element rect.
pub fn scale(pages: &[[f32; 2]], rect: [f32; 4]) -> f32 {
    let w = natural_size(pages)[0];
    if w > 0.0 { rect[2] / w } else { 1.0 }
}

pub fn page_rects(pages: &[[f32; 2]], rect: [f32; 4]) -> Vec<[f32; 4]> {
    let s = scale(pages, rect);
    let mut y = rect[1];
    pages
        .iter()
        .map(|p| {
            let r = [rect[0], y, p[0] * s, p[1] * s];
            y += (p[1] + GAP) * s;
            r
        })
        .collect()
}

pub fn visible_pages(rects: &[[f32; 4]], min: [f32; 2], max: [f32; 2]) -> impl Iterator<Item = usize> + '_ {
    rects
        .iter()
        .enumerate()
        .filter(move |(_, r)| r[0] <= max[0] && r[1] <= max[1] && r[0] + r[2] >= min[0] && r[1] + r[3] >= min[1])
        .map(|(i, _)| i)
}

/// Pixels per point of a page's low-res base texture.
pub fn base_density(size: [f32; 2]) -> f32 {
    BASE_PX_PER_PT.min(BASE_MAX_PX / size[0].max(size[1]))
}

pub fn density(bucket: i32) -> f32 {
    2f32.powi(bucket.clamp(-20, 12))
}

/// A square of up to `TILE_PX` texels at `2^bucket` px/pt; grids of adjacent buckets nest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub bucket: i32,
    pub tx: i32,
    pub ty: i32,
}

impl Tile {
    /// Page-space `[x0, y0, x1, y1]`, clipped to the page.
    pub fn pts(&self, size: [f32; 2]) -> [f32; 4] {
        let p = TILE_PX as f32 / density(self.bucket);
        let (x0, y0) = (self.tx as f32 * p, self.ty as f32 * p);
        [x0, y0, (x0 + p).min(size[0]), (y0 + p).min(size[1])]
    }

    pub fn px(&self, size: [f32; 2]) -> [u32; 2] {
        let r = self.pts(size);
        let d = density(self.bucket);
        let n = |a: f32, b: f32| (((b - a) * d).ceil() as u32).clamp(1, TILE_PX);
        [n(r[0], r[2]), n(r[1], r[3])]
    }

    /// The tile `levels` buckets coarser that contains this one.
    pub fn ancestor(&self, levels: i32) -> Tile {
        Tile { bucket: self.bucket - levels, tx: self.tx >> levels, ty: self.ty >> levels }
    }
}

/// Tiles at `bucket` intersecting `vis` (page-space `[x0, y0, x1, y1]`); none when the base texture is at least as sharp.
pub fn tiles(size: [f32; 2], vis: [f32; 4], bucket: i32) -> Vec<Tile> {
    if density(bucket) <= base_density(size) {
        return Vec::new();
    }
    let (x0, y0) = (vis[0].max(0.0), vis[1].max(0.0));
    let (x1, y1) = (vis[2].min(size[0]), vis[3].min(size[1]));
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let p = TILE_PX as f32 / density(bucket);
    let range = |a: f32, b: f32| (a / p).floor() as i32..=((b / p).ceil() as i32 - 1);
    let mut out = Vec::new();
    for ty in range(y0, y1) {
        for tx in range(x0, x1) {
            out.push(Tile { bucket, tx, ty });
        }
    }
    out
}

/// UVs of `region` (page-space) within a texture of `tex` texels whose top-left is `origin` at `density` px/pt.
pub fn sub_uv(origin: [f32; 2], density: f32, tex: [u32; 2], region: [f32; 4]) -> [f32; 4] {
    let u = |v: f32, o: f32, n: u32| (v - o) * density / n as f32;
    [u(region[0], origin[0], tex[0]), u(region[1], origin[1], tex[1]), u(region[2], origin[0], tex[0]), u(region[3], origin[1], tex[1])]
}
