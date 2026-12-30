//! The Keybinds section of the settings page.

use editor::keybinds::{Action, Combo, Group, Keybinds};
use gpui::{
    App, Context, DispatchPhase, Div, FocusHandle, HitboxBehavior, IntoElement, MouseDownEvent,
    Render, Role, SharedString, Stateful, Subscription, Window, canvas, div, prelude::*, px,
};
use ui::{ButtonVariant, Layout, Theme, icon, icons};

use crate::prefs::edit_keybinds;

/// The row waiting for a key.
struct Capture {
    action: Action,
    _keys: Subscription,
    _blur: Subscription,
}

#[derive(Default)]
pub struct KeybindsView {
    capture: Option<Capture>,
}

impl KeybindsView {
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.capture.take().is_some() {
            cx.notify();
        }
    }

    fn start(
        &mut self,
        action: Action,
        row: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(row, cx);
        let me = cx.weak_entity();
        // Ahead of every binding, so a combo that already does something can be taken.
        let keys = cx.intercept_keystrokes(move |e, _, cx| {
            cx.stop_propagation();
            me.update(cx, |this, cx| match e.keystroke.key.as_str() {
                "escape" => this.cancel(cx),
                "shift" | "control" | "alt" | "platform" | "function" | "capslock" => {}
                _ => this.captured((&e.keystroke).into(), cx),
            })
            .ok();
        });
        // The window losing focus counts too.
        let blur = cx.on_focus_out(row, window, |this, _, _, cx| this.cancel(cx));
        self.capture = Some(Capture {
            action,
            _keys: keys,
            _blur: blur,
        });
        cx.notify();
    }

    fn captured(&mut self, combo: Combo, cx: &mut Context<Self>) {
        if Keybinds::is_locked(&combo) {
            return;
        }
        if let Some(capture) = self.capture.take() {
            edit_keybinds(cx, |k| k.rebind(capture.action, combo));
        }
    }

    /// Takes presses anywhere in the window while `action` waits: other buttons bind, and a left press elsewhere gives up.
    fn mouse_capture(action: Action, cx: &Context<Self>) -> impl IntoElement {
        let me = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, row, window, _| {
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let combo =
                        Combo::mouse(e.button, &e.modifiers).filter(|_| action.takes_mouse());
                    me.update(cx, |this, cx| match combo {
                        Some(combo) => {
                            cx.stop_propagation();
                            this.captured(combo, cx)
                        }
                        None if !row.is_hovered(window) => this.cancel(cx),
                        None => {}
                    })
                    .ok();
                });
            },
        )
        .absolute()
        .inset_0()
    }

    fn row(
        &self,
        action: Action,
        th: &Theme,
        layout: Layout,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let capturing = self.capture.as_ref().is_some_and(|c| c.action == action);
        let text = |part| copy(action, part, cx);
        let (label, description) = (text("label"), text("description"));
        let combo = Keybinds::get(cx).combo(action);
        let (value, control) = if capturing {
            let prompt = if action.takes_mouse() {
                ui::t!(cx, settings.keybinds.pressKeyOrButton)
            } else {
                ui::t!(cx, settings.keybinds.pressKey)
            };
            let look = &th.recipes.button.variant(ButtonVariant::Default).rest;
            let waiting = th
                .look(div().px(px(10.)).py(px(4.)), look)
                .child(prompt.clone());
            (prompt, waiting)
        } else {
            let caps = combo.parts().into_iter().map(|part| {
                // The mono font squeezes these into a letter's width.
                let symbol = matches!(&*part, "⌘" | "⇧" | "⌥");
                th.look(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .min_w(px(24.))
                        .h(px(22.))
                        .px(px(6.)),
                    &th.recipes.kbd,
                )
                .when(symbol, |d| {
                    d.font_family(".SystemUIFont").text_size(px(13.))
                })
                .child(part)
            });
            (
                combo.label(),
                div().flex().items_center().gap(px(4.)).children(caps),
            )
        };
        let id = SharedString::from(format!("settings-keybind-{}", action.id()));
        let handle = ui::focus_handle(&id.clone().into(), cx);
        let p = &th.tokens.palette;
        let tile = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(32.))
            .rounded(px(8.))
            .bg(p.control)
            .child(icon(glyph(action), px(16.), p.fg_soft));
        let text =
            ui::controls::setting_row(th, layout, label.clone(), Some(description), control)
                .flex_1()
                .min_w_0()
                .pl(px(12.));
        let row = div()
            .flex()
            .items_center()
            .pl(th.space(layout).pad + px(2.))
            .child(tile)
            .child(text);
        let row = ui::named(
            row.relative(),
            Role::Button,
            id,
            format!("{label}: {value}"),
        );
        let row = ui::focusable(row.track_focus(&handle), th);
        if capturing {
            return row.child(Self::mouse_capture(action, cx));
        }
        let (hover, snappy) = (th.tokens.palette.hover, th.tokens.motion.snappy.clone());
        row.cursor_pointer()
            .hover_style(move |s| s.bg(hover))
            .transitions(move |t| t.bg(snappy))
            .on_click(
                cx.listener(move |this, _, window, cx| this.start(action, &handle, window, cx)),
            )
    }
}

