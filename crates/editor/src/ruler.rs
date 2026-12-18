use std::f32::consts::{FRAC_PI_4, PI};

// World units print at 96 DPI, so these are true cm on paper.
pub const PX_PER_CM: f32 = 96.0 / 2.54;
pub const PX_PER_MM: f32 = PX_PER_CM / 10.0;
pub const WIDTH: f32 = 2.0 * PX_PER_CM;
const MIN_LENGTH: f32 = 3.0 * PX_PER_CM;
const ANGLE_SNAP_TOLERANCE: f32 = 3.0 * PI / 180.0;
// Screen px. Each is clamped to a share of the ruler so a zoomed-out ruler stays draggable.
const EDGE_INSIDE_PX: f32 = 10.0;
const EDGE_OUTSIDE_PX: f32 = 24.0;
const END_GRAB_PX: f32 = 12.0;
const KNOB_RADIUS_PX: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Body,
    Rotate,
    Start,
    End,
}

/// A long edge in the ruler's own frame: -1 is the labelled top edge, 1 the bottom.
pub type Side = f32;

#[derive(Clone, Copy)]
struct Drag {
    part: Part,
    from: [f32; 2],
    center: [f32; 2],
    angle: f32,
    length: f32,
}

fn rotate(v: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c]
}

/// The canvas's one straightedge: per-user view state, never written to the document.
#[derive(Clone, Copy)]
pub struct Ruler {
    pub visible: bool,
    pub center: [f32; 2],
    pub angle: f32,
    pub length: f32,
    drag: Option<Drag>,
}

impl Default for Ruler {
    fn default() -> Self {
        Self {
            visible: false,
            center: [0.0; 2],
            angle: 0.0,
            length: MIN_LENGTH,
            drag: None,
        }
    }
}

impl Ruler {
    /// Shows the ruler level across the middle of the world rect `min`..`max`.
    pub fn show(&mut self, min: [f32; 2], max: [f32; 2]) {
        let w = max[0] - min[0];
        *self = Self {
            visible: true,
            length: MIN_LENGTH.max((w * 0.6 / PX_PER_CM).round() * PX_PER_CM),
            center: [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0],
            ..Self::default()
        };
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.drag = None;
    }

    /// The part under a world point. A miss inside the edge band is left to the tool, to draw along.
    pub fn hit(&self, p: [f32; 2], zoom: f32) -> Option<Part> {
        if !self.visible {
            return None;
        }
        let [x, y] = self.to_local(p);
        let half = self.length / 2.0;
        if (x - self.knob_x()).hypot(y) <= self.knob_radius(zoom) {
            return Some(Part::Rotate);
        }
        if y.abs() > WIDTH / 2.0 {
            return None;
        }
        let end_grab = (END_GRAB_PX / zoom).min(self.length / 6.0);
        if (x + half).abs() <= end_grab {
            return Some(Part::Start);
        }
        if (x - half).abs() <= end_grab {
            return Some(Part::End);
        }
        (x.abs() < half && y.abs() < WIDTH / 2.0 - self.edge_inside(zoom)).then_some(Part::Body)
    }

    /// The long edge a stroke starting at `p` should follow, if any.
    pub fn edge_at(&self, p: [f32; 2], zoom: f32) -> Option<Side> {
        if !self.visible {
            return None;
        }
        let [x, y] = self.to_local(p);
        let beyond = y.abs() - WIDTH / 2.0;
        if x.abs() > self.length / 2.0
            || beyond > EDGE_OUTSIDE_PX / zoom
            || beyond < -self.edge_inside(zoom)
        {
            return None;
        }
        Some(if y < 0.0 { -1.0 } else { 1.0 })
    }

    /// `p` slid onto the line `inset` world units outside `side`.
    pub fn project(&self, p: [f32; 2], side: Side, inset: f32) -> [f32; 2] {
        self.to_world([self.to_local(p)[0], side * (WIDTH / 2.0 + inset)])
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Starts dragging whatever part is under `p`; false when it misses.
    pub fn begin_drag(&mut self, p: [f32; 2], zoom: f32) -> bool {
        self.drag = self.hit(p, zoom).map(|part| Drag {
            part,
            from: p,
            center: self.center,
            angle: self.angle,
            length: self.length,
        });
        self.drag.is_some()
    }

    pub fn drag_to(&mut self, p: [f32; 2]) {
        let Some(d) = self.drag else { return };
        match d.part {
            Part::Body => {
                self.center = [
                    d.center[0] + p[0] - d.from[0],
                    d.center[1] + p[1] - d.from[1],
                ]
            }
            Part::Rotate => {
                let turn = (p[1] - d.center[1]).atan2(p[0] - d.center[0])
                    - (d.from[1] - d.center[1]).atan2(d.from[0] - d.center[0]);
                self.angle = snap_angle(d.angle + turn);
            }
            Part::Start | Part::End => {
                // Unit vector toward the dragged end; the opposite end stays put.
                let axis = rotate([if d.part == Part::End { 1.0 } else { -1.0 }, 0.0], d.angle);
                let along = (p[0] - d.from[0]) * axis[0] + (p[1] - d.from[1]) * axis[1];
                self.length = MIN_LENGTH.max(d.length + along);
                let shift = (self.length - d.length) / 2.0;
                self.center = [d.center[0] + axis[0] * shift, d.center[1] + axis[1] * shift];
            }
        }
    }

    pub fn end_drag(&mut self) {
        self.drag = None;
    }

    /// The angle in whole degrees; the ruler is symmetric end to end, so 0° and 180° read the same.
    pub fn degrees(&self) -> i32 {
        (self.angle.to_degrees().round() as i32).rem_euclid(180)
    }

    pub fn knob_x(&self) -> f32 {
        self.length / 2.0 - WIDTH / 2.0
    }

    pub fn knob_radius(&self, zoom: f32) -> f32 {
        (KNOB_RADIUS_PX / zoom).min(WIDTH / 3.0)
    }

    fn edge_inside(&self, zoom: f32) -> f32 {
        (EDGE_INSIDE_PX / zoom).min(WIDTH / 4.0)
    }

    fn to_local(self, p: [f32; 2]) -> [f32; 2] {
        rotate([p[0] - self.center[0], p[1] - self.center[1]], -self.angle)
    }

    pub fn to_world(self, local: [f32; 2]) -> [f32; 2] {
        let p = rotate(local, self.angle);
        [p[0] + self.center[0], p[1] + self.center[1]]
    }
}

fn snap_angle(angle: f32) -> f32 {
    let nearest = (angle / FRAC_PI_4).round() * FRAC_PI_4;
    if (angle - nearest).abs() <= ANGLE_SNAP_TOLERANCE {
        nearest
    } else {
        angle
    }
}
