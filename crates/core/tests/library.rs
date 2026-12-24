use std::collections::HashSet;

use myelin_core::repository::{
    Node, NodeKind,
    library::{Library, Row, SortMode, compare_names},
    manifest::{Entry, Manifest},
};
use serde_json::json;

fn node(id: &str, name: &str, parent: Option<&str>, kind: NodeKind) -> Node {
    let mut n = Node::new(id, name, kind, 1);
    n.parent_id = parent.map(Into::into);
    n
}

fn folder(id: &str, parent: Option<&str>) -> Node {
    node(id, id, parent, NodeKind::Folder)
}

fn file(id: &str, parent: Option<&str>) -> Node {
    node(id, id, parent, NodeKind::File)
}

fn named(id: &str, name: &str, tags: &[&str]) -> Node {
    let mut n = node(id, name, None, NodeKind::File);
    n.tags = tags.iter().map(|t| t.to_string()).collect();
    n
}

fn manifest<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Manifest {
    let mut m = Manifest::default();
    for n in nodes {
        m.entries.insert(n.id.clone(), Entry::live(n.clone(), None));
    }
    m
}

fn library(nodes: &[Node]) -> Library {
    Library::new(&manifest(nodes))
}

fn id(l: &Library, slot: u32) -> String {
    l.get(slot).unwrap().id.into()
}

fn ids(l: &Library, slots: &[u32]) -> Vec<String> {
    slots.iter().map(|&s| id(l, s)).collect()
}

/// `id` indented by depth.
fn outline(l: &Library, rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| format!("{}{}", " ".repeat(r.depth.into()), id(l, r.slot)))
        .collect()
}

fn all_rows(l: &Library, sort: SortMode) -> Vec<String> {
    let mut expanded = HashSet::new();
    let mut rows = Vec::new();
    loop {
        l.rows(&expanded, sort, &mut rows);
        let before = expanded.len();
        expanded.extend(rows.iter().map(|r| r.slot));
        if before == expanded.len() {
            return outline(l, &rows);
        }
    }
}

fn filtered(l: &Library, query: &str, tags: &[&str], sort: SortMode) -> Vec<String> {
    let mut rows = Vec::new();
    l.filtered_rows(query, tags, &HashSet::new(), sort, &mut rows);
    outline(l, &rows)
}

#[test]
fn names_order_naturally() {
    let mut names = [
        "Lecture 11",
        "lecture 2",
        "Lecture 02",
        "Lecture 2",
        "_a",
        "9",
        "a",
        "A",
        "b",
    ];
    names.sort_by(|a, b| compare_names(a, b));
    assert_eq!(
        names,
        [
            "_a",
            "9",
            "a",
            "A",
            "b",
            "lecture 2",
            "Lecture 2",
            "Lecture 02",
            "Lecture 11"
        ]
    );
}

#[test]
fn rows_put_templates_then_folders_then_files_in_each_sort_mode() {
    let mut templates = folder("t", None);
    templates.name = "zz".into();
    templates.system = Some(json!({ "kind": "templates-root" }));
    let mut media = file("m", None);
    media.system = Some(json!({ "kind": "media" }));
    let mut old = file("a10", None);
    old.modified_at = 5;
    let l = library(&[
        templates,
        media,
        folder("dir", None),
        old,
        file("a9", None),
        file("in", Some("dir")),
        file("tpl", Some("t")),
    ]);
    assert_eq!(
        all_rows(&l, SortMode::NameAsc),
        ["t", " tpl", "dir", " in", "a9", "a10"]
    );
    assert_eq!(
        all_rows(&l, SortMode::NameDesc),
        ["t", " tpl", "dir", " in", "a10", "a9"]
    );
    assert_eq!(all_rows(&l, SortMode::Modified)[4..], ["a10", "a9"]);
    let mut rows = Vec::new();
    l.rows(&HashSet::new(), SortMode::NameAsc, &mut rows);
    assert_eq!(outline(&l, &rows), ["t", "dir", "a9", "a10"]);
    assert_eq!(l.get(l.slot("dir").unwrap()).unwrap().file_count, 1);
    assert!(l.get(l.slot("tpl").unwrap()).unwrap().is_template);
    assert_eq!(ids(&l, &l.recents(2)), ["a10", "a9"]);
    assert_eq!(ids(&l, &l.templates()), ["tpl"]);
}

