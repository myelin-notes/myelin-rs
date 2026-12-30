use web_time::{Duration, Instant};

pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 5.0;

const SAMPLE_WINDOW: Duration = Duration::from_millis(80);
const MIN_SPEED: f32 = 0.08; // px/ms
const STOP_SPEED: f32 = 0.01;
const MAX_SPEED: f32 = 3.0;
const DECAY_PER_MS: f32 = 0.0045;

/// A box by its corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Default for Rect {
    /// Holds every point.
    fn default() -> Self {
        Self {
            min: [f32::MIN; 2],
            max: [f32::MAX; 2],
        }
    }
}

impl Rect {
    pub fn sized(max: [f32; 2]) -> Self {
        Self { min: [0.0; 2], max }
    }

    pub fn size(self) -> [f32; 2] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1]]
    }

    pub fn center(self) -> [f32; 2] {
        [0, 1].map(|i| (self.min[i] + self.max[i]) / 2.0)
    }

    pub fn contains(self, p: [f32; 2]) -> bool {
        (0..2).all(|i| p[i] >= self.min[i] && p[i] < self.max[i])
    }
}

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
        [
            s[0] / self.zoom - self.offset[0],
            s[1] / self.zoom - self.offset[1],
        ]
    }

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

    pub fn pan_by(&mut self, d: [f32; 2], now: Instant) {
        self.pan = [self.pan[0] + d[0], self.pan[1] + d[1]];
        self.samples.push((self.pan, now));
        let first_live = self
            .samples
            .iter()
            .position(|s| now.duration_since(s.1) <= SAMPLE_WINDOW);
        // Keep one sample older than the window so two samples always bound it.
        let drop = first_live
            .unwrap_or(self.samples.len() - 1)
            .saturating_sub(1);
        self.samples.drain(..drop);
        self.offset[0] += d[0] / self.zoom;
        self.offset[1] += d[1] / self.zoom;
    }

    pub fn end_pan(&mut self, now: Instant) {
        let (first, last) = (self.samples.first().copied(), self.samples.last().copied());
        self.samples.clear();
        let (Some(first), Some(last)) = (first, last) else {
            return;
        };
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

    pub fn tick(&mut self, now: Instant) {
        let (Some(v), Some(last)) = (self.velocity, self.last_tick) else {
            return;
        };
        let ms = (now.saturating_duration_since(last).as_secs_f32() * 1000.0).min(32.0);
        self.last_tick = Some(now);
        self.offset[0] += v[0] * ms / self.zoom;
        self.offset[1] += v[1] * ms / self.zoom;
        let decay = (-DECAY_PER_MS * ms).exp();
        let v = [v[0] * decay, v[1] * decay];
        self.velocity = (v[0].hypot(v[1]) >= STOP_SPEED).then_some(v);
    }

    /// Puts `world` at the centre of `view`, keeping the zoom.
    pub fn center_on(&mut self, world: [f32; 2], view: Rect) {
        self.velocity = None;
        let at = view.center();
        self.offset = [0, 1].map(|i| at[i] / self.zoom - world[i]);
    }

    /// The world that shows in `view`.
    pub fn visible(&self, view: Rect) -> Rect {
        Rect {
            min: self.screen_to_world(view.min),
            max: self.screen_to_world(view.max),
        }
    }
}
