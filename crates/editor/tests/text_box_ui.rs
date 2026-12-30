//! A styled text box while it is being typed into: the caret sits on the box's own rows, at any run size.
use editor::{Editor, session::Session};
use gpui::{
    AppContext as _, EntityInputHandler as _, Modifiers, MouseButton, PlatformInput, point, px,
};
use gpui_elements::editable_text::EditableTextState;
use myelin_core::{
    block::{BlockId, BlockKind},
    doc::Document,
    node::MarkEdit,
};
use ui::testing::{Harness, run};

const X: f32 = 100.0;
const Y: f32 = 100.0;

fn redraw(ui: &mut Harness) {
    ui.cx.run_until_parked();
    ui.frame();
    ui.frame();
}

fn edit<R>(ui: &mut Harness, f: impl FnOnce(&mut Document, &mut Session) -> R) -> R {
    let out = ui
        .cx
        .update_window(ui.window, |root, _, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |ed, cx| ed.edit_canvas(cx, f))
        })
        .expect("window");
    redraw(ui);
    out
}

fn input<R>(
    ui: &mut Harness,
    f: impl FnOnce(
        &mut EditableTextState,
        &mut gpui::Window,
        &mut gpui::Context<EditableTextState>,
    ) -> R,
) -> R {
    let out = ui
        .cx
        .update_window(ui.window, |root, window, cx| {
            let editor = root.downcast::<Editor>().expect("root view");
            let state = editor.read(cx).text_input(cx).expect("an open input");
            state.update(cx, |s, cx| f(s, window, cx))
        })
        .expect("window");
    redraw(ui);
    out
}

/// A box of `text` in `w` units with `big` set in size 48 over the box's 16, opened for typing at `zoom`.
fn open(text: &str, w: f32, big: std::ops::Range<usize>, zoom: f32) -> (Harness, BlockId) {
    let mut ui = Harness::open(1100., 720., editor::bind_text_input_keys, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    });
    ui.cx
        .update_window(ui.window, |root, window, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .update(cx, |ed, cx| ed.use_headless_page_ui(window, cx));
        })
        .expect("window");
    let id = edit(&mut ui, |doc, session| {
        session.camera.zoom = zoom;
        let layer = doc.add_layer();
        let kind = BlockKind::Text {
            text: text.into(),
            size: 16.0,
            color: 0,
        };
        let id = doc
            .add_block(layer, [X, Y, w, 20.0], kind)
            .expect("text box");
        doc.format_text_block(id, big, &MarkEdit::Size(Some(48)));
        session.set_editing(doc, Some(id));
        id
    });
    redraw(&mut ui);
    (ui, id)
}

/// The window point of a world point.
fn screen(ui: &mut Harness, p: [f32; 2]) -> gpui::Point<gpui::Pixels> {
    edit(ui, |_, s| {
        let (o, z) = (s.camera.offset, s.camera.zoom);
        point(px((p[0] + o[0]) * z), px((p[1] + o[1]) * z))
    })
}

fn click(ui: &mut Harness, p: [f32; 2], extend: bool) {
    let position = screen(ui, p);
    let modifiers = Modifiers {
        shift: extend,
        ..Modifiers::default()
    };
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: 1,
                }),
                cx,
            );
        })
        .expect("window");
    redraw(ui);
}

fn selected(ui: &mut Harness) -> std::ops::Range<usize> {
    input(ui, |s, _, _| s.selected_byte_range())
}

/// The window rect of an empty range, which is where the IME candidates go.
fn caret(ui: &mut Harness, at: usize) -> gpui::Bounds<gpui::Pixels> {
    input(ui, |s, window, cx| {
        let at = s.as_str()[..at].encode_utf16().count();
        s.bounds_for_range(at..at, Default::default(), window, cx)
            .expect("caret bounds")
    })
}

// Rows: "big" at 48 is 62.4 tall, the plain row under it 20.8.
fn a_click_lands_on_the_row_that_is_drawn_under_it() {
    for zoom in [1.0, 2.0] {
        let (mut ui, _) = open("big\nsecond line", 400.0, 0..3, zoom);
        click(&mut ui, [X + 1.0, Y + 55.0], false);
        assert_eq!(selected(&mut ui), 0..0, "still the tall first row");
        click(&mut ui, [X + 1.0, Y + 72.0], false);
        assert_eq!(selected(&mut ui), 4..4, "the second row");
        let (first, second) = (caret(&mut ui, 0), caret(&mut ui, 4));
        let dy = (second.origin.y - first.origin.y).as_f32();
        assert!((dy - 62.4 * zoom).abs() < 1.0, "row two at {dy}");
        // A tall run also sets where the caret goes sideways.
        let wide = (caret(&mut ui, 3).origin.x - first.origin.x).as_f32();
        let narrow = (caret(&mut ui, 7).origin.x - second.origin.x).as_f32();
        assert!(wide > 2.0 * narrow, "{wide} against {narrow}");
    }
}

