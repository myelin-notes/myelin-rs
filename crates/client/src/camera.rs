//! Port of myelin's `CanvasViewport`: `screen = (world + offset) * zoom`, plus pan inertia and the grid level.

use std::time::{Duration, Instant};

pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 5.0;

const SAMPLE_WINDOW: Duration = Duration::from_millis(80);
const MIN_SPEED: f32 = 0.08; // px/ms
const STOP_SPEED: f32 = 0.01;
const MAX_SPEED: f32 = 3.0;
const DECAY_PER_MS: f32 = 0.0045;

pub struct Camera {
    pub offset: [f32; 2],
    pub zoom: f32,
    pan: [f32; 2],
    samples: Vec<([f32; 2], Instant)>,
    velocity: Option<[f32; 2]>,
    last_tick: Option<Instant>,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            offset: [0.0; 2],
            zoom: 1.0,
            pan: [0.0; 2],
            samples: Vec::new(),
            velocity: None,
            last_tick: None,
        }
    }
}

impl Camera {
    pub fn screen_to_world(&self, s: [f32; 2]) -> [f32; 2] {
        [s[0] / self.zoom - self.offset[0], s[1] / self.zoom - self.offset[1]]
    }

    /// Keeps the world point under `screen` fixed.
    pub fn zoom_around(&mut self, screen: [f32; 2], zoom: f32) {
        let before = self.screen_to_world(screen);
        self.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.screen_to_world(screen);
        self.offset[0] += after[0] - before[0];
        self.offset[1] += after[1] - before[1];
    }

    pub fn begin_pan(&mut self, now: Instant) {
        self.velocity = None;
        self.pan = [0.0; 2];
        self.samples.clear();
        self.samples.push(([0.0; 2], now));
    }

    /// Pans by a screen-space delta.
    pub fn pan_by(&mut self, d: [f32; 2], now: Instant) {
        self.pan = [self.pan[0] + d[0], self.pan[1] + d[1]];
        self.samples.push((self.pan, now));
        let first_live = self.samples.iter().position(|s| now.duration_since(s.1) <= SAMPLE_WINDOW);
        // Keep one sample older than the window so two samples always bound it.
        let drop = first_live.unwrap_or(self.samples.len() - 1).saturating_sub(1);
        self.samples.drain(..drop);
        self.offset[0] += d[0] / self.zoom;
        self.offset[1] += d[1] / self.zoom;
    }

    /// Starts inertia from the recent pan samples, if the finger was still moving.
    pub fn end_pan(&mut self, now: Instant) {
        let (first, last) = (self.samples.first().copied(), self.samples.last().copied());
        self.samples.clear();
        let (Some(first), Some(last)) = (first, last) else { return };
        if now.duration_since(last.1) > SAMPLE_WINDOW {
            return;
        }
        let ms = last.1.duration_since(first.1).as_secs_f32() * 1000.0;
        if ms <= 0.0 {
            return;
        }
        let v = [(last.0[0] - first.0[0]) / ms, (last.0[1] - first.0[1]) / ms];
        let speed = v[0].hypot(v[1]);
        if speed < MIN_SPEED {
            return;
        }
        let k = (MAX_SPEED / speed).min(1.0);
        self.velocity = Some([v[0] * k, v[1] * k]);
        self.last_tick = Some(now);
    }

    pub fn cancel_inertia(&mut self) {
        self.velocity = None;
        self.samples.clear();
    }

    pub fn inertia_running(&self) -> bool {
        self.velocity.is_some()
    }

    /// Advances inertia; call once per frame while it runs.
    pub fn tick(&mut self, now: Instant) {
        let (Some(v), Some(last)) = (self.velocity, self.last_tick) else { return };
        let ms = (now.saturating_duration_since(last).as_secs_f32() * 1000.0).min(32.0);
        self.last_tick = Some(now);
        self.offset[0] += v[0] * ms / self.zoom;
        self.offset[1] += v[1] * ms / self.zoom;
        let decay = (-DECAY_PER_MS * ms).exp();
        let v = [v[0] * decay, v[1] * decay];
        self.velocity = (v[0].hypot(v[1]) >= STOP_SPEED).then_some(v);
    }

    /// World-space rect visible in a viewport of `size` logical px.
    pub fn visible(&self, size: [f32; 2]) -> ([f32; 2], [f32; 2]) {
        let min = self.screen_to_world([0.0; 2]);
        (min, self.screen_to_world(size))
    }
}

/// Port of myelin's `backgroundGridLevel`: (step in world units, alpha of the odd lines).
pub fn grid_level(zoom: f32) -> (f32, f32) {
    const SPACING: f32 = 24.0;
    const MIN_PX: f32 = 12.0;
    if zoom <= 0.0 {
        return (SPACING, 1.0);
    }
    let mut step = SPACING;
    while step * zoom < MIN_PX {
        step *= 2.0;
    }
    (step, ((step * zoom - MIN_PX) / MIN_PX).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_around_keeps_anchor_fixed() {
        let mut cam = Camera { offset: [13.0, -40.0], zoom: 0.7, ..Default::default() };
        let anchor = [300.0, 220.0];
        let world = cam.screen_to_world(anchor);
        for z in [0.2, 3.0, 99.0, 0.001] {
            cam.zoom_around(anchor, z);
            let w = cam.screen_to_world(anchor);
            assert!((w[0] - world[0]).abs() < 1e-3 && (w[1] - world[1]).abs() < 1e-3);
        }
        assert_eq!(cam.zoom, MIN_ZOOM);
    }

    #[test]
    fn grid_levels() {
        assert_eq!(grid_level(1.0), (24.0, 1.0));
        let (step, alpha) = grid_level(0.5); // 24 * 0.5 = 12 px: minimum, odd lines vanish
        assert_eq!((step, alpha), (24.0, 0.0));
        assert_eq!(grid_level(0.25).0, 48.0);
    }

    #[test]
    fn inertia_runs_then_stops() {
        let t0 = Instant::now();
        let mut cam = Camera::default();
        cam.begin_pan(t0);
        for i in 1..=5u32 {
            cam.pan_by([10.0, 0.0], t0 + Duration::from_millis(i as u64 * 8));
        }
        cam.end_pan(t0 + Duration::from_millis(45));
        assert!(cam.inertia_running());
        let mut t = t0 + Duration::from_millis(45);
        let start = cam.offset[0];
        for _ in 0..2000 {
            t += Duration::from_millis(16);
            cam.tick(t);
        }
        assert!(!cam.inertia_running() && cam.offset[0] > start);
    }

    #[test]
    fn slow_or_stale_pan_has_no_inertia() {
        let t0 = Instant::now();
        let mut cam = Camera::default();
        cam.begin_pan(t0);
        cam.pan_by([10.0, 0.0], t0 + Duration::from_millis(8));
        cam.end_pan(t0 + Duration::from_millis(500));
        assert!(!cam.inertia_running());
    }
}
