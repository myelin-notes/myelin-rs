use super::FontFamily;
use super::tokens::Shadow;
use gpui::{FontWeight, Hsla, Pixels, px};

#[derive(Clone)]
pub enum Fill {
    None,
    Solid(Hsla),
    Vertical(Hsla, Hsla),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LineStyle {
    Solid,
    Dashed,
}

#[derive(Clone)]
pub struct Stroke {
    pub width: Pixels,
    pub style: LineStyle,
    pub color: Hsla,
}

impl Stroke {
    pub fn solid(width: f32, color: Hsla) -> Self {
        Self {
            width: px(width),
            style: LineStyle::Solid,
            color,
        }
    }

    pub fn none() -> Self {
        Self::solid(0., gpui::transparent_black())
    }
}

#[derive(Clone)]
pub struct Surface {
    pub fill: Fill,
    pub border: Stroke,
    pub radius: Pixels,
    pub shadows: Vec<Shadow>,
}

impl Surface {
    pub fn new(fill: Fill, radius: Pixels) -> Self {
        Self {
            fill,
            border: Stroke::none(),
            radius,
            shadows: Vec::new(),
        }
    }

    pub fn border(mut self, border: Stroke) -> Self {
        self.border = border;
        self
    }

    pub fn shadows(mut self, shadows: Vec<Shadow>) -> Self {
        self.shadows = shadows;
        self
    }

    pub fn fill(mut self, fill: Fill) -> Self {
        self.fill = fill;
        self
    }
}

#[derive(Clone)]
pub struct TextStyle {
    pub family: FontFamily,
    pub size: Pixels,
    pub weight: FontWeight,
    pub italic: bool,
    pub upper: bool,
    pub tracking: Pixels,
    pub color: Hsla,
}

impl TextStyle {
    pub fn new(family: FontFamily, size: Pixels, weight: FontWeight, color: Hsla) -> Self {
        Self {
            family,
            size,
            weight,
            italic: false,
            upper: false,
            tracking: px(0.),
            color,
        }
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = color;
        self
    }

    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }
}

#[derive(Clone)]
pub struct Look {
    pub surface: Surface,
    pub text: TextStyle,
}

#[derive(Clone)]
pub struct States<T> {
    pub rest: T,
    pub hover: T,
    pub active: T,
    pub focus: T,
    pub disabled: T,
    pub selected: T,
}

impl<T: Clone> States<T> {
    pub fn all(v: T) -> Self {
        Self {
            rest: v.clone(),
            hover: v.clone(),
            active: v.clone(),
            focus: v.clone(),
            disabled: v.clone(),
            selected: v,
        }
    }
}

/// How the active item is marked: a tinted fill, a small capsule beside or under it, or an underline.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    Fill,
    Segment,
    Underline,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ThumbShape {
    Circle,
    Capsule,
    Square,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FieldShape {
    Filled,
    Boxed,
    Underline,
}

#[derive(Clone)]
pub struct Marker {
    pub kind: MarkerKind,
    pub color: Hsla,
    pub long: Pixels,
    pub short: Pixels,
}
