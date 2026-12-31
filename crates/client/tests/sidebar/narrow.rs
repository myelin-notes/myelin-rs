use super::*;
use gpui::{TouchEvent, TouchId, TouchPhase};
use ui::FormFactor;

pub const CASES: &[(&str, fn())] = &[
    (
        "the_drawer_keeps_its_state_across_closing_and_widths",
        the_drawer_keeps_its_state_across_closing_and_widths,
    ),
    (
        "escape_closes_the_innermost_thing_first_and_focus_stays_in_the_drawer",
        escape_closes_the_innermost_thing_first_and_focus_stays_in_the_drawer,
    ),
    (
        "the_drawer_closes_for_a_note_and_lets_nothing_through",
        the_drawer_closes_for_a_note_and_lets_nothing_through,
    ),
    (
        "the_page_walks_folders_and_back_retraces_them",
        the_page_walks_folders_and_back_retraces_them,
    ),
    (
        "a_tap_opens_a_hold_offers_and_a_scroll_does_neither",
        a_tap_opens_a_hold_offers_and_a_scroll_does_neither,
    ),
    (
        "list_and_grid_show_the_same_items",
        list_and_grid_show_the_same_items,
    ),
    (
        "the_keyboard_does_not_cover_a_name_being_typed",
        the_keyboard_does_not_cover_a_name_being_typed,
    ),
    ("the_drawer_looks_right_light", the_drawer_looks_right_light),
    ("the_drawer_looks_right_dark", the_drawer_looks_right_dark),
    ("the_page_looks_right_light", the_page_looks_right_light),
    ("the_page_looks_right_dark", the_page_looks_right_dark),
];

/// Recent times, so the goldens' "ago" labels don't age.
fn refresh_times(data: &std::path::Path, ids: &Ids) {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
    let mut repo = Repository::open(FsStorage(root(data))).unwrap();
    let notes = [&ids.cells, &ids.dna, &ids.maths, &ids.ideas, &ids.todo];
    for (age, id) in notes.into_iter().rev().enumerate() {
        let mut node = repo.get(id).unwrap().clone();
        node.modified_at = now - (age as u64 + 1) * 3_600_000;
        repo.put_node(&node).unwrap();
    }
}

fn narrow(name: &str) -> (Desk, Ids) {
    let data = home(name);
    let ids = fill(&data);
    refresh_times(&data, &ids);
    (start(&data, 600., 720.), ids)
}

pub fn mobile(name: &str, width: f32, height: f32) -> (Desk, Ids) {
    let data = home(name);
    let ids = fill(&data);
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    repo.set_tags(&ids.cells, vec!["exam".into()], 3).unwrap();
    repo.set_tags(&ids.ideas, vec!["exam".into()], 3).unwrap();
    drop(repo);
    refresh_times(&data, &ids);
    let layout = if width < 700. {
        FormFactor::Phone
    } else {
        FormFactor::Tablet
    };
    let app = start_as(&data, width, height, RepositoryConfig::Local, Some(layout));
    (app, ids)
}

fn item(id: &str) -> String {
    format!("library-row-{id}")
}

