//! The library sidebar, in a headless window over a temp home.
#![cfg(not(target_family = "wasm"))]

use std::{
    collections::HashSet,
    path::PathBuf,
    time::{Duration, Instant},
};

use client::{
    prefs::Prefs,
    sidebar::{SEARCH_DEBOUNCE, SIDEBAR_WIDTH, Sidebar, Tree, match_ranges},
    store::{LibraryStore, UNDO_WINDOW},
    sync,
    tab_bar::Shell,
    workspace::{self, Workspace},
};
use editor::Editor;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollWheelEvent,
    Window, point, px, size,
};
use myelin_core::{
    doc::Document,
    repository::{FsStorage, Node, NodeKind, Repository, RepositoryConfig, library::SortMode},
};
use ui::testing::{Harness, run};

/// A fresh home, so the app's data directory is this test's own.
fn home(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("myelin-sidebar-{}-{name}", std::process::id()));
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

struct Ids {
    school: String,
    biology: String,
    cells: String,
    dna: String,
    maths: String,
    ideas: String,
    todo: String,
}

fn fill(data: &std::path::Path) -> Ids {
    let mut repo = Repository::open(FsStorage(root(data))).unwrap();
    let mut folder =
        |name: &str, parent: Option<&str>| repo.create_folder(name, parent, 1).unwrap().id;
    let school = folder("School", None);
    let biology = folder("Biology", Some(&school));
    let _archive = folder("Archive", None);
    let mut note = |name: &str, parent: Option<&str>| {
        repo.create_document(name, parent, &Document::new(), 1)
            .unwrap()
            .id
    };
    let cells = note("Cell structure", Some(&biology));
    let dna = note("DNA replication", Some(&biology));
    let maths = note("Maths revision", Some(&school));
    let ideas = note("Ideas", None);
    let todo = note("Todo", None);
    for (id, name, kind) in [
        ("photo", "Microscope photo", "png"),
        ("marks", "Marks", "csv"),
        ("clip", "Lab clip", "mp4"),
    ] {
        let mut node = Node::new(id, name, NodeKind::File, 1);
        node.file_type = Some(kind.into());
        node.parent_id = Some(school.clone());
        repo.put_node(&node).unwrap();
    }
    repo.set_folder_color(&school, Some("#60a5fa"), 2).unwrap();
    Ids {
        school,
        biology,
        cells,
        dna,
        maths,
        ideas,
        todo,
    }
}

fn setup_required_leads_to_the_repository_settings() {
    let data = home("setup");
    let mut app = start_with(
        &data,
        1100.,
        720.,
        RepositoryConfig::GitHub {
            owner: String::new(),
            repo: String::new(),
            branch: String::new(),
            credential_id: "none".into(),
        },
    );
    assert!(app.ui.find("sidebar-tree").is_none());
    app.ui.click("sidebar-open-settings");
    for _ in 0..10 {
        app.settle();
    }
    let section = app.ui.get("settings-sync-kind-local").bounds.unwrap();
    assert!(section.origin.y < px(400.), "scrolled to it: {section:?}");
    assert!(section.origin.x >= px(288.), "beside the sidebar");
}

/// The handles come first: the app checks on drop that none outlive it.
struct Desk {
    sidebar: Entity<Sidebar>,
    workspace: Entity<Workspace>,
    store: Entity<LibraryStore>,
    editor: Entity<Editor>,
    ui: Harness,
}

fn start(data: &std::path::Path, width: f32, height: f32) -> Desk {
    start_with(data, width, height, RepositoryConfig::Local)
}

