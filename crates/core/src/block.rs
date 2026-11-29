use std::{collections::HashMap, sync::Arc};

use yrs::{Any, GetString, In, Map, MapRef, Out, ReadTxn, TextPrelim};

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
        let id = Self { client: u64::from_str_radix(client, 16).map_err(|_| ())?, counter: counter.parse().map_err(|_| ())? };
        // Non-canonical keys (e.g. "01-5") would not round-trip to their yrs key.
        (id.to_string() == s).then_some(id).ok_or(())
    }
}

pub type BlockId = Id;
pub type BlobId = Arc<str>;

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

/// Page frame settings; `rect[2]` is the page width. The markdown source is a nested yrs text, cached here.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub name: String,
    pub preset: Option<Preset>,
    pub page_h: f32,
    pub margin: f32,
    pub layout: Layout,
    pub page_numbers: bool,
    pub text: String,
}

impl Page {
    pub const GAP: f32 = 40.0;
    pub const MAX_MARGIN: f32 = 192.0;

    pub fn custom() -> Self {
        Self { name: "Page Frame".into(), preset: None, page_h: 880.0, margin: 48.0, layout: Layout::Vertical, page_numbers: false, text: String::new() }
    }

    pub fn preset(p: Preset) -> Self {
        Self { preset: Some(p), page_h: p.size()[1], margin: 96.0, ..Self::custom() }
    }

    /// Frame height for `pages` stacked pages; a continuous frame's `pages` is its content height.
    pub fn frame_height(&self, pages: u32, content_h: f32) -> f32 {
        match self.layout {
            Layout::Continuous => self.page_h.max(content_h + self.margin * 2.0),
            Layout::Vertical => pages.max(1) as f32 * self.page_h + (pages.max(1) - 1) as f32 * Self::GAP,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockKind {
    Page(Page),
    Text { text: String, size: f32, color: u32 },
    Latex { src: String, color: u32 },
    /// `pages` holds each page's [w, h] in PDF points.
    Pdf { blob: BlobId, pages: Vec<[f32; 2]> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub id: BlockId,
    /// x, y, w, h in world units.
    pub rect: [f32; 4],
    pub kind: BlockKind,
}

// shortcut: in memory only; persistence lands with save/load.
pub struct Blobs {
    prefix: u64,
    counter: u32,
    map: HashMap<BlobId, Arc<[u8]>>,
}

impl Blobs {
    pub fn new(prefix: u64) -> Self {
        Self { prefix, counter: 0, map: HashMap::new() }
    }

    pub fn insert(&mut self, bytes: Arc<[u8]>) -> BlobId {
        let id: BlobId = format!("{:x}-{}", self.prefix, self.counter).into();
        self.counter += 1;
        self.map.insert(id.clone(), bytes);
        id
    }

    pub fn get(&self, id: &str) -> Option<Arc<[u8]>> {
        self.map.get(id).cloned()
    }

    pub fn bytes(&self) -> usize {
        self.map.values().map(|b| b.len()).sum()
    }
}

fn number(v: Option<Out>) -> Option<f64> {
    match v {
        Some(Out::Any(Any::Number(n))) => n.as_f64(),
        _ => None,
    }
}

fn string(v: Option<Out>) -> Option<String> {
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
    let f = |k| number(m.get(txn, k)).map(|v| v as f32).filter(|v| v.is_finite());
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
        "latex" => BlockKind::Latex { src: string(m.get(txn, "src"))?, color: color(txn, m) },
        "page" => {
            let Some(Out::YText(t)) = m.get(txn, "text") else { return None };
            let page_h = f("page_h").filter(|h| *h > 0.0)?;
            let margin = f("margin").filter(|m| (0.0..=Page::MAX_MARGIN).contains(m)).unwrap_or(48.0);
            let preset = match string(m.get(txn, "preset")).as_deref() {
                Some("letter") => Some(Preset::Letter),
                Some("a4") => Some(Preset::A4),
                _ => None,
            };
            let layout = if string(m.get(txn, "layout")).as_deref() == Some("continuous") { Layout::Continuous } else { Layout::Vertical };
            let name = string(m.get(txn, "name")).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| Page::custom().name);
            let page_numbers = matches!(m.get(txn, "page_numbers"), Some(Out::Any(Any::Bool(true))));
            BlockKind::Page(Page { name, preset, page_h, margin, layout, page_numbers, text: t.get_string(txn) })
        }
        "pdf" => {
            let Some(Out::Any(Any::Buffer(b))) = m.get(txn, "pages") else { return None };
            if b.len() % 8 != 0 {
                return None;
            }
            let pages: Vec<[f32; 2]> = bytemuck::pod_collect_to_vec(&b);
            if pages.iter().flatten().any(|v| !v.is_finite() || *v <= 0.0) {
                return None;
            }
            BlockKind::Pdf { blob: string(m.get(txn, "blob"))?.into(), pages }
        }
        _ => return None,
    };
    Some(Block { id, rect, kind })
}

pub(crate) fn rect_fields(r: [f32; 4]) -> [(&'static str, Any); 4] {
    [("x", r[0]), ("y", r[1]), ("w", r[2]), ("h", r[3])].map(|(k, v)| (k, Any::from(f64::from(v))))
}

/// The nested text is created separately by `Document::add_block`.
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
            vec![("kind", Any::from("latex")), ("src", Any::from(src.as_str())), ("color", n(f64::from(*color)))]
        }
        BlockKind::Page(p) => vec![
            ("kind", Any::from("page")),
            ("name", Any::from(p.name.as_str())),
            ("preset", Any::from(match p.preset {
                Some(Preset::Letter) => "letter",
                Some(Preset::A4) => "a4",
                None => "",
            })),
            ("page_h", n(f64::from(p.page_h))),
            ("margin", n(f64::from(p.margin))),
            ("layout", Any::from(if p.layout == Layout::Continuous { "continuous" } else { "vertical" })),
            ("page_numbers", Any::from(p.page_numbers)),
        ],
        BlockKind::Pdf { blob, pages } => vec![
            ("kind", Any::from("pdf")),
            ("blob", Any::from(&**blob)),
            ("pages", Any::Buffer(Arc::from(bytemuck::cast_slice::<_, u8>(pages)))),
        ],
    }
}

pub(crate) fn page_text_prelim(k: &BlockKind) -> Option<(&'static str, In)> {
    match k {
        BlockKind::Page(p) => Some(("text", In::from(TextPrelim::new(p.text.as_str())))),
        _ => None,
    }
}