impl Desk {
    pub fn resize(&mut self, width: f32, height: f32) {
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                window.resize(size(px(width), px(height)));
                window.bounds_changed(cx);
            })
            .unwrap();
        self.settle();
    }

    pub fn touch(&mut self, phase: TouchPhase, position: Point<Pixels>) {
        self.dispatch(vec![PlatformInput::Touch(TouchEvent {
            id: TouchId(1),
            phase,
            position,
            predicted_position: None,
            force: None,
        })]);
    }

    pub fn tap(&mut self, id: &str) {
        let at = self.center(id);
        self.touch(TouchPhase::Started, at);
        self.touch(TouchPhase::Ended, at);
        self.settle();
    }

    pub fn long_press(&mut self, id: &str) {
        let at = self.center(id);
        self.touch(TouchPhase::Started, at);
        self.pass(Duration::from_millis(700));
        self.touch(TouchPhase::Ended, at);
        self.settle();
    }

    fn swipe(&mut self, from: Point<Pixels>, by: f32) {
        self.touch(TouchPhase::Started, from);
        for step in 1..=5 {
            let to = from + point(px(0.), px(by * step as f32 / 5.));
            self.touch(TouchPhase::Moved, to);
        }
        self.touch(TouchPhase::Ended, from + point(px(0.), px(by)));
        // Momentum and the bounce at an end run frame by frame.
        for _ in 0..180 {
            self.ui.advance(Duration::from_millis(16));
        }
    }

    fn back(&mut self) {
        let shell = self.shell.clone();
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                shell.update(cx, |s, cx| s.back(window, cx))
            })
            .unwrap();
        self.settle();
    }

    fn back_enabled(&mut self) -> bool {
        let shell = self.shell.clone();
        self.ui.cx.update(|cx| shell.read(cx).back_enabled())
    }

    fn folder(&mut self) -> Option<String> {
        self.update(|s, _, _| s.folder().map(str::to_owned))
    }

    fn query(&mut self, text: &str) {
        self.choose("sidebar-search");
        self.type_text(text);
        self.pass(SEARCH_DEBOUNCE * 2);
    }

    fn open_drawer(&mut self) {
        self.ui.click("tab-bar-sidebar");
        self.settle();
    }

    pub fn theme(&mut self, dark: bool) {
        let mode = if dark {
            ui::theme::ColorMode::Dark
        } else {
            ui::theme::ColorMode::Light
        };
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                ui::Theme::set_color_mode(mode, window, cx)
            })
            .unwrap();
        self.settle();
    }

    fn drawer(&mut self) -> bool {
        self.has("drawer")
    }

    fn scroll_offset(&mut self) -> f32 {
        self.update(|s, _, _| {
            let handle = s.scroll_handle();
            let offset = handle.0.borrow().base_handle.offset();
            offset.y.as_f32()
        })
    }
}

fn the_drawer_keeps_its_state_across_closing_and_widths() {
    let data = home("drawer-state");
    let ids = fill(&data);
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    repo.set_tags(&ids.cells, vec!["exam".into()], 3).unwrap();
    for i in 0..40 {
        repo.create_document(&format!("Zz {i:02}"), None, &Document::new(), 2)
            .unwrap();
    }
    drop(repo);
    let mut app = start(&data, 600., 720.);
    assert!(!app.drawer() && !app.has("sidebar-tree"));
    app.open_drawer();
    assert!(app.drawer() && app.tree_focused());

    app.click(&ids.school);
    app.ui.click(&row(&ids.ideas));
    app.settle();
    // A note opening closes the drawer; the rest is there when it comes back.
    assert!(!app.drawer());
    app.open_drawer();
    app.update(|s, _, _| {
        s.scroll_handle()
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-200.)));
    });
    app.settle();
    let (rows, selection, offset) = (app.rows(), app.selection(), app.scroll_offset());
    assert!(offset < 0.);
    app.press("escape");
    assert!(!app.drawer());
    app.open_drawer();
    assert_eq!(
        (app.rows(), app.selection(), app.scroll_offset()),
        (rows.clone(), selection.clone(), offset)
    );

    app.query("cell");
    app.update(|s, _, cx| s.toggle_tag("exam", cx));
    let found = app.rows();
    app.ui.click("drawer-close");
    app.settle();
    assert!(!app.drawer());
    app.open_drawer();
    assert_eq!(app.rows(), found);
    assert_eq!(app.update(|s, _, _| s.active_tags().len()), 1);

    // Wider, it is the column; narrower again, the drawer is as it was left.
    app.resize(1100., 720.);
    assert!(!app.drawer() && app.has("sidebar-tree"));
    assert_eq!(app.rows(), found);
    app.resize(600., 720.);
    assert!(app.drawer());
    assert_eq!(app.rows(), found);
    app.ui.click("drawer-close");
    app.settle();
    app.resize(1100., 720.);
    app.resize(600., 720.);
    assert!(!app.drawer());
}