fn start_with(
    data: &std::path::Path,
    width: f32,
    height: f32,
    config: RepositoryConfig,
) -> Desk {
    let prefs = data.join("prefs.json");
    let mut parts = None;
    let ui = Harness::open(
        width,
        height,
        |cx| {
            editor::bind_text_input_keys(cx);
            cx.set_global(Prefs::open(prefs));
            cx.set_reduce_motion(true);
            sync::init(config, cx);
        },
        |window, cx| {
            let editor = cx.new(|cx| Editor::new(window, cx));
            let workspace = workspace::init(&editor, window, cx);
            let shell = cx.new(|cx| Shell::new(editor.clone(), window, cx));
            let sidebar = shell.read(cx).sidebar().unwrap().clone();
            let store = workspace.read(cx).library_store().clone();
            parts = Some((sidebar, workspace, store, editor));
            shell
        },
    );
    let (sidebar, workspace, store, editor) = parts.unwrap();
    let mut desk = Desk {
        ui,
        sidebar,
        workspace,
        store,
        editor,
    };
    desk.settle();
    desk
}

fn open(name: &str) -> (Desk, Ids) {
    let data = home(name);
    let ids = fill(&data);
    (start(&data, 1100., 720.), ids)
}

fn row(id: &str) -> String {
    format!("sidebar-row-{id}")
}

impl Desk {
    fn settle(&mut self) {
        for _ in 0..4 {
            self.ui.advance(Duration::from_millis(1));
        }
    }

    fn pass(&mut self, d: Duration) {
        self.ui.cx.advance_clock(d);
        self.settle();
    }

    fn dispatch(&mut self, events: Vec<PlatformInput>) {
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                for event in events {
                    window.dispatch_event(event, cx);
                }
            })
            .unwrap();
        self.ui.frame();
    }

    /// Press, drag and release with the pointer.
    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>, modifiers: Modifiers) {
        let button = MouseButton::Left;
        self.dispatch(vec![PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: from,
            modifiers,
            click_count: 1,
            first_mouse: false,
        })]);
        if from != to {
            for step in 1..=8 {
                let t = step as f32 / 8.0;
                self.dispatch(vec![PlatformInput::MouseMove(MouseMoveEvent {
                    position: from + point((to.x - from.x) * t, (to.y - from.y) * t),
                    pressed_button: Some(button),
                    modifiers,
                })]);
            }
        }
        self.dispatch(vec![PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: to,
            modifiers,
            click_count: 1,
        })]);
        self.settle();
    }

    fn center(&mut self, id: &str) -> Point<Pixels> {
        self.ui.get(id).bounds.unwrap().center()
    }

    fn click_with(&mut self, id: &str, modifiers: Modifiers) {
        let at = self.center(&row(id));
        self.drag(at, at, modifiers);
    }

    fn click(&mut self, id: &str) {
        self.click_with(id, Modifiers::default());
    }

    fn press(&mut self, keys: &str) {
        self.ui.press(keys);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let key = if c == ' ' {
                "space".into()
            } else {
                c.to_string()
            };
            self.ui.press(&key);
        }
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Sidebar, &mut Window, &mut Context<Sidebar>) -> R,
    ) -> R {
        let sidebar = self.sidebar.clone();
        let out = self
            .ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                sidebar.update(cx, |s, cx| f(s, window, cx))
            })
            .unwrap();
        self.settle();
        out
    }

    fn rows(&mut self) -> Vec<String> {
        self.update(|s, _, _| s.tree().rows().iter().map(|r| r.name.to_string()).collect())
    }

    fn selection(&mut self) -> Vec<String> {
        self.update(|s, _, _| s.tree().selection().iter().map(|i| i.to_string()).collect())
    }

    fn cursor(&mut self) -> Option<String> {
        self.update(|s, _, _| s.tree().cursor().map(str::to_owned))
    }

    fn current(&mut self) -> Option<String> {
        let workspace = self.workspace.clone();
        self.ui
            .cx
            .update(|cx| workspace.read(cx).current().map(str::to_owned))
    }

    fn name_of(&mut self, id: &str) -> Option<String> {
        let store = self.store.clone();
        self.ui.cx.update(|cx| {
            let library = store.read(cx).library().unwrap();
            let slot = library.slot(id)?;
            library.get(slot).map(|i| i.name.to_owned())
        })
    }

    fn delete(&mut self, id: &str) {
        let (store, ids) = (self.store.clone(), vec![id.to_owned()]);
        self.ui
            .cx
            .update(|cx: &mut App| store.update(cx, |s, cx| s.delete(ids, cx)));
        self.settle();
    }

    fn tree_focused(&mut self) -> bool {
        let handle = {
            let sidebar = self.sidebar.clone();
            self.ui
                .cx
                .update(|cx| sidebar.read(cx).tree_focus().clone())
        };
        self.ui.has_focus(&handle)
    }

    fn strokes(&mut self) -> u32 {
        let editor = self.editor.clone();
        self.ui.cx.update(|cx| {
            editor.update(cx, |e, cx| {
                e.edit_canvas(cx, |doc, _| doc.layers().iter().map(|l| l.strokes()).sum())
            })
        })
    }

    fn undo(&mut self) {
        let undo = self
            .ui
            .tree()
            .into_iter()
            .find(|n| n.label.as_deref() == Some("Undo"))
            .expect("an undo button");
        self.ui.mouse_click(undo.bounds.unwrap().center());
        self.settle();
    }
}

