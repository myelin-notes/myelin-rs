//! The open note: saving, switching, deleting and merging, in a headless window over a temp home.
#![cfg(not(target_family = "wasm"))]

use std::{
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use client::{
    store::{LibraryState, Naming, Source},
    sync, thumbnails,
    workspace::{self, OpenError, OpenState, Workspace},
    writer::Touched,
};
use editor::Editor;
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, Render, Window, div, prelude::*,
};
use myelin_core::{
    block::{BlockId, BlockKind, sha256_hex},
    doc::{Document, Relation},
    repository::{FsStorage, Node, NodeKind, Repository, RepositoryConfig},
    synth,
};
use ui::testing::{Harness, run};

struct Root(Entity<Editor>);

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(self.0.clone())
            .child(ui::toasts(window, cx))
    }
}

/// A fresh home, so the app's data directory is this test's own.
fn home(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("myelin-workspace-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: cases run one at a time on the main thread, before the platform starts any.
    unsafe { std::env::set_var("HOME", &dir) };
    let data = platform_adapter::app_data_dir().expect("a data directory");
    assert!(data.starts_with(&dir), "tests must not touch real data");
    data
}

fn root(data: &std::path::Path) -> PathBuf {
    data.join(RepositoryConfig::Local.storage_dir())
}

/// The handles come first: the app checks on drop that none outlive it.
struct Desk {
    editor: Entity<Editor>,
    workspace: Entity<Workspace>,
    ui: Harness,
    data: PathBuf,
}

fn strokes(doc: &Document) -> u32 {
    doc.layers().iter().map(|l| l.strokes()).sum()
}

fn draw(doc: &mut Document, n: u32) {
    let layer = doc
        .layers()
        .last()
        .map(|l| l.id)
        .unwrap_or_else(|| doc.add_layer());
    // Distinct seeds: the same one twice makes duplicate strokes, which core repairs by rebuilding.
    static SEED: AtomicU32 = AtomicU32::new(0);
    synth::fill(doc, layer, SEED.fetch_add(n, Ordering::Relaxed), n);
}

/// Two empty notes, `a` and `b`, already in the local repository.
fn open(name: &str) -> (Desk, String, String) {
    let data = home(name);
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    let [a, b] = ["a", "b"].map(|n| {
        repo.create_document(n, None, &Document::new(), 1)
            .unwrap()
            .id
    });
    drop(repo);
    (start(data), a, b)
}

fn start(data: PathBuf) -> Desk {
    start_with(RepositoryConfig::Local, data)
}

fn start_with(config: RepositoryConfig, data: PathBuf) -> Desk {
    let mut parts = None;
    let ui = Harness::open(
        900.,
        700.,
        |cx| {
            sync::init(config, cx);
        },
        |window, cx| {
            let editor = cx.new(|cx| Editor::new(window, cx));
            let workspace = workspace::init(&editor, window, cx);
            parts = Some((editor.clone(), workspace));
            cx.new(|_| Root(editor))
        },
    );
    let (editor, workspace) = parts.unwrap();
    let mut app = Desk {
        ui,
        editor,
        workspace,
        data,
    };
    app.settle();
    app
}

impl Desk {
    fn settle(&mut self) {
        for _ in 0..4 {
            self.ui.frame();
        }
    }

    fn pass(&mut self, d: Duration) {
        self.ui.cx.advance_clock(d);
        self.settle();
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
    ) -> R {
        let workspace = self.workspace.clone();
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                workspace.update(cx, |w, cx| f(w, window, cx))
            })
            .unwrap()
    }

    fn open_note(&mut self, id: &str) {
        let id = id.to_owned();
        self.update(|w, window, cx| w.open_note(&id, window, cx));
        self.settle();
    }

    fn canvas<R>(
        &mut self,
        f: impl FnOnce(&mut Document, &mut editor::session::Session) -> R,
    ) -> R {
        let editor = self.editor.clone();
        let out = self
            .ui
            .cx
            .update(|cx| editor.update(cx, |e, cx| e.edit_canvas(cx, f)));
        self.settle();
        out
    }

    fn current(&mut self) -> Option<String> {
        self.update(|w, _, _| w.current().map(str::to_owned))
    }

    fn state(&mut self) -> OpenState {
        self.update(|w, _, _| w.state().clone())
    }

    fn library(&mut self) -> (LibraryState, Option<String>) {
        let store = self.update(|w, _, _| w.library_store().clone());
        self.ui.cx.update(|cx| {
            let error = sync::global(cx).read(cx).status().last_error.clone();
            (store.read(cx).state(cx), error)
        })
    }

    fn repo(&self) -> Repository<FsStorage> {
        Repository::open(FsStorage(root(&self.data))).unwrap()
    }

    fn stored(&self, id: &str) -> u32 {
        strokes(&self.repo().load_document(id).unwrap())
    }

    fn exists(&self, id: &str) -> bool {
        self.repo().get(id).is_some()
    }

    fn delete(&mut self, id: &str) {
        let ids = vec![id.to_owned()];
        let store = self.update(|w, _, _| w.library_store().clone());
        self.ui
            .cx
            .update(|cx: &mut App| store.update(cx, |s, cx| s.delete(ids, cx)));
        self.settle();
    }

    /// Stores a stroke the way sync does: behind the open document.
    fn change_behind(&mut self, id: &str) {
        let id = id.to_owned();
        self.ui.cx.update(|cx| {
            let sync = sync::global(cx);
            let sync = sync.read(cx);
            let repo = sync.repository().unwrap().clone();
            drop(sync.write(cx, repo, move |r| {
                let mut doc = r.load_document(&id)?;
                draw(&mut doc, 1);
                r.save_document(&id, &doc, 1234)?;
                let touched = Touched {
                    ids: vec![id.clone()],
                    content: vec![id],
                };
                Ok(((), touched))
            }));
        });
        self.settle();
    }

    /// Stores an unrelated document with `n` strokes under the note's id, as sync does.
    fn replace_behind(&mut self, id: &str, n: u32) {
        let id = id.to_owned();
        self.ui.cx.update(|cx| {
            let sync = sync::global(cx);
            let sync = sync.read(cx);
            let repo = sync.repository().unwrap().clone();
            drop(sync.write(cx, repo, move |r| {
                let mut doc = Document::new();
                draw(&mut doc, n);
                r.save_document(&id, &doc, 1234)?;
                let touched = Touched {
                    ids: vec![id.clone()],
                    content: vec![id],
                };
                Ok(((), touched))
            }));
        });
    }

    /// The strokes of each "(Recovered edits)" note.
    fn recovered(&self) -> Vec<u32> {
        let repo = self.repo();
        let notes = repo.nodes().into_iter();
        notes
            .filter(|n| n.name.ends_with("(Recovered edits)"))
            .map(|n| strokes(&repo.load_document(&n.id).unwrap()))
            .collect()
    }
}

