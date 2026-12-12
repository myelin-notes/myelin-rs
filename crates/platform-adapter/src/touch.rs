//! Raw finger touches, kept out of gpui's portable recognizer (no pinch, no multi-touch for elements).

use std::sync::Mutex;

use futures::channel::mpsc::UnboundedReceiver;
use gpui::{Bounds, Pixels, Point, TouchEvent};

use crate::{pen, subscriber::Subscriber};

pub(crate) static TOUCHES: Subscriber<TouchEvent> = Subscriber::new();
static CAPTURE_REGION: Mutex<Option<Bounds<Pixels>>> = Mutex::new(None);
type PassThrough = Box<dyn Fn(Point<Pixels>) -> bool + Send>;
static PASS_THROUGH: Mutex<Option<PassThrough>> = Mutex::new(None);

/// Where a contact goes for its whole lifetime, decided when it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Gpui,
    Pen,
    Touch,
}

/// Starts delivering raw finger touches, replacing any earlier subscriber. Never yields on desktop.
pub fn subscribe() -> UnboundedReceiver<TouchEvent> {
    TOUCHES.subscribe()
}

/// Finger contacts that start inside `region` go only to the touch stream; others reach gpui.
pub fn set_capture_region(region: Option<Bounds<Pixels>>) {
    *CAPTURE_REGION.lock().unwrap() = region;
}

#[cfg_attr(not(any(test, target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn captures(position: Point<Pixels>) -> bool {
    CAPTURE_REGION
        .lock()
        .unwrap()
        .is_some_and(|region| region.contains(&position))
}

/// Platform side: the route of a new contact; `stylus` is whether the tool is a pen.
/// Pen and finger contacts that start where `test` is true reach gpui even inside a capture region, e.g. controls drawn over a canvas.
pub fn set_pass_through(test: Option<impl Fn(Point<Pixels>) -> bool + Send + 'static>) {
    *PASS_THROUGH.lock().unwrap() = test.map(|t| Box::new(t) as PassThrough);
}

#[cfg_attr(not(any(test, target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn route(stylus: bool, position: Point<Pixels>) -> Route {
    if PASS_THROUGH.lock().unwrap().as_ref().is_some_and(|t| t(position)) {
        return Route::Gpui;
    }
    if stylus {
        if pen::captures(position) {
            Route::Pen
        } else {
            Route::Gpui
        }
    } else if captures(position) {
        Route::Touch
    } else {
        Route::Gpui
    }
}
