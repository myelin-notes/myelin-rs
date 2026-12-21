use super::*;
use crate::node::{MarkEdit, Marks};
use yrs::{Text, TextPrelim, TextRef};

impl Document {
    pub fn edit_text_block(
        &mut self,
        id: Id,
        range: std::ops::Range<usize>,
        replacement: &str,
    ) -> bool {
        let Some((parent, text)) = self.editable_text_block(id, &range) else {
            return false;
        };
        if text
            .len()
            .saturating_sub(range.len())
            .checked_add(replacement.len())
            .and_then(|length| u32::try_from(length).ok())
            .is_none()
        {
            return false;
        }
        let mut txn = self.doc.transact_mut_with(CUT);
        let text = Self::ensure_block_text(&mut txn, &parent, &text);
        if !range.is_empty() {
            text.remove_range(&mut txn, range.start as u32, range.len() as u32);
        }
        if !replacement.is_empty() {
            text.insert(&mut txn, range.start as u32, replacement);
        }
        drop(txn);
        self.project_pending();
        true
    }

    pub fn format_text_block(
        &mut self,
        id: Id,
        range: std::ops::Range<usize>,
        edit: &MarkEdit,
    ) -> bool {
        let Some((parent, text)) = self.editable_text_block(id, &range) else {
            return false;
        };
        let mut txn = self.doc.transact_mut_with(CUT);
        let text = Self::ensure_block_text(&mut txn, &parent, &text);
        if !range.is_empty() {
            text.format(
                &mut txn,
                range.start as u32,
                range.len() as u32,
                edit.attrs(),
            );
        }
        drop(txn);
        self.project_pending();
        true
    }

    pub fn text_block_runs(&self, id: Id) -> Option<Vec<(String, Marks)>> {
        let (layer, block) = self.find_block(id)?;
        let BlockKind::Text { text, .. } = &block.kind else {
            return None;
        };
        let parent = self.block_map(layer, id)?;
        let txn = self.doc.transact();
        let Some(Out::YText(rich)) = parent.get(&txn, "text") else {
            return Some(vec![(text.clone(), Marks::default())]);
        };
        Some(
            rich.diff(&txn, |_| ())
                .into_iter()
                .filter_map(|run| {
                    let Out::Any(Any::String(text)) = run.insert else {
                        return None;
                    };
                    Some((
                        text.to_string(),
                        run.attributes
                            .as_deref()
                            .map_or_else(Marks::default, crate::node::read_marks),
                    ))
                })
                .collect(),
        )
    }

    fn editable_text_block(
        &self,
        id: Id,
        range: &std::ops::Range<usize>,
    ) -> Option<(MapRef, String)> {
        if self.is_locked(&ElementHandle::Block(id)) {
            return None;
        }
        let (layer, block) = self.find_block(id)?;
        let BlockKind::Text { text, .. } = &block.kind else {
            return None;
        };
        if range.start > range.end
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
            || u32::try_from(text.len()).is_err()
        {
            return None;
        }
        Some((self.block_map(layer, id)?, text.clone()))
    }

    fn ensure_block_text(txn: &mut TransactionMut, parent: &MapRef, initial: &str) -> TextRef {
        match parent.get(txn, "text") {
            Some(Out::YText(text)) => text,
            _ => parent.insert(txn, "text", TextPrelim::new(initial)),
        }
    }

    pub(super) fn write_block_text(txn: &mut TransactionMut, parent: &MapRef, next: &str) {
        let Some(Out::YText(text)) = parent.get(txn, "text") else {
            parent.insert(txn, "text", TextPrelim::new(next));
            return;
        };
        use yrs::GetString;
        let before = text.get_string(txn);
        let prefix = before
            .chars()
            .zip(next.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        let suffix = before[prefix..]
            .chars()
            .rev()
            .zip(next[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        let length = before.len() - prefix - suffix;
        if length > 0 {
            text.remove_range(txn, prefix as u32, length as u32);
        }
        let added = &next[prefix..next.len() - suffix];
        if !added.is_empty() {
            text.insert(txn, prefix as u32, added);
        }
    }
}
