use super::*;
use crate::anchor::{BlockAnchorTarget, SharedGap};
use sha2::{Digest, Sha256};

impl Document {
    /// Splitting space-reserving ink gives every piece its own placement with one shared gap, so a
    /// later reanchor of the parent leaves the others behind.
    pub(super) fn share_gap(
        &self,
        txn: &mut TransactionMut,
        entry: &RegisteredInk,
        children: &[Id],
    ) {
        let AttachedInk::Text(observed) = &entry.placement else {
            return;
        };
        if children.is_empty() || !observed.placement.makes_space {
            return;
        }
        let Some(Out::YMap(register)) = entry.bucket.get(txn, destinations::INK_PLACEMENT)
        else {
            return;
        };
        let mut next = observed.clone();
        if next.placement.shared.is_none() {
            let width = entry.properties(txn).width;
            let Some([_, top, _, bottom]) = Self::home_record(txn, entry)
                .and_then(|record| stroke::Body::parse(&record)?.bounds(width))
            else {
                return;
            };
            let Some(seed) = observed.encode() else {
                return;
            };
            let height = (bottom - top) * observed.scale + observed.placement.space_before;
            next.placement.shared = reservation(entry.id, &seed, height);
            if next.placement.shared.is_none() {
                return;
            }
        }
        // The pieces stay where they show now, also before the page is laid out again.
        if let Some((world, _)) = self.registered_world_affine(txn, entry) {
            next.fallback = world;
        }
        let Some(bytes) = next.encode() else {
            return;
        };
        let bytes: Arc<[u8]> = bytes.into();
        let parent = (observed.placement.shared.is_none()).then_some(entry.id);
        for id in parent.into_iter().chain(children.iter().copied()) {
            register.insert(txn, id.to_string(), Any::Buffer(bytes.clone()));
        }
    }

    /// The frame that ink cut from `block` can stay attached to. Attached ink shows in its frame's
    /// layer, so a block on another layer cannot hand its attachment on.
    pub(crate) fn pieces_frame(&self, layer: LayerId, block: &Block) -> Option<BlockId> {
        let anchor = block.anchor.as_ref()?;
        let (on, frame) = self.find_block(anchor.frame)?;
        let shows = match &anchor.target {
            BlockAnchorTarget::Text(_) => matches!(frame.kind, BlockKind::Page(_)),
            BlockAnchorTarget::Pdf(at) => self.pdf_page_rect(anchor.frame, at.page).is_some(),
        };
        let usable = frame.affine().is_none_or(|a| a.inverse().is_some());
        (on == layer && shows && usable).then_some(anchor.frame)
    }

    /// Replaces an anchored block with `runs`, given in its frame's layout space, as ink that keeps
    /// its attachment, shared space and place in the layer's order.
    pub(crate) fn replace_block_with_ink(&mut self, id: BlockId, runs: &[Vec<[u32; 2]>]) {
        let Some((layer, block)) = self.find_block(id) else {
            return;
        };
        let Some(anchor) = block.anchor.clone() else {
            return;
        };
        let height = block.visual_bounds().map_or(block.rect[3], |b| b[3]);
        let at = self.layers.iter().find(|l| l.id == layer).and_then(|l| {
            let token = l.placements.active.get(&id);
            let mut markers = l.placements.markers.iter();
            markers.find(|m| m.id == id && token == Some(&m.token))
        });
        let at = at.map(|m| m.at);
        let origin = self.origin(id);
        let mut target = anchor.target.clone();
        if let BlockAnchorTarget::Text(place) = &mut target
            && place.makes_space
            && place.shared.is_none()
        {
            let Some(Any::Buffer(seed)) = anchor.encode() else {
                return;
            };
            place.shared = reservation(id, &seed, height + place.space_before);
        }
        self.deferred.get_or_insert_default();
        let pieces: Vec<Id> = runs
            .iter()
            .filter_map(|run| {
                let ink = stroke::Geometry::Packed(run.clone());
                let added = match &target {
                    BlockAnchorTarget::Text(place) => {
                        let place = place.clone();
                        self.insert_placed_ink(Id::new(), anchor.frame, &ink, place, origin)
                    }
                    BlockAnchorTarget::Pdf(at) => {
                        self.add_pdf_ink(anchor.frame, at.page, layer, &ink)
                    }
                };
                match added? {
                    ElementHandle::Ink { id, .. } => Some(id),
                    _ => None,
                }
            })
            .collect();
        self.show_deferred();
        // Keep the block rather than lose an outline that could not be written.
        if pieces.len() != runs.len() {
            let written: Vec<_> = pieces.iter().map(|&id| (anchor.frame, id)).collect();
            self.remove_inks(&written);
            return;
        }
        if let Some(at) = at {
            let mut txn = self.doc.transact_mut_with(CUT);
            Self::mark_after(&self.buckets, &mut txn, layer, at, &pieces);
            drop(txn);
            self.project_pending();
        }
        self.remove_block(id);
    }
}

/// Derived from what was observed, so concurrent cuts agree on one reservation.
fn reservation(parent: Id, observed: &[u8], height: f32) -> Option<Box<SharedGap>> {
    let digest = Sha256::new()
        .chain_update(parent.as_bytes())
        .chain_update(observed)
        .finalize();
    let id = Id::from_bytes(digest[..16].try_into().unwrap())?;
    Some(Box::new(SharedGap { id, height }))
}
