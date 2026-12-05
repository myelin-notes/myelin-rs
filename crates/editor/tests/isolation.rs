use std::time::Duration;

use editor::Editor;
use gpui::AppContext as _;
use ui::testing::{Harness, run};

fn open() -> Harness {
    Harness::open(1100., 720., editor::bind_text_input_keys, |window, cx| cx.new(|cx| Editor::new(window, cx)))
}

fn canvas_renders(ui: &mut Harness) -> u64 {
    ui.cx.update_window(ui.window, |root, _, cx| root.downcast::<Editor>().expect("root view").read(cx).canvas_renders(cx)).expect("window")
}

fn settle(ui: &mut Harness) {
    for _ in 0..100 {
        if ui.advance(Duration::from_millis(50)) == 0 {
            return;
        }
    }
    panic!("animation never settled");
}

fn chrome_animations_leave_the_canvas_alone() {
    let mut ui = open();
    settle(&mut ui);
    let before = canvas_renders(&mut ui);
    ui.hover("tool-2");
    let mut frames = 0;
    for _ in 0..8 {
        frames += ui.advance(Duration::from_millis(20));
    }
    assert!(frames > 0, "hover should start an animation");
    assert_eq!(canvas_renders(&mut ui), before);
    settle(&mut ui);
    assert_eq!(ui.advance(Duration::from_millis(16)), 0);
    assert_eq!(canvas_renders(&mut ui), before);
}

fn canvas_changes_still_rerender_it() {
    let mut ui = open();
    settle(&mut ui);
    let before = canvas_renders(&mut ui);
    ui.click("zoom-lock");
    assert!(canvas_renders(&mut ui) > before);
}

fn main() {
    run(&[("chrome_animations_leave_the_canvas_alone", chrome_animations_leave_the_canvas_alone), ("canvas_changes_still_rerender_it", canvas_changes_still_rerender_it)]);
}