fn a_replaced_note_is_reopened_and_not_merged() {
    let (mut app, a, _) = open("replaced");
    app.open_note(&a);
    app.canvas(|doc, _| draw(doc, 1));
    app.pass(Duration::from_secs(2));
    app.replace_behind(&a, 5);
    app.settle();
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 5);
    app.pass(Duration::from_secs(30));
    assert_eq!((app.stored(&a), app.recovered()), (5, vec![]));
}

fn unsaved_edits_to_a_replaced_note_become_a_note_of_their_own() {
    let (mut app, a, _) = open("replaced-unsaved");
    app.open_note(&a);
    app.canvas(|doc, _| draw(doc, 1));
    app.pass(Duration::from_secs(2));
    app.canvas(|doc, _| draw(doc, 1));
    app.replace_behind(&a, 5);
    app.pass(Duration::from_secs(2));
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 5);
    assert_eq!((app.stored(&a), app.recovered()), (5, vec![2]));
}

fn edits_made_while_a_replaced_note_is_kept_apart_join_the_same_note() {
    let (mut app, a, _) = open("replaced-typing");
    app.open_note(&a);
    app.canvas(|doc, _| draw(doc, 1));
    app.pass(Duration::from_secs(2));
    app.canvas(|doc, _| draw(doc, 1));
    app.replace_behind(&a, 5);
    while app.recovered().is_empty() {
        assert!(app.ui.cx.background_executor.tick());
    }
    app.canvas(|doc, _| draw(doc, 1));
    app.pass(Duration::from_secs(2));
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 5);
    assert_eq!((app.stored(&a), app.recovered()), (5, vec![3]));
}

