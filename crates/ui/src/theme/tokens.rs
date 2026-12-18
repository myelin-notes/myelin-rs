use gpui::{BoxShadow, Hsla, Motion, Pixels, SharedString, px};

pub struct Tokens {
    pub palette: Palette,
    pub fonts: Fonts,
    pub text: TypeScale,
    pub radius: Radii,
    pub space: Space,
    pub comfortable: Space,
    pub shadows: Shadows,
    pub motion: MotionTokens,
}

pub struct Palette {
    pub page: Hsla,
    pub surface: Hsla,
    pub sidebar: Hsla,
    pub card: Hsla,
    pub field: Hsla,
    pub control: Hsla,
    pub fg: Hsla,
    pub fg_soft: Hsla,
    pub muted: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub divider: Hsla,
    pub hover: Hsla,
    pub primary: Hsla,
    pub primary_hi: Hsla,
    pub on_primary: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub marker: Hsla,
    pub halo: Hsla,
    pub off: Hsla,
    pub destructive: Hsla,
    pub destructive_soft: Hsla,
    pub destructive_text: Hsla,
    pub success: Hsla,
    pub tag: Hsla,
    pub tag_text: Hsla,
    pub scrim: Hsla,
    pub tooltip: Hsla,
    pub on_tooltip: Hsla,
    pub control_edge: Hsla,
    pub signal_ink: Hsla,
    pub deep: Hsla,
    pub on_deep: Hsla,
    pub press: Hsla,
    pub canvas_grid: Hsla,
    pub selection: Hsla,
    pub folder: [Hsla; 8],
}

pub struct Fonts {
    pub ui: SharedString,
    pub heading: SharedString,
    pub mono: SharedString,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FontFamily {
    Ui,
    Heading,
    Mono,
}

pub struct TypeScale {
    pub micro: Pixels,
    pub caption: Pixels,
    pub small: Pixels,
    pub body: Pixels,
    pub field: Pixels,
    pub large: Pixels,
    pub title: Pixels,
}

pub struct Radii {
    pub xs: Pixels,
    pub sm: Pixels,
    pub md: Pixels,
    pub lg: Pixels,
    pub xl: Pixels,
    pub xxl: Pixels,
    pub full: Pixels,
}

/// Control heights and gaps; `comfortable` keeps the same fields with 44 px hit targets.
pub struct Space {
    pub xs: Pixels,
    pub sm: Pixels,
    pub md: Pixels,
    pub lg: Pixels,
    pub xl: Pixels,
    pub control_xs: Pixels,
    pub control_sm: Pixels,
    pub control: Pixels,
    pub control_lg: Pixels,
    pub field: Pixels,
    pub gap: Pixels,
    pub pad: Pixels,
    pub row: Pixels,
    pub icon: Pixels,
    pub icon_sm: Pixels,
}

#[derive(Clone)]
pub struct Shadow {
    pub x: Pixels,
    pub y: Pixels,
    pub blur: Pixels,
    pub spread: Pixels,
    pub color: Hsla,
    pub inset: bool,
}

impl Shadow {
    pub fn drop(y: f32, blur: f32, spread: f32, color: Hsla) -> Self {
        Self {
            x: px(0.),
            y: px(y),
            blur: px(blur),
            spread: px(spread),
            color,
            inset: false,
        }
    }

    pub fn edge(y: f32, color: Hsla) -> Self {
        Self::drop(y, 0., 0., color)
    }

    pub fn inset(y: f32, color: Hsla) -> Self {
        Self {
            inset: true,
            ..Self::drop(y, 0., 0., color)
        }
    }

    pub fn ring(spread: f32, color: Hsla) -> Self {
        Self::drop(0., 0., spread, color)
    }

    pub(crate) fn to_gpui(&self) -> BoxShadow {
        let s = BoxShadow::new(self.x, self.y, self.color)
            .blur_radius(self.blur)
            .spread_radius(self.spread);
        if self.inset { s.inset() } else { s }
    }
}

pub struct Shadows {
    pub elevated: Vec<Shadow>,
    pub ambient: Vec<Shadow>,
    pub card: Vec<Shadow>,
    pub thumb: Vec<Shadow>,
}

pub struct MotionTokens {
    /// Hover and press feedback.
    pub snappy: Motion,
    /// Appear, disappear and selection changes.
    pub smooth: Motion,
    /// Popover and floating-bar entrance.
    pub pop: Motion,
    /// Option panel and tooltip entrance.
    pub panel: Motion,
    /// Dialog entrance.
    pub rise: Motion,
    /// Switch knob travel.
    pub knob: Motion,
    /// First appearance of the tool rail.
    pub fade: Motion,
}
