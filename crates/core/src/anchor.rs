mod pdf_ink;
pub use pdf_ink::PdfInkPlacement;

use yrs::{
    Any, Assoc, StickyIndex,
    updates::{decoder::Decode, encoder::Encode},
};

use crate::{
    block::{BlockId, Id},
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
    /// A place in the text of the node that a leading boundary precedes.
    pub(crate) spot: Option<Box<Spot>>,
}

/// A place inside a node's text, so that an element follows its line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spot {
    /// A character, or a whole text for its end.
    pub sticky: StickyIndex,
    /// How far the line was below the node's top when the element was hung there.
    pub drop: f32,
}

impl Spot {
    fn bytes(&self) -> Vec<u8> {
        let mut bytes = self.drop.to_le_bytes().to_vec();
        bytes.extend(self.sticky.encode_v1());
        bytes
    }

    fn read(bytes: &[u8]) -> Option<Self> {
        let (drop, position) = bytes.split_first_chunk()?;
        let spot = Self {
            sticky: StickyIndex::decode_v1(position).ok()?,
            drop: f32::from_le_bytes(*drop),
        };
        // As in `Anchor::read`, only the canonical encoding is a position.
        (spot.drop.is_finite()
            && !spot.sticky.is_root()
            && spot.sticky.assoc == Assoc::After
            && spot.sticky.encode_v1() == position)
            .then_some(spot)
    }
}

/// A place in a node's text as shown now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSpot {
    /// Row and column when the text is a table cell's.
    pub cell: Option<(usize, usize)>,
    /// Byte offset in that text.
    pub at: usize,
    pub drop: f32,
}

/// Where to hang an element: before node `node`, `spot` inside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hang {
    pub node: usize,
    pub spot: Option<TextSpot>,
}

impl From<usize> for Hang {
    fn from(node: usize) -> Self {
        Self { node, spot: None }
    }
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

    fn spot_bytes(&self) -> Option<Vec<u8>> {
        let Some(spot) = &self.spot else {
            return Some(Vec::new());
        };
        (self.node.is_some() && !self.trailing && spot.drop.is_finite()).then(|| spot.bytes())
    }

    /// `spot` is the rest of a payload whose flag says it is there.
    fn read(node: &[u8], sticky: &[u8], trailing: bool, spot: Option<&[u8]>) -> Option<Self> {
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
        let spot = match spot {
            Some(_) if node.is_none() || trailing => return None,
            Some(bytes) => Some(Box::new(Spot::read(bytes)?)),
            None => None,
        };
        Some(Self {
            node,
            sticky,
            trailing,
            spot,
        })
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

/// Where an element hangs in a page's text flow.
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
    /// The PDF's shown scale on each axis when `world` was authored.
    pub reference_scale: [f32; 2],
    pub world: [f32; 4],
}

impl PdfAnchor {
    const LEN: usize = 62;

    pub(crate) fn encode(self, frame: Id) -> Option<Any> {
        let floats = [
            self.point[0],
            self.point[1],
            self.reference_scale[0],
            self.world[0],
            self.world[1],
            self.world[2],
            self.world[3],
            self.reference_scale[1],
        ];
        if !floats.iter().all(|v| v.is_finite())
            || self.reference_scale.iter().any(|v| *v <= 0.)
            || self.world[2] < 0.
            || self.world[3] < 0.
        {
            return None;
        }
        let mut buf = vec![2, 1];
        buf.extend_from_slice(frame.as_bytes());
        buf.extend_from_slice(self.page.as_bytes());
        buf.extend(floats.into_iter().flat_map(f32::to_le_bytes));
        if self.reference_scale[0] == self.reference_scale[1] {
            buf.truncate(Self::LEN);
        }
        Some(Any::Buffer(buf.into()))
    }

    pub(crate) fn decode(bytes: &[u8]) -> Option<(Id, Self)> {
        if !bytes.starts_with(&[2, 1]) || ![Self::LEN, Self::LEN + 4].contains(&bytes.len()) {
            return None;
        }
        let frame = Id::from_bytes(bytes[2..18].try_into().ok()?)?;
        let page = Id::from_bytes(bytes[18..34].try_into().ok()?)?;
        let f = |i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let target = Self {
            page,
            point: [f(34), f(38)],
            reference_scale: [f(42), f(if bytes.len() == Self::LEN { 42 } else { 62 })],
            world: [f(46), f(50), f(54), f(58)],
        };
        // A second scale equal to the first has only the short form.
        let Some(Any::Buffer(written)) = target.encode(frame) else {
            return None;
        };
        (written.len() == bytes.len()).then_some((frame, target))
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
            | (u8::from(placement.shared.is_some()) << 2)
            | (u8::from(placement.pos.spot.is_some()) << 3);
        let mut buf = vec![1, 1, flags];
        buf.extend_from_slice(self.frame.as_bytes());
        buf.extend(floats.into_iter().flat_map(f32::to_le_bytes));
        buf.extend(placement.pos.node_bytes());
        buf.extend(length.to_le_bytes());
        buf.extend(sticky);
        if let Some(shared) = placement.shared.as_deref() {
            buf.extend(shared.bytes());
        }
        buf.extend(placement.pos.spot_bytes()?);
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
        let flags = header[2];
        let length = u16::from_le_bytes([header[55], header[56]]) as usize;
        let fixed = length + if flags & 4 == 0 { 0 } else { SharedGap::LEN };
        let (body, spot) = body.split_at_checked(fixed)?;
        let (sticky, shared) = SharedGap::split(body, flags & 4 != 0)?;
        if header[..2] != [1, 1] || flags > 15 || (flags & 8 == 0 && !spot.is_empty()) {
            return None;
        }
        let frame = Id::from_bytes(header[3..19].try_into().ok()?)?;
        let pos = Anchor::read(
            &header[39..55],
            sticky,
            flags & 2 != 0,
            (flags & 8 != 0).then_some(spot),
        )?;
        let f = |i: usize| f32::from_le_bytes(header[i..i + 4].try_into().unwrap());
        let target = Self {
            frame,
            target: BlockAnchorTarget::Text(Placement {
                pos,
                space_before: f(35),
                makes_space: flags & 1 != 0,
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
/// Anchored ink projected onto its page, in coordinates relative to its anchor's origin, which moves with its node.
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
    pub spot: Option<TextSpot>,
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
            | (u8::from(self.placement.shared.is_some()) << 4)
            | (u8::from(self.placement.pos.spot.is_some()) << 5);
        let spot = self.placement.pos.spot_bytes()?;
        let extension = if scaled { 4 } else { 0 }
            + self.placement.shared.as_ref().map_or(0, |_| SharedGap::LEN)
            + spot.len();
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
        bytes.extend(spot);
        Some(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (header, body) = bytes.split_first_chunk::<{ Self::HEADER }>()?;
        let [tag, version, flags, reserved] = header[..4].try_into().ok()?;
        if tag != Self::TAG || version != Self::VERSION || flags & !63 != 0 || reserved != 0 {
            return None;
        }
        let length = u16::from_le_bytes(header[76..78].try_into().ok()?) as usize;
        let (sticky, extension) = body.split_at_checked(length)?;
        let fixed = if flags & 4 == 0 { 0 } else { 4 }
            + if flags & 16 == 0 { 0 } else { SharedGap::LEN };
        let (extension, spot) = extension.split_at_checked(fixed)?;
        if flags & 32 == 0 && !spot.is_empty() {
            return None;
        }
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
        let pos = Anchor::read(
            &header[60..76],
            sticky,
            flags & 8 != 0,
            (flags & 32 != 0).then_some(spot),
        )?;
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
