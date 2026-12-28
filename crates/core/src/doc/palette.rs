use super::*;
use crate::node::NodeData;

/// Palette indices below this are the theme ink and the presets.
pub const FIRST_CUSTOM: u8 = 9;
const SLOTS: u8 = stroke::HIGHLIGHT - FIRST_CUSTOM;
const COLORS: &str = "colors";

pub(super) struct ColorEntry {
    map: MapRef,
    slot: u8,
    rgba: [u8; 4],
}

impl ColorEntry {
    pub(super) fn write(&self, txn: &mut TransactionMut) {
        let key = self.slot.to_string();
        self.map.insert(txn, key, Any::Buffer(self.rgba.into()));
    }
}

/// Where the probe for `rgba` starts: FNV-1a over its four bytes. Peers must agree on it.
fn home_slot(rgba: [u8; 4]) -> u8 {
    let hash = rgba.iter().fold(0x811c_9dc5u32, |h, &b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    (hash % u32::from(SLOTS)) as u8
}

fn entry(value: Out) -> Option<[u8; 4]> {
    match value {
        Out::Any(Any::Buffer(bytes)) => bytes.as_ref().try_into().ok(),
        _ => None,
    }
}

impl Document {
    fn color_map(&self, txn: &impl ReadTxn) -> Option<MapRef> {
        let Out::YMap(meta) = self.layer_records.get(txn, style::METADATA)? else {
            return None;
        };
        match meta.get(txn, COLORS)? {
            Out::YMap(colors) => Some(colors),
            _ => None,
        }
    }

    /// The document's custom colours in index order; malformed entries are left out.
    pub fn colors(&self) -> Vec<(u8, [u8; 4])> {
        let txn = self.doc.transact();
        let Some(map) = self.color_map(&txn) else {
            return Vec::new();
        };
        let mut colors: Vec<_> = map
            .iter(&txn)
            .filter_map(|(key, value)| {
                let index: u8 = key.parse().ok()?;
                (index.to_string() == key && (FIRST_CUSTOM..stroke::HIGHLIGHT).contains(&index))
                    .then_some((index, entry(value)?))
            })
            .collect();
        colors.sort_unstable_by_key(|c| c.0);
        colors
    }

    /// The index `rgba` has or would get. A full palette gives the nearest colour it holds, or 0.
    pub fn color_slot(&self, rgba: [u8; 4]) -> u8 {
        self.color_slot_beside(rgba, &[])
    }

    /// `color_slot` once `new` entries have been written.
    fn color_slot_beside(&self, rgba: [u8; 4], new: &[(u8, [u8; 4])]) -> u8 {
        let mut colors = self.colors();
        colors.extend_from_slice(new);
        if let Some(c) = colors.iter().find(|c| c.1 == rgba) {
            return c.0;
        }
        let txn = self.doc.transact();
        let map = self.color_map(&txn);
        let home = home_slot(rgba);
        // Any present key is taken, so a malformed or newer entry is never overwritten.
        let vacant = (0..SLOTS)
            .map(|i| FIRST_CUSTOM + (home + i) % SLOTS)
            .find(|slot| {
                !new.iter().any(|c| c.0 == *slot)
                    && map
                        .as_ref()
                        .is_none_or(|m| !m.contains_key(&txn, &slot.to_string()))
            });
        vacant.unwrap_or_else(|| {
            let distance = |other: [u8; 4]| -> u32 {
                rgba.iter()
                    .zip(other)
                    .map(|(&a, b)| u32::from(a.abs_diff(b)).pow(2))
                    .sum()
            };
            colors
                .iter()
                .min_by_key(|c| (distance(c.1), c.0))
                .map_or(0, |c| c.0)
        })
    }

    /// The index to author `rgba` with. The next write using it records the colour in the same
    /// transaction; nothing is stored until then.
    pub fn declare_color(&mut self, rgba: [u8; 4]) -> u8 {
        let slot = self.color_slot(rgba);
        self.declared_colors = vec![(slot, rgba)];
        slot
    }

    /// Call before opening the transaction that writes ink or an object coloured `color`.
    pub(super) fn color_entry(&mut self, color: u8) -> Option<ColorEntry> {
        let index = stroke::palette_index(color);
        let &(slot, rgba) = self.declared_colors.iter().find(|c| c.0 == index)?;
        self.new_color(slot, rgba)
    }

    /// The entries to write in the transaction that writes text coloured `colors`.
    pub(super) fn text_colors(
        &mut self,
        colors: impl IntoIterator<Item = u8>,
    ) -> Vec<ColorEntry> {
        let mut used: Vec<_> = colors.into_iter().collect();
        used.sort_unstable();
        used.dedup();
        used.into_iter()
            .filter_map(|c| self.color_entry(c))
            .collect()
    }

    pub(super) fn node_colors(&mut self, nodes: &[NodeData]) -> Vec<ColorEntry> {
        if self.declared_colors.is_empty() {
            return Vec::new();
        }
        let marks = nodes.iter().flat_map(NodeData::all_marks);
        self.text_colors(marks.filter_map(|m| m.extra().color))
    }

    /// Points pasted text at this document's palette; the next paste records what it added.
    pub fn adopt_node_colors(&mut self, nodes: &mut [NodeData], colors: &[(u8, [u8; 4])]) {
        let (mut slots, mut added) = (HashMap::new(), Vec::new());
        for &(from, rgba) in colors {
            let slot = self.color_slot_beside(rgba, &added);
            slots.insert(from, slot);
            added.push((slot, rgba));
        }
        for marks in nodes.iter_mut().flat_map(NodeData::all_marks_mut) {
            if let Some(from) = marks.extra().color {
                // A colour the source had lost showed as theme ink.
                let to = slots.get(&from).copied();
                let to = to.unwrap_or(if from < FIRST_CUSTOM { from } else { 0 });
                *marks = std::mem::take(marks).with(|e| e.color = Some(to));
            }
        }
        self.declared_colors = added;
    }

    /// Where another document's colours land here, and the entries to write with their first use.
    pub(super) fn adopt_colors(
        &mut self,
        colors: &[(u8, [u8; 4])],
    ) -> (HashMap<u8, u8>, Vec<ColorEntry>) {
        let (slots, entries) = self.adopt_each(colors.iter().map(|c| c.1));
        (colors.iter().map(|c| c.0).zip(slots).collect(), entries)
    }

    pub(super) fn adopt_each(
        &mut self,
        colors: impl Iterator<Item = [u8; 4]>,
    ) -> (Vec<u8>, Vec<ColorEntry>) {
        let (mut slots, mut new) = (Vec::new(), Vec::new());
        for rgba in colors {
            let slot = self.color_slot_beside(rgba, &new);
            slots.push(slot);
            if !new.iter().any(|c| c.0 == slot) {
                new.push((slot, rgba));
            }
        }
        let entries = new
            .into_iter()
            .filter_map(|(slot, rgba)| self.new_color(slot, rgba))
            .collect();
        (slots, entries)
    }

    /// `None` when the slot is a preset or already recorded.
    fn new_color(&mut self, slot: u8, rgba: [u8; 4]) -> Option<ColorEntry> {
        if slot < FIRST_CUSTOM {
            return None;
        }
        let map = {
            let txn = self.doc.transact();
            self.color_map(&txn)
        };
        let map = match map {
            Some(map) => map,
            None => {
                self.doc
                    .transact_mut_with(UNTRACKED)
                    .apply_update(Self::metadata_seed())
                    .ok()?;
                self.color_map(&self.doc.transact())?
            }
        };
        if map.contains_key(&self.doc.transact(), &slot.to_string()) {
            return None;
        }
        // Undoing the object must not uncolour a peer's ink, so entries are never taken back.
        if let Some(undo) = &mut self.undo {
            undo.protect(&map);
        }
        Some(ColorEntry { map, slot, rgba })
    }
}
