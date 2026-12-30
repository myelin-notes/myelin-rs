//! Raw finger touches, kept out of gpui's portable recognizer (no pinch, no multi-touch for elements).

use std::sync::Mutex;

use futures::channel::mpsc::UnboundedReceiver;
use gpui::{HitboxId, TouchEvent};

use crate::subscriber::Subscriber;

pub(crate) static TOUCHES: Subscriber<TouchEvent> = Subscriber::new();
/// Each canvas's hitbox, by owner.
static CAPTURE: Mutex<Vec<(u64, HitboxId)>> = Mutex::new(Vec::new());

/// Where a contact goes for its whole lifetime, decided when it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Gpui,
    Pen,
    Touch,
}

/// Starts delivering raw finger touches to one more subscriber. Never yields on desktop.
pub fn subscribe() -> UnboundedReceiver<TouchEvent> {
    TOUCHES.subscribe()
}

/// Pen and finger contacts that start where any owner's `hitbox` is hovered go only to the pen and touch streams; anything
/// occluding it gets them through gpui. `None` removes `owner`'s.
pub fn set_capture(owner: u64, hitbox: Option<HitboxId>) {
    let mut all = CAPTURE.lock().unwrap();
    all.retain(|c| c.0 != owner);
    all.extend(hitbox.map(|id| (owner, id)));
}

/// Platform side: the route of a new contact from the hitboxes hovered where it starts; `stylus` is whether the tool is a pen.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn route(stylus: bool, hovered: &[HitboxId]) -> Route {
    match (
        CAPTURE
            .lock()
            .unwrap()
            .iter()
            .any(|(_, id)| hovered.contains(id)),
        stylus,
    ) {
        (false, _) => Route::Gpui,
        (true, true) => Route::Pen,
        (true, false) => Route::Touch,
    }
}
