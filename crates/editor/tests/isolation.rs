use std::{cell::Cell, rc::Rc, time::Duration};

use editor::Editor;
use gpui::{AppContext as _, Context, IntoElement, Render, Window, div, prelude::*};
use ui::{
    Theme,
    testing::{Harness, Role, run},
};

fn open() -> Harness {
    Harness::open(1100., 720., editor::bind_text_input_keys, |window, cx| {
        cx.new(|cx| Editor::new(window, cx))
    })
}

fn canvas_renders(ui: &mut Harness) -> u64 {
    ui.cx
        .update_window(ui.window, |root, _, cx| {
            root.downcast::<Editor>()
                .expect("root view")
                .read(cx)
                .canvas_renders(cx)
        })
        .expect("window")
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

fn open_modal_and_close_it_without_touching_the_canvas() {
    let mut ui = open();
    ui.click("tool-1");
    ui.click("tool-0");
    ui.click("tool-0");
    settle(&mut ui);
    ui.click("pen-color-add");
    assert!(ui.find("pen-color-modal.panel").is_some());
    // Focus moves into the dialog a frame after it opens, which is the canvas losing it.
    ui.advance(Duration::ZERO);
    let before = canvas_renders(&mut ui);
    let mut frames = 0;
    for _ in 0..8 {
        frames += ui.advance(Duration::from_millis(20));
    }
    assert!(frames > 0, "the modal should fade in");
    assert_eq!(canvas_renders(&mut ui), before);
    ui.click("pen-color-cancel");
    assert!(
        ui.get("pen-color-presence").hidden,
        "an exiting modal is hidden from assistive tech"
    );
    let before = canvas_renders(&mut ui);
    assert!(
        ui.advance(Duration::from_millis(20)) > 0,
        "the modal should fade out"
    );
    settle(&mut ui);
    assert!(ui.find("pen-color-modal.panel").is_none());
    assert_eq!(canvas_renders(&mut ui), before);
}

struct Probe {
    open: bool,
    builds: Rc<Cell<u32>>,
}

impl Render for Probe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let builds = self.builds.clone();
        div().size_full().children(ui::presence(
            "probe",
            self.open,
            &th,
            window,
            cx,
            move |_| {
                builds.set(builds.get() + 1);
                ui::named(div(), Role::Button, "child", "Child").into_any_element()
            },
        ))
    }
}

fn presence_stays_mounted_until_the_exit_settles() {
    let builds = Rc::new(Cell::new(0));
    let b = builds.clone();
    let mut ui = Harness::open(
        200.,
        200.,
        |_| {},
        move |_, cx| {
            cx.new(|_| Probe {
                open: false,
                builds: b,
            })
        },
    );
    let toggle = |ui: &mut Harness, open: bool| {
        ui.cx
            .update_window(ui.window, |root, _, cx| {
                root.downcast::<Probe>()
                    .expect("probe")
                    .update(cx, |p, cx| {
                        p.open = open;
                        cx.notify();
                    })
            })
            .expect("window");
        ui.frame();
    };
    assert_eq!(builds.get(), 0, "closed and never opened: nothing mounted");
    toggle(&mut ui, true);
    assert!(ui.find("child").is_some());
    settle(&mut ui);
    toggle(&mut ui, false);
    assert!(
        ui.get("probe").hidden,
        "exiting content is hidden from assistive tech"
    );
    let at_close = builds.get();
    assert!(ui.advance(Duration::from_millis(20)) > 0);
    assert!(builds.get() > at_close, "still mounted mid-exit");
    settle(&mut ui);
    let settled = builds.get();
    assert_eq!(ui.advance(Duration::from_millis(16)), 0);
    assert_eq!(builds.get(), settled, "unmounted once settled");
}

fn main() {
    run(&[
        (
            "chrome_animations_leave_the_canvas_alone",
            chrome_animations_leave_the_canvas_alone,
        ),
        (
            "canvas_changes_still_rerender_it",
            canvas_changes_still_rerender_it,
        ),
        (
            "open_modal_and_close_it_without_touching_the_canvas",
            open_modal_and_close_it_without_touching_the_canvas,
        ),
        (
            "presence_stays_mounted_until_the_exit_settles",
            presence_stays_mounted_until_the_exit_settles,
        ),
    ]);
}
