use super::*;
use std::borrow::Cow;

pub(super) const LOCKED: &str = "locked";

pub(super) fn is_set(txn: &impl ReadTxn, map: &MapRef, key: &str) -> bool {
    matches!(map.get(txn, key), Some(Out::Any(Any::Bool(true))))
}

fn write_lock(txn: &mut TransactionMut, map: &MapRef, key: &str, locked: bool) {
    if locked {
        map.insert(txn, key, true);
    } else {
        map.remove(txn, key);
    }
}

pub(super) fn stroke_key(id: Id) -> String {
    format!("locked:{id}")
}

impl Document {
    pub fn layer_locked(&self, id: LayerId) -> bool {
        self.layers
            .iter()
            .any(|layer| layer.id == id && layer.locked)
    }

    pub fn set_layer_locked(&mut self, id: LayerId, locked: bool) -> bool {
        self.canvas_undo_boundary();
        let Some(map) = self.layer_record(id) else {
            return false;
        };
        let Some(layer) = self.layers.iter_mut().find(|layer| layer.id == id) else {
            return false;
        };
        write_lock(&mut self.doc.transact_mut_with(LOCAL), &map, LOCKED, locked);
        layer.locked = locked;
        self.canvas_undo_boundary();
        true
    }

    fn stroke_owner_record(&self, txn: &impl ReadTxn, layer: &Layer, id: Id) -> Option<MapRef> {
        let owner = layer.imports.get(&id).map(ToString::to_string);
        match self
            .buckets
            .get(txn, owner.as_deref().unwrap_or(&layer.key))
        {
            Some(Out::YMap(map)) => Some(map),
            _ => None,
        }
    }

    pub(super) fn stroke_lock(&self, txn: &impl ReadTxn, layer: &Layer, id: Id) -> bool {
        self.stroke_owner_record(txn, layer, id).is_some_and(|map| {
            is_set(txn, &map, &stroke_key(id))
                || layer.bases.aliases.get(&id).is_some_and(|aliases| {
                    aliases
                        .iter()
                        .any(|&alias| is_set(txn, &map, &stroke_key(alias)))
                })
        })
    }