#[test]
fn filtered_trees_keep_real_folders_and_order_by_rank_or_sort() {
    let mut fuzzy = file("fuzzy", Some("early"));
    fuzzy.name = "Algebre".into();
    let mut exact = file("exact", Some("late"));
    exact.name = "Algebra".into();
    let mut tagged = file("tagged", Some("late"));
    tagged.tags = vec!["uni/math".into()];
    let l = library(&[
        folder("early", None),
        folder("late", None),
        fuzzy,
        exact,
        tagged,
        file("other", None),
    ]);
    assert_eq!(
        filtered(&l, "algebra", &[], SortMode::NameAsc),
        ["late", " exact", "early", " fuzzy"]
    );
    assert_eq!(
        filtered(&l, "", &["uni"], SortMode::NameAsc),
        ["late", " tagged"]
    );
    assert!(filtered(&l, "algebra", &["uni"], SortMode::NameAsc).is_empty());
    assert!(filtered(&l, "", &["un"], SortMode::NameAsc).is_empty());
    let mut rows = Vec::new();
    let collapsed = HashSet::from([l.slot("late").unwrap()]);
    l.filtered_rows::<&str>("algebra", &[], &collapsed, SortMode::NameAsc, &mut rows);
    assert_eq!(outline(&l, &rows), ["late", "early", " fuzzy"]);
}

#[test]
fn search_needs_every_term_and_ranks_name_over_tag_and_exact_over_fuzzy() {
    let mut template = named("tpl", "physics", &[]);
    template.parent_id = Some("t".into());
    let mut templates = folder("t", None);
    templates.system = Some(json!({ "kind": "templates-root" }));
    let l = library(&[
        templates,
        template,
        named("fuzzy", "Physica", &[]),
        named("tag", "Untitled", &["physics"]),
        named("prefix", "Physicsmajor", &[]),
        named("exact", "Physics", &[]),
        named("two", "Physics Lab-Report 2", &[]),
    ]);
    let found = |q: &str| ids(&l, &l.search(q));
    assert_eq!(found("physics"), ["exact", "two", "prefix", "tag", "fuzzy"]);
    assert_eq!(found("phys rep"), ["two"]);
    assert_eq!(found("raport"), ["two"], "one edit for six letters");
    assert!(found("lav").is_empty(), "no fuzziness under four letters");
    assert!(found("physics chemistry").is_empty());
    assert!(found(" - ").is_empty());
}

#[test]
fn tags_list_hierarchically_with_ancestor_counts() {
    let l = library(&[
        named("1", "1", &["uni/math", "uni/art"]),
        named("2", "2", &["work"]),
        named("3", "3", &["work"]),
        named("4", "4", &["uni/math"]),
    ]);
    let list = l.tag_list(&["empty", "uni"]);
    let shown: Vec<(&str, u32, u16)> =
        list.iter().map(|t| (t.label(), t.count, t.depth)).collect();
    assert_eq!(
        shown,
        [
            ("uni", 2, 0),
            ("math", 2, 1),
            ("art", 1, 1),
            ("work", 2, 0),
            ("empty", 0, 0)
        ]
    );
}

#[test]
fn hidden_subtrees_stay_hidden_across_apply() {
    let mut l = library(&[folder("d", None), file("a", Some("d")), file("b", None)]);
    l.hide(&["d"]);
    let mut renamed = file("a", Some("d"));
    renamed.name = "needle".into();
    renamed.tags = vec!["x".into()];
    let late = file("late", Some("d"));
    l.apply([&renamed, &late, &folder("d", None)], []);
    assert_eq!(all_rows(&l, SortMode::NameAsc), ["b"]);
    assert!(l.slot("a").is_none() && l.search("needle").is_empty());
    assert!(l.tag_list::<&str>(&[]).is_empty());
    assert_eq!(ids(&l, &l.recents(9)), ["b"]);
    l.unhide(&["d"]);
    assert_eq!(all_rows(&l, SortMode::NameAsc), ["d", " late", " a", "b"]);
    assert_eq!(l.unique_name("b", None), "b 1");
}

#[test]
fn a_deleted_node_shows_again_when_sync_restores_it() {
    let mut l = library(&[file("a", None)]);
    l.hide(&["a"]);
    l.apply([], ["a"]);
    l.apply([&file("a", None)], []);
    assert_eq!(all_rows(&l, SortMode::NameAsc), ["a"]);
}

#[test]
fn broken_parent_links_surface_at_the_root() {
    let mut l = library(&[
        folder("orphan", Some("gone")),
        file("child", Some("orphan")),
        folder("y", Some("z")),
        folder("z", Some("y")),
        file("in-cycle", Some("z")),
        folder("self", Some("self")),
        file("leaf", None),
        file("under-file", Some("leaf")),
    ]);
    assert_eq!(
        all_rows(&l, SortMode::NameAsc),
        [
            "orphan",
            " child",
            "self",
            "y",
            " z",
            "  in-cycle",
            "leaf",
            "under-file"
        ]
    );
    let y = l.slot("y").unwrap();
    assert_eq!(ids(&l, &l.folder_chain(l.slot("z").unwrap())), ["y", "z"]);
    assert_eq!(l.get(y).unwrap().parent, None);
    // The missing parent arrives, and the cycle is broken by a move.
    l.apply([&folder("gone", None), &folder("y", None)], []);
    assert_eq!(
        all_rows(&l, SortMode::NameAsc)[..6],
        ["gone", " orphan", "  child", "self", "y", " z"]
    );
}

