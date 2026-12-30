#![cfg(not(target_family = "wasm"))]

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use client::{
    prefs::Prefs,
    shell::LibraryShell,
    store::{LibraryStore, UNDO_WINDOW},
    sync,
    workspace::{self, OpenError, OpenState, Workspace},
    writer::Touched,
};
use editor::Editor;
use gpui::{
    AppContext as _, Bounds, Entity, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, point, px, size,
};
use myelin_core::{
    block::BlockKind,
    doc::Document,
    repository::{FsStorage, Node, NodeKind, Repository, RepositoryConfig},
};
use ui::testing::{Harness, run};

/// A fresh home, so the app's data directory is this test's own.
fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("myelin-home-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // SAFETY: cases run one at a time on the main thread, before the platform starts any.
    unsafe { std::env::set_var("HOME", &dir) };
    let data = platform_adapter::app_data_dir().expect("a data directory");
    assert!(data.starts_with(&dir), "tests must not touch real data");
    data
}

fn root(data: &Path) -> PathBuf {
    data.join(RepositoryConfig::Local.storage_dir())
}

fn repo(data: &Path) -> Repository<FsStorage> {
    Repository::open(FsStorage(root(data))).unwrap()
}

/// `minutes` before now, so the cards' times read the same on every run.
fn ago(minutes: u64) -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_millis() as u64 - minutes * 60_000
}

fn note(repo: &mut Repository<FsStorage>, name: &str, minutes: u64) -> String {
    repo.create_document(name, None, &Document::new(), ago(minutes))
        .unwrap()
        .id
}

struct Desk {
    workspace: Entity<Workspace>,
    store: Entity<LibraryStore>,
    editor: Entity<Editor>,
    ui: Harness,
}

fn start(data: PathBuf, width: f32, height: f32) -> Desk {
    start_with(data, width, height, RepositoryConfig::Local, true)
}

fn start_with(
    data: PathBuf,
    width: f32,
    height: f32,
    config: RepositoryConfig,
    reduce_motion: bool,
) -> Desk {
    let prefs = data.join("prefs.json");
    let mut parts = None;
    let ui = Harness::open(
        width,
        height,
        |cx| {
            cx.text_system().add_fonts(ui::fonts()).unwrap();
            editor::bind_text_input_keys(cx);
            cx.set_global(Prefs::open(prefs));
            cx.set_reduce_motion(reduce_motion);
            sync::init(config, cx);
        },
        |window, cx| {
            let editor = cx.new(|cx| Editor::new(window, cx));
            let workspace = workspace::init(&editor, window, cx);
            let shell = cx.new(|cx| LibraryShell::new(workspace.clone(), window, cx));
            let store = workspace.read(cx).library_store().clone();
            parts = Some((workspace, store, editor));
            shell
        },
    );
    let (workspace, store, editor) = parts.unwrap();
    let mut desk = Desk {
        workspace,
        store,
        editor,
        ui,
    };
    desk.settle();
    desk
}

fn card(id: &str) -> String {
    format!("home-card-{id}")
}

fn row(id: &str) -> String {
    format!("sidebar-row-{id}")
}

impl Desk {
    fn settle(&mut self) {
        for _ in 0..6 {
            self.ui.advance(Duration::from_millis(1));
        }
    }

    fn pass(&mut self, d: Duration) {
        self.ui.cx.advance_clock(d);
        self.settle();
    }

    fn state(&mut self) -> OpenState {
        let workspace = self.workspace.clone();
        self.ui.cx.update(|cx| workspace.read(cx).state().clone())
    }

    fn current(&mut self) -> Option<String> {
        let workspace = self.workspace.clone();
        self.ui
            .cx
            .update(|cx| workspace.read(cx).current().map(str::to_owned))
    }

    fn click(&mut self, id: &str) {
        let at = self.ui.get(id).bounds.unwrap().center();
        self.press_at(at, MouseButton::Left);
    }

