use client::tabs::{Listing, TabId, Tabs, drop_slot};

fn with(ids: &[&str]) -> Tabs {
    let mut tabs = Tabs::default();
    for id in ids {
        assert!(tabs.open(id, Some(id.to_uppercase()), false).is_empty());
    }
    tabs
}

fn ids(tabs: &Tabs) -> Vec<&str> {
    tabs.list().iter().map(|t| &*t.id).collect()
}

fn active(tabs: &Tabs) -> Option<&str> {
    tabs.active().map(|t| &*t.id)
}

fn key(tabs: &Tabs, id: &str) -> TabId {
    tabs.list().iter().find(|t| t.id == id).unwrap().key
}

/// A library holding everything but `hidden` (undoable) and `absent`.
fn library(hidden: &[&str], absent: &[&str]) -> impl Fn(&str) -> Listing {
    move |id| match id {
        id if hidden.contains(&id) => Listing::Hidden,
        id if absent.contains(&id) => Listing::Absent,
        id => Listing::Shown(id.to_uppercase()),
    }
}

#[test]
fn a_file_opens_after_the_active_tab_and_only_once() {
    let mut tabs = with(&["a", "b", "c"]);
    tabs.activate(key(&tabs, "a"));
    tabs.open("d", Some("D".into()), false);
    assert_eq!(ids(&tabs), ["a", "d", "b", "c"]);
    tabs.open("c", Some("C".into()), false);
    assert_eq!((ids(&tabs).len(), active(&tabs)), (4, Some("c")));
    tabs.show_home();
    tabs.open("e", Some("E".into()), false);
    assert_eq!(ids(&tabs), ["a", "d", "b", "c", "e"]);
}

#[test]
fn a_single_tab_pane_hands_back_what_it_replaces() {
    let mut tabs = with(&["a", "b"]);
    assert!(tabs.open("a", Some("A".into()), true).is_empty());
    let replaced = tabs.open("c", Some("C".into()), true);
    assert_eq!(replaced.len(), 2);
    assert_eq!((ids(&tabs), active(&tabs)), (vec!["c"], Some("c")));
}

#[test]
fn closing_moves_on_only_from_the_active_tab() {
    let mut tabs = with(&["a", "b", "c"]);
    tabs.close(key(&tabs, "a"));
    assert_eq!(active(&tabs), Some("c"));
    tabs.activate(key(&tabs, "b"));
    tabs.close(key(&tabs, "b"));
    assert_eq!(active(&tabs), Some("c"));
    tabs.open("d", Some("D".into()), false);
    tabs.close(key(&tabs, "d"));
    assert_eq!(active(&tabs), Some("c"), "the last one closed");
    tabs.show_home();
    tabs.open("e", Some("E".into()), false);
    tabs.show_home();
    tabs.close(key(&tabs, "c"));
    assert_eq!(active(&tabs), None, "home stays");
    tabs.activate(key(&tabs, "e"));
    tabs.close(key(&tabs, "e"));
    assert_eq!((active(&tabs), tabs.list().len()), (None, 0));
}

#[test]
fn reordering_uses_the_gaps_between_tabs() {
    let mut tabs = with(&["a", "b", "c"]);
    let a = key(&tabs, "a");
    assert!(!tabs.reorder(a, 0) && !tabs.reorder(a, 1));
    assert!(tabs.reorder(a, 2));
    assert_eq!(ids(&tabs), ["b", "a", "c"]);
    assert!(tabs.reorder(a, 99));
    assert_eq!(ids(&tabs), ["b", "c", "a"]);
    assert!(tabs.reorder(a, 0));
    assert_eq!(
        (ids(&tabs), active(&tabs)),
        (vec!["a", "b", "c"], Some("c"))
    );
}

#[test]
fn an_undone_delete_puts_tabs_back_where_they_were() {
    let mut tabs = with(&["a", "b", "c", "d"]);
    tabs.activate(key(&tabs, "b"));
    tabs.follow(library(&[], &[]));
    let (gone, _) = tabs.follow(library(&["a", "b", "d"], &[]));
    assert_eq!(gone.len(), 3);
    assert_eq!((ids(&tabs), active(&tabs)), (vec!["c"], Some("c")));
    assert!(tabs.follow(library(&[], &[])).1);
    assert_eq!(ids(&tabs), ["a", "b", "c", "d"]);
    assert_eq!(active(&tabs), Some("c"), "what is on screen stays");

    tabs.follow(library(&["a", "b", "c", "d"], &[]));
    assert_eq!(active(&tabs), None);
    tabs.follow(library(&[], &[]));
    assert_eq!(active(&tabs), Some("c"), "nothing else took its place");

    tabs.follow(library(&["a"], &[]));
    tabs.follow(library(&["a", "b"], &[]));
    tabs.follow(library(&[], &[]));
    assert_eq!(
        ids(&tabs),
        ["a", "b", "c", "d"],
        "deleted one after the other"
    );

    tabs.follow(library(&["a"], &[]));
    tabs.follow(library(&[], &["a"]));
    tabs.follow(library(&[], &[]));
    assert_eq!(ids(&tabs), ["b", "c", "d"], "a committed delete is final");
}

#[test]
fn a_file_the_library_has_not_shown_yet_keeps_its_tab() {
    let mut tabs = Tabs::default();
    tabs.open("new", None, false);
    assert!(tabs.follow(library(&[], &["new"])).0.is_empty());
    tabs.follow(library(&[], &[]));
    assert_eq!(tabs.follow(library(&[], &["new"])).0.len(), 1);
}

#[test]
fn a_drop_lands_beside_the_nearest_tab() {
    let tabs = [(0., 100.), (101., 301.), (302., 402.)];
    let slots = [-20., 49., 51., 120., 210., 340., 900.].map(|x| drop_slot(x, &tabs));
    assert_eq!(slots, [0, 0, 1, 1, 2, 2, 3]);
    assert_eq!(drop_slot(5., &[]), 0);
}
