use std::{
    alloc::{GlobalAlloc, Layout, System},
    collections::HashSet,
    hint::black_box,
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

use myelin_core::{
    doc::Document,
    repository::{
        FsStorage, Node, NodeKind, Repository, Storage,
        library::{Library, SortMode},
        manifest::{Entry, Manifest, meta_key},
        sync::replay,
    },
};
use serde_json::json;

struct Counting;

static HEAP: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        HEAP.fetch_add(l.size(), Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        HEAP.fetch_sub(l.size(), Ordering::Relaxed);
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const NODES: usize = 10_000;
const FOLDERS: usize = 600;
const VERSIONS: usize = 500;
const DELETES: usize = 1_000;

const WORDS: [&str; 16] = [
    "Lecture",
    "Linear",
    "Algebra",
    "Notes",
    "Homework",
    "Physics",
    "Draft",
    "Meeting",
    "Analysis",
    "Chemistry",
    "Review",
    "Project",
    "Sketch",
    "Summary",
    "Exam",
    "Research",
];
const TAGS: [&str; 8] = [
    "uni",
    "uni/math",
    "uni/physics",
    "work",
    "work/meetings",
    "ideas",
    "todo",
    "archive",
];

fn folder_id(i: usize) -> String {
    format!("folder-{i:032}")
}

fn file_id(i: usize) -> String {
    format!("file-{i:032}")
}

fn name(i: usize) -> String {
    format!("{} {} {}", WORDS[i % 16], WORDS[(i / 16 + 3) % 16], i % 97)
}

fn generate(s: &FsStorage) {
    let put = |n: Node| {
        let id = n.id.clone();
        let bytes = serde_json::to_vec(&Entry::live(n, None)).unwrap();
        s.write(&meta_key(&id), &bytes).unwrap();
    };
    let content = Document::new().encode();
    for i in 0..FOLDERS {
        let mut n = Node::new(&folder_id(i), &name(i), NodeKind::Folder, 1_000 + i as u64);
        n.parent_id = (i >= 20).then(|| folder_id((i - 20) / 4));
        put(n);
    }
    let mut root = Node::new(
        "version-history-root",
        ".myelin-version-history",
        NodeKind::Folder,
        1,
    );
    root.system = Some(json!({ "kind": "version-history-root" }));
    put(root);
    for i in 0..NODES - FOLDERS - VERSIONS - 1 {
        let id = file_id(i);
        let mut n = Node::new(&id, &name(i * 7 + 1), NodeKind::File, 2_000 + i as u64);
        n.file_type = Some("myelin".into());
        n.parent_id = Some(folder_id(i % FOLDERS));
        n.tags = (0..i % 3).map(|t| TAGS[(i + t * 3) % 8].into()).collect();
        s.write(&format!("files/{id}.myelin"), &content).unwrap();
        put(n);
    }
    for i in 0..VERSIONS {
        let id = format!("version-{i:032}");
        let mut n = Node::new(&id, "version", NodeKind::File, 3_000);
        n.file_type = Some("myelin".into());
        n.parent_id = Some("version-history-root".into());
        n.system = Some(
            json!({ "kind": "file-version", "sourceFileId": file_id(i * 4), "capturedAt": i }),
        );
        s.write(&format!("files/{id}.myelin"), &content).unwrap();
        put(n);
    }
}

fn fresh(tag: &str) -> FsStorage {
    let dir =
        std::env::temp_dir().join(format!("myelin-library-bench-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let s = FsStorage(dir);
    Repository::open(FsStorage(s.0.clone())).unwrap();
    generate(&s);
    s
}

fn time<T>(label: &str, runs: u32, mut f: impl FnMut() -> T) -> T {
    let t = Instant::now();
    for _ in 1..runs {
        black_box(f());
    }
    let out = f();
    println!("{label:<44}{:?}", t.elapsed() / runs);
    out
}

fn main() {
    let s = fresh("single");
    let targets: Vec<String> = (0..DELETES).map(|i| file_id(i * 2)).collect();
    let mut r = time("Repository::open", 1, || {
        Repository::open_tracked(FsStorage(s.0.clone())).unwrap()
    });
    let manifest = Manifest::load(&s).unwrap();
    println!("records: {}", manifest.entries.len());

    let before = HEAP.load(Ordering::Relaxed);
    let library = Library::new(&manifest);
    let bytes = HEAP.load(Ordering::Relaxed) - before;
    println!("library: {} nodes, {bytes} heap bytes", library.len());
    drop(library);
    let mut library = time("Library::new", 20, || Library::new(&manifest));

    let mut rows = Vec::new();
    library.rows(&HashSet::new(), SortMode::NameAsc, &mut rows);
    let mut expanded = HashSet::new();
    loop {
        let before = expanded.len();
        expanded.extend(rows.iter().map(|r| r.slot));
        library.rows(&expanded, SortMode::NameAsc, &mut rows);
        if expanded.len() == before {
            break;
        }
    }
    println!("expanded rows: {}", rows.len());
    for sort in [SortMode::NameAsc, SortMode::NameDesc, SortMode::Modified] {
        time(&format!("rows, fully expanded, {sort:?}"), 100, || {
            library.rows(&expanded, sort, &mut rows)
        });
    }
    let mut node = manifest.node(&file_id(77)).unwrap().clone();
    time("apply one node", 100, || {
        node.name.push('x');
        library.apply([&node], [])
    });
    for q in [
        "lecture",
        "linear alg 42",
        "lectur physica",
        "l",
        "uni",
        "zzzzzz",
    ] {
        let hits = time(&format!("search {q:?}"), 50, || library.search(q));
        println!("  {} hits", hits.len());
    }
    time("filtered_rows \"lecture\"", 50, || {
        library.filtered_rows::<&str>(
            "lecture",
            &[],
            &HashSet::new(),
            SortMode::NameAsc,
            &mut rows,
        )
    });
    time("recents(20)", 100, || library.recents(20));
    time("tag_list", 100, || library.tag_list::<&str>(&[]));

    time(&format!("delete {DELETES} one at a time"), 1, || {
        for id in &targets {
            r.delete(id).unwrap();
        }
    });
    std::fs::remove_dir_all(&s.0).unwrap();

    let s = fresh("batch");
    let mut r = Repository::open_tracked(FsStorage(s.0.clone())).unwrap();
    let mut remote = Manifest::load(&s).unwrap();
    let removed = time(&format!("delete_many of {DELETES}"), 1, || {
        r.delete_many(&targets).unwrap()
    });
    println!("  {} removed, {} ops", removed.len(), r.outbox().len());
    time("library hide", 1, || library.hide(&targets));
    time("library apply removals", 1, || {
        library.apply([], removed.iter().map(String::as_str))
    });
    let captured = r.capture().unwrap();
    time("replay of those deletes", 1, || {
        replay(&mut remote, &captured.manifest, &captured.outbox).unwrap()
    });
    std::fs::remove_dir_all(&s.0).unwrap();
}