    fn right_click(&mut self, id: &str) {
        let at = self.ui.get(id).bounds.unwrap().center();
        self.press_at(at, MouseButton::Right);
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

    fn press_at(&mut self, position: Point<Pixels>, button: MouseButton) {
        let modifiers = Modifiers::default();
        self.dispatch(vec![PlatformInput::MouseDown(MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        })]);
        self.dispatch(vec![PlatformInput::MouseUp(MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 1,
        })]);
        self.settle();
    }

    /// A stroke's worth of pointer across the page.
    fn draw(&mut self) {
        let modifiers = Modifiers::default();
        let from = point(px(600.), px(400.));
        let button = MouseButton::Left;
        self.dispatch(vec![PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: from,
            modifiers,
            click_count: 1,
            first_mouse: false,
        })]);
        for step in 1..=8 {
            self.dispatch(vec![PlatformInput::MouseMove(MouseMoveEvent {
                position: from + point(px(20. * step as f32), px(15. * step as f32)),
                pressed_button: Some(button),
                modifiers,
            })]);
        }
        self.dispatch(vec![PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: from + point(px(160.), px(120.)),
            modifiers,
            click_count: 1,
        })]);
        self.settle();
    }

    fn strokes(&mut self) -> u32 {
        let editor = self.editor.clone();
        self.ui.cx.update(|cx| {
            let view = editor.read(cx).view();
            view.document(cx).layers().iter().map(|l| l.strokes()).sum()
        })
    }

    fn press(&mut self, keys: &str) {
        self.ui.press(keys);
        self.settle();
    }

    fn focused(&mut self) -> String {
        self.ui.focused().unwrap_or_default()
    }

    fn has(&mut self, id: &str) -> bool {
        self.ui.find(id).is_some()
    }

    /// The cards' names, in the order shown.
    fn cards(&mut self) -> Vec<String> {
        let mut found: Vec<_> = self
            .ui
            .tree()
            .into_iter()
            .filter(|n| n.id.as_deref().is_some_and(|i| i.starts_with("home-item-")))
            .map(|n| {
                let at = n.bounds.unwrap().origin;
                (
                    (at.y.as_f32() as i32, at.x.as_f32() as i32),
                    n.label.unwrap(),
                )
            })
            .collect();
        found.sort();
        found.into_iter().map(|(_, name)| name).collect()
    }

    fn name_of(&mut self, id: &str) -> Option<String> {
        let store = self.store.clone();
        self.ui.cx.update(|cx| {
            let library = store.read(cx).library()?;
            let item = library.get(library.slot(id)?)?;
            Some(item.name.to_owned())
        })
    }

    fn undo(&mut self) {
        let button = self.ui.ids("toast-action").pop().expect("an undo button");
        self.click(&button);
    }

    fn delete(&mut self, id: &str) {
        let (store, ids) = (self.store.clone(), vec![id.to_owned()]);
        self.ui
            .cx
            .update(|cx| store.update(cx, |s, cx| s.delete(ids, cx)));
        self.settle();
    }

    fn rename(&mut self, id: &str, name: &str) {
        let store = self.store.clone();
        self.ui
            .cx
            .update(|cx| store.update(cx, |s, cx| s.rename(id, name, cx)));
        self.settle();
    }

    /// Deletes the way sync does: behind the app's back.
    fn delete_behind(&mut self, id: &str) {
        let id = id.to_owned();
        self.ui.cx.update(|cx| {
            let sync = sync::global(cx);
            let sync = sync.read(cx);
            let repository = sync.repository().unwrap().clone();
            drop(sync.write(cx, repository, move |r| {
                let removed = r.delete_many(&[id])?;
                Ok(((), Touched::from(removed)))
            }));
        });
        self.settle();
    }

    fn open_note(&mut self, id: &str) {
        let (workspace, id) = (self.workspace.clone(), id.to_owned());
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                workspace.update(cx, |w, cx| w.open_note(&id, window, cx))
            })
            .unwrap();
        self.settle();
    }

    fn dark(&mut self) {
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                ui::Theme::set_color_mode(ui::theme::ColorMode::Dark, window, cx)
            })
            .unwrap();
        self.settle();
    }

    fn golden(&mut self, name: &str, width: f32, height: f32) {
        // Off every card, so none is lifted.
        self.dispatch(vec![PlatformInput::MouseMove(MouseMoveEvent {
            position: point(px(width - 2.), px(height - 2.)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        })]);
        self.settle();
        self.ui.golden(
            env!("CARGO_MANIFEST_DIR"),
            name,
            Bounds::new(point(px(0.), px(0.)), size(px(width), px(height))),
        );
    }
}

fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir).unwrap().find_map(|entry| {
        let path = entry.unwrap().path();
        if path.is_dir() {
            find(&path, name)
        } else {
            path.file_name().is_some_and(|n| n == name).then_some(path)
        }
    })
}

/// Two notes, `Older` and `Newer`.
fn two(name: &str) -> (Desk, String, String) {
    let data = home(name);
    let mut r = repo(&data);
    let older = note(&mut r, "Older", 60);
    let newer = note(&mut r, "Newer", 5);
    drop(r);
    (start(data, 1100., 720.), older, newer)
}

fn home_shows_until_a_note_opens_and_after_it_goes() {
    let (mut app, older, newer) = two("shows");
    assert_eq!((app.state(), app.current()), (OpenState::Closed, None));
    assert_eq!(app.cards(), ["Newer", "Older"]);
    assert_eq!(app.focused(), card(&newer));
    assert_eq!(app.ui.get("tab-bar-home").selected, Some(true));

    // Enter on the focused card opens it, and the canvas takes the keys.
    app.press("enter");
    assert_eq!(app.current(), Some(newer.clone()));
    assert!(!app.has("home"));
    let editor = app.editor.clone();
    let typing = app
        .ui
        .cx
        .update_window(app.ui.window, |_, window, cx| {
            editor.read(cx).is_focused(window, cx)
        })
        .unwrap();
    assert!(typing);
    assert_eq!(app.ui.get("tab-bar-home").selected, Some(false));

    app.click("tab-bar-home");
    assert_eq!((app.state(), app.current()), (OpenState::Closed, None));
    assert!(app.has("home"));
    assert!(app.focused().starts_with("home-card-"), "{}", app.focused());

    app.click(&card(&older));
    assert_eq!(app.current(), Some(older.clone()));
    app.delete(&older);
    assert_eq!(app.current(), Some(newer.clone()), "the other tab");
    app.click("tab-bar-home");
    assert_eq!(app.cards(), ["Newer"]);
    app.pass(UNDO_WINDOW);

    app.click(&card(&newer));
    app.delete_behind(&newer);
    assert!(app.has("home"), "deleted by sync");
    assert!(app.has("home-new"));

    let (mut app, _, newer) = two("switched");
    app.click(&card(&newer));
    app.ui.cx.update(|cx| {
        let other = RepositoryConfig::GitHub {
            owner: String::new(),
            repo: String::new(),
            branch: "main".into(),
            credential_id: String::new(),
        };
        sync::global(cx).update(cx, |s, cx| s.set_config(other, cx));
    });
    app.settle();
    assert_eq!(app.current(), None);
    assert!(app.has("home-open-settings"));
    app.click("home-open-settings");
    assert!(app.has("settings-sync-kind-local"));
    assert!(!app.has("home"));
}

fn the_canvas_gets_no_input_while_it_is_not_shown() {
    let (mut app, older, _) = two("input");
    let canvas_controls = |app: &mut Desk| app.has("layers-toggle");
    assert!(!canvas_controls(&mut app));
    app.draw();
    app.press("p");
    assert_eq!(app.strokes(), 0);

    app.open_note(&older);
    assert!(canvas_controls(&mut app));
    app.draw();
    assert_eq!(app.strokes(), 1);

    // Nothing is left behind on the way out, and the page draws over nothing.
    app.open_note("nope");
    assert_eq!(
        app.state(),
        OpenState::Failed("nope".into(), OpenError::Missing)
    );
    assert!(!canvas_controls(&mut app));
    app.draw();
    assert_eq!(app.strokes(), 0);
    app.press("delete");
    app.click("home-back");
    app.draw();
    assert_eq!(app.strokes(), 0);

    app.open_note(&older);
    assert_eq!(app.strokes(), 1);
}

