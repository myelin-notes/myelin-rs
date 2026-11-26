use web_time::Instant;

use crate::{
    camera::Camera,
    doc::{Document, LayerId},
    stroke::{self, P3},
    synth,
};

pub const STROKE_WIDTH: f32 = 3.0;
// Streamline length in screen px (0 = raw); an EMA over path length, since a per-event lerp vanishes on a 1000 Hz mouse.
const STREAMLINE_PX: f32 = 3.0;
const SETTLE_PX: f32 = 8.0;
const WINDOW_MAX: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Started,
    Moved,
    Ended,
    Cancelled,
}

#[derive(Default)]
struct Live {
    id: Option<u64>,
    settled: Vec<P3>,
    window: Vec<P3>,
    simp: Vec<P3>,
    scratch: Vec<(usize, usize)>,
    tail: Vec<P3>,
    ema: f32,
    input: [f32; 2],
    tail_input: [f32; 2],
}

impl Live {
    fn clear(&mut self) {
        self.settled.clear();
        self.window.clear();
        self.simp.clear();
        self.tail.clear();
    }

    fn resimplify(&mut self) {
        stroke::rdp(&self.window, stroke::COMMIT_TOL, &mut self.simp, &mut self.scratch);
    }

    // The anchor (window[0]) must stay equal to settled.last().
    fn push(&mut self, p: P3) {
        let n = self.window.len();
        match self.window.last_mut() {
            None => {
                self.settled.push(p);
                self.window.push(p);
                self.simp.push(p);
                return;
            }
            Some(l) if n > 1 && (p[0] - l[0]).hypot(p[1] - l[1]) < 1.0 / 16.0 => *l = p,
            Some(_) => self.window.push(p),
        }
        self.resimplify();
    }

    fn settle_to(&mut self, k: usize) {
        self.settled.extend_from_slice(&self.simp[1..=k]);
        // rdp keeps copies of window points in order, so the first match is the kept one.
        let at = self.window.iter().skip(1).position(|w| *w == self.simp[k]).map_or(0, |i| i + 1);
        self.window.drain(..at);
        self.resimplify();
    }

    fn settle(&mut self, zoom: f32) {
        let p = *self.window.last().unwrap();
        let far = |q: &P3| (q[0] - p[0]).hypot(q[1] - p[1]) * zoom > SETTLE_PX;
        if let Some(k) = (1..self.simp.len() - 1).rev().find(|&k| far(&self.simp[k])) {
            self.settle_to(k);
        }
        if self.window.len() > WINDOW_MAX {
            // A straight run keeps no interior point; freeze one anyway so the window stays bounded.
            if self.simp.len() == 2 {
                self.simp.insert(1, self.window[self.window.len() - 2]);
            }
            self.settle_to(self.simp.len() - 2);
        }
    }
}

struct Anchor {
    mid: [f32; 2],
    dist: f32,
}

#[derive(Default)]
pub struct Canvas {
    pub doc: Document,
    pub camera: Camera,
    active: Option<LayerId>,
    live: Live,
    fingers: Vec<(u64, [f32; 2])>,
    anchor: Option<Anchor>,
    mouse_pan: Option<[f32; 2]>,
    synth_next: u32,
}

impl Canvas {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_layer(&self) -> Option<LayerId> {
        let layers = self.doc.layers();
        match &self.active {
            Some(a) if layers.iter().any(|l| l.id == *a) => Some(a.clone()),
            _ => layers.last().map(|l| l.id.clone()),
        }
    }

    pub fn set_active_layer(&mut self, id: &str) {
        self.active = self.doc.layers().iter().find(|l| &*l.id == id).map(|l| l.id.clone());
    }

    fn target_layer(&mut self) -> LayerId {
        let id = self.active_layer().unwrap_or_else(|| self.doc.add_layer());
        self.active = Some(id.clone());
        id
    }

    pub fn animating(&self) -> bool {
        self.live.id.is_some() || !self.fingers.is_empty() || self.mouse_pan.is_some() || self.camera.inertia_running()
    }

    pub fn drawing(&self) -> bool {
        self.live.id.is_some()
    }

    pub fn tick(&mut self, now: Instant) {
        self.camera.tick(now);
    }

    pub fn stroke_begin(&mut self, id: u64, pos: [f32; 2], pressure: f32) {
        if self.live.id.is_some() {
            return;
        }
        self.camera.cancel_inertia();
        self.live.id = Some(id);
        self.live.clear();
        self.live.ema = pressure;
        self.stroke_point(id, pos, pressure, false);
    }

    pub fn stroke_point(&mut self, id: u64, pos: [f32; 2], pressure: f32, predicted: bool) {
        if self.live.id != Some(id) {
            return;
        }
        let w = self.camera.screen_to_world(pos);
        let (prev, prev_in) = match self.live.tail.last() {
            Some(t) if predicted => (Some(t), self.live.tail_input),
            _ => (self.live.window.last(), self.live.input),
        };
        let step = (w[0] - prev_in[0]).hypot(w[1] - prev_in[1]) * self.camera.zoom;
        let t = 1.0 - (-step / STREAMLINE_PX.max(1e-6)).exp();
        let p = prev.map_or(w, |p| [p[0] + (w[0] - p[0]) * t, p[1] + (w[1] - p[1]) * t]);
        let mut ema = self.live.ema;
        let r = stroke::radius(STROKE_WIDTH, &mut ema, pressure);
        if predicted {
            self.live.tail_input = w;
            self.live.tail.push([p[0], p[1], r]);
        } else {
            self.live.ema = ema;
            self.live.input = w;
            self.live.tail.clear();
            self.live.push([p[0], p[1], r]);
            self.live.settle(self.camera.zoom);
        }
    }

