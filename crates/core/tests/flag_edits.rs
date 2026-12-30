use std::collections::{HashMap, HashSet};

use myelin_core::{
    block::{BlockId, BlockKind},
    doc::{Document, ElementHandle, FlagEdit},
    repository::{
        FsStorage, MemStorage, Node, NodeKind, OpKind, Repository, Storage, UnreadableNotes,
    },
};

fn flag(d: &mut Document, type_id: &str) -> BlockId {
    let layer = match d.layers().first() {
        Some(l) => l.id,
        None => d.add_layer(),
    };
    let kind = BlockKind::Flag {
        type_id: type_id.into(),
        label: "old".into(),
    };
    d.add_block(layer, [1.0, 2.0, 0.0, 0.0], kind).unwrap()
}

fn flags(d: &Document) -> Vec<(BlockId, String, String)> {
    let mut out: Vec<_> = d
        .flag_blocks()
        .map(|(id, t, l)| (id, t.into(), l.into()))
        .collect();
    out.sort_by_key(|f| *f.0.as_bytes());
    out
}

fn save(repo: &mut Repository<impl Storage>, id: &str, d: &Document) {
    repo.put_node(&Node::new(id, id, NodeKind::File, 1))
        .unwrap();
    repo.save_document(id, d, 2).unwrap();
}

#[test]
fn bulk_edits_reach_only_the_listed_flags_past_locks_and_merge_into_an_open_canvas() {
    let mut repo = Repository::open_tracked(MemStorage::default()).unwrap();
    let (mut a, mut b, mut other) = (Document::new(), Document::new(), Document::new());
    let locked = flag(&mut a, "x");
    let unlisted = flag(&mut a, "x");
    assert!(a.set_locked(&ElementHandle::Block(locked), true));
    let second = flag(&mut b, "x");
    flag(&mut other, "x");
    for (id, d) in [("a", &a), ("b", &b), ("other", &other)] {
        save(&mut repo, id, d);
    }
    let outbox: Vec<_> = repo.outbox().to_vec();
    repo.ack(
        &outbox
            .iter()
            .map(|o| o.queue_revision.clone())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    assert_eq!(repo.list_flags().flags.len(), 4);

    // The open copy of `a` is ahead of the saved one.
    let mut open = repo.load_document("a").unwrap();
    open.enable_canvas_history();
    let unsaved = flag(&mut open, "y");

    let targets = HashMap::from([
        ("a".to_owned(), HashSet::from([locked])),
        ("b".to_owned(), HashSet::from([second])),
        ("gone".to_owned(), HashSet::from([second])),
    ]);
    let mut apply = |edit: FlagEdit, open: &mut Document| {
        let updates = repo.edit_flags(&targets, &edit, 3).unwrap();
        assert_eq!(updates.len(), 2);
        for (canvas, update) in updates {
            if canvas == "a" {
                open.session(Document::FORMAT)
                    .unwrap()
                    .apply_update(&update)
                    .unwrap();
            }
        }
        let pushed: HashSet<_> = repo
            .outbox()
            .iter()
            .filter(|o| matches!(o.kind, OpKind::PushNote { .. }))
            .filter_map(|o| o.node_id.clone())
            .collect();
        assert_eq!(pushed, HashSet::from(["a".into(), "b".into()]));
        let listed = repo.list_flags().flags;
        (repo.load_document("a").unwrap(), listed)
    };

    let (saved, _) = apply(FlagEdit::SetType("z".into()), &mut open);
    let (_, listed) = apply(FlagEdit::Rename("new".into()), &mut open);
    let of = |id| listed.iter().find(|f| f.id == id).unwrap();
    assert_eq!((&*of(second).type_id, &*of(second).label), ("z", "new"));
    assert_eq!((&*of(unlisted).type_id, &*of(unlisted).label), ("x", "old"));
    assert!(saved.is_locked(&ElementHandle::Block(locked)));
    assert!(flags(&open).contains(&(locked, "z".into(), "new".into())));

    let (saved, listed) = apply(FlagEdit::Remove, &mut open);
    assert_eq!(listed.len(), 2);
    assert_eq!(flags(&saved), [(unlisted, "x".into(), "old".into())]);
    assert!(open.find_block(locked).is_none() && open.find_block(unsaved).is_some());
    // The repository's edit is not the open canvas's to undo; its own insert still is.
    assert!(open.canvas_undo(false));
    assert!(open.find_block(unsaved).is_none() && open.find_block(locked).is_none());

    let before = repo.load_document("other").unwrap().encode();
    assert_eq!(before, other.encode());
}

#[test]
fn an_unreadable_canvas_is_reported_and_stops_an_edit_before_it_changes_anything() {
    let dir = std::env::temp_dir().join(format!("myelin-flags-{}", std::process::id()));
    let mut repo = Repository::open(FsStorage(dir.clone())).unwrap();
    let mut good = Document::new();
    let id = flag(&mut good, "x");
    for name in ["a", "b", "broken", "empty"] {
        save(&mut repo, name, &good);
    }
    std::fs::write(dir.join("files/broken.myelin"), b"junk").unwrap();
    std::fs::remove_file(dir.join("files/empty.myelin")).unwrap();

    let mut listing = repo.list_flags();
    listing.unread.sort();
    assert_eq!(listing.unread, ["broken", "empty"]);
    assert_eq!(listing.flags.len(), 2);

    let targets = ["a", "broken", "b", "empty"]
        .map(|c| (c.to_owned(), HashSet::from([id])))
        .into();
    let error = repo.edit_flags(&targets, &FlagEdit::Remove, 3).unwrap_err();
    let named = error.get_ref().unwrap().downcast_ref::<UnreadableNotes>();
    assert_eq!(named.unwrap().0, ["broken", "empty"]);
    assert_eq!(repo.list_flags().flags.len(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}
