use super::*;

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
                (FIRST_CUSTOM..stroke::HIGHLIGHT)
                    .contains(&index)
                    .then_some((index, entry(value)?))
            })
            .collect();
        colors.sort_unstable_by_key(|c| c.0);
        colors
    }

    /// The index `rgba` has or would get. A full palette gives the nearest colour it holds, or 0.
    pub fn color_slot(&self, rgba: [u8; 4]) -> u8 {
        let colors = self.colors();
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
                map.as_ref()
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
        self.declared_color = Some((slot, rgba));
        slot
    }

    /// Call before opening the transaction that writes ink or an object coloured `color`.
    pub(super) fn color_entry(&mut self, color: u8) -> Option<ColorEntry> {
        let (slot, rgba) = self.declared_color?;
        if stroke::palette_index(color) != slot || slot < FIRST_CUSTOM {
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
                    .transact_mut_with(REMOTE)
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