fn escape_closes_the_innermost_thing_first_and_focus_stays_in_the_drawer() {
    let (mut app, ids) = narrow("drawer-escape");
    app.ui.focus("tab-bar-sidebar");
    app.press("enter");
    assert!(app.drawer() && app.tree_focused());

    // Tab goes round inside.
    let mut seen = HashSet::new();
    for _ in 0..30 {
        app.press("tab");
        let at = app.focused();
        assert!(
            !at.starts_with("tab-bar") && !at.starts_with("home"),
            "{at}"
        );
        seen.insert(at);
    }
    assert!(seen.contains("drawer-close") && seen.len() > 3, "{seen:?}");
    app.press("shift-tab");
    assert!(!app.focused().starts_with("tab-bar"));

    app.ui.focus("sidebar-tree");
    app.press("down");
    app.press("down");
    app.press("f2");
    assert!(app.has("sidebar-rename"));
    app.press("escape");
    assert!(app.drawer() && !app.has("sidebar-rename") && app.tree_focused());

    app.press("shift-f10");
    assert!(app.has("sidebar-menu-rename"));
    app.press("escape");
    assert!(app.drawer() && !app.has("sidebar-menu-rename"));

    app.ui.click("sidebar-new");
    app.settle();
    assert!(app.has("sidebar-new-note"));
    app.press("escape");
    assert!(app.drawer() && !app.has("sidebar-new-note"));

    app.update(|s, window, cx| s.open_move(vec![ids.ideas.as_str().into()], window, cx));
    app.press("escape");
    app.pass(Duration::from_secs(1));
    assert!(app.drawer());

    app.query("cell");
    app.press("escape");
    assert!(app.drawer(), "the first Escape empties the search");
    app.pass(SEARCH_DEBOUNCE * 2);
    assert!(app.rows().contains(&"Ideas".to_owned()));
    app.press("escape");
    assert!(!app.drawer());
    assert_eq!(app.focused(), "tab-bar-sidebar");
}

fn the_drawer_closes_for_a_note_and_lets_nothing_through() {
    let (mut app, ids) = narrow("drawer-input");
    app.open_drawer();
    app.click(&ids.ideas);
    assert!(!app.drawer());
    assert_eq!(app.current(), Some(ids.ideas.clone()));
    let editor = app.editor.clone();
    let focused = app
        .ui
        .cx
        .update_window(app.ui.window, |_, window, cx| {
            editor.read(cx).is_focused(window, cx)
        })
        .unwrap();
    assert!(focused, "the canvas has the keys");
    let before = app.strokes();
    let stroke = |app: &mut Desk| {
        app.drag(
            point(px(450.), px(400.)),
            point(px(560.), px(560.)),
            Modifiers::default(),
        )
    };
    stroke(&mut app);
    assert_eq!(app.strokes(), before + 1, "it gets input");

    app.open_drawer();
    stroke(&mut app);
    assert_eq!(app.strokes(), before + 1, "nothing through the backdrop");
    assert!(!app.drawer(), "a press on it closes");
    app.open_drawer();
    app.press("delete");
    app.press("escape");
}

fn the_page_walks_folders_and_back_retraces_them() {
    let (mut app, ids) = mobile("page-folders", 390., 844.);
    assert!(app.has("library-title") && app.has("library-settings"));
    assert!(!app.has("tab-bar-settings") && !app.has("tab-bar-sidebar"));
    assert!(!app.back_enabled(), "the system has Back at the root");

    app.tap(&item(&ids.school));
    assert_eq!(app.folder(), Some(ids.school.clone()));
    assert!(app.back_enabled());
    assert!(app.has(&item(&ids.maths)) && !app.has(&item(&ids.ideas)));
    app.tap(&item(&ids.biology));
    assert!(app.has(&item(&ids.cells)));
    // Recent notes stay, as in Tauri.
    assert!(app.has(&format!("library-recent-{}", ids.todo)));

    app.tap(&format!("library-crumb-{}", ids.school));
    assert_eq!(app.folder(), Some(ids.school.clone()));
    app.tap(&item(&ids.biology));

    // Back: the menu, the search, up a folder, up again.
    app.long_press(&item(&ids.cells));
    assert!(app.has("sidebar-menu-rename"));
    app.back();
    assert!(!app.has("sidebar-menu-rename"));
    app.query("dna");
    assert!(app.has(&item(&ids.dna)));
    app.back();
    assert!(!app.has(&item(&ids.ideas)) && app.has(&item(&ids.cells)));
    assert_eq!(app.folder(), Some(ids.biology.clone()));

    // The note goes back to the library, where it was left.
    app.tap(&item(&ids.cells));
    assert_eq!(app.current(), Some(ids.cells.clone()));
    assert!(app.back_enabled() && !app.has("library-title"));
    let home = app.ui.get("tab-bar-home").bounds.unwrap();
    assert!(home.size.width >= px(40.) && home.size.height >= px(40.));
    app.back();
    assert_eq!(app.current(), None);
    assert_eq!(app.folder(), Some(ids.biology.clone()));
    app.back();
    app.back();
    assert_eq!(app.folder(), None);
    assert!(!app.back_enabled());

    // Search, folder and scroll outlive a note.
    app.query("e");
    app.resize(390., 500.);
    app.swipe(point(px(200.), px(400.)), -150.);
    let scroll = |app: &mut Desk| {
        app.update(|s, _, _| {
            let top = s.page_scroll().logical_scroll_top();
            (top.item_ix, top.offset_in_item)
        })
    };
    let at = scroll(&mut app);
    assert_ne!(at, (0, px(0.)));
    let found = app.rows();
    let workspace = app.workspace.clone();
    app.ui
        .cx
        .update_window(app.ui.window, |_, window, cx| {
            workspace.update(cx, |w, cx| w.open_note(&ids.todo, window, cx))
        })
        .unwrap();
    app.settle();
    app.ui.click("tab-bar-home");
    app.settle();
    assert_eq!((scroll(&mut app), app.rows()), (at, found));
}