fn shift() -> Modifiers {
    Modifiers::shift()
}

fn secondary() -> Modifiers {
    Modifiers::secondary_key()
}

fn matches_are_found_ignoring_case_and_merged() {
    let terms = |q: &str| q.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(match_ranges("Banana", &terms("ana")), vec![1..6]);
    assert_eq!(match_ranges("Ünit ÜBER", &terms("ü")), vec![0..2, 6..8]);
    assert_eq!(
        match_ranges("abc", &terms("z")),
        Vec::<std::ops::Range<usize>>::new()
    );
}

fn selection_follows_tauri() {
    let (mut app, ids) = open("selection");
    assert_eq!(app.rows(), ["Archive", "School", "Ideas", "Todo"]);
    app.click(&ids.school);
    assert_eq!(app.current(), None);
    app.click(&ids.biology);
    app.click(&ids.cells);
    assert_eq!(app.current(), Some(ids.cells.clone()));

    // A range covers what is on screen, so closing a folder leaves its contents out.
    app.click(&ids.biology);
    app.click_with(&ids.todo, shift());
    let picked = app.selection();
    assert!(picked.contains(&ids.biology) && picked.contains(&ids.todo));
    assert!(picked.contains(&ids.maths) && !picked.contains(&ids.cells));
    assert_eq!(
        app.current(),
        Some(ids.cells.clone()),
        "a range opens nothing"
    );

    // A selected folder stands for what is inside it.
    app.click(&ids.biology);
    app.click_with(&ids.cells, secondary());
    app.click_with(&ids.ideas, secondary());
    assert_eq!(app.selection(), [ids.biology.clone(), ids.ideas.clone()]);
    app.click_with(&ids.biology, secondary());
    assert_eq!(app.selection(), [ids.cells.clone(), ids.ideas.clone()]);
}

