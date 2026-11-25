//! C functions the Swift shell calls (declared in `ios/Sources/MoblC/mobl.h`). All run on the main thread.

use std::{
    cell::Cell,
    ffi::{CStr, CString, c_char},
    ops::Range,
    ptr,
    thread::LocalKey,
};

use gpui::{AppLifecyclePhase, Edges, WindowInsets, px};
use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_ui_kit::{UIEvent, UIPress, UITouch, UIView};

use super::{
    platform::{LAUNCH, LIFECYCLE, MEMORY_WARNING, OPEN_URLS, ROOT_VIEW, THERMAL},
    text::MoblTextState,
    window::window,
};

/// The scene's root view exists: run gpui's launch callback, which opens the window on it.
#[unsafe(no_mangle)]
extern "C" fn mobl_start(view: *mut UIView) {
    let view = unsafe { Retained::retain(view) }.expect("mobl_start: null view");
    ROOT_VIEW
        .with(|root| root.set(view))
        .expect("mobl_start called twice");
    if let Some(launch) = LAUNCH.take() {
        launch();
    }
}

/// One CADisplayLink tick.
#[unsafe(no_mangle)]
extern "C" fn mobl_frame() {
    if let Some(window) = window() {
        window.frame();
    }
}

/// One touch of a `MoblView.touches{Began,Moved,Ended,Cancelled}` set.
#[unsafe(no_mangle)]
extern "C" fn mobl_touch(touch: &UITouch, event: Option<&UIEvent>) {
    if let Some(window) = window() {
        window.touch(touch, event);
    }
}

/// One press of a `MoblView.presses{Began,Ended,Cancelled}` set; whether gpui handled it.
#[unsafe(no_mangle)]
extern "C" fn mobl_press(press: &UIPress) -> bool {
    window().is_some_and(|window| window.press(press))
}

/// `MoblView.layoutSubviews`.
#[unsafe(no_mangle)]
extern "C" fn mobl_resize() {
    if let Some(window) = window() {
        window.resize();
    }
}

/// Scene lifecycle; `phase` is one of the `MOBL_*` constants in mobl.h.
#[unsafe(no_mangle)]
extern "C" fn mobl_lifecycle(phase: i32) {
    let phase = match phase {
        0 => AppLifecyclePhase::Active,
        1 => AppLifecyclePhase::Inactive,
        2 => AppLifecyclePhase::Background,
        3 => AppLifecyclePhase::Foreground,
        _ => panic!("mobl_lifecycle: unknown phase {phase}"),
    };
    log::info!("lifecycle {phase:?}");
    if let Some(window) = window() {
        window.lifecycle(phase);
    }
    call(&LIFECYCLE, |callback| callback(phase));
    crate::lifecycle::PHASES.emit(phase);
}

#[unsafe(no_mangle)]
extern "C" fn mobl_memory_warning() {
    log::warn!("memory warning");
    call(&MEMORY_WARNING, |callback| callback());
    crate::lifecycle::MEMORY_WARNINGS.emit(());
}

/// A deep link: cold launch (`connectionOptions.urlContexts`) or `openURLContexts`.
#[unsafe(no_mangle)]
extern "C" fn mobl_open_url(url: *const c_char) {
    let url = str_arg(url).to_owned();
    log::info!("open url {url}");
    call(&OPEN_URLS, |callback| callback(vec![url]));
}

#[unsafe(no_mangle)]
extern "C" fn mobl_appearance_changed() {
    log::info!("appearance changed, dark: {}", super::native::is_dark());
    if let Some(window) = window() {
        window.appearance_changed();
    }
}

#[unsafe(no_mangle)]
extern "C" fn mobl_thermal_changed() {
    call(&THERMAL, |callback| callback());
}

/// Answers `native::invoke`: exactly one of `ok_json` and `err` is non-null.
#[unsafe(no_mangle)]
extern "C" fn mobl_complete(id: u64, ok_json: *const c_char, err: *const c_char) {
    crate::bridge::complete(
        id,
        if err.is_null() {
            Ok(str_arg(ok_json).to_owned())
        } else {
            Err(str_arg(err).to_owned())
        },
    );
}

