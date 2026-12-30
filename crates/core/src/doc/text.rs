use super::*;
use crate::node::{MarkEdit, Marks};
use yrs::{Text, TextPrelim, TextRef, types::Attrs};

/// A text box's own face; runs override it, and absent keys are the defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextFace {
    pub family: Option<std::sync::Arc<str>>,
    pub bold: bool,
    pub italic: bool,
}

impl TextFace {
    /// Only what differs from the defaults is stored.
    pub(super) fn fields(&self) -> Vec<(&'static str, Any)> {
        let family = self.family.clone().map(|f| ("fontFamily", Any::String(f)));
        let flags = [("bold", self.bold), ("italic", self.italic)];
        family
            .into_iter()
            .chain(
                flags
                    .into_iter()
                    .filter(|f| f.1)
                    .map(|f| (f.0, Any::Bool(true))),
            )
            .collect()
    }
}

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
        let color = match edit {
            MarkEdit::Color(c) => self.text_colors(c.iter().copied()),
            _ => Vec::new(),
        };
        // Inside a bold or italic box, switching it off has to be stored.
        let face = self.text_face(id);
        let mut attrs = edit.attrs();
        match edit {
            MarkEdit::Bold(false) if face.bold => {
                attrs.insert("bold".into(), false.into());
            }
            MarkEdit::Italic(false) if face.italic => {
                attrs.insert("italic".into(), false.into());
            }
            _ => {}
        }
        let mut txn = self.doc.transact_mut_with(CUT);
        let text = Self::ensure_block_text(&mut txn, &parent, &text);
        if !range.is_empty() {
            color.iter().for_each(|c| c.write(&mut txn));
            let range = range.start as u32..range.end as u32;
            crate::node::format_marks(&mut txn, &text, range, edit, attrs);
        }
        drop(txn);
        self.project_pending();
        true
    }

    pub fn text_face(&self, id: Id) -> TextFace {
        let Some(map) = self.find_block(id).and_then(|(l, _)| self.block_map(l, id)) else {
            return TextFace::default();
        };
        let txn = self.doc.transact();
        let on = |k| matches!(map.get(&txn, k), Some(Out::Any(Any::Bool(true))));
        TextFace {
            family: match map.get(&txn, "fontFamily") {
                Some(Out::Any(Any::String(f))) if !f.is_empty() => Some(f),
                _ => None,
            },
            bold: on("bold"),
            italic: on("italic"),
        }
    }

    /// One toolbar change to a whole box: the box takes the value and no run overrides it any more.
    pub fn style_text_block(&mut self, id: Id, edit: &MarkEdit) -> bool {
        let len = match self.find_block(id).map(|(_, b)| &b.kind) {
            Some(BlockKind::Text { text, .. }) => text.len(),
            _ => return false,
        };
        let Some((parent, text)) = self.editable_text_block(id, &(0..len)) else {
            return false;
        };
        let (key, value) = match edit {
            MarkEdit::Bold(on) => ("bold", on.then_some(Any::Bool(true))),
            MarkEdit::Italic(on) => ("italic", on.then_some(Any::Bool(true))),
            MarkEdit::Family(f) => ("fontFamily", f.clone().map(Any::String)),
            MarkEdit::Color(Some(c)) => ("color", Some(Any::from(f64::from(*c)))),
            MarkEdit::Size(Some(s)) if *s > 0 => ("size", Some(Any::from(f64::from(*s)))),
            _ => return false,
        };
        let color = match edit {
            MarkEdit::Color(c) => self.text_colors(c.iter().copied()),
            _ => Vec::new(),
        };
        let clear = match edit {
            MarkEdit::Size(_) => "fontSize",
            _ => key,
        };
        let mut txn = self.doc.transact_mut_with(CUT);
        color.iter().for_each(|c| c.write(&mut txn));
        let text = Self::ensure_block_text(&mut txn, &parent, &text);
        if len > 0 {
            let attrs = Attrs::from([(clear.into(), Any::Null)]);
            text.format(&mut txn, 0, len as u32, attrs);
        }
        match value {
            Some(value) => {
                parent.insert(&mut txn, key, value);
            }
            None => {
                parent.remove(&mut txn, key);
            }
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

    pub(super) fn ensure_block_text(
        txn: &mut TransactionMut,
        parent: &MapRef,
        initial: &str,
    ) -> TextRef {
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
