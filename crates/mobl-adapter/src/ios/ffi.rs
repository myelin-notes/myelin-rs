//! C functions the Swift shell calls (declared in `ios/Sources/MoblC/mobl.h`). All run on the main thread.

use std::{cell::Cell, thread::LocalKey};

use gpui::AppLifecyclePhase;
use objc2::rc::Retained;
use objc2_ui_kit::{UIEvent, UIPress, UITouch, UIView};

use super::{
    platform::{LAUNCH, LIFECYCLE, MEMORY_WARNING, ROOT_VIEW},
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

// Taken out for the call, so a callback registered meanwhile wins over the old one.
fn call<C: ?Sized>(slot: &'static LocalKey<Cell<Option<Box<C>>>>, invoke: impl FnOnce(&mut C)) {
    if let Some(mut callback) = slot.take() {
        invoke(&mut callback);
        slot.set(slot.take().or(Some(callback)));
    }
}