fn quitting_keeps_unsaved_edits_to_a_replaced_note() {
    let (mut app, a, _) = open("replaced-quit");
    app.open_note(&a);
    app.canvas(|doc, _| draw(doc, 1));
    app.pass(Duration::from_secs(2));
    app.canvas(|doc, _| draw(doc, 1));
    app.replace_behind(&a, 5);
    app.update(|w, _, cx| w.flush(true, cx));
    assert_eq!((app.stored(&a), app.recovered()), (5, vec![2]));
}

fn edits_are_saved_after_a_second_and_before_switching() {
    let (mut app, a, b) = open("saving");
    app.open_note(&a);
    assert_eq!(app.state(), OpenState::Open(a.clone()));
    app.canvas(|doc, _| draw(doc, 1));
    assert_eq!(app.stored(&a), 0);
    app.pass(Duration::from_millis(1100));
    assert_eq!(app.stored(&a), 1);
    assert_eq!(app.repo().versions(&a).len(), 1);

    // Edits that never pause are still saved every ten seconds.
    for _ in 0..25 {
        app.canvas(|doc, _| draw(doc, 1));
        app.pass(Duration::from_millis(500));
    }
    assert!(app.stored(&a) > 1);

    app.canvas(|doc, _| draw(doc, 1));
    let drawn = app.canvas(|doc, _| strokes(doc));
    app.open_note(&b);
    assert_eq!(app.current(), Some(b.clone()));
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 0);
    assert_eq!(app.stored(&a), drawn);
    assert_eq!(app.stored(&b), 0);
}

fn a_newer_open_cancels_an_older_one() {
    let (mut app, a, b) = open("stale");
    let ids = (a.clone(), b.clone());
    app.update(move |w, window, cx| {
        w.open_note(&ids.0, window, cx);
        w.open_note(&ids.1, window, cx);
    });
    app.settle();
    assert_eq!(app.current(), Some(b.clone()));
    assert_eq!(app.state(), OpenState::Open(b));
}

fn a_note_that_cannot_open_leaves_no_note_open() {
    let (mut app, a, b) = open("broken");
    let mut repo = app.repo();
    let mut picture = Node::new("picture", "p", NodeKind::File, 1);
    picture.file_type = Some("png".into());
    repo.put_node(&picture).unwrap();
    let file = find(&root(&app.data), &format!("{b}.myelin"));
    std::fs::write(file, b"not a canvas").unwrap();
    drop(repo);
    // The app's repository read its manifest before the picture was added.
    app = start(app.data);
    for (id, unsupported) in [("nope", false), ("picture", true)] {
        app.open_note(&a);
        app.open_note(id);
        let want = match unsupported {
            true => OpenError::Unsupported("png".into()),
            false => OpenError::Missing,
        };
        assert_eq!(app.state(), OpenState::Failed(id.into(), want));
        assert_eq!(app.current(), None);
    }
    app.open_note(&b);
    assert!(matches!(
        app.state(),
        OpenState::Failed(_, OpenError::Corrupt(_))
    ));
    assert_eq!(app.current(), None);
}

fn find(dir: &std::path::Path, name: &str) -> PathBuf {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let found = find(&path, name);
            if found.file_name().is_some_and(|n| n == name) {
                return found;
            }
        } else if path.file_name().is_some_and(|n| n == name) {
            return path;
        }
    }
    dir.to_owned()
}

