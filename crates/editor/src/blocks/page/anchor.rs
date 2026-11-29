use myelin_core::{anchor::Slot, block::Id};

use super::layout::{Gap, Laid};

/// The flow gaps of the slots that make space, in slot order.
pub fn gaps(slots: &[Slot]) -> Vec<Gap> {
    slots.iter().filter_map(|s| Some(Gap { offset: s.offset, h: s.gap? })).collect()
}

impl Laid {
    /// Frame y of the top of the line holding source byte `off`.
    pub fn line_top(&self, off: usize) -> f32 {
        self.caret(off, false).map_or(0.0, |c| c.y)
    }
}

/// Frame-local origin of each slot's coordinates: x 0, y at its gap or at the line it hangs from.
pub fn origins(slots: &[Slot], laid: &Laid) -> Vec<(Id, [f32; 2])> {
    let mut gaps = laid.gaps.iter();
    slots.iter().map(|s| (s.id, [0.0, if s.gap.is_some() { gaps.next().copied().unwrap_or(0.0) } else { laid.line_top(s.offset) }])).collect()
}
