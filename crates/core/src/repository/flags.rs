use std::{
    collections::{HashMap, HashSet},
    io,
};

use super::{Change, Repository, Storage, TYPE_DOC, content};
use crate::{
    block::BlockId,
    doc::{Document, FlagEdit},
};

pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Clone, Debug, PartialEq)]
pub struct NoteFlag {
    /// The canvas node holding the flag; duplicated canvases repeat block ids.
    pub canvas: String,
    pub id: BlockId,
    pub type_id: String,
    pub label: String,
}

impl<S: Storage> Repository<S> {
    /// Canvas content without its media, which flag edits neither read nor rewrite.
    fn read_canvas(&self, id: &str) -> io::Result<Option<Document>> {
        let is_canvas = self
            .get(id)
            .is_some_and(|n| n.system.is_none() && n.file_type.as_deref() == Some(TYPE_DOC));
        if !is_canvas {
            return Ok(None);
        }
        let Some(bytes) = self.s.read(&content(id))? else {
            return Ok(None);
        };
        Document::load(&bytes)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Flags in every saved canvas, one canvas in memory at a time; an unreadable one contributes none.
    pub fn list_flags(&self) -> Vec<NoteFlag> {
        let mut out = Vec::new();
        for node in self.nodes() {
            let Ok(Some(doc)) = self.read_canvas(&node.id) else {
                continue;
            };
            out.extend(doc.flag_blocks().map(|(id, type_id, label)| NoteFlag {
                canvas: node.id.clone(),
                id,
                type_id: type_id.to_owned(),
                label: label.to_owned(),
            }));
        }
        out
    }

    /// Edits flags addressed by canvas and block id in one commit, returning the update for each changed canvas.
    pub fn edit_flags(
        &mut self,
        targets: &HashMap<String, HashSet<BlockId>>,
        edit: &FlagEdit,
        now: u64,
    ) -> io::Result<Vec<(String, Vec<u8>)>> {
        let mut c = Change::default();
        let mut updates = Vec::new();
        for (canvas, ids) in targets {
            let Some(mut doc) = self.read_canvas(canvas)? else {
                continue;
            };
            let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
            let before = doc
                .session(Document::FORMAT)
                .map_err(invalid)?
                .state_vector();
            if doc.edit_flags(ids, edit) == 0 {
                continue;
            }
            let update = doc
                .session(Document::FORMAT)
                .map_err(invalid)?
                .update_since(&before);
            let node = self.live(canvas)?;
            self.stage_document(&mut c, node, &doc, now)?;
            updates.push((canvas.clone(), update));
        }
        if !updates.is_empty() {
            self.commit(c)?;
        }
        Ok(updates)
    }
}