fn a_tap_opens_a_hold_offers_and_a_scroll_does_neither() {
    let (mut app, ids) = mobile("page-touch", 390., 500.);
    app.ui.cx.update(|cx| cx.set_reduce_motion(true));
    let at = app.center(&item(&ids.school));
    app.swipe(at, -120.);
    assert_eq!((app.folder(), app.current()), (None, None));
    assert!(!app.has("sidebar-menu"));
    assert_ne!(
        app.update(|s, _, _| s.page_scroll().logical_scroll_top().item_ix),
        0
    );

    // A press that turns into a scroll is not a hold either.
    app.resize(390., 844.);
    app.update(|s, _, cx| {
        s.page_scroll().scroll_to(Default::default());
        cx.notify();
    });
    // A touch that only stops whatever still moves.
    app.tap("library-title");
    app.long_press(&item(&ids.school));
    assert!(app.has("sidebar-menu-rename") && app.has("sidebar-menu-color"));
    assert_eq!(app.folder(), None, "the lift after a hold opens nothing");
    app.back();

    app.long_press(&format!("library-recent-{}", ids.todo));
    assert!(app.has("sidebar-menu-rename"));
    assert_eq!(app.current(), None);
    app.ui.click("sidebar-menu-rename");
    app.settle();
    assert_eq!(app.ui.ids("sidebar-rename"), ["sidebar-rename"]);
    app.press("x");
    app.press("enter");
    assert_eq!(app.name_of(&ids.todo), Some("x".into()));

    app.tap(&item(&ids.ideas));
    assert_eq!(app.current(), Some(ids.ideas.clone()));
}

fn list_and_grid_show_the_same_items() {
    let (mut app, ids) = mobile("page-views", 820., 1180.);
    let shown = |app: &mut Desk| {
        let mut ids = app.ui.ids("library-row-");
        ids.sort();
        ids
    };
    let check = |app: &mut Desk, what: &str| {
        let list = shown(app);
        app.ui.click("library-view");
        app.settle();
        assert!(app.update(|s, _, _| s.grid()));
        assert_eq!(shown(app), list, "{what}");
        app.ui.click("library-view");
        app.settle();
        list
    };
    assert_eq!(check(&mut app, "the root").len(), 5);
    app.query("ma");
    assert_eq!(check(&mut app, "a search").len(), 2, "Maths and Marks");
    app.ui.click("sidebar-search-clear");
    app.pass(SEARCH_DEBOUNCE * 2);
    app.query("ce");
    app.update(|s, _, cx| s.toggle_tag("exam", cx));
    assert_eq!(check(&mut app, "a search and a tag"), [item(&ids.cells)]);
    app.ui.click("sidebar-search-clear");
    app.pass(SEARCH_DEBOUNCE * 2);
    let mut both = [item(&ids.cells), item(&ids.ideas)];
    both.sort();
    assert_eq!(check(&mut app, "a tag"), both);
    app.update(|s, _, cx| s.toggle_tag("exam", cx));

    // The New button makes things in the folder on screen, and stays in the library.
    app.tap(&item(&ids.school));
    app.ui.click("sidebar-new");
    app.settle();
    app.ui.click("sidebar-new-note");
    for _ in 0..6 {
        app.settle();
    }
    assert_eq!(app.current(), None);
    assert!(app.has("sidebar-rename"));
    app.press("enter");
    let new = app.cursor().unwrap();
    assert_eq!(app.parent_of(&new), Some(ids.school.clone()));
}

