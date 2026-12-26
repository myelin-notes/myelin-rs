use editor::{Editor, session::Session};
use gpui::{AppContext as _, Modifiers, MouseButton, PlatformInput, Role, point, px};
use myelin_core::{
    block::{BlockId, BlockKind, Page},
    doc::Document,
    node::Kind,
};
use ui::testing::{Harness, run};

fn redraw(ui: &mut Harness) {
    ui.cx.run_until_parked();
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx)
        })
        .expect("window");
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

fn send(ui: &mut Harness, event: PlatformInput) {
    ui.cx
        .update_window(ui.window, |_, window, cx| {
            window.dispatch_event(event, cx);
        })
        .expect("window");
    redraw(ui);
}

fn ratios(ui: &mut Harness, id: BlockId) -> Vec<f64> {
    edit(ui, |doc, _| match &doc.nodes(id)[0].kind {
        Kind::Table(t) => t.ratios.clone(),
        k => panic!("{k:?}"),
    })
}

fn a_column_boundary_is_a_named_control_that_the_mouse_drags() {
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
    let page = edit(&mut ui, |doc, _| {
        let layer = doc.add_layer();
        let page = doc
            .add_block(
                layer,
                [40.0, 40.0, 600.0, 400.0],
                BlockKind::Page(Page::custom()),
            )
            .expect("page");
        doc.insert_table(page, 0, 2, 2).expect("table");
        page
    });
    edit(&mut ui, |doc, session| session.set_editing(doc, Some(page)));
    redraw(&mut ui);
    let handle = ui.get("column-resize-0-0");
    assert_eq!(handle.role, Role::Splitter);
    assert_eq!(handle.label.as_deref(), Some("Resize column"));
    let from = handle.bounds.expect("bounds").center();
    let to = point(from.x + px(60.0), from.y);
    let modifiers = Modifiers::default();
    send(
        &mut ui,
        PlatformInput::MouseDown(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
    );
    send(
        &mut ui,
        PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position: to,
            pressed_button: Some(MouseButton::Left),
            modifiers,
        }),
    );
    send(
        &mut ui,
        PlatformInput::MouseUp(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: to,
            modifiers,
            click_count: 1,
        }),
    );
    let after = ratios(&mut ui, page);
    assert!(after.len() == 2 && after[0] > 0.55, "{after:?}");
    let moved = ui.get("column-resize-0-0").bounds.expect("bounds").center();
    assert!((moved.x - to.x).abs() < px(2.0), "{moved:?} {to:?}");
}

fn main() {
    run(&[(
        "a_column_boundary_is_a_named_control_that_the_mouse_drags",
        a_column_boundary_is_a_named_control_that_the_mouse_drags,
    )]);
}
