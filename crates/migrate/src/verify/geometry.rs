//! Elements one by one: where they show, what they look like and what they hold.
use super::{
    Check, colour,
    colour::Colour,
    contract_reader::{self as raw, Anchor, Block},
    media, pages,
    source::{self, Element, Source, number, string},
    style,
    target::{Shown, Target},
    ulp,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
};
use yrs::{Any, ReadTxn};

type P = [f64; 2];

/// A 2x2 matrix as the images of the two axes.
#[derive(Clone, Copy)]
struct Lin([f64; 4]);

impl Lin {
    const ONE: Lin = Lin([1., 0., 0., 1.]);

    fn rs(angle: f64, [sx, sy]: P) -> Self {
        let (sin, cos) = angle.sin_cos();
        Lin([cos * sx, sin * sx, -sin * sy, cos * sy])
    }

    fn apply(self, [x, y]: P) -> P {
        let [a, b, c, d] = self.0;
        [a * x + c * y, b * x + d * y]
    }

    fn det(self) -> f64 {
        let [a, b, c, d] = self.0;
        a * d - b * c
    }

    fn inverse(self) -> Self {
        let [a, b, c, d] = self.0;
        let det = self.det();
        if det == 0. {
            return Lin::ONE;
        }
        Lin([d / det, -b / det, -c / det, a / det])
    }
}

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}

fn wide(p: [f32; 2]) -> P {
    p.map(f64::from)
}

#[derive(Clone, Copy)]
struct Pose {
    offset: P,
    scale: P,
    angle: f64,
}

/// What an element hangs on, as Tauri resolves it.
enum Hung<'a> {
    Free,
    Text {
        frame: &'a Element,
        anchor: &'a Any,
        /// The page's scale and rotation.
        lin: Lin,
        at: P,
    },
    Pdf {
        frame: &'a Block,
        page: u128,
        /// The element's pose on the page, which replaces its stored one.
        pose: Pose,
    },
}

/// Elements and the fixed strings of their notes.
pub(super) type Noted = HashSet<(u128, &'static str)>;

struct Cx<'a, T: ReadTxn> {
    noted: &'a Noted,
    txn: &'a T,
    target: &'a Target<'a>,
    frames: HashMap<&'a str, &'a Element>,
    /// Pages compared so far, holding only what anchors need.
    pages: RefCell<HashMap<String, pages::Page>>,
    /// Inline figure data the pages hold.
    blobs: RefCell<Vec<String>>,
}

fn truthy(v: Option<&Any>) -> bool {
    match v {
        None | Some(Any::Null | Any::Undefined | Any::Bool(false)) => false,
        Some(Any::Number(n)) => n.as_f64().is_some_and(|n| n != 0. && !n.is_nan()),
        Some(Any::String(s)) => !s.is_empty(),
        _ => true,
    }
}

fn buffer(v: Option<&Any>) -> Option<&[u8]> {
    match v {
        Some(Any::Buffer(b)) => Some(b),
        _ => None,
    }
}

fn size_of(v: &Any) -> Option<P> {
    let part = |k| source::get(v, k).and_then(number);
    let [w, h] = [part("w")?, part("h")?];
    (w.is_finite() && h.is_finite() && w > 0. && h > 0.).then_some([w, h])
}

pub(super) fn is_placeholder(v: &Any) -> bool {
    size_of(v) == Some([680., 880.])
}

/// A shown PDF page: its original index or blank id, and size.
type PdfPage = (Option<usize>, Option<String>, P);

/// The source's page sizes and pages, as `normalizePdfPageOrder` shows them.
fn pdf_pages(e: &Element) -> (Vec<P>, Vec<PdfPage>) {
    let mut sizes: Vec<P> = source::list(e.any("pageSizes"))
        .iter()
        .filter_map(size_of)
        .collect();
    if sizes.is_empty() {
        sizes = vec![[680., 880.]];
    }
    let n = sizes.len();
    let all = || (0..n).map(|i| (Some(i), None, sizes[i])).collect();
    let Some(Any::Array(order)) = e.any("pageOrder") else {
        let pages = all();
        return (sizes, pages);
    };
    let mut pages: Vec<PdfPage> = Vec::new();
    for entry in order.iter() {
        match source::get(entry, "kind").and_then(string) {
            Some("blank") => {
                let size = source::get(entry, "size").and_then(size_of);
                let id = source::get(entry, "id").and_then(string);
                pages.push((None, id.map(str::to_owned), size.unwrap_or([680., 880.])));
            }
            Some("pdf") => {
                let i = source::get(entry, "originalIndex").and_then(number);
                if let Some(i) = i.filter(|i| i.fract() == 0. && *i >= 0. && *i < n as f64) {
                    pages.push((Some(i as usize), None, sizes[i as usize]));
                }
            }
            _ => {}
        }
    }
    let originals = pages.iter().filter_map(|p| p.0);
    let seen: std::collections::HashSet<usize> = originals.clone().collect();
    let unique = seen.len() == originals.count();
    let whole = if e.is("pageOrderCustom") {
        !pages.is_empty()
    } else {
        seen.len() == n
    };
    let pages = if unique && whole { pages } else { all() };
    (sizes, pages)
}

fn horizontal(e: &Element) -> bool {
    e.str("pageLayout") == Some("horizontal")
}

/// Each shown page's top-left in the PDF's own units, and the whole size.
fn pdf_layout(e: &Element, pages: &[PdfPage]) -> (Vec<P>, P) {
    let (main, cross) = if horizontal(e) { (0, 1) } else { (1, 0) };
    let across = pages.iter().map(|p| p.2[cross]).fold(0., f64::max);
    let mut along = 0.;
    let mut origins = Vec::new();
    for p in pages {
        let mut at = [0.; 2];
        (at[main], at[cross]) = (along, (across - p.2[cross]) / 2.);
        origins.push(at);
        along += p.2[main] + 40.;
    }
    let mut size = [0.; 2];
    (size[main], size[cross]) = ((along - 40.).max(0.), across);
    (origins, size)
}

fn pdf_scale(scale: P) -> P {
    scale.map(|s| s.abs().max(0.001))
}