fn a_delete_hides_the_open_note_until_undone_or_committed() {
    let (mut app, a, b) = open("delete");
    app.open_note(&a);
    app.canvas(|doc, _| draw(doc, 1));
    app.delete(&a);
    assert_eq!((app.current(), app.state()), (None, OpenState::Closed));
    assert!(app.exists(&a));
    assert_eq!(app.stored(&a), 1, "saved before closing");

    let node = app
        .ui
        .tree()
        .into_iter()
        .find(|n| n.label.as_deref() == Some("Undo"))
        .expect("an undo button");
    app.ui.mouse_click(node.bounds.unwrap().center());
    app.settle();
    assert_eq!(app.current(), Some(a.clone()));

    app.delete(&a);
    app.pass(Duration::from_secs(5));
    app.delete(&b);
    assert!(app.exists(&a) && app.exists(&b));
    app.pass(Duration::from_millis(1100));
    assert!(!app.exists(&a), "its own window closed");
    assert!(app.exists(&b), "the later delete keeps its own");

    app.update(|w, _, cx| w.flush(true, cx));
    assert!(!app.exists(&b));
}

/// A home holding everything the Tauri app's engine wrote for `name`, nothing left out.
fn tauri_home(name: &str) -> PathBuf {
    let from = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core/tests/fixtures/tauri-handoff")
        .join(name);
    let data = home(&format!("tauri-{name}"));
    copy(&from, &data);
    data
}

fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let to = to.join(e.file_name());
        if e.path().is_dir() {
            copy(&e.path(), &to);
        } else {
            std::fs::copy(e.path(), to).unwrap();
        }
    }
}

fn flags(doc: &Document) -> Vec<String> {
    let mut flags: Vec<_> = doc.flag_blocks().map(|f| f.2.to_owned()).collect();
    flags.sort();
    flags
}

fn a_library_from_the_tauri_app_is_edited_and_restarted() {
    let data = tauri_home("local");
    let picture = b"a picture only an unsaved edit shows";
    let mut app = start(data.clone());
    let version = app.repo().versions("note")[0].id.clone();
    for strokes_before in 0..2 {
        assert_eq!(app.library(), (LibraryState::Ready, None));
        app.open_note("note");
        assert_eq!(app.state(), OpenState::Open("note".into()));
        assert_eq!(
            app.canvas(|doc, _| (flags(doc), strokes(doc))),
            (vec!["saved".into(), "unsaved".into()], strokes_before)
        );
        app.canvas(|doc, _| draw(doc, 1));
        app.pass(Duration::from_secs(2));
        drop(app);
        app = start(data.clone());
    }
    assert_eq!(app.stored("note"), 2);
    let repo = app.repo();
    let node = repo.get("note").unwrap();
    assert_eq!(
        (&*node.name, node.parent_id.as_deref(), &node.tags[..]),
        ("note.myelin", Some("folder"), &["kept".to_owned()][..])
    );
    let media = repo.read_media(&sha256_hex(picture)).unwrap().unwrap();
    assert_eq!(&media[..], picture);
    assert!(repo.versions("note").iter().any(|v| v.id == version));
    assert_eq!(flags(&repo.load_document(&version).unwrap()), ["saved"]);
}

fn notes_the_tauri_app_never_moved_are_not_hidden_by_an_empty_library() {
    let data = tauri_home("local");
    copy(&root(&data), &data);
    std::fs::remove_dir_all(root(&data)).unwrap();
    let mut app = start(data.clone());
    let (state, error) = app.library();
    assert_eq!(state, LibraryState::Unavailable);
    assert!(error.unwrap().contains("Open that app once"));
    assert!(!root(&data).exists());
}

fn a_synced_copy_from_the_tauri_app_waits_for_its_download() {
    let config = RepositoryConfig::GitHub {
        owner: "owner".into(),
        repo: "repo".into(),
        branch: "main".into(),
        credential_id: "default".into(),
    };
    let data = tauri_home("github");
    let aside = data.join("repositories/.tauri-handoff/github/owner__repo__main");
    // There is no sign-in here, so nothing is ever sent.
    for _ in 0..2 {
        let mut app = start_with(config.clone(), data.clone());
        let (state, error) = app.library();
        assert_ne!(state, LibraryState::Ready, "{error:?}");
        assert!(
            app.ui
                .cx
                .update(|cx| sync::global(cx).read(cx).repository().is_none())
        );
        assert!(aside.join("outbox.json").exists());
        assert!(aside.join("files/note.myelin").exists());
    }
}

