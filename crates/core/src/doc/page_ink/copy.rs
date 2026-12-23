use super::*;
use crate::stroke::{self, palette_index};

/// Ink that travels with its copied page or PDF, in backing coordinates.
#[derive(Clone)]
pub(in crate::doc) struct InkCopy {
    /// The pen record with its registers folded in, keeping style and samples.
    pub body: Vec<u8>,
    pub locked: bool,
    /// Its old frame and page ids are replaced on paste; `fallback` is where it showed.
    placement: AttachedInk,
    /// The text and offset its spot is at, as positions name the original's text.
    spot: Option<(anchors::CellHome, usize)>,
    /// How many of the copied items paint below it.
    pub after: usize,
}

impl InkCopy {
    pub(in crate::doc) fn color(&self) -> Option<u8> {
        stroke::first_color(&self.body).map(palette_index)
    }
}

/// The frame a page or PDF copy was pasted as.
pub(in crate::doc) struct PastedFrame {
    pub layer: Id,
    pub frame: Id,
    pub pdf_pages: HashMap<[u8; 16], Id>,
    /// The new node order, where each node sits in it and the node records, read only for text pages.
    pub nodes: Option<(ArrayRef, HashMap<Id, u32>, MapRef)>,
    pub shift: [f32; 2],
}

impl Document {
    /// The explicit lock of ink showing on its page's text; `None` for any other ink.
    pub(in crate::doc) fn projected_ink_locked(
        &self,
        txn: &impl ReadTxn,
        page: Id,
        id: Id,
    ) -> Option<bool> {
        let entry = self.registered_ink.get(&id)?;
        (matches!(entry.placement, AttachedInk::Text(_))
            && entry.placement.frame() == page
            && !entry.suppressed
            && !self.unprojected_ink.contains(&id))
        .then(|| entry.explicitly_locked(txn))
    }

    /// Projected text ink of `page`, showing relative to `origin` in the world. `None` leaves it to
    /// be copied as a free stroke.
    pub(in crate::doc) fn copy_page_ink(
        &self,
        txn: &impl ReadTxn,
        page: &Block,
        nodes: &HashSet<Id>,
        ink: &Ink,
        // The boundary the ink shows at.
        at: usize,
    ) -> Option<InkCopy> {
        let BlockKind::Page(content) = &page.kind else {
            return None;
        };
        let entry = self.registered_ink.get(&ink.id)?;
        let AttachedInk::Text(place) = &entry.placement else {
            return None;
        };
        if entry.suppressed || place.page != page.id {
            return None;
        }
        let mut place = place.clone();
        let [x, y] = self.origin(ink.id);
        let [ex, ey] = entry.properties(txn).offset;
        place.displacement = [place.displacement[0] + ex, place.displacement[1] + ey];
        place.fallback = [
            page.rect[0] + x + place.displacement[0],
            page.rect[1] + y + place.displacement[1],
        ];
        let pos = &mut place.placement.pos;
        if pos.node.is_some_and(|node| !nodes.contains(&node)) {
            // The node is gone: keep the boundary it shows at.
            pos.node = content.nodes.get(at).map(|n| n.id);
            pos.trailing = false;
        }
        pos.sticky = None;
        let spot = pos.spot.as_ref().and_then(|spot| {
            let node = content.nodes.iter().find(|n| Some(n.id) == pos.node)?;
            let map = self.block_map(self.find_block(page.id)?.0, page.id)?;
            spot.portable(txn, &block::node_storage(txn, &map)?.1, node)
        });
        if spot.is_none() {
            pos.spot = None;
        }
        let mut copy = self.ink_copy(txn, entry, AttachedInk::Text(place))?;
        copy.spot = spot;
        Some(copy)
    }

    pub(in crate::doc) fn copy_pdf_ink(
        &self,
        txn: &impl ReadTxn,
        frame: Id,
        id: Id,
        rects: &mut pdf::PdfRects,
    ) -> Option<InkCopy> {
        let entry = self.registered_ink.get(&id)?;
        let AttachedInk::Pdf(mut place) = entry.placement else {
            return None;
        };
        if entry.suppressed || place.frame != frame {
            return None;
        }
        let ([x, y], scale) = self.pdf_ink_affine(txn, &place, rects)?;
        let [ex, ey] = entry.properties(txn).offset;
        let page_scale = scale * place.reference_scale;
        place.displacement = [
            place.displacement[0] + ex / page_scale,
            place.displacement[1] + ey / page_scale,
        ];
        place.fallback = [x + ex, y + ey];
        place.fallback_scale = scale;
        self.ink_copy(txn, entry, AttachedInk::Pdf(place))
    }

    fn ink_copy(
        &self,
        txn: &impl ReadTxn,
        entry: &RegisteredInk,
        placement: AttachedInk,
    ) -> Option<InkCopy> {
        // The offset register is left out: the placement now carries it.
        let (_, color, width) = Self::posed_registers(txn, entry, [0.; 2]);
        let record = Self::resampled_record(txn, entry)?;
        let color = color.map(palette_index);
        let body = stroke::posed(&record, 1., [0.; 2], color, width)?.into_owned();
        Some(InkCopy {
            body,
            locked: entry.explicitly_locked(txn),
            placement,
            spot: None,
            after: 0,
        })
    }

    /// Places one copy on its pasted frame as a new element: its placement, and the record the
    /// caller puts into the layer's array where the copy paints.
    pub(in crate::doc) fn paste_page_ink(
        &self,
        txn: &mut TransactionMut,
        to: &PastedFrame,
        ink: &InkCopy,
        // Where it comes among its frame's ink.
        order: u32,
        recolor: impl Fn(u8) -> u8,
    ) -> Option<(Id, Any)> {
        let id = Id::new();
        let [dx, dy] = to.shift;
        let mut placement = ink.placement.clone();
        match &mut placement {
            AttachedInk::Text(place) => {
                place.page = to.frame;
                place.previous = PreviousInkLocation::Layer(to.layer);
                place.order = order;
                place.fallback = [place.fallback[0] + dx, place.fallback[1] + dy];
                let pos = &mut place.placement.pos;
                if let (Some((array, markers, _)), Some(node)) = (&to.nodes, pos.node)
                    && let Some(&at) = markers.get(&node)
                {
                    let (at, assoc) = if pos.trailing {
                        (at + 1, Assoc::Before)
                    } else {
                        (at, Assoc::After)
                    };
                    pos.sticky = array.sticky_index(txn, at, assoc);
                }
                pos.spot = pos.spot.take().and_then(|spot| {
                    let ((_, _, records), at) = (to.nodes.as_ref()?, ink.spot.as_ref()?);
                    spot.pasted(txn, records, pos.node?, at).map(Box::new)
                });
            }
            AttachedInk::Pdf(place) => {
                place.page = *to.pdf_pages.get(place.page.as_bytes())?;
                place.frame = to.frame;
                place.previous = PreviousInkLocation::Layer(to.layer);
                place.fallback = [place.fallback[0] + dx, place.fallback[1] + dy];
            }
        }
        let bytes = match &placement {
            AttachedInk::Text(place) => place.encode(),
            AttachedInk::Pdf(place) => place.encode(),
        }?;
        let color = ink.color().filter(|&c| recolor(c) != c).map(&recolor);
        let body = stroke::posed(&ink.body, 1., [0.; 2], color, None)?;
        let register = self.ink_placement(txn, to.layer)?;
        register.insert(txn, id.to_string(), Any::Buffer(bytes.into()));
        Some((id, stroke_blob_bytes(id, &body)))
    }
}
