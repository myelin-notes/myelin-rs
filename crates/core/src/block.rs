use std::{collections::HashMap, sync::Arc};

use yrs::{Any, ArrayPrelim, GetString, In, Map, MapPrelim, MapRef, Out, ReadTxn};

use crate::{
    anchor::{BlockAnchor, BlockAnchorTarget, Ink, Placement},
    code::RunOutput,
    node::{self, Node},
    shape::Shape,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(uuid::Uuid);

impl Id {
    pub(crate) fn new() -> Self {
        Self(uuid::Uuid::new_v4())
    }

    pub const fn from_u128(value: u128) -> Self {
        assert!(value != 0);
        Self(uuid::Uuid::from_u128(value))
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }

    pub(crate) fn from_bytes(bytes: [u8; 16]) -> Option<Self> {
        let id = uuid::Uuid::from_bytes(bytes);
        (!id.is_nil()).then_some(Self(id))
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::str::FromStr for Id {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        let id = uuid::Uuid::try_parse(s).map_err(|_| ())?;
        // A noncanonical key cannot be looked up by the displayed ID.
        if id.is_nil() || id.hyphenated().encode_lower(&mut [0; 36]) != s {
            return Err(());
        }
        Ok(Self(id))
    }
}

pub type BlockId = Id;
pub type BlobId = Arc<str>;

const MEDIA_TAG: &[u8] = b"MYELIN-MEDIA\x01";

pub(crate) fn media_reference(id: &str) -> Option<Any> {
    if id.len() != 64 {
        return None;
    }
    let nibble = |byte| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    };
    let mut encoded = Vec::with_capacity(MEDIA_TAG.len() + 32);
    encoded.extend(MEDIA_TAG);
    for pair in id.as_bytes().chunks_exact(2) {
        encoded.push(nibble(pair[0])? * 16 + nibble(pair[1])?);
    }
    Some(Any::Buffer(encoded.into()))
}

pub(crate) fn media_digest(bytes: &[u8]) -> Option<String> {
    let bytes = bytes.strip_prefix(MEDIA_TAG)?;
    (bytes.len() == 32).then(|| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn blob_field(v: Option<Out>) -> Option<BlobId> {
    match v? {
        Out::Any(Any::Buffer(bytes)) => media_digest(&bytes).map(Into::into),
        Out::Any(Any::String(value)) if !value.is_empty() => Some(value),
        _ => None,
    }
}

fn write_blob(id: &str) -> Any {
    media_reference(id).unwrap_or_else(|| Any::from(id))
}

/// Sample rate of stored audio, whisper's input rate so transcription needs no resample.
pub const AUDIO_RATE: u32 = 16_000;

/// Source bytes and their recorded format. Duration is expressed in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioSource {
    pub blob: BlobId,
    pub codec: String,
    pub mime_type: String,
    pub file_name: String,
    pub duration: f64,
}

impl AudioSource {
    pub const RECORDING_CODEC: &'static str = "pcm-s16le-16khz-mono";

    pub(crate) fn read(value: Out) -> Option<Self> {
        let Out::Any(Any::Array(fields)) = value else {
            return None;
        };
        let [blob, codec, mime_type, file_name, duration] = fields.as_ref() else {
            return None;
        };
        let field = |value: &Any| Some(Out::Any(value.clone()));
        let value = Self {
            blob: blob_field(field(blob))?,
            codec: string(field(codec))?,
            mime_type: string(field(mime_type))?,
            file_name: string(field(file_name))?,
            duration: crate::doc::number(field(duration))?,
        };
        value.valid().then_some(value)
    }

    fn valid(&self) -> bool {
        media_reference(&self.blob).is_some()
            && !self.codec.is_empty()
            && !self.mime_type.is_empty()
            && self.duration.is_finite()
            && self.duration >= 0.0
    }

    pub(crate) fn wire(&self) -> Option<Any> {
        self.valid().then(|| {
            Any::from(vec![
                write_blob(&self.blob),
                Any::from(self.codec.as_str()),
                Any::from(self.mime_type.as_str()),
                Any::from(self.file_name.as_str()),
                Any::from(self.duration),
            ])
        })
    }
}

/// A transcribed span of an audio block, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub start: f32,
    pub end: f32,
    pub text: String,
}

impl Segment {
    fn read(v: &Any) -> Option<Self> {
        let Any::Map(m) = v else { return None };
        let n = |k| match m.get(k)? {
            Any::Number(n) => n.as_f64().map(|v| v as f32).filter(|v| v.is_finite()),
            _ => None,
        };
        let Any::String(text) = m.get("text")? else {
            return None;
        };
        Some(Self {
            start: n("start")?,
            end: n("end")?,
            text: text.to_string(),
        })
    }

    fn write(&self) -> Any {
        let map: HashMap<String, Any> = [
            ("start", Any::from(f64::from(self.start))),
            ("end", Any::from(f64::from(self.end))),
            ("text", Any::from(self.text.as_str())),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        Any::from(map)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Letter,
    A4,
}

impl Preset {
    /// Page size in CSS px.
    pub fn size(self) -> [f32; 2] {
        match self {
            Self::Letter => [816.0, 1056.0],
            Self::A4 => [794.0, 1123.0],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Vertical,
    Continuous,
}

#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash,
)]
pub enum LineSpacing {
    Compact,
    #[default]
    Normal,
    Relaxed,
    Double,
}

impl LineSpacing {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "compact" => Some(Self::Compact),
            "normal" => Some(Self::Normal),
            "relaxed" => Some(Self::Relaxed),
            "double" => Some(Self::Double),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Normal => "normal",
            Self::Relaxed => "relaxed",
            Self::Double => "double",
        }
    }
}

/// Page frame settings; `rect[2]` is the page width. The content is a nested yrs array of nodes, cached here.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub name: String,
    pub preset: Option<Preset>,
    pub page_h: f32,
    pub margin: f32,
    pub layout: Layout,
    pub page_numbers: bool,
    pub line_spacing: LineSpacing,
    pub nodes: Vec<Node>,
    /// Strokes anchored to this page, in insertion order.
    pub ink: Vec<Ink>,
}