fn arrows_and_shift_click_cross_rows_of_different_heights() {
    let (mut ui, id) = open("big\nsecond line", 400.0, 0..3, 1.0);
    click(&mut ui, [X + 1.0, Y + 20.0], false);
    ui.press("down");
    assert_eq!(selected(&mut ui), 4..4);
    ui.press("up");
    assert_eq!(selected(&mut ui), 0..0);
    click(&mut ui, [X + 399.0, Y + 72.0], true);
    assert_eq!(selected(&mut ui), 0..15);
    ui.press("cmd-b");
    let runs = edit(&mut ui, |doc, _| doc.text_block_runs(id).expect("runs"));
    assert!(runs.iter().all(|(_, m)| m.bold), "{runs:?}");

    // The field's own key for copying.
    let binds = serde_json::json!({"editor:italic": {"key": "c", "mod": true}});
    ui.cx
        .update(|cx| cx.set_global(editor::Keybinds::from_json(&binds)));
    ui.press("secondary-c");
    let runs = edit(&mut ui, |doc, _| doc.text_block_runs(id).expect("runs"));
    assert!(runs.iter().all(|(_, m)| m.italic), "{runs:?}");
}

fn a_large_run_wraps_the_input_where_it_wraps_the_box() {
    let (mut ui, id) = open("aaaa bbbb cccc", 200.0, 0..9, 1.0);
    let rows = [0, 5, 10].map(|at| caret(&mut ui, at).origin);
    assert!(rows[1].y > rows[0].y, "the large words wrap: {rows:?}");
    assert_eq!(rows[2].y, rows[1].y, "{rows:?}");
    click(&mut ui, [X + 1.0, Y + 63.0], false);
    assert_eq!(selected(&mut ui), 5..5);
    ui.press("x");
    let text = edit(&mut ui, |doc, _| {
        match &doc.find_block(id).unwrap().1.kind {
            BlockKind::Text { text, .. } => text.clone(),
            k => panic!("{k:?}"),
        }
    });
    assert_eq!(text, "aaaa xbbbb cccc");
}

fn composition_is_placed_in_a_styled_box_and_commits() {
    let (mut ui, id) = open("big\nsecond", 400.0, 0..3, 1.0);
    click(&mut ui, [X + 1.0, Y + 72.0], false);
    input(&mut ui, |s, window, cx| {
        s.replace_and_mark_text_in_range(None, "にほん", None, window, cx)
    });
    assert!(input(&mut ui, |s, window, cx| s.marked_text_range(window, cx)).is_some());
    let second = caret(&mut ui, 4);
    let first = caret(&mut ui, 0);
    assert!((second.origin.y - first.origin.y).as_f32() > 60.0);
    input(&mut ui, |s, window, cx| {
        s.replace_text_in_range(None, "日本", window, cx)
    });
    let (text, runs) = edit(&mut ui, |doc, _| {
        let BlockKind::Text { text, .. } = &doc.find_block(id).unwrap().1.kind else {
            unreachable!()
        };
        (text.clone(), doc.text_block_runs(id).expect("runs"))
    });
    assert_eq!(text, "big\n日本second");
    assert_eq!(runs[0].0, "big");
    assert_eq!(runs[0].1.extra().size, Some(48));
}

fn an_emptied_box_still_has_a_caret() {
    let (mut ui, id) = open("a", 200.0, 0..1, 1.0);
    ui.press("backspace");
    assert_eq!(selected(&mut ui), 0..0);
    assert_eq!(caret(&mut ui, 0).origin, gpui::Point::default());
    click(&mut ui, [X + 50.0, Y + 5.0], false);
    ui.press("z");
    assert_eq!(
        edit(&mut ui, |doc, _| doc.text_block_runs(id)).unwrap()[0].0,
        "z"
    );
}

fn main() {
    run(&[
        (
            "a_click_lands_on_the_row_that_is_drawn_under_it",
            a_click_lands_on_the_row_that_is_drawn_under_it,
        ),
        (
            "arrows_and_shift_click_cross_rows_of_different_heights",
            arrows_and_shift_click_cross_rows_of_different_heights,
        ),
        (
            "a_large_run_wraps_the_input_where_it_wraps_the_box",
            a_large_run_wraps_the_input_where_it_wraps_the_box,
        ),
        (
            "composition_is_placed_in_a_styled_box_and_commits",
            composition_is_placed_in_a_styled_box_and_commits,
        ),
        (
            "an_emptied_box_still_has_a_caret",
            an_emptied_box_still_has_a_caret,
        ),
    ]);
}