impl<'a, T: ReadTxn> Cx<'a, T> {
    fn hung(&self, check: &mut Check, e: &'a Element) -> Hung<'a> {
        let Some(anchor @ Any::Map(_)) = e.any("pageAnchor") else {
            return Hung::Free;
        };
        if e.kind == 3 || e.kind == 4 {
            return Hung::Free;
        }
        let pdf = source::get(anchor, "kind").and_then(string) == Some("pdf");
        let frame = source::get(anchor, "frameId").and_then(string);
        let Some(&frame) = frame.and_then(|id| self.frames.get(id)) else {
            return Hung::Free;
        };
        if frame.kind != if pdf { 4 } else { 3 } {
            return Hung::Free;
        }
        let part = |k| {
            source::get(anchor, k)
                .and_then(number)
                .filter(|v| v.is_finite())
        };
        let (Some(x), Some(y)) = (part("x"), part("y")) else {
            check.unavailable(e.id, "anchor", "anchor not understood");
            return Hung::Free;
        };
        let Some((offset, scale, angle)) = frame.pose() else {
            return Hung::Free;
        };
        if !pdf {
            return Hung::Text {
                frame,
                anchor,
                lin: Lin::rs(angle, scale),
                at: [x, y],
            };
        }
        let (_, pages) = pdf_pages(frame);
        let (origins, _) = pdf_layout(frame, &pages);
        let key = source::get(anchor, "page");
        let found = pages.iter().rposition(|p| match key {
            Some(Any::String(id)) => p.1.as_deref() == Some(&**id),
            Some(v) => p.0.is_some() && number(v) == p.0.map(|i| i as f64),
            None => false,
        });
        let block = frame.id.and_then(|id| match self.target.shown.get(&id) {
            Some(Shown::Block(b)) => Some(*b),
            _ => None,
        });
        let Some(found) = found else {
            return Hung::Free;
        };
        let Some((block, page)) = block.and_then(|b| Some((b, b.pages.get(found)?.0))) else {
            check.unavailable(e.id, "anchor", "its PDF page is not in the result");
            return Hung::Free;
        };
        let x_y = pdf_scale(scale);
        let own = |k| part(k).unwrap_or(1.);
        Hung::Pdf {
            frame: block,
            page,
            pose: Pose {
                offset: std::array::from_fn(|i| {
                    offset[i] + (origins[found][i] + [x, y][i]) * x_y[i]
                }),
                scale: [own("scaleX") * x_y[0], own("scaleY") * x_y[1]],
                angle: e.pose().map_or(0., |p| p.2),
            },
        }
    }

    /// The place in the text, space and reservation of a text anchor.
    #[allow(clippy::too_many_arguments)]
    fn text_anchor(
        &mut self,
        check: &mut Check,
        e: &Element,
        frame: &Element,
        anchor: &Any,
        got: (Option<usize>, Option<raw::Spot>),
        before: f32,
        space: bool,
        shared: Option<u128>,
        height: Option<f32>,
    ) {
        let part = |k| source::get(anchor, k).and_then(number);
        let want = part("spaceBefore")
            .filter(|v| v.is_finite() && *v >= 0.)
            .unwrap_or(0.);
        let makes = match e.any("makesSpace") {
            None | Some(Any::Null | Any::Undefined) => e.kind != 0,
            v => truthy(v),
        } && e.kind != 9;
        check.eq(e.id, "makes space", space == makes);
        // Ink that reserves nothing has no distance before it.
        if makes || e.kind != 0 {
            check.near(e.id, "space before", before.into(), want, 2. * ulp(want));
        }
        let mut gap = source::get(anchor, "sharedGap").filter(|_| makes);
        let height_of = |g| source::get(g, "height").and_then(number);
        // A gap no anchor can share is repaired away.
        if gap
            .and_then(height_of)
            .is_some_and(|h| !(h.is_finite() && h >= 0.))
            && self.told(e, "anchor position")
        {
            check.approved(e.id, "shared gap");
            gap = None;
        }
        let id = gap
            .and_then(|g| source::get(g, "id"))
            .and_then(string)
            .map(source::id_of);
        check.eq(e.id, "shared gap", shared == id);
        if let Some(h) = gap.and_then(height_of) {
            let same = height.is_some_and(|got| got == h as f32);
            check.eq(e.id, "shared gap height", same);
        }
        let bytes = |k| -> Vec<u8> {
            match source::get(anchor, k) {
                Some(Any::Buffer(b)) => b.to_vec(),
                v => source::list(v)
                    .iter()
                    .filter_map(|v| number(v).map(|v| v as u8))
                    .collect(),
            }
        };
        let mut pages = self.pages.borrow_mut();
        let page = pages
            .entry(frame.uuid.clone())
            .or_insert_with(|| self.read_page(frame));
        let block = frame.id.and_then(|id| match self.target.shown.get(&id) {
            Some(Shown::Block(b)) => Some(*b),
            _ => None,
        });
        let positions = [bytes("position"), bytes("blockPosition")];
        let positions = [&positions[0][..], &positions[1][..]];
        page.place(check, e.id, self.txn, positions, got, block);
    }

    fn colours(&self, e: &Element) -> colour::Told {
        colour::Told {
            alpha: self.told(e, "text color alpha"),
            repaired: self.told(e, "color"),
            syntax: self.told(e, "color syntax"),
        }
    }

    fn read_page(&self, e: &Element) -> pages::Page {
        let page = pages::read(self.txn, &e.uuid, e.any("contentFormat"), self.colours(e));
        self.blobs.borrow_mut().extend(page.blobs().cloned());
        page
    }

    fn told(&self, e: &Element, repair: &'static str) -> bool {
        e.id.is_some_and(|id| self.noted.contains(&(id, repair)))
    }

    fn stroke(&mut self, check: &mut Check, e: &'a Element, shown: &Shown) {
        let Some((offset, scale, angle)) = e.pose() else {
            check.unavailable(e.id, "geometry", "invalid geometry");
            return;
        };
        let size = e.any("size").map_or(Some(12.), number);
        let points = source::list(e.any("points"));
        let Some(size) = size.filter(|s| *s > 0. && points.len() >= 3) else {
            check.unavailable(e.id, "stroke", "invisible element");
            return;
        };
        let ink = match shown {
            Shown::Stroke(i) | Shown::PdfInk(_, i) => i,
            Shown::PageInk(_, i) => &i.ink,
            Shown::Block(_) => return,
        };
        let empty = Default::default();
        let stored =
            e.id.and_then(|id| self.target.stored.get(&id))
                .unwrap_or(&empty);
        let hung = self.hung(check, e);
        let mut pose = Pose {
            offset,
            scale,
            angle,
        };
        if let Hung::Pdf { pose: p, .. } = &hung {
            pose = *p;
        }
        let lin = Lin::rs(pose.angle, pose.scale);
        // `seen` maps a stored sample to where `want` puts the source point, `drawn` a drawn one.
        type Map = Box<dyn Fn(P) -> P>;
        type Maps = (Map, Map, Map, f64, f64);
        let off = stored.offset;
        let (seen, drawn, want, grow, unit): Maps = match &hung {
            Hung::Free => {
                let free = matches!(shown, Shown::Stroke(_));
                check.eq(e.id, "anchor", free);
                (
                    Box::new(move |s| add(s, off)),
                    Box::new(|p| p),
                    Box::new(move |l| add(pose.offset, lin.apply(l))),
                    1.,
                    1.,
                )
            }
            Hung::Text {
                frame,
                anchor,
                lin: page,
                at,
            } => {
                let (
                    Shown::PageInk(block, i),
                    Some(raw::Placement::Page {
                        at: d,
                        world,
                        scale,
                        ..
                    }),
                ) = (shown, &stored.placement)
                else {
                    check.eq(e.id, "anchor", false);
                    return;
                };
                check.eq(e.id, "anchor frame", Some(block.id) == frame.id);
                check.eq(e.id, "anchor scale", *scale == 1.);
                let (d, world) = (wide(*d), wide(*world));
                let (page, at) = (*page, *at);
                let inverse = page.inverse();
                let spot = i.spot;
                self.text_anchor(
                    check,
                    e,
                    frame,
                    anchor,
                    (Some(i.node), spot),
                    i.before,
                    i.gap.is_some(),
                    i.shared,
                    i.gap,
                );
                // The stored geometry and fallback must show the stale position.
                if page.0 != Lin::ONE.0 {
                    // D98: the fallback has no size of its own, so only its middle is kept.
                    let middle = |points: &mut dyn Iterator<Item = P>| {
                        let (lo, hi) = points.fold(([f64::MAX; 2], [f64::MIN; 2]), |b, p| {
                            (
                                [b.0[0].min(p[0]), b.0[1].min(p[1])],
                                [b.1[0].max(p[0]), b.1[1].max(p[1])],
                            )
                        });
                        [(lo[0] + hi[0]) / 2., (lo[1] + hi[1]) / 2.]
                    };
                    let samples = stored.record.as_ref().and_then(|r| r.samples.as_ref());
                    let got =
                        middle(&mut samples.into_iter().flatten().map(|s| {
                            add(add([s[0] as f64 / 64., s[1] as f64 / 64.], off), world)
                        }));
                    let flat = points.as_chunks::<3>().0.iter();
                    let want = middle(&mut flat.filter_map(|p| {
                        Some(add(offset, lin.apply([number(&p[0])?, number(&p[1])?])))
                    }));
                    // The record's middle is that of its drawn line, which is smoothed.
                    let slack = size * lin.det().abs().sqrt() + 6.;
                    check.points(e.id, "fallback position", &[got], &[want], slack);
                    check.approved(e.id, "D98 fallback size");
                } else if let Some(first) = stored
                    .record
                    .as_ref()
                    .and_then(|r| r.samples.as_ref()?.first())
                    && let [Some(x), Some(y)] = [0, 1].map(|k| points.get(k).and_then(number))
                {
                    let s = [first[0] as f64 / 64., first[1] as f64 / 64.];
                    let got = add(add(s, off), world);
                    let stale = add(offset, lin.apply([x, y]));
                    check.points(e.id, "fallback position", &[got], &[stale], 0.1);
                }
                (
                    Box::new(move |s| add(add(s, off), d)),
                    Box::new(|p| p),
                    Box::new(move |l| inverse.apply(add(lin.apply(l), at))),
                    1.,
                    page.det().abs().sqrt(),
                )
            }
            Hung::Pdf { frame, page, .. } => {
                let (
                    Shown::PdfInk(block, _),
                    Some(raw::Placement::Pdf {
                        page: got,
                        at: d,
                        reference,
                        ..
                    }),
                ) = (shown, &stored.placement)
                else {
                    check.eq(e.id, "anchor", false);
                    return;
                };
                check.eq(e.id, "anchor frame", block.id == frame.id);
                check.eq(e.id, "anchor page", got == page);
                let Some(rect) = raw::page_rect(block, *got) else {
                    check.eq(e.id, "anchor page", false);
                    return;
                };
                let s = f64::from(block.page_scale);
                let c = s / f64::from(*reference);
                let o = add(
                    wide([rect[0], rect[1]]),
                    [s * f64::from(d[0]), s * f64::from(d[1])],
                );
                // The frame's transform shows its layout in the world.
                let shift = Lin::rs(block.rotation.into(), wide(block.scale));
                let base = wide([block.rect[0], block.rect[1]]);
                let moved = wide(block.translation);
                let carry = move |p: P| {
                    let q = shift.apply([p[0] - base[0], p[1] - base[1]]);
                    add(add(base, moved), q)
                };
                (
                    Box::new(move |p| {
                        carry(add([(p[0] + off[0]) * c, (p[1] + off[1]) * c], o))
                    }),
                    Box::new(carry),
                    Box::new(move |l| add(pose.offset, lin.apply(l))),
                    c.max(1.),
                    shift.det().abs().sqrt(),
                )
            }
        };
        let has_record = stored.record.is_some() && ink.pen.is_some();
        check.eq(e.id, "stroke record", has_record);
        let (Some(record), Some((header, _))) = (&stored.record, &ink.pen) else {
            return;
        };
        let Some(samples) = &record.samples else {
            check.eq(e.id, "samples", false);
            return;
        };
        let mut wanted = Vec::with_capacity(points.len() / 3);
        for p in points.as_chunks::<3>().0 {
            match [number(&p[0]), number(&p[1])] {
                [Some(x), Some(y)] if x.is_finite() && y.is_finite() => {
                    // A moved sample was rounded to f32 where Tauri last left it, maybe far away.
                    let stale = add(pose.offset, lin.apply([x, y]));
                    let far = ulp(stale[0].abs().max(stale[1].abs()));
                    wanted.push((want([x, y]), number(&p[2]), far));
                }
                _ if self.told(e, "points") => check.approved(e.id, "sample position"),
                _ => check.unavailable(e.id, "sample position", "point not a number"),
            }
        }
        check.eq(e.id, "sample count", samples.len() == wanted.len());
        let mapped = lin.0 != Lin::ONE.0 || unit != 1.;
        // Samples are rounded before the element's own scale enlarges them.
        let [a, b, c, d] = lin.0;
        let stretch = a.hypot(b).max(c.hypot(d)).max(1.);
        let step = (stretch / 128. + if mapped { 1. / 16. } else { 0. }) * grow;
        let (mut position, mut pressure, mut equivalent, mut unknown) =
            (true, true, false, false);
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for (s, (w, p, far)) in samples.iter().zip(&wanted) {
            let got = seen([s[0] as f64 / 64., s[1] as f64 / 64.]);
            for i in 0..2 {
                let d = (got[i] - w[i]).abs();
                position &= d <= step + 2. * ulp(w[i]) + far;
                equivalent |= d != 0.;
                lo[i] = lo[i].min(got[i]);
                hi[i] = hi[i].max(got[i]);
            }
            match p.filter(|p| (0. ..=1.).contains(p)) {
                Some(p) => pressure &= (s[2] as f64 / 1023. - p).abs() <= 1. / 2046. + 1e-7,
                None => unknown = true,
            }
        }
        if !position {
            check.eq(e.id, "sample position", false);
        } else if equivalent {
            check.0.equivalent += 1;
        } else {
            check.0.exact += 1;
        }
        check.eq(e.id, "sample pressure", pressure);
        if unknown && self.told(e, "pressure") {
            check.approved(e.id, "sample pressure");
        } else if unknown {
            check.unavailable(e.id, "sample pressure", "pressure out of range");
        }

        let width = size.min(10_000.) as f32;
        check.eq(e.id, "width", header.width == width);
        // `scale` carries the element's stretch and the page's, which the drawn width includes.
        let visible = f64::from(width) * lin.det().abs().sqrt();
        let thickness = f64::from(ink.thickness.unwrap_or(0.))
            * if matches!(hung, Hung::Free) { 1. } else { unit };
        check.near(
            e.id,
            "drawn width",
            thickness,
            visible,
            visible * 1e-5 + 1e-6,
        );
        let pen_pressure =
            e.is("hasPressure") && e.any("simulatePressure") != Some(&Any::Bool(false));
        check.eq(e.id, "pressure flag", header.pressure == pen_pressure);
        check.eq(e.id, "dashed", header.dashed == truthy(e.any("dashed")));
        let smooth = e
            .num("stabilization")
            .filter(|v| v.is_finite())
            .unwrap_or(0.5);
        let streamline = (smooth.clamp(0., 1.) * 6.) as f32;
        check.eq(e.id, "streamline", header.streamline == streamline);
        match e
            .any("color")
            .map_or(Some("black"), string)
            .and_then(Colour::parse)
        {
            Some(want) => {
                let palette = &self.target.canvas.palette;
                let same = ink
                    .points
                    .iter()
                    .all(|p| Colour::index(p.palette.into(), palette).same(want));
                colour_check(check, e.id, same, palette);
            }
            None => check.unavailable(e.id, "colour", "colour not understood"),
        }
        check.eq(e.id, "locked", ink.locked == e.is("locked"));

        // The redrawn line must still run from the first sample to the last, inside their envelope.
        let slack = visible + f64::from(streamline) * lin.det().abs().sqrt().max(1.) + 1.;
        let line: Vec<P> = ink.points.iter().map(|p| drawn(wide(p.at))).collect();
        let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &line {
            for i in 0..2 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
            }
        }
        let inside =
            (0..2).all(|i| (low[i] - lo[i]).abs() <= slack && (high[i] - hi[i]).abs() <= slack);
        let end = |a: Option<&P>, s: Option<&[i64; 3]>| match (a, s) {
            (Some(a), Some(s)) => {
                let s = seen([s[0] as f64 / 64., s[1] as f64 / 64.]);
                (a[0] - s[0]).hypot(a[1] - s[1]) <= slack
            }
            _ => false,
        };
        let ends = end(line.first(), samples.first()) && end(line.last(), samples.last());
        let radius = ink.points.iter().all(|p| {
            p.radius >= 0.
                && f64::from(p.radius) <= f64::from(ink.thickness.unwrap_or(0.)) + 0.125
        });
        check.eq(e.id, "drawn line", inside && ends && radius && ink.drawn);
        check.approved(e.id, "M2 redraw");
    }
}