impl Page {
    /// The sheets of a frame at `rect`, in world units.
    pub fn sheets(&self, rect: [f32; 4]) -> Vec<[f32; 4]> {
        if self.layout == Layout::Continuous {
            return vec![rect];
        }
        // ponytail: a peer's height must not size an unbounded list; raise if frames outgrow this.
        let n = (((rect[3] + Self::GAP) / (self.page_h + Self::GAP)).round() as u32)
            .clamp(1, 10_000);
        (0..n)
            .map(|i| {
                [
                    rect[0],
                    rect[1] + i as f32 * (self.page_h + Self::GAP),
                    rect[2],
                    self.page_h,
                ]
            })
            .collect()
    }

    /// The centre of `bounds` (x, y, w, h) where it overlaps the first sheet it touches; a zero-size `bounds` is a point test.
    pub fn overlap(&self, rect: [f32; 4], bounds: [f32; 4]) -> Option<[f32; 2]> {
        self.sheets(rect).iter().find_map(|s| {
            let (l, r) = (
                s[0].max(bounds[0]),
                (s[0] + s[2]).min(bounds[0] + bounds[2]),
            );
            let (t, b) = (
                s[1].max(bounds[1]),
                (s[1] + s[3]).min(bounds[1] + bounds[3]),
            );
            (l <= r && t <= b).then_some([(l + r) / 2.0, (t + b) / 2.0])
        })
    }

    pub const GAP: f32 = 40.0;
    pub const MAX_MARGIN: f32 = 192.0;

    pub fn custom() -> Self {
        Self {
            name: "Page Frame".into(),
            preset: None,
            page_h: 880.0,
            margin: 48.0,
            layout: Layout::Vertical,
            page_numbers: false,
            line_spacing: LineSpacing::Normal,
            nodes: Vec::new(),
            ink: Vec::new(),
        }
    }

    pub fn preset(p: Preset) -> Self {
        Self {
            preset: Some(p),
            page_h: p.size()[1],
            margin: 96.0,
            ..Self::custom()
        }
    }

    pub const PX_PER_INCH: f32 = 96.0;

    /// A trimmed name, or the default when empty.
    pub fn clean_name(name: &str) -> String {
        let n = name.trim();
        if n.is_empty() {
            Self::custom().name
        } else {
            n.to_owned()
        }
    }