fn cards_are_the_latest_files_without_templates_and_follow_changes() {
    let data = home("order");
    let mut r = repo(&data);
    let ids: Vec<String> = (0..8)
        .map(|i| note(&mut r, &format!("Note {i}"), 10 + i))
        .collect();
    let templates = r.ensure_templates_root(ago(1)).unwrap().id;
    r.create_document("Template", Some(&templates), &Document::new(), ago(1))
        .unwrap();
    r.create_folder("Folder", None, ago(0)).unwrap();
    drop(r);
    let mut app = start(data, 1100., 900.);
    let names =
        |from: &[u32]| -> Vec<String> { from.iter().map(|i| format!("Note {i}")).collect() };
    assert_eq!(app.cards(), names(&[0, 1, 2, 3, 4, 5]));

    app.rename(&ids[7], "Edited");
    let mut want = names(&[0, 1, 2, 3, 4]);
    want.insert(0, "Edited".into());
    assert_eq!(app.cards(), want);

    app.delete(&ids[0]);
    let mut without = want.clone();
    without.remove(1);
    without.push("Note 5".into());
    assert_eq!(app.cards(), without);
    app.undo();
    assert_eq!(app.cards(), want);
}

fn the_empty_library_button_creates_and_opens_a_note() {
    let mut app = start(home("empty"), 1100., 720.);
    assert_eq!(app.focused(), "home-new");
    app.click("home-new");
    let made = app.current().expect("opened");
    assert_eq!(app.name_of(&made).as_deref(), Some("Untitled Canvas"));
    assert!(!app.has("home"));
    app.click("tab-bar-home");
    assert_eq!(app.cards(), ["Untitled Canvas"]);
}

