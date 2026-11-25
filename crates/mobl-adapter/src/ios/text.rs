//! The focused gpui text field, as the shell's `MoblTextView` (UITextInput) sees it. Ranges
//! are UTF-16 offsets, as in UIKit and gpui's `InputHandler`.

use std::{mem, ops::Range};

use gpui::{
    Bounds, KeyDownEvent, KeyUpEvent, Keystroke, Pixels, PlatformInput, TextInputConfiguration,
};

use super::{
    convert::{autocapitalization_type, return_key_type},
    window::WindowState,
};

/// What gpui changed since the shell last synced, applied by the shell outside gpui's draw.
#[derive(Default)]
pub(crate) struct TextState {
    pub(super) focused: bool,
    pub(super) focus_changed: bool,
    pub(super) configuration: Option<TextInputConfiguration>,
    pub(super) drew: bool,
    /// Selection, marked range and length the shell's UIKit state last matched.
    snapshot: Option<Snapshot>,
}

type Snapshot = (Option<Range<usize>>, Option<Range<usize>>, usize);

// `MoblTextState.changes` bits, as in mobl.h.
const FOCUS: i32 = 1;
const CONFIGURATION: i32 = 2;
const TEXT: i32 = 4;

/// mobl.h's `MoblTextState`.
#[repr(C)]
pub(crate) struct MoblTextState {
    focused: bool,
    changes: i32,
    autocorrect: bool,
    suggestions: bool,
    /// UITextAutocapitalizationType raw value.
    autocapitalization: isize,
    /// UIReturnKeyType raw value.
    return_key: isize,
}

impl WindowState {
    fn snapshot(&self) -> Option<Snapshot> {
        self.with_input_handler(|handler| {
            let mut length = None;
            handler.text_for_range(0..usize::MAX, &mut length);
            (
                handler.selected_text_range(false).map(|s| s.range),
                handler.marked_text_range(),
                length.map_or(0, |range| range.end),
            )
        })
    }

    /// After a change UIKit made itself: it already knows, so don't notify it back.
    fn adopt_snapshot(&self) {
        let snapshot = self.snapshot();
        self.text.borrow_mut().snapshot = snapshot;
    }

    pub(super) fn text_sync(&self, state: &mut MoblTextState) {
        let (focused, focus_changed, configuration, drew) = {
            let mut text = self.text.borrow_mut();
            let text = &mut *text;
            (
                text.focused,
                mem::take(&mut text.focus_changed),
                text.configuration.take(),
                mem::take(&mut text.drew),
            )
        };
        state.focused = focused;
        state.changes = 0;
        if let Some(configuration) = configuration {
            state.changes |= CONFIGURATION;
            state.autocorrect = configuration.autocorrect;
            state.suggestions = configuration.suggestions;
            state.autocapitalization = autocapitalization_type(configuration.autocapitalize);
            state.return_key = return_key_type(configuration.input_action);
        }
        if focus_changed {
            log::info!("text input focused: {focused}");
            state.changes |= FOCUS;
            self.adopt_snapshot();
        } else if focused && drew {
            let snapshot = self.snapshot();
            if self.text.borrow().snapshot != snapshot {
                state.changes |= TEXT;
                self.text.borrow_mut().snapshot = snapshot;
            }
        }
    }

    pub(super) fn selected_range(&self) -> Option<Range<usize>> {
        self.with_input_handler(|handler| handler.selected_text_range(false))?
            .map(|selection| selection.range)
    }

    pub(super) fn marked_range(&self) -> Option<Range<usize>> {
        self.with_input_handler(|handler| handler.marked_text_range())?
    }

    pub(super) fn text_length(&self) -> usize {
        self.snapshot().map_or(0, |(_, _, length)| length)
    }

    pub(super) fn text_in_range(&self, range: Range<usize>) -> Option<String> {
        self.with_input_handler(|handler| handler.text_for_range(range, &mut None))?
    }

    pub(super) fn text_bounds(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
        self.with_input_handler(|handler| handler.bounds_for_range(range))?
    }

    /// UIKit's `insertText` (no range: replaces marked text, else the selection) and `replace`.
    pub(super) fn replace_text(&self, range: Option<Range<usize>>, text: &str) {
        // The soft keyboard's return key: offered to gpui's bindings first, like a hardware one.
        if range.is_none() && text == "\n" && self.soft_key("enter", Some("\n")) {
            return self.adopt_snapshot();
        }
        self.with_input_handler(|handler| handler.replace_text_in_range(range, text));
        self.adopt_snapshot();
    }

    /// UIKit's `setMarkedText`: replaces marked text (else the selection) with marked `text`;
    /// `selected` is relative to `text`.
    pub(super) fn set_marked_text(&self, text: &str, selected: Range<usize>) {
        self.with_input_handler(|handler| {
            handler.replace_and_mark_text_in_range(None, text, Some(selected))
        });
        self.adopt_snapshot();
    }

    pub(super) fn unmark_text(&self) {
        self.with_input_handler(|handler| handler.unmark_text());
        self.adopt_snapshot();
    }

    pub(super) fn select_text(&self, range: Range<usize>) {
        self.with_input_handler(|handler| handler.set_selected_text_range(range));
        self.adopt_snapshot();
    }

    /// The soft keyboard's delete key, through gpui's bindings like a hardware backspace.
    pub(super) fn delete_backward(&self) {
        self.soft_key("backspace", None);
        self.adopt_snapshot();
    }

    /// A key the soft keyboard sends as text editing rather than a press. Whether gpui handled it.
    fn soft_key(&self, key: &str, key_char: Option<&str>) -> bool {
        let keystroke = Keystroke {
            modifiers: self.modifiers.get(),
            key: key.into(),
            key_char: key_char.map(Into::into),
        };
        let handled = self.dispatch(PlatformInput::KeyDown(KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        }));
        self.dispatch(PlatformInput::KeyUp(KeyUpEvent { keystroke }));
        handled
    }
}