fn glyph(action: Action) -> &'static str {
    match action {
        Action::Find => icons::SEARCH,
        Action::Pan => icons::PAN,
        Action::Delete => icons::TRASH,
        Action::Select => icons::POINTER,
        Action::Pen => icons::PEN_TOOL,
        Action::Highlighter => icons::HIGHLIGHTER,
        Action::Eraser => icons::ERASER,
        Action::Text => icons::TEXT,
        Action::Flag => icons::FLAG,
        Action::InsertPage => icons::SQUARE,
        Action::InsertEmbed => icons::IMAGE,
        Action::Bold => icons::BOLD,
        Action::Italic => icons::ITALIC,
        Action::Underline => icons::UNDERLINE,
        Action::Strikethrough => icons::STRIKETHROUGH,
        Action::Code => icons::CODE,
        // Tauri has none for the flag steps either; the rest aren't listed.
        Action::PreviousFlag
        | Action::NextFlag
        | Action::CloseTab
        | Action::Undo
        | Action::Redo
        | Action::SelectAll => icons::KEYBOARD,
    }
}

fn copy(action: Action, part: &str, cx: &App) -> SharedString {
    let id = action.id();
    ui::i18n::lookup(cx, &format!("settings.keybinds.actions.{id}.{part}"))
}

pub fn reset_all(th: &Theme, cx: &App) -> Stateful<Div> {
    let on = Keybinds::get(cx).is_rebound();
    let p = &th.tokens.palette;
    let (fg, hover) = (p.fg, p.hover);
    let label = ui::t!(cx, settings.keybinds.resetAll);
    let button = ui::named(
        div(),
        Role::Button,
        "settings-keybinds-reset",
        label.clone(),
    )
    .flex()
    .items_center()
    .gap(px(6.))
    .px(px(10.))
    .py(px(6.))
    .rounded(px(8.))
    .border_1()
    .border_color(p.border_strong)
    .child(icon(icons::RESET, px(12.), p.muted))
    .child(th.text(div(), &th.recipes.text.muted).child(label));
    if !on {
        return button.aria_disabled(true).opacity(0.4);
    }
    ui::focusable(button, th)
        .cursor_pointer()
        .hover_style(move |s| s.bg(hover).text_color(fg))
        .on_click(|_, _, cx| edit_keybinds(cx, Keybinds::reset))
}

impl Render for KeybindsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (th, layout) = (Theme::get(cx), Layout::get(cx));
        let groups = [
            (
                Group::Canvas,
                ui::t!(cx, settings.keybinds.categories.canvas),
            ),
            (Group::Text, ui::t!(cx, settings.keybinds.categories.editor)),
        ];
        let groups = groups
            .into_iter()
            .map(|(group, title)| {
                let actions: Vec<_> = group.actions().collect();
                let last = actions.len() - 1;
                let rows: Vec<_> = actions
                    .iter()
                    .enumerate()
                    .map(|(i, &a)| {
                        ui::controls::group_ends(
                            self.row(a, &th, layout, cx),
                            &th,
                            i == 0,
                            i == last,
                        )
                    })
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(th.text(div(), &th.recipes.text.eyebrow).child(title))
                    .child(ui::controls::setting_group(&th, rows))
            })
            .collect::<Vec<_>>();
        div().flex().flex_col().gap(px(24.)).children(groups)
    }
}
