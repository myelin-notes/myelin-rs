//! C functions the Swift shell calls (declared in `ios/Sources/MoblC/mobl.h`). All run on the main thread.

use objc2::rc::Retained;
use objc2_ui_kit::UIView;

use super::{
    platform::{LAUNCH, ROOT_VIEW},
    window::FRAME,
};

/// The scene's root view exists: run gpui's launch callback, which opens the window on it.
#[unsafe(no_mangle)]
extern "C" fn mobl_start(view: *mut UIView) {
    let view = unsafe { Retained::retain(view) }.expect("mobl_start: null view");
    ROOT_VIEW.with(|root| root.set(view)).expect("mobl_start called twice");
    if let Some(launch) = LAUNCH.take() {
        launch();
    }
}

/// One CADisplayLink tick.
#[unsafe(no_mangle)]
extern "C" fn mobl_frame() {
    // Taken out for the call: gpui may re-enter the window (e.g. `draw`) from inside it.
    if let Some(mut frame) = FRAME.take() {
        frame();
        FRAME.set(Some(frame));
    }
}