#[test]
fn applying_random_edits_matches_a_rebuild() {
    let mut seed = 7u64;
    let mut random = move |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 33) % n
    };
    let name = |i: u64| format!("n{i}");
    let mut nodes = std::collections::BTreeMap::new();
    let mut live = Library::default();
    for step in 0..2000 {
        let key = name(random(25));
        let mut removed = Vec::new();
        let mut upserted = Vec::new();
        if random(5) == 0 {
            nodes.remove(&key);
            removed.push(key);
        } else {
            let kind = if random(2) == 0 {
                NodeKind::Folder
            } else {
                NodeKind::File
            };
            let parent = (random(4) != 0).then(|| name(random(25)));
            let mut n = node(&key, &name(random(12)), parent.as_deref(), kind);
            n.modified_at = random(50);
            n.tags = vec![format!("t/{}", random(3))];
            match random(10) {
                0 => n.system = Some(json!({ "kind": "media" })),
                1 => n.system = Some(json!({ "kind": "templates-root" })),
                _ => {}
            }
            nodes.insert(key, n.clone());
            upserted.push(n);
        }
        live.apply(&upserted, removed.iter().map(String::as_str));
        let built = Library::new(&manifest(nodes.values()));
        let view = |l: &Library| {
            let counts: Vec<u32> = ["n1", "n2", "n3"]
                .iter()
                .filter_map(|i| Some(l.get(l.slot(i)?)?.file_count))
                .collect();
            (
                all_rows(l, SortMode::NameAsc),
                all_rows(l, SortMode::Modified),
                ids(l, &l.search("n1")),
                l.tag_list::<&str>(&[]),
                ids(l, &l.recents(5)),
                counts,
                l.len(),
            )
        };
        assert_eq!(view(&live), view(&built), "step {step}");
    }
}

#[test]
fn a_move_shown_early_follows_the_write_rules_and_can_be_put_back() {
    let mut l = library(&[
        folder("a", None),
        folder("b", Some("a")),
        folder("c", None),
        file("n", Some("b")),
        file("m", None),
    ]);
    assert!(!l.can_move("a", Some("a")), "into itself");
    assert!(!l.can_move("a", Some("b")), "into a descendant");
    assert!(!l.can_move("b", Some("a")), "where it already is");
    assert!(!l.can_move("m", None), "already at the root");
    assert!(!l.can_move("c", Some("n")), "into a file");
    let before = all_rows(&l, SortMode::NameAsc);

    // `a` cannot go into its own child and `n` is already there.
    let was = l.reparent(&["a", "n", "m"], Some("b"));
    assert_eq!(
        all_rows(&l, SortMode::NameAsc),
        ["a", " b", "  m", "  n", "c"]
    );
    assert_eq!(was.len(), 1);

    for (id, parent) in was {
        l.reparent(&[id], parent.as_deref());
    }
    assert_eq!(all_rows(&l, SortMode::NameAsc), before);
}

#[test]
fn a_flat_list_keeps_tagged_items_under_the_folder_and_searches_everywhere() {
    let tagged = |mut n: Node| {
        n.tags = vec!["exam".into()];
        n
    };
    let l = library(&[
        folder("dir", None),
        tagged(folder("sub", Some("dir"))),
        tagged(file("deep", Some("sub"))),
        tagged(file("near", Some("dir"))),
        file("plain", Some("dir")),
        tagged(file("outside", None)),
    ]);
    let flat = |query: &str, tags: &[&str], within: Option<&str>, sort| {
        let within = within.and_then(|w| l.slot(w));
        ids(&l, &l.flat(query, tags, within, sort))
    };
    assert_eq!(
        flat("", &["exam"], Some("dir"), SortMode::NameAsc),
        ["sub", "deep", "near"]
    );
    assert_eq!(
        flat("", &["exam"], None, SortMode::NameDesc),
        ["sub", "outside", "near", "deep"]
    );
    assert_eq!(
        flat("outside", &[], Some("dir"), SortMode::NameAsc),
        ["outside"]
    );
    assert!(flat("plain", &["exam"], None, SortMode::NameAsc).is_empty());
}
