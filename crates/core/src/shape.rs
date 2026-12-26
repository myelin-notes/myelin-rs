use crate::stroke;

/// Geometry lives in the unit square of the block's rect, so moving or resizing a shape only rewrites the rect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Line([[f32; 2]; 2]),
    Rect,
    Ellipse,
    Triangle([[f32; 2]; 3]),
    /// A rect whose corners were edited apart; may be concave.
    Quad([[f32; 2]; 4]),
}

const ELLIPSE_SEGMENTS: usize = 64;

impl Shape {
    /// Ink records for the outline of the shape at `rect`: the stroke engine draws it, round-capped and dashed like a pen stroke.
    pub fn outline(
        &self,
        rect: [f32; 4],
        size: f32,
        dashed: bool,
        color: u8,
        out: &mut Vec<[u32; 2]>,
    ) {
        let mut pts: Vec<stroke::P3> = self
            .path(rect)
            .into_iter()
            .map(|[x, y]| [x, y, size / 2.0])
            .collect();
        if self.closed() {
            pts.push(pts[0]);
        }
        let runs = if dashed {
            let (on, off) = stroke::dash_pattern(size);
            stroke::dash(&pts, on, off)
        } else {
            pts.iter().enumerate().map(|(i, &p)| (p, i > 0)).collect()
        };
        if matches!(self, Shape::Ellipse) {
            return out.extend(stroke::pack_dashed(&runs, color));
        }
        // The ink shader splines through every point, which bows polygon edges; restart the stroke at each corner so edges stay straight.
        let mut split = Vec::with_capacity(runs.len() * 2);
        for (i, &(p, cont)) in runs.iter().enumerate() {
            split.push((p, cont));
            if cont && runs.get(i + 1).is_some_and(|n| n.1) {
                split.push((p, false));
            }
        }
        out.extend(stroke::pack_dashed(&split, color));
    }

