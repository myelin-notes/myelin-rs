use std::{cell::Cell, rc::Rc, time::Duration};

use gpui::{AppContext as _, Context, IntoElement, Render, Window, div, prelude::*};
use ui::{
    icons,
    testing::{Harness, run},
};

struct Host;

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(ui::toasts(window, cx))
    }
}

fn plain_toasts_expire_but_errors_and_actions_wait_for_the_user() {
    let ran = Rc::new(Cell::new(false));
    let r = ran.clone();
    let mut ui = Harness::open(600., 400., |_| {}, |_, cx| cx.new(|_| Host));
    ui.cx.update(|cx| {
        ui::toast("Saved", icons::CHECK, cx);
        ui::toast_error("Failed", cx);
        ui::toast_action("Deleted", icons::TRASH, "Undo", move |_, _| r.set(true), cx);
    });
    ui.frame();
    let has_saved = |ui: &mut Harness| ui.find("toast-0").is_some();
    assert!(has_saved(&mut ui));
    assert_eq!(
        ui.ids("toast-close").len(),
        2,
        "only sticky toasts get a close button"
    );
    ui.advance(Duration::from_millis(3300));
    assert_eq!(ui.ids("toast-close").len(), 2, "a sticky toast expired");
    assert_eq!(ui.ids("toast-action").len(), 1);
    assert!(!has_saved(&mut ui), "the plain toast outlived its timer");
    let action = ui.ids("toast-action").remove(0);
    ui.click(&action);
    ui.frame();
    assert!(ran.get());
    assert_eq!(
        ui.ids("toast-close").len(),
        1,
        "acting on a toast should dismiss it"
    );
    let close = ui.ids("toast-close").remove(0);
    ui.click(&close);
    ui.frame();
    assert!(ui.ids("toast-close").is_empty());
}

fn main() {
    run(&[(
        "plain_toasts_expire_but_errors_and_actions_wait_for_the_user",
        plain_toasts_expire_but_errors_and_actions_wait_for_the_user,
    )]);
}
