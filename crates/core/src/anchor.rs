mod pdf_ink;
pub use pdf_ink::PdfInkPlacement;

use yrs::{
    Any, Assoc, Map, MapRef, Out, ReadTxn, StickyIndex,
    updates::{decoder::Decode, encoder::Encode},
};

use crate::{
    block::{BlockId, Id, number},
    stroke,
};

/// A boundary between a page's nodes, tied to one of them by id.
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    /// `None` is the end of the page, or its start when `trailing`.
    pub(crate) node: Option<Id>,
    /// The node's marker in the order array, read only once the node is gone.
    pub(crate) sticky: Option<StickyIndex>,
    /// The boundary follows the node instead of preceding it.
    pub(crate) trailing: bool,
}

impl Anchor {
    fn node_bytes(&self) -> [u8; 16] {
        self.node.map_or([0; 16], |id| *id.as_bytes())
    }

    fn sticky_bytes(&self) -> Vec<u8> {
        self.sticky
            .as_ref()
            .map_or_else(Vec::new, Encode::encode_v1)
    }

    fn assoc(trailing: bool) -> Assoc {
        if trailing {
            Assoc::Before
        } else {
            Assoc::After
        }
    }

    fn read(node: &[u8], sticky: &[u8], trailing: bool) -> Option<Self> {
        let node = Id::from_bytes(node.try_into().ok()?);
        let sticky = if sticky.is_empty() {
            None
        } else {
            let pos = StickyIndex::decode_v1(sticky).ok()?;
            // yrs accepts noncanonical association values and can leave unread bytes.
            if node.is_none()
                || pos.id().is_none()
                || pos.assoc != Self::assoc(trailing)
                || pos.encode_v1() != sticky
            {
                return None;
            }
            Some(pos)
        };
        Some(Self {
            node,
            sticky,
            trailing,
        })
    }

    fn to_any(&self) -> Any {
        let mut bytes = vec![u8::from(self.trailing)];
        bytes.extend(self.node_bytes());
        bytes.extend(self.sticky_bytes());
        Any::Buffer(bytes.into())
    }

    fn from_out(v: Option<Out>) -> Option<Self> {
        let Some(Out::Any(Any::Buffer(b))) = v else {
            return None;
        };
        let (head, sticky) = b.split_first_chunk::<17>()?;
        (head[0] <= 1)
            .then(|| Self::read(&head[1..], sticky, head[0] == 1))
            .flatten()
    }
}

/// One flow reservation shared by the fragments of erased ink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SharedGap {
    pub id: Id,
    pub height: f32,
}

impl SharedGap {
    const LEN: usize = 20;

    fn valid(&self) -> bool {
        self.height.is_finite() && self.height >= 0.
    }

    fn bytes(&self) -> [u8; Self::LEN] {
        let mut bytes = [0; Self::LEN];
        bytes[..16].copy_from_slice(self.id.as_bytes());
        bytes[16..].copy_from_slice(&self.height.to_le_bytes());
        bytes
    }

