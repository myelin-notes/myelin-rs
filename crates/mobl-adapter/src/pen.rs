//! Stylus samples, kept out of gpui's touch path (gpui's `TouchEvent` carries no tilt or pen kind).

use std::{sync::Mutex, time::Duration};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{Bounds, Pixels, Point, TouchId, TouchPhase};

#[derive(Clone, Debug, PartialEq)]
pub struct PenSample {
    pub id: TouchId,
    pub phase: TouchPhase,
    /// Window coordinates, the same space as gpui's mouse and touch events.
    pub position: Point<Pixels>,
    /// Normalized to `0.0..=1.0`.
    pub pressure: f32,
    /// Radians: 0 = pen flat on the screen, π/2 = perpendicular to it.
    pub altitude: f32,
    /// Radians in `0..2π`, UIKit's `azimuthAngle(in:)` convention (0 = +x, clockwise with y down).
    pub azimuth: f32,
    pub eraser: bool,
    /// The platform's guess at an upcoming sample, not a measured one.
    pub predicted: bool,
    /// Monotonic hardware time of the sample.
    pub timestamp: Duration,
}

static SUBSCRIBER: Mutex<Option<UnboundedSender<PenSample>>> = Mutex::new(None);
static CAPTURE_REGION: Mutex<Option<Bounds<Pixels>>> = Mutex::new(None);

/// Starts delivering pen samples, replacing any earlier subscriber.
pub fn subscribe() -> UnboundedReceiver<PenSample> {
    let (tx, rx) = unbounded();
    *SUBSCRIBER.lock().unwrap() = Some(tx);
    rx
}

/// Pen contacts that start inside `region` go only to the pen stream; contacts outside it
/// reach gpui as ordinary touches, so the pen still taps and scrolls UI.
pub fn set_capture_region(region: Option<Bounds<Pixels>>) {
    *CAPTURE_REGION.lock().unwrap() = region;
}

/// Platform side: whether a pen contact starting at `position` belongs to the pen stream.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn captures(position: Point<Pixels>) -> bool {
    CAPTURE_REGION
        .lock()
        .unwrap()
        .is_some_and(|region| region.contains(&position))
}

#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn emit(sample: PenSample) {
    if let Some(tx) = &*SUBSCRIBER.lock().unwrap() {
        tx.unbounded_send(sample).ok();
    }
}
