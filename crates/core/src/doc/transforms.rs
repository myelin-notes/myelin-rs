use super::*;
use crate::transform::{self, Transform};

impl Document {
    /// Changes only supplied affine fields. Each field merges independently.
    pub fn edit_block_transform(
        &mut self,
        id: BlockId,
        translation: Option<[f32; 2]>,
        scale: Option<[f32; 2]>,
        radians: Option<f32>,
    ) -> bool {
        if self.is_locked(&ElementHandle::Block(id)) {
            return false;
        }
        let Some((layer, block)) = self.find_block(id) else {
            return false;
        };
        let old = block.transform;
        let Some(value) = Transform::new(
            translation.unwrap_or_else(|| old.translation()),
            scale.unwrap_or_else(|| old.scale()),
            radians.unwrap_or_else(|| old.radians()),
        ) else {
            return false;
        };
        if value == old {
            return false;
        }
        let Some(record) = self.block_map(layer, id) else {
            return false;
        };
        let mut txn = self.doc.transact_mut_with(CUT);
        let mut write = |field, value| {
            if let Some(value) = value {
                record.insert(&mut txn, field, value);
            } else {
                record.remove(&mut txn, field);
            }
        };
        if old.translation() != value.translation() {
            write(
                transform::TRANSLATION,
                (value.translation() != [0.; 2]).then(|| transform::pair(value.translation())),
            );
        }
        if old.scale() != value.scale() {
            write(
                transform::SCALE,
                (value.scale() != [1.; 2]).then(|| transform::pair(value.scale())),
            );
        }
        if old.radians() != value.radians() {
            write(
                transform::ROTATION,
                (value.radians() != 0.).then(|| Any::from(f64::from(value.radians()))),
            );
        }
        drop(txn);
        self.project_pending();
        self.relocate();
        true
    }
}
