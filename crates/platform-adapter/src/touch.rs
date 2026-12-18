//! Raw finger touches, kept out of gpui's portable recognizer (no pinch, no multi-touch for elements).

use std::sync::Mutex;

use futures::channel::mpsc::UnboundedReceiver;
use gpui::{HitboxId, TouchEvent};

use crate::subscriber::Subscriber;

pub(crate) static TOUCHES: Subscriber<TouchEvent> = Subscriber::new();
static CAPTURE: Mutex<Option<HitboxId>> = Mutex::new(None);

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

/// Pen and finger contacts that start where `hitbox` is hovered go only to the pen and touch streams; anything occluding it gets them through gpui.
pub fn set_capture(hitbox: Option<HitboxId>) {
    *CAPTURE.lock().unwrap() = hitbox;
}

/// Platform side: the route of a new contact from the hitboxes hovered where it starts; `stylus` is whether the tool is a pen.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn route(stylus: bool, hovered: &[HitboxId]) -> Route {
    match (
        CAPTURE
            .lock()
            .unwrap()
            .is_some_and(|id| hovered.contains(&id)),
        stylus,
    ) {
        (false, _) => Route::Gpui,
        (true, true) => Route::Pen,
        (true, false) => Route::Touch,
    }
}
