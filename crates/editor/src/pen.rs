use myelin_core::stroke::{
    self, COMMIT_TOL, Encoded, InputSample, P3, PIPELINE, REFERENCE_WIDTH, STROKE_WIDTH, Style,
    radius, rdp,
};

const SETTLE_PX: f32 = 8.0;
const WINDOW_MAX: usize = 64;

/// Runs retained samples through the pipeline again, under any nib.
pub fn replay(pen: Pen, zoom: f32, samples: &[InputSample]) -> Option<StrokeBuilder> {
    let mut builder = StrokeBuilder::new(pen, samples.first()?.pressure);
    for sample in samples {
        builder.point(sample.pos, sample.pressure, zoom, false);
    }
    Some(builder)
}

/// Retained samples under another nib, turned and stretched as `style` says the stroke was.
pub fn restyle(pen: Pen, style: &Style, samples: &[InputSample]) -> Option<Encoded> {
    let [a, b, c, d] = style.linear();
    let det = a * d - b * c;
    if det == 0.0 || !det.is_finite() || style.pipeline != PIPELINE {
        return None;
    }
    let authored: Vec<_> = samples
        .iter()
        .map(|s| InputSample {
            pos: [
                (d * s.pos[0] - c * s.pos[1]) / det,
                (a * s.pos[1] - b * s.pos[0]) / det,
            ],
            ..*s
        })
        .collect();
    // The stored zoom followed the samples through the scale.
    let zoom = style.zoom * det.abs().sqrt();
    let (record, _) = replay(pen, zoom, &authored)?.finish_record()?;
    let body = stroke::Body::parse(&record.0)?;
    let line = body
        .line()?
        .mapped(|[x, y, r]| [a * x + c * y, b * x + d * y, r], None)?;
    let style = Style {
        zoom: style.zoom,
        scale: style.scale,
        map: style.map,
        ..body.style?
    };
    Some(stroke::encode_record(Some(style), &line, samples))
}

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
    /// What arrived, kept with the stroke so it can be rebuilt with another nib.
    samples: Vec<InputSample>,
    zoom: f32,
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
            samples: Vec::new(),
            zoom: 1.0,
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
            if self.samples.is_empty() {
                self.zoom = zoom;
            }
            self.samples.push(InputSample {
                pos: world,
                pressure,
            });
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

    /// What the committed stroke draws.
    pub fn finish_geometry(self) -> Option<(stroke::Geometry, [P3; 2])> {
        let (record, ends) = self.finish_record()?;
        let body = stroke::Body::parse(&record.0)?;
        Some((body.display(None)?, ends))
    }

    /// The record to commit: a solid centreline, the nib and the input samples.
    pub fn finish_record(mut self) -> Option<(Encoded, [P3; 2])> {
        // Streamline lags behind the pointer; land the stroke where the input actually ended.
        if let Some(&[.., r]) = self.window.last() {
            self.push([self.input[0], self.input[1], r]);
        }
        let mut pts = self.settled;
        pts.extend_from_slice(self.simp.get(1..).unwrap_or(&[]));
        let ends = [*pts.first()?, pts[pts.len() - 1]];
        let style = Style {
            width: self.pen.width.clamp(f32::MIN_POSITIVE, stroke::MAX_WIDTH),
            pressure: self.pen.pressure,
            dashed: self.pen.dashed,
            streamline_px: self.pen.streamline_px,
            zoom: self.zoom,
            scale: 1.0,
            map: None,
            pipeline: PIPELINE,
        };
        // Simplified at the authored width above; stored at the reference width.
        let to_reference = REFERENCE_WIDTH / style.width;
        for p in &mut pts {
            p[2] *= to_reference;
        }
        let line = stroke::from_pen_points(&pts, self.pen.color, None)?;
        Some((
            stroke::encode_record(Some(style), &line, &self.samples),
            ends,
        ))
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
