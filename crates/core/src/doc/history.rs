use super::*;
use crate::anchor::PreviousInkLocation;
use page_ink::AttachedInk;
use yrs::{block::ItemContent, undo::StackItem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryResult {
    Applied,
    Empty,
    Locked(Id),
}

impl Document {
    pub fn replay_canvas_history(&mut self, redo: bool) -> HistoryResult {
        let Some(mut undo) = self.undo.take() else {
            return HistoryResult::Empty;
        };
        undo.reset();
        let mut blocked = None;
        let changed = undo.replay_checked(!redo, |step| {
            blocked = self.locked_history_target(step);
            blocked.is_none()
        });
        undo.reset();
        self.undo = Some(undo);
        if changed {
            self.project_pending();
            HistoryResult::Applied
        } else {
            blocked.map_or(HistoryResult::Empty, HistoryResult::Locked)
        }
    }

    fn locked_history_target(&self, step: &StackItem<()>) -> Option<Id> {
        let txn = self.doc.transact();
        // A paste writes a copy's lock in the step that creates it, which must not block undoing it.
        let mut authored = HashSet::new();
        step.visit_items(&txn, |root, path, _| {
            if root == "buckets" {
                authored.extend(authored_lock(path));
            }
        });
        let mut blocked = None;
        step.visit_items(&txn, |root, path, content| {
            if blocked.is_none() {
                blocked = self
                    .history_lock(&txn, root, path, content)
                    .filter(|id| !authored.contains(id));
            }
        });
        blocked
    }

    fn history_lock(
        &self,
        txn: &impl ReadTxn,
        root: &str,
        path: &[Option<Arc<str>>],
        content: &ItemContent,
    ) -> Option<Id> {
        let key = |index: usize| path.get(index).and_then(|key| key.as_deref());
        let id = |index| key(index)?.parse::<Id>().ok();
        let layer_lock = |layer| self.layer_locked(layer).then_some(layer);
        let block_lock = |block, owner: Option<Id>| {
            if self.find_block(block).is_some() {
                self.is_locked_in(txn, &ElementHandle::Block(block))
                    .then_some(block)
            } else {
                owner.and_then(layer_lock)
            }
        };
        let marker = || {
            let ItemContent::Binary(bytes) = content else {
                return None;
            };
            Marker::decode(0, bytes).map(|marker| marker.id)
        };
        let route_lock = |ink| {
            move |content: &ItemContent| {
                find_buffer(content, |bytes| {
                    // A permanent owner may differ from both layers affected by a move.
                    if let Some(route) = destinations::Route::decode(bytes, ink) {
                        return layer_lock(route.previous).or_else(|| layer_lock(route.target));
                    }
                    if !ink {
                        return None;
                    }
                    let placement = AttachedInk::decode(bytes)?;
                    block_lock(placement.frame(), None).or_else(|| match placement.previous() {
                        PreviousInkLocation::Page(previous) => block_lock(previous, None),
                        PreviousInkLocation::Layer(previous) => layer_lock(previous),
                    })
                })
            }
        };
        match root {
            "layers" if key(1) == Some("locked") => None,
            "layers" => layer_lock(id(0)?),
            "layerOrder" => layer_lock(marker()?),
            "destinations" => block_lock(id(0)?, None).or_else(|| route_lock(false)(content)),
            "buckets" => {
                let owner = id(0)?;
                let ink_lock = |page, ink| {
                    self.is_locked_in(txn, &ElementHandle::Ink { page, id: ink })
                        .then_some(ink)
                };
                let attached_frame = |ink| {
                    let entry = self.registered_ink.get(&ink)?;
                    let frame = entry.placement.frame();
                    (entry.owner == owner && self.registered_ink_visible_in(txn, frame, ink))
                        .then_some(frame)
                };
                let free_stroke = |stroke| {
                    self.layers.iter().find_map(|layer| {
                        layer
                            .stroke_index(stroke)
                            .map(|index| ElementHandle::Stroke {
                                layer: layer.id,
                                index,
                            })
                    })
                };
                let stroke_lock = |stroke| {
                    if let Some(frame) = attached_frame(stroke) {
                        return ink_lock(frame, stroke);
                    }
                    free_stroke(stroke).map_or_else(
                        || layer_lock(owner),
                        |handle| self.is_locked_in(txn, &handle).then_some(stroke),
                    )
                };
                let membership_lock = |source| {
                    let mut attached = self
                        .registered_ink
                        .iter()
                        .filter(|(_, entry)| entry.owner == owner && entry.source() == source)
                        .filter_map(|(&id, _)| attached_frame(id).map(|frame| (frame, id)))
                        .peekable();
                    if attached.peek().is_none() {
                        return stroke_lock(source);
                    }
                    attached
                        .find_map(|(frame, id)| ink_lock(frame, id))
                        .or_else(|| {
                            free_stroke(source)
                                .filter(|handle| self.is_locked_in(txn, handle))
                                .map(|_| source)
                        })
                };
                match key(1) {
                    Some("blocks") => {
                        let Some(block) = id(2) else {
                            return layer_lock(owner);
                        };
                        if key(3) == Some("ink") {
                            if key(5) == Some("locked") {
                                return None;
                            }
                            if let Some(ink) = id(4) {
                                return ink_lock(block, ink);
                            }
                        }
                        if key(3) == Some("locked") {
                            return None;
                        }
                        block_lock(block, Some(owner)).or_else(|| {
                            if key(3) != Some("anchorTarget") {
                                return None;
                            }
                            find_buffer(content, |bytes| {
                                let anchor = crate::anchor::BlockAnchor::decode(bytes)?;
                                block_lock(anchor.frame, None)
                            })
                        })
                    }
                    Some(page_ink::HOMES) => {
                        if key(4) == Some("locked") {
                            return None;
                        }
                        id(3).map_or_else(|| layer_lock(owner), membership_lock)
                    }
                    Some(destinations::INK_PLACEMENT) => {
                        stroke_lock(id(2)?).or_else(|| route_lock(true)(content))
                    }
                    Some("strokes") => {
                        let check = |bytes: &[u8]| {
                            if let Some(marker) = Marker::decode(0, bytes) {
                                layer_lock(owner).or_else(|| stroke_lock(marker.id))
                            } else if let Some((source, _)) = strokes::record(bytes) {
                                membership_lock(source)
                            } else {
                                layer_lock(owner)
                            }
                        };
                        // Adjacent inserts share one item, so every record needs its own check.
                        match content {
                            ItemContent::Any(values) => {
                                values.iter().find_map(|value| match value {
                                    Any::Buffer(bytes) => check(bytes),
                                    _ => layer_lock(owner),
                                })
                            }
                            ItemContent::Binary(bytes) => check(bytes),
                            _ => layer_lock(owner),
                        }
                    }
                    Some(strokes::CUTS) => match content {
                        ItemContent::Any(values) => values.iter().find_map(|value| {
                            let source = strokes::cut_source(Out::Any(value.clone()))?;
                            let Some(Out::YMap(bucket)) =
                                self.buckets.get(txn, &owner.to_string())
                            else {
                                return stroke_lock(source);
                            };
                            // ponytail: scans the bucket's cuts per record; index by source if large erasures make undo slow.
                            let parents = std::cell::LazyCell::new(|| {
                                strokes::recorded_cut_parents(txn, &bucket)
                            });
                            // A fragment the step brings back follows its own or an ancestor's placement.
                            let fragment_lock = |mut id: Id| {
                                let mut walked = HashSet::new();
                                while walked.insert(id) {
                                    if attached_frame(id).is_some() || free_stroke(id).is_some()
                                    {
                                        return stroke_lock(id);
                                    }
                                    let placed = self
                                        .ink_placement(txn, owner)
                                        .and_then(|map| map.get(txn, &id.to_string()));
                                    if let Some(Out::Any(value)) = placed {
                                        return route_lock(true)(&ItemContent::Any(vec![
                                            value,
                                        ]));
                                    }
                                    let Some(&parent) = parents.get(&id) else {
                                        break;
                                    };
                                    id = parent;
                                }
                                layer_lock(owner)
                            };
                            let (fragments, created) = cut_fragments(txn, &bucket, value);
                            fragments.into_iter().find_map(fragment_lock).or_else(|| {
                                created
                                    .into_iter()
                                    .filter(|&id| free_stroke(id).is_some())
                                    .find_map(stroke_lock)
                            })
                        }),
                        _ => layer_lock(owner),
                    },
                    Some(field) if field.starts_with("locked:") => None,
                    Some(field)
                        if strokes::FIELDS.contains(&field) || field == placement::ACTIVE =>
                    {
                        key(2)
                            .and_then(|key| key.split('/').next()?.parse::<Id>().ok())
                            .map_or_else(|| layer_lock(owner), stroke_lock)
                    }
                    _ => layer_lock(owner),
                }
            }
            _ => None,
        }
    }
}

fn authored_lock(path: &[Option<Arc<str>>]) -> Option<Id> {
    match path {
        [_, Some(key)] => key.strip_prefix("locked:")?.parse().ok(),
        [_, Some(blocks), Some(block), Some(key)]
            if &**blocks == "blocks" && &**key == "locked" =>
        {
            block.parse().ok()
        }
        _ => None,
    }
}

/// The fragments a cut record erases from, and the ones it creates.
fn cut_fragments(txn: &impl ReadTxn, bucket: &MapRef, record: &Any) -> (Vec<Id>, Vec<Id>) {
    let u64_at = |bytes: &[u8]| u64::from_le_bytes(bytes[..8].try_into().unwrap());
    let starts = |record: &Any| -> Vec<(u64, Id)> {
        let Any::Map(fields) = record else {
            return Vec::new();
        };
        let Some(Any::Buffer(starts)) = fields.get("starts") else {
            return Vec::new();
        };
        starts
            .chunks_exact(24)
            .filter_map(|b| Some((u64_at(b), Id::from_bytes(b[8..].try_into().ok()?)?)))
            .collect()
    };
    let Any::Map(fields) = record else {
        return Default::default();
    };
    let Some(Any::Buffer(gaps)) = fields.get("gaps") else {
        return Default::default();
    };
    let Some(source) = strokes::cut_source(Out::Any(record.clone())) else {
        return Default::default();
    };
    let created: Vec<_> = starts(record).into_iter().map(|(_, id)| id).collect();
    if let Some(Any::Buffer(parent)) = fields.get("parent") {
        let parent = parent.as_ref().try_into().ok().and_then(Id::from_bytes);
        return (parent.into_iter().collect(), created);
    }
    if !created.is_empty() {
        return (vec![source], created);
    }
    // A deletion records only its span, which begins where the erased piece does.
    let mut boundaries = Vec::new();
    if let Some(Out::YMap(cuts)) = bucket.get(txn, strokes::CUTS) {
        for (_, value) in cuts.iter(txn) {
            if let Out::Any(other) = value
                && matches!(&other, Any::Map(m) if m.get("source") == fields.get("source"))
            {
                boundaries.extend(starts(&other));
            }
        }
    }
    let erased = gaps.chunks_exact(16).flat_map(|gap| {
        let from = u64_at(gap);
        let at = boundaries
            .iter()
            .map(|&(at, _)| at)
            .filter(|&at| at <= from)
            .max();
        let ids: Vec<_> = boundaries
            .iter()
            .filter(|&&(start, _)| Some(start) == at)
            .map(|&(_, id)| id)
            .collect();
        if ids.is_empty() { vec![source] } else { ids }
    });
    (erased.collect(), created)
}

fn find_buffer<T>(content: &ItemContent, read: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    match content {
        ItemContent::Binary(bytes) => read(bytes),
        ItemContent::Any(values) => values.iter().find_map(|value| match value {
            Any::Buffer(bytes) => read(bytes),
            _ => None,
        }),
        _ => None,
    }
}
