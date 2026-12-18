use gpui::{
    AppContext as _, Context, ElementId, IntoElement, Render, Role, Window, div, prelude::*,
};
use ui::{
    Theme, icons,
    testing::{Harness, run},
};

const FRUIT: [&str; 3] = ["apple", "banana", "cherry"];

struct Picker {
    open: bool,
}

impl Picker {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        ui::focus(&"trigger".into(), window, cx);
        cx.notify();
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let trigger = ui::focusable(
            ui::named(div(), Role::Button, "trigger", "Fruit")
                .track_focus(&ui::focus_handle(&"trigger".into(), cx)),
            &th,
        )
        .child("Fruit")
        .on_click(cx.listener(|this, _, window, cx| {
            this.open = true;
            ui::focus(&"apple".into(), window, cx);
            cx.notify();
        }));
        let items: Vec<_> = FRUIT
            .iter()
            .map(|&name| {
                ui::menu_item(name, icons::PLUS, name, &th, cx)
                    .on_click(cx.listener(move |this, _, window, cx| this.close(window, cx)))
            })
            .collect();
        let entries = FRUIT
            .iter()
            .map(|&n| (ElementId::from(n), n.into()))
            .collect();
        let me = cx.entity();
        let menu = ui::menu_nav(
            ui::menu(&th).id("menu").children(items),
            "menu".into(),
            entries,
            cx,
            move |window, cx| me.update(cx, |this, cx| this.close(window, cx)),
        );
        div()
            .flex()
            .flex_col()
            .child(trigger)
            .children(self.open.then_some(menu))
    }
}

fn keys_open_walk_choose_and_close_a_menu() {
    let mut ui = Harness::open(
        400.,
        400.,
        |_| {},
        |_, cx| cx.new(|_| Picker { open: false }),
    );
    ui.focus("trigger");
    ui.press("enter");
    assert_eq!(ui.focused().as_deref(), Some("apple"));

    ui.press("down");
    assert_eq!(ui.focused().as_deref(), Some("banana"));
    ui.press("end");
    assert_eq!(ui.focused().as_deref(), Some("cherry"));
    ui.press("down");
    assert_eq!(ui.focused().as_deref(), Some("apple"), "wraps");
    ui.press("c");
    assert_eq!(ui.focused().as_deref(), Some("cherry"), "type-ahead");

    ui.press("space");
    assert!(ui.find("menu").is_none());
    assert_eq!(ui.focused().as_deref(), Some("trigger"));

    ui.press("enter");
    ui.press("up");
    assert_eq!(ui.focused().as_deref(), Some("cherry"));
    ui.press("escape");
    assert!(ui.find("menu").is_none());
    assert_eq!(ui.focused().as_deref(), Some("trigger"));
}

fn main() {
    run(&[(
        "keys_open_walk_choose_and_close_a_menu",
        keys_open_walk_choose_and_close_a_menu,
    )]);
}
