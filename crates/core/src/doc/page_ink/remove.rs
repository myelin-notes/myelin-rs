use super::*;

impl Document {
    /// `remove_ink` for many strokes, in one transaction and one projection.
    pub fn remove_inks(&mut self, inks: &[(BlockId, Id)]) {
        let txn = self.doc.transact();
        let mut rects = Default::default();
        let mut batch = Vec::new();
        for &(page, id) in inks {
            if self.registered_ink_visible_with(&txn, page, id, &mut rects)
                && !self.is_locked_with(&txn, &ElementHandle::Ink { page, id }, &mut rects)
            {
                batch.push(id);
            }
        }
        drop(txn);
        if !batch.is_empty() {
            let mut txn = self.doc.transact_mut_with(CUT);
            self.dead_page_inks(&mut txn, &batch);
            drop(txn);
            for id in &batch {
                self.origins.remove(id);
            }
            self.project_pending();
        }
    }
}
