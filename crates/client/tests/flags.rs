#![cfg(not(target_family = "wasm"))]

use std::{collections::HashSet, sync::Arc};

use client::flags::{FlagList, FlagTree, FlagsFilter, Row};
use editor::blocks::flag::FlagType;
use myelin_core::{
    block::BlockId,
    repository::{
        Entry, FlagRef, Manifest, Node, NodeKind, NoteFlag,
        library::{Library, SortMode},
    },
};

fn node(id: &str, parent: Option<&str>, kind: NodeKind, modified: u64) -> Node {
    let mut n = Node::new(id, id, kind, modified);
    n.parent_id = parent.map(Into::into);
    n
}

fn library() -> Library {
    let (folder, file) = (NodeKind::Folder, NodeKind::File);
    let mut manifest = Manifest::default();
    for n in [
        node("School", None, folder, 1),
        node("Math", Some("School"), folder, 2),
        node("Loose", None, file, 5),
        node("Lecture 2", Some("Math"), file, 1),
        node("Lecture 11", Some("Math"), file, 3),
        node("Syllabus", Some("School"), file, 9),
        node("No flags", Some("School"), file, 1),
    ] {
        manifest.entries.insert(n.id.clone(), Entry::live(n, None));
    }
    Library::new(&manifest)
}

fn flags() -> Vec<NoteFlag> {
    [
        ("Loose", 1, "a", "todo"),
        ("Lecture 2", 1, "b", "todo"),
        ("Syllabus", 1, "c", "review"),
        ("Lecture 11", 1, "d", "deleted"),
        ("Lecture 2", 2, "e", "review"),
        ("gone", 1, "f", "todo"),
    ]
    .map(|(canvas, id, label, type_id)| NoteFlag {
        at: FlagRef {
            canvas: canvas.into(),
            id: BlockId::from_u128(id),
        },
        type_id: type_id.into(),
        label: label.into(),
    })
    .into()
}

fn types() -> Vec<FlagType> {
    ["review", "todo"]
        .map(|id| FlagType {
            id: id.into(),
            name: id.into(),
            color: "#ef4444".into(),
        })
        .into()
}

fn tree(library: &Library, filter: &FlagsFilter, closed: &[&str]) -> FlagTree {
    let closed: HashSet<Arc<str>> = closed.iter().map(|&id| id.into()).collect();
    FlagTree::new(&flags(), &types(), library, filter, &closed)
}

/// Rows indented by depth, a group with the labels of the flags under it.
fn outline(library: &Library, tree: &FlagTree) -> Vec<String> {
    let flags = flags();
    let label = |at: usize| flags[tree.visible[at]].label.clone();
    let row = |row: &Row| match row {
        Row::Group {
            slot, depth, flags, ..
        } => {
            let under: String = flags.clone().map(label).collect();
            let name = library.get(*slot).unwrap().name;
            format!("{}{name}: {under}", " ".repeat(usize::from(*depth)))
        }
        Row::Flag { at, depth } => {
            format!("{}{}", " ".repeat(usize::from(*depth)), label(*at))
        }
    };
    tree.rows.iter().map(row).collect()
}

#[test]
fn flags_nest_under_shared_folders_in_the_chosen_order() {
    let l = library();
    let mut filter = FlagsFilter::default();
    assert_eq!(
        outline(&l, &tree(&l, &filter, &[])),
        [
            "School: bedc",
            " Math: bed",
            "  Lecture 2: be",
            "   b",
            "   e",
            "  Lecture 11: d",
            "   d",
            " Syllabus: c",
            "  c",
            "Loose: a",
            " a",
        ]
    );
    filter.sort = SortMode::Modified;
    assert_eq!(
        outline(&l, &tree(&l, &filter, &["Lecture 11", "Lecture 2"]))[..4],
        [
            "School: dbec",
            " Math: dbe",
            "  Lecture 11: d",
            "  Lecture 2: be"
        ]
    );
}

#[test]
fn a_closed_group_keeps_its_flags_and_hides_its_rows() {
    let l = library();
    let tree = tree(&l, &FlagsFilter::default(), &["School"]);
    assert_eq!(outline(&l, &tree), ["School: bedc", "Loose: a", " a"]);
    assert_eq!(tree.visible.len(), 5);
}

#[test]
fn the_query_reaches_folder_names_and_counts_ignore_the_picked_types() {
    let l = library();
    let mut filter = FlagsFilter {
        query: " MATH ".into(),
        types: vec!["todo".into(), "no longer a type".into()],
        ..Default::default()
    };
    let shown = tree(&l, &filter, &[]);
    assert_eq!(
        outline(&l, &shown),
        ["School: b", " Math: b", "  Lecture 2: b", "   b"]
    );
    // A flag of a deleted type counts as the first one.
    assert_eq!((shown.counts.clone(), shown.matched()), (vec![2, 1], 3));

    filter.types = vec!["no longer a type".into()];
    assert_eq!(tree(&l, &filter, &[]).visible.len(), 3);
    filter.query = "syl".into();
    assert_eq!(
        outline(&l, &tree(&l, &filter, &[]))[1..],
        [" Syllabus: c", "  c"]
    );
}

#[test]
fn a_selection_outlives_a_filter_but_only_what_shows_is_acted_on() {
    let l = library();
    let mut filter = FlagsFilter::default();
    let mut list = FlagList::default();
    list.set_types(types());
    list.replace(|_| true, flags());
    assert!(list.refresh(Some(&l), &filter));
    assert!(!list.refresh(Some(&l), &filter), "nothing changed");
    let selected = |list: &FlagList| -> String {
        let flags = list.selection();
        flags.iter().map(|f| &*list.get(f).unwrap().label).collect()
    };

    // "b" has the same id as flags in other notes.
    let math = l.slot("Math");
    list.toggle_all(math);
    assert_eq!(selected(&list), "bed");
    list.toggle_all(None);
    assert_eq!(selected(&list), "bedca", "some were, so all are");

    filter.toggle_type("todo", &types());
    list.invalidate();
    list.refresh(Some(&l), &filter);
    assert_eq!(selected(&list), "ba");
    list.toggle_all(math);
    assert_eq!(selected(&list), "a");

    filter.toggle_type("todo", &types());
    list.invalidate();
    list.refresh(Some(&l), &filter);
    assert_eq!(selected(&list), "edca");

    list.replace(|note| note == "Lecture 11", Vec::new());
    list.refresh(Some(&l), &filter);
    assert_eq!(selected(&list), "eca");
}
