use std::collections::{BTreeSet, HashSet};

use myelin_core::{
    block::BlockId,
    doc::{Document, ElementHandle, LayerId, PaintRun},
};

use super::Session;

/// Whether `Document::reorder` would move anything down and up: Tauri greys its buttons out when it would not.
// ponytail: looks up every selected element's lock on each bar render; cache by selection if huge ones stutter.
pub fn can_reorder(doc: &Document, layer: LayerId, selected: &[ElementHandle]) -> [bool; 2] {
    let Some(l) = doc.layers().iter().find(|l| l.id == layer) else {
        return [false; 2];
    };
    if doc.layer_locked(layer) {
        return [false; 2];
    }
    let mut blocks = HashSet::<BlockId>::new();
    let mut strokes = BTreeSet::new();
    let mut inks = HashSet::new();
    for e in selected.iter().filter(|e| !doc.is_locked(e)) {
        match e {
            ElementHandle::Block(id) => {
                blocks.insert(*id);
            }
            ElementHandle::Stroke { layer: at, index } if *at == layer => {
                strokes.insert(*index);
            }
            ElementHandle::Ink { id, .. } => {
                inks.insert(*id);
            }
            _ => {}
        }
    }
    // Page frames and PDFs lead the order and only trade places among themselves.
    let back: HashSet<BlockId> = doc
        .blocks(layer)
        .iter()
        .filter(|b| b.kind.is_background())
        .map(|b| b.id)
        .collect();
    let (background, foreground): (Vec<_>, Vec<_>) = l
        .paint_order()
        .into_iter()
        .partition(|run| matches!(run, PaintRun::Block(id) if back.contains(id)));
    let can = |band: &[PaintRun], higher: bool| {
        // Scanned from the end moved towards: something unselected already lies beyond.
        let mut beyond = false;
        let test = |run: &PaintRun| match run {
            PaintRun::Block(id) if blocks.contains(id) => beyond,
            PaintRun::Block(_) => {
                beyond = true;
                false
            }
            PaintRun::Strokes(r) => {
                let mut picked = strokes.range(r.clone());
                let n = picked.clone().count() as u32;
                let at_end = n > 0
                    && if higher {
                        picked.next() == Some(&(r.end - n))
                    } else {
                        picked.next_back() == Some(&(r.start + n - 1))
                    };
                let hit = n > 0 && (beyond || !at_end);
                beyond |= n < r.end - r.start;
                hit
            }
            PaintRun::Ink(_, ids) => {
                let mut hit = false;
                let mut each = |id: &_| {
                    if inks.contains(id) {
                        hit |= beyond;
                    } else {
                        beyond = true;
                    }
                };
                // From the end moved towards.
                if higher {
                    ids.iter().rev().for_each(&mut each);
                } else {
                    ids.iter().for_each(&mut each);
                }
                hit
            }
        };
        if higher {
            band.iter().rev().any(test)
        } else {
            band.iter().any(test)
        }
    };
    [false, true].map(|higher| can(&background, higher) || can(&foreground, higher))
}

impl Session {
    /// The targets by the layer that orders them; attached ink follows its frame's.
    fn stacked(&self, doc: &Document) -> Vec<(LayerId, Vec<ElementHandle>)> {
        let mut out: Vec<(LayerId, Vec<ElementHandle>)> = Vec::new();
        for e in self.target_handles(doc) {
            let layer = match e {
                ElementHandle::Block(id) => doc.find_block(*id).map(|(layer, _)| layer),
                ElementHandle::Stroke { layer, .. } => Some(*layer),
                ElementHandle::Ink { page, id } => doc
                    .find_block(*page)
                    .map(|(layer, _)| layer)
                    .filter(|_| doc.fallback_ink_layer(*page, *id).is_none()),
            };
            let Some(layer) = layer else { continue };
            match out.iter_mut().find(|(l, _)| *l == layer) {
                Some((_, elements)) => elements.push(e.clone()),
                None => out.push((layer, vec![e.clone()])),
            }
        }
        out
    }

    /// Whether the selection can move down and up.
    pub fn can_reorder(&self, doc: &Document) -> [bool; 2] {
        self.stacked(doc)
            .iter()
            .map(|(layer, elements)| can_reorder(doc, *layer, elements))
            .fold([false; 2], |a, b| [a[0] || b[0], a[1] || b[1]])
    }

    /// Moves the selection one step up or down in each of its layers, as one undo step.
    pub fn reorder(&mut self, doc: &mut Document, higher: bool) {
        doc.canvas_undo_boundary();
        for (layer, elements) in self.stacked(doc) {
            doc.reorder(layer, &elements, higher);
        }
        doc.canvas_undo_boundary();
    }
}