fn state_survives_removal_slot_reuse_and_reopening() {
    let data = home("survive");
    let ids = fill(&data);
    let mut app = start(&data, 1100., 720.);
    app.click(&ids.school);
    app.click(&ids.biology);
    app.click(&ids.dna);
    app.click(&ids.ideas);
    app.click_with(&ids.dna, secondary());
    let picked = app.selection();
    assert_eq!(picked, [ids.dna.clone(), ids.ideas.clone()]);

    // Committing a delete frees its slot, which the next note takes.
    app.delete(&ids.cells);
    app.pass(UNDO_WINDOW + Duration::from_millis(100));
    let store = app.store.clone();
    app.ui.cx.update(|cx| {
        store
            .update(cx, |s, cx| s.create_note("Aaa", None, cx))
            .detach()
    });
    app.settle();
    assert!(app.rows().contains(&"Aaa".to_owned()));
    assert_eq!(app.selection(), picked);
    assert_eq!(app.cursor(), Some(ids.dna.clone()));

    // A hidden folder comes back as it was.
    app.delete(&ids.school);
    assert!(!app.rows().contains(&"Biology".to_owned()));
    app.undo();
    assert!(app.rows().contains(&"DNA replication".to_owned()));

    // Another repository starts clean but keeps what was open, for the way back.
    let elsewhere = RepositoryConfig::GitHub {
        owner: "o".into(),
        repo: "r".into(),
        branch: "main".into(),
        credential_id: "none".into(),
    };
    for config in [elsewhere, RepositoryConfig::Local] {
        app.ui.cx.update(|cx| {
            sync::global(cx).update(cx, |s, cx| s.set_config(config, cx));
        });
        app.settle();
    }
    assert!(app.rows().contains(&"DNA replication".to_owned()));
    assert_eq!(app.selection(), Vec::<String>::new());
}

fn keys_move_expand_and_stop_at_the_edges() {
    let (mut app, ids) = open("keys");
    app.ui.focus("sidebar-tree");
    app.press("down");
    let archive = app.cursor().unwrap();
    app.press("up");
    assert_eq!(app.cursor().as_ref(), Some(&archive), "stops at the top");
    app.press("down");
    assert_eq!(app.cursor().as_ref(), Some(&ids.school));
    app.press("right");
    assert!(app.rows().contains(&"Biology".to_owned()));
    app.press("right");
    assert_eq!(app.cursor().as_ref(), Some(&ids.biology), "into the folder");
    app.press("left");
    assert_eq!(
        app.cursor().as_ref(),
        Some(&ids.school),
        "out to the parent"
    );
    app.press("left");
    assert_eq!(app.rows(), ["Archive", "School", "Ideas", "Todo"]);
    app.press("left");
    assert_eq!(app.cursor().as_ref(), Some(&ids.school));
    for _ in 0..9 {
        app.press("down");
    }
    assert_eq!(
        app.cursor().as_ref(),
        Some(&ids.todo),
        "stops at the bottom"
    );
    app.press("shift-up");
    app.press("shift-up");
    assert_eq!(
        app.selection(),
        [ids.school.clone(), ids.ideas.clone(), ids.todo.clone()]
    );
    app.press("shift-down");
    assert_eq!(app.selection(), [ids.ideas.clone(), ids.todo.clone()]);
    app.press("down");
    app.press("up");
    assert_eq!(app.selection(), std::slice::from_ref(&ids.ideas));
    app.press("enter");
    assert_eq!(app.current(), Some(ids.ideas.clone()));
    assert!(!app.tree_focused(), "Enter hands the canvas the keys");
    // The canvas has them now.
    app.press("down");
    app.press("delete");
    assert_eq!(app.cursor().as_ref(), Some(&ids.ideas));
    assert!(app.rows().contains(&"Ideas".to_owned()));
}

fn search_waits_and_clearing_restores_what_was_open() {
    let (mut app, ids) = open("search");
    app.click(&ids.school);
    let before = app.rows();
    let at = app.center("sidebar-search");
    app.drag(at, at, Modifiers::default());
    app.type_text("dn");
    app.ui
        .cx
        .advance_clock(SEARCH_DEBOUNCE - Duration::from_millis(10));
    app.settle();
    assert_eq!(app.rows(), before, "still typing");
    app.type_text("a");
    app.ui.cx.advance_clock(Duration::from_millis(20));
    app.settle();
    assert_eq!(app.rows(), before, "the older query was dropped");
    app.pass(SEARCH_DEBOUNCE);
    assert_eq!(app.rows(), ["School", "Biology", "DNA replication"]);

    // Keys meant for the field stay there.
    app.press("delete");
    app.press("enter");
    assert_eq!(app.current(), None);

    // A result folder closes without touching what was open.
    app.click(&ids.biology);
    assert_eq!(app.rows(), ["School", "Biology"]);
    app.click(&ids.school);
    app.ui.click("sidebar-search-clear");
    app.settle();
    assert_eq!(app.rows(), before);

    let at = app.center("sidebar-search");
    app.drag(at, at, Modifiers::default());
    app.type_text("zzz");
    app.pass(SEARCH_DEBOUNCE);
    assert_eq!(
        app.ui.get("sidebar-empty").label.as_deref(),
        Some("No results found")
    );
}

