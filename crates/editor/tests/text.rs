use editor::blocks::text::{
    atlas::{Atlas, GlyphKey, MAX_K, MIN_K, bucket, bucket_px, nearest},
    cache::Cache,
};
use myelin_core::block::BlockId;

fn key(glyph: u32) -> GlyphKey {
    GlyphKey {
        font: 0,
        glyph,
        bucket: 16,
    }
}

#[test]
fn bucket_quantizes_to_quarter_octaves_and_clamps() {
    assert_eq!(bucket(bucket_px(20)), 20);
    assert_eq!(bucket(bucket_px(20) * 1.05), 20);
    assert_eq!(bucket(bucket_px(20) * 1.1), 21);
    assert_eq!(bucket(0.0), MIN_K);
    assert_eq!(bucket(1e6), MAX_K);
}

#[test]
fn nearest_prefers_sharper_on_ties_and_respects_range() {
    assert_eq!(nearest(20, |k| k == 20 + 2 || k == 20 - 2), Some(22));
    assert_eq!(nearest(20, |k| k == 17), Some(17));
    assert_eq!(nearest(MIN_K, |k| k == MAX_K), Some(MAX_K));
    assert_eq!(nearest(20, |_| false), None);
}

#[test]
fn full_atlas_resets_and_forgets_old_glyphs() {
    let mut a = Atlas::new(64);
    let mut n = 0;
    let reset_at = loop {
        let (slot, reset) = a.insert(key(n), [0, 0], [30, 30]);
        if reset {
            assert!(slot.rect.is_some());
            break n;
        }
        n += 1;
        assert!(n < 100);
    };
    assert_eq!(a.generation, 1);
    assert!(!a.contains(&key(0)));
    assert!(a.contains(&key(reset_at)));
}

#[test]
fn empty_and_oversized_bitmaps_get_no_rect() {
    let mut a = Atlas::new(64);
    assert_eq!(a.insert(key(1), [0, 0], [0, 0]).0.rect, None);
    assert!(a.contains(&key(1)));
    assert_eq!(a.insert(key(2), [0, 0], [200, 200]).0.rect, None);
}

#[test]
fn layout_recomputes_only_when_inputs_change() {
    let mut c = Cache::default();
    let id = BlockId {
        counter: 0,
        client: 1,
    };
    let mut runs = 0;
    let mut get = |c: &mut Cache<u32>, text: &str, size, w| {
        c.get(id, text, size, w, || {
            runs += 1;
            runs
        })
        .1
    };
    assert!(get(&mut c, "hi", 24.0, 240.0));
    assert!(!get(&mut c, "hi", 24.0, 240.0));
    assert!(get(&mut c, "hi!", 24.0, 240.0));
    assert!(get(&mut c, "hi!", 24.0, 100.0));
    assert!(get(&mut c, "hi!", 12.0, 100.0));
    assert!(!get(&mut c, "hi!", 12.0, 100.0));
}

#[test]
fn eviction_keeps_recently_used() {
    let mut c = Cache::default();
    let ids: Vec<BlockId> = (0..10)
        .map(|counter| BlockId { counter, client: 1 })
        .collect();
    for id in ids.iter().copied() {
        c.get(id, "t", 1.0, 1.0, || ());
    }
    c.get(ids[0], "t", 1.0, 1.0, || ());
    c.evict(8);
    assert!(c.len() < 10);
    assert!(!c.get(ids[0], "t", 1.0, 1.0, || ()).1);
    assert!(!c.get(ids[9], "t", 1.0, 1.0, || ()).1);
    assert!(c.get(ids[1], "t", 1.0, 1.0, || ()).1);
}
