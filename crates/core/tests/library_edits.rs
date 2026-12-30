use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    io,
    rc::Rc,
};

use myelin_core::{
    block::{BlockKind, ImageBlock},
    doc::Document,
    repository::{
        IdSource, MemStorage, Node, NodeKind, Op, OpKind, Repository, Storage,
        manifest::{Entry, Manifest},
        storage::Op as Batched,
        sync::replay,
    },
};

fn ids() -> IdSource {
    let mut n = 0;
    Box::new(move || {
        n += 1;
        format!("r{n}")
    })
}

fn repo() -> Repository<MemStorage> {
    Repository::open_with(MemStorage::default(), true, ids()).unwrap()
}

fn node(id: &str, parent: Option<&str>, kind: NodeKind) -> Node {
    let mut n = Node::new(id, id, kind, 1);
    n.parent_id = parent.map(Into::into);
    n
}

fn folder(id: &str, parent: Option<&str>) -> Node {
    node(id, parent, NodeKind::Folder)
}

fn file(id: &str, parent: Option<&str>) -> Node {
    node(id, parent, NodeKind::File)
}

// f/{c, sub/d}, e at the root; `c` and `e` each have a saved version.
fn populated() -> (Repository<MemStorage>, [String; 2]) {
    let mut r = repo();
    for n in [
        folder("f", None),
        folder("sub", Some("f")),
        file("c", Some("f")),
        file("d", Some("sub")),
        file("e", None),
        file("keep", None),
    ] {
        r.put_node(&n).unwrap();
    }
    let mut doc = Document::new();
    doc.add_layer();
    let versions = ["c", "e"].map(|id| {
        r.save_document(id, &doc, 2).unwrap();
        r.capture_version(id, 3).unwrap().unwrap().id
    });
    (r, versions)
}

fn tombstones(m: &Manifest) -> BTreeMap<String, String> {
    m.entries
        .keys()
        .filter_map(|id| Some((id.clone(), m.deletion_id(id)?.to_owned())))
        .collect()
}

#[test]
fn delete_many_takes_descendants_and_versions_and_replays_to_the_same_tombstones() {
    let (mut r, [vc, ve]) = populated();
    let mut remote = r.capture().unwrap().manifest;
    let removed = r.delete_many(&["c", "f", "gone", "e", "f"]).unwrap();
    let removed_set: BTreeSet<&str> = removed.iter().map(String::as_str).collect();
    assert_eq!(removed_set.len(), removed.len(), "each id once");
    assert_eq!(
        removed_set,
        BTreeSet::from(["f", "sub", "c", "d", "e", &vc, &ve])
    );
    let deletes: Vec<&str> = r
        .outbox()
        .iter()
        .filter(|o| o.kind == OpKind::DeleteNode)
        .filter_map(|o| o.node_id.as_deref())
        .collect();
    assert_eq!(deletes.len(), 4, "f, e and both versions; none for c");
    assert!(deletes.contains(&"f") && deletes.contains(&"e"));

    let captured = r.capture().unwrap();
    replay(&mut remote, &captured.manifest, &captured.outbox).unwrap();
    assert_eq!(tombstones(&remote), tombstones(&captured.manifest));
    assert!(remote.node("keep").is_some());
}

#[test]
fn batched_and_one_at_a_time_deletes_sync_to_the_same_state() {
    let states = [false, true].map(|batched| {
        let (mut r, _) = populated();
        let mut remote = r.capture().unwrap().manifest;
        if batched {
            r.delete_many(&["d", "f", "e"]).unwrap();
        } else {
            for id in ["d", "f", "e"] {
                r.delete(id).unwrap();
            }
        }
        let captured = r.capture().unwrap();
        replay(&mut remote, &captured.manifest, &captured.outbox).unwrap();
        // Version ids embed the bytes of a freshly made document, so compare by count.
        (
            remote.live().filter(|n| n.system.is_none()).count(),
            tombstones(&remote).len(),
        )
    });
    assert_eq!(states[0], states[1]);
    assert_eq!(states[0], (1, 7));
}

#[test]
fn a_run_of_deletes_replays_like_one_delete_at_a_time() {
    let mut start = Manifest::default();
    let mut local = Manifest::default();
    let put = |m: &mut Manifest, n: Node| {
        m.entries.insert(n.id.clone(), Entry::live(n, None));
    };
    for n in [
        folder("a", None),
        folder("b", Some("a")),
        file("c", Some("b")),
        folder("x", None),
        file("y", Some("x")),
    ] {
        put(&mut start, n);
    }
    // `y` moves under `a` between the deletions, so the child map has to be rebuilt.
    put(&mut local, file("y", Some("a")));
    let op = |kind, id: &str, rev: &str| Op {
        kind,
        node_id: Some(id.into()),
        queue_revision: rev.into(),
    };
    let ops = [
        op(OpKind::DeleteNode, "b", "1"),
        op(OpKind::DeleteNode, "x", "2"),
        op(OpKind::UpsertNode, "y", "3"),
        op(OpKind::DeleteNode, "a", "4"),
        op(OpKind::DeleteNode, "a", "5"),
    ];
    let mut together = start.clone();
    replay(&mut together, &local, &ops).unwrap();
    let mut single = start;
    for o in &ops {
        replay(&mut single, &local, std::slice::from_ref(o)).unwrap();
    }
    assert_eq!(together.entries, single.entries);
}

