use crate::block::{Block, Item, ItemContent, ItemPtr, Prelim};
use crate::branch::BranchPtr;
use crate::transaction::{ReadTxn, TransactionMut};
use crate::types::TypePtr;
use crate::{Out, ID};

/// Struct used for iterating over the sequence of item's values with respect to a potential
/// [Move] markers that may change their order.
#[derive(Debug, Clone)]
pub(crate) struct BlockIter {
    branch: BranchPtr,
    index: u32,
    rel: u32,
    next_item: Option<ItemPtr>,
    reached_end: bool,
}

impl BlockIter {
    pub fn new(branch: BranchPtr) -> Self {
        let next_item = branch.start;
        let reached_end = branch.start.is_none();
        BlockIter {
            branch,
            next_item,
            reached_end,
            index: 0,
            rel: 0,
        }
    }

    #[inline]
    pub fn rel(&self) -> u32 {
        self.rel
    }

    #[inline]
    pub fn finished(&self) -> bool {
        self.reached_end || self.index == self.branch.content_len
    }

    #[inline]
    pub fn next_item(&self) -> Option<ItemPtr> {
        self.next_item
    }

    pub fn left(&self) -> Option<ItemPtr> {
        if self.reached_end {
            self.next_item
        } else if let Some(item) = self.next_item.as_deref() {
            item.left
        } else {
            None
        }
    }

    pub fn right(&self) -> Option<ItemPtr> {
        if self.reached_end {
            None
        } else {
            self.next_item
        }
    }

    fn can_forward(&self, ptr: Option<ItemPtr>, len: u32) -> bool {
        if !self.reached_end {
            if len > 0 {
                return true;
            } else if let Some(item) = ptr.as_deref() {
                return !item.is_countable() || item.is_deleted() || self.reached_end;
            }
        }

        false
    }

    pub fn forward<T: ReadTxn>(&mut self, txn: &T, len: u32) {
        if !self.try_forward(txn, len) {
            panic!("Length exceeded")
        }
    }

    pub fn try_forward<T: ReadTxn>(&mut self, txn: &T, mut len: u32) -> bool {
        if len == 0 && self.next_item.is_none() {
            return true;
        }

        if self.index + len > self.branch.content_len() || self.next_item.is_none() {
            return false;
        }

        if self.index == 0 && self.rel == 0 && len == self.branch.content_len() {
            if let Some(tail) = self.tail(txn) {
                // Where the walk would stop: on the last item, including trailing deleted ones.
                self.next_item = Some(tail);
                self.index = len;
                self.reached_end = true;
                return true;
            }
        }

        let mut item = self.next_item;
        self.index += len;
        if self.rel != 0 {
            len += self.rel;
            self.rel = 0;
        }

        let encoding = txn.store().offset_kind;
        while self.can_forward(item, len) {
            if item.is_none() {
                return false;
            } else if let Some(i) = item.as_deref() {
                if i.is_countable() && !i.is_deleted() && len > 0 {
                    let item_len = i.content_len(encoding);
                    if item_len > len {
                        self.rel = len;
                        len = 0;
                        break;
                    } else {
                        len -= item_len;
                    }
                }
            }

            if self.reached_end {
                return false;
            }

            match item.as_deref() {
                Some(i) if i.right.is_some() => item = i.right,
                _ => self.reached_end = true, //TODO: we need to ensure to iterate further if this.currMoveEnd === null
            }
        }

        self.index -= len;
        self.next_item = item;
        true
    }

    /// The last item of this sequence, if the store remembers one of its items.
    fn tail<T: ReadTxn>(&self, txn: &T) -> Option<ItemPtr> {
        let store = txn.store();
        let mut item = store.blocks.get_item(&store.tail?)?;
        if item.parent != TypePtr::Branch(self.branch) || item.parent_sub.is_some() {
            return None;
        }
        while let Some(right) = item.right {
            item = right;
        }
        Some(item)
    }

