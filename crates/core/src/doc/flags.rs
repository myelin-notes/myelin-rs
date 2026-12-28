use std::collections::HashSet;

use yrs::{Map, Transact};

use super::{Document, UNTRACKED};
use crate::block::{BlockId, BlockKind};

/// The three edits the flag list and type deletion make across canvases.
#[derive(Clone, Debug, PartialEq)]
pub enum FlagEdit {
    Remove,
    SetType(String),
    Rename(String),
}

impl Document {
    /// Flags on every layer, as (id, type id, label).
    pub fn flag_blocks(&self) -> impl Iterator<Item = (BlockId, &str, &str)> {
        self.layers
            .iter()
            .flat_map(|l| &l.blocks)
            .filter_map(|b| match &b.kind {
                BlockKind::Flag { type_id, label } => Some((b.id, &**type_id, &**label)),
                _ => None,
            })
    }

    /// Edits the listed flags, ignoring element locks (D81) and staying out of undo history.
    pub fn edit_flags(&mut self, ids: &HashSet<BlockId>, edit: &FlagEdit) -> usize {
        let targets: Vec<_> = self
            .flag_blocks()
            .map(|(id, ..)| id)
            .filter(|id| ids.contains(id))
            .collect();
        for &id in &targets {
            let (key, value) = match edit {
                FlagEdit::Remove => {
                    self.delete_blocks(&[id], UNTRACKED);
                    continue;
                }
                FlagEdit::SetType(v) => ("flagTypeId", v),
                FlagEdit::Rename(v) => ("label", v),
            };
            let Some(map) = self
                .find_block(id)
                .and_then(|(layer, _)| self.block_map(layer, id))
            else {
                continue;
            };
            map.insert(
                &mut self.doc.transact_mut_with(UNTRACKED),
                key,
                value.as_str(),
            );
        }
        self.project_pending();
        targets.len()
    }
}
