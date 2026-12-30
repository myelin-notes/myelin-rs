use super::*;
use client::panes::{PaneId, Rect};
use editor::session::Tool;
use gpui::Role;
use tabs::{tab, with};

pub const CASES: &[(&str, fn())] = &[
    (
        "the_menu_splits_a_tab_off_beside_or_below",
        the_menu_splits_a_tab_off_beside_or_below,
    ),
    (
        "a_tab_dragged_to_an_edge_splits_and_to_the_centre_joins",
        a_tab_dragged_to_an_edge_splits_and_to_the_centre_joins,
    ),
    (
        "a_tab_dropped_on_another_bar_lands_at_the_gap",
        a_tab_dropped_on_another_bar_lands_at_the_gap,
    ),
    (
        "a_file_has_one_tab_and_an_emptied_pane_goes",
        a_file_has_one_tab_and_an_emptied_pane_goes,
    ),
    (
        "a_moved_tab_keeps_its_canvas_edits_and_undo",
        a_moved_tab_keeps_its_canvas_edits_and_undo,
    ),
    (
        "keys_go_to_the_pane_last_pressed_or_tabbed_into",
        keys_go_to_the_pane_last_pressed_or_tabbed_into,
    ),
    (
        "the_shortcut_closes_the_focused_panes_page_first",
        the_shortcut_closes_the_focused_panes_page_first,
    ),
    (
        "a_delete_collapses_its_pane_and_undo_returns_the_tab",
        a_delete_collapses_its_pane_and_undo_returns_the_tab,
    ),
    (
        "a_divider_moves_by_pointer_and_keys",
        a_divider_moves_by_pointer_and_keys,
    ),
    (
        "another_repository_goes_back_to_one_empty_pane",
        another_repository_goes_back_to_one_empty_pane,
    ),
    ("a_split_looks_right_light", a_split_looks_right_light),
    ("a_split_looks_right_dark", a_split_looks_right_dark),
];

impl Desk {
    pub fn pane_ids(&mut self) -> Vec<PaneId> {
        let workspace = self.workspace.clone();
        self.ui.cx.update(|cx| workspace.read(cx).panes().ids())
    }

    pub fn focused_pane(&mut self) -> PaneId {
        let workspace = self.workspace.clone();
        self.ui.cx.update(|cx| workspace.read(cx).focused())
    }

    /// Each pane's files, in layout order.
    fn files(&mut self) -> Vec<Vec<String>> {
        let workspace = self.workspace.clone();
        self.ui.cx.update(|cx| {
            let w = workspace.read(cx);
            let files = |p| w.tabs_of(p).unwrap().list().iter().map(|t| t.id.clone());
            w.panes()
                .ids()
                .into_iter()
                .map(|p| files(p).collect())
                .collect()
        })
    }

    fn current_in(&mut self, pane: PaneId) -> Option<String> {
        let workspace = self.workspace.clone();
        self.ui
            .cx
            .update(|cx| workspace.read(cx).current_of(pane).map(str::to_owned))
    }

    fn sidebar_width(&mut self) -> f32 {
        self.update(|s, _, _| s.width())
    }

    /// Where a pane is, beside the sidebar.
    pub fn pane_rect(&mut self, pane: PaneId) -> Rect {
        let workspace = self.workspace.clone();
        let whole = Rect {
            min: [self.sidebar_width(), 0.],
            max: [1100., 720.],
        };
        let frame = self
            .ui
            .cx
            .update(|cx| workspace.read(cx).panes().frame(whole, 1.));
        frame.panes.into_iter().find(|p| p.0 == pane).unwrap().1
    }

    /// A point of a pane, as parts of its width and height.
    fn within(&mut self, pane: PaneId, x: f32, y: f32) -> Point<Pixels> {
        let r = self.pane_rect(pane);
        let [w, h] = r.size();
        point(px(r.min[0] + w * x), px(r.min[1] + h * y))
    }

    pub fn split_right(&mut self, id: &str) {
        let at = self.center(&tab(id));
        self.right_click_at(at);
        self.choose("tab-menu-split-right");
    }

    fn drag_tab(&mut self, id: &str, to: Point<Pixels>) {
        let from = self.center(&tab(id));
        self.hold(from, to);
        self.release(to);
    }

