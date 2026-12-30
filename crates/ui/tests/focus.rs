use std::{cell::RefCell, rc::Rc};

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, IntoElement, Render, Role, Window, div,
    prelude::*,
};
use ui::{
    Theme,
    testing::{Harness, run},
};

type Seen = Rc<RefCell<[Option<FocusHandle>; 2]>>;

struct Pane {
    at: usize,
    seen: Seen,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let handle = ui::focus_handle(&"go".into(), cx);
        self.seen.borrow_mut()[self.at] = Some(handle.clone());
        ui::focusable(
            ui::named(div(), Role::Button, "go", "Go").track_focus(&handle),
            &th,
        )
        .child("Go")
    }
}

struct Panes {
    panes: [Entity<Pane>; 2],
    focused: usize,
}

impl Render for Panes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.panes.iter().enumerate().map(|(i, pane)| {
            // Scope 0 is the focused pane's; an unfocused pane's is its own number.
            let scope = if i == self.focused { 0 } else { i as u64 + 1 };
            div()
                .id(("pane", i))
                .child(ui::focus_scope(scope, pane.clone()))
        }))
    }
}

fn each_pane_has_its_own_handles_and_keeps_them_across_a_focus_change() {
    let seen = Seen::default();
    let mut slot = None;
    let mut ui = Harness::open(
        200.,
        200.,
        |_| {},
        |_, cx| {
            let panes = [0, 1].map(|at| {
                let seen = seen.clone();
                cx.new(|_| Pane { at, seen })
            });
            let root = cx.new(|_| Panes { panes, focused: 0 });
            slot = Some(root.clone());
            root
        },
    );
    let root = slot.expect("root");
    let handles = |seen: &Seen| seen.borrow().clone().map(|h| h.expect("rendered"));
    let [first, second] = handles(&seen);
    assert!(first != second);

    ui.press("tab");
    assert!(ui.has_focus(&first));
    ui.press("tab");
    assert!(ui.has_focus(&second));

    ui.cx.update(|cx| {
        root.update(cx, |p, cx| {
            ui::swap_focus_scope(1, 2, cx);
            p.focused = 1;
            cx.notify();
        })
    });
    ui.frame();
    assert!(handles(&seen) == [first, second.clone()]);
    assert!(ui.has_focus(&second));
    drop((root, seen));
}

fn main() {
    run(&[(
        "each_pane_has_its_own_handles_and_keeps_them_across_a_focus_change",
        each_pane_has_its_own_handles_and_keeps_them_across_a_focus_change,
    )]);
}