pub(super) fn colour_check(
    check: &mut Check,
    who: Option<u128>,
    same: bool,
    palette: &BTreeMap<u8, [u8; 4]>,
) {
    if same {
        check.0.exact += 1;
    } else if palette.len() >= 119 {
        check.approved(who, "nearest colour");
    } else {
        check.eq(who, "colour", false);
    }
}

fn audio_segments(e: &Element) -> (Vec<(f32, f32, String)>, bool) {
    let mut bad = false;
    let mut out = Vec::new();
    for s in source::list(e.any("transcriptSegments")) {
        let part = |k| source::get(s, k).and_then(number);
        let text = source::get(s, "text").and_then(string).map(str::trim);
        let (Some(from), Some(to), Some(text)) =
            (part("startSeconds"), part("endSeconds"), text)
        else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let (from, to) = (from as f32, to as f32);
        if !from.is_finite() || !to.is_finite() {
            bad = true;
            continue;
        }
        bad |= from < 0. || to < from;
        let from = from.max(0.);
        out.push((from, to.max(from), text.to_owned()));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Version 1 orders segments by start alone, so equal ones are a rounding step apart.
    let mut last = f32::NEG_INFINITY;
    for (from, to, _) in &mut out {
        if *from <= last {
            *from = last.next_up();
            *to = to.max(*from);
        }
        last = *from;
    }
    (out, bad)
}

/// A string field of a block, "" when absent.
fn field<'a>(b: &'a Block, key: &str) -> &'a str {
    b.fields.get(key).and_then(string).unwrap_or("")
}