    pub fn backward<T: ReadTxn>(&mut self, txn: &mut T, mut len: u32) {
        if self.index < len {
            panic!("Length exceeded");
        }
        self.index -= len;
        let encoding = txn.store().offset_kind;
        if self.reached_end {
            if let Some(next_item) = self.next_item.as_deref() {
                self.rel = if next_item.is_countable() && !next_item.is_deleted() {
                    next_item.content_len(encoding)
                } else {
                    0
                };
            }
        }
        if self.rel >= len {
            self.rel -= len;
            return;
        }
        let mut item = self.next_item;
        if let Some(i) = item.as_deref() {
            len += if i.is_countable() && !i.is_deleted() {
                i.content_len(encoding)
            } else {
                0
            };
            len -= self.rel;
        }
        self.rel = 0;
        while let Some(i) = item.as_deref() {
            if len == 0 {
                break;
            }

            if i.is_countable() && !i.is_deleted() {
                let item_len = i.content_len(encoding);
                if len < item_len {
                    self.rel = item_len - len;
                    len = 0;
                } else {
                    len -= item_len;
                }
                if len == 0 {
                    break;
                }
            }

            item = if let Some(i) = item.as_deref() {
                i.left
            } else {
                None
            };
        }
        self.next_item = item;
    }

    pub fn delete(&mut self, txn: &mut TransactionMut, mut len: u32) {
        let mut item = self.next_item;
        if self.index + len > self.branch.content_len() {
            panic!("Length exceeded");
        }

        let encoding = txn.store().offset_kind;
        let mut i: &Item;
        while len > 0 {
            while let Some(block) = item.as_deref() {
                i = block;
                if !i.is_deleted() && i.is_countable() && !self.reached_end && len > 0 {
                    if self.rel > 0 {
                        let mut id = i.id.clone();
                        id.clock += self.rel;
                        let store = txn.store_mut();
                        item = store
                            .blocks
                            .get_item_clean_start(&id)
                            .map(|s| store.materialize(s));
                        i = item.as_deref().unwrap();
                        self.rel = 0;
                    }
                    if len < i.content_len(encoding) {
                        let mut id = i.id.clone();
                        id.clock += len;
                        let store = txn.store_mut();
                        store
                            .blocks
                            .get_item_clean_start(&id)
                            .map(|s| store.materialize(s));
                    }
                    len -= i.content_len(encoding);
                    txn.delete(item.unwrap());
                    if i.right.is_some() {
                        item = i.right;
                    } else {
                        self.reached_end = true;
                    }
                } else {
                    break;
                }
            }
            if len > 0 {
                self.next_item = item;
                if self.try_forward(txn, 0) {
                    item = self.next_item;
                } else {
                    panic!("Block iter couldn't move forward");
                }
            }
        }
        self.next_item = item;
    }

    pub(crate) fn slice<T: ReadTxn>(&mut self, txn: &T, buf: &mut [Out]) -> u32 {
        let mut len = buf.len() as u32;
        if self.index + len > self.branch.content_len() {
            return 0;
        }
        self.index += len;
        let mut next_item = self.next_item;
        let encoding = txn.store().offset_kind;
        let mut read = 0u32;
        while len > 0 {
            if !self.reached_end {
                while let Some(item) = next_item {
                    if item.is_countable() && !self.reached_end && len > 0 {
                        if !item.is_deleted() {
                            // we're iterating inside of a block
                            let r = item
                                .content
                                .read(self.rel as usize, &mut buf[read as usize..])
                                as u32;
                            read += r;
                            len -= r;
                            // Text content in an array yields fewer values than its length,
                            // so a read of nothing must still move on.
                            if r == 0 || self.rel + r == item.content_len(encoding) {
                                self.rel = 0;
                            } else {
                                self.rel += r;
                                continue; // do not iterate to item.right
                            }
                        }

                        if item.right.is_some() {
                            next_item = item.right;
                        } else {
                            self.reached_end = true;
                        }
                    } else {
                        break;
                    }
                }
                if !self.reached_end && len > 0 {
                    // always set nextItem before any method call
                    self.next_item = next_item;
                    if !self.try_forward(txn, 0) || self.next_item.is_none() {
                        return read;
                    }
                    next_item = self.next_item;
                }
            } else {
                // reached end and move stack is empty
                next_item = None;
                break;
            }
        }
        self.next_item = next_item;
        self.index -= len;
        read
    }

