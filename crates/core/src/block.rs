use std::{collections::HashMap, sync::Arc};

use yrs::{Any, Map, MapRef, Out, ReadTxn};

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

#[derive(Clone, Debug, PartialEq)]
pub enum BlockKind {
    Text { text: String, size: f32, color: u32 },
    Latex { src: String, color: u32 },
    /// `pages` holds each page's [w, h] in PDF points.
    Pdf { blob: BlobId, pages: Vec<[f32; 2]> },
}

impl BlockKind {
    /// Draw (and hit) order within a layer: higher draws on top.
    pub fn depth(&self) -> u8 {
        match self {
            Self::Pdf { .. } => 0,
            Self::Latex { .. } => 1,
            Self::Text { .. } => 2,
        }
    }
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
        BlockKind::Pdf { blob, pages } => vec![
            ("kind", Any::from("pdf")),
            ("blob", Any::from(&**blob)),
            ("pages", Any::Buffer(Arc::from(bytemuck::cast_slice::<_, u8>(pages)))),
        ],
    }
}