    /// Splits the reservation off a payload's tail when its flag bit says it is there.
    fn split(bytes: &[u8], flagged: bool) -> Option<(&[u8], Option<Self>)> {
        if !flagged {
            return Some((bytes, None));
        }
        let (rest, tail) = bytes.split_last_chunk::<{ Self::LEN }>()?;
        let shared = Self {
            id: Id::from_bytes(tail[..16].try_into().ok()?)?,
            height: f32::from_le_bytes(tail[16..].try_into().ok()?),
        };
        shared.valid().then_some((rest, Some(shared)))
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
    /// Replaces that height; only with `makes_space`. Boxed, as almost no ink has one.
    pub shared: Option<Box<SharedGap>>,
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
            shared: None,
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
    pub target: BlockAnchorTarget,
    pub d: [f32; 2],
    pub fallback: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockAnchorTarget {
    Text(Placement),
    Pdf(PdfAnchor),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PdfAnchor {
    pub page: Id,
    pub point: [f32; 2],
    pub reference_scale: f32,
    pub world: [f32; 4],
}

impl PdfAnchor {
    pub(crate) fn encode(self, frame: Id) -> Option<Any> {
        let floats = [
            self.point[0],
            self.point[1],
            self.reference_scale,
            self.world[0],
            self.world[1],
            self.world[2],
            self.world[3],
        ];
        if !floats.iter().all(|v| v.is_finite())
            || self.reference_scale <= 0.
            || self.world[2] < 0.
            || self.world[3] < 0.
        {
            return None;
        }
        let mut buf = vec![2, 1];
        buf.extend_from_slice(frame.as_bytes());
        buf.extend_from_slice(self.page.as_bytes());
        buf.extend(floats.into_iter().flat_map(f32::to_le_bytes));
        Some(Any::Buffer(buf.into()))
    }

    pub(crate) fn decode(bytes: &[u8]) -> Option<(Id, Self)> {
        let bytes: &[u8; 62] = bytes.try_into().ok()?;
        if bytes[..2] != [2, 1] {
            return None;
        }
        let frame = Id::from_bytes(bytes[2..18].try_into().ok()?)?;
        let page = Id::from_bytes(bytes[18..34].try_into().ok()?)?;
        let f = |i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let target = Self {
            page,
            point: [f(34), f(38)],
            reference_scale: f(42),
            world: [f(46), f(50), f(54), f(58)],
        };
        target.encode(frame)?;
        Some((frame, target))
    }
}

impl BlockAnchor {
    pub(crate) fn encode(&self) -> Option<Any> {
        let BlockAnchorTarget::Text(placement) = &self.target else {
            let BlockAnchorTarget::Pdf(pdf) = self.target else {
                unreachable!()
            };
            return pdf.encode(self.frame);
        };
        let floats = [
            self.d[0],
            self.d[1],
            self.fallback[0],
            self.fallback[1],
            placement.space_before,
        ];
        if !floats.iter().all(|v| v.is_finite())
            || placement.space_before < 0.
            || !placement
                .shared
                .as_deref()
                .is_none_or(|s| placement.makes_space && s.valid())
        {
            return None;
        }
        let sticky = placement.pos.sticky_bytes();
        let length = u16::try_from(sticky.len()).ok()?;
        let flags = u8::from(placement.makes_space)
            | (u8::from(placement.pos.trailing) << 1)
            | (u8::from(placement.shared.is_some()) << 2);
        let mut buf = vec![1, 1, flags];
        buf.extend_from_slice(self.frame.as_bytes());
        buf.extend(floats.into_iter().flat_map(f32::to_le_bytes));
        buf.extend(placement.pos.node_bytes());
        buf.extend(length.to_le_bytes());
        buf.extend(sticky);
        if let Some(shared) = placement.shared.as_deref() {
            buf.extend(shared.bytes());
        }
        Some(Any::Buffer(buf.into()))
    }

    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.first() == Some(&2) {
            let (frame, pdf) = PdfAnchor::decode(bytes)?;
            return Some(Self {
                frame,
                target: BlockAnchorTarget::Pdf(pdf),
                d: pdf.point,
                fallback: [pdf.world[0], pdf.world[1]],
            });
        }
        let (header, body) = bytes.split_first_chunk::<57>()?;
        let (sticky, shared) = SharedGap::split(body, header[2] & 4 != 0)?;
        if header[..2] != [1, 1]
            || header[2] > 7
            || sticky.len() != u16::from_le_bytes([header[55], header[56]]) as usize
        {
            return None;
        }
        let frame = Id::from_bytes(header[3..19].try_into().ok()?)?;
        let pos = Anchor::read(&header[39..55], sticky, header[2] & 2 != 0)?;
        let f = |i: usize| f32::from_le_bytes(header[i..i + 4].try_into().unwrap());
        let target = Self {
            frame,
            target: BlockAnchorTarget::Text(Placement {
                pos,
                space_before: f(35),
                makes_space: header[2] & 1 != 0,
                shared: shared.map(Box::new),
            }),
            d: [f(19), f(23)],
            fallback: [f(27), f(31)],
        };
        target.encode()?;
        Some(target)
    }

    pub fn text(&self) -> Option<&Placement> {
        match &self.target {
            BlockAnchorTarget::Text(place) => Some(place),
            BlockAnchorTarget::Pdf(_) => None,
        }
    }
}
/// A stroke stored in a page's `ink` map, in coordinates relative to its anchor's origin, which moves with its node.
#[derive(Clone, Debug, PartialEq)]
pub struct Ink {
    pub id: Id,
    pub(crate) order: u32,
    pub place: Placement,
    pub points: Vec<[u32; 2]>,
    pub wide: Vec<stroke::Sample>,
    /// min x, min y, max x, max y including point radius, relative to the origin.
    pub bounds: [f32; 4],
}

impl Ink {
    pub(crate) fn read(txn: &impl ReadTxn, id: Id, m: &MapRef) -> Option<Self> {
        let Some(Out::Any(Any::Buffer(b))) = m.get(txn, "points") else {
            return None;
        };
        Some(Self::from_geometry(
            id,
            crate::block::insertion_order(txn, m),
            Placement::read(txn, m)?,
            stroke::Geometry::read(&b)?,
        ))
    }

    pub(crate) fn from_geometry(
        id: Id,
        order: u32,
        place: Placement,
        geometry: stroke::Geometry,
    ) -> Self {
        let bounds = geometry.bounds();
        let (points, wide) = match geometry {
            stroke::Geometry::Packed(points) => (points, Vec::new()),
            stroke::Geometry::Wide(points) => (Vec::new(), points),
        };
        Self {
            id,
            order,
            place,
            points,
            wide,
            bounds,
        }
    }

    pub fn geometry(&self) -> stroke::Geometry {
        if self.wide.is_empty() {
            stroke::Geometry::Packed(self.points.clone())
        } else {
            stroke::Geometry::Wide(self.wide.clone())
        }
    }

    pub fn hits(&self, at: [f32; 2], tolerance: f32) -> bool {
        if self.wide.is_empty() {
            stroke::hits(&self.points, at, tolerance)
        } else {
            self.geometry().hits(at, tolerance)
        }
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
    /// Elements with the same id reserve one gap.
    pub shared: Option<Id>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviousInkLocation {
    Layer(Id),
    Page(BlockId),
}

/// Atomic placement payload for ink attached to page text. Geometry and style
/// use the same permanent owner whether or not the page is currently present.
#[derive(Clone, Debug, PartialEq)]
pub struct PageInkPlacement {
    pub page: BlockId,
    pub previous: PreviousInkLocation,
    pub placement: Placement,
    pub displacement: [f32; 2],
    pub fallback: [f32; 2],
    pub order: u32,
    pub scale: f32,
}

impl PageInkPlacement {
    const TAG: u8 = 2;
    const VERSION: u8 = 1;
    const HEADER: usize = 78;

    pub fn encode(&self) -> Option<Vec<u8>> {
        let floats = [
            self.displacement[0],
            self.displacement[1],
            self.fallback[0],
            self.fallback[1],
            self.placement.space_before,
        ];
        if !floats.into_iter().all(f32::is_finite)
            || !self.scale.is_finite()
            || self.scale <= 0.
            || self.placement.space_before < 0.
            || !(self.placement.shared.as_deref())
                .is_none_or(|s| self.placement.makes_space && s.valid())
        {
            return None;
        }
        let sticky = self.placement.pos.sticky_bytes();
        let length = u16::try_from(sticky.len()).ok()?;
        let (previous, page) = match self.previous {
            PreviousInkLocation::Layer(id) => (id, false),
            PreviousInkLocation::Page(id) => (id, true),
        };
        let scaled = self.scale != 1.;
        let flags = u8::from(self.placement.makes_space)
            | (u8::from(page) << 1)
            | (u8::from(scaled) << 2)
            | (u8::from(self.placement.pos.trailing) << 3)
            | (u8::from(self.placement.shared.is_some()) << 4);
        let extension = if scaled { 4 } else { 0 }
            + self.placement.shared.as_ref().map_or(0, |_| SharedGap::LEN);
        let mut bytes = Vec::with_capacity(Self::HEADER + sticky.len() + extension);
        bytes.extend([Self::TAG, Self::VERSION, flags, 0]);
        bytes.extend(self.page.as_bytes());
        bytes.extend(previous.as_bytes());
        for number in floats {
            bytes.extend(number.to_le_bytes());
        }
        bytes.extend(self.order.to_le_bytes());
        bytes.extend(self.placement.pos.node_bytes());
        bytes.extend(length.to_le_bytes());
        bytes.extend(sticky);
        if scaled {
            bytes.extend(self.scale.to_le_bytes());
        }
        if let Some(shared) = self.placement.shared.as_deref() {
            bytes.extend(shared.bytes());
        }
        Some(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (header, body) = bytes.split_first_chunk::<{ Self::HEADER }>()?;
        let [tag, version, flags, reserved] = header[..4].try_into().ok()?;
        if tag != Self::TAG || version != Self::VERSION || flags & !31 != 0 || reserved != 0 {
            return None;
        }
        let length = u16::from_le_bytes(header[76..78].try_into().ok()?) as usize;
        let (sticky, extension) = body.split_at_checked(length)?;
        let (extension, shared) = SharedGap::split(extension, flags & 16 != 0)?;
        let scale = if flags & 4 != 0 {
            let scale = f32::from_le_bytes(extension.try_into().ok()?);
            if !scale.is_finite() || scale <= 0. || scale == 1. {
                return None;
            }
            scale
        } else {
            if !extension.is_empty() {
                return None;
            }
            1.
        };
        let page = Id::from_bytes(header[4..20].try_into().ok()?)?;
        let previous = Id::from_bytes(header[20..36].try_into().ok()?)?;
        let read_float = |at| {
            let value = f32::from_le_bytes(header[at..at + 4].try_into().ok()?);
            value.is_finite().then_some(value)
        };
        let space_before = read_float(52)?;
        let pos = Anchor::read(&header[60..76], sticky, flags & 8 != 0)?;
        if space_before < 0. || (shared.is_some() && flags & 1 == 0) {
            return None;
        }
        Some(Self {
            page,
            previous: if flags & 2 == 0 {
                PreviousInkLocation::Layer(previous)
            } else {
                PreviousInkLocation::Page(previous)
            },
            placement: Placement {
                pos,
                space_before,
                makes_space: flags & 1 != 0,
                shared: shared.map(Box::new),
            },
            displacement: [read_float(36)?, read_float(40)?],
            fallback: [read_float(44)?, read_float(48)?],
            order: u32::from_le_bytes(header[56..60].try_into().ok()?),
            scale,
        })
    }
}