impl<'a, T: ReadTxn> Cx<'a, T> {
    /// What a block holds, and its box in the element's own coordinates with the scale Tauri draws
    /// it with. `None` when the box cannot be told.
    fn content(&self, check: &mut Check, e: &Element, b: &Block, pose: Pose) -> Option<Box2> {
        let id = e.id;
        let [sx, sy] = pose.scale;
        let rect = outline;
        let [w, h] = [b.rect[2], b.rect[3]].map(f64::from);
        let boxed = |x: f64, y: f64, scale: P| {
            Some(Box2 {
                source: rect(x, y),
                target: rect(w, h),
                scale,
                angle: pose.angle,
            })
        };
        let palette = &self.target.canvas.palette;
        let index = b.fields.get("color").and_then(number).unwrap_or(0.) as u32;
        let colour = Colour::index(index, palette);
        let kind = match e.kind {
            1 => "text",
            2 => "image",
            3 => "page",
            4 => "pdf",
            5 => "shape",
            6 => "latex",
            7 => "audio",
            8 => "code_output",
            9 => "flag",
            10 => "widget",
            _ => "",
        };
        if b.kind != kind {
            check.eq(id, "kind", false);
            return None;
        }
        let scaled = |check: &mut Check, want: P| {
            let want = want.map(|v| v as f32);
            check.eq(id, "scale", b.scale == want);
        };
        let number_or = |k, or| e.num(k).unwrap_or(or);
        match e.kind {
            1 => {
                let rich = self.told(e, "richText");
                text_box(check, e, b, colour, palette, (self.colours(e), rich));
                let mut side = |key, or: f64| {
                    let v = number_or(key, or);
                    // A stored 0 height asks to be measured.
                    let drawn = v.is_finite() && (v > 0. || (v == 0. && key == "boxHeight"));
                    if !drawn && self.told(e, key) {
                        check.approved(id, "box size");
                        return or;
                    }
                    v
                };
                let [bw, bh] = [side("boxWidth", 200.), side("boxHeight", 80.)];
                let mut bh_shown = bh;
                if bh == 0. {
                    // Stored as 0, the height is measured: at least one line for each break.
                    let lines = 1 + b.text.iter().fold(0, |n, run| {
                        n + run.0.as_ref().map_or(0, |s| s.matches('\n').count())
                    });
                    let least = lines as f64 * number_or("fontSize", 24.) * 1.3;
                    check.eq(id, "text height", h >= least - 0.01);
                    bh_shown = h / sy.abs().max(f64::MIN_POSITIVE);
                } else if h > bh * sy.abs() + 0.01 {
                    check.unavailable(id, "text height", "measured text height");
                    bh_shown = h / sy.abs().max(f64::MIN_POSITIVE);
                }
                boxed(bw, bh_shown, [sx.abs(), sy.abs()])
            }
            2 => {
                let want = buffer(e.any("imageData")).map(|v| media::source_blob(v).0);
                let got = b.fields.get("blob").and_then(raw::digest);
                check.eq(id, "media", want.is_some() && got == want);
                let url = e.str("sourceUrl").filter(|u| {
                    let lower = u.to_ascii_lowercase();
                    lower.starts_with("http://") || lower.starts_with("https://")
                });
                let got = b.fields.get("sourceUrl").and_then(string);
                check.eq(id, "source url", got == url);
                let get = |k: &str| b.fields.get(k).and_then(number).unwrap_or(f64::NAN);
                let natural = [
                    number_or("naturalWidth", 0.),
                    number_or("naturalHeight", 0.),
                ];
                let crop = ["cropX", "cropY", "cropW", "cropH"].map(|k| number_or(k, 0.));
                if !natural.iter().all(|n| *n >= 1. && n.fract() == 0.)
                    || !(crop[2] > 0. && crop[3] > 0.)
                {
                    check.unavailable(id, "crop", "image dimensions");
                    return None;
                }
                check.eq(
                    id,
                    "image size",
                    [get("sourceWidth"), get("sourceHeight")] == natural,
                );
                let from = [0, 1].map(|i| crop[i].clamp(0., natural[i]));
                let to = [0, 1].map(|i| (crop[i] + crop[i + 2]).clamp(0., natural[i]));
                let size = [to[0] - from[0], to[1] - from[1]];
                for (i, key) in ["cropX", "cropY", "cropW", "cropH"].iter().enumerate() {
                    let want = [from[0], from[1], size[0], size[1]][i];
                    check.near(id, "crop", get(key), want, 2. * ulp(natural[i % 2]));
                }
                let shift = [from[0] - crop[0], from[1] - crop[1]];
                let source = rect(size[0], size[1]).into_iter().map(|p| add(p, shift));
                Some(Box2 {
                    source: source.collect(),
                    target: outline(w, h),
                    scale: [sx, sy],
                    angle: pose.angle,
                })
            }
            3 => {
                let [pw, ph] = [number_or("pageWidth", 680.), number_or("pageHeight", 880.)];
                let ph = if ph > 0. { ph } else { 880. };
                let name = e
                    .str("displayName")
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let name = name.unwrap_or("Page Frame");
                let got = b
                    .fields
                    .get("name")
                    .and_then(string)
                    .unwrap_or("Page Frame");
                check.eq(id, "page name", got == name);
                let stored = b.fields.get("page_h").and_then(number);
                check.eq(id, "page height", stored == Some(f64::from(ph as f32)));
                let margin = number_or("pageMargin", 48.).clamp(0., 192.);
                let got = b.fields.get("margin").and_then(number).unwrap_or(48.);
                check.eq(id, "page margin", got as f32 == margin as f32);
                let preset = e.str("pagePreset").filter(|p| ["letter", "a4"].contains(p));
                check.eq(
                    id,
                    "page preset",
                    field(b, "preset") == preset.unwrap_or(""),
                );
                let continuous = e.str("pageLayout") == Some("continuous");
                check.eq(
                    id,
                    "page layout",
                    (field(b, "layout") == "continuous") == continuous,
                );
                let numbers = b.fields.get("page_numbers") == Some(&Any::Bool(true));
                check.eq(id, "page numbers", numbers == e.is("showPageNumbers"));
                let spacing = e
                    .str("lineSpacing")
                    .filter(|s| ["compact", "relaxed", "double"].contains(s));
                let got = b.fields.get("lineSpacing").and_then(string);
                check.eq(
                    id,
                    "page spacing",
                    got.filter(|s| *s != "normal") == spacing,
                );
                // One page at a time is held in full.
                let mut page = self.read_page(e);
                pages::compare(
                    check,
                    id.unwrap_or(0),
                    &page,
                    b,
                    palette,
                    self.told(e, "editor deletes"),
                );
                page.slim();
                self.pages.borrow_mut().insert(e.uuid.clone(), page);
                // The height follows the text layout, which is not stored in the legacy document.
                Some(Box2 {
                    source: rect(pw, h),
                    target: outline(w, h),
                    scale: [sx, sy],
                    angle: pose.angle,
                })
            }
            4 => self.pdf(check, e, b, pose),
            6 => {
                check.eq(
                    id,
                    "latex source",
                    field(b, "src") == e.str("latex").unwrap_or(""),
                );
                colour_check(check, id, colour.same(colour::INK), palette);
                let src = e.str("latex").unwrap_or("");
                let ([w1, h1], down) = match formula(src) {
                    Some([w, h]) => {
                        // KaTeX sets 1.21em type, in a box of at least one 1.2 line of it.
                        let line = (h * 1.21).max(16. * 1.21 * 1.2).ceil();
                        ([w * 1.21, h * 1.21], (line - h * 1.21) / 2.)
                    }
                    None => ([140., 44.], 0.),
                };
                Some(Box2 {
                    source: rect(w1, h1)
                        .into_iter()
                        .map(|[x, y]| [x, y + down])
                        .collect(),
                    target: outline(w, h),
                    scale: [sx, sy],
                    angle: pose.angle,
                })
            }
            7 => {
                audio(check, e, b, self.told(e, "transcript times"));
                Some(Box2 {
                    source: rect(280., 64.),
                    target: outline(w, h),
                    scale: [sx.abs(), sy.abs()],
                    angle: pose.angle,
                })
            }
            8 | 10 => {
                let auto = e.any("autoSize") != Some(&Any::Bool(false));
                let got = b.fields.get("auto_size") != Some(&Any::Bool(false));
                check.eq(id, "auto size", got == auto);
                scaled(check, [sx, sy]);
                let (dw, dh) = if e.kind == 8 {
                    card(check, e, b);
                    (360., 220.)
                } else {
                    check.eq(
                        id,
                        "widget html",
                        field(b, "html") == e.str("html").unwrap_or(""),
                    );
                    let got = b.fields.get("state").and_then(string);
                    check.eq(id, "widget state", got == e.str("state"));
                    (640., 416.)
                };
                let size = |k, or| Some(number_or(k, or)).filter(|v| v.is_finite() && *v >= 0.);
                boxed(
                    size("width", dw).unwrap_or(dw),
                    size("height", dh).unwrap_or(dh),
                    [sx, sy],
                )
            }
            9 => {
                check.eq(
                    id,
                    "flag type",
                    field(b, "flagTypeId") == e.str("flagTypeId").unwrap_or(""),
                );
                check.eq(
                    id,
                    "flag label",
                    field(b, "label") == e.str("label").unwrap_or(""),
                );
                if [sx, sy] != [1.; 2] || pose.angle != 0. {
                    check.unavailable(id, "flag transform", "flags do not scale or turn");
                }
                boxed(0., 0., [1.; 2]).map(|mut f| {
                    f.angle = 0.;
                    f
                })
            }
            5 => {
                scaled(check, [sx, sy]);
                shape(check, e, b, colour, palette).map(|(source, target)| Box2 {
                    source,
                    target,
                    scale: [sx, sy],
                    angle: pose.angle,
                })
            }
            _ => None,
        }
    }

