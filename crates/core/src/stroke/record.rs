//! Wire layout: docs/canvas-schema.md, "Pen stroke records".

use super::{wide::valid_wide, *};
use std::borrow::Cow;

/// The nib width at which a styled record stores its centreline radii.
pub const REFERENCE_WIDTH: f32 = 40.0;
/// Bump when the pen pipeline would turn the same samples into different geometry.
pub const PIPELINE: u8 = 1;
pub const MAX_WIDTH: f32 = 10_000.0;

const TAG: &[u8; 3] = b"IKS";
const CODEC: u8 = 1;
// Byte 7 is the top of a packed stroke's second word, whose high bit `pack` never sets.
const MARK: u8 = 0x80;
const PRESSURE: u8 = 1;
const DASHED: u8 = 2;
const SCALED: u8 = 4;
const POSITION_STEP: f32 = 64.0;
const PRESSURE_STEP: f32 = 1023.0;
const MAX_POSITION: i64 = 1 << 29;
const MAX_SAMPLES: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// Authored nib width in local units.
    pub width: f32,
    pub pressure: bool,
    pub dashed: bool,
    pub streamline_px: f32,
    pub zoom: f32,
    /// Product of the uniform resizes since authoring; radii and dashes follow it.
    pub scale: f32,
    pub pipeline: u8,
}

/// One input sample as the pen pipeline received it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputSample {
    pub pos: [f32; 2],
    pub pressure: f32,
}

/// Something that can be written as a stroke record body.
pub trait Record {
    fn record(&self) -> Cow<'_, [u8]>;
}

impl Record for Geometry {
    fn record(&self) -> Cow<'_, [u8]> {
        self.bytes()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Encoded(pub Vec<u8>);

impl Record for Encoded {
    fn record(&self) -> Cow<'_, [u8]> {
        Cow::Borrowed(&self.0)
    }
}

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn signed(out: &mut Vec<u8>, v: i64) {
    varint(out, ((v << 1) ^ (v >> 63)) as u64);
}

fn read_varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut v = 0;
    for shift in (0..35).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        v |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(v);
        }
    }
    None
}

fn read_signed(bytes: &mut &[u8]) -> Option<i64> {
    let v = read_varint(bytes)?;
    Some((v >> 1) as i64 ^ -((v & 1) as i64))
}

/// Delta varints of position at 1/64 unit and pressure at 10 bits, after a count.
fn encode_samples(out: &mut Vec<u8>, samples: &[InputSample]) {
    let samples = &samples[..samples.len().min(MAX_SAMPLES)];
    varint(out, samples.len() as u64);
    let mut last = [0i64; 3];
    for sample in samples {
        let [x, y] = sample
            .pos
            .map(|v| ((v * POSITION_STEP).round() as i64).clamp(-MAX_POSITION, MAX_POSITION));
        let next = [
            x,
            y,
            (sample.pressure.clamp(0., 1.) * PRESSURE_STEP).round() as i64,
        ];
        for (v, last) in next.iter().zip(&mut last) {
            signed(out, v - *last);
            *last = *v;
        }
    }
}

fn decode_samples(mut bytes: &[u8]) -> Option<Vec<InputSample>> {
    let count = read_varint(&mut bytes)? as usize;
    // Every sample takes at least three bytes, which bounds the allocation.
    if count > MAX_SAMPLES || count > bytes.len() / 3 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    let mut last = [0i64; 3];
    for _ in 0..count {
        for (i, last) in last.iter_mut().enumerate() {
            *last = last.checked_add(read_signed(&mut bytes)?)?;
            let valid = if i < 2 {
                last.unsigned_abs() <= MAX_POSITION as u64
            } else {
                (0..=PRESSURE_STEP as i64).contains(last)
            };
            if !valid {
                return None;
            }
        }
        out.push(InputSample {
            pos: [last[0], last[1]].map(|v| v as f32 / POSITION_STEP),
            pressure: last[2] as f32 / PRESSURE_STEP,
        });
    }
    bytes.is_empty().then_some(out)
}

/// A record body is either bare geometry, with literal radii, or a styled pen record.
#[derive(Clone, Copy)]
pub struct Body<'a> {
    pub style: Option<Style>,
    line: &'a [u8],
    samples: &'a [u8],
}

