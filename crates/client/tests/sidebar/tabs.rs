use super::*;
use gpui::{AnyWindowHandle, Role, TouchPhase};
use narrow::mobile;

pub const CASES: &[(&str, fn())] = &[
    (
        "a_tab_switches_and_closes_and_home_keeps_them",
        a_tab_switches_and_closes_and_home_keeps_them,
    ),
    (
        "the_shortcut_closes_the_page_over_a_tab_first",
        the_shortcut_closes_the_page_over_a_tab_first,
    ),
    (
        "the_keyboard_walks_the_tabs_and_stays_on_them",
        the_keyboard_walks_the_tabs_and_stays_on_them,
    ),
    (
        "a_drag_reorders_unless_escaped_or_dropped_elsewhere",
        a_drag_reorders_unless_escaped_or_dropped_elsewhere,
    ),
    (
        "many_tabs_scroll_to_the_active_one",
        many_tabs_scroll_to_the_active_one,
    ),
    (
        "a_tab_dropped_outside_gets_a_window_and_can_come_back",
        a_tab_dropped_outside_gets_a_window_and_can_come_back,
    ),
    (
        "windows_showing_one_note_see_each_others_edits",
        windows_showing_one_note_see_each_others_edits,
    ),
    (
        "a_phone_shows_one_note_and_its_title",
        a_phone_shows_one_note_and_its_title,
    ),
    (
        "a_held_tab_follows_the_finger",
        a_held_tab_follows_the_finger,
    ),
    ("the_strip_looks_right_light", the_strip_looks_right_light),
    ("the_strip_looks_right_dark", the_strip_looks_right_dark),
];
/// `count` notes open, the last on screen.
pub fn with(name: &str, count: usize) -> (Desk, Vec<String>) {
    let (mut app, ids) = open(name);
    let ids: Vec<_> = [ids.cells, ids.dna, ids.maths, ids.ideas, ids.todo]
        .into_iter()
        .take(count)
        .collect();
    for id in &ids {
        app.open_note(id);
    }
    (app, ids)
}

pub fn tab(id: &str) -> String {
    format!("tab-{id}")
}

impl Desk {
    pub fn open_note(&mut self, id: &str) {
        let (workspace, id) = (self.workspace.clone(), id.to_owned());
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                workspace.update(cx, |w, cx| w.open_note(&id, window, cx))
            })
            .unwrap();
        self.settle();
    }

    /// The strip as it is drawn, left to right, and the tab marked as showing.
    pub fn strip(&mut self) -> (Vec<String>, Option<String>) {
        let mut tabs: Vec<_> = self.ui.tree();
        tabs.retain(|n| n.role == Role::Tab);
        tabs.sort_by(|a, b| {
            let left = |n: &ui::testing::Node| n.bounds.unwrap().left();
            left(a).partial_cmp(&left(b)).unwrap()
        });
        let id = |n: &ui::testing::Node| {
            let id = n.id.as_deref().unwrap();
            id.strip_prefix("tab-").unwrap().to_owned()
        };
        let on = tabs.iter().find(|n| n.selected == Some(true)).map(id);
        (tabs.iter().map(id).collect(), on)
    }

    pub fn shown(&mut self) -> Option<String> {
        self.ui
            .cx
            .update(|cx| self.workspace.read(cx).current().map(str::to_owned))
    }

    fn middle_click(&mut self, id: &str) {
        let at = self.center(id);
        self.dispatch(vec![PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Middle,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        })]);
        self.settle();
    }

    pub fn windows(&mut self) -> Vec<AnyWindowHandle> {
        self.ui.cx.update(|cx| cx.windows())
    }

    fn workspace_of(&mut self, window: AnyWindowHandle) -> Entity<Workspace> {
        let id = window.window_id();
        self.ui
            .cx
            .update(|cx| workspace::of(id, cx).expect("a workspace"))
    }
}

fn a_tab_switches_and_closes_and_home_keeps_them() {
    let (mut app, ids) = with("tabs", 3);
    assert_eq!(app.strip(), (ids.clone(), Some(ids[2].clone())));
    assert_eq!(app.ui.get("tab-strip").role, Role::TabList);
    app.choose(&tab(&ids[0]));
    assert_eq!(app.shown().as_ref(), Some(&ids[0]));

    app.choose("tab-bar-home");
    assert_eq!((app.shown(), app.strip()), (None, (ids.clone(), None)));
    app.middle_click(&tab(&ids[2]));
    assert_eq!((app.shown(), app.strip().0.len()), (None, 2));

    app.choose(&tab(&ids[0]));
    app.choose(&format!("tab-close-{}", ids[0]));
    assert_eq!(app.shown().as_ref(), Some(&ids[1]), "the next one shows");
    let at = app.center(&tab(&ids[1]));
    app.right_click_at(at);
    app.choose("tab-menu-close");
    assert_eq!((app.shown(), app.strip()), (None, (vec![], None)));
    assert!(app.ui.find("home").is_some());
}

