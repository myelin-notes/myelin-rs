use super::*;
use std::hash::{BuildHasherDefault, Hasher};

/// One multiply over a UUID's bytes: these sets are filled with every stroke on load.
#[derive(Default)]
struct IdHash(u64);

impl Hasher for IdHash {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.0 = (self.0.rotate_left(32) ^ u64::from_le_bytes(word))
                .wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
    }
}

type Seen = HashSet<Id, BuildHasherDefault<IdHash>>;

fn ids(layer: &Layer) -> impl Iterator<Item = Id> {
    (0..layer.strokes()).filter_map(|i| layer.bases.get(i).map(|(id, _)| id))
}

/// D111: the smallest bucket UUID holds a UUID, strokes and blocks apart. Takes every later
/// element out of freshly parsed layers, each still holding its own bucket only, and returns
/// the `(bucket, UUID)` of the strokes and whether anything was taken.
pub(super) fn settle_repeats(
    layers: &mut [Layer],
    counts: impl Fn(&Layer) -> bool,
) -> (HashSet<(Id, Id)>, bool) {
    let mut order: Vec<_> = (layers.iter_mut()).filter(|l| counts(l)).collect();
    order.sort_unstable_by_key(|l| l.id);
    let (mut strokes, mut blocks) = (Seen::default(), Seen::default());
    let (mut lost, mut taken) = (HashSet::new(), false);
    for layer in order {
        let owner = layer.id;
        let gone: Vec<u32> = (0..layer.strokes())
            .filter(|&i| {
                let id = layer.bases.get(i).map(|(id, _)| id);
                id.is_some_and(|id| !strokes.insert(id) && lost.insert((owner, id)))
            })
            .collect();
        if !gone.is_empty() {
            layer.bases.park(&gone);
            super::strokes::remove_sorted(&mut layer.stroke_bounds, &gone);
        }
        let before = layer.blocks.len();
        layer.blocks.retain(|b| blocks.insert(b.id));
        taken |= layer.blocks.len() != before;
    }
    taken |= !lost.is_empty();
    (lost, taken)
}

impl Document {
    /// Whether two buckets now show one UUID. `arrived` names the new stroke records and `blocks`
    /// the changed blocks by bucket; `everything` compares all there is.
    pub(super) fn repeated(
        &self,
        arrived: &[(Arc<str>, Id)],
        blocks: &HashSet<(Arc<str>, Arc<str>)>,
        everything: bool,
    ) -> bool {
        let owner = |l: &Layer, id| l.imports.get(&id).copied().unwrap_or(l.id);
        let elsewhere = |id: Id, bucket: Id| {
            self.registered_ink
                .get(&id)
                .is_some_and(|entry| entry.owner != bucket)
                || (self.layers.iter()).any(|l| l.bases.holds(id) && owner(l, id) != bucket)
        };
        let total: usize = self.layers.iter().map(|l| l.strokes() as usize).sum();
        // Probing each arrival against each layer beats one pass over all strokes only when few.
        if everything || arrived.len() * self.layers.len() > total {
            let mut seen = Seen::default();
            if self
                .layers
                .iter()
                .flat_map(|l| &l.blocks)
                .any(|b| !seen.insert(b.id))
            {
                return true;
            }
            // The largest layer is only probed, so one layer costs nothing.
            let largest = self.layers.iter().max_by_key(|l| l.strokes());
            let Some(largest) = largest else {
                return false;
            };
            seen.clear();
            let rest = || self.layers.iter().filter(|l| l.id != largest.id);
            seen.reserve(rest().map(|l| l.strokes() as usize).sum());
            rest().flat_map(ids).any(|id| !seen.insert(id))
                || !seen.is_empty() && ids(largest).any(|id| seen.contains(&id))
                || (self.registered_ink.keys()).any(|&id| {
                    (self.layers.iter())
                        .any(|l| l.bases.holds(id) && elsewhere(id, owner(l, id)))
                })
        } else {
            arrived
                .iter()
                .any(|(bucket, id)| bucket.parse().is_ok_and(|bucket| elsewhere(*id, bucket)))
                || blocks.iter().any(|(bucket, key)| {
                    let txn = self.doc.transact();
                    self.buckets.iter(&txn).any(|(other, value)| {
                        other != bucket.as_ref()
                            && matches!(value, Out::YMap(map) if matches!(
                                map.get(&txn, "blocks"),
                                Some(Out::YMap(blocks)) if blocks.contains_key(&txn, key)
                            ))
                    })
                })
        }
    }
}
