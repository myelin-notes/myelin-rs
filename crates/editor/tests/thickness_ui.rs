use editor::{
    Editor,
    session::{Phase, Session, Tool},
};
use gpui::AppContext as _;
use myelin_core::doc::{Document, ElementHandle};
use ui::testing::{Harness, run};

fn state<R>(ui: &mut Harness, f: impl FnOnce(&mut Document, &mut Session) -> R) -> R {
    let out = ui
        .cx
        .update_window(ui.window, |root, _, cx| {
            let editor = root.downcast::<Editor>().unwrap();
            editor.update(cx, |e, cx| e.edit_canvas(cx, f))
        })
        .unwrap();
    ui.frame();
    out
}

fn ink(d: &Document) -> ElementHandle {
    ElementHandle::Stroke {
        layer: d.layers()[0].id,
        index: 0,
    }
}

fn selected_highlighter_ink_takes_a_thickness_in_one_undo_step() {
    let mut ui = Harness::open(1000., 800., editor::bind_text_input_keys, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    });
    let color = state(&mut ui, |d, s| {
        d.enable_canvas_history();
        s.set_tool(Tool::Highlighter);
        s.pointer(d, 1, Phase::Started, [300., 300.], 0.5, false);
        s.pointer(d, 1, Phase::Ended, [500., 300.], 0.5, false);
        d.canvas_undo_boundary();
        s.set_tool(Tool::Select);
        for phase in [Phase::Started, Phase::Ended] {
            s.pointer(d, 2, phase, [400., 300.], 0.5, false);
        }
        d.display_stroke(d.layers()[0].id, 0)
            .unwrap()
            .samples()
            .next()
            .unwrap()
            .color
    });
    let authored = state(&mut ui, |d, _| d.ink_thickness(&ink(d)).unwrap());

    ui.click("ink-color");
    assert_eq!(ui.get("shape-thickness").label.as_deref(), Some("Stroke"));
    ui.set_value("shape-thickness", 30.);
    ui.set_value("shape-thickness", 40.);
    state(&mut ui, |d, _| {
        assert_eq!(d.ink_thickness(&ink(d)), Some(40.));
        let drawn = d.display_stroke(d.layers()[0].id, 0).unwrap();
        assert_eq!(drawn.samples().next().unwrap().color, color, "translucency");
        assert!(d.canvas_undo(false));
        assert_eq!(d.ink_thickness(&ink(d)), Some(authored));
    });

    state(&mut ui, |d, _| {
        let element = ink(d);
        d.set_locked(&element, true);
    });
    assert!(ui.find("shape-thickness").is_none(), "locked ink");
}

fn main() {
    run(&[(
        "selected_highlighter_ink_takes_a_thickness_in_one_undo_step",
        selected_highlighter_ink_takes_a_thickness_in_one_undo_step,
    )]);
}