    fn split_rel(&mut self, txn: &mut TransactionMut) {
        if self.rel > 0 {
            if let Some(ptr) = self.next_item {
                let mut item_id = ptr.id().clone();
                item_id.clock += self.rel;
                let store = txn.store_mut();
                self.next_item = store
                    .blocks
                    .get_item_clean_start(&item_id)
                    .map(|s| store.materialize(s));
                self.rel = 0;
            }
        }
    }

    pub(crate) fn read_value<T: ReadTxn>(&mut self, txn: &T) -> Option<Out> {
        let mut buf = [Out::default()];
        if self.slice(txn, &mut buf) != 0 {
            Some(std::mem::replace(&mut buf[0], Out::default()))
        } else {
            None
        }
    }

    pub fn insert_contents<V: Prelim>(
        &mut self,
        txn: &mut TransactionMut,
        value: V,
    ) -> Option<ItemPtr> {
        self.split_rel(txn);
        let id = {
            let store = txn.store();
            let client_id = store.client_id;
            let clock = store.blocks.get_clock(&client_id);
            ID::new(client_id, clock)
        };
        let parent = TypePtr::Branch(self.branch);
        let right = self.right();
        let left = self.left();
        let (mut content, remainder) = value.into_content(txn);
        let inner_ref = if let ItemContent::Type(inner_ref) = &mut content {
            Some(BranchPtr::from(inner_ref))
        } else {
            None
        };
        let block = Item::new(
            id,
            left,
            left.map(|ptr| ptr.last_id()),
            right,
            right.map(|r| *r.id()),
            parent,
            None,
            content,
        )?;
        let block_ptr = txn.integrate_item(block, 0);

        if let Some(remainder) = remainder {
            remainder.integrate(txn, inner_ref.unwrap().into())
        }

        if let Some(item) = right.as_deref() {
            self.next_item = item.right;
        } else {
            self.next_item = left;
            self.reached_end = true;
            // Short sequences are cheap to walk and must not evict a long one.
            if self.branch.content_len() > 32 {
                txn.store_mut().tail = Some(id);
            }
        }

        block_ptr
    }

    pub fn values<'a, 'txn, T: ReadTxn>(
        &'a mut self,
        txn: &'txn mut TransactionMut<'txn>,
    ) -> Values<'a, 'txn> {
        Values::new(self, txn)
    }
}

pub struct Values<'a, 'txn> {
    iter: &'a mut BlockIter,
    txn: &'txn mut TransactionMut<'txn>,
}

impl<'a, 'txn> Values<'a, 'txn> {
    fn new(iter: &'a mut BlockIter, txn: &'txn mut TransactionMut<'txn>) -> Self {
        Values { iter, txn }
    }
}

impl<'a, 'txn> Iterator for Values<'a, 'txn> {
    type Item = Out;