    pub const fn name(&self) -> &'static str {
        match self {
            Self::Line(_) => "line",
            Self::Rect => "rect",
            Self::Ellipse => "ellipse",
            Self::Triangle(_) => "triangle",
            Self::Quad(_) => "quad",
        }
    }

    pub fn unit_points(&self) -> Vec<f32> {
        match self {
            Self::Line(p) => p.as_flattened().to_vec(),
            Self::Triangle(p) => p.as_flattened().to_vec(),
            Self::Quad(p) => p.as_flattened().to_vec(),
            Self::Rect | Self::Ellipse => Vec::new(),
        }
    }

    /// `None` when the name is unknown or `pts` has the wrong length or a non-finite value.
    pub fn from_parts(name: &str, pts: &[f32]) -> Option<Self> {
        if pts.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let pair = |i: usize| [pts[i], pts[i + 1]];
        match (name, pts.len()) {
            ("line", 4) => Some(Self::Line([pair(0), pair(2)])),
            ("triangle", 6) => Some(Self::Triangle([pair(0), pair(2), pair(4)])),
            ("quad", 8) => Some(Self::Quad([pair(0), pair(2), pair(4), pair(6)])),
            ("rect", 0) => Some(Self::Rect),
            ("ellipse", 0) => Some(Self::Ellipse),
            _ => None,
        }
    }

    pub fn closed(&self) -> bool {
        !matches!(self, Self::Line(_))
    }

    /// The outline in world units for a block at `rect`; ellipses are sampled.
    pub fn path(&self, rect: [f32; 4]) -> Vec<[f32; 2]> {
        let at = |p: [f32; 2]| [rect[0] + p[0] * rect[2], rect[1] + p[1] * rect[3]];
        match self {
            Self::Line(p) => p.map(at).to_vec(),
            Self::Triangle(p) => p.map(at).to_vec(),
            Self::Quad(p) => p.map(at).to_vec(),
            Self::Rect => [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
                .map(at)
                .to_vec(),
            Self::Ellipse => (0..ELLIPSE_SEGMENTS)
                .map(|i| {
                    let a = i as f32 / ELLIPSE_SEGMENTS as f32 * std::f32::consts::TAU;
                    at([0.5 + 0.5 * a.cos(), 0.5 + 0.5 * a.sin()])
                })
                .collect(),
        }
    }

    /// Editable points in world units: the vertices, or for an ellipse the right-hand radius handle.
    pub fn vertices(&self, rect: [f32; 4]) -> Vec<[f32; 2]> {
        match self {
            Self::Ellipse => vec![[rect[0] + rect[2], rect[1] + rect[3] / 2.0]],
            _ => self.path(rect),
        }
    }

    pub fn is_box(&self) -> bool {
        matches!(self, Self::Rect | Self::Ellipse)
    }

    /// A rect's corners in path order, clockwise from the top left.
    pub fn box_corners(r: [f32; 4]) -> [[f32; 2]; 4] {
        [
            [r[0], r[1]],
            [r[0] + r[2], r[1]],
            [r[0] + r[2], r[1] + r[3]],
            [r[0], r[1] + r[3]],
        ]
    }

    /// `rect` after dragging corner `index` to `to`, the opposite corner staying put.
    pub fn drag_corner(rect: [f32; 4], index: usize, to: [f32; 2]) -> [f32; 4] {
        let c = Self::box_corners(rect)[(index + 2) % 4];
        [
            c[0].min(to[0]),
            c[1].min(to[1]),
            (to[0] - c[0]).abs(),
            (to[1] - c[1]).abs(),
        ]
    }

    /// The shape and rect after dragging editable point `index` to `to` (world units); `None` for an unknown index.
    /// A rect becomes a quad, an ellipse becomes a circle about its centre, and the rect always re-fits the points.
    pub fn move_vertex(
        &self,
        rect: [f32; 4],
        index: usize,
        to: [f32; 2],
    ) -> Option<(Self, [f32; 4])> {
        if matches!(self, Self::Ellipse) {
            if index != 0 {
                return None;
            }
            let c = [rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0];
            let r = (to[0] - c[0]).hypot(to[1] - c[1]).max(1.0);
            return Some((Self::Ellipse, [c[0] - r, c[1] - r, 2.0 * r, 2.0 * r]));
        }
        let mut pts = self.path(rect);
        *pts.get_mut(index)? = to;
        Self::fit(&pts)
    }

    /// The line, triangle or quad through 2, 3 or 4 world points, with the rect that bounds them.
    pub fn fit(pts: &[[f32; 2]]) -> Option<(Self, [f32; 4])> {
        if !(2..=4).contains(&pts.len()) {
            return None;
        }
        let min = pts
            .iter()
            .fold([f32::MAX; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
        let max = pts
            .iter()
            .fold([f32::MIN; 2], |m, p| [m[0].max(p[0]), m[1].max(p[1])]);
        let (w, h) = (max[0] - min[0], max[1] - min[1]);
        // A flat axis has no extent to divide by; its unit coordinate is 0.
        let unit = |p: &[f32; 2]| {
            [
                if w > 0.0 { (p[0] - min[0]) / w } else { 0.0 },
                if h > 0.0 { (p[1] - min[1]) / h } else { 0.0 },
            ]
        };
        let u: Vec<_> = pts.iter().map(unit).collect();
        let shape = match u.len() {
            2 => Self::Line([u[0], u[1]]),
            3 => Self::Triangle([u[0], u[1], u[2]]),
            _ => Self::Quad([u[0], u[1], u[2], u[3]]),
        };
        Some((shape, [min[0], min[1], w, h]))
    }

    /// Whether `p` touches the stroke (`size` wide, widened by `tol`), or the interior when `filled`.
    pub fn hits(&self, rect: [f32; 4], size: f32, filled: bool, p: [f32; 2], tol: f32) -> bool {
        let path = self.path(rect);
        if filled && self.closed() && inside(&path, p) {
            return true;
        }
        let reach = tol + size / 2.0;
        let n = path.len();
        let segments = if self.closed() { n } else { n - 1 };
        (0..segments).any(|i| dist_to_segment(p, path[i], path[(i + 1) % n]) <= reach)
    }
}

fn dist_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
    let len2 = abx * abx + aby * aby;
    let t = if len2 > 0.0 {
        (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - (a[0] + t * abx)).hypot(p[1] - (a[1] + t * aby))
}

/// Even-odd test against the closed polygon `poly`.
pub fn inside(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut in_poly = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            in_poly = !in_poly;
        }
        j = i;
    }
    in_poly
}