/// An unsolicited native event (bridge.rs `event`).
#[unsafe(no_mangle)]
extern "C" fn mobl_event(topic: *const c_char, json: *const c_char) {
    crate::bridge::event(str_arg(topic), str_arg(json));
}

// Taken out for the call, so a callback registered meanwhile wins over the old one.
fn call<C: ?Sized>(slot: &'static LocalKey<Cell<Option<Box<C>>>>, invoke: impl FnOnce(&mut C)) {
    if let Some(mut callback) = slot.take() {
        invoke(&mut callback);
        slot.set(slot.take().or(Some(callback)));
    }
}

/// Safe area and keyboard overlap in view points, every display-link tick.
#[unsafe(no_mangle)]
extern "C" fn mobl_insets(top: f64, left: f64, bottom: f64, right: f64, ime_bottom: f64) {
    if let Some(window) = window() {
        let px = |value: f64| px(value as f32);
        window.set_insets(WindowInsets {
            safe_area: Edges {
                top: px(top),
                right: px(right),
                bottom: px(bottom),
                left: px(left),
            },
            ime: Edges {
                bottom: px(ime_bottom),
                ..Edges::default()
            },
        });
    }
}

// Text input: `MoblTextView` (UITextInput) over gpui's focused input handler. Offsets are UTF-16.

/// Once per display-link tick: what the shell must apply to `MoblTextView`.
#[unsafe(no_mangle)]
extern "C" fn mobl_text_sync(state: &mut MoblTextState) {
    if let Some(window) = window() {
        window.text_sync(state);
    }
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_selected_range(start: &mut usize, end: &mut usize) -> bool {
    write_range(
        window().and_then(|window| window.selected_range()),
        start,
        end,
    )
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_marked_range(start: &mut usize, end: &mut usize) -> bool {
    write_range(
        window().and_then(|window| window.marked_range()),
        start,
        end,
    )
}

fn write_range(range: Option<Range<usize>>, start: &mut usize, end: &mut usize) -> bool {
    range
        .map(|range| (*start, *end) = (range.start, range.end))
        .is_some()
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_length() -> usize {
    window().map_or(0, |window| window.text_length())
}

/// Null without a focused field; otherwise free it with `mobl_text_free`.
#[unsafe(no_mangle)]
extern "C" fn mobl_text_in_range(start: usize, end: usize) -> *mut c_char {
    window()
        .and_then(|window| window.text_in_range(start..end))
        .and_then(|text| CString::new(text).ok())
        .map_or(ptr::null_mut(), CString::into_raw)
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_insert(text: *const c_char) {
    if let Some(window) = window() {
        window.replace_text(None, str_arg(text));
    }
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_replace(start: usize, end: usize, text: *const c_char) {
    if let Some(window) = window() {
        window.replace_text(Some(start..end), str_arg(text));
    }
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_set_marked(
    text: *const c_char,
    selected_start: usize,
    selected_end: usize,
) {
    if let Some(window) = window() {
        window.set_marked_text(str_arg(text), selected_start..selected_end);
    }
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_unmark() {
    if let Some(window) = window() {
        window.unmark_text();
    }
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_select(start: usize, end: usize) {
    if let Some(window) = window() {
        window.select_text(start..end);
    }
}

#[unsafe(no_mangle)]
extern "C" fn mobl_text_delete_backward() {
    if let Some(window) = window() {
        window.delete_backward();
    }
}

/// Caret (empty range) or first line of the range, in view points.
#[unsafe(no_mangle)]
extern "C" fn mobl_text_rect(start: usize, end: usize, rect: &mut CGRect) -> bool {
    let Some(bounds) = window().and_then(|window| window.text_bounds(start..end)) else {
        return false;
    };
    *rect = CGRect::new(
        CGPoint::new(
            bounds.origin.x.as_f32().into(),
            bounds.origin.y.as_f32().into(),
        ),
        CGSize::new(
            bounds.size.width.as_f32().into(),
            bounds.size.height.as_f32().into(),
        ),
    );
    true
}

fn str_arg<'a>(text: *const c_char) -> &'a str {
    unsafe { CStr::from_ptr(text) }.to_str().unwrap_or_default()
}