fn a_library_on_an_unsupported_service_is_not_opened_as_local() {
    let data = tauri_home("github");
    let mut app = start_with(RepositoryConfig::Unsupported, data.clone());
    let (state, error) = app.library();
    assert_eq!(state, LibraryState::Unavailable);
    assert!(error.unwrap().contains("Google Drive"));
    assert!(!root(&data).exists());
    assert!(!data.join("repositories/unsupported").exists());
}

fn quitting_stores_unsaved_edits() {
    let (mut app, a, _) = open("quit");
    app.open_note(&a);
    app.canvas(|doc, _| draw(doc, 2));
    let workspace = app.workspace.clone();
    app.ui
        .cx
        .update(|cx| workspace.update(cx, |w, cx| w.flush(true, cx)));
    assert_eq!(app.stored(&a), 2);
}

fn switching_repository_commits_its_pending_deletes_there() {
    let (mut app, a, b) = open("switch");
    app.open_note(&b);
    app.canvas(|doc, _| draw(doc, 1));
    app.delete(&a);
    let other = RepositoryConfig::GitHub {
        owner: String::new(),
        repo: String::new(),
        branch: "main".into(),
        credential_id: String::new(),
    };
    let config = other.clone();
    app.ui.cx.update(|cx| {
        sync::global(cx).update(cx, |s, cx| s.set_config(config, cx));
    });
    app.settle();
    assert!(!app.exists(&a));
    assert_eq!(app.stored(&b), 1);
    assert_eq!(app.current(), None);
    let store = app.update(|w, _, _| w.library_store().clone());
    let state = app.ui.cx.update(|cx| store.read(cx).state(cx));
    assert_eq!(state, LibraryState::SetupRequired);
}

fn a_synced_change_merges_without_becoming_a_local_edit() {
    let (mut app, a, _) = open("merge");
    app.open_note(&a);
    app.change_behind(&a);
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 1);
    app.pass(Duration::from_secs(30));
    assert_eq!(
        app.repo().get(&a).unwrap().modified_at,
        1234,
        "nothing was saved back"
    );

    app.canvas(|doc, _| {
        doc.canvas_undo_boundary();
        draw(doc, 1);
    });
    app.change_behind(&a);
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 3);
    app.canvas(|doc, _| assert!(doc.canvas_undo(false)));
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 2);
    app.pass(Duration::from_secs(2));
    assert_eq!(app.stored(&a), 2);
}

fn a_synced_change_waits_while_a_text_box_is_open() {
    let (mut app, a, _) = open("typing");
    app.open_note(&a);
    app.canvas(|doc, session| {
        let layer = doc.add_layer();
        let kind = BlockKind::Text {
            text: "typing".into(),
            size: 16.0,
            color: 0,
        };
        let id: BlockId = doc.add_block(layer, [0., 0., 200., 40.], kind).unwrap();
        session.set_editing(doc, Some(id));
    });
    app.pass(Duration::from_secs(2));
    app.change_behind(&a);
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 0);
    app.canvas(|doc, session| session.set_editing(doc, None));
    assert_eq!(app.canvas(|doc, _| strokes(doc)), 1);
}

/// Two devices start from the same empty note, so their first edits to it must still merge.
fn a_new_note_keeps_its_history_across_devices() {
    let (mut app, _, _) = open("new-note");
    let store = app.update(|w, _, _| w.library_store().clone());
    app.ui.cx.update(|cx: &mut App| {
        store.update(cx, |s, cx| {
            s.create_note("new", None, Source::Blank, Naming::Final, cx)
                .detach()
        })
    });
    app.settle();
    let repo = app.repo();
    let id = repo
        .nodes()
        .into_iter()
        .find(|n| n.name == "new")
        .unwrap()
        .id
        .clone();
    let [mut ours, mut theirs] = [(); 2].map(|()| repo.load_document(&id).unwrap());
    draw(&mut ours, 1);
    draw(&mut theirs, 1);
    assert_eq!(ours.lineage().relation(&theirs.lineage()), Relation::Same);
}