    fn keys_on_canvas(&mut self, pane: PaneId) -> bool {
        let workspace = self.workspace.clone();
        self.ui
            .cx
            .update_window(self.ui.window, |_, window, cx| {
                let editor = workspace.read(cx).editor_of(pane).unwrap();
                editor.read(cx).is_focused(window, cx)
            })
            .unwrap()
    }

    pub fn canvas<R>(
        &mut self,
        pane: PaneId,
        f: impl FnOnce(&mut Document, &mut editor::session::Session) -> R,
    ) -> R {
        let workspace = self.workspace.clone();
        self.ui.cx.update(|cx| {
            let editor = workspace.read(cx).editor_of(pane).unwrap().clone();
            editor.update(cx, |e, cx| e.edit_canvas(cx, f))
        })
    }

    fn drawn(&mut self, pane: PaneId) -> u32 {
        self.canvas(pane, |d, _| d.layers().iter().map(|l| l.strokes()).sum())
    }

    /// Which `Document` the pane's canvas draws.
    fn document(&mut self, pane: PaneId) -> usize {
        let workspace = self.workspace.clone();
        self.ui.cx.update(|cx| {
            let view = workspace.read(cx).editor_of(pane).unwrap().read(cx).view();
            std::ptr::from_ref(view.document(cx)) as usize
        })
    }
}

fn the_menu_splits_a_tab_off_beside_or_below() {
    let (mut app, ids) = with("panes-menu", 2);
    let [a, b] = [0, 1].map(|i| ids[i].clone());
    app.split_right(&b);
    let panes = app.pane_ids();
    assert_eq!(app.files(), [[a.clone()], [b.clone()]]);
    assert_eq!(app.focused_pane(), panes[1]);
    assert_eq!(app.current_in(panes[0]), Some(a.clone()));
    assert_eq!(app.current_in(panes[1]), Some(b.clone()));
    assert!(
        app.keys_on_canvas(panes[1]),
        "the other pane's read leaves the keys"
    );
    let (left, right) = (app.center(&tab(&a)), app.center(&tab(&b)));
    assert!(left.x < right.x && left.y == right.y);

    // Splitting off a pane's only tab leaves it empty.
    let at = app.center(&tab(&a));
    app.right_click_at(at);
    app.choose("tab-menu-split-down");
    let panes = app.pane_ids();
    assert_eq!(app.files(), [vec![], vec![a.clone()], vec![b]]);
    assert_eq!(app.focused_pane(), panes[1]);
    assert!(app.has("home"));
    assert!(app.pane_rect(panes[0]).max[1] < app.pane_rect(panes[1]).min[1] + 1.);
}

fn a_tab_dragged_to_an_edge_splits_and_to_the_centre_joins() {
    let (mut app, ids) = with("panes-edge", 2);
    let [a, b] = [0, 1].map(|i| ids[i].clone());
    let only = app.pane_ids()[0];
    let below = app.within(only, 0.5, 0.95);
    app.drag_tab(&a, below);
    let panes = app.pane_ids();
    assert_eq!(app.files(), [[b.clone()], [a.clone()]]);
    assert!(app.pane_rect(panes[1]).min[1] > 300.);
    assert_eq!(app.focused_pane(), panes[1]);

    let centre = app.within(panes[0], 0.5, 0.5);
    app.drag_tab(&a, centre);
    assert_eq!(app.files(), [[b.clone(), a.clone()]], "its pane went");
    assert_eq!(app.shown(), Some(a.clone()));
    // A pane's own centre moves the tab to the end.
    let centre = app.within(only, 0.5, 0.5);
    app.drag_tab(&b, centre);
    assert_eq!(app.files(), [[a.clone(), b.clone()]]);

    // Inside a pane the window's edge is still the pane's.
    let edge = point(px(1096.), px(400.));
    app.drag_tab(&a, edge);
    assert_eq!(app.files(), [[b], [a]]);
    assert_eq!(app.windows().len(), 1);
}

