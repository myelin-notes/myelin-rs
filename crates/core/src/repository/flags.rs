use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fmt, io,
};

use super::{Change, Repository, Storage, TYPE_DOC, content, err};
use crate::{
    block::BlockId,
    doc::{Document, FlagEdit},
};

pub fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// A saved flag's place. Duplicated canvases repeat block ids, so an id alone is not enough.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FlagRef {
    pub canvas: String,
    pub id: BlockId,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NoteFlag {
    pub at: FlagRef,
    pub type_id: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlagListing {
    pub flags: Vec<NoteFlag>,
    /// Canvases that can't be read, so their flags are unknown.
    pub unread: Vec<String>,
}

/// Names the notes that stopped a change across notes before any of it was made.
#[derive(Debug)]
pub struct UnreadableNotes(pub Vec<String>);

impl fmt::Display for UnreadableNotes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unreadable notes: {}", self.0.join(", "))
    }
}

impl std::error::Error for UnreadableNotes {}

impl<S: Storage> Repository<S> {
    /// Canvas content without its media, which flag edits neither read nor rewrite.
    fn read_canvas(&self, id: &str) -> io::Result<Option<Document>> {
        let is_canvas = self
            .get(id)
            .is_some_and(|n| n.system.is_none() && n.file_type.as_deref() == Some(TYPE_DOC));
        if !is_canvas {
            return Ok(None);
        }
        let bytes = self
            .s
            .read(&content(id))?
            .ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        Document::load(&bytes)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    /// Flags in every saved canvas.
    pub fn list_flags(&self) -> FlagListing {
        self.flags_in(self.nodes().into_iter().map(|n| &*n.id))
    }

    /// Flags in the given nodes, one canvas in memory at a time.
    pub fn flags_in<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> FlagListing {
        let mut out = FlagListing::default();
        for id in ids {
            let doc = match self.read_canvas(id) {
                Ok(Some(doc)) => doc,
                Ok(None) => continue,
                Err(_) => {
                    out.unread.push(id.to_owned());
                    continue;
                }
            };
            let flags = doc.flag_blocks().map(|(block, type_id, label)| NoteFlag {
                at: FlagRef {
                    canvas: id.to_owned(),
                    id: block,
                },
                type_id: type_id.to_owned(),
                label: label.to_owned(),
            });
            out.flags.extend(flags);
        }
        out
    }

    /// Edits flags in one commit, returning the update for each changed canvas.
    /// Changes nothing if any of the canvases can't be read; the error then holds `UnreadableNotes`.
    pub fn edit_flags(
        &mut self,
        flags: &[FlagRef],
        edit: &FlagEdit,
        now: u64,
    ) -> io::Result<Vec<(String, Vec<u8>)>> {
        let mut targets: HashMap<&str, HashSet<BlockId>> = HashMap::new();
        for flag in flags {
            targets.entry(&flag.canvas).or_default().insert(flag.id);
        }
        let mut c = Change::default();
        let mut updates = Vec::new();
        let mut unread = BTreeSet::new();
        for (canvas, ids) in targets {
            let mut doc = match self.read_canvas(canvas) {
                Ok(Some(doc)) if unread.is_empty() => doc,
                Ok(_) => continue,
                Err(_) => {
                    unread.extend(self.get(canvas).map(|n| n.name.clone()));
                    continue;
                }
            };
            let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
            let before = doc
                .session(Document::FORMAT)
                .map_err(invalid)?
                .state_vector();
            if doc.edit_flags(&ids, edit) == 0 {
                continue;
            }
            let update = doc
                .session(Document::FORMAT)
                .map_err(invalid)?
                .update_since(&before);
            let node = self.live(canvas)?;
            self.stage_document(&mut c, node, &doc, now)?;
            updates.push((canvas.to_owned(), update));
        }
        if !unread.is_empty() {
            let names = UnreadableNotes(unread.into_iter().collect());
            return Err(io::Error::new(io::ErrorKind::InvalidData, names));
        }
        if !updates.is_empty() {
            self.commit(c)?;
        }
        Ok(updates)
    }
}