fn the_camera_is_remembered_per_note() {
    let (mut app, a, b) = open("camera");
    app.open_note(&a);
    app.canvas(|_, s| (s.camera.zoom, s.camera.offset) = (2.0, [30.0, 40.0]));
    app.pass(Duration::from_millis(300));
    app.open_note(&b);
    assert_eq!(app.canvas(|_, s| s.camera.zoom), 1.0);
    app = start(app.data);
    app.open_note(&a);
    assert_eq!(
        app.canvas(|_, s| (s.camera.zoom, s.camera.offset)),
        (2.0, [30.0, 40.0])
    );
}

impl Desk {
    /// Gives the canvas a GPU; `false` where there is none.
    fn gpu(&mut self) -> bool {
        let editor = self.editor.clone();
        let found = self
            .ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                editor.update(cx, |e, cx| e.use_test_gpu(window, cx))
            })
            .unwrap();
        if !found {
            eprintln!("GPU test skipped: no adapter");
        }
        self.settle();
        found
    }

    fn thumbnail(&self, id: &str) -> PathBuf {
        self.data.join("thumbnails").join(format!("{id}.png"))
    }

    /// Lets renders in flight reach the disk; the GPU and the files take real time.
    fn drain_renders(&mut self) {
        for _ in 0..40 {
            self.pass(Duration::from_millis(5));
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn image(&mut self, id: &str) -> Option<gpui::Size<gpui::DevicePixels>> {
        let id = id.to_owned();
        self.ui.cx.update(|cx| {
            thumbnails::global(cx).update(cx, |t, cx| t.image(&id, 300, cx).map(|i| i.size(0)))
        })
    }
}

fn thumbnails_follow_edits_and_leaving_and_go_with_a_committed_delete() {
    let (mut app, a, b) = open("thumbnails");
    if !app.gpu() {
        return;
    }
    app.open_note(&a);
    app.pass(Duration::from_secs(4));
    app.drain_renders();
    assert!(
        !app.thumbnail(&a).exists(),
        "an empty note keeps the placeholder"
    );

    app.canvas(|doc, _| draw(doc, 3));
    app.pass(Duration::from_secs(29));
    app.drain_renders();
    assert!(!app.thumbnail(&a).exists(), "not yet 30 s");
    app.pass(Duration::from_secs(2));
    app.drain_renders();
    assert!(app.thumbnail(&a).exists());

    // Leaving draws at once, and only when something is pending.
    std::fs::remove_file(app.thumbnail(&a)).unwrap();
    app.canvas(|doc, _| draw(doc, 1));
    app.open_note(&b);
    app.drain_renders();
    assert!(app.thumbnail(&a).exists(), "drawn on leaving");
    std::fs::remove_file(app.thumbnail(&a)).unwrap();
    app.pass(Duration::from_secs(40));
    app.drain_renders();
    assert!(!app.thumbnail(&a).exists(), "once");
    assert!(!app.thumbnail(&b).exists(), "never edited, and empty");

    // Opened with strokes and no file: one after a short wait.
    app.open_note(&a);
    app.drain_renders();
    app.pass(Duration::from_secs(4));
    app.drain_renders();
    assert!(app.thumbnail(&a).exists(), "a missing one is made");
    assert_eq!(app.image(&a), None, "decoding");
    app.drain_renders();
    assert_eq!(
        app.image(&a).map(|s| s.width.0),
        Some(300),
        "no larger than asked"
    );

    // A pending delete keeps it, the committed one removes it, and the render on closing stays gone.
    app.canvas(|doc, _| draw(doc, 1));
    app.delete(&a);
    app.drain_renders();
    assert!(app.thumbnail(&a).exists(), "undo would keep it");
    app.pass(Duration::from_secs(7));
    app.drain_renders();
    assert!(!app.exists(&a));
    assert!(!app.thumbnail(&a).exists());
    assert_eq!(app.image(&a), None);
}

fn a_decode_overtaken_by_a_delete_or_a_new_render_is_dropped() {
    let (mut app, a, b) = open("decode");
    let write = |path: PathBuf, width: u32| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let raster = editor::textures::Raster {
            width,
            height: 10,
            rgba: vec![255; width as usize * 40],
        };
        std::fs::write(path, thumbnails::encode(&raster).unwrap()).unwrap();
    };
    write(app.thumbnail(&a), 20);
    write(app.thumbnail(&b), 20);

    assert_eq!(app.image(&a), None);
    let id = a.clone();
    app.ui
        .cx
        .update(|cx| thumbnails::global(cx).update(cx, |t, cx| t.remove(vec![id], cx)));
    app.settle();
    assert_eq!(app.image(&a), None, "removed while decoding");

    assert_eq!(app.image(&b), None);
    let id = b.clone();
    app.ui.cx.update(|cx| {
        let raster = editor::textures::Raster {
            width: 32,
            height: 20,
            rgba: vec![255; 32 * 20 * 4],
        };
        let pixels = gpui::Task::ready(Some(raster));
        thumbnails::global(cx).update(cx, |t, cx| t.store(&id, pixels, cx))
    });
    app.settle();
    assert_eq!(app.image(&b).map(|s| s.width.0), Some(32));
}

