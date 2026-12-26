//! What saving and merging an open document need, as bytes so callers can move them between threads.
use yrs::{
    ReadTxn, StateVector, Transact, TransactionMut, updates::decoder::Decode,
    updates::encoder::Encode,
};

use super::{Document, Error, REMOTE};

impl Document {
    /// Calls `changed` after every transaction that wrote something other than a remote merge.
    pub fn watch_local(&mut self, changed: impl Fn() + Send + Sync + 'static) {
        self.watch("local-watch", move |_| changed());
    }

    /// Hands `send` the update of each such transaction, in order.
    pub fn watch_updates(&mut self, send: impl Fn(Vec<u8>) + Send + Sync + 'static) {
        self.watch("update-watch", move |txn| send(txn.encode_update_v1()));
    }

    fn watch(&mut self, key: &str, changed: impl Fn(&TransactionMut) + Send + Sync + 'static) {
        // Fails only during a transaction, which `&mut self` rules out.
        let _ = self.doc.observe_after_transaction(key, move |txn| {
            let remote = txn
                .origin()
                .is_some_and(|o| o.as_ref() == REMOTE.as_bytes());
            if !remote
                && (!txn.delete_set().is_empty() || txn.before_state() != txn.after_state())
            {
                changed(txn);
            }
        });
    }

    pub fn state_vector(&self) -> Vec<u8> {
        self.doc.transact().state_vector().encode_v1()
    }

    /// What a holder of `state` lacks; an empty `state` yields everything.
    pub fn update_since(&self, state: &[u8]) -> Vec<u8> {
        let state = StateVector::decode_v1(state).unwrap_or_default();
        self.doc.transact().encode_state_as_update_v1(&state)
    }

    /// The part of a stored snapshot missing from `state`, so merging it costs little.
    pub fn diff_snapshot(snapshot: &[u8], state: &[u8]) -> Result<Vec<u8>, Error> {
        Ok(yrs::diff_updates_v1(
            Self::snapshot_payload(snapshot)?,
            state,
        )?)
    }

    pub fn merge_updates(updates: &[Vec<u8>]) -> Result<Vec<u8>, Error> {
        Ok(yrs::merge_updates_v1(updates)?)
    }

    /// Merges an update that is already stored: it is neither undoable nor a local change.
    pub fn apply_remote(&mut self, update: &[u8]) -> Result<(), Error> {
        self.apply_update(update)
    }

    /// Whether an applied update is still waiting for something it builds on.
    pub(crate) fn has_pending(&self) -> bool {
        let txn = self.doc.transact();
        txn.store().pending_update().is_some() || txn.store().pending_ds().is_some()
    }
}
