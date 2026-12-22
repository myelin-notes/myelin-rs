use super::*;
use std::ops::Range;

const TAG: &[u8; 4] = b"IKW\x01";
const MAX_COORD: f32 = (1 << 23) as f32;
const MAX_POINTS: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub point: P3,
    pub color: u8,
    pub connected: bool,
}

impl Sample {
    fn valid(self) -> bool {
        self.point
            .into_iter()
            .all(|v| v.is_finite() && v.abs() <= MAX_COORD)
            && self.point[2] >= 0.0
    }

    fn fits_packed(self) -> bool {
        let rounded = self.point.map(|v| (v * 16.).round());
        (-2097152.0..2097152.0).contains(&rounded[0])
            && (-2097152.0..2097152.0).contains(&rounded[1])
            && rounded[2] <= 1023.
    }

    pub fn gpu_words(self) -> [u32; 4] {
        let [x, y, r] = self.point.map(f32::to_bits);
        [
            x,
            y,
            r,
            u32::from(self.color) | (u32::from(self.connected) << 8),
        ]
    }

    fn from_packed(word: [u32; 2]) -> Self {
        let (point, color, connected) = unpack(word);
        Self {
            point,
            color,
            connected,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    Packed(Vec<[u32; 2]>),
    Wide(Vec<Sample>),
}

impl Geometry {
    pub fn from_samples(mut samples: Vec<Sample>) -> Option<Self> {
        if samples.is_empty()
            || samples.len() > MAX_POINTS
            || !samples.iter().all(|p| p.valid())
        {
            return None;
        }
        samples[0].connected = false;
        if samples.len() == 1 {
            samples.push(Sample {
                connected: true,
                ..samples[0]
            });
        }
        if samples.iter().all(|p| p.fits_packed()) {
            Some(Self::Packed(
                samples
                    .iter()
                    .map(|p| pack(p.point, p.color, p.connected))
                    .collect(),
            ))
        } else {
            Some(Self::Wide(samples))
        }
    }

    pub fn samples(&self) -> impl Iterator<Item = Sample> + '_ {
        let (packed, wide) = match self {
            Self::Packed(v) => (v.as_slice(), &[][..]),
            Self::Wide(v) => (&[][..], v.as_slice()),
        };
        packed
            .iter()
            .copied()
            .map(Sample::from_packed)
            .chain(wide.iter().copied())
    }

    pub(crate) fn bytes(&self) -> std::borrow::Cow<'_, [u8]> {
        match self {
            Self::Packed(words) => sample_bytes(words),
            Self::Wide(samples) => {
                let mut out = Vec::with_capacity(4 + 16 * samples.len());
                out.extend_from_slice(TAG);
                for sample in samples {
                    out.extend(sample.gpu_words().into_iter().flat_map(u32::to_le_bytes));
                }
                std::borrow::Cow::Owned(out)
            }
        }
    }

    /// What a record body draws with its own style.
    pub(crate) fn read(bytes: &[u8]) -> Option<Self> {
        Body::parse(bytes)?.display(None)
    }

    pub(super) fn read_bare(bytes: &[u8]) -> Option<Self> {
        if is_packed(bytes) {
            return Some(Self::Packed(sample_words(bytes)));
        }
        let samples = read_wide(bytes)?;
        Some(Self::Wide(samples))
    }

