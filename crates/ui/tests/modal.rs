use std::{cell::RefCell, rc::Rc};

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, Render, Role,
    Window, div, prelude::*,
};
use gpui_elements::editable_text::actions::{DEFAULT_INPUT_CONTEXT, default_bindings};
use ui::{
    Theme,
    color_picker::ColorPicker,
    testing::{Harness, run},
};

type Slot = Rc<RefCell<Option<Entity<ColorPicker>>>>;

fn picker(slot: &Slot, cx: &mut gpui::App) -> Entity<ColorPicker> {
    let p = ColorPicker::new("picker", [10., 0.5, 0.5], cx);
    *slot.borrow_mut() = Some(p.clone());
    p
}

fn hex_field(ui: &mut Harness, slot: &Slot) -> FocusHandle {
    let p = slot.borrow().clone().expect("picker");
    ui.cx.update(|cx| p.focus_handle(cx))
}

struct Host {
    open: bool,
    picker: Entity<ColorPicker>,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        let me = cx.entity();
        let close = move |_: &mut Window, cx: &mut gpui::App| {
            me.update(cx, |this, cx| {
                this.open = false;
                cx.notify();
            })
        };
        let trigger = ui::focusable(
            ui::named(div(), Role::Button, "trigger", "Open")
                .track_focus(&ui::focus_handle(&"trigger".into(), cx)),
            &th,
        )
        .child("Open")
        .on_click(cx.listener(|this, _, _, cx| {
            this.open = true;
            cx.notify();
        }));
        let modal = ui::presence("presence", self.open, &th, window, cx, |phase| {
            ui::controls::modal(
                &th,
                "dialog",
                "Colour",
                self.picker.clone(),
                close.clone(),
                close.clone(),
                &phase,
                cx,
            )
            .into_any_element()
        });
        div().size_full().child(trigger).children(modal)
    }
}

fn closing_a_modal_gives_focus_back_to_what_opened_it() {
    let slot = Slot::default();
    let s = slot.clone();
    let mut ui = Harness::open(
        600.,
        600.,
        |_| {},
        move |_, cx| {
            cx.new(|cx| Host {
                open: false,
                picker: picker(&s, cx),
            })
        },
    );
    let hex = hex_field(&mut ui, &slot);
    ui.focus("trigger");
    ui.press("enter");
    ui.advance(std::time::Duration::from_millis(50));
    ui.advance(std::time::Duration::from_millis(50));
    assert!(
        ui.has_focus(&hex),
        "the field inside took focus, which must not count as the opener"
    );
    ui.press("escape");
    assert_eq!(ui.focused().as_deref(), Some("trigger"));
    slot.take();
}

struct Bare {
    picker: Entity<ColorPicker>,
}

impl Render for Bare {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = Theme::get(cx);
        div()
            .child(self.picker.clone())
            .child(ui::button("after", "After", false, &th))
    }
}

fn tab_leaves_a_single_line_field() {
    let slot = Slot::default();
    let s = slot.clone();
    let mut ui = Harness::open(
        600.,
        600.,
        |cx| cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT))),
        move |_, cx| {
            cx.new(|cx| Bare {
                picker: picker(&s, cx),
            })
        },
    );
    let hex = hex_field(&mut ui, &slot);
    ui.focus("picker.hue");
    ui.press("tab");
    assert!(ui.has_focus(&hex));
    ui.press("tab");
    assert_eq!(
        ui.focused().as_deref(),
        Some("picker.preview"),
        "Tab inserted a tab character instead of moving on"
    );
    ui.press("shift-tab");
    assert!(ui.has_focus(&hex));
    slot.take();
}

fn main() {
    run(&[
        (
            "closing_a_modal_gives_focus_back_to_what_opened_it",
            closing_a_modal_gives_focus_back_to_what_opened_it,
        ),
        (
            "tab_leaves_a_single_line_field",
            tab_leaves_a_single_line_field,
        ),
    ]);
}
