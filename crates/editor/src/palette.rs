use myelin_core::{
    doc::{Document, FIRST_CUSTOM},
    stroke,
};
use serde_json::{Value, json};
use ui::Theme;

const HIGHLIGHT_ALPHA: f32 = 0.3;
/// Saved swatches per tool before the add button goes away.
pub const MAX_SWATCHES: usize = 8;

pub const PRESETS: [[u8; 3]; 8] = [
    [219, 51, 46],
    [245, 140, 26],
    [230, 199, 26],
    [51, 166, 77],
    [26, 166, 191],
    [51, 102, 230],
    [140, 77, 217],
    [230, 89, 166],
];

/// Stroke colour byte to sRGB and alpha: 0 is the theme ink, 1..=8 the presets, `FIRST_CUSTOM`.. the document's palette; the highlighter flag only lowers alpha.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Palette {
    custom: Vec<(u8, [u8; 4])>,
}

pub fn ink(theme: &Theme) -> [u8; 3] {
    let c = gpui::hsla_to_rgba(theme.tokens.palette.fg);
    [c.red, c.green, c.blue].map(|v| (v * 255.0).round() as u8)
}

fn preset(rgb: [u8; 3]) -> Option<u8> {
    PRESETS.iter().position(|p| *p == rgb).map(|i| i as u8 + 1)
}

fn opaque([r, g, b]: [u8; 3]) -> [u8; 4] {
    [r, g, b, 255]
}

/// The index `rgb` would be authored with in `doc`.
pub fn peek(doc: &Document, rgb: [u8; 3]) -> u8 {
    preset(rgb).unwrap_or_else(|| doc.color_slot(opaque(rgb)))
}

/// The index to write `rgb` with now; the document records it along with the write.
pub fn declare(doc: &mut Document, rgb: [u8; 3]) -> u8 {
    preset(rgb).unwrap_or_else(|| doc.declare_color(opaque(rgb)))
}

impl Palette {
    pub fn of(doc: &Document) -> Self {
        Self {
            custom: doc.colors(),
        }
    }

    fn find(&self, index: u8) -> Result<usize, usize> {
        self.custom.binary_search_by_key(&index, |c| c.0)
    }

    /// Shows `rgb` at `index` for ink the document doesn't hold yet.
    pub fn preview(&mut self, index: u8, rgb: [u8; 3]) {
        let index = stroke::palette_index(index);
        if index >= FIRST_CUSTOM
            && let Err(at) = self.find(index)
        {
            self.custom.insert(at, (index, opaque(rgb)));
        }
    }

    fn rgba(&self, color: u8, ink: [u8; 3]) -> [u8; 4] {
        let index = stroke::palette_index(color);
        match index {
            0 => opaque(ink),
            1..FIRST_CUSTOM => opaque(PRESETS[index as usize - 1]),
            _ => self.find(index).map_or(opaque(ink), |at| self.custom[at].1),
        }
    }

    pub fn rgb(&self, color: u8, ink: [u8; 3]) -> [u8; 3] {
        let [r, g, b, _] = self.rgba(color, ink);
        [r, g, b]
    }

    pub fn resolve(&self, color: u8, ink: [u8; 3]) -> ([u8; 3], f32) {
        let [r, g, b, a] = self.rgba(color, ink);
        let alpha = f32::from(a) / 255.0;
        let tool = if stroke::is_highlight(color) {
            HIGHLIGHT_ALPHA
        } else {
            1.0
        };
        ([r, g, b], alpha * tool)
    }

    /// The GPU's lookup, one entry per possible colour byte.
    pub fn table(&self, ink: [u8; 3]) -> [([u8; 3], f32); 256] {
        std::array::from_fn(|i| self.resolve(i as u8, ink))
    }
}

/// The toolbar list a saved swatch belongs to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SwatchTool {
    Pen,
    Highlighter,
    Text,
}

impl SwatchTool {
    fn key(self) -> &'static str {
        match self {
            Self::Pen => "pen",
            Self::Highlighter => "highlighter",
            Self::Text => "text",
        }
    }
}

/// The user's saved swatches, in the shape of the repository's `colors` setting so other keys survive.
#[derive(Clone, PartialEq, Debug)]
pub struct Swatches(pub Value);

impl Default for Swatches {
    fn default() -> Self {
        Self(json!({ "pen": [], "highlighter": [], "text": [], "folder": [] }))
    }
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn parse(value: &Value) -> Option<[u8; 3]> {
    let digits = value.as_str()?.trim();
    let digits = digits.strip_prefix('#').unwrap_or(digits);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(digits, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

impl Swatches {
    pub fn list(&self, tool: SwatchTool) -> Vec<[u8; 3]> {
        self.0[tool.key()]
            .as_array()
            .map_or_else(Vec::new, |a| a.iter().filter_map(parse).collect())
    }

    fn list_mut(&mut self, tool: SwatchTool) -> Option<&mut Vec<Value>> {
        let list = self
            .0
            .as_object_mut()?
            .entry(tool.key())
            .or_insert_with(|| json!([]));
        list.as_array_mut()
    }

    pub fn add(&mut self, tool: SwatchTool, rgb: [u8; 3]) {
        if let Some(list) = self.list_mut(tool)
            && !list.iter().any(|v| parse(v) == Some(rgb))
        {
            list.push(hex(rgb).into());
        }
    }

    pub fn remove(&mut self, tool: SwatchTool, rgb: [u8; 3]) {
        if let Some(list) = self.list_mut(tool) {
            list.retain(|v| parse(v) != Some(rgb));
        }
    }
}