fn the_keyboard_does_not_cover_a_name_being_typed() {
    let (mut app, ids) = mobile("page-keyboard", 390., 844.);
    app.update(|s, window, cx| s.start_rename(&ids.todo, window, cx));
    let shown = app.ui.get("sidebar-rename").bounds.unwrap();
    assert!(
        shown.bottom() > px(444.),
        "where the keyboard will be: {shown:?}"
    );
    app.ui.cx.update(|cx| {
        let mut insets = gpui::WindowInsets::default();
        insets.ime.bottom = px(400.);
        cx.set_global(editor::Insets(insets));
    });
    for _ in 0..4 {
        app.settle();
    }
    let lifted = app.ui.get("sidebar-rename").bounds.unwrap();
    assert!(lifted.bottom() <= px(444.), "{lifted:?}");
}

fn drawer_golden(dark: bool) {
    let (mut app, ids) = narrow(if dark { "gold-d-dark" } else { "gold-d-light" });
    app.theme(dark);
    app.open_drawer();
    app.click(&ids.school);
    app.ui.focus("drawer-close");
    app.settle();
    let name = if dark { "drawer-dark" } else { "drawer-light" };
    let region = Bounds::new(point(px(0.), px(0.)), size(px(600.), px(720.)));
    app.ui.golden(env!("CARGO_MANIFEST_DIR"), name, region);
}

fn the_drawer_looks_right_light() {
    drawer_golden(false);
}

fn the_drawer_looks_right_dark() {
    drawer_golden(true);
}

fn page_golden(dark: bool) {
    let theme = if dark { "dark" } else { "light" };
    for (device, width, height) in [("phone", 390., 844.), ("tablet", 820., 1180.)] {
        let (mut app, _) = mobile(&format!("gold-{device}-{theme}"), width, height);
        app.theme(dark);
        let region = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
        app.ui.golden(
            env!("CARGO_MANIFEST_DIR"),
            &format!("library-{device}-list-{theme}"),
            region,
        );
        app.ui.click("library-view");
        app.pass(Duration::from_secs(1));
        app.ui.golden(
            env!("CARGO_MANIFEST_DIR"),
            &format!("library-{device}-grid-{theme}"),
            region,
        );
    }
}

fn the_page_looks_right_light() {
    page_golden(false);
}

fn the_page_looks_right_dark() {
    page_golden(true);
}

