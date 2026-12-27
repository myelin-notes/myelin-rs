use std::{collections::HashMap, rc::Rc};

use myelin_core::{
    block::BlockKind,
    doc::{Clip, Document, ElementHandle},
};

use super::{Session, TEXT_BOX};

/// World units each repeated paste cascades by.
const PASTE_NUDGE: f32 = 24.0;

/// Copied elements and the box they were copied from; independent of any document.
pub struct Clipboard {
    clip: Clip,
    bounds: [f32; 4],
}

impl Session {
    /// `None` with nothing selected, or while a block is being edited.
    pub fn copy(&self, doc: &Document) -> Option<Rc<Clipboard>> {
        if self.editing().is_some() {
            return None;
        }
        let targets = self.targets(doc);
        let bounds = targets
            .iter()
            .map(|&(_, [x, y, w, h])| [x, y, x + w, y + h])
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })?;
        let elements: Vec<_> = targets.into_iter().map(|(e, _)| e).collect();
        let clip = doc.copy_elements(&elements, &self.output_rects);
        (!clip.is_empty()).then(|| Rc::new(Clipboard { clip, bounds }))
    }

    /// Copies the selection and deletes what is not locked.
    pub fn cut(&mut self, doc: &mut Document) -> Option<Rc<Clipboard>> {
        let copied = self.copy(doc)?;
        self.delete_selected(doc);
        Some(copied)
    }

    /// Centres the copy on the screen point `center`; repeats of the same copy cascade.
    /// Refused while a block is being edited, whose own paste applies then.
    pub fn paste(
        &mut self,
        doc: &mut Document,
        copied: &Rc<Clipboard>,
        center: [f32; 2],
    ) -> bool {
        if self.editing().is_some() {
            return false;
        }
        let count = match &self.pasted {
            Some((last, n)) if Rc::ptr_eq(last, copied) => n + 1,
            _ => 1,
        };
        let [x, y, right, bottom] = copied.bounds;
        let to = self.camera.screen_to_world(center);
        let nudge = PASTE_NUDGE * (count - 1) as f32;
        let shift = [
            to[0] - (x + right) / 2.0 + nudge,
            to[1] - (y + bottom) / 2.0 + nudge,
        ];
        let pasted = self.place(doc, &copied.clip, shift);
        if pasted {
            self.pasted = Some((copied.clone(), count));
        }
        pasted
    }

    /// External plain text as a text box centred on `center`.
    pub fn paste_text(&mut self, doc: &mut Document, text: &str, center: [f32; 2]) -> bool {
        if self.editing().is_some() || text.trim().is_empty() {
            return false;
        }
        let [x, y] = self.camera.screen_to_world(center);
        let [w, h] = TEXT_BOX;
        let layer = self.target_layer(doc);
        let kind = BlockKind::Text {
            text: text.replace("\r\n", "\n"),
            size: 24.0,
            color: 0,
        };
        doc.canvas_undo_boundary();
        let id = doc.add_block(layer, [x - w / 2.0, y - h / 2.0, w, h], kind);
        doc.canvas_undo_boundary();
        if let Some(id) = id {
            self.select_all_of(doc, vec![ElementHandle::Block(id)]);
        }
        id.is_some()
    }

    /// A nudged copy of the selection that leaves the clipboard alone.
    pub fn duplicate(&mut self, doc: &mut Document) -> bool {
        self.copy(doc)
            .is_some_and(|c| self.place(doc, &c.clip, [PASTE_NUDGE; 2]))
    }

    fn place(&mut self, doc: &mut Document, clip: &Clip, shift: [f32; 2]) -> bool {
        let layer = self.target_layer(doc);
        let mut pasted = doc.paste_elements(clip, layer, shift);
        if pasted.is_empty() {
            return false;
        }
        // As a click would: a sole copy is selected even when locked, a group leaves locks out.
        if pasted.len() > 1 {
            pasted.retain(|e| !doc.is_locked(e));
        }
        self.select_all_of(doc, pasted);
        true
    }

    fn select_all_of(&mut self, doc: &Document, mut elements: Vec<ElementHandle>) {
        self.sel.gesture = Default::default();
        self.sel.group.clear();
        let sole = (elements.len() == 1).then(|| elements.remove(0));
        self.sel.group = elements;
        self.select(doc, sole);
    }
}

/// A page or PDF takes what is attached to it along, or stays whole when any of that is locked.
/// Strokes go first while their indices still hold, one edit per layer.
pub(crate) fn remove_all(doc: &mut Document, elements: impl Iterator<Item = ElementHandle>) {
    let mut strokes = HashMap::<_, Vec<u32>>::new();
    let (mut inks, mut blocks) = (Vec::new(), Vec::new());
    for e in elements {
        match e {
            ElementHandle::Stroke { layer, index } => {
                strokes.entry(layer).or_default().push(index)
            }
            ElementHandle::Ink { page, id } => inks.push((page, id)),
            ElementHandle::Block(id) => {
                let attached = doc.attached(id, None);
                if doc.is_locked(&e) || attached.iter().any(|e| doc.is_locked(e)) {
                    continue;
                }
                blocks.push(id);
                blocks.extend(attached.iter().filter_map(|e| match e {
                    ElementHandle::Block(id) => Some(*id),
                    _ => None,
                }));
            }
        }
    }
    for (layer, mut indices) in strokes {
        indices.sort_unstable();
        indices.dedup();
        doc.replace_strokes(layer, &indices, &[]);
    }
    doc.remove_inks(&inks);
    doc.remove_blocks(&blocks);
}
