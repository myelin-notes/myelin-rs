use std::ops::Range;

use yrs::{Any, Map, MapRef, Out, Text, TextPrelim, TextRef, Transact, TransactionMut};

use super::{Document, UNTRACKED, links::texts};
use crate::{
    block::BlockKind,
    node::{InlineObject, read_marks, set_formula},
};

/// The `{name}`s in `text` that have a value, as byte ranges with that value.
fn fields(text: &str, value: &impl Fn(&str) -> Option<String>) -> Vec<(Range<usize>, String)> {
    let mut found = Vec::new();
    let mut open = None;
    for (at, c) in text.char_indices() {
        match c {
            '{' => open = Some(at),
            '}' => {
                if let Some(from) = open.take()
                    && let Some(value) = value(&text[from + 1..at])
                {
                    found.push((from..at + 1, value));
                }
            }
            _ => {}
        }
    }
    found
}

fn filled(text: &str, value: &impl Fn(&str) -> Option<String>) -> Option<String> {
    let found = fields(text, value);
    if found.is_empty() {
        return None;
    }
    let mut out = text.to_owned();
    for (range, value) in found.into_iter().rev() {
        out.replace_range(range, &value);
    }
    Some(out)
}

fn fill_text(
    txn: &mut TransactionMut,
    text: &TextRef,
    value: &impl Fn(&str) -> Option<String>,
) -> usize {
    let mut at = 0;
    let mut edits = Vec::new();
    for part in text.diff(txn, |_| ()) {
        let attrs = part.attributes.map(|a| *a).unwrap_or_default();
        match &part.insert {
            Out::Any(Any::String(run)) => {
                for (range, new) in fields(run, value) {
                    edits.push((at + range.start, range.len(), new, attrs.clone()));
                }
                at += run.len();
            }
            Out::Any(embed) => {
                let source = InlineObject::latex(embed, Some(&attrs));
                if let Some(new) = source.and_then(|s| filled(&s, value)) {
                    edits.push((at, 0, new, attrs));
                }
                at += 1;
            }
            _ => at += 1,
        }
    }
    let count = edits.len();
    // Last first, so the earlier offsets stay true.
    for (at, len, new, attrs) in edits.into_iter().rev() {
        if len == 0 {
            set_formula(txn, text, at, &new, &read_marks(&attrs));
            continue;
        }
        text.remove_range(txn, at as u32, len as u32);
        if !new.is_empty() {
            text.insert_with_attributes(txn, at as u32, &new, attrs);
        }
    }
    count
}

impl Document {
    /// Puts `value(name)` in place of each `{name}` in text boxes, pages and flag labels, leaving a
    /// name without one as typed. Ignores element locks and stays out of undo history, like `edit_flags`.
    pub fn fill_fields(&mut self, value: impl Fn(&str) -> Option<String>) -> usize {
        let blocks = self.layers.iter().flat_map(|l| {
            let blocks = l.blocks.iter();
            blocks.filter_map(|b| Some((self.block_map(l.id, b.id)?, &b.kind)))
        });
        let mut found = Vec::new();
        let mut strings: Vec<(MapRef, &str, String)> = Vec::new();
        {
            let txn = self.doc.transact();
            for (map, kind) in blocks.collect::<Vec<_>>() {
                match kind {
                    BlockKind::Page(_) => texts(&txn, Out::YMap(map), &mut found),
                    BlockKind::Text { text, .. } => match map.get(&txn, "text") {
                        Some(Out::YText(rich)) => found.push(rich),
                        _ => strings.extend(filled(text, &value).map(|t| (map, "text", t))),
                    },
                    BlockKind::Flag { label, .. } => {
                        strings.extend(filled(label, &value).map(|t| (map, "label", t)))
                    }
                    _ => {}
                }
            }
        }
        let mut count = strings.len();
        {
            let mut txn = self.doc.transact_mut_with(UNTRACKED);
            for (map, key, new) in strings {
                if key == "text" {
                    map.insert(&mut txn, key, TextPrelim::new(new));
                } else {
                    map.insert(&mut txn, key, new);
                }
            }
            for text in found {
                count += fill_text(&mut txn, &text, &value);
            }
        }
        self.project_pending();
        count
    }
}