    pub fn stroke_end(&mut self, id: u64, commit: bool) {
        if self.live.id != Some(id) {
            return;
        }
        self.live.id = None;
        self.live.tail.clear();
        if commit {
            // Streamline lags behind the pointer; land the stroke where the input actually ended.
            if let Some(&[.., r]) = self.live.window.last() {
                self.live.push([self.live.input[0], self.live.input[1], r]);
            }
            let mut pts = std::mem::take(&mut self.live.settled);
            pts.extend_from_slice(self.live.simp.get(1..).unwrap_or(&[]));
            if !pts.is_empty() {
                let layer = self.target_layer();
                self.doc.add_stroke(&layer, &stroke::pack_stroke(&pts, 0));
            }
        }
        self.live.clear();
    }

    pub fn pen(&mut self, id: u64, phase: Phase, pos: [f32; 2], pressure: f32, predicted: bool) {
        match phase {
            Phase::Started if !predicted => self.stroke_begin(id, pos, pressure),
            Phase::Started | Phase::Moved => self.stroke_point(id, pos, pressure, predicted),
            Phase::Ended => {
                if !predicted {
                    self.stroke_point(id, pos, pressure, false);
                }
                self.stroke_end(id, true);
            }
            Phase::Cancelled => self.stroke_end(id, false),
        }
    }

    pub fn live_points(&self) -> impl Iterator<Item = &P3> {
        let l = &self.live;
        l.settled.iter().chain(l.simp.get(1..).unwrap_or(&[])).chain(&l.tail)
    }

    fn finger_state(&self) -> Option<Anchor> {
        let a = self.fingers.first()?.1;
        let Some(b) = self.fingers.get(1).map(|f| f.1) else {
            return Some(Anchor { mid: a, dist: 0.0 });
        };
        Some(Anchor { mid: [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0], dist: (a[0] - b[0]).hypot(a[1] - b[1]) })
    }

    fn reanchor(&mut self, now: Instant) {
        self.anchor = self.finger_state();
        self.camera.begin_pan(now);
    }

    pub fn touch(&mut self, id: u64, phase: Phase, pos: [f32; 2], now: Instant) {
        let ended = matches!(phase, Phase::Ended | Phase::Cancelled);
        let known = self.fingers.iter().position(|f| f.0 == id);
        match (known, ended) {
            (Some(i), true) => {
                self.fingers.remove(i);
            }
            (Some(i), false) => self.fingers[i].1 = pos,
            (None, false) => self.fingers.push((id, pos)),
            (None, true) => return,
        }
        // Palm rejection: while the pen is down, fingers only keep their bookkeeping.
        if self.live.id.is_some() {
            self.anchor = None;
            return;
        }
        match phase {
            Phase::Started => {
                self.camera.cancel_inertia();
                self.reanchor(now);
            }
            _ if ended && self.fingers.is_empty() => {
                if self.anchor.take().is_some() {
                    self.camera.end_pan(now);
                }
            }
            _ if ended => self.reanchor(now),
            _ => {
                let (Some(cur), Some(prev)) = (self.finger_state(), self.anchor.as_ref()) else {
                    // Anchors were dropped under palm rejection: re-anchor without a jump.
                    self.reanchor(now);
                    return;
                };
                self.camera.pan_by([cur.mid[0] - prev.mid[0], cur.mid[1] - prev.mid[1]], now);
                if cur.dist > 0.0 && prev.dist > 0.0 {
                    self.camera.zoom_around(cur.mid, self.camera.zoom * cur.dist / prev.dist);
                }
                self.anchor = Some(cur);
            }
        }
    }

    pub fn pan_begin(&mut self, pos: [f32; 2], now: Instant) {
        self.camera.begin_pan(now);
        self.mouse_pan = Some(pos);
    }

    pub fn pan_to(&mut self, pos: [f32; 2], now: Instant) {
        if let Some(last) = self.mouse_pan {
            self.camera.pan_by([pos[0] - last[0], pos[1] - last[1]], now);
            self.mouse_pan = Some(pos);
        }
    }

    pub fn pan_end(&mut self) {
        self.mouse_pan = None;
        self.camera.cancel_inertia();
    }

    pub fn scroll(&mut self, delta: [f32; 2], pos: [f32; 2], zoom: bool) {
        self.camera.cancel_inertia();
        if zoom {
            // gpui's +y is wheel-up (content down); myelin zooms in on wheel-up.
            self.camera.zoom_around(pos, self.camera.zoom * (0.0025 * delta[1]).exp());
        } else {
            self.camera.offset[0] += delta[0] / self.camera.zoom;
            self.camera.offset[1] += delta[1] / self.camera.zoom;
        }
    }

    pub fn pinch(&mut self, pos: [f32; 2], delta: f32) {
        self.camera.zoom_around(pos, self.camera.zoom * (1.0 + delta));
    }

    pub fn synth(&mut self, n: u32) {
        if self.doc.layers().iter().all(|l| l.strokes == 0) {
            (self.camera.zoom, self.camera.offset) = (0.1, [60.0, 60.0]);
        }
        let layer = self.target_layer();
        let doc = &mut self.doc;
        synth::generate(self.synth_next, n, |pts, color| {
            let l0 = stroke::simplify(pts, color);
            if !l0.is_empty() {
                doc.add_stroke(&layer, &l0);
            }
        });
        self.synth_next += n;
    }

    pub fn clear(&mut self) {
        self.doc = Document::new();
        self.synth_next = 0;
    }
}