fn renaming_commits_cancels_or_leaves_the_name() {
    let (mut app, ids) = open("rename");
    app.ui.focus("sidebar-tree");
    app.press("up");
    app.press("up");
    for _ in 0..4 {
        app.press("down");
    }
    assert_eq!(app.cursor().as_ref(), Some(&ids.todo));

    app.press("f2");
    app.type_text("Plans");
    app.press("enter");
    assert_eq!(app.name_of(&ids.todo).as_deref(), Some("Plans"));
    assert!(app.tree_focused());

    app.press("f2");
    app.type_text("Nope");
    app.press("escape");
    assert_eq!(app.name_of(&ids.todo).as_deref(), Some("Plans"));

    app.press("f2");
    app.press("backspace");
    app.press("enter");
    assert_eq!(
        app.name_of(&ids.todo).as_deref(),
        Some("Plans"),
        "blank cancels"
    );

    // Clicking away commits, and only commits.
    app.press("f2");
    app.type_text("Later");
    app.click(&ids.ideas);
    assert_eq!(app.name_of(&ids.todo).as_deref(), Some("Later"));
    assert_eq!(app.current(), None);
    assert_eq!(app.update(|s, _, _| s.renaming().map(str::to_owned)), None);
}

fn a_new_note_is_named_but_not_opened() {
    let (mut app, ids) = open("create");
    app.ui.click("sidebar-new");
    app.settle();
    app.ui.click("sidebar-new-note");
    app.settle();
    let renaming = app
        .update(|s, _, _| s.renaming().map(str::to_owned))
        .unwrap();
    assert_eq!(app.name_of(&renaming).as_deref(), Some("Untitled Canvas"));
    app.press("escape");
    assert_eq!(app.current(), None);
    app.update(|s, window, cx| s.new_note(None, window, cx));
    let second = app
        .update(|s, _, _| s.renaming().map(str::to_owned))
        .unwrap();
    assert_eq!(app.name_of(&second).as_deref(), Some("Untitled Canvas 1"));
    app.press("escape");

    let school: std::sync::Arc<str> = ids.school.clone().into();
    app.update(|s, window, cx| s.new_folder(Some(school), window, cx));
    app.type_text("Physics");
    app.press("enter");
    assert!(
        app.rows().contains(&"Physics".to_owned()),
        "its parent opened"
    );
}

fn deleting_moves_on_and_can_be_undone() {
    let (mut app, ids) = open("deleting");
    app.click(&ids.ideas);
    assert_eq!(app.current(), Some(ids.ideas.clone()));
    assert!(app.tree_focused(), "a click keeps the keys in the tree");
    app.press(if cfg!(target_os = "macos") {
        "cmd-backspace"
    } else {
        "delete"
    });
    assert_eq!(app.rows(), ["Archive", "School", "Todo"]);
    assert_eq!(app.cursor(), Some(ids.todo.clone()));
    assert_eq!(app.current(), None);
    assert!(app.tree_focused(), "closing the note doesn't take the keys");
    app.undo();
    assert_eq!(app.rows(), ["Archive", "School", "Ideas", "Todo"]);
    assert_eq!(app.current(), Some(ids.ideas.clone()));

    app.ui.focus("sidebar-tree");
    for _ in 0..5 {
        app.press("down");
    }
    app.press("delete");
    assert_eq!(
        app.cursor(),
        Some(ids.ideas.clone()),
        "the last row steps back"
    );
}