    pub(super) fn unlocked_strokes<'a>(&self, layer: Id, indices: &'a [u32]) -> Cow<'a, [u32]> {
        let Some(layer) = self.layers.iter().find(|l| l.id == layer) else {
            return Cow::Borrowed(indices);
        };
        let txn = self.doc.transact();
        let unlocked = |i| {
            !layer
                .bases
                .get(i)
                .is_some_and(|(id, _)| self.stroke_lock(&txn, layer, id))
        };
        let Some(first_locked) = indices.iter().position(|&i| !unlocked(i)) else {
            return Cow::Borrowed(indices);
        };
        let mut filtered = indices[..first_locked].to_vec();
        filtered.extend(
            indices[first_locked + 1..]
                .iter()
                .copied()
                .filter(|&i| unlocked(i)),
        );
        Cow::Owned(filtered)
    }

    pub(super) fn layer_has_locked_stroke(&self, layer: &Layer) -> bool {
        let txn = self.doc.transact();
        (0..layer.strokes()).any(|i| {
            layer
                .bases
                .get(i)
                .is_some_and(|(id, _)| self.stroke_lock(&txn, layer, id))
        })
    }

    /// Every element with a lock of its own, in id order. One in a locked layer or page is not listed for that.
    pub fn locked_elements(&self) -> Vec<Id> {
        let txn = self.doc.transact();
        let mut locked = Vec::new();
        for layer in &self.layers {
            let Some(Out::YMap(map)) = self.buckets.get(&txn, &layer.key) else {
                continue;
            };
            let any = map.keys(&txn).any(|key| key.starts_with("locked:"));
            if any || !layer.imports.is_empty() {
                let ids = (0..layer.strokes()).filter_map(|i| Some(layer.bases.get(i)?.0));
                locked.extend(ids.filter(|&id| self.stroke_lock(&txn, layer, id)));
            }
            locked.extend(layer.blocks.iter().map(|b| b.id).filter(|&id| {
                self.block_map(layer.id, id)
                    .is_some_and(|map| is_set(&txn, &map, LOCKED))
            }));
        }
        let ink = self.registered_ink.iter();
        locked.extend(
            ink.filter(|(_, e)| e.explicitly_locked(&txn))
                .map(|(id, _)| *id),
        );
        locked.sort_unstable();
        locked.dedup();
        locked
    }

    pub fn is_locked(&self, element: &ElementHandle) -> bool {
        self.is_locked_in(&self.doc.transact(), element)
    }

    pub(super) fn is_locked_in(&self, txn: &impl ReadTxn, element: &ElementHandle) -> bool {
        self.is_locked_with(txn, element, &mut Default::default())
    }

    pub(super) fn is_locked_with(
        &self,
        txn: &impl ReadTxn,
        element: &ElementHandle,
        rects: &mut pdf::PdfRects,
    ) -> bool {
        match *element {
            ElementHandle::Block(id) => self.find_block(id).is_some_and(|(layer, _)| {
                self.layer_locked(layer)
                    || self
                        .block_map(layer, id)
                        .is_some_and(|map| is_set(txn, &map, LOCKED))
            }),
            ElementHandle::Stroke { layer, index } => {
                self.layers.iter().find(|l| l.id == layer).is_some_and(|l| {
                    l.locked
                        || l.bases
                            .get(index)
                            .is_some_and(|(id, _)| self.stroke_lock(txn, l, id))
                })
            }
            ElementHandle::Ink { page, id } => {
                let inherited = self
                    .fallback_ink_layer_in(txn, page, id, rects)
                    .map_or_else(
                        || self.is_locked_in(txn, &ElementHandle::Block(page)),
                        |layer| self.layer_locked(layer),
                    );
                inherited || self.registered_stroke_lock(txn, page, id, rects)
            }
        }
    }

    /// Edit the explicit element lock, independently of its layer's lock.
    pub fn set_locked(&mut self, element: &ElementHandle, locked: bool) -> bool {
        self.canvas_undo_boundary();
        match *element {
            ElementHandle::Block(id) => {
                let Some(map) = self
                    .find_block(id)
                    .and_then(|(layer, _)| self.block_map(layer, id))
                else {
                    return false;
                };
                write_lock(&mut self.doc.transact_mut_with(LOCAL), &map, LOCKED, locked);
            }
            ElementHandle::Ink { page, id } => {
                if !self.set_registered_stroke_lock(page, id, locked) {
                    return false;
                }
            }
            ElementHandle::Stroke { layer, index } => {
                let Some(l) = self.layers.iter().find(|l| l.id == layer) else {
                    return false;
                };
                let Some((id, _)) = l.bases.get(index) else {
                    return false;
                };
                let mut txn = self.doc.transact_mut_with(LOCAL);
                let Some(map) = self.stroke_owner_record(&txn, l, id) else {
                    return false;
                };
                if let Some(aliases) = l.bases.aliases.get(&id) {
                    for &alias in aliases {
                        map.remove(&mut txn, &stroke_key(alias));
                    }
                }
                write_lock(&mut txn, &map, &stroke_key(id), locked);
            }
        }
        self.canvas_undo_boundary();
        true
    }

    pub(super) fn block_delete_locked(&self, id: Id) -> bool {
        if self.is_locked(&ElementHandle::Block(id)) {
            return true;
        }
        let Some((_, block)) = self.find_block(id) else {
            return false;
        };
        if matches!(block.kind, BlockKind::Pdf { .. }) {
            let txn = self.doc.transact();
            let mut rects = Default::default();
            return self.resolved_pdf_ink_ids(&txn, id).into_iter().any(|ink| {
                let ink = ElementHandle::Ink { page: id, id: ink };
                self.is_locked_with(&txn, &ink, &mut rects)
            });
        }
        let BlockKind::Page(page) = &block.kind else {
            return false;
        };
        page.ink.iter().any(|ink| {
            self.is_locked(&ElementHandle::Ink {
                page: id,
                id: ink.id,
            })
        }) || self
            .anchored_blocks(id)
            .into_iter()
            .any(|child| self.is_locked(&ElementHandle::Block(child)))
    }
}
