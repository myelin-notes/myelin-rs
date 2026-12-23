#![cfg(not(target_family = "wasm"))]

use std::time::{Duration, Instant};

use client::{
    thumbnails::{Files, Lru},
    writer::ThumbnailDue,
};

fn files(name: &str) -> Files {
    let dir = std::env::temp_dir().join(format!("myelin-thumbs-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    Files::new(dir)
}

#[test]
fn a_render_in_flight_cannot_write_back_a_deleted_note() {
    let files = files("delete");
    let path = files.path("a").unwrap();
    let first = files.claim("a").unwrap();
    assert!(files.write("a", first, b"one").unwrap());
    let late = files.claim("a").unwrap();
    files.remove(&["a"]);
    assert!(!path.exists());
    assert!(!files.write("a", late, b"two").unwrap());
    assert!(!path.exists());
    assert_eq!(files.claim("a"), None);
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        0
    );

    // A sync brought it back.
    files.restore(["a"]);
    let again = files.claim("a").unwrap();
    assert!(files.write("a", again, b"three").unwrap());
}

#[test]
fn an_older_render_never_replaces_a_newer_one() {
    let files = files("order");
    let old = files.claim("a").unwrap();
    let new = files.claim("a").unwrap();
    assert!(files.write("a", new, b"new").unwrap());
    assert!(!files.write("a", old, b"old").unwrap());
    assert_eq!(std::fs::read(files.path("a").unwrap()).unwrap(), b"new");
}

#[test]
fn an_id_that_is_not_a_plain_name_has_no_file() {
    let files = files("ids");
    for id in ["", "..", "../a", "a/b", "a\\b", "a.png"] {
        assert_eq!((files.path(id), files.claim(id)), (None, None), "{id}");
    }
}

#[test]
fn the_cache_drops_the_least_recently_used_but_not_what_is_on_screen() {
    let mut lru = Lru::new(30);
    for id in ["a", "b", "c"] {
        assert!(lru.insert(id, id, 10).is_empty());
    }
    lru.end_pass();
    lru.get("a");
    lru.end_pass();
    assert_eq!(lru.insert("d", "d", 10), ["b"]);
    assert_eq!(
        lru.insert("d", "D", 10),
        ["d"],
        "a replaced image is released"
    );

    // Everything here was drawn in the last pass: going over beats decoding it all again each frame.
    for id in ["a", "c", "d"] {
        lru.get(id);
    }
    lru.end_pass();
    assert!(lru.insert("e", "e", 10).is_empty());
    lru.end_pass();
    lru.end_pass();
    assert_eq!(
        lru.insert("f", "f", 10).len(),
        2,
        "back under the limit once it scrolls away"
    );
}

#[test]
fn a_thumbnail_waits_for_30_quiet_seconds_and_is_taken_once() {
    let start = Instant::now();
    let s = Duration::from_secs;
    let mut due = ThumbnailDue::default();
    assert!(!due.take(), "nothing to draw on leaving an untouched note");
    due.edited(start);
    due.edited(start + s(10));
    assert_eq!(due.wait(start + s(30)), Some(s(10)));
    assert_eq!(due.wait(start + s(40)), Some(Duration::ZERO));
    assert!(due.take());
    assert!(!due.take());

    due.missing(start);
    assert_eq!(due.wait(start), Some(s(3)));
    due.edited(start);
    due.missing(start);
    assert_eq!(due.wait(start), Some(s(30)), "an edit's wait stands");

    due.take();
    for _ in 0..3 {
        due.incomplete(start);
        assert!(due.take());
    }
    due.incomplete(start);
    assert!(!due.take(), "it gives up");
}