fn the_canvas_gets_no_input_meant_for_the_sidebar() {
    let (mut app, ids) = open("input");
    app.click(&ids.ideas);
    let before = app.strokes();
    app.drag(
        point(px(40.), px(400.)),
        point(px(200.), px(560.)),
        Modifiers::default(),
    );
    assert_eq!(app.strokes(), before);
    app.drag(
        point(px(600.), px(400.)),
        point(px(760.), px(560.)),
        Modifiers::default(),
    );
    assert_eq!(app.strokes(), before + 1, "the pen does draw beside it");

    // Its controls stay where they can be reached.
    let hidden: Vec<_> = app
        .ui
        .tree()
        .into_iter()
        .filter(|n| {
            let id = n.id.as_deref().unwrap_or_default();
            !id.starts_with("sidebar") && !id.starts_with("tab-bar")
        })
        .filter(|n| n.role == ui::testing::Role::Button)
        .filter_map(|n| Some((n.id, n.bounds?)))
        .filter(|(_, b)| b.origin.x < px(288.))
        .collect();
    assert!(hidden.is_empty(), "under the sidebar: {hidden:?}");

    // Delete on the canvas is not a library delete.
    app.press("delete");
    app.press("cmd-backspace");
    assert!(app.rows().contains(&"Ideas".to_owned()));

    // Collapsing hands the strip back, and the note keeps its place.
    app.ui.click("tab-bar-sidebar");
    app.settle();
    assert!(app.ui.find("sidebar-tree").is_none());
    app.drag(
        point(px(120.), px(400.)),
        point(px(260.), px(560.)),
        Modifiers::default(),
    );
    assert_eq!(app.strokes(), before + 2);
}

fn width_resizes_by_pointer_and_keys_and_is_kept() {
    let data = home("width");
    fill(&data);
    let mut app = start(&data, 1100., 720.);
    let width = |app: &mut Desk| app.update(|s, _, _| s.width());
    assert_eq!(width(&mut app), 288.);
    let at = app.center("sidebar-resize");
    app.drag(at, at + point(px(62.), px(0.)), Modifiers::default());
    assert_eq!(width(&mut app), 350.);
    app.ui.focus("sidebar-resize");
    app.press("right");
    assert_eq!(width(&mut app), 366.);
    for _ in 0..20 {
        app.press("right");
    }
    assert_eq!(width(&mut app), 480.);
    app.ui.set_value("sidebar-resize", 100.);
    assert_eq!(width(&mut app), 220.);
    app.press("right");
    let stored = app
        .ui
        .cx
        .update(|cx| cx.global::<Prefs>().get::<f32>(SIDEBAR_WIDTH));
    assert_eq!(stored, Some(236.));
    drop(app);
    let mut app = start(&data, 1100., 720.);
    assert_eq!(width(&mut app), 236.);
    drop(app);
    // Phase 5 gives narrow windows a drawer.
    let mut narrow = start(&data, 700., 600.);
    assert!(narrow.ui.find("sidebar-tree").is_none());
    assert!(narrow.ui.find("tab-bar-sidebar").is_none());
}