fn the_empty_library_button_offers_templates() {
    let data = home("templates");
    let mut r = repo(&data);
    let templates = r.ensure_templates_root(ago(1)).unwrap().id;
    let mut doc = Document::new();
    let layer = doc.add_layer();
    myelin_core::synth::fill(&mut doc, layer, 1, 3);
    let kind = BlockKind::Text {
        text: "{title}|{folder}".into(),
        size: 16.,
        color: 0,
    };
    doc.add_block(layer, [0., 0., 300., 40.], kind).unwrap();
    let weekly = r
        .create_document("Weekly", Some(&templates), &doc, ago(1))
        .unwrap()
        .id;
    drop(r);
    let mut app = start(data, 1100., 720.);
    app.click("home-new");
    assert!(app.has("sidebar-new-blank"));
    let centre = |app: &mut Desk, id: &str| app.ui.get(id).bounds.unwrap().center().x;
    let off = centre(&mut app, "home-menu") - centre(&mut app, "home-new");
    assert!(off.abs() < px(1.), "{off:?}");
    assert_eq!(app.current(), None);
    app.click(&format!("sidebar-new-template-{weekly}"));
    let made = app.current().expect("opened");
    assert_ne!(made, weekly);
    assert_eq!(app.strokes(), 3);
    let editor = app.editor.clone();
    let text = app.ui.cx.update(|cx| {
        let doc = editor.read(cx).view().document(cx);
        match &doc.blocks(doc.layers()[0].id)[0].kind {
            BlockKind::Text { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        }
    });
    assert_eq!(text, "Untitled Canvas|", "its name is final at once");
}

fn each_failure_has_its_page_which_follows_the_file() {
    let data = home("failures");
    let mut r = repo(&data);
    let damaged = note(&mut r, "Damaged", 10);
    let mut picture = Node::new("picture", "Photo", NodeKind::File, ago(20));
    picture.file_type = Some("png".into());
    r.put_node(&picture).unwrap();
    drop(r);
    let file = find(&root(&data), &format!("{damaged}.myelin")).unwrap();
    std::fs::write(&file, b"not a canvas").unwrap();
    let mut app = start(data, 1100., 720.);
    let label = |app: &mut Desk, id: &str| app.ui.get(id).label.unwrap();

    app.click(&card("picture"));
    assert!(matches!(
        app.state(),
        OpenState::Failed(_, OpenError::Unsupported(_))
    ));
    assert_eq!(label(&mut app, "home-problem-name"), "Photo");
    assert!(label(&mut app, "home-problem").contains("PNG files"));
    assert_eq!(app.focused(), "home-back");
    app.rename("picture", "Holiday");
    assert_eq!(label(&mut app, "home-problem-name"), "Holiday");
    app.delete("picture");
    assert_eq!(app.state(), OpenState::Closed);
    assert_eq!(app.cards(), ["Damaged"]);
    // Undoing the delete brings the page back, as it does an open note.
    app.undo();
    assert!(app.has("home-problem"));
    app.delete_behind("picture");
    assert_eq!(app.state(), OpenState::Closed);

    app.click(&card(&damaged));
    assert!(label(&mut app, "home-problem").contains("left as it is"));
    assert_eq!(std::fs::read(&file).unwrap(), b"not a canvas");
    app.press("enter");
    assert_eq!(app.state(), OpenState::Closed);
    assert_eq!(app.cards(), ["Damaged"]);

    // A file that was never there keeps its page.
    app.open_note("nope");
    assert!(label(&mut app, "home-problem").contains("no longer exists"));
    app.rename(&damaged, "Other");
    assert!(app.has("home-problem"));

    app.click(&row(&damaged));
    assert_eq!(label(&mut app, "home-problem-name"), "Other");
}

fn the_card_menu_acts_on_its_own_card() {
    let (mut app, older, newer) = two("menu");

    // Right-click, then rename in place.
    app.right_click(&card(&older));
    app.click("sidebar-menu-rename");
    assert!(app.has("home-rename"));
    for key in ["h", "i"] {
        app.press(key);
    }
    app.press("enter");
    assert_eq!(app.name_of(&older).as_deref(), Some("hi"));
    assert_eq!(app.name_of(&newer).as_deref(), Some("Newer"));
    assert_eq!(app.current(), None);
    assert_eq!(app.focused(), card(&older));

    // Escape leaves the name, and clicking another card only ends the rename.
    app.press("shift-f10");
    assert_eq!(app.focused(), "sidebar-menu-rename");
    app.press("enter");
    app.press("x");
    app.press("escape");
    assert_eq!(app.name_of(&older).as_deref(), Some("hi"));

    app.right_click(&card(&older));
    app.click("sidebar-menu-tags");
    assert!(app.has("tag-dialog-create"));
    app.press("escape");
    assert!(!app.has("tag-dialog-create"));

    app.right_click(&card(&older));
    app.click("sidebar-menu-move");
    assert!(app.has("sidebar-move-list"));
    app.press("escape");

    app.right_click(&card(&older));
    app.click("sidebar-menu-save-template");
    assert!(app.has(&card(&older)));
    assert_eq!(app.cards().len(), 2, "the template is not a card");

    app.right_click(&card(&older));
    app.click("sidebar-menu-remove");
    assert_eq!(app.cards(), ["Newer"]);
    assert_eq!(app.name_of(&older), None);
    assert!(app.name_of(&newer).is_some());
    assert_eq!(app.focused(), card(&newer));
}

/// A card-sized picture of a few coloured strokes on `page`.
fn picture(path: &Path, seed: u32, page: [u8; 3]) {
    let mut image =
        image::RgbaImage::from_pixel(600, 375, image::Rgba([page[0], page[1], page[2], 255]));
    let inks = [[28, 39, 56], [239, 68, 68], [37, 99, 235]];
    for (line, ink) in inks.iter().enumerate() {
        for x in 60..540u32 {
            let wave = ((x + seed * 40) as f32 / 40.).sin() * 30.;
            let y = (90 + line as u32 * 90) as f32 + wave;
            for dy in 0..6 {
                let [r, g, b] = *ink;
                image.put_pixel(x, y as u32 + dy, image::Rgba([r, g, b, 255]));
            }
        }
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image.save(path).unwrap();
}

fn library(data: &Path, page: [u8; 3]) {
    let mut r = repo(data);
    let notes = [
        ("Saltatory conduction", 12, &["neuro", "exam"][..]),
        ("Action potentials", 190, &["neuro"]),
        ("Lab 3 · Patch clamp", 60 * 24 * 4, &["methods"]),
        (
            "A very long name that cannot possibly fit on one card",
            60 * 24 * 9,
            &[],
        ),
    ];
    for (i, (name, minutes, tags)) in notes.into_iter().enumerate() {
        let id = note(&mut r, name, minutes);
        let tags = tags.iter().map(|t| t.to_string()).collect();
        r.set_tags(&id, tags, ago(minutes)).unwrap();
        if i < 3 {
            picture(&data.join(format!("thumbnails/{id}.png")), i as u32, page);
        }
    }
    for (id, name, kind, minutes) in [
        ("trials", "patch-clamp-trials", "csv", 60 * 24 * 40),
        ("raw", "cell-07-raw", "abf", 60 * 24 * 400),
    ] {
        let mut node = Node::new(id, name, NodeKind::File, ago(minutes));
        node.file_type = Some(kind.into());
        r.put_node(&node).unwrap();
    }
}

fn goldens(dark: bool) {
    let theme = if dark { "dark" } else { "light" };
    let page = if dark { [14, 18, 22] } else { [247, 249, 251] };
    for (width, height, size) in [(1100., 720., "wide"), (420., 720., "narrow")] {
        let shot = |app: &mut Desk, what: &str| {
            if dark {
                app.dark();
            }
            app.golden(&format!("home_{what}_{theme}_{size}"), width, height);
        };

        let data = home(&format!("golden-{theme}-{size}"));
        library(&data, page);
        let mut app = start(data, width, height);
        shot(&mut app, "cards");
        app.open_note("raw");
        shot(&mut app, "cannot_open");

        let data = home(&format!("golden-empty-{theme}-{size}"));
        shot(&mut start(data, width, height), "empty");

        let data = home(&format!("golden-setup-{theme}-{size}"));
        let unset = RepositoryConfig::GitHub {
            owner: String::new(),
            repo: String::new(),
            branch: String::new(),
            credential_id: "none".into(),
        };
        shot(&mut start_with(data, width, height, unset, true), "setup");
    }
}

fn it_looks_right_light() {
    goldens(false);
}

fn it_looks_right_dark() {
    goldens(true);
}

/// Run with `MYELIN_MEASURE=1 CARGO_PROFILE_DEV_OPT_LEVEL=2`.
fn measure() {
    use myelin_core::repository::{Storage, library::Library, manifest::Entry};
    use std::time::Instant;
    let ms = |d: Duration| d.as_secs_f64() * 1000.;
    let data = home("measure");
    let mut r = repo(&data);
    for f in 0..100 {
        let id = format!("f{f:03}");
        r.put_node(&Node::new(
            &id,
            &format!("Folder {f}"),
            NodeKind::Folder,
            ago(9000),
        ))
        .unwrap();
    }
    for n in 0..9_899u64 {
        let id = format!("n{n:05}");
        let mut node = Node::new(
            &id,
            &format!("Lecture notes {n}"),
            NodeKind::File,
            ago(9000 + n),
        );
        node.file_type = Some("myelin".into());
        node.parent_id = Some(format!("f{:03}", n % 100));
        node.tags = vec![format!("tag{}", n % 500)];
        r.put_node(&node).unwrap();
    }
    let mut doc = Document::new();
    let layer = doc.add_layer();
    myelin_core::synth::fill(&mut doc, layer, 1, 10_000);
    let big = r
        .create_document("Ten thousand strokes", None, &doc, ago(1))
        .unwrap()
        .id;
    drop(r);
    for n in 0..5 {
        picture(
            &data.join(format!("thumbnails/n{n:05}.png")),
            n,
            [247, 249, 251],
        );
    }

    for _ in 0..3 {
        let storage = FsStorage(root(&data));
        let t = Instant::now();
        let keys = storage.list("files/").unwrap();
        let list = t.elapsed();
        let metas: Vec<_> = keys.iter().filter(|k| k.ends_with(".meta.json")).collect();
        let t = Instant::now();
        let bytes: Vec<_> = metas
            .iter()
            .map(|k| storage.read(k).unwrap().unwrap())
            .collect();
        let read = t.elapsed();
        let t = Instant::now();
        for b in &bytes {
            std::hint::black_box(serde_json::from_slice::<Entry>(b).unwrap());
        }
        let parse = t.elapsed();
        let t = Instant::now();
        let opened = repo(&data);
        let open = t.elapsed();
        let t = Instant::now();
        std::hint::black_box(Library::new(opened.manifest()));
        println!(
            "{} records, ms: list {:.1}, read {:.1}, parse {:.1}, Repository::open {:.1}, Library::new {:.1}",
            metas.len(),
            ms(list),
            ms(read),
            ms(parse),
            ms(open),
            ms(t.elapsed()),
        );
    }

    for _ in 0..3 {
        let prefs = data.join("prefs.json");
        let mut began = None;
        let mut built = Duration::ZERO;
        let mut parts = None;
        let mut ui = Harness::open(
            1100.,
            720.,
            |cx| {
                cx.text_system().add_fonts(ui::fonts()).unwrap();
                editor::bind_text_input_keys(cx);
                cx.set_global(Prefs::open(prefs));
            },
            |window, cx| {
                began = Some(Instant::now());
                sync::init(RepositoryConfig::Local, cx);
                let editor = cx.new(|cx| Editor::new(window, cx));
                let workspace = workspace::init(&editor, window, cx);
                parts = Some(workspace.clone());
                let shell = cx.new(|cx| LibraryShell::new(workspace.clone(), window, cx));
                built = began.unwrap().elapsed();
                shell
            },
        );
        let began = began.unwrap();
        while ui.find("home-item-n00000").is_none() {
            ui.advance(Duration::from_millis(1));
        }
        println!(
            "startup ms: views built {:.1}, cards with names {:.1}",
            ms(built),
            ms(began.elapsed()),
        );
        // The handle goes first: the harness fails on one that outlives it.
        drop(parts);
        drop(ui);
    }

    let mut app = start_with(data, 1100., 720., RepositoryConfig::Local, false);
    app.pass(Duration::from_secs(2));
    let mut idle = 0;
    for _ in 0..30 {
        idle += app.ui.advance(Duration::from_millis(16));
    }
    println!("idle home: {idle} frames requested");

    let mut entering = Vec::new();
    let mut returning = Vec::new();
    for _ in 0..3 {
        app.open_note(&big);
        app.pass(Duration::from_secs(2));
        assert_eq!(app.strokes(), 10_000);
        let workspace = app.workspace.clone();
        let t = Instant::now();
        app.ui
            .cx
            .update_window(app.ui.window, |_, window, cx| {
                workspace.update(cx, |w, cx| w.show_home(w.focused(), window, cx))
            })
            .unwrap();
        let close = t.elapsed();
        returning.push((ms(close), ms(app.ui.frame())));
        for _ in 0..30 {
            app.ui.cx.advance_clock(Duration::from_millis(16));
            app.ui
                .cx
                .update_window(app.ui.window, |_, window, cx| {
                    window.simulate_next_frame(cx)
                })
                .unwrap();
            entering.push(ms(app.ui.frame()));
        }
    }
    entering.sort_by(f64::total_cmp);
    println!("return home, (show_home, first frame) ms: {returning:.2?}");
    println!(
        "frames while cards animate in, ms: median {:.2}, max {:.2}",
        entering[entering.len() / 2],
        entering.last().unwrap()
    );
}

fn main() {
    if std::env::var_os("MYELIN_MEASURE").is_some() {
        return run(&[("measure", measure)]);
    }
    run(&[
        (
            "home_shows_until_a_note_opens_and_after_it_goes",
            home_shows_until_a_note_opens_and_after_it_goes,
        ),
        (
            "the_canvas_gets_no_input_while_it_is_not_shown",
            the_canvas_gets_no_input_while_it_is_not_shown,
        ),
        (
            "cards_are_the_latest_files_without_templates_and_follow_changes",
            cards_are_the_latest_files_without_templates_and_follow_changes,
        ),
        (
            "the_empty_library_button_creates_and_opens_a_note",
            the_empty_library_button_creates_and_opens_a_note,
        ),
        (
            "the_empty_library_button_offers_templates",
            the_empty_library_button_offers_templates,
        ),
        (
            "each_failure_has_its_page_which_follows_the_file",
            each_failure_has_its_page_which_follows_the_file,
        ),
        (
            "the_card_menu_acts_on_its_own_card",
            the_card_menu_acts_on_its_own_card,
        ),
        ("it_looks_right_light", it_looks_right_light),
        ("it_looks_right_dark", it_looks_right_dark),
    ]);
}
