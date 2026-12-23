use std::{collections::BTreeMap, str::FromStr};

const PRESETS: [[u8; 3]; 8] = [
    [219, 51, 46],
    [245, 140, 26],
    [230, 199, 26],
    [51, 166, 77],
    [26, 166, 191],
    [51, 102, 230],
    [140, 77, 217],
    [230, 89, 166],
];

/// What a colour looks like: the theme ink or fixed sRGB, and its alpha in 1/255.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Colour {
    rgb: Option<[u8; 3]>,
    alpha: u16,
}

/// The notes of an element about its text colours.
#[derive(Clone, Copy, Default)]
pub(super) struct Told {
    pub alpha: bool,
    pub repaired: bool,
    pub syntax: bool,
}

pub(super) enum Text {
    Same(Colour),
    /// Excused by a note; `None` inherits.
    Changed(Option<Colour>),
    Lost,
}

pub(super) const INK: Colour = Colour {
    rgb: None,
    alpha: 255,
};

impl Colour {
    /// What a text colour may become, given the notes that excuse a change.
    pub fn text(css: &str, told: Told) -> Text {
        match Self::parse(css) {
            Some(c) if c.alpha < 255 && told.alpha => {
                let opaque = Self { alpha: 255, ..c };
                let ink = c.rgb == Some([0x19, 0x1c, 0x1e]);
                Text::Changed(Some(if ink { INK } else { opaque }))
            }
            Some(c) => Text::Same(c),
            None if told.repaired || (told.syntax && css.contains('(')) => Text::Changed(None),
            None => Text::Lost,
        }
    }

    /// A CSS colour as the Tauri canvas draws it.
    pub fn parse(css: &str) -> Option<Self> {
        if css.eq_ignore_ascii_case("#191c1e") {
            return Some(INK);
        }
        let c = svgtypes::Color::from_str(css.trim()).ok()?;
        Some(Self {
            rgb: Some([c.red, c.green, c.blue]),
            alpha: c.alpha.into(),
        })
    }

    pub fn index(index: u32, palette: &BTreeMap<u8, [u8; 4]>) -> Self {
        let slot = (index & 127) as u8;
        let (rgb, alpha) = match slot {
            0 => (None, 255),
            1..=8 => (Some(PRESETS[usize::from(slot) - 1]), 255),
            _ => palette
                .get(&slot)
                .map_or((None, 255), |&[r, g, b, a]| (Some([r, g, b]), u16::from(a))),
        };
        // The highlighter bit draws at 0.3.
        let alpha = if index & 128 != 0 {
            (alpha * 3 + 5) / 10
        } else {
            alpha
        };
        Self { rgb, alpha }
    }

    pub fn same(self, other: Self) -> bool {
        self.rgb == other.rgb && self.alpha.abs_diff(other.alpha) <= 1
    }
}