    pub fn bounds(&self) -> [f32; 4] {
        match self {
            Self::Packed(words) => bounds(words),
            Self::Wide(_) => self.samples().fold(
                [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
                |[x0, y0, x1, y1],
                 Sample {
                     point: [x, y, r], ..
                 }| {
                    [x0.min(x - r), y0.min(y - r), x1.max(x + r), y1.max(y + r)]
                },
            ),
        }
    }

    pub fn hits(&self, p: [f32; 2], tolerance: f32) -> bool {
        match self {
            Self::Packed(words) => hits(words, p, tolerance),
            Self::Wide(samples) => samples.windows(2).any(|w| {
                let (a, b) = (w[0].point, w[1].point);
                w[1].connected && !circle_ranges(a, b, p, tolerance).is_empty()
            }),
        }
    }

    pub fn scale_range(&self) -> [f32; 2] {
        match self {
            Self::Packed(words) => scale_range(words),
            Self::Wide(_) => [0.0, f32::INFINITY],
        }
    }

    pub fn mapped(&self, map: impl Fn(P3) -> P3, color: Option<u8>) -> Option<Self> {
        self.map_samples(map, color, false)
    }

    pub(crate) fn placed(
        &self,
        [dx, dy]: [f32; 2],
        scale: f32,
        color: Option<u8>,
    ) -> Option<Self> {
        if !scale.is_finite() || scale <= 0. {
            return None;
        }
        self.map_samples(
            |[x, y, r]| [x * scale + dx, y * scale + dy, r * scale],
            color,
            scale != 1.,
        )
    }

    fn map_samples(
        &self,
        map: impl Fn(P3) -> P3,
        color: Option<u8>,
        preserve_precision: bool,
    ) -> Option<Self> {
        let samples: Vec<_> = self
            .samples()
            .map(|p| Sample {
                point: map(p.point),
                color: color.map_or(p.color, |c| recolor(p.color, c)),
                ..p
            })
            .collect();
        if preserve_precision || matches!(self, Self::Wide(_)) {
            samples
                .iter()
                .all(|sample| sample.valid())
                .then_some(Self::Wide(samples))
        } else {
            Self::from_samples(samples)
        }
    }

    pub(crate) fn erased(
        &self,
        span: Range<u64>,
        circles: &[([f32; 2], f32)],
        factor: f32,
    ) -> Vec<Range<u64>> {
        match self {
            Self::Packed(w) => erased_intervals(w, span, circles, factor),
            Self::Wide(samples) => erase_wide(samples, span, circles, factor),
        }
    }

    pub(crate) fn surviving(&self, gaps: &[Range<u64>]) -> Vec<(Range<u64>, Self)> {
        match self {
            Self::Packed(w) => surviving_runs(w, gaps)
                .into_iter()
                .map(|(span, p)| (span, Self::Packed(p)))
                .collect(),
            Self::Wide(samples) => surviving_wide(samples, gaps),
        }
    }
}

/// Select geometry before quantization for both committed and preview pen ink.
pub fn from_pen_points(points: &[P3], color: u8, dashed: Option<f32>) -> Option<Geometry> {
    if points.is_empty()
        || !points.iter().all(|&point| {
            (Sample {
                point,
                color,
                connected: false,
            })
            .valid()
        })
    {
        return None;
    }
    if let Some(width) = dashed {
        if !width.is_finite() {
            return None;
        }
        let (on, off) = dash_pattern(width);
        let period = on + off;
        let length: f32 = points
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        if 2. * length / period + points.len() as f32 > MAX_POINTS as f32 {
            return None;
        }
        let dashed = dash(points, on, off);
        if dashed.iter().all(|&(point, connected)| {
            (Sample {
                point,
                color,
                connected,
            })
            .fits_packed()
        }) {
            return Some(Geometry::Packed(pack_dashed(&dashed, color)));
        }
        return Geometry::from_samples(
            dashed
                .into_iter()
                .map(|(point, connected)| Sample {
                    point,
                    color,
                    connected,
                })
                .collect(),
        );
    }
    if points.iter().all(|&point| {
        (Sample {
            point,
            color,
            connected: false,
        })
        .fits_packed()
    }) {
        return Some(Geometry::Packed(pack_stroke(points, color)));
    }
    Geometry::from_samples(
        points
            .iter()
            .enumerate()
            .map(|(index, &point)| Sample {
                point,
                color,
                connected: index != 0,
            })
            .collect(),
    )
}

pub(crate) fn is_packed(bytes: &[u8]) -> bool {
    bytes.len() >= 16 && bytes.len().is_multiple_of(8) && !record::is_styled(bytes)
}

pub(crate) fn valid_geometry(bytes: &[u8]) -> bool {
    Body::parse(bytes).is_some()
}

pub(super) fn valid_wide(bytes: &[u8]) -> bool {
    wide_samples(bytes).is_some_and(|mut points| points.all(|p| p.is_some()))
}

fn read_wide(bytes: &[u8]) -> Option<Vec<Sample>> {
    wide_samples(bytes)?.collect()
}

fn wide_samples(bytes: &[u8]) -> Option<impl Iterator<Item = Option<Sample>> + '_> {
    let bytes = bytes.strip_prefix(TAG)?;
    if bytes.len() < 32 || !bytes.len().is_multiple_of(16) || bytes.len() / 16 > MAX_POINTS {
        return None;
    }
    Some(bytes.chunks_exact(16).enumerate().map(|(i, chunk)| {
        let word = |j| u32::from_le_bytes(chunk[j..j + 4].try_into().unwrap());
        let flags = word(12);
        let sample = Sample {
            point: [0, 4, 8].map(|j| f32::from_bits(word(j))),
            color: flags as u8,
            connected: flags & 256 != 0,
        };
        (sample.valid() && flags < 512 && (i != 0 || !sample.connected)).then_some(sample)
    }))
}

fn segments(samples: &[Sample]) -> impl Iterator<Item = (P3, Sample, u64)> + '_ {
    samples.iter().enumerate().map(|(i, b)| {
        if !b.connected || i == 0 {
            return (b.point, *b, 1);
        }
        let a = samples[i - 1].point;
        let [x, y, _] = b.point;
        let length = (f64::from(x) - f64::from(a[0])).hypot(f64::from(y) - f64::from(a[1]));
        (a, *b, ((length / 2.).ceil() as u64).max(1))
    })
}

