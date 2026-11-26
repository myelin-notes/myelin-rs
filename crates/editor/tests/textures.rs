use editor::textures::{BucketStore, bucket};

#[test]
fn bucket_rounds_log2_at_half_octaves() {
    assert_eq!(bucket(1.0), 0);
    assert_eq!(bucket(1.41), 0);
    assert_eq!(bucket(1.42), 1);
    assert_eq!(bucket(0.36), -1);
    assert_eq!(bucket(0.0), bucket(f32::MIN_POSITIVE));
}

#[test]
fn best_prefers_exact_then_nearest_with_sharper_on_ties() {
    let mut s = BucketStore::default();
    s.insert((1, 0), "b0", 1);
    s.insert((1, 4), "b4", 1);
    assert_eq!(s.best(1, 0).map(|(k, v)| (k.1, *v)), Some((0, "b0")));
    assert_eq!(s.best(1, 1).unwrap().1, &"b0");
    assert_eq!(s.best(1, 3).unwrap().1, &"b4");
    assert_eq!(s.best(1, 2).unwrap().1, &"b4");
    assert!(s.best(2, 0).is_none());
}

#[test]
fn evicts_least_recently_used_but_never_this_frame() {
    let mut s = BucketStore::default();
    s.begin_frame();
    for k in 0..4u64 {
        s.insert((k, 0), (), 10);
    }
    s.begin_frame();
    s.best(2, 0);
    s.begin_frame();
    s.best(0, 0);
    s.best(3, 0);
    let mut evicted = s.evict(20);
    evicted.sort();
    assert_eq!(evicted, [(1, 0), (2, 0)]);
    assert_eq!(s.bytes(), 20);
    assert!(s.contains((0, 0)) && s.contains((3, 0)));
    // Everything left was used this frame: over budget, but nothing may go.
    assert!(s.evict(0).is_empty());
    assert_eq!(s.len(), 2);
}

#[test]
fn reinserting_a_bucket_replaces_its_bytes() {
    let mut s = BucketStore::default();
    s.insert((1, 0), (), 10);
    s.insert((1, 0), (), 30);
    assert_eq!((s.len(), s.bytes()), (1, 30));
}