fn print_ui_thread_costs() {
    let data = home("cost");
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    let mut doc = Document::new();
    draw(&mut doc, 10_000);
    let id = repo.create_document("big", None, &doc, 1).unwrap().id;
    let other = repo
        .create_document("other", None, &Document::new(), 1)
        .unwrap()
        .id;
    let mut changed = repo.load_document(&id).unwrap();
    let state = changed.state_vector();
    draw(&mut changed, 1);
    let diff = Document::diff_snapshot(&changed.encode(), &state).unwrap();
    drop(repo);

    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let mut app = start(data);
    let (mut shown, mut captured, mut merged, mut parsed) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut framed = Vec::new();
    for _ in 0..7 {
        let at = Instant::now();
        let mut doc = Document::load(
            &Repository::open(FsStorage(root(&app.data)))
                .unwrap()
                .read_document(&id, &Default::default())
                .unwrap()
                .0,
        )
        .unwrap();
        parsed.push(ms(at.elapsed()));

        let editor = app.editor.clone();
        doc.enable_canvas_history();
        app.ui
            .cx
            .update_window(app.ui.window, |_, window, cx| {
                editor.update(cx, |e, cx| {
                    let at = Instant::now();
                    let view = e.new_view(Some(doc), window, cx);
                    e.show(view.clone(), window, cx);
                    shown.push(ms(at.elapsed()));

                    let state = view.document(cx).state_vector();
                    view.edit_document(cx, |d| draw(d, 1));
                    let at = Instant::now();
                    let d = view.document(cx);
                    std::hint::black_box((d.update_since(&state), d.state_vector()));
                    captured.push(ms(at.elapsed()));

                    let at = Instant::now();
                    view.apply_remote(&diff, Vec::new(), cx).unwrap();
                    merged.push(ms(at.elapsed()));
                });
            })
            .unwrap();
        framed.push(ms(app.ui.frame()));
    }
    app.open_note(&id);
    app.open_note(&other);
    println!(
        "10,000 strokes, UI thread ms: show {:.3}, next frame {:.2}, capture a save {:.3}, merge a synced stroke {:.3}; parse (background) {:.2}",
        median(shown),
        median(framed),
        median(captured),
        median(merged),
        median(parsed)
    );
}