#[test]
fn moves_refuse_cycles_and_bad_targets_and_keep_selected_nesting() {
    let (mut r, _) = populated();
    let queued = r.outbox().len();
    for target in ["f", "sub", "c", "missing"] {
        assert!(r.move_many(&["f"], Some(target), 9).unwrap().is_empty());
    }
    assert!(r.move_many(&["e"], None, 9).unwrap().is_empty());
    assert_eq!(r.outbox().len(), queued);
    assert_eq!(r.get("e").unwrap().modified_at, 2);

    r.put_node(&folder("to", None)).unwrap();
    let moved = r.move_many(&["c", "f", "e", "e"], Some("to"), 9).unwrap();
    assert_eq!(moved, ["f", "e"], "c stays inside f");
    assert_eq!(r.get("c").unwrap().parent_id.as_deref(), Some("f"));
    assert_eq!(r.get("e").unwrap().modified_at, 9);
}

#[test]
fn delete_tag_removes_the_subtree_from_nodes_and_registry_only() {
    let mut r = repo();
    let mut n = file("a", None);
    n.tags = ["a", "a/b", "ab", "z/a"].map(Into::into).to_vec();
    r.put_node(&n).unwrap();
    r.put_node(&file("other", None)).unwrap();
    r.add_registry_tags(&[" a / b /c ", "ab"]).unwrap();
    assert_eq!(
        r.settings().tag_registry,
        serde_json::json!(["a", "a/b", "a/b/c", "ab"])
    );
    assert_eq!(r.delete_tag("a", 7).unwrap(), ["a"]);
    assert_eq!(r.get("a").unwrap().tags, ["ab", "z/a"]);
    assert_eq!(r.get("a").unwrap().modified_at, 7);
    assert_eq!(r.settings().tag_registry, serde_json::json!(["ab"]));
}

#[test]
fn created_nodes_and_colors_survive_reopening() {
    let mut r = repo();
    let dir = r.create_folder("Uni", None, 1).unwrap();
    let mut doc = Document::new();
    doc.add_layer();
    let note = r.create_document("N", Some(&dir.id), &doc, 2).unwrap();
    assert_eq!(r.load_document(&note.id).unwrap().layers().len(), 1);
    r.set_folder_color(&dir.id, Some(" AbCdEf "), 3).unwrap();
    assert_eq!(r.get(&dir.id).unwrap().color.as_deref(), Some("#abcdef"));
    assert!(r.set_folder_color(&dir.id, Some("#abc"), 4).is_err());
    let root = r.ensure_templates_root(5).unwrap();
    assert_eq!(r.ensure_templates_root(6).unwrap(), root);
}

/// Takes `left` more batches, then fails.
struct Full {
    s: MemStorage,
    left: Rc<Cell<usize>>,
}

impl Storage for Full {
    fn read(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        self.s.read(key)
    }
    fn write(&self, key: &str, bytes: &[u8]) -> io::Result<()> {
        self.s.write(key, bytes)
    }
    fn delete(&self, key: &str) -> io::Result<()> {
        self.s.delete(key)
    }
    fn list(&self, prefix: &str) -> io::Result<Vec<String>> {
        self.s.list(prefix)
    }
    fn apply(&self, batch: &[Batched]) -> io::Result<()> {
        let left = self.left.get().checked_sub(1);
        self.left
            .set(left.ok_or_else(|| io::Error::other("disk full"))?);
        self.s.apply(batch)
    }
}

#[test]
fn templates_are_added_together_or_not_at_all() {
    let left = Rc::new(Cell::new(usize::MAX));
    let s = Full {
        s: MemStorage::default(),
        left: left.clone(),
    };
    let mut r = Repository::open_with(s, true, ids()).unwrap();
    let files = ["A", "A", "B"].map(|name| {
        let mut doc = Document::new();
        let layer = doc.add_layer();
        let image = ImageBlock {
            blob: doc.blobs.insert(b"picture".to_vec().into()),
            source_size: [4, 2],
            crop: [0.0, 0.0, 4.0, 2.0],
            source_url: None,
        };
        doc.add_block(layer, [0.0, 0.0, 4.0, 2.0], BlockKind::Image(image));
        (name.to_owned(), doc)
    });

    left.set(0);
    assert!(r.add_templates(&files, 1).is_err());
    assert!(r.nodes().is_empty());
    assert!(r.outbox().is_empty());

    left.set(1);
    let (root, added) = r.add_templates(&files, 1).unwrap();
    let name = |id: &String| r.get(id).unwrap().name.clone();
    assert_eq!(
        added.iter().map(name).collect::<Vec<_>>(),
        ["A", "A 1", "B"]
    );
    for id in &added {
        assert_eq!(r.get(id).unwrap().parent_id.as_ref(), Some(&root));
        let blobs = r.load_document(id).unwrap().blobs;
        let pictures: Vec<_> = blobs.iter().map(|(_, bytes)| bytes.to_vec()).collect();
        assert_eq!(pictures, [b"picture"]);
    }
    left.set(1);
    let (again, added) = r.add_templates(&files[..1], 2).unwrap();
    assert_eq!(again, root);
    assert_eq!(r.get(&added[0]).unwrap().name, "A 2");
}