fn the_shortcut_closes_the_page_over_a_tab_first() {
    let (mut app, ids) = with("tabs-shortcut", 2);
    app.ui
        .cx
        .update_window(app.ui.window, |_, window, _| window.activate())
        .unwrap();
    app.choose("tab-bar-settings");
    assert_eq!(app.strip(), (ids.clone(), None), "covered");
    app.ui.press("secondary-w");
    assert_eq!(app.strip(), (ids.clone(), Some(ids[1].clone())));

    app.choose("tab-bar-settings");
    app.choose(&tab(&ids[1]));
    assert_eq!(
        app.strip().1.as_ref(),
        Some(&ids[1]),
        "its tab closes it too"
    );

    app.ui.press("secondary-w");
    app.settle();
    assert_eq!(app.strip(), (vec![ids[0].clone()], Some(ids[0].clone())));
    app.choose("tab-bar-home");
    app.ui.press("secondary-w");
    assert_eq!(app.strip().0.len(), 1, "nothing to close at home");
}

fn the_keyboard_walks_the_tabs_and_stays_on_them() {
    let (mut app, ids) = with("tabs-keys", 3);
    app.ui.focus(&tab(&ids[2]));
    for (key, at) in [
        ("right", 0),
        ("right", 1),
        ("end", 2),
        ("left", 1),
        ("home", 0),
    ] {
        app.ui.press(key);
        app.settle();
        assert_eq!(app.shown().as_ref(), Some(&ids[at]), "{key}");
        assert_eq!(app.ui.focused(), Some(tab(&ids[at])), "{key}");
    }
    app.ui.press("shift-f10");
    app.settle();
    assert_eq!(app.ui.focused().as_deref(), Some("tab-menu-close"));
    app.ui.press("escape");
    app.settle();
    assert_eq!(app.ui.focused(), Some(tab(&ids[0])));
    app.ui.press("delete");
    app.settle();
    assert_eq!(app.strip(), (ids[1..].to_vec(), Some(ids[1].clone())));
    assert_eq!(app.ui.focused(), Some(tab(&ids[1])));
}

fn a_drag_reorders_unless_escaped_or_dropped_elsewhere() {
    let (mut app, ids) = with("tabs-drag", 3);
    let [a, b, c] = [0, 1, 2].map(|i| ids[i].clone());
    let first = app.center(&tab(&a));
    let last = app.ui.get(&tab(&c)).bounds.unwrap();
    let end = point(last.right() - px(4.), last.center().y);

    app.hold(first, end);
    app.ui.press("escape");
    app.release(end);
    assert_eq!(app.strip().0, [&a, &b, &c].map(Clone::clone));
    app.hold(first, end);
    app.release(point(px(100.), px(400.)));
    assert_eq!(app.strip().0, [&a, &b, &c].map(Clone::clone));
    assert_eq!(app.windows().len(), 1);

    app.hold(first, end);
    app.release(end);
    assert_eq!(
        app.strip(),
        (vec![b.clone(), c.clone(), a.clone()], Some(c.clone()))
    );
    let (from, to) = (app.center(&tab(&a)), app.ui.get(&tab(&b)).bounds.unwrap());
    app.hold(from, point(to.left() + px(4.), from.y));
    app.release(point(to.left() + px(4.), from.y));
    assert_eq!(app.strip().0, [a, b, c]);
}

fn many_tabs_scroll_to_the_active_one() {
    let (mut app, ids) = with("tabs-many", 5);
    let shell = app.ui.get("tab-strip").bounds.unwrap();
    app.resize(700., 720.);
    app.choose("tab-bar-home");
    app.open_note(&ids[4]);
    app.settle();
    let strip = app.ui.get("tab-strip").bounds.unwrap();
    assert!(strip.size.width < shell.size.width);
    for at in [4, 0] {
        app.open_note(&ids[at]);
        app.settle();
        let tab = app.ui.get(&tab(&ids[at])).bounds.unwrap();
        assert!(
            tab.left() >= strip.left() - px(1.) && tab.right() <= strip.right() + px(1.),
            "{tab:?} in {strip:?}"
        );
    }
}

