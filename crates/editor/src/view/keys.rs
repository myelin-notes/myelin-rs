use gpui::{Context, KeyDownEvent, Keystroke, ModifiersChangedEvent, Window};

use myelin_core::node::MarkEdit;

use super::{CanvasEvent, CanvasView};
use crate::{
    blocks::page::PageRenderer,
    keybinds::{Action, Combo, Keybinds},
};

impl CanvasView {
    pub(super) fn key_released(&mut self, up: &Combo, cx: &mut Context<Self>) {
        if self.pan_hold.as_ref().is_some_and(|c| c.key == up.key) {
            self.release_pan(cx);
        }
    }

    pub(super) fn release_pan(&mut self, cx: &mut Context<Self>) {
        if self.pan_hold.take().is_some() {
            cx.notify();
        }
    }

    /// macOS reports no key-up while Command is down.
    pub(super) fn modifiers_changed(
        &mut self,
        e: &ModifiersChangedEvent,
        cx: &mut Context<Self>,
    ) {
        let held = |c: &Combo| c.held_by(&e.modifiers);
        if !self.pan_hold.as_ref().is_none_or(held) {
            self.release_pan(cx);
        }
    }

    fn page(&self) -> Option<&PageRenderer> {
        self.gpu
            .as_ref()
            .map(|g| &g.page)
            .or(self.headless_page.as_ref())
    }

    /// No text is being edited, so plain keys are the canvas's.
    fn keys_free(&self) -> bool {
        !self.page().is_some_and(|p| p.chrome.typing()) && self.session.editing().is_none()
    }

    /// Runs every action bound to `press`; false when none was.
    pub(super) fn run_bound(&mut self, press: &Combo, cx: &mut Context<Self>) -> bool {
        let bound: Vec<_> = Keybinds::get(cx).pressed(press).collect();
        let free = self.keys_free();
        let mut ran = false;
        for action in bound {
            ran |= self.run_action(action, press, free, cx);
        }
        ran
    }

    /// Runs what `pressed` is bound to while text on this canvas has the keys.
    pub(super) fn typing_key(
        &mut self,
        pressed: &Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.focus.contains_focused(window, cx)
            && !self.keys_free()
            && self.run_bound(&pressed.into(), cx)
        {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn run_action(
        &mut self,
        action: Action,
        press: &Combo,
        free: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            Action::Find => {
                let Some(page) = self.page() else {
                    return false;
                };
                page.chrome.open_find();
            }
            Action::Bold => return self.toggle_box(|m| MarkEdit::Bold(!m.bold), cx),
            Action::Italic => return self.toggle_box(|m| MarkEdit::Italic(!m.italic), cx),
            _ if !free => return false,
            Action::Pan => self.pan_hold = Some(press.clone()),
            Action::Undo | Action::Redo => {
                self.session.end_crop(&mut self.doc, true);
                if self.doc.canvas_undo(action == Action::Redo) {
                    self.session.select(&self.doc, None);
                }
            }
            Action::SelectAll => self.session.select_all(&mut self.doc),
            Action::Delete => {
                self.session.delete_selected(&mut self.doc);
            }
            Action::PreviousFlag | Action::NextFlag => {
                self.session
                    .step_flag(&self.doc, action == Action::NextFlag);
            }
            Action::InsertEmbed => cx.emit(CanvasEvent::Embed),
            Action::Select
            | Action::Pen
            | Action::Highlighter
            | Action::Eraser
            | Action::Text
            | Action::Flag
            | Action::InsertPage => {
                let Some(tool) = action.tool() else {
                    return false;
                };
                self.session.pick_tool(&mut self.doc, tool);
                // An open popover holds the last tool's options.
                cx.emit(CanvasEvent::Dismiss);
            }
            Action::CloseTab | Action::Underline | Action::Strikethrough | Action::Code => {
                return false;
            }
        }
        true
    }

    pub(super) fn key_down(
        &mut self,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let free = self.keys_free();
        let modifiers = e.keystroke.modifiers;
        match e.keystroke.key.as_str() {
            "escape" => {
                // A popover opened by pointer leaves focus here.
                cx.emit(CanvasEvent::Dismiss);
                self.session.cancel_placement();
                self.session.end_crop(&mut self.doc, false);
                self.session.set_editing(&mut self.doc, None);
                if self.session.point_editing(&self.doc).is_some() {
                    self.session.toggle_point_edit(&self.doc);
                }
            }
            _ if self.page().is_some_and(|p| p.chrome.key(e)) => {}
            // Stopped so the platform neither types the key nor moves focus with it.
            _ if self.run_bound(&(&e.keystroke).into(), cx) => cx.stop_propagation(),
            "enter"
                if free
                    && !modifiers.modified()
                    && self.session.point_editing(&self.doc).is_none() =>
            {
                self.session.toggle_point_edit(&self.doc)
            }
            key @ ("c" | "x" | "v") if free && modifiers.secondary() => match key {
                "v" => self.paste(self.session.view.center(), window, cx),
                _ => self.copy(key == "x", cx),
            },
            _ => return,
        }
        cx.notify();
    }
}