fn a_tab_dropped_on_another_bar_lands_at_the_gap() {
    let (mut app, ids) = with("panes-bar", 3);
    let [a, b, c] = [0, 1, 2].map(|i| ids[i].clone());
    app.split_right(&c);
    let before_a = app.ui.get(&tab(&a)).bounds.unwrap();
    let before_a = point(before_a.left() + px(4.), before_a.center().y);

    let from = app.center(&tab(&c));
    app.hold(from, before_a);
    app.ui.press("escape");
    app.release(before_a);
    assert_eq!(app.files().len(), 2, "escaped");

    app.drag_tab(&c, before_a);
    assert_eq!(app.files(), [[c.clone(), a.clone(), b.clone()]]);
    assert_eq!(app.shown(), Some(c.clone()));

    app.split_right(&c);
    let panes = app.pane_ids();
    // Past its last tab, where the bar has no tab under it.
    let end = app.within(panes[1], 0.8, 0.);
    let end = point(end.x, app.center(&tab(&c)).y);
    app.drag_tab(&a, end);
    assert_eq!(app.files(), [vec![b], vec![c, a.clone()]]);
    assert_eq!(app.focused_pane(), panes[1]);
    assert_eq!(app.shown(), Some(a));
}

fn a_file_has_one_tab_and_an_emptied_pane_goes() {
    let (mut app, ids) = with("panes-close", 2);
    let [a, b] = [0, 1].map(|i| ids[i].clone());
    app.split_right(&b);
    let panes = app.pane_ids();
    app.open_note(&a);
    assert_eq!(app.focused_pane(), panes[0]);
    assert_eq!(app.files(), [[a.clone()], [b.clone()]]);
    app.choose("sidebar-search");
    assert_eq!(app.focused_pane(), panes[0], "the sidebar isn't a pane");

    app.choose(&format!("tab-close-{a}"));
    assert_eq!(app.files(), [[b.clone()]]);
    assert_eq!(app.focused_pane(), panes[1]);

    // Cmd+W leaves an empty pane alone, as Tauri does.
    app.split_right(&b);
    let panes = app.pane_ids();
    app.choose("tab-bar-home");
    assert_eq!(app.focused_pane(), panes[0]);
    app.ui.press("secondary-w");
    app.settle();
    assert_eq!(app.files(), [vec![], vec![b]]);
}

fn a_moved_tab_keeps_its_canvas_edits_and_undo() {
    let (mut app, ids) = with("panes-keep", 2);
    let b = ids[1].clone();
    let only = app.pane_ids()[0];
    let (from, to) = (app.within(only, 0.4, 0.4), app.within(only, 0.6, 0.6));
    app.drag(from, to, Modifiers::default());
    assert_eq!(app.drawn(only), 1);
    let document = app.document(only);

    app.split_right(&b);
    let panes = app.pane_ids();
    assert_eq!((app.document(panes[1]), app.drawn(panes[1])), (document, 1));
    let back = app.within(panes[0], 0.5, 0.5);
    app.drag_tab(&b, back);
    assert_eq!((app.document(only), app.drawn(only)), (document, 1));
    app.press("secondary-z");
    assert_eq!(app.drawn(only), 0);
}

fn keys_go_to_the_pane_last_pressed_or_tabbed_into() {
    let (mut app, ids) = with("panes-keys", 2);
    let [a, b] = [0, 1].map(|i| ids[i].clone());
    app.split_right(&b);
    let panes = app.pane_ids();
    let tool = |app: &mut Desk, pane| app.canvas(pane, |_, s| s.tool);

    let at = app.within(panes[0], 0.5, 0.5);
    app.drag(at, at, Modifiers::default());
    assert_eq!(app.focused_pane(), panes[0]);
    app.press("e");
    assert_eq!(tool(&mut app, panes[0]), Tool::Eraser);
    assert_eq!(tool(&mut app, panes[1]), Tool::Pen);

    // The bar counts too.
    let bar = app.within(panes[1], 0.7, 0.);
    let bar = point(bar.x, app.center(&tab(&b)).y);
    app.drag(bar, bar, Modifiers::default());
    assert_eq!(app.focused_pane(), panes[1]);
    assert!(app.keys_on_canvas(panes[1]));
    app.press("h");
    assert_eq!(tool(&mut app, panes[1]), Tool::Highlighter);
    assert_eq!(tool(&mut app, panes[0]), Tool::Eraser);

    // gpui reports focus moving only in the active window.
    app.ui
        .cx
        .update_window(app.ui.window, |_, window, _| window.activate())
        .unwrap();
    app.settle();
    app.ui.focus(&tab(&a));
    app.settle();
    assert_eq!(app.focused_pane(), panes[0]);
    assert_eq!(app.ui.focused(), Some(tab(&a)), "focus stays where it went");
}