fn tauri_checkpoint() {
    let data = home("equivalence");
    let target = root(&data);
    let id = if let Some(dir) = std::env::var_os("MYELIN_TEST_REPOSITORY") {
        let src = PathBuf::from(dir);
        std::fs::create_dir_all(target.join("files")).unwrap();
        for name in ["manifest.json", "repository.json"] {
            if src.join(name).is_file() {
                std::fs::copy(src.join(name), target.join(name)).unwrap();
            }
        }
        for file in std::fs::read_dir(src.join("files")).unwrap() {
            let file = file.unwrap();
            if file.file_type().unwrap().is_file() {
                std::fs::copy(file.path(), target.join("files").join(file.file_name()))
                    .unwrap();
            }
        }
        std::env::var("MYELIN_TEST_ID").unwrap()
    } else {
        let mut repo = Repository::open(FsStorage(target)).unwrap();
        let doc = Document::load(include_bytes!(
            "../../core/tests/fixtures/canvas-v1/24-text-spots.myelin"
        ))
        .unwrap();
        repo.create_document("Spots", None, &doc, 1).unwrap().id
    };
    let repo = Repository::open(FsStorage(root(&data))).unwrap();
    let original = repo.load_document(&id).unwrap();
    let count = strokes(&original);
    let text = myelin_core::extract::search_text(&original);
    let heights = |d: &Document| {
        d.layers()
            .iter()
            .flat_map(|l| d.blocks(l.id))
            .map(|b| (b.id, b.rect[3]))
            .collect::<Vec<_>>()
    };
    let mut app = start(data);
    app.open_note(&id);
    assert_eq!(app.current(), Some(id.clone()));
    app.pass(Duration::from_millis(1300));
    let opened = app.repo().load_document(&id).unwrap();
    println!(
        "height before {:?} after {:?}",
        heights(&original),
        heights(&opened)
    );
    assert_eq!(myelin_core::extract::search_text(&opened), text);
    assert_eq!(strokes(&opened), count);
    app.canvas(|doc, _| draw(doc, 1));
    app.update(|w, _, cx| w.flush(true, cx));
    assert_eq!(app.stored(&id), count + 1);
    app = start(app.data);
    app.open_note(&id);
    assert_eq!(app.current(), Some(id.clone()));
    assert_eq!(app.canvas(|doc, _| strokes(doc)), count + 1);
    assert_eq!(
        app.canvas(|doc, _| myelin_core::extract::search_text(doc)),
        text
    );
    if let Some(out) = std::env::var_os("MYELIN_TEST_RETURN") {
        use std::io::Write;
        std::fs::File::create_new(out)
            .unwrap()
            .write_all(&app.repo().load_document(&id).unwrap().encode())
            .unwrap();
    }
}

fn main() {
    macro_rules! cases {
        ($($name:ident),+) => { run(&[$((stringify!($name), $name)),+]) };
    }
    cases!(
        tauri_checkpoint,
        edits_are_saved_after_a_second_and_before_switching,
        a_newer_open_cancels_an_older_one,
        a_note_that_cannot_open_leaves_no_note_open,
        a_delete_hides_the_open_note_until_undone_or_committed,
        quitting_stores_unsaved_edits,
        a_library_from_the_tauri_app_is_edited_and_restarted,
        notes_the_tauri_app_never_moved_are_not_hidden_by_an_empty_library,
        a_synced_copy_from_the_tauri_app_waits_for_its_download,
        a_library_on_an_unsupported_service_is_not_opened_as_local,
        switching_repository_commits_its_pending_deletes_there,
        a_synced_change_merges_without_becoming_a_local_edit,
        a_synced_change_waits_while_a_text_box_is_open,
        a_replaced_note_is_reopened_and_not_merged,
        unsaved_edits_to_a_replaced_note_become_a_note_of_their_own,
        edits_made_while_a_replaced_note_is_kept_apart_join_the_same_note,
        quitting_keeps_unsaved_edits_to_a_replaced_note,
        a_new_note_keeps_its_history_across_devices,
        the_camera_is_remembered_per_note,
        thumbnails_follow_edits_and_leaving_and_go_with_a_committed_delete,
        a_decode_overtaken_by_a_delete_or_a_new_render_is_dropped,
        print_ui_thread_costs
    );
}