    fn pdf(&self, check: &mut Check, e: &Element, b: &Block, pose: Pose) -> Option<Box2> {
        let id = e.id;
        let (sizes, pages) = pdf_pages(e);
        let want = buffer(e.any("pdfData")).map(|v| media::source_blob(v).0);
        let source = match b.fields.get("pdfSource") {
            Some(Any::Array(a)) => a.first().and_then(raw::digest),
            _ => None,
        };
        check.eq(id, "media", want.is_some() && source == want);
        check.eq(
            id,
            "pdf name",
            field(b, "pdfFileName") == e.str("fileName").unwrap_or(""),
        );
        check.eq(
            id,
            "pdf layout",
            (field(b, "pdfLayout") == "horizontal") == horizontal(e),
        );
        let known = e.is(media::FROM_FILE)
            || source::list(e.any("pageSizes")).len() == sizes.len() && sizes != [[680., 880.]];
        if !known {
            check.unavailable(id, "pdf pages", "PDF page sizes");
            return None;
        }
        let shown = b.pages.len() == pages.len()
            && b.pages
                .iter()
                .zip(&pages)
                .all(|(g, w)| g.1 == w.0 && wide(g.2) == w.2.map(|v| f64::from(v as f32)));
        check.eq(id, "pdf pages", shown);
        let texts = source::list(e.any("pdfText"));
        let originals: HashMap<usize, u128> =
            b.pages.iter().filter_map(|p| Some((p.1?, p.0))).collect();
        for (i, text) in texts.iter().take(sizes.len()).enumerate() {
            let Some(page) = originals.get(&i) else {
                continue;
            };
            let got = b.page_text.get(&raw::id_text(*page)).and_then(string);
            check.eq(
                id,
                "pdf text",
                got.unwrap_or("") == string(text).unwrap_or(""),
            );
        }
        check.eq(
            id,
            "pdf text",
            b.page_text.len() <= texts.len().min(sizes.len()),
        );
        let (_, size) = pdf_layout(e, &pages);
        // The block's width is that of the widest original, even if that page was removed.
        let widest = sizes.iter().map(|s| s[0]).fold(0., f64::max);
        let scale = pdf_scale(pose.scale);
        Some(Box2 {
            source: vec![[0., 0.], [widest, 0.], [widest, size[1]], [0., size[1]]],
            target: outline(b.rect[2].into(), b.rect[3].into()),
            scale,
            angle: 0.,
        })
    }

