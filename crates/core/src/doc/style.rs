use super::*;

pub(super) const METADATA: &str = "_metadata";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasPattern {
    Grid,
    Dots,
    Lines,
    Blank,
    Image,
}

impl CanvasPattern {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "grid" => Some(Self::Grid),
            "dots" => Some(Self::Dots),
            "lines" => Some(Self::Lines),
            "blank" => Some(Self::Blank),
            "image" => Some(Self::Image),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::Dots => "dots",
            Self::Lines => "lines",
            Self::Blank => "blank",
            Self::Image => "image",
        }
    }

    fn wire(self) -> Any {
        Any::from(self.name())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasColorMode {
    Theme,
    Custom,
}

impl CanvasColorMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "theme" => Some(Self::Theme),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Custom => "custom",
        }
    }

    fn wire(self) -> Any {
        Any::from(self.name())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CanvasTile {
    pub blob: block::BlobId,
    pub world_size: [f32; 2],
}

impl CanvasTile {
    fn read(value: &Any) -> Option<Option<Self>> {
        match value {
            Any::Null => Some(None),
            Any::Array(fields) => {
                let [Any::Buffer(bytes), Any::Number(width), Any::Number(height)] =
                    fields.as_ref()
                else {
                    return None;
                };
                Some(Some(Self {
                    blob: block::media_digest(bytes)?.into(),
                    world_size: [
                        Self::dimension(width.as_f64()? as f32)?,
                        Self::dimension(height.as_f64()? as f32)?,
                    ],
                }))
            }
            _ => None,
        }
    }

    fn dimension(value: f32) -> Option<f32> {
        (value > 0. && value <= 256.).then_some(value)
    }

    fn wire(self) -> Option<Any> {
        let [width, height] = self.world_size;
        Some(Any::from(vec![
            block::media_reference(&self.blob)?,
            Any::from(Self::dimension(width)?),
            Any::from(Self::dimension(height)?),
        ]))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CanvasStyle {
    pub pattern: Option<CanvasPattern>,
    pub background_mode: Option<CanvasColorMode>,
    pub background: Option<String>,
    pub pattern_mode: Option<CanvasColorMode>,
    pub pattern_color: Option<String>,
    /// Outer None inherits device settings. Some(None) clears the inherited tile.
    pub tile: Option<Option<CanvasTile>>,
}

pub enum CanvasStyleEdit {
    Pattern(Option<CanvasPattern>),
    BackgroundMode(Option<CanvasColorMode>),
    Background(Option<String>),
    PatternMode(Option<CanvasColorMode>),
    PatternColor(Option<String>),
    Tile(Option<Option<CanvasTile>>),
}

impl CanvasStyleEdit {
    /// Returns every field to inherited.
    pub const CLEAR: [Self; 6] = [
        Self::Pattern(None),
        Self::BackgroundMode(None),
        Self::Background(None),
        Self::PatternMode(None),
        Self::PatternColor(None),
        Self::Tile(None),
    ];

    /// The stored field and its value, `None` to remove it; an unstorable tile is refused.
    fn wire(self) -> Option<(&'static str, Option<Any>)> {
        Some(match self {
            Self::Pattern(v) => ("pattern", v.map(CanvasPattern::wire)),
            Self::BackgroundMode(v) => ("backgroundMode", v.map(CanvasColorMode::wire)),
            Self::Background(v) => ("background", v.map(Any::from)),
            Self::PatternMode(v) => ("patternMode", v.map(CanvasColorMode::wire)),
            Self::PatternColor(v) => ("patternColor", v.map(Any::from)),
            Self::Tile(None) => ("tile", None),
            Self::Tile(Some(None)) => ("tile", Some(Any::Null)),
            Self::Tile(Some(Some(tile))) => ("tile", Some(tile.wire()?)),
        })
    }
}

impl Document {
    fn style_map(&self, txn: &impl ReadTxn) -> Option<MapRef> {
        let Out::YMap(meta) = self.layer_records.get(txn, METADATA)? else {
            return None;
        };
        let Out::YMap(style) = meta.get(txn, "style")? else {
            return None;
        };
        Some(style)
    }

    pub fn canvas_style(&self) -> CanvasStyle {
        let txn = self.doc.transact();
        let Some(style) = self.style_map(&txn) else {
            return CanvasStyle::default();
        };
        let string = |key| match style.get(&txn, key) {
            Some(Out::Any(Any::String(value))) => Some(value.to_string()),
            _ => None,
        };
        CanvasStyle {
            pattern: string("pattern").and_then(|value| CanvasPattern::parse(&value)),
            background_mode: string("backgroundMode")
                .and_then(|value| CanvasColorMode::parse(&value)),
            background: string("background"),
            pattern_mode: string("patternMode")
                .and_then(|value| CanvasColorMode::parse(&value)),
            pattern_color: string("patternColor"),
            tile: match style.get(&txn, "tile") {
                Some(Out::Any(value)) => CanvasTile::read(&value),
                _ => None,
            },
        }
    }

    pub fn edit_canvas_style(&mut self, edit: CanvasStyleEdit) -> bool {
        self.edit_canvas_styles([edit])
    }

    /// Applies all of `edits` in one update, or none if any can't be stored.
    pub fn edit_canvas_styles(
        &mut self,
        edits: impl IntoIterator<Item = CanvasStyleEdit>,
    ) -> bool {
        let fields: Option<Vec<_>> = edits.into_iter().map(CanvasStyleEdit::wire).collect();
        let Some(fields) = fields else {
            return false;
        };

        let map = self.style_map(&self.doc.transact());
        let map = match map {
            Some(map) => map,
            None if fields.iter().all(|(_, value)| value.is_none()) => return true,
            None => {
                let seed = Self::metadata_seed();
                if self
                    .doc
                    .transact_mut_with(UNTRACKED)
                    .apply_update(seed)
                    .is_err()
                {
                    return false;
                }
                let Some(map) = self.style_map(&self.doc.transact()) else {
                    return false;
                };
                map
            }
        };
        // Outside undo, as in Tauri.
        let mut txn = self.doc.transact_mut_with(LAYOUT);
        for (field, value) in fields {
            if let Some(value) = value {
                map.insert(&mut txn, field, value);
            } else {
                map.remove(&mut txn, field);
            }
        }
        true
    }

    pub(super) fn metadata_seed() -> yrs::Update {
        static BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let bytes = BYTES.get_or_init(|| {
            // All peers must introduce the same metadata branch if their first edits are concurrent.
            let seed = Doc::with_client_id(0);
            let layers = seed.get_or_insert_map("layers");
            let mut txn = seed.transact_mut();
            // Insertion order fixes the item clocks: append new branches, never reorder.
            let meta = layers.insert(&mut txn, METADATA, MapPrelim::default());
            meta.insert(&mut txn, "style", MapPrelim::default());
            meta.insert(&mut txn, "colors", MapPrelim::default());
            txn.encode_state_as_update_v1(&StateVector::default())
        });
        yrs::Update::decode_v1(bytes).expect("fixed metadata initialization")
    }
}