fn goldens(dark: bool) {
    let (mut app, ids) = open(if dark { "dark" } else { "light" });
    if dark {
        app.ui
            .cx
            .update_window(app.ui.window, |_, window, cx| {
                ui::Theme::set_color_mode(ui::theme::ColorMode::Dark, window, cx)
            })
            .unwrap();
    }
    app.click(&ids.school);
    app.click(&ids.biology);
    app.click(&ids.cells);
    app.click_with(&ids.maths, secondary());
    app.click_with(&ids.cells, secondary());
    app.click_with(&ids.cells, secondary());
    app.dispatch(vec![PlatformInput::MouseMove(MouseMoveEvent {
        position: point(px(700.), px(300.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    })]);
    app.settle();
    let name = if dark {
        "sidebar_dark"
    } else {
        "sidebar_light"
    };
    app.ui.golden(
        env!("CARGO_MANIFEST_DIR"),
        name,
        Bounds::new(point(px(0.), px(0.)), size(px(340.), px(720.))),
    );

    let at = app.center("sidebar-search");
    app.drag(at, at, Modifiers::default());
    app.type_text("re");
    app.pass(SEARCH_DEBOUNCE);
    app.ui.golden(
        env!("CARGO_MANIFEST_DIR"),
        &format!("{name}_search"),
        Bounds::new(point(px(0.), px(0.)), size(px(340.), px(360.))),
    );
}

fn it_looks_right_light() {
    goldens(false);
}

fn it_looks_right_dark() {
    goldens(true);
}

/// 10,000 nodes: 100 folders, the first holding 1,000 notes and the rest 90 or 91 each. Run with `MYELIN_MEASURE=1`.
fn measure() {
    let data = home("measure");
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    let mut folders = Vec::new();
    let mut put = |id: String, name: String, kind, parent: Option<String>| {
        let mut node = Node::new(&id, &name, kind, 1);
        node.parent_id = parent;
        if kind == NodeKind::File {
            node.file_type = Some("mcanvas".into());
        }
        repo.put_node(&node).unwrap();
    };
    for f in 0..100 {
        put(
            format!("f{f:03}"),
            format!("Folder {f:03}"),
            NodeKind::Folder,
            None,
        );
        folders.push(format!("f{f:03}"));
    }
    for n in 0..9900 {
        let folder = if n < 1000 { 0 } else { 1 + (n - 1000) % 99 };
        put(
            format!("n{n:05}"),
            format!("Lecture notes {n:05}"),
            NodeKind::File,
            Some(folders[folder].clone()),
        );
    }
    drop(repo);
    let mut app = start(&data, 1100., 720.);
    let expanded: HashSet<std::sync::Arc<str>> =
        folders.iter().map(|f| f.as_str().into()).collect();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let worst = |times: &mut Vec<f64>| {
        times.sort_by(f64::total_cmp);
        (times[times.len() / 2], times[times.len() - 1])
    };

    let store = app.store.clone();
    let mut rebuild: Vec<f64> = (0..15)
        .map(|_| {
            app.ui.cx.update(|cx| {
                let library = store.read(cx).library().unwrap();
                let mut tree = Tree::default();
                let collapsed = HashSet::new();
                let filter = client::sidebar::Filter {
                    query: "",
                    tags: &[],
                    collapsed: &collapsed,
                };
                let started = Instant::now();
                tree.rebuild(library, SortMode::NameAsc, &expanded, filter);
                assert_eq!(tree.rows().len(), 10_000);
                ms(started.elapsed())
            })
        })
        .collect();

    app.ui.cx.update(|cx| {
        cx.global_mut::<client::sidebar::ExpandedFolders>().0 = expanded.clone();
    });
    app.update(|s, _, cx| s.rebuild(cx));
    let at = point(px(140.), px(400.));
    let mut scroll: Vec<f64> = (0..60)
        .map(|_| {
            let started = Instant::now();
            app.dispatch(vec![PlatformInput::ScrollWheel(ScrollWheelEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.), px(-900.))),
                ..Default::default()
            })]);
            ms(started.elapsed())
        })
        .collect();

    let top = app.update(|s, _, _| s.scroll_handle().0.borrow().base_handle.offset().y);
    assert!(top < px(-40_000.), "it scrolled: {top:?}");

    let mut search = Vec::new();
    let field = app.center("sidebar-search");
    app.drag(field, field, Modifiers::default());
    app.type_text("notes 0");
    app.pass(SEARCH_DEBOUNCE);
    for digit in ["0", "1", "2", "3", "4", "5", "6", "7", "8"] {
        app.ui.press(digit);
        app.ui.cx.advance_clock(SEARCH_DEBOUNCE);
        let started = Instant::now();
        app.ui.frame();
        search.push(ms(started.elapsed()));
        let found = app.rows().len();
        assert!(found > 0 && found < 5_000, "the search ran: {found} rows");
        app.press("backspace");
        app.pass(SEARCH_DEBOUNCE);
    }
    app.ui.click("sidebar-search-clear");
    app.settle();

    let mut sync_change = Vec::new();
    for i in 0..9 {
        app.ui.cx.update(|cx| {
            let sync = sync::global(cx);
            let repo = sync.read(cx).repository().unwrap().clone();
            let write = sync.read(cx).write(cx, repo, move |r| {
                let id = "n05000".to_owned();
                r.rename(&id, &format!("Renamed {i}"), 5 + i)?;
                Ok(((), client::writer::Touched::from(vec![id])))
            });
            drop(write);
        });
        let started = Instant::now();
        app.ui.frame();
        sync_change.push(ms(started.elapsed()));
        app.settle();
    }
    assert!(app.rows().contains(&"Renamed 8".to_owned()));

    let big: std::sync::Arc<str> = "f000".into();
    let mut expand = Vec::new();
    for _ in 0..18 {
        let sidebar = app.sidebar.clone();
        let opening = app.ui.cx.update(|cx| {
            !cx.global::<client::sidebar::ExpandedFolders>()
                .0
                .contains(&big)
        });
        let started = Instant::now();
        app.ui
            .cx
            .update(|cx| sidebar.update(cx, |s, cx| s.toggle_folder(&big, cx)));
        app.ui.frame();
        if opening {
            expand.push(ms(started.elapsed()));
        }
    }

    for (what, times, limit) in [
        ("rows rebuild", &mut rebuild, 8.3),
        ("frame while scrolling", &mut scroll, 8.3),
        ("search keystroke after the debounce", &mut search, 16.0),
        (
            "one node changed by sync, write included",
            &mut sync_change,
            16.0,
        ),
        ("expanding 1,000", &mut expand, 8.3),
    ] {
        let (median, max) = worst(times);
        println!("{what}: median {median:.2} ms, worst {max:.2} ms (limit {limit})");
        assert!(median < limit, "{what} is over its limit");
    }
}