// The swept linear-radius segment is inside a circle where this quadratic is
// nonpositive. Partition at roots to handle decreasing as well as growing radii.
fn circle_ranges(a: P3, b: P3, center: [f32; 2], radius: f32) -> Vec<[f64; 2]> {
    if !radius.is_finite() || radius < 0. || !center.iter().all(|v| v.is_finite()) {
        return Vec::new();
    }
    let [ax, ay, ar] = a.map(f64::from);
    let [bx, by, br] = b.map(f64::from);
    let [x, y] = center.map(f64::from);
    let (dx, dy, dr) = (bx - ax, by - ay, br - ar);
    let (ox, oy, r) = (ax - x, ay - y, ar + f64::from(radius));
    let (aa, bb, cc) = (
        dx * dx + dy * dy - dr * dr,
        2. * (ox * dx + oy * dy - r * dr),
        ox * ox + oy * oy - r * r,
    );
    let value = |t| (aa * t + bb) * t + cc;
    let mut edges = vec![0., 1.];
    let mut root = |t: f64| {
        if (0.0..=1.0).contains(&t) {
            edges.push(t);
        }
    };
    if aa == 0. {
        if bb != 0. {
            root(-cc / bb);
        }
    } else {
        let d = bb * bb - 4. * aa * cc;
        if d >= 0. {
            let q = -0.5 * (bb + d.sqrt().copysign(bb));
            if q == 0. {
                root(-bb / (2. * aa));
            } else {
                root(q / aa);
                root(cc / q);
            }
        }
    }
    edges.sort_unstable_by(f64::total_cmp);
    edges
        .windows(2)
        .filter_map(|w| (value((w[0] + w[1]) * 0.5) <= 0.).then_some([w[0], w[1]]))
        .collect()
}

fn erase_wide(
    samples: &[Sample],
    span: Range<u64>,
    circles: &[([f32; 2], f32)],
    factor: f32,
) -> Vec<Range<u64>> {
    let mut cursor = 0;
    let mut gaps = Vec::new();
    for (a, b, steps) in segments(samples) {
        for &(center, radius) in circles {
            let wide = |[x, y, r]: P3| [x, y, r * factor];
            for [lo, hi] in circle_ranges(wide(a), wide(b.point), center, radius) {
                let first = ((lo * steps as f64).ceil() as u64).max(1);
                let last = ((hi * steps as f64).floor() as u64).min(steps);
                if first <= last {
                    let from = (cursor + first - 1).max(span.start);
                    let to = (cursor + last).min(span.end);
                    if from < to {
                        gaps.push(from..to);
                    }
                }
            }
        }
        cursor += steps;
    }
    gaps.sort_unstable_by_key(|gap| gap.start);
    let mut out: Vec<Range<u64>> = Vec::new();
    for gap in gaps {
        if let Some(previous) = out.last_mut().filter(|p| p.end >= gap.start) {
            previous.end = previous.end.max(gap.end);
        } else {
            out.push(gap);
        }
    }
    out
}

fn surviving_wide(samples: &[Sample], gaps: &[Range<u64>]) -> Vec<(Range<u64>, Geometry)> {
    let mut result = Vec::new();
    let mut cuts = gaps.iter().peekable();
    let mut cursor = 0;
    let mut start = 0;
    let mut points = Vec::new();
    let finish = |end, start, points: &mut Vec<Sample>, result: &mut Vec<_>| {
        if points.len() == 1 {
            points.push(Sample {
                connected: true,
                ..points[0]
            });
        }
        if !points.is_empty() {
            result.push((start..end, Geometry::Wide(std::mem::take(points))));
        }
    };
    for (a, b, steps) in segments(samples) {
        if !b.connected {
            finish(cursor, start, &mut points, &mut result);
        }
        let end = cursor + steps;
        let point = |i, connected| {
            let t = (i + 1 - cursor) as f64 / steps as f64;
            Sample {
                point: std::array::from_fn(|j| {
                    (f64::from(a[j]) + (f64::from(b.point[j]) - f64::from(a[j])) * t) as f32
                }),
                connected,
                ..b
            }
        };
        let mut i = cursor;
        while i < end {
            while cuts.next_if(|cut| cut.end <= i).is_some() {}
            if let Some(gap) = cuts.peek().filter(|gap| gap.start <= i) {
                finish(i, start, &mut points, &mut result);
                i = gap.end.min(end);
                continue;
            }
            let next = cuts.peek().map_or(end, |gap| gap.start.min(end));
            if points.is_empty() {
                start = i;
                points.push(point(i, false));
            }
            if next - 1 > start {
                points.push(point(next - 1, true));
            }
            i = next;
        }
        cursor = end;
    }
    finish(cursor, start, &mut points, &mut result);
    result
}
