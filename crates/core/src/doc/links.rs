use yrs::{Any, Array, Map, Out, ReadTxn, Text, TextRef, Transact, types::Attrs};

use super::{Document, UNTRACKED};
use crate::{block::BlockKind, node::InlineObject};

pub(super) fn texts(txn: &impl ReadTxn, value: Out, found: &mut Vec<TextRef>) {
    match value {
        Out::YText(text) => found.push(text),
        Out::YMap(map) => map.iter(txn).for_each(|(_, v)| texts(txn, v, found)),
        Out::YArray(array) => array.iter(txn).for_each(|v| texts(txn, v, found)),
        _ => {}
    }
}

/// What a note link in a page points at.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LinkTarget {
    pub title: String,
    pub note_id: Option<String>,
    pub page_frame_id: Option<String>,
}

impl Document {
    /// Points each note link in a page at what `change` returns for it. Ignores element locks and
    /// stays out of undo history, like `edit_flags`.
    pub fn change_links(
        &mut self,
        change: impl Fn(&LinkTarget) -> Option<LinkTarget>,
    ) -> usize {
        let pages: Vec<_> = self
            .layers
            .iter()
            .flat_map(|l| l.blocks.iter().map(|b| (l.id, b)))
            .filter(|(_, b)| matches!(b.kind, BlockKind::Page(_)))
            .map(|(layer, b)| (layer, b.id))
            .collect();
        let pages: Vec<_> = pages
            .into_iter()
            .filter_map(|(layer, id)| self.block_map(layer, id))
            .collect();
        let mut txn = self.doc.transact_mut_with(UNTRACKED);
        let mut found = Vec::new();
        for page in pages {
            texts(&txn, Out::YMap(page), &mut found);
        }
        let mut count = 0;
        for text in found {
            let mut at = 0;
            for part in text.diff(&txn, |_| ()) {
                let len = match &part.insert {
                    Out::Any(Any::String(text)) => text.len() as u32,
                    _ => 1,
                };
                at += len;
                let Out::Any(value @ Any::Map(_)) = &part.insert else {
                    continue;
                };
                let InlineObject::NoteLink {
                    title,
                    note_id,
                    page_frame_id,
                } = InlineObject::read(value)
                else {
                    continue;
                };
                let old = LinkTarget {
                    title,
                    note_id,
                    page_frame_id,
                };
                let Some(next) = change(&old).filter(|next| *next != old) else {
                    continue;
                };
                let link = InlineObject::NoteLink {
                    title: next.title,
                    note_id: next.note_id,
                    page_frame_id: next.page_frame_id,
                };
                let Some(link) = link.wire() else { continue };
                let attributes = part.attributes.map_or_else(Attrs::new, |a| *a);
                text.remove_range(&mut txn, at - 1, 1);
                text.insert_embed_with_attributes(&mut txn, at - 1, link, attributes);
                count += 1;
            }
        }
        drop(txn);
        self.project_pending();
        count
    }
}
