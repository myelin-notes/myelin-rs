use super::*;
use crate::anchor::SharedGap;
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
            // Derived from what was observed, so concurrent cuts agree on one reservation.
            let digest = Sha256::new()
                .chain_update(entry.id.as_bytes())
                .chain_update(seed)
                .finalize();
            let Some(id) = Id::from_bytes(digest[..16].try_into().unwrap()) else {
                return;
            };
            next.placement.shared = Some(Box::new(SharedGap {
                id,
                height: (bottom - top) * observed.scale + observed.placement.space_before,
            }));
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
}
