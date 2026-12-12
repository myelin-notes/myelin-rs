//! Stylus samples, kept out of gpui's touch path (gpui's `TouchEvent` carries no tilt or pen kind).

use std::time::Duration;

use futures::channel::mpsc::UnboundedReceiver;
use gpui::{Pixels, Point, TouchId, TouchPhase};

use crate::subscriber::Subscriber;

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

pub(crate) static SAMPLES: Subscriber<PenSample> = Subscriber::new();

/// Starts delivering pen samples, replacing any earlier subscriber.
pub fn subscribe() -> UnboundedReceiver<PenSample> {
    SAMPLES.subscribe()
}
