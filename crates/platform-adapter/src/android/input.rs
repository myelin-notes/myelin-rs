//! MotionEvent and KeyEvent data from `MoblSurfaceView` / `MoblActivity` → gpui input and the pen
//! stream. View coordinates are gpui's window coordinates: the view is fullscreen at the window
//! origin, and Rust divides the view's pixels by the density to get gpui's dp `Pixels`.

use std::{ops::Range, time::Duration};

use gpui::{
    KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, PlatformInputHandler, Point, ScrollDelta,
    ScrollWheelEvent, TouchEvent, TouchPhase, point, px,
};

use super::{
    convert::{self, TOOL_ERASER},
    window::{WindowInner, scale_factor},
};
use crate::{
    pen::{self, PenSample},
    touch::{self, Route},
};

/// One pointer sample from `MoblBridge.pointer`; `x`, `y` are view pixels.
pub(super) struct Pointer {
    pub(super) phase: i32,
    pub(super) id: i32,
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) pressure: f32,
    pub(super) tool: i32,
    pub(super) tilt: f32,
    pub(super) orientation: f32,
    pub(super) time_ms: i64,
}

fn dp(x: f32, y: f32) -> Point<Pixels> {
    let scale = scale_factor();
    point(px(x / scale), px(y / scale))
}

impl WindowInner {
    pub(super) fn pointer(&self, p: Pointer) {
        let Some(phase) = convert::phase(p.phase) else {
            return;
        };
        let position = dp(p.x, p.y);
        let contact = if phase == TouchPhase::Started {
            let route =
                touch::route(convert::is_stylus(p.tool), &self.hovered_hitboxes(position));
            self.contacts.borrow_mut().start(p.id, route)
        } else {
            let Some(contact) = self.contacts.borrow().get(p.id) else {
                return;
            };
            contact
        };
        if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.contacts.borrow_mut().end(p.id);
        }
        if contact.route == Route::Touch {
            touch::TOUCHES.emit(TouchEvent {
                id: contact.id,
                phase,
                position,
                predicted_position: None,
                force: None,
            });
            return;
        }
        if contact.route == Route::Pen {
            pen::SAMPLES.emit(PenSample {
                id: contact.id,
                phase,
                position,
                pressure: convert::pressure(p.pressure),
                altitude: convert::altitude(p.tilt),
                azimuth: convert::azimuth(p.orientation),
                eraser: p.tool == TOOL_ERASER,
                predicted: false,
                timestamp: Duration::from_millis(p.time_ms as u64),
            });
            return;
        }
        self.dispatch(PlatformInput::Touch(TouchEvent {
            id: contact.id,
            phase,
            position,
            predicted_position: None,
            // A finger's Android "pressure" is contact area, not force; only a stylus has force.
            force: convert::is_stylus(p.tool).then(|| convert::pressure(p.pressure)),
        }));
    }

    /// `kind`: 0 button down, 1 button up, 2 move or hover, 3 scroll (`dx`, `dy` in wheel lines).
    pub(super) fn mouse(
        &self,
        kind: i32,
        x: f32,
        y: f32,
        buttons: i32,
        dx: f32,
        dy: f32,
    ) -> bool {
        let position = dp(x, y);
        self.mouse_position.set(position);
        let modifiers = self.modifiers.get();
        self.dispatch(match kind {
            0 => {
                let button = convert::mouse_button(buttons);
                self.mouse_button.set(Some(button));
                PlatformInput::MouseDown(MouseDownEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                })
            }
            1 => PlatformInput::MouseUp(MouseUpEvent {
                button: self.mouse_button.take().unwrap_or_default(),
                position,
                modifiers,
                click_count: 1,
            }),
            2 => PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: self.mouse_button.get(),
                modifiers,
            }),
            // Android's positive vscroll is wheel-up and positive hscroll is wheel-right;
            // gpui's positive y moves content down and positive x moves it right.
            3 => PlatformInput::ScrollWheel(ScrollWheelEvent {
                position,
                delta: ScrollDelta::Lines(point(-dx, dy)),
                modifiers,
                touch_phase: TouchPhase::Moved,
            }),
            _ => return false,
        })
    }

    pub(super) fn key(
        &self,
        down: bool,
        code: i32,
        meta: i32,
        chars: u32,
        base: u32,
        repeat: i32,
    ) -> bool {
        let modifiers = convert::modifiers(meta);
        let capslock = convert::capslock(meta);
        let changed = modifiers != self.modifiers.replace(modifiers)
            || capslock != self.capslock.replace(capslock);
        if convert::is_modifier_key(code) {
            return changed
                && self.dispatch(PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                    modifiers,
                    capslock,
                }));
        }
        let Some(keystroke) = convert::keystroke(code, meta, chars, base) else {
            return false;
        };
        self.dispatch(if down {
            PlatformInput::KeyDown(KeyDownEvent {
                keystroke,
                is_held: repeat > 0,
                prefer_character_input: false,
            })
        } else {
            PlatformInput::KeyUp(KeyUpEvent { keystroke })
        })
    }
}

/// The IME's view of the focused text field. Ranges are UTF-16 offsets, as in Java strings;
/// `None` resolves to gpui's marked range, else its selection.
impl WindowInner {
    /// Runs `f` on the focused field's input handler. It is taken out while `f` runs, because
    /// gpui re-enters this window.
    fn with_input_handler<R>(
        &self,
        f: impl FnOnce(&mut PlatformInputHandler) -> R,
    ) -> Option<R> {
        let mut handler = self.input_handler.take()?;
        let result = f(&mut handler);
        self.input_handler.borrow_mut().get_or_insert(handler);
        Some(result)
    }

    /// `[selection start, selection end, marked start, marked end, length]`, `-1` where unknown.
    pub(super) fn text_state(&self) -> Option<[i32; 5]> {
        self.with_input_handler(|handler| {
            let selection = handler.selected_text_range(true)?.range;
            let marked = handler.marked_text_range();
            let length = handler.text_length_utf16();
            let int = |n: Option<usize>| n.map_or(-1, |n| n as i32);
            Some([
                selection.start as i32,
                selection.end as i32,
                int(marked.as_ref().map(|r| r.start)),
                int(marked.map(|r| r.end)),
                int(length),
            ])
        })
        .flatten()
    }

    pub(super) fn text_range(&self, start: usize, end: usize) -> Option<String> {
        self.with_input_handler(|handler| handler.text_for_range(start..end, &mut None))
            .flatten()
    }

    pub(super) fn text_replace(&self, range: Option<Range<usize>>, text: &str) {
        self.with_input_handler(|handler| handler.replace_text_in_range(range, text));
    }

    /// `selection` is relative to `text`.
    pub(super) fn text_mark(
        &self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Range<usize>,
    ) {
        self.with_input_handler(|handler| {
            handler.replace_and_mark_text_in_range(range, text, Some(selection))
        });
    }

    pub(super) fn text_unmark(&self) {
        self.with_input_handler(|handler| handler.unmark_text());
    }

    pub(super) fn text_select(&self, range: Range<usize>) {
        self.with_input_handler(|handler| handler.set_selected_text_range(range));
    }
}