fn a_tab_dropped_outside_gets_a_window_and_can_come_back() {
    let (mut app, ids) = with("tabs-tear", 2);
    let main = app.ui.window;
    let from = app.center(&tab(&ids[1]));
    app.hold(from, point(px(-300.), px(300.)));
    app.release(point(px(-300.), px(300.)));
    assert_eq!(app.strip().0, ids[..1]);
    let windows = app.windows();
    assert_eq!(windows.len(), 2);
    let torn = *windows.iter().find(|w| **w != main).unwrap();
    let other = app.workspace_of(torn);
    let titles = |app: &mut Desk, w: &Entity<Workspace>| {
        app.ui.cx.update(|cx| {
            let tabs = w.read(cx).tabs().list().iter();
            tabs.map(|t| t.title.clone()).collect::<Vec<_>>()
        })
    };
    assert_eq!(titles(&mut app, &other), ["DNA replication"]);
    let current = app
        .ui
        .cx
        .update(|cx| other.read(cx).current().map(str::to_owned));
    assert_eq!(current.as_ref(), Some(&ids[1]));

    // Its last tab takes the window with it, and its document is let go.
    app.ui
        .cx
        .update_window(torn, |_, window, cx| {
            other.update(cx, |w, cx| {
                let key = w.tabs().active().unwrap().key;
                w.close_tab(key, window, cx)
            })
        })
        .unwrap();
    app.settle();
    assert_eq!(app.windows(), [main]);
    let id = torn.window_id();
    assert!(app.ui.cx.update(|cx| workspace::of(id, cx).is_none()));
    app.open_note(&ids[1]);
    assert_eq!(app.shown().as_ref(), Some(&ids[1]));
}

fn windows_showing_one_note_see_each_others_edits() {
    let (mut app, ids) = with("tabs-merge", 2);
    let main = app.ui.window;
    let from = app.center(&tab(&ids[1]));
    app.hold(from, point(px(-300.), px(300.)));
    app.release(point(px(-300.), px(300.)));
    app.open_note(&ids[1]);
    let editor = app.editor.clone();
    app.ui.cx.update(|cx| {
        editor.update(cx, |e, cx| {
            e.edit_canvas(cx, |doc, _| {
                let layer = match doc.layers().last() {
                    Some(l) => l.id,
                    None => doc.add_layer(),
                };
                myelin_core::synth::fill(doc, layer, 7, 3)
            })
        })
    });
    app.pass(Duration::from_secs(2));
    let torn = app.windows().into_iter().find(|w| *w != main).unwrap();
    let other = app.workspace_of(torn);
    let strokes = app.ui.cx.update(|cx| {
        let editor = other.read(cx).editor().clone();
        editor.update(cx, |e, cx| {
            e.edit_canvas(cx, |doc, _| {
                doc.layers().iter().map(|l| l.strokes()).sum::<u32>()
            })
        })
    });
    assert_eq!(strokes, 3);
}

fn a_phone_shows_one_note_and_its_title() {
    let (mut app, ids) = mobile("tabs-phone", 390., 844.);
    assert_eq!(
        app.ui.get("tab-bar-title").label.as_deref(),
        Some("Library")
    );
    app.open_note(&ids.cells);
    app.open_note(&ids.ideas);
    assert_eq!(app.ui.get("tab-bar-title").label.as_deref(), Some("Ideas"));
    let open = app
        .ui
        .cx
        .update(|cx| app.workspace.read(cx).tabs().list().len());
    assert_eq!((open, app.strip().0.len()), (1, 0));
}

fn a_held_tab_follows_the_finger() {
    let (mut app, ids) = mobile("tabs-tablet", 1024., 768.);
    let [a, b] = [ids.cells, ids.dna];
    app.open_note(&a);
    app.open_note(&b);
    let (from, to) = (app.center(&tab(&a)), app.ui.get(&tab(&b)).bounds.unwrap());
    let to = point(to.right() - px(4.), from.y);
    app.touch(TouchPhase::Started, from);
    app.pass(Duration::from_millis(700));
    app.touch(TouchPhase::Moved, to);
    app.settle();
    assert_eq!(app.strip().0, [&b, &a].map(Clone::clone));
    app.touch(TouchPhase::Ended, to);
    app.settle();
    assert_eq!(app.shown().as_ref(), Some(&b), "holding does not switch");
    app.tap(&tab(&a));
    assert_eq!(app.shown().as_ref(), Some(&a));
}

fn goldens(dark: bool) {
    let mode = if dark { "dark" } else { "light" };
    let (mut app, ids) = with(&format!("tabs-{mode}"), 3);
    if dark {
        app.ui
            .cx
            .update_window(app.ui.window, |_, window, cx| {
                ui::Theme::set_color_mode(ui::theme::ColorMode::Dark, window, cx)
            })
            .unwrap();
    }
    app.choose(&tab(&ids[1]));
    let first = app.center(&tab(&ids[0]));
    let last = app.ui.get(&tab(&ids[2])).bounds.unwrap();
    app.hold(
        first,
        point(last.right() - px(4.), last.center().y + px(40.)),
    );
    app.move_held(point(last.right() - px(4.), last.center().y));
    app.ui.golden(
        env!("CARGO_MANIFEST_DIR"),
        &format!("tabs_{mode}"),
        Bounds::new(point(px(0.), px(0.)), size(px(1100.), px(90.))),
    );
}

fn the_strip_looks_right_light() {
    goldens(false);
}

fn the_strip_looks_right_dark() {
    goldens(true);
}
