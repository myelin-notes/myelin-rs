use std::collections::HashMap;

use etagere::{AtlasAllocator, size2};

/// Size buckets are quarter-octaves of device pixels: 2^(k/4) px.
pub const MIN_K: i32 = 8;
pub const MAX_K: i32 = 32;

pub fn bucket(device_px: f32) -> i32 {
    ((4.0 * device_px.max(f32::MIN_POSITIVE).log2()).round() as i32).clamp(MIN_K, MAX_K)
}

pub fn bucket_px(k: i32) -> f32 {
    (k as f32 / 4.0).exp2()
}

/// The closest bucket to `want` that `has` accepts, preferring the sharper one on ties.
pub fn nearest(want: i32, has: impl Fn(i32) -> bool) -> Option<i32> {
    (1..=MAX_K - MIN_K)
        .flat_map(|d| [want + d, want - d])
        .filter(|k| (MIN_K..=MAX_K).contains(k))
        .find(|k| has(*k))
}

/// Set in a glyph id when the glyph carries its own colours.
pub const COLOR: u32 = 1 << 31;
/// The largest colour bucket, about 152 px: Apple's emoji bitmaps stop at 160 and Noto's at 136.
pub const COLOR_MAX_K: i32 = 29;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub font: usize,
    pub glyph: u32,
    pub bucket: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    /// x, y, w, h in atlas pixels; `None` for glyphs without pixels.
    pub rect: Option<[u32; 4]>,
    /// Bitmap origin relative to the glyph's baseline origin, in device pixels.
    pub origin: [i32; 2],
}

pub struct Atlas {
    alloc: AtlasAllocator,
    slots: HashMap<GlyphKey, Slot>,
    size: u32,
    /// Bumps when the atlas is cleared; instances built earlier point at stale texels.
    pub generation: u64,
}

impl Atlas {
    pub fn new(size: u32) -> Self {
        Self {
            alloc: AtlasAllocator::new(size2(size as i32, size as i32)),
            slots: HashMap::new(),
            size,
            generation: 0,
        }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn get(&self, key: &GlyphKey) -> Option<Slot> {
        self.slots.get(key).copied()
    }

    pub fn contains(&self, key: &GlyphKey) -> bool {
        self.slots.contains_key(key)
    }

    /// Reserves room for a bitmap; the flag says the atlas was cleared to make space.
    pub fn insert(
        &mut self,
        key: GlyphKey,
        origin: [i32; 2],
        [w, h]: [u32; 2],
    ) -> (Slot, bool) {
        let mut reset = false;
        let mut rect = None;
        if w > 0 && h > 0 {
            // One texel of padding keeps bilinear sampling off neighbours.
            let want = size2(w as i32 + 2, h as i32 + 2);
            let mut alloc = self.alloc.allocate(want);
            if alloc.is_none() {
                // shortcut: a full atlas is cleared and refilled on demand; use an LRU or multiple pages if it thrashes.
                self.alloc.clear();
                self.slots.clear();
                self.generation += 1;
                reset = true;
                alloc = self.alloc.allocate(want);
            }
            rect = alloc.map(|a| {
                [
                    a.rectangle.min.x as u32 + 1,
                    a.rectangle.min.y as u32 + 1,
                    w,
                    h,
                ]
            });
        }
        let slot = Slot { rect, origin };
        self.slots.insert(key, slot);
        (slot, reset)
    }
}
