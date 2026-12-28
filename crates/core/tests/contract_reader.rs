//! A reader of docs/canvas-schema.md that shares no code with myelin_core.
#![allow(dead_code)]
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use yrs::{
    Any, Array, ArrayRef, Assoc, Doc, Map, MapRef, Out, ReadTxn, StickyIndex, Text, TextRef,
    Transact, Update,
    updates::{
        decoder::{Decode, Decoder, DecoderV1},
        encoder::Encode,
    },
};

pub type Id = u128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub at: [f32; 2],
    pub radius: f32,
    pub palette: u8,
    pub connected: bool,
}

pub fn id_text(id: Id) -> String {
    let h = format!("{id:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

pub fn id_of(text: &str) -> Option<Id> {
    let id = Id::from_str_radix(&text.replace('-', ""), 16).ok()?;
    (id != 0 && id_text(id) == text).then_some(id)
}

fn id_bytes(b: &[u8]) -> Id {
    Id::from_be_bytes(b.try_into().unwrap())
}

fn f(b: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// Header, framing and trailing bytes.
pub fn open(snapshot: &[u8]) -> Option<Doc> {
    let body = snapshot.strip_prefix(b"MYELIN\x01\x01")?;
    let mut decoder = DecoderV1::from(body);
    let update = Update::decode(&mut decoder).ok()?;
    if !decoder.read_to_end().ok()?.is_empty() {
        return None;
    }
    let doc = Doc::new();
    for root in ["layers", "buckets", "destinations"] {
        doc.get_or_insert_map(root);
    }
    doc.get_or_insert_array("layerOrder");
    doc.transact_mut().apply_update(update).ok()?;
    Some(doc)
}

fn map<T: ReadTxn>(m: &MapRef, t: &T, k: &str) -> Option<MapRef> {
    match m.get(t, k)? {
        Out::YMap(m) => Some(m),
        _ => None,
    }
}
fn any<T: ReadTxn>(m: &MapRef, t: &T, k: &str) -> Option<Any> {
    match m.get(t, k)? {
        Out::Any(a) => Some(a),
        _ => None,
    }
}
fn buf<T: ReadTxn>(m: &MapRef, t: &T, k: &str) -> Option<Vec<u8>> {
    match any(m, t, k)? {
        Any::Buffer(b) => Some(b.to_vec()),
        _ => None,
    }
}
fn flag<T: ReadTxn>(m: &MapRef, t: &T, k: &str) -> Option<bool> {
    match any(m, t, k)? {
        Any::Bool(b) => Some(b),
        _ => None,
    }
}

fn marker(b: &[u8]) -> Option<(Id, Id)> {
    (b.len() == 33 && b[0] == 1).then(|| (id_bytes(&b[1..17]), id_bytes(&b[17..33])))
}

/// First marker per target whose token wins, then unplaced targets by UUID.
fn ordered<T: ReadTxn>(order: &ArrayRef, t: &T, live: &BTreeMap<Id, Option<Id>>) -> Vec<Id> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in order.iter(t) {
        let Out::Any(Any::Buffer(b)) = item else {
            continue;
        };
        let Some((id, token)) = marker(&b) else {
            continue;
        };
        if live.get(&id) == Some(&Some(token)) && seen.insert(id) {
            out.push(id);
        }
    }
    out.extend(live.keys().filter(|id| !seen.contains(id)));
    out
}

#[derive(Clone)]
pub struct Header {
    pub pressure: bool,
    pub streamline: f32,
    pub zoom: f32,
    pub pipeline: u8,
    pub width: f32,
    pub dashed: bool,
    pub scale: f32,
    pub map: Option<[f32; 4]>,
}

#[derive(Clone)]
pub struct Record {
    pub header: Option<Header>,
    pub centreline: Vec<u8>,
    pub points: Vec<Point>,
    pub samples: Option<Vec<[i64; 3]>>,
}

fn varint(b: &mut &[u8]) -> Option<u32> {
    let mut v = 0u64;
    for i in 0..5 {
        let (&x, rest) = b.split_first()?;
        *b = rest;
        v |= u64::from(x & 127) << (7 * i);
        if x < 128 {
            return u32::try_from(v).ok();
        }
    }
    None
}

fn samples(mut b: &[u8]) -> Option<Vec<[i64; 3]>> {
    let n = varint(&mut b)? as usize;
    if n > 1_000_000 || n > b.len() / 3 {
        return None;
    }
    let mut last = [0i64; 3];
    let mut out = Vec::new();
    for _ in 0..n {
        for v in &mut last {
            let z = i64::from(varint(&mut b)?);
            *v += (z >> 1) ^ -(z & 1);
        }
        if last[0].abs() > 1 << 29 || last[1].abs() > 1 << 29 || !(0..=1023).contains(&last[2])
        {
            return None;
        }
        out.push(last);
    }
    b.is_empty().then_some(out)
}

// Packed points can start with the same four bytes; only the length tells the two apart.
fn is_wide(line: &[u8]) -> bool {
    line.starts_with(b"IKW\x01") && !line.len().is_multiple_of(8)
}

pub fn geometry(b: &[u8]) -> Option<Vec<Point>> {
    if let Some(wide) = b.strip_prefix(b"IKW\x01").filter(|_| is_wide(b)) {
        let ok = |v: f32| v.is_finite() && v.abs() <= 8_388_608.;
        let n = wide.len() / 16;
        if wide.len() % 16 != 0 || !(2..=1_000_000).contains(&n) {
            return None;
        }
        return wide
            .chunks(16)
            .enumerate()
            .map(|(i, c)| {
                let bits = u32::from_le_bytes(c[12..].try_into().unwrap());
                let p = Point {
                    at: [f(c, 0), f(c, 4)],
                    radius: f(c, 8),
                    palette: bits as u8,
                    connected: bits & 256 != 0,
                };
                (ok(p.at[0])
                    && ok(p.at[1])
                    && ok(p.radius)
                    && p.radius >= 0.
                    && bits < 512
                    && (i > 0 || !p.connected))
                    .then_some(p)
            })
            .collect();
    }
    if b.len() < 16 || !b.len().is_multiple_of(8) {
        return None;
    }
    let signed = |w: u32| ((w << 10) as i32 >> 10) as f32 / 16.;
    Some(
        b.chunks(8)
            .enumerate()
            .map(|(i, c)| {
                let [x, y] =
                    [0, 4].map(|at| u32::from_le_bytes(c[at..at + 4].try_into().unwrap()));
                Point {
                    at: [signed(x), signed(y)],
                    radius: (x >> 22) as f32 / 16.,
                    palette: (y >> 22) as u8,
                    // There is nothing before the first point to connect to.
                    connected: i > 0 && y >> 30 & 1 == 1,
                }
            })
            .collect(),
    )
}

pub fn record(b: &[u8]) -> Option<Record> {
    if !(b.starts_with(b"IKS") && b.get(7) == Some(&0x80)) {
        return Some(Record {
            header: None,
            centreline: b.to_vec(),
            points: geometry(b)?,
            samples: None,
        });
    }
    let bits = b[5];
    if b.len() < 20 || b[3] != 1 || bits > 15 || bits & 12 == 12 || b[6] != 0 {
        return None;
    }
    let mut at = 20;
    let mut header = Header {
        width: f(b, 8),
        pressure: bits & 1 != 0,
        streamline: f(b, 12),
        zoom: f(b, 16),
        pipeline: b[4],
        dashed: bits & 2 != 0,
        scale: 1.,
        map: None,
    };
    if bits & 4 != 0 && b.len() >= 24 {
        header.scale = f(b, 20);
        at = 24;
    } else if bits & 8 != 0 && b.len() >= 36 {
        let m = [f(b, 20), f(b, 24), f(b, 28), f(b, 32)];
        header.scale = (m[0] * m[3] - m[1] * m[2])
            .abs()
            .sqrt()
            .clamp(f32::MIN_POSITIVE, 10_000.);
        header.map = Some(m);
        at = 36;
    } else if bits & 12 != 0 {
        return None;
    }
    let within = |v: f32, max: f32| v > 0. && v <= max;
    if !within(header.width, 1e4)
        || !(f(b, 12) >= 0. && f(b, 12).is_finite())
        || !within(f(b, 16), f32::MAX)
        || !within(header.scale, 1e4)
        || header.map.is_some_and(|m| m.iter().any(|v| !v.is_finite()))
    {
        return None;
    }
    let mut rest = &b[at..];
    let n = varint(&mut rest)? as usize;
    let centreline = rest.get(..n).filter(|l| l.len() < rest.len())?.to_vec();
    // A centreline that begins like a pen record is malformed.
    if centreline.starts_with(b"IKS") && centreline.get(7) == Some(&0x80) {
        return None;
    }
    Some(Record {
        points: geometry(&centreline)?,
        samples: samples(&rest[n..]),
        centreline,
        header: Some(header),
    })
}

#[derive(Clone)]
pub enum Placement {
    /// owner, previous, destination, then offset, scale
    Route([Id; 3], [f32; 2], f32),
    Page {
        target: Id,
        previous: Id,
        previous_is_page: bool,
        at: [f32; 2],
        world: [f32; 2],
        gap: Option<f32>,
        order: u32,
        node: Id,
        trailing: bool,
        position: Vec<u8>,
        scale: f32,
        shared: Option<(Id, f32)>,
        spot: Option<Hold>,
    },
    Pdf {
        frame: Id,
        page: Id,
        previous: Id,
        previous_is_page: bool,
        at: [f32; 2],
        reference: f32,
        world: [f32; 2],
        scale: f32,
    },
}

fn finite<const N: usize>(b: &[u8], at: usize) -> Option<[f32; N]> {
    let v = std::array::from_fn(|i| f(b, at + 4 * i));
    v.iter().all(|v| v.is_finite()).then_some(v)
}

/// A position is empty, or one item of the node order with the association of its side.
fn position(b: &[u8], node: Id, trailing: bool) -> Option<()> {
    if b.is_empty() {
        return Some(());
    }
    let at = StickyIndex::decode_v1(b).ok()?;
    let side = if trailing {
        Assoc::Before
    } else {
        Assoc::After
    };
    (node != 0 && at.id().is_some() && at.assoc == side && at.encode_v1() == b).then_some(())
}

/// The distance of a line below its node's top, and the character or text that holds it.
pub type Hold = (f32, StickyIndex);

fn hold(b: &[u8], node: Id, trailing: bool) -> Option<Hold> {
    let [drop] = finite(b.get(..4)?, 0)?;
    let at = StickyIndex::decode_v1(&b[4..]).ok()?;
    // First byte 0 names an item and 2 a text; the last says After.
    let whole = matches!(b[4], 0 | 2) && b.last() == Some(&0) && at.encode_v1() == b[4..];
    (node != 0 && !trailing && whole).then_some((drop, at))
}

/// Where a spot shows: the cell, if it is in one, the offset and the distance.
pub type Spot = (Option<(usize, usize)>, usize, f32);

fn spot<T: ReadTxn>(t: &T, node: &Node, (drop, at): &Hold) -> Option<Spot> {
    let own = node.text.iter().map(|x| (None, x));
    let cells = node.table.iter().flat_map(|table| &table.cells).enumerate();
    let cells = cells.flat_map(|(r, row)| {
        let row = row.iter().enumerate().filter(|(_, c)| c.span != [0, 0]);
        row.filter_map(move |(c, cell)| Some((Some((r, c)), cell.text.as_ref()?)))
    });
    let mut texts = own.chain(cells);
    if let yrs::IndexScope::Nested(id) = at.scope() {
        let (cell, x) = texts.find(|(_, x)| {
            let branch: &yrs::branch::Branch = x.as_ref();
            branch.id() == yrs::BranchID::Nested(*id)
        })?;
        return Some((cell, x.len(t) as usize, *drop));
    }
    let found = at.get_offset_unredone(t)?;
    let (cell, _) = texts.find(|(_, x)| {
        let branch: &yrs::branch::Branch = x.as_ref();
        std::ptr::eq(branch, &*found.branch)
    })?;
    Some((cell, found.index as usize, *drop))
}

pub fn placement(b: &[u8]) -> Option<Placement> {
    let id = |at: usize| id_bytes(&b[at..at + 16]);
    let named = |at: &[usize]| at.iter().all(|at| id(*at) != 0);
    if b.len() == 48 {
        named(&[0, 16, 32]).then_some(())?;
        return Some(Placement::Route([id(0), id(16), id(32)], [0.; 2], 1.));
    }
    if b.len() < 60 || b[1] != 1 || b[3] != 0 {
        return None;
    }
    let bits = b[2];
    let scaled = |v: f32| (v.is_finite() && v > 0. && v != 1.).then_some(v);
    match (b[0], b.len()) {
        (3, 60 | 64)
            if bits & !2 == 0 && (bits & 2 != 0) == (b.len() == 64) && named(&[4, 20, 36]) =>
        {
            Some(Placement::Route(
                [id(4), id(20), id(36)],
                finite(b, 52)?,
                if bits & 2 != 0 { scaled(f(b, 60))? } else { 1. },
            ))
        }
        (3, 76) if bits < 2 && named(&[4, 20, 36]) => {
            let [reference] = finite(b, 60)?;
            let [scale] = finite(b, 72)?;
            (reference > 0. && scale > 0.).then_some(Placement::Pdf {
                frame: id(4),
                page: id(20),
                previous: id(36),
                previous_is_page: bits & 1 != 0,
                at: finite(b, 52)?,
                reference,
                world: finite(b, 64)?,
                scale,
            })
        }
        (2, 78..) if bits < 64 && (bits & 16 == 0 || bits & 1 != 0) && named(&[4, 20]) => {
            let len = usize::from(u16::from_le_bytes([b[76], b[77]]));
            let at_node = b.get(78..78 + len)?.to_vec();
            position(&at_node, id(60), bits & 8 != 0)?;
            let mut rest = &b[78 + len..];
            let mut scale = 1.;
            if bits & 4 != 0 {
                scale = scaled(f(rest.get(..4)?, 0))?;
                rest = &rest[4..];
            }
            let mut shared = None;
            if bits & 16 != 0 {
                let r = rest.get(..20)?;
                shared = Some((id_bytes(&r[..16]), f(r, 16)));
                rest = &rest[20..];
                shared.filter(|s| s.0 != 0 && s.1.is_finite() && s.1 >= 0.)?;
            }
            let mut spot = None;
            if bits & 32 != 0 {
                spot = Some(hold(rest, id(60), bits & 8 != 0)?);
                rest = &[];
            }
            let [gap] = finite(b, 52)?;
            (rest.is_empty() && gap >= 0.).then_some(Placement::Page {
                target: id(4),
                previous: id(20),
                previous_is_page: bits & 2 != 0,
                at: finite(b, 36)?,
                world: finite(b, 44)?,
                gap: (bits & 1 != 0).then_some(gap),
                order: u32::from_le_bytes(b[56..60].try_into().unwrap()),
                node: id(60),
                trailing: bits & 8 != 0,
                position: at_node,
                scale,
                shared,
                spot,
            })
        }
        _ => None,
    }
}

type Entries = BTreeMap<String, Out>;

fn entries<T: ReadTxn>(m: Option<MapRef>, t: &T) -> Entries {
    m.map_or_else(BTreeMap::new, |m| {
        m.iter(t).map(|(k, v)| (k.to_string(), v)).collect()
    })
}
fn plain(m: &Entries, k: &str) -> Option<Any> {
    match m.get(k)? {
        Out::Any(a) => Some(a.clone()),
        _ => None,
    }
}
fn bytes(m: &Entries, k: &str) -> Option<Vec<u8>> {
    match plain(m, k)? {
        Any::Buffer(b) => Some(b.to_vec()),
        _ => None,
    }
}
fn num(v: &Any) -> Option<f64> {
    match v {
        Any::Number(n) => n.as_f64().filter(|n| n.is_finite()),
        _ => None,
    }
}
fn number(m: &Entries, k: &str) -> Option<f64> {
    num(&plain(m, k)?)
}
fn text(m: &Entries, k: &str) -> Option<String> {
    match plain(m, k)? {
        Any::String(s) => Some(s.to_string()),
        _ => None,
    }
}
fn yes(m: &Entries, k: &str) -> bool {
    plain(m, k) == Some(Any::Bool(true))
}

#[derive(Clone, Default)]
struct Look {
    offset: [f32; 2],
    color: Option<u8>,
    width: Option<f32>,
}

struct Cut {
    source: String,
    gaps: Vec<[u64; 2]>,
    starts: Vec<(u64, Id)>,
    parent: Id,
    look: Look,
}

fn color(v: Option<Any>) -> Option<u8> {
    num(&v?)
        .filter(|v| (0. ..=127.).contains(v) && v.fract() == 0.)
        .map(|v| v as u8)
}
fn width(v: Option<Any>) -> Option<f32> {
    num(&v?)
        .filter(|v| *v > 0. && *v <= 10_000.)
        .map(|v| v as f32)
}
fn offset(v: Option<Any>) -> Option<[f32; 2]> {
    match v? {
        Any::Buffer(b) if b.len() == 8 => finite(&b, 0),
        _ => None,
    }
}

fn cut(value: &Out) -> Option<Cut> {
    let Out::Any(Any::Map(m)) = value else {
        return None;
    };
    let (Any::String(source), Any::Buffer(gaps), Any::Buffer(starts)) =
        (m.get("source")?, m.get("gaps")?, m.get("starts")?)
    else {
        return None;
    };
    if gaps.is_empty() || gaps.len() % 16 != 0 || starts.len() % 24 != 0 {
        return None;
    }
    let long = |b: &[u8]| u64::from_le_bytes(b.try_into().unwrap());
    let parent = match m.get("parent") {
        None => id_of(source.split('/').next()?)?,
        Some(Any::Buffer(b)) if b.len() == 16 => id_bytes(b),
        _ => return None,
    };
    let gaps: Vec<_> = gaps
        .chunks(16)
        .map(|c| [long(&c[..8]), long(&c[8..])])
        .collect();
    gaps.iter().all(|g| g[0] < g[1]).then(|| Cut {
        source: source.to_string(),
        gaps,
        starts: starts
            .chunks(24)
            .map(|c| (long(&c[..8]), id_bytes(&c[8..])))
            .filter(|s| s.1 != 0)
            .collect(),
        parent,
        look: Look {
            offset: offset(m.get("offset").cloned()).unwrap_or_default(),
            color: color(m.get("color").cloned()),
            width: width(m.get("width").cloned()),
        },
    })
}

/// Samples in the segment ending at `b`: at most two units apart.
fn steps(a: &Point, b: &Point, wide: bool) -> u64 {
    if !b.connected {
        return 1;
    }
    let d = [0, 1].map(|i| f64::from(b.at[i]) - f64::from(a.at[i]));
    if wide {
        return (((d[0] * d[0] + d[1] * d[1]).sqrt() / 2.).ceil() as u64).max(1);
    }
    let [x, y] = d.map(|v| (v * 16.) as i64);
    let squared = (x * x + y * y) as u64;
    let root = squared.isqrt();
    (root + u64::from(root * root < squared))
        .div_ceil(32)
        .max(1)
}

/// The runs of `line` left outside the sorted `gaps`, each with its first sample ordinal.
fn survivors(line: &[Point], wide: bool, gaps: &[[u64; 2]]) -> Vec<(u64, Vec<Point>)> {
    let mut out: Vec<(u64, Vec<Point>)> = Vec::new();
    let (mut at, mut open) = (0, false);
    for (i, b) in line.iter().enumerate() {
        let a = &line[i.saturating_sub(1)];
        let n = if i == 0 { 1 } else { steps(a, b, wide) };
        let connected = i > 0 && b.connected;
        open &= connected;
        let point = |k: u64, connected| {
            let mix = |a: f32, b: f32| {
                if wide {
                    let t = (k + 1) as f64 / n as f64;
                    (f64::from(a) + (f64::from(b) - f64::from(a)) * t) as f32
                } else {
                    let t = (k + 1) as f32 / n as f32;
                    ((a + (b - a) * t) * 16.).round() / 16.
                }
            };
            let whole = k + 1 == n;
            Point {
                at: if whole {
                    b.at
                } else {
                    [mix(a.at[0], b.at[0]), mix(a.at[1], b.at[1])]
                },
                radius: if whole {
                    b.radius
                } else {
                    mix(a.radius, b.radius)
                },
                palette: b.palette,
                connected,
            }
        };
        // Only ordinals next to a gap or an end can matter.
        let mut k = 0;
        while k < n {
            let s = at + k;
            if let Some(g) = gaps.iter().find(|g| g[0] <= s && s < g[1]) {
                open = false;
                k = (g[1] - at).min(n);
                continue;
            }
            let end = gaps
                .iter()
                .map(|g| g[0])
                .filter(|g| *g > s)
                .min()
                .map_or(n, |g| (g - at).min(n));
            if !open {
                out.push((s, vec![point(k, false)]));
                open = true;
            }
            let run = out.last_mut().unwrap();
            if at + end - 1 > run.0 {
                run.1.push(point(end - 1, true));
            }
            k = end;
        }
        at += n;
    }
    for run in &mut out {
        if let [p] = run.1[..] {
            run.1.push(Point {
                connected: true,
                ..p
            });
        }
    }
    out
}

pub struct Ink {
    pub id: Id,
    pub aliases: Vec<Id>,
    /// Effective solid centreline where it shows.
    pub points: Vec<Point>,
    /// Off when a coordinate or radius passes 2^23, which leaves nothing to draw.
    pub drawn: bool,
    pub dashed: bool,
    pub locked: bool,
    pub thickness: Option<f32>,
    /// How the pen drew it, for a record that is neither cut nor replaced.
    pub pen: Option<(Header, Option<Vec<[f32; 3]>>)>,
}

#[derive(Clone)]
struct Piece {
    id: Id,
    aliases: Vec<Id>,
    /// `source UUID/digest` this piece was cut from, and the equal revisions of its aliases.
    revisions: Vec<String>,
    look: Look,
    body: Record,
    untouched: bool,
}

struct Bucket {
    id: Id,
    fields: Entries,
    maps: HashMap<&'static str, Entries>,
    sequence: Vec<Vec<u8>>,
    cuts: Vec<Cut>,
}

fn hex(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Bucket {
    fn read<T: ReadTxn>(id: Id, m: MapRef, t: &T) -> Self {
        let mut sequence = Vec::new();
        if let Some(Out::YArray(a)) = m.get(t, "strokes") {
            sequence.extend(a.iter(t).map(|v| match v {
                Out::Any(Any::Buffer(b)) => b.to_vec(),
                _ => Vec::new(),
            }));
        }
        let names = [
            "placements",
            "strokeOffsets",
            "strokeColors",
            "strokeGeometry",
            "strokeWidths",
            "strokeCuts",
            "inkPlacement",
        ];
        let maps: HashMap<_, _> = names.map(|k| (k, entries(map(&m, t, k), t))).into();
        let cuts = (maps["strokeCuts"].iter())
            .filter_map(|(k, v)| id_of(k).and(cut(v)))
            .collect();
        Self {
            id,
            sequence,
            cuts,
            maps,
            fields: entries(Some(m), t),
        }
    }

    fn property<R>(
        &self,
        map: &str,
        p: &Piece,
        read: impl Fn(Option<Any>) -> Option<R>,
    ) -> Option<R> {
        std::iter::once(p.id)
            .chain(p.aliases.iter().copied())
            .find_map(|id| read(plain(&self.maps[map], &id_text(id))))
    }

    fn overridden(&self, p: &Piece) -> Option<Record> {
        let get =
            |key: String| bytes(&self.maps["strokeGeometry"], &key).and_then(|b| record(&b));
        std::iter::once(p.id)
            .chain(p.aliases.iter().copied())
            .find_map(|id| match &p.revisions[..] {
                [] => get(id_text(id)),
                revisions => revisions
                    .iter()
                    .find_map(|r| get(format!("{}/{r}", id_text(id)))),
            })
    }

    /// What survives of one backing record, in its drawing order.
    fn pieces(&self, id: Id, body: Record, taken: &BTreeSet<Id>) -> Vec<Piece> {
        let mut out = Vec::new();
        let mut used = BTreeSet::new();
        let whole = Piece {
            id,
            aliases: vec![],
            revisions: vec![],
            look: Look::default(),
            body,
            untouched: true,
        };
        let mut work = vec![whole];
        while let Some(mut p) = work.pop() {
            let replaced = self.overridden(&p);
            let fresh = replaced.is_some() || p.revisions.is_empty();
            if let Some(body) = replaced {
                p.untouched = false;
                p.body = Record {
                    samples: p.body.samples.take(),
                    ..body
                };
            }
            match fresh.then(|| self.divide(&p, &mut used, taken)).flatten() {
                Some(children) => work.extend(children.into_iter().rev()),
                None => out.push(p),
            }
        }
        out
    }

    fn divide(
        &self,
        p: &Piece,
        used: &mut BTreeSet<String>,
        taken: &BTreeSet<Id>,
    ) -> Option<Vec<Piece>> {
        let digest = hex(&p.body.centreline);
        let revisions: Vec<_> = std::iter::once(p.id)
            .chain(p.aliases.iter().copied())
            .map(|id| format!("{}/{digest}", id_text(id)))
            .filter(|r| self.cuts.iter().any(|c| c.source == *r) && used.insert(r.clone()))
            .collect();
        let cuts: Vec<_> = self
            .cuts
            .iter()
            .filter(|c| revisions.contains(&c.source))
            .collect();
        if cuts.is_empty() {
            return None;
        }
        let mut gaps: Vec<_> = cuts.iter().flat_map(|c| c.gaps.iter().copied()).collect();
        let mut starts: Vec<_> = cuts.iter().flat_map(|c| c.starts.iter().copied()).collect();
        gaps.sort_unstable();
        starts.sort_unstable();
        let mut clusters: Vec<[u64; 2]> = Vec::new();
        for g in &gaps {
            match clusters.last_mut().filter(|c| g[0] < c[1]) {
                Some(c) => c[1] = c[1].max(g[1]),
                None => clusters.push(*g),
            }
        }
        let wide = is_wide(&p.body.centreline);
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for (from, points) in survivors(&p.body.points, wide, &gaps) {
            let own = starts.partition_point(|s| s.0 <= from);
            let id = own.checked_sub(1).map_or(p.id, |i| starts[i].1);
            if !seen.insert(id) || (id != p.id && taken.contains(&id)) {
                return None;
            }
            let mut aliases = Vec::new();
            if own > 1 {
                let at = starts[own - 1].0;
                let gap = clusters.iter().find(|c| c[1] >= at).filter(|c| c[0] < at);
                // Starts at the same boundary lose to the greatest UUID, as do overlapped ones.
                let lost = starts[..own - 1]
                    .iter()
                    .rev()
                    .take_while(|s| s.0 == at || gap.is_some_and(|c| s.0 > c[0]));
                aliases.extend(
                    lost.map(|s| s.1)
                        .filter(|a| *a != p.id && !taken.contains(a) && seen.insert(*a)),
                );
            }
            let cut = cuts.iter().find(|c| c.starts.iter().any(|s| s.1 == id));
            out.push(Piece {
                id,
                aliases,
                revisions: revisions.clone(),
                look: cut.map_or_else(|| p.look.clone(), |c| c.look.clone()),
                body: Record {
                    header: p.body.header.clone(),
                    // The source's, which tells packed from wide.
                    centreline: p.body.centreline.clone(),
                    points,
                    samples: None,
                },
                untouched: false,
            });
        }
        Some(out)
    }

    /// A piece's own placement, else that of its nearest ancestor with one.
    fn placed(&self, piece: &Piece, source: Id, all: &[Piece]) -> Option<Placement> {
        let register = &self.maps["inkPlacement"];
        let (mut id, mut left) = (piece.id, self.cuts.len() + 1);
        loop {
            let aliases = all
                .iter()
                .find(|p| p.id == id)
                .map_or(&[][..], |p| &p.aliases);
            let mut own = std::iter::once(id).chain(aliases.iter().copied());
            // A route that names another bucket as the owner is no assignment here.
            let ours = |p: &Placement| !matches!(p, Placement::Route(r, ..) if r[0] != self.id);
            let read = |id| placement(&bytes(register, &id_text(id))?).filter(ours);
            if let Some(found) = own.find_map(read) {
                return Some(found);
            }
            if id == source || left == 0 {
                return None;
            }
            left -= 1;
            let parents = self
                .cuts
                .iter()
                .filter(|c| c.starts.iter().any(|s| s.1 == id));
            let parent = parents.map(|c| c.parent).min()?;
            let parent = all
                .iter()
                .find(|p| p.aliases.contains(&parent))
                .map_or(parent, |p| p.id);
            // A parent whose cut is gone sends the search on at the source stroke.
            let cut = |id| self.cuts.iter().any(|c| c.starts.iter().any(|s| s.1 == id));
            id = if cut(parent) { parent } else { source };
        }
    }

    fn show(&self, p: &Piece, at: [f32; 2], conversion: f32) -> Ink {
        let look = Look {
            offset: self
                .property("strokeOffsets", p, offset)
                .unwrap_or(p.look.offset),
            color: self.property("strokeColors", p, color).or(p.look.color),
            width: self.property("strokeWidths", p, width).or(p.look.width),
        };
        let header = p.body.header.as_ref();
        let thickness = header.map(|h| look.width.unwrap_or(h.width) * h.scale);
        let factor = thickness.map_or(1., |t| t / 40.);
        let mut points = p.body.points.clone();
        // Packed radii are rounded to a sixteenth, unless one no longer fits a packed word.
        let rounded = |r: f32| (r * 16. * factor + 0.5).floor();
        let packed = header.is_some()
            && !is_wide(&p.body.centreline)
            && points.iter().all(|q| rounded(q.radius) <= 1023.);
        for q in &mut points {
            q.radius = if packed {
                rounded(q.radius) / 16.
            } else {
                q.radius * factor
            } * conversion;
            q.at = [0, 1].map(|i| q.at[i] * conversion + at[i] + look.offset[i]);
            q.palette = look.color.map_or(q.palette, |c| c | q.palette & 128);
        }
        let mut keys = std::iter::once(p.id).chain(p.aliases.iter().copied());
        Ink {
            id: p.id,
            aliases: p.aliases.clone(),
            drawn: points.iter().all(|q| {
                [q.at[0], q.at[1], q.radius]
                    .iter()
                    .all(|v| v.abs() <= 8_388_608.)
            }),
            points,
            dashed: header.is_some_and(|h| h.dashed),
            locked: keys.any(|id| yes(&self.fields, &format!("locked:{}", id_text(id)))),
            thickness: thickness.map(|t| t * conversion),
            pen: header.filter(|_| p.untouched).map(|h| {
                let input = p.body.samples.as_ref().map(|samples| {
                    let unit = |[x, y, p]: &[i64; 3]| {
                        [*x as f32 / 64., *y as f32 / 64., *p as f32 / 1023.]
                    };
                    samples.iter().map(unit).collect()
                });
                (h.clone(), input)
            }),
        }
    }
}

/// Text split into runs; an object run holds the embedded value.
pub type Runs = Vec<(Result<String, Any>, BTreeMap<String, Any>)>;

fn runs<T: ReadTxn>(text: &TextRef, t: &T) -> Runs {
    text.diff(t, |_| ())
        .into_iter()
        .map(|d| {
            let mut marks = BTreeMap::new();
            for (k, v) in d.attributes.iter().flat_map(|a| a.iter()) {
                let ok = match (&**k, v) {
                    ("bold" | "italic", Any::Bool(_)) => true,
                    ("strike" | "underline" | "code", Any::Bool(on)) => *on,
                    ("link" | "fontFamily", Any::String(s)) => !s.is_empty(),
                    ("link", Any::Map(m)) => {
                        matches!(m.get("href"), Some(Any::String(s)) if !s.is_empty())
                    }
                    ("color", v) => {
                        num(v).is_some_and(|v| v.fract() == 0. && (0. ..256.).contains(&v))
                    }
                    ("fontSize", v) => {
                        num(v).is_some_and(|v| v.fract() == 0. && (1. ..65536.).contains(&v))
                    }
                    _ => false,
                };
                if ok {
                    marks.insert(k.to_string(), v.clone());
                }
            }
            match d.insert {
                Out::Any(Any::String(s)) => (Ok(s.to_string()), marks),
                Out::Any(v) => (Err(current_embed(v, d.attributes.as_deref())), marks),
                _ => (Err(Any::Undefined), marks),
            }
        })
        .collect()
}

/// A block embed's kind is the well-formed attribute `block:<n>` if it has one, `n` being its own. A
/// formula with a valid `n` has its source in the string `latex:<n>`.
fn current_embed(embed: Any, attrs: Option<&yrs::types::Attrs>) -> Any {
    let Any::Map(fields) = &embed else {
        return embed;
    };
    let n = fields.get("n").and_then(num);
    let n = n.filter(|n| n.fract() == 0. && (1. ..=u32::MAX.into()).contains(n));
    if let (Some(Any::String(_)), 2, Some(n)) = (fields.get("latex"), fields.len(), n) {
        let later = attrs.and_then(|a| a.get(format!("latex:{n}").as_str()));
        let later = later.filter(|v| matches!(v, Any::String(_)));
        let latex = later.unwrap_or(&fields["latex"]).clone();
        return Any::from(std::collections::HashMap::from([(
            "latex".to_owned(),
            latex,
        )]));
    }
    let later = attrs
        .filter(|_| fields.contains_key("block"))
        .and_then(|a| a.get(format!("block:{}", n.unwrap_or(0.)).as_str()))
        .filter(|v| matches!(v, Any::Map(m) if matches!(m.get("kind"), Some(Any::String(_)))));
    match later {
        Some(kind) => {
            let mut fields = (**fields).clone();
            fields.insert("block".to_owned(), kind.clone());
            Any::from(fields)
        }
        None => embed,
    }
}

#[derive(Default)]
pub struct Cell {
    pub text: Option<TextRef>,
    pub runs: Runs,
    pub header: Option<bool>,
    pub spacing: Option<String>,
    pub kind: Option<Any>,
    /// Columns and rows covered; zero when another cell covers this one.
    pub span: [usize; 2],
}

#[derive(Default)]
pub struct Table {
    pub columns: Vec<String>,
    pub align: Vec<String>,
    pub ratios: Vec<f64>,
    pub style: Vec<BTreeMap<String, Any>>,
    /// Stored cell widths by shown row and column.
    pub widths: BTreeMap<(usize, usize), u32>,
    pub rows: Vec<Id>,
    pub head: Vec<usize>,
    pub cells: Vec<Vec<Cell>>,
}

/// A style property is a finite number, a string or a boolean.
fn property(v: Any) -> Option<Any> {
    match &v {
        Any::String(_) | Any::Bool(_) => Some(v),
        _ => num(&v).map(|_| v),
    }
}

fn table<T: ReadTxn>(m: &MapRef, t: &T) -> Table {
    let mut columns: Vec<String> = Vec::new();
    let Some(Out::YArray(a)) = m.get(t, "columns") else {
        return Table::default();
    };
    for v in a.iter(t) {
        if let Out::Any(Any::String(s)) = v
            && !columns.iter().any(|c| **c == *s)
        {
            columns.push(s.to_string());
        }
    }
    let f = entries(Some(m.clone()), t);
    let align = columns
        .iter()
        .map(|c| text(&f, &format!("align.{c}")).unwrap_or_default())
        .collect();
    let mut ratios: Vec<f64> = match plain(&f, "colRatios") {
        Some(Any::Map(w)) if w.len() == columns.len() => columns
            .iter()
            .filter_map(|c| num(w.get(c)?).filter(|w| *w > 0.))
            .collect(),
        _ => vec![],
    };
    if ratios.len() != columns.len() {
        ratios.clear();
    }
    let style = columns
        .iter()
        .map(|c| {
            let prefix = format!("col.{c}.");
            f.iter()
                .filter_map(|(k, v)| match v {
                    Out::Any(v) => {
                        Some((k.strip_prefix(&prefix)?.to_string(), property(v.clone())?))
                    }
                    _ => None,
                })
                .collect()
        })
        .collect();
    let stored = records(m, t, "rowOrder", "rowRecords");
    let gone = |r: &Entries| r.contains_key(":gone");
    let live: Vec<_> = stored.iter().filter(|r| !gone(&r.1)).collect();
    let rows: Vec<Id> = live.iter().map(|r| r.0).collect();
    let content = |r: &Entries, c: &str| match r.get(c) {
        Some(Out::YText(x)) => runs(x, t),
        _ => vec![],
    };
    let cell = |r: &Entries, c: &str| Cell {
        text: match r.get(c) {
            Some(Out::YText(x)) => Some(x.clone()),
            _ => None,
        },
        runs: content(r, c),
        header: match plain(r, &format!("{c}:h")) {
            Some(Any::Bool(b)) => Some(b),
            _ => None,
        },
        spacing: text(r, &format!("{c}:ls"))
            .filter(|s| ["compact", "normal", "relaxed", "double"].contains(&&**s)),
        kind: plain(r, &format!("{c}:k")),
        span: [1, 1],
    };
    let mut cells: Vec<Vec<Cell>> = live
        .iter()
        .map(|(_, r)| columns.iter().map(|c| cell(r, c)).collect())
        .collect();

    let width = |r: &Entries, c: &str| {
        number(r, &format!("{c}:w"))
            .filter(|w| w.fract() == 0. && (1. ..=u32::MAX.into()).contains(w))
            .map(|w| w as u32)
    };
    let mut widths = BTreeMap::new();
    for (i, (_, r)) in live.iter().enumerate() {
        let row = columns.iter().enumerate();
        widths.extend(row.filter_map(|(c, k)| Some(((i, c), width(r, k)?))));
    }

    // Merged cells: (first position, row UUID, column) decides who takes contested positions.
    let mut row_at = BTreeMap::new();
    for (i, r) in rows.iter().enumerate() {
        row_at.entry(*r).or_insert(i);
    }
    let mut merged = Vec::new();
    for (id, r) in &stored {
        let owners: BTreeSet<_> = r
            .keys()
            .filter_map(|k| k.strip_suffix(":cols").or(k.strip_suffix(":rows")))
            .collect();
        for c in owners {
            let members = |field: &str| match plain(r, &format!("{c}:{field}")) {
                Some(Any::Array(a)) => a
                    .iter()
                    .filter_map(|v| {
                        if let Any::String(s) = v {
                            Some(s.to_string())
                        } else {
                            None
                        }
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let own = (row_at.get(id).copied(), columns.iter().position(|x| x == c));
            let hull = |own: Option<usize>, others: Vec<usize>| {
                let all = || own.into_iter().chain(others.iter().copied());
                Some((all().min()?, all().max()?))
            };
            let at_row = members("rows")
                .iter()
                .filter_map(|m| row_at.get(&id_of(m)?).copied())
                .collect();
            let at_col = members("cols")
                .iter()
                .filter_map(|m| columns.iter().position(|x| x == m))
                .collect();
            if let (Some(h), Some(w)) = (hull(own.0, at_row), hull(own.1, at_col)) {
                merged.push(((h.0, w.0), *id, c, (h.1, w.1), own.0.zip(own.1), r));
            }
        }
    }
    merged.sort_by_key(|m| (m.0, m.1, m.2));
    let mut claimed = BTreeSet::new();
    for (lo, _, c, hi, home, r) in merged {
        let free = |r: usize, c: usize| {
            !claimed.contains(&(r, c)) && (cells[r][c].runs.is_empty() || home == Some((r, c)))
        };
        let grow = |(r, c): (usize, usize)| {
            let w = (c + 1..=hi.1).take_while(|c| free(r, *c)).count() + 1;
            let h = (r + 1..=hi.0)
                .take_while(|r| (c..c + w).all(|c| free(*r, c)))
                .count()
                + 1;
            [w, h]
        };
        let mut spots = (lo.0..=hi.0).flat_map(|r| (lo.1..=hi.1).map(move |c| (r, c)));
        let Some(mut at) = spots.find(|p| free(p.0, p.1)) else {
            continue;
        };
        let mut span = grow(at);
        if let Some(h) = home
            && !((at.0..at.0 + span[1]).contains(&h.0) && (at.1..at.1 + span[0]).contains(&h.1))
        {
            if claimed.contains(&h) {
                continue;
            }
            at = h;
            span = grow(at);
        }
        if let Some((r, c)) = home {
            cells[r][c] = Cell {
                span: [1, 1],
                ..Cell::default()
            };
        }
        for r in at.0..at.0 + span[1] {
            for c in at.1..at.1 + span[0] {
                claimed.insert((r, c));
                cells[r][c] = Cell::default();
                widths.remove(&(r, c));
            }
        }
        for i in at.1..at.1 + span[0] {
            widths.extend(width(r, &columns[i]).map(|w| ((at.0, i), w)));
        }
        cells[at.0][at.1] = Cell { span, ..cell(r, c) };
    }
    let head = (0..rows.len())
        .filter(|i| yes(&live[*i].1, ":head"))
        .collect();
    Table {
        columns,
        align,
        ratios,
        style,
        widths,
        rows,
        head,
        cells,
    }
}

/// Records of an order array and a record map, in order.
fn records<T: ReadTxn>(m: &MapRef, t: &T, order: &str, map_key: &str) -> Vec<(Id, Entries)> {
    let (Some(Out::YArray(order)), Some(all)) = (m.get(t, order), map(m, t, map_key)) else {
        return vec![];
    };
    let mut found: BTreeMap<Id, Entries> = BTreeMap::new();
    for (k, v) in all.iter(t) {
        if let (Some(id), Out::YMap(r)) = (id_of(k), v) {
            found.insert(id, entries(Some(r), t));
        }
    }
    let live = found
        .iter()
        .map(|(id, r)| (*id, token(bytes(r, "placement"))))
        .collect();
    let ids = ordered(&order, t, &live);
    ids.into_iter()
        .map(|id| (id, found.remove(&id).unwrap()))
        .collect()
}

fn token(b: Option<Vec<u8>>) -> Option<Id> {
    b.filter(|b| b.len() == 16)
        .map(|b| id_bytes(&b))
        .filter(|id| *id != 0)
}

pub struct Node {
    pub id: Id,
    pub kind: String,
    pub level: u8,
    pub fields: BTreeMap<String, Any>,
    pub text: Option<TextRef>,
    pub runs: Runs,
    pub caption: Runs,
    pub style: BTreeMap<String, Any>,
    pub table: Option<Table>,
}

fn node<T: ReadTxn>(id: Id, r: &Entries, m: &MapRef, t: &T) -> Option<Node> {
    let kind = text(r, "kind")?;
    let whole = |lo: f64, hi: f64, or: f64| {
        number(r, "level").map_or(or, |v| v.trunc().clamp(lo, hi)) as u8
    };
    let level = match &*kind {
        "h" => whole(1., 6., 1.),
        "bullet" | "ordered" | "task" => whole(0., 4., 0.),
        "p" | "quote" | "code" | "math" | "mermaid" | "figure" | "rule" | "break" | "table" => {
            0
        }
        _ => return None,
    };
    let (own, body) = match r.get("text") {
        _ if ["figure", "rule", "break", "table"].contains(&&*kind) => (None, vec![]),
        Some(Out::YText(x)) => (Some(x.clone()), runs(x, t)),
        _ => return None,
    };
    // A string spelling a stored file is no reference.
    let spelled = |k: &str, v: &Any| {
        let digest = match v {
            Any::String(v) if *kind == *"figure" && k == "src" => v.strip_prefix("blob:"),
            _ => None,
        };
        digest.is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    let fields = r.iter().filter_map(|(k, v)| match v {
        Out::Any(v) if !spelled(k, v) => Some((k.clone(), v.clone())),
        _ => None,
    });
    Some(Node {
        id,
        level,
        text: own,
        runs: body,
        caption: match r.get("caption") {
            Some(Out::YText(x)) => runs(x, t),
            _ => vec![],
        },
        style: fields
            .clone()
            .filter_map(|(k, v)| Some((k.strip_prefix("style.")?.to_string(), property(v)?)))
            .collect(),
        table: (kind == "table").then(|| table(m, t)),
        fields: fields.collect(),
        kind,
    })
}

/// A page's order array and what an anchor needs of it.
pub enum Anchor {
    Text {
        frame: Id,
        node: Option<usize>,
        spot: Option<Spot>,
        gap: Option<Option<f32>>,
        before: f32,
        shared: Option<Id>,
        at: [f32; 2],
        world: [f32; 2],
    },
    Pdf {
        frame: Id,
        page: Id,
        at: [f32; 2],
        reference: [f32; 2],
        world: [f32; 4],
    },
}

pub struct Block {
    pub id: Id,
    pub kind: String,
    pub rect: [f32; 4],
    pub locked: bool,
    pub translation: [f32; 2],
    pub scale: [f32; 2],
    pub rotation: f32,
    pub fields: BTreeMap<String, Any>,
    pub text: Runs,
    pub nodes: Vec<Node>,
    /// Shown PDF pages: UUID, source index unless blank, size in points.
    pub pages: Vec<(Id, Option<usize>, [f32; 2])>,
    pub page_text: BTreeMap<String, Any>,
    pub captions: Vec<(Id, [f64; 2], String)>,
    pub anchor: Option<Anchor>,
    pub ink: Vec<PageInk>,
    /// Points to world, for a PDF.
    pub page_scale: f32,
}

pub struct PageInk {
    pub order: u32,
    pub ink: Ink,
    pub node: usize,
    pub spot: Option<Spot>,
    pub gap: Option<f32>,
    pub before: f32,
    pub shared: Option<Id>,
}

pub fn digest(v: &Any) -> Option<String> {
    match v {
        Any::Buffer(b) if b.len() == 45 && b.starts_with(b"MYELIN-MEDIA\x01") => {
            Some(b[13..].iter().map(|b| format!("{b:02x}")).collect())
        }
        _ => None,
    }
}

/// The digest, codec, MIME type, file name and duration of an `audio_source`.
pub fn recording(a: &[Any]) -> Option<(String, [String; 3], f64)> {
    let [
        media,
        Any::String(codec),
        Any::String(mime),
        Any::String(name),
        length,
    ] = a
    else {
        return None;
    };
    let length = num(length).filter(|d| *d >= 0.)?;
    let names = [codec, mime, name].map(|s| s.to_string());
    (!codec.is_empty() && !mime.is_empty()).then_some((digest(media)?, names, length))
}

fn pdf_pages<T: ReadTxn>(
    m: &MapRef,
    t: &T,
) -> Option<(Vec<(Id, Option<usize>, [f32; 2])>, f32)> {
    let Some(Any::Array(source)) = any(m, t, "pdfSource") else {
        return None;
    };
    let [media, Any::Buffer(b)] = &source[..] else {
        return None;
    };
    digest(media)?;
    let size = |b: &[u8], at| finite::<2>(b, at).filter(|s| s.iter().all(|v| *v > 0.));
    if b.len() % 24 != 0 {
        return None;
    }
    let mut originals = Vec::new();
    for (i, c) in b.chunks(24).enumerate() {
        let id = id_bytes(&c[..16]);
        if id == 0 || originals.iter().any(|p: &(Id, _, _)| p.0 == id) {
            return None;
        }
        originals.push((id, Some(i), size(c, 16)?));
    }
    let widest = originals.iter().map(|p| p.2[0]).fold(0., f32::max);
    let Some(first) = originals.first().copied() else {
        return Some((vec![], 0.));
    };
    let Some(order) = map(m, t, "pdfOrder") else {
        return Some((originals, widest));
    };
    let get = |k| map(&order, t, k).map(|m| entries(Some(m), t));
    let (Some(active), Some(removed), Some(blanks), Some(Out::YArray(markers))) = (
        get("active"),
        get("removed"),
        get("blanks"),
        order.get(t, "markers"),
    ) else {
        return Some((originals, widest));
    };
    let mut live: BTreeMap<Id, _> = originals.iter().map(|p| (p.0, *p)).collect();
    for k in blanks.keys() {
        if let (Some(id), Some(b)) = (
            id_of(k),
            bytes(&blanks, k).filter(|b| b.len() == 24 && id_bytes(&b[..16]) == first.0),
        ) && !live.contains_key(&id)
            && let Some(size) = size(&b, 16)
        {
            live.insert(id, (id, None, size));
        }
    }
    live.retain(|id, _| !yes(&removed, &id_text(*id)));
    let mut gaps: BTreeMap<Id, Vec<_>> = BTreeMap::new();
    for v in markers.iter(t) {
        let Out::Any(Any::Buffer(b)) = v else {
            continue;
        };
        let Some((id, won)) = (b.len() == 49).then(|| marker(&b[..33])).flatten() else {
            continue;
        };
        let before = id_bytes(&b[33..]);
        if (before == 0 || originals.iter().any(|p| p.0 == before))
            && token(bytes(&active, &id_text(id))) == Some(won)
            && let Some(page) = live.remove(&id)
        {
            gaps.entry(before).or_default().push(page);
        }
    }
    let mut out = Vec::new();
    for p in &originals {
        out.extend(gaps.remove(&p.0).into_iter().flatten());
        out.extend(live.remove(&p.0));
    }
    out.extend(gaps.remove(&0).into_iter().flatten());
    if out.is_empty() {
        out.push(first);
    }
    Some((out, widest))
}

fn block<T: ReadTxn>(id: Id, m: &MapRef, t: &T) -> Option<Block> {
    let f = entries(Some(m.clone()), t);
    let real = |k: &str| number(&f, k).map(|v| v as f32).filter(|v| v.is_finite());
    let rect = [real("x")?, real("y")?, real("w")?, real("h")?];
    let kind = text(&f, "kind")?;
    let positive = |k: &str| real(k).filter(|v| *v > 0.);
    let (mut body, mut nodes, mut pages, mut widest, mut captions) =
        (vec![], vec![], vec![], 0., vec![]);
    let ok = match &*kind {
        "text" => {
            if let Some(Out::YText(x)) = f.get("text") {
                body = runs(x, t);
            }
            matches!(f.get("text"), Some(Out::YText(_))) && positive("size").is_some()
        }
        "image" => {
            let whole = |k: &str| {
                number(&f, k).filter(|v| v.fract() == 0. && (1. ..=u32::MAX.into()).contains(v))
            };
            let crop = [
                real("cropX")?,
                real("cropY")?,
                real("cropW")?,
                real("cropH")?,
            ]
            .map(f64::from);
            let [w, h] = [whole("sourceWidth")?, whole("sourceHeight")?];
            digest(&plain(&f, "blob")?).is_some()
                && crop[0] >= 0.
                && crop[1] >= 0.
                && crop[2] > 0.
                && crop[3] > 0.
                && crop[0] + crop[2] <= w
                && crop[1] + crop[3] <= h
        }
        "flag" | "widget" => true,
        "latex" => text(&f, "src").is_some(),
        "page" => {
            let stores = matches!(m.get(t, "nodeOrder"), Some(Out::YArray(_)))
                && map(m, t, "nodes").is_some();
            if let Some(all) = map(m, t, "nodes") {
                nodes = records(m, t, "nodeOrder", "nodes")
                    .iter()
                    .filter_map(|(id, r)| node(*id, r, &map(&all, t, &id_text(*id))?, t))
                    .collect();
            }
            stores && positive("page_h").is_some()
        }
        "pdf" => {
            (pages, widest) = pdf_pages(m, t)?;
            true
        }
        "audio" => {
            let current = match plain(&f, "audio_source") {
                Some(Any::Array(a)) => recording(&a).map(|r| r.0),
                _ => None,
            };
            for (k, v) in entries(map(m, t, "audioCaptions"), t) {
                let (Some((source, id)), Out::YMap(r)) = (k.split_once('/'), v) else {
                    continue;
                };
                let r = entries(Some(r), t);
                let seconds = |k| number(&r, k).filter(|v| (*v as f32).is_finite());
                if let (Some(id), Some(from), Some(to), Some(Out::YText(x))) =
                    (id_of(id), seconds("start"), seconds("end"), r.get("text"))
                    && Some(source) == current.as_deref()
                    && from >= 0.
                    && to >= from
                {
                    captions.push((
                        id,
                        [from, to],
                        runs(x, t).into_iter().filter_map(|r| r.0.ok()).collect(),
                    ));
                }
            }
            captions.sort_by(|a, b| (a.1[0], a.0).partial_cmp(&(b.1[0], b.0)).unwrap());
            true
        }
        "code_output" => {
            let part = |k: &str| text(&f, k).filter(|s| !s.is_empty());
            match (part("saved"), part("page"), part("code")) {
                (Some(saved), ..) => serde_json::from_str::<serde_json::Value>(&saved).is_ok(),
                (None, Some(page), Some(code)) => id_of(&page).and(id_of(&code)).is_some(),
                (None, page, code) => page.or(code).is_none(),
            }
        }
        "shape" => {
            let n = match text(&f, "shape")?.as_str() {
                "rect" | "ellipse" => 0,
                "line" => 16,
                "triangle" => 24,
                "quad" => 32,
                _ => return None,
            };
            let points = match f.get("pts") {
                None => vec![],
                Some(_) => bytes(&f, "pts")?,
            };
            points.len() == n
                && points.chunks(4).all(|c| finite::<1>(c, 0).is_some())
                && positive("size").is_some()
        }
        _ => false,
    };
    let pair = |k: &str, or| {
        bytes(&f, k)
            .filter(|b| b.len() == 8)
            .and_then(|b| finite(&b, 0))
            .unwrap_or(or)
    };
    (ok && rect[2] >= 0. && rect[3] >= 0.).then(|| Block {
        id,
        locked: yes(&f, "locked"),
        translation: pair("transformTranslation", [0.; 2]),
        scale: pair("transformScale", [1.; 2]),
        rotation: real("transformRotation").unwrap_or(0.),
        page_scale: if widest > 0. { rect[2] / widest } else { 1. },
        fields: f
            .iter()
            .filter_map(|(k, v)| {
                if let Out::Any(v) = v {
                    Some((k.clone(), v.clone()))
                } else {
                    None
                }
            })
            .collect(),
        text: body,
        nodes,
        pages,
        page_text: entries(map(m, t, "pdfPageText"), t)
            .into_iter()
            .filter_map(|(k, v)| match v {
                Out::Any(v) => Some((k, v)),
                _ => None,
            })
            .collect(),
        captions,
        anchor: None,
        ink: vec![],
        rect,
        kind,
    })
}

/// The node index a boundary sits at; `None` when its node has not arrived.
fn boundary<T: ReadTxn>(
    t: &T,
    page: &MapRef,
    nodes: &[Node],
    node: Id,
    trailing: bool,
    position: &[u8],
) -> Option<usize> {
    if node == 0 {
        return Some(if trailing { 0 } else { nodes.len() });
    }
    if let Some(i) = nodes.iter().position(|n| n.id == node) {
        return Some(i + usize::from(trailing));
    }
    // A node that is stored but hidden still holds what hangs on it.
    let stored = map(page, t, "nodes")?.contains_key(t, &id_text(node));
    let at = StickyIndex::decode_v1(position).ok();
    let arrived = at.filter(|at| {
        at.id()
            .is_some_and(|item| t.state_vector().get(&item.client) > item.clock)
    });
    let Some(at) = arrived else {
        return stored.then_some(0);
    };
    let Some(Out::YArray(order)) = page.get(t, "nodeOrder") else {
        return None;
    };
    let Some(found) = at.get_offset_unredone(t) else {
        return Some(0);
    };
    let here: &yrs::branch::Branch = order.as_ref();
    if !std::ptr::eq(&*found.branch, here) {
        return Some(0);
    }
    let tokens: BTreeMap<Id, Option<Id>> = records(page, t, "nodeOrder", "nodes")
        .iter()
        .map(|(id, r)| (*id, token(bytes(r, "placement"))))
        .collect();
    let shown: BTreeSet<Id> = nodes.iter().map(|n| n.id).collect();
    let mut seen = BTreeSet::new();
    for v in order.iter(t).take(found.index as usize) {
        if let Out::Any(Any::Buffer(b)) = v
            && let Some((id, won)) = marker(&b)
            && tokens.get(&id) == Some(&Some(won))
            && shown.contains(&id)
        {
            seen.insert(id);
        }
    }
    Some(seen.len())
}

pub enum Item {
    Block(Box<Block>),
    Stroke(Ink),
    /// Ink attached to a page or PDF frame of this layer, shown with that frame.
    Attached(Id),
}

pub struct Layer {
    pub id: Id,
    pub visible: bool,
    pub locked: bool,
    /// Bottom to top.
    pub items: Vec<Item>,
}

pub struct Canvas {
    pub layers: Vec<Layer>,
    /// Ink on PDF pages in world coordinates: frame and ink.
    pub pdf_ink: Vec<(Id, Ink)>,
    /// Attached ink whose target is missing, at its fallback: layer and ink.
    pub fallback: Vec<(Id, Ink)>,
    pub style: BTreeMap<String, Any>,
    pub palette: BTreeMap<u8, [u8; 4]>,
}

pub fn read(snapshot: &[u8]) -> Option<Canvas> {
    let doc = open(snapshot)?;
    let t = doc.transact();
    let (layer_map, bucket_map) = (t.get_map("layers")?, t.get_map("buckets")?);
    let meta = map(&layer_map, &t, "_metadata");
    let branch = |k| entries(meta.as_ref().and_then(|m| map(m, &t, k)), &t);
    let colors = branch("colors");
    let palette = colors.keys().filter_map(|k| {
        let i: u8 = k.parse().ok().filter(|i| (9..128).contains(i))?;
        (i.to_string() == **k).then_some(())?;
        Some((i, bytes(&colors, k)?.try_into().ok()?))
    });
    let palette = palette.collect();

    let mut live: BTreeMap<Id, Entries> = BTreeMap::new();
    for (k, v) in layer_map.iter(&t) {
        if let (Some(id), Out::YMap(m)) = (id_of(k), v)
            && map(&bucket_map, &t, k).is_some()
        {
            live.insert(id, entries(Some(m), &t));
        }
    }
    let tokens = live
        .iter()
        .map(|(id, m)| (*id, token(bytes(m, "placement"))))
        .collect();
    let order = ordered(&t.get_array("layerOrder")?, &t, &tokens);
    let buckets: BTreeMap<Id, Bucket> = bucket_map
        .iter(&t)
        .filter_map(|(k, v)| match v {
            Out::YMap(m) => {
                let id = id_of(k)?;
                Some((id, Bucket::read(id, m, &t)))
            }
            _ => None,
        })
        .collect();
    let landing = |route: &[Id; 3]| {
        [route[2], route[1], route[0]]
            .into_iter()
            .find(|l| live.contains_key(l))
    };

    // Blocks where they show, with their raw maps for anchors.
    let routes = entries(t.get_map("destinations"), &t);
    let mut blocks: BTreeMap<Id, (Id, u32, Block, MapRef)> = BTreeMap::new();
    // BTreeMap order: the bucket with the smallest UUID holds a repeated UUID.
    for owner in buckets.keys() {
        let raw = map(&map(&bucket_map, &t, &id_text(*owner))?, &t, "blocks");
        for (k, v) in entries(raw, &t) {
            let (Some(id), Out::YMap(m)) = (id_of(&k), v) else {
                continue;
            };
            let Some(b) = block(id, &m, &t) else { continue };
            let route = match bytes(&routes, &k)
                .filter(|b| b.len() == 48)
                .and_then(|b| placement(&b))
            {
                Some(Placement::Route(route, ..)) if route[0] == *owner => route,
                _ => [*owner; 3],
            };
            let rank = match any(&m, &t, "order").as_ref().and_then(num) {
                Some(n) if n.fract() == 0. && (0. ..=u32::MAX.into()).contains(&n) => n as u32,
                _ => 0,
            };
            if let Some(layer) = landing(&route) {
                blocks.entry(id).or_insert((layer, rank, b, m));
            }
        }
    }

    let ids: Vec<Id> = blocks.keys().copied().collect();
    for id in ids {
        let m = blocks[&id].3.clone();
        let anchor = buf(&m, &t, "anchorTarget").and_then(|b| {
            anchor(&b, |frame, node, trailing, position, held| {
                let (_, _, page, m) = blocks.get(&frame).filter(|b| b.2.kind == "page")?;
                let at = boundary(&t, m, &page.nodes, node, trailing, position)?;
                let shown = page.nodes.iter().find(|n| n.id == node);
                Some((at, shown.zip(held).and_then(|(n, held)| spot(&t, n, &held))))
            })
        });
        let b = &mut blocks.get_mut(&id).unwrap().2;
        b.anchor = anchor.filter(|a| match a {
            Anchor::Text { .. } => b.kind != "page",
            Anchor::Pdf { .. } => b.kind != "page" && b.kind != "pdf",
        });
    }
    // Where anchored blocks show; the layout of the page's text, which is not stored, is left out.
    // A PDF may hang on a page, so what hangs on a PDF comes last.
    for on_pdf in [false, true] {
        let ids: Vec<Id> = blocks.keys().copied().collect();
        for id in ids {
            let b = &blocks[&id].2;
            let frame =
                |frame: &Id, kind: &str| Some(&blocks.get(frame)?.2).filter(|f| f.kind == kind);
            if let Some(rect) = anchored_rect(b, on_pdf, frame) {
                blocks.get_mut(&id).unwrap().2.rect = rect;
            }
        }
    }

    // Free ink per layer: (rank in source order, ink); attached ink goes to its frame.
    let mut free: BTreeMap<Id, Vec<((u8, u128), usize, Ink)>> = BTreeMap::new();
    let (mut pdf_ink, mut fallback) = (Vec::new(), Vec::new());
    let mut on_page: Vec<(Id, PageInk)> = Vec::new();
    // Resolved attached ink: frame, ink, the names a marker may use, owner, record index, piece.
    let mut attached: Vec<(Id, Id, Vec<Id>, Id, usize, usize)> = Vec::new();
    // Strokes and pieces that already belong to a smaller bucket.
    let mut held = BTreeSet::new();
    for (owner, bucket) in &buckets {
        let valid = |bytes: &Vec<u8>| {
            if marker(bytes).is_some() || bytes.len() <= 16 {
                return None;
            }
            let source = id_bytes(&bytes[..16]);
            record(&bytes[16..])
                .filter(|_| source != 0)
                .map(|body| (source, body))
        };
        // A cut may not take the UUID of a record or of another record's piece.
        let mut names: BTreeSet<Id> = bucket
            .sequence
            .iter()
            .filter_map(valid)
            .map(|v| v.0)
            .collect();
        let mut shown = BTreeSet::new();
        // The first valid record of a UUID is the stroke; later ones are not shown.
        let mut taken = BTreeSet::new();
        for (slot, bytes) in bucket.sequence.iter().enumerate() {
            if marker(bytes).is_some() || bytes.len() <= 16 {
                continue;
            }
            let source = id_bytes(&bytes[..16]);
            let Some(body) = record(&bytes[16..]).filter(|_| source != 0) else {
                continue;
            };
            if !taken.insert(source) {
                continue;
            }
            let pieces = bucket.pieces(source, body, &names);
            names.extend(pieces.iter().map(|p| p.id));
            for (n, p) in pieces.iter().enumerate() {
                if held.contains(&p.id) {
                    continue;
                }
                let at = |offset, scale| bucket.show(p, offset, scale);
                let mut hang = |frame| {
                    let ids = std::iter::once(p.id).chain(p.aliases.iter().copied());
                    attached.push((frame, p.id, ids.collect::<Vec<_>>(), *owner, slot, n));
                };
                let place = bucket.placed(p, source, &pieces);
                let (previous, is_page, world, scale) = match place {
                    None | Some(Placement::Route(..)) => {
                        let (route, offset, scale) = match place {
                            Some(Placement::Route(r, o, s)) => (r, o, s),
                            _ => ([*owner; 3], [0.; 2], 1.),
                        };
                        let Some(layer) = landing(&route) else {
                            continue;
                        };
                        shown.insert(p.id);
                        let rank = if layer != *owner {
                            ((2, p.id), 0)
                        } else {
                            ((0, slot as u128), n)
                        };
                        free.entry(layer).or_default().push((
                            rank.0,
                            rank.1,
                            at(offset, scale),
                        ));
                        continue;
                    }
                    Some(Placement::Page {
                        target,
                        previous,
                        previous_is_page,
                        at: d,
                        world,
                        gap,
                        order,
                        node,
                        trailing,
                        position,
                        scale,
                        shared,
                        spot: held,
                    }) => {
                        if let Some((_, _, b, m)) =
                            blocks.get(&target).filter(|b| b.2.kind == "page")
                            && let Some(index) =
                                boundary(&t, m, &b.nodes, node, trailing, &position)
                        {
                            let shown_in = b.nodes.iter().find(|n| n.id == node);
                            let spot =
                                shown_in.zip(held).and_then(|(n, held)| spot(&t, n, &held));
                            shown.insert(p.id);
                            let ink = at(d, scale);
                            // Undrawable ink reserves no space in the text.
                            if !ink.drawn {
                                continue;
                            }
                            let own =
                                ink.points.iter().fold([f32::MAX, f32::MIN], |[lo, hi], p| {
                                    [lo.min(p.at[1] - p.radius), hi.max(p.at[1] + p.radius)]
                                });
                            let height = shared.map_or_else(
                                || gap.map(|g| g + own[1] - own[0]),
                                |s| Some(s.1),
                            );
                            hang(target);
                            on_page.push((
                                target,
                                PageInk {
                                    order,
                                    ink,
                                    node: index,
                                    spot,
                                    gap: height,
                                    before: gap.unwrap_or(0.),
                                    shared: shared.map(|s| s.0),
                                },
                            ));
                            continue;
                        }
                        (previous, previous_is_page, world, scale)
                    }
                    Some(Placement::Pdf {
                        frame,
                        page,
                        previous,
                        previous_is_page,
                        at: d,
                        reference,
                        world,
                        scale,
                    }) => {
                        if let Some(b) = blocks.get(&frame).map(|b| &b.2)
                            && let Some(rect) = page_rect(b, page)
                        {
                            let s = b.page_scale;
                            shown.insert(p.id);
                            hang(frame);
                            pdf_ink.push((
                                frame,
                                at([rect[0] + s * d[0], rect[1] + s * d[1]], s / reference),
                            ));
                            continue;
                        }
                        (previous, previous_is_page, world, scale)
                    }
                };
                let previous = match blocks.get(&previous) {
                    Some(b) if is_page && ["page", "pdf"].contains(&&*b.2.kind) => Some(b.0),
                    _ if is_page => None,
                    _ => Some(previous),
                };
                if let Some(layer) = previous
                    .into_iter()
                    .chain([*owner])
                    .find(|l| live.contains_key(l))
                {
                    shown.insert(p.id);
                    fallback.push((layer, at(world, scale)));
                }
            }
        }
        // Only what shows counts, whether or not the bucket's own layer is left.
        held.append(&mut shown);
    }
    fallback.sort_by_key(|f| f.1.id);
    pdf_ink.sort_by_key(|f| f.1.id);

    on_page.sort_by_key(|(_, i)| (i.order, i.ink.id));
    for (page, ink) in on_page {
        blocks.get_mut(&page).unwrap().2.ink.push(ink);
    }

    let mut layers = Vec::new();
    for id in order {
        let bucket = &buckets[&id];
        let mut strokes = free.remove(&id).unwrap_or_default();
        strokes.sort_by_key(|s| (s.0, s.1));
        // The winning marker of each element: canonical first, then aliases in order.
        let mut won: BTreeMap<Id, usize> = BTreeMap::new();
        for (i, b) in bucket.sequence.iter().enumerate() {
            if let Some((id, tok)) = marker(b)
                && token(bytes(&bucket.maps["placements"], &id_text(id))) == Some(tok)
            {
                won.entry(id).or_insert(i);
            }
        }
        // An entry shared with a block here places the block.
        let mut ink_won = won.clone();
        ink_won.retain(|name, _| blocks.get(name).is_none_or(|b| b.0 != id));
        let spot = |ink: &Ink| {
            std::iter::once(&ink.id)
                .chain(&ink.aliases)
                .find_map(|id| ink_won.get(id))
                .copied()
        };
        // Background first; then sequence position, a marker or a geometry slot; the unplaced last.
        let mut items: Vec<((bool, usize, u8, u128, usize), Item)> = Vec::new();
        for (rank, n, ink) in strokes {
            let key = match (spot(&ink), rank) {
                (Some(i), _) => (true, i, 0, 0, 0),
                (None, (0, i)) => (true, i as usize, 0, 0, n),
                (None, (group, id)) => (true, usize::MAX, group, id, n),
            };
            items.push((key, Item::Stroke(ink)));
        }
        let framed = |frame: &Id| blocks.get(frame).is_some_and(|b| b.0 == id);
        let mut hung: Vec<(Id, (Id, usize, usize), Id)> = Vec::new();
        for (frame, ink, names, owner, slot, n) in &attached {
            if !framed(frame) {
                continue;
            }
            let marked = names.iter().find_map(|id| ink_won.get(id));
            let key = match marked {
                Some(&i) => (true, i, 0, 0, 0),
                None if *owner == id => (true, *slot, 0, 0, *n),
                None => {
                    hung.push((*frame, (*owner, *slot, *n), *ink));
                    continue;
                }
            };
            items.push((key, Item::Attached(*ink)));
        }
        hung.sort_by_key(|h| h.1);
        let here: Vec<Id> = blocks
            .iter()
            .filter(|b| b.1.0 == id)
            .map(|b| *b.0)
            .collect();
        for b in here {
            let (_, rank, b, _) = blocks.remove(&b).unwrap();
            let front = b.kind != "page" && b.kind != "pdf";
            let key = won
                .get(&b.id)
                .map_or((front, usize::MAX, 3, (rank as u128) << 64, 0), |i| {
                    (front, *i, 0, 0, 0)
                });
            items.push((key, Item::Block(Box::new(b))));
        }
        items.sort_by_key(|(k, i)| (*k, if let Item::Block(b) = i { b.id } else { 0 }));
        let m = &live[&id];
        layers.push(Layer {
            id,
            visible: plain(m, "visible") != Some(Any::Bool(false)),
            locked: yes(m, "locked"),
            items: items
                .into_iter()
                .flat_map(|(_, item)| {
                    let frame = match &item {
                        Item::Block(b) => Some(b.id),
                        _ => None,
                    };
                    let above = hung
                        .iter()
                        .filter(move |h| Some(h.0) == frame)
                        .map(|h| Item::Attached(h.2));
                    std::iter::once(item).chain(above.collect::<Vec<_>>())
                })
                .collect(),
        });
    }
    let style = branch("style").into_iter().filter_map(|(k, v)| {
        if let Out::Any(v) = v {
            Some((k, v))
        } else {
            None
        }
    });
    Some(Canvas {
        layers,
        pdf_ink,
        fallback,
        style: style.collect(),
        palette,
    })
}

fn anchored_rect<'a>(
    b: &Block,
    on_pdf: bool,
    of: impl Fn(&Id, &str) -> Option<&'a Block>,
) -> Option<[f32; 4]> {
    let finite = |r: &[f32; 4]| r.iter().all(|v| v.is_finite());
    match b.anchor.as_ref()? {
        Anchor::Text {
            frame, at, world, ..
        } if !on_pdf => {
            let shown =
                of(frame, "page").map(|f| carried(f, [f.rect[0] + at[0], f.rect[1] + at[1]]));
            let [x, y] = shown.unwrap_or(*world);
            Some([x, y, b.rect[2], b.rect[3]])
        }
        Anchor::Pdf {
            frame,
            page,
            at,
            reference,
            world,
        } if on_pdf => {
            let shown = of(frame, "pdf").and_then(|f| {
                let ([x, y, ..], s) = (page_rect(f, *page)?, f.page_scale);
                let [x, y] = carried(f, [x + at[0] * s, y + at[1] * s]);
                let [w, h] = [0, 1].map(|i| {
                    let shown = s * f.scale[i].abs();
                    if shown > 0. {
                        world[2 + i] * (shown / reference[i])
                    } else {
                        f32::NAN
                    }
                });
                Some([x, y, w, h])
            });
            Some(shown.filter(finite).unwrap_or(*world))
        }
        _ => None,
    }
}

/// A layout point of `b` where its transform shows it.
fn carried(b: &Block, p: [f32; 2]) -> [f32; 2] {
    let [x, y] = [0, 1].map(|i| (p[i] - b.rect[i]) * b.scale[i]);
    let (sin, cos) = b.rotation.sin_cos();
    [
        b.rect[0] + b.translation[0] + x * cos - y * sin,
        b.rect[1] + b.translation[1] + x * sin + y * cos,
    ]
}

/// A shown PDF page's world rect.
pub fn page_rect(b: &Block, page: Id) -> Option<[f32; 4]> {
    let row = matches!(b.fields.get("pdfLayout"), Some(Any::String(s)) if &**s == "horizontal");
    let (main, cross) = if row { (0, 1) } else { (1, 0) };
    let across = b.pages.iter().map(|p| p.2[cross]).fold(0., f32::max);
    let mut along = 0.;
    for p in &b.pages {
        if p.0 == page {
            let mut at = [0.; 2];
            (at[main], at[cross]) = (along, (across - p.2[cross]) / 2.);
            let s = b.page_scale;
            let rect = [
                b.rect[0] + at[0] * s,
                b.rect[1] + at[1] * s,
                p.2[0] * s,
                p.2[1] * s,
            ];
            // A collapsed or overflowing block shows no pages.
            return (s > 0. && s.is_finite() && rect.iter().all(|v| v.is_finite()))
                .then_some(rect);
        }
        along += p.2[main] + 40.;
    }
    None
}

fn anchor(
    b: &[u8],
    index: impl Fn(Id, Id, bool, &[u8], Option<Hold>) -> Option<(usize, Option<Spot>)>,
) -> Option<Anchor> {
    match (b.first_chunk::<2>()?, b.len()) {
        ([2, 1], 62 | 66) => {
            let world: [f32; 4] = finite(b, 46)?;
            let [across] = finite(b, 42)?;
            let reference = if b.len() == 62 {
                [across; 2]
            } else {
                let [down] = finite(b, 62)?;
                (down != across).then_some([across, down])?
            };
            (id_bytes(&b[2..18]) != 0
                && id_bytes(&b[18..34]) != 0
                && reference.iter().all(|r| *r > 0.)
                && world[2] >= 0.
                && world[3] >= 0.)
                .then_some(Anchor::Pdf {
                    frame: id_bytes(&b[2..18]),
                    page: id_bytes(&b[18..34]),
                    at: finite(b, 34)?,
                    reference,
                    world,
                })
        }
        ([1, 1], 57..) if b[2] < 16 && b[2] & 5 != 4 => {
            let len = usize::from(u16::from_le_bytes([b[55], b[56]]));
            let shared = b[2] & 4 != 0;
            let rest = b.get(57 + len + if shared { 20 } else { 0 }..)?;
            if b[2] & 8 == 0 && !rest.is_empty() {
                return None;
            }
            let (frame, node) = (id_bytes(&b[3..19]), id_bytes(&b[39..55]));
            position(&b[57..57 + len], node, b[2] & 2 != 0)?;
            let held = if b[2] & 8 != 0 {
                Some(hold(rest, node, b[2] & 2 != 0)?)
            } else {
                None
            };
            let place = index(frame, node, b[2] & 2 != 0, &b[57..57 + len], held);
            let [before] = finite::<1>(b, 35)?;
            let shared = if shared {
                let [height] = finite::<1>(b, 73 + len)?;
                Some((id_bytes(&b[57 + len..73 + len]), height))
                    .filter(|s| s.0 != 0 && height >= 0.)
                    .map(Some)?
            } else {
                None
            };
            (frame != 0 && before >= 0.).then_some(Anchor::Text {
                frame,
                node: place.map(|p| p.0),
                spot: place.and_then(|p| p.1),
                gap: (b[2] & 1 != 0).then(|| shared.map(|s| s.1)),
                before,
                shared: shared.map(|s| s.0),
                at: finite(b, 19)?,
                world: finite(b, 27)?,
            })
        }
        _ => None,
    }
}
