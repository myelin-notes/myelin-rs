use super::*;
use crate::stroke::{Geometry, palette_index};

/// Ink that travels with its copied page or PDF, in backing coordinates.
#[derive(Clone)]
pub(in crate::doc) struct InkCopy {
    pub geometry: Geometry,
    pub locked: bool,
    /// Its old frame and page ids are replaced on paste; `fallback` is where it showed.
    placement: AttachedInk,
}

impl InkCopy {
    pub(in crate::doc) fn color(&self) -> Option<u8> {
        self.geometry
            .samples()
            .next()
            .map(|s| palette_index(s.color))
    }
}

/// The frame a page or PDF copy was pasted as.
pub(in crate::doc) struct PastedFrame {
    pub layer: Id,
    pub frame: Id,
    pub pdf_pages: HashMap<[u8; 16], Id>,
    /// The new node order, read only for text pages.
    pub nodes: Option<(ArrayRef, MapRef)>,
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
        self.ink_copy(txn, entry, AttachedInk::Text(place))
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
        let geometry = Self::posed_points(txn, entry, ([0.; 2], 1.))?;
        let color = geometry.samples().next()?.color;
        // `posed_points` also applies the edit offset, which the placement now carries.
        let geometry =
            Self::home_points(txn, entry)?.mapped(|p| p, Some(palette_index(color)))?;
        Some(InkCopy {
            geometry,
            locked: entry.explicitly_locked(txn),
            placement,
        })
    }

    /// Writes the copies onto their pasted frame in their source order, as new elements, with their locks.
    pub(in crate::doc) fn paste_page_inks(
        &self,
        txn: &mut TransactionMut,
        to: &PastedFrame,
        inks: &[InkCopy],
        recolor: impl Fn(u8) -> u8,
    ) -> Vec<(Id, bool)> {
        // PDF ink paints in id order.
        let mut ids: Vec<Id> = inks.iter().map(|_| Id::new()).collect();
        ids.sort_unstable();
        let markers: HashMap<Id, u32> =
            to.nodes
                .as_ref()
                .map_or_else(HashMap::new, |(order, records)| {
                    crate::doc::placement::ordered(txn, order, records)
                        .into_iter()
                        .filter_map(|(id, at, _)| Some((id, at?)))
                        .collect()
                });
        let mut positions = HashMap::new();
        let [dx, dy] = to.shift;
        let mut pasted = Vec::with_capacity(inks.len());
        for (order, (ink, id)) in inks.iter().zip(ids).enumerate() {
            let mut placement = ink.placement.clone();
            match &mut placement {
                AttachedInk::Text(place) => {
                    place.page = to.frame;
                    place.previous = PreviousInkLocation::Layer(to.layer);
                    place.order = order as u32;
                    place.fallback = [place.fallback[0] + dx, place.fallback[1] + dy];
                    let pos = &mut place.placement.pos;
                    if let (Some((array, _)), Some(node)) = (&to.nodes, pos.node)
                        && let Some(&at) = markers.get(&node)
                    {
                        pos.sticky = positions
                            .entry((node, pos.trailing))
                            .or_insert_with(|| {
                                let (at, assoc) = if pos.trailing {
                                    (at + 1, Assoc::Before)
                                } else {
                                    (at, Assoc::After)
                                };
                                array.sticky_index(txn, at, assoc)
                            })
                            .clone();
                    }
                }
                AttachedInk::Pdf(place) => {
                    let Some(&page) = to.pdf_pages.get(place.page.as_bytes()) else {
                        continue;
                    };
                    place.frame = to.frame;
                    place.page = page;
                    place.previous = PreviousInkLocation::Layer(to.layer);
                    place.fallback = [place.fallback[0] + dx, place.fallback[1] + dy];
                }
            }
            let bytes = match &placement {
                AttachedInk::Text(place) => place.encode(),
                AttachedInk::Pdf(place) => place.encode(),
            };
            let color = ink.color().filter(|&c| recolor(c) != c).map(&recolor);
            let recolored;
            let geometry = match color {
                Some(color) => {
                    let Some(next) = ink.geometry.mapped(|p| p, Some(color)) else {
                        continue;
                    };
                    recolored = next;
                    &recolored
                }
                None => &ink.geometry,
            };
            if let Some(bytes) = bytes
                && self
                    .write_page_ink(
                        txn,
                        to.layer,
                        to.frame,
                        id,
                        geometry,
                        Any::Buffer(bytes.into()),
                    )
                    .is_some()
            {
                pasted.push((id, ink.locked));
            }
        }
        pasted
    }
}
