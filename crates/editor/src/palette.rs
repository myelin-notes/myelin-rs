use ui::Theme;

pub const FIRST_CUSTOM: u8 = 9;

pub const PRESETS: [[u8; 3]; 8] = [[219, 51, 46], [245, 140, 26], [230, 199, 26], [51, 166, 77], [26, 166, 191], [51, 102, 230], [140, 77, 217], [230, 89, 166]];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CustomColor {
    pub index: u8,
    pub rgb: [u8; 3],
    pub hidden: bool,
}

/// Stroke colour index to sRGB: 0 is the theme ink, 1..=8 the presets, `FIRST_CUSTOM`.. the user's slots.
// ponytail: session-only until the repository sync exists; lost on restart, and strokes using these slots in a reloaded doc render as ink. Upgrade: repository-backed user palette.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Palette {
    custom: Vec<CustomColor>,
}

pub fn ink(theme: &Theme) -> [u8; 3] {
    let c = gpui::hsla_to_rgba(theme.tokens.palette.fg);
    [c.red, c.green, c.blue].map(|v| (v * 255.0).round() as u8)
}

impl Palette {
    pub fn rgb(&self, index: u32, ink: [u8; 3]) -> [u8; 3] {
        match index {
            0 => ink,
            1..=8 => PRESETS[index as usize - 1],
            _ => self.custom.iter().find(|c| u32::from(c.index) == index).map_or(ink, |c| c.rgb),
        }
    }

    /// The GPU's lookup, one entry per possible index.
    pub fn table(&self, ink: [u8; 3]) -> [[u8; 3]; 256] {
        std::array::from_fn(|i| self.rgb(i as u32, ink))
    }

    /// Every allocated custom slot in index order, hidden ones included so existing strokes keep their colour.
    pub fn custom(&self) -> &[CustomColor] {
        &self.custom
    }

    /// Slot of `rgb`, reusing a visible entry with the same colour; None when all slots are taken.
    pub fn add(&mut self, rgb: [u8; 3]) -> Option<u8> {
        if let Some(c) = self.custom.iter().find(|c| !c.hidden && c.rgb == rgb) {
            return Some(c.index);
        }
        let index = (FIRST_CUSTOM..=u8::MAX).find(|i| self.custom.iter().all(|c| c.index != *i))?;
        let at = self.custom.partition_point(|c| c.index < index);
        self.custom.insert(at, CustomColor { index, rgb, hidden: false });
        Some(index)
    }

    /// Hides the entry but keeps its slot allocated.
    pub fn remove(&mut self, index: u8) {
        if let Some(c) = self.custom.iter_mut().find(|c| c.index == index) {
            c.hidden = true;
        }
    }
}