fn the_shortcut_closes_the_focused_panes_page_first() {
    let (mut app, ids) = with("panes-page", 2);
    let [a, b] = [0, 1].map(|i| ids[i].clone());
    app.split_right(&b);
    let panes = app.pane_ids();
    app.ui
        .cx
        .update_window(app.ui.window, |_, window, _| window.activate())
        .unwrap();
    app.choose("tab-bar-settings");
    assert!(app.has("settings-pen-barrel"));
    assert_eq!(app.strip().1, Some(a), "only its pane is covered");

    let at = app.within(panes[0], 0.5, 0.5);
    app.drag(at, at, Modifiers::default());
    app.press("secondary-w");
    assert_eq!(app.files(), [[b.clone()]], "the left pane had no page");
    assert!(app.has("settings-pen-barrel"));
    app.press("secondary-w");
    assert!(!app.has("settings-pen-barrel"));
    assert_eq!(app.files(), [[b]]);
    app.press("secondary-w");
    assert_eq!(app.files(), [Vec::<String>::new()]);
}

fn a_delete_collapses_its_pane_and_undo_returns_the_tab() {
    let (mut app, ids) = with("panes-delete", 2);
    let [a, b] = [0, 1].map(|i| ids[i].clone());
    app.split_right(&b);
    app.delete(&b);
    assert_eq!(app.files(), [[a.clone()]]);
    app.undo();
    assert_eq!(app.files(), [[b, a.clone()]]);
    assert_eq!(app.shown(), Some(a), "what is on screen stays");
}

fn a_divider_moves_by_pointer_and_keys() {
    let (mut app, ids) = with("panes-divider", 2);
    app.split_right(&ids[1]);
    let id = app.ui.ids("split-").remove(0);
    let beside = app.sidebar_width();
    let area = 1100. - beside - 1.;
    let line = |app: &mut Desk| app.ui.get(&id).bounds.unwrap().left().as_f32() + 2.;
    assert_eq!(app.ui.get(&id).role, Role::Splitter);
    assert_eq!(app.ui.get(&id).value, Some(50.));

    let from = app.center(&id);
    app.drag(from, from + point(px(80.), px(0.)), Modifiers::default());
    let moved = (area * 0.5 + 80.) / area;
    assert!((line(&mut app) - beside - area * moved).abs() < 1.);

    app.ui.focus(&id);
    for (key, at) in [("end", 85.), ("right", 85.), ("home", 15.), ("right", 20.)] {
        app.press(key);
        let got = app.ui.get(&id).value.unwrap();
        assert!((got - at).abs() < 0.01, "{key}: {got}");
    }

    let at = app.center(&id);
    let button = MouseButton::Left;
    let modifiers = Modifiers::default();
    app.dispatch(vec![
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position: at,
            modifiers,
            click_count: 2,
            first_mouse: false,
        }),
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position: at,
            modifiers,
            click_count: 2,
        }),
    ]);
    app.settle();
    assert_eq!(app.ui.get(&id).value, Some(50.));
}

fn another_repository_goes_back_to_one_empty_pane() {
    let (mut app, ids) = with("panes-switch", 2);
    app.split_right(&ids[1]);
    app.ui.cx.update(|cx| {
        let elsewhere = RepositoryConfig::GitHub {
            owner: "o".into(),
            repo: "r".into(),
            branch: "main".into(),
            credential_id: "none".into(),
        };
        sync::global(cx).update(cx, |s, cx| s.set_config(elsewhere, cx));
    });
    app.settle();
    assert_eq!(app.files(), [Vec::<String>::new()]);
}

fn goldens(dark: bool) {
    let mode = if dark { "dark" } else { "light" };
    let (mut app, ids) = with(&format!("panes-{mode}"), 3);
    if dark {
        app.theme(true);
    }
    app.split_right(&ids[2]);
    app.ui.golden(
        env!("CARGO_MANIFEST_DIR"),
        &format!("panes_{mode}"),
        Bounds::new(point(px(0.), px(0.)), size(px(1100.), px(160.))),
    );
}

fn a_split_looks_right_light() {
    goldens(false);
}

fn a_split_looks_right_dark() {
    goldens(true);
}
