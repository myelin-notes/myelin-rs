use myelin_core::stroke::{self, COMMIT_TOL, P3, STROKE_WIDTH, radius, rdp};

const SETTLE_PX: f32 = 8.0;
const WINDOW_MAX: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    pub width: f32,
    /// Off behaves as constant pressure 0.5.
    pub pressure: bool,
    // Streamline length in screen px (0 = raw); an EMA over path length, since a per-event lerp vanishes on a 1000 Hz mouse.
    pub streamline_px: f32,
    pub dashed: bool,
    pub color: u8,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            width: STROKE_WIDTH,
            pressure: true,
            streamline_px: 3.0,
            dashed: false,
            color: 0,
        }
    }
}

pub struct StrokeBuilder {
    pen: Pen,
    settled: Vec<P3>,
    window: Vec<P3>,
    simp: Vec<P3>,
    scratch: Vec<(usize, usize)>,
    tail: Vec<P3>,
    ema: f32,
    input: [f32; 2],
    tail_input: [f32; 2],
}

impl StrokeBuilder {
    pub fn new(pen: Pen, pressure: f32) -> Self {
        Self {
            pen,
            settled: Vec::new(),
            window: Vec::new(),
            simp: Vec::new(),
            scratch: Vec::new(),
            tail: Vec::new(),
            ema: if pen.pressure { pressure } else { 0.5 },
            input: [0.0; 2],
            tail_input: [0.0; 2],
        }
    }

    pub fn point(&mut self, world: [f32; 2], pressure: f32, zoom: f32, predicted: bool) {
        let (prev, prev_in) = match self.tail.last() {
            Some(t) if predicted => (Some(t), self.tail_input),
            _ => (self.window.last(), self.input),
        };
        let step = (world[0] - prev_in[0]).hypot(world[1] - prev_in[1]) * zoom;
        let t = 1.0 - (-step / self.pen.streamline_px.max(1e-6)).exp();
        let p = prev.map_or(world, |p| {
            [p[0] + (world[0] - p[0]) * t, p[1] + (world[1] - p[1]) * t]
        });
        let mut ema = self.ema;
        let r = radius(
            self.pen.width,
            &mut ema,
            if self.pen.pressure { pressure } else { 0.5 },
        );
        if predicted {
            self.tail_input = world;
            self.tail.push([p[0], p[1], r]);
        } else {
            self.ema = ema;
            self.input = world;
            self.tail.clear();
            self.push([p[0], p[1], r]);
            self.settle(zoom);
        }
    }

    pub fn pen(&self) -> Pen {
        self.pen
    }

    pub fn set_color(&mut self, color: u8) {
        self.pen.color = color;
    }

    pub fn points(&self) -> impl Iterator<Item = &P3> {
        self.settled
            .iter()
            .chain(self.simp.get(1..).unwrap_or(&[]))
            .chain(&self.tail)
    }

    /// Packed records in the pen's style plus the first and last points; `None` if no input arrived.
    pub fn finish(self) -> Option<(Vec<[u32; 2]>, [P3; 2])> {
        let (stroke::Geometry::Packed(words), ends) = self.finish_geometry()? else {
            return None;
        };
        Some((words, ends))
    }

    pub fn finish_geometry(mut self) -> Option<(stroke::Geometry, [P3; 2])> {
        // Streamline lags behind the pointer; land the stroke where the input actually ended.
        if let Some(&[.., r]) = self.window.last() {
            self.push([self.input[0], self.input[1], r]);
        }
        let mut pts = self.settled;
        pts.extend_from_slice(self.simp.get(1..).unwrap_or(&[]));
        let ends = [*pts.first()?, pts[pts.len() - 1]];
        let geometry = stroke::from_pen_points(
            &pts,
            self.pen.color,
            self.pen.dashed.then_some(self.pen.width),
        )?;
        Some((geometry, ends))
    }

    fn resimplify(&mut self) {
        rdp(&self.window, COMMIT_TOL, &mut self.simp, &mut self.scratch);
    }

    // The anchor (window[0]) must stay equal to settled.last().
    fn push(&mut self, p: P3) {
        match self.window.as_mut_slice() {
            [] => {
                self.settled.push(p);
                self.window.push(p);
                self.simp.push(p);
                return;
            }
            // Measured from the point before the tip: against the tip itself, a slow run of tiny steps would never add up.
            [.., q, l] if (l[0] - q[0]).hypot(l[1] - q[1]) < 1.0 / 16.0 => *l = p,
            _ => self.window.push(p),
        }
        self.resimplify();
    }

    fn settle_to(&mut self, k: usize) {
        self.settled.extend_from_slice(&self.simp[1..=k]);
        // rdp keeps copies of window points in order, so the first match is the kept one.
        let at = self
            .window
            .iter()
            .skip(1)
            .position(|w| *w == self.simp[k])
            .map_or(0, |i| i + 1);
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
