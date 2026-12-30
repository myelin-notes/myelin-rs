//! The library sidebar, in a headless window over a temp home.
#![cfg(not(target_family = "wasm"))]

use std::{
    collections::HashSet,
    path::PathBuf,
    time::{Duration, Instant},
};

use client::{
    prefs::Prefs,
    shell::LibraryShell,
    sidebar::{
        HOVER_OPEN, SEARCH_DEBOUNCE, SIDEBAR_WIDTH, Sidebar, TAGS_HEIGHT,
        TEMPLATES_PLACEHOLDER, Tree, match_ranges,
    },
    store::{LibraryStore, Naming, Source, UNDO_WINDOW},
    sync,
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

#[path = "sidebar/flags.rs"]
mod flags;
#[path = "sidebar/narrow.rs"]
mod narrow;
#[path = "sidebar/panes.rs"]
mod panes;
#[path = "sidebar/tabs.rs"]
mod tabs;
#[path = "sidebar/templates.rs"]
mod templates;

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
    // Distinct times, so the home page behind the goldens keeps one order.
    let mut at = 1;
    let mut note = |name: &str, parent: Option<&str>| {
        at += 1;
        repo.create_document(name, parent, &Document::new(), at)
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
    shell: Entity<LibraryShell>,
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
    start_as(data, width, height, config, None)
}

fn start_as(
    data: &std::path::Path,
    width: f32,
    height: f32,
    config: RepositoryConfig,
    layout: Option<ui::FormFactor>,
) -> Desk {
    let prefs = data.join("prefs.json");
    let mut parts = None;
    let ui = Harness::open(
        width,
        height,
        |cx| {
            // The narrow layouts' goldens are read by eye; the column's predate the fonts.
            if width < 768. || layout.is_some() {
                cx.text_system().add_fonts(ui::fonts()).unwrap();
            }
            if let Some(layout) = layout {
                cx.set_global(ui::ForceLayout(layout));
            }
            editor::bind_text_input_keys(cx);
            client::shell::bind_keys(cx);
            cx.set_global(Prefs::open(prefs));
            cx.set_reduce_motion(true);
            let sync = sync::init(config, cx);
            client::flags::follow(&sync, cx);
        },
        |window, cx| {
            let editor = cx.new(|cx| Editor::new(window, cx));
            let workspace = workspace::init(&editor, window, cx);
            let shell = cx.new(|cx| LibraryShell::new(workspace.clone(), window, cx));
            let sidebar = shell.read(cx).sidebar().clone();
            let store = workspace.read(cx).library_store().clone();
            parts = Some((shell.clone(), sidebar, workspace, store, editor));
            shell
        },
    );
    let (shell, sidebar, workspace, store, editor) = parts.unwrap();
    let mut desk = Desk {
        shell,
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

    fn right_click_at(&mut self, at: Point<Pixels>) {
        let button = MouseButton::Right;
        self.dispatch(vec![
            PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                button,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
        ]);
        self.settle();
    }

    fn right_click(&mut self, id: &str) {
        let at = self.center(&row(id));
        self.right_click_at(at);
    }

    /// Clicks a control that isn't a row.
    fn choose(&mut self, id: &str) {
        let at = self.center(id);
        self.drag(at, at, Modifiers::default());
    }

    /// Presses at `from` and moves to `to` without letting go.
    fn hold(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        let button = MouseButton::Left;
        self.dispatch(vec![PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: from,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        })]);
        for step in 1..=4 {
            let t = step as f32 / 4.0;
            self.move_held(from + point((to.x - from.x) * t, (to.y - from.y) * t));
        }
    }

    fn move_held(&mut self, to: Point<Pixels>) {
        self.dispatch(vec![PlatformInput::MouseMove(MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        })]);
        self.settle();
    }

    fn release(&mut self, at: Point<Pixels>) {
        self.dispatch(vec![PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        })]);
        self.settle();
    }

    fn drag_row(&mut self, id: &str, onto: &str) {
        let (from, to) = (self.center(&row(id)), self.center(&row(onto)));
        self.hold(from, to);
        self.release(to);
    }

    /// Where a release would put the rows being dragged; `Some(None)` is the root.
    fn target(&mut self) -> Option<Option<String>> {
        self.update(|s, _, _| s.drop_target().map(|t| t.map(str::to_owned)))
    }

    fn parent_of(&mut self, id: &str) -> Option<String> {
        let store = self.store.clone();
        self.ui.cx.update(|cx| {
            let library = store.read(cx).library().unwrap();
            let parent = library.get(library.slot(id).unwrap()).unwrap().parent?;
            Some(library.get(parent).unwrap().id.to_owned())
        })
    }

    fn tags_of(&mut self, id: &str) -> Vec<String> {
        let store = self.store.clone();
        self.ui.cx.update(|cx| {
            let library = store.read(cx).library().unwrap();
            library
                .tags(library.slot(id).unwrap())
                .map(str::to_owned)
                .collect()
        })
    }

    fn has(&mut self, id: &str) -> bool {
        self.ui.find(id).is_some()
    }

    fn focused(&mut self) -> String {
        self.ui.focused().unwrap_or_default()
    }

    fn destinations(&mut self) -> Vec<String> {
        self.update(|s, _, cx| {
            let found = s.move_destinations(cx).into_iter();
            found
                .map(|d| d.unwrap_or_else(|| "root".to_owned()))
                .collect()
        })
    }

    fn color_of(&mut self, id: &str) -> Option<String> {
        let store = self.store.clone();
        self.ui.cx.update(|cx| {
            let library = store.read(cx).library().unwrap();
            let item = library.get(library.slot(id).unwrap()).unwrap();
            item.color.map(str::to_owned)
        })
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
        self.update(|s, _, _| {
            let rows = s.tree().rows().iter();
            rows.filter(|r| r.id.as_ref() != TEMPLATES_PLACEHOLDER)
                .map(|r| r.name.to_string())
                .collect()
        })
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
            .update(cx, |s, cx| {
                s.create_note("Aaa", None, Source::Blank, Naming::Final, cx)
            })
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
    assert_eq!(app.cursor().as_deref(), Some(TEMPLATES_PLACEHOLDER));
    app.press("down");
    let archive = app.cursor().unwrap();
    app.press("up");
    app.press("up");
    assert_eq!(
        app.cursor().as_deref(),
        Some(TEMPLATES_PLACEHOLDER),
        "stops at the top"
    );
    app.press("down");
    assert_eq!(app.cursor().as_ref(), Some(&archive));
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

fn the_selection_shows_only_while_the_tree_is_in_use() {
    let (mut app, ids) = open("selection-shows");
    let shows = |app: &mut Desk| app.update(|s, window, cx| s.shows_selection(window, cx));
    app.click(&ids.ideas);
    app.click(&ids.school);
    assert!(shows(&mut app));
    app.drag(
        point(px(600.), px(400.)),
        point(px(760.), px(560.)),
        Modifiers::default(),
    );
    assert!(!shows(&mut app), "the canvas was clicked");
    assert_eq!(app.selection(), std::slice::from_ref(&ids.school));

    app.right_click(&ids.school);
    assert!(shows(&mut app), "the menu acts on it");
    app.choose("sidebar-menu-move");
    assert!(shows(&mut app), "so does the dialog");
    app.press("escape");
    app.press("f2");
    assert!(shows(&mut app), "and the rename");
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
            !id.starts_with("sidebar") && !id.starts_with("tab-")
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

/// The harness forces accessibility on, which turns off the reuse of the sidebar's last drawing that everyone else gets.
fn typing_shows_at_once_when_the_sidebar_is_reused() {
    let (mut app, ids) = open("typing-shows");
    let check = |app: &mut Desk, field: &str| {
        let force = |app: &mut Desk, on: bool| {
            app.ui
                .cx
                .update_window(app.ui.window, |_, w, _| w.set_a11y_forced(on))
                .unwrap();
            app.ui.frame();
        };
        force(app, false);
        app.ui.frame();
        let shot = |app: &mut Desk| app.ui.cx.capture_screenshot(app.ui.window).unwrap();
        let before = shot(app);
        // No time passes, so nothing but the key can have drawn it.
        app.ui.press("w");
        let after = shot(app);
        assert!(before != after, "{field}: the key shows nothing");
        app.ui
            .cx
            .update_window(app.ui.window, |_, w, _| w.refresh())
            .unwrap();
        app.ui.frame();
        assert!(after == shot(app), "{field}: only part of the key shows");
        force(app, true);
    };

    app.choose("sidebar-search");
    check(&mut app, "search");
    app.press("escape");

    let todo = ids.todo.clone();
    app.update(|s, window, cx| s.start_rename(&todo, window, cx));
    app.settle();
    check(&mut app, "rename");
    app.press("escape");

    app.choose("sidebar-tags-add");
    check(&mut app, "new tag");
    app.press("escape");

    let id: std::sync::Arc<str> = ids.ideas.as_str().into();
    app.update(|s, window, cx| s.open_move(vec![id], window, cx));
    app.settle();
    check(&mut app, "move dialog");
    app.press("escape");
    app.pass(Duration::from_secs(1));

    app.right_click(&ids.ideas);
    app.choose("sidebar-menu-tags");
    app.choose("tag-dialog-create");
    check(&mut app, "tag dialog");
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
    // Narrow windows have the drawer, closed until asked for.
    let mut narrow = start(&data, 700., 600.);
    assert!(narrow.ui.find("sidebar-tree").is_none());
    assert!(narrow.ui.find("tab-bar-sidebar").is_some());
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

/// Tags: `uni` and `uni/math` on notes, `home` on one, and `spare` only registered.
fn tagged(data: &std::path::Path) -> Ids {
    let ids = fill(data);
    let mut repo = Repository::open(FsStorage(root(data))).unwrap();
    for (id, tags) in [
        (&ids.cells, &["uni", "home"][..]),
        (&ids.dna, &["uni/math"][..]),
        (&ids.ideas, &["home"][..]),
    ] {
        let tags = tags.iter().map(|t| t.to_string()).collect();
        repo.set_tags(id, tags, 3).unwrap();
    }
    repo.add_registry_tags(&["uni/math", "home", "spare"])
        .unwrap();
    ids
}

fn a_right_click_acts_on_the_selection_only_from_inside_it() {
    let (mut app, ids) = open("right-click");
    app.click(&ids.school);
    app.click(&ids.maths);
    app.click_with(&ids.ideas, secondary());
    let selection = app.selection();

    app.right_click(&ids.todo);
    for entry in ["rename", "move", "tags", "save-template", "remove"] {
        assert!(app.has(&format!("sidebar-menu-{entry}")), "{entry}");
    }
    assert!(!app.has("sidebar-menu-color"));
    assert!(!app.has("sidebar-menu-new"));
    assert_eq!(app.selection(), selection, "a right-click selects nothing");
    app.choose("sidebar-menu-remove");
    assert!(!app.rows().contains(&"Todo".to_owned()));
    assert!(
        app.rows().contains(&"Ideas".to_owned()),
        "outside the selection"
    );

    app.right_click(&ids.ideas);
    app.choose("sidebar-menu-remove");
    let rows = app.rows();
    assert!(!rows.contains(&"Ideas".to_owned()));
    assert!(!rows.contains(&"Maths revision".to_owned()), "both went");

    app.right_click(&ids.school);
    for entry in ["new", "rename", "move", "tags", "color", "remove"] {
        assert!(app.has(&format!("sidebar-menu-{entry}")), "{entry}");
    }
    app.press("escape");
    app.right_click(TEMPLATES_PLACEHOLDER);
    assert!(app.has("sidebar-menu-new-template"));
    assert!(!app.has("sidebar-menu-remove"));
    app.press("escape");
    let empty = app.ui.get("sidebar-tree").bounds.unwrap();
    app.right_click_at(point(px(100.), empty.bottom() - px(20.)));
    assert!(app.has("sidebar-new-note") && app.has("sidebar-new-folder"));
    assert!(!app.has("sidebar-new-from-template"), "there are none yet");
}

fn menus_work_from_the_keyboard_and_give_focus_back() {
    let (mut app, ids) = open("menu-keys");
    app.ui.focus("sidebar-tree");
    for _ in 0..3 {
        app.press("down");
    }
    assert_eq!(app.cursor().as_ref(), Some(&ids.school));
    app.press("shift-f10");
    assert_eq!(app.focused(), "sidebar-menu-new");
    app.press("right");
    assert_eq!(app.focused(), "sidebar-new-note");
    app.press("down");
    assert_eq!(app.focused(), "sidebar-new-folder");
    app.press("left");
    assert_eq!(app.focused(), "sidebar-menu-new");
    assert!(!app.has("sidebar-new-note"));
    app.press("escape");
    assert!(!app.has("sidebar-menu-new"));
    assert!(app.tree_focused());
    assert_eq!(app.cursor().as_ref(), Some(&ids.school));

    app.press("shift-f10");
    for _ in 0..4 {
        app.press("down");
    }
    assert_eq!(app.focused(), "sidebar-menu-color");
    app.press("enter");
    assert_eq!(app.focused(), "sidebar-color-fbbf24");
    app.press("right");
    app.press("enter");
    assert_eq!(app.color_of(&ids.school).as_deref(), Some("#ef4444"));
    assert!(app.tree_focused());

    // The first swatch is the default, stored as no colour.
    app.right_click(&ids.school);
    app.choose("sidebar-menu-color");
    app.choose("sidebar-color-fbbf24");
    assert_eq!(app.color_of(&ids.school), None);

    app.press("shift-f10");
    app.press("down");
    app.press("enter");
    assert_eq!(
        app.update(|s, _, _| s.renaming().map(str::to_owned)),
        Some(ids.school)
    );
}

fn new_items_are_made_inside_the_folder_and_from_templates() {
    let data = home("create-in");
    let ids = tagged(&data);
    let mut app = start(&data, 1100., 720.);
    app.click(&ids.school);
    app.right_click(&ids.biology);
    app.choose("sidebar-menu-new");
    app.choose("sidebar-new-folder");
    let folder = app
        .update(|s, _, _| s.renaming().map(str::to_owned))
        .unwrap();
    assert_eq!(app.parent_of(&folder), Some(ids.biology.clone()));
    assert_eq!(app.name_of(&folder).as_deref(), Some("Unnamed Folder"));
    app.press("escape");

    app.right_click(&ids.cells);
    app.choose("sidebar-menu-save-template");
    let templates = app.update(|s, _, _| s.tree().rows()[0].id.to_string());
    assert_ne!(templates, TEMPLATES_PLACEHOLDER);
    app.click(&templates);
    let template = app.update(|s, _, _| s.tree().rows()[1].id.to_string());
    assert_ne!(template, ids.cells);
    assert_eq!(app.name_of(&template).as_deref(), Some("Cell structure"));
    app.right_click(&template);
    assert!(!app.has("sidebar-menu-save-template"), "it already is one");
    app.press("escape");
    app.update(|s, _, cx| s.toggle_folder(&templates.as_str().into(), cx));
    let store = app.store.clone();
    let tags = vec!["uni".to_owned(), "home".to_owned()];
    app.ui
        .cx
        .update(|cx| store.update(cx, |s, cx| s.set_tags(&template, tags, cx)));
    app.settle();

    app.right_click(&ids.school);
    app.choose("sidebar-menu-new");
    app.choose("sidebar-new-from-template");
    app.choose(&format!("sidebar-new-template-{template}"));
    let note = app
        .update(|s, _, _| s.renaming().map(str::to_owned))
        .unwrap();
    assert!(note != template && note != ids.cells);
    assert_eq!(app.parent_of(&note), Some(ids.school.clone()));
    assert_eq!(app.tags_of(&note), ["uni", "home"]);
    let store = app.store.clone();
    app.ui.cx.update(|cx| {
        let repository = store.read(cx).repository().unwrap().lock().unwrap();
        let content = |id: &str| repository.load_document(id).unwrap().encode();
        assert_eq!(content(&note), content(&template));
    });
}

fn a_drag_is_only_offered_places_it_can_go() {
    let (mut app, ids) = open("targets");
    app.click(&ids.school);
    app.click(&ids.biology);
    let school = app.center(&row(&ids.school));
    let below = point(
        school.x,
        app.ui.get("sidebar-tree").bounds.unwrap().bottom() - px(40.),
    );

    {
        let p1 = app.center(&row(&ids.school)) + point(px(20.), px(0.));
        app.hold(school, p1);
    }
    assert_eq!(app.target(), None, "into itself");
    {
        let p0 = app.center(&row(&ids.biology));
        app.move_held(p0);
    }
    assert_eq!(app.target(), None, "into a descendant");
    {
        let p0 = app.center(&row(&ids.cells));
        app.move_held(p0);
    }
    assert_eq!(app.target(), None, "a descendant's file is that descendant");
    app.move_held(below);
    assert_eq!(app.target(), None, "already at the root");
    {
        let p0 = app.center(&row(TEMPLATES_PLACEHOLDER));
        app.move_held(p0);
    }
    assert_eq!(app.target(), None, "the placeholder is part of the root");
    app.release(below);

    let cells = app.center(&row(&ids.cells));
    {
        let p1 = app.center(&row(&ids.dna));
        app.hold(cells, p1);
    }
    assert_eq!(app.target(), None, "its own folder");
    {
        let p0 = app.center(&row(&ids.ideas));
        app.move_held(p0);
    }
    assert_eq!(app.target(), Some(None), "a root file stands for the root");
    app.move_held(point(px(700.), px(300.)));
    assert_eq!(app.target(), None, "off the tree");
    app.release(point(px(700.), px(300.)));
    assert_eq!(app.parent_of(&ids.cells), Some(ids.biology.clone()));

    app.drag_row(&ids.cells, &ids.maths);
    assert_eq!(
        app.parent_of(&ids.cells),
        Some(ids.school.clone()),
        "a file's folder"
    );
    app.drag_row(&ids.cells, &ids.todo);
    assert_eq!(app.parent_of(&ids.cells), None);
    app.drag_row(&ids.cells, &ids.biology);
    assert_eq!(app.parent_of(&ids.cells), Some(ids.biology.clone()));

    app.right_click(TEMPLATES_PLACEHOLDER);
    app.choose("sidebar-menu-new-template");
    app.press("escape");
    let templates = app.update(|s, _, _| s.tree().rows()[0].id.to_string());
    let from = app.center(&row(&templates));
    {
        let p1 = app.center(&row(&ids.school));
        app.hold(from, p1);
    }
    assert_eq!(app.target(), None, "the templates folder stays put");
    app.release(from);
    app.drag_row(&ids.todo, &templates);
    assert_eq!(app.parent_of(&ids.todo), Some(templates));
}

fn a_dragged_selection_moves_together_without_flattening() {
    let (mut app, ids) = open("multi-drag");
    app.click(&ids.school);
    app.click(&ids.biology);
    app.click(&ids.biology);
    app.click(&ids.biology);
    app.click(&ids.ideas);
    app.click_with(&ids.biology, secondary());
    app.click_with(&ids.cells, secondary());
    let archive = app.update(|s, _, _| s.tree().rows()[1].id.to_string());
    app.drag_row(&ids.cells, &archive);
    assert_eq!(app.parent_of(&ids.biology), Some(archive.clone()));
    assert_eq!(app.parent_of(&ids.ideas), Some(archive.clone()));
    assert_eq!(
        app.parent_of(&ids.cells),
        Some(ids.biology.clone()),
        "still nested"
    );

    let data = platform_adapter::app_data_dir().unwrap();
    let store = app.store.clone();
    app.ui.cx.update(|cx| {
        let repository = store.read(cx).repository().unwrap().lock().unwrap();
        let ideas = repository.get(&ids.ideas).unwrap();
        assert_eq!(ideas.parent_id.as_ref(), Some(&archive), "stored");
    });
    assert!(data.exists());
}

fn a_small_move_is_a_click_and_escape_cancels_a_drag() {
    let (mut app, ids) = open("cancel");
    let at = app.center(&row(&ids.school));
    app.hold(at, at + point(px(1.), px(1.)));
    assert_eq!(app.target(), None);
    app.release(at + point(px(1.), px(1.)));
    assert!(app.rows().contains(&"Biology".to_owned()), "it was a click");

    let ideas = app.center(&row(&ids.ideas));
    let over = app.center(&row(&ids.school));
    app.hold(ideas, over);
    assert_eq!(app.target(), Some(Some(ids.school.clone())));
    app.press("escape");
    assert_eq!(app.target(), None);
    app.release(over);
    assert_eq!(app.parent_of(&ids.ideas), None);
    assert_eq!(app.current(), None, "and no click either");
}

fn a_drag_opens_folders_and_scrolls_at_the_edges() {
    let data = home("edges");
    let ids = fill(&data);
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    for i in 0..40 {
        repo.create_document(&format!("Note {i:02}"), None, &Document::new(), 1)
            .unwrap();
    }
    drop(repo);
    let mut app = start(&data, 1100., 720.);
    let from = app.center(&row(&ids.school)) + point(px(0.), px(56.));
    {
        let p1 = app.center(&row(&ids.school));
        app.hold(from, p1);
    }
    app.ui
        .cx
        .advance_clock(HOVER_OPEN - Duration::from_millis(20));
    app.settle();
    assert!(!app.rows().contains(&"Biology".to_owned()));
    app.pass(Duration::from_millis(40));
    assert!(app.rows().contains(&"Biology".to_owned()));

    let tree = app.ui.get("sidebar-tree").bounds.unwrap();
    let offset = |app: &mut Desk| {
        app.update(|s, _, _| s.scroll_handle().0.borrow().base_handle.offset().y)
    };
    app.move_held(point(px(120.), tree.bottom() - px(12.)));
    for _ in 0..20 {
        app.pass(Duration::from_millis(16));
    }
    let down = offset(&mut app);
    assert!(down < px(-40.), "scrolled: {down:?}");
    app.move_held(point(px(120.), tree.center().y));
    let held = offset(&mut app);
    for _ in 0..5 {
        app.pass(Duration::from_millis(16));
    }
    assert_eq!(offset(&mut app), held, "stops away from the edge");
    app.move_held(point(px(120.), tree.top() + px(6.)));
    for _ in 0..80 {
        app.pass(Duration::from_millis(16));
    }
    assert_eq!(offset(&mut app), px(0.));
    app.press("escape");
}

fn the_move_dialog_offers_only_places_the_nodes_can_go() {
    let (mut app, ids) = open("move-dialog");
    app.click(&ids.school);
    let archive = app.update(|s, _, _| s.tree().rows()[1].id.to_string());
    app.right_click(&ids.school);
    app.choose("sidebar-menu-move");
    assert_eq!(
        app.destinations(),
        std::slice::from_ref(&archive),
        "not itself, inside it, or here"
    );
    app.press("escape");
    app.settle();
    assert!(app.destinations().is_empty());
    assert!(app.tree_focused());

    app.right_click(&ids.maths);
    app.choose("sidebar-menu-move");
    assert_eq!(
        app.destinations(),
        ["root".to_owned(), archive.clone(), ids.biology.clone()]
    );
    app.type_text("bio");
    app.settle();
    assert_eq!(app.destinations(), std::slice::from_ref(&ids.biology));
    app.press("enter");
    assert_eq!(app.parent_of(&ids.maths), Some(ids.biology.clone()));
    assert!(app.destinations().is_empty());
    assert!(app.tree_focused());

    app.right_click(&ids.ideas);
    app.choose("sidebar-menu-move");
    app.press("down");
    app.press("up");
    app.press("down");
    app.choose("sidebar-dialog-confirm");
    assert_eq!(app.parent_of(&ids.ideas), Some(ids.school.clone()));
}

#[cfg(unix)]
fn a_move_that_fails_leaves_the_tree_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let data = home("fail");
    let ids = fill(&data);
    let mut app = start(&data, 1100., 720.);
    app.click(&ids.school);
    let before = app.rows();
    let mut locked = Vec::new();
    let mut walk = vec![root(&data)];
    while let Some(dir) = walk.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk.push(path);
            }
        }
        locked.push(dir);
    }
    let set = |mode: u32| {
        for dir in &locked {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    set(0o500);
    app.drag_row(&ids.ideas, &ids.school);
    app.settle();
    set(0o700);
    assert_eq!(app.parent_of(&ids.ideas), None);
    assert_eq!(app.rows(), before);
}

fn the_tag_filter_combines_with_search_and_matches_children() {
    let data = home("tag-filter");
    let ids = tagged(&data);
    let mut app = start(&data, 1100., 720.);
    app.choose("sidebar-tags-toggle");
    app.choose("sidebar-tag-uni");
    assert_eq!(
        app.rows(),
        ["School", "Biology", "Cell structure", "DNA replication"],
        "a parent tag matches its children"
    );
    app.click(&ids.biology);
    assert_eq!(app.rows(), ["School", "Biology"], "results fold");
    app.choose("sidebar-tag-home");
    assert_eq!(
        app.rows(),
        [
            "School",
            "Biology",
            "Cell structure",
            "DNA replication",
            "Ideas"
        ],
        "any of the tags, and folds start over"
    );
    let search = app.center("sidebar-search");
    app.drag(search, search, Modifiers::default());
    app.type_text("dna");
    app.pass(SEARCH_DEBOUNCE);
    assert_eq!(app.rows(), ["School", "Biology", "DNA replication"]);
    app.ui.click("sidebar-search-clear");
    app.settle();
    app.choose("sidebar-tags-clear");
    assert_eq!(app.rows(), ["Archive", "School", "Ideas", "Todo"]);

    // Collapsing a parent hides its children in the panel.
    app.choose("sidebar-tag-toggle-uni");
    assert!(!app.has("sidebar-tag-uni/math"));
    app.choose("sidebar-tag-toggle-uni");
    assert!(app.has("sidebar-tag-uni/math"));
}

fn deleting_a_tag_takes_its_children_and_asks_first_when_used() {
    let data = home("tag-delete");
    let ids = tagged(&data);
    let mut app = start(&data, 1100., 720.);
    let registry = |app: &mut Desk| {
        let store = app.store.clone();
        let mut tags = app
            .ui
            .cx
            .update(|cx| store.read(cx).tag_registry().to_vec());
        tags.sort();
        tags
    };
    app.choose("sidebar-tags-toggle");
    app.choose("sidebar-tag-delete-spare");
    assert!(!app.has("sidebar-dialog-confirm"), "nothing used it");
    assert_eq!(registry(&mut app), ["home", "uni", "uni/math"]);

    app.choose("sidebar-tag-uni/math");
    app.choose("sidebar-tag-delete-uni");
    app.choose("sidebar-dialog-cancel");
    assert_eq!(app.tags_of(&ids.dna), ["uni/math"]);
    app.choose("sidebar-tag-delete-uni");
    app.choose("sidebar-dialog-confirm");
    assert!(app.tags_of(&ids.dna).is_empty());
    assert_eq!(app.tags_of(&ids.cells), ["home"]);
    assert_eq!(registry(&mut app), ["home"]);
    assert!(
        app.update(|s, _, _| s.active_tags().is_empty()),
        "filter went too"
    );

    app.choose("sidebar-tag-child-home");
    app.type_text("work");
    app.press("enter");
    assert_eq!(registry(&mut app), ["home", "home/work"]);
    app.choose("sidebar-tags-add");
    app.type_text("no");
    app.press("escape");
    assert_eq!(registry(&mut app), ["home", "home/work"]);
}

fn tags_on_an_item_are_edited_from_its_menu() {
    let data = home("tag-dialog");
    let ids = tagged(&data);
    let mut app = start(&data, 1100., 720.);
    app.right_click(&ids.ideas);
    app.choose("sidebar-menu-tags");
    app.choose("tag-dialog-add-spare");
    app.choose("tag-dialog-on-home");
    assert_eq!(app.tags_of(&ids.ideas), ["spare"]);
    app.choose("tag-dialog-create");
    app.type_text("new");
    app.press("enter");
    assert_eq!(app.tags_of(&ids.ideas), ["spare", "new"]);
    app.press("escape");
    assert!(!app.has("tag-dialog-create"));
}

fn the_tags_panel_resizes_and_keeps_its_height() {
    let data = home("tag-height");
    fill(&data);
    let mut app = start(&data, 1100., 720.);
    app.choose("sidebar-tags-toggle");
    let height = |app: &mut Desk| app.update(|s, _, _| s.tags_height());
    assert_eq!(height(&mut app), 180.);
    let at = app.center("sidebar-tags-resize");
    app.drag(at, at - point(px(0.), px(40.)), Modifiers::default());
    assert_eq!(height(&mut app), 220.);
    app.ui.focus("sidebar-tags-resize");
    app.press("up");
    assert_eq!(height(&mut app), 236.);
    app.ui.set_value("sidebar-tags-resize", 1000.);
    assert_eq!(height(&mut app), 400.);
    app.ui.set_value("sidebar-tags-resize", 0.);
    assert_eq!(height(&mut app), 80.);
    app.press("down");
    let stored = app
        .ui
        .cx
        .update(|cx| cx.global::<Prefs>().get::<f32>(TAGS_HEIGHT));
    assert_eq!(stored, Some(80.));
}

fn action_goldens(dark: bool) {
    let data = home(if dark { "act-dark" } else { "act-light" });
    let ids = tagged(&data);
    let mut app = start(&data, 1100., 720.);
    if dark {
        app.ui
            .cx
            .update_window(app.ui.window, |_, window, cx| {
                ui::Theme::set_color_mode(ui::theme::ColorMode::Dark, window, cx)
            })
            .unwrap();
        app.settle();
    }
    let mode = if dark { "dark" } else { "light" };
    let dir = env!("CARGO_MANIFEST_DIR");
    let area = |w: f32, h: f32| Bounds::new(point(px(0.), px(0.)), size(px(w), px(h)));
    app.click(&ids.school);

    let at = app.center(&row(&ids.school));
    app.right_click_at(at);
    app.choose("sidebar-menu-new");
    app.pass(Duration::from_secs(1));
    app.ui
        .golden(dir, &format!("sidebar_{mode}_menu"), area(600., 620.));
    app.press("escape");

    let ideas = app.center(&row(&ids.ideas));
    let biology = app.center(&row(&ids.biology));
    app.hold(ideas, biology + point(px(60.), px(0.)));
    app.ui
        .golden(dir, &format!("sidebar_{mode}_drag"), area(340., 420.));
    app.press("escape");
    app.release(ideas);

    app.right_click(&ids.maths);
    app.choose("sidebar-menu-move");
    app.pass(Duration::from_secs(1));
    // The canvas's frame-rate readout behind the scrim is left out.
    let dialog = Bounds::new(point(px(400.), px(140.)), size(px(300.), px(440.)));
    app.ui.golden(dir, &format!("sidebar_{mode}_move"), dialog);
    app.press("escape");

    app.choose("sidebar-tags-toggle");
    app.choose("sidebar-tag-uni");
    app.dispatch(vec![PlatformInput::MouseMove(MouseMoveEvent {
        position: point(px(700.), px(300.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    })]);
    app.pass(Duration::from_secs(1));
    app.ui
        .golden(dir, &format!("sidebar_{mode}_tags"), area(340., 720.));
}

fn actions_look_right_light() {
    action_goldens(false);
}

fn actions_look_right_dark() {
    action_goldens(true);
}

/// 10,000 nodes and 500 tags: 100 folders, the first holding 1,000 notes and the rest 90 or 91 each. Run with `MYELIN_MEASURE=1`.
fn measure() {
    let data = home("measure");
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    let mut folders = Vec::new();
    let mut put = |id: String, name: String, kind, parent: Option<String>| {
        let mut node = Node::new(&id, &name, kind, 1);
        node.parent_id = parent;
        if kind == NodeKind::File {
            node.file_type = Some("myelin".into());
            let n: usize = node.id[1..].parse().unwrap();
            node.tags = vec![format!("area{}/tag{:03}", n % 20, n % 500)];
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
                assert_eq!(tree.rows().len(), 10_001, "with the templates row");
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

    let big_ids: Vec<String> = (0..1000).map(|n| format!("n{n:05}")).collect();
    app.ui.cx.update(|cx| {
        cx.global_mut::<client::sidebar::ExpandedFolders>().0 = expanded.clone();
    });
    app.update(|s, _, cx| {
        s.rebuild(cx);
        s.scroll_handle()
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(0.)));
    });
    app.settle();

    // Folder 000's notes are the rows under it, so the drag starts on one and wanders.
    let from = app.center(&row("n00000"));
    app.hold(from, from + point(px(0.), px(30.)));
    let mut drag: Vec<f64> = (0..60)
        .map(|i| {
            let to = point(px(120.), px(150. + (i % 20) as f32 * 23.));
            let started = Instant::now();
            app.move_held(to);
            ms(started.elapsed())
        })
        .collect();
    app.press("escape");
    app.release(from);

    app.choose("sidebar-tags-toggle");
    let mut filter = Vec::new();
    for i in 0..18 {
        let tag = format!("area{}/tag{:03}", i % 20 / 2, i % 20 / 2);
        let sidebar = app.sidebar.clone();
        let started = Instant::now();
        app.ui
            .cx
            .update(|cx| sidebar.update(cx, |s, cx| s.toggle_tag(&tag, cx)));
        app.ui.frame();
        filter.push(ms(started.elapsed()));
    }
    assert!(app.update(|s, _, _| s.active_tags().is_empty()));

    let mut open_dialog = Vec::new();
    let mut keystroke = Vec::new();
    for _ in 0..7 {
        let sidebar = app.sidebar.clone();
        let started = Instant::now();
        app.ui
            .cx
            .update_window(app.ui.window, |_, window, cx| {
                let ids = vec!["n00000".into()];
                sidebar.update(cx, |s, cx| s.open_move(ids, window, cx));
            })
            .unwrap();
        app.ui.frame();
        open_dialog.push(ms(started.elapsed()));
        app.settle();
        for key in ["0", "7"] {
            let started = Instant::now();
            app.ui.press(key);
            keystroke.push(ms(started.elapsed()));
        }
        assert!(!app.destinations().is_empty() && app.destinations().len() < 100);
        app.press("escape");
        app.pass(Duration::from_secs(1));
    }

    let repository = app.ui.cx.update(|cx| {
        let sync = sync::global(cx);
        sync.read(cx).repository().unwrap().clone()
    });
    let moved_to = |parent: &str| {
        let repository = repository.lock().unwrap();
        let node = repository.get("n00999").unwrap();
        node.parent_id.as_deref() == Some(parent)
    };
    let mut ui_thread = Vec::new();
    let mut stored = Vec::new();
    for parent in ["f001", "f000", "f001"] {
        let store = app.store.clone();
        let ids = big_ids.clone();
        let started = Instant::now();
        app.ui
            .cx
            .update(|cx| store.update(cx, |s, cx| s.move_nodes(ids, Some(parent), cx)));
        // Shown before it is written: nothing has run the write yet.
        app.ui
            .cx
            .update_window(app.ui.window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        ui_thread.push(ms(started.elapsed()));
        while !moved_to(parent) {
            app.ui.cx.run_until_parked();
            std::thread::yield_now();
        }
        stored.push(ms(started.elapsed()));
        app.settle();
    }

    for (what, times, limit) in [
        ("frame during a drag", &mut drag, 8.3),
        ("tag filter toggle", &mut filter, 16.0),
        ("opening the move dialog", &mut open_dialog, 8.3),
        ("a keystroke in the move dialog", &mut keystroke, 8.3),
        ("moving 1,000, UI thread", &mut ui_thread, 16.0),
        ("moving 1,000, until stored", &mut stored, 1000.0),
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
        return run(&[("measure", measure), ("measure_narrow", narrow::measure)]);
    }
    run(flags::CASES);
    run(narrow::CASES);
    run(tabs::CASES);
    run(panes::CASES);
    run(templates::CASES);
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
            "the_selection_shows_only_while_the_tree_is_in_use",
            the_selection_shows_only_while_the_tree_is_in_use,
        ),
        (
            "the_canvas_gets_no_input_meant_for_the_sidebar",
            the_canvas_gets_no_input_meant_for_the_sidebar,
        ),
        (
            "typing_shows_at_once_when_the_sidebar_is_reused",
            typing_shows_at_once_when_the_sidebar_is_reused,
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
        (
            "a_right_click_acts_on_the_selection_only_from_inside_it",
            a_right_click_acts_on_the_selection_only_from_inside_it,
        ),
        (
            "menus_work_from_the_keyboard_and_give_focus_back",
            menus_work_from_the_keyboard_and_give_focus_back,
        ),
        (
            "new_items_are_made_inside_the_folder_and_from_templates",
            new_items_are_made_inside_the_folder_and_from_templates,
        ),
        (
            "a_drag_is_only_offered_places_it_can_go",
            a_drag_is_only_offered_places_it_can_go,
        ),
        (
            "a_dragged_selection_moves_together_without_flattening",
            a_dragged_selection_moves_together_without_flattening,
        ),
        (
            "a_small_move_is_a_click_and_escape_cancels_a_drag",
            a_small_move_is_a_click_and_escape_cancels_a_drag,
        ),
        (
            "a_drag_opens_folders_and_scrolls_at_the_edges",
            a_drag_opens_folders_and_scrolls_at_the_edges,
        ),
        (
            "the_move_dialog_offers_only_places_the_nodes_can_go",
            the_move_dialog_offers_only_places_the_nodes_can_go,
        ),
        (
            "the_tag_filter_combines_with_search_and_matches_children",
            the_tag_filter_combines_with_search_and_matches_children,
        ),
        (
            "deleting_a_tag_takes_its_children_and_asks_first_when_used",
            deleting_a_tag_takes_its_children_and_asks_first_when_used,
        ),
        (
            "tags_on_an_item_are_edited_from_its_menu",
            tags_on_an_item_are_edited_from_its_menu,
        ),
        (
            "the_tags_panel_resizes_and_keeps_its_height",
            the_tags_panel_resizes_and_keeps_its_height,
        ),
        ("actions_look_right_light", actions_look_right_light),
        ("actions_look_right_dark", actions_look_right_dark),
        #[cfg(unix)]
        (
            "a_move_that_fails_leaves_the_tree_as_it_was",
            a_move_that_fails_leaves_the_tree_as_it_was,
        ),
    ]);
}
