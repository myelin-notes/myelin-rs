use super::*;
use crate::anchor::PreviousInkLocation;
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

/// D111: of the copies that show, the one in the smallest bucket holds a UUID, strokes and
/// blocks apart. `layers` are freshly parsed, one per bucket, each with its own content only.
/// Takes every other copy out and returns the `(bucket, UUID)` of the strokes and register
/// entries that lost, and whether anything did.
pub(super) fn settle_repeats(
    txn: &impl ReadTxn,
    layers: &mut [Layer],
    destinations: &MapRef,
    buckets: &MapRef,
    live: &HashSet<Id>,
) -> (HashSet<(Id, Id)>, bool) {
    let mut order: Vec<usize> = (0..layers.len()).collect();
    order.sort_unstable_by_key(|&i| layers[i].id);
    // Where each shown block shows, and from which parsed layer.
    let mut blocks = HashMap::<Id, (Id, usize)>::new();
    let mut taken = false;
    for &i in &order {
        let layer = &mut layers[i];
        let owner = layer.id;
        let before = layer.blocks.len();
        layer.blocks.retain(|block| {
            let route = destinations
                .get(txn, &block.id.to_string())
                .and_then(|value| match value {
                    Out::Any(Any::Buffer(bytes)) => destinations::Route::decode(&bytes, false),
                    _ => None,
                })
                .filter(|route| route.owner == owner);
            let shows = route
                .map_or([owner; 3], |r| [r.target, r.previous, r.owner])
                .into_iter()
                .find(|id| live.contains(id));
            let Some(shows) = shows else { return false };
            let first = !blocks.contains_key(&block.id);
            blocks.entry(block.id).or_insert((shows, i));
            first
        });
        taken |= layer.blocks.len() != before;
    }
    let register = |key: &str| match buckets.get(txn, key) {
        Some(Out::YMap(bucket)) => match bucket.get(txn, destinations::INK_PLACEMENT) {
            Some(Out::YMap(map)) => Some(map),
            _ => None,
        },
        _ => None,
    };
    let mut held = HashMap::<Id, Id>::new();
    for &i in &order {
        let layer = &layers[i];
        let entries = (!live.contains(&layer.id)).then(|| register(&layer.key));
        for id in ids(layer) {
            let shows = match &entries {
                None => true,
                Some(entries) => (entries.as_ref()).is_some_and(|entries| {
                    lands(txn, layers, layer, entries, id, &blocks, buckets, live)
                }),
            };
            if shows {
                held.entry(id).or_insert(layer.id);
            }
        }
    }
    let mut lost = HashSet::new();
    for &i in &order {
        let layer = &mut layers[i];
        let owner = layer.id;
        let loses = |id: &Id| held.get(id).is_some_and(|&holder| holder != owner);
        let gone: Vec<u32> = (0..layer.strokes())
            .filter(|&at| {
                let id = layer.bases.get(at).map(|(id, _)| id);
                id.is_some_and(|id| loses(&id) && lost.insert((owner, id)))
            })
            .collect();
        if let Some(entries) = register(&layer.key) {
            let keys = entries.keys(txn).filter_map(|key| key.parse::<Id>().ok());
            let aliased = |id: &Id| layer.bases.winner(*id).is_some();
            lost.extend(
                keys.filter(|id| loses(id) && !aliased(id))
                    .map(|id| (owner, id)),
            );
        }
        if !gone.is_empty() {
            layer.bases.park(&gone);
            super::strokes::remove_sorted(&mut layer.stroke_bounds, &gone);
        }
    }
    taken |= !lost.is_empty();
    (lost, taken)
}

/// Whether a stroke or piece of a bucket without a layer still shows somewhere.
#[allow(clippy::too_many_arguments)]
fn lands(
    txn: &impl ReadTxn,
    layers: &[Layer],
    layer: &Layer,
    register: &MapRef,
    id: Id,
    blocks: &HashMap<Id, (Id, usize)>,
    buckets: &MapRef,
    live: &HashSet<Id>,
) -> bool {
    let placed = |id: Id| {
        let aliases = layer.bases.aliases.get(&id).into_iter().flatten().copied();
        std::iter::once(id).chain(aliases).find_map(|key| {
            let Out::Any(Any::Buffer(bytes)) = register.get(txn, &key.to_string())? else {
                return None;
            };
            page_ink::AttachedInk::decode(&bytes).map(Ok).or_else(|| {
                destinations::Route::decode(&bytes, true)
                    .filter(|route| route.owner == layer.id)
                    .map(Err)
            })
        })
    };
    let mut at = id;
    let mut found = placed(at);
    for _ in 0..layer.bases.cut_parents.len() {
        let Some(&parent) = layer.bases.cut_parents.get(&at).filter(|_| found.is_none()) else {
            break;
        };
        at = layer.bases.winner(parent).unwrap_or(parent);
        found = placed(at);
    }
    let place = match found {
        Some(Ok(place)) => place,
        Some(Err(route)) => {
            return live.contains(&route.target) || live.contains(&route.previous);
        }
        None => return false,
    };
    let block = |id: Id| {
        let &(_, from) = blocks.get(&id)?;
        layers[from].blocks.iter().find(|block| block.id == id)
    };
    let resolves = || -> Option<bool> {
        let frame = block(place.frame())?;
        let &(_, from) = blocks.get(&frame.id)?;
        let Out::YMap(bucket) = buckets.get(txn, &layers[from].key)? else {
            return None;
        };
        let Out::YMap(records) = bucket.get(txn, "blocks")? else {
            return None;
        };
        let Out::YMap(record) = records.get(txn, &frame.id.to_string())? else {
            return None;
        };
        Some(match (&place, &frame.kind) {
            (page_ink::AttachedInk::Text(text), BlockKind::Page(_)) => {
                Document::anchor_resolves(txn, &record, &text.placement.pos)
            }
            (page_ink::AttachedInk::Pdf(pdf), BlockKind::Pdf { .. }) => {
                let frame = Document::pdf_frame_in(txn, &record, frame.rect)?;
                (frame.pages.iter().zip(&frame.rects))
                    .any(|(p, rect)| p.id == pdf.page && rect.iter().all(|v| v.is_finite()))
            }
            _ => false,
        })
    };
    resolves() == Some(true)
        || match place.previous() {
            PreviousInkLocation::Layer(previous) => live.contains(&previous),
            PreviousInkLocation::Page(page) => block(page).is_some_and(|block| {
                matches!(block.kind, BlockKind::Page(_) | BlockKind::Pdf { .. })
            }),
        }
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
