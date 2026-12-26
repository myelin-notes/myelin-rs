use serde::Serialize;
use yrs::{
    Array, Doc, OffsetKind, Options, Out, ReadTxn, StateVector, Transact, Transaction, Update,
    updates::{
        decoder::{Decode, Decoder, DecoderV1},
        encoder::Encode,
    },
};

pub(crate) const ELEMENTS: &str = "elements";
pub(crate) const STYLE: &str = "canvasStyle";
pub(crate) const FRAGMENT: &str = "pf-";

/// Why a document was not converted. Nothing was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Refused {
    /// The file is not there, which is not the same as empty.
    Missing,
    AlreadyMigrated,
    /// A version 1 file with legacy edits still waiting beside it.
    Mixed,
    /// A Myelin header with another version.
    UnsupportedVersion,
    /// Not a complete document, or a version 1 document that does not load.
    Damaged,
    /// It waits for updates that are not in the input.
    Incomplete,
    /// Written by an early Rust build, without a header.
    Unmarked,
    /// A root no Tauri release writes.
    UnknownContent,
    /// From before elements had UUIDs; no current Tauri app opens it.
    WithoutIds,
}

/// A decoded Tauri document. Nothing in it is changed.
pub struct Legacy {
    doc: Doc,
}

/// Identifies the history a document holds, however its file is encoded.
#[derive(Clone, Debug, PartialEq)]
pub struct Revision(yrs::Snapshot);

impl Revision {
    /// For storing; equal histories may encode differently, so compare decoded values.
    pub fn encode(&self) -> Vec<u8> {
        self.0.encode_v1()
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        yrs::Snapshot::decode_v1(bytes).ok().map(Self)
    }
}

fn decode(bytes: &[u8]) -> Result<Update, Refused> {
    let mut decoder = DecoderV1::from(bytes);
    let update = Update::decode(&mut decoder).map_err(|_| Refused::Damaged)?;
    // yjs and yrs ignore what follows, so 16 zero bytes would load as an empty canvas.
    match decoder.read_to_end() {
        Ok([]) => Ok(update),
        _ => Err(Refused::Damaged),
    }
}

impl Legacy {
    /// `base` is the stored file, `updates` the edits not yet folded into it, in any order.
    pub fn open(base: Option<&[u8]>, updates: &[impl AsRef<[u8]>]) -> Result<Self, Refused> {
        let base = base.ok_or(Refused::Missing)?;
        const MAGIC: &[u8] = b"MYELIN";
        if let Some(rest) = base.strip_prefix(MAGIC) {
            return Err(match rest {
                [1, 1, ..] if !updates.is_empty() => Refused::Mixed,
                [1, 1, ..] if myelin_core::doc::Document::load(base).is_ok() => {
                    Refused::AlreadyMigrated
                }
                [1, 1, ..] | [] | [_] => Refused::Damaged,
                _ => Refused::UnsupportedVersion,
            });
        }
        // Tauri stores positions in text as UTF-16 offsets.
        let doc = Doc::with_options(Options {
            offset_kind: OffsetKind::Utf16,
            ..Options::default()
        });
        {
            let mut txn = doc.transact_mut();
            // A new file is empty until its first edits are folded in, and Tauri skips empty updates.
            let updates = updates.iter().map(|u| u.as_ref());
            for bytes in [base].into_iter().chain(updates).filter(|b| !b.is_empty()) {
                txn.apply_update(decode(bytes)?)
                    .map_err(|_| Refused::Damaged)?;
            }
        }
        let names: Vec<String> = {
            let txn = doc.transact();
            let store = txn.store();
            if store.pending_update().is_some()
                || store.pending_ds().is_some()
                || store.has_gaps()
            {
                return Err(Refused::Incomplete);
            }
            txn.root_refs().map(|(name, _)| name.to_owned()).collect()
        };
        let legacy = |n: &String| {
            [ELEMENTS, STYLE, "meta"].contains(&n.as_str()) || n.starts_with(FRAGMENT)
        };
        let rust = |n: &String| {
            ["layers", "layerOrder", "buckets", "destinations"].contains(&n.as_str())
        };
        if !names.iter().all(legacy) {
            return Err(if names.iter().all(rust) {
                Refused::Unmarked
            } else {
                Refused::UnknownContent
            });
        }
        doc.get_or_insert_array(ELEMENTS);
        doc.get_or_insert_map(STYLE);
        for name in names.iter().filter(|n| n.starts_with(FRAGMENT)) {
            doc.get_or_insert_xml_fragment(name.as_str());
        }
        {
            use yrs::Map;
            let txn = doc.transact();
            // A root can be read as either type, and only the wrong one is empty.
            let keyed = txn.get_map(ELEMENTS).is_some_and(|m| m.len(&txn) > 0);
            let listed = txn.get_array(STYLE).is_some_and(|a| a.len(&txn) > 0);
            if keyed || listed {
                return Err(Refused::UnknownContent);
            }
        }
        let legacy = Self { doc };
        if legacy.without_ids() {
            return Err(Refused::WithoutIds);
        }
        Ok(legacy)
    }

    fn without_ids(&self) -> bool {
        use yrs::Map;
        let txn = self.read();
        let elements = txn.get_array(ELEMENTS).unwrap();
        elements.iter(&txn).any(|value| {
            matches!(value, Out::YMap(e)
                if !e.contains_key(&txn, "uuid") && e.contains_key(&txn, "index"))
        })
    }

    pub(crate) fn read(&self) -> Transaction<'_> {
        self.doc.transact()
    }

    pub(crate) fn count(&self) -> usize {
        let txn = self.read();
        txn.get_array(ELEMENTS).unwrap().len(&txn) as usize
    }

    pub fn revision(&self) -> Revision {
        Revision(self.read().snapshot())
    }

    /// The whole document in one update.
    pub fn encode(&self) -> Vec<u8> {
        self.read()
            .encode_state_as_update_v1(&StateVector::default())
    }
}