/// 10,000 nodes, the first folder holding 1,000 notes with thumbnails. Run with `MYELIN_MEASURE=1`.
pub fn measure() {
    let data = home("measure-narrow");
    let mut repo = Repository::open(FsStorage(root(&data))).unwrap();
    for f in 0..100 {
        let mut node = Node::new(
            &format!("f{f:03}"),
            &format!("Folder {f:03}"),
            NodeKind::Folder,
            1,
        );
        node.parent_id = None;
        repo.put_node(&node).unwrap();
    }
    for n in 0..9900 {
        let folder = if n < 1000 { 0 } else { 1 + (n - 1000) % 99 };
        let mut node = Node::new(
            &format!("n{n:05}"),
            &format!("Lecture notes {n:05}"),
            NodeKind::File,
            1,
        );
        node.parent_id = Some(format!("f{folder:03}"));
        node.file_type = Some("myelin".into());
        node.tags = vec![format!("area{}/tag{:03}", n % 20, n % 500)];
        repo.put_node(&node).unwrap();
    }
    drop(repo);
    std::fs::create_dir_all(data.join("thumbnails")).unwrap();
    let picture = image::RgbaImage::from_fn(480, 300, |x, y| {
        image::Rgba([(x / 2) as u8, (y / 2) as u8, 160, 255])
    });
    let first = data.join("thumbnails/n00000.png");
    picture.save(&first).unwrap();
    for n in 1..1000 {
        std::fs::copy(&first, data.join(format!("thumbnails/n{n:05}.png"))).unwrap();
    }

    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let draw = |app: &mut Desk| {
        app.ui.cx.run_until_parked();
        let started = Instant::now();
        app.ui
            .cx
            .update_window(app.ui.window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        ms(started.elapsed())
    };
    let report = |what: &str, times: &mut Vec<f64>| {
        times.sort_by(f64::total_cmp);
        let (median, max) = (times[times.len() / 2], times[times.len() - 1]);
        println!("{what}: median {median:.2} ms, worst {max:.2} ms (limit 8.3)");
        assert!(median < 8.3, "{what} is over its limit");
    };

    let mut app = start(&data, 600., 720.);
    app.ui.cx.update(|cx| cx.set_reduce_motion(false));
    let (mut first_frame, mut animating) = (Vec::new(), Vec::new());
    for _ in 0..7 {
        let button = app.center("tab-bar-sidebar");
        let started = Instant::now();
        app.ui.mouse_click(button);
        first_frame.push(ms(started.elapsed()));
        for _ in 0..30 {
            app.ui.cx.advance_clock(Duration::from_millis(8));
            app.ui
                .cx
                .update_window(app.ui.window, |_, window, cx| {
                    window.simulate_next_frame(cx)
                })
                .unwrap();
            animating.push(draw(&mut app));
        }
        app.ui.press("escape");
        for _ in 0..60 {
            app.ui.advance(Duration::from_millis(16));
        }
    }
    report("opening the drawer, first frame", &mut first_frame);
    report("the drawer sliding in", &mut animating);
    drop(app);

    let mut app = start_as(
        &data,
        820.,
        1180.,
        RepositoryConfig::Local,
        Some(FormFactor::Tablet),
    );
    let mut enter = Vec::new();
    let mut enter_grid = Vec::new();
    let mut scroll_list = Vec::new();
    let mut scroll_grid = Vec::new();
    for grid in [false, true] {
        if grid {
            app.ui.click("library-view");
            app.settle();
        }
        for _ in 0..7 {
            let at = app.center(&item("f000"));
            // Without parking: thumbnails decode off the UI thread.
            let started = Instant::now();
            app.ui
                .cx
                .update_window(app.ui.window, |_, window, cx| {
                    let (button, modifiers) = (MouseButton::Left, Modifiers::default());
                    let down = MouseDownEvent {
                        button,
                        position: at,
                        modifiers,
                        click_count: 1,
                        first_mouse: false,
                    };
                    let up = MouseUpEvent {
                        button,
                        position: at,
                        modifiers,
                        click_count: 1,
                    };
                    window.dispatch_event(PlatformInput::MouseDown(down), cx);
                    window.dispatch_event(PlatformInput::MouseUp(up), cx);
                    window.draw(cx).clear(cx);
                })
                .unwrap();
            if grid {
                enter_grid.push(ms(started.elapsed()));
            } else {
                enter.push(ms(started.elapsed()));
            }
            app.settle();
            app.back();
        }
        app.ui.click(&item("f000"));
        app.settle();
        let times = if grid {
            &mut scroll_grid
        } else {
            &mut scroll_list
        };
        for _ in 0..60 {
            app.ui
                .cx
                .update_window(app.ui.window, |_, window, cx| {
                    window.dispatch_event(
                        PlatformInput::ScrollWheel(ScrollWheelEvent {
                            position: point(px(400.), px(700.)),
                            delta: ScrollDelta::Pixels(point(px(0.), px(-500.))),
                            ..Default::default()
                        }),
                        cx,
                    )
                })
                .unwrap();
            times.push(draw(&mut app));
            // The thumbnails that just landed.
            times.push(draw(&mut app));
        }
        let top = app.update(|s, _, _| s.page_scroll().logical_scroll_top().item_ix);
        assert!(top > 40, "it scrolled: {top}");
        app.back();
    }
    report("entering a folder of 1,000, list", &mut enter);
    report("entering a folder of 1,000, grid", &mut enter_grid);
    report("a frame scrolling the list", &mut scroll_list);
    report(
        "a frame scrolling the grid with thumbnails",
        &mut scroll_grid,
    );
}
