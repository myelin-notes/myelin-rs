use std::sync::Arc;

use yrs::{
    Any, Map, MapRef, Out, ReadTxn, StickyIndex,
    updates::{decoder::Decode, encoder::Encode},
};

use crate::{
    block::{BlockId, Id, number},
    stroke,
};

/// A boundary between a page's nodes that follows them through concurrent edits.
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor(pub(crate) StickyIndex);

impl Anchor {
    fn to_any(&self) -> Any {
        Any::Buffer(Arc::from(self.0.encode_v1()))
    }

    fn from_out(v: Option<Out>) -> Option<Self> {
        let Some(Out::Any(Any::Buffer(b))) = v else {
            return None;
        };
        StickyIndex::decode_v1(&b).ok().map(Self)
    }
}

/// Where an element hangs in a page's text flow; stored beside the element's own fields.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub pos: Anchor,
    /// Space above the element inside its reserved gap; stable while it is dragged.
    pub space_before: f32,
    /// Reserves `height + space_before` in the text flow at `pos`.
    pub makes_space: bool,
}

impl Placement {
    pub(crate) fn read(txn: &impl ReadTxn, m: &MapRef) -> Option<Self> {
        let space_before = number(m.get(txn, "space_before")).map_or(0.0, |v| v as f32);
        Some(Self {
            pos: Anchor::from_out(m.get(txn, "pos"))?,
            space_before: if space_before.is_finite() {
                space_before.max(0.0)
            } else {
                0.0
            },
            makes_space: matches!(m.get(txn, "makes_space"), Some(Out::Any(Any::Bool(true)))),
        })
    }

    pub(crate) fn fields(&self) -> [(&'static str, Any); 3] {
        [
            ("pos", self.pos.to_any()),
            ("space_before", Any::from(f64::from(self.space_before))),
            ("makes_space", Any::from(self.makes_space)),
        ]
    }
}

/// A block hanging in a page's flow: its stored `x`, `y` are the displacement `d` from the anchor's origin, and `Block::rect` is the resolved world rect.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockAnchor {
    pub frame: BlockId,
    pub place: Placement,
    pub d: [f32; 2],
}

/// A stroke stored in a page's `ink` map, in coordinates relative to its anchor's origin, which moves with its node.
#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    pub id: Id,
    pub place: Placement,
    pub points: Vec<[u32; 2]>,
    /// min x, min y, max x, max y including point radius, relative to the origin.
    pub bounds: [f32; 4],
}

impl Ink {
    pub(crate) fn read(txn: &impl ReadTxn, id: Id, m: &MapRef) -> Option<Self> {
        let Some(Out::Any(Any::Buffer(b))) = m.get(txn, "points") else {
            return None;
        };
        if b.len() < 16 || b.len() % 8 != 0 {
            return None;
        }
        let points: Vec<[u32; 2]> = bytemuck::pod_collect_to_vec(&b);
        let bounds = stroke::bounds(&points);
        Some(Self {
            id,
            place: Placement::read(txn, m)?,
            points,
            bounds,
        })
    }

    pub fn height(&self) -> f32 {
        self.bounds[3] - self.bounds[1]
    }
}

/// An element anchored to a page, its node index resolved; `gap` is the height it reserves in the flow.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub id: Id,
    pub node: usize,
    pub gap: Option<f32>,
}