    /// The margin a preset starts with in the setup panel: paper margin when coming from a custom size, else the current one.
    pub fn margin_for(&self, preset: Option<Preset>) -> f32 {
        if preset.is_some() && self.preset.is_none() {
            Self::preset(Preset::Letter).margin
        } else {
            self.margin
        }
    }

    /// The page after applying panel settings, and its new frame width when the paper size changes. A preset sets the paper size, a custom size keeps the current one; `None` when the margin (inches) is out of range.
    pub fn setup(
        &self,
        preset: Option<Preset>,
        margin_in: f32,
        page_numbers: bool,
    ) -> Option<(Self, Option<f32>)> {
        let margin = margin_in * Self::PX_PER_INCH;
        if !margin.is_finite() || !(0.0..=Self::MAX_MARGIN).contains(&margin) {
            return None;
        }
        let mut page = Self {
            preset,
            margin,
            page_numbers,
            ..self.clone()
        };
        let width = preset.map(|p| {
            page.page_h = p.size()[1];
            p.size()[0]
        });
        Some((page, width))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputEdit {
    Pin,
    Resize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputPlacement {
    Attached,
    Pinned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sizing {
    Automatic,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputProvenance {
    pub frame: Id,
    pub node: Id,
}

impl OutputProvenance {
    pub(crate) fn read(value: Out) -> Option<Self> {
        let Out::Any(Any::Buffer(bytes)) = value else {
            return None;
        };
        let pair: &[u8; 32] = bytes.as_ref().try_into().ok()?;
        Some(Self {
            frame: Id::from_bytes(pair[..16].try_into().ok()?)?,
            node: Id::from_bytes(pair[16..].try_into().ok()?)?,
        })
    }

    pub(crate) fn wire(self) -> Any {
        Any::Buffer(
            self.frame
                .as_bytes()
                .iter()
                .chain(self.node.as_bytes())
                .copied()
                .collect(),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OutputSource {
    Live {
        frame: BlockId,
        node: Id,
        placement: OutputPlacement,
    },
    Snapshot(RunOutput),
    /// Older documents can contain cards without a link or saved output.
    Empty {
        placement: OutputPlacement,
    },
}

impl OutputSource {
    pub fn placement(&self) -> OutputPlacement {
        match self {
            Self::Live { placement, .. } | Self::Empty { placement } => *placement,
            Self::Snapshot(_) => OutputPlacement::Pinned,
        }
    }

    pub fn node(&self) -> Option<Id> {
        match self {
            Self::Live { node, .. } => Some(*node),
            Self::Snapshot(_) | Self::Empty { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageBlock {
    pub blob: BlobId,
    pub source_size: [u32; 2],
    pub crop: [f32; 4],
    pub source_url: Option<String>,
}

impl ImageBlock {
    pub fn crop_uv(&self) -> Option<[f32; 4]> {
        let [width, height] = self.source_size.map(f64::from);
        let [x, y, w, h] = self.crop.map(f64::from);
        if !self.crop.into_iter().all(f32::is_finite)
            || x < 0.
            || y < 0.
            || w <= 0.
            || h <= 0.
            || x + w > width
            || y + h > height
        {
            return None;
        }
        Some([x / width, y / height, (x + w) / width, (y + h) / height].map(|v| v as f32))
    }

    pub(crate) fn valid(&self) -> bool {
        media_reference(&self.blob).is_some() && self.crop_uv().is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfOriginalPage {
    pub id: Id,
    pub source_index: u32,
    pub size: [f32; 2],
}

pub(crate) fn write_pdf_source(
    blob: &str,
    pages: &[[f32; 2]],
    existing: Option<&[PdfOriginalPage]>,
) -> Any {
    let mut records = Vec::with_capacity(pages.len() * 24);
    for (index, size) in pages.iter().enumerate() {
        let id = existing
            .and_then(|pages| pages.get(index))
            .map_or_else(Id::new, |page| page.id);
        records.extend(id.as_bytes());
        records.extend(size.iter().flat_map(|value| value.to_le_bytes()));
    }
    Any::from(vec![write_blob(blob), Any::Buffer(records.into())])
}

pub(crate) fn read_pdf_source(value: Out) -> Option<(BlobId, Vec<PdfOriginalPage>)> {
    let Out::Any(Any::Array(fields)) = value else {
        return None;
    };
    let [blob, Any::Buffer(bytes)] = fields.as_ref() else {
        return None;
    };
    let blob = blob_field(Some(Out::Any(blob.clone())))?;
    if bytes.len() % 24 != 0 || u32::try_from(bytes.len() / 24).is_err() {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    let pages = bytes
        .chunks_exact(24)
        .enumerate()
        .map(|(index, bytes)| {
            let id = Id::from_bytes(bytes[..16].try_into().ok()?)?;
            let size = [
                f32::from_le_bytes(bytes[16..20].try_into().ok()?),
                f32::from_le_bytes(bytes[20..24].try_into().ok()?),
            ];
            (seen.insert(id) && size.iter().all(|x| x.is_finite() && *x > 0.)).then_some(
                PdfOriginalPage {
                    id,
                    source_index: index as u32,
                    size,
                },
            )
        })
        .collect::<Option<_>>()?;
    Some((blob, pages))
}

/// Whether the reader will accept what this writes; anything else would vanish on reload.
pub(crate) fn authorable(kind: &BlockKind) -> bool {
    match kind {
        BlockKind::Image(image) => image.valid(),
        BlockKind::Text { size, .. } | BlockKind::Shape { size, .. } => {
            size.is_finite() && *size > 0.
        }
        BlockKind::Pdf { pages, .. } => {
            u32::try_from(pages.len()).is_ok()
                && pages
                    .iter()
                    .flatten()
                    .all(|size| size.is_finite() && *size > 0.)
        }
        _ => true,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockKind {
    Page(Page),
    Image(ImageBlock),
    Flag {
        type_id: String,
        label: String,
    },
    Text {
        text: String,
        size: f32,
        color: u32,
    },
    Latex {
        src: String,
        color: u32,
    },
    /// `pages` holds each page's [w, h] in PDF points.
    Pdf {
        blob: BlobId,
        pages: Vec<[f32; 2]>,
    },
    Shape {
        shape: Shape,
        color: u32,
        size: f32,
        dashed: bool,
        filled: bool,
    },
    // ponytail: the blob is raw little-endian i16 mono PCM at `AUDIO_RATE` (32 KB/s); move to Opus when long recordings matter.
    /// `blob` is `None` until the creator has recorded; `transcript` is in playback order.
    Audio {
        blob: Option<BlobId>,
        transcript: Vec<Segment>,
    },
    CodeOutput {
        source: OutputSource,
        sizing: Sizing,
    },
}

impl BlockKind {
    pub(crate) fn is_background(&self) -> bool {
        matches!(self, Self::Page(_) | Self::Pdf { .. })
    }
}

impl Block {
    /// The affine is relative to the authored or anchor-resolved layout origin.
    pub fn world_transform(&self) -> Option<crate::transform::Transform> {
        let [x, y] = self.transform.translation();
        crate::transform::Transform::new(
            [self.rect[0] + x, self.rect[1] + y],
            self.transform.scale(),
            self.transform.radians(),
        )
    }

    /// The layout-to-world map for this block laid out at `rect` with `transform`, either of which may
    /// be an uncommitted preview; `None` when identity. A flag is a point, so it only translates.
    pub fn affine_at(
        &self,
        rect: [f32; 4],
        transform: crate::transform::Transform,
    ) -> Option<crate::transform::Affine> {
        // Asked of every block on every hit test and frame.
        if transform == crate::transform::Transform::IDENTITY {
            return None;
        }
        let transform = if matches!(self.kind, BlockKind::Flag { .. }) {
            crate::transform::Transform::new(transform.translation(), [1.; 2], 0.)?
        } else {
            transform
        };
        transform.around([rect[0], rect[1]])
    }

    pub fn affine(&self) -> Option<crate::transform::Affine> {
        self.affine_at(self.rect, self.transform)
    }

    /// Derives the visual bounding rect without updating authored layout measurements; `None` when
    /// the stored values put it outside finite coordinates.
    pub fn visual_bounds(&self) -> Option<[f32; 4]> {
        let Some(affine) = self.affine() else {
            return Some(self.rect);
        };
        let bounds = affine.bounds(self.rect);
        bounds.iter().all(|v| v.is_finite()).then_some(bounds)
    }

    pub(crate) fn stack_key(&self) -> (bool, u32, BlockId) {
        (!self.kind.is_background(), self.order, self.id)
    }

    /// Whether `p` is on the block; shapes hit by outline (or fill), everything else by its rect.
    pub fn contains(&self, p: [f32; 2], tol: f32) -> bool {
        let Some(affine) = self.affine() else {
            return self.contains_layout(p, tol);
        };
        match affine.inverse() {
            Some(inverse) => {
                let [sx, sy] = affine.stretch();
                self.contains_layout(inverse.apply(p), tol / sx.min(sy))
            }
            // Collapsed: only its finite bounds are left to pick it up by.
            None => self.visual_bounds().is_some_and(|[x, y, w, h]| {
                p[0] >= x - tol && p[0] <= x + w + tol && p[1] >= y - tol && p[1] <= y + h + tol
            }),
        }
    }

    fn contains_layout(&self, p: [f32; 2], tol: f32) -> bool {
        match &self.kind {
            BlockKind::Shape {
                shape,
                size,
                filled,
                ..
            } => shape.hits(self.rect, *size, *filled, p, tol),
            _ => {
                let r = self.rect;
                p[0] >= r[0] && p[0] <= r[0] + r[2] && p[1] >= r[1] && p[1] <= r[1] + r[3]
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub id: BlockId,
    pub(crate) order: u32,
    /// x, y, w, h in world units; for an anchored block, resolved from its anchor.
    pub rect: [f32; 4],
    pub kind: BlockKind,
    pub anchor: Option<BlockAnchor>,
    pub transform: crate::transform::Transform,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Clone, Default)]
pub struct Blobs {
    map: Arc<HashMap<BlobId, Arc<[u8]>>>,
}

impl Blobs {
    pub fn insert(&mut self, bytes: Arc<[u8]>) -> BlobId {
        let id: BlobId = sha256_hex(&bytes).into();
        Arc::make_mut(&mut self.map).insert(id.clone(), bytes);
        id
    }

    pub fn get(&self, id: &str) -> Option<Arc<[u8]>> {
        self.map.get(id).cloned()
    }

    pub fn bytes(&self) -> usize {
        self.map.values().map(|b| b.len()).sum()
    }
}

pub(crate) fn insertion_order(txn: &impl ReadTxn, map: &MapRef) -> u32 {
    number(map.get(txn, "order"))
        .filter(|n| n.fract() == 0.0 && (0.0..=u32::MAX as f64).contains(n))
        .unwrap_or_default() as u32
}

pub(crate) fn number(v: Option<Out>) -> Option<f64> {
    match v {
        Some(Out::Any(Any::Number(n))) => n.as_f64(),
        _ => None,
    }
}

pub(crate) fn string(v: Option<Out>) -> Option<String> {
    match v {
        Some(Out::Any(Any::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

fn color(txn: &impl ReadTxn, m: &MapRef) -> u32 {
    number(m.get(txn, "color")).map_or(0, |c| c as u32)
}

/// Remote data is untrusted: anything malformed yields `None`.
pub(crate) fn parse(txn: &impl ReadTxn, id: BlockId, m: &MapRef) -> Option<Block> {
    let f = |k| {
        number(m.get(txn, k))
            .map(|v| v as f32)
            .filter(|v| v.is_finite())
    };
    let rect = [f("x")?, f("y")?, f("w")?, f("h")?];
    if rect[2] < 0.0 || rect[3] < 0.0 {
        return None;
    }
    let kind = match string(m.get(txn, "kind"))?.as_str() {
        "text" => BlockKind::Text {
            text: match m.get(txn, "text") {
                Some(Out::YText(value)) => value.get_string(txn),
                value => string(value)?,
            },
            size: f("size").filter(|s| *s > 0.0)?,
            color: color(txn, m),
        },
        "image" => {
            let dimension = |key| {
                let value = number(m.get(txn, key))?;
                (value.fract() == 0. && (1. ..=f64::from(u32::MAX)).contains(&value))
                    .then_some(value as u32)
            };
            let image = ImageBlock {
                blob: blob_field(m.get(txn, "blob"))?,
                source_size: [dimension("sourceWidth")?, dimension("sourceHeight")?],
                crop: [f("cropX")?, f("cropY")?, f("cropW")?, f("cropH")?],
                source_url: string(m.get(txn, "sourceUrl")),
            };
            if !image.valid() {
                return None;
            }
            BlockKind::Image(image)
        }
        "flag" => BlockKind::Flag {
            type_id: string(m.get(txn, "flagTypeId")).unwrap_or_default(),
            label: string(m.get(txn, "label")).unwrap_or_default(),
        },
        "latex" => BlockKind::Latex {
            src: string(m.get(txn, "src"))?,
            color: color(txn, m),
        },
        "page" => {
            let (order, records) = node_storage(txn, m)?;
            let page_h = f("page_h").filter(|h| *h > 0.0)?;
            let margin = f("margin")
                .filter(|m| (0.0..=Page::MAX_MARGIN).contains(m))
                .unwrap_or(48.0);
            let preset = match string(m.get(txn, "preset")).as_deref() {
                Some("letter") => Some(Preset::Letter),
                Some("a4") => Some(Preset::A4),
                _ => None,
            };
            let layout = if string(m.get(txn, "layout")).as_deref() == Some("continuous") {
                Layout::Continuous
            } else {
                Layout::Vertical
            };
            let name = string(m.get(txn, "name"))
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| Page::custom().name);
            let page_numbers =
                matches!(m.get(txn, "page_numbers"), Some(Out::Any(Any::Bool(true))));
            let nodes = node::read_nodes(txn, &order, &records);
            let mut ink: Vec<Ink> = match m.get(txn, "ink") {
                Some(Out::YMap(im)) => im
                    .iter(txn)
                    .filter_map(|(k, v)| {
                        if let Out::YMap(e) = v {
                            Ink::read(txn, k.parse().ok()?, &e)
                        } else {
                            None
                        }
                    })
                    .collect(),
                _ => Vec::new(),
            };
            ink.sort_by_key(|i| (i.order, i.id));
            BlockKind::Page(Page {
                name,
                preset,
                page_h,
                margin,
                layout,
                page_numbers,
                line_spacing: string(m.get(txn, "lineSpacing"))
                    .and_then(|value| LineSpacing::parse(&value))
                    .unwrap_or_default(),
                nodes,
                ink,
            })
        }
        "pdf" if m.get(txn, "pdfSource").is_some() => {
            let (blob, originals) = read_pdf_source(m.get(txn, "pdfSource")?)?;
            BlockKind::Pdf {
                blob,
                pages: originals.into_iter().map(|page| page.size).collect(),
            }
        }
        "pdf" => {
            let Some(Out::Any(Any::Buffer(b))) = m.get(txn, "pages") else {
                return None;
            };
            if b.len() % 8 != 0 {
                return None;
            }
            let pages: Vec<[f32; 2]> = bytemuck::pod_collect_to_vec(&b);
            if pages.iter().flatten().any(|v| !v.is_finite() || *v <= 0.0) {
                return None;
            }
            BlockKind::Pdf {
                blob: blob_field(m.get(txn, "blob"))?,
                pages,
            }
        }
        "audio" => {
            let blob = m
                .get(txn, "audio_source")
                .and_then(AudioSource::read)
                .map(|source| source.blob)
                .or_else(|| blob_field(m.get(txn, "blob")));
            let shared = blob.as_deref().map_or_else(Vec::new, |blob| {
                crate::doc::read_audio_transcript(txn, m, blob)
            });
            let transcript = if shared.is_empty() {
                match m.get(txn, "transcript") {
                    Some(Out::Any(Any::Array(a))) => {
                        a.iter().filter_map(Segment::read).collect()
                    }
                    _ => Vec::new(),
                }
            } else {
                shared.into_iter().map(|record| record.segment).collect()
            };
            BlockKind::Audio { blob, transcript }
        }
        "code_output" => {
            let field = |k| string(m.get(txn, k)).filter(|s| !s.is_empty());
            let placement = match m.get(txn, "detached") {
                Some(Out::Any(Any::Bool(true))) => OutputPlacement::Pinned,
                _ => OutputPlacement::Attached,
            };
            let saved = field("saved");
            let link = match (field("page"), field("code")) {
                (Some(frame), Some(node)) => frame.parse().ok().zip(node.parse().ok()),
                (None, None) => None,
                _ if saved.is_some() => None,
                _ => return None,
            };
            if saved.is_none()
                && link.is_none()
                && (field("page").is_some() || field("code").is_some())
            {
                return None;
            }
            let source = match (saved, link) {
                (Some(saved), _) => match serde_json::from_str(&saved) {
                    Ok(output) => OutputSource::Snapshot(output),
                    Err(_) => {
                        serde_json::from_str::<serde_json::Value>(&saved).ok()?;
                        OutputSource::Empty {
                            placement: OutputPlacement::Pinned,
                        }
                    }
                },
                (None, Some((frame, node))) => OutputSource::Live {
                    frame,
                    node,
                    placement,
                },
                (None, None) => OutputSource::Empty { placement },
            };
            let sizing = match m.get(txn, "auto_size") {
                Some(Out::Any(Any::Bool(false))) => Sizing::Manual,
                _ => Sizing::Automatic,
            };
            BlockKind::CodeOutput { source, sizing }
        }
        "shape" => {
            let pts: Vec<f32> = match m.get(txn, "pts") {
                Some(Out::Any(Any::Buffer(b))) if b.len() % 4 == 0 => {
                    bytemuck::pod_collect_to_vec(&b)
                }
                None => Vec::new(),
                _ => return None,
            };
            BlockKind::Shape {
                shape: Shape::from_parts(&string(m.get(txn, "shape"))?, &pts)?,
                color: color(txn, m),
                size: f("size").filter(|s| *s > 0.0)?,
                dashed: matches!(m.get(txn, "dashed"), Some(Out::Any(Any::Bool(true)))),
                filled: matches!(m.get(txn, "filled"), Some(Out::Any(Any::Bool(true)))),
            }
        }
        _ => return None,
    };
    let anchor = if let Some(Out::Any(Any::Buffer(bytes))) = m.get(txn, "anchorTarget") {
        BlockAnchor::decode(&bytes).filter(|a| match a.target {
            BlockAnchorTarget::Text(_) => !matches!(kind, BlockKind::Page(_)),
            BlockAnchorTarget::Pdf(_) => {
                !matches!(kind, BlockKind::Page(_) | BlockKind::Pdf { .. })
            }
        })
    } else {
        match (
            string(m.get(txn, "frame")).and_then(|f| f.parse().ok()),
            Placement::read(txn, m),
        ) {
            (Some(frame), Some(place)) if !matches!(kind, BlockKind::Page(_)) => {
                Some(BlockAnchor {
                    frame,
                    target: BlockAnchorTarget::Text(place),
                    d: [rect[0], rect[1]],
                    fallback: match (f("fallbackX"), f("fallbackY")) {
                        (Some(x), Some(y)) => [x, y],
                        _ => [rect[0], rect[1]],
                    },
                })
            }
            _ => None,
        }
    };
    Some(Block {
        id,
        order: insertion_order(txn, m),
        rect,
        kind,
        anchor,
        transform: crate::transform::read(txn, m),
    })
}

pub(crate) fn valid_rect(rect: [f32; 4]) -> bool {
    rect.iter().all(|v| v.is_finite()) && rect[2] >= 0. && rect[3] >= 0.
}

pub(crate) fn rect_fields(r: [f32; 4]) -> [(&'static str, Any); 4] {
    [("x", r[0]), ("y", r[1]), ("w", r[2]), ("h", r[3])]
        .map(|(k, v)| (k, Any::from(f64::from(v))))
}

/// A page's nodes array is created separately by `Document::add_block`.
pub(crate) fn kind_fields(k: &BlockKind) -> Vec<(&'static str, Any)> {
    let n = |v: f64| Any::from(v);
    match k {
        BlockKind::Text { text, size, color } => vec![
            ("kind", Any::from("text")),
            ("text", Any::from(text.as_str())),
            ("size", n(f64::from(*size))),
            ("color", n(f64::from(*color))),
        ],
        BlockKind::Image(image) => vec![
            ("kind", Any::from("image")),
            ("blob", write_blob(&image.blob)),
            ("sourceWidth", Any::from(image.source_size[0])),
            ("sourceHeight", Any::from(image.source_size[1])),
            ("cropX", Any::from(image.crop[0])),
            ("cropY", Any::from(image.crop[1])),
            ("cropW", Any::from(image.crop[2])),
            ("cropH", Any::from(image.crop[3])),
            (
                "sourceUrl",
                image.source_url.as_deref().map_or(Any::Null, Any::from),
            ),
        ],
        BlockKind::Flag { type_id, label } => vec![
            ("kind", Any::from("flag")),
            ("flagTypeId", Any::from(type_id.as_str())),
            ("label", Any::from(label.as_str())),
        ],
        BlockKind::Latex { src, color } => {
            vec![
                ("kind", Any::from("latex")),
                ("src", Any::from(src.as_str())),
                ("color", n(f64::from(*color))),
            ]
        }
        BlockKind::Page(p) => vec![
            ("kind", Any::from("page")),
            ("name", Any::from(p.name.as_str())),
            (
                "preset",
                Any::from(match p.preset {
                    Some(Preset::Letter) => "letter",
                    Some(Preset::A4) => "a4",
                    None => "",
                }),
            ),
            ("page_h", n(f64::from(p.page_h))),
            ("margin", n(f64::from(p.margin))),
            (
                "layout",
                Any::from(if p.layout == Layout::Continuous {
                    "continuous"
                } else {
                    "vertical"
                }),
            ),
            ("page_numbers", Any::from(p.page_numbers)),
            ("lineSpacing", Any::from(p.line_spacing.as_str())),
        ],
        BlockKind::Pdf { .. } => vec![("kind", Any::from("pdf"))],
        BlockKind::Audio { blob, transcript } => vec![
            ("kind", Any::from("audio")),
            ("blob", blob.as_deref().map_or(Any::Null, write_blob)),
            (
                "transcript",
                Any::from(transcript.iter().map(Segment::write).collect::<Vec<_>>()),
            ),
        ],
        BlockKind::CodeOutput { source, sizing } => {
            let (page, code, saved) = match source {
                OutputSource::Live { frame, node, .. } => {
                    (frame.to_string(), node.to_string(), String::new())
                }
                OutputSource::Empty { .. } => (String::new(), String::new(), String::new()),
                OutputSource::Snapshot(output) => (
                    String::new(),
                    String::new(),
                    serde_json::to_string(output).expect("run output serializes"),
                ),
            };
            let mut fields = vec![
                ("kind", Any::from("code_output")),
                ("page", Any::from(page.as_str())),
                ("code", Any::from(code.as_str())),
                (
                    "detached",
                    Any::from(source.placement() == OutputPlacement::Pinned),
                ),
                ("saved", Any::from(saved.as_str())),
                ("auto_size", Any::from(*sizing == Sizing::Automatic)),
            ];
            if let OutputSource::Live { frame, node, .. } = source {
                fields.push((
                    "provenance",
                    OutputProvenance {
                        frame: *frame,
                        node: *node,
                    }
                    .wire(),
                ));
            }
            fields
        }
        BlockKind::Shape {
            shape,
            color,
            size,
            dashed,
            filled,
        } => vec![
            ("kind", Any::from("shape")),
            ("shape", Any::from(shape.name())),
            (
                "pts",
                Any::Buffer(Arc::from(bytemuck::cast_slice::<_, u8>(
                    &shape.unit_points(),
                ))),
            ),
            ("color", n(f64::from(*color))),
            ("size", n(f64::from(*size))),
            ("dashed", Any::from(*dashed)),
            ("filled", Any::from(*filled)),
        ],
    }
}

pub(crate) const NODES: &str = "nodes";
pub(crate) const NODE_ORDER: &str = "nodeOrder";

/// A page block's node order array and record map.
pub(crate) fn node_storage(
    txn: &impl ReadTxn,
    page: &MapRef,
) -> Option<(yrs::ArrayRef, MapRef)> {
    match (page.get(txn, NODE_ORDER), page.get(txn, NODES)) {
        (Some(Out::YArray(order)), Some(Out::YMap(records))) => Some((order, records)),
        _ => None,
    }
}

/// Created with the page so that concurrent first nodes share them.
pub(crate) fn page_nodes_prelim(k: &BlockKind) -> Vec<(&'static str, In)> {
    if !matches!(k, BlockKind::Page(_)) {
        return Vec::new();
    }
    vec![
        (NODES, In::from(MapPrelim::default())),
        (NODE_ORDER, In::from(ArrayPrelim::default())),
    ]
}
