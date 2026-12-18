use std::{collections::HashMap, sync::Arc};

use yrs::{Any, ArrayPrelim, In, Map, MapRef, Out, ReadTxn};

use crate::{
    anchor::{BlockAnchor, Ink, Placement},
    code::RunOutput,
    node::{self, Node},
    shape::Shape,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id {
    pub counter: u32,
    pub client: u64,
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:x}-{}", self.client, self.counter)
    }
}

impl std::str::FromStr for Id {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        let (client, counter) = s.split_once('-').ok_or(())?;
        let id = Self {
            client: u64::from_str_radix(client, 16).map_err(|_| ())?,
            counter: counter.parse().map_err(|_| ())?,
        };
        // Non-canonical keys (e.g. "01-5") would not round-trip to their yrs key.
        (id.to_string() == s).then_some(id).ok_or(())
    }
}

pub type BlockId = Id;
pub type BlobId = Arc<str>;

/// Sample rate of stored audio, whisper's input rate so transcription needs no resample.
pub const AUDIO_RATE: u32 = 16_000;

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

/// Page frame settings; `rect[2]` is the page width. The content is a nested yrs array of nodes, cached here.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub name: String,
    pub preset: Option<Preset>,
    pub page_h: f32,
    pub margin: f32,
    pub layout: Layout,
    pub page_numbers: bool,
    pub nodes: Vec<Node>,
    /// Strokes anchored to this page, by id.
    pub ink: Vec<Ink>,
}

impl Page {
    /// The sheets of a frame at `rect`, in world units.
    pub fn sheets(&self, rect: [f32; 4]) -> Vec<[f32; 4]> {
        if self.layout == Layout::Continuous {
            return vec![rect];
        }
        let n = (((rect[3] + Self::GAP) / (self.page_h + Self::GAP)).round() as u32).max(1);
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
pub enum BlockKind {
    Page(Page),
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

impl Block {
    /// Whether `p` is on the block; shapes hit by outline (or fill), everything else by its rect.
    pub fn contains(&self, p: [f32; 2], tol: f32) -> bool {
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
    /// x, y, w, h in world units; for an anchored block, resolved from its anchor.
    pub rect: [f32; 4],
    pub kind: BlockKind,
    pub anchor: Option<BlockAnchor>,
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
pub(crate) fn parse(
    txn: &impl ReadTxn,
    id: BlockId,
    m: &MapRef,
    skips: &mut HashMap<BlockId, Vec<u32>>,
) -> Option<Block> {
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
            text: string(m.get(txn, "text"))?,
            size: f("size").filter(|s| *s > 0.0)?,
            color: color(txn, m),
        },
        "latex" => BlockKind::Latex {
            src: string(m.get(txn, "src"))?,
            color: color(txn, m),
        },
        "page" => {
            let Some(Out::YArray(arr)) = m.get(txn, "nodes") else {
                return None;
            };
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
            let (nodes, skipped) = node::read_nodes(txn, &arr);
            if skipped.is_empty() {
                skips.remove(&id);
            } else {
                skips.insert(id, skipped);
            }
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
            ink.sort_by_key(|i| i.id);
            BlockKind::Page(Page {
                name,
                preset,
                page_h,
                margin,
                layout,
                page_numbers,
                nodes,
                ink,
            })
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
                blob: string(m.get(txn, "blob"))?.into(),
                pages,
            }
        }
        "audio" => BlockKind::Audio {
            blob: string(m.get(txn, "blob"))
                .filter(|b| !b.is_empty())
                .map(Into::into),
            transcript: match m.get(txn, "transcript") {
                Some(Out::Any(Any::Array(a))) => a.iter().filter_map(Segment::read).collect(),
                _ => Vec::new(),
            },
        },
        "code_output" => {
            let field = |k| string(m.get(txn, k)).filter(|s| !s.is_empty());
            let placement = match m.get(txn, "detached") {
                Some(Out::Any(Any::Bool(true))) => OutputPlacement::Pinned,
                _ => OutputPlacement::Attached,
            };
            let link = match (field("page"), field("code")) {
                (Some(frame), Some(node)) => Some((frame.parse().ok()?, node.parse().ok()?)),
                (None, None) => None,
                _ => return None,
            };
            // Legacy cards displayed saved output in preference to a surviving link.
            let source = match (field("saved"), link) {
                (Some(saved), _) => OutputSource::Snapshot(serde_json::from_str(&saved).ok()?),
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
    let anchor = match (
        string(m.get(txn, "frame")).and_then(|f| f.parse().ok()),
        Placement::read(txn, m),
    ) {
        (Some(frame), Some(place)) if !matches!(kind, BlockKind::Page(_)) => {
            Some(BlockAnchor {
                frame,
                place,
                d: [rect[0], rect[1]],
            })
        }
        _ => None,
    };
    Some(Block {
        id,
        rect,
        kind,
        anchor,
    })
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
        ],
        BlockKind::Pdf { blob, pages } => vec![
            ("kind", Any::from("pdf")),
            ("blob", Any::from(&**blob)),
            (
                "pages",
                Any::Buffer(Arc::from(bytemuck::cast_slice::<_, u8>(pages))),
            ),
        ],
        BlockKind::Audio { blob, transcript } => vec![
            ("kind", Any::from("audio")),
            ("blob", Any::from(blob.as_deref().unwrap_or(""))),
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
            vec![
                ("kind", Any::from("code_output")),
                ("page", Any::from(page.as_str())),
                ("code", Any::from(code.as_str())),
                (
                    "detached",
                    Any::from(source.placement() == OutputPlacement::Pinned),
                ),
                ("saved", Any::from(saved.as_str())),
                ("auto_size", Any::from(*sizing == Sizing::Automatic)),
            ]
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

pub(crate) fn page_nodes_prelim(k: &BlockKind) -> Option<(&'static str, In)> {
    matches!(k, BlockKind::Page(_)).then(|| ("nodes", In::from(ArrayPrelim::default())))
}