#[inline]
pub(super) fn is_styled(bytes: &[u8]) -> bool {
    bytes.len() > 7 && bytes.starts_with(TAG) && bytes[7] == MARK
}

impl<'a> Body<'a> {
    /// Checks the header and centreline; the samples stay undecoded.
    #[inline]
    pub fn parse(bytes: &'a [u8]) -> Option<Self> {
        if !is_styled(bytes) {
            return (is_packed(bytes) || valid_wide(bytes)).then_some(Self {
                style: None,
                line: bytes,
                samples: &[],
            });
        }
        // Fixed offsets: this runs several times for every stroke of a document being opened.
        let (head, rest) = bytes.split_first_chunk::<20>()?;
        let flags = head[5];
        if head[3] != CODEC || head[6] != 0 || flags & !(PRESSURE | DASHED | SCALED) != 0 {
            return None;
        }
        let float = |at: usize| f32::from_le_bytes(head[at..at + 4].try_into().unwrap());
        let (scale, mut rest) = if flags & SCALED != 0 {
            let (scale, rest) = rest.split_first_chunk::<4>()?;
            (f32::from_le_bytes(*scale), rest)
        } else {
            (1., rest)
        };
        let style = Style {
            width: float(8),
            streamline_px: float(12),
            zoom: float(16),
            scale,
            pressure: flags & PRESSURE != 0,
            dashed: flags & DASHED != 0,
            pipeline: head[4],
        };
        // Every range test is also false for NaN.
        let positive = |v: f32, max: f32| v > 0. && v <= max;
        if !(positive(style.width, MAX_WIDTH)
            && positive(style.scale, MAX_WIDTH)
            && positive(style.zoom, f32::MAX)
            && (0. ..=f32::MAX).contains(&style.streamline_px))
        {
            return None;
        }
        let length = match *rest {
            [a, ref tail @ ..] if a < 0x80 => {
                rest = tail;
                usize::from(a)
            }
            [a, b, ref tail @ ..] if b < 0x80 => {
                rest = tail;
                usize::from(a & 0x7f) | usize::from(b) << 7
            }
            _ => read_varint(&mut rest)? as usize,
        };
        let line = rest.get(..length)?;
        let samples = &rest[length..];
        (!samples.is_empty() && (is_packed(line) || valid_wide(line))).then_some(Self {
            style: Some(style),
            line,
            samples,
        })
    }

    /// The solid centreline as stored, at the reference width when styled.
    pub fn line(&self) -> Option<Geometry> {
        Geometry::read_bare(self.line)
    }

    /// What stored radii are multiplied by under the `width` register.
    pub fn factor(&self, width: Option<f32>) -> f32 {
        factor(self.style.as_ref(), width)
    }

    /// Centreline with effective radii, still solid.
    pub fn solid(&self, width: Option<f32>) -> Option<Geometry> {
        match self.style {
            None => self.line(),
            Some(_) => scaled_line(self.line, self.factor(width)),
        }
    }

    /// What is drawn: effective radii and dashes.
    pub fn display(&self, width: Option<f32>) -> Option<Geometry> {
        let solid = self.solid(width)?;
        match self.style {
            Some(style) if style.dashed => {
                Some(dashed(solid, width.unwrap_or(style.width), style.scale))
            }
            _ => Some(solid),
        }
    }

    /// Bounds of `display`, without allocating for packed solid ink.
    pub fn bounds(&self, width: Option<f32>) -> Option<[f32; 4]> {
        if is_packed(self.line) && self.style.is_none_or(|style| !style.dashed) {
            let factor = self.factor(width);
            if self.style.is_none() {
                return Some(sample_bounds(self.line));
            }
            return Some(packed_bounds(self.line, factor));
        }
        Some(self.display(width)?.bounds())
    }

    /// The retained input samples; `None` when there are none or they are damaged.
    pub fn samples(&self) -> Option<Vec<InputSample>> {
        decode_samples(self.samples).filter(|samples| !samples.is_empty())
    }

    /// The same record without its samples.
    pub fn header_and_line(&self) -> Cow<'a, [u8]> {
        match self.style {
            Some(style) => Cow::Owned(encode(Some(style), self.line, &[])),
            None => Cow::Borrowed(self.line),
        }
    }
}

