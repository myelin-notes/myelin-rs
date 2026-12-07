/// Geometry lives in the unit square of the block's rect, so moving or resizing a shape only rewrites the rect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Line([[f32; 2]; 2]),
    Rect,
    Ellipse,
    Triangle([[f32; 2]; 3]),
}

const ELLIPSE_SEGMENTS: usize = 64;

impl Shape {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Line(_) => "line",
            Self::Rect => "rect",
            Self::Ellipse => "ellipse",
            Self::Triangle(_) => "triangle",
        }
    }

    pub fn unit_points(&self) -> Vec<f32> {
        match self {
            Self::Line(p) => p.as_flattened().to_vec(),
            Self::Triangle(p) => p.as_flattened().to_vec(),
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
            Self::Rect => [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(at).to_vec(),
            Self::Ellipse => (0..ELLIPSE_SEGMENTS)
                .map(|i| {
                    let a = i as f32 / ELLIPSE_SEGMENTS as f32 * std::f32::consts::TAU;
                    at([0.5 + 0.5 * a.cos(), 0.5 + 0.5 * a.sin()])
                })
                .collect(),
        }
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
    let t = if len2 > 0.0 { (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p[0] - (a[0] + t * abx)).hypot(p[1] - (a[1] + t * aby))
}

fn inside(poly: &[[f32; 2]], p: [f32; 2]) -> bool {
    let mut in_poly = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            in_poly = !in_poly;
        }
        j = i;
    }
    in_poly
}
