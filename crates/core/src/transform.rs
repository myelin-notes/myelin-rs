use crate::stroke;
/// Scale along the local axes, rotate around local zero, then translate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    translation: [f32; 2],
    scale: [f32; 2],
    radians: f32,
}

impl Transform {
    pub const IDENTITY: Self = Self {
        translation: [0.; 2],
        scale: [1.; 2],
        radians: 0.,
    };

    pub fn new(translation: [f32; 2], scale: [f32; 2], radians: f32) -> Option<Self> {
        translation
            .into_iter()
            .chain(scale)
            .chain([radians])
            .all(f32::is_finite)
            .then_some(Self {
                translation,
                scale,
                radians,
            })
    }

    pub fn translation(self) -> [f32; 2] {
        self.translation
    }

    pub fn scale(self) -> [f32; 2] {
        self.scale
    }

    pub fn radians(self) -> f32 {
        self.radians
    }

    pub fn to_world(self, local: [f32; 2]) -> Option<[f32; 2]> {
        let [sx, sy] = self.scale.map(f64::from);
        let [x, y] = local.map(f64::from);
        let [tx, ty] = self.translation.map(f64::from);
        let (sine, cosine) = self.rotation();
        let (x, y) = (x * sx, y * sy);
        finite_point([x * cosine - y * sine + tx, x * sine + y * cosine + ty])
    }

    pub fn to_local(self, world: [f32; 2]) -> Option<[f32; 2]> {
        let [sx, sy] = self.scale.map(f64::from);
        if sx == 0. || sy == 0. {
            return None;
        }
        let [x, y] = world.map(f64::from);
        let [tx, ty] = self.translation.map(f64::from);
        let (sine, cosine) = self.rotation();
        let (x, y) = (x - tx, y - ty);
        finite_point([(x * cosine + y * sine) / sx, (y * cosine - x * sine) / sy])
    }

    /// Conservative world AABB from a local [min x, min y, max x, max y] AABB.
    pub fn world_bounds(self, [left, top, right, bottom]: [f32; 4]) -> Option<[f32; 4]> {
        if left > right || top > bottom {
            return None;
        }
        let [x, y] = self.to_world([left, top])?;
        let mut bounds = [x, y, x, y];
        for corner in [[right, top], [left, bottom], [right, bottom]] {
            let [x, y] = self.to_world(corner)?;
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
        }
        Some(bounds)
    }

    /// The layout-to-world map of a block whose local zero sits at `pivot`; `None` when identity.
    pub fn around(self, pivot: [f32; 2]) -> Option<Affine> {
        if self == Self::IDENTITY {
            return None;
        }
        let (sine, cosine) = self.rotation();
        let [sx, sy] = self.scale.map(f64::from);
        let m = [cosine * sx, sine * sx, -sine * sy, cosine * sy];
        let [px, py] = pivot.map(f64::from);
        let [tx, ty] = self.translation.map(f64::from);
        Some(Affine {
            m,
            d: [
                px + tx - (m[0] * px + m[2] * py),
                py + ty - (m[1] * px + m[3] * py),
            ],
        })
    }

    fn rotation(self) -> (f64, f64) {
        if self.radians == 0. {
            (0., 1.)
        } else {
            f64::from(self.radians).sin_cos()
        }
    }
}

/// `world = m * layout + d`, `m` column-major. Kept in f64 so far-off blocks don't lose precision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    m: [f64; 4],
    d: [f64; 2],
}

impl Affine {
    pub fn linear(self) -> [f32; 4] {
        self.m.map(|v| v as f32)
    }

    pub fn apply(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [x, y] = [f64::from(x), f64::from(y)];
        [
            (self.m[0] * x + self.m[2] * y + self.d[0]) as f32,
            (self.m[1] * x + self.m[3] * y + self.d[1]) as f32,
        ]
    }

    /// `apply` without the translation, for deltas and axes.
    pub fn vector(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [x, y] = [f64::from(x), f64::from(y)];
        [
            (self.m[0] * x + self.m[2] * y) as f32,
            (self.m[1] * x + self.m[3] * y) as f32,
        ]
    }