pub(crate) fn first_color(body: &[u8]) -> Option<u8> {
    Some(Body::parse(body)?.line()?.samples().next()?.color)
}

/// A resize override with its backing's samples moved the same way; `None` when `resized` is
/// anything but a uniform resize of `backing`.
pub(crate) fn resampled(resized: &[u8], backing: &[u8]) -> Option<Vec<u8>> {
    let (now, was) = (Body::parse(resized)?, Body::parse(backing)?);
    let (style, scale) = (now.style?, now.style?.scale / was.style?.scale);
    let mut samples = was.samples()?;
    let line = now.line()?;
    let (a, b): (Vec<_>, Vec<_>) = (line.samples().collect(), was.line()?.samples().collect());
    if a.len() != b.len() {
        return None;
    }
    let (first, origin) = (a.first()?.point, b.first()?.point);
    let shift = [0, 1].map(|i| first[i] - origin[i] * scale);
    let at = |p: [f32; 2]| [0, 1].map(|i| p[i] * scale + shift[i]);
    // Each resize rounds to a sixteenth, so allow a few of them to add up.
    let moved = a.iter().zip(&b).all(|(a, b)| {
        let [x, y] = at([b.point[0], b.point[1]]);
        (a.point[0] - x).hypot(a.point[1] - y) <= 0.25
    });
    if !moved {
        return None;
    }
    for sample in &mut samples {
        sample.pos = at(sample.pos);
    }
    let style = Style {
        zoom: (style.zoom / scale).clamp(f32::MIN_POSITIVE, f32::MAX),
        ..style
    };
    Some(encode_record(Some(style), &line, &samples).0)
}

/// `body` scaled then shifted, with the colour and width registers folded in. Samples follow.
pub(crate) fn posed(
    body: &[u8],
    scale: f32,
    [dx, dy]: [f32; 2],
    color: Option<u8>,
    width: Option<f32>,
) -> Option<Cow<'_, [u8]>> {
    if !(scale > 0. && scale.is_finite()) {
        return None;
    }
    let parsed = Body::parse(body)?;
    let width = width.filter(|_| parsed.style.is_some());
    if scale == 1. && [dx, dy] == [0.; 2] && color.is_none() && width.is_none() {
        return Some(Cow::Borrowed(body));
    }
    let at = |[x, y]: [f32; 2]| [x * scale + dx, y * scale + dy];
    // A styled record keeps its reference radii and grows its scale instead.
    let radius = if parsed.style.is_some() { 1. } else { scale };
    let line = parsed.line()?.mapped(
        |[x, y, r]| {
            let [x, y] = at([x, y]);
            [x, y, r * radius]
        },
        color,
    )?;
    let Some(mut style) = parsed.style else {
        return Some(Cow::Owned(line.bytes().into_owned()));
    };
    style.width = width.unwrap_or(style.width);
    style.scale = (style.scale * scale).clamp(f32::MIN_POSITIVE, MAX_WIDTH);
    // Stabilisation is in screen pixels, so it follows the samples through the zoom.
    style.zoom = (style.zoom / scale).clamp(f32::MIN_POSITIVE, f32::MAX);
    let mut samples = parsed.samples().unwrap_or_default();
    for sample in &mut samples {
        sample.pos = at(sample.pos);
    }
    Some(Cow::Owned(encode_record(Some(style), &line, &samples).0))
}

pub fn factor(style: Option<&Style>, width: Option<f32>) -> f32 {
    style.map_or(1., |style| {
        style.scale * width.unwrap_or(style.width) / REFERENCE_WIDTH
    })
}

fn encode(style: Option<Style>, line: &[u8], samples: &[InputSample]) -> Vec<u8> {
    let Some(style) = style else {
        return line.to_vec();
    };
    let flags = u8::from(style.pressure) * PRESSURE
        | u8::from(style.dashed) * DASHED
        | u8::from(style.scale != 1.) * SCALED;
    let mut out = Vec::with_capacity(32 + line.len() + samples.len() * 4);
    out.extend_from_slice(TAG);
    out.extend([CODEC, style.pipeline, flags, 0, MARK]);
    for value in [style.width, style.streamline_px, style.zoom] {
        out.extend(value.to_le_bytes());
    }
    if flags & SCALED != 0 {
        out.extend(style.scale.to_le_bytes());
    }
    varint(&mut out, line.len() as u64);
    out.extend_from_slice(line);
    encode_samples(&mut out, samples);
    out
}