    fn block(&mut self, check: &mut Check, e: &'a Element, b: &'a Block) {
        let Some((offset, scale, angle)) = e.pose() else {
            check.unavailable(e.id, "geometry", "invalid geometry");
            return;
        };
        let stored = Pose {
            offset,
            scale,
            angle,
        };
        let hung = self.hung(check, e);
        let pose = match &hung {
            Hung::Pdf { pose, .. } => *pose,
            _ => stored,
        };
        check.eq(e.id, "locked", b.locked == e.is("locked"));
        let content = self.content(check, e, b, pose);
        let turn = Lin::rs(b.rotation.into(), wide(b.scale));
        let origin = wide([b.rect[0], b.rect[1]]);
        let moved = wide(b.translation);
        // Corners as the result shows them, from its own rect origin.
        let own = |c: &Box2| -> Vec<P> {
            c.target
                .iter()
                .map(|&p| add(moved, turn.apply(p)))
                .collect()
        };
        let corners = |c: &Box2, offset: P| -> Vec<P> {
            let lin = Lin::rs(c.angle, c.scale);
            c.source
                .iter()
                .map(|&p| add(offset, lin.apply(p)))
                .collect()
        };
        match hung {
            Hung::Free | Hung::Pdf { .. } => {
                match (&hung, &b.anchor) {
                    (Hung::Free, None) => check.0.exact += 1,
                    (
                        Hung::Pdf { frame, page, .. },
                        Some(Anchor::Pdf {
                            frame: f, page: p, ..
                        }),
                    ) => {
                        check.eq(e.id, "anchor frame", *f == frame.id);
                        check.eq(e.id, "anchor page", p == page);
                    }
                    _ => check.eq(e.id, "anchor", false),
                }
                if let Some(c) = content {
                    let got: Vec<P> = own(&c).into_iter().map(|p| add(origin, p)).collect();
                    let extra =
                        1e-3 + 4. * got.iter().flatten().fold(0f64, |m, v| m.max(ulp(*v)));
                    check.points(e.id, "geometry", &got, &corners(&c, pose.offset), extra);
                } else if matches!(hung, Hung::Free) && e.kind == 6 && angle == 0. {
                    check.eq(e.id, "geometry", b.rect[0] == offset[0] as f32);
                }
            }
            Hung::Text {
                frame,
                anchor,
                lin,
                at,
            } => {
                let Some(Anchor::Text {
                    frame: named,
                    node,
                    spot,
                    gap,
                    before,
                    shared,
                    at: d,
                    world,
                }) = &b.anchor
                else {
                    check.eq(e.id, "anchor", false);
                    return;
                };
                check.eq(e.id, "anchor frame", Some(*named) == frame.id);
                self.text_anchor(
                    check,
                    e,
                    frame,
                    anchor,
                    (*node, *spot),
                    *before,
                    gap.is_some(),
                    *shared,
                    gap.flatten(),
                );
                if let Some(c) = content {
                    let d = lin.apply(wide(*d));
                    let relative: Vec<P> = own(&c).into_iter().map(|p| add(d, p)).collect();
                    let shown = corners(&c, offset);
                    // The displacement comes from f32 positions at the stale offset.
                    let extra =
                        2e-3 + 4. * shown.iter().flatten().fold(0f64, |m, v| m.max(ulp(*v)));
                    check.points(e.id, "anchor distance", &relative, &corners(&c, at), extra);
                    let stale: Vec<P> =
                        own(&c).into_iter().map(|p| add(wide(*world), p)).collect();
                    check.points(e.id, "fallback position", &stale, &shown, extra);
                }
            }
        }
    }
}

/// Matching outlines: in the element's coordinates, and in the result's rect before its transform.
struct Box2 {
    source: Vec<P>,
    target: Vec<P>,
    scale: P,
    angle: f64,
}

fn outline(w: f64, h: f64) -> Vec<P> {
    vec![[0., 0.], [w, 0.], [w, h], [0., h]]
}

#[derive(PartialEq)]
struct Style {
    colour: Colour,
    size: f64,
    family: Option<String>,
    bold: bool,
    italic: bool,
}

impl Style {
    /// All but the colour, which a full palette may move.
    fn same(&self, o: &Self) -> bool {
        self.size as f32 == o.size as f32
            && self.family == o.family
            && self.bold == o.bold
            && self.italic == o.italic
    }
}

fn family(v: Option<&str>) -> Option<String> {
    v.filter(|s| !s.is_empty() && *s != "sans-serif")
        .map(str::to_owned)
}

/// The size of a formula in 16 unit type, or none where the editor draws an empty box.
// shortcut: this is RaTeX's layout, not KaTeX's. Only a render in both apps can compare those.
fn formula(src: &str) -> Option<P> {
    if src.trim().is_empty() || src.len() > 4096 {
        return None;
    }
    let size = std::panic::catch_unwind(|| {
        let nodes = ratex_parser::parse(src).ok()?;
        let options = ratex_layout::LayoutOptions::default()
            .with_style(ratex_types::math_style::MathStyle::Display);
        let laid = ratex_layout::layout(&nodes, &options);
        ratex_layout::validate_layout(&laid).ok()?;
        let list = ratex_layout::to_display_list(&laid);
        Some([16. * list.width, 16. * (list.height + list.depth)])
    });
    size.ok()?.filter(|s| s.iter().all(|v| *v > 0. && *v < 1e5))
}

