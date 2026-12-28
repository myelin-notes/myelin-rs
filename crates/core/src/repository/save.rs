//! Saving an open document by merging its edits into what is stored.
use std::{collections::HashSet, io, sync::Arc};

use serde_json::{Value, json};

use super::{
    CAPTURED, Change, Node, RECOVERED_EDITS, Repository, SRC_REV, Storage, content, err,
    manifest::Manifest, outbox::Op, read_json, refs, storage::JOURNAL,
};
use crate::{
    block::{BlobId, sha256_hex},
    doc::{Document, Lineage, Relation},
};

const VERSION_INTERVAL_MS: u64 = 10 * 60 * 1000;
const MAX_VERSIONS: usize = 32;

fn invalid(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// A stored document and the media it cites.
pub type Snapshot = (Vec<u8>, Vec<Arc<[u8]>>);

#[derive(Debug, Default)]
pub struct Saved {
    /// False when storage already held all of it.
    pub changed: bool,
    /// The given media that is now stored.
    pub media: Vec<BlobId>,
    /// Nothing was written: storage no longer holds what the update builds on, so the caller
    /// has to send everything instead.
    pub incomplete: bool,
    /// The note now holds an unrelated document, so the open copy was stored as this new note.
    pub kept: Option<String>,
}

impl<S: Storage> Repository<S> {
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Finishes a commit that failed part way and reloads, so later commits are accepted again.
    pub fn recover(&mut self) -> io::Result<()> {
        if self.s.read(JOURNAL)?.is_none() {
            return Ok(());
        }
        self.s.recover()?;
        self.manifest = Manifest::load(&self.s)?;
        self.outbox = read_json::<Vec<Op>, _>(&self.s, super::OUTBOX)?.unwrap_or_default();
        self.sync = read_json(&self.s, super::SYNC)?.unwrap_or_default();
        self.recovered = true;
        Ok(())
    }

    /// Whether `recover` reloaded since this was last asked.
    pub fn take_recovered(&mut self) -> bool {
        std::mem::take(&mut self.recovered)
    }

    /// Merges `update` into the stored document, keeping whatever sync wrote meanwhile, and stores
    /// any new media it cites in the same commit. `open` is of the document the update comes
    /// from.
    pub fn save_update(
        &mut self,
        id: &str,
        update: &[u8],
        open: &Lineage,
        media: &[Arc<[u8]>],
        now: u64,
    ) -> io::Result<Saved> {
        self.recover()?;
        let node = self.live(id)?;
        let stored = self.s.read(&content(id))?;
        let mut doc = match &stored {
            Some(bytes) => Document::load(bytes).map_err(invalid)?,
            None => Document::new(),
        };
        if doc.lineage().relation(open) != Relation::Same {
            return self.keep_apart(node, update, open, media, now);
        }
        doc.apply_remote(update).map_err(invalid)?;
        if doc.has_pending() {
            return Ok(Saved {
                incomplete: true,
                ..Saved::default()
            });
        }
        let given: Vec<BlobId> = media.iter().map(|m| doc.blobs.insert(m.clone())).collect();
        let bytes = doc.encode();
        let cited = refs(&bytes)?;
        let media = given.into_iter().filter(|b| cited.contains(&**b)).collect();
        let changed = stored.as_ref() != Some(&bytes);
        if changed {
            let mut c = Change::default();
            self.stage_document(&mut c, node, &doc, now)?;
            self.commit(c)?;
        }
        Ok(Saved {
            changed,
            media,
            ..Saved::default()
        })
    }

    /// Stores an open copy of `node`, which holds another document by now, as a note of its own.
    fn keep_apart(
        &mut self,
        node: Node,
        update: &[u8],
        open: &Lineage,
        media: &[Arc<[u8]>],
        now: u64,
    ) -> io::Result<Saved> {
        let mut copy = Document::new();
        copy.apply_remote(update).map_err(invalid)?;
        if copy.has_pending() || !copy.lineage().covers(open) {
            return Ok(Saved {
                incomplete: true,
                ..Saved::default()
            });
        }
        for bytes in media {
            copy.blobs.insert(bytes.clone());
        }
        let name = format!("{}{RECOVERED_EDITS}", node.name);
        let kept = self.create_document(&name, node.parent_id.as_deref(), &copy, now)?;
        Ok(Saved {
            changed: true,
            kept: Some(kept.id),
            ..Saved::default()
        })
    }

    /// A document's stored bytes and the media it cites that the caller doesn't already `have`.
    pub fn read_document(&self, id: &str, have: &HashSet<BlobId>) -> io::Result<Snapshot> {
        self.live(id)?;
        let bytes = self
            .s
            .read(&content(id))?
            .ok_or_else(|| err(io::ErrorKind::NotFound, "no content"))?;
        // Missing or corrupt media leaves its element broken, as in `load_document`.
        let media = refs(&bytes)?
            .into_iter()
            .filter(|r| !have.contains(r.as_str()))
            .filter_map(|r| self.read_media(&r).ok().flatten())
            .collect();
        Ok((bytes, media))
    }

    /// The legacy app's rule: a version ten minutes after the last one, never of content already
    /// kept, and at most 32 per file.
    pub fn capture_version_if_due(&mut self, id: &str, now: u64) -> io::Result<Option<Node>> {
        if self.live(id)?.system.is_some() {
            return Ok(None);
        }
        let versions = self.versions(id);
        let captured = |v: &Node| v.system(CAPTURED).and_then(Value::as_u64).unwrap_or(0);
        if versions
            .first()
            .is_some_and(|v| now.saturating_sub(captured(v)) < VERSION_INTERVAL_MS)
        {
            return Ok(None);
        }
        let Some(bytes) = self.s.read(&content(id))? else {
            return Ok(None);
        };
        let revision = json!(sha256_hex(&bytes));
        if versions
            .iter()
            .any(|v| v.system(SRC_REV) == Some(&revision))
        {
            return Ok(None);
        }
        let mut c = Change::default();
        let version = self.capture_into(&mut c, id, now)?;
        let expired: Vec<&str> = versions
            .iter()
            .skip(MAX_VERSIONS - 1)
            .map(|v| v.id.as_str())
            .collect();
        self.delete_into(&mut c, &expired);
        self.commit(c)?;
        Ok(version)
    }
}