    fn next(&mut self) -> Option<Self::Item> {
        if self.iter.reached_end || self.iter.index == self.iter.branch.content_len() {
            None
        } else {
            let mut buf = [Out::default()];
            if self.iter.slice(self.txn, &mut buf) != 0 {
                Some(std::mem::replace(&mut buf[0], Out::default()))
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod test {
    use crate::updates::decoder::Decode;
    use crate::{
        Array, ArrayPrelim, ArrayRef, Doc, Map, ReadTxn, StateVector, Transact, Update, WriteTxn,
    };
    use crate::undo::{Options, UndoManager};

    fn arrays(txn: &impl ReadTxn) -> Vec<ArrayRef> {
        let map = txn.get_map("m").unwrap();
        ["a", "b"]
            .iter()
            .map(|k| map.get(txn, k).unwrap().cast::<ArrayRef>().unwrap())
            .collect()
    }

    /// An end insert that jumps to the remembered tail gets the same origins as one that walks.
    #[test]
    fn the_tail_hint_changes_no_update() {
        let mut rng = fastrand::Rng::with_seed(7);
        for round in 0..200 {
            // Half the rounds undo, which needs GC off; the other half collect.
            let with_undo = round % 2 == 0;
            let docs = [(); 2].map(|_| {
                let mut options = crate::Options::with_client_id(crate::block::ClientID::new(1));
                options.skip_gc = with_undo;
                Doc::with_options(options)
            });
            let peer = Doc::with_client_id(2);
            let diff = |from: &Doc, to: &Doc| {
                let sv = to.transact().state_vector();
                Update::decode_v1(&from.transact().encode_state_as_update_v1(&sv)).unwrap()
            };
            {
                let mut txn = peer.transact_mut();
                let map = txn.get_or_insert_map("m");
                for key in ["a", "b"] {
                    map.insert(&mut txn, key, ArrayPrelim::from(vec![0; 40]));
                }
            }
            let remote = |doc: &Doc| {
                let update = diff(&peer, doc);
                doc.transact_mut_with("peer").apply_update(update).unwrap();
            };
            docs.each_ref().map(remote);
            let mut undo = docs.each_ref().map(|doc| {
                let mut undo = UndoManager::<()>::with_options(Options {
                    capture_timeout_millis: 0,
                    ..Options::default()
                });
                if with_undo {
                    let scope = doc.get_or_insert_map("m");
                    undo.expand_scope(doc, &scope);
                }
                undo
            });
            let mut hinted = false;
            for step in 0..300 {
                // Undoing several items at once picks their ids in hash order, so undo rounds
                // only make single-item changes.
                let op = match rng.u8(0..14) {
                    7 | 8 if with_undo => 0,
                    op => op,
                };
                let (which, at, seed) = (rng.usize(0..2), rng.u32(..), rng.u64(..));
                for (d, doc) in docs.iter().enumerate() {
                    if d == 1 {
                        doc.transact_mut().store_mut().tail = None;
                    }
                    if op >= 12 {
                        if op == 12 {
                            undo[d].undo_blocking();
                        } else {
                            undo[d].redo_blocking();
                        }
                        continue;
                    }
                    let mut txn = doc.transact_mut();
                    let array = arrays(&txn)[which].clone();
                    let len = array.len(&txn);
                    match op {
                        0..=4 => {
                            array.push_back(&mut txn, step);
                        }
                        5 => {
                            array.insert(&mut txn, at % (len + 1), step);
                        }
                        // Trailing and inner deletions, then GC on commit.
                        6 if len > 0 => array.remove(&mut txn, len - 1),
                        7 if len > 3 => {
                            let from = at % (len - 3);
                            array.remove_range(&mut txn, from, 3);
                        }
                        // The array the hint points into goes away.
                        8 if seed % 16 == 0 => {
                            let map = txn.get_map("m").unwrap();
                            let key = ["a", "b"][which];
                            map.insert(&mut txn, key, ArrayPrelim::from(vec![step; 40]));
                        }
                        _ => {}
                    }
                }
                hinted |= docs[0].transact().store().tail.is_some();
                if (9..12).contains(&op) {
                    let update = diff(&docs[0], &peer);
                    peer.transact_mut().apply_update(update).unwrap();
                    {
                        let mut txn = peer.transact_mut();
                        let array = arrays(&txn)[which].clone();
                        let len = array.len(&txn);
                        match op {
                            9 => {
                                array.push_back(&mut txn, step);
                            }
                            10 => {
                                array.insert(&mut txn, at % (len + 1), step);
                            }
                            _ if len > 0 => array.remove(&mut txn, at % len),
                            _ => {}
                        }
                    }
                    docs.each_ref().map(remote);
                }
                let [a, b] = docs.each_ref().map(|doc| {
                    doc.transact()
                        .encode_state_as_update_v1(&StateVector::default())
                });
                assert_eq!(a, b, "round {round} step {step} op {op}");
            }
            assert!(hinted);
        }
    }
}