fn text_box(
    check: &mut Check,
    e: &Element,
    b: &Block,
    got_colour: Colour,
    palette: &BTreeMap<u8, [u8; 4]>,
    (told, rich_told): (colour::Told, bool),
) {
    let id = e.id;
    let (mut excused, mut lost) = (false, false);
    let mut read = |css: &str| match Colour::text(css, told) {
        colour::Text::Same(c) => Some(c),
        colour::Text::Changed(c) => {
            excused = true;
            c
        }
        colour::Text::Lost => {
            lost = true;
            None
        }
    };
    let colour = read(e.str("color").unwrap_or("#1a1a1a")).unwrap_or(colour::INK);
    let size = e.num("fontSize").filter(|v| v.is_finite() && *v > 0.);
    let size = size.unwrap_or(24.);
    let base = |colour, size| Style {
        colour,
        size,
        family: family(e.str("fontFamily")),
        bold: e.is("bold"),
        italic: e.is("italic"),
    };
    // The rich text wins unless it holds something its schema refuses.
    let stored = e.any("richText").filter(|doc| {
        let document = source::get(doc, "type").and_then(string) == Some("doc");
        if !document && rich_told {
            check.approved(id, "rich text");
        }
        document || !rich_told
    });
    let rich = stored.and_then(|doc| {
        let mut out = Vec::new();
        source::get(doc, "content").map_or(Some(()), |content| {
            for node in source::list(Some(content)) {
                let mut style = base(colour, size);
                match source::get(node, "type").and_then(string)? {
                    "hardBreak" => out.push(('\n', style)),
                    "text" => {
                        for mark in source::list(source::get(node, "marks")) {
                            if source::get(mark, "type").and_then(string)? != "textStyle" {
                                return None;
                            }
                            let a = source::get(mark, "attrs")?;
                            let part = |k| source::get(a, k);
                            if let Some(c) = part("color").and_then(string).and_then(&mut read)
                            {
                                style.colour = c;
                            }
                            if let Some(s) = part("fontSize").and_then(number) {
                                style.size = s.round();
                            }
                            if let Some(f) = part("fontFamily").and_then(string) {
                                style.family = family(Some(f));
                            }
                            if let Some(Any::Bool(v)) = part("bold") {
                                style.bold = *v;
                            }
                            if let Some(Any::Bool(v)) = part("italic") {
                                style.italic = *v;
                            }
                        }
                        let text = source::get(node, "text").and_then(string)?;
                        for c in text.chars() {
                            out.push((
                                c,
                                Style {
                                    family: style.family.clone(),
                                    ..style
                                },
                            ));
                        }
                    }
                    _ => return None,
                }
            }
            Some(())
        })?;
        Some(out)
    });
    let want = rich.unwrap_or_else(|| {
        let text = e.str("text").unwrap_or("");
        text.chars().map(|c| (c, base(colour, size))).collect()
    });

    if excused {
        check.approved(id, "text colour");
    }
    check.eq(id, "text colour", !lost);

    let box_size = b.fields.get("size").and_then(number).unwrap_or(f64::NAN);
    let box_family = b.fields.get("fontFamily").and_then(string);
    let box_flag = |k| b.fields.get(k) == Some(&Any::Bool(true));
    check.eq(id, "text size", box_size == f64::from(size as f32));
    colour_check(check, id, got_colour.same(colour), palette);
    check.eq(
        id,
        "font family",
        family(box_family) == family(e.str("fontFamily")),
    );
    check.eq(id, "bold", box_flag("bold") == e.is("bold"));
    check.eq(id, "italic", box_flag("italic") == e.is("italic"));
    let mut got = Vec::new();
    for (insert, marks) in &b.text {
        let style = Style {
            colour: marks
                .get("color")
                .and_then(number)
                .map_or(got_colour, |v| Colour::index(v as u32, palette)),
            size: marks.get("fontSize").and_then(number).unwrap_or(box_size),
            family: family(marks.get("fontFamily").and_then(string).or(box_family)),
            bold: marks
                .get("bold")
                .map_or(box_flag("bold"), |v| *v == Any::Bool(true)),
            italic: marks
                .get("italic")
                .map_or(box_flag("italic"), |v| *v == Any::Bool(true)),
        };
        check.eq(
            id,
            "text marks",
            ["underline", "strike", "code", "link"]
                .iter()
                .all(|k| !marks.contains_key(*k)),
        );
        match insert {
            Ok(s) => got.extend(s.chars().map(|c| {
                let style = Style {
                    family: style.family.clone(),
                    ..style
                };
                (c, style)
            })),
            Err(_) => got.push(('\u{fffc}', style)),
        }
    }
    let same = got.len() == want.len() && got.iter().zip(&want).all(|(g, w)| g.0 == w.0);
    check.eq(id, "text", same);
    if same {
        let shown = || (got.iter().zip(&want)).filter(|(_, w)| w.0 != '\n');
        check.eq(id, "text marks", shown().all(|(g, w)| g.1.same(&w.1)));
        let colours = shown().all(|(g, w)| g.1.colour.same(w.1.colour));
        colour_check(check, id, colours, palette);
    }
}

/// The outline in the element's coordinates, and in the block's.
fn shape(
    check: &mut Check,
    e: &Element,
    b: &Block,
    got_colour: Colour,
    palette: &BTreeMap<u8, [u8; 4]>,
) -> Option<(Vec<P>, Vec<P>)> {
    let id = e.id;
    let css = e.str("color").unwrap_or("#191c1e");
    match Colour::parse(css) {
        Some(want) => colour_check(check, id, got_colour.same(want), palette),
        None => check.unavailable(id, "colour", "colour not understood"),
    }
    let size = e.num("size").unwrap_or(8.);
    let size = if size > 0. && size.is_finite() {
        size
    } else {
        1.
    };
    let got = b.fields.get("size").and_then(number);
    check.eq(id, "width", got == Some(f64::from(size as f32)));
    let kind = e.str("shapeType").unwrap_or("rect");
    for key in ["dashed", "filled"] {
        let got = b.fields.get(key) == Some(&Any::Bool(true));
        // A line has nothing to fill, and Tauri ignores the flag on it.
        let want = truthy(e.any(key)) && !(key == "filled" && kind == "line");
        check.eq(id, key_name(key), got == want);
    }
    let geom: Vec<f64> = source::list(e.any("geom"))
        .iter()
        .filter_map(number)
        .filter(|v| v.is_finite())
        .collect();
    let complete = geom.len() == source::list(e.any("geom")).len();
    let quad =
        |x: f64, y: f64, w: f64, h: f64| vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    let source: Vec<P> = match (kind, geom.len()) {
        ("line", 4) | ("rect", 8) | ("triangle", 6) if complete => {
            geom.chunks(2).map(|p| [p[0], p[1]]).collect()
        }
        ("rect", 4) if complete => quad(geom[0], geom[1], geom[2], geom[3]),
        ("ellipse", 4) if complete => quad(
            geom[0].min(geom[0] + geom[2]),
            geom[1].min(geom[1] + geom[3]),
            geom[2].abs(),
            geom[3].abs(),
        ),
        _ => {
            check.unavailable(id, "shape", "malformed shape");
            return None;
        }
    };
    let stored = field(b, "shape");
    let named = stored == kind || (kind == "rect" && stored == "quad");
    check.eq(id, "shape kind", named);
    let [w, h] = [b.rect[2], b.rect[3]].map(f64::from);
    let target = match b.fields.get("pts") {
        Some(Any::Buffer(pts)) if !pts.is_empty() => pts
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| {
                let part = |at: usize| {
                    f64::from(f32::from_le_bytes(c[at..at + 4].try_into().unwrap()))
                };
                [part(0) * w, part(4) * h]
            })
            .collect(),
        _ => outline(w, h),
    };
    Some((source, target))
}

