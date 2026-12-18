use std::collections::HashMap;

use myelin_core::block::BlockId;

struct Entry<V> {
    text: String,
    size: f32,
    w: f32,
    used: u64,
    value: V,
}

/// Per-element layouts, recomputed only when text, font size or width change.
pub struct Cache<V> {
    map: HashMap<BlockId, Entry<V>>,
    tick: u64,
}

impl<V> Default for Cache<V> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            tick: 0,
        }
    }
}

impl<V> Cache<V> {
    /// The cached value and whether `make` just ran.
    pub fn get(
        &mut self,
        id: BlockId,
        text: &str,
        size: f32,
        w: f32,
        make: impl FnOnce() -> V,
    ) -> (&V, bool) {
        self.tick += 1;
        let stale = self
            .map
            .get(&id)
            .is_none_or(|e| e.text != text || e.size != size || e.w != w);
        if stale {
            self.map.insert(
                id,
                Entry {
                    text: text.to_owned(),
                    size,
                    w,
                    used: 0,
                    value: make(),
                },
            );
        }
        let e = self.map.get_mut(&id).unwrap();
        e.used = self.tick;
        (&e.value, stale)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Past `max` entries, drops the less recently used half.
    pub fn evict(&mut self, max: usize) {
        if self.map.len() <= max {
            return;
        }
        let mut used: Vec<u64> = self.map.values().map(|e| e.used).collect();
        used.sort_unstable();
        let cutoff = used[used.len() / 2];
        self.map.retain(|_, e| e.used >= cutoff);
    }
}
