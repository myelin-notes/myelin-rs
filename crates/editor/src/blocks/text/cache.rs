use std::collections::HashMap;

use myelin_core::block::BlockId;

struct Entry<V> {
    text: String,
    size: f32,
    w: f32,
    style: u64,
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
        self.get_styled(id, text, size, w, 0, make)
    }

    pub(super) fn get_styled(
        &mut self,
        id: BlockId,
        text: &str,
        size: f32,
        w: f32,
        style: u64,
        make: impl FnOnce() -> V,
    ) -> (&V, bool) {
        self.tick += 1;
        let stale = self
            .map
            .get(&id)
            .is_none_or(|e| e.text != text || e.size != size || e.w != w || e.style != style);
        if stale {
            self.map.insert(
                id,
                Entry {
                    text: text.to_owned(),
                    size,
                    w,
                    style,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting_only_changes_invalidate_text_layout() {
        let mut cache = Cache::default();
        let id: BlockId = "7e56347c-e51c-4cf3-8273-e08c9b7eab65".parse().unwrap();
        let (layout, rebuilt) = cache.get_styled(id, "unchanged", 16., 64., 4, || 1);
        assert!(rebuilt);
        assert_eq!(*layout, 1);
        let (layout, rebuilt) = cache.get_styled(id, "unchanged", 16., 64., 7, || 2);
        assert!(rebuilt);
        assert_eq!(*layout, 2);
        let (layout, rebuilt) = cache.get_styled(id, "unchanged", 16., 64., 7, || 3);
        assert!(!rebuilt);
        assert_eq!(*layout, 2);
    }
}