/// `line` holds radii at `REFERENCE_WIDTH` when `style` is given, and literal radii otherwise.
pub fn encode_record(
    style: Option<Style>,
    line: &Geometry,
    samples: &[InputSample],
) -> Encoded {
    Encoded(encode(style, &line.bytes(), samples))
}

/// Gives erased outline fragments a nib width, when their radius is uniform, so they restyle like pen ink.
pub(crate) fn constant_width(words: &[[u32; 2]]) -> Cow<'_, [u8]> {
    let radius = words.first().map_or(0, |word| word[0] >> 22);
    if radius == 0 || words.iter().any(|word| word[0] >> 22 != radius) {
        return sample_bytes(words);
    }
    // At half the reference width the stored radius is exact, so nothing is rounded.
    let reference = (REFERENCE_WIDTH * 0.5 * 16.) as u32;
    let line: Vec<_> = words
        .iter()
        .map(|&[x, y]| [x & 0x3f_ffff | reference << 22, y])
        .collect();
    let style = Style {
        width: radius as f32 / 8.,
        pressure: false,
        dashed: false,
        streamline_px: 0.,
        zoom: 1.,
        scale: 1.,
        pipeline: PIPELINE,
    };
    Cow::Owned(encode(Some(style), &sample_bytes(&line), &[]))
}

// In sixteenths, so only the radius scaling is float: every opened document pays for this loop.
fn packed_bounds(line: &[u8], factor: f32) -> [f32; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for point in line.chunks_exact(8) {
        let word = u64::from_le_bytes(point.try_into().unwrap());
        let (low, high) = (word as u32, (word >> 32) as u32);
        let r = scaled_radius(low >> 22, factor) as i32;
        let (x, y) = ((low << 10) as i32 >> 10, (high << 10) as i32 >> 10);
        x0 = x0.min(x - r);
        y0 = y0.min(y - r);
        x1 = x1.max(x + r);
        y1 = y1.max(y + r);
    }
    [x0, y0, x1, y1].map(|v| v as f32 / 16.0)
}

// Truncating after adding a half rounds, and vectorises where `round` may not.
fn scaled_radius(radius: u32, factor: f32) -> u32 {
    (radius as f32 * factor + 0.5) as u32
}

fn scaled_line(line: &[u8], factor: f32) -> Option<Geometry> {
    if is_packed(line) {
        let mut words = sample_words(line);
        let mut widest = 0;
        for word in &mut words {
            let radius = scaled_radius(word[0] >> 22, factor);
            widest = widest.max(radius);
            word[0] = word[0] & 0x3f_ffff | radius.min(1023) << 22;
        }
        if widest <= 1023 {
            return Some(Geometry::Packed(words));
        }
    }
    let samples = Geometry::read_bare(line)?
        .samples()
        .map(|mut sample| {
            sample.point[2] *= factor;
            sample
        })
        .collect();
    Some(Geometry::Wide(samples))
}

// Each connected run restarts the pattern, as each erased piece does.
fn dashed(solid: Geometry, width: f32, scale: f32) -> Geometry {
    let (on, off) = dash_pattern(width);
    let (on, off) = (on * scale, off * scale);
    let samples: Vec<Sample> = solid.samples().collect();
    let length: f32 = samples
        .windows(2)
        .filter(|w| w[1].connected)
        .map(|w| (w[1].point[0] - w[0].point[0]).hypot(w[1].point[1] - w[0].point[1]))
        .sum();
    if !(2. * length / (on + off) + samples.len() as f32 <= MAX_SAMPLES as f32) {
        return solid;
    }
    let mut out = Vec::with_capacity(samples.len());
    let mut points = Vec::new();
    for run in samples.chunk_by(|_, next| next.connected) {
        points.clear();
        points.extend(run.iter().map(|sample| sample.point));
        out.extend(
            dash(&points, on, off)
                .into_iter()
                .map(|(point, connected)| Sample {
                    point,
                    connected,
                    color: run[0].color,
                }),
        );
    }
    Geometry::from_samples(out).unwrap_or(solid)
}
