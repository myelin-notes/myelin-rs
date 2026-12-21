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

    fn rotation(self) -> (f64, f64) {
        if self.radians == 0. {
            (0., 1.)
        } else {
            f64::from(self.radians).sin_cos()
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
