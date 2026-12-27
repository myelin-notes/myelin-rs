//! Tells apart the copies of a note that must not be merged.
use std::cmp::Ordering;

use uuid::Uuid;
use yrs::{
    Any, Map, Out, ReadTxn, StateVector, Transact, updates::decoder::Decode,
    updates::encoder::Encode,
};

use super::{Document, Error, UNTRACKED, style::METADATA};

const RESTORED: &str = "restored";
const RESTORE_BYTES: usize = 20;

/// Which copy of a note a document is, and what it has seen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lineage {
    /// How many restores led here, and an ID that decides between two made at once.
    restored: Option<(u32, [u8; 16])>,
    seen: StateVector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    /// Merging keeps one copy of what the two share.
    Same,
    /// Made separately, as when each device converted the note. Merging would show it twice.
    Unrelated,
    /// Restored from a version since, so it takes the place of the other.
    Newer,
    Older,
}

impl Lineage {
    /// What this copy is to `other`.
    pub fn relation(&self, other: &Lineage) -> Relation {
        match self.restored.cmp(&other.restored) {
            Ordering::Greater => Relation::Newer,
            Ordering::Less => Relation::Older,
            Ordering::Equal if self.shares_writer(other) => Relation::Same,
            Ordering::Equal => Relation::Unrelated,
        }
    }

    // Client 0 writes the same metadata into every document. Clock 0 is left by an update that is
    // still waiting for others.
    fn shares_writer(&self, other: &Lineage) -> bool {
        let writers = |l: &Lineage| -> std::collections::HashSet<_> {
            let written = l
                .seen
                .iter()
                .filter(|(c, clock)| c.get() != 0 && **clock != 0);
            written.map(|(client, _)| *client).collect()
        };
        let (ours, theirs) = (writers(self), writers(other));
        ours.is_empty() || theirs.is_empty() || !ours.is_disjoint(&theirs)
    }

    /// Whether it has everything `other` has seen.
    pub fn covers(&self, other: &Lineage) -> bool {
        let mut theirs = other.seen.iter();
        theirs.all(|(client, clock)| self.seen.get(client) >= *clock)
    }

    pub fn state_vector(&self) -> Vec<u8> {
        self.seen.encode_v1()
    }

    pub fn encode(&self) -> Vec<u8> {
        let restored = self.restored.map_or([0; RESTORE_BYTES], restore_bytes);
        [restored.as_slice(), &self.state_vector()].concat()
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let (restored, seen) = bytes
            .split_at_checked(RESTORE_BYTES)
            .ok_or(yrs::encoding::read::Error::EndOfBuffer(RESTORE_BYTES))?;
        Ok(Self {
            restored: read_restore(restored),
            seen: StateVector::decode_v1(seen)?,
        })
    }
}

fn restore_bytes((count, id): (u32, [u8; 16])) -> [u8; RESTORE_BYTES] {
    let mut bytes = [0; RESTORE_BYTES];
    bytes[..4].copy_from_slice(&count.to_le_bytes());
    bytes[4..].copy_from_slice(&id);
    bytes
}

/// `None` for anything that is no restore, a count of zero included.
fn read_restore(bytes: &[u8]) -> Option<(u32, [u8; 16])> {
    let (count, id) = bytes.split_first_chunk::<4>()?;
    let count = u32::from_le_bytes(*count);
    Some((count, id.try_into().ok()?)).filter(|_| count > 0)
}

impl Document {
    pub fn lineage(&self) -> Lineage {
        let txn = self.doc.transact();
        let restored = match self.layer_records.get(&txn, METADATA) {
            Some(Out::YMap(meta)) => match meta.get(&txn, RESTORED) {
                Some(Out::Any(Any::Buffer(bytes))) => read_restore(&bytes),
                _ => None,
            },
            _ => None,
        };
        Lineage {
            restored,
            seen: txn.state_vector(),
        }
    }

    /// Makes this document, read from a version, take the place of the copy at `current` everywhere.
    pub fn restore_over(&mut self, current: &Lineage) -> Result<(), Error> {
        let restores = |l: &Lineage| l.restored.map_or(0, |(count, _)| count);
        let count = restores(current).max(restores(&self.lineage()));
        let marker = restore_bytes((count.saturating_add(1), *Uuid::new_v4().as_bytes()));
        let mut txn = self.doc.transact_mut_with(UNTRACKED);
        if !matches!(self.layer_records.get(&txn, METADATA), Some(Out::YMap(_))) {
            txn.apply_update(Self::metadata_seed())?;
        }
        if let Some(Out::YMap(meta)) = self.layer_records.get(&txn, METADATA) {
            meta.insert(&mut txn, RESTORED, Any::Buffer(marker.into()));
        }
        drop(txn);
        self.project_pending();
        Ok(())
    }
}