fn main() {
    if std::env::var_os("MYELIN_MEASURE").is_some() {
        return run(&[("measure", measure)]);
    }
    run(&[
        (
            "matches_are_found_ignoring_case_and_merged",
            matches_are_found_ignoring_case_and_merged,
        ),
        ("selection_follows_tauri", selection_follows_tauri),
        (
            "state_survives_removal_slot_reuse_and_reopening",
            state_survives_removal_slot_reuse_and_reopening,
        ),
        (
            "keys_move_expand_and_stop_at_the_edges",
            keys_move_expand_and_stop_at_the_edges,
        ),
        (
            "search_waits_and_clearing_restores_what_was_open",
            search_waits_and_clearing_restores_what_was_open,
        ),
        (
            "renaming_commits_cancels_or_leaves_the_name",
            renaming_commits_cancels_or_leaves_the_name,
        ),
        (
            "a_new_note_is_named_but_not_opened",
            a_new_note_is_named_but_not_opened,
        ),
        (
            "deleting_moves_on_and_can_be_undone",
            deleting_moves_on_and_can_be_undone,
        ),
        (
            "the_canvas_gets_no_input_meant_for_the_sidebar",
            the_canvas_gets_no_input_meant_for_the_sidebar,
        ),
        (
            "width_resizes_by_pointer_and_keys_and_is_kept",
            width_resizes_by_pointer_and_keys_and_is_kept,
        ),
        (
            "setup_required_leads_to_the_repository_settings",
            setup_required_leads_to_the_repository_settings,
        ),
        ("it_looks_right_light", it_looks_right_light),
        ("it_looks_right_dark", it_looks_right_dark),
    ]);
}