    /// `None` when a zero or unrepresentable scale collapses the block.
    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d] = self.m;
        let det = a * d - b * c;
        let m = [d / det, -b / det, -c / det, a / det];
        let [x, y] = self.d;
        let inverse = Self {
            m,
            d: [-(m[0] * x + m[2] * y), -(m[1] * x + m[3] * y)],
        };
        inverse
            .m
            .iter()
            .chain(&inverse.d)
            .all(|v| v.is_finite())
            .then_some(inverse)
    }

    /// The world box [x, y, w, h] around a layout box.
    pub fn bounds(self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let corners = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]].map(|p| self.apply(p));
        let [mut x0, mut y0] = corners[0];
        let [mut x1, mut y1] = corners[0];
        for [x, y] in corners {
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        [x0, y0, x1 - x0, y1 - y0]
    }

    /// The lengths the two local axes are stretched to.
    pub fn stretch(self) -> [f32; 2] {
        let [a, b, c, d] = self.m;
        [a.hypot(b) as f32, c.hypot(d) as f32]
    }

    /// Unrotated with equal positive scales, which is all an unrotatable overlay can follow.
    pub fn is_upright(self) -> bool {
        let [a, b, c, d] = self.m;
        b == 0. && c == 0. && a == d && a > 0.
    }

    /// A stroke record as this map shows it, samples included.
    pub fn record(self, bytes: &[u8]) -> Option<Vec<u8>> {
        self.mapped_record(bytes, true)
    }

    /// A geometry override: no samples, which are recovered from the backing.
    pub(crate) fn override_record(self, bytes: &[u8]) -> Option<Vec<u8>> {
        self.mapped_record(bytes, false)
    }

    fn mapped_record(self, bytes: &[u8], sampled: bool) -> Option<Vec<u8>> {
        let [a, b, c, d] = self.m;
        let k = (a * d - b * c).abs().sqrt() as f32;
        let parsed = stroke::Body::parse(bytes)?;
        let radius = if parsed.style.is_some() { 1. } else { k };
        let line = parsed.line()?.mapped(
            |[x, y, r]| {
                let [x, y] = self.apply([x, y]);
                [x, y, r * radius]
            },
            None,
        )?;
        let Some(style) = parsed.style else {
            return Some(line.bytes().into_owned());
        };
        let mut style = style.transformed(self.linear());
        let mut samples = Vec::new();
        if sampled {
            // Stabilisation is in screen pixels, so it follows the samples through the zoom.
            style.zoom = (style.zoom / k).clamp(f32::MIN_POSITIVE, f32::MAX);
            samples = parsed.samples().unwrap_or_default();
            for sample in &mut samples {
                sample.pos = self.apply(sample.pos);
            }
        }
        Some(stroke::encode_record(Some(style), &line, &samples).0)
    }

    /// `outer` after this map.
    pub fn then(self, outer: Self) -> Self {
        let [a, b, c, d] = outer.m;
        let [e, f, g, h] = self.m;
        let [x, y] = self.d;
        Self {
            m: [a * e + c * f, b * e + d * f, a * g + c * h, b * g + d * h],
            d: [a * x + c * y + outer.d[0], b * x + d * y + outer.d[1]],
        }
    }

    /// This map as ink shown at `scale * local + offset` must apply it to `local`.
    pub(crate) fn seen_from(self, offset: [f32; 2], scale: f32) -> Self {
        let [a, b, c, d] = self.m;
        let [x, y] = offset.map(f64::from);
        let s = f64::from(scale);
        Self {
            m: self.m,
            d: [
                (a * x + c * y + self.d[0] - x) / s,
                (b * x + d * y + self.d[1] - y) / s,
            ],
        }
    }

    /// Without the translation.
    pub(crate) fn turning(self) -> Self {
        Self { d: [0.; 2], ..self }
    }

    pub(crate) fn is_identity_linear(self) -> bool {
        self.m == [1., 0., 0., 1.]
    }

    /// Shows the box `from` at `to`, scaled uniformly by the larger side as ink resizes are.
    pub fn between(from: [f32; 4], to: [f32; 4]) -> Self {
        let at = stroke::remap(from, to);
        let [x, y, k] = at([0., 0., 1.]);
        Self {
            m: [f64::from(k), 0., 0., f64::from(k)],
            d: [f64::from(x), f64::from(y)],
        }
    }

    /// The nearest upright map that keeps `center` where this one shows it.
    pub fn upright(self, center: [f32; 2]) -> Self {
        let [sx, sy] = self.stretch().map(f64::from);
        let k = (sx * sy).sqrt();
        let k = if k > 0. && k.is_finite() { k } else { 1. };
        let at = self.apply(center);
        Self {
            m: [k, 0., 0., k],
            d: [0, 1].map(|i| f64::from(at[i]) - k * f64::from(center[i])),
        }
    }
}

fn finite_point(point: [f64; 2]) -> Option<[f32; 2]> {
    let point = point.map(|coordinate| coordinate as f32);
    point.into_iter().all(f32::is_finite).then_some(point)
}

pub(crate) const TRANSLATION: &str = "transformTranslation";
pub(crate) const SCALE: &str = "transformScale";
pub(crate) const ROTATION: &str = "transformRotation";

pub(crate) fn pair(bytes: [f32; 2]) -> yrs::Any {
    yrs::Any::Buffer(bytes.into_iter().flat_map(f32::to_le_bytes).collect())
}

pub(crate) fn read(txn: &impl yrs::ReadTxn, block: &yrs::MapRef) -> Transform {
    use yrs::{Any, Map, Out};
    let pair = |key| {
        let Some(Out::Any(Any::Buffer(bytes))) = block.get(txn, key) else {
            return None;
        };
        let [a, b, c, d, e, f, g, h] = bytes.as_ref() else {
            return None;
        };
        finite_point([
            f64::from(f32::from_le_bytes([*a, *b, *c, *d])),
            f64::from(f32::from_le_bytes([*e, *f, *g, *h])),
        ])
    };
    let rotation = crate::doc::number(block.get(txn, ROTATION))
        .map(|value| value as f32)
        .filter(|value| value.is_finite());
    Transform {
        translation: pair(TRANSLATION).unwrap_or([0.; 2]),
        scale: pair(SCALE).unwrap_or([1.; 2]),
        radians: rotation.unwrap_or(0.),
    }
}