fn key_name(key: &str) -> &'static str {
    if key == "dashed" { "dashed" } else { "filled" }
}

fn audio(check: &mut Check, e: &Element, b: &Block, repaired: bool) {
    let id = e.id;
    let want = buffer(e.any("audioData")).map(|v| media::source_blob(v).0);
    let got = match b.fields.get("audio_source") {
        Some(Any::Array(a)) => raw::recording(a),
        _ => None,
    };
    check.eq(id, "media", got.as_ref().map(|g| &g.0) == want.as_ref());
    let (segments, bad) = audio_segments(e);
    if bad && repaired {
        check.approved(id, "transcript");
    } else if bad {
        check.unavailable(id, "transcript", "transcript segment times");
    }
    if let Some((_, [_, mime, name], duration)) = &got {
        let stored = e.str("mimeType").unwrap_or("");
        check.eq(id, "mime type", stored.is_empty() || mime == stored);
        check.eq(id, "file name", name == e.str("fileName").unwrap_or(""));
        let length = e.num("duration").filter(|d| d.is_finite() && *d >= 0.);
        check.eq(id, "duration", *duration == length.unwrap_or(0.));
    } else if !segments.is_empty() {
        check.unavailable(id, "transcript", "transcript without a recording");
    }
    if want.is_some() {
        let mut got: Vec<_> = b
            .captions
            .iter()
            .map(|c| (c.1[0] as f32, c.1[1] as f32, c.2.clone()))
            .collect();
        got.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        check.eq(id, "transcript", got == segments);
    }
    let creator = e.str("creatorPeerId").unwrap_or("");
    // Only an empty slot is tied to its creator; core names this device when there is none.
    if creator.is_empty() && want.is_some() {
        check.0.equivalent += 1;
    } else {
        check.eq(id, "creator", field(b, "creatorPeerId") == creator);
    }
    let claim = e.str("transcribingPeerId").unwrap_or("");
    let claim = if segments.is_empty() && want.is_some() {
        claim
    } else {
        ""
    };
    if want.is_some() || e.str("transcribingPeerId").is_none() {
        check.eq(
            id,
            "transcription claim",
            field(b, "transcribingPeerId") == claim,
        );
    }
}

/// Numbers compared by value, whatever their CRDT type.
fn json(v: &Any, depth: u8) -> Option<serde_json::Value> {
    use serde_json::Value;
    let depth = depth.checked_sub(1)?;
    Some(match v {
        Any::Null | Any::Undefined => Value::Null,
        Any::Bool(b) => Value::Bool(*b),
        Any::Number(n) => Value::from(n.as_f64()?),
        Any::String(s) => Value::String(s.to_string()),
        Any::Array(a) => Value::Array(a.iter().map(|v| json(v, depth)).collect::<Option<_>>()?),
        Any::Map(m) => Value::Object(
            m.iter()
                .map(|(k, v)| Some((k.clone(), json(v, depth)?)))
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

fn floats(v: &mut serde_json::Value) {
    use serde_json::Value;
    match v {
        Value::Number(n) => *v = n.as_f64().map_or(Value::Null, Value::from),
        Value::Array(a) => a.iter_mut().for_each(floats),
        Value::Object(m) => m.values_mut().for_each(floats),
        _ => {}
    }
}

/// A code output card's saved run and link.
fn card(check: &mut Check, e: &Element, b: &Block) {
    let id = e.id;
    let detached = b.fields.get("detached") == Some(&Any::Bool(true));
    let saved = field(b, "saved");
    if let Some(run @ Any::Map(_)) = e.any("savedOutput") {
        let want = json(run, 64);
        let mut got: Option<serde_json::Value> = serde_json::from_str(saved).ok();
        got.iter_mut().for_each(floats);
        // The converter may spell out the defaults the source left out.
        if let (Some(serde_json::Value::Object(got)), Some(serde_json::Value::Object(want))) =
            (&mut got, &want)
        {
            if !want.contains_key("dropped") && got.get("dropped") == Some(&0.0.into()) {
                got.remove("dropped");
            }
            if !want.contains_key("result")
                && got.get("result") == Some(&serde_json::Value::Null)
            {
                got.remove("result");
            }
        }
        check.eq(id, "saved output", got.is_some() && got == want);
        return;
    }
    check.eq(id, "saved output", saved.is_empty());
    check.eq(id, "detached", detached == e.is("detached"));
    let link = ["frameUuid", "blockId"].map(|k| e.str(k).and_then(source::reference));
    let got = [field(b, "page"), field(b, "code")];
    let want = match &link {
        [Some(page), Some(code)] => [page.as_str(), code.as_str()],
        _ => ["", ""],
    };
    check.eq(id, "code link", got == want);
}

pub(super) fn compare<T: ReadTxn>(
    check: &mut Check,
    txn: &T,
    source: &Source,
    target: &Target,
    present: &[bool],
    noted: &Noted,
    used: &mut media::Used,
) {
    let mut cx = Cx {
        noted,
        txn,
        target,
        frames: HashMap::new(),
        pages: RefCell::default(),
        blobs: RefCell::default(),
    };
    for e in &source.elements {
        if e.kind == 3 || e.kind == 4 {
            cx.frames.insert(&e.uuid, e);
        }
        for key in ["imageData", "pdfData", "audioData"] {
            if let Some(value) = buffer(e.any(key)) {
                let (digest, inline) = media::source_blob(value);
                *used.source.entry(digest).or_default() |= inline;
            }
        }
    }
    if let Some((bytes, _)) = style::tile_source(txn).as_ref().and_then(style::tile) {
        used.source.insert(media::hex(&bytes), true);
    }
    refer(target, used);
    for (e, present) in source.elements.iter().zip(present) {
        let Some(shown) = e.id.and_then(|id| target.shown.get(&id)) else {
            continue;
        };
        if !present {
            continue;
        }
        match shown {
            Shown::Block(b) if e.kind != 0 => cx.block(check, e, b),
            Shown::Block(_) => check.eq(e.id, "kind", false),
            _ if e.kind == 0 => cx.stroke(check, e, shown),
            _ => check.eq(e.id, "kind", false),
        }
    }
    for digest in cx.blobs.take() {
        used.source.insert(digest, true);
    }
}

/// Every media digest the result refers to.
fn refer(target: &Target, used: &mut media::Used) {
    for (id, shown) in &target.shown {
        let Shown::Block(b) = shown else { continue };
        let first = |key| match b.fields.get(key) {
            Some(Any::Array(a)) => a.first().and_then(raw::digest),
            _ => None,
        };
        let digests = [
            b.fields.get("blob").and_then(raw::digest),
            first("pdfSource"),
            first("audio_source"),
        ];
        let figures = b
            .nodes
            .iter()
            .filter_map(|n| n.fields.get("src").and_then(raw::digest));
        for digest in digests.into_iter().flatten().chain(figures) {
            used.target.push((Some(*id), digest));
        }
    }
    if let Some(Any::Array(tile)) = target.canvas.style.get("tile")
        && let Some(digest) = tile.first().and_then(raw::digest)
    {
        used.target.push((None, digest));
    }
}
